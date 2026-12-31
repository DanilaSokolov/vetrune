//! A theme is data. Only fixed asset names are resolved inside a theme directory.
use crate::settings::Config;
use ab_glyph::{Font, FontRef};
use eframe::egui::*;
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
};
pub use vetrune_ui::rgb;
use vetrune_ui::{
    Palette,
    window::{ButtonColors, DEFAULT_BUTTONS},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub accent: Color32,
    pub window_buttons: ButtonColors,
    pub surface: Option<Color32>,
    pub sidebar: Color32,
    pub dock: Color32,
    pub menu: Color32,
    pub notification_opacity: u8,
    pub terminal_bg: Color32,
    pub terminal_fg: Color32,
    pub classic: bool,
    pub magnify: bool,
    pub wallpaper: usize,
    pub mac_icons: bool,
    pub local_fonts: bool,
    pub dir: Option<PathBuf>,
    epoch: u64,
}

/// Font bytes plus the face selected from a TTF/TTC collection.
///
/// `egui` supports a face index, but silently assuming face zero makes Apple
/// and CJK `.ttc` files unreliable. Keep the validated index with the bytes.
#[derive(Clone, Debug)]
pub struct FontAsset {
    pub bytes: Vec<u8>,
    pub index: u32,
}

const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;

fn face_matches(bytes: &[u8], index: u32, required: &[char]) -> bool {
    let Ok(font) = FontRef::try_from_slice_and_index(bytes, index) else {
        return false;
    };
    required.iter().all(|&character| {
        let glyph = font.glyph_id(character);
        glyph.0 != 0 && font.outline(glyph).is_some()
    })
}

pub(crate) fn load_asset(path: &Path, required: &[char]) -> Option<FontAsset> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FONT_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    // A normal TTF/OTF has one face. TTC/OTC collections are bounded here so
    // a malformed file cannot turn font discovery into an unbounded scan.
    let max_faces = if bytes.get(..4) == Some(b"ttcf") {
        64
    } else {
        1
    };
    let index = (0..max_faces).find(|&i| face_matches(&bytes, i, required))?;
    Some(FontAsset { bytes, index })
}

fn font_path_candidates(name: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut roots = Vec::new();
    if let Some(root) = assets() {
        roots.push(root.join("fonts"));
    }
    roots.push(
        std::env::var_os("VETRUNE_FONT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/usr/local/share/fonts/custom".into()),
    );
    for root in roots {
        for extension in ["ttf", "otf", "ttc", "otc"] {
            paths.push(root.join(format!("{name}.{extension}")));
        }
    }
    paths
}

fn system_font_paths(kind: &str) -> Vec<PathBuf> {
    let names: &[&str] = match kind {
        "CJK" => &[
            "NotoSansCJK-Regular.ttc",
            "NotoSansCJK-Regular.otf",
            "Hiragino Sans GB.ttc",
            "AppleSDGothicNeo.ttc",
            "ヒラギノ角ゴシック W8.ttc",
            "STHeiti Medium.ttc",
        ],
        // These are outline fonts. Apple Color Emoji and other bitmap/color
        // faces are intentionally excluded because egui's glyph atlas is
        // monochrome and cannot preserve their color layers.
        "Emoji" => &[
            "NotoSansSymbols2-Regular.ttf",
            "NotoEmoji-Regular.ttf",
            "Apple Symbols.ttf",
            "Symbol.ttf",
            "Symbola_hint.ttf",
        ],
        _ => &[],
    };
    let roots = [
        "/usr/share/fonts",
        "/usr/share/fonts/noto",
        "/usr/share/fonts/noto-cjk",
        "/usr/share/fonts/opentype/noto",
        "/usr/share/fonts/truetype/noto",
        "/usr/local/share/fonts",
        // Fedora's google-noto-sans-cjk-fonts package keeps the TTC in a
        // vendor-specific directory rather than /usr/share/fonts/noto-cjk.
        "/usr/share/fonts/google-noto-cjk",
        "/usr/share/fonts/google-noto-sans-cjk",
        "/usr/share/fonts/opentype/noto-cjk",
        "/System/Library/Fonts",
        "/System/Library/Fonts/Supplemental",
        "/Library/Fonts",
    ];
    let mut paths = Vec::new();
    if let Some(root) = assets().map(|p| p.join("fonts")) {
        for name in names {
            paths.push(root.join(name));
        }
    }
    if let Some(root) = std::env::var_os("VETRUNE_FONT_DIR").map(PathBuf::from) {
        for name in names {
            paths.push(root.join(name));
        }
    }
    for root in roots {
        for name in names {
            paths.push(Path::new(root).join(name));
        }
    }
    if kind == "Emoji" {
        // Debian's fonts-symbola package uses both locations across releases.
        // Symbola_hint.ttf is an outline font, unlike color emoji faces, and
        // is therefore compatible with egui's monochrome atlas.
        paths.extend([
            PathBuf::from("/usr/share/fonts/truetype/ancient-scripts/Symbola_hint.ttf"),
            PathBuf::from("/usr/share/fonts/truetype/misc/Symbola_hint.ttf"),
            PathBuf::from("/usr/share/fonts/truetype/symbola/Symbola_hint.ttf"),
            PathBuf::from("/usr/share/fonts/opentype/symbola/Symbola_hint.ttf"),
        ]);
    }
    paths
}
impl Default for Theme {
    fn default() -> Self {
        let palette = Palette::default();
        Self {
            name: "Vetrune".into(),
            accent: palette.accent,
            window_buttons: DEFAULT_BUTTONS,
            surface: palette.surface,
            sidebar: palette.sidebar,
            dock: Color32::TRANSPARENT,
            menu: Color32::TRANSPARENT,
            notification_opacity: 0,
            terminal_bg: rgb(0x0d131f),
            terminal_fg: rgb(0xdae2f1),
            classic: false,
            magnify: true,
            wallpaper: 0,
            mac_icons: true,
            local_fonts: true,
            dir: None,
            epoch: 0,
        }
    }
}

