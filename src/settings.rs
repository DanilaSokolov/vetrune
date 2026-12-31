use eframe::egui::{self, *};
use std::path::PathBuf;
use std::{collections::HashMap, fs};

mod diagnostics;
mod panels;
mod profile;
mod wallpapers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppScheme {
    Theme,
    Light,
    Dark,
}

impl AppScheme {
    fn name(self) -> &'static str {
        match self {
            Self::Theme => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// Settings persisted by the Vetrune shell and its standalone Settings app.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub theme: String,
    pub app_scheme: AppScheme,
    pub accent: Option<Color32>,
    pub window_buttons: Option<vetrune_ui::window::ButtonColors>,
    pub mac_icons: Option<bool>,
    pub local_fonts: Option<bool>,
    pub theme_epoch: u64,
    pub classic: bool,
    pub magnify: bool,
    pub(crate) panels: panels::Panels,
    pub wallpaper: usize,
    pub clock24: bool,
    pub seconds: bool,
    pub automount: bool,
    pub gestures: bool,
    pub tap_to_click: bool,
    pub natural_scroll: bool,
    pub disable_while_typing: bool,
    pub pointer_speed: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "Vetrune".into(),
            app_scheme: AppScheme::Theme,
            accent: None,
            window_buttons: None,
            mac_icons: None,
            local_fonts: None,
            theme_epoch: 0,
            classic: false,
            magnify: true,
            panels: Default::default(),
            wallpaper: 0,
            clock24: true,
            seconds: false,
            automount: true,
            gestures: true,
            tap_to_click: true,
            natural_scroll: true,
            disable_while_typing: true,
            pointer_speed: 0.0,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let text = fs::read_to_string(config_path()).or_else(|_| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| fs::read_to_string(home.join(".vetrune-settings")))
                .unwrap_or_else(|| Err(std::io::Error::from(std::io::ErrorKind::NotFound)))
        });
        let Ok(text) = text else {
            return Self::default();
        };
        parse_config(&text)
    }

    pub fn save(&self) {
        if let Err(err) = self.try_save() {
            eprintln!("Saving settings failed: {err}");
        }
    }

    fn try_save(&self) -> std::io::Result<()> {
        let text = format!(
            "classic={}\nmagnify={}\nwallpaper={}\nclock24={}\nseconds={}\ngestures={}\ntap_to_click={}\nnatural_scroll={}\ndisable_while_typing={}\npointer_speed={}\n",
            self.classic as u8,
            self.magnify as u8,
            self.wallpaper.min(crate::wallpapers::LAST),
            self.clock24 as u8,
            self.seconds as u8,
            self.gestures as u8,
            self.tap_to_click as u8,
            self.natural_scroll as u8,
            self.disable_while_typing as u8,
            self.pointer_speed,
        );
        let panels = serde_json::to_string(&self.panels)
            .expect("panel settings contain only integers and flags");
        let text = format!(
            "{text}panels={panels}\nautomount={}\napp_scheme={}\n",
            self.automount as u8,
            self.app_scheme.name()
        );
        let flags = |v: Option<bool>| v.map(|b| if b { "1" } else { "0" }).unwrap_or("auto");
        let accent = self
            .accent
            .map(|c| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b()))
            .unwrap_or_default();
        let buttons = self
            .window_buttons
            .map(|colors| {
                colors
                    .map(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}"))
                    .join(",")
            })
            .unwrap_or_default();
        let text = format!(
            "{text}theme={}\naccent={accent}\nwindow_buttons={buttons}\nmac_icons={}\nlocal_fonts={}\ntheme_epoch={}\n",
            self.theme,
            flags(self.mac_icons),
            flags(self.local_fonts),
            self.theme_epoch
        );
        crate::preferences::write("settings", text.as_bytes())?;
        crate::windows::session_command("touchpad-reload");
        Ok(())
    }
}

pub(crate) fn config_path() -> PathBuf {
    crate::preferences::path("settings")
}

