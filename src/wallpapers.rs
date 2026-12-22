//! Stable IDs 0..=4 belong to the original gradients and theme artwork.
use eframe::egui::{Color32, ColorImage};
use std::path::{Path, PathBuf};

const FILES: [&str; 7] = [
    "space",
    "cars",
    "nature",
    "mountains",
    "cities",
    "art",
    "music",
];
pub const CATEGORIES: [&str; 7] = [
    "wallpaper.group.0",
    "wallpaper.group.1",
    "wallpaper.group.2",
    "wallpaper.group.3",
    "wallpaper.group.4",
    "wallpaper.group.5",
    "wallpaper.group.6",
];
pub const LAST: usize = 4 + FILES.len() * 5;

pub fn title(id: usize) -> &'static str {
    const TITLES: [&str; 40] = [
        "Coast",
        "Dusk",
        "Lagoon",
        "Night",
        "Desktop theme",
        "wallpaper.image.5",
        "wallpaper.image.6",
        "wallpaper.image.7",
        "wallpaper.image.8",
        "wallpaper.image.9",
        "wallpaper.image.10",
        "wallpaper.image.11",
        "wallpaper.image.12",
        "wallpaper.image.13",
        "wallpaper.image.14",
        "wallpaper.image.15",
        "wallpaper.image.16",
        "wallpaper.image.17",
        "wallpaper.image.18",
        "wallpaper.image.19",
        "wallpaper.image.20",
        "wallpaper.image.21",
        "wallpaper.image.22",
        "wallpaper.image.23",
        "wallpaper.image.24",
        "wallpaper.image.25",
        "wallpaper.image.26",
        "wallpaper.image.27",
        "wallpaper.image.28",
        "wallpaper.image.29",
        "wallpaper.image.30",
        "wallpaper.image.31",
        "wallpaper.image.32",
        "wallpaper.image.33",
        "wallpaper.image.34",
        "wallpaper.image.35",
        "wallpaper.image.36",
        "wallpaper.image.37",
        "wallpaper.image.38",
        "wallpaper.image.39",
    ];
    crate::i18n::tr(TITLES.get(id).copied().unwrap_or("Wallpaper"))
}

fn load(id: usize, size: Option<(usize, usize)>) -> Option<image::DynamicImage> {
    let thumbnail = size.is_none();
    if id == 4 {
        let artwork = crate::theme::wallpaper()?;
        return Some(if thumbnail {
            artwork.resize_to_fill(480, 270, image::imageops::FilterType::Triangle)
        } else {
            artwork
        });
    }
    let index = id.checked_sub(5)?;
    let group = FILES.get(index / 5)?;
    let file = format!("{group}-{}.jpg", index % 5 + 1);
    // Installed packages keep resources beside bin/. Docker uses /usr/local/share.
    let bundled = std::env::current_exe()
        .ok()?
        .parent()?
        .parent()?
        .join("share");
    let user = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|dir| Path::new(&dir).join(".local/share")));
    let roots = user
        .into_iter()
        .chain([
            bundled,
            PathBuf::from("/usr/share"),
            PathBuf::from("/usr/local/share"),
            Path::new(env!("CARGO_MANIFEST_DIR")).join("share"),
        ])
        .map(|root| root.join("vetrune/wallpapers"))
        .collect::<Vec<_>>();
    // Try the smallest tier covering both axes first, then larger images,
    // then lower resolutions. Never decode a full desktop for the gallery.
    let Some((width, height)) = size else {
        return roots
            .iter()
            .find_map(|root| crate::theme::artwork(&root.join("thumbs"), &file, 768));
    };
    let tiers = [
        (1920, 1080),
        (2560, 1440),
        (3200, 1800),
        (3840, 2160),
        (5120, 2880),
    ];
    let first = tiers
        .iter()
        .position(|&(w, h)| w >= width && h >= height)
        .unwrap_or(tiers.len());
    for &(w, h) in tiers[first..].iter().chain(tiers[..first].iter().rev()) {
        let name = format!("{w}x{h}");
        for root in &roots {
            if let Some(photo) = crate::theme::artwork(&root.join(&name), &file, 8192)
                .filter(|image| image.width() as usize == w && image.height() as usize == h)
            {
                return Some(photo);
            }
        }
    }
    roots
        .iter()
        .find_map(|root| crate::theme::artwork(root, &file, 8192))
}

pub fn thumbnail(id: usize) -> Option<ColorImage> {
    if id < 4 {
        let size = [320, 180];
        let pixels = (0..size[1])
            .flat_map(|y| {
                (0..size[0]).map(move |x| {
                    let [r, g, b] = crate::landscape::color(
                        x as f32 / (size[0] - 1) as f32,
                        y as f32 / (size[1] - 1) as f32,
                        id,
                    );
                    Color32::from_rgb(r, g, b)
                })
            })
            .collect();
        return Some(ColorImage::new(size, pixels));
    }
    let pixels = load(id, None)?.into_rgb8();
    Some(ColorImage::from_rgb(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    ))
}

pub fn pixels(id: usize, width: usize, height: usize) -> Option<Vec<Color32>> {
    // The shell generates its analytic backgrounds directly at output size.
    let photo = load(id, Some((width, height)))?;
    let fitted = if photo.width() == width as u32 && photo.height() == height as u32 {
        // Keep an already native-sized wallpaper byte-for-byte intact. This
        // matters for generated/native 4K and 5K artwork supplied by a pack.
        photo.into_rgb8()
    } else {
        photo
            .resize_to_fill(
                width as u32,
                height as u32,
                image::imageops::FilterType::Lanczos3,
            )
            .into_rgb8()
    };
    Some(
        fitted
            .pixels()
            .map(|p| Color32::from_rgb(p[0], p[1], p[2]))
            .collect(),
    )
}
