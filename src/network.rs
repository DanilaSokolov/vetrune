//! NetworkManager profile editor. One request at a time, using UUIDs for all actions.
use crate::{device_cmd, i18n::tr};
use eframe::egui::*;
use std::sync::mpsc::{self, Receiver};

pub enum Shortcut {
    Wifi,
    Vpn,
    Proxy,
}

struct Device {
    name: String,
    kind: String,
    state: String,
    connection: String,
    access_point: Option<(String, u8)>,
}

#[derive(Clone, PartialEq)]
struct Profile {
    name: String,
    uuid: String,
    wifi: bool,
    active: bool,
}

#[derive(Clone, PartialEq)]
struct Family {
    method: String,
    address: String,
    gateway: String,
    dns: String,
    routes: String,
}

impl Default for Family {
    fn default() -> Self {
        Self {
            method: "auto".into(),
            address: String::new(),
            gateway: String::new(),
            dns: String::new(),
            routes: String::new(),
        }
    }
}

#[derive(Clone, PartialEq)]
struct Form {
    name: String,
    iface: String,
    ip: [Family; 2],
    autoconnect: bool,
}

#[derive(Default)]
enum Page {
    #[default]
    List,
    Delete(Profile),
    Editor {
        existing: Option<(Profile, Form)>,
        form: Form,
    },
}

#[derive(Default)]
struct Snapshot {
    devices: Vec<Device>,
    connectivity: String,
    check_error: Option<String>,
    profiles: Vec<Profile>,
}

impl Snapshot {
    fn summary(&self, ui: &mut Ui, busy: bool) {
        let (title, help) = match self.connectivity.as_str() {
            "full" => ("network.online", None),
            "portal" => ("network.portal", Some("network.portal_hint")),
            "limited" => ("network.limited", Some("network.limited_hint")),
            "none" => ("network.offline", Some("network.offline_hint")),
            "" if busy => ("network.loading", None),
            _ => ("network.unknown", Some("network.unknown_hint")),
        };
        ui.heading(tr(title));
        for d in self
            .devices
            .iter()
            .filter(|d| d.state.starts_with("connected"))
        {
            let kind = if wifi(&d.kind) { "Wi-Fi" } else { "Ethernet" };
            let name = d
                .access_point
                .as_ref()
                .map(|(ssid, _)| ssid.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&d.connection);
            ui.horizontal_wrapped(|ui| {
                ui.strong(kind);
                if !name.is_empty() && name != "--" {
                    ui.label(name);
                }
                if let Some((_, percent)) = &d.access_point {
                    ui.weak(format!("{} {percent}%", tr("network.signal")));
                }
            });
        }
        if let Some(help) = help {
            ui.label(tr(help));
        }
        if let Some(error) = &self.check_error {
            ui.collapsing(tr("network.details"), |ui| {
                ui.label(error);
            });
        }
        ui.add_space(8.);
    }
}

enum Request {
    Refresh,
    Check,
    Toggle(Profile),
    Delete(Profile),
    Read(Profile),
    Save(Option<(Profile, Form)>, Form),
}
enum Response {
    List(Snapshot, bool),
    Editor(Profile, Form),
}

#[derive(Default)]
pub struct Network {
    visible: bool,
    #[cfg(target_os = "linux")]
    events: Option<async_channel::Receiver<()>>,
    page: Page,
    snapshot: Snapshot,
    worker: Option<Receiver<Result<Response, String>>>,
    error: String,
    saved: bool,
}

impl Network {
    pub fn hide(&mut self) {
        self.visible = false;
        #[cfg(target_os = "linux")]
        {
            self.events = None;
        }
        if matches!(self.page, Page::Delete(_)) {
            self.page = Page::List;
        }
    }

