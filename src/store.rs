//! Distribution package store. Categories are curated package names resolved by the
//! current distribution. Only an explicit search can contact the AUR.
mod updates;
use crate::{
    i18n::{self, tr},
    installer::{
        self, Credentials, Event as InstallEvent, Method, Phase, Progress, Remember, Secret,
    },
    packages::{self, Distro, Package},
    theme,
};
use eframe::egui::*;
use std::{
    fs,
    sync::mpsc::{self, Receiver, TryRecvError},
};

use crate::packages::{catalog::GROUPS, popular};
use vetrune_ui::layout;

type ResultSet = (Vec<Package>, Vec<String>);

fn ranked_catalog(distro: Distro, ranking: &popular::Ranking) -> ResultSet {
    let names: Vec<_> = ranking.names.iter().take(100).map(String::as_str).collect();
    let (mut items, warnings) = packages::category(distro, &names);
    items.sort_by_key(|p| names.iter().position(|name| *name == p.name));
    items.dedup_by(|a, b| a.name == b.name);
    items.truncate(24);
    (items, warnings)
}
struct Transaction {
    name: String,
    source: String,
    version: String,
    events: Receiver<InstallEvent>,
    progress: Progress,
}

impl Transaction {
    fn start(
        ctx: &Context,
        distro: Distro,
        pkg: Package,
        method: Method,
        credentials: Credentials,
        reuse: Remember,
    ) -> Self {
        Self {
            name: pkg.name.clone(),
            source: pkg.source.clone(),
            version: pkg.version.clone(),
            events: installer::start_with_method(
                ctx.clone(),
                distro,
                pkg,
                method,
                credentials,
                reuse,
            ),
            progress: Progress::default(),
        }
    }
    fn show(&self, ui: &mut Ui) {
        let progress = &self.progress;
        let accent = theme::accent();
        vetrune_ui::frames::card()
            .fill(accent.gamma_multiply(0.055))
            .inner_margin(Margin::symmetric(13, 10))
            .corner_radius(14)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr(progress.phase.label()))
                            .strong()
                            .color(accent),
                    );
                    let mut info = self.name.clone();
                    if !progress.detail.is_empty() && progress.detail != self.name {
                        info.push_str("  ·  ");
                        info.push_str(&progress.detail);
                    }
                    ui.add_sized(
                        [(ui.available_width() - 60.).max(1.), 20.],
                        Label::new(info).truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(percent) = progress.percent {
                            ui.label(RichText::new(format!("{percent}%")).strong().color(accent));
                        } else {
                            ui.add(Spinner::new().size(15.).color(accent));
                        }
                    });
                });
                ui.add_space(3.);
                ui.columns(2, |columns| {
                    for (index, (phase, title)) in [
                        (Phase::Download, "Download"),
                        (Phase::Install, "Installation"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let col = &mut columns[index];
                        let complete = matches!(
                            (phase, progress.phase),
                            (
                                Phase::Download,
                                Phase::Checking | Phase::Install | Phase::Verifying
                            ) | (Phase::Install, Phase::Verifying)
                        );
                        let active = phase == progress.phase;
                        let amount = if complete {
                            1.
                        } else if active {
                            f32::from(progress.percent.unwrap_or(0)) / 100.
                        } else {
                            0.
                        };
                        let ink = if complete {
                            theme::rgb(0x227c50)
                        } else if active {
                            accent
                        } else {
                            Color32::from_gray(125)
                        };
                        col.add(
                            ProgressBar::new(amount)
                                .desired_height(6.)
                                .fill(ink)
                                .corner_radius(3),
                        );
                        col.label(RichText::new(tr(title)).size(12.).color(ink));
                    }
                });
            });
        ui.add_space(5.);
    }
}

struct PasswordPrompt {
    reply: mpsc::Sender<(Secret, Remember)>,
    secret: Secret,
    focus: bool,
    remember: Remember,
    can_save: bool,
}

