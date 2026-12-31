//! Privacy-preserving report construction for `vetrune-diag`.
//!
//! The report format is deliberately made from an allowlist.  In particular,
//! diagnostic `detail` fields and arbitrary child-process output never leave
//! this module.  A report is useful for a bug without becoming a copy of the
//! user's shell history, paths, documents, or network configuration.

use serde_json::{json, Map, Value};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::FileTypeExt;

const MAX_EVENTS: usize = 200;
const MAX_CRASHES: usize = 32;
const MAX_COREDUMPS: usize = 16;

fn allowed(value: &Value, key: &str, values: &[&str]) -> Option<String> {
    let text = value.get(key).and_then(Value::as_str)?;
    values
        .iter()
        .any(|candidate| *candidate == text)
        .then(|| text.to_owned())
}

/// Keep only the fixed event schema.  `detail` is intentionally excluded.
pub fn safe_event(value: &Value) -> Value {
    let mut result = Map::new();
    if let Some(ts) = value.get("ts").and_then(Value::as_u64) {
        result.insert("ts".to_owned(), Value::from(ts));
    }
    if let Some(component) = allowed(value, "component", vetrune_log::COMPONENTS) {
        result.insert("component".to_owned(), Value::String(component));
    }
    if let Some(level) = allowed(value, "level", &["ERROR", "WARN", "INFO", "DEBUG", "TRACE"]) {
        result.insert("level".to_owned(), Value::String(level));
    }
    if let Some(event) = allowed(value, "event", vetrune_log::EVENTS) {
        result.insert("event".to_owned(), Value::String(event));
    }
    Value::Object(result)
}

/// Keep crash identity and timing, but omit paths, backtraces, process IDs,
/// raw messages and any arbitrary snapshot attached by a panic hook.
pub fn safe_crash(value: &Value) -> Value {
    let mut result = Map::new();
    if let Some(ts) = value.get("ts").and_then(Value::as_u64) {
        result.insert("ts".to_owned(), Value::from(ts));
    }
    if let Some(component) = allowed(value, "component", vetrune_log::COMPONENTS) {
        result.insert("component".to_owned(), Value::String(component));
    }
    if let Some(line) = value.get("line").and_then(Value::as_u64) {
        result.insert("line".to_owned(), Value::from(line));
    }
    if let Some(signal) = value
        .get("signal")
        .and_then(Value::as_u64)
        .filter(|v| (1..=128).contains(v))
    {
        result.insert("signal".to_owned(), Value::from(signal));
    }
    Value::Object(result)
}

fn bounded_array<I>(items: I, limit: usize, f: impl Fn(&Value) -> Value) -> Value
where
    I: IntoIterator<Item = Value>,
{
    Value::Array(items.into_iter().take(limit).map(|item| f(&item)).collect())
}

fn runtime_facts(snapshot: &Value) -> Value {
    let direct = snapshot["session"] == "drm";
    let wayland =
        direct || snapshot["session"] == "nested" || std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let drm = std::path::Path::new("/dev/dri").is_dir();
    json!({
        "wayland_session": wayland,
        "x11_session": x11,
        "drm_nodes_available": drm,
        "hardware_mode": direct || std::env::var("VETRUNE_HARDWARE").ok().map(|v| v == "1").unwrap_or(false),
        "native_displays": direct || std::env::var("VETRUNE_NATIVE_DISPLAYS").ok().map(|v| v == "1").unwrap_or(false),
        "debug_logging": vetrune_log::debug_enabled(),
    })
}

// One pass, restricted to the process names needed for these indicators.
// A standalone Settings window is also named "desktop". Only a child of
// this user's compositor counts as a running shell.
#[derive(Default)]
struct Processes {
    desktop: bool,
    compositor: bool,
    pipewire: bool,
    network: bool,
    bluetooth: bool,
}

fn processes() -> Processes {
    use std::os::unix::fs::MetadataExt;
    let mut p = Processes::default();
    let mut compositors = Vec::new();
    let mut parents = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return p;
    };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((name, fields)) = stat
            .split_once('(')
            .and_then(|(_, rest)| rest.rsplit_once(") "))
        else {
            continue;
        };
        let mut fields = fields.split_whitespace();
        if matches!(fields.next(), None | Some("Z" | "X")) {
            continue;
        }
        let ours = || {
            entry
                .metadata()
                .is_ok_and(|m| m.uid() == unsafe { libc::geteuid() })
        };
        match name {
            "vetrune-composi" | "vetrune-compositor" if ours() => compositors.push(pid),
            "desktop" | "vetrune-desktop" if ours() => {
                parents.extend(fields.next().and_then(|s| s.parse::<u32>().ok()))
            }
            "pipewire" if ours() => p.pipewire = true,
            "NetworkManager" => p.network = true,
            "bluetoothd" => p.bluetooth = true,
            _ => {}
        }
    }
    p.compositor = !compositors.is_empty();
    p.desktop = parents.iter().any(|pid| compositors.contains(pid));
    p
}