    fn start(&mut self, ctx: &Context, request: Request) {
        #[cfg(target_os = "linux")]
        if matches!(request, Request::Refresh | Request::Check)
            && self.events.as_ref().is_none_or(|rx| rx.is_closed())
        {
            self.events = device_cmd::subscribe(ctx.clone(), "nmcli", "monitor", |_| true);
        }
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.error.clear();
        self.saved = false;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(execute(request));
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ui: &mut Ui, scale: f32) -> Option<Shortcut> {
        let palette = crate::theme::palette();
        let action = |key: &str| vetrune_ui::action(tr(key));
        let primary = |key: &str| palette.primary_action(tr(key));
        ui.spacing_mut().item_spacing.y = 6. * scale;
        let mut shortcut = None;
        #[cfg(target_os = "linux")]
        if !self.visible && self.worker.is_some() && matches!(self.page, Page::List) {
            self.events = device_cmd::subscribe(ui.ctx().clone(), "nmcli", "monitor", |_| true);
        }
        if !self.visible && self.worker.is_none() && matches!(self.page, Page::List) {
            self.start(ui.ctx(), Request::Refresh);
        }
        self.visible = true;
        if let Some(rx) = &self.worker {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                result => {
                    self.worker = None;
                    match result.unwrap_or_else(|_| Err(tr("device.failed").into())) {
                        Ok(Response::List(snapshot, saved)) => {
                            self.page = Page::List;
                            self.snapshot = snapshot;
                            self.saved = saved;
                        }
                        Ok(Response::Editor(profile, form)) => {
                            self.page = Page::Editor {
                                existing: Some((profile, form.clone())),
                                form,
                            };
                        }
                        Err(err) => self.error = err,
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        if self.worker.is_none()
            && matches!(self.page, Page::List)
            && self
                .events
                .as_ref()
                .is_some_and(|events| events.try_recv().is_ok())
        {
            self.start(ui.ctx(), Request::Refresh);
        }
        let busy = self.worker.is_some();
        let mut request = None;
        let mut next = None;
        if matches!(self.page, Page::List) {
            ui.horizontal_wrapped(|ui| {
                for (label, target) in [
                    ("Wi-Fi", Shortcut::Wifi),
                    ("VPN", Shortcut::Vpn),
                    ("proxy.title", Shortcut::Proxy),
                ] {
                    if ui.add(action(label)).clicked() {
                        shortcut = Some(target);
                    }
                }
            });
            ui.add_space(10.);
            if self.error.is_empty() {
                self.snapshot.summary(ui, busy);
            } else {
                ui.strong(tr("network.failed"));
                ui.collapsing(tr("network.details"), |ui| {
                    ui.label(&self.error);
                });
            }
            ui.horizontal_wrapped(|ui| {
                let title = if self.error.is_empty() {
                    "network.check"
                } else {
                    "Retry"
                };
                if ui.add_enabled(!busy, primary(title)).clicked() {
                    request = Some(Request::Check);
                }
                if ui.add_enabled(!busy, action("Refresh")).clicked() {
                    request = Some(Request::Refresh);
                }
            });
            ui.add_space(6.);
            ui.separator();
        } else if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        if self.saved {
            ui.label(tr("network.saved"));
        }
        if busy {
            ui.spinner();
        }
        let enabled = !busy && (!matches!(self.page, Page::List) || self.error.is_empty());
        ui.add_enabled_ui(enabled, |ui| {
            let mut cancel = false;
            match &mut self.page {
                Page::List => {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(action("network.add_ethernet")).clicked() {
                            let iface = self
                                .snapshot
                                .devices
                                .iter()
                                .find(|d| !wifi(&d.kind))
                                .map(|d| d.name.clone())
                                .unwrap_or_default();
                            next = Some(Page::Editor {
                                existing: None,
                                form: Form {
                                    name: String::new(),
                                    iface,
                                    ip: Default::default(),
                                    autoconnect: true,
                                },
                            });
                        }
                    });
                    ui.add_space(10.);
                    ui.collapsing(tr("network.devices"), |ui| {
                        for Device {
                            name,
                            kind,
                            state,
                            connection,
                            ..
                        } in &self.snapshot.devices
                        {
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(name);
                                ui.label(if wifi(kind) { "Wi-Fi" } else { "Ethernet" });
                                let key = format!("network.state.{state}");
                                ui.weak(
                                    tr(&key).strip_prefix("network.state.").unwrap_or(tr(&key)),
                                );
                            });
                            if !connection.is_empty() {
                                ui.add(Label::new(connection).truncate());
                            }
                        }
                    });
                    ui.add_space(10.);
                    ui.strong(tr("network.profiles"));
                    if self.snapshot.profiles.is_empty() && enabled {
                        ui.weak(tr("network.none"));
                    }
                    for p in &self.snapshot.profiles {
                        ui.push_id(&p.uuid, |ui| {
                            ui.separator();
                            let duplicate = self
                                .snapshot
                                .profiles
                                .iter()
                                .any(|other| other.uuid != p.uuid && other.name == p.name);
                            let label = if duplicate {
                                format!("{} · {}", p.name, &p.uuid[..8])
                            } else {
                                p.name.clone()
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.weak(if p.wifi { "Wi-Fi" } else { "Ethernet" });
                                ui.add(Label::new(RichText::new(label).strong()).truncate())
                                    .on_hover_text(&p.uuid);
                            });
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add(action(if p.active { "Disconnect" } else { "Connect" }))
                                    .clicked()
                                {
                                    request = Some(Request::Toggle(p.clone()));
                                }
                                if ui.add(action("network.edit")).clicked() {
                                    request = Some(Request::Read(p.clone()));
                                }
                                if ui
                                    .add_enabled(!p.active, action("network.forget"))
                                    .clicked()
                                {
                                    next = Some(Page::Delete(p.clone()));
                                }
                            });
                        });
                    }
                }
                Page::Delete(p) => {
                    ui.strong(tr("network.forget_question"));
                    ui.label(&p.name);
                    ui.weak(&p.uuid);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(palette.destructive_action(tr("network.forget")))
                            .clicked()
                        {
                            request = Some(Request::Delete(p.clone()));
                        }
                        cancel = ui.add(action("Cancel")).clicked();
                    });
                }
                Page::Editor { existing, form } => {
                    ui.strong(tr(if existing.is_some() {
                        "network.edit"
                    } else {
                        "network.add_ethernet"
                    }));
                    fields(ui, form, existing.is_none());
                    let valid = valid_name(&form.name)
                        && (existing.is_some() || valid_name(&form.iface))
                        && form
                            .ip
                            .iter()
                            .all(|f| f.method != "manual" || !f.address.trim().is_empty())
                        && existing.as_ref().is_none_or(|(_, old)| old != form);
                    ui.horizontal_wrapped(|ui| {
                        let title = if existing.is_some() {
                            "network.save"
                        } else {
                            "network.create"
                        };
                        if ui.add_enabled(valid, primary(title)).clicked() {
                            request = Some(Request::Save(existing.clone(), form.clone()));
                        }
                        cancel = ui.add(action("Cancel")).clicked();
                    });
                }
            }
            if cancel {
                request = Some(Request::Refresh);
                next = Some(Page::List);
            }
        });
        if let Some(page) = next {
            self.page = page;
            self.saved = false;
            self.error.clear();
        }
        if let Some(req) = request {
            self.start(ui.ctx(), req);
        }
        shortcut
    }
}

