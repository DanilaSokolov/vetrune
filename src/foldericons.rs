mod badge;

use eframe::egui::{
    Color32, ColorImage, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions,
};
use std::path::{Path, PathBuf};

const MAX_CACHE_ENTRIES: usize = 64;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const NATIVE_SIZES: [u32; 7] = [16, 32, 64, 128, 256, 512, 1024];
const MAC_FOLDER_ROOT: &str = "/usr/local/share/fonts/custom/folders";

#[derive(Clone, Default)]
struct Cache {
    revision: u64,
    entries: Vec<(String, Option<TextureHandle>)>,
}

/// Draw a folder icon selected from the active theme, the optional macOS icon
/// pack, or the built-in vector fallback. `path` may be `None` for a generic
/// folder (for example, the launcher section heading).
pub fn draw(
    ctx: &Context,
    painter: &Painter,
    center: Pos2,
    size: f32,
    path: Option<&Path>,
    fallback_tint: Color32,
) {
    let tier = (size * ctx.pixels_per_point()).round().clamp(1., 1024.) as u32;
    draw_named(
        painter,
        center,
        size,
        special_name(path),
        tier,
        fallback_tint,
    );
}

pub fn downloads(painter: &Painter, rect: Rect) {
    let size = rect.width().min(rect.height());
    // Magnification changes the Dock size every frame. Reuse a native tier.
    let px = (size * painter.ctx().pixels_per_point())
        .ceil()
        .clamp(16., 1024.) as u32;
    draw_named(
        painter,
        rect.center(),
        size,
        Some("DownloadsFolder"),
        px.next_power_of_two(),
        crate::theme::accent(),
    );
}

fn draw_named(
    painter: &Painter,
    center: Pos2,
    size: f32,
    special: Option<&str>,
    tier: u32,
    fallback_tint: Color32,
) {
    let ctx = painter.ctx();
    let key = format!("folder:{}:{tier}", special.unwrap_or("GenericFolderIcon"));
    let icon = cached(ctx, key, || {
        let mut names = Vec::with_capacity(2);
        if let Some(name) = special {
            names.push(name);
        }
        names.push("GenericFolderIcon");
        load_candidates(ctx, &names, None, tier)
    });
    if let Some(texture) = icon {
        paint_texture(painter, texture, center, size);
    } else {
        crate::glyph::draw(painter, center, size, "folder", fallback_tint);
        if let Some(name) = special {
            badge::draw(painter, center, size, name);
        }
    }
}

/// Draw one of the sidebar folder templates. Sidebar PNGs are alpha masks, so
/// their RGB values are replaced with `tint` while their alpha is preserved.
/// `fallback_key` keeps the existing non-folder glyph for locations such as
/// Trash when no themed folder asset is available.
pub fn draw_sidebar(
    ctx: &Context,
    painter: &Painter,
    center: Pos2,
    size: f32,
    folder_key: &str,
    fallback_key: &str,
    tint: Color32,
) {
    let tier = (size * ctx.pixels_per_point()).round().clamp(1., 1024.) as u32;
    let sidebar = sidebar_name(folder_key);
    if sidebar.is_none() {
        crate::glyph::draw(painter, center, size, fallback_key, tint);
        return;
    }
    let key = format!(
        "sidebar:{}:{}:{}:{}:{}:{tier}",
        sidebar.unwrap_or("Generic"),
        tint.r(),
        tint.g(),
        tint.b(),
        tint.a()
    );
    let icon = cached(ctx, key, || {
        let mut names = Vec::with_capacity(3);
        if let Some(name) = sidebar {
            names.push(name);
        }
        names.push("SidebarGenericFolder");
        load_candidates(ctx, &names, Some(tint), tier)
    });
    if let Some(texture) = icon {
        paint_texture(painter, texture, center, size);
    } else {
        crate::glyph::draw(painter, center, size, fallback_key, tint);
    }
}

fn cached(
    ctx: &Context,
    key: String,
    load: impl FnOnce() -> Option<TextureHandle>,
) -> Option<TextureHandle> {
    let revision = crate::theme::revision();
    let found = ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<Cache>(cache_id());
        if cache.revision != revision {
            cache.revision = revision;
            cache.entries.clear();
        }
        cache
            .entries
            .iter()
            .find(|(name, _)| name == &key)
            .map(|(_, value)| value.clone())
    });
    if let Some(value) = found {
        return value;
    }
    /*
     * The cache stores `None` as a real value too. The lookup above therefore
     * returns `Some(None)` for a remembered miss and avoids repeatedly probing
     * the filesystem for an absent icon.
     */
    let loaded = load();
    ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<Cache>(cache_id());
        if cache.revision != revision {
            cache.revision = revision;
            cache.entries.clear();
        }
        if let Some((_, value)) = cache.entries.iter_mut().find(|(name, _)| name == &key) {
            *value = loaded.clone();
            return;
        }
        if cache.entries.len() >= MAX_CACHE_ENTRIES {
            cache.entries.remove(0);
        }
        cache.entries.push((key, loaded.clone()));
    });
    loaded
}

fn cache_id() -> Id {
    Id::new("vetrune-folder-icons")
}