fn socket_present(name: &str) -> bool {
    let exists = |path: std::path::PathBuf| {
        path.metadata()
            .map(|metadata| metadata.file_type().is_socket())
            .unwrap_or(false)
    };
    if let Some(path) = std::env::var_os(name) {
        return exists(std::path::PathBuf::from(path));
    }
    let file = if name == "VETRUNE_SOCKET" {
        "control"
    } else {
        "vetrune-layers"
    };
    std::env::var_os("VETRUNE_SESSION_DIR")
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
        .map(|dir| exists(std::path::Path::new(&dir).join(file)))
        .unwrap_or(false)
}

fn services(runtime: &Value) -> Value {
    let p = processes();
    json!({
        "desktop":{"running":p.desktop,"control_socket": socket_present("VETRUNE_SOCKET")},
        "compositor":{"running":p.compositor,"layer_socket":socket_present("VETRUNE_LAYERS_SOCKET")},
        "wayland":runtime["wayland_session"],
        "dbus":std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some(),
        "pipewire":p.pipewire,
        "network_manager":p.network,
        "bluetooth":p.bluetooth
    })
}

pub fn status() -> Value {
    let snapshot = vetrune_log::safe_snapshot(&vetrune_log::snapshot());
    let runtime = runtime_facts(&snapshot);
    json!({"build": vetrune_log::BUILD, "snapshot":snapshot,"services":services(&runtime), "runtime":runtime})
}

/// Build the complete local report using the safe portions of the logging
/// backend and a small fixed set of runtime health facts.
pub fn build_report() -> Value {
    let events = bounded_array(
        vetrune_log::events(MAX_EVENTS, None),
        MAX_EVENTS,
        safe_event,
    );
    let crashes = bounded_array(vetrune_log::crashes(MAX_CRASHES), MAX_CRASHES, safe_crash);
    let health = status();
    json!({
        "schema": 1,
        "product": "Vetrune",
        "build": vetrune_log::BUILD,
        "snapshot": health["snapshot"],
        "runtime": health["runtime"],
        "services": health["services"],
        "events": events,
        "crashes": crashes,
        "coredumps": coredump_metadata(),
        "privacy": {
            "raw_messages": false,
            "paths": false,
            "process_ids": false,
            "network_addresses": false,
            "document_contents": false,
            "automatic_upload": false,
        },
    })
}

/// Request metadata only. Never read COREDUMP, MESSAGE, command lines or environment.
pub fn coredump_metadata() -> Vec<Value> {
    let uid = unsafe { libc::geteuid() };
    let Ok(output) = std::process::Command::new("timeout")
        .args([
            "2s",
            "journalctl",
            "--quiet",
            "--no-pager",
            "--output=json",
            "--output-fields=COREDUMP_UID,COREDUMP_TIMESTAMP,COREDUMP_EXE,COREDUMP_SIGNAL",
            "-n",
            "64",
            "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1",
            &format!("COREDUMP_UID={uid}"),
        ])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .filter_map(|line| native_crash(line, uid))
        .take(MAX_COREDUMPS)
        .collect()
}

fn native_crash(line: &str, uid: u32) -> Option<Value> {
    let value: Value = serde_json::from_str(line).ok()?;
    let number = |field: &str| {
        value[field]
            .as_u64()
            .or_else(|| value[field].as_str()?.parse::<u64>().ok())
    };
    if number("COREDUMP_UID")? != u64::from(uid) {
        return None;
    }
    let exe = value["COREDUMP_EXE"].as_str()?;
    let name = std::path::Path::new(exe).file_name()?.to_str()?;
    let component = match name {
        "desktop" if exe.ends_with("/vetrune/bin/desktop") || exe == "/usr/local/bin/desktop" => {
            "desktop"
        }
        "vetrune-diag" => "diagnostics",
        _ => name.strip_prefix("vetrune-")?,
    };
    if !vetrune_log::COMPONENTS.contains(&component) {
        return None;
    }
    Some(safe_crash(&json!({
        "component":component,
        "ts":number("COREDUMP_TIMESTAMP")?/1000,
        "signal":number("COREDUMP_SIGNAL")?
    })))
}

pub fn report_dir() -> io::Result<std::path::PathBuf> {
    Ok(vetrune_log::state_dir()?.join("reports"))
}

