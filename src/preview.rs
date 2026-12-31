use crate::{foldericons, i18n::tr};
use eframe::egui::{
    self, Color32, ColorImage, Context, FontId, Frame, Image, Key, Layout, RichText, ScrollArea,
    Stroke, TextureHandle, TextureOptions, Ui, Vec2, Window,
};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// A small, embeddable Quick Look-style preview.
pub struct Preview {
    path: PathBuf,
    title: String,
    metadata: Option<MetadataView>,
    content: Content,
}

struct MetadataView {
    is_directory: bool,
    size: u64,
    modified: Option<String>,
}

enum Content {
    Folder {
        entries: Option<usize>,
    },
    Image {
        texture: TextureHandle,
        dimensions: [u32; 2],
    },
    Text {
        body: String,
        truncated: bool,
    },
    Other,
    Error(String),
}

impl Preview {
    /// Builds a preview and uploads an image texture to `ctx` when applicable.
    pub fn new(path: &Path, ctx: &Context) -> Self {
        let path = path.to_path_buf();
        let title = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let metadata = fs::metadata(&path).ok();
        let metadata_view = metadata.as_ref().map(metadata_view);

        let content = match metadata {
            Some(meta) if meta.is_dir() => Content::Folder {
                entries: fs::read_dir(&path).ok().map(|items| items.count()),
            },
            Some(meta) if meta.is_file() => {
                if meta.len() <= MAX_IMAGE_BYTES {
                    if let Some((texture, dimensions)) = load_image(&path, ctx) {
                        Content::Image {
                            texture,
                            dimensions,
                        }
                    } else if let Some((body, truncated)) = load_text(&path) {
                        Content::Text { body, truncated }
                    } else {
                        Content::Other
                    }
                } else if let Some((body, truncated)) = load_text(&path) {
                    Content::Text { body, truncated }
                } else {
                    Content::Other
                }
            }
            Some(_) => Content::Other,
            None => Content::Error(tr("Unable to read this item").into()),
        };

        Self {
            path,
            title,
            metadata: metadata_view,
            content,
        }
    }

    /// Shows the preview. Returns `true` while the window remains open.
    pub fn show(&mut self, ctx: &Context) -> bool {
        let mut open = true;
        let mut close = ctx.input(|input| input.key_pressed(Key::Escape));
        let title = RichText::new(format!("{}  ·  {}", tr("Quick Look"), self.title))
            .strong()
            .color(Color32::from_rgb(31, 41, 55));

        Window::new(title)
            .open(&mut open)
            .default_size([680.0, 500.0])
            .min_size([360.0, 260.0])
            .resizable(true)
            .collapsible(false)
            .frame(
                Frame::window(&ctx.style())
                    .fill(Color32::from_rgb(252, 253, 255))
                    .stroke(Stroke::new(1_f32, Color32::from_rgb(218, 224, 234))),
            )
            .show(ctx, |ui| {
                ui.scope(|ui| {
                    let visuals = ui.visuals_mut();
                    *visuals = egui::Visuals::light();
                    visuals.override_text_color = Some(Color32::from_rgb(31, 41, 55));
                    show_header(ui, &self.path, &self.metadata);
                    ui.add_space(4.0);
                    match &self.content {
                        Content::Folder { entries } => {
                            show_folder(ui, &self.path, &self.title, *entries)
                        }
                        Content::Image {
                            texture,
                            dimensions,
                        } => show_image(ui, texture, *dimensions),
                        Content::Text { body, truncated } => show_text(ui, body, *truncated),
                        Content::Other => show_other(ui),
                        Content::Error(message) => show_error(ui, message),
                    }
                    ui.add_space(8.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.weak(tr("Press Escape to close"));
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(vetrune_ui::action(tr("Close"))).clicked() {
                                close = true;
                            }
                        });
                    });
                });
            });

        if close {
            open = false;
        }
        open
    }
}

fn show_header(ui: &mut Ui, path: &Path, metadata: &Option<MetadataView>) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(
                if metadata.as_ref().is_some_and(|value| value.is_directory) {
                    tr("FOLDER")
                } else {
                    tr("PREVIEW")
                },
            )
            .small()
            .strong()
            .color(Color32::from_rgb(37, 117, 220)),
        );
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(path.display().to_string()).small().weak());
        });
    });
}

