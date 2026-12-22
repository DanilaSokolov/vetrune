//! Small, dependency-free system sampler used by the desktop monitor.
//!
//! Linux values are read from the procfs and cgroup v2 interfaces directly.
//! A sampler deliberately keeps the previous counters: rates and CPU usage
//! are interval measurements, so they are `None` on the first sample (and
//! after a counter reset).

#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::io;
#[cfg(target_os = "linux")]
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub cpu: Option<f32>,
    pub logical: Vec<(u32, Option<f32>)>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub read_bps: Option<f64>,
    pub write_bps: Option<f64>,
    pub rx_bps: Option<f64>,
    pub tx_bps: Option<f64>,
    pub processes: Vec<Process>,
    /// Number of visible processes. The full process records are collected
    /// only while the Processes tab is active, but the overview still shows
    /// this inexpensive count.
    pub process_count: usize,
    pub container: bool,
    pub cpus: f32,
}

#[derive(Debug, Clone)]
pub struct Process {
    pub pid: u32,
    pub start_time: u64,
    pub uid: Option<u32>,
    pub name: String,
    pub user: String,
    pub cpu: Option<f32>,
    pub rss: u64,
    pub state: char,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct CpuTicks {
    busy: u64,
    total: u64,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
struct CpuRead {
    aggregate: CpuTicks,
    logical: Vec<(u32, CpuTicks)>,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct CgroupCpu {
    usage_usec: u64,
    quota_cores: Option<f64>,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct ProcessTicks {
    ticks: u64,
    start_time: u64,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct IoCounters {
    at: Instant,
    read: u64,
    write: u64,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct NetCounters {
    at: Instant,
    rx: u64,
    tx: u64,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
struct Cgroup {
    path: std::path::PathBuf,
}

/// Stateful system sampler.  Counter based fields become useful after the
/// second successful call to [`Sampler::sample_with_processes`].
#[derive(Debug)]
pub struct Sampler {
    #[cfg(target_os = "linux")]
    previous_system: Option<CpuTicks>,
    #[cfg(target_os = "linux")]
    previous_logical: HashMap<u32, CpuTicks>,
    #[cfg(target_os = "linux")]
    previous_cgroup: Option<CgroupCpu>,
    #[cfg(target_os = "linux")]
    previous_at: Option<Instant>,
    #[cfg(target_os = "linux")]
    previous_io: Option<IoCounters>,
    #[cfg(target_os = "linux")]
    previous_net: Option<NetCounters>,
    #[cfg(target_os = "linux")]
    previous_processes: HashMap<u32, ProcessTicks>,
    #[cfg(target_os = "linux")]
    cgroup: Option<Cgroup>,
    #[cfg(target_os = "linux")]
    page_size: u64,
    #[cfg(target_os = "linux")]
    clock_ticks: u64,
    #[cfg(target_os = "linux")]
    passwd: Option<HashMap<u32, String>>,
}

impl Default for Sampler {
    fn default() -> Self {
        #[cfg(target_os = "linux")]
        {
            return Self {
                previous_system: None,
                previous_logical: HashMap::new(),
                previous_cgroup: None,
                previous_at: None,
                previous_io: None,
                previous_net: None,
                previous_processes: HashMap::new(),
                cgroup: find_cgroup(),
                page_size: system_page_size(),
                clock_ticks: system_clock_ticks(),
                passwd: None,
            };
        }

        #[cfg(not(target_os = "linux"))]
        {
            Self {}
        }
    }
}

impl Sampler {
    /// Collect the lightweight system counters and optionally scan every
    /// process. Only the visible process table needs per-PID statistics.
    pub fn sample_with_processes(&mut self, include_processes: bool) -> io::Result<Snapshot> {
        #[cfg(target_os = "linux")]
        {
            self.sample_linux(include_processes)
        }

        #[cfg(not(target_os = "linux"))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Linux procfs required",
            ))
        }
    }

    #[cfg(target_os = "linux")]
    fn sample_linux(&mut self, include_processes: bool) -> io::Result<Snapshot> {
        let now = Instant::now();
        let container = is_container(self.cgroup.as_ref());
        // A systemd login scope on native Linux is not a container.
        if !container {
            self.cgroup = None;
        }
        let cpu_read = read_cpu_ticks()?;
        let logical = logical_cpu_percent(&self.previous_logical, &cpu_read.logical);
        let system = cpu_read.aggregate;
        let cgroup_cpu = self.cgroup.as_ref().and_then(read_cgroup_cpu);
        let cpus = effective_cpus(self.cgroup.as_ref(), cgroup_cpu);
        let cpu = if container && (cgroup_cpu.is_none() || self.previous_cgroup.is_none()) {
            None
        } else {
            cpu_percent(
                self.previous_system,
                system,
                self.previous_cgroup,
                cgroup_cpu,
                self.previous_at,
                now,
                cpus,
            )
        };

        let (memory_used, memory_total) = if container && self.cgroup.is_none() {
            (0, 0)
        } else {
            read_memory(self.cgroup.as_ref())
        };
        let (read_bps, write_bps) = self.read_io(now, container);
        let (rx_bps, tx_bps) = self.read_net(now);
        let process_count = read_process_count();
        let processes = if include_processes {
            self.read_processes(now, cpus)
        } else {
            // Do not retain the expensive table between overview samples.
            self.previous_processes.clear();
            Vec::new()
        };

        self.previous_system = Some(system);
        self.previous_logical = cpu_read.logical.into_iter().collect();
        self.previous_cgroup = cgroup_cpu;
        self.previous_at = Some(now);

        Ok(Snapshot {
            cpu,
            logical,
            memory_used,
            memory_total,
            read_bps,
            write_bps,
            rx_bps,
            tx_bps,
            processes,
            process_count,
            container,
            cpus,
        })
    }

    #[cfg(target_os = "linux")]
    fn read_io(&mut self, now: Instant, container: bool) -> (Option<f64>, Option<f64>) {
        let counters = if container {
            self.cgroup.as_ref().and_then(Cgroup::io_bytes)
        } else {
            read_disk_counters()
        };
        let (read, write) = match counters {
            Some(value) => value,
            None => return (None, None),
        };
        let current = IoCounters {
            at: now,
            read,
            write,
        };
        let rates = self.previous_io.and_then(|previous| {
            interval_rates(previous.at, now, previous.read, read, previous.write, write)
        });
        self.previous_io = Some(current);
        rates.unwrap_or((None, None))
    }

    #[cfg(target_os = "linux")]
    fn read_net(&mut self, now: Instant) -> (Option<f64>, Option<f64>) {
        let (rx, tx) = match read_network_counters() {
            Some(value) => value,
            None => return (None, None),
        };
        let current = NetCounters { at: now, rx, tx };
        let rates = self.previous_net.and_then(|previous| {
            interval_rates(previous.at, now, previous.rx, rx, previous.tx, tx)
        });
        self.previous_net = Some(current);
        rates.unwrap_or((None, None))
    }

    #[cfg(target_os = "linux")]
    fn read_processes(&mut self, now: Instant, cpus: f32) -> Vec<Process> {
        let old = std::mem::take(&mut self.previous_processes);
        let mut next = HashMap::new();
        let mut processes = Vec::new();
        let page_size = self.page_size.max(1);
        let clock_ticks = self.clock_ticks.max(1);
        let elapsed = self
            .previous_at
            .map(|at| now.duration_since(at).as_secs_f64());
        let passwd = self.passwd.get_or_insert_with(read_passwd);

        let entries = match std::fs::read_dir("/proc") {
            Ok(entries) => entries,
            Err(_) => {
                self.previous_processes = next;
                return processes;
            }
        };

        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|value| value.parse::<u32>().ok()) else {
                continue;
            };
            let stat_path = entry.path().join("stat");
            let Ok(stat) = std::fs::read(stat_path) else {
                // Processes can disappear between read_dir and read(2).
                continue;
            };
            let Some(parsed) = parse_process_stat(&stat) else {
                continue;
            };
            let current_ticks = ProcessTicks {
                ticks: parsed.utime.saturating_add(parsed.stime),
                start_time: parsed.start_time,
            };
            let cpu = old.get(&pid).and_then(|previous| {
                if previous.start_time != current_ticks.start_time {
                    return None;
                }
                let elapsed = elapsed.filter(|seconds| *seconds > 0.0)?;
                let delta = current_ticks.ticks.checked_sub(previous.ticks)?;
                let value = (delta as f64 / clock_ticks as f64) / elapsed * 100.0;
                if value.is_finite() {
                    // Linux reports process time per logical CPU.  Thus a
                    // multithreaded process can legitimately exceed 100%.
                    Some(value.max(0.0).min(100.0 * f64::from(cpus.max(1.0))) as f32)
                } else {
                    None
                }
            });
            next.insert(pid, current_ticks);

            let uid = read_process_uid(pid);
            let user = uid
                .and_then(|uid| passwd.get(&uid).cloned().or_else(|| Some(uid.to_string())))
                .unwrap_or_else(|| "?".to_owned());
            processes.push(Process {
                pid,
                start_time: parsed.start_time,
                uid,
                name: parsed.name,
                user,
                cpu,
                rss: parsed.rss_pages.saturating_mul(page_size),
                state: parsed.state,
            });
        }

        self.previous_processes = next;
        processes
    }
}

#[cfg(target_os = "linux")]
fn read_process_count() -> usize {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .count()
}

#[cfg(target_os = "linux")]
fn cpu_percent(
    previous_system: Option<CpuTicks>,
    current_system: CpuTicks,
    previous_cgroup: Option<CgroupCpu>,
    current_cgroup: Option<CgroupCpu>,
    previous_at: Option<Instant>,
    now: Instant,
    cpus: f32,
) -> Option<f32> {
    let elapsed = now.duration_since(previous_at?).as_secs_f64();
    if elapsed <= 0.0 || !elapsed.is_finite() {
        return None;
    }

    if let (Some(previous), Some(current)) = (previous_cgroup, current_cgroup)
        && let Some(delta) = current.usage_usec.checked_sub(previous.usage_usec)
    {
        let capacity = f64::from(cpus).max(0.000_001);
        let value = delta as f64 / (elapsed * capacity * 1_000_000.0) * 100.0;
        if value.is_finite() {
            return Some(value.clamp(0.0, 100.0) as f32);
        }
    }

    let previous = previous_system?;
    let delta_total = current_system.total.checked_sub(previous.total)?;
    let delta_busy = current_system.busy.checked_sub(previous.busy)?;
    if delta_total == 0 {
        return None;
    }
    Some(((delta_busy as f64 / delta_total as f64) * 100.0).clamp(0.0, 100.0) as f32)
}

#[cfg(target_os = "linux")]
fn logical_cpu_percent(
    previous: &HashMap<u32, CpuTicks>,
    current: &[(u32, CpuTicks)],
) -> Vec<(u32, Option<f32>)> {
    current
        .iter()
        .map(|(id, current)| {
            let value = previous.get(id).and_then(|previous| {
                let delta_total = current.total.checked_sub(previous.total)?;
                let delta_busy = current.busy.checked_sub(previous.busy)?;
                if delta_total == 0 {
                    return None;
                }
                let value = delta_busy as f64 / delta_total as f64 * 100.0;
                value.is_finite().then(|| value.clamp(0.0, 100.0) as f32)
            });
            (*id, value)
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn interval_rates(
    previous_at: Instant,
    current_at: Instant,
    previous_read: u64,
    current_read: u64,
    previous_write: u64,
    current_write: u64,
) -> Option<(Option<f64>, Option<f64>)> {
    let elapsed = current_at.duration_since(previous_at).as_secs_f64();
    if elapsed <= 0.0 || !elapsed.is_finite() {
        return None;
    }
    let read = current_read
        .checked_sub(previous_read)
        .map(|delta| delta as f64 / elapsed);
    let write = current_write
        .checked_sub(previous_write)
        .map(|delta| delta as f64 / elapsed);
    Some((read, write))
}

#[cfg(target_os = "linux")]
fn read_cpu_ticks() -> io::Result<CpuRead> {
    let text = std::fs::read_to_string("/proc/stat")?;
    let mut aggregate = None;
    let mut logical = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            continue;
        };
        let id = name
            .strip_prefix("cpu")
            .and_then(|value| (!value.is_empty()).then_some(value))
            .and_then(|value| value.parse::<u32>().ok());
        if name != "cpu" && id.is_none() {
            continue;
        }
        let values: Vec<u64> = fields.filter_map(|value| value.parse().ok()).collect();
        if values.len() < 5 {
            if name == "cpu" {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "short aggregate cpu line in /proc/stat",
                ));
            }
            continue;
        }
        let total = values.iter().take(8).copied().sum::<u64>();
        let idle = values[3].saturating_add(values[4]);
        let ticks = CpuTicks {
            busy: total.saturating_sub(idle),
            total,
        };
        if name == "cpu" {
            aggregate = Some(ticks);
        } else if let Some(id) = id {
            logical.push((id, ticks));
        }
    }
    let Some(aggregate) = aggregate else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing aggregate cpu line in /proc/stat",
        ));
    };
    logical.sort_unstable_by_key(|(id, _)| *id);
    Ok(CpuRead { aggregate, logical })
}