pub fn parse_color(s: &str) -> Option<Color32> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(rgb)
}
pub fn parse_buttons(values: [&str; 3]) -> Option<ButtonColors> {
    let [a, b, c] = values.map(|v| parse_color(v).map(|c| [c.r(), c.g(), c.b()]));
    Some([a?, b?, c?])
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " -_".contains(c))
}
fn roots() -> Vec<PathBuf> {
    let mut dirs = vec![
        std::env::var_os("VETRUNE_THEME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/usr/share/vetrune/themes".into()),
    ];
    if let Some(data) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    {
        dirs.push(data.join("vetrune/themes"));
    }
    dirs
}
fn read_theme(dir: &Path) -> Option<Theme> {
    let name = dir.file_name()?.to_str()?;
    if !valid_name(name) || ["Vetrune", "Classic"].contains(&name) {
        return None;
    }
    let file = dir.join("theme.json");
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 65536 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    if v["version"].as_u64() != Some(1) {
        return None;
    }
    let color = |k: &str| v[k].as_str().and_then(parse_color);
    let tint = |k: &str, n: u64| {
        let c = color(k).unwrap_or(Color32::WHITE);
        let percent = v[format!("{k}_opacity")].as_u64().unwrap_or(n).min(100);
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), ((percent * 255 + 50) / 100) as u8)
    };
    let base = Theme::default();
    Some(Theme {
        name: name.into(),
        dir: Some(dir.to_owned()),
        accent: color("accent").unwrap_or(base.accent),
        window_buttons: v["window_buttons"]
            .as_array()
            .and_then(|v| match v.as_slice() {
                [a, b, c] => parse_buttons([a.as_str()?, b.as_str()?, c.as_str()?]),
                _ => None,
            })
            .unwrap_or(base.window_buttons),
        surface: color("surface"),
        sidebar: tint("sidebar", 30),
        dock: tint("dock", 0),
        menu: tint("menu", 0),
        notification_opacity: v["notification_opacity"]
            .as_u64()
            .map(|n| n.min(100) as u8)
            .unwrap_or(base.notification_opacity),
        terminal_bg: color("terminal_bg").unwrap_or(base.terminal_bg),
        terminal_fg: color("terminal_fg").unwrap_or(base.terminal_fg),
        classic: v["classic"].as_bool().unwrap_or(false),
        magnify: v["magnify"].as_bool().unwrap_or(true),
        wallpaper: v["wallpaper"].as_u64().unwrap_or(0).min(4) as usize,
        mac_icons: v["mac_icons"].as_bool().unwrap_or(true),
        local_fonts: v["local_fonts"].as_bool().unwrap_or(true),
        ..base
    })
}
fn classic_profile() -> Theme {
    Theme {
        name: "Classic".into(),
        classic: true,
        magnify: false,
        mac_icons: false,
        local_fonts: false,
        accent: rgb(0x526685),
        window_buttons: [[84, 99, 127], [84, 99, 127], [84, 99, 127]],
        menu: Color32::from_black_alpha(92),
        ..Theme::default()
    }
}
pub fn catalog() -> Vec<Theme> {
    let mut custom = std::collections::BTreeMap::new();
    for root in roots() {
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            if let Some(t) = read_theme(&entry.path()) {
                custom.insert(t.name.clone(), t);
            }
        }
    }
    let mut themes = vec![Theme::default(), classic_profile()];
    themes.extend(custom.into_values());
    themes
}
pub(crate) fn resolve(cfg: &Config) -> Theme {
    let mut t = match cfg.theme.as_str() {
        "Classic" => classic_profile(),
        "Vetrune" => Theme::default(),
        name if valid_name(name) => roots()
            .iter()
            .rev()
            .find_map(|r| read_theme(&r.join(name)))
            .unwrap_or_default(),
        _ => Theme::default(),
    };
    if let Some(c) = cfg.accent {
        t.accent = c;
    }
    t.window_buttons = cfg.window_buttons.unwrap_or(t.window_buttons);
    t.classic = cfg.classic;
    t.mac_icons = cfg.mac_icons.unwrap_or(t.mac_icons);
    t.local_fonts = cfg.local_fonts.unwrap_or(t.local_fonts);
    cfg.panels.apply(&mut t);
    t.epoch = cfg.theme_epoch;
    t
}
thread_local! { static ACTIVE: RefCell<(Theme,u64)> = RefCell::new((Theme::default(),0)); }
pub fn inspect<T>(f: impl FnOnce(&Theme) -> T) -> T {
    ACTIVE.with_borrow(|(t, _)| f(t))
}
pub fn palette() -> Palette {
    inspect(|t| Palette {
        accent: t.accent,
        surface: t.surface,
        sidebar: t.sidebar,
    })
}
pub fn accent() -> Color32 {
    inspect(|t| t.accent)
}
pub fn window_buttons() -> ButtonColors {
    inspect(|t| t.window_buttons)
}
pub fn classic() -> bool {
    inspect(|t| t.classic)
}
pub fn selection() -> Color32 {
    palette().selection()
}
pub fn mac_icons() -> bool {
    inspect(|t| t.mac_icons)
}
pub fn assets() -> Option<PathBuf> {
    inspect(|t| t.dir.clone())
}
pub fn revision() -> u64 {
    ACTIVE.with_borrow(|(_, n)| *n)
}

