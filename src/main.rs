mod accessibility;
mod app_data;
mod appicons;
mod arch_install;
#[cfg(target_os = "linux")]
mod bluetooth;
mod brand;
mod browser;
mod calendar;
mod controls;
mod desk;
mod device_cmd;
mod display;
mod distro;
#[cfg(target_os = "linux")]
mod distro_install;
mod dock;
mod editor;
mod fileops;
mod files;
mod fingerprint;
mod foldericons;
mod gallery;
mod graphics;
mod greeter;
mod i18n;
mod installer;
#[allow(dead_code)] // Some profile operations are used only by the compositor.
#[path = "../shared/keyboard.rs"]
mod keyboard;
mod keyboard_settings;
#[cfg(target_os = "linux")]
mod keyring;
#[path = "../shared/landscape.rs"]
mod landscape;
mod laptop;
mod launcher;
mod levels;
mod login;
mod mail;
mod material;
mod menubar;
mod mixer;
mod monitor;
#[path = "../shared/monitors.rs"]
mod monitors;
#[cfg(target_os = "linux")]
mod nearby;
mod network;
mod network_modes;
mod notes;
mod notifications;
mod packages;
mod pins;
mod places;
#[cfg(target_os = "linux")]
mod polkit;
#[cfg(target_os = "linux")]
mod portal;
mod power;
#[path = "../shared/preferences.rs"]
mod preferences;
mod preview;
mod printing;
mod proxy;
mod radios;
mod recovery;
mod screens;
mod security;
#[path = "../shared/session_proxy.rs"]
mod session_proxy;
mod settings;
#[cfg(target_os = "linux")]
mod share;
mod storage;
mod store;
mod syntax;
mod sysinfo;
#[cfg(target_os = "linux")]
mod teleport;
mod terminal;
mod theme;
#[cfg(target_os = "linux")]
mod tools;
mod tour;
mod tour_art;
mod tray;
mod vpn;
mod wallpapers;
mod watch;
mod windows;
use eframe::egui::*;
use vetrune_ui::glyph;

#[derive(Default)]
struct Shell {
    checked_welcome: bool,
    cfg: settings::Config,
    sent_buttons: Option<vetrune_ui::window::ButtonColors>,
    status: std::sync::Arc<std::sync::Mutex<menubar::StatusArea>>,
    desktop: desk::Desktop,
    brand: Option<distro::Brand>,
    layout: String,
    wallpaper: Option<(TextureHandle, TextureHandle)>,
    dock: dock::Dock,
    trash_count: usize,
    error: String,
    overlay: Option<(Rect, windows::OverlayKind)>,
    clients: Vec<windows::WindowInfo>,
    watch: watch::Watch,
    feed: windows::Feed,
    shell_resize: Option<(Vec2, Vec2)>,
}

fn landscape(ctx: &Context, variant: usize) -> (TextureHandle, TextureHandle) {
    let (width, height) = display::size();
    if let Some(pixels) = wallpapers::pixels(variant, width, height) {
        return upload_landscape(ctx, pixels);
    }
    let mut pixels = Vec::with_capacity(width * height);
    for j in 0..height {
        for i in 0..width {
            let (x, y) = (i as f32 / width as f32, j as f32 / height as f32);
            let [r, g, b] = landscape::color(x, y, variant);
            pixels.push(Color32::from_rgb(r, g, b));
        }
    }
    upload_landscape(ctx, pixels)
}
fn upload_landscape(ctx: &Context, pixels: Vec<Color32>) -> (TextureHandle, TextureHandle) {
    notifications::remember_wallpaper(ctx, &pixels, display::size());
    let dock = material::dock_texture(ctx, &pixels);
    let bg = ctx.load_texture(
        "coast",
        ColorImage::new(display::size().into(), pixels),
        TextureOptions::LINEAR,
    );
    (bg, dock)
}