#[cfg(target_os = "linux")]
fn read_memory(cgroup: Option<&Cgroup>) -> (u64, u64) {
    let mut total = 0_u64;
    let mut available = 0_u64;
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let Some(key) = fields.next() else { continue };
            let Some(value) = fields.next().and_then(|value| value.parse::<u64>().ok()) else {
                continue;
            };
            let bytes = value.saturating_mul(1024);
            match key {
                "MemTotal:" => total = bytes,
                "MemAvailable:" => available = bytes,
                _ => {}
            }
        }
    }

    if let Some(cgroup) = cgroup {
        let current = cgroup.read_u64("memory.current");
        let limit = cgroup
            .read_value("memory.max")
            .and_then(|value| value.trim().parse::<u64>().ok());
        if let Some(current) = current {
            let cgroup_total = limit.filter(|limit| *limit > 0).unwrap_or(total).min(total);
            let inactive = cgroup
                .read_value("memory.stat")
                .and_then(|text| {
                    text.lines().find_map(|line| {
                        line.strip_prefix("inactive_file ")?
                            .trim()
                            .parse::<u64>()
                            .ok()
                    })
                })
                .unwrap_or(0);
            let current = current.saturating_sub(inactive);
            if cgroup_total > 0 {
                return (current.min(cgroup_total), cgroup_total);
            }
        }
        return (0, 0);
    }

    if total == 0 {
        return (0, 0);
    }
    (total.saturating_sub(available.min(total)), total)
}

