//! A deliberately small, allow-listed snapshot of the host.
//!
//! This module never invokes a command and never exports a path, hostname,
//! user name, serial number, MAC address, process list, or arbitrary sysfs
//! contents.  It is used both by the local report and by the report preview.

use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

const SESSION_TYPES: &[&str] = &["drm", "wayland", "nested", "docker", "unknown"];
const OUTPUT_PATHS: &[&str] = &[
    "wsi", "worker", "kms", "prime", "scanout", "overlay", "mirror", "software", "unknown",
];
const SUPPLIES: &[&str] = &["battery", "ac", "unknown"];

fn token(value: &str, max: usize) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > max {
        return None;
    }
    value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"._+-: ".contains(&byte))
        .then(|| value.to_owned())
}

fn id(value: &str) -> Option<String> {
    let value = value.trim();
    (value.len() == 6
        && value.starts_with("0x")
        && value[2..].bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| value.to_ascii_lowercase())
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
}

fn number(path: impl AsRef<Path>) -> Option<u64> {
    read(path)?.parse().ok()
}

fn enum_value(value: Option<&Value>, allowed: &[&str], default: &str) -> String {
    value
        .and_then(Value::as_str)
        .filter(|value| allowed.contains(value))
        .unwrap_or(default)
        .to_owned()
}

fn integer(value: Option<&Value>, min: u64, max: u64, default: u64) -> u64 {
    value
        .and_then(Value::as_u64)
        .filter(|value| (*value >= min) && (*value <= max))
        .unwrap_or(default)
}

fn safe_connector(value: &str) -> Option<String> {
    if value == "nested" {
        return Some(value.to_owned());
    }
    let numeric = |s: &str| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit());
    let name = if let Some(card) = value.strip_prefix("card") {
        let (index, rest) = card.split_once('-')?;
        if !numeric(index) {
            return None;
        }
        rest
    } else {
        value
    };
    let ports = [
        "eDP",
        "DP",
        "HDMI-A",
        "HDMI-B",
        "DVI-D",
        "DVI-I",
        "DVI-A",
        "VGA",
        "LVDS",
        "DSI",
        "Virtual",
        "USB",
        "Writeback",
    ]
    .into_iter()
    .find_map(|p| name.strip_prefix(p)?.strip_prefix('-'))?;
    (value.len() <= 48 && ports.split('-').all(numeric)).then(|| value.to_owned())
}

fn safe_mode(value: &str) -> Option<String> {
    let value = value.trim();
    let mut parts = value.split('x');
    let width = parts.next()?.parse::<u32>().ok()?;
    let height = parts.next()?.parse::<u32>().ok()?;
    (parts.next().is_none() && (320..=16_384).contains(&width) && (200..=16_384).contains(&height))
        .then(|| format!("{width}x{height}"))
}

fn session_file() -> Option<Value> {
    let path = crate::state_dir().ok()?.join("session.json");
    let value = crate::store::read_json(&path)?;
    let pid = value.get("pid")?.as_u64()?;
    if pid == 0 || pid > u64::from(u32::MAX) {
        return None;
    }
    use std::os::unix::fs::MetadataExt;
    let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
    if fs::metadata(&proc).ok()?.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    let stat = read(proc.join("stat"))?;
    let (_, entry) = stat.split_once('(')?;
    let (name, fields) = entry.rsplit_once(") ")?;
    (matches!(name, "vetrune-composi" | "vetrune-compositor") && !fields.starts_with(['Z', 'X']))
        .then_some(value)
}

fn safe_output(value: &Value) -> Option<Value> {
    let connector = safe_connector(value.get("connector")?.as_str()?)?;
    Some(json!({
        "connector":connector,
        "mode":value["mode"].as_str().and_then(safe_mode).unwrap_or_else(||"unknown".to_owned()),
        "refresh_mhz":integer(value.get("refresh_mhz"),0,1_000_000,0),
        "scale_milli":integer(value.get("scale_milli"),50,5000,0),
        "vrr":value["vrr"].as_bool().unwrap_or(false),
        "path":enum_value(value.get("path"),OUTPUT_PATHS,"unknown")
    }))
}

fn session_snapshot(session: Option<&Value>) -> (&str, u64, Vec<Value>) {
    let session_type = session
        .and_then(|value| value.get("session"))
        .and_then(Value::as_str)
        .filter(|value| SESSION_TYPES.contains(value))
        .unwrap_or_else(|| {
            if std::env::var_os("VETRUNE_DOCKER").is_some() {
                "docker"
            } else if std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland") {
                "wayland"
            } else {
                "unknown"
            }
        });
    let fps = integer(session.and_then(|value| value.get("fps_limit")), 1, 240, 0);
    let outputs = session
        .and_then(|value| value.get("outputs"))
        .and_then(Value::as_array)
        .map(|values| values.iter().take(64).filter_map(safe_output).collect())
        .unwrap_or_default();
    (session_type, fps, outputs)
}

fn gpu_snapshot() -> Vec<Value> {
    let mut cards = fs::read_dir("/sys/class/drm")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let number = name.strip_prefix("card")?.parse::<u32>().ok()?;
            (name == format!("card{number}")).then_some((number, entry.path()))
        })
        .collect::<Vec<_>>();
    cards.sort_by_key(|(number, _)| *number);
    cards
        .into_iter()
        .filter_map(|(_, card)| {
            let device = card.join("device");
            let driver = fs::read_link(device.join("driver"))
                .ok()
                .and_then(|path| path.file_name().and_then(|v| v.to_str()).and_then(|v| token(v, 32)))
                .unwrap_or_else(|| "unknown".to_owned());
            Some(json!({
                "card": card.file_name()?.to_str().and_then(|v| token(v, 16)).unwrap_or_else(|| "unknown".to_owned()),
                "driver": driver,
                "vendor": id(&read(device.join("vendor"))?),
                "device": id(&read(device.join("device"))?),
            }))
        })
        .collect()
}

