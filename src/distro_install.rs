//! Shared Vetrune wizard for native packages and Debian/Fedora Live installations.
mod backend;
pub(crate) mod selection;
use crate::arch_install::wifi::Wifi;
use selection::Selection;
fn valid_packages(packages: &[String]) -> bool {
    packages.len() <= 88
        && packages.iter().all(|v| {
            v.len() <= 96
                && v.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_+.-".contains(&b))
                && !v.ends_with(".rpm")
                && !v.ends_with(".deb")
                && !v.ends_with(['-', '+'])
                && !v.contains("..")
        })
}
pub mod live;
use crate::{
    brand,
    i18n::{self, tr},
    theme::{self, rgb},
};
use backend::Package;
use eframe::egui::*;
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

pub fn bundled() -> bool {
    let mut tag = [0; 16];
    std::fs::File::open("/proc/self/exe")
        .and_then(|mut f| {
            f.seek(SeekFrom::End(-16))?;
            f.read_exact(&mut tag)
        })
        .is_ok()
        && &tag == b"VETRUNE_SETUP_01"
}

pub fn run() -> eframe::Result {
    open(None)
}
pub fn preview_fedora() -> eframe::Result {
    wizard(Some(live::System::Fedora), true)
}
pub fn run_live() -> eframe::Result {
    if std::path::Path::new("/run/live/medium/live/filesystem.squashfs").is_file()
        && std::fs::read_to_string("/etc/os-release")
            .is_ok_and(|s| s.lines().any(|l| l == "ID=debian"))
    {
        return crate::arch_install::debian();
    }
    live::run()
}
fn open(system: Option<live::System>) -> eframe::Result {
    wizard(system, false)
}
fn wizard(system: Option<live::System>, preview: bool) -> eframe::Result {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check")) {
        match Package::inspect() {
            Ok(p) => println!(
                "{} · {} · vetrune-desktop {} · {} bytes",
                p.distro, p.manager, p.version, p.size
            ),
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(2);
            }
        }
        return Ok(());
    }
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-setup")
            .with_icon(brand::icon())
            .with_title(tr("Install Vetrune Desktop"))
            .with_inner_size(crate::display::window([952., 632.]))
            .with_min_inner_size(crate::display::minimum([760., 520.])),
        ..Default::default()
    };
    eframe::run_native(
        "Vetrune Desktop",
        opts,
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(Wizard {
                system,
                preview,
                ..Default::default()
            }))
        }),
    )
}

const STEPS: [&str; 9] = [
    "Language",
    "System check",
    "Kernel",
    "Drivers",
    "Extra packages",
    "Components",
    "Review setup",
    "Installation",
    "Result",
];
enum Event {
    Checked(Result<Package, String>),
    Line(String),
    Finished(Result<(), String>),
}
#[derive(Default)]
struct Wizard {
    preview: bool,
    output_watch: crate::watch::Watch,
    page: usize,
    package: Option<Arc<Package>>,
    system: Option<live::System>,
    wifi: Option<Wifi>,
    choice: Option<Selection>,
    pending: Option<Receiver<Event>>,
    fingerprint: bool,
    accepted: bool,
    logs: std::collections::VecDeque<String>,
    error: Option<String>,
}