fn show_folder(ui: &mut Ui, path: &Path, title: &str, entries: Option<usize>) {
    ui.vertical_centered(|ui| {
        ui.add_space(26.0);
        let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(78.0), egui::Sense::hover());
        foldericons::draw(
            ui.ctx(),
            ui.painter(),
            icon_rect.center(),
            72.0,
            Some(path),
            Color32::from_rgb(60, 156, 244),
        );
        ui.add_space(8.0);
        ui.heading(title);
        ui.label(
            RichText::new(match entries {
                Some(count) => crate::i18n::item_count(count),
                None => tr("Items unavailable").into(),
            })
            .color(Color32::from_gray(95)),
        );
        ui.add_space(22.0);
    });
}

fn show_image(ui: &mut Ui, texture: &TextureHandle, dimensions: [u32; 2]) {
    ui.label(
        RichText::new(format!("{} × {}", dimensions[0], dimensions[1]))
            .small()
            .color(Color32::from_gray(95)),
    );
    ui.add_space(8.0);
    Frame::NONE
        .fill(Color32::from_rgb(245, 247, 251))
        .inner_margin(12.0)
        .show(ui, |ui| {
            let available = ui.available_size().max(Vec2::splat(1.0));
            let original = texture.size_vec2().max(Vec2::splat(1.0));
            let scale = (available.x / original.x)
                .min(available.y / original.y)
                .min(1.0);
            let size = original * scale;
            ui.centered_and_justified(|ui| {
                ui.add(Image::from_texture(texture).fit_to_exact_size(size));
            });
        });
}

fn show_text(ui: &mut Ui, body: &str, truncated: bool) {
    if truncated {
        ui.label(
            RichText::new(tr("Showing the first 256 KiB"))
                .small()
                .color(Color32::from_rgb(176, 103, 20)),
        );
        ui.add_space(4.0);
    }
    Frame::NONE
        .fill(Color32::from_rgb(247, 248, 250))
        .inner_margin(12.0)
        .show(ui, |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(340.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(body)
                                .font(FontId::monospace(13.0))
                                .color(Color32::from_rgb(45, 52, 65)),
                        )
                        .wrap(),
                    );
                });
        });
}

fn show_other(ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(54.0);
        ui.label(
            RichText::new(tr("No preview available"))
                .size(20.0)
                .strong(),
        );
        ui.label(
            RichText::new(tr("This item is not a supported text or image file."))
                .color(Color32::from_gray(100)),
        );
        ui.add_space(54.0);
    });
}

fn show_error(ui: &mut Ui, message: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(54.0);
        ui.colored_label(Color32::from_rgb(177, 49, 49), message);
        ui.add_space(54.0);
    });
}

fn metadata_view(metadata: &fs::Metadata) -> MetadataView {
    MetadataView {
        is_directory: metadata.is_dir(),
        size: metadata.len(),
        modified: metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| format!("{}", duration.as_secs())),
    }
}

fn load_image(path: &Path, ctx: &Context) -> Option<(TextureHandle, [u32; 2])> {
    let bytes = fs::read(path).ok()?;
    let decoded = image::load_from_memory(&bytes).ok()?;
    let rgba = decoded.to_rgba8();
    let dimensions = [rgba.width(), rgba.height()];
    let color = ColorImage::from_rgba_unmultiplied(
        [dimensions[0] as usize, dimensions[1] as usize],
        rgba.as_raw(),
    );
    let texture = ctx.load_texture(
        format!("quick-look:{}", path.display()),
        color,
        TextureOptions::LINEAR,
    );
    Some((texture, dimensions))
}

fn load_text(path: &Path) -> Option<(String, bool)> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take((MAX_TEXT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let truncated = bytes.len() > MAX_TEXT_BYTES;
    if truncated {
        bytes.truncate(MAX_TEXT_BYTES);
    }
    let mut body = String::from_utf8(bytes).ok()?;
    if truncated {
        body.push_str("\n\n");
        body.push_str(tr("… preview truncated …"));
    }
    Some((body, truncated))
}