fn parse_config(text: &str) -> Config {
    let mut config = Config::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let flag = match value.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
        match key.trim() {
            "theme" if crate::theme::valid_name(value.trim()) => config.theme = value.trim().into(),
            "panels" => config.panels = panels::Panels::parse(value.trim()),
            "app_scheme" => {
                config.app_scheme = match value.trim() {
                    "light" => AppScheme::Light,
                    "dark" => AppScheme::Dark,
                    _ => AppScheme::Theme,
                }
            }
            "accent" => config.accent = crate::theme::parse_color(value.trim()),
            "window_buttons" => {
                let mut values = value.trim().split(',');
                if let (Some(a), Some(b), Some(c), None) =
                    (values.next(), values.next(), values.next(), values.next())
                {
                    config.window_buttons = crate::theme::parse_buttons([a, b, c]);
                }
            }
            "mac_icons" => config.mac_icons = flag,
            "local_fonts" => config.local_fonts = flag,
            "theme_epoch" => config.theme_epoch = value.trim().parse().unwrap_or(0),
            "classic" => config.classic = parse_bool(value, config.classic),
            "magnify" => config.magnify = parse_bool(value, config.magnify),
            "wallpaper" => {
                if let Ok(value) = value.trim().parse::<usize>() {
                    config.wallpaper = value.min(crate::wallpapers::LAST);
                }
            }
            "clock24" => config.clock24 = parse_bool(value, config.clock24),
            "seconds" => config.seconds = parse_bool(value, config.seconds),
            "automount" => config.automount = parse_bool(value, config.automount),
            "gestures" => config.gestures = parse_bool(value, config.gestures),
            "tap_to_click" => config.tap_to_click = parse_bool(value, config.tap_to_click),
            "natural_scroll" => config.natural_scroll = parse_bool(value, config.natural_scroll),
            "disable_while_typing" => {
                config.disable_while_typing = parse_bool(value, config.disable_while_typing)
            }
            "pointer_speed" => {
                config.pointer_speed = value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.)
                    .clamp(-1., 1.)
            }
            _ => {}
        }
    }
    config
}

fn parse_bool(value: &str, fallback: bool) -> bool {
    match value.trim() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => fallback,
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Page {
    Overview,
    Display,
    Appearance,
    Device(crate::controls::Kind),
    Network,
    Vpn,
    Proxy,
    Dock,
    Wallpaper,
    General,
    Profile,
    System,
    Fingerprint,
    Accessibility,
    Keyboard,
    Touchpad,
    Security,
    Power,
    Diagnostics,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Accessibility => "a11y.title",
            Self::Keyboard => "keyboard.title",
            Self::Touchpad => "Touchpad",
            Self::Security => "security.title",
            Self::Display => "Displays",
            Self::Overview => "Overview",
            Self::Appearance => "Appearance",
            Self::Device(k) => k.title(),
            Self::Network => "device.network",
            Self::Vpn => "VPN",
            Self::Proxy => "proxy.title",
            Self::Dock => "Dock",
            Self::Wallpaper => "Wallpapers",
            Self::General => "General",
            Self::Profile => "profile.title",
            Self::System => "System Information",
            Self::Power => "power.title",
            Self::Fingerprint => "Fingerprint",
            Self::Diagnostics => "diagnostics.title",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Accessibility => "eye",
            Self::Keyboard => "keyboard",
            Self::Touchpad => "touchpad",
            Self::Security => "shield",
            Self::Display => "gallery",
            Self::Overview => "eye",
            Self::Appearance => "gallery",
            Self::Device(k) => k.icon(),
            Self::Network => "network",
            Self::Vpn => "shield",
            Self::Proxy => "cloud",
            Self::Dock => "grid",
            Self::Wallpaper => "pictures",
            Self::General => "clock",
            Self::Profile => "cloud",
            Self::System => "drive",
            Self::Power => "battery",
            Self::Fingerprint => "fingerprint",
            Self::Diagnostics => "shield",
        }
    }
}

struct SettingsApp {
    reader: crate::accessibility::ReaderPanel,
    keyboard: crate::keyboard_settings::Settings,
    display: crate::display::Settings,
    watch: crate::watch::Watch,
    info: crate::sysinfo::SystemInfo,
    config: Config,
    page: Page,
    search: String,
    themes: Vec<crate::theme::Theme>,
    controls: crate::controls::Controls,
    network: crate::network::Network,
    vpn: crate::vpn::Vpn,
    proxy: crate::proxy::ProxyPanel,
    power: crate::power::ProfilePanel,
    fingerprint: crate::fingerprint::FingerprintSettings,
    security: crate::security::SecurityPanel,
    profile: profile::ProfilePanel,
    diagnostics: diagnostics::DiagnosticsPanel,
    wallpaper_category: usize,
    wallpaper_thumbnails: HashMap<usize, Option<TextureHandle>>,
}

const INITIAL_SIZE: [f32; 2] = [755., 550.];