fn outputs(configured: Vec<Value>) -> Vec<Value> {
    if !configured.is_empty() {
        return configured;
    }
    let mut result = Vec::new();
    let mut connectors = fs::read_dir("/sys/class/drm")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name.starts_with("card") && name.contains('-')).then_some((name, entry.path()))
        })
        .collect::<Vec<_>>();
    connectors.sort_by(|a, b| a.0.cmp(&b.0));
    for (connector, path) in connectors {
        let Some(connector) = safe_connector(&connector) else {
            continue;
        };
        if read(path.join("status")).as_deref() != Some("connected") {
            continue;
        }
        // The modes file lists capabilities, not necessarily the active mode.
        result.push(json!({"connector":connector,"mode":"unknown","refresh_mhz":0,"scale_milli":0,"vrr":false,"path":"unknown"}));
    }
    result
}

fn power() -> Value {
    let mut charging = false;
    let mut discharging = false;
    let mut full = false;
    let mut ac_online = false;
    let mut capacity = None;
    if let Ok(entries) = fs::read_dir("/sys/class/power_supply") {
        for entry in entries.flatten() {
            let path = entry.path();
            let kind = read(path.join("type")).unwrap_or_default();
            if matches!(kind.as_str(), "Mains" | "USB" | "USB_C") {
                ac_online |= number(path.join("online")).is_some_and(|online| online == 1);
            }
            if kind == "Battery" {
                capacity = capacity.or_else(|| number(path.join("capacity")).filter(|v| *v <= 100));
                match read(path.join("status")).as_deref() {
                    Some("Charging") => charging = true,
                    Some("Discharging") => discharging = true,
                    Some("Full") | Some("Not charging") => full = true,
                    _ => {}
                }
            }
        }
    }
    json!({
        "supply": if discharging {"battery"} else if ac_online || charging || full {"ac"} else {"unknown"},
        "battery_percent": capacity,
    })
}

fn memory() -> Value {
    let mut values = BTreeMap::new();
    if let Some(text) = read("/proc/meminfo") {
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let Some(name) = parts.next() else { continue };
            let Some(value) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
                continue;
            };
            if matches!(name, "MemTotal:" | "MemAvailable:") {
                values.insert(name.to_owned(), value);
            }
        }
    }
    json!({"total_kib": values.get("MemTotal:").copied().unwrap_or(0), "available_kib": values.get("MemAvailable:").copied().unwrap_or(0)})
}

/// Return the raw local snapshot.  `safe_snapshot` is applied by report code
/// before anything is shown or saved.
pub fn snapshot() -> Value {
    let session = session_file();
    let (session_type, fps_limit, configured) = session_snapshot(session.as_ref());
    let distro = read("/etc/os-release")
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("ID="))
                .map(|v| v.trim_matches('"').to_owned())
        })
        .and_then(|value| token(&value, 32))
        .unwrap_or_else(|| "unknown".to_owned());
    let supply = power();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "git": crate::BUILD,
        "kernel": token(&read("/proc/sys/kernel/osrelease").unwrap_or_default(), 64).unwrap_or_else(|| "unknown".into()),
        "distro": distro,
        "arch": std::env::consts::ARCH,
        "session": session_type,
        "gpu": gpu_snapshot(),
        "outputs": outputs(configured),
        "power": {"supply": supply["supply"].clone(), "battery_percent": supply["battery_percent"].clone(), "fps_limit": fps_limit},
        "memory": memory(),
    })
}

fn safe_text(value: Option<&Value>, max: usize, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .and_then(|v| token(v, max))
        .unwrap_or_else(|| fallback.to_owned())
}

/// Canonicalize a snapshot to the public schema and discard every unknown
/// field.  It is idempotent, so reports can validate a preview before saving.
pub fn safe_snapshot(input: &Value) -> Value {
    let gpu = input["gpu"]
        .as_array()
        .into_iter()
        .flatten()
        .take(64)
        .map(|v| {
            let card = v["card"]
                .as_str()
                .and_then(|s| s.strip_prefix("card"))
                .and_then(|digits| digits.parse::<u32>().ok())
                .map(|n| format!("card{n}"))
                .unwrap_or_else(|| "unknown".into());
            json!({
                "card":card,
                "driver":safe_text(v.get("driver"),32,"unknown"),
                "vendor":v["vendor"].as_str().and_then(id),
                "device":v["device"].as_str().and_then(id)
            })
        })
        .collect::<Vec<_>>();
    let outputs = input["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .take(64)
        .filter_map(safe_output)
        .collect::<Vec<_>>();
    json!({
        "version":env!("CARGO_PKG_VERSION"),
        "git":crate::BUILD,
        "kernel":safe_text(input.get("kernel"),64,"unknown"),
        "distro":safe_text(input.get("distro"),32,"unknown"),
        "arch":std::env::consts::ARCH,
        "session":enum_value(input.get("session"),SESSION_TYPES,"unknown"),
        "gpu":gpu,
        "outputs":outputs,
        "power":{"supply":enum_value(input.get("power").and_then(|v|v.get("supply")),SUPPLIES,"unknown"),"battery_percent":input["power"]["battery_percent"].as_u64().filter(|n|*n<=100),"fps_limit":integer(input.get("power").and_then(|v|v.get("fps_limit")),0,240,0)},
        "memory":{"total_kib":integer(input.get("memory").and_then(|v|v.get("total_kib")),0,u64::MAX,0),"available_kib":integer(input.get("memory").and_then(|v|v.get("available_kib")),0,u64::MAX,0)},
    })
}
