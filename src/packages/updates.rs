//! Read-only checks. Never refresh the system sync database outside a full upgrade.
use crate::{i18n::tr, installer, preferences};
mod system;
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
pub use system::{Backend, backend, firmware_available};

pub const AUTO: &str = "arch-update-notifications";
pub const INTERVAL: u64 = 6 * 3600;
const SEEN: &str = "arch-update-notified";
const SECURITY_SEEN: &str = "arch-security-notified";
const ERROR: &str = "updates.failed";
const EVENT_DIR: &str = "/run/vetrune";
const DESKTOP_EVENT: &str = "arch-pacman-desktop";
const PACKAGES_EVENT: &str = "arch-pacman-packages";
const MAX_EVENT_BYTES: u64 = 1024;

pub fn available() -> bool {
    cfg!(target_os = "linux")
        && backend().is_some()
        && std::env::var_os("VETRUNE_LIVE_STARTED").is_none()
        && !Path::new("/run/archiso").exists()
        && (!installer::demo() || Path::new("/etc/vetrune-arch-updates").is_file())
}

/// The pacman hooks write these small, root-owned markers after a successful
/// transaction.  Keeping one marker per hook avoids losing a relogin event
/// when the same transaction also invalidates the package store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Desktop,
    Packages,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacmanEvent {
    pub kind: EventKind,
    pub token: String,
}

fn event_path(kind: EventKind) -> PathBuf {
    Path::new(EVENT_DIR).join(match kind {
        EventKind::Desktop => DESKTOP_EVENT,
        EventKind::Packages => PACKAGES_EVENT,
    })
}

fn event(kind: EventKind) -> Option<PacmanEvent> {
    let path = event_path(kind);
    if fs::metadata(&path).ok()?.len() > MAX_EVENT_BYTES {
        return None;
    }
    let token = fs::read_to_string(path).ok()?.trim().to_owned();
    if token.is_empty() || token.chars().any(char::is_control) {
        return None;
    }
    Some(PacmanEvent { kind, token })
}

pub fn desktop_event() -> Option<PacmanEvent> {
    event(EventKind::Desktop)
}

pub fn packages_event_path() -> PathBuf {
    event_path(EventKind::Packages)
}

pub fn packages_event() -> Option<PacmanEvent> {
    event(EventKind::Packages)
}

// A pacman transaction can finish with the shell closed. Compare mtimes
// instead of deleting a snapshot another process may already have refreshed.
fn read_snapshot<T: serde::de::DeserializeOwned>(path: PathBuf) -> Option<T> {
    let meta = fs::metadata(&path).ok()?;
    if meta.len() > super::MAX_OUTPUT_BYTES as u64 {
        return None;
    }
    let written = meta.modified().ok()?;
    if fs::metadata(packages_event_path())
        .and_then(|m| m.modified())
        .is_ok_and(|t| t >= written)
    {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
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
    #[serde(default)]
    pub summary: String,
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Snapshot {
    pub checked: u64,
    pub rows: Vec<Update>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Advisory {
    pub package: String,
    pub detail: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SecuritySnapshot {
    pub checked: u64,
    pub advisories: Vec<Advisory>,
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
    Some(directory()?.join(backend()?.file()))
}
pub fn cached() -> Option<Snapshot> {
    read_snapshot(cache_path()?)
}

fn security_directory() -> Option<PathBuf> {
    directory()
}

pub fn security_cache_path() -> Option<PathBuf> {
    Some(security_directory()?.join("arch-audit.json"))
}

pub fn security_cached() -> Option<SecuritySnapshot> {
    read_snapshot(security_cache_path()?)
}

pub fn security_available() -> bool {
    backend() == Some(Backend::Pacman) && available() && Path::new("/usr/bin/arch-audit").is_file()
}

pub fn security_age(snapshot: &SecuritySnapshot) -> u64 {
    now().checked_sub(snapshot.checked).unwrap_or(u64::MAX)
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
            summary: String::new(),
        });
    }
    rows.sort_by(|a, b| (a.group, &a.name).cmp(&(b.group, &b.name)));
    Ok(rows)
}

// Resolve descriptions in a single read of checkupdates' private sync DB.
// Failure to read optional metadata must never hide a pending update.
fn add_descriptions(rows: &mut [Update], db: &Path) {
    if rows.is_empty() {
        return;
    }
    let Some(db) = db.to_str() else { return };
    let mut args = ["-Si", "--dbpath", db, "--"].map(String::from).to_vec();
    args.extend(rows.iter().map(|row| row.name.clone()));
    let Ok(output) = super::run_command("/usr/bin/pacman", &args, super::LOCAL_TIMEOUT) else {
        return;
    };
    let mut descriptions = std::collections::HashMap::new();
    for mut fields in super::pacman_stanzas(&output.stdout) {
        if let (Some(name), Some(summary)) = (fields.remove("Name"), fields.remove("Description")) {
            descriptions
                .entry(name)
                .or_insert_with(|| summary.chars().take(512).collect::<String>());
        }
    }
    for row in rows {
        row.summary = descriptions.remove(&row.name).unwrap_or_default();
    }
}

fn parse_security(bytes: &[u8]) -> Result<Vec<Advisory>, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "security.failed")?;
    let mut advisories = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.chars().any(char::is_control) || line.len() > 2048 {
            return Err("security.failed");
        }
        let (package, _) = line.split_once(':').ok_or("security.failed")?;
        if !super::valid_package_name(package) {
            return Err("security.failed");
        }
        advisories.push(Advisory {
            package: package.to_owned(),
            detail: line.to_owned(),
        });
    }
    advisories.sort_by(|a, b| a.detail.cmp(&b.detail));
    advisories.dedup_by(|a, b| a.detail == b.detail);
    advisories.truncate(256);
    Ok(advisories)
}