fn load_candidates(
    ctx: &Context,
    names: &[&str],
    tint: Option<Color32>,
    tier: u32,
) -> Option<TextureHandle> {
    let theme = crate::theme::assets()
        .filter(|root| root.is_absolute())
        .map(|root| root.join("folders"));
    let mac = if crate::theme::mac_icons() {
        mac_roots()
    } else {
        &[]
    };
    for root in theme.iter().chain(mac) {
        if !root.is_dir() {
            continue;
        }
        for name in names {
            // Prefer an exact ICNS representation, then shrink the next larger
            // one. Only upscale if there is no larger source or theme PNG.
            let (small, large) =
                NATIVE_SIZES.split_at(NATIVE_SIZES.partition_point(|&px| px < tier));
            let sized = |px: &u32| root.join(format!("{name}-{px}.png"));
            let candidates = large
                .iter()
                .map(sized)
                .chain(["@3x", "@2x", ""].map(|suffix| root.join(format!("{name}{suffix}.png"))))
                .chain(small.iter().rev().map(sized));
            for path in candidates {
                if let Some(image) = load_image(&path, tint, tier) {
                    return Some(ctx.load_texture(
                        format!("vetrune-folder:{name}:{tier}:{}", crate::theme::revision()),
                        image,
                        TextureOptions::LINEAR,
                    ));
                }
            }
        }
    }
    None
}

fn mac_roots() -> &'static [PathBuf] {
    static ROOTS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        let absolute = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let data =
            absolute("XDG_DATA_HOME").or_else(|| absolute("HOME").map(|p| p.join(".local/share")));
        absolute("VETRUNE_FOLDER_ICON_DIR")
            .into_iter()
            .chain(data.map(|p| p.join("vetrune/folders")))
            .chain([PathBuf::from(MAC_FOLDER_ROOT)])
            .collect()
    })
}

fn load_image(path: &Path, tint: Option<Color32>, tier: u32) -> Option<ColorImage> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?;
    let mut limits = image::Limits::default();
    let decode_limit = tier.saturating_mul(8).clamp(1024, 2048);
    limits.max_image_width = Some(decode_limit);
    limits.max_image_height = Some(decode_limit);
    limits.max_alloc = Some(u64::from(decode_limit) * u64::from(decode_limit) * 16);
    reader.limits(limits);
    let mut rgba = reader.decode().ok()?.into_rgba8();
    let side = rgba.width().max(rgba.height());
    if rgba.width() == 0 || rgba.height() == 0 {
        return None;
    }
    // Resize premultiplied channels to keep the transparent shadow and edges
    // free of dark halos. Sidebar templates contribute only their alpha.
    for pixel in rgba.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = match tint {
            Some(color) => color.gamma_multiply(f32::from(a) / 255.).to_array(),
            None => Color32::from_rgba_unmultiplied(r, g, b, a).to_array(),
        };
    }
    if side > tier {
        let extent = |v: u32| ((v * tier + side / 2) / side).max(1);
        rgba = image::imageops::resize(
            &rgba,
            extent(rgba.width()),
            extent(rgba.height()),
            image::imageops::FilterType::Lanczos3,
        );
    }
    Some(ColorImage::from_rgba_premultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

fn paint_texture(painter: &Painter, texture: TextureHandle, center: Pos2, size: f32) {
    let fitted = crate::display::icon_rect(painter, center, size, texture.size_vec2());
    painter.image(
        texture.id(),
        fitted,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn special_name(path: Option<&Path>) -> Option<&'static str> {
    let path = path?;
    if path == Path::new("/home") {
        return Some("UsersFolderIcon");
    }
    static HOME: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let home = HOME.get_or_init(|| std::env::var_os("HOME").map(PathBuf::from));
    if home.as_deref() == Some(path) {
        return Some("HomeFolderIcon");
    }
    let parent = path.parent();
    let is_top_level = parent == home.as_deref()
        || parent == Some(Path::new("/home"))
        || parent == Some(Path::new("/"));
    if !is_top_level {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    Some(match name.as_str() {
        "applications" | "приложения" => "ApplicationsFolderIcon",
        "desktop" | "рабочий стол" => "DesktopFolderIcon",
        "documents" | "документы" => "DocumentsFolderIcon",
        "downloads" | "загрузки" => "DownloadsFolder",
        "movies" | "videos" | "видео" | "фильмы" => "MovieFolderIcon",
        "music" | "музыка" => "MusicFolderIcon",
        "pictures" | "изображения" | "фотографии" => "PicturesFolderIcon",
        "public" | "общедоступные" => "PublicFolderIcon",
        "library" => "LibraryFolderIcon",
        "users" => "UsersFolderIcon",
        "developer" | "developers" => "DeveloperFolderIcon",
        "utilities" => "UtilitiesFolder",
        "sites" => "SitesFolderIcon",
        "system" => "SystemFolderIcon",
        _ => return None,
    })
}

fn sidebar_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "Applications" => "SidebarApplicationsFolder",
        "Desktop" => "SidebarDesktopFolder",
        "Documents" => "SidebarDocumentsFolder",
        "Downloads" => "SidebarDownloadsFolder",
        "Generic" => "SidebarGenericFolder",
        "Home" => "SidebarHomeFolder",
        "Movies" => "SidebarMoviesFolder",
        "Music" => "SidebarMusicFolder",
        "Pictures" => "SidebarPicturesFolder",
        _ => return None,
    })
}