impl eframe::App for Shell {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if display::resize_shell(ctx) {
            self.wallpaper = None;
            self.overlay = None;
            windows::overlay(None);
            ctx.request_repaint();
        }
        // The shell surface must be mapped before a second toplevel starts.
        if !self.checked_welcome && std::env::var_os("VETRUNE_RECOVERING").is_none() {
            if ctx.cumulative_frame_nr() == 0 {
                ctx.request_repaint();
            } else {
                self.checked_welcome = true;
                let live = std::env::var_os("VETRUNE_LIVE_INSTALL").is_some_and(|s| s == "1");
                let welcome = if std::env::var_os("VETRUNE_LIVE_STARTED").is_some()
                    && (live || arch_install::live_available())
                {
                    std::env::current_exe().and_then(|exe| {
                        let mut child = std::process::Command::new(exe)
                            .arg(if live {
                                "--live-install"
                            } else {
                                "--arch-install"
                            })
                            .spawn()?;
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                        Ok(())
                    })
                } else if std::env::var("VETRUNE_GALLERY").as_deref() == Ok("1") {
                    gallery::launch()
                } else {
                    tour::launch(true)
                };
                if let Err(e) = welcome {
                    self.error = e.to_string();
                }
            }
        }
        self.status.lock().unwrap().notifications.update(ctx);
        let feed = self.feed.take(ctx);
        let windows_changed = feed.is_some();
        if let Some((layout, clients, workspace)) = feed {
            self.status.lock().unwrap().workspace = workspace;
            self.layout = layout;
            self.clients = clients;
        }
        let mut paths = vec![
            settings::config_path(),
            preferences::path(keyboard::FILE),
            desk::desktop_path(),
            preferences::path(pins::Location::Desktop.key()),
            preferences::path(pins::Location::Dock.key()),
        ];
        paths.extend(launcher::desktop_directories());
        paths.extend(fileops::trash_dirs().map(|(files, _)| files));
        let previous_scale = display::scale();
        let previous_size = display::size();
        let refresh = i18n::changed(&mut self.watch, ctx, paths);
        if display::fractional_scale_mode() && windows::wayland() {
            // winit may size the first buffer using the ceiling wl_output
            // scale before the fractional preferred scale arrives. Repair
            // only the shell, once per mismatched size, never client windows.
            let actual = ctx.screen_rect().size();
            let (width, height) = display::size();
            let target = (vec2(width as f32, height as f32) / ctx.pixels_per_point()).ceil();
            let mismatch = (target - actual).abs().max_elem() > 1.;
            let request = mismatch.then_some((actual, target));
            if mismatch && self.shell_resize != request {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(target));
            }
            self.shell_resize = request;
        }
        if previous_scale != display::scale() || previous_size != display::size() {
            self.wallpaper = None;
            self.overlay = None;
            windows::overlay(None);
            ctx.request_repaint();
        }
        if refresh {
            i18n::refresh();

            if let Ok(profile) = keyboard::Keyboard::load() {
                self.status.lock().unwrap().keyboard = profile;
            }
            self.trash_count = fileops::trash_count();
            let next = settings::Config::load();
            #[cfg(target_os = "linux")]
            if next.app_scheme != self.cfg.app_scheme
                || next.accent != self.cfg.accent
                || next.theme != self.cfg.theme
                || next.theme_epoch != self.cfg.theme_epoch
            {
                portal::settings::refresh();
            }
            if next.wallpaper != self.cfg.wallpaper
                || next.theme != self.cfg.theme
                || next.theme_epoch != self.cfg.theme_epoch
            {
                self.wallpaper = None;
            }
            let buttons = theme::window_buttons();
            if self.sent_buttons != Some(buttons) {
                windows::set_window_buttons(buttons);
                self.sent_buttons = Some(buttons);
            }
            self.cfg = next;
        }
        let tex = self
            .wallpaper
            .get_or_insert_with(|| landscape(ctx, self.cfg.wallpaper))
            .clone();
        CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
            let r = ui.max_rect();
            let p = ui.painter().clone();
            p.image(
                tex.0.id(),
                r,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );

            let variant = self.cfg.wallpaper;
            let bottom = f32::from(dock::reserve(&self.cfg)) + 4.;
            let area = Rect::from_min_max(r.min + vec2(0., 32.), r.max - vec2(0., bottom));
            self.desktop.show(ui, area, refresh);
            let brand = self.brand.get_or_insert_with(|| distro::Brand::load(ctx));
            menubar::show(
                ui,
                &self.clients,
                &mut self.cfg,
                &self.layout,
                brand,
                &self.status,
            );
            if variant != self.cfg.wallpaper {
                self.wallpaper = None;
            }
            self.dock.show(
                ui,
                &tex.1,
                &self.cfg,
                &self.clients,
                self.trash_count,
                refresh,
                windows_changed,
                &mut self.error,
            );
            if !self.error.is_empty() {
                p.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    &self.error,
                    FontId::proportional(18.),
                    Color32::WHITE,
                );
            }
        });
        // The detached panel owns only its own menus.  Everything rendered by
        // the root context (Dock, desktop dialogs and notification banners)
        // continues to use the existing root overlay protocol.
        let popup = ctx.memory(|m| {
            m.areas()
                .visible_layer_ids()
                .into_iter()
                .filter(|l| l.order == Order::Foreground && l.id != notifications::banner_id())
                .filter_map(|l| m.area_rect(l.id))
                .filter(|r| r.is_positive() && r.width() < 800.)
                .max_by_key(|r| r.area() as i32)
        });
        let overlay = if let Some(rect) = popup {
            let kind = if Popup::is_id_open(ctx, notifications::center_id()) {
                windows::OverlayKind::Center
            } else {
                windows::OverlayKind::Menu
            };
            Some((rect, kind))
        } else if menubar::panel_center_open(&self.status) {
            None
        } else {
            self.status
                .lock()
                .unwrap()
                .notifications
                .banner(ctx)
                .map(|r| (r, windows::OverlayKind::Banner))
        };
        if self.overlay != overlay {
            self.overlay = overlay;
            windows::overlay(overlay.map(|(r, kind)| {
                let scale = display::physical_pixels_per_point(ctx);
                (Rect::from_min_max(r.min * scale, r.max * scale), kind)
            }));
        }
    }
}