pub fn run() -> eframe::Result {
    crate::i18n::refresh();
    let displays = std::env::args().nth(1).as_deref() == Some("--displays");
    let app_id = if displays {
        "vetrune-displays"
    } else {
        "vetrune-settings"
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id(app_id)
            .with_title(crate::i18n::tr("Settings"))
            .with_inner_size(crate::display::window(INITIAL_SIZE))
            .with_min_inner_size(crate::display::minimum([720.0, 500.0]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        app_id,
        options,
        Box::new(|cc| {
            crate::theme::init(&cc.egui_ctx);
            let config = Config::load();
            Ok(Box::new(SettingsApp {
                reader: Default::default(),
                keyboard: Default::default(),
                display: Default::default(),
                watch: Default::default(),
                info: Default::default(),
                wallpaper_category: wallpapers::tab_for_wallpaper(config.wallpaper),
                config,
                page: match std::env::args().nth(1).as_deref() {
                    Some("--diagnostics") => Page::Diagnostics,
                    Some("--security") => Page::Security,
                    Some("--network") => Page::Network,
                    Some("--wifi") => Page::Device(crate::controls::Kind::Wifi),
                    Some("--vpn") => Page::Vpn,
                    Some("--proxy") => Page::Proxy,
                    Some("--dock") => Page::Dock,
                    Some("--displays") => Page::Display,
                    Some("--power") => Page::Power,
                    Some("--bluetooth") => Page::Device(crate::controls::Kind::Bluetooth),
                    Some("--sound") => Page::Device(crate::controls::Kind::Volume),
                    _ => Page::Appearance,
                },
                search: String::new(),
                themes: crate::theme::catalog(),
                controls: Default::default(),
                network: Default::default(),
                vpn: Default::default(),
                proxy: Default::default(),
                power: Default::default(),
                fingerprint: Default::default(),
                security: Default::default(),
                profile: Default::default(),
                diagnostics: Default::default(),
                wallpaper_thumbnails: HashMap::new(),
            }))
        }),
    )
}

impl eframe::App for SettingsApp {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let minimized = ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        if crate::i18n::changed(&mut self.watch, ctx, vec![config_path()]) {
            crate::i18n::refresh();
            let next = Config::load();
            if next.wallpaper != self.config.wallpaper {
                self.wallpaper_category = wallpapers::tab_for_wallpaper(next.wallpaper);
            }
            self.config = next;
            self.wallpaper_thumbnails.remove(&4);
        }
        let old = self.config.clone();
        if self.page == Page::System {
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
        CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(Color32::TRANSPARENT)
                    .corner_radius(24)
                    .inner_margin(7),
            )
            .show(ctx, |ui| {
                vetrune_ui::window::resizable_frame(ui);
                let r = ui.max_rect();
                let compact = r.width() < 660.;
                let side =
                    Rect::from_min_size(r.min, vec2(if compact { 88. } else { 217. }, r.height()));
                crate::theme::palette().sheet(
                    ui,
                    side,
                    Color32::from_gray(248),
                    self.config.classic,
                );
                ui.scope_builder(UiBuilder::new().max_rect(side.shrink(12.)), |ui| {
                    crate::accessibility::window_controls(ui, side.min + vec2(20., 24.));
                    ui.add_space(38.);
                    if compact {
                        self.search.clear();
                    } else {
                        vetrune_ui::frames::pill()
                            .inner_margin(Margin::symmetric(9, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (icon_rect, _) =
                                        ui.allocate_exact_size(vec2(22., 28.), Sense::hover());
                                    crate::glyph::draw(
                                        ui.painter(),
                                        icon_rect.center(),
                                        15.,
                                        "search",
                                        Color32::from_gray(125),
                                    );
                                    ui.add(
                                        TextEdit::singleline(&mut self.search)
                                            .id(Id::new("settings-search"))
                                            .desired_width((ui.available_width() - 22.).max(80.))
                                            .frame(false)
                                            .hint_text(crate::i18n::tr("Search settings")),
                                    );
                                });
                            });
                        ui.add_space(18.);
                    }
                    ScrollArea::vertical()
                        .id_salt("settings-pages")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for page in [
                                Page::Overview,
                                Page::General,
                                Page::Profile,
                                Page::Appearance,
                                Page::Display,
                                Page::Power,
                                Page::Diagnostics,
                                Page::Device(crate::controls::Kind::Volume),
                                Page::Device(crate::controls::Kind::Bluetooth),
                                Page::Device(crate::controls::Kind::Wifi),
                                Page::Network,
                                Page::Vpn,
                                Page::Proxy,
                                Page::Keyboard,
                                Page::Touchpad,
                                Page::Security,
                                Page::Accessibility,
                                Page::Dock,
                                Page::Wallpaper,
                                Page::Device(crate::controls::Kind::Brightness),
                                Page::System,
                                Page::Fingerprint,
                            ] {
                                if !crate::i18n::tr(page.title())
                                    .to_lowercase()
                                    .contains(&self.search.to_lowercase())
                                {
                                    continue;
                                }
                                let (r, h) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 30.),
                                    Sense::click(),
                                );
                                if h.clicked() && page != self.page {
                                    match self.page {
                                        Page::Network => self.network.hide(),
                                        Page::Vpn => self.vpn.hide(),
                                        _ => {}
                                    }
                                    if let Page::Device(k) = self.page {
                                        self.controls.hide(k);
                                    }
                                    if self.page == Page::Fingerprint && page != Page::Fingerprint {
                                        self.fingerprint.cancel();
                                    }
                                    self.page = page
                                }
                                let p = ui.painter();
                                let active = page == self.page;
                                h.widget_info(|| {
                                    WidgetInfo::selected(
                                        WidgetType::SelectableLabel,
                                        ui.is_enabled(),
                                        active,
                                        crate::i18n::tr(page.title()),
                                    )
                                });
                                if active || h.hovered() || h.has_focus() {
                                    p.rect_filled(
                                        r,
                                        10,
                                        if active {
                                            crate::theme::accent().gamma_multiply(0.16)
                                        } else {
                                            Color32::from_black_alpha(8)
                                        },
                                    );
                                    if active {
                                        p.rect_stroke(
                                            r,
                                            10,
                                            Stroke::new(
                                                1_f32,
                                                crate::theme::accent().gamma_multiply(0.45),
                                            ),
                                            StrokeKind::Inside,
                                        );
                                    }
                                }
                                let c = if compact {
                                    r.center()
                                } else {
                                    r.left_center() + vec2(17., 0.)
                                };
                                p.rect_filled(
                                    Rect::from_center_size(c, Vec2::splat(23.)),
                                    6,
                                    crate::theme::rgb(match page {
                                        Page::Overview => 0x6286ed,
                                        Page::General => 0x858797,
                                        Page::Profile => 0x4e8fcb,
                                        Page::Appearance => 0x252b3d,
                                        Page::Display => 0x5254db,
                                        Page::Accessibility => 0x2255d8,
                                        Page::Keyboard => 0x59657a,
                                        Page::Power => 0x17975b,
                                        Page::Touchpad => 0x7568d9,
                                        Page::Security => 0x198754,
                                        Page::Dock => 0x367fed,
                                        Page::Wallpaper => 0x16a0b9,
                                        Page::Device(crate::controls::Kind::Wifi) => 0x007aff,
                                        Page::Network => 0x137ea0,
                                        Page::Vpn => 0x208a67,
                                        Page::Proxy => 0x6866c8,
                                        Page::Device(crate::controls::Kind::Bluetooth) => 0x367fed,
                                        Page::Device(crate::controls::Kind::Brightness) => 0xf39724,
                                        Page::Device(crate::controls::Kind::Volume) => 0xec4c67,
                                        Page::System => 0x687282,
                                        Page::Fingerprint => 0x7259c7,
                                        Page::Diagnostics => 0x5b6fb5,
                                    }),
                                );
                                crate::glyph::draw(p, c, 15., page.icon(), Color32::WHITE);
                                if compact {
                                    h.on_hover_text(crate::i18n::tr(page.title()));
                                    continue;
                                }
                                p.text(
                                    c + vec2(21., 0.),
                                    Align2::LEFT_CENTER,
                                    crate::i18n::tr(page.title()),
                                    FontId::proportional(14.),
                                    Color32::from_gray(30),
                                );
                            }
                        });
                });
                ui.scope_builder(
                    UiBuilder::new().max_rect(Rect::from_min_max(
                        r.min + vec2(side.width() + if compact { 8. } else { 22. }, 10.),
                        r.max - vec2(20., 12.),
                    )),
                    |ui| {
                        // Work in logical points. The compositor already applies the display scale.
                        // Keep the sidebar aligned with its glass layer while the content grows.
                        let ratio = ui.ctx().screen_rect().size() / Vec2::from(INITIAL_SIZE);
                        let scale = (1. + 0.5 * (ratio.min_elem() - 1.)).clamp(1., 1.3);
                        for font in ui.style_mut().text_styles.values_mut() {
                            font.size *= scale;
                        }
                        let (rect, h) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 33. * scale),
                            Sense::drag(),
                        );
                        ui.painter().text(
                            rect.left_center(),
                            Align2::LEFT_CENTER,
                            crate::i18n::tr(self.page.title()),
                            FontId::proportional(20. * scale),
                            Color32::from_gray(25),
                        );
                        vetrune_ui::window::title_bar(&h);
                        ui.add_space(17.);
                        if self.page == Page::System {
                            self.info.show(ui, scale);
                            return;
                        }
                        let card = vetrune_ui::frames::card();
                        if matches!(
                            self.page,
                            Page::Device(_) | Page::Network | Page::Vpn | Page::Proxy
                        ) {
                            ScrollArea::vertical()
                                .id_salt(self.page.title())
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    card.show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        match self.page {
                                            Page::Device(k) => self.controls.show(ui, k, false),
                                            Page::Network => {
                                                if let Some(target) = self.network.show(ui, scale) {
                                                    self.network.hide();
                                                    self.page = match target {
                                                        crate::network::Shortcut::Wifi => {
                                                            Page::Device(
                                                                crate::controls::Kind::Wifi,
                                                            )
                                                        }
                                                        crate::network::Shortcut::Vpn => Page::Vpn,
                                                        crate::network::Shortcut::Proxy => {
                                                            Page::Proxy
                                                        }
                                                    };
                                                }
                                            }
                                            Page::Vpn => self.vpn.show(ui),
                                            Page::Proxy => self.proxy.show(ui),
                                            _ => unreachable!(),
                                        }
                                    });
                                });
                            return;
                        }
                        if self.page == Page::Accessibility {
                            self.reader.show(ui, card);
                            return;
                        }
                        if self.page == Page::Keyboard {
                            self.keyboard.show(ui, card, scale);
                            return;
                        }
                        if self.page == Page::Touchpad {
                            touchpad_preferences(ui, &mut self.config, card, scale);
                            return;
                        }
                        if self.page == Page::Security {
                            self.security.show(ui, card, scale);
                            return;
                        }
                        if self.page == Page::Power {
                            self.power.settings(ui, card, scale);
                            return;
                        }
                        if self.page == Page::Diagnostics {
                            self.diagnostics.show(ui, card, scale);
                            return;
                        }
                        if self.page == Page::Profile {
                            self.profile.show(ui, &mut self.config, card, scale);
                            return;
                        }
                        if self.page == Page::Display {
                            let contents = |ui: &mut Ui| {
                                card.show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    self.display.show(ui);
                                });
                            };
                            if std::env::var("VETRUNE_NATIVE_DISPLAYS").as_deref() == Ok("1") {
                                let mut contents = contents;
                                contents(ui);
                            } else {
                                ScrollArea::vertical()
                                    .id_salt("display-settings")
                                    .auto_shrink([false, true])
                                    .show(ui, contents);
                            }
                            return;
                        }
                        if self.page == Page::Fingerprint {
                            card.show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                self.fingerprint.show(ui, ctx);
                            });
                            return;
                        }
                        let cfg = &mut self.config;
                        if self.page == Page::Appearance {
                            appearance(
                                ui,
                                cfg,
                                &mut self.themes,
                                card,
                                scale,
                                &mut self.wallpaper_category,
                                &mut self.wallpaper_thumbnails,
                            );
                            return;
                        }
                        let current_page = self.page;
                        preferences(
                            ui,
                            cfg,
                            current_page,
                            &mut self.page,
                            card,
                            scale,
                            &mut self.wallpaper_category,
                            &mut self.wallpaper_thumbnails,
                        );
                    },
                );
            });
        self.display.confirm_scale(ctx);
        // The sidebar can change the selected page during this pass.
        self.info
            .set_gpu_sampling_visible(self.page == Page::System && !minimized, ctx.clone());
        if self.config != old {
            if self.config.wallpaper != old.wallpaper {
                self.wallpaper_category = wallpapers::tab_for_wallpaper(self.config.wallpaper);
            }
            self.config.save();
        }
    }
}

