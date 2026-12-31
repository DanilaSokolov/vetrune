//! Vetrune security controls.
//!
//! This page deliberately uses the freedesktop Secret Service and portal
//! PermissionStore interfaces directly. It never reads a secret value into
//! the UI. It shows Vetrune labels and portal metadata for installed apps.

use eframe::egui::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Debug, Default)]
struct SecretEntry {
    path: String,
    label: String,
}

#[derive(Clone, Debug, Default)]
struct PermissionEntry {
    table: String,
    id: String,
    app: String,
    permissions: Vec<String>,
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    vault_available: bool,
    vault_locked: bool,
    secrets: Vec<SecretEntry>,
    permissions: Vec<PermissionEntry>,
    permissions_available: bool,
    permission_error: Option<String>,
}

enum Request {
    Refresh,
    Lock,
    Unlock,
    DeleteSecret(String),
    RevokePermission {
        table: String,
        id: String,
        app: String,
    },
}

enum Event {
    Snapshot(Snapshot),
    Done(Result<String, String>),
}

#[derive(Default)]
pub struct SecurityPanel {
    initialized: bool,
    snapshot: Snapshot,
    worker: Option<Receiver<Event>>,
    confirm_secret: Option<String>,
    confirm_permission: Option<PermissionEntry>,
    status: String,
}

