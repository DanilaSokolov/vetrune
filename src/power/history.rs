//! One minute per point, retained only in the private runtime directory.
//! The session's active sampler is the sole writer. Readers never observe a partial update.
use super::{Status, Supply, now};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

const DAY: u64 = 86400;
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Point {
    pub at: u64,
    pub percent: Option<f64>,
    pub discharge: Option<f64>,
}

impl Point {
    pub fn new(at: u64, s: &Supply) -> Self {
        Self {
            at,
            percent: s.percent,
            discharge: s.watts.filter(|_| s.status == Status::Discharging),
        }
    }
}
pub(super) fn runtime() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let meta = fs::symlink_metadata(&dir).ok()?;
    // SAFETY: geteuid takes no arguments and cannot fail.
    if !dir.is_absolute()
        || !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
    {
        return None;
    }
    Some(dir)
}
fn path() -> Option<PathBuf> {
    Some(runtime()?.join("vetrune-power-v1.json"))
}
pub fn recent() -> Vec<Point> {
    let Some(path) = path() else { return vec![] };
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() < 256 * 1024) {
        return vec![];
    }
    let mut data: Vec<Point> = fs::read(path)
        .ok()
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or_default();
    let t = now();
    data.retain(|p| p.at <= t && t - p.at < DAY);
    data
}

pub(super) fn record(data: &mut Vec<Point>, point: Point) -> io::Result<()> {
    if data
        .last()
        .is_some_and(|prev| prev.at / 60 == point.at / 60)
    {
        return Ok(());
    }
    let Some(path) = path() else { return Ok(()) };
    data.retain(|p| p.at < point.at && point.at - p.at < DAY);
    data.push(point);
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let written = out
        .write_all(&serde_json::to_vec(data)?)
        .and_then(|_| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(tmp);
    }
    written
}
