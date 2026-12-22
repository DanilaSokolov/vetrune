use eframe::egui::{
    Color32, ColorImage, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions,
};
use std::path::{Path, PathBuf};

const MAX_CACHE_ENTRIES: usize = 64;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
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
    let tier = crate::display::icon_tier(size);
    let special = special_name(path);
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
    let tier = crate::display::icon_tier(size);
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
    let mut paths = Vec::with_capacity(names.len() * 2);
    if let Some(root) = crate::theme::assets().filter(|root| root.is_absolute()) {
        for name in names {
            for suffix in ["@3x", "@2x", ""] {
                paths.push((
                    root.join("folders").join(format!("{name}{suffix}.png")),
                    *name,
                ));
            }
        }
    }
    if crate::theme::mac_icons() {
        let root = PathBuf::from(MAC_FOLDER_ROOT);
        for name in names {
            for suffix in ["@3x", "@2x", ""] {
                paths.push((root.join(format!("{name}{suffix}.png")), *name));
            }
        }
    }
    for (path, name) in paths {
        if let Some(image) = load_image(&path, tint, tier) {
            return Some(ctx.load_texture(
                format!("vetrune-folder:{name}:{}", crate::theme::revision()),
                image,
                TextureOptions::LINEAR,
            ));
        }
    }
    None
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
    let decoded = reader.decode().ok()?;
    let mut rgba = if decoded.width().max(decoded.height()) > tier {
        decoded.resize(tier, tier, image::imageops::FilterType::Lanczos3)
    } else {
        decoded
    }
    .into_rgba8();
    if rgba.width() == 0 || rgba.height() == 0 {
        return None;
    }
    if let Some(tint) = tint {
        for pixel in rgba.pixels_mut() {
            let alpha = (u16::from(pixel.0[3]) * u16::from(tint.a()) / 255) as u8;
            pixel.0 = [tint.r(), tint.g(), tint.b(), alpha];
        }
    }
    Some(ColorImage::from_rgba_unmultiplied(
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
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    Some(match name.as_str() {
        "applications" => "ApplicationsFolderIcon",
        "desktop" => "DesktopFolderIcon",
        "documents" => "DocumentsFolderIcon",
        "downloads" => "DownloadsFolder",
        "movies" | "videos" => "MovieFolderIcon",
        "music" => "MusicFolderIcon",
        "pictures" => "PicturesFolderIcon",
        "public" => "PublicFolderIcon",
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
