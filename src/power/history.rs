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
    #[serde(default)]
    pub energy_wh: Option<f64>,
    #[serde(default)]
    pub batteries: Option<usize>,
}

impl Point {
    pub fn new(at: u64, s: &Supply) -> Self {
        Self {
            at,
            percent: s.percent,
            discharge: s.watts.filter(|_| s.status == Status::Discharging),
            energy_wh: (s.status == Status::Discharging)
                .then_some(s.energy_wh)
                .flatten(),
            batteries: Some(s.batteries),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct DischargeMeasurement {
    pub watt_hours: f64,
    pub average_watts: f64,
    pub minutes: f64,
}

/// Measure the most recent uninterrupted discharge interval with a usable
/// battery-energy counter.  A missing sample, charging state, counter growth,
/// invalid value, or gap longer than two minutes starts a new interval.
pub fn recent_discharge<'a, I>(points: I) -> Option<DischargeMeasurement>
where
    I: DoubleEndedIterator<Item = &'a Point>,
{
    const MAX_INTERVAL: u64 = 60 * 60;
    const MAX_GAP: u64 = 2 * 60;
    const MIN_INTERVAL: u64 = 5 * 60;

    let mut points = points.rev();
    let newest = points.next()?;
    let newest_energy = newest
        .energy_wh
        .filter(|value| value.is_finite() && *value >= 0.)?;
    let mut oldest_at = newest.at;
    let mut previous_at = newest.at;
    let mut oldest_energy = newest_energy;
    let mut previous_batteries = newest.batteries;
    for point in points {
        let Some(energy) = point
            .energy_wh
            .filter(|value| value.is_finite() && *value >= 0.)
        else {
            break;
        };
        let Some(gap) = previous_at.checked_sub(point.at) else {
            break;
        };
        if gap == 0 || gap > MAX_GAP || newest.at.saturating_sub(point.at) > MAX_INTERVAL {
            break;
        }
        if energy < oldest_energy
            || (point.batteries.is_some()
                && previous_batteries.is_some()
                && point.batteries != previous_batteries)
        {
            break;
        }
        previous_at = point.at;
        oldest_at = point.at;
        oldest_energy = energy;
        previous_batteries = point.batteries;
    }
    let elapsed = newest.at.saturating_sub(oldest_at);
    let watt_hours = oldest_energy - newest_energy;
    if elapsed < MIN_INTERVAL || !watt_hours.is_finite() || watt_hours <= 0. {
        return None;
    }
    Some(DischargeMeasurement {
        watt_hours,
        average_watts: watt_hours * 3600. / elapsed as f64,
        minutes: elapsed as f64 / 60.,
    })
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
    if let Some(prev) = data.last().filter(|prev| prev.at / 60 == point.at / 60) {
        // Preserve a brief interruption even if the cable was unplugged
        // again before the next minute. Never average across that boundary.
        if prev.energy_wh.is_none()
            || (point.energy_wh.is_some() && prev.batteries == point.batteries)
        {
            return Ok(());
        }
        data.pop();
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