fn touchpad_preferences(ui: &mut Ui, cfg: &mut Config, card: Frame, scale: f32) {
    use crate::i18n::tr;
    ScrollArea::vertical()
        .id_salt("touchpad-settings")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(tr("Touchpad"));
                ui.add_space(8. * scale);
                let palette = crate::theme::palette();
                palette.toggle(ui, scale, tr("Tap to click"), &mut cfg.tap_to_click);
                palette.toggle(ui, scale, tr("Natural scrolling"), &mut cfg.natural_scroll);
                palette.toggle(
                    ui,
                    scale,
                    tr("Disable touchpad while typing"),
                    &mut cfg.disable_while_typing,
                );
                ui.add_space(8. * scale);
                ui.horizontal(|ui| {
                    ui.label(tr("Pointer speed"));
                    ui.add(Slider::new(&mut cfg.pointer_speed, -1.0..=1.0).show_value(false));
                    ui.label(format!("{:.2}", cfg.pointer_speed));
                });
                palette.toggle(ui, scale, tr("Three-finger gestures"), &mut cfg.gestures);
                ui.small(tr(
                    "Swipe sideways to change workspace, up for Overview, down to return.",
                ));
                ui.small(tr("Changes apply immediately to the active touchpad."));
            });
        });
}

fn preferences(
    ui: &mut Ui,
    cfg: &mut Config,
    page: Page,
    navigate: &mut Page,
    card: Frame,
    scale: f32,
    wallpaper_category: &mut usize,
    wallpaper_thumbnails: &mut HashMap<usize, Option<TextureHandle>>,
) {
    if page == Page::Wallpaper {
        wallpapers::show(ui, cfg, scale, wallpaper_category, wallpaper_thumbnails);
        return;
    }
    ScrollArea::vertical()
        .id_salt(page.title())
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if page == Page::Dock {
                let wallpaper = wallpapers::texture(ui.ctx(), wallpaper_thumbnails, cfg.wallpaper);
                cfg.panels
                    .show_dock(ui, card, scale, &mut cfg.magnify, wallpaper.as_ref());
                return;
            }
            if page == Page::Overview {
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.strong(crate::i18n::tr("Window style"));
                    ui.add_space(10.);
                    ui.horizontal_wrapped(|ui| {
                        for (classic, label) in [
                            (false, crate::i18n::tr("Vetrune")),
                            (true, crate::i18n::tr("Classic")),
                        ] {
                            ui.vertical(|ui| {
                                ui.set_width(160. * scale);
                                let (r, h) =
                                    ui.allocate_exact_size(vec2(154., 88.) * scale, Sense::click());
                                let p = ui.painter();
                                p.rect_filled(r, 10, Color32::from_rgb(63, 132, 232));
                                p.rect_filled(
                                    r.shrink2(vec2(20., 12.) * scale),
                                    if classic { 4 } else { 12 },
                                    Color32::WHITE,
                                );
                                p.rect_filled(
                                    Rect::from_min_size(
                                        r.min + vec2(24., 16.) * scale,
                                        vec2(34., 56.) * scale,
                                    ),
                                    if classic { 2 } else { 9 },
                                    Color32::from_rgb(210, 225, 249),
                                );
                                for i in 0..3 {
                                    p.rect_filled(
                                        Rect::from_min_size(
                                            r.min + vec2(66., 23. + i as f32 * 14.) * scale,
                                            vec2(56., 7.) * scale,
                                        ),
                                        3,
                                        Color32::from_gray(229),
                                    );
                                }
                                if h.clicked() {
                                    cfg.classic = classic
                                }
                                if cfg.classic == classic {
                                    p.rect_stroke(
                                        r.expand(3.),
                                        13,
                                        Stroke::new(2_f32, crate::theme::accent()),
                                        StrokeKind::Outside,
                                    );
                                }
                                ui.label(label);
                            });
                        }
                    });
                });
                ui.add_space(12.);
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.strong(crate::i18n::tr("Wallpaper"));
                    ui.add_space(9.);
                    ui.horizontal_wrapped(|ui| {
                        for (i, label) in ["Coast", "Dusk", "Lagoon", "Night"]
                            .iter()
                            .map(|label| crate::i18n::tr(label))
                            .enumerate()
                        {
                            ui.vertical(|ui| {
                                ui.set_width(99. * scale);
                                let (r, h) =
                                    ui.allocate_exact_size(vec2(96., 62.) * scale, Sense::click());
                                let p = ui.painter();
                                let c = [
                                    (63, 151, 241),
                                    (245, 114, 135),
                                    (20, 171, 161),
                                    (58, 53, 119),
                                ][i];
                                p.rect_filled(r, 9, Color32::from_rgb(c.0, c.1, c.2));
                                for j in 0..3 {
                                    let mut points = vec![r.left_bottom(), r.right_bottom()];
                                    for x in (0..=24).rev() {
                                        let t = x as f32 / 24.;
                                        points.push(
                                            r.min
                                                + vec2(
                                                    t * 96.,
                                                    24. + j as f32 * 11.
                                                        + 10. * (t * 3. + j as f32).sin(),
                                                ) * scale,
                                        );
                                    }
                                    p.add(Shape::convex_polygon(
                                        points,
                                        Color32::from_black_alpha(48),
                                        Stroke::NONE,
                                    ));
                                }
                                if h.clicked() {
                                    cfg.wallpaper = i;
                                }
                                if cfg.wallpaper == i {
                                    p.rect_stroke(
                                        r.expand(2.),
                                        10,
                                        Stroke::new(2_f32, crate::theme::accent()),
                                        StrokeKind::Outside,
                                    );
                                }
                                ui.label(label);
                            });
                        }
                    });
                });
            }
            ui.add_space(12.);
            if matches!(page, Page::General | Page::Overview) {
                let palette = crate::theme::palette();
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if page == Page::Overview {
                        palette.toggle(
                            ui,
                            scale,
                            crate::i18n::tr("Dock magnification"),
                            &mut cfg.magnify,
                        );
                    }
                    if matches!(page, Page::General | Page::Overview) {
                        palette.toggle(
                            ui,
                            scale,
                            crate::i18n::tr("24-hour time"),
                            &mut cfg.clock24,
                        );
                        palette.toggle(
                            ui,
                            scale,
                            crate::i18n::tr("Show seconds in menu bar"),
                            &mut cfg.seconds,
                        );
                    }
                });
            }
            if page == Page::General {
                ui.add_space(12.);
                crate::i18n::picker(ui);
                ui.add_space(12.);
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.strong(crate::i18n::tr("diagnostics.title"));
                    ui.label(crate::i18n::tr("diagnostics.description"));
                    if ui
                        .add(
                            crate::theme::palette()
                                .primary_action(crate::i18n::tr("diagnostics.open")),
                        )
                        .clicked()
                    {
                        *navigate = Page::Diagnostics;
                    }
                });
                ui.add_space(12.);
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.strong(crate::i18n::tr("storage.heading"));
                    crate::theme::palette().toggle(
                        ui,
                        scale,
                        crate::i18n::tr("storage.auto"),
                        &mut cfg.automount,
                    );
                    ui.small(crate::i18n::tr("storage.hint"));
                });
            }
        });
}

