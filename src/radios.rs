//! Small, bounded Linux radio backend for the Settings UI.
//!
//! Every operation is an argv-based child process. No shell is involved and
//! user-controlled IDs are passed as one validated argument. The GUI can call
//! [`run`] from a worker thread; this module never performs work at import time.

use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
use zbus::{
    blocking::{Connection, Proxy, connection::Builder},
    zvariant::{OwnedObjectPath, OwnedValue},
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(8);
const SCAN_TIMEOUT: Duration = Duration::from_secs(3);
const ACTIVATION_WAIT: Duration = Duration::from_secs(3);
const MAX_OUTPUT_BYTES: usize = 512 * 1024;
const MAX_ENTRIES: usize = 128;
const MAX_ID_BYTES: usize = 512;

const WIFI_UNAVAILABLE: &str = "Wi-Fi service is unavailable.";
const BLUETOOTH_UNAVAILABLE: &str = "Bluetooth service is unavailable.";
const WIFI_TIMEOUT: &str = "Wi-Fi operation timed out.";
const BLUETOOTH_TIMEOUT: &str = "Bluetooth operation timed out.";
const WIFI_FAILED: &str = "Wi-Fi command failed.";
const BLUETOOTH_FAILED: &str = "Bluetooth command failed.";
const INVALID_TARGET: &str = "Invalid radio target.";
const NO_WIFI_DEVICE: &str = "No connected Wi-Fi device.";
const NO_BLUETOOTH_ADAPTER: &str = "No connected Bluetooth adapter.";
const BLUETOOTH_NOT_PAIRED: &str = "Bluetooth device is not paired.";
const CONTAINER_DISABLED: &str = "Radio operations are disabled in a container.";
const WIFI_PASSWORD_UNAVAILABLE: &str = "Wi-Fi password joining is unavailable.";

#[derive(Clone, Debug, Default)]
pub struct Radio {
    pub enabled: bool,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub trusted: bool,
    pub detail: String,
}

pub enum Action {
    Refresh,
    Power(bool),
    Connect(String),
    Disconnect(String),
    Scan,
    /// Optional password flow. The secret is written to nmcli's stdin and is
    /// never placed in argv, logs, or an error string.
    Join(String, Zeroizing<String>),
    JoinHidden(String, Zeroizing<String>),
}

/// Query or change one radio. Call this function from a worker thread because
/// every child process has a finite timeout but may still take several seconds.
pub fn run(bluetooth: bool, action: Action) -> Result<Radio, String> {
    if in_container() {
        return Err(CONTAINER_DISABLED.into());
    }
    if bluetooth {
        #[cfg(target_os = "linux")]
        if let Some(result) = run_bluetooth_dbus(&action) {
            return result;
        }
        run_bluetooth(action)
    } else {
        #[cfg(target_os = "linux")]
        if let Some(result) = run_wifi_dbus(&action) {
            return result;
        }
        #[cfg(target_os = "linux")]
        if dbus_only_action(&action) {
            return Err(WIFI_UNAVAILABLE.into());
        }
        run_wifi(action)
    }
}

#[derive(Debug, Clone, Copy)]
enum CommandError {
    Unavailable,
    Timeout,
    Failed,
    OutputTooLarge,
}

fn command_error(error: CommandError, bluetooth: bool) -> String {
    match error {
        CommandError::Unavailable => {
            if bluetooth {
                BLUETOOTH_UNAVAILABLE
            } else {
                WIFI_UNAVAILABLE
            }
        }
        CommandError::Timeout => {
            if bluetooth {
                BLUETOOTH_TIMEOUT
            } else {
                WIFI_TIMEOUT
            }
        }
        CommandError::Failed | CommandError::OutputTooLarge => {
            if bluetooth {
                BLUETOOTH_FAILED
            } else {
                WIFI_FAILED
            }
        }
    }
    .to_owned()
}

struct CommandOutput {
    stdout: Vec<u8>,
}

fn execute(
    program: &str,
    args: &[String],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<CommandOutput, CommandError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }

    let mut child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            CommandError::Unavailable
        } else {
            CommandError::Failed
        }
    })?;
    if let Some(input) = stdin {
        if let Some(mut pipe) = child.stdin.take() {
            if pipe.write_all(input).is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CommandError::Failed);
            }
        }
    }

    let stdout = child.stdout.take().ok_or(CommandError::Failed)?;
    let reader = thread::spawn(move || read_limited(stdout));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(CommandError::Timeout);
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(CommandError::Failed);
            }
        }
    };
    let stdout = reader
        .join()
        .map_err(|_| CommandError::Failed)?
        .map_err(|_| CommandError::OutputTooLarge)?;
    if !status.success() {
        return Err(CommandError::Failed);
    }
    Ok(CommandOutput { stdout })
}

fn read_limited(mut reader: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            return Ok(bytes);
        }
        if bytes.len().saturating_add(count) > MAX_OUTPUT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "output too large",
            ));
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}

fn output_text(output: CommandOutput) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn refresh_result(bluetooth: bool, result: Result<Radio, CommandError>) -> Result<Radio, String> {
    match result {
        Ok(radio) => Ok(radio),
        Err(CommandError::Unavailable | CommandError::Failed) => {
            Err(command_error(CommandError::Unavailable, bluetooth))
        }
        Err(error) => Err(command_error(error, bluetooth)),
    }
}

fn run_wifi(action: Action) -> Result<Radio, String> {
    match action {
        Action::Refresh => refresh_result(false, wifi_snapshot()),
        Action::Power(on) => {
            let mut command = args(&["radio", "wifi"]);
            command.push(if on { "on" } else { "off" }.to_owned());
            execute("nmcli", &command, None, COMMAND_TIMEOUT)
                .map_err(|error| command_error(error, false))?;
            wifi_snapshot().map_err(|error| command_error(error, false))
        }
        Action::Connect(id) => {
            let command = if let Some(uuid) = id.strip_prefix("profile:") {
                if uuid.len() != 36 || !uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
                    return Err(INVALID_TARGET.into());
                }
                args(&["connection", "up", "uuid", uuid])
            } else {
                args(&["device", "wifi", "connect", &target_from_id(&id)?])
            };
            execute("nmcli", &command, None, COMMAND_TIMEOUT)
                .map_err(|error| command_error(error, false))?;
            wifi_snapshot().map_err(|error| command_error(error, false))
        }
        Action::Disconnect(id) => {
            wifi_disconnect(&id)?;
            wifi_snapshot().map_err(|error| command_error(error, false))
        }
        Action::Scan => {
            execute(
                "nmcli",
                &args(&["device", "wifi", "rescan"]),
                None,
                COMMAND_TIMEOUT,
            )
            .map_err(|error| command_error(error, false))?;
            wifi_snapshot().map_err(|error| command_error(error, false))
        }
        Action::Join(id, password) => join_wifi(&target_from_id(&id)?, password, false),
        Action::JoinHidden(ssid, password) => join_wifi(&ssid, password, true),
    }
}

