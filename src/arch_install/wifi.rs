//! Wi-Fi step for the Arch installer.
//!
//! NetworkManager is queried only from a worker thread. Passwords are sent to
//! `nmcli --ask` through stdin and never become command arguments or error
//! text. Preview mode is entirely local and does not start a worker.

use eframe::egui::{RichText, TextEdit, Ui};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

const WIFI_UNAVAILABLE: &str = "Wi-Fi service is unavailable.";
const WIFI_FAILED: &str = "Wi-Fi command failed.";
const WIFI_PASSWORD_INVALID: &str = "Invalid Wi-Fi password.";
const WIFI_NETWORK_INVALID: &str = "Invalid Wi-Fi network name.";

#[derive(Clone, Debug)]
struct Network {
    ssid: String,
    signal: String,
    security: String,
    active: bool,
}

impl Network {
    fn open(&self) -> bool {
        self.security.is_empty() || self.security == "--"
    }
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    networks: Vec<Network>,
    active_ssid: Option<String>,
    active_uuid: Option<String>,
    ethernet: bool,
}

enum Event {
    Snapshot(Result<Snapshot, &'static str>),
}

pub(crate) struct Wifi {
    preview: bool,
    started: bool,
    worker: Option<Receiver<Event>>,
    networks: Vec<Network>,
    selected: Option<usize>,
    active_ssid: Option<String>,
    active_uuid: Option<String>,
    ethernet: bool,
    password: Zeroizing<String>,
    show_password: bool,
    transfer_profile: bool,
    error: Option<&'static str>,
}

impl Wifi {
    pub(crate) fn new(preview: bool) -> Self {
        if preview {
            return Self {
                preview,
                started: true,
                worker: None,
                networks: vec![
                    Network {
                        ssid: "Vetrune Lab".into(),
                        signal: "91%".into(),
                        security: "WPA2".into(),
                        active: true,
                    },
                    Network {
                        ssid: "Vetrune Guest".into(),
                        signal: "68%".into(),
                        security: "WPA3".into(),
                        active: false,
                    },
                    Network {
                        ssid: "Open demo".into(),
                        signal: "42%".into(),
                        security: "--".into(),
                        active: false,
                    },
                ],
                selected: Some(0),
                active_ssid: Some("Vetrune Lab".into()),
                active_uuid: Some("11111111-1111-1111-1111-111111111111".into()),
                ethernet: false,
                password: Zeroizing::new(String::new()),
                show_password: false,
                transfer_profile: true,
                error: None,
            };
        }
        Self {
            preview,
            started: false,
            worker: None,
            networks: Vec::new(),
            selected: None,
            active_ssid: None,
            active_uuid: None,
            ethernet: false,
            password: Zeroizing::new(String::new()),
            show_password: false,
            transfer_profile: true,
            error: None,
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn fedora(preview: bool) -> Self {
        let mut wifi = Self::new(preview);
        wifi.transfer_profile = false;
        wifi
    }

    pub(crate) fn show(&mut self, ui: &mut Ui) {
        self.controls(ui, true)
    }
    pub(crate) fn controls(&mut self, ui: &mut Ui, arch: bool) {
        self.poll();
        if !self.preview && !self.started {
            self.started = true;
            self.start_scan(false);
        }
        if self.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        ui.label(crate::i18n::tr(if arch {
            "A wired connection also works. Internet is required to install Arch Linux."
        } else {
            "Connect to the internet to download optional packages."
        }));
        ui.add_space(10.);
        ui.heading(crate::i18n::tr("Wi-Fi"));
        if self.active_uuid.is_some() {
            ui.checkbox(
                &mut self.transfer_profile,
                crate::i18n::tr("Transfer active Wi-Fi profile to the installation"),
            );
        }
        if self.preview {
            ui.label(crate::i18n::tr(
                "Preview mode: no network changes are made.",
            ));
        }

        if let Some(ssid) = self.active_ssid.as_deref() {
            ui.horizontal(|ui| {
                ui.strong(crate::i18n::tr("Active network"));
                ui.label(ssid);
            });
        } else if self.ethernet {
            ui.label(crate::i18n::tr(
                "Ethernet connection detected; Wi-Fi setup can be skipped.",
            ));
        } else if !self.busy() {
            ui.label(crate::i18n::tr("No active Wi-Fi connection."));
        }

        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.preview && !self.busy(),
                    vetrune_ui::action(crate::i18n::tr("Rescan")),
                )
                .clicked()
            {
                self.start_scan(true);
            }
            if self.busy() {
                ui.spinner();
                ui.label(crate::i18n::tr("Checking…"));
            }
        });

