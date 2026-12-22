//! i915 exposes a PMU per adapter. Read the busiest engine, never add
//! concurrent percentages. Lack of perf permissions is a missing sample.
use super::read;
use std::{
    fs::{self, File},
    io::Read,
    os::fd::FromRawFd,
    path::Path,
};

pub(super) struct Counters(Vec<(File, Option<(u64, u64)>)>);

impl Counters {
    pub(super) fn open(device: &Path) -> Self {
        let pmus = Path::new("/sys/bus/event_source/devices");
        let Some(address) = device.file_name().and_then(|n| n.to_str()) else {
            return Self(Vec::new());
        };
        let mut pmu = pmus.join(format!("i915_{}", address.replace(':', "_")));
        if !pmu.is_dir() && address == "0000:00:02.0" {
            pmu = pmus.join("i915");
        }
        let Some(kind) = read(pmu.join("type")).and_then(|n| n.parse::<u32>().ok()) else {
            return Self(Vec::new());
        };
        let cpu = read(pmu.join("cpumask"))
            .and_then(|s| s.split([',', '-']).next()?.parse::<i32>().ok())
            .unwrap_or(0);
        let mut events = Vec::new();
        for event in fs::read_dir(pmu.join("events"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if !event.file_name().to_string_lossy().ends_with("-busy") {
                continue;
            }
            let Some(config) = read(event.path()).and_then(|s| {
                let value = s.strip_prefix("config=")?;
                if let Some(hex) = value.strip_prefix("0x") {
                    u64::from_str_radix(hex, 16).ok()
                } else {
                    value.parse().ok()
                }
            }) else {
                continue;
            };
            // PERF_ATTR_SIZE_VER0. read_format = PERF_FORMAT_TOTAL_TIME_ENABLED.
            #[repr(C)]
            struct Attr {
                kind: u32,
                size: u32,
                config: u64,
                period: u64,
                sample: u64,
                format: u64,
                reserved: [u64; 3],
            }
            let attr = Attr {
                kind,
                size: std::mem::size_of::<Attr>() as u32,
                config,
                period: 0,
                sample: 0,
                format: 1,
                reserved: [0; 3],
            };
            // SAFETY: perf_event_open copies a 64-byte attr and returns a
            // new owned fd on success. PERF_FLAG_FD_CLOEXEC prevents leaks.
            let fd = unsafe {
                libc::syscall(libc::SYS_perf_event_open, &attr, -1i32, cpu, -1i32, 8usize)
            };
            if fd >= 0 {
                events.push((unsafe { File::from_raw_fd(fd as i32) }, None));
            }
        }
        Self(events)
    }

    pub(super) fn sample(&mut self) -> Option<f64> {
        self.0
            .iter_mut()
            .filter_map(|(file, previous)| {
                let mut bytes = [0; 16];
                file.read_exact(&mut bytes).ok()?;
                let busy = u64::from_ne_bytes(bytes[..8].try_into().ok()?);
                let time = u64::from_ne_bytes(bytes[8..].try_into().ok()?);
                let (last_busy, last_time) = previous.replace((busy, time))?;
                let duration = time.checked_sub(last_time)?;
                if duration == 0 {
                    return None;
                }
                Some((busy.checked_sub(last_busy)? as f64 * 100. / duration as f64).min(100.))
            })
            .reduce(f64::max)
    }
}