/// Run the optional arch-audit reader. The command is read-only; it refreshes
/// its own security tracker data and never changes pacman's local database.
pub fn security_check() -> Result<SecuritySnapshot, &'static str> {
    if !security_available() {
        return Err("security.missing");
    }
    let args = ["-C", "never", "--format", "%n: %s %c (%t)"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut errors = Vec::new();
    let Some(output) = super::command_text(
        "/usr/bin/arch-audit",
        &args,
        Duration::from_secs(90),
        &mut errors,
        "security.missing",
        "security.timeout",
    ) else {
        return Err("security.failed");
    };
    let status_ok = output
        .status
        .and_then(|status| status.code())
        .is_some_and(|code| code == 0);
    if !status_ok {
        return Err("security.failed");
    }
    let snapshot = SecuritySnapshot {
        checked: now(),
        advisories: parse_security(&output.stdout)?,
    };
    let dir = security_directory().ok_or("security.failed")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|_| "security.failed")?;
    let bytes = serde_json::to_vec(&snapshot).map_err(|_| "security.failed")?;
    preferences::replace_file(&security_cache_path().ok_or("security.failed")?, &bytes)
        .map_err(|_| "security.failed")?;
    Ok(snapshot)
}

pub fn paccache_available() -> bool {
    backend() == Some(Backend::Pacman)
        && available()
        && Path::new("/usr/bin/paccache").is_file()
        && installer::pkexec_available(super::Distro::Arch)
}

/// Remove only superseded cache entries while explicitly retaining three
/// versions. pkexec supplies the system authorization dialog.
pub fn paccache() -> Result<String, &'static str> {
    if !paccache_available() {
        return Err("updates.paccache_missing");
    }
    let args = [
        "--disable-internal-agent",
        "/usr/bin/paccache",
        "--remove",
        "--keep",
        "3",
        "--nocolor",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    let mut errors = Vec::new();
    let Some(output) = super::command_text(
        "/usr/bin/pkexec",
        &args,
        Duration::from_secs(120),
        &mut errors,
        "updates.paccache_missing",
        "updates.paccache_timeout",
    ) else {
        return Err("updates.paccache_failed");
    };
    if !output.status.is_some_and(|status| status.success()) {
        return Err("updates.paccache_failed");
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Rate mirrors without modifying pacman's configuration. Reflector is optional.
pub fn mirror_speeds() -> Result<String, &'static str> {
    if !available() {
        return Err("updates.unavailable");
    }
    if Path::new("/usr/bin/reflector").is_file() {
        let args = ["--latest", "5", "--protocol", "https", "--sort", "rate"].map(String::from);
        if let Ok(output) =
            super::run_command("/usr/bin/reflector", &args, Duration::from_secs(120))
            && output.status.is_some_and(|s| s.success())
        {
            let list = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.strip_prefix("Server = https://"))
                .filter_map(|url| url.split('/').next())
                .filter(|host| !host.is_empty() && !host.contains('@'))
                .take(5)
                .collect::<Vec<_>>()
                .join("\n");
            if !list.is_empty() {
                return Ok(format!("{}\n{list}", tr("updates.mirrors_ranked")));
            }
        }
    }
    configured_mirrors()
}