        if let Some(error) = self.error {
            ui.colored_label(eframe::egui::Color32::DARK_RED, crate::i18n::tr(error));
        }
        if !self.networks.is_empty() {
            ui.separator();
            ui.label(crate::i18n::tr(if self.preview {
                "Example networks"
            } else {
                "Networks"
            }));
            for (index, network) in self.networks.iter().enumerate() {
                let label = format!(
                    "{}  ·  {}  ·  {}",
                    network.ssid, network.signal, network.security
                );
                let response = ui.selectable_label(self.selected == Some(index), label);
                if response.clicked() {
                    self.selected = Some(index);
                    self.password.zeroize();
                    self.show_password = false;
                }
                if network.active {
                    ui.label(RichText::new(crate::i18n::tr("Connected")).weak());
                }
            }
        } else if !self.busy() {
            ui.label(crate::i18n::tr("No networks found. Try rescanning."));
        }

        if let Some(index) = self.selected
            && let Some(network) = self.networks.get(index).cloned()
            && !network.active
        {
            ui.separator();
            if network.open() {
                ui.label(crate::i18n::tr("This network does not require a password."));
            } else {
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut *self.password)
                            .password(!self.show_password)
                            .hint_text(crate::i18n::tr("Wi-Fi password"))
                            .char_limit(128)
                            .desired_width(240.),
                    );
                    if ui
                        .add(vetrune_ui::action(crate::i18n::tr(if self.show_password {
                            "Hide password"
                        } else {
                            "Show password"
                        })))
                        .clicked()
                    {
                        self.show_password = !self.show_password;
                    }
                });
            }
            if ui
                .add_enabled(
                    !self.preview && !self.busy(),
                    crate::theme::palette().primary_action(crate::i18n::tr("Connect")),
                )
                .clicked()
            {
                self.connect(network);
            }
        }
    }

    pub(crate) fn leave(&mut self) {
        self.password.zeroize();
        self.show_password = false;
        self.started = self.preview;
    }

    pub(crate) fn profile(&self) -> Option<&str> {
        (!self.preview && self.transfer_profile)
            .then_some(())
            .and(self.active_uuid.as_deref())
    }

    pub(crate) fn busy(&self) -> bool {
        self.worker.is_some()
    }

    pub(crate) fn ssid(&self) -> Option<&str> {
        self.active_ssid.as_deref()
    }

    fn start_scan(&mut self, rescan: bool) {
        if self.preview || self.busy() {
            return;
        }
        self.error = None;
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        thread::spawn(move || {
            let result = (|| {
                if rescan {
                    let _ = nmcli(&["device", "wifi", "rescan"], None);
                    thread::sleep(Duration::from_millis(1200));
                }
                snapshot()
            })();
            let _ = tx.send(Event::Snapshot(result));
        });
    }

    fn connect(&mut self, network: Network) {
        if self.preview || self.busy() {
            return;
        }
        if !valid_ssid(&network.ssid) {
            self.error = Some(WIFI_NETWORK_INVALID);
            return;
        }
        if !network.open()
            && (self.password.is_empty()
                || self
                    .password
                    .chars()
                    .any(|c| c == '\0' || c == '\r' || c == '\n'))
        {
            self.error = Some(WIFI_PASSWORD_INVALID);
            return;
        }
        let password = std::mem::take(&mut self.password);
        self.show_password = false;
        self.error = None;
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        thread::spawn(move || {
            let result = (|| {
                let mut input = Zeroizing::new(Vec::with_capacity(password.len() + 1));
                input.extend_from_slice(password.as_bytes());
                input.push(b'\n');
                let args = vec![
                    "--ask".to_owned(),
                    "--wait".to_owned(),
                    "35".to_owned(),
                    "device".to_owned(),
                    "wifi".to_owned(),
                    "connect".to_owned(),
                    network.ssid,
                    "private".to_owned(),
                    "yes".to_owned(),
                ];
                nmcli_owned(&args, Some(input.as_slice()))?;
                snapshot()
            })();
            let _ = tx.send(Event::Snapshot(result));
        });
    }

    fn poll(&mut self) {
        let mut result = None;
        let mut disconnected = false;
        if let Some(rx) = self.worker.as_ref() {
            match rx.try_recv() {
                Ok(Event::Snapshot(value)) => result = Some(value),
                Err(TryRecvError::Disconnected) => disconnected = true,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(value) = result {
            self.worker = None;
            match value {
                Ok(snapshot) => self.apply(snapshot),
                Err(error) => self.error = Some(error),
            }
        } else if disconnected {
            self.worker = None;
            self.error = Some(WIFI_FAILED);
        }
    }

    fn apply(&mut self, snapshot: Snapshot) {
        self.password.zeroize();
        self.show_password = false;
        self.selected = None;
        self.networks = snapshot.networks;
        self.active_ssid = snapshot.active_ssid;
        self.active_uuid = snapshot.active_uuid;
        self.ethernet = snapshot.ethernet;
        if let Some(ssid) = self.active_ssid.as_deref()
            && let Some(index) = self
                .networks
                .iter()
                .position(|network| network.ssid == ssid)
        {
            self.networks[index].active = true;
            self.selected = Some(index);
        } else if self
            .selected
            .is_some_and(|index| index >= self.networks.len())
        {
            self.selected = None;
        }
    }
}

impl Drop for Wifi {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

fn snapshot() -> Result<Snapshot, &'static str> {
    let list = nmcli(
        &[
            "-t",
            "--escape",
            "yes",
            "-f",
            "IN-USE,SSID,SIGNAL,SECURITY",
            "device",
            "wifi",
            "list",
            "--rescan",
            "auto",
        ],
        None,
    )
    .unwrap_or_default();
    let mut networks = Vec::new();
    for fields in list.lines().map(split_nmcli) {
        if fields.len() < 4 || fields[1].is_empty() {
            continue;
        }
        let network = Network {
            ssid: fields[1].clone(),
            signal: if fields[2].is_empty() {
                "—".into()
            } else {
                format!("{}%", fields[2])
            },
            security: fields[3].clone(),
            active: fields[0] == "*",
        };
        if !networks
            .iter()
            .any(|item: &Network| item.ssid == network.ssid)
        {
            networks.push(network);
        }
    }

    let active = nmcli(
        &[
            "-t",
            "--escape",
            "yes",
            "-f",
            "NAME,UUID,TYPE",
            "connection",
            "show",
            "--active",
        ],
        None,
    )?;
    let mut active_ssid = None;
    let mut active_uuid = None;
    let mut ethernet = false;
    for fields in active.lines().map(split_nmcli) {
        if fields.len() < 3 {
            continue;
        }
        if matches!(fields[2].as_str(), "802-11-wireless" | "wifi") {
            if active_ssid.is_none() {
                active_ssid = Some(fields[0].clone());
                active_uuid = valid_uuid(&fields[1]).then(|| fields[1].clone());
            }
        } else if matches!(fields[2].as_str(), "802-3-ethernet" | "ethernet") {
            ethernet = true;
        }
    }
    if let Some(ssid) = networks
        .iter()
        .find(|network| network.active)
        .map(|network| network.ssid.clone())
    {
        active_ssid = Some(ssid);
    }
    Ok(Snapshot {
        networks,
        active_ssid,
        active_uuid,
        ethernet,
    })
}

fn nmcli(args: &[&str], input: Option<&[u8]>) -> Result<String, &'static str> {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    nmcli_owned(&args, input)
}

fn nmcli_owned(args: &[String], input: Option<&[u8]>) -> Result<String, &'static str> {
    let mut command = Command::new("nmcli");
    command
        .args(args)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .stdout(if input.is_some() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(Stdio::null());
    if input.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            WIFI_UNAVAILABLE
        } else {
            WIFI_FAILED
        }
    })?;
    if let Some(input) = input
        && let Some(mut pipe) = child.stdin.take()
    {
        if pipe.write_all(input).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(WIFI_FAILED);
        }
    }
    let output = child.wait_with_output().map_err(|_| WIFI_FAILED)?;
    if !output.status.success() {
        return Err(WIFI_FAILED);
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn split_nmcli(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut escaped = false;
    for character in line.chars() {
        if escaped {
            field.push(match character {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                other => other,
            });
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == ':' {
            fields.push(std::mem::take(&mut field));
        } else {
            field.push(character);
        }
    }
    if escaped {
        field.push('\\');
    }
    fields.push(field);
    fields
}

fn valid_ssid(ssid: &str) -> bool {
    !ssid.is_empty() && ssid.len() <= 32 && !ssid.chars().any(char::is_control)
}

pub(crate) fn valid_uuid(uuid: &str) -> bool {
    uuid.len() == 36
        && uuid.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}
