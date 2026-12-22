//! Read-only checks. Never refresh the system sync database outside a full upgrade.
use crate::preferences;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::{
    fs,
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const AUTO: &str = "arch-update-notifications";
pub const INTERVAL: u64 = 6 * 3600;
const SEEN: &str = "arch-update-notified";
const ERROR: &str = "updates.failed";

pub fn available() -> bool {
    cfg!(target_os = "linux")
        && super::detect() == super::Distro::Arch
        && !Path::new("/run/archiso").exists()
        && !Path::new("/etc/vetrune-demo").exists()
}

pub fn enabled() -> bool {
    fs::read(preferences::path(AUTO))
        .map_or_else(|e| e.kind() == std::io::ErrorKind::NotFound, |b| b == b"1")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Group {
    Kernel,
    Driver,
    Firmware,
    Other,
}

impl Group {
    fn for_package(name: &str, kernels: &BTreeSet<String>) -> Self {
        let n = name.strip_prefix("lib32-").unwrap_or(name);
        let base = n.strip_suffix("-headers").unwrap_or(n);
        if kernels.contains(base)
            || matches!(
                base,
                "linux"
                    | "linux-lts"
                    | "linux-zen"
                    | "linux-hardened"
                    | "linux-rt"
                    | "linux-rt-lts"
                    | "linux-aarch64"
            )
        {
            Self::Kernel
        } else if n.starts_with("linux-firmware")
            || matches!(
                n,
                "intel-ucode" | "amd-ucode" | "sof-firmware" | "alsa-firmware" | "wireless-regdb"
            )
        {
            Self::Firmware
        } else if matches!(
            n,
            "mesa"
                | "mesa-utils"
                | "libdrm"
                | "libva"
                | "dkms"
                | "intel-media-driver"
                | "intel-compute-runtime"
                | "libva-intel-driver"
                | "broadcom-wl"
                | "r8168"
                | "ati-dri"
                | "opencl-mesa"
                | "opencl-nvidia"
        ) || [
            "nvidia",
            "vulkan-",
            "xf86-video-",
            "mesa-",
            "libva-",
            "amdvlk",
        ]
        .iter()
        .any(|p| n.starts_with(p))
            || n.ends_with("-dkms")
        {
            Self::Driver
        } else {
            Self::Other
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Update {
    pub name: String,
    pub old: String,
    pub new: String,
    pub group: Group,
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Snapshot {
    pub checked: u64,
    pub rows: Vec<Update>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn age(snapshot: &Snapshot) -> u64 {
    now().checked_sub(snapshot.checked).unwrap_or(u64::MAX)
}
fn directory() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".cache"))
        })
        .map(|p| p.join("vetrune/updates"))
}
pub fn cache_path() -> Option<PathBuf> {
    Some(directory()?.join("arch.json"))
}
pub fn cached() -> Option<Snapshot> {
    let path = cache_path()?;
    if fs::metadata(&path).ok()?.len() > super::MAX_OUTPUT_BYTES as u64 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn kernel_packages() -> BTreeSet<String> {
    fs::read_dir("/usr/lib/modules")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| fs::read_to_string(d.path().join("pkgbase")).ok())
        .map(|s| s.trim().to_owned())
        .filter(|name| super::valid_package_name(name))
        .collect()
}

pub fn hardware() -> (String, String, bool) {
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut drivers = BTreeSet::new();
    for entry in fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_prefix("card")) else {
            continue;
        };
        if id.parse::<u32>().is_err() {
            continue;
        }
        if let Ok(path) = fs::read_link(entry.path().join("device/driver"))
            && let Some(name) = path.file_name()
        {
            drivers.insert(name.to_string_lossy().into_owned());
        }
    }
    let modules = Path::new("/usr/lib/modules");
    let missing = !kernel.is_empty()
        && modules.is_dir()
        && matches!(modules.join(&kernel).try_exists(), Ok(false));
    (
        kernel,
        drivers.into_iter().collect::<Vec<_>>().join(", "),
        missing,
    )
}

fn parse(bytes: &[u8]) -> Result<Vec<Update>, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| ERROR)?;
    let kernels = kernel_packages();
    let mut rows = vec![];
    for line in text.lines().filter(|s| !s.trim().is_empty()) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let [name, old, "->", new, tail @ ..] = fields.as_slice() else {
            return Err(ERROR);
        };
        if !tail.is_empty() {
            if tail.starts_with(&["[ignored]"]) {
                continue;
            }
            return Err(ERROR);
        }
        if !super::valid_package_name(name) || old.len() > 256 || new.len() > 256 {
            return Err(ERROR);
        }
        rows.push(Update {
            name: name.to_string(),
            old: old.to_string(),
            new: new.to_string(),
            group: Group::for_package(name, &kernels),
        });
    }
    rows.sort_by(|a, b| (a.group, &a.name).cmp(&(b.group, &b.name)));
    Ok(rows)
}

