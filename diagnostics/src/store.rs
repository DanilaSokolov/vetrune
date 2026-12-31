use super::{now, COMPONENTS, EVENTS};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
        net::UnixDatagram,
    },
    path::{Path, PathBuf},
};

const FILE_BYTES: u64 = 2 * 1024 * 1024;
const ARCHIVES: usize = 2;
const CRASH_COUNT: usize = 20;

pub fn state_dir() -> io::Result<PathBuf> {
    if unsafe { libc::getuid() != libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let absolute = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let root = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|h| h.join(".local/state")))
        .ok_or_else(|| io::Error::other("No private XDG state directory"))?;
    let app = root.join("vetrune");
    let dir = app.join("diagnostics");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    for path in [&app, &dir] {
        let m = fs::symlink_metadata(path)?;
        if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    if fs::metadata(&dir)?.mode() & 0o077 != 0 {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

fn open(path: &Path, write: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(!write)
        .append(write)
        .create(write)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.nlink() != 1
        || m.mode() & 0o077 != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

pub(crate) fn read_json(path: &Path) -> Option<Value> {
    let file = open(path, false).ok()?;
    if file.metadata().ok()?.len() > 128 * 1024 {
        return None;
    }
    serde_json::from_reader(BufReader::new(file.take(128 * 1024))).ok()
}

pub(crate) fn replace(dir: &Path, name: &str, value: &Value) -> io::Result<()> {
    let temp = dir.join(format!(".{name}.{}.{}", std::process::id(), now()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)?;
    let result = file
        .write_all(&serde_json::to_vec(value)?)
        .and_then(|_| fs::rename(&temp, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub fn debug_enabled() -> bool {
    state_dir()
        .ok()
        .is_some_and(|d| open(&d.join("debug"), false).is_ok())
}
pub fn set_debug(enabled: bool) -> io::Result<()> {
    let dir = state_dir()?;
    if enabled {
        replace(&dir, "debug", &Value::Bool(true))
    } else {
        match fs::remove_file(dir.join("debug")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

fn path(dir: &Path, n: usize) -> PathBuf {
    dir.join(if n == 0 {
        "events.jsonl".into()
    } else {
        format!("events.jsonl.{n}")
    })
}

fn lock(dir: &Path) -> io::Result<File> {
    let f = open(&dir.join("write.lock"), true)?;
    // The descriptor is private to this write and closes on every error.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(f)
}

pub(crate) fn append(dir: &Path, event: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(event)?;
    line.push(b'\n');
    let _lock = lock(dir)?;
    let mut file = open(&path(dir, 0), true)?;
    if file.metadata()?.len() + line.len() as u64 > FILE_BYTES {
        for n in (1..=ARCHIVES).rev() {
            if let Err(e) = fs::rename(path(dir, n - 1), path(dir, n)) {
                if e.kind() != io::ErrorKind::NotFound {
                    return Err(e);
                }
            }
        }
        file = open(&path(dir, 0), true)?;
    }
    file.write_all(&line)
}

// Use journald's native socket without spawning a logger process. The local
// bounded ring is also available in Docker, a rescue TTY and without D-Bus.
pub(crate) fn journal(level: &str, component: &str, event: &str) {
    let priority = match level {
        "ERROR" => 3,
        "WARN" => 4,
        "INFO" => 6,
        _ => 7,
    };
    if let Ok(socket) = UnixDatagram::unbound() {
        if socket.set_nonblocking(true).is_err() {
            return;
        }
        let record=format!("PRIORITY={priority}\nSYSLOG_IDENTIFIER=vetrune\nVETRUNE_COMPONENT={component}\nVETRUNE_EVENT={event}\nMESSAGE={component}: {event}\n");
        let _ = socket.send_to(record.as_bytes(), "/run/systemd/journal/socket");
    }
}

pub fn events(limit: usize, component: Option<&str>) -> Vec<Value> {
    let Ok(dir) = state_dir() else {
        return Vec::new();
    };
    let limit = limit.min(1000);
    if limit == 0 {
        return vec![];
    }
    let mut result = VecDeque::new();
    for n in 0..=ARCHIVES {
        let Ok(f) = open(&path(&dir, n), false) else {
            continue;
        };
        // Read at most one bounded file at a time and parse from the tail.
        let mut bytes = Vec::new();
        if f.take(FILE_BYTES).read_to_end(&mut bytes).is_err() {
            continue;
        }
        for raw in bytes.rsplit(|&b| b == b'\n') {
            if raw.is_empty() || raw.len() > 1024 {
                continue;
            }
            let Ok(v) = serde_json::from_slice::<Value>(raw) else {
                continue;
            };
            let (Some(ts), Some(c), Some(level), Some(event)) = (
                v["ts"].as_u64(),
                v["component"].as_str(),
                v["level"].as_str(),
                v["event"].as_str(),
            ) else {
                continue;
            };
            if component.is_some_and(|name| name != c)
                || !COMPONENTS.contains(&c)
                || !EVENTS.contains(&event)
                || !matches!(level, "ERROR" | "WARN" | "INFO" | "DEBUG" | "TRACE")
            {
                continue;
            }
            result.push_front(json!({"ts":ts,"level":level,"component":c,"event":event,"seq":v["seq"].as_u64(),"pid":v["pid"].as_u64()}));
            if result.len() == limit {
                return result.into();
            }
        }
    }
    result.into()
}

fn crash_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(list) = fs::read_dir(dir) {
        for item in list.flatten() {
            let name = item.file_name();
            let Some(n) = name.to_str() else { continue };
            if n.starts_with("crash-")
                && n.ends_with(".json")
                && n[6..n.len() - 5]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b == b'-')
            {
                files.push(item.path());
            }
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    files
}

pub(crate) fn save_crash(record: &Value) -> io::Result<()> {
    let dir = state_dir()?;
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    replace(
        &dir,
        &format!("crash-{id}-{}.json", std::process::id()),
        record,
    )?;
    for file in crash_files(&dir).into_iter().skip(CRASH_COUNT) {
        let _ = fs::remove_file(file);
    }
    Ok(())
}

pub fn crashes(limit: usize) -> Vec<Value> {
    let Ok(dir) = state_dir() else { return vec![] };
    crash_files(&dir)
        .into_iter()
        .take(limit.min(CRASH_COUNT))
        .filter_map(|path| read_json(&path))
        .collect()
}