// pacman-conf expands Include, $repo and $arch. Sample a small database
// sequentially so concurrent downloads do not skew the measurements.
fn configured_mirrors() -> Result<String, &'static str> {
    let args = ["--repo", "core", "Server"].map(String::from);
    let output = super::run_command("/usr/bin/pacman-conf", &args, super::LOCAL_TIMEOUT)
        .map_err(|_| "updates.reflector_failed")?;
    if !output.status.is_some_and(|s| s.success()) {
        return Err("updates.reflector_failed");
    }
    let servers = String::from_utf8_lossy(&output.stdout);
    let mut seen = BTreeSet::new();
    let mut rates = Vec::new();
    for server in servers.lines().map(|s| s.trim().trim_end_matches('/')) {
        let Some((host, _)) = server
            .strip_prefix("https://")
            .and_then(|s| s.split_once('/'))
        else {
            continue;
        };
        if host.is_empty()
            || host.contains('@')
            || server.contains(['?', '#'])
            || !seen.insert(server)
        {
            continue;
        }
        let url = format!("{server}/core.db");
        let args = [
            "--disable",
            "--silent",
            "--fail",
            "--globoff",
            "--location",
            "--proto",
            "=https",
            "--max-redirs",
            "3",
            "--max-time",
            "8",
            "--max-filesize",
            "4194304",
            "--output",
            "/dev/null",
            "--write-out",
            "%{response_code} %{speed_download}",
            "--",
            &url,
        ]
        .map(String::from);
        if let Ok(probe) = super::run_command("/usr/bin/curl", &args, Duration::from_secs(10))
            && probe.status.is_some_and(|s| s.success())
            && let Some(rate) = std::str::from_utf8(&probe.stdout)
                .ok()
                .and_then(|s| s.trim().strip_prefix("200 "))
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&n| n > 0)
        {
            rates.push((rate, host));
        }
        if seen.len() == 5 {
            break;
        }
    }
    if rates.is_empty() {
        return Err("updates.reflector_failed");
    }
    rates.sort_unstable_by_key(|&(rate, _)| std::cmp::Reverse(rate));
    let mut result = tr("updates.mirrors_configured").to_owned();
    for (rate, host) in rates {
        result.push_str(&format!("\n{host}  {:.1} KiB/s", rate as f64 / 1024.));
    }
    Ok(result)
}

// The foreground store and the background checker share a private sync DB.
// The lock is released automatically even on an unexpected session exit.
pub fn check() -> Result<Snapshot, &'static str> {
    if !available() {
        return Err("updates.unavailable");
    }
    let platform = backend().ok_or("updates.unavailable")?;
    if platform == Backend::Pacman
        && !["/usr/bin/checkupdates", "/usr/bin/fakeroot"]
            .iter()
            .all(|p| Path::new(p).is_file())
    {
        return Err("updates.missing");
    }
    if busy() {
        return Err("updates.busy");
    }
    let dir = directory().ok_or("updates.cache_error")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|_| "updates.cache_error")?;
    let lock = fs::File::create(dir.join("check.lock")).map_err(|_| "updates.cache_error")?;
    lock.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => "updates.busy",
        std::fs::TryLockError::Error(_) => "updates.cache_error",
    })?;
    let rows = if platform == Backend::Pacman {
        arch_plan(&dir)?
    } else {
        system::plan(platform)?
    };
    let snapshot = Snapshot {
        checked: now(),
        rows,
    };
    let bytes = serde_json::to_vec(&snapshot).map_err(|_| ERROR)?;
    preferences::replace_file(&dir.join(platform.file()), &bytes)
        .map_err(|_| "updates.cache_error")?;
    Ok(snapshot)
}

fn arch_plan(dir: &Path) -> Result<Vec<Update>, &'static str> {
    let mut child = Command::new("/usr/bin/checkupdates")
        .arg("--nocolor")
        .env("LC_ALL", "C")
        .env("CHECKUPDATES_DB", dir.join("db"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| "updates.missing")?;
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
                return Err(if started.elapsed() >= Duration::from_secs(180) {
                    "updates.timeout"
                } else {
                    ERROR
                });
            }
        }
    };
    let bytes = reader.join().map_err(|_| ERROR)?.map_err(|_| ERROR)?;
    let mut rows = match status.code() {
        Some(0) => parse(&bytes).map_err(|_| "updates.invalid_response")?,
        Some(2) if bytes.iter().all(u8::is_ascii_whitespace) => vec![],
        _ => return Err(ERROR),
    };
    add_descriptions(&mut rows, &dir.join("db"));
    Ok(rows)
}

pub fn busy() -> bool {
    backend() == Some(Backend::Pacman) && Path::new("/var/lib/pacman/db.lck").exists()
}

// Wake at the next deadline or when the Store changes a setting / publishes
// a fresh result. The ordinary shell render loop never runs pacman itself.
struct BackgroundResult {
    security_attempted: bool,
    security_ok: bool,
}