impl SecurityPanel {
    pub fn show(&mut self, ui: &mut Ui, card: Frame, scale: f32) {
        self.poll(ui.ctx());
        if !self.initialized {
            self.initialized = true;
            self.start(ui.ctx(), Request::Refresh);
        }
        ScrollArea::vertical()
            .id_salt("security-settings")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(crate::i18n::tr("security.vault"));
                        if ui
                            .add_enabled(
                                self.worker.is_none(),
                                vetrune_ui::action(crate::i18n::tr("Refresh")),
                            )
                            .clicked()
                        {
                            self.start(ui.ctx(), Request::Refresh);
                        }
                    });
                    ui.add_space(7. * scale);
                    if self.snapshot.vault_available {
                        let state = if self.snapshot.vault_locked {
                            crate::i18n::tr("security.locked")
                        } else {
                            crate::i18n::tr("security.unlocked")
                        };
                        ui.label(format!(
                            "{} · {}",
                            crate::i18n::tr("security.secret_service"),
                            state
                        ));
                        ui.horizontal(|ui| {
                            if self.snapshot.vault_locked {
                                if ui
                                    .add_enabled(
                                        self.worker.is_none(),
                                        crate::theme::palette()
                                            .primary_action(crate::i18n::tr("security.unlock")),
                                    )
                                    .clicked()
                                {
                                    self.start(ui.ctx(), Request::Unlock);
                                }
                            } else if ui
                                .add_enabled(
                                    self.worker.is_none(),
                                    vetrune_ui::action(crate::i18n::tr("security.lock")),
                                )
                                .clicked()
                            {
                                self.start(ui.ctx(), Request::Lock);
                            }
                        });
                    } else if self.worker.is_none() {
                        ui.label(crate::i18n::tr("security.unavailable"));
                        ui.small(crate::i18n::tr("security.unavailable_hint"));
                    }
                    if !self.snapshot.secrets.is_empty() {
                        ui.add_space(8. * scale);
                        ui.strong(crate::i18n::tr("security.saved_items"));
                        for item in &self.snapshot.secrets {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(&item.label);
                                ui.small(crate::i18n::tr("security.vetrune_only"));
                                if ui
                                    .add_enabled(
                                        self.worker.is_none(),
                                        vetrune_ui::action(crate::i18n::tr("security.delete")),
                                    )
                                    .clicked()
                                {
                                    self.confirm_secret = Some(item.path.clone());
                                }
                            });
                        }
                    }
                });
                ui.add_space(10. * scale);
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(crate::i18n::tr("security.permissions"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.small(format!(
                                "{}: {}",
                                crate::i18n::tr("security.entries"),
                                self.snapshot.permissions.len()
                            ));
                        });
                    });
                    ui.add_space(5. * scale);
                    if !self.snapshot.permissions_available {
                        ui.label(
                            self.snapshot
                                .permission_error
                                .as_deref()
                                .unwrap_or_else(|| {
                                    crate::i18n::tr("security.permissions_unavailable")
                                }),
                        );
                    } else if self.snapshot.permissions.is_empty() {
                        ui.label(crate::i18n::tr("security.no_permissions"));
                    } else {
                        for permission in &self.snapshot.permissions {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!("{} / {}", permission.table, permission.id));
                                ui.small(format!(
                                    "{}: {}",
                                    permission.app,
                                    permission.permissions.join(", ")
                                ));
                                if ui
                                    .add_enabled(
                                        self.worker.is_none(),
                                        vetrune_ui::action(crate::i18n::tr("security.revoke")),
                                    )
                                    .clicked()
                                {
                                    self.confirm_permission = Some(permission.clone());
                                }
                            });
                        }
                    }
                    ui.small(crate::i18n::tr("security.permissions_hint"));
                });
                if self.worker.is_some() {
                    ui.add_space(8. * scale);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(crate::i18n::tr("security.working"));
                    });
                }
                if !self.status.is_empty() {
                    ui.add_space(6. * scale);
                    ui.small(&self.status);
                }
            });

        if let Some(path) = self.confirm_secret.clone() {
            let dialog = Modal::new(Id::new("security-confirm-delete"))
                .frame(vetrune_ui::frames::dialog())
                .show(ui.ctx(), |ui| {
                    ui.set_width((ui.ctx().screen_rect().width() - 60.).clamp(100., 410.));
                    ui.heading(crate::i18n::tr("security.confirm_delete_title"));
                    ui.label(crate::i18n::tr("security.confirm_delete"));
                    if let Some(item) = self.snapshot.secrets.iter().find(|s| s.path == path) {
                        ui.strong(&item.label);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(
                                crate::theme::palette()
                                    .destructive_action(crate::i18n::tr("security.delete")),
                            )
                            .clicked()
                        {
                            self.confirm_secret = None;
                            self.start(ui.ctx(), Request::DeleteSecret(path.clone()));
                        }
                        if ui
                            .add(vetrune_ui::action(crate::i18n::tr("Cancel")))
                            .clicked()
                        {
                            self.confirm_secret = None;
                        }
                    });
                });
            if dialog.should_close() {
                self.confirm_secret = None;
            }
        }
        if let Some(permission) = self.confirm_permission.clone() {
            let dialog = Modal::new(Id::new("security-confirm-revoke"))
                .frame(vetrune_ui::frames::dialog())
                .show(ui.ctx(), |ui| {
                    ui.set_width((ui.ctx().screen_rect().width() - 60.).clamp(100., 410.));
                    ui.heading(crate::i18n::tr("security.confirm_revoke_title"));
                    ui.label(crate::i18n::tr("security.confirm_revoke"));
                    ui.small(format!(
                        "{} / {} / {}",
                        permission.table, permission.id, permission.app
                    ));
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(
                                crate::theme::palette()
                                    .destructive_action(crate::i18n::tr("security.revoke")),
                            )
                            .clicked()
                        {
                            self.confirm_permission = None;
                            self.start(
                                ui.ctx(),
                                Request::RevokePermission {
                                    table: permission.table.clone(),
                                    id: permission.id.clone(),
                                    app: permission.app.clone(),
                                },
                            );
                        }
                        if ui
                            .add(vetrune_ui::action(crate::i18n::tr("Cancel")))
                            .clicked()
                        {
                            self.confirm_permission = None;
                        }
                    });
                });
            if dialog.should_close() {
                self.confirm_permission = None;
            }
        }
    }

    fn start(&mut self, ctx: &Context, request: Request) {
        if self.worker.is_some() {
            return;
        }
        self.status.clear();
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let event = match request {
                Request::Refresh => Event::Snapshot(snapshot()),
                request => Event::Done(action(request)),
            };
            let _ = tx.send(event);
            ctx.request_repaint();
        });
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(rx) = &self.worker else { return };
        match rx.try_recv() {
            Ok(Event::Snapshot(snapshot)) => {
                self.snapshot = snapshot;
                self.worker = None;
            }
            Ok(Event::Done(result)) => {
                self.worker = None;
                self.start(ctx, Request::Refresh);
                self.status = result
                    .map(|key| crate::i18n::tr(&key).to_owned())
                    .unwrap_or_else(|error| error);
            }
            Err(TryRecvError::Disconnected) => {
                self.status = crate::i18n::tr("security.operation_failed").into();
                self.worker = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }
}