fn join_wifi(target: &str, mut password: Zeroizing<String>, hidden: bool) -> Result<Radio, String> {
    if hidden && (target.is_empty() || target.len() > 32 || target.chars().any(char::is_control)) {
        return Err(INVALID_TARGET.into());
    }
    if (!hidden && password.is_empty())
        || password.len() > 256
        || password.chars().any(char::is_control)
    {
        return Err(WIFI_PASSWORD_UNAVAILABLE.into());
    }
    let mut command = vec!["--wait", "32"];
    let input = if password.is_empty() {
        None
    } else {
        command.push("--ask");
        password.push('\n');
        Some(password.as_bytes())
    };
    command.extend(["device", "wifi", "connect", target]);
    if hidden {
        command.extend(["hidden", "yes"]);
    }
    execute("nmcli", &args(&command), input, Duration::from_secs(36))
        .map_err(|error| command_error(error, false))?;
    wifi_snapshot().map_err(|error| command_error(error, false))
}

fn wifi_snapshot() -> Result<Radio, CommandError> {
    let radio = output_text(execute(
        "nmcli",
        &args(&["-t", "--escape", "yes", "-f", "WIFI", "radio"]),
        None,
        COMMAND_TIMEOUT,
    )?);
    let enabled = radio
        .lines()
        .map(str::trim)
        .find_map(|line| match line {
            "enabled" => Some(true),
            "disabled" => Some(false),
            _ => None,
        })
        .ok_or(CommandError::Failed)?;
    if !enabled {
        return Ok(Radio {
            enabled: false,
            entries: saved_wifi_profiles().unwrap_or_default(),
        });
    }

    let mut entries = Vec::new();
    if let Ok(output) = execute(
        "nmcli",
        &args(&[
            "-t",
            "--escape",
            "yes",
            "-f",
            "IN-USE,SSID,SIGNAL,SECURITY,BSSID",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ]),
        None,
        COMMAND_TIMEOUT,
    ) {
        parse_wifi_networks(&output_text(output), &mut entries);
    }
    if let Ok(saved) = saved_wifi_profiles() {
        for entry in saved {
            if let Some(visible) = entries.iter_mut().find(|e| e.name == entry.name) {
                if !visible.connected {
                    visible.id = entry.id;
                    visible.detail = "Saved network".into();
                }
            } else {
                merge_entry(&mut entries, entry);
            }
        }
    }
    entries.truncate(MAX_ENTRIES);
    Ok(Radio { enabled, entries })
}

fn saved_wifi_profiles() -> Result<Vec<Entry>, CommandError> {
    let output = output_text(execute(
        "nmcli",
        &args(&[
            "-t",
            "--escape",
            "yes",
            "-f",
            "NAME,TYPE,UUID",
            "connection",
            "show",
        ]),
        None,
        COMMAND_TIMEOUT,
    )?);
    let mut entries = Vec::new();
    for fields in output.lines().map(parse_nmcli_fields) {
        if fields.len() < 3
            || !matches!(fields[1].as_str(), "802-11-wireless" | "wifi")
            || fields[0].is_empty()
        {
            continue;
        }
        merge_entry(
            &mut entries,
            Entry {
                trusted: false,
                id: format!("profile:{}", fields[2]),
                name: fields[0].clone(),
                connected: false,
                detail: "Saved network".to_owned(),
            },
        );
    }
    Ok(entries)
}

fn parse_wifi_networks(text: &str, entries: &mut Vec<Entry>) {
    for fields in text.lines().map(parse_nmcli_fields) {
        if fields.len() < 5 {
            continue;
        }
        let in_use = fields[0].trim() == "*";
        let ssid = fields[1].trim();
        let bssid = fields[4].trim();
        if ssid.is_empty() && !is_mac(bssid) {
            continue;
        }
        let name = if ssid.is_empty() { bssid } else { ssid };
        let id = if is_mac(bssid) {
            bssid.to_owned()
        } else {
            encode_ssid(name)
        };
        let signal = fields[2].trim();
        let security = fields[3].trim();
        let detail = if security.is_empty() || security == "--" {
            format!("Signal {signal}% · Open network")
        } else {
            format!("Signal {signal}% · {security}")
        };
        merge_entry(
            entries,
            Entry {
                trusted: false,
                id,
                name: name.to_owned(),
                connected: in_use,
                detail,
            },
        );
    }
}

fn wifi_disconnect(id: &str) -> Result<(), String> {
    let target = target_from_id(id)?;
    let output = execute(
        "nmcli",
        &args(&[
            "-t",
            "--escape",
            "yes",
            "-f",
            "IN-USE,SSID,BSSID,DEVICE",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ]),
        None,
        COMMAND_TIMEOUT,
    )
    .map_err(|error| command_error(error, false))?;
    for fields in output_text(output).lines().map(parse_nmcli_fields) {
        if fields.len() < 4 || fields[0].trim() != "*" {
            continue;
        }
        let same =
            fields[2].trim() == target || fields[1].trim() == target || id == fields[2].trim();
        if !same {
            continue;
        }
        let device = fields[3].trim();
        if !device.is_empty() && device != "--" && !device.starts_with('-') {
            execute(
                "nmcli",
                &args(&["device", "disconnect", device]),
                None,
                COMMAND_TIMEOUT,
            )
            .map_err(|error| command_error(error, false))?;
            return Ok(());
        }
    }
    Err(NO_WIFI_DEVICE.to_owned())
}

