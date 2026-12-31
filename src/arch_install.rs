//! Guided Arch Linux and Debian installer used by the live image.
//!
//! The UI deliberately keeps disk operations in the root-owned helper.  It
//! only sends one JSON request to the helper and consumes JSONL progress.
mod drivers;
pub(crate) use drivers::graphics_candidates;
mod layout;
mod software;
pub(crate) mod wifi;
const LANGUAGE: usize = 0;
const NETWORK: usize = 1;
const KERNEL: usize = 2;
const DRIVERS: usize = 3;
const SOFTWARE: usize = 4;
const DISK: usize = 5;
const ACCOUNT: usize = 6;
const INSTALLING: usize = 7;
const RESULT: usize = 8;
const STAGES: [&str; 7] = [
    "preflight",
    "partition",
    "format",
    "packages",
    "configure",
    "bootloader",
    "cleanup",
];
use crate::i18n::tr;
use crate::{i18n, theme};
use eframe::egui::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use zeroize::Zeroize;

const HELPER: &str = "/usr/local/lib/vetrune-live/vetrune-install-helper";

#[derive(Clone, Debug)]
struct Disk {
    path: String,
    model: String,
    size: u64,
    id: String,
}

impl Disk {
    fn label(&self) -> String {
        let gib = self.size as f64 / 1_073_741_824.0;
        if self.model.is_empty() {
            format!("{} · {:.0} GiB", self.path, gib)
        } else {
            format!(
                "{} · {} · {:.0} GiB",
                self.path,
                if self.id == "preview" {
                    tr("Preview disk")
                } else {
                    &self.model
                },
                gib
            )
        }
    }
}

#[derive(Clone, Debug)]
enum Event {
    Scan(Vec<Disk>),
    Stage(String),
    Error(String),
    Done,
}

struct LiveInstall {
    output_watch: crate::watch::Watch,
    debian: bool,
    #[cfg(target_os = "linux")]
    choice: Option<crate::distro_install::selection::Selection>,
    fingerprint: bool,
    preview: bool,
    disks: Vec<Disk>,
    selected: Option<usize>,
    page: usize,
    stage: String,
    error: String,
    rx: Option<Receiver<Event>>,
    busy: bool,
    finished: bool,
    username: String,
    hostname: String,
    timezone: String,
    locale: String,
    password: String,
    confirm_password: String,
    confirmation: String,
    accepted: bool,
    plan: layout::LayoutPlan,
    software: software::Selection,
    wifi: wifi::Wifi,
    drivers: drivers::Drivers,
    review: bool,
    simulation: Option<std::time::Instant>,
}

pub fn live_available() -> bool {
    cfg!(target_arch = "x86_64")
        && crate::distro::is_arch()
        && std::path::Path::new("/run/archiso/bootmnt").is_dir()
        && std::path::Path::new(HELPER).is_file()
}

pub fn run(preview: bool) -> eframe::Result {
    if !crate::distro::is_arch() {
        eprintln!("The Arch Linux installer is only available on Arch Linux.");
        std::process::exit(2);
    }
    if !preview && !live_available() {
        eprintln!(
            "Installation requires the Vetrune Arch Live ISO. Use --arch-install-preview for a read-only preview."
        );
        std::process::exit(2);
    }
    open(preview, false)
}

#[cfg(target_os = "linux")]
pub fn preview_debian() -> eframe::Result {
    open(true, true)
}

#[cfg(target_os = "linux")]
pub fn debian() -> eframe::Result {
    if !std::path::Path::new(HELPER).is_file() || unsafe { libc::geteuid() } == 0 {
        eprintln!(
            "{}",
            tr("Start from the Debian or Fedora Live USB as a regular user.")
        );
        std::process::exit(2)
    }
    open(false, true)
}