#[cfg(target_os = "linux")]
fn read_disk_counters() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/diskstats").ok()?;
    let mut physical = (0_u64, 0_u64);
    let mut logical = (0_u64, 0_u64);
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 {
            continue;
        }
        let name = fields[2];
        let Ok(read_sectors) = fields[5].parse::<u64>() else {
            continue;
        };
        let Ok(write_sectors) = fields[9].parse::<u64>() else {
            continue;
        };
        let bytes = (
            read_sectors.saturating_mul(512),
            write_sectors.saturating_mul(512),
        );
        if is_physical_disk(name) {
            physical.0 = physical.0.saturating_add(bytes.0);
            physical.1 = physical.1.saturating_add(bytes.1);
        } else if is_logical_disk(name) {
            logical.0 = logical.0.saturating_add(bytes.0);
            logical.1 = logical.1.saturating_add(bytes.1);
        }
    }
    if physical != (0, 0) {
        Some(physical)
    } else if logical != (0, 0) {
        Some(logical)
    } else {
        Some((0, 0))
    }
}

#[cfg(target_os = "linux")]
fn is_physical_disk(name: &str) -> bool {
    let prefixes = ["sd", "hd", "vd", "xvd", "nvme", "mmcblk", "dasd"];
    if !prefixes.iter().any(|prefix| name.starts_with(prefix)) {
        return false;
    }
    if name.starts_with("nvme") {
        return !name
            .get(name.find('n').unwrap_or(name.len())..)
            .is_some_and(|rest| rest.contains('p'));
    }
    if name.starts_with("mmcblk") {
        return !name.contains('p');
    }
    !name
        .chars()
        .last()
        .is_some_and(|character| character.is_ascii_digit())
}

