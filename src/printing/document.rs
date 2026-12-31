//! Content previews are independent of CUPS filters and print settings.
use super::*;
use crate::device_cmd;

#[derive(Default)]
pub(super) struct Preview {
    worker: Worker<(Content, usize)>,
    pub content: Option<Content>,
    pub page: usize,
    pub count: usize,
    pub error: String,
}
pub(super) enum Content {
    Image(TextureHandle),
    Text(String),
}

impl Preview {
    pub fn load(&mut self, ctx: &Context, path: PathBuf, page: usize) {
        let upload = ctx.clone();
        *self = Self {
            page,
            worker: spawn(ctx, move || render(&upload, &path, page)),
            ..Default::default()
        };
    }
    pub fn poll(&mut self) {
        if let Some(result) = take(&mut self.worker) {
            match result {
                Ok((content, count)) => {
                    self.content = Some(content);
                    self.count = count;
                }
                Err(e) => self.error = e,
            }
        }
    }
    pub fn loading(&self) -> bool {
        self.worker.is_some()
    }
}

fn render(ctx: &Context, path: &Path, page: usize) -> Result<(Content, usize), String> {
    let err = || tr("print.preview_failed").to_owned();
    crate::places::check_path(path).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err(tr("cups.invalid_file").into());
    }
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "pdf" => {
            let name = path.to_str().ok_or_else(err)?;
            let info = device_cmd::run("pdfinfo", &[name], None, 10).map_err(|_| err())?;
            let count = info
                .lines()
                .find_map(|line| line.strip_prefix("Pages:")?.trim().parse::<usize>().ok())
                .ok_or_else(err)?;
            let dir = tempfile::tempdir().map_err(|_| err())?;
            let stem = dir.path().join("page");
            let n = page.to_string();
            device_cmd::run(
                "pdftoppm",
                &[
                    "-f",
                    &n,
                    "-l",
                    &n,
                    "-singlefile",
                    "-scale-to",
                    "1000",
                    "-png",
                    name,
                    stem.to_str().ok_or_else(err)?,
                ],
                None,
                15,
            )
            .map_err(|_| err())?;
            Ok((
                Content::Image(image_texture(ctx, &stem.with_extension("png"), 1000)?),
                count,
            ))
        }
        "txt" => {
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .and_then(|f| f.take(8192).read_to_end(&mut bytes))
                .map_err(|_| err())?;
            Ok((
                Content::Text(String::from_utf8_lossy(&bytes).into_owned()),
                1,
            ))
        }
        _ => Ok((Content::Image(image_texture(ctx, path, 1000)?), 1)),
    }
}

pub(super) fn image_texture(
    ctx: &Context,
    path: &Path,
    edge: u32,
) -> Result<TextureHandle, String> {
    let err = || tr("print.preview_failed").to_owned();
    let mut reader = image::ImageReader::open(path).map_err(|_| err())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20000);
    limits.max_image_height = Some(20000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| err())?;
    let pixels = if image.width().max(image.height()) > edge {
        image.thumbnail(edge, edge)
    } else {
        image
    }
    .into_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    Ok(ctx.load_texture(
        "print-preview",
        ColorImage::from_rgba_unmultiplied(size, pixels.as_raw()),
        TextureOptions::LINEAR,
    ))
}