fn run_bluetooth(action: Action) -> Result<Radio, String> {
    match action {
        Action::Refresh => refresh_result(true, bluetooth_snapshot()),
        Action::Power(on) => {
            execute(
                "bluetoothctl",
                &args(&["power", if on { "on" } else { "off" }]),
                None,
                COMMAND_TIMEOUT,
            )
            .map_err(|error| command_error(error, true))?;
            bluetooth_snapshot().map_err(|error| command_error(error, true))
        }
        Action::Connect(id) => {
            if !is_mac(&id) {
                return Err(INVALID_TARGET.to_owned());
            }
            if !bluetooth_is_paired(&id).map_err(|error| command_error(error, true))? {
                return Err(BLUETOOTH_NOT_PAIRED.to_owned());
            }
            execute(
                "bluetoothctl",
                &args(&["connect", &id]),
                None,
                COMMAND_TIMEOUT,
            )
            .map_err(|error| command_error(error, true))?;
            bluetooth_snapshot().map_err(|error| command_error(error, true))
        }
        Action::Disconnect(id) => {
            if !is_mac(&id) {
                return Err(INVALID_TARGET.to_owned());
            }
            execute(
                "bluetoothctl",
                &args(&["disconnect", &id]),
                None,
                COMMAND_TIMEOUT,
            )
            .map_err(|error| command_error(error, true))?;
            bluetooth_snapshot().map_err(|error| command_error(error, true))
        }
        Action::Scan => bluetooth_scan(),
        Action::Join(_, _) | Action::JoinHidden(_, _) => Err(INVALID_TARGET.to_owned()),
    }
}

fn bluetooth_snapshot() -> Result<Radio, CommandError> {
    let show = output_text(execute(
        "bluetoothctl",
        &args(&["show"]),
        None,
        COMMAND_TIMEOUT,
    )?);
    if !has_bluetooth_controller(&show) {
        return Err(CommandError::Unavailable);
    }
    let enabled = show.lines().any(|line| line.trim() == "Powered: yes");
    let mut entries = Vec::new();
    if let Ok(output) = execute(
        "bluetoothctl",
        &args(&["devices", "Paired"]),
        None,
        COMMAND_TIMEOUT,
    ) {
        parse_bluetooth_devices(&output_text(output), &mut entries, true);
    }
    if let Ok(output) = execute("bluetoothctl", &args(&["devices"]), None, COMMAND_TIMEOUT) {
        parse_bluetooth_devices(&output_text(output), &mut entries, false);
    }
    if let Ok(out) = execute(
        "bluetoothctl",
        &args(&["devices", "Connected"]),
        None,
        COMMAND_TIMEOUT,
    ) {
        let mut connected = Vec::new();
        parse_bluetooth_devices(&output_text(out), &mut connected, true);
        for mut device in connected {
            device.connected = true;
            device.detail = "Connected".into();
            merge_entry(&mut entries, device);
        }
    }
    entries.truncate(MAX_ENTRIES);
    Ok(Radio { enabled, entries })
}

fn bluetooth_is_paired(id: &str) -> Result<bool, CommandError> {
    let output = output_text(execute(
        "bluetoothctl",
        &args(&["devices", "Paired"]),
        None,
        COMMAND_TIMEOUT,
    )?);
    Ok(output.lines().any(|line| {
        let mut fields = line.trim().splitn(3, ' ');
        fields.next() == Some("Device") && fields.next() == Some(id)
    }))
}

fn bluetooth_scan() -> Result<Radio, String> {
    let show = execute("bluetoothctl", &args(&["show"]), None, COMMAND_TIMEOUT)
        .map_err(|error| command_error(error, true))?;
    if !has_bluetooth_controller(&output_text(show)) {
        return Err(NO_BLUETOOTH_ADAPTER.into());
    }
    let scan = execute("bluetoothctl", &args(&["scan", "on"]), None, SCAN_TIMEOUT);
    // bluetoothctl may keep the scan command open until it is interrupted;
    // stop it explicitly before querying the bounded device list.
    let _ = execute(
        "bluetoothctl",
        &args(&["scan", "off"]),
        None,
        COMMAND_TIMEOUT,
    );
    if let Err(error) = scan {
        if !matches!(error, CommandError::Timeout) {
            return Err(command_error(error, true));
        }
    }
    bluetooth_snapshot().map_err(|error| command_error(error, true))
}

fn parse_bluetooth_devices(text: &str, entries: &mut Vec<Entry>, paired: bool) {
    for line in text.lines() {
        let mut fields = line.trim().splitn(3, ' ');
        if fields.next() != Some("Device") {
            continue;
        }
        let Some(mac) = fields.next().filter(|value| is_mac(value)) else {
            continue;
        };
        let name = fields.next().unwrap_or(mac).trim();
        merge_entry(
            entries,
            Entry {
                trusted: false,
                id: mac.to_owned(),
                name: if name.is_empty() {
                    mac.to_owned()
                } else {
                    name.to_owned()
                },
                connected: false,
                detail: if paired { "Paired" } else { "Discovered" }.to_owned(),
            },
        );
    }
}

fn has_bluetooth_controller(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.starts_with("Controller ") && !line.contains("No default controller")
    })
}

fn merge_entry(entries: &mut Vec<Entry>, mut incoming: Entry) {
    if let Some(existing) = entries.iter_mut().find(|entry| entry.id == incoming.id) {
        existing.connected |= incoming.connected;
        if incoming.connected || existing.detail == "Discovered" {
            existing.detail = incoming.detail;
        }
        if existing.name.is_empty() {
            existing.name = incoming.name;
        }
        return;
    }
    if entries.len() < MAX_ENTRIES {
        incoming
            .name
            .truncate(incoming.name.floor_char_boundary(256));
        incoming
            .detail
            .truncate(incoming.detail.floor_char_boundary(256));
        entries.push(incoming);
    }
}

pub(crate) fn parse_nmcli_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == ':' {
            fields.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    fields.push(current);
    fields
}

fn target_from_id(id: &str) -> Result<String, String> {
    if id.len() > MAX_ID_BYTES
        || id.is_empty()
        || id.starts_with('-')
        || id.bytes().any(|b| b == 0 || b.is_ascii_control())
    {
        return Err(INVALID_TARGET.to_owned());
    }
    if let Some(encoded) = id.strip_prefix("ssid:") {
        return decode_ssid(encoded);
    }
    if is_mac(id) || id.chars().all(|ch| !ch.is_control()) {
        return Ok(id.to_owned());
    }
    Err(INVALID_TARGET.to_owned())
}

