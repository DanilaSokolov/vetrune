//! Simple, reversible network contexts for Vetrune.
//!
//! A context is deliberately a small policy record. It can bring up an
//! existing NetworkManager connection and VPN, publish Vetrune's proxy
//! environment, and select a CUPS default printer. It never creates a
//! connection, mounts a share, or runs a shell command. A running context
//! keeps a snapshot and restores it when the user stops the context.

use crate::{device_cmd, i18n::tr, preferences, session_proxy::Proxy};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::{
    sync::mpsc::{self, Receiver},
    thread,
};

const FILE: &str = "network-modes.json";
const MAX_NAME: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Home,
    School,
    Office,
}

impl Mode {
    const ALL: [Self; 3] = [Self::Home, Self::School, Self::Office];
    fn key(self) -> &'static str {
        match self {
            Self::Home => "network_modes.home",
            Self::School => "network_modes.school",
            Self::Office => "network_modes.office",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Profile {
    connection: Option<String>,
    vpn: Option<String>,
    proxy: Option<Proxy>,
    printer: Option<String>,
    /// Labels of pinned Vetrune Places. Mounting still needs a visible confirmation.
    places: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    home: Profile,
    school: Profile,
    office: Profile,
}

impl Config {
    fn profile(&self, mode: Mode) -> &Profile {
        match mode {
            Mode::Home => &self.home,
            Mode::School => &self.school,
            Mode::Office => &self.office,
        }
    }
    fn profile_mut(&mut self, mode: Mode) -> &mut Profile {
        match mode {
            Mode::Home => &mut self.home,
            Mode::School => &mut self.school,
            Mode::Office => &mut self.office,
        }
    }
    fn load() -> Self {
        std::fs::read(preferences::path(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    fn save(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|_| tr("network_modes.save_error").to_owned())?;
        preferences::write(FILE, &bytes).map_err(|_| tr("network_modes.save_error").into())
    }
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    active: Vec<(String, bool)>,
    proxy: Proxy,
    printer: Option<String>,
    activated: Vec<String>,
    displaced: Vec<String>,
    installed_proxy: Option<Proxy>,
    installed_printer: Option<String>,
}

enum Task {
    Refresh,
    Apply { profile: Profile },
    Restore(Snapshot),
}
enum Reply {
    Lists {
        connections: Vec<String>,
        vpns: Vec<String>,
        printers: Vec<String>,
        places: Vec<crate::places::NetworkModeBookmark>,
    },
    Applied(Snapshot),
    Incomplete(Snapshot, String),
    Done,
}

#[derive(Default)]
pub struct NetworkModes {
    config: Config,
    mode: Mode,
    draft: Profile,
    visible: bool,
    active: Option<Mode>,
    previous: Option<Snapshot>,
    connections: Vec<String>,
    vpns: Vec<String>,
    printers: Vec<String>,
    places: Vec<crate::places::NetworkModeBookmark>,
    worker: Option<Receiver<Result<Reply, String>>>,
    error: String,
    notice: Option<String>,
    requested: Option<Mode>,
    restoring: bool,
}

impl NetworkModes {
    pub fn new() -> Self {
        let config = Config::load();
        let mode = Mode::default();
        let draft = config.profile(mode).clone();
        Self {
            config,
            mode,
            draft,
            ..Default::default()
        }
    }
    pub fn active(&self) -> Option<Mode> {
        self.active
    }
    pub fn stop(&mut self, ctx: &Context) {
        let Some(previous) = self.previous.clone() else {
            self.active = None;
            return;
        };
        self.restoring = true;
        self.start(ctx, Task::Restore(previous));
        self.active = None;
    }

    fn start(&mut self, ctx: &Context, task: Task) {
        if self.worker.is_some() {
            return;
        }
        self.error.clear();
        self.notice = None;
        let (send, recv) = mpsc::channel();
        self.worker = Some(recv);
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("vetrune-network-mode".into())
            .spawn(move || {
                let result = execute(task);
                let _ = send.send(result);
                ctx.request_repaint();
            })
            .ok();
    }
    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.worker else { return };
        let result = match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(tr("network_modes.failed").to_owned()))
            }
        };
        let Some(result) = result else { return };
        self.worker = None;
        match result {
            Ok(Reply::Lists {
                connections,
                vpns,
                printers,
                places,
            }) => {
                self.connections = connections;
                self.vpns = vpns;
                self.printers = printers;
                self.places = places;
            }
            Ok(Reply::Incomplete(previous, error)) => {
                self.previous = Some(previous);
                self.restoring = true;
                self.requested = None;
                self.error = error;
            }
            Ok(Reply::Applied(previous)) => {
                self.previous = Some(previous);
                self.active = self.requested.take();
                self.notice = Some(tr("network_modes.applied").to_owned());
            }
            Ok(Reply::Done) => {
                if self.restoring {
                    self.previous = None;
                    self.restoring = false;
                }
                self.notice = Some(tr("network_modes.restored").to_owned());
            }
            Err(error) => {
                if !self.restoring && self.requested.is_some() {
                    self.active = None;
                    self.requested = None;
                    self.previous = None;
                }
                self.error = error;
            }
        }
    }