/// Initialize each native application's egui context before constructing its widgets.
pub fn init(ctx: &Context) {
    if std::env::var("VETRUNE_NETWORK_POLICY").as_deref() == Ok("offline") {
        ctx.on_end_pass(
            "network isolation",
            std::sync::Arc::new(|ctx| {
                let area = ctx.screen_rect();
                let label = crate::i18n::tr("launcher.offline_badge");
                let p = ctx.layer_painter(eframe::egui::LayerId::new(
                    eframe::egui::Order::Foreground,
                    eframe::egui::Id::new("offline-badge"),
                ));
                let text = p.layout_no_wrap(
                    label.into(),
                    eframe::egui::FontId::proportional(11.),
                    Color32::WHITE,
                );
                let r = eframe::egui::Rect::from_center_size(
                    area.center_bottom() - eframe::egui::vec2(0., 12.),
                    text.size() + eframe::egui::vec2(14., 4.),
                );
                p.rect_filled(r, 8, rgb(0x364567));
                p.galley(r.min + eframe::egui::vec2(7., 2.), text, Color32::WHITE);
            }),
        );
    }
    ctx.set_visuals(Visuals::light());
    refresh(ctx);
    ctx.on_begin_pass("Vetrune caret", std::sync::Arc::new(update_caret));
}

// A blinking egui caret schedules a repaint of the entire client. Leave it
// visible at rest. The blink itself supplies the last wakeup, so windows
// without an active text field never need an idle timer.
fn update_caret(ctx: &Context) {
    let (now, active) = ctx.input(|i| {
        let active = i.events.iter().any(|event| {
            matches!(
                event,
                Event::Key { pressed: true, .. }
                    | Event::PointerButton { pressed: true, .. }
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Cut
                    | Event::Ime(_)
                    | Event::WindowFocused(true)
            )
        });
        (i.time, active)
    });
    let blink = ctx.data_mut(|data| {
        let last = data.get_temp_mut_or_insert_with(Id::new("vetrune-caret-input"), || now);
        if active {
            *last = now;
        }
        now - *last < CARET_BLINK_SECONDS
    });
    if ctx.style().visuals.text_cursor.blink != blink {
        ctx.style_mut(|style| style.visuals.text_cursor.blink = blink);
    }
}

const CARET_BLINK_SECONDS: f64 = 4.;

