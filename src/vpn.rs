//! Profile management lives in Settings. Saved tunnels also appear in the Wi-Fi menu.
mod backend;
use crate::i18n::tr;
use backend::{Action, Details, Kind, Profile, Response};
use eframe::egui::*;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
};
use zeroize::Zeroizing;

#[derive(Default)]
enum View {
    #[default]
    List,
    Add {
        file_kind: Option<Kind>,
        path: String,
        paste_kind: Option<Kind>,
        name: String,
        config: Zeroizing<String>,
    },
    Remove(Profile),
    Connect(Profile, Zeroizing<String>),
    Edit(Profile, Details, Details),
}

#[derive(Default)]
pub struct Vpn {
    visible: bool,
    profiles: Vec<Profile>,
    view: View,
    worker: Option<Receiver<Result<Response, String>>>,
    error: String,
    notice: Option<&'static str>,
}

impl Vpn {
    pub fn hide(&mut self) {
        self.visible = false;
        self.view = View::List;
        self.notice = None;
        self.error.clear();
    }

    fn start(&mut self, ctx: &Context, action: Action) {
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.notice = None;
        self.error.clear();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(backend::execute(action));
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if !self.visible {
            self.visible = true;
            if self.worker.is_none() {
                self.start(ui.ctx(), Action::List);
            }
        }
        if let Some(rx) = &self.worker {
            let result = match rx.try_recv() {
                Ok(val) => Some(val),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err(tr("device.failed").to_owned())),
            };
            if let Some(result) = result {
                self.worker = None;
                match result {
                    Ok(Response::Profiles(rows)) => {
                        self.notice = match self.view {
                            View::Edit(..) => Some("vpn.saved"),
                            View::Add { .. } => Some("vpn.imported"),
                            _ => None,
                        };
                        self.profiles = rows;
                        self.view = View::List;
                    }
                    Ok(Response::Editing(p, details)) => {
                        self.view = View::Edit(p, details.clone(), details)
                    }
                    Ok(Response::File(Some(file))) => {
                        if let View::Add { path, .. } = &mut self.view {
                            *path = file.to_string_lossy().into_owned();
                        }
                    }
                    Ok(Response::File(None)) => {}
                    Err(error) => self.error = error,
                }
            }
        }
        let mut request = None;
        let busy = self.worker.is_some();
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Checking…"));
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(Color32::DARK_RED, &self.error);
        }
        if let Some(notice) = self.notice {
            ui.label(tr(notice));
        }
        ui.add_enabled_ui(!busy, |ui| {
            let mut next = None;
            match &mut self.view {
                View::List => {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(crate::theme::palette().primary_action(tr("vpn.add")))
                            .clicked()
                        {
                            next = Some(View::Add {
                                file_kind: None,
                                path: String::new(),
                                paste_kind: None,
                                name: "wg0".into(),
                                config: Default::default(),
                            });
                        }
                        if ui.add(vetrune_ui::action(tr("Refresh"))).clicked() {
                            request = Some(Action::List);
                        }
                    });
                    ui.add_space(8.);
                    if self.profiles.is_empty() && !busy {
                        ui.label(tr("vpn.empty"));
                    }
                    for p in &self.profiles {
                        ui.push_id(&p.uuid, |ui| {
                            ui.separator();
                            ui.horizontal(|ui| {
                                let color = if p.active {
                                    Color32::from_rgb(23, 155, 94)
                                } else {
                                    Color32::GRAY
                                };
                                let (dot, _) =
                                    ui.allocate_exact_size(vec2(10., 12.), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 4., color);
                                let duplicate = self
                                    .profiles
                                    .iter()
                                    .any(|other| other.uuid != p.uuid && other.name == p.name);
                                let label = if duplicate {
                                    format!("{} · {}", p.name, &p.uuid[..8])
                                } else {
                                    p.name.clone()
                                };
                                ui.add(Label::new(RichText::new(label).strong()).truncate())
                                    .on_hover_text(&p.uuid);
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.weak(tr(if p.active {
                                    "Connected"
                                } else {
                                    "vpn.inactive"
                                }));
                                let connect = if p.active {
                                    vetrune_ui::action(tr("Disconnect"))
                                } else {
                                    crate::theme::palette().primary_action(tr("Connect"))
                                };
                                if ui.add(connect).clicked() {
                                    if p.active {
                                        request = Some(Action::Disconnect(p.clone()));
                                    } else if p.kind == Kind::OpenVpn {
                                        next = Some(View::Connect(p.clone(), Default::default()));
                                    } else {
                                        request =
                                            Some(Action::Connect(p.clone(), Default::default()));
                                    }
                                }
                                if ui.add(vetrune_ui::action(tr("vpn.edit"))).clicked() {
                                    request = Some(Action::Edit(p.clone()));
                                }
                                if ui
                                    .add_enabled(!p.active, vetrune_ui::action(tr("vpn.remove")))
                                    .clicked()
                                {
                                    next = Some(View::Remove(p.clone()));
                                }
                            });
                        });
                    }
                }
                View::Add {
                    file_kind,
                    path,
                    paste_kind,
                    name,
                    config,
                } => {
                    if let Some(kind) = paste_kind {
                        ui.strong(tr("vpn.text"));
                        ui.horizontal_wrapped(|ui| {
                            for k in [Kind::WireGuard, Kind::OpenVpn] {
                                ui.selectable_value(kind, k, k.name());
                            }
                        });
                        field(ui, "vpn.interface", name);
                        ui.label(tr("vpn.config"));
                        ui.add(
                            TextEdit::multiline(&mut **config)
                                .password(true)
                                .desired_rows(5)
                                .desired_width(f32::INFINITY)
                                .char_limit(262144),
                        );
                        if ui.add(vetrune_ui::action(tr("vpn.file"))).clicked() {
                            *paste_kind = None;
                            *config = Default::default();
                        }
                    } else {
                        ui.strong(tr("vpn.file_hint"));
                        if ui.add(vetrune_ui::action(tr("vpn.choose"))).clicked() {
                            request = Some(Action::Choose);
                        }
                        ui.add(
                            TextEdit::singleline(path)
                                .desired_width(f32::INFINITY)
                                .hint_text(tr("vpn.path")),
                        );
                        if let Some(kind) = file_kind {
                            ui.small(format!("{} · {}", tr("vpn.format"), kind.name()));
                        }
                        CollapsingHeader::new(tr("network.advanced"))
                            .id_salt("vpn-import-options")
                            .show(ui, |ui| {
                                ui.label(tr("vpn.format"));
                                ui.horizontal_wrapped(|ui| {
                                    ui.selectable_value(file_kind, None, tr("Automatic"));
                                    for k in [Kind::WireGuard, Kind::OpenVpn] {
                                        ui.selectable_value(file_kind, Some(k), k.name());
                                    }
                                });
                                if *file_kind != Some(Kind::OpenVpn) {
                                    ui.small(tr("vpn.wg_filename"));
                                }
                                if ui.add(vetrune_ui::action(tr("vpn.text"))).clicked() {
                                    *paste_kind = Some(file_kind.unwrap_or_default());
                                }
                            });
                    }
                    ui.label(tr("vpn.warning"));
                    let ready = if paste_kind.is_some() {
                        !config.trim().is_empty() && !name.trim().is_empty()
                    } else {
                        !path.trim().is_empty()
                    };
                    if form_actions(
                        ui,
                        crate::theme::palette().primary_action(tr("vpn.import")),
                        ready,
                        &mut next,
                    ) {
                        request = Some(match *paste_kind {
                            Some(kind) => {
                                Action::Create(kind, name.clone(), std::mem::take(config))
                            }
                            None => Action::Import(*file_kind, PathBuf::from(path.trim())),
                        });
                    }
                }
                View::Connect(p, password) => {
                    ui.strong(&p.name);
                    ui.label(tr("vpn.password"));
                    ui.add(
                        TextEdit::singleline(&mut **password)
                            .password(true)
                            .char_limit(1024)
                            .desired_width(f32::INFINITY),
                    );
                    ui.small(tr("vpn.secret"));
                    if form_actions(
                        ui,
                        crate::theme::palette().primary_action(tr("Connect")),
                        true,
                        &mut next,
                    ) {
                        request = Some(Action::Connect(p.clone(), std::mem::take(password)));
                    }
                }
                View::Remove(p) => {
                    ui.label(tr("vpn.confirm"));
                    ui.strong(&p.name);
                    ui.small(&p.uuid);
                    if form_actions(
                        ui,
                        crate::theme::palette().destructive_action(tr("vpn.remove")),
                        true,
                        &mut next,
                    ) {
                        request = Some(Action::Remove(p.clone()));
                    }
                }
                View::Edit(p, old, draft) => {
                    ui.strong(tr("vpn.edit_title"));
                    field(ui, "vpn.name", &mut draft.name);
                    if p.kind == Kind::OpenVpn {
                        field(ui, "vpn.username", &mut draft.username);
                    } else {
                        ui.checkbox(&mut draft.autoconnect, tr("vpn.automatic"));
                    }
                    ui.add_space(6.);
                    CollapsingHeader::new(tr("network.advanced"))
                        .id_salt(("vpn-edit", &p.uuid))
                        .show(ui, |ui| {
                            ui.label(p.kind.name());
                            ui.checkbox(&mut draft.no_default4, tr("vpn.split4"));
                            ui.checkbox(&mut draft.no_default6, tr("vpn.split6"));
                            field(ui, "vpn.dns4", &mut draft.dns4);
                            field(ui, "vpn.dns6", &mut draft.dns6);
                            ui.small(tr("vpn.dns_hint"));
                        });
                    if form_actions(
                        ui,
                        crate::theme::palette().primary_action(tr("vpn.save")),
                        old != draft,
                        &mut next,
                    ) {
                        request = Some(Action::Save(p.clone(), old.clone(), draft.clone()));
                    }
                }
            }
            if let Some(view) = next {
                self.view = view;
                self.error.clear();
                self.notice = None;
            }
        });
        if let Some(action) = request {
            self.start(ui.ctx(), action);
        }
    }
}

fn form_actions(
    ui: &mut Ui,
    action: vetrune_ui::ActionButton,
    enabled: bool,
    next: &mut Option<View>,
) -> bool {
    ui.add_space(6.);
    ui.horizontal_wrapped(|ui| {
        let submit = ui.add_enabled(enabled, action).clicked();
        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
            *next = Some(View::List);
        }
        submit
    })
    .inner
}

fn field(ui: &mut Ui, key: &str, value: &mut String) {
    ui.label(tr(key));
    ui.add(
        TextEdit::singleline(value)
            .char_limit(512)
            .desired_width(f32::INFINITY),
    );
}