fn encode_ssid(value: &str) -> String {
    let mut result = String::from("ssid:");
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-') {
            result.push(*byte as char);
        } else {
            result.push('%');
            result.push(hex((*byte >> 4) & 0x0f));
            result.push(hex(*byte & 0x0f));
        }
    }
    result
}

fn decode_ssid(encoded: &str) -> Result<String, String> {
    let bytes = encoded.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(INVALID_TARGET.to_owned());
            }
            let hi = from_hex(bytes[index + 1]).ok_or_else(|| INVALID_TARGET.to_owned())?;
            let lo = from_hex(bytes[index + 2]).ok_or_else(|| INVALID_TARGET.to_owned())?;
            result.push((hi << 4) | lo);
            index += 3;
        } else {
            result.push(bytes[index]);
            index += 1;
        }
    }
    let value = String::from_utf8(result).map_err(|_| INVALID_TARGET.to_owned())?;
    if value.is_empty()
        || value.starts_with('-')
        || value.bytes().any(|b| b == 0 || b.is_ascii_control())
    {
        return Err(INVALID_TARGET.to_owned());
    }
    Ok(value)
}

fn hex(value: u8) -> char {
    b"0123456789ABCDEF"[value as usize] as char
}

fn from_hex(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn is_mac(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 17
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 2 | 5 | 8 | 11 | 14) {
                *byte == b':' || *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

// NetworkManager and BlueZ expose the same operations used by the controls on
// the system bus.  Keep the older command backend below as a compatibility
// path: minimal live images sometimes ship nmcli/bluetoothctl without a
// usable system bus, and those sessions should still retain the old controls.
// D-Bus is deliberately attempted first whenever the service is present.
#[cfg(target_os = "linux")]
const NM_SERVICE: &str = "org.freedesktop.NetworkManager";
#[cfg(target_os = "linux")]
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
#[cfg(target_os = "linux")]
const NM_INTERFACE: &str = "org.freedesktop.NetworkManager";
#[cfg(target_os = "linux")]
const NM_SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
#[cfg(target_os = "linux")]
const NM_SETTINGS_INTERFACE: &str = "org.freedesktop.NetworkManager.Settings";
#[cfg(target_os = "linux")]
const NM_CONNECTION_INTERFACE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
#[cfg(target_os = "linux")]
const NM_DEVICE_INTERFACE: &str = "org.freedesktop.NetworkManager.Device";
#[cfg(target_os = "linux")]
const NM_WIRELESS_INTERFACE: &str = "org.freedesktop.NetworkManager.Device.Wireless";
#[cfg(target_os = "linux")]
const NM_AP_INTERFACE: &str = "org.freedesktop.NetworkManager.AccessPoint";
#[cfg(target_os = "linux")]
const NM_ACTIVE_INTERFACE: &str = "org.freedesktop.NetworkManager.Connection.Active";
#[cfg(target_os = "linux")]
const BLUEZ_SERVICE: &str = "org.bluez";
#[cfg(target_os = "linux")]
const BLUEZ_OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
#[cfg(target_os = "linux")]
const BLUEZ_ADAPTER_INTERFACE: &str = "org.bluez.Adapter1";
#[cfg(target_os = "linux")]
const BLUEZ_DEVICE_INTERFACE: &str = "org.bluez.Device1";

#[cfg(target_os = "linux")]
type SettingsMap = HashMap<String, HashMap<String, OwnedValue>>;

#[cfg(target_os = "linux")]
fn system_bus() -> Result<Connection, zbus::Error> {
    Builder::system().and_then(|builder| builder.method_timeout(COMMAND_TIMEOUT).build())
}

#[cfg(target_os = "linux")]
fn dbus_service_missing(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::MethodError(name, _, _) => matches!(
            name.as_str().rsplit('.').next(),
            Some("ServiceUnknown" | "NameHasNoOwner" | "UnknownObject")
        ),
        // A bus connection that cannot be established is precisely the
        // situation in which the legacy executable backend is useful.
        _ => true,
    }
}

#[cfg(target_os = "linux")]
fn dbus_failed(bluetooth: bool) -> String {
    command_error(CommandError::Failed, bluetooth)
}

#[cfg(target_os = "linux")]
fn nm_manager<'a>(bus: &'a Connection) -> Result<Proxy<'a>, zbus::Error> {
    Proxy::new(bus, NM_SERVICE, NM_PATH, NM_INTERFACE)
}

#[cfg(target_os = "linux")]
fn nm_settings<'a>(bus: &'a Connection) -> Result<Proxy<'a>, zbus::Error> {
    Proxy::new(bus, NM_SERVICE, NM_SETTINGS_PATH, NM_SETTINGS_INTERFACE)
}

#[cfg(target_os = "linux")]
fn nm_connection<'a>(
    bus: &'a Connection,
    path: &'a OwnedObjectPath,
) -> Result<Proxy<'a>, zbus::Error> {
    Proxy::new(bus, NM_SERVICE, path, NM_CONNECTION_INTERFACE)
}