fn open(preview: bool, debian: bool) -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-install")
            .with_icon(crate::brand::icon())
            .with_title(tr(if debian {
                "Install Debian with Vetrune"
            } else {
                "Arch installer"
            }))
            .with_inner_size(crate::display::window([952., 632.]))
            .with_min_inner_size(crate::display::minimum([875., 540.]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-install",
        opts,
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            let mut app = LiveInstall {
                output_watch: Default::default(),
                debian,
                fingerprint: false,
                #[cfg(target_os = "linux")]
                choice: debian.then(|| {
                    crate::distro_install::selection::Selection::new(
                        true,
                        true,
                        preview,
                        &cc.egui_ctx,
                    )
                }),
                preview,
                disks: Vec::new(),
                selected: None,
                page: LANGUAGE,
                stage: String::new(),
                error: String::new(),
                rx: None,
                busy: false,
                finished: false,
                username: String::new(),
                hostname: String::new(),
                timezone: "Europe/Moscow".into(),
                locale: if i18n::ru() {
                    "ru_RU.UTF-8"
                } else {
                    "en_US.UTF-8"
                }
                .into(),
                password: String::new(),
                confirm_password: String::new(),
                confirmation: String::new(),
                accepted: false,
                plan: Default::default(),
                software: software::Selection::new(preview || debian, &cc.egui_ctx),
                wifi: wifi::Wifi::new(preview),
                drivers: drivers::Drivers::new(preview || debian),
                review: false,
                simulation: None,
            };
            if preview {
                app.username = "alex".into();
                app.hostname = "vetrune".into();
                app.disks.push(Disk {
                    path: "/dev/vda".into(),
                    model: "Preview disk".into(),
                    size: 64 * 1_073_741_824,
                    id: "preview".into(),
                });
            }
            Ok(Box::new(app))
        }),
    )
}

fn event(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v.get("event")?.as_str()? {
        "scan" => Some(Event::Scan(
            v.get("disks")?
                .as_array()?
                .iter()
                .filter_map(|d| {
                    Some(Disk {
                        path: d.get("path")?.as_str()?.to_owned(),
                        model: d
                            .get("model")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        size: d.get("size")?.as_u64()?,
                        id: d.get("id")?.as_str()?.to_owned(),
                    })
                })
                .collect(),
        )),
        "stage" => Some(Event::Stage(v.get("name")?.as_str()?.to_owned())),
        "error" => Some(Event::Error(v.get("message")?.as_str()?.to_owned())),
        "done" => Some(Event::Done),
        _ => None,
    }
}

fn start(mut request: Value, ctx: &Context) -> Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut child = match Command::new("/usr/bin/sudo")
            .args(["-n", HELPER])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Event::Error(e.to_string()));
                return;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = serde_json::to_writer(&mut stdin, &request);
            let _ = writeln!(stdin);
        }
        if let Some(password) = request.get_mut("password") {
            if let Value::String(secret) = password {
                secret.zeroize();
            }
            *password = Value::Null;
        }
        let mut terminal_event = false;
        let mut saw_done = false;
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(e) = event(&line) {
                    if matches!(e, Event::Done) {
                        saw_done = true;
                    } else {
                        let terminal = matches!(e, Event::Error(_));
                        terminal_event |= terminal || matches!(e, Event::Scan(_));
                        let _ = tx.send(e);
                        if terminal {
                            break;
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }
        let status = child.wait();
        if saw_done {
            if status.as_ref().is_ok_and(std::process::ExitStatus::success) {
                let _ = tx.send(Event::Done);
            } else {
                let _ = tx.send(Event::Error("Installer exited with an error.".into()));
            }
        } else if !terminal_event {
            let _ = tx.send(Event::Error("Installer exited with an error.".into()));
        }
        ctx.request_repaint();
    });
    rx
}

