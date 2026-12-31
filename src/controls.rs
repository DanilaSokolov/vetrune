//! Shared controls for the menu bar popovers and Settings. No polling while idle.
use crate::{i18n::tr, levels, radios, theme};
use eframe::egui::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Wifi,
    Bluetooth,
    Brightness,
    Volume,
}
pub const ALL: [Kind; 4] = [Kind::Wifi, Kind::Bluetooth, Kind::Brightness, Kind::Volume];
impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::Brightness => "Brightness",
            Self::Volume => "device.sound",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Bluetooth => "bluetooth",
            Self::Brightness => "brightness",
            Self::Volume => "volume",
        }
    }
    fn read(self) -> Request {
        if self == Self::Wifi {
            Request::Radio(radios::Action::Refresh)
        } else {
            Request::Level(levels::Action::Read)
        }
    }
}
enum Request {
    Radio(radios::Action),
    Level(levels::Action),
}
enum State {
    Radio(radios::Radio),
    Level(levels::Level),
}
#[derive(Default)]
struct Panel {
    state: Option<State>,
    worker: Option<Receiver<Result<State, String>>>,
    visible: bool,
    error: String,
    join: Option<JoinForm>,
}

#[derive(Default)]
struct JoinForm {
    network_id: Option<String>,
    name: String,
    secret: zeroize::Zeroizing<String>,
}
#[derive(Default)]
pub struct Controls {
    wifi: Panel,
    brightness: Panel,
    #[cfg(target_os = "linux")]
    bluetooth: crate::bluetooth::Bluetooth,
    mixer: crate::mixer::Mixer,
}