/// Text fields and the custom PTY cursor share the same idle deadline.
pub fn caret_blink_age(ctx: &Context) -> Option<std::time::Duration> {
    let now = ctx.input(|i| i.time);
    let last = ctx.data(|data| data.get_temp::<f64>(Id::new("vetrune-caret-input")))?;
    let seconds = (now - last).max(0.);
    (seconds < CARET_BLINK_SECONDS).then(|| std::time::Duration::from_secs_f64(seconds))
}

pub fn refresh(ctx: &Context) {
    let next = resolve(&Config::load());
    let (changed, fonts) = ACTIVE.with_borrow_mut(|(t, n)| {
        if *t == next && *n > 0 {
            return (false, false);
        }
        let fonts = *n == 0
            || t.local_fonts != next.local_fonts
            || t.dir != next.dir
            || t.epoch != next.epoch;
        *t = next;
        *n = n.wrapping_add(1);
        (true, fonts)
    });
    if changed {
        if fonts {
            crate::install_fonts(ctx);
        }
        palette().apply(ctx);
    }
}

pub fn font(name: &str, system_file: &str) -> Option<FontAsset> {
    let mut candidates = Vec::new();
    if inspect(|t| t.local_fonts) {
        candidates.extend(font_path_candidates(name));
    }
    if let Ok(path) = fs::read_to_string(system_file) {
        candidates.push(PathBuf::from(path.trim()));
    }
    candidates
        .into_iter()
        .find_map(|path| load_asset(&path, &['A', 'a', 'Я', 'я']))
}

/// Find a validated monochrome fallback. Required characters are checked with
/// real outlines, so a color-only or bitmap emoji face is never installed.
pub fn fallback(kind: &str, required: &[char]) -> Option<FontAsset> {
    system_font_paths(kind)
        .into_iter()
        .find_map(|path| load_asset(&path, required))
}

/// Fixed names and decode limits keep malformed optional artwork from replacing
/// a working built-in icon or wallpaper.
pub(crate) fn artwork(dir: &Path, name: &str, max: u32) -> Option<image::DynamicImage> {
    let path = dir.join(name);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max);
    limits.max_image_height = Some(max);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

pub fn wallpaper() -> Option<image::DynamicImage> {
    let root = assets()?;
    artwork(&root, "wallpaper.jpg", 8192).or_else(|| artwork(&root, "wallpaper.png", 8192))
}

pub fn draw_app(p: &Painter, rect: Rect, key: &str) -> bool {
    if inspect(|t| t.dir.is_none()) {
        return false;
    }
    let tier = crate::display::icon_tier(rect.width());
    let id = Id::new(("theme-app", key, tier));
    let rev = revision();
    let cached = p
        .ctx()
        .data(|data| data.get_temp::<(u64, u32, Option<TextureHandle>)>(id));
    let texture = if let Some((_, _, handle)) = cached.filter(|(n, t, _)| *n == rev && *t == tier) {
        handle
    } else {
        let texture = load_icon(key, tier).map(|img| {
            let rgba = if img.width().max(img.height()) > tier {
                img.resize(tier, tier, image::imageops::FilterType::Lanczos3)
            } else {
                img
            }
            .into_rgba8();
            let pixels = ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                rgba.as_raw(),
            );
            p.ctx().load_texture(
                format!("theme-app-{key}-{tier}"),
                pixels,
                TextureOptions::LINEAR,
            )
        });
        p.ctx()
            .data_mut(|data| data.insert_temp(id, (rev, tier, texture.clone())));
        texture
    };
    if let Some(handle) = texture {
        let fitted = crate::display::icon_rect(p, rect.center(), rect.width(), handle.size_vec2());
        p.image(
            handle.id(),
            fitted,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        true
    } else {
        false
    }
}

fn load_icon(key: &str, tier: u32) -> Option<image::DynamicImage> {
    if key.is_empty()
        || key.len() > 160
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
    {
        return None;
    }
    if let Some(root) = assets().filter(|root| root.is_absolute()) {
        for suffix in ["@3x", "@2x", ""] {
            let relative = format!("apps/{key}{suffix}.png");
            if let Some(image) = icon_artwork(&root, &relative, tier) {
                return Some(image);
            }
        }
    }
    None
}

fn icon_artwork(dir: &Path, name: &str, tier: u32) -> Option<image::DynamicImage> {
    let path = dir.join(name);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
        return None;
    }
    let decode_limit = tier.saturating_mul(8).clamp(1024, 2048);
    let mut reader = image::ImageReader::open(path).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(decode_limit);
    limits.max_image_height = Some(decode_limit);
    limits.max_alloc = Some(u64::from(decode_limit) * u64::from(decode_limit) * 16);
    reader.limits(limits);
    reader.decode().ok()
}