impl Wizard {
    fn debian(&self) -> bool {
        self.package.as_ref().is_some_and(|p| p.manager == "APT")
    }
    fn packages(&self) -> Vec<String> {
        let mut items = self
            .choice
            .as_ref()
            .map(Selection::packages)
            .unwrap_or_default();
        if self.fingerprint {
            items.extend([
                "fprintd".into(),
                if self.debian() {
                    "libpam-fprintd"
                } else {
                    "fprintd-pam"
                }
                .into(),
            ]);
        }
        items.sort();
        items.dedup();
        items
    }
    fn start(&mut self, ctx: &Context, install: bool) {
        self.accepted = false;
        self.error = None;
        self.logs.clear();
        // A preview has no path to Package::install or the Live installer.
        if self.preview {
            if install {
                self.page = 8;
            } else {
                self.wifi = Some(Wifi::fedora(true));
                self.page = 1;
            }
            return;
        }
        if !install {
            self.choice = None;
        }
        if !install && self.system.is_some() {
            self.page = 1;
            self.wifi = Some(Wifi::fedora(false));
            return;
        }
        let extras = self.packages();
        if install && !valid_packages(&extras) {
            self.error = Some(tr("Invalid package selection").into());
            self.page = 8;
            return;
        }
        let package = if install {
            self.package.clone()
        } else {
            self.package = None;
            None
        };
        self.page = if install { 7 } else { 1 };
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let ctx = ctx.clone();
        let system = self.system.filter(|_| install);
        let boost = self
            .choice
            .as_ref()
            .is_some_and(|choice| choice.laptop.boost);
        let wifi_uuid = self
            .wifi
            .as_ref()
            .and_then(Wifi::profile)
            .map(str::to_owned);
        let ru = i18n::ru();
        thread::spawn(move || {
            let event = if let Some(system) = system {
                Event::Finished(system.launch(ru, &extras, boost, wifi_uuid.as_deref()))
            } else if let Some(pkg) = package {
                Event::Finished(pkg.install(&extras, |line| {
                    let _ = tx.send(Event::Line(line));
                    ctx.request_repaint();
                }))
            } else if unsafe { libc::geteuid() } == 0 {
                Event::Checked(Err(tr("Run this installer as a regular user.").into()))
            } else {
                Event::Checked(Package::inspect())
            };
            let _ = tx.send(event);
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        while let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Event::Line(line)) => {
                    if self.logs.len() >= 160 {
                        self.logs.pop_front();
                    }
                    self.logs.push_back(line);
                    continue;
                }
                Ok(Event::Checked(Ok(pkg))) => self.package = Some(Arc::new(pkg)),
                Ok(Event::Checked(Err(err))) => self.error = Some(err),
                Ok(Event::Finished(result)) => {
                    self.page = 8;
                    self.error = result.err();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.error = Some(tr("Unexpected end of installer process").into())
                }
            }
            self.pending = None;
        }
    }

    fn title(&self, index: usize) -> &'static str {
        if self.system.is_some() {
            match index {
                1 => "Network",
                7 => "Disk and account",
                _ => STEPS[index],
            }
        } else {
            STEPS[index]
        }
    }
    fn sidebar(&self, ui: &mut Ui) {
        ui.add_space(23.);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(44., 44.), Sense::hover());
            brand::draw(ui.painter(), r.center(), 44.);
            let os = self
                .system
                .map(live::System::title)
                .or_else(|| self.package.as_ref().map(|p| p.distro.as_str()));
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(os.unwrap_or("Vetrune"))
                        .size(21.)
                        .strong()
                        .color(rgb(0x142846)),
                );
                ui.label(
                    RichText::new(if os.is_some() {
                        "Vetrune Desktop"
                    } else {
                        "Linux · x86_64"
                    })
                    .size(13.)
                    .color(rgb(0x51657f)),
                );
            });
        });
        ui.add_space(16.);
        for i in 0..STEPS.len() {
            let key = self.title(i);
            let (r, _) = ui.allocate_exact_size(
                vec2(
                    ui.available_width(),
                    ((ui.max_rect().height() - 120.) / 9.).clamp(31., 40.),
                ),
                Sense::hover(),
            );
            let p = ui.painter();
            if i == self.page {
                p.rect_filled(r, 11, Color32::WHITE);
            }
            let c = r.left_center() + vec2(20., 0.);
            let selected = i <= self.page;
            p.circle_filled(
                c,
                11.,
                if selected {
                    theme::accent()
                } else {
                    rgb(0xcad9ec)
                },
            );
            p.text(
                c,
                Align2::CENTER_CENTER,
                (i + 1).to_string(),
                FontId::proportional(13.),
                if selected {
                    Color32::WHITE
                } else {
                    rgb(0x47617c)
                },
            );
            p.text(
                c + vec2(21., 0.),
                Align2::LEFT_CENTER,
                tr(key),
                FontId::proportional(14.),
                rgb(0x233751),
            );
            ui.add_space(3.);
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 14.;
        if self.preview {
            ui.colored_label(rgb(0x975517), tr("Preview mode: no disk can be changed."));
        }
        let heading = if self.error.is_some() {
            "Setup could not finish"
        } else {
            match self.page {
                0 => "Choose a language",
                7 if self.system.is_some() => "Disk and account",
                7 => "Installing Vetrune",
                8 if self.system.is_some() => "Result",
                8 => "Vetrune is installed",
                _ => self.title(self.page),
            }
        };
        ui.label(
            RichText::new(tr(heading))
                .size(26.)
                .strong()
                .color(rgb(0x172e4d)),
        );
        if let Some(error) = &self.error {
            ui.colored_label(rgb(0xb32d3c), error);
        } else {
            match self.page {
                0 => {
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 130.), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 18, rgb(0x102856));
                    brand::draw(p, r.right_center() - vec2(73., 0.), 108.);
                    p.text(
                        r.left_center() + vec2(24., -13.),
                        Align2::LEFT_CENTER,
                        "Vetrune Desktop",
                        FontId::proportional(26.),
                        Color32::WHITE,
                    );
                    p.text(
                        r.left_center() + vec2(25., 19.),
                        Align2::LEFT_CENTER,
                        self.system
                            .map(live::System::title)
                            .unwrap_or("Debian   /   Fedora    ·    x86_64"),
                        FontId::proportional(15.),
                        rgb(0xadecfe),
                    );
                    ui.label(tr(if self.system.is_some() {
                        "Install Linux with Vetrune"
                    } else {
                        "Add Vetrune to your current Linux system."
                    }));
                    for (ru, title) in [(true, "Русский"), (false, "English")] {
                        let selected = i18n::ru() == ru;
                        if ui
                            .add(
                                Button::new(RichText::new(title).size(17.))
                                    .min_size(vec2(ui.available_width(), 48.))
                                    .corner_radius(12)
                                    .fill(if selected {
                                        theme::selection()
                                    } else {
                                        Color32::WHITE
                                    })
                                    .stroke(Stroke::new(
                                        if selected { 1.6_f32 } else { 1_f32 },
                                        if selected {
                                            theme::accent()
                                        } else {
                                            rgb(0xdce4ed)
                                        },
                                    )),
                            )
                            .clicked()
                        {
                            i18n::select_for_process(ru);
                            ui.ctx().send_viewport_cmd(ViewportCommand::Title(
                                tr("Install Vetrune Desktop").into(),
                            ));
                        }
                    }
                }
                1 if self.pending.is_some() => {
                    ui.spinner();
                    ui.label(tr("Checking the system and package…"));
                }
                1 if self.system.is_some() => {
                    if let Some(wifi) = &mut self.wifi {
                        wifi.controls(ui, false);
                    }
                }
                2..=4 => {
                    let debian = self.debian();
                    let live = self.system.is_some();
                    let choice = self.choice.get_or_insert_with(|| {
                        Selection::new(debian, live, self.preview, ui.ctx())
                    });
                    match self.page {
                        2 => choice.kernel(ui),
                        3 => {
                            choice.drivers(ui);
                            if live {
                                choice.laptop.power(ui);
                            }
                        }
                        _ => choice.software(ui),
                    }
                }
                6 if self.system.is_some() => {
                    let system = self.system.unwrap();
                    ui.strong(format!(
                        "{}  ·  Vetrune Desktop  ·  {}",
                        system.title(),
                        system.engine()
                    ));
                    ui.label(tr("The distribution installer is ready. Review the selected kernel, drivers and packages first."));
                    if let Some(choice) = &self.choice {
                        choice.summary(ui);
                        if choice.laptop.boost {
                            ui.label(tr("Performance on AC, Power Saver on battery"));
                        }
                    }
                    if self.fingerprint {
                        ui.strong(tr("Fingerprint support"));
                    }
                    ui.label(tr(
                        "The Fedora installer controls disk layout and account creation.",
                    ));
                    if self.preview {
                        return;
                    }
                    if let Some(wifi) = self.wifi.as_ref().filter(|wifi| wifi.profile().is_some()) {
                        ui.label(format!(
                            "{} · {}",
                            tr("Transfer active Wi-Fi profile to the installation"),
                            wifi.ssid().unwrap_or("Wi-Fi")
                        ));
                    }
                    ui.label(tr(
                        "Selected Vetrune packages are applied during the final installer stage.",
                    ));
                    ui.label(tr(
                        "Keep the Live USB connected until the distribution installer finishes.",
                    ));
                    ui.colored_label(rgb(0x9c4819),tr("Back up your files. Review the disk and partition changes before confirming installation."));
                    ui.checkbox(
                        &mut self.accepted,
                        tr("Continue with the distribution installer"),
                    );
                }
                1 | 6 => {
                    let Some(pkg) = &self.package else { return };
                    card(ui, |ui| {
                        for (k, v) in [
                            ("System", pkg.distro.clone()),
                            (
                                "Package version",
                                format!("{}  {}  ·  {}", pkg.name, pkg.version, pkg.architecture),
                            ),
                            ("Package manager", pkg.manager.clone()),
                            (
                                "Package size",
                                format!("{:.1} MiB", pkg.size as f64 / 1048576.),
                            ),
                        ] {
                            ui.horizontal_wrapped(|ui| {
                                ui.add_sized([155., 22.], Label::new(RichText::new(tr(k)).weak()));
                                ui.strong(v);
                            });
                        }
                    });
                    if self.page == 1 {
                        ui.colored_label(rgb(0x087856), tr("Package verified"));
                        ui.label(tr("The installer adds a session to your login screen. Your partitions, bootloader and default session stay unchanged."));
                    } else {
                        if let Some(choice) = &self.choice {
                            choice.summary(ui);
                        }
                        if self.fingerprint {
                            ui.strong(tr("Fingerprint support"));
                        }
                        ui.label(tr(
                            "Confirm the installation in the system authentication dialog.",
                        ));
                        ui.checkbox(
                            &mut self.accepted,
                            tr("Allow installation of the selected components"),
                        );
                    }
                }
                5 => {
                    card(ui, |ui| {
                        ui.strong("Vetrune Desktop");
                        ui.label(tr("Wayland session, compositor and built-in applications"));
                    });
                    card(ui, |ui| {
                        ui.checkbox(
                            &mut self.fingerprint,
                            RichText::new(tr("Fingerprint support")).strong(),
                        );
                        ui.label(tr("Install fprintd and the PAM module. Enrol your fingerprint later in Settings."));
                    });
                    ui.label(tr("Some dependencies may need an internet connection."));
                }
                7 if self.system.is_some() => {
                    ui.spinner();
                    ui.label(tr(
                        "The distribution installer will show progress and the final result.",
                    ));
                }
                7 => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(tr(
                            "Please keep this window open until installation finishes.",
                        ));
                    });
                }
                8 if self.preview => {
                    ui.label(tr("Fedora preview finished. The real installer opens Anaconda for disk layout and account creation. No changes were made."));
                }
                8 if self.system.is_some() => {
                    ui.label(tr(
                        "The installer has closed. Check its final message before restarting.",
                    ));
                    ui.label(tr(
                        "Selected Vetrune packages are applied during the final installer stage.",
                    ));
                }
                8 => {
                    ui.label(tr("Save your work and sign out. Choose Vetrune Desktop from the session menu on the login screen."));
                }
                _ => {}
            }
        }
        if !self.logs.is_empty() {
            ui.strong(tr("Setup log"));
            ScrollArea::vertical()
                .id_salt("package-log")
                .stick_to_bottom(true)
                .max_height(225.)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    for line in &self.logs {
                        ui.add(Label::new(RichText::new(line).monospace().size(12.)).wrap());
                    }
                });
        }
    }

    fn footer(&mut self, ui: &mut Ui) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if self.pending.is_some() {
                return;
            }
            let action = if self.error.is_some() {
                "Retry check"
            } else {
                match self.page {
                    0 if self.system.is_some() => "Continue",
                    0 => "Check system",
                    6 if self.preview => "Finish preview",
                    6 if self.system.is_some() => "Open installer",
                    6 => "Install",
                    8 => "Close",
                    _ => "Continue",
                }
            };
            if ui
                .add_enabled(
                    (self.page != 6 || self.preview || self.accepted)
                        && !self.wifi.as_ref().is_some_and(Wifi::busy),
                    theme::palette()
                        .primary_action(RichText::new(tr(action)).size(15.))
                        .min_size(vec2(155., 38.)),
                )
                .clicked()
            {
                if self.error.is_some() || self.page == 0 {
                    self.start(ui.ctx(), false)
                } else if self.page == 6 {
                    self.start(ui.ctx(), true)
                } else if self.page == 8 {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close)
                } else {
                    if self.page == 1
                        && let Some(wifi) = &mut self.wifi
                    {
                        wifi.leave();
                    }
                    self.page += 1
                }
            }
            if self.page > 0
                && self.page < 7
                && !self.wifi.as_ref().is_some_and(Wifi::busy)
                && ui
                    .add(vetrune_ui::action(tr("Back")).min_size(vec2(95., 38.)))
                    .clicked()
            {
                self.error = None;
                self.accepted = false;
                if self.page == 1 {
                    self.wifi = None;
                }
                self.page -= 1;
            }
        });
    }
}
fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    vetrune_ui::frames::card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 9.;
        body(ui)
    });
}
impl eframe::App for Wizard {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        crate::display::watch_output(ctx, &mut self.output_watch);
        self.poll();
        if self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
        }
        SidePanel::left("steps")
            .resizable(false)
            .exact_width(218.)
            .frame(
                Frame::new()
                    .fill(theme::palette().sidebar_fill())
                    .inner_margin(13.),
            )
            .show(ctx, |ui| self.sidebar(ui));
        TopBottomPanel::bottom("navigation")
            .exact_height(72.)
            .frame(
                Frame::new()
                    .fill(theme::palette().background())
                    .inner_margin(Margin::symmetric(28, 12)),
            )
            .show(ctx, |ui| self.footer(ui));
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::palette().background())
                    .inner_margin(28.),
            )
            .show(ctx, |ui| {
                ui.style_mut().override_text_style = Some(TextStyle::Body);
                ui.style_mut()
                    .text_styles
                    .insert(TextStyle::Small, FontId::proportional(13.));
                ui.style_mut()
                    .text_styles
                    .insert(TextStyle::Body, FontId::proportional(16.));
                ScrollArea::vertical()
                    .id_salt(self.page)
                    .show(ui, |ui| self.content(ui));
            });
    }
}