    fn combo(ui: &mut Ui, id: &str, current: &mut Option<String>, values: &[String]) {
        let selected = current
            .as_deref()
            .unwrap_or_else(|| tr("network_modes.none"));
        ComboBox::from_id_salt(id)
            .selected_text(selected)
            .width(ui.available_width().clamp(90., 195.))
            .show_ui(ui, |ui| {
                ui.selectable_value(current, None, tr("network_modes.none"));
                for value in values {
                    ui.selectable_value(current, Some(value.clone()), value);
                }
            });
    }

    /// Draw the compact mode card used by the panel or Settings.
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let before = self.active;
        self.poll();
        if !self.visible {
            self.visible = true;
            self.start(ui.ctx(), Task::Refresh);
        }
        let busy = self.worker.is_some();
        let can_edit = self.active.is_none() && self.previous.is_none() && !busy;
        ui.strong(tr("network_modes.title"));
        ui.label(tr("network_modes.hint"));
        let old_mode = self.mode;
        ui.add_enabled_ui(can_edit, |ui| {
            ui.horizontal_wrapped(|ui| {
                for mode in Mode::ALL {
                    ui.selectable_value(&mut self.mode, mode, tr(mode.key()));
                }
            });
        });
        if self.active.is_none() && !busy && self.mode != old_mode {
            self.draft = self.config.profile(self.mode).clone();
        }
        let place_choices = self.places.clone();
        let mut open_place = None;
        let profile = &mut self.draft;
        // Migrate older profiles that stored the display name to the stable
        // bookmark id as soon as the cached bookmark list is available.
        for value in &mut profile.places {
            if let Some(bookmark) = place_choices
                .iter()
                .find(|bookmark| bookmark.id == *value || bookmark.name == *value)
            {
                *value = bookmark.id.clone();
            }
        }
        profile.places.sort_unstable();
        profile.places.dedup();
        ui.add_enabled_ui(can_edit, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("network_modes.connection"));
                Self::combo(
                    ui,
                    "network-mode-connection",
                    &mut profile.connection,
                    &self.connections,
                );
            });
            ui.horizontal(|ui| {
                ui.label(tr("network_modes.vpn"));
                Self::combo(ui, "network-mode-vpn", &mut profile.vpn, &self.vpns);
            });
            ui.horizontal(|ui| {
                ui.label(tr("network_modes.printer"));
                Self::combo(
                    ui,
                    "network-mode-printer",
                    &mut profile.printer,
                    &self.printers,
                );
            });
            ui.label(tr("network_modes.places"));
            if place_choices.is_empty() {
                ui.weak(tr("network_modes.places_empty"));
            } else {
                for bookmark in &place_choices {
                    let mut selected = profile
                        .places
                        .iter()
                        .any(|value| value == &bookmark.id || value == &bookmark.name);
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut selected, &bookmark.name).changed() {
                            if selected {
                                profile.places.retain(|value| value != &bookmark.name);
                                if !profile.places.iter().any(|value| value == &bookmark.id) {
                                    profile.places.push(bookmark.id.clone());
                                }
                            } else {
                                profile.places.retain(|value| {
                                    value != &bookmark.id && value != &bookmark.name
                                });
                            }
                        }
                        if bookmark.mounted {
                            ui.weak(tr("network_modes.place_connected"));
                        }
                        if ui
                            .add(vetrune_ui::action(tr("network_modes.place_open")))
                            .clicked()
                        {
                            open_place = Some(bookmark.id.clone());
                        }
                    });
                }
            }
            ui.label(tr("network_modes.places_note"));
            ui.label(tr("network_modes.proxy"));
            let mut proxy_url = profile
                .proxy
                .as_ref()
                .filter(|proxy| proxy.manual)
                .map(|proxy| proxy.http.clone())
                .unwrap_or_default();
            if ui
                .add(TextEdit::singleline(&mut proxy_url).hint_text(tr("network_modes.proxy_hint")))
                .changed()
            {
                profile.proxy = if proxy_url.trim().is_empty() {
                    None
                } else {
                    Some(Proxy {
                        manual: true,
                        http: proxy_url.clone(),
                        https: proxy_url,
                        ..Proxy::default()
                    })
                };
            }
        });
        if self.active.is_some() {
            for bookmark in place_choices
                .iter()
                .filter(|b| profile.places.contains(&b.id))
            {
                if ui
                    .add_enabled(
                        !busy,
                        vetrune_ui::action(format!(
                            "{} · {}",
                            tr("network_modes.place_open"),
                            bookmark.name
                        )),
                    )
                    .clicked()
                {
                    open_place = Some(bookmark.id.clone());
                }
            }
            for (key, value) in [
                ("network_modes.connection", &profile.connection),
                ("network_modes.vpn", &profile.vpn),
                ("network_modes.printer", &profile.printer),
            ] {
                if let Some(value) = value {
                    ui.label(format!("✓ {} · {}", tr(key), value));
                }
            }
            if profile.proxy.is_some() {
                ui.label(format!("✓ {}", tr("network_modes.proxy")));
            }
        }
        if busy {
            ui.label(tr("network_modes.working"));
        }
        if let Some(id) = open_place {
            if let Err(error) = crate::places::open_network_mode_bookmark(&id) {
                self.error = error.to_string();
            }
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        if let Some(notice) = &self.notice {
            ui.label(notice);
        }
        ui.horizontal_wrapped(|ui| {
            if self.restoring {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    tr("network_modes.restore_pending"),
                );
                if ui
                    .add_enabled(!busy, vetrune_ui::action(tr("network_modes.retry_restore")))
                    .clicked()
                {
                    if let Some(previous) = self.previous.clone() {
                        self.start(ui.ctx(), Task::Restore(previous));
                    }
                }
            } else if self.active.is_some() {
                ui.colored_label(Color32::from_rgb(32, 140, 84), tr("network_modes.running"));
                if ui
                    .add_enabled(
                        !busy,
                        crate::theme::palette().destructive_action(tr("network_modes.stop")),
                    )
                    .clicked()
                {
                    self.stop(ui.ctx());
                }
            } else if ui
                .add_enabled(
                    !busy,
                    crate::theme::palette().primary_action(tr("network_modes.start")),
                )
                .clicked()
            {
                if let Err(error) = normalize_profile(&mut self.draft) {
                    self.error = error;
                    return;
                }
                self.config.profile_mut(self.mode).clone_from(&self.draft);
                if let Err(error) = self.config.save() {
                    self.error = error;
                    return;
                }
                self.requested = Some(self.mode);
                self.start(
                    ui.ctx(),
                    Task::Apply {
                        profile: self.draft.clone(),
                    },
                );
            }
            if ui
                .add_enabled(!busy, vetrune_ui::action(tr("network_modes.refresh")))
                .clicked()
            {
                self.start(ui.ctx(), Task::Refresh);
            }
        });
        self.active != before
    }
}