fn class_matches(class: &str, expected: &str) -> bool {
    class.split('.').any(|part| {
        part.eq_ignore_ascii_case(expected)
            || (expected == "vetrune-settings" && part == "vetrune-displays")
    })
}

fn install_fonts(ctx: &Context) {
    // A pending zoom rescales egui's previous screen rect. Before the first
    // pass that is a 10,000-point placeholder, so Files could decode thousands
    // of invisible thumbnails. Let egui-winit size the first pass at our scale.
    let zoom = display::zoom();
    if ctx.cumulative_pass_nr() == 0 {
        ctx.options_mut(|options| options.zoom_factor = zoom);
    } else {
        ctx.set_zoom_factor(zoom);
    }
    let mut fonts = FontDefinitions::default();
    for (name, family, file) in [
        ("UI", FontFamily::Proportional, "/etc/vetrune-ui-font"),
        ("Mono", FontFamily::Monospace, "/etc/vetrune-mono-font"),
    ] {
        if let Some(asset) = theme::font(name, file) {
            let mut data = FontData::from_owned(asset.bytes);
            data.index = asset.index;
            fonts.font_data.insert(name.into(), data.into());
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.into());
        }
    }

    // Keep CJK and emoji as shared fallbacks for both text families. The
    // required glyphs are validated from outlines in `theme::fallback`, and a
    // TTC face index is preserved in the FontData instead of assuming face 0.
    let mut fallbacks = Vec::new();
    if let Some(asset) = theme::fallback("CJK", &['中', '日', '한']) {
        fallbacks.push(("Vetrune-CJK", asset));
    } else {
        for (name, required) in [
            ("Vetrune-CJK-ZH", ['中']),
            ("Vetrune-CJK-JA", ['日']),
            ("Vetrune-CJK-KO", ['한']),
        ] {
            if let Some(asset) = theme::fallback("CJK", &required) {
                fallbacks.push((name, asset));
            }
        }
    }
    if let Some(asset) = theme::fallback("Emoji", &['☕', '✓', '⚙']) {
        fallbacks.push(("Vetrune-Emoji", asset));
    }
    for (name, asset) in fallbacks {
        let mut data = FontData::from_owned(asset.bytes);
        data.index = asset.index;
        fonts.font_data.insert(name.into(), data.into());
        vetrune_ui::append_font_fallback(&mut fonts, name);
    }
    notes::fonts::extend(ctx, &mut fonts);
    ctx.set_fonts(fonts);
}