#[cfg(target_os = "linux")]
fn is_logical_disk(name: &str) -> bool {
    (name.starts_with("dm-") || name.starts_with("md"))
        && !name.chars().all(|character| character.is_ascii_digit())
}

#[cfg(target_os = "linux")]
fn read_network_counters() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/net/dev").ok()?;
    let mut rx = 0_u64;
    let mut tx = 0_u64;
    for line in text.lines().skip(2) {
        let Some((interface, values)) = line.split_once(':') else {
            continue;
        };
        if interface.trim() == "lo" {
            continue;
        }
        let fields: Vec<&str> = values.split_whitespace().collect();
        if fields.len() < 9 {
            continue;
        }
        if let Ok(value) = fields[0].parse::<u64>() {
            rx = rx.saturating_add(value);
        }
        if let Ok(value) = fields[8].parse::<u64>() {
            tx = tx.saturating_add(value);
        }
    }
    Some((rx, tx))
}

#[cfg(target_os = "linux")]
pub(super) struct ParsedProcessStat {
    pub(super) name: String,
    pub(super) state: char,
    utime: u64,
    stime: u64,
    pub(super) start_time: u64,
    rss_pages: u64,
}

#[cfg(target_os = "linux")]
pub(super) fn parse_process_stat(data: &[u8]) -> Option<ParsedProcessStat> {
    let open = data.iter().position(|byte| *byte == b'(')?;
    let close = data.iter().rposition(|byte| *byte == b')')?;
    if close <= open + 1 {
        return None;
    }
    let name = String::from_utf8_lossy(&data[open + 1..close]).replace(char::is_control, " ");
    let tail: Vec<&[u8]> = data[close + 1..]
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if tail.len() <= 21 {
        return None;
    }
    let state = *tail.first()?.first()? as char;
    let utime = parse_bytes_u64(tail.get(11)?)?;
    let stime = parse_bytes_u64(tail.get(12)?)?;
    let start_time = parse_bytes_u64(tail.get(19)?)?;
    let rss_pages = parse_bytes_i64(tail.get(21)?).unwrap_or(0).max(0) as u64;
    Some(ParsedProcessStat {
        name,
        state,
        utime,
        stime,
        start_time,
        rss_pages,
    })
}

