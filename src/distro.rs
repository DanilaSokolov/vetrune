//! Resolve the guest distribution once at shell startup. Only identifiers from
//! os-release are used as icon names, never executable code or arbitrary paths.
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::DynamicImage;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const TUX: &[u8] = include_bytes!("Tux.png");

fn os_release() -> &'static str {
    static RELEASE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    RELEASE.get_or_init(|| {
        fs::read_to_string("/etc/os-release")
            .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default()
    })
}

pub fn is_arch() -> bool {
    cfg!(target_os = "linux") && field(os_release(), "ID") == Some("arch")
}

pub struct Brand {
    pub name: String,
    pub icon: TextureHandle,
}

fn field<'a>(release: &'a str, key: &str) -> Option<&'a str> {
    release.lines().find_map(|line| {
        let (name, value) = line.trim().split_once('=')?;
        let value = value.trim().trim_matches(['"', '\'']);
        (name == key && !value.is_empty()).then_some(value)
    })
}

fn identifier(value: &str) -> bool {
    value.len() <= 96
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn icon_names(release: &str) -> Vec<String> {
    let Some(id) =
        field(release, "ID").filter(|s| identifier(s) && !matches!(*s, "linux" | "unknown"))
    else {
        return vec![];
    };
    let mut names = Vec::new();
    if let Some(logo) = field(release, "LOGO").filter(|s| identifier(s)) {
        names.push(logo.to_owned());
    }
    names.extend([
        format!("{id}-logo"),
        format!("distributor-logo-{id}"),
        id.to_owned(),
    ]);
    if let Some(alias) = match id {
        "arch" => Some("archlinux-logo"),
        "ubuntu" => Some("ubuntu-logo-icon"),
        "linuxmint" => Some("linuxmint-logo"),
        "opensuse-tumbleweed" | "opensuse-leap" => Some("opensuse-logo"),
        _ => None,
    } {
        names.push(alias.to_owned());
    }
    names
}

const ICON_SIZES: &[u32] = &[16, 22, 24, 32, 48, 64, 96, 128, 192, 256, 384, 512, 1024];

fn load_icon(path: &Path, target: u32) -> Option<DynamicImage> {
    if !path.is_file() {
        return None;
    }
    if path.extension()?.to_str()? == "svg" {
        let target = target.max(16);
        let converted = Command::new("rsvg-convert")
            .args(["-a", "-w", &target.to_string(), "-h", &target.to_string()])
            .arg(path)
            .output()
            .ok()?;
        return converted
            .status
            .success()
            .then(|| image::load_from_memory(&converted.stdout).ok())
            .flatten();
    }
    image::open(path).ok()
}

fn png_source(share: &Path, stem: &str, target: u32) -> Option<PathBuf> {
    let mut sizes = ICON_SIZES
        .iter()
        .copied()
        .filter(|size| *size >= target)
        .collect::<Vec<_>>();
    sizes.extend(
        ICON_SIZES
            .iter()
            .copied()
            .rev()
            .filter(|size| *size < target),
    );
    for size in sizes {
        for group in ["apps", "places", "emblems"] {
            let path = share.join(format!("icons/hicolor/{size}x{size}/{group}/{stem}.png"));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let path = share.join(format!("pixmaps/{stem}.png"));
    path.is_file().then_some(path)
}

fn svg_source(share: &Path, stem: &str) -> Option<PathBuf> {
    for group in ["apps", "places", "emblems"] {
        let path = share.join(format!("icons/hicolor/scalable/{group}/{stem}.svg"));
        if path.is_file() {
            return Some(path);
        }
    }
    let path = share.join(format!("pixmaps/{stem}.svg"));
    path.is_file().then_some(path)
}

fn named_icon(share: &Path, stem: &str, target: u32) -> Option<DynamicImage> {
    svg_source(share, stem)
        .and_then(|path| load_icon(&path, target))
        .or_else(|| png_source(share, stem, target).and_then(|path| load_icon(&path, target)))
}

fn resolve_at(release: &str, share: &Path, target: u32) -> (String, DynamicImage) {
    let name = field(release, "PRETTY_NAME")
        .or_else(|| field(release, "NAME"))
        .unwrap_or("Linux")
        .to_owned();
    for stem in icon_names(release) {
        if let Some(icon) = named_icon(share, &stem, target) {
            return (name, icon);
        }
    }
    (
        name,
        image::load_from_memory(TUX).expect("embedded Tux image"),
    )
}

#[cfg(test)]
fn resolve(release: &str, share: &Path) -> (String, DynamicImage) {
    resolve_at(release, share, 64)
}

impl Brand {
    pub fn load(ctx: &Context) -> Self {
        let target = crate::display::icon_tier(22.0);
        let (name, icon) = resolve_at(os_release(), Path::new("/usr/share"), target);
        let data = if icon.width().max(icon.height()) > target {
            icon.resize(target, target, image::imageops::FilterType::Lanczos3)
        } else {
            icon
        }
        .into_rgba8();
        let pixels = ColorImage::from_rgba_unmultiplied(
            [data.width() as usize, data.height() as usize],
            data.as_raw(),
        );
        let icon = ctx.load_texture("distribution", pixels, TextureOptions::LINEAR);
        Self { name, icon }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distro_logo_precedence() {
        let names = icon_names("ID=debian\nLOGO=\"custom-logo\"");
        assert_eq!(&names[..2], ["custom-logo", "debian-logo"]);
        assert!(icon_names("ID=../test").is_empty());
        assert!(
            !icon_names("ID=debian\nLOGO=../../file")
                .iter()
                .any(|n| n.contains('/'))
        );
    }
    #[test]
    fn unknown_or_missing_logo_uses_tux() {
        for release in ["", "ID=unknown\nNAME=Linux", "ID=unbranded\nID_LIKE=debian"] {
            let (_, icon) = resolve(release, Path::new("/nonexistent-vetrune-test"));
            assert_eq!((icon.width(), icon.height()), (265, 314));
        }
    }
}