// Only map known entry points. Never record argv, user-supplied paths or URLs.
fn diagnostics_component() -> Option<&'static str> {
    let executable = std::env::args_os().next().map(std::path::PathBuf::from);
    let binary = executable
        .as_deref()
        .and_then(std::path::Path::file_name)
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix("vetrune-"));
    let arg = std::env::args_os().nth(1);
    let name = binary
        .or_else(|| arg.as_deref()?.to_str()?.strip_prefix("--"))
        .unwrap_or("desktop");
    match name {
        "hardware-json" | "power-json" | "print-resolution" | "measure" | "frames"
        | "apply-live-plan" | "sync-xvfb" => None,
        "energy" => Some("monitor"),
        "power-daemon" | "power-profile" | "power-experimental" => Some("power"),
        "diagnostics" | "displays" | "security" | "vpn" | "proxy" | "dock" | "bluetooth"
        | "sound" => Some("settings"),
        "terminal-profile" => Some("terminal"),
        "search" => Some("apps"),
        "ui-gallery" => Some("gallery"),
        "portal-dialog" | "share-display" => Some("portal"),
        "polkit-dialog" => Some("polkit"),
        "arch-install"
        | "arch-install-preview"
        | "fedora-install-preview"
        | "debian-install-preview"
        | "live-install" => Some("installer"),
        "gpu-relay" => Some("relay"),
        "recovery-shell" => Some("recovery"),
        "welcome" => Some("tour"),
        _ => Some(
            vetrune_log::COMPONENTS
                .iter()
                .copied()
                .find(|&s| s == name)
                .unwrap_or("desktop"),
        ),
    }
}

fn main() -> eframe::Result {
    let _log = diagnostics_component().and_then(vetrune_log::init);
    let result = run_desktop();
    if result.is_err() {
        vetrune_log::error("failed");
    }
    result
}

