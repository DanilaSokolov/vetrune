//! Build a separate user data pack without modifying the desktop assets.
use image::{
    RgbImage,
    codecs::jpeg::JpegEncoder,
    imageops::{FilterType, resize},
};
use std::{
    env,
    error::Error,
    fs,
    io::{self, Write},
    path::Path,
    thread,
};

const GROUPS: [&str; 7] = [
    "space",
    "cars",
    "nature",
    "mountains",
    "cities",
    "art",
    "music",
];
const TIERS: [(u32, u32); 5] = [
    (1920, 1080),
    (2560, 1440),
    (3200, 1800),
    (3840, 2160),
    (5120, 2880),
];
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

// Apply the same small luminance adjustment to all three components. Reject
// low-contrast JPEG noise, limit changes near hard edges and avoid overshoot.
fn detail(rgb: &mut RgbImage, radius: usize) {
    let stride = rgb.width() as usize;
    let luma: Vec<u8> = rgb
        .pixels()
        .map(|p| {
            let [r, g, b] = p.0.map(u32::from);
            ((54 * r + 183 * g + 19 * b + 128) >> 8) as u8
        })
        .collect();
    let vertical = radius * stride;
    for y in radius..rgb.height() as usize - radius {
        for x in radius..stride - radius {
            let i = y * stride + x;
            let c = i32::from(luma[i]);
            let mut lo = c;
            let mut hi = c;
            let mut total = 0;
            for j in [
                i - radius,
                i + radius,
                i - vertical,
                i + vertical,
                i - vertical - radius,
                i - vertical + radius,
                i + vertical - radius,
                i + vertical + radius,
            ] {
                let v = i32::from(luma[j]);
                lo = lo.min(v);
                hi = hi.max(v);
                total += v;
            }
            let span = hi - lo;
            if span < 8 {
                continue;
            }
            let response = 8 * c - total;
            let weight = (span - 7).min(16) * (256 - span).min(160);
            let delta = (response * weight / (16 * 160 * 16))
                .clamp(-7, 7)
                .clamp(lo - c, hi - c);
            if delta != 0 {
                for v in &mut rgb.get_pixel_mut(x as u32, y as u32).0 {
                    *v = (i32::from(*v) + delta).clamp(0, 255) as u8;
                }
            }
        }
    }
}

fn render(source: &Path, out: &Path, name: &str) -> Result<()> {
    let original = image::open(source.join(name))?.into_rgb8();
    let (w, h) = original.dimensions();
    // At most a one-pixel rounding difference from 16:9. Never crop a subject.
    if (i64::from(w) * 9 - i64::from(h) * 16).abs() > 16 || w < 1024 {
        return Err(format!("unexpected source dimensions for {name}: {w}x{h}").into());
    }
    for (width, height) in TIERS {
        let folder = out.join(format!("{width}x{height}"));
        fs::create_dir_all(&folder)?;
        let path = folder.join(name);
        let mut frame = resize(&original, width, height, FilterType::Lanczos3);
        detail(&mut frame, if width >= 3840 { 2 } else { 1 });
        let mut jpeg = vec![];
        JpegEncoder::new_with_quality(&mut jpeg, 94).encode_image(&frame)?;
        drop(frame);
        if jpeg.len() > 32 * 1024 * 1024 {
            return Err(format!("too large: {}", path.display()).into());
        }
        let mut reader =
            image::ImageReader::with_format(io::Cursor::new(&jpeg), image::ImageFormat::Jpeg);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let decoded = reader.decode()?.into_rgb8();
        if decoded.dimensions() != (width, height) {
            return Err("invalid size after encoding".into());
        }
        // Check that the compressed result remains close to the original scene.
        let small = resize(&decoded, w, h, FilterType::Triangle);
        let error = original
            .as_raw()
            .iter()
            .zip(small.as_raw())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum::<u64>();
        let mae = error as f64 / original.as_raw().len() as f64;
        if mae > 10. {
            return Err(format!("unexpected image difference for {name} ({mae:.2})").into());
        }
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        file.write_all(&jpeg)?;
        println!("{width}x{height}/{name} {} {mae:.2}", jpeg.len());
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [source, output, rest @ ..] = args.as_slice() else {
        return Err("usage: vetrune-wallpapers SOURCE OUTPUT [NAME.jpg]".into());
    };
    let source = Path::new(source);
    let out = Path::new(output).join("vetrune/wallpapers");
    let mut names = GROUPS
        .into_iter()
        .flat_map(|group| (1..=5).map(move |n| format!("{group}-{n}.jpg")))
        .collect::<Vec<_>>();
    if let [name] = rest {
        names.retain(|n| std::ffi::OsStr::new(n) == name);
    }
    if names.is_empty() || rest.len() > 1 {
        return Err("invalid wallpaper selection".into());
    }
    // Each 5K worker holds two full-resolution images at peak.
    let jobs = thread::available_parallelism()?
        .get()
        .min(3)
        .min(names.len());
    thread::scope(|scope| -> Result<()> {
        let mut workers = vec![];
        for worker in 0..jobs {
            let out = &out;
            let names = &names;
            workers.push(scope.spawn(move || -> Result<()> {
                for name in names.iter().skip(worker).step_by(jobs) {
                    render(source, out, name)?;
                }
                Ok(())
            }));
        }
        for worker in workers {
            worker
                .join()
                .map_err(|_| io::Error::other("worker stopped"))??;
        }
        Ok(())
    })
}
