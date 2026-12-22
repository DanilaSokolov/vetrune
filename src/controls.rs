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
            Self::Volume => "Volume",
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
    fn is_radio(self) -> bool {
        matches!(self, Self::Wifi | Self::Bluetooth)
    }
    fn read(self) -> Request {
        if self.is_radio() {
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
    join: Option<(String, String, zeroize::Zeroizing<String>)>,
}
#[derive(Default)]
pub struct Controls([Panel; 4]);

impl Controls {
    pub fn hide(&mut self, k: Kind) {
        self.0[k as usize].visible = false;
        self.0[k as usize].join = None;
    }
    pub fn show(&mut self, ui: &mut Ui, k: Kind, compact: bool) {
        ui.push_id(k, |ui| self.0[k as usize].render(ui, k, compact));
    }
}
impl Panel {
    fn start(&mut self, ctx: &Context, k: Kind, req: Request) {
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
                Request::Level(a) => levels::run(k == Kind::Volume, a).map(State::Level),
                Request::Radio(a) => radios::run(k == Kind::Bluetooth, a).map(State::Radio),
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
            self.start(ui.ctx(), k, k.read());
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
                } else if ui.button(tr("Refresh")).clicked() {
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
                ui.label(if level.device == "default-sink" {
                    tr("Default output")
                } else {
                    &level.device
                });
                ui.spacing_mut().slider_width = ui.available_width() - 68.;
                let slider = ui.add(
                    Slider::new(
                        &mut level.percent,
                        if k == Kind::Brightness {
                            1..=100
                        } else {
                            0..=100
                        },
                    )
                    .suffix("%")
                    .trailing_fill(true),
                );
                if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                    request = Some(Request::Level(levels::Action::Set(level.percent)));
                }
                if k == Kind::Volume {
                    let mut muted = level.muted;
                    if theme::palette().toggle(ui, 1., tr("Mute"), &mut muted).changed() {
                        request = Some(Request::Level(levels::Action::Mute(muted)));
                    }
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
                        ui.strong(tr(if k == Kind::Wifi {
                            "Networks"
                        } else {
                            "Devices"
                        }));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(tr("Scan")).clicked() {
                                request = Some(Request::Radio(radios::Action::Scan));
                            }
                        });
                    });
                }
                if radio.enabled && !has_networks {
                    ui.label(tr("No devices found. Try scanning."));
                }
                if radio.enabled
                    && let Some((id, name, secret)) = &mut self.join
                {
                    ui.add(Label::new(name.as_str()).truncate());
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
                            .add_enabled(!secret.is_empty(), theme::palette().primary(tr("Join network")))
                            .clicked()
                            || (!secret.is_empty()
                                && field.lost_focus()
                                && ui.input(|i| i.key_pressed(Key::Enter)));
                        if submit {
                            request = Some(Request::Radio(radios::Action::Join(
                                id.clone(),
                                std::mem::take(secret),
                            )));
                        }
                        if ui.button(tr("Use saved password")).clicked() {
                            request = Some(Request::Radio(radios::Action::Connect(id.clone())));
                        }
                        cancel = ui.button(tr("Cancel")).clicked();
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
                            .filter(|entry| {
                                radio.enabled
                                    || (k == Kind::Wifi && entry.id.starts_with("vpn:"))
                            })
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
                                        ui.set_width((ui.available_width() - 115.).max(110.));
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
                                        if k == Kind::Bluetooth && e.detail == "Discovered" {
                                            ui.weak(tr("Not paired"));
                                            return;
                                        }
                                        if ui
                                            .button(tr(if e.connected {
                                                "Disconnect"
                                            } else {
                                                "Connect"
                                            }))
                                            .clicked()
                                        {
                                            let requires_password = k == Kind::Wifi
                                                && !e.connected
                                                && e.detail.starts_with("Signal ")
                                                && !e.detail.ends_with("Open network");
                                            if requires_password {
                                                self.join = Some((
                                                    e.id.clone(),
                                                    e.name.clone(),
                                                    Default::default(),
                                                ));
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
            self.start(ui.ctx(), k, action);
        }
    }
}