struct Store {
    updates: Option<updates::Panel>,
    distro: Distro,
    aur: bool,
    group: usize,
    query: String,
    submitted: String,
    installed: bool,
    items: Vec<Package>,
    installed_indices: Vec<usize>,
    warnings: Vec<String>,
    pending: Option<Receiver<ResultSet>>,
    ranking: Option<Receiver<ResultSet>>,
    ranked: bool,
    watch: crate::watch::Watch,
    initial: bool,
    save_error: bool,
    confirm: Option<(Package, Option<String>)>,
    install_method: Method,
    transaction: Option<Transaction>,
    auth: Option<PasswordPrompt>,
    credentials: Credentials,
    reuse: Remember,
    has_keyring_entry: bool,
    forgetting: Option<Receiver<bool>>,
    credential_warning: Option<&'static str>,
    result: Option<(&'static str, String)>,
    arch_event_seen: Option<String>,
}

fn preference() -> std::path::PathBuf {
    crate::preferences::path("store-aur")
}

pub fn run() -> eframe::Result {
    let distro = packages::detect();
    let aur = distro == Distro::Arch
        && fs::read_to_string(preference())
            .ok()
            .is_some_and(|s| s.trim() == "1");
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-store")
            .with_title(tr("App Store"))
            .with_inner_size(crate::display::window([930., 620.]))
            .with_min_inner_size(crate::display::minimum([420., 360.]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-store",
        opts,
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(Store {
                updates: packages::updates::available().then(updates::Panel::default),
                distro,
                aur,
                group: 0,
                query: String::new(),
                submitted: String::new(),
                installed: false,
                items: Vec::new(),
                installed_indices: Vec::new(),
                warnings: Vec::new(),
                pending: None,
                ranking: None,
                ranked: false,
                watch: Default::default(),
                initial: true,
                save_error: false,
                confirm: None,
                install_method: installer::preferred_method(distro),
                transaction: None,
                auth: None,
                credentials: Credentials::default(),
                reuse: Remember::Never,
                has_keyring_entry: Credentials::has_keyring_entry(),
                forgetting: None,
                credential_warning: None,
                result: None,
                arch_event_seen: (distro == Distro::Arch)
                    .then(packages::updates::packages_event)
                    .flatten()
                    .map(|event| event.token),
            }))
        }),
    )
}
impl Store {
    fn poll_arch_event(&mut self, ctx: &Context) {
        let Some(event) = packages::updates::packages_event() else {
            return;
        };
        if self.arch_event_seen.as_ref() == Some(&event.token) {
            return;
        }
        self.arch_event_seen = Some(event.token);
        self.pending = None;
        self.ranking = None;
        self.items.clear();
        self.installed_indices.clear();
        self.warnings.clear();
        if let Some(panel) = self.updates.as_mut() {
            panel.on_arch_event(ctx);
        }
        if self.transaction.is_none() && self.distro != Distro::Unsupported {
            self.load(ctx);
        }
    }