// The foreground store and the background checker share a private sync DB.
// The lock is released automatically even on an unexpected session exit.
pub fn check() -> Result<Snapshot, &'static str> {
    if !available() {
        return Err(ERROR);
    }
    if !["/usr/bin/checkupdates", "/usr/bin/fakeroot"]
        .iter()
        .all(|p| Path::new(p).is_file())
    {
        return Err("updates.missing");
    }
    if busy() {
        return Err("updates.busy");
    }
    let dir = directory().ok_or(ERROR)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|_| ERROR)?;
    let lock = fs::File::create(dir.join("check.lock")).map_err(|_| ERROR)?;
    lock.try_lock().map_err(|_| "updates.busy")?;
    let mut child = Command::new("/usr/bin/checkupdates")
        .arg("--nocolor")
        .env("LC_ALL", "C")
        .env("CHECKUPDATES_DB", dir.join("db"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| ERROR)?;
    let stdout = child.stdout.take().ok_or(ERROR)?;
    let reader = thread::spawn(move || super::read_limited(stdout));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < Duration::from_secs(180) => {
                thread::sleep(Duration::from_millis(150))
            }
            _ => {
                // Kill only our own read-only command group. No upgrade is run here.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.wait();
                return Err(ERROR);
            }
        }
    };
    let bytes = reader.join().map_err(|_| ERROR)?.map_err(|_| ERROR)?;
    let rows = match status.code() {
        Some(0) => parse(&bytes)?,
        Some(2) if bytes.is_empty() => vec![],
        _ => return Err(ERROR),
    };
    let snapshot = Snapshot {
        checked: now(),
        rows,
    };
    let bytes = serde_json::to_vec(&snapshot).map_err(|_| ERROR)?;
    preferences::replace_file(&dir.join("arch.json"), &bytes).map_err(|_| ERROR)?;
    Ok(snapshot)
}

pub fn busy() -> bool {
    Path::new("/var/lib/pacman/db.lck").exists()
}

// Wake at the next deadline or when the Store changes a setting / publishes
// a fresh result. The ordinary shell render loop never runs pacman itself.
pub struct Monitor {
    watch: crate::watch::Watch,
    paths: [PathBuf; 2],
    next: Option<Instant>,
    pending: Option<std::sync::mpsc::Receiver<bool>>,
}

impl Monitor {
    pub fn new() -> Option<Self> {
        if !available() {
            return None;
        }
        Some(Self {
            watch: Default::default(),
            paths: [preferences::path(AUTO), cache_path()?],
            next: None,
            pending: None,
        })
    }
    pub fn poll(&mut self, ctx: &eframe::egui::Context) -> Option<(String, String)> {
        let changed = self.watch.update(ctx, &self.paths);
        let finished = self
            .pending
            .as_ref()
            .is_some_and(|rx| !matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        let mut alert = None;
        if changed || finished {
            if finished {
                self.pending = None;
            }
            if !enabled() {
                self.next = None;
                return None;
            }
            let snapshot = cached().filter(|s| age(s) < INTERVAL);
            let delay = if let Some(s) = snapshot {
                alert = notice(&s);
                INTERVAL.saturating_sub(age(&s))
            } else if finished {
                1800
            } else {
                45
            };
            self.next = Some(Instant::now() + Duration::from_secs(delay));
        }
        if let Some(next) = self.next
            && self.pending.is_none()
        {
            if Instant::now() >= next {
                self.next = None;
                if enabled() {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.pending = Some(rx);
                    let ctx = ctx.clone();
                    thread::spawn(move || {
                        let _ = tx.send(check().is_ok());
                        ctx.request_repaint();
                    });
                }
            } else {
                ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
            }
        }
        alert
    }
}

fn notice(snapshot: &Snapshot) -> Option<(String, String)> {
    use crate::i18n::tr;
    let before = fs::read_to_string(preferences::path(SEEN)).unwrap_or_default();
    let known = before.lines().collect::<BTreeSet<_>>();
    let mut current = String::new();
    let mut fresh = vec![];
    for row in snapshot.rows.iter().filter(|r| r.group != Group::Other) {
        let key = format!("{} {}", row.name, row.new);
        if !known.contains(key.as_str()) {
            fresh.push(row);
        }
        current.push_str(&key);
        current.push('\n');
    }
    if current != before {
        let _ = preferences::write(SEEN, current.as_bytes());
    }
    let first = fresh.first()?;
    let title = tr(match first.group {
        Group::Kernel => "updates.alert.kernel",
        Group::Driver => "updates.alert.driver",
        _ => "updates.alert.firmware",
    });
    let mut detail = format!("{} → {}", first.name, first.new);
    if fresh.len() > 1 {
        detail.push_str(&format!("  +{}", fresh.len() - 1));
    }
    Some((title.into(), detail))
}