fn appearance(
    ui: &mut Ui,
    cfg: &mut Config,
    themes: &mut Vec<crate::theme::Theme>,
    card: Frame,
    scale: f32,
    wallpaper_category: &mut usize,
    wallpaper_thumbnails: &mut HashMap<usize, Option<TextureHandle>>,
) {
    use crate::{i18n::tr, theme};
    let width = ui.available_width();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width((width - 8.).max(0.));
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.strong(tr("Desktop theme"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                theme::palette()
                                    .primary_action(tr("Reload themes"))
                                    .min_size(vec2(112., 32.)),
                            )
                            .clicked()
                        {
                            *themes = theme::catalog();
                            cfg.theme_epoch = cfg.theme_epoch.wrapping_add(1);
                        }
                    });
                });
                ui.add_space(9.);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(14., 10.);
                    for t in themes.iter() {
                        let (r, h) =
                            ui.allocate_exact_size(vec2(127., 97.) * scale, Sense::click());
                        let p = ui.painter();
                        let preview = Rect::from_min_size(r.min, vec2(127., 72.) * scale);
                        p.rect_filled(
                            preview,
                            10,
                            theme::rgb(
                                [0x4089df, 0xd76d83, 0x169d98, 0x383269, 0x435368][t.wallpaper],
                            ),
                        );
                        let w = preview.shrink2(vec2(19., 10.) * scale);
                        p.rect_filled(
                            w,
                            if t.classic { 3 } else { 8 },
                            t.surface.unwrap_or(Color32::WHITE),
                        );
                        let s = Rect::from_min_size(
                            w.min + vec2(3., 3.) * scale,
                            vec2(23. * scale, w.height() - 6. * scale),
                        );
                        p.rect_filled(s, 5, t.accent.gamma_multiply(0.14));
                        for i in 0..3 {
                            let y = w.top() + (10. + i as f32 * 10.) * scale;
                            p.circle_filled(pos2(w.left() + 10. * scale, y), 2. * scale, t.accent);
                            p.rect_filled(
                                Rect::from_min_size(
                                    pos2(w.left() + 32. * scale, y - scale),
                                    vec2(45., 4.) * scale,
                                ),
                                2,
                                Color32::from_gray(219),
                            );
                        }
                        let active = cfg.theme == t.name;
                        if active || h.hovered() {
                            p.rect_stroke(
                                preview.expand(2.),
                                12,
                                Stroke::new(
                                    2_f32,
                                    if active {
                                        theme::accent()
                                    } else {
                                        Color32::GRAY
                                    },
                                ),
                                StrokeKind::Outside,
                            );
                        }
                        let label = tr(&t.name);
                        let text = if label.chars().count() > 16 {
                            format!("{}…", label.chars().take(14).collect::<String>())
                        } else {
                            label.into()
                        };
                        p.text(
                            r.center_bottom(),
                            Align2::CENTER_BOTTOM,
                            text,
                            FontId::proportional(13. * scale),
                            Color32::from_gray(35),
                        );
                        if h.on_hover_text(label).clicked() {
                            cfg.panels.reset_tints();
                            cfg.theme = t.name.clone();
                            cfg.accent = None;
                            cfg.window_buttons = None;
                            cfg.mac_icons = None;
                            cfg.local_fonts = None;
                            cfg.classic = t.classic;
                            cfg.wallpaper = t.wallpaper;
                            cfg.magnify = t.magnify;
                        }
                    }
                });
                if !themes.iter().any(|t| t.name == cfg.theme) {
                    ui.label(tr("Theme unavailable. Using Vetrune."));
                }
            });
            ui.add_space(12.);
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                wallpapers::strip(ui, cfg, scale, wallpaper_category, wallpaper_thumbnails);
            });
            ui.add_space(12.);
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Application appearance"));
                    for (scheme, label) in [
                        (AppScheme::Theme, "Follow theme"),
                        (AppScheme::Light, "Light"),
                        (AppScheme::Dark, "Dark"),
                    ] {
                        ui.selectable_value(&mut cfg.app_scheme, scheme, tr(label));
                    }
                });
                ui.add_space(8. * scale);
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Accent color"));
                    for n in [
                        0x007aff, 0x7646c9, 0xc82c76, 0xc73b33, 0xbc5d0a, 0x138052, 0x526685,
                    ] {
                        let c = theme::rgb(n);
                        let (r, h) =
                            ui.allocate_exact_size(Vec2::splat(23. * scale), Sense::click());
                        ui.painter().circle_filled(r.center(), 10. * scale, c);
                        if c == cfg.accent.unwrap_or_else(theme::accent) {
                            ui.painter().circle_stroke(
                                r.center(),
                                6. * scale,
                                Stroke::new(2_f32, Color32::WHITE),
                            );
                        }
                        if h.clicked() {
                            cfg.accent = Some(c);
                        }
                    }
                    let mut rgb = theme::accent().to_array()[..3].try_into().unwrap();
                    if ui.color_edit_button_srgb(&mut rgb).changed() {
                        cfg.accent = Some(Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                    }
                });
                ui.add_space(7.);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Window buttons"));
                    let mut colors = cfg.window_buttons.unwrap_or_else(theme::window_buttons);
                    if vetrune_ui::window::edit_button_colors(
                        ui,
                        &mut colors,
                        [tr("Close window"), tr("Minimize"), tr("Maximize")],
                    ) {
                        cfg.window_buttons = Some(colors);
                    }
                    if ui
                        .add_enabled(
                            cfg.window_buttons.is_some(),
                            vetrune_ui::action(tr("Use theme colors")),
                        )
                        .clicked()
                    {
                        cfg.window_buttons = None;
                    }
                });
                ui.add_space(7.);
                ui.separator();
                let palette = theme::palette();
                let mut icons = cfg.mac_icons.unwrap_or_else(theme::mac_icons);
                palette.toggle(
                    ui,
                    scale,
                    tr("Use Mac folder icons when available"),
                    &mut icons,
                );
                if icons != cfg.mac_icons.unwrap_or_else(theme::mac_icons) {
                    cfg.mac_icons = Some(icons);
                }
                let current = cfg
                    .local_fonts
                    .unwrap_or_else(|| theme::inspect(|t| t.local_fonts));
                let mut local = current;
                palette.toggle(ui, scale, tr("Use theme and local fonts"), &mut local);
                if current != local {
                    cfg.local_fonts = Some(local);
                }
                palette.toggle(ui, scale, tr("Classic appearance"), &mut cfg.classic);
                palette.toggle(ui, scale, tr("Dock magnification"), &mut cfg.magnify);
            });
            ui.add_space(8.);
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                cfg.panels.show(ui);
            });
            ui.add_space(8.);
            ui.small(tr("Select the theme again to restore its defaults."));
        });
}