fn clean(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_NAME || value.chars().any(char::is_control) {
        None
    } else {
        Some(value.to_owned())
    }
}

fn normalize_profile(profile: &mut Profile) -> Result<(), String> {
    if let Some(proxy) = profile.proxy.take() {
        profile.proxy = Some(proxy.normalized().map_err(|key| tr(key).to_owned())?);
    }
    profile.connection = profile.connection.as_deref().and_then(clean);
    profile.vpn = profile.vpn.as_deref().and_then(clean);
    profile.printer = profile.printer.as_deref().and_then(clean);
    profile.places.retain(|place| clean(place).is_some());
    Ok(())
}

fn default_printer() -> Option<String> {
    device_cmd::run("lpstat", &["-d"], None, 8)
        .ok()
        .and_then(|text| {
            text.trim()
                .strip_prefix("system default destination: ")
                .and_then(clean)
        })
}

fn active_connections() -> Result<Vec<(String, bool)>, String> {
    let text = device_cmd::run(
        "nmcli",
        &[
            "-t",
            "-e",
            "no",
            "-f",
            "NAME,TYPE",
            "connection",
            "show",
            "--active",
        ],
        None,
        8,
    )?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let (name, kind) = line.rsplit_once(':')?;
            Some((clean(name)?, vpn_kind(kind)))
        })
        .collect())
}
fn command_ok(program: &str, args: &[String]) -> Result<(), String> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    device_cmd::run(program, &refs, None, 20).map(|_| ())
}
fn apply_proxy(proxy: Option<&Proxy>) -> Result<(), String> {
    let Some(proxy) = proxy else { return Ok(()) };
    let proxy = proxy.clone();
    let proxy = proxy.normalized().map_err(|key| tr(key).to_owned())?;
    let data =
        serde_json::to_vec_pretty(&proxy).map_err(|_| tr("network_modes.save_error").to_owned())?;
    preferences::write(crate::session_proxy::FILE, &data)
        .map_err(|_| tr("network_modes.save_error"))?;
    if !proxy.publish() {
        return Err(tr("network_modes.proxy_error").into());
    }
    Ok(())
}
fn apply_printer(printer: Option<&str>) -> Result<(), String> {
    let Some(printer) = printer.and_then(clean) else {
        return Ok(());
    };
    command_ok("lpoptions", &["-d".into(), printer])
}

