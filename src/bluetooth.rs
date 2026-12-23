//! Bluetooth controls for Vetrune. Discovery and pairing run off the egui thread.

use eframe::egui::{self, Button, Context, RichText, ScrollArea, Ui};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

mod agent;

#[derive(Clone, Debug, Default)]
struct Device {
    address: String,
    name: String,
    connected: bool,
    paired: bool,
    trusted: bool,
}
#[derive(Clone, Debug, Default)]
struct Snapshot {
    powered: bool,
    devices: Vec<Device>,
}
enum Job {
    Refresh,
    Power(bool),
    Scan,
    Connect(String),
    Disconnect(String),
    Trust(String, bool),
    Remove(String),
}

#[derive(Clone, Debug)]
struct PairPrompt {
    request: agent::AgentRequest,
    input: String,
}

#[derive(Default)]
pub struct Bluetooth {
    snapshot: Option<Snapshot>,
    receiver: Option<Receiver<Result<Snapshot, String>>>,
    visible: bool,
    error: Option<String>,
    busy: bool,
    confirm_remove: Option<Device>,
    confirm_pair: Option<Device>,
    pair_session: Option<agent::PairSession>,
    pair_prompt: Option<PairPrompt>,
    pair_notice: Option<String>,
}

impl Bluetooth {
    pub fn hide(&mut self) {
        self.visible = false;
        self.confirm_remove = None;
        self.confirm_pair = None;
        self.cancel_pairing();
    }

