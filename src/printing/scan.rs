//! SANE scanner access and a small dependency-free PDF writer.
//!
//! `scanimage` is invoked directly, so device names and paths never pass
//! through a shell.  A page is written to the caller's temporary directory
//! and is only removed by the caller after it has been added to a document.

use crate::i18n::tr;
use image::{DynamicImage, GenericImageView, ImageReader, codecs::jpeg::JpegEncoder};
use std::{
    fs::{self, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Device {
    pub id: String,
    pub label: String,
}

/// List SANE devices using scanimage's machine-readable format.
pub(super) fn devices() -> Result<Vec<Device>, String> {
    let output = crate::device_cmd::run("scanimage", &["-f", "%d\t%v %m\n"], None, 15)
        .map_err(|_| tr("scan.devices_failed").to_owned())?;
    let mut list = Vec::new();
    for line in output.lines() {
        let Some((id, label)) = line.split_once('\t') else {
            continue;
        };
        let id = id.trim();
        if id.is_empty()
            || id
                .bytes()
                .any(|byte| byte == b'\0' || byte == b'\n' || byte == b'\r')
        {
            continue;
        }
        let label = label.trim();
        if list.iter().any(|device: &Device| device.id == id) {
            continue;
        }
        list.push(Device {
            id: id.to_owned(),
            label: if label.is_empty() {
                id.to_owned()
            } else {
                label.to_owned()
            },
        });
    }
    if list.is_empty() {
        return Err(tr("scan.no_devices").to_owned());
    }
    Ok(list)
}

/// Scan exactly one page into `dir`, returning its unique PNG path.
pub(super) fn capture(
    device: &str,
    dpi: u32,
    color: bool,
    dir: &Path,
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    if device.is_empty()
        || device
            .bytes()
            .any(|byte| byte == b'\0' || byte == b'\n' || byte == b'\r')
    {
        return Err(tr("scan.invalid_device").to_owned());
    }
    if !dir.is_dir() {
        return Err(tr("scan.temp_failed").to_owned());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = dir.join(format!("vetrune-scan-{}-{stamp}.png", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| tr("scan.temp_failed").to_owned())?;
    let mut command = Command::new("scanimage");
    command.args([
        "--device-name",
        device,
        "--format=png",
        "--resolution",
        &dpi.max(1).to_string(),
        "--mode",
        if color { "Color" } else { "Gray" },
    ]);
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            let _ = fs::remove_file(&path);
            if error.kind() == io::ErrorKind::NotFound {
                tr("scan.sane_missing").to_owned()
            } else {
                tr("scan.start_failed").to_owned()
            }
        })?;
    let status = wait_for_scan(child, stop, COMMAND_TIMEOUT);
    match status {
        Ok(status) if status.success() => Ok(path),
        Ok(_) if stop.load(Ordering::Relaxed) => {
            let _ = fs::remove_file(&path);
            Err(tr("scan.cancelled").to_owned())
        }
        Ok(_) => {
            let _ = fs::remove_file(&path);
            Err(tr("scan.failed").to_owned())
        }
        Err(error) => {
            let _ = fs::remove_file(&path);
            Err(error)
        }
    }
}

/// Write pages as a portable PDF without loading all page images at once.
pub(super) fn save(pages: &[(PathBuf, u32)], target: &Path) -> Result<(), String> {
    if pages.is_empty() {
        return Err(tr("scan.no_pages").to_owned());
    }
    if target.exists() {
        return Err(tr("scan.target_exists").to_owned());
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(tr("scan.save_failed").to_owned());
    }
    let temp =
        tempfile::NamedTempFile::new_in(parent).map_err(|_| tr("scan.save_failed").to_owned())?;
    let file = temp
        .reopen()
        .map_err(|_| tr("scan.save_failed").to_owned())?;
    let mut pdf = PdfWriter::new(BufWriter::new(file), pages.len())
        .map_err(|_| tr("scan.save_failed").to_owned())?;
    for (index, (path, dpi)) in pages.iter().enumerate() {
        let metadata =
            fs::symlink_metadata(path).map_err(|_| tr("scan.image_failed").to_owned())?;
        if !metadata.file_type().is_file() || metadata.len() > 128 * 1024 * 1024 {
            return Err(tr("scan.image_failed").to_owned());
        }
        let mut reader = ImageReader::open(path).map_err(|_| tr("scan.image_failed").to_owned())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(20_000);
        limits.max_image_height = Some(20_000);
        limits.max_alloc = Some(512 * 1024 * 1024);
        reader.limits(limits);
        let image = reader
            .decode()
            .map_err(|_| tr("scan.image_failed").to_owned())?;
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 100_000_000 {
            return Err(tr("scan.image_failed").to_owned());
        }
        pdf.page(index, &image, (*dpi).max(1))
            .map_err(|_| tr("scan.save_failed").to_owned())?;
    }
    let file = pdf
        .finish()
        .map_err(|_| tr("scan.save_failed").to_owned())?;
    let file = file
        .into_inner()
        .map_err(|_| tr("scan.save_failed").to_owned())?;
    file.sync_all()
        .map_err(|_| tr("scan.save_failed").to_owned())?;
    drop(file);
    match temp.persist_noclobber(target) {
        Ok(_) => {}
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(tr("scan.target_exists").to_owned());
        }
        Err(_) => return Err(tr("scan.save_failed").to_owned()),
    }
    Ok(())
}

fn wait_for_scan(
    mut child: Child,
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<std::process::ExitStatus, String> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(_) => return Err(tr("scan.failed").to_owned()),
        }
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr("scan.cancelled").to_owned());
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(tr("scan.timeout").to_owned());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