impl Controls {
    pub fn hide(&mut self, k: Kind) {
        let panel = match k {
            Kind::Volume => return self.mixer.hide(),
            Kind::Bluetooth => {
                #[cfg(target_os = "linux")]
                self.bluetooth.hide();
                return;
            }
            Kind::Wifi => &mut self.wifi,
            Kind::Brightness => &mut self.brightness,
        };
        panel.visible = false;
        panel.join = None;
    }
    pub fn show(&mut self, ui: &mut Ui, k: Kind, compact: bool) {
        ui.push_id(k, |ui| match k {
            Kind::Volume => self.mixer.show(ui, compact),
            Kind::Bluetooth => {
                #[cfg(target_os = "linux")]
                self.bluetooth.show(ui, compact);
                #[cfg(not(target_os = "linux"))]
                ui.label(tr("device.linux"));
            }
            Kind::Wifi => self.wifi.render(ui, k, compact),
            Kind::Brightness => self.brightness.render(ui, k, compact),
        });
    }
}
impl Panel {
    fn start(&mut self, ctx: &Context, req: Request) {
        if self.worker.is_some() {
            return;
        }
        self.error.clear();
        self.join = None;
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = match req {
                Request::Level(a) => levels::run(false, a).map(State::Level),
                Request::Radio(a) => radios::run(false, a).map(State::Radio),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn render(&mut self, ui: &mut Ui, k: Kind, compact: bool) {
        if let Some(rx) = &self.worker {
            match rx.try_recv() {
                Ok(Ok(value)) => {
                    self.state = Some(value);
                    self.worker = None;
                }
                Ok(Err(reason)) => {
                    self.error = reason;
                    self.worker = None;
                    self.state = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.error = "Device unavailable".into();
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if !self.visible {
            self.visible = true;
            self.start(ui.ctx(), k.read());
        }
        let busy = self.worker.is_some();
        let mut request = None;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
            ui.painter().circle_filled(
                r.center(),
                17.,
                if self.state.is_some() {
                    theme::accent()
                } else {
                    Color32::from_gray(153)
                },
            );
            crate::glyph::draw(ui.painter(), r.center(), 22., k.icon(), Color32::WHITE);
            match &self.state {
                Some(State::Level(level)) => {
                    ui.strong(format!("{}%", level.percent));
                }
                Some(State::Radio(radio)) => {
                    let mut enabled = radio.enabled;
                    if ui
                        .add_enabled(
                            !busy,
                            Checkbox::new(
                                &mut enabled,
                                tr(if radio.enabled { "On" } else { "Off" }),
                            ),
                        )
                        .changed()
                    {
                        request = Some(Request::Radio(radios::Action::Power(enabled)));
                    }
                }
                None => {
                    ui.strong(tr(if busy { "Checking…" } else { "Unavailable" }));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if busy {
                    ui.spinner();
                } else if ui.add(vetrune_ui::action(tr("Refresh"))).clicked() {
                    request = Some(k.read());
                }
            });
        });
        ui.add_space(8.);
        if !self.error.is_empty() {
            if std::path::Path::new("/.dockerenv").exists() {
                ui.label(tr(
                    "The container has no access to this device. Use a native Linux session.",
                ));
            } else {
                ui.label(tr(&self.error));
            }
        }
        ui.add_enabled_ui(!busy, |ui| match &mut self.state {
            Some(State::Level(level)) => {
                ui.label(&level.device);
                ui.spacing_mut().slider_width = ui.available_width() - 68.;
                let slider = ui.add(
                    Slider::new(&mut level.percent, 1..=100)
                        .suffix("%")
                        .trailing_fill(true),
                );
                if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                    request = Some(Request::Level(levels::Action::Set(level.percent)));
                }
            }
            Some(State::Radio(radio)) => {
                let has_networks = radio
                    .entries
                    .iter()
                    .any(|entry| !entry.id.starts_with("vpn:"));
                ui.separator();
                if radio.enabled {
                    ui.horizontal(|ui| {
                        ui.strong(tr("Networks"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(vetrune_ui::action(tr("Scan"))).clicked() {
                                request = Some(Request::Radio(radios::Action::Scan));
                            }
                            if !compact
                                && self.join.is_none()
                                && ui.add(vetrune_ui::action(tr("network.hidden"))).clicked()
                            {
                                self.join = Some(JoinForm::default());
                            }
                        });
                    });
                }
                if radio.enabled && !has_networks {
                    ui.label(tr("No devices found. Try scanning."));
                }
                if radio.enabled
                    && let Some(JoinForm {
                        network_id,
                        name,
                        secret,
                    }) = &mut self.join
                {
                    if network_id.is_some() {
                        ui.add(Label::new(name.as_str()).truncate());
                    } else {
                        ui.add(
                            TextEdit::singleline(name)
                                .hint_text("SSID")
                                .char_limit(32)
                                .desired_width(f32::INFINITY),
                        );
                        ui.small(tr("network.hidden_hint"));
                    }
                    let ready = if network_id.is_some() {
                        !secret.is_empty()
                    } else {
                        !name.is_empty() && name.len() <= 32
                    };
                    let field = ui.add(
                        TextEdit::singleline(&mut **secret)
                            .password(true)
                            .hint_text(tr("Wi-Fi password"))
                            .char_limit(128)
                            .desired_width(f32::INFINITY),
                    );
                    let mut cancel = false;
                    ui.horizontal_wrapped(|ui| {
                        let submit = ui
                            .add_enabled(ready, theme::palette().primary_action(tr("Join network")))
                            .clicked()
                            || (ready
                                && field.lost_focus()
                                && ui.input(|i| i.key_pressed(Key::Enter)));
                        if submit {
                            request = Some(Request::Radio(match network_id {
                                Some(id) => {
                                    radios::Action::Join(id.clone(), std::mem::take(secret))
                                }
                                None => {
                                    radios::Action::JoinHidden(name.clone(), std::mem::take(secret))
                                }
                            }));
                        }
                        if let Some(id) = network_id
                            && ui
                                .add(vetrune_ui::action(tr("Use saved password")))
                                .clicked()
                        {
                            request = Some(Request::Radio(radios::Action::Connect(id.clone())));
                        }
                        cancel = ui.add(vetrune_ui::action(tr("Cancel"))).clicked();
                    });
                    if cancel {
                        self.join = None;
                    }
                    return;
                }
                ScrollArea::vertical()
                    .max_height(if compact { 250. } else { 290. })
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let mut vpn_heading = false;
                        for e in radio
                            .entries
                            .iter()
                            .filter(|entry| radio.enabled || entry.id.starts_with("vpn:"))
                        {
                            if e.id.starts_with("vpn:") && !vpn_heading {
                                if radio.enabled {
                                    ui.separator();
                                }
                                ui.strong(tr("VPN connections"));
                                vpn_heading = true;
                            }
                            ui.push_id(&e.id, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        let scale = vetrune_ui::ActionButton::scale(ui);
                                        ui.set_width(
                                            (ui.available_width() - 118. * scale).max(110.),
                                        );
                                        ui.add(
                                            Label::new(RichText::new(&e.name).strong()).truncate(),
                                        )
                                        .on_hover_text(&e.name);
                                        ui.add(
                                            Label::new(
                                                RichText::new(
                                                    tr(&e.detail)
                                                        .replace(
                                                            "Signal ",
                                                            &format!("{} ", tr("Signal")),
                                                        )
                                                        .replace("Open network", tr("Open network"))
                                                        .replace(
                                                            "Secured network",
                                                            tr("Secured network"),
                                                        ),
                                                )
                                                .small(),
                                            )
                                            .truncate(),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(vetrune_ui::action(tr(if e.connected {
                                                "Disconnect"
                                            } else {
                                                "Connect"
                                            })))
                                            .clicked()
                                        {
                                            let requires_password = !e.connected
                                                && e.detail.starts_with("Signal ")
                                                && !e.detail.ends_with("Open network");
                                            if requires_password {
                                                self.join = Some(JoinForm {
                                                    network_id: Some(e.id.clone()),
                                                    name: e.name.clone(),
                                                    ..Default::default()
                                                });
                                                return;
                                            }
                                            request = Some(Request::Radio(if e.connected {
                                                radios::Action::Disconnect(e.id.clone())
                                            } else {
                                                radios::Action::Connect(e.id.clone())
                                            }));
                                        }
                                    });
                                });
                                ui.separator();
                            });
                        }
                    });
            }
            _ => {}
        });
        if let Some(action) = request {
            self.start(ui.ctx(), action);
        }
    }
}