#[cfg(unix)]
fn private_file(path: &std::path::Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn private_file(path: &std::path::Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
}

pub fn save_report(value: &Value, prefix: &str) -> io::Result<std::path::PathBuf> {
    let directory = report_dir()?;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        result => result?,
    }
    let meta = std::fs::symlink_metadata(&directory)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = directory.join(format!("{prefix}-{stamp}.json"));
    let mut file = private_file(&path)?;
    serde_json::to_writer_pretty(&mut file, value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    use std::io::Write;
    file.write_all(b"\n")?;
    Ok(path)
}

pub fn validate_preview(value: Value) -> io::Result<Value> {
    let object = value
        .as_object()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "report must be an object"))?;
    const TOP_LEVEL: &[&str] = &[
        "schema",
        "product",
        "build",
        "snapshot",
        "runtime",
        "services",
        "events",
        "crashes",
        "coredumps",
        "privacy",
    ];
    if object.keys().any(|key| !TOP_LEVEL.contains(&key.as_str())) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "report contains an unknown field",
        ));
    }
    if object.get("schema").and_then(Value::as_u64) != Some(1)
        || object.get("product").and_then(Value::as_str) != Some("Vetrune")
        || object.get("build").and_then(Value::as_str) != Some(vetrune_log::BUILD)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported report schema",
        ));
    }
    let snapshot = object
        .get("snapshot")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing snapshot"))?;
    if vetrune_log::safe_snapshot(snapshot) != *snapshot {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "snapshot contains unapproved fields",
        ));
    }
    for (key, limit, sanitizer) in [
        ("events", MAX_EVENTS, safe_event as fn(&Value) -> Value),
        ("crashes", MAX_CRASHES, safe_crash as fn(&Value) -> Value),
    ] {
        let Some(items) = object.get(key).and_then(Value::as_array) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("missing {key}"),
            ));
        };
        if items.len() > limit || items.iter().any(|item| sanitizer(item) != *item) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unsafe {key}"),
            ));
        }
    }
    let coredumps = object
        .get("coredumps")
        .and_then(Value::as_array)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing coredumps"))?;
    if coredumps.len() > MAX_COREDUMPS || coredumps.iter().any(|item| safe_crash(item) != *item) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe coredumps",
        ));
    }
    if !object.get("runtime").is_some_and(valid_runtime)
        || !object.get("services").is_some_and(valid_services)
        || !object.get("privacy").is_some_and(valid_privacy)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe report metadata",
        ));
    }
    Ok(value)
}

fn valid_runtime(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    const KEYS: &[&str] = &[
        "wayland_session",
        "x11_session",
        "drm_nodes_available",
        "hardware_mode",
        "native_displays",
        "debug_logging",
    ];
    object.len() == KEYS.len()
        && object.keys().all(|key| KEYS.contains(&key.as_str()))
        && object.values().all(Value::is_boolean)
}

fn valid_services(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    const KEYS: &[&str] = &[
        "desktop",
        "compositor",
        "wayland",
        "dbus",
        "pipewire",
        "network_manager",
        "bluetooth",
    ];
    if object.len() != KEYS.len() || !object.keys().all(|key| KEYS.contains(&key.as_str())) {
        return false;
    }
    [
        "wayland",
        "dbus",
        "pipewire",
        "network_manager",
        "bluetooth",
    ]
    .iter()
    .all(|key| object.get(*key).is_some_and(Value::is_boolean))
        && ["desktop", "compositor"].iter().all(|key| {
            object
                .get(*key)
                .and_then(Value::as_object)
                .is_some_and(|service| {
                    service.len() == 2
                        && service.get("running").is_some_and(Value::is_boolean)
                        && service
                            .get(if *key == "desktop" {
                                "control_socket"
                            } else {
                                "layer_socket"
                            })
                            .is_some_and(Value::is_boolean)
                })
        })
}

fn valid_privacy(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    const KEYS: &[&str] = &[
        "raw_messages",
        "paths",
        "process_ids",
        "network_addresses",
        "document_contents",
        "automatic_upload",
    ];
    object.len() == KEYS.len()
        && object.keys().all(|key| KEYS.contains(&key.as_str()))
        && object.values().all(Value::is_boolean)
        && object.values().all(|value| value == &Value::Bool(false))
}

pub fn issue_url(value: &Value) -> String {
    let summary = value
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("version"))
        .and_then(Value::as_str)
        .unwrap_or(vetrune_log::BUILD);
    let title = format!("Diagnostics report for Vetrune {summary}");
    let body = format!("Vetrune {summary} ({})\n\nVersion and system information are available in the local diagnostics report. I will paste only the reviewed fields after checking them.\n\nReproduction steps:\n1.\n2.\n3.\n\nExpected behavior:\n\nObserved behavior:", vetrune_log::BUILD);
    format!(
        "https://github.com/DanilaSokolov/vetrune/issues/new?title={}&body={}",
        encode(title.as_bytes()),
        encode(body.as_bytes())
    )
}

fn encode(bytes: &[u8]) -> String {
    let mut output = String::new();
    for byte in bytes {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                output.push(*byte as char)
            }
            byte => output.push_str(&format!("%{byte:02X}")),
        }
    }
    output
}