impl LiveInstall {
    fn scan(&mut self, ctx: &Context) {
        if self.preview || self.busy {
            return;
        }
        self.selected = None;
        self.confirmation.clear();
        self.accepted = false;
        self.disks.clear();
        self.stage = "Scanning disks".into();
        self.busy = true;
        self.error.clear();
        self.rx = Some(start(json!({"op":"scan"}), ctx));
    }
    fn install(&mut self, ctx: &Context) {
        if self.preview || self.busy || self.finished || !self.confirmed() {
            return;
        }
        let Some(index) = self.selected else { return };
        let Some(disk) = self.disks.get(index).cloned() else {
            return;
        };
        self.page = INSTALLING;
        let mut password = std::mem::take(&mut self.password);
        let mut request = json!({"op":"install", "auto_boost":self.software.laptop.boost, "wifi_uuid":self.wifi.profile(), "drivers":self.drivers.packages(), "kernel":self.software.kernel, "packages":self.software.selected, "layout":self.plan.request(), "id":disk.id, "path":disk.path, "confirm":self.confirmation, "username":self.username, "hostname":self.hostname, "locale":self.locale, "timezone":self.timezone, "password":password});
        #[cfg(target_os = "linux")]
        if let Some(choice) = &self.choice {
            let (kernel, drivers, mut packages) = choice.debian_plan();
            if self.fingerprint {
                for name in ["fprintd", "libpam-fprintd"] {
                    if !packages.iter().any(|p| p == name) {
                        packages.push(name.into());
                    }
                }
            }
            request["auto_boost"] = json!(choice.laptop.boost);
            request["drivers"] = json!(drivers);
            request["kernel"] = json!(kernel);
            request["packages"] = json!(packages);
        }
        password.zeroize();
        self.busy = true;
        self.confirm_password.zeroize();
        self.finished = false;
        self.error.clear();
        self.stage = "preflight".into();
        self.rx = Some(start(request, ctx));
    }
    fn valid(&self) -> bool {
        let user = self.username.as_bytes();
        let host = self.hostname.as_bytes();
        let u = !user.is_empty()
            && user.len() <= 31
            && user[0].is_ascii_lowercase()
            && user
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
            && !matches!(
                self.username.as_str(),
                "root" | "live" | "greeter" | "nobody"
            );
        let h = !host.is_empty()
            && host.len() <= 63
            && host[0].is_ascii_lowercase()
            && host
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
            && host
                .last()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        u && h
            && !self.timezone.trim().is_empty()
            && self.timezone.len() <= 80
            && (self.preview
                || (self.password.chars().count() >= 12
                    && self.password.chars().count() <= 128
                    && self.password == self.confirm_password
                    && self.password.chars().all(|c| !c.is_control() && c != ':')))
    }
    fn confirmed(&self) -> bool {
        self.valid()
            && self.accepted
            && self
                .selected
                .and_then(|i| self.disks.get(i))
                .is_some_and(|disk| {
                    self.plan.valid(disk.size)
                        && self.confirmation == format!("ERASE {}", disk.path)
                })
    }
    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        let mut clear = false;
        while let Ok(e) = rx.try_recv() {
            match e {
                Event::Scan(d) => {
                    self.disks = d;
                    self.busy = false;
                    clear = true;
                }
                Event::Stage(s) => self.stage = s,
                Event::Error(e) => {
                    self.error = tr(&e).to_owned();
                    if self.page == INSTALLING {
                        self.page = RESULT;
                    }
                    self.selected = None;
                    self.confirmation.clear();
                    self.accepted = false;
                    self.busy = false;
                    clear = true;
                }
                Event::Done => {
                    self.page = RESULT;
                    self.finished = true;
                    self.busy = false;
                    clear = true;
                }
            }
        }
        if clear {
            self.rx = None;
        }
    }
    fn language(&mut self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 110.), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 18, theme::rgb(0x1250ba));
        let at = |x: f32, y: f32| r.min + vec2(x * r.width(), y * r.height());
        for (color, base, phase) in [
            (0x1899ec, 0.57, 1.65),
            (0x6bdbff, 0.68, 2.1),
            (0x146cdb, 0.75, 2.45),
            (0x164094, 0.91, 2.2),
        ] {
            let mut m = Mesh::default();
            for i in 0..=100u32 {
                let t = i as f32 / 100.;
                let x = 0.025 + 0.95 * t;
                let y = (base + 0.18 * (t * 5. + phase).sin()).min(0.97);
                m.colored_vertex(at(x, y), theme::rgb(color));
                m.colored_vertex(at(x, 1.), theme::rgb(0x1250ba));
                if i > 0 {
                    let n = 2 * i;
                    m.add_triangle(n - 2, n - 1, n);
                    m.add_triangle(n, n - 1, n + 1);
                }
            }
            p.add(Shape::mesh(m));
        }
        p.text(
            r.left_top() + vec2(24., 19.),
            Align2::LEFT_TOP,
            if self.debian {
                "Debian 13"
            } else {
                "Arch Linux"
            },
            FontId::proportional(27.),
            Color32::WHITE,
        );
        p.text(
            r.left_top() + vec2(25., 55.),
            Align2::LEFT_TOP,
            "Vetrune Desktop",
            FontId::proportional(16.),
            Color32::WHITE,
        );
        crate::brand::draw(p, r.right_center() - vec2(65., 0.), 88.);
        ui.add_space(16.);
        for (ru, title, subtitle) in [
            (true, "Русский", "ru_RU.UTF-8"),
            (false, "English", "en_US.UTF-8"),
        ] {
            let active = i18n::ru() == ru;
            let (r, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::click());
            let p = ui.painter();
            let blue = theme::accent();
            p.rect_filled(
                r,
                14,
                if active {
                    theme::selection()
                } else {
                    Color32::WHITE
                },
            );
            p.rect_stroke(
                r,
                14,
                Stroke::new(
                    1_f32,
                    if active || hit.hovered() {
                        blue
                    } else {
                        Color32::from_black_alpha(22)
                    },
                ),
                StrokeKind::Inside,
            );
            let dot = r.left_center() + vec2(24., 0.);
            p.circle_stroke(
                dot,
                8.,
                Stroke::new(1.6_f32, if active { blue } else { Color32::GRAY }),
            );
            if active {
                p.circle_filled(dot, 4.8, blue);
            }
            p.text(
                r.left_center() + vec2(45., 0.),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(17.),
                theme::rgb(0x182941),
            );
            p.text(
                r.right_center() - vec2(20., 0.),
                Align2::RIGHT_CENTER,
                subtitle,
                FontId::proportional(13.),
                Color32::from_gray(92),
            );
            if hit.clicked() {
                i18n::select_for_process(ru);
                self.locale = subtitle.into();
                self.timezone = if ru { "Europe/Moscow" } else { "UTC" }.into();
                ui.ctx().request_repaint();
            }
            ui.add_space(5.);
        }
        ui.label(tr(if self.debian {
            "UEFI with Secure Boot disabled is required. Internet is optional."
        } else {
            "An internet connection and UEFI with Secure Boot disabled are required."
        }));
    }

    fn disk(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.strong(tr("Target disk"));
            if !self.preview
                && ui
                    .add_enabled(!self.busy, vetrune_ui::action(tr("Refresh disks")))
                    .clicked()
            {
                self.scan(ui.ctx());
            }
            if self.busy {
                ui.spinner();
                ui.label(tr("Scanning disks"));
            }
        });
        ui.add_space(6.);
        for (index, disk) in self.disks.iter().enumerate() {
            let active = self.selected == Some(index);
            let (r, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 43.), Sense::click());
            let p = ui.painter();
            let accent = theme::accent();
            p.rect_filled(
                r,
                12,
                if active {
                    theme::selection()
                } else {
                    Color32::WHITE
                },
            );
            p.rect_stroke(
                r,
                12,
                Stroke::new(
                    1_f32,
                    if active || hit.hovered() {
                        accent
                    } else {
                        Color32::from_black_alpha(19)
                    },
                ),
                StrokeKind::Inside,
            );
            crate::glyph::draw(p, r.left_center() + vec2(24., 0.), 22., "drive", accent);
            p.text(
                r.left_center() + vec2(47., 0.),
                Align2::LEFT_CENTER,
                disk.label(),
                FontId::proportional(15.),
                theme::rgb(0x14233e),
            );
            if active {
                p.circle_filled(r.right_center() - vec2(20., 0.), 6., accent);
            }
            if hit.clicked() {
                self.selected = Some(index);
                self.accepted = false;
                self.confirmation.clear();
            }
        }
        if self.disks.is_empty() && !self.busy {
            ui.label(tr("No empty disk of at least 32 GiB was found."));
        }
        ui.add_space(7.);
        if let Some(disk) = self.selected.and_then(|i| self.disks.get(i)) {
            self.plan.show(ui, disk.size);
        } else {
            ui.label(tr(
                "Only empty internal disks of at least 32 GiB are listed.",
            ));
        }
    }

    fn account(&mut self, ui: &mut Ui) {
        vetrune_ui::frames::card().inner_margin(17).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 28.;
            Grid::new("arch-account")
                .min_col_width(158.)
                .spacing([12., 9.])
                .show(ui, |ui| {
                    ui.label(tr("Username"));
                    ui.add(
                        TextEdit::singleline(&mut self.username)
                            .char_limit(31)
                            .desired_width(230.)
                            .hint_text("alex"),
                    );
                    ui.end_row();
                    ui.label(tr("Computer name"));
                    ui.add(
                        TextEdit::singleline(&mut self.hostname)
                            .char_limit(63)
                            .desired_width(230.)
                            .hint_text("vetrune"),
                    );
                    ui.end_row();
                    ui.label(tr("Locale"));
                    ComboBox::from_id_salt("arch-locale")
                        .width(234.)
                        .selected_text(&self.locale)
                        .show_ui(ui, |ui| {
                            for locale in ["ru_RU.UTF-8", "en_US.UTF-8"] {
                                ui.selectable_value(&mut self.locale, locale.into(), locale);
                            }
                        });
                    ui.end_row();
                    ui.label(tr("Time zone"));
                    ui.add(
                        TextEdit::singleline(&mut self.timezone)
                            .char_limit(80)
                            .desired_width(230.)
                            .hint_text("Europe/Moscow"),
                    );
                    ui.end_row();
                    for (name, field) in [
                        ("Password", &mut self.password),
                        ("Repeat password", &mut self.confirm_password),
                    ] {
                        ui.label(tr(name));
                        ui.add_enabled(
                            !self.preview,
                            TextEdit::singleline(field)
                                .password(true)
                                .char_limit(128)
                                .desired_width(230.)
                                .hint_text(if self.preview {
                                    "••••••••••••"
                                } else {
                                    ""
                                }),
                        );
                        ui.end_row();
                    }
                });
            ui.add_space(10.);
            ui.label(
                RichText::new(tr(
                    "Use 12–128 characters without colons for your password.",
                ))
                .size(13.)
                .weak(),
            );
            if !self.confirm_password.is_empty() && self.password != self.confirm_password {
                ui.colored_label(Color32::DARK_RED, tr("Passwords do not match."));
            }
            if !self.valid() {
                ui.small(tr(
                    "Use lowercase Latin letters for both names. Begin each name with a letter.",
                ));
            }
        });
    }
    fn check_plan(&mut self, ui: &mut Ui) {
        let Some(disk) = self.selected.and_then(|i| self.disks.get(i)) else {
            return;
        };
        vetrune_ui::frames::card().inner_margin(18).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(disk.label());
            ui.add_space(8.);
            ui.label(self.plan.summary(disk.size));
            #[cfg(target_os = "linux")]
            if let Some(choice) = &self.choice {
                choice.summary(ui);
                if choice.laptop.boost {
                    ui.label(tr("Performance on AC, Power Saver on battery"));
                }
                if self.fingerprint {
                    ui.label(tr("Fingerprint support"));
                }
            }
            if !self.debian {
                self.software.summary(ui);
                if self.software.laptop.boost {
                    ui.label(tr("Performance on AC, Power Saver on battery"));
                }
                let mut drivers = self.drivers.packages();
                drivers.push("vulkan-swrast");
                let mode = if self.drivers.automatic() {
                    tr("Automatic")
                } else {
                    tr("Manual")
                };
                ui.label(format!(
                    "{} ({})  ·  {}",
                    tr("Drivers"),
                    mode,
                    drivers.join(", ")
                ));
            }
            if self.wifi.profile().is_some() {
                ui.label(format!(
                    "{}  ·  {}",
                    tr("Save Wi-Fi connection"),
                    self.wifi.ssid().unwrap_or("Wi-Fi")
                ));
            }
            ui.label(tr("The system and home partitions will not be encrypted."));
            ui.add_space(8.);
            ui.label(format!(
                "{}@{}   ·   {}   ·   {}",
                self.username, self.hostname, self.locale, self.timezone
            ));
            ui.add_space(10.);
            ui.separator();
            ui.add_space(10.);
            if self.preview {
                ui.label(tr(
                    "The next screen simulates installation. No commands will run.",
                ));
            } else {
                ui.colored_label(
                    Color32::DARK_RED,
                    tr("Everything on this disk will be erased."),
                );
                ui.label(tr("Type the phrase exactly to enable installation."));
                ui.monospace(format!("ERASE {}", disk.path));
                ui.add(
                    TextEdit::singleline(&mut self.confirmation)
                        .char_limit(64)
                        .desired_width(300.),
                );
                ui.checkbox(
                    &mut self.accepted,
                    tr("I understand that all data on the selected disk will be erased."),
                );
            }
        });
    }

    fn progress(&self, ui: &mut Ui) {
        let index = STAGES.iter().position(|s| *s == self.stage).unwrap_or(0);
        ui.add(
            ProgressBar::new(index as f32 / STAGES.len() as f32)
                .desired_height(8.)
                .fill(theme::accent()),
        );
        ui.add_space(13.);
        for (i, key) in STAGES.iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
            if i == index {
                ui.painter().rect_filled(r, 10, theme::selection());
            }
            let center = r.left_center() + vec2(20., 0.);
            if i == index {
                Spinner::new()
                    .size(18.)
                    .paint_at(ui, Rect::from_center_size(center, Vec2::splat(18.)));
            } else {
                ui.painter().circle_filled(
                    center,
                    5.,
                    if i < index {
                        theme::rgb(0x21b275)
                    } else {
                        Color32::from_gray(204)
                    },
                );
            }
            ui.painter().text(
                center + vec2(21., 0.),
                Align2::LEFT_CENTER,
                tr(key),
                FontId::proportional(15.),
                if i <= index {
                    theme::rgb(0x1c3556)
                } else {
                    Color32::GRAY
                },
            );
        }
        ui.add_space(8.);
        ui.label(tr(if self.preview {
            "The progress shown here is simulated."
        } else {
            "Keep the computer powered on until installation is complete."
        }));
    }

    fn result(&mut self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 113.), Sense::hover());
        let c = r.center();
        let accent = if self.finished {
            theme::rgb(0x1cb276)
        } else {
            theme::rgb(0xd74338)
        };
        let p = ui.painter();
        p.circle_filled(c, 43., accent.gamma_multiply(0.12));
        p.circle_filled(c, 32., accent);
        let stroke = Stroke::new(4_f32, Color32::WHITE);
        if self.finished {
            p.line_segment([c + vec2(-14., 0.), c + vec2(-4., 10.)], stroke);
            p.line_segment([c + vec2(-4., 10.), c + vec2(14., -10.)], stroke);
        } else {
            p.line_segment([c - vec2(0., 15.), c + vec2(0., 5.)], stroke);
            p.circle_filled(c + vec2(0., 13.), 2.7, Color32::WHITE);
        }
        ui.vertical_centered(|ui| {
            ui.heading(tr(if self.finished {
                "Installation complete"
            } else {
                "Installation incomplete"
            }));
            ui.add_space(10.);
            if self.preview {
                ui.label(tr("Preview mode: no disk can be changed."));
                ui.add_space(14.);
                if ui
                    .add(vetrune_ui::action(tr(if self.finished {
                        "Show failure example"
                    } else {
                        "Show success example"
                    })))
                    .clicked()
                {
                    self.finished = !self.finished;
                }
            } else if self.finished {
                ui.label(tr(
                    "Installation complete. Restart the computer and remove the Live USB.",
                ));
            } else {
                ui.colored_label(Color32::DARK_RED, &self.error);
                ui.add_space(10.);
                ui.label(tr(
                    "Check the target disk before trying again. A partial installation may remain.",
                ));
            }
        });
    }

    fn footer(&mut self, ui: &mut Ui) {
        if self.page == INSTALLING {
            return;
        }
        ui.horizontal(|ui| {
            if self.page == RESULT {
                if (self.preview || !self.finished)
                    && ui.add(vetrune_ui::action(tr("Start over"))).clicked()
                {
                    self.review = false;
                    self.finished = false;
                    self.page = LANGUAGE;
                    self.error.clear();
                    self.selected = None;
                    self.accepted = false;
                    self.confirmation.clear();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(vetrune_ui::action(tr("Close"))).clicked() {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                });
                return;
            }
            if self.page > 0
                && ui
                    .add_enabled(
                        !self.busy && !(self.page == NETWORK && self.wifi.busy()),
                        vetrune_ui::action(tr("Back")),
                    )
                    .clicked()
            {
                if self.page == NETWORK {
                    self.wifi.leave();
                }
                if self.review {
                    self.review = false;
                } else {
                    self.page -= 1;
                }
                self.confirmation.clear();
                self.accepted = false;
            }
            let enabled = !self.busy
                && match self.page {
                    LANGUAGE | KERNEL | DRIVERS | SOFTWARE => true,
                    NETWORK => !self.wifi.busy(),
                    DISK => self
                        .selected
                        .and_then(|i| self.disks.get(i))
                        .is_some_and(|d| self.plan.valid(d.size)),
                    ACCOUNT if self.review => self.preview || self.confirmed(),
                    ACCOUNT => self.valid(),
                    _ => false,
                };
            let label = if self.review {
                if self.preview {
                    "Preview installation"
                } else {
                    "Erase disk and install"
                }
            } else if self.page == ACCOUNT {
                "Review"
            } else {
                "Continue"
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let caption = RichText::new(tr(label)).size(15.);
                let button = if self.review && !self.preview {
                    theme::palette().destructive_action(caption)
                } else {
                    theme::palette().primary_action(caption)
                }
                .min_size(vec2(153., 35.));
                if ui.add_enabled(enabled, button).clicked() {
                    match self.page {
                        LANGUAGE | KERNEL | DRIVERS | DISK => self.page += 1,
                        NETWORK => {
                            self.wifi.leave();
                            self.page = KERNEL;
                        }
                        SOFTWARE => {
                            self.page = DISK;
                            if !self.preview {
                                self.scan(ui.ctx());
                            }
                        }
                        ACCOUNT if !self.review => self.review = true,
                        ACCOUNT if self.preview => {
                            self.page = INSTALLING;
                            self.simulation = Some(std::time::Instant::now());
                            self.stage = STAGES[0].into();
                        }
                        ACCOUNT => self.install(ui.ctx()),
                        _ => (),
                    }
                }
            });
        });
    }
}
impl Drop for LiveInstall {
    fn drop(&mut self) {
        self.password.zeroize();
        self.confirm_password.zeroize();
    }
}