#[cfg(target_os = "linux")]
fn setting_string(settings: &SettingsMap, group: &str, key: &str) -> Option<String> {
    settings
        .get(group)
        .and_then(|group| group.get(key))
        .and_then(|value| <&str>::try_from(value).ok())
        .map(ToOwned::to_owned)
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum NetworkProfileKind {
    Wifi,
    WireGuard,
    OpenVpn,
}

#[cfg(target_os = "linux")]
struct NetworkProfile {
    path: OwnedObjectPath,
    uuid: String,
    name: String,
    kind: NetworkProfileKind,
}

#[cfg(target_os = "linux")]
fn nm_profiles(bus: &Connection) -> Result<Vec<NetworkProfile>, String> {
    let settings = nm_settings(bus).map_err(|_| dbus_failed(false))?;
    let paths: Vec<OwnedObjectPath> = settings
        .call("ListConnections", &())
        .map_err(|_| dbus_failed(false))?;
    let mut profiles = Vec::new();
    for path in paths {
        // GetSettings never includes secrets.  Never call GetSecrets here:
        // the panel only needs names, UUIDs and connection types.
        let values: SettingsMap = {
            let connection = nm_connection(bus, &path).map_err(|_| dbus_failed(false))?;
            connection
                .call("GetSettings", &())
                .map_err(|_| dbus_failed(false))?
        };
        let Some(uuid) = setting_string(&values, "connection", "uuid") else {
            continue;
        };
        let Some(name) = setting_string(&values, "connection", "id") else {
            continue;
        };
        let kind = match setting_string(&values, "connection", "type").as_deref() {
            Some("802-11-wireless") | Some("wifi") => Some(NetworkProfileKind::Wifi),
            Some("wireguard") => Some(NetworkProfileKind::WireGuard),
            Some("vpn")
                if setting_string(&values, "vpn", "service-type")
                    .is_some_and(|service| service.to_ascii_lowercase().contains("openvpn")) =>
            {
                Some(NetworkProfileKind::OpenVpn)
            }
            _ => None,
        };
        let Some(kind) = kind else { continue };
        profiles.push(NetworkProfile {
            path,
            uuid,
            name,
            kind,
        });
    }
    Ok(profiles)
}

#[cfg(target_os = "linux")]
fn active_connection_paths(
    bus: &Connection,
    manager: &Proxy<'_>,
    activated_only: bool,
) -> Result<HashMap<String, OwnedObjectPath>, String> {
    let active: Vec<OwnedObjectPath> = manager
        .get_property("ActiveConnections")
        .map_err(|_| dbus_failed(false))?;
    let mut by_connection = HashMap::new();
    for active_path in active {
        let (profile, state): (OwnedObjectPath, u32) = {
            let proxy = Proxy::new(bus, NM_SERVICE, &active_path, NM_ACTIVE_INTERFACE)
                .map_err(|_| dbus_failed(false))?;
            let profile = proxy
                .get_property("Connection")
                .map_err(|_| dbus_failed(false))?;
            let state = proxy.get_property::<u32>("State").unwrap_or_default();
            (profile, state)
        };
        // NM_ACTIVE_CONNECTION_STATE_ACTIVATED is 2. Do not expose an
        // activating/deactivating profile as connected in the panel.
        if activated_only && state != 2 {
            continue;
        }
        by_connection.insert(profile.to_string(), active_path);
    }
    Ok(by_connection)
}

#[cfg(target_os = "linux")]
fn wifi_device_paths(
    bus: &Connection,
    manager: &Proxy<'_>,
) -> Result<Vec<OwnedObjectPath>, String> {
    let devices: Vec<OwnedObjectPath> = manager
        .call("GetDevices", &())
        .map_err(|_| dbus_failed(false))?;
    let mut wifi = Vec::new();
    for path in devices {
        let is_wifi = {
            let device = Proxy::new(bus, NM_SERVICE, &path, NM_DEVICE_INTERFACE)
                .map_err(|_| dbus_failed(false))?;
            // NM_DEVICE_TYPE_WIFI is 2 in NetworkManager's stable D-Bus enum.
            device.get_property::<u32>("DeviceType").unwrap_or_default() == 2
        };
        if is_wifi {
            wifi.push(path);
        }
    }
    Ok(wifi)
}

#[cfg(target_os = "linux")]
fn saved_profile_entries(
    profiles: &[NetworkProfile],
    active: &HashMap<String, OwnedObjectPath>,
) -> Vec<Entry> {
    let mut entries = Vec::new();
    for profile in profiles {
        let (id, detail) = match profile.kind {
            NetworkProfileKind::Wifi => (
                format!("profile:{}", profile.uuid),
                "Saved network".to_owned(),
            ),
            NetworkProfileKind::WireGuard => {
                (format!("vpn:{}", profile.uuid), "WireGuard".to_owned())
            }
            NetworkProfileKind::OpenVpn => (format!("vpn:{}", profile.uuid), "OpenVPN".to_owned()),
        };
        merge_entry(
            &mut entries,
            Entry {
                trusted: false,
                id,
                name: profile.name.clone(),
                connected: active.contains_key(profile.path.as_str()),
                detail,
            },
        );
    }
    entries
}

#[cfg(target_os = "linux")]
fn merge_wifi_access_point(entries: &mut Vec<Entry>, incoming: Entry) {
    // A visible AP and its saved profile describe the same network but have
    // different stable identifiers (BSSID vs. profile UUID). Keep the saved
    // profile ID so Connect/Disconnect can address the exact NM profile.
    if let Some(profile) = entries
        .iter_mut()
        .find(|entry| entry.id.starts_with("profile:") && entry.name == incoming.name)
    {
        if incoming.connected {
            profile.connected = true;
            profile.detail = incoming.detail;
        }
        return;
    }
    merge_entry(entries, incoming);
}

#[cfg(target_os = "linux")]
fn dbus_wifi_snapshot(
    bus: &Connection,
    manager: &Proxy<'_>,
    enabled: bool,
) -> Result<Radio, String> {
    let profiles = nm_profiles(bus)?;
    let active = active_connection_paths(bus, manager, true)?;
    let mut entries = saved_profile_entries(&profiles, &active);
    if enabled {
        for device_path in wifi_device_paths(bus, manager)? {
            let device_state = Proxy::new(bus, NM_SERVICE, &device_path, NM_DEVICE_INTERFACE)
                .map_err(|_| dbus_failed(false))?
                .get_property::<u32>("State")
                .unwrap_or_default();
            // NM_DEVICE_STATE_ACTIVATED is 100. ActiveAccessPoint may be
            // populated while the device is still associating, so it is not
            // by itself proof that the profile is connected.
            let device_activated = device_state == 100;
            let device = Proxy::new(bus, NM_SERVICE, &device_path, NM_WIRELESS_INTERFACE)
                .map_err(|_| dbus_failed(false))?;
            let active_ap = device
                .get_property::<OwnedObjectPath>("ActiveAccessPoint")
                .ok();
            let aps: Vec<OwnedObjectPath> = device
                .call("GetAllAccessPoints", &())
                .or_else(|_| device.call("GetAccessPoints", &()))
                .map_err(|_| dbus_failed(false))?;
            for ap_path in aps {
                let ap = Proxy::new(bus, NM_SERVICE, &ap_path, NM_AP_INTERFACE)
                    .map_err(|_| dbus_failed(false))?;
                let ssid: Vec<u8> = ap.get_property("Ssid").map_err(|_| dbus_failed(false))?;
                let bssid: String = ap
                    .get_property("HwAddress")
                    .map_err(|_| dbus_failed(false))?;
                let ssid = String::from_utf8_lossy(&ssid).into_owned();
                if ssid.is_empty() && !is_mac(&bssid) {
                    continue;
                }
                let name = if ssid.is_empty() { bssid.clone() } else { ssid };
                let id = if is_mac(&bssid) {
                    bssid.clone()
                } else {
                    encode_ssid(&name)
                };
                let strength = ap.get_property::<u8>("Strength").unwrap_or(0);
                let wpa = ap.get_property::<u32>("WpaFlags").unwrap_or(0);
                let rsn = ap.get_property::<u32>("RsnFlags").unwrap_or(0);
                let detail = if wpa == 0 && rsn == 0 {
                    format!("Signal {strength}% · Open network")
                } else {
                    format!("Signal {strength}% · Secured network")
                };
                merge_wifi_access_point(
                    &mut entries,
                    Entry {
                        trusted: false,
                        id,
                        name,
                        connected: device_activated && active_ap.as_ref() == Some(&ap_path),
                        detail,
                    },
                );
            }
        }
    }
    entries.truncate(MAX_ENTRIES);
    Ok(Radio { enabled, entries })
}

#[cfg(target_os = "linux")]
fn dbus_only_action(action: &Action) -> bool {
    matches!(
        action,
        Action::Connect(id) | Action::Disconnect(id)
            if id.starts_with("profile:") || id.starts_with("vpn:")
    )
}

#[cfg(target_os = "linux")]
fn nm_connection_by_uuid(
    bus: &Connection,
    uuid: &str,
) -> Result<(OwnedObjectPath, NetworkProfileKind), String> {
    if uuid.len() != 36
        || !uuid
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err(INVALID_TARGET.to_owned());
    }
    let profiles = nm_profiles(bus)?;
    profiles
        .into_iter()
        .find(|profile| profile.uuid == uuid)
        .map(|profile| (profile.path, profile.kind))
        .ok_or_else(|| INVALID_TARGET.to_owned())
}