#[cfg(target_os = "linux")]
fn snapshot() -> Snapshot {
    let mut vault_available = false;
    let mut vault_locked = true;
    let mut secrets = Vec::new();
    if let Ok(service) = crate::keyring::connect()
        && let Ok(collection) = service.get_default_collection()
    {
        vault_available = true;
        vault_locked = collection.is_locked().unwrap_or(true);
        if !vault_locked
            && let Ok(identity) = crate::keyring::StoreIdentity::local()
            && let Ok(items) = collection.search_items(identity.attributes())
        {
            secrets = items
                .into_iter()
                .filter_map(|item| {
                    Some(SecretEntry {
                        path: item.item_path.to_string(),
                        label: item.get_label().ok()?.chars().take(120).collect(),
                    })
                })
                .collect();
        }
    }
    let (permissions, permission_error) = match portal_permissions() {
        Ok(value) => (value, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    Snapshot {
        vault_available,
        vault_locked,
        secrets,
        permissions,
        permissions_available: permission_error.is_none(),
        permission_error,
    }
}

#[cfg(not(target_os = "linux"))]
fn snapshot() -> Snapshot {
    Snapshot::default()
}

#[cfg(target_os = "linux")]
fn action(request: Request) -> Result<String, String> {
    match request {
        Request::Refresh => Ok(String::new()),
        Request::Lock | Request::Unlock | Request::DeleteSecret(_) => {
            let service = crate::keyring::connect()?;
            let collection = service
                .get_default_collection()
                .map_err(|e| e.to_string())?;
            match request {
                Request::Lock => collection.lock().map_err(|e| e.to_string())?,
                Request::Unlock => collection.unlock().map_err(|e| e.to_string())?,
                Request::DeleteSecret(path) => {
                    collection.ensure_unlocked().map_err(|e| e.to_string())?;
                    let identity = crate::keyring::StoreIdentity::local()?;
                    let item = collection
                        .search_items(identity.attributes())
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .find(|i| i.item_path.as_str() == path)
                        .ok_or_else(|| crate::i18n::tr("security.operation_failed").to_owned())?;
                    item.delete().map_err(|e| e.to_string())?;
                    crate::preferences::write("store-use-keyring", b"0")
                        .map_err(|e| e.to_string())?;
                }
                Request::Refresh | Request::RevokePermission { .. } => unreachable!(),
            }
            Ok("security.updated".into())
        }
        Request::RevokePermission { table, id, app } => {
            revoke_permission(&table, &id, &app)?;
            Ok("security.permission_revoked".into())
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn action(_: Request) -> Result<String, String> {
    Err("Linux security services are unavailable".into())
}

#[cfg(target_os = "linux")]
const PERMISSION_TABLES: &[&str] = &[
    "devices",
    "desktop-used-apps",
    "inhibit",
    "access",
    "remote-desktop",
    "screencast",
    "location",
    "background",
    "notifications",
    "notification",
    "usb",
    "documents",
];

#[cfg(target_os = "linux")]
fn portal_permissions() -> Result<Vec<PermissionEntry>, String> {
    use std::collections::HashMap;
    let connection = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.impl.portal.PermissionStore",
        "/org/freedesktop/impl/portal/PermissionStore",
        "org.freedesktop.impl.portal.PermissionStore",
    )
    .map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    let mut available_table = false;
    for table in PERMISSION_TABLES {
        let Ok(ids) = proxy.call::<_, _, Vec<String>>("List", table) else {
            continue;
        };
        available_table = true;
        for id in ids {
            let (permissions, _data): (HashMap<String, Vec<String>>, zbus::zvariant::OwnedValue) =
                proxy
                    .call("Lookup", &(*table, id.as_str()))
                    .map_err(|e| e.to_string())?;
            for (app, permissions) in permissions {
                result.push(PermissionEntry {
                    table: (*table).into(),
                    id: id.clone(),
                    app,
                    permissions,
                });
            }
        }
    }
    available_table
        .then_some(result)
        .ok_or_else(|| "PermissionStore has no readable portal tables".into())
}

#[cfg(target_os = "linux")]
fn revoke_permission(table: &str, id: &str, app: &str) -> Result<(), String> {
    let connection = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        "org.freedesktop.impl.portal.PermissionStore",
        "/org/freedesktop/impl/portal/PermissionStore",
        "org.freedesktop.impl.portal.PermissionStore",
    )
    .map_err(|e| e.to_string())?;
    proxy
        .call::<_, _, ()>("DeletePermission", &(table, id, app))
        .map_err(|e| e.to_string())
}