fn run_desktop() -> eframe::Result {
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--power-daemon")
    {
        if let Err(error) = power::serve() {
            eprintln!("Vetrune Power: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--power-experimental")
    {
        let enabled = match std::env::args_os().skip(2).collect::<Vec<_>>().as_slice() {
            [arg] if arg == "on" => true,
            [arg] if arg == "off" => false,
            _ => {
                eprintln!("Usage: desktop --power-experimental on|off");
                std::process::exit(2);
            }
        };
        if let Err(error) = power::set_experimental(enabled) {
            eprintln!("Vetrune Power: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--sync-xvfb")
    {
        if let Err(e) = display::xvfb::sync() {
            eprintln!("Could not match the Xvfb output to the screen: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--gpu-relay")
    {
        if let Err(e) = graphics::host::serve() {
            eprintln!("Vetrune GPU relay: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--polkit-dialog")
    {
        i18n::refresh();
        return polkit::run_dialog();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--power-profile")) {
        let mut args = std::env::args_os().skip(2);
        let value = args.next();
        let mode = value
            .as_deref()
            .and_then(|s| s.to_str())
            .filter(|_| args.next().is_none())
            .unwrap_or_default();
        if let Err(error) = power::select_profile(mode) {
            eprintln!(
                "Vetrune Power: {error}\nUsage: desktop --power-profile automatic|auto-boost|adaptive|power-saver|endurance|balanced|performance"
            );
            std::process::exit(1)
        }
        println!("Saved Vetrune power preference: {mode}");
        return Ok(());
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--hardware-json")
    {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        let root = match args.as_slice() {
            [] => std::path::Path::new("/sys"),
            [flag, path] if flag == "--sysfs" && std::path::Path::new(path).is_dir() => {
                std::path::Path::new(path)
            }
            _ => {
                eprintln!("Usage: desktop --hardware-json [--sysfs DIRECTORY]");
                std::process::exit(2)
            }
        };
        let mut report = laptop::Hardware::scan(root).report();
        report["arch_graphics_candidates"] = arch_install::graphics_candidates(root);
        if let Err(err) = serde_json::to_writer_pretty(std::io::stdout().lock(), &report) {
            eprintln!("Vetrune: {err}");
            std::process::exit(1);
        }
        println!();
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--power-json")) {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        let root = match args.as_slice() {
            [] => None,
            #[cfg(target_os = "linux")]
            [flag] if flag == "--wait-event" => {
                if let Err(error) = power::wait_event() {
                    eprintln!("Vetrune Power: {error}");
                    std::process::exit(1);
                }
                None
            }
            [flag, path] if flag == "--sysfs" && std::path::Path::new(path).is_dir() => {
                Some(std::path::Path::new(path))
            }
            _ => {
                eprintln!("Usage: desktop --power-json [--sysfs DIRECTORY | --wait-event (Linux)]");
                std::process::exit(2)
            }
        };
        if let Err(err) = serde_json::to_writer_pretty(
            std::io::stdout().lock(),
            &power::Sample::diagnostics(root),
        ) {
            eprintln!("Vetrune Power: {err}");
            std::process::exit(1);
        }
        println!();
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--apply-live-plan")) {
        if let Err(e) = distro_install::live::apply() {
            eprintln!("Vetrune: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if distro_install::bundled() {
        i18n::refresh();
        return distro_install::run();
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .next()
        .is_some_and(|s| std::path::Path::new(&s).ends_with("desktop"))
    {
        tools::dispatch();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--print-resolution")) {
        let (w, h) = display::size();
        println!("{w}x{h}");
        return Ok(());
    }
    i18n::refresh();
    let exe = std::env::args_os().next().map(std::path::PathBuf::from);
    let binary = exe
        .as_deref()
        .and_then(std::path::Path::file_name)
        .and_then(|s| s.to_str());
    let mode = std::env::args_os().nth(1);
    let command = match binary {
        Some(name) if name.starts_with("vetrune-") => Some(name),
        _ => mode.as_deref().and_then(|s| s.to_str()),
    };
    match command {
        Some("--terminal-profile") => return terminal::run(),
        Some("--recovery-shell") => return recovery::run(),
        #[cfg(target_os = "linux")]
        Some("--share" | "vetrune-share") => {
            if windows::activate_existing(share::ID) {
                return Ok(());
            }
            return teleport::run(true);
        }
        #[cfg(target_os = "linux")]
        Some("--teleport" | "vetrune-teleport") => {
            if windows::activate_existing(teleport::ID) {
                return Ok(());
            }
            return teleport::run(false);
        }
        Some("--ui-gallery" | "vetrune-ui-gallery") => {
            if windows::activate_existing(gallery::ID) {
                return Ok(());
            }
            return gallery::run();
        }
        Some("vetrune-calendar" | "--calendar") => {
            if windows::activate_existing("vetrune-calendar") {
                return Ok(());
            }
            return calendar::run();
        }
        Some("vetrune-print" | "--print") => {
            let arg = std::env::args_os().nth(if command == Some("--print") { 2 } else { 1 });
            if arg.is_none() && windows::activate_existing("vetrune-print") {
                return Ok(());
            }
            return printing::run(arg);
        }
        Some("vetrune-notes" | "--notes") => {
            if windows::activate_existing("vetrune-notes") {
                return Ok(());
            }
            return notes::run();
        }
        Some("vetrune-mail" | "--mail") => {
            if windows::activate_existing("vetrune-mail") {
                return Ok(());
            }
            return mail::run();
        }
        _ => {}
    }
    let mut args = std::env::args_os();
    if args
        .next()
        .is_some_and(|s| std::path::Path::new(&s).ends_with("vetrune-editor"))
    {
        return editor::run(args.next().map(Into::into));
    }
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--editor")) {
        return editor::run(args.next().map(Into::into));
    }
    match std::env::args().nth(1).as_deref() {
        #[cfg(target_os = "linux")]
        Some("--portal-dialog") => return portal::dialog(),
        #[cfg(target_os = "linux")]
        Some("--share-display") => return portal::share_display(),
        Some("--settings" | "--security" | "--diagnostics") => return settings::run(),
        Some("--tour") => return tour::run(false),
        Some("--welcome") => return tour::run(true),
        #[cfg(target_os = "linux")]
        Some("--live-install") if !distro::is_arch() => {
            return distro_install::run_live();
        }
        #[cfg(target_os = "linux")]
        Some("--debian-install-preview") => return arch_install::preview_debian(),
        #[cfg(target_os = "linux")]
        Some("--fedora-install-preview") => return distro_install::preview_fedora(),
        Some("--arch-install-preview") => return arch_install::run(true),
        Some("--arch-install" | "--live-install") => return arch_install::run(false),
        Some("--store") => return store::run(),
        Some("--arch-updates" | "--updates") if packages::updates::available() => {
            return store::run();
        }
        Some(
            "--arch-upgrade" | "--system-upgrade" | "--refresh-apt" | "--firmware-check"
            | "--firmware-update",
        ) if packages::updates::available() => {
            return terminal::system_upgrade();
        }
        Some(
            "--arch-upgrade" | "--arch-updates" | "--system-upgrade" | "--updates"
            | "--refresh-apt" | "--firmware-check" | "--firmware-update",
        ) => {
            eprintln!("Updates require a supported installed Linux session.");
            return Ok(());
        }
        Some("--energy") => return monitor::run(true),
        Some("--monitor") => return monitor::run(false),
        Some("--greeter-preview") => return greeter::run(true),
        Some("--greeter") => {
            if !cfg!(target_os = "linux") || std::env::var_os("GREETD_SOCK").is_none() {
                eprintln!(
                    "The login screen requires a Linux greetd session. Use --greeter-preview for a read-only preview."
                );
                std::process::exit(2);
            }
            return greeter::run(false);
        }
        _ => (),
    }
    if std::env::args_os()
        .next()
        .is_some_and(|s| std::path::Path::new(&s).ends_with("vetrune-store"))
    {
        return store::run();
    }
    if std::env::args_os()
        .next()
        .is_some_and(|s| std::path::Path::new(&s).ends_with("vetrune-monitor"))
    {
        return monitor::run(false);
    }
    if matches!(command, Some("vetrune-apps" | "--apps" | "--search")) {
        if windows::activate_existing("vetrune-apps") {
            return Ok(());
        }
        return launcher::run(mode.as_deref() == Some(std::ffi::OsStr::new("--search")));
    }
    if std::env::args_os()
        .next()
        .is_some_and(|s| std::path::Path::new(&s).ends_with("vetrune-terminal"))
        || std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--terminal")
    {
        return terminal::run();
    }
    if std::env::args_os()
        .next()
        .is_some_and(|s| std::path::Path::new(&s).ends_with("vetrune-settings"))
    {
        return settings::run();
    }
    if std::env::args_os()
        .next()
        .is_some_and(|s| std::path::Path::new(&s).ends_with("vetrune-files"))
        || std::env::args_os()
            .nth(1)
            .is_some_and(|arg| arg == "--files")
    {
        return browser::run();
    }
    #[cfg(target_os = "linux")]
    polkit::start();
    #[cfg(target_os = "linux")]
    accessibility::autostart();
    #[cfg(target_os = "linux")]
    portal::start();
    #[cfg(target_os = "linux")]
    storage::start_automount();
    vetrune_log::debug("configuration_loaded");
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_decorations(false)
            .with_inner_size(display::viewport())
            .with_position([0., 0.]),
        ..Default::default()
    };
    eframe::run_native(
        "Desktop",
        options,
        Box::new(|cc| {
            crate::theme::init(&cc.egui_ctx);
            let shell = Shell::default();
            shell.status.lock().unwrap().tray = tray::Tray::new(cc.egui_ctx.clone());
            Ok(Box::new(shell))
        }),
    )
}