fn fields(ui: &mut Ui, form: &mut Form, create: bool) {
    let width = (ui.available_width() - 148.).max(95.);
    let row = |ui: &mut Ui, title: &str, value: &mut String, hint: &str| {
        ui.label(tr(title));
        ui.add(
            TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(width)
                .char_limit(4096),
        );
        ui.end_row();
    };
    Grid::new("network-fields")
        .num_columns(2)
        .spacing([8., 6.])
        .show(ui, |ui| {
            row(ui, "network.name", &mut form.name, "LAN");
            if create {
                row(ui, "network.interface", &mut form.iface, "enp1s0");
            }
        });
    ui.checkbox(&mut form.autoconnect, tr("network.autoconnect"));
    CollapsingHeader::new(tr("network.advanced"))
        .id_salt(("network-ip", create))
        .show(ui, |ui| {
            Grid::new("ip-fields")
                .num_columns(2)
                .spacing([8., 6.])
                .show(ui, |ui| {
                    for (i, family) in form.ip.iter_mut().enumerate() {
                        let v4 = i == 0;
                        ui.strong(if v4 { "IPv4" } else { "IPv6" });
                        let selected = format!("network.{}", family.method);
                        ComboBox::from_id_salt(("ip-method", i))
                            .selected_text(
                                tr(&selected)
                                    .strip_prefix("network.")
                                    .unwrap_or(tr(&selected)),
                            )
                            .show_ui(ui, |ui| {
                                for mode in ["auto", "manual", "disabled"] {
                                    if ui
                                        .selectable_value(
                                            &mut family.method,
                                            mode.into(),
                                            tr(&format!("network.{mode}")),
                                        )
                                        .changed()
                                        && mode == "auto"
                                    {
                                        family.address.clear();
                                        family.gateway.clear();
                                    }
                                }
                            });
                        ui.end_row();
                        if family.method != "disabled" {
                            row(
                                ui,
                                "network.address",
                                &mut family.address,
                                if v4 {
                                    "192.168.1.20/24"
                                } else {
                                    "2001:db8::20/64"
                                },
                            );
                            row(
                                ui,
                                "network.gateway",
                                &mut family.gateway,
                                if v4 { "192.168.1.1" } else { "2001:db8::1" },
                            );
                            row(
                                ui,
                                "network.dns",
                                &mut family.dns,
                                if v4 {
                                    "1.1.1.1,8.8.8.8"
                                } else {
                                    "2606:4700:4700::1111"
                                },
                            );
                            row(
                                ui,
                                "network.routes",
                                &mut family.routes,
                                if v4 {
                                    "192.168.10.0/24 192.168.1.1 100"
                                } else {
                                    "2001:db8:1::/64 2001:db8::1 100"
                                },
                            );
                        }
                    }
                });
            ui.small(tr("network.hint"));
        });
    ui.add_space(6.);
}

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
}
fn wifi(kind: &str) -> bool {
    matches!(kind, "wifi" | "802-11-wireless")
}
fn supported(kind: &str) -> bool {
    wifi(kind) || matches!(kind, "ethernet" | "802-3-ethernet")
}
fn nm(args: &[&str]) -> Result<String, String> {
    device_cmd::run("nmcli", args, None, 12)
}
fn profiles() -> Result<Vec<Profile>, String> {
    let raw = nm(&[
        "-t",
        "-e",
        "no",
        "-f",
        "NAME,UUID,TYPE,ACTIVE",
        "connection",
        "show",
    ])?;
    Ok(raw
        .lines()
        .filter_map(|line| {
            let mut parts = line.rsplitn(4, ':');
            let (active, kind, uuid, name) =
                (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
            (supported(kind)
                && uuid.len() == 36
                && uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
            .then(|| Profile {
                name: name.into(),
                uuid: uuid.into(),
                wifi: wifi(kind),
                active: active == "yes",
            })
        })
        .collect())
}

fn read(p: &Profile) -> Result<Form, String> {
    let raw = nm(&[
        "-e",
        "no",
        "-g",
        "connection.id,connection.interface-name,connection.autoconnect,ipv4.method,ipv4.addresses,ipv4.gateway,ipv4.dns,ipv4.routes,ipv6.method,ipv6.addresses,ipv6.gateway,ipv6.dns,ipv6.routes",
        "connection",
        "show",
        "uuid",
        &p.uuid,
    ])?;
    let f: Vec<_> = raw.lines().collect();
    if f.len() != 13 || f[0] != p.name {
        return Err(tr("network.changed").into());
    }
    let family = |i: usize| Family {
        method: f[i].into(),
        address: f[i + 1].into(),
        gateway: f[i + 2].into(),
        dns: f[i + 3].into(),
        routes: f[i + 4].into(),
    };
    Ok(Form {
        name: f[0].into(),
        iface: f[1].into(),
        autoconnect: f[2] == "yes",
        ip: [family(3), family(8)],
    })
}

fn save(existing: Option<(Profile, Form)>, form: Form) -> Result<(), String> {
    let mut args: Vec<String> = vec!["connection".into()];
    let old = if let Some((p, original)) = existing {
        if read(&p)? != original {
            return Err(tr("network.changed").into());
        }
        args.extend(["modify".into(), "uuid".into(), p.uuid]);
        Some(original)
    } else {
        // One transaction so a rejected address cannot leave a live DHCP profile.
        args.extend(["add", "type", "ethernet", "ifname", form.iface.trim()].map(String::from));
        None
    };
    if old.as_ref().is_none_or(|f| f.name != form.name) {
        args.extend(["connection.id".into(), form.name.trim().into()]);
    }
    if old
        .as_ref()
        .is_none_or(|f| f.autoconnect != form.autoconnect)
    {
        args.extend([
            "connection.autoconnect".into(),
            if form.autoconnect { "yes" } else { "no" }.into(),
        ]);
    }
    for (i, f) in form.ip.iter().enumerate() {
        let previous = old.as_ref().map(|o| &o.ip[i]);
        let prefix = if i == 0 { "ipv4" } else { "ipv6" };
        let off = f.method == "disabled";
        for (key, value, original) in [
            ("method", &f.method, previous.map(|f| &f.method)),
            ("addresses", &f.address, previous.map(|f| &f.address)),
            ("gateway", &f.gateway, previous.map(|f| &f.gateway)),
            ("dns", &f.dns, previous.map(|f| &f.dns)),
            ("routes", &f.routes, previous.map(|f| &f.routes)),
        ] {
            let value = if off && key != "method" {
                ""
            } else {
                value.trim()
            };
            if value != original.map(String::as_str).unwrap_or("") {
                args.extend([format!("{prefix}.{key}"), value.into()]);
            }
        }
    }
    nm(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    Ok(())
}
fn execute(req: Request) -> Result<Response, String> {
    let mut saved = false;
    let check = matches!(req, Request::Check);
    match req {
        Request::Refresh | Request::Check => {}
        Request::Read(p) => return Ok(Response::Editor(p.clone(), read(&p)?)),
        Request::Save(old, form) => {
            save(old, form)?;
            saved = true;
        }
        Request::Toggle(p) => {
            device_cmd::run(
                "nmcli",
                &[
                    "--wait",
                    "35",
                    "connection",
                    if p.active { "down" } else { "up" },
                    "uuid",
                    &p.uuid,
                ],
                None,
                40,
            )?;
        }
        Request::Delete(p) => {
            if p.active || !profiles()?.contains(&p) {
                return Err(tr("network.changed").into());
            }
            nm(&["connection", "delete", "uuid", &p.uuid])?;
        }
    }
    let mut devices: Vec<Device> = nm(&[
        "-t",
        "-e",
        "yes",
        "-f",
        "DEVICE,TYPE,STATE,CONNECTION",
        "device",
        "status",
    ])?
    .lines()
    .filter_map(|line| {
        let mut parts = crate::radios::parse_nmcli_fields(line).into_iter();
        let (name, kind, state, connection) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        supported(&kind).then_some(Device {
            name,
            kind,
            state,
            connection,
            access_point: None,
        })
    })
    .collect();
    if devices
        .iter()
        .any(|d| wifi(&d.kind) && d.state.starts_with("connected"))
    {
        // Use cached access points only. Reading Settings must not force a scan.
        if let Ok(raw) = nm(&[
            "-t",
            "-e",
            "yes",
            "-f",
            "IN-USE,DEVICE,SSID,SIGNAL",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ]) {
            for line in raw.lines() {
                let fields = crate::radios::parse_nmcli_fields(line);
                if let [active, iface, ssid, signal] = fields.as_slice()
                    && active == "*"
                    && let Ok(percent @ 0..=100) = signal.parse::<u8>()
                    && let Some(device) = devices.iter_mut().find(|d| &d.name == iface)
                {
                    device.access_point = Some((ssid.clone(), percent));
                }
            }
        }
    }
    let mut args = vec!["-t", "networking", "connectivity"];
    if check {
        args.push("check");
    }
    let (connectivity, check_error) = match nm(&args) {
        Ok(status) => (status.trim().to_owned(), None),
        Err(error) => ("unknown".into(), Some(error)),
    };
    Ok(Response::List(
        Snapshot {
            devices,
            connectivity,
            check_error,
            profiles: profiles()?,
        },
        saved,
    ))
}