#[cfg(target_os = "linux")]
fn wait_for_nm_activation(bus: &Connection, active_path: &OwnedObjectPath) -> bool {
    let deadline = Instant::now() + ACTIVATION_WAIT;
    loop {
        let Ok(proxy) = Proxy::new(bus, NM_SERVICE, active_path, NM_ACTIVE_INTERFACE) else {
            return false;
        };
        match proxy.get_property::<u32>("State") {
            Ok(2) => return true,
            Ok(3 | 4) => return false,
            _ if Instant::now() >= deadline => return false,
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

#[cfg(target_os = "linux")]
fn dbus_wifi_connect(bus: &Connection, manager: &Proxy<'_>, id: &str) -> Result<(), String> {
    if let Some(uuid) = id.strip_prefix("vpn:") {
        let (connection, kind) = nm_connection_by_uuid(bus, uuid)?;
        if !matches!(
            kind,
            NetworkProfileKind::WireGuard | NetworkProfileKind::OpenVpn
        ) {
            return Err(INVALID_TARGET.to_owned());
        }
        let root = OwnedObjectPath::try_from("/").map_err(|_| INVALID_TARGET.to_owned())?;
        let active: OwnedObjectPath = manager
            .call("ActivateConnection", &(connection, root.clone(), root))
            .map_err(|_| dbus_failed(false))?;
        let _ = wait_for_nm_activation(bus, &active);
        return Ok(());
    }
    if let Some(uuid) = id.strip_prefix("profile:") {
        let (connection, kind) = nm_connection_by_uuid(bus, uuid)?;
        if kind != NetworkProfileKind::Wifi {
            return Err(INVALID_TARGET.to_owned());
        }
        let device = wifi_device_paths(bus, manager)?
            .into_iter()
            .next()
            .ok_or_else(|| NO_WIFI_DEVICE.to_owned())?;
        let root = OwnedObjectPath::try_from("/").map_err(|_| INVALID_TARGET.to_owned())?;
        let active: OwnedObjectPath = manager
            .call("ActivateConnection", &(connection, device, root))
            .map_err(|_| dbus_failed(false))?;
        let _ = wait_for_nm_activation(bus, &active);
        return Ok(());
    }
    // A visible, unsaved Wi-Fi network needs a password/profile creation
    // flow. Keep the existing nmcli stdin flow for that case; saved profiles
    // and VPN profiles above never leave D-Bus.
    Err(WIFI_PASSWORD_UNAVAILABLE.to_owned())
}

#[cfg(target_os = "linux")]
fn dbus_wifi_disconnect(bus: &Connection, manager: &Proxy<'_>, id: &str) -> Result<(), String> {
    if let Some(uuid) = id.strip_prefix("vpn:") {
        let (connection, kind) = nm_connection_by_uuid(bus, uuid)?;
        if !matches!(
            kind,
            NetworkProfileKind::WireGuard | NetworkProfileKind::OpenVpn
        ) {
            return Err(INVALID_TARGET.to_owned());
        }
        let active = active_connection_paths(bus, manager, false)?;
        let Some(active_path) = active.get(connection.as_str()) else {
            return Err(NO_WIFI_DEVICE.to_owned());
        };
        let _: () = manager
            .call("DeactivateConnection", &(active_path,))
            .map_err(|_| dbus_failed(false))?;
        return Ok(());
    }
    if let Some(uuid) = id.strip_prefix("profile:") {
        let (connection, kind) = nm_connection_by_uuid(bus, uuid)?;
        if kind != NetworkProfileKind::Wifi {
            return Err(INVALID_TARGET.to_owned());
        }
        let active = active_connection_paths(bus, manager, false)?;
        let Some(active_path) = active.get(connection.as_str()) else {
            return Err(NO_WIFI_DEVICE.to_owned());
        };
        let _: () = manager
            .call("DeactivateConnection", &(active_path,))
            .map_err(|_| dbus_failed(false))?;
        return Ok(());
    }
    let target = target_from_id(id)?;
    let devices = wifi_device_paths(bus, manager)?;
    for path in devices {
        let (active, active_ap) = {
            let device = Proxy::new(bus, NM_SERVICE, &path, NM_DEVICE_INTERFACE)
                .map_err(|_| dbus_failed(false))?;
            let active: OwnedObjectPath = device
                .get_property("ActiveConnection")
                .map_err(|_| dbus_failed(false))?;
            let wireless = Proxy::new(bus, NM_SERVICE, &path, NM_WIRELESS_INTERFACE)
                .map_err(|_| dbus_failed(false))?;
            let active_ap = wireless
                .get_property::<OwnedObjectPath>("ActiveAccessPoint")
                .ok();
            (active, active_ap)
        };
        if active.as_str() == "/" {
            continue;
        }
        let Some(active_ap) = active_ap.filter(|path| path.as_str() != "/") else {
            continue;
        };
        let ap = Proxy::new(bus, NM_SERVICE, &active_ap, NM_AP_INTERFACE)
            .map_err(|_| dbus_failed(false))?;
        let bssid: String = ap
            .get_property("HwAddress")
            .map_err(|_| dbus_failed(false))?;
        let ssid: Vec<u8> = ap.get_property("Ssid").map_err(|_| dbus_failed(false))?;
        let ssid = String::from_utf8_lossy(&ssid);
        if !bssid.eq_ignore_ascii_case(&target) && ssid.as_ref() != target.as_str() {
            continue;
        }
        let device = Proxy::new(bus, NM_SERVICE, &path, NM_DEVICE_INTERFACE)
            .map_err(|_| dbus_failed(false))?;
        let _: () = device
            .call("Disconnect", &())
            .map_err(|_| dbus_failed(false))?;
        return Ok(());
    }
    Err(NO_WIFI_DEVICE.to_owned())
}

#[cfg(target_os = "linux")]
fn run_wifi_dbus(action: &Action) -> Option<Result<Radio, String>> {
    // Passwords remain in the pre-existing stdin-only flow. D-Bus never sees
    // or stores this secret, while all saved-profile/VPN operations below use
    // the real NetworkManager API.
    if matches!(action, Action::Join(_, _) | Action::JoinHidden(_, _)) {
        return None;
    }
    let bus = match system_bus() {
        Ok(bus) => bus,
        Err(_) => return None,
    };
    let manager = match nm_manager(&bus) {
        Ok(manager) => manager,
        Err(error) if dbus_service_missing(&error) => return None,
        Err(_) => return Some(Err(dbus_failed(false))),
    };
    let enabled = match manager.get_property::<bool>("WirelessEnabled") {
        Ok(enabled) => enabled,
        Err(error) if dbus_service_missing(&error) => return None,
        Err(_) => return Some(Err(dbus_failed(false))),
    };
    let result = match action {
        Action::Refresh => dbus_wifi_snapshot(&bus, &manager, enabled),
        Action::Power(on) => manager
            .set_property("WirelessEnabled", *on)
            .map_err(|_| dbus_failed(false))
            .and_then(|_| dbus_wifi_snapshot(&bus, &manager, *on)),
        Action::Connect(id) => {
            if !id.starts_with("profile:") && !id.starts_with("vpn:") {
                return None;
            }
            dbus_wifi_connect(&bus, &manager, id)
                .and_then(|_| dbus_wifi_snapshot(&bus, &manager, enabled))
        }
        Action::Disconnect(id) => dbus_wifi_disconnect(&bus, &manager, id)
            .and_then(|_| dbus_wifi_snapshot(&bus, &manager, enabled)),
        Action::Scan => {
            let devices = match wifi_device_paths(&bus, &manager) {
                Ok(devices) => devices,
                Err(error) => return Some(Err(error)),
            };
            for path in devices {
                let device = match Proxy::new(&bus, NM_SERVICE, &path, NM_WIRELESS_INTERFACE) {
                    Ok(device) => device,
                    Err(_) => return Some(Err(dbus_failed(false))),
                };
                let options = HashMap::<String, OwnedValue>::new();
                if device.call::<_, _, ()>("RequestScan", &options).is_err() {
                    return Some(Err(dbus_failed(false)));
                }
            }
            dbus_wifi_snapshot(&bus, &manager, enabled)
        }
        Action::Join(_, _) | Action::JoinHidden(_, _) => unreachable!(),
    };
    Some(result)
}

#[cfg(target_os = "linux")]
fn bluez_objects(
    bus: &Connection,
) -> Result<HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>, zbus::Error> {
    let manager = Proxy::new(bus, BLUEZ_SERVICE, "/", BLUEZ_OBJECT_MANAGER)?;
    manager.call("GetManagedObjects", &())
}

#[cfg(target_os = "linux")]
fn object_property<'a>(
    interfaces: &'a HashMap<String, HashMap<String, OwnedValue>>,
    interface: &str,
    property: &str,
) -> Option<&'a OwnedValue> {
    interfaces.get(interface)?.get(property)
}

#[cfg(target_os = "linux")]
fn bluez_bool(interfaces: &HashMap<String, HashMap<String, OwnedValue>>, property: &str) -> bool {
    object_property(interfaces, BLUEZ_ADAPTER_INTERFACE, property)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn bluez_snapshot(
    objects: &HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>,
) -> Result<Radio, String> {
    let adapters: Vec<&OwnedObjectPath> = objects
        .iter()
        .filter(|(_, interfaces)| interfaces.contains_key(BLUEZ_ADAPTER_INTERFACE))
        .map(|(path, _)| path)
        .collect();
    if adapters.is_empty() {
        return Err(NO_BLUETOOTH_ADAPTER.to_owned());
    }
    let enabled = adapters.iter().any(|path| {
        objects
            .get(*path)
            .is_some_and(|interfaces| bluez_bool(interfaces, "Powered"))
    });
    let mut entries = Vec::new();
    for interfaces in objects.values() {
        let Some(device) = interfaces.get(BLUEZ_DEVICE_INTERFACE) else {
            continue;
        };
        let Some(address) = device
            .get("Address")
            .and_then(|value| <&str>::try_from(value).ok())
            .filter(|address| is_mac(address))
        else {
            continue;
        };
        let name = device
            .get("Alias")
            .and_then(|value| <&str>::try_from(value).ok())
            .or_else(|| {
                device
                    .get("Name")
                    .and_then(|value| <&str>::try_from(value).ok())
            })
            .filter(|name| !name.is_empty())
            .unwrap_or(address);
        let paired = device
            .get("Paired")
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(false);
        let connected = device
            .get("Connected")
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(false);
        merge_entry(
            &mut entries,
            Entry {
                trusted: device
                    .get("Trusted")
                    .is_some_and(|v| bool::try_from(v).unwrap_or(false)),
                id: address.to_owned(),
                name: name.to_owned(),
                connected,
                detail: if connected {
                    "Connected".to_owned()
                } else if paired {
                    "Paired".to_owned()
                } else {
                    "Discovered".to_owned()
                },
            },
        );
    }
    entries.truncate(MAX_ENTRIES);
    Ok(Radio { enabled, entries })
}

#[cfg(target_os = "linux")]
fn bluez_device(
    objects: &HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>,
    id: &str,
) -> Result<(OwnedObjectPath, bool), String> {
    if !is_mac(id) {
        return Err(INVALID_TARGET.to_owned());
    }
    let mut matches = objects.iter().filter_map(|(path, interfaces)| {
        let device = interfaces.get(BLUEZ_DEVICE_INTERFACE)?;
        let address = device
            .get("Address")
            .and_then(|value| <&str>::try_from(value).ok())?;
        if address.eq_ignore_ascii_case(id) {
            let paired = device
                .get("Paired")
                .and_then(|value| bool::try_from(value).ok())
                .unwrap_or(false);
            Some((path.clone(), paired))
        } else {
            None
        }
    });
    let first = matches.next().ok_or_else(|| INVALID_TARGET.to_owned())?;
    if matches.next().is_some() {
        return Err("bluetooth.ambiguous".into());
    }
    Ok(first)
}

#[cfg(target_os = "linux")]
pub(crate) fn bluez_path(bus: &Connection, address: &str) -> Result<OwnedObjectPath, String> {
    let objects = bluez_objects(bus).map_err(|_| dbus_failed(true))?;
    bluez_device(&objects, address).map(|(path, _)| path)
}

#[cfg(target_os = "linux")]
fn run_bluetooth_dbus(action: &Action) -> Option<Result<Radio, String>> {
    let bus = match system_bus() {
        Ok(bus) => bus,
        Err(_) => return None,
    };
    let mut objects = match bluez_objects(&bus) {
        Ok(objects) => objects,
        Err(error) if dbus_service_missing(&error) => return None,
        Err(_) => return Some(Err(dbus_failed(true))),
    };
    let result = match action {
        Action::Refresh => bluez_snapshot(&objects),
        Action::Power(on) => (|| -> Result<Radio, String> {
            let adapters: Vec<OwnedObjectPath> = objects
                .iter()
                .filter(|(_, interfaces)| interfaces.contains_key(BLUEZ_ADAPTER_INTERFACE))
                .map(|(path, _)| path.clone())
                .collect();
            if adapters.is_empty() {
                return Err(NO_BLUETOOTH_ADAPTER.to_owned());
            }
            for path in adapters {
                let adapter = Proxy::new(&bus, BLUEZ_SERVICE, &path, BLUEZ_ADAPTER_INTERFACE)
                    .map_err(|_| dbus_failed(true))?;
                adapter
                    .set_property("Powered", *on)
                    .map_err(|_| dbus_failed(true))?;
            }
            objects = bluez_objects(&bus).map_err(|_| dbus_failed(true))?;
            bluez_snapshot(&objects)
        })(),
        Action::Connect(id) => (|| -> Result<Radio, String> {
            let (path, paired) = bluez_device(&objects, id)?;
            if !paired {
                return Err(BLUETOOTH_NOT_PAIRED.to_owned());
            }
            let device = Proxy::new(&bus, BLUEZ_SERVICE, &path, BLUEZ_DEVICE_INTERFACE)
                .map_err(|_| dbus_failed(true))?;
            let _: () = device.call("Connect", &()).map_err(|_| dbus_failed(true))?;
            objects = bluez_objects(&bus).map_err(|_| dbus_failed(true))?;
            bluez_snapshot(&objects)
        })(),
        Action::Disconnect(id) => (|| -> Result<Radio, String> {
            let (path, _) = bluez_device(&objects, id)?;
            let device = Proxy::new(&bus, BLUEZ_SERVICE, &path, BLUEZ_DEVICE_INTERFACE)
                .map_err(|_| dbus_failed(true))?;
            let _: () = device
                .call("Disconnect", &())
                .map_err(|_| dbus_failed(true))?;
            objects = bluez_objects(&bus).map_err(|_| dbus_failed(true))?;
            bluez_snapshot(&objects)
        })(),
        Action::Scan => {
            (|| -> Result<Radio, String> {
                let adapters: Vec<OwnedObjectPath> = objects
                    .iter()
                    .filter(|(_, interfaces)| {
                        interfaces.contains_key(BLUEZ_ADAPTER_INTERFACE)
                            && bluez_bool(interfaces, "Powered")
                    })
                    .map(|(path, _)| path.clone())
                    .collect();
                if adapters.is_empty() {
                    return Err(NO_BLUETOOTH_ADAPTER.to_owned());
                }
                for path in &adapters {
                    let adapter = Proxy::new(&bus, BLUEZ_SERVICE, path, BLUEZ_ADAPTER_INTERFACE)
                        .map_err(|_| dbus_failed(true))?;
                    let _: () = adapter
                        .call("StartDiscovery", &())
                        .map_err(|_| dbus_failed(true))?;
                }
                // Discovery is asynchronous. Give BlueZ a short bounded
                // window to add Device1 objects, then release our sessions.
                std::thread::sleep(Duration::from_secs(5));
                for path in &adapters {
                    if let Ok(adapter) =
                        Proxy::new(&bus, BLUEZ_SERVICE, path, BLUEZ_ADAPTER_INTERFACE)
                    {
                        let _ = adapter.call::<_, _, ()>("StopDiscovery", &());
                    }
                }
                objects = bluez_objects(&bus).map_err(|_| dbus_failed(true))?;
                bluez_snapshot(&objects)
            })()
        }
        Action::Join(_, _) | Action::JoinHidden(_, _) => Err(INVALID_TARGET.to_owned()),
    };
    Some(result)
}

fn in_container() -> bool {
    if std::env::var_os("VETRUNE_CONTAINER").is_some() {
        return true;
    }
    if Path::new("/.dockerenv").exists() || Path::new("/.containerenv").exists() {
        return true;
    }
    fs::read_to_string("/proc/1/cgroup")
        .map(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("docker") || value.contains("containerd") || value.contains("kubepods")
        })
        .unwrap_or(false)
}