#[cfg(target_os = "linux")]
fn parse_bytes_u64(value: &[u8]) -> Option<u64> {
    std::str::from_utf8(value).ok()?.parse().ok()
}

#[cfg(target_os = "linux")]
fn parse_bytes_i64(value: &[u8]) -> Option<i64> {
    std::str::from_utf8(value).ok()?.parse().ok()
}

#[cfg(target_os = "linux")]
fn read_process_uid(pid: u32) -> Option<u32> {
    let path = format!("/proc/{pid}/status");
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .find(|line| line.starts_with("Uid:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
}

#[cfg(target_os = "linux")]
fn read_passwd() -> HashMap<u32, String> {
    let mut users = HashMap::new();
    let Ok(text) = std::fs::read_to_string("/etc/passwd") else {
        return users;
    };
    for line in text.lines() {
        let mut fields = line.split(':');
        let Some(name) = fields.next() else { continue };
        let _password = fields.next();
        let Some(uid) = fields.next().and_then(|value| value.parse::<u32>().ok()) else {
            continue;
        };
        users.insert(uid, name.to_owned());
    }
    users
}

#[cfg(target_os = "linux")]
fn system_page_size() -> u64 {
    // sysconf is the portable POSIX way to obtain the kernel page size; a
    // sane fallback keeps sampling usable in unusual procfs environments.
    let value = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(value)
        .ok()
        .filter(|value| *value > 0)
        .unwrap_or(4096)
}

#[cfg(target_os = "linux")]
fn system_clock_ticks() -> u64 {
    let value = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(value)
        .ok()
        .filter(|value| *value > 0)
        .unwrap_or(100)
}

#[cfg(target_os = "linux")]
fn find_cgroup() -> Option<Cgroup> {
    let mountpoint = std::fs::read_to_string("/proc/self/mountinfo")
        .ok()?
        .lines()
        .find_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let filesystem = after.split_whitespace().next()?;
            if filesystem != "cgroup2" {
                return None;
            }
            let mountpoint = before.split_whitespace().nth(4)?;
            Some(unescape_mountinfo(mountpoint))
        })?;
    let relative = std::fs::read_to_string("/proc/self/cgroup")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?
        .trim_matches('/')
        .to_owned();
    let path = if relative.is_empty() {
        std::path::PathBuf::from(&mountpoint)
    } else {
        std::path::Path::new(&mountpoint).join(relative)
    };
    Some(Cgroup { path })
}

