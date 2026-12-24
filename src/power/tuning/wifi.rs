//! Conservative Wi-Fi power-save controls.
//!
//! Wi-Fi policy is delegated to the iw utility. This module only exposes
//! physical interfaces for which the kernel reports a wireless device and
//! iw reports the managed station type. It never invokes a shell and does
//! not run iw while inspecting a synthetic sysfs tree.

use super::{Kind, Knob, read};
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const COMMAND_TIMEOUT: Duration = Duration::from_millis(750);
const IFACE_LIMIT: usize = 15;

fn valid_iface(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id.len() <= IFACE_LIMIT
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn iw_path() -> Option<&'static str> {
    ["/usr/bin/iw", "/usr/sbin/iw"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
}

fn identity(root: &Path, id: &str) -> Option<(String, String)> {
    let base = root.join("class/net").join(id);
    let ifindex = read(&base.join("ifindex"))?;
    if ifindex.parse::<u32>().ok().filter(|v| *v > 0).is_none() {
        return None;
    }
    let address = read(&base.join("address"))?.to_ascii_lowercase();
    if !valid_mac(&address) {
        return None;
    }
    Some((ifindex, address))
}

fn valid_mac(value: &str) -> bool {
    value.len() == 17
        && value.bytes().enumerate().all(|(index, byte)| {
            if index % 3 == 2 {
                byte == b':'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

pub(super) fn available() -> bool {
    iw_path().is_some()
}

fn run_iw(args: &[&str]) -> io::Result<Vec<u8>> {
    let path = iw_path().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "iw"))?;
    let mut child = Command::new(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear()
        .spawn()?;
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    loop {
        if child.try_wait()?.is_some() {
            let mut output = Vec::new();
            if let Some(mut stdout) = child.stdout.take() {
                use std::io::Read;
                stdout.read_to_end(&mut output)?;
            }
            return if child.wait()?.success() {
                Ok(output)
            } else {
                Err(io::Error::other("iw failed"))
            };
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "iw timed out"));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn parse_info(output: &[u8], id: &str, expected_ifindex: &str, expected_address: &str) -> bool {
    let text = String::from_utf8_lossy(output);
    let mut interface = false;
    let mut ifindex = None;
    let mut address = None;
    let mut managed = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("Interface ") {
            interface = name.trim() == id;
        } else if let Some(value) = line.strip_prefix("ifindex ") {
            ifindex = Some(value.trim());
        } else if let Some(value) = line.strip_prefix("addr ") {
            address = Some(value.trim().to_ascii_lowercase());
        } else if line.eq_ignore_ascii_case("type managed") {
            managed = true;
        }
    }
    interface
        && managed
        && ifindex == Some(expected_ifindex)
        && address.as_deref() == Some(expected_address)
}

fn power_state(output: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(output);
    text.lines().find_map(|line| {
        let value = line.trim().strip_prefix("Power save:")?.trim();
        match value.to_ascii_lowercase().as_str() {
            "on" => Some("on"),
            "off" => Some("off"),
            _ => None,
        }
    })
}

fn runtime_status(root: &Path, id: &str) -> Option<String> {
    read(&root.join("class/net").join(id).join("operstate"))
}

pub(super) fn scan(root: &Path, out: &mut Vec<Knob>) {
    // Running an external helper against a fixture would make diagnostics
    // depend on the host's wireless hardware. Fixtures are therefore read
    // only, while real discovery requires the canonical kernel sysfs tree.
    if root != Path::new("/sys") || iw_path().is_none() {
        return;
    }
    let base = root.join("class/net");
    let Ok(entries) = std::fs::read_dir(&base) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let path = base.join(&id);
        if !valid_iface(&id)
            || (!path.join("wireless").is_dir() && !path.join("phy80211").is_dir())
            || !path.join("type").is_file()
            || read(&path.join("type")).as_deref() != Some("1")
        {
            continue;
        }
        let Some((ifindex, address)) = identity(root, &id) else {
            continue;
        };
        let Ok(info) = run_iw(&["dev", &id, "info"]) else {
            continue;
        };
        if !parse_info(&info, &id, &ifindex, &address) {
            continue;
        }
        let Ok(state) = run_iw(&["dev", &id, "get", "power_save"]) else {
            continue;
        };
        let Some(current) = power_state(&state) else {
            continue;
        };
        out.push(Knob {
            kind: Kind::Wifi,
            id: id.clone(),
            path: PathBuf::from("/sys/class/net").join(&id),
            current: current.to_owned(),
            saving: "on".to_owned(),
            identity: format!("{ifindex}|{address}"),
            status: runtime_status(root, &id),
        });
    }
}

pub(super) fn set(knob: &Knob, value: &str) -> io::Result<()> {
    if knob.kind != Kind::Wifi
        || !valid_iface(&knob.id)
        || knob.path != Path::new("/sys/class/net").join(&knob.id)
        || !matches!(value, "on" | "off")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Wi-Fi control",
        ));
    }
    let (expected_ifindex, expected_address) = knob
        .identity
        .split_once('|')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid Wi-Fi identity"))?;
    let (ifindex, address) = identity(Path::new("/sys"), &knob.id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Wi-Fi interface"))?;
    if ifindex != expected_ifindex || address != expected_address {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Wi-Fi interface changed",
        ));
    }
    let info = run_iw(&["dev", &knob.id, "info"])?;
    if !parse_info(&info, &knob.id, &ifindex, &address) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "not a managed Wi-Fi interface",
        ));
    }
    let current = power_state(&run_iw(&["dev", &knob.id, "get", "power_save"])?)
        .ok_or_else(|| io::Error::other("Wi-Fi power-save state unavailable"))?;
    if current != knob.current {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Wi-Fi power-save state changed",
        ));
    }
    run_iw(&["dev", &knob.id, "set", "power_save", value])?;
    let state = run_iw(&["dev", &knob.id, "get", "power_save"])?;
    if power_state(&state) != Some(value) {
        return Err(io::Error::other("Wi-Fi power-save state was not confirmed"));
    }
    Ok(())
}