    fn set_items(&mut self, items: Vec<Package>) {
        self.installed_indices = items
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.installed.then_some(i))
            .collect();
        self.items = items;
    }

    fn load(&mut self, ctx: &Context) {
        if self.pending.is_some() || self.distro == Distro::Unsupported {
            return;
        }
        self.submitted = self.query.trim().to_owned();
        self.items.clear();
        self.installed_indices.clear();
        self.warnings.clear();
        let (distro, aur, group, query) =
            (self.distro, self.aur, self.group, self.submitted.clone());
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.ranking = None;
        let ctx = ctx.clone();
        if query.is_empty() && group == 0 {
            self.ranked = false;
            // Publish cached results immediately. Dropping the receiver when the
            // user switches category prevents a late refresh replacing a search.
            let (refresh_tx, refresh_rx) = mpsc::channel();
            self.ranking = Some(refresh_rx);
            std::thread::spawn(move || {
                let local = popular::load(distro, false);
                let first = ranked_catalog(distro, &local);
                if local.ranked && !first.0.is_empty() {
                    let _ = refresh_tx.send(first.clone());
                }
                let _ = tx.send(first);
                ctx.request_repaint();
                let fresh = popular::load(distro, true);
                if fresh.ranked && fresh != local {
                    let result = ranked_catalog(distro, &fresh);
                    if !result.0.is_empty() {
                        let _ = refresh_tx.send(result);
                    }
                }
                drop(refresh_tx);
                ctx.request_repaint();
            });
            return;
        }
        std::thread::spawn(move || {
            let data = if query.is_empty() {
                packages::category(distro, GROUPS[group].2)
            } else {
                packages::search(distro, &query, aur)
            };
            let _ = tx.send(data);
            ctx.request_repaint();
        });
    }

    fn install_dialogs(&mut self, ctx: &Context) {
        // Without reuse, the demo password dialog itself confirms the package.
        // Never send a saved password until the user confirms the package.
        if installer::demo()
            && self.install_method == Method::Sudo
            && self.reuse == Remember::Never
            && self
                .confirm
                .as_ref()
                .is_some_and(|(_, setup)| setup.is_none())
            && let Some((pkg, _)) = self.confirm.take()
        {
            self.result = None;
            self.transaction = Some(Transaction::start(
                ctx,
                self.distro,
                pkg,
                Method::Sudo,
                self.credentials.clone(),
                Remember::Never,
            ));
        }
        if let Some((pkg, setup)) = &self.confirm {
            let mut proceed = false;
            let modal = Modal::new(Id::new("install-confirm")).frame(vetrune_ui::frames::dialog()).show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 60.).clamp(100.,398.));
                ScrollArea::vertical().max_height((ctx.screen_rect().height()-110.).max(72.)).show(ui, |ui| {
                ui.heading(tr("Confirm installation"));
                ui.add_space(8.);
                ui.strong(format!("{}  ·  {}", pkg.name, pkg.source));
                ui.weak(&pkg.version);
                ui.add_space(6.);
                ui.label(tr("This will install the package and its dependencies."));
                if installer::demo() {
                    ui.label(tr("Changes apply only to this container and are lost when it is recreated."));
                }
                if let Some(cmd) = setup {
                    ui.add_space(8.);
                    ui.label(tr("First set a password for demo in the host terminal, then try again."));
                    ui.monospace(cmd);
                } else if self.distro == Distro::Arch || installer::pkexec_available(self.distro) {
                    ui.add_space(8.);
                    ui.strong(tr("Authentication method"));
                    let polkit = installer::pkexec_available(self.distro);
                    if !polkit && self.install_method == Method::Pkexec {
                        self.install_method = Method::Sudo;
                    }
                    if polkit {
                        ui.radio_value(
                            &mut self.install_method,
                            Method::Pkexec,
                            tr("Fingerprint or system authorization"),
                        );
                        ui.small(tr(
                            "The system authentication dialog offers the methods configured by your administrator.",
                        ));
                    }
                    ui.radio_value(
                        &mut self.install_method,
                        Method::Sudo,
                        tr("Password via sudo"),
                    );
                }
                if self.install_method == Method::Sudo && self.reuse != Remember::Never {
                    ui.add_space(6.);
                    ui.small(tr(if self.reuse == Remember::Minutes {
                        "store.auth.reuse_temp"
                    } else {
                        "store.auth.reuse_keyring"
                    }));
                }
                });
                ui.add_space(14.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(cmd) = setup {
                        if ui
                            .add(theme::palette().secondary(tr("Copy command")))
                            .clicked()
                        {
                            ui.ctx().copy_text(cmd.clone());
                            ui.close();
                        }
                    } else if primary(
                        ui,
                        tr(match self.install_method {
                            Method::Pkexec => "Install with polkit",
                            Method::Sudo => "Install with sudo",
                        }),
                    ) {
                        proceed = true;
                    }
                    if ui.add(theme::palette().secondary(tr("Cancel"))).clicked() {
                        ui.close();
                    }
                });
            });
            if proceed {
                self.result = None;
                self.transaction = Some(Transaction::start(
                    ctx,
                    self.distro,
                    pkg.clone(),
                    self.install_method,
                    self.credentials.clone(),
                    self.reuse,
                ));
                self.confirm = None;
            } else if modal.should_close() {
                self.confirm = None;
            }
        }
        if let Some(PasswordPrompt {
            secret,
            focus,
            remember,
            can_save,
            ..
        }) = &mut self.auth
        {
            let mut submit = false;
            let modal = Modal::new(Id::new("store-auth"))
                .frame(vetrune_ui::frames::dialog())
                .show(ctx, |ui| {
                    ui.set_width((ctx.screen_rect().width() - 60.).clamp(120., 400.));
                    let mut enter = false;
                    ScrollArea::vertical()
                        .max_height((ctx.screen_rect().height() - 110.).max(72.))
                        .show(ui, |ui| {
                            ui.heading(tr("Authentication required"));
                            ui.add_space(6.);
                            if let Some(job) = &self.transaction {
                                ui.strong(format!("{}  ·  {}", job.name, job.source));
                                ui.weak(&job.version);
                                ui.label(tr("This will install the package and its dependencies."));
                            }
                            ui.label(tr(if installer::demo() {
                                "Enter the demo password for this container."
                            } else {
                                "Enter your Linux password for sudo."
                            }));
                            let field = ui.add(
                                TextEdit::singleline(&mut **secret)
                                    .password(true)
                                    .char_limit(512)
                                    .hint_text(tr("Password"))
                                    .desired_width(f32::INFINITY)
                                    .margin(vec2(9., 7.)),
                            );
                            // Password widgets otherwise keep the secret in their undo history.
                            if let Some(mut state) = TextEdit::load_state(ui.ctx(), field.id) {
                                state.clear_undoer();
                                TextEdit::store_state(ui.ctx(), field.id, state);
                            }
                            if *focus {
                                field.request_focus();
                                *focus = false;
                            }
                            enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                            ui.add_space(7.);
                            ui.strong(tr("store.auth.remember"));
                            ui.radio_value(remember, Remember::Never, tr("store.auth.never"));
                            ui.radio_value(remember, Remember::Minutes, tr("store.auth.minutes"));
                            if *can_save {
                                ui.radio_value(remember, Remember::Always, tr("store.auth.always"));
                                if *remember == Remember::Always {
                                    ui.small(tr("store.auth.warning"));
                                }
                            }
                        });
                    ui.add_space(10.);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        submit = ui
                            .add_enabled_ui(!secret.is_empty(), |ui| primary(ui, tr("Install")))
                            .inner
                            || (enter && !secret.is_empty());
                        if ui.add(theme::palette().secondary(tr("Cancel"))).clicked() {
                            ui.close();
                        }
                    });
                });
            if submit {
                if let Some(prompt) = self.auth.take() {
                    let _ = prompt.reply.send((prompt.secret, prompt.remember));
                }
            } else if modal.should_close() {
                self.auth = None;
            }
        }
    }

    fn poll_install(&mut self, ctx: &Context) {
        let Some(job) = &mut self.transaction else {
            return;
        };
        // Drain bursts from dpkg in one frame. A repaint request can cover
        // multiple progress messages and the final database check.
        loop {
            match job.events.try_recv() {
                Ok(InstallEvent::Progress(progress)) => {
                    job.progress = progress;
                    continue;
                }
                Ok(InstallEvent::Password(reply)) => {
                    self.auth = Some(PasswordPrompt {
                        reply,
                        can_save: false,
                        secret: Secret::default(),
                        focus: true,
                        remember: Remember::Never,
                    });
                }
                Ok(InstallEvent::KeyringAvailable) => {
                    if let Some(prompt) = &mut self.auth {
                        prompt.can_save = true;
                    }
                    continue;
                }
                Ok(InstallEvent::CredentialWarning(key)) => {
                    self.credential_warning = Some(key);
                    continue;
                }
                Ok(InstallEvent::Finished(outcome)) => {
                    self.auth = None;
                    self.has_keyring_entry = Credentials::has_keyring_entry();
                    if self.credentials.temporary() {
                        ctx.request_repaint_after(std::time::Duration::from_secs(900));
                    }
                    self.result = match outcome {
                        Ok(()) => Some(("Installation complete", job.name.clone())),
                        Err(("Cancelled", _)) => None,
                        Err(error) => Some(error),
                    };
                    if let Some((status, _)) = &self.result {
                        crate::notifications::send("App Store", "store", tr(status), &job.name);
                    }
                    self.transaction = None;
                    // Discard an in-flight snapshot taken before installation.
                    if self
                        .result
                        .as_ref()
                        .is_some_and(|r| r.0 == "Installation complete")
                    {
                        self.pending = None;
                        let typed = std::mem::replace(&mut self.query, self.submitted.clone());
                        self.load(ctx);
                        self.query = typed;
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.transaction = None;
                    self.auth = None;
                    self.result = Some(("Installation failed", String::new()));
                }
                Err(TryRecvError::Empty) => {}
            }
            break;
        }
    }

    fn navigation(&mut self, ui: &mut Ui, popup: bool) {
        ScrollArea::vertical()
            .id_salt("store-navigation")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.strong(tr("Categories"));
                ui.add_space(7.);
                for (i, (title, key, _)) in GROUPS.iter().enumerate() {
                    let (r, h) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::click());
                    let active = self.group == i
                        && self.submitted.is_empty()
                        && !self.updates.as_ref().is_some_and(|p| p.open);
                    if active || h.hovered() {
                        ui.painter().rect_filled(
                            r,
                            9,
                            if active {
                                theme::selection()
                            } else {
                                Color32::from_black_alpha(11)
                            },
                        );
                    }
                    crate::glyph::draw(
                        ui.painter(),
                        r.left_center() + vec2(16., 0.),
                        16.,
                        key,
                        theme::accent(),
                    );
                    ui.painter().text(
                        r.left_center() + vec2(32., 0.),
                        Align2::LEFT_CENTER,
                        tr(if i == 0 && !self.ranked {
                            "Featured"
                        } else {
                            title
                        }),
                        FontId::proportional(14.),
                        Color32::from_gray(35),
                    );
                    if h.clicked() && self.pending.is_none() {
                        if let Some(panel) = self.updates.as_mut() {
                            panel.open = false;
                        }
                        if popup {
                            ui.close();
                        }
                        self.group = i;
                        self.query.clear();
                        self.load(ui.ctx());
                    }
                }
                ui.add_space(9.);
                ui.separator();
                ui.strong(tr("Sources"));
                match self.distro {
                    Distro::Arch => {
                        ui.label("Arch Linux · pacman");
                        if ui
                            .add_enabled(
                                self.pending.is_none(),
                                Checkbox::new(&mut self.aur, tr("Include AUR")),
                            )
                            .changed()
                        {
                            self.save_error = crate::preferences::write(
                                "store-aur",
                                if self.aur { b"1" } else { b"0" },
                            )
                            .is_err();
                            if !self.aur {
                                let mut items = std::mem::take(&mut self.items);
                                items.retain(|p| p.source != "AUR");
                                self.set_items(items);
                            }
                        }
                        ui.small(tr(
                    "AUR sends searches to aur.archlinux.org. Community recipes are not verified.",
                ));
                        if self.save_error {
                            ui.colored_label(Color32::DARK_RED, tr("Cannot save preference"));
                        }
                    }
                    Distro::Debian => {
                        ui.label("Debian · APT");
                        ui.small(tr("Local package index"));
                    }
                    Distro::Fedora => {
                        ui.label("Fedora · DNF");
                        ui.small(tr("Fedora package repositories"));
                    }
                    Distro::Unsupported => {
                        ui.label(tr("Unsupported distribution"));
                    }
                }
                if self.has_keyring_entry || self.credentials.temporary() {
                    ui.separator();
                    if ui
                        .add_enabled(
                            self.transaction.is_none() && self.forgetting.is_none(),
                            theme::palette().secondary(tr("store.auth.forget")),
                        )
                        .clicked()
                    {
                        let credentials = self.credentials.clone();
                        let (tx, rx) = mpsc::channel();
                        self.forgetting = Some(rx);
                        let ctx = ui.ctx().clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(credentials.forget().is_ok());
                            ctx.request_repaint();
                        });
                    }
                }
                if let Some(key) = self.credential_warning {
                    ui.colored_label(Color32::DARK_RED, tr(key));
                }
            });
    }
    fn catalog(&mut self, ui: &mut Ui, collapsed: bool) {
        let in_updates = self.updates.as_ref().is_some_and(|p| p.open);
        let show_switch = self.distro != Distro::Unsupported
            && self.updates.is_some()
            && self.transaction.is_none();
        ui.horizontal(|ui| {
            if collapsed {
                let (buttons, _) = ui.allocate_exact_size(vec2(70., 24.), Sense::hover());
                crate::accessibility::window_controls(ui, buttons.left_center() + vec2(8., 0.));
                ui.menu_button(tr("Categories"), |ui| {
                    ui.set_width(214.);
                    ui.set_max_height((ui.ctx().screen_rect().height() - 90.).max(100.));
                    self.navigation(ui, true);
                });
            }
            let title = tr(if in_updates {
                "updates.title"
            } else {
                "App Store"
            });
            let switch = tr(if in_updates {
                "App Store"
            } else {
                "updates.title"
            });
            let width = (ui.available_width() - if show_switch { 164. } else { 0. }).max(12.);
            let (r, h) = ui.allocate_exact_size(vec2(width, 34.), Sense::click_and_drag());
            vetrune_ui::window::title_bar(&h);
            if !collapsed || width >= 210. {
                ui.painter().with_clip_rect(r).text(
                    r.left_center(),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::proportional(if collapsed { 18. } else { 21. }),
                    Color32::from_gray(24),
                );
            }
            if show_switch
                && ui
                    .add_sized(
                        [ui.available_width(), 30.],
                        theme::palette().secondary(switch),
                    )
                    .clicked()
            {
                if let Some(panel) = self.updates.as_mut() {
                    if in_updates {
                        panel.open = false;
                        if self.items.is_empty() {
                            self.load(ui.ctx());
                        }
                    } else {
                        panel.show(ui.ctx());
                    }
                }
            }
        });
        if let Some(panel) = self.updates.as_mut().filter(|p| p.open) {
            ui.add_space(9.);
            panel.content(ui);
            return;
        }
        ui.add_space(9.);
        ui.horizontal_wrapped(|ui| {
            let w = (ui.available_width() - 122. - ui.spacing().item_spacing.x * 2.).max(44.);
            let entry = ui.add(
                TextEdit::singleline(&mut self.query)
                    .hint_text(tr("Search all packages"))
                    .desired_width(w)
                    .char_limit(100)
                    .margin(vec2(10., 7.)),
            );
            if self.initial {
                entry.request_focus();
            }
            let enter = entry.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui
                .add_enabled(
                    self.pending.is_none(),
                    theme::palette()
                        .primary(tr("Search"))
                        .corner_radius(14)
                        .min_size(vec2(73., 29.)),
                )
                .clicked()
                || enter
            {
                self.load(ui.ctx());
            }
            if ui.button("×").on_hover_text(tr("Clear search")).clicked() && self.pending.is_none()
            {
                self.query.clear();
                self.load(ui.ctx());
            }
        });
        ui.add_space(12.);
        ui.horizontal_wrapped(|ui| {
            let title = if self.submitted.is_empty() {
                if self.group == 0 && self.ranked {
                    format!(
                        "{} · {}",
                        tr("Popular"),
                        match self.distro {
                            Distro::Arch => "Arch Pkgstats",
                            Distro::Debian => "Debian Popcon",
                            Distro::Fedora => "Fedora catalog",
                            Distro::Unsupported => "",
                        }
                    )
                } else if self.group == 0 {
                    tr("Featured").into()
                } else {
                    tr(GROUPS[self.group].0).to_string()
                }
            } else {
                format!("{} · {}", tr("Search"), self.submitted)
            };
            ui.add_sized(
                [(ui.available_width() - 150.).max(48.), 24.],
                Label::new(RichText::new(&title).size(16.).strong())
                    .halign(Align::Min)
                    .truncate(),
            )
            .on_hover_text(&title);
            ui.checkbox(&mut self.installed, tr("Installed only"));
        });
        ui.add_space(6.);
        if let Some(job) = &self.transaction {
            job.show(ui);
        } else if let Some((key, detail)) = &self.result {
            let mut dismiss = false;
            ui.horizontal(|ui| {
                dismiss = ui.small_button("×").clicked();
                let color = if *key == "Installation complete" {
                    theme::rgb(0x177442)
                } else {
                    Color32::DARK_RED
                };
                let mut message = tr(key).to_owned();
                if !detail.is_empty() {
                    message.push_str(" · ");
                    message.push_str(detail);
                }
                ui.add(Label::new(RichText::new(&message).color(color)).truncate())
                    .on_hover_text(&message);
            });
            if dismiss {
                self.result = None;
            }
        }
        for msg in &self.warnings {
            ui.colored_label(Color32::from_rgb(146, 70, 13), tr(msg));
        }
        if self.pending.is_some() {
            ui.spinner();
            return;
        }
        if self.distro == Distro::Unsupported {
            ui.label(tr("Unsupported distribution"));
            return;
        }
        let count = if self.installed {
            self.installed_indices.len()
        } else {
            self.items.len()
        };
        if count == 0 {
            ui.label(tr("No matching packages"));
            return;
        }
        let narrow = layout::compact(ui, 532.);
        let row_height = if narrow { 90. } else { 76. };
        layout::virtual_list(
            ui,
            ("catalog", self.group, &self.submitted, self.installed),
            row_height,
            count,
            |ui, index, rect| {
                let pkg = &self.items[if self.installed {
                    self.installed_indices[index]
                } else {
                    index
                }];
                let r = rect.shrink2(vec2(5., 1.));
                let button =
                    Rect::from_center_size(r.right_center() - vec2(61., 0.), vec2(116., 30.));
                let h = ui.interact(
                    Rect::from_min_max(r.min, r.max - vec2(127., 0.)),
                    ui.id().with(("copy", &pkg.source, &pkg.name)),
                    Sense::click(),
                );
                let p = ui.painter().clone();
                if h.hovered() {
                    p.rect_filled(r, 10, theme::selection());
                }
                let c = r.left_center() + vec2(29., 0.);
                let hash = pkg
                    .name
                    .bytes()
                    .fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
                p.rect_filled(
                    Rect::from_center_size(c, Vec2::splat(42.)),
                    12,
                    theme::rgb([0x2872cb, 0x6850b7, 0x277a78, 0xad4c71, 0xa75b27][hash % 5]),
                );
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    pkg.name.chars().next().unwrap_or('?').to_ascii_uppercase(),
                    FontId::proportional(22.),
                    Color32::WHITE,
                );
                let content_left = r.left() + 59.;
                let content_right = button.left() - 10.;
                let content_width = (content_right - content_left).max(1.);
                let metadata_width = if narrow {
                    content_width
                } else {
                    content_width * 0.46
                };
                let title_width = if narrow {
                    content_width
                } else {
                    (content_width - metadata_width - 8.).max(1.)
                };
                let top = r.top() + 7.;
                let title_rect =
                    Rect::from_min_size(pos2(content_left, top), vec2(title_width, 19.));
                let metadata_rect = Rect::from_min_size(
                    pos2(
                        content_right - metadata_width,
                        top + if narrow { 19. } else { 0. },
                    ),
                    vec2(metadata_width, 19.),
                );
                let description_rect = Rect::from_min_max(
                    pos2(content_left, metadata_rect.bottom() + 3.),
                    pos2(content_right, r.bottom() - 6.),
                );
                let mut title_job = text::LayoutJob::simple(
                    pkg.name.clone(),
                    FontId::proportional(16.),
                    Color32::from_gray(28),
                    title_rect.width(),
                );
                title_job.wrap.max_rows = 1;
                let title_galley = p.layout_job(title_job);
                p.with_clip_rect(title_rect).galley(
                    title_rect.left_center() - vec2(0., title_galley.size().y * 0.5),
                    title_galley,
                    Color32::from_gray(28),
                );
                let metadata = format!("{} · {}", pkg.source, pkg.version);
                let mut metadata_job = text::LayoutJob::simple(
                    metadata,
                    FontId::proportional(12.),
                    theme::accent(),
                    metadata_rect.width(),
                );
                metadata_job.wrap.max_rows = 1;
                metadata_job.halign = if narrow { Align::LEFT } else { Align::RIGHT };
                let metadata_galley = p.layout_job(metadata_job);
                p.with_clip_rect(metadata_rect).galley(
                    if narrow {
                        metadata_rect.left_top()
                    } else {
                        metadata_rect.right_top()
                    },
                    metadata_galley,
                    theme::accent(),
                );
                let mut description_job = text::LayoutJob::simple(
                    pkg.summary.clone(),
                    FontId::proportional(13.),
                    Color32::from_gray(88),
                    description_rect.width(),
                );
                description_job.wrap.max_rows = 2;
                let description_galley = p.layout_job(description_job);
                p.with_clip_rect(description_rect).galley(
                    description_rect.left_top(),
                    description_galley,
                    Color32::from_gray(88),
                );
                let installing = self.transaction.as_ref().filter(|job| job.name == pkg.name);
                if pkg.installed || pkg.source == "AUR" || installing.is_some() {
                    let (key, color) = if pkg.installed {
                        ("Installed", theme::rgb(0x217845))
                    } else if pkg.source == "AUR" {
                        ("View only", theme::rgb(0xad5417))
                    } else {
                        (
                            match installing.map(|job| job.progress.phase) {
                                Some(Phase::Checking | Phase::Verifying) => "Checking…",
                                Some(phase) => phase.label(),
                                None => "Installing…",
                            },
                            theme::accent(),
                        )
                    };
                    p.rect_filled(button, 15, color.gamma_multiply(0.09));
                    p.text(
                        button.center(),
                        Align2::CENTER_CENTER,
                        tr(key),
                        FontId::proportional(13.),
                        color,
                    );
                } else {
                    let enabled = self.transaction.is_none()
                        && self.forgetting.is_none()
                        && !self.updates.as_ref().is_some_and(|p| p.upgrading());
                    let b = Button::new(RichText::new(tr("Install")).size(14.).strong().color(
                        if enabled {
                            theme::accent()
                        } else {
                            Color32::GRAY
                        },
                    ))
                    .fill(theme::accent().gamma_multiply(0.10))
                    .stroke(Stroke::NONE)
                    .corner_radius(15)
                    .min_size(button.size())
                    .sense(if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    });
                    if ui.place(button, b).clicked() && enabled {
                        self.install_method = installer::preferred_method(self.distro);
                        self.reuse = self.credentials.mode();
                        self.credential_warning = None;
                        self.confirm = Some((pkg.clone(), installer::setup_command()));
                    }
                }
                p.line_segment(
                    [r.left_bottom() + vec2(61., 0.), r.right_bottom()],
                    Stroke::new(1_f32, Color32::from_black_alpha(18)),
                );
                if h.on_hover_text(format!(
                    "{}\n{} · {}\n{}\n{}",
                    pkg.name,
                    pkg.source,
                    pkg.version,
                    pkg.summary,
                    tr("Copy package name")
                ))
                .clicked()
                {
                    ui.ctx().copy_text(pkg.name.clone());
                }
            },
        );
    }
}
impl eframe::App for Store {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let watched = self
            .updates
            .as_ref()
            .map(|_| packages::updates::packages_event_path())
            .into_iter()
            .chain([Credentials::preference_path()])
            .collect();
        if i18n::changed(&mut self.watch, ctx, watched) {
            self.has_keyring_entry = Credentials::has_keyring_entry();
            i18n::refresh();
            if self.updates.is_some() {
                self.poll_arch_event(ctx);
            }
        }
        if self.initial {
            if let Some(panel) = self.updates.as_mut().filter(|_| {
                self.distro == Distro::Unsupported
                    || matches!(
                        std::env::args().nth(1).as_deref(),
                        Some("--arch-updates" | "--updates")
                    )
            }) {
                panel.show(ctx);
            } else {
                self.load(ctx);
            }
        }
        if let Some(panel) = &mut self.updates {
            panel.poll(ctx);
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((items, warnings)) => {
                    self.set_items(items);
                    self.warnings = warnings;
                    self.pending = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.warnings = vec!["Search failed".into()];
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.pending.is_none()
            && let Some(rx) = &self.ranking
        {
            match rx.try_recv() {
                Ok((items, warnings)) => {
                    self.ranked = true;
                    self.set_items(items);
                    self.warnings = warnings;
                    ctx.request_repaint();
                }
                Err(TryRecvError::Disconnected) => self.ranking = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.forgetting {
            match rx.try_recv() {
                Ok(true) => {
                    self.credential_warning = None;
                    self.has_keyring_entry = false;
                    self.forgetting = None;
                }
                Ok(false) | Err(TryRecvError::Disconnected) => {
                    self.credential_warning = Some("store.auth.delete_failed");
                    self.forgetting = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.poll_install(ctx);
        if self.transaction.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.auth = None;
        }
        CentralPanel::default()
            .frame(Frame::NONE.inner_margin(7))
            .show(ctx, |ui| {
                vetrune_ui::window::resizable_frame(ui);
                let (side, body) = layout::split_panes(ui, 206., 22., 510.);
                let palette = theme::palette();
                if let Some(side) = side {
                    palette.sheet(
                        ui,
                        side,
                        Color32::WHITE,
                        theme::classic() || !crate::windows::wayland(),
                    );
                    ui.scope_builder(UiBuilder::new().max_rect(side.shrink(15.)), |ui| {
                        let (buttons, _) = ui.allocate_exact_size(vec2(64., 18.), Sense::hover());
                        crate::accessibility::window_controls(
                            ui,
                            buttons.left_center() + vec2(6., 0.),
                        );
                        ui.add_space(20.);
                        self.navigation(ui, false);
                    });
                } else {
                    ui.painter()
                        .rect_filled(ui.max_rect().expand(7.), 22, palette.background());
                }
                let padding = if side.is_none() {
                    vec2(3., 3.)
                } else {
                    vec2(8., 8.)
                };
                ui.scope_builder(UiBuilder::new().max_rect(body.shrink2(padding)), |ui| {
                    vetrune_ui::frames::card()
                        .inner_margin(if side.is_some() { 15 } else { 10 })
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.catalog(ui, side.is_none());
                        });
                });
            });
        self.install_dialogs(ctx);
        self.initial = false;
    }
}

fn primary(ui: &mut Ui, title: &str) -> bool {
    ui.add(
        theme::palette()
            .primary(RichText::new(title).strong())
            .corner_radius(15)
            .min_size(vec2(114., 30.)),
    )
    .clicked()
}