struct PdfWriter<W> {
    output: W,
    offsets: Vec<u64>,
    page_count: usize,
}

impl<W: Write + io::Seek> PdfWriter<W> {
    fn new(mut output: W, page_count: usize) -> io::Result<Self> {
        output.write_all(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
        let mut writer = Self {
            output,
            offsets: vec![0; 3 + page_count * 3],
            page_count,
        };
        writer.object(1, b"<< /Type /Catalog /Pages 2 0 R >>")?;
        Ok(writer)
    }

    fn page(&mut self, index: usize, image: &DynamicImage, dpi: u32) -> io::Result<()> {
        let image_id = 4 + index * 3;
        let page_id = 3 + index * 3;
        let content_id = page_id + 2;
        let rgb = image.to_rgb8();
        let (width, height) = image.dimensions();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode_image(&rgb)
            .map_err(|_| io::Error::other("jpeg encoding failed"))?;
        let (page_width, page_height) = if width > height {
            (841.89_f32, 595.28_f32)
        } else {
            (595.28, 841.89)
        };
        let physical_width = width as f32 * 72. / dpi as f32;
        let physical_height = height as f32 * 72. / dpi as f32;
        let scale = ((page_width - 48.) / physical_width)
            .min((page_height - 48.) / physical_height)
            .min(1.);
        let draw_width = physical_width * scale;
        let draw_height = physical_height * scale;
        let x = (page_width - draw_width) / 2.;
        let y = (page_height - draw_height) / 2.;
        let content =
            format!("q\n{draw_width:.3} 0 0 {draw_height:.3} {x:.3} {y:.3} cm\n/Im0 Do\nQ\n");
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_width:.3} {page_height:.3}] /Resources << /XObject << /Im0 {image_id} 0 R >> >> /Contents {content_id} 0 R >>"
        );
        self.object(page_id, page.as_bytes())?;
        self.image_object(image_id, width, height, &jpeg)?;
        self.object(
            content_id,
            format!(
                "<< /Length {} >>\nstream\n{}endstream",
                content.len(),
                content
            )
            .as_bytes(),
        )?;
        Ok(())
    }

    fn image_object(&mut self, id: usize, width: u32, height: u32, data: &[u8]) -> io::Result<()> {
        self.start(id)?;
        write!(
            self.output,
            "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            data.len()
        )?;
        self.output.write_all(data)?;
        self.output.write_all(b"\nendstream\nendobj\n")
    }

    fn object(&mut self, id: usize, body: &[u8]) -> io::Result<()> {
        self.start(id)?;
        self.output.write_all(body)?;
        self.output.write_all(b"\nendobj\n")
    }

    fn start(&mut self, id: usize) -> io::Result<()> {
        self.offsets[id] = self.output.stream_position()?;
        writeln!(self.output, "{id} 0 obj")
    }

    fn finish(mut self) -> io::Result<W> {
        let kids = (0..self.page_count)
            .map(|i| format!("{} 0 R", 3 + i * 3))
            .collect::<Vec<_>>()
            .join(" ");
        self.object(
            2,
            format!(
                "<< /Type /Pages /Kids [{kids}] /Count {} >>",
                self.page_count
            )
            .as_bytes(),
        )?;
        let xref = self.output.stream_position()?;
        writeln!(self.output, "xref\n0 {}", self.offsets.len())?;
        self.output.write_all(b"0000000000 65535 f \n")?;
        for offset in self.offsets.iter().skip(1) {
            writeln!(self.output, "{offset:010} 00000 n ")?;
        }
        writeln!(
            self.output,
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
            self.offsets.len()
        )?;
        self.output.flush()?;
        Ok(self.output)
    }
}