    pub fn show(&mut self, ui: &mut Ui, compact: bool) {
        self.collect(ui.ctx());
        if !self.visible {
            self.visible = true;
            self.start(ui.ctx(), Job::Refresh);
        }
        self.pairing_dialog(ui);
        if let Some(device) = self.confirm_pair.clone() {
            self.pair_dialog(ui, device);
        }
        if let Some(device) = self.confirm_remove.clone() {
            self.remove_dialog(ui, device);
        }
        ui.horizontal(|ui| {
            ui.strong(crate::i18n::tr("Bluetooth"));
            if self.busy {
                ui.spinner();
            }
            if ui
                .add_enabled(!self.busy, Button::new(crate::i18n::tr("Refresh")))
                .clicked()
            {
                self.start(ui.ctx(), Job::Refresh);
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, crate::i18n::tr(error));
        }
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        let mut powered = snapshot.powered;
        if crate::theme::palette()
            .toggle(ui, 1., crate::i18n::tr("Bluetooth enabled"), &mut powered)
            .changed()
            && !self.busy
        {
            self.start(ui.ctx(), Job::Power(powered));
        }
        ui.horizontal(|ui| {
            if !compact
                && ui
                    .add_enabled(!self.busy && powered, Button::new(crate::i18n::tr("Scan")))
                    .clicked()
            {
                self.start(ui.ctx(), Job::Scan);
            }
            if compact {
                ui.label(format!(
                    "{} {}",
                    snapshot.devices.iter().filter(|d| d.connected).count(),
                    crate::i18n::tr("connected")
                ));
            }
        });

        if !powered {
            return;
        }
        ScrollArea::vertical()
            .max_height(if compact { 230. } else { 430. })
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if compact {
                    ui.weak(crate::i18n::tr("bluetooth.from_settings"));
                } else if snapshot.devices.is_empty() {
                    ui.weak(crate::i18n::tr("No Bluetooth devices found"));
                }
                for device in snapshot.devices {
                    if !compact || device.paired || device.connected {
                        self.device_row(ui, device, compact);
                    }
                }
            });
    }

    fn device_row(&mut self, ui: &mut Ui, device: Device, compact: bool) {
        ui.push_id(&device.address, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 190.).max(140.));
                    ui.label(RichText::new(&device.name).strong());
                    ui.small(format!(
                        "{} · {}",
                        device.address,
                        if device.connected {
                            crate::i18n::tr("Connected")
                        } else if device.paired {
                            crate::i18n::tr("Paired")
                        } else {
                            crate::i18n::tr("Discovered")
                        }
                    ));
                });
                if device.connected {
                    if ui
                        .add_enabled(!self.busy, Button::new(crate::i18n::tr("Disconnect")))
                        .clicked()
                    {
                        self.start(ui.ctx(), Job::Disconnect(device.address.clone()));
                    }
                } else if device.paired {
                    if ui
                        .add_enabled(!self.busy, Button::new(crate::i18n::tr("Connect")))
                        .clicked()
                    {
                        self.start(ui.ctx(), Job::Connect(device.address.clone()));
                    }
                } else if ui
                    .add_enabled(!self.busy, Button::new(crate::i18n::tr("Pair")))
                    .clicked()
                {
                    self.confirm_pair = Some(device.clone());
                }
                if device.paired && !compact {
                    let text = if device.trusted {
                        crate::i18n::tr("Untrust")
                    } else {
                        crate::i18n::tr("Trust")
                    };
                    if ui.add_enabled(!self.busy, Button::new(text)).clicked() {
                        self.start(
                            ui.ctx(),
                            Job::Trust(device.address.clone(), !device.trusted),
                        );
                    }
                    if ui
                        .add_enabled(!self.busy, Button::new(crate::i18n::tr("Forget")))
                        .clicked()
                    {
                        self.confirm_remove = Some(device.clone());
                    }
                }
            });
            ui.separator();
        });
    }

    fn pair_dialog(&mut self, ui: &mut Ui, device: Device) {
        egui::Window::new(crate::i18n::tr("Pair Bluetooth device?"))
            .id(egui::Id::new("vetrune-bluetooth-pair"))
            .collapsible(false)
            .resizable(false)
            .default_width(340.)
            .show(ui.ctx(), |ui| {
                ui.label(format!(
                    "{}\n{}",
                    crate::i18n::tr("Confirm pairing with"),
                    device.name
                ));
                ui.monospace(&device.address);
                ui.small(crate::i18n::tr(
                    "Only pair a device you control. A PIN or confirmation may appear from BlueZ.",
                ));
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Cancel")).clicked() {
                        self.confirm_pair = None;
                    }
                    if ui
                        .add_enabled(!self.busy, Button::new(crate::i18n::tr("Pair")))
                        .clicked()
                    {
                        self.confirm_pair = None;
                        self.begin_pair(ui.ctx(), device.address.clone());
                    }
                });
            });
    }

    fn pairing_dialog(&mut self, ui: &mut Ui) {
        let Some(prompt) = self.pair_prompt.take() else {
            if self.pair_session.is_some() {
                let notice = self.pair_notice.clone().unwrap_or_else(|| {
                    crate::i18n::tr("Waiting for the Bluetooth device…").to_owned()
                });
                egui::Window::new(crate::i18n::tr("Bluetooth pairing"))
                    .id(egui::Id::new("vetrune-bluetooth-pair-notice"))
                    .collapsible(false)
                    .resizable(false)
                    .default_width(360.)
                    .show(ui.ctx(), |ui| {
                        ui.label(notice);
                        if ui.button(crate::i18n::tr("Cancel")).clicked() {
                            self.cancel_pairing();
                        }
                    });
            }
            return;
        };

        let address = request_address(&prompt.request).to_owned();
        let title = match &prompt.request {
            agent::AgentRequest::RequestPinCode { .. } => crate::i18n::tr("Enter Bluetooth PIN"),
            agent::AgentRequest::RequestPasskey { .. } => {
                crate::i18n::tr("Enter Bluetooth passkey")
            }
            agent::AgentRequest::RequestConfirmation { .. } => {
                crate::i18n::tr("Confirm Bluetooth passkey")
            }
            agent::AgentRequest::RequestAuthorization { .. }
            | agent::AgentRequest::AuthorizeService { .. } => {
                crate::i18n::tr("Authorize Bluetooth device")
            }
            agent::AgentRequest::DisplayPinCode { .. }
            | agent::AgentRequest::DisplayPasskey { .. } => crate::i18n::tr("Bluetooth pairing"),
        };
        let mut prompt = prompt;
        let mut decision = None;
        let mut cancelled = false;
        egui::Window::new(title)
            .id(egui::Id::new("vetrune-bluetooth-agent-request"))
            .collapsible(false)
            .resizable(false)
            .default_width(360.)
            .show(ui.ctx(), |ui| {
                ui.small(format!("{}: {address}", crate::i18n::tr("Device")));
                match &prompt.request {
                    agent::AgentRequest::RequestPinCode { .. } => {
                        ui.label(crate::i18n::tr("Enter the PIN shown by the device."));
                        ui.add(
                            egui::TextEdit::singleline(&mut prompt.input)
                                .password(true)
                                .char_limit(16)
                                .hint_text(crate::i18n::tr("PIN")),
                        );
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("Cancel")).clicked() {
                                cancelled = true;
                            }
                            if ui
                                .add_enabled(
                                    valid_pin(&prompt.input),
                                    Button::new(crate::i18n::tr("Continue")),
                                )
                                .clicked()
                            {
                                decision =
                                    Some(agent::AgentDecision::PinCode(prompt.input.clone()));
                            }
                        });
                    }
                    agent::AgentRequest::RequestPasskey { .. } => {
                        ui.label(crate::i18n::tr("Enter the six-digit passkey."));
                        ui.add(
                            egui::TextEdit::singleline(&mut prompt.input)
                                .password(true)
                                .char_limit(6)
                                .hint_text(crate::i18n::tr("Passkey")),
                        );
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("Cancel")).clicked() {
                                cancelled = true;
                            }
                            if ui
                                .add_enabled(
                                    valid_passkey(&prompt.input),
                                    Button::new(crate::i18n::tr("Continue")),
                                )
                                .clicked()
                            {
                                if let Ok(passkey) = prompt.input.parse::<u32>() {
                                    decision = Some(agent::AgentDecision::Passkey(passkey));
                                }
                            }
                        });
                    }
                    agent::AgentRequest::RequestConfirmation { passkey, .. } => {
                        ui.label(format!(
                            "{}: {passkey:06}",
                            crate::i18n::tr("Confirm this passkey on both devices")
                        ));
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("Cancel")).clicked() {
                                cancelled = true;
                            }
                            if ui.button(crate::i18n::tr("Confirm")).clicked() {
                                decision = Some(agent::AgentDecision::Accept);
                            }
                        });
                    }
                    agent::AgentRequest::RequestAuthorization { .. }
                    | agent::AgentRequest::AuthorizeService { .. } => {
                        if let agent::AgentRequest::AuthorizeService { uuid, .. } = &prompt.request
                        {
                            ui.label(crate::i18n::tr("Allow access to this Bluetooth service?"));
                            ui.monospace(uuid);
                        } else {
                            ui.label(crate::i18n::tr(
                                "Allow this Bluetooth device to complete pairing?",
                            ));
                        }
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("Cancel")).clicked() {
                                cancelled = true;
                            }
                            if ui.button(crate::i18n::tr("Allow")).clicked() {
                                decision = Some(agent::AgentDecision::Accept);
                            }
                        });
                    }
                    agent::AgentRequest::DisplayPinCode { .. }
                    | agent::AgentRequest::DisplayPasskey { .. } => {}
                }
            });
        if cancelled {
            self.cancel_pairing();
        } else if let Some(decision) = decision {
            if let Some(session) = &self.pair_session {
                let _ = session.respond(decision);
            }
            self.pair_prompt = None;
        } else {
            self.pair_prompt = Some(prompt);
        }
    }

    fn remove_dialog(&mut self, ui: &mut Ui, device: Device) {
        egui::Window::new(crate::i18n::tr("Forget Bluetooth device?"))
            .id(egui::Id::new("vetrune-bluetooth-forget"))
            .collapsible(false)
            .resizable(false)
            .default_width(340.)
            .show(ui.ctx(), |ui| {
                ui.label(format!(
                    "{}\n{}",
                    crate::i18n::tr("Remove paired device"),
                    device.name
                ));
                ui.monospace(&device.address);
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Cancel")).clicked() {
                        self.confirm_remove = None;
                    }
                    if ui
                        .add_enabled(!self.busy, Button::new(crate::i18n::tr("Forget")))
                        .clicked()
                    {
                        self.confirm_remove = None;
                        self.start(ui.ctx(), Job::Remove(device.address.clone()));
                    }
                });
            });
    }

    fn begin_pair(&mut self, ctx: &Context, address: String) {
        if self.busy {
            return;
        }
        self.error = None;
        self.pair_prompt = None;
        self.pair_notice = None;
        match agent::start(&address) {
            Ok(session) => {
                self.pair_session = Some(session);
                self.busy = true;
                ctx.request_repaint();
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn cancel_pairing(&mut self) {
        if let Some(session) = &self.pair_session {
            session.cancel();
        }
        self.pair_session = None;
        self.pair_prompt = None;
        self.pair_notice = None;
        self.busy = self.receiver.is_some();
    }

    fn start(&mut self, ctx: &Context, job: Job) {
        if self.busy {
            return;
        }
        self.error = None;
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = perform(job);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn collect(&mut self, ctx: &Context) {
        self.collect_pairing(ctx);
        let Some(receiver) = &self.receiver else {
            return;
        };
        match receiver.try_recv() {
            Ok(Ok(snapshot)) => {
                self.snapshot = Some(snapshot);
                self.receiver = None;
                self.busy = false;
            }
            Ok(Err(error)) => {
                self.receiver = None;
                self.busy = false;
                self.error = Some(error);
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(80)),
            Err(TryRecvError::Disconnected) => {
                self.receiver = None;
                self.busy = false;
                self.error = Some("Bluetooth service is unavailable".into());
            }
        }
    }

    fn collect_pairing(&mut self, ctx: &Context) {
        let Some(session) = &self.pair_session else {
            return;
        };
        if self.pair_prompt.is_none() {
            if let Some(request) = session.try_request() {
                match request {
                    agent::AgentRequest::DisplayPinCode { pin, .. } => {
                        self.pair_notice =
                            Some(format!("{}: {pin}", crate::i18n::tr("Bluetooth PIN")));
                    }
                    agent::AgentRequest::DisplayPasskey {
                        passkey, entered, ..
                    } => {
                        self.pair_notice = Some(format!(
                            "{}: {passkey:06} ({entered})",
                            crate::i18n::tr("Bluetooth passkey")
                        ));
                    }
                    request => {
                        self.pair_prompt = Some(PairPrompt {
                            request,
                            input: String::new(),
                        });
                    }
                }
            }
        }
        if let Some(result) = session.try_result() {
            self.pair_session = None;
            self.pair_prompt = None;
            self.pair_notice = None;
            self.busy = false;
            match result {
                Ok(()) => self.start(ctx, Job::Refresh),
                Err(error) => self.error = Some(error),
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
}

fn request_address(request: &agent::AgentRequest) -> &str {
    match request {
        agent::AgentRequest::RequestPinCode { address }
        | agent::AgentRequest::RequestPasskey { address }
        | agent::AgentRequest::DisplayPinCode { address, .. }
        | agent::AgentRequest::DisplayPasskey { address, .. }
        | agent::AgentRequest::RequestConfirmation { address, .. }
        | agent::AgentRequest::RequestAuthorization { address }
        | agent::AgentRequest::AuthorizeService { address, .. } => address,
    }
}

fn valid_pin(pin: &str) -> bool {
    (1..=16).contains(&pin.len()) && pin.bytes().all(|byte| byte.is_ascii_graphic())
}

fn valid_passkey(passkey: &str) -> bool {
    (1..=6).contains(&passkey.len())
        && passkey.bytes().all(|byte| byte.is_ascii_digit())
        && passkey.parse::<u32>().is_ok_and(|value| value <= 999_999)
}

fn perform(job: Job) -> Result<Snapshot, String> {
    use crate::radios::{self, Action};
    match job {
        Job::Refresh => snapshot(radios::run(true, Action::Refresh)?),
        Job::Scan => snapshot(radios::run(true, Action::Scan)?),
        Job::Power(enabled) => snapshot(radios::run(true, Action::Power(enabled))?),
        Job::Connect(address) => snapshot(radios::run(true, Action::Connect(address))?),
        Job::Disconnect(address) => snapshot(radios::run(true, Action::Disconnect(address))?),
        Job::Trust(address, trusted) => {
            agent::set_trusted(&address, trusted)?;
            snapshot(radios::run(true, Action::Refresh)?)
        }
        Job::Remove(address) => {
            agent::forget(&address)?;
            snapshot(radios::run(true, Action::Refresh)?)
        }
    }
}

fn snapshot(radio: crate::radios::Radio) -> Result<Snapshot, String> {
    let mut devices = radio
        .entries
        .into_iter()
        .filter_map(|entry| {
            if entry.id.len() != 17 {
                return None;
            }
            let trusted = entry.trusted;
            Some(Device {
                address: entry.id,
                name: entry.name,
                connected: entry.connected,
                paired: entry.detail != "Discovered",
                trusted,
            })
        })
        .collect::<Vec<_>>();
    devices.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(Snapshot {
        powered: radio.enabled,
        devices,
    })
}