#[cfg(target_os = "linux")]
fn unescape_mountinfo(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = String::with_capacity(value.len());
    let mut index = 0;
    while index < bytes.len() {
        if index + 3 < bytes.len()
            && bytes[index] == b'\\'
            && bytes[index + 1].is_ascii_digit()
            && bytes[index + 2].is_ascii_digit()
            && bytes[index + 3].is_ascii_digit()
        {
            let value =
                (bytes[index + 1] - b'0') * 64 + (bytes[index + 2] - b'0') * 8 + bytes[index + 3]
                    - b'0';
            output.push(value as char);
            index += 4;
        } else {
            output.push(bytes[index] as char);
            index += 1;
        }
    }
    output
}

#[cfg(target_os = "linux")]
impl Cgroup {
    fn read_value(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.path.join(name)).ok()
    }

    fn io_bytes(&self) -> Option<(u64, u64)> {
        let io = self.read_value("io.stat")?;
        let (mut read, mut written) = (0_u64, 0_u64);
        for token in io.split_whitespace() {
            if let Some(n) = token.strip_prefix("rbytes=") {
                read = read.saturating_add(n.parse().ok()?);
            }
            if let Some(n) = token.strip_prefix("wbytes=") {
                written = written.saturating_add(n.parse().ok()?);
            }
        }
        Some((read, written))
    }

    fn read_u64(&self, name: &str) -> Option<u64> {
        self.read_value(name)?.trim().parse().ok()
    }

    fn quota_cores(&self) -> Option<f64> {
        let value = self.read_value("cpu.max")?;
        let mut fields = value.split_whitespace();
        let quota = fields.next()?;
        let period = fields.next()?.parse::<f64>().ok()?;
        if quota == "max" || period <= 0.0 {
            return None;
        }
        let quota = quota.parse::<f64>().ok()?;
        (quota > 0.0).then_some(quota / period)
    }

    fn cpuset_count(&self) -> Option<usize> {
        let value = self
            .read_value("cpuset.cpus.effective")
            .or_else(|| self.read_value("cpuset.cpus"))?;
        parse_cpu_set(value.trim())
    }
}

#[cfg(target_os = "linux")]
fn read_cgroup_cpu(cgroup: &Cgroup) -> Option<CgroupCpu> {
    Some(CgroupCpu {
        usage_usec: cgroup.read_value("cpu.stat")?.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next() == Some("usage_usec"))
                .then(|| fields.next()?.parse::<u64>().ok())
                .flatten()
        })?,
        quota_cores: cgroup.quota_cores(),
    })
}

#[cfg(target_os = "linux")]
fn parse_cpu_set(value: &str) -> Option<usize> {
    let mut count = 0_usize;
    for range in value.split(',').filter(|range| !range.trim().is_empty()) {
        let mut bounds = range.trim().split('-');
        let first = bounds.next()?.parse::<usize>().ok()?;
        let last = bounds
            .next()
            .unwrap_or(range.trim())
            .parse::<usize>()
            .ok()?;
        count = count.checked_add(last.checked_sub(first)?.saturating_add(1))?;
    }
    (count > 0).then_some(count)
}

#[cfg(target_os = "linux")]
fn effective_cpus(cgroup: Option<&Cgroup>, cpu: Option<CgroupCpu>) -> f32 {
    let host = std::thread::available_parallelism()
        .map(|value| value.get() as f64)
        .unwrap_or(1.0);
    let cpuset = cgroup
        .and_then(Cgroup::cpuset_count)
        .map(|count| count as f64);
    let quota = cpu
        .and_then(|cpu| cpu.quota_cores)
        .or_else(|| cgroup.and_then(Cgroup::quota_cores));
    host.min(cpuset.unwrap_or(host))
        .min(quota.unwrap_or(host))
        .max(0.000_001) as f32
}

#[cfg(target_os = "linux")]
fn is_container(cgroup: Option<&Cgroup>) -> bool {
    if std::path::Path::new("/.dockerenv").exists()
        || std::path::Path::new("/.containerenv").exists()
    {
        return true;
    }
    let Some(cgroup) = cgroup else { return false };
    let value = cgroup.path.to_string_lossy().to_ascii_lowercase();
    ["docker", "kubepods", "containerd", "libpod", "lxc"]
        .iter()
        .any(|marker| value.contains(marker))
}