impl eframe::App for LiveInstall {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        crate::display::watch_output(ctx, &mut self.output_watch);
        self.poll();
        self.software.poll();
        self.drivers.update_kernel(&self.software);
        if let Some(t) = self.simulation {
            let n = (t.elapsed().as_millis() / 950) as usize;
            if n >= STAGES.len() {
                self.simulation = None;
                self.page = RESULT;
                self.finished = true;
            } else {
                self.stage = STAGES[n].into();
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        let writing = self.page == INSTALLING && !self.preview;
        if writing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        CentralPanel::default()
            .frame(theme::palette().window().inner_margin(8.))
            .show(ctx, |ui| {
                let bounds = ui.max_rect();
                let side = Rect::from_min_size(bounds.min, vec2(219., bounds.height()));
                let p = ui.painter();
                p.rect_filled(side, 16, theme::palette().sidebar_fill());
                let start = side.min;
                let ink = theme::rgb(0x202e45);
                let blue = theme::accent();
                let dot = start + vec2(40., 86.);
                p.circle_filled(dot, 22., blue);
                crate::glyph::draw(p, dot, 27., "drive", Color32::WHITE);
                p.text(
                    start + vec2(74., 76.),
                    Align2::LEFT_CENTER,
                    if self.debian {
                        "Debian 13"
                    } else {
                        "Arch Linux"
                    },
                    FontId::proportional(21.),
                    ink,
                );
                p.text(
                    start + vec2(74., 99.),
                    Align2::LEFT_CENTER,
                    "Vetrune Desktop",
                    FontId::proportional(13.),
                    Color32::from_gray(89),
                );
                for (i, key) in [
                    "Language",
                    "Network",
                    "Kernel",
                    "Drivers",
                    "Extra packages",
                    "Disk layout",
                    "Account",
                    "Installation",
                    "Result",
                ]
                .iter()
                .enumerate()
                {
                    let current = self.page;
                    let row = Rect::from_min_size(
                        start
                            + vec2(
                                10.,
                                119. + i as f32 * ((side.height() - 164.) / 9.).min(45.),
                            ),
                        vec2(199., 37.),
                    );
                    if i == current {
                        p.rect_filled(row, 11, Color32::from_white_alpha(209));
                    }
                    let center = row.left_center() + vec2(20., 0.);
                    p.circle_filled(
                        center,
                        11.,
                        if current >= i {
                            blue
                        } else {
                            Color32::from_black_alpha(26)
                        },
                    );
                    p.text(
                        center,
                        Align2::CENTER_CENTER,
                        (i + 1).to_string(),
                        FontId::proportional(13.),
                        if current >= i { Color32::WHITE } else { ink },
                    );
                    p.text(
                        row.left_center() + vec2(41., 0.),
                        Align2::LEFT_CENTER,
                        tr(key),
                        FontId::proportional(15.),
                        ink,
                    );
                }
                p.text(
                    side.left_bottom() + vec2(22., -23.),
                    Align2::LEFT_CENTER,
                    if self.preview {
                        tr("Preview")
                    } else {
                        "Live USB  ·  x86_64"
                    },
                    FontId::proportional(13.),
                    ink,
                );
                let drag = Rect::from_min_max(
                    start + vec2(82., 0.),
                    start + vec2(bounds.width() - 274., 43.),
                );
                vetrune_ui::window::drag_area(ui, drag, ui.id().with("move"));
                if !writing {
                    crate::accessibility::window_controls(ui, start + vec2(20., 19.));
                }
                let badge =
                    Rect::from_min_size(bounds.right_top() + vec2(-157., 10.), vec2(144., 26.));
                ui.painter().rect_filled(
                    badge,
                    13,
                    if self.preview {
                        theme::rgb(0xffefcf)
                    } else {
                        theme::selection()
                    },
                );
                ui.painter().text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    if self.preview {
                        tr("Preview")
                    } else {
                        if self.debian {
                            "Debian Live"
                        } else {
                            "Arch Live"
                        }
                    },
                    FontId::proportional(13.),
                    if self.preview {
                        theme::rgb(0x975517)
                    } else {
                        blue
                    },
                );
                let main = Rect::from_min_max(start + vec2(246., 17.), bounds.max - vec2(24., 66.));
                let title = match self.page {
                    LANGUAGE => "Installation language",
                    NETWORK => "Connect to the internet",
                    KERNEL => "Choose a Linux kernel",
                    DRIVERS => "Hardware and drivers",
                    SOFTWARE => "Additional software",
                    DISK => "Disk layout",
                    ACCOUNT if self.review => "Confirm installation",
                    ACCOUNT => "Create your user account",
                    INSTALLING if self.debian => "Installing Debian",
                    INSTALLING => "Installing Arch Linux",
                    _ => "Result",
                };
                ui.painter().text(
                    main.left_top(),
                    Align2::LEFT_TOP,
                    tr(title),
                    FontId::proportional(23.),
                    ink,
                );
                let main = Rect::from_min_max(main.min + vec2(0., 42.), main.max);
                ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
                    ui.set_clip_rect(main);
                    ScrollArea::vertical()
                        .id_salt((self.page, self.review))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 6.;
                            match self.page {
                                LANGUAGE => self.language(ui),
                                NETWORK if self.debian => self.wifi.controls(ui, false),
                                NETWORK => self.wifi.show(ui),
                                #[cfg(target_os = "linux")]
                                KERNEL | DRIVERS | SOFTWARE if self.debian => {
                                    let choice = self.choice.as_mut().unwrap();
                                    match self.page {
                                        KERNEL => choice.kernel(ui),
                                        DRIVERS => {
                                            choice.drivers(ui);
                                            choice.laptop.power(ui);
                                            ui.separator();
                                            ui.checkbox(
                                                &mut self.fingerprint,
                                                tr("Fingerprint support"),
                                            );
                                        }
                                        _ => choice.software(ui),
                                    }
                                }
                                KERNEL => self.software.kernels(ui),
                                DRIVERS => {
                                    self.drivers.show(ui);
                                    self.software.laptop.show(ui, &mut self.software.selected);
                                    self.software.laptop.power(ui);
                                }
                                SOFTWARE => self.software.packages(ui),
                                DISK => self.disk(ui),
                                ACCOUNT if self.review => self.check_plan(ui),
                                ACCOUNT => self.account(ui),
                                INSTALLING => self.progress(ui),
                                _ => self.result(ui),
                            }
                            if self.page == DISK && !self.error.is_empty() {
                                ui.colored_label(Color32::DARK_RED, &self.error);
                            }
                        });
                });
                let footer = Rect::from_min_max(
                    main.left_bottom() + vec2(0., 14.),
                    bounds.right_bottom() - vec2(24., 6.),
                );
                ui.scope_builder(UiBuilder::new().max_rect(footer), |ui| self.footer(ui));
            });
        if self.busy {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}