fn vpn_kind(kind: &str) -> bool {
    let kind = kind.to_ascii_lowercase();
    kind == "vpn" || kind.contains("wireguard")
}

fn restore_snapshot(snapshot: &Snapshot) -> Result<(), String> {
    let mut errors = Vec::new();
    if !snapshot.activated.is_empty() || !snapshot.displaced.is_empty() {
        let current = active_connections()?;
        let active = |name: &String| current.iter().any(|(old, _)| old == name);
        for name in snapshot.activated.iter().rev().filter(|n| active(n)) {
            if let Err(e) = command_ok(
                "nmcli",
                &[
                    "connection".into(),
                    "down".into(),
                    "id".into(),
                    name.clone(),
                ],
            ) {
                errors.push(e)
            }
        }
        for name in snapshot.displaced.iter().filter(|n| !active(n)) {
            if let Err(e) = command_ok(
                "nmcli",
                &["connection".into(), "up".into(), "id".into(), name.clone()],
            ) {
                errors.push(e)
            }
        }
    }
    // A manual change made during the session wins over this profile.
    if snapshot.installed_proxy.is_some()
        && Proxy::load() == snapshot.installed_proxy
        && let Err(e) = apply_proxy(Some(&snapshot.proxy))
    {
        errors.push(e)
    }
    if snapshot.installed_printer.is_some()
        && default_printer() == snapshot.installed_printer
        && let Err(e) = apply_printer(snapshot.printer.as_deref())
    {
        errors.push(e)
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn execute(task: Task) -> Result<Reply, String> {
    match task {
        Task::Refresh => {
            let text = device_cmd::run(
                "nmcli",
                &["-t", "-e", "no", "-f", "NAME,TYPE", "connection", "show"],
                None,
                8,
            )
            .unwrap_or_default();
            let mut connections = Vec::new();
            let mut vpns = Vec::new();
            for line in text.lines() {
                let Some((name, kind)) = line.rsplit_once(':') else {
                    continue;
                };
                let Some(name) = clean(name) else {
                    continue;
                };
                if vpn_kind(kind) {
                    vpns.push(name)
                } else {
                    connections.push(name)
                }
            }
            connections.sort_unstable_by_key(|value| value.to_lowercase());
            vpns.sort_unstable_by_key(|value| value.to_lowercase());
            let printers = device_cmd::run("lpstat", &["-p"], None, 8)
                .map(|text| {
                    text.lines()
                        .filter_map(|line| line.strip_prefix("printer "))
                        .filter_map(|line| line.split_whitespace().next())
                        .filter_map(clean)
                        .collect()
                })
                .unwrap_or_default();
            Ok(Reply::Lists {
                connections,
                vpns,
                printers,
                places: crate::places::network_mode_bookmarks(),
            })
        }
        Task::Apply { profile } => {
            let mut profile = profile;
            normalize_profile(&mut profile)?;
            let mut previous = Snapshot {
                proxy: Proxy::load().unwrap_or_default(),
                ..Default::default()
            };
            if profile.printer.is_some() {
                previous.printer = default_printer();
                if previous.printer.is_none() {
                    return Err(tr("network_modes.no_default").into());
                }
            }
            let networks = profile.connection.is_some() || profile.vpn.is_some();
            if networks {
                previous.active = active_connections()?;
            }
            let result = (|| -> Result<(), String> {
                for name in [profile.connection.as_ref(), profile.vpn.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    if !active_connections()?
                        .iter()
                        .any(|(active, _)| active == name)
                    {
                        let applied = command_ok(
                            "nmcli",
                            &["connection".into(), "up".into(), "id".into(), name.clone()],
                        );
                        let now = active_connections()?;
                        if !previous.active.iter().any(|(a, _)| a == name)
                            && now.iter().any(|(a, _)| a == name)
                        {
                            previous.activated.push(name.clone());
                        }
                        previous.displaced = previous
                            .active
                            .iter()
                            .filter(|(a, _)| !now.iter().any(|(b, _)| a == b))
                            .map(|(n, _)| n.clone())
                            .collect();
                        applied?;
                        if !now.iter().any(|(n, _)| n == name) {
                            return Err(tr("network_modes.failed").into());
                        }
                    }
                }
                previous.installed_proxy = profile.proxy.clone();
                apply_proxy(profile.proxy.as_ref())?;
                previous.installed_printer = profile.printer.clone();
                apply_printer(profile.printer.as_deref())
            })();
            if let Err(error) = result {
                return match restore_snapshot(&previous) {
                    Ok(()) => Err(error),
                    Err(rollback) => {
                        Ok(Reply::Incomplete(previous, format!("{error}\n{rollback}")))
                    }
                };
            }
            Ok(Reply::Applied(previous))
        }
        Task::Restore(previous) => {
            restore_snapshot(&previous)?;
            Ok(Reply::Done)
        }
    }
}