pub struct Monitor {
    watch: crate::watch::Watch,
    paths: Vec<PathBuf>,
    next: Option<Instant>,
    pending: Option<std::sync::mpsc::Receiver<BackgroundResult>>,
    seen_desktop_event: Option<String>,
    seen_packages_event: Option<String>,
    security_supported: bool,
    security_failed: bool,
}

impl Monitor {
    pub fn new() -> Option<Self> {
        if !available() {
            return None;
        }
        let mut paths = vec![
            preferences::path(AUTO),
            cache_path()?,
            event_path(EventKind::Desktop),
            event_path(EventKind::Packages),
        ];
        if let Some(path) = security_cache_path() {
            paths.push(path);
        }
        let security_supported = security_available();
        Some(Self {
            watch: Default::default(),
            paths,
            next: None,
            pending: None,
            seen_desktop_event: desktop_event().map(|event| event.token),
            seen_packages_event: packages_event().map(|event| event.token),
            security_supported,
            security_failed: false,
        })
    }
    pub fn poll(&mut self, ctx: &eframe::egui::Context) -> Option<(String, String)> {
        let changed = self.watch.update(ctx, &self.paths);
        let mut finished = false;
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    finished = true;
                    self.pending = None;
                    if result.security_attempted {
                        self.security_failed = !result.security_ok;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    finished = true;
                    self.pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut alert = None;
        if changed || finished {
            let notifications_enabled = enabled();
            let desktop_event = desktop_event();
            let packages_event = packages_event();
            let desktop_changed = desktop_event
                .as_ref()
                .is_some_and(|event| self.seen_desktop_event.as_ref() != Some(&event.token));
            let packages_changed = packages_event
                .as_ref()
                .is_some_and(|event| self.seen_packages_event.as_ref() != Some(&event.token));
            if desktop_changed {
                self.seen_desktop_event = desktop_event.as_ref().map(|event| event.token.clone());
                if notifications_enabled {
                    alert = Some((
                        tr("updates.alert.relogin").into(),
                        tr("updates.alert.relogin.detail").into(),
                    ));
                }
            }
            if packages_changed {
                self.seen_packages_event = packages_event.as_ref().map(|event| event.token.clone());
                self.security_supported = security_available();
                self.security_failed = false;
            }
            if !notifications_enabled {
                self.next = None;
                return None;
            }
            let snapshot = cached().filter(|s| age(s) < INTERVAL);
            let security = self
                .security_supported
                .then(security_cached)
                .flatten()
                .filter(|s| security_age(s) < INTERVAL);
            let delay = if let Some(s) = snapshot {
                if alert.is_none() {
                    alert = notice(&s);
                }
                INTERVAL.saturating_sub(age(&s))
            } else if finished {
                1800
            } else {
                45
            };
            let security_delay = if self.security_supported && !self.security_failed {
                security
                    .map(|s| INTERVAL.saturating_sub(security_age(&s)))
                    .unwrap_or(if finished { 1800 } else { 45 })
            } else {
                INTERVAL
            };
            self.next = Some(Instant::now() + Duration::from_secs(delay.min(security_delay)));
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
                    let security_supported = self.security_supported;
                    thread::spawn(move || {
                        let _ = check();
                        let security_ok = !security_supported || security_check().is_ok();
                        let _ = tx.send(BackgroundResult {
                            security_attempted: security_supported,
                            security_ok,
                        });
                        ctx.request_repaint();
                    });
                }
            } else {
                ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
            }
        }
        if alert.is_none() && (changed || finished) && self.security_supported {
            if let Some(snapshot) = security_cached().filter(|s| security_age(s) < INTERVAL) {
                alert = security_notice(&snapshot);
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

fn security_notice(snapshot: &SecuritySnapshot) -> Option<(String, String)> {
    let before = fs::read_to_string(preferences::path(SECURITY_SEEN)).unwrap_or_default();
    let known = before.lines().collect::<BTreeSet<_>>();
    let mut current = String::new();
    let mut fresh = Vec::new();
    for advisory in &snapshot.advisories {
        if !known.contains(advisory.detail.as_str()) {
            fresh.push(advisory);
        }
        current.push_str(&advisory.detail);
        current.push('\n');
    }
    if current != before {
        let _ = preferences::write(SECURITY_SEEN, current.as_bytes());
    }
    let first = fresh.first()?;
    let mut detail = first.detail.clone();
    if fresh.len() > 1 {
        detail.push_str(&format!("  +{}", fresh.len() - 1));
    }
    Some((tr("updates.alert.security").into(), detail))
}
