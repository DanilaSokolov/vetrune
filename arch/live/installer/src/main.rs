//! Privileged helper for the Vetrune Arch and Debian Live installers.
//!
//! The helper deliberately exposes one newline-delimited JSON request and
//! emits newline-delimited JSON events.  It is kept separate from the UI so
//! the UI can never choose a command line or bypass the disk checks below.
use libc::{LOCK_EX, LOCK_NB, flock};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::Builder;
use zeroize::{Zeroize, Zeroizing};
mod debian;

const LIB: &str = "/usr/local/lib/vetrune-live";
const PACKAGE: &str = "/usr/local/share/vetrune-live/vetrune-desktop.pkg.tar.zst";
const MINIMUM: u64 = 32 * 1024 * 1024 * 1024;
const LOG: &str = "/run/vetrune-install.log";
const KERNELS: &[&str] = &[
    "linux",
    "linux-lts",
    "linux-zen",
    "linux-hardened",
    "linux-rt",
    "linux-rt-lts",
];
const DRIVERS: &[&str] = &["vulkan-intel", "vulkan-radeon", "vulkan-nouveau", "nvidia-open", "nvidia-open-lts"];
const STAGES: &[&str] = &["packages", "configure", "bootloader"];
const BOOTSTRAP: &[&str] = &[
    "base",
    "linux-firmware",
    "systemd",
    "grub",
    "networkmanager",
    "networkmanager-openvpn",
    "sudo",
    "greetd",
    "udisks2",
    "libdrm",
    "libinput",
    "seatd",
    "cage",
    "dbus",
    "coreutils",
    "util-linux",
    "xorg-server-xvfb",
    "xorg-xauth",
    "xorg-xwayland",
    "xwayland-satellite",
    "xdotool",
    "wayland",
    "libxkbcommon",
    "libxkbcommon-x11",
    "libx11",
    "libxcursor",
    "libxi",
    "libxrandr",
    "libxtst",
    "mesa",
    "libglvnd",
    "vulkan-icd-loader",
    "vulkan-swrast",
    "vulkan-tools",
    "mesa-utils",
    "fontconfig",
    "ttf-dejavu",
    "ttf-liberation",
    "glib2",
    "librsvg",
    "btrfs-progs",
    "e2fsprogs",
    "dosfstools",
    "pipewire",
    "pipewire-pulse",
    "wireplumber",
    "libpulse",
    "bluez",
    "bluez-utils",
    "brightnessctl",
    "upower",
    "power-profiles-daemon",
    "iw",
    "xdg-desktop-portal-wlr",
    "grim",
    "slurp",
    "wayland-utils",
    "xorg-xdpyinfo",
    "noto-fonts-cjk",
    "noto-fonts",
    "noto-fonts-emoji",
    "pacman-contrib",
    "fakeroot",
    "alsa-utils",
    "polkit",
    "fprintd",
];

#[derive(Serialize)]
struct DiskIdentity<'a> {
    path: &'a str,
    major_minor: &'a str,
    diskseq: u64,
    serial: &'a Value,
    wwn: &'a Value,
    size: u64,
    boot_id: String,
}

type Result<T> = std::result::Result<T, String>;

fn fail(message: impl Into<String>) -> Result<()> {
    Err(message.into())
}

fn require(ok: bool, message: impl Into<String>) -> Result<()> {
    if ok { Ok(()) } else { fail(message) }
}

fn emit(event: &str, fields: Value) {
    let mut out = Map::new();
    out.insert("event".into(), Value::String(event.into()));
    if let Value::Object(fields) = fields {
        out.extend(fields);
    }
    let _ = serde_json::to_writer(io::stdout(), &Value::Object(out));
    let _ = io::stdout().write_all(b"\n");
    let _ = io::stdout().flush();
}

fn env_command(program: &str) -> Command {
    let mut c = Command::new(program);
    c.env_clear()
        .env("PATH", "/usr/bin:/usr/sbin")
        .env("LANG", "C.UTF-8")
        .env("HOME", "/root");
    c
}

fn run_capture(args: &[&str], input: Option<&[u8]>, timeout: Duration) -> Result<String> {
    let Some((program, rest)) = args.split_first() else {
        return Err("Empty command.".into());
    };
    let mut c = env_command(program);
    c.args(rest)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = c.spawn().map_err(|_| {
        format!(
            "{} is unavailable.",
            Path::new(program)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        )
    })?;
    if let Some(data) = input {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(data)
                .map_err(|_| "Command input failed.".to_string())?;
        }
    }
    let mut output_reader = child.stdout.take().map(|mut stdout| {
        thread::spawn(move || {
            let mut output = Vec::new();
            stdout.read_to_end(&mut output).map(|_| output)
        })
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = output_reader
                    .take()
                    .and_then(|reader| reader.join().ok())
                    .and_then(|read| read.ok())
                    .ok_or("Cannot read command output.")?;
                if !status.success() {
                    return Err(format!(
                        "{} failed ({}).",
                        Path::new(program)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                        status.code().unwrap_or(-1)
                    ));
                }
                return Ok(String::from_utf8_lossy(&out).trim().to_string());
            }
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} timed out.", program));
            }
        }
    }
}

fn command_exists(name: &str) -> bool {
    ["/usr/bin", "/usr/sbin"]
        .iter()
        .map(|d| Path::new(d).join(name))
        .any(|p| p.is_file())
}

fn is_device(path: &str) -> bool {
    let mut p = path.strip_prefix("/dev/").is_some();
    if !p {
        return false;
    }
    p = path.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/');
    if !p || path.contains("//") {
        return false;
    }
    let name = &path[5..];
    let (prefix, rest) = if let Some(v) = name.strip_prefix("nvme") {
        ("nvme", v)
    } else if let Some(v) = name.strip_prefix("sd") {
        ("sd", v)
    } else if let Some(v) = name.strip_prefix("vd") {
        ("vd", v)
    } else {
        return false;
    };
    if prefix == "nvme" {
        let mut it = rest.split('n');
        return it
            .next()
            .is_some_and(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
            && it
                .next()
                .is_some_and(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
            && it.next().is_none();
    }
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_lowercase())
}

fn read_text(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn check_live() -> Result<()> {
    env::set_current_dir("/").map_err(|_| "Cannot open filesystem root.")?;
    require(
        env::args_os().count() == 1
            && unsafe { libc::geteuid() } == 0
            && env::var("SUDO_USER").ok().as_deref()
                == Some(if debian::live() { "vetrune" } else { "live" }),
        "Start the installer from the Vetrune Live session.",
    )?;
    require(
        cfg!(target_arch = "x86_64")
            && ((Path::new("/etc/arch-release").is_file()
                && has_mount("/run/archiso/bootmnt", false)?)
                || (debian::live() && has_mount("/run/live/medium", false)?))
            && !Path::new("/.dockerenv").exists(),
        "Boot the Vetrune Live ISO.",
    )?;
    let efi = Path::new("/sys/firmware/efi");
    require(
        efi.is_dir() && read_text(efi.join("fw_platform_size")).is_some_and(|v| v.trim() == "64"),
        "Boot in 64-bit UEFI mode.",
    )?;
    let secure =
        Path::new("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c");
    if secure.exists() {
        let data = fs::read(secure).map_err(|_| "Secure Boot must be disabled.")?;
        require(data.get(4) == Some(&0), "Secure Boot must be disabled.")?;
    }
    if debian::live() {
        return debian::check_media();
    }
    let package = Path::new(PACKAGE);
    for path in [
        Path::new(LIB).join("target.sh"),
        package.to_path_buf(),
        Path::new(PACKAGE)
            .parent()
            .unwrap()
            .join("grub/vetrune.png"),
        Path::new(PACKAGE).parent().unwrap().join("grub/theme.txt"),
        Path::new(PACKAGE)
            .parent()
            .unwrap()
            .join("grub/display.cfg"),
        Path::new(PACKAGE)
            .parent()
            .unwrap()
            .join("grub/entries.cfg"),
    ] {
        let m = path
            .symlink_metadata()
            .map_err(|_| "The Live image is missing a trusted installer component.")?;
        require(
            m.file_type().is_file() && m.uid() == 0 && m.mode() & 0o022 == 0,
            "The Live image is missing a trusted installer component.",
        )?;
    }
    Ok(())
}

fn disks() -> Result<Vec<Value>> {
    run_capture(
        &["udevadm", "settle", "--timeout=10"],
        None,
        Duration::from_secs(15),
    )?;
    let fields =
        "NAME,PATH,TYPE,SIZE,RO,RM,MODEL,SERIAL,WWN,TRAN,MOUNTPOINTS,FSTYPE,PTTYPE,MAJ:MIN";
    let raw = run_capture(
        &["lsblk", "--json", "--bytes", "--tree", "--output", fields],
        None,
        Duration::from_secs(30),
    )?;
    let root = serde_json::from_str::<Value>(&raw)
        .map_err(|_| "Unable to read disk inventory.".to_string())?;
    let mut found = Vec::new();
    for disk in root
        .get("blockdevices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let path = disk.get("path").and_then(Value::as_str).unwrap_or("");
        let mountpoints = disk
            .get("mountpoints")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .any(|x| !x.is_null() && x.as_str().is_some_and(|s| !s.is_empty()))
            })
            .unwrap_or(false);
        let children = disk
            .get("children")
            .and_then(Value::as_array)
            .is_some_and(|x| !x.is_empty());
        let size = disk.get("size").and_then(Value::as_u64).unwrap_or(0);
        if !is_device(path)
            || disk.get("type").and_then(Value::as_str) != Some("disk")
            || size < MINIMUM
            || disk.get("ro").and_then(Value::as_bool).unwrap_or(true)
            || disk.get("rm").and_then(Value::as_bool).unwrap_or(true)
            || disk.get("tran").and_then(Value::as_str) == Some("usb")
            || children
            || disk
                .get("fstype")
                .is_some_and(|x| !x.is_null() && x.as_str().is_some_and(|s| !s.is_empty()))
            || disk
                .get("pttype")
                .is_some_and(|x| !x.is_null() && x.as_str().is_some_and(|s| !s.is_empty()))
            || mountpoints
        {
            continue;
        }
        let name = Path::new(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let base = Path::new("/sys/class/block").join(name.as_ref());
        if !Path::new(path)
            .symlink_metadata()
            .map(|m| m.file_type().is_block_device())
            .unwrap_or(false)
            || fs::read_dir(base.join("holders"))
                .map(|mut i| i.next().is_some())
                .unwrap_or(true)
            || fs::read_dir(&base)
                .map(|i| i.flatten().any(|p| p.path().join("partition").exists()))
                .unwrap_or(true)
        {
            continue;
        }
        let Some(seq_text) = read_text(base.join("diskseq")) else {
            continue;
        };
        let seq_text = seq_text.trim().to_owned();
        let Ok(seq_number) = seq_text.parse::<u64>() else {
            continue;
        };
        let maj = disk.get("maj:min").and_then(Value::as_str).unwrap_or("");
        if seq_text.is_empty() || read_text(base.join("dev")).unwrap_or_default().trim() != maj {
            continue;
        }
        let probe = run_capture(
            &["wipefs", "--no-act", "--json", path],
            None,
            Duration::from_secs(20),
        )
        .ok()
        .and_then(|v| serde_json::from_str::<Value>(&v).ok());
        if probe
            .as_ref()
            .and_then(|v| v.get("signatures"))
            .and_then(Value::as_array)
            .is_none_or(|a| !a.is_empty())
        {
            continue;
        }
        let fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EXCL | libc::O_NOFOLLOW)
            .open(path);
        if fd.is_err() {
            continue;
        }
        let serial = disk.get("serial").unwrap_or(&Value::Null);
        let wwn = disk.get("wwn").unwrap_or(&Value::Null);
        let identity = DiskIdentity {
            path,
            major_minor: maj,
            diskseq: seq_number,
            serial,
            wwn,
            size,
            boot_id: {
                let Some(boot_id) = read_text("/proc/sys/kernel/random/boot_id") else {
                    continue;
                };
                let boot_id = boot_id.trim().to_owned();
                if boot_id.is_empty() {
                    continue;
                }
                boot_id
            },
        };
        let digest = Sha256::digest(serde_json::to_vec(&identity).unwrap_or_default());
        let id = digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        found.push(json!({"id": id, "path": path, "size": size, "model": disk.get("model").and_then(Value::as_str).unwrap_or("").trim()}));
    }
    Ok(found)
}

fn package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
        && name.as_bytes()[0].is_ascii_alphanumeric()
}

fn validate(req: &Map<String, Value>) -> Result<()> {
    let allowed: HashSet<&str> = [
        "op",
        "id",
        "path",
        "confirm",
        "username",
        "hostname",
        "locale",
        "timezone",
        "password",
        "kernel",
        "layout",
        "packages",
        "wifi_uuid",
        "drivers",
    ]
    .into_iter()
    .collect();
    require(
        allowed.iter().all(|key| req.contains_key(*key))
            && req.keys().all(|k| allowed.contains(k.as_str()) || k == "auto_boost")
            && req.get("auto_boost").is_none_or(Value::is_boolean),
        "Incomplete installation request.",
    )?;
    for key in [
        "op", "id", "path", "confirm", "username", "hostname", "locale", "timezone", "password",
        "kernel",
    ] {
        require(
            req.get(key).and_then(Value::as_str).is_some(),
            "Incomplete installation request.",
        )?;
    }
    require(
        req.get("layout").and_then(Value::as_object).is_some()
            && (req["wifi_uuid"].is_null() || req["wifi_uuid"].as_str().is_some_and(valid_uuid))
            && req.get("packages").and_then(Value::as_array).is_some()
            && req.get("drivers").and_then(Value::as_array).is_some(),
        "Incomplete installation request.",
    )?;
    let op = req["op"].as_str().unwrap();
    require(op == "install", "Invalid installation operation.")?;
    let path = req["path"].as_str().unwrap();
    require(
        is_device(path)
            && req["id"].as_str().unwrap().len() == 64
            && req["id"]
                .as_str()
                .unwrap()
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && req["confirm"] == json!(format!("ERASE {path}")),
        "Disk confirmation does not match.",
    )?;
    let (kernels, driver_list) = if debian::live() {
        (debian::KERNELS, debian::DRIVERS)
    } else {
        (KERNELS, DRIVERS)
    };
    require(
        kernels.contains(&req["kernel"].as_str().unwrap()),
        "Choose exactly one supported kernel.",
    )?;
    let drivers = req["drivers"].as_array().unwrap();
    require(
        drivers.len() <= driver_list.len()
            && drivers
                .iter()
                .all(|v| v.as_str().is_some_and(|s| driver_list.contains(&s)))
            && drivers
                .iter()
                .filter_map(Value::as_str)
                .collect::<HashSet<_>>()
                .len()
                == drivers.len(),
        "Invalid driver selection.",
    )?;
    if !debian::live() {
        let has = |name: &str| drivers.iter().any(|v| v.as_str() == Some(name));
        require(
            (!has("nvidia-open") || req["kernel"] == "linux")
                && (!has("nvidia-open-lts") || req["kernel"] == "linux-lts")
                && !(has("vulkan-nouveau") && (has("nvidia-open") || has("nvidia-open-lts"))),
            "Select one NVIDIA driver matching the kernel.",
        )?;
    }
    let mut seen = HashSet::new();
    let packages = req["packages"].as_array().unwrap();
    require(
        packages.len() <= 64,
        "At most 64 additional packages may be selected.",
    )?;
    for p in packages {
        let s = p.as_str().unwrap_or("");
        require(
            package_name(s)
                && !driver_list.contains(&s)
                && (if debian::live() {
                    debian::valid_package(s)
                } else {
                    !kernel_variant(s)
                })
                && seen.insert(s),
            "Invalid additional package name.",
        )?;
    }
    let user = req["username"].as_str().unwrap();
    require(
        valid_user(user) && !["live", "root", "nobody", "greeter"].contains(&user),
        "Invalid user name.",
    )?;
    require(!user_exists(user)?, "Choose a non-system user name.")?;
    require(
        valid_hostname(req["hostname"].as_str().unwrap()),
        "Invalid host name.",
    )?;
    require(
        ["ru_RU.UTF-8", "en_US.UTF-8"].contains(&req["locale"].as_str().unwrap()),
        "Invalid locale.",
    )?;
    let timezone = req["timezone"].as_str().unwrap();
    require(timezone_allowed(timezone), "Invalid time zone.")?;
    let password = req["password"].as_str().unwrap();
    require(
        (12..=128).contains(&password.chars().count())
            && password.chars().all(|c| !c.is_control())
            && !password.contains(':'),
        "Invalid password.",
    )?;
    validate_layout(req.get("layout").unwrap())?;
    Ok(())
}

fn valid_user(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|x| x.is_ascii_lowercase())
        && s.len() <= 31
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_')
}
fn kernel_variant(s: &str) -> bool {
    KERNELS.contains(&s.strip_suffix("-headers").unwrap_or(s))
}
fn user_exists(name: &str) -> Result<bool> {
    let users = fs::read_to_string("/etc/passwd").map_err(|_| "Cannot verify system users.")?;
    Ok(users
        .lines()
        .any(|line| line.split(':').next() == Some(name)))
}
fn valid_hostname(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.len() <= 63
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn valid_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

fn timezone_allowed(timezone: &str) -> bool {
    if timezone == "UTC" {
        return true;
    }
    if timezone.is_empty() || timezone.starts_with('/') || timezone.contains("..") {
        return false;
    }
    let Ok(zone_tab) = fs::read_to_string("/usr/share/zoneinfo/zone.tab") else {
        return false;
    };
    zone_tab
        .lines()
        .any(|line| !line.starts_with('#') && line.split_whitespace().nth(2) == Some(timezone))
        && Path::new("/usr/share/zoneinfo").join(timezone).is_file()
}

fn validate_layout(layout: &Value) -> Result<()> {
    let obj = layout
        .as_object()
        .ok_or_else(|| "Invalid partition plan.".to_string())?;
    require(
        obj.len() == 6
            && obj.keys().all(|k| {
                ["mode", "fs", "efi_mib", "root_mib", "home_mib", "swap_mib"].contains(&k.as_str())
            }),
        "Invalid partition plan.",
    )?;
    require(
        ["auto", "manual"].contains(&obj.get("mode").and_then(Value::as_str).unwrap_or(""))
            && ["btrfs", "ext4"].contains(&obj.get("fs").and_then(Value::as_str).unwrap_or("")),
        "Invalid partition plan.",
    )?;
    for key in ["efi_mib", "root_mib", "home_mib", "swap_mib"] {
        require(
            obj.get(key).and_then(Value::as_i64).is_some_and(|n| n >= 0),
            "Partition sizes must be integers.",
        )?;
    }
    if obj.get("mode").and_then(Value::as_str) == Some("auto") {
        require(
            obj["efi_mib"] == 1024
                && obj["root_mib"] == 0
                && obj["home_mib"] == 0
                && obj["swap_mib"] == 0,
            "Invalid automatic layout.",
        )?;
    }
    Ok(())
}

fn partition_plan(layout: &Value, byte_count: u64) -> Result<Vec<(String, u64, char)>> {
    let obj = layout
        .as_object()
        .ok_or_else(|| "Invalid partition plan.".to_string())?;
    require(
        obj.len() == 6
            && obj.keys().all(|k| {
                ["mode", "fs", "efi_mib", "root_mib", "home_mib", "swap_mib"].contains(&k.as_str())
            }),
        "Invalid partition plan.",
    )?;
    let mode = obj.get("mode").and_then(Value::as_str).unwrap_or("");
    let fs_name = obj.get("fs").and_then(Value::as_str).unwrap_or("");
    require(
        ["auto", "manual"].contains(&mode) && ["btrfs", "ext4"].contains(&fs_name),
        "Invalid partition plan.",
    )?;
    let n = |key| {
        obj.get(key)
            .and_then(Value::as_i64)
            .ok_or_else(|| "Partition sizes must be integers.".to_string())
            .and_then(|v| {
                if v >= 0 {
                    Ok(v as u64)
                } else {
                    Err("Partition sizes must be integers.".into())
                }
            })
    };
    let efi = n("efi_mib")?;
    let root = n("root_mib")?;
    let home = n("home_mib")?;
    let swap = n("swap_mib")?;
    if mode == "auto" {
        require(
            (efi, root, home, swap) == (1024, 0, 0, 0),
            "Invalid automatic layout.",
        )?;
    }
    let reserved = 4u64
        .checked_add(efi)
        .and_then(|v| v.checked_add(home))
        .and_then(|v| v.checked_add(swap));
    let available = reserved
        .and_then(|v| (byte_count / 1_048_576).checked_sub(v))
        .unwrap_or(0);
    require(
        (512..=4096).contains(&efi)
            && swap <= 32768
            && (home == 0 || home >= 4096)
            && available >= 24576
            && (root == 0 || (24576..=available).contains(&root)),
        "The requested partitions do not fit on this disk.",
    )?;
    let mut parts = vec![("boot".into(), efi, 'U')];
    if swap > 0 {
        parts.push(("swap".into(), swap, 'S'));
    }
    if home > 0 {
        parts.push(("home".into(), home, 'L'));
    }
    parts.push(("root".into(), root, 'L'));
    Ok(parts)
}

fn cpu_package() -> Option<&'static str> {
    let s = read_text("/proc/cpuinfo")?;
    if s.contains("GenuineIntel") {
        Some("intel-ucode")
    } else if s.contains("AuthenticAMD") {
        Some("amd-ucode")
    } else {
        None
    }
}

fn package_metadata(
    db: &Path,
    names: &[String],
) -> Result<HashMap<String, HashMap<String, String>>> {
    let mut args = vec![
        "pacman",
        "--dbpath",
        db.to_str().unwrap_or(""),
        "--logfile",
        "/dev/null",
        "-Si",
        "--",
    ];
    args.extend(names.iter().map(String::as_str));
    let out = run_capture(&args, None, Duration::from_secs(90))
        .map_err(|_| "A requested package is missing from the Arch repositories.".to_string())?;
    let mut all = HashMap::new();
    let mut current = HashMap::new();
    for line in out.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if let Some(n) = current.get("Name").cloned() {
                all.insert(n, current);
            }
            current = HashMap::new();
        } else if let Some((k, v)) = line.split_once(':') {
            current.insert(k.trim().into(), v.trim().into());
        }
    }
    require(
        all.len() == names.len() && names.iter().all(|n| all.contains_key(n)),
        "Pacman returned incomplete package metadata.",
    )?;
    require(
        all.values().all(|m| {
            matches!(
                m.get("Repository").map(String::as_str),
                Some("core") | Some("extra")
            )
        }),
        "Additional packages must come only from core or extra.",
    )?;
    Ok(all)
}

fn package_preflight(db: &Path, cache: &Path, req: &Map<String, Value>) -> Result<()> {
    let mut names: Vec<String> = BOOTSTRAP.iter().map(|s| (*s).into()).collect();
    names.push(req["kernel"].as_str().unwrap().into());
    names.extend(
        req["drivers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into()),
    );
    names.extend(
        req["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into()),
    );
    if let Some(m) = cpu_package() {
        if !names.iter().any(|n| n == m) {
            names.push(m.into());
        }
    }
    names.sort();
    names.dedup();
    let metadata = package_metadata(db, &names)?;
    let selected: HashSet<_> = names.iter().collect();
    for (name, info) in &metadata {
        for conflict in info
            .get("Conflicts With")
            .into_iter()
            .flat_map(|s| s.split_whitespace())
        {
            let x = conflict
                .split(['<', '>', '=', ' '])
                .next()
                .unwrap_or(conflict);
            require(
                !selected.contains(&x.to_string()) || x == name,
                "Requested packages have unresolved dependencies or package conflicts.",
            )?;
        }
    }
    let args = [
        "pacman",
        "--dbpath",
        db.to_str().unwrap_or(""),
        "--cachedir",
        cache.to_str().unwrap_or(""),
        "--logfile",
        "/dev/null",
        "--noconfirm",
        "--needed",
        "-Sp",
        "--print-format",
        "%r/%n",
        "--",
    ]
    .into_iter()
    .chain(names.iter().map(String::as_str))
    .collect::<Vec<_>>();
    let transaction = run_capture(&args, None, Duration::from_secs(180))?;
    let mut kernels = HashSet::new();
    for line in transaction.lines().filter(|l| l.contains('/')) {
        require(
            line.starts_with("core/") || line.starts_with("extra/"),
            "Additional packages must come only from core or extra.",
        )?;
        let name = line.split('/').nth(1).unwrap_or("");
        if KERNELS.contains(&name) {
            kernels.insert(name);
        }
    }
    require(
        kernels.len() == 1 && kernels.contains(req["kernel"].as_str().unwrap()),
        "An additional package would install a different kernel.",
    )
}

fn parse_profile(uuid: &str) -> Result<Option<Vec<u8>>> {
    if uuid.is_empty() {
        return Ok(None);
    }
    require(
        valid_uuid(uuid),
        "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
    )?;
    let active = run_capture(
        &[
            "nmcli",
            "-t",
            "-f",
            "UUID,TYPE",
            "connection",
            "show",
            "--active",
        ],
        None,
        Duration::from_secs(20),
    )
    .map_err(|_| {
        "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".to_string()
    })?;
    require(
        active
            .lines()
            .any(|l| l == format!("{uuid}:802-11-wireless") || l == format!("{uuid}:wifi")),
        "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
    )?;
    for base in [
        "/etc/NetworkManager/system-connections",
        "/run/NetworkManager/system-connections",
    ] {
        let Ok(items) = fs::read_dir(base) else {
            continue;
        };
        for item in items.flatten() {
            let p = item.path();
            let Ok(m) = p.symlink_metadata() else {
                continue;
            };
            if !m.file_type().is_file() || m.uid() != 0 || m.mode() & 0o077 != 0 || m.len() > 65536
            {
                continue;
            };
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&p)
                .map_err(|_| {
                    "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving."
                        .to_string()
                })?;
            let fm = file.metadata().map_err(|_| {
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".to_string()
            })?;
            require(
                fm.file_type().is_file()
                    && fm.uid() == 0
                    && fm.mode() & 0o077 == 0
                    && fm.len() <= 65536,
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
            )?;
            let mut bytes = Vec::new();
            file.take(65537).read_to_end(&mut bytes).map_err(|_| {
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".to_string()
            })?;
            require(
                bytes.len() <= 65536,
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
            )?;
            let text = String::from_utf8(bytes).map_err(|_| {
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".to_string()
            })?;
            let map = ini_sections(&text)?;
            if map
                .get("connection")
                .and_then(|m| m.get("uuid"))
                .map(String::as_str)
                != Some(uuid)
            {
                continue;
            }
            let typ = map
                .get("connection")
                .and_then(|m| m.get("type"))
                .map(String::as_str)
                .unwrap_or("");
            require(
                typ == "wifi" || typ == "802-11-wireless",
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
            )?;
            let ssid = map
                .get("wifi")
                .and_then(|m| m.get("ssid"))
                .cloned()
                .unwrap_or_default();
            require(
                !ssid.is_empty() && !ssid.contains(['\n', '\r']),
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
            )?;
            let hidden = map
                .get("wifi")
                .and_then(|m| m.get("hidden"))
                .map(|s| s == "true")
                .unwrap_or(false);
            let mut profile = format!(
                "[connection]\nid={ssid}\nuuid={uuid}\ntype=wifi\nautoconnect=true\n\n[wifi]\nmode=infrastructure\nssid={ssid}\nhidden={hidden}\n"
            );
            if let Some(sec) = map.get("wifi-security") {
                let method = sec.get("key-mgmt").cloned().unwrap_or_default();
                require(
                    ["wpa-psk", "sae", "owe"].contains(&method.as_str()),
                    "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
                )?;
                profile.push_str(&format!("\n[wifi-security]\nkey-mgmt={method}\n"));
                if method != "owe" {
                    let secret = sec.get("psk").cloned().unwrap_or_default();
                    require(
                        !secret.is_empty() && !secret.contains(['\n', '\r']),
                        "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.",
                    )?;
                    profile.push_str(&format!("psk={secret}\n"));
                }
            }
            profile.push_str("\n[ipv4]\nmethod=auto\n\n[ipv6]\nmethod=auto\n");
            return Ok(Some(profile.into_bytes()));
        }
    }
    Err("Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".into())
}

// Both paths are generated internally, with no mountinfo escapes.
fn has_mount(path: &str, include_children: bool) -> Result<bool> {
    let info = fs::read_to_string("/proc/self/mountinfo").map_err(|_| "Cannot verify mounts.")?;
    require(!info.is_empty(), "Missing mount table.")?;
    let nested = format!("{path}/");
    Ok(info
        .lines()
        .filter_map(|line| line.split_ascii_whitespace().nth(4))
        .any(|p| p == path || (include_children && p.starts_with(&nested))))
}

fn ini_sections(text: &str) -> Result<HashMap<String, HashMap<String, String>>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut sec: Option<String> = None;
    for line in text.lines() {
        let l = line.trim_end();
        if l.contains('\0') {
            return Err(
                "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".into(),
            );
        }
        if l.trim().is_empty() || l.trim_start().starts_with('#') || l.trim_start().starts_with(';')
        {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            let name = l[1..l.len() - 1].trim();
            if name.is_empty() || out.contains_key(name) {
                return Err(
                    "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".into(),
                );
            }
            out.insert(name.to_owned(), HashMap::new());
            sec = Some(name.to_owned());
        } else {
            let Some(section) = sec.as_ref() else {
                return Err(
                    "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".into(),
                );
            };
            let Some((k, v)) = l.split_once('=') else {
                return Err(
                    "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".into(),
                );
            };
            let key = k.trim();
            if key.is_empty() {
                return Err(
                    "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".into(),
                );
            }
            let values = out.get_mut(section).unwrap();
            if values.insert(key.to_owned(), v.trim().to_owned()).is_some() {
                return Err(
                    "Cannot transfer this Wi-Fi connection. Reconnect or turn off saving.".into(),
                );
            }
        }
    }
    Ok(out)
}

fn save_wifi(target: &Path, profile: Option<Vec<u8>>) -> Result<()> {
    let Some(profile) = profile else {
        return Ok(());
    };
    let dir = target.join("etc/NetworkManager/system-connections");
    fs::create_dir_all(&dir).map_err(|_| "Unable to save Wi-Fi configuration.".to_string())?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| "Cannot set installer directory permissions.")?;
    let p = dir.join("vetrune-wifi.nmconnection");
    let mut o = OpenOptions::new();
    o.write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600);
    let mut f = o
        .open(p)
        .map_err(|_| "Unable to save Wi-Fi configuration.".to_string())?;
    f.write_all(&profile)
        .map_err(|_| "Unable to save Wi-Fi configuration.".to_string())?;
    f.sync_all()
        .map_err(|_| "Unable to save Wi-Fi configuration.".to_string())?;
    Ok(())
}

fn verify_disk(req: &Map<String, Value>) -> Result<Vec<(String, u64, char)>> {
    let path = req["path"].as_str().unwrap();
    let id = req["id"].as_str().unwrap();
    let size = disks()?
        .into_iter()
        .find(|d| d["path"] == path && d["id"] == id)
        .and_then(|d| d["size"].as_u64())
        .ok_or_else(|| {
            "Disk changed or is no longer empty. Rescan and check the selected disk.".to_string()
        })?;
    partition_plan(&req["layout"], size)
}

fn partition(
    req: &Map<String, Value>,
    plan: &[(String, u64, char)],
) -> Result<HashMap<String, String>> {
    let path = req["path"].as_str().unwrap();
    let base = Path::new("/sys/class/block").join(Path::new(path).file_name().unwrap());
    let seq = read_text(base.join("diskseq"))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .ok_or_else(|| "Unexpected partition layout.".to_string())?;
    let mut layout = "label: gpt\n".to_string();
    for (_, size, kind) in plan {
        if *size > 0 {
            layout.push_str(&format!("size={size}MiB, "));
        }
        layout.push_str(&format!("type={kind}\n"));
    }
    require(
        verify_disk(req)? == plan,
        "Disk changed before partitioning.",
    )?;
    run_capture(
        &[
            "sfdisk",
            "--lock=yes",
            "--wipe=never",
            "--wipe-partitions=never",
            path,
        ],
        Some(layout.as_bytes()),
        Duration::from_secs(120),
    )?;
    run_capture(
        &["udevadm", "settle", "--timeout=15"],
        None,
        Duration::from_secs(20),
    )?;
    let prefix = if path.chars().last().is_some_and(|c| c.is_ascii_digit()) {
        format!("{path}p")
    } else {
        path.into()
    };
    let mut parts = HashMap::new();
    let base_real = base
        .canonicalize()
        .map_err(|_| "Unexpected partition layout.".to_string())?;
    for (index, (role, size, _)) in plan.iter().enumerate() {
        let num = index + 1;
        let part = format!("{prefix}{num}");
        let node = Path::new("/sys/class/block").join(Path::new(&part).file_name().unwrap());
        require(
            node.is_dir()
                && node
                    .canonicalize()
                    .ok()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
                    .as_deref()
                    == Some(base_real.as_path())
                && Path::new(&part)
                    .symlink_metadata()
                    .map(|m| m.file_type().is_block_device())
                    .unwrap_or(false)
                && read_text(node.join("partition")).is_some_and(|v| v.trim() == num.to_string())
                && read_text(base.join("diskseq")).and_then(|v| v.trim().parse::<u64>().ok())
                    == Some(seq),
            "Unexpected partition layout.",
        )?;
        let actual = read_text(node.join("size"))
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0)
            / 2048;
        require(
            if *size > 0 {
                actual == *size
            } else {
                actual >= 24576
            },
            "Unexpected partition size.",
        )?;
        require(
            fs::read_dir(node.join("holders"))
                .map(|mut i| i.next().is_none())
                .unwrap_or(false)
                && run_capture(
                    &["lsblk", "-nro", "MOUNTPOINTS", &part],
                    None,
                    Duration::from_secs(10),
                )?
                .trim()
                .is_empty(),
            "A new partition is already in use.",
        )?;
        parts.insert(role.clone(), part);
    }
    emit("stage", json!({"name":"format"}));
    for (role, part) in &parts {
        require(
            read_text(base.join("diskseq")).and_then(|v| v.trim().parse::<u64>().ok()) == Some(seq),
            "Disk changed during partitioning.",
        )?;
        match role.as_str() {
            "boot" => {
                run_capture(
                    &["mkfs.fat", "-F", "32", "-n", "VETRUNE_EFI", part],
                    None,
                    Duration::from_secs(120),
                )?;
            }
            "swap" => {
                run_capture(
                    &["mkswap", "-L", "vetrune-swap", part],
                    None,
                    Duration::from_secs(120),
                )?;
            }
            _ => {
                let fsname = req["layout"]["fs"].as_str().unwrap();
                run_capture(
                    &[
                        &format!("mkfs.{fsname}"),
                        "-q",
                        "-L",
                        &format!("vetrune-{role}"),
                        part,
                    ],
                    None,
                    Duration::from_secs(300),
                )?;
            }
        }
    }
    run_capture(
        &["udevadm", "settle", "--timeout=15"],
        None,
        Duration::from_secs(20),
    )?;
    Ok(parts)
}

fn setup_target(
    req: &mut Map<String, Value>,
    target: &Path,
    log: &mut File,
    parts: &HashMap<String, String>,
) -> Result<()> {
    let mut args: Vec<String> = vec![
        "unshare",
        "--mount",
        "--pid",
        "--fork",
        "--kill-child",
        "--mount-proc",
        "--",
        &format!("{LIB}/target.sh"),
        &target.display().to_string(),
        req["hostname"].as_str().unwrap(),
        req["username"].as_str().unwrap(),
        req["locale"].as_str().unwrap(),
        req["timezone"].as_str().unwrap(),
        req["kernel"].as_str().unwrap(),
    ]
    .into_iter()
    .map(String::from)
    .collect();
    args.extend(
        req["drivers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned()),
    );
    args.extend(
        req["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned()),
    );
    let swap_uuid = parts
        .get("swap")
        .map(|p| {
            run_capture(
                &["blkid", "-s", "UUID", "-o", "value", p],
                None,
                Duration::from_secs(10),
            )
        })
        .transpose()?;
    let mut c = env_command(&args[0]);
    c.args(&args[1..]);
    if req.get("auto_boost").and_then(Value::as_bool) == Some(true) {
        c.env("VETRUNE_AUTO_BOOST", "1");
    }
    if let Some(uuid) = swap_uuid {
        c.env("VETRUNE_SWAP_UUID", uuid);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(
        log.try_clone()
            .map_err(|_| "Unable to open installation log.".to_string())?,
    );
    let mut child = c.spawn().map_err(|_| {
        "Target installation failed. See /run/vetrune-install.log on the Live system.".to_string()
    })?;
    let mut password = match req.remove("password") {
        Some(Value::String(password)) => Zeroizing::new(password),
        _ => return Err("Invalid password.".into()),
    };
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(password.as_bytes())
            .map_err(|_| "Target installation failed.")?;
        stdin
            .write_all(b"\n")
            .map_err(|_| "Target installation failed.")?;
    }
    password.zeroize();
    let stdout = child.stdout.take().ok_or("Target installation failed.")?;
    // Drain stdout through EOF, including any stages sent just before exit.
    for line in BufReader::new(stdout).split(b'\n') {
        let Ok(bytes) = line else { break };
        let text = String::from_utf8_lossy(&bytes);
        if let Some(stage) = text
            .strip_prefix("STAGE ")
            .map(str::trim)
            .filter(|s| STAGES.contains(s))
        {
            emit("stage", json!({"name":stage}));
        } else {
            let _ = writeln!(log, "{text}");
        }
    }
    let status = child.wait().map_err(|_| "Target installation failed.")?;
    require(
        status.success(),
        "Target installation failed. See /run/vetrune-install.log on the Live system.",
    )
}

fn detach_target(target: &Path) -> Result<()> {
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG)
        .map_err(|_| "Could not open installation log.".to_string())?;
    for delay in [0, 1, 2, 4] {
        thread::sleep(Duration::from_secs(delay));
        let out = run_capture(
            &["umount", "--recursive", target.to_str().unwrap()],
            None,
            Duration::from_secs(180),
        );
        if out.is_ok() && !has_mount(target.to_str().unwrap(), true)? {
            let _ = fs::remove_dir(target);
            writeln!(log, "All installation filesystems unmounted.").ok();
            return Ok(());
        }
        writeln!(
            log,
            "umount failed; remaining mounts are recorded in /proc/self/mountinfo."
        )
        .ok();
        if let Ok(mountinfo) = fs::read_to_string("/proc/self/mountinfo") {
            for line in mountinfo.lines() {
                if let Some(mount_path) = line.split_whitespace().nth(4)
                    && (mount_path == target.to_string_lossy()
                        || mount_path.starts_with(&format!("{}/", target.display())))
                {
                    writeln!(log, "{mount_path}").ok();
                }
            }
        }
    }
    fail("Could not unmount the installation disk. See /run/vetrune-install.log.")
}

fn install(mut req: Map<String, Value>) -> Result<()> {
    validate(&req)?;
    emit("stage", json!({"name":"preflight"}));
    if debian::live() {
        return debian::install(req);
    }
    for tool in [
        "arch-chroot",
        "pacstrap",
        "genfstab",
        "mkfs.fat",
        "mkfs.ext4",
        "mkfs.btrfs",
        "sfdisk",
        "mkswap",
        "blkid",
        "mount",
        "umount",
        "unshare",
        "pacman",
        "udevadm",
        "lsblk",
        "wipefs",
        "mountpoint",
    ] {
        require(
            command_exists(tool),
            format!("Missing required tool: {tool}"),
        )?;
    }
    let _ = verify_disk(&req)?;
    let pkg = run_capture(&["pacman", "-Qp", PACKAGE], None, Duration::from_secs(20))?;
    require(
        pkg.split_whitespace().next() == Some("vetrune-desktop"),
        "Vetrune package verification failed.",
    )?;
    // SAFETY: all output readers have joined. Only this installer and its
    // future children should see the target and the changed mount propagation.
    require(
        unsafe { libc::unshare(libc::CLONE_NEWNS) } == 0,
        "Cannot isolate installer mounts.",
    )?;
    run_capture(
        &["mount", "--make-rprivate", "/"],
        None,
        Duration::from_secs(30),
    )?;
    run_capture(
        &[
            "unshare",
            "--mount",
            "--pid",
            "--fork",
            "--kill-child",
            "--mount-proc",
            "--",
            "/usr/bin/true",
        ],
        None,
        Duration::from_secs(30),
    )?;
    let temp = Builder::new()
        .prefix("vetrune-arch-")
        .tempdir_in("/run")
        .map_err(|_| "Cannot create installer workspace.".to_string())?;
    let db = temp.path().join("db");
    let cache = temp.path().join("cache");
    fs::create_dir(&db).map_err(|_| "Cannot create installer workspace.")?;
    fs::create_dir(&cache).map_err(|_| "Cannot create installer workspace.")?;
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o711))
        .map_err(|_| "Cannot set installer directory permissions.")?;
    fs::set_permissions(&db, fs::Permissions::from_mode(0o755))
        .map_err(|_| "Cannot set installer directory permissions.")?;
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o755))
        .map_err(|_| "Cannot set installer directory permissions.")?;
    run_capture(
        &[
            "pacman",
            "--dbpath",
            db.to_str().unwrap(),
            "--logfile",
            "/dev/null",
            "-Sy",
            "--noconfirm",
        ],
        None,
        Duration::from_secs(150),
    )
    .map_err(|_| "Cannot sync Arch mirrors. Check your network and system clock.".to_string())?;
    package_preflight(&db, &cache, &req)?;
    let wifi = parse_profile(req.get("wifi_uuid").and_then(Value::as_str).unwrap_or(""))?;
    let plan = verify_disk(&req)?;
    emit("stage", json!({"name":"partition"}));
    let parts = partition(&req, &plan)?;
    let target = Builder::new()
        .prefix("vetrune-root-")
        .tempdir_in("/run")
        .map_err(|_| "Cannot create target mountpoint.".to_string())?
        .keep();
    run_capture(
        &["mount", parts["root"].as_str(), target.to_str().unwrap()],
        None,
        Duration::from_secs(60),
    )?;
    let result = (|| {
        if let Some(home) = parts.get("home") {
            fs::create_dir(target.join("home")).map_err(|_| "Cannot create home mountpoint.")?;
            fs::set_permissions(target.join("home"), fs::Permissions::from_mode(0o755))
                .map_err(|_| "Cannot set mountpoint permissions.")?;
            run_capture(
                &["mount", home, target.join("home").to_str().unwrap()],
                None,
                Duration::from_secs(60),
            )?;
        }
        fs::create_dir(target.join("boot")).map_err(|_| "Cannot create boot mountpoint.")?;
        fs::set_permissions(target.join("boot"), fs::Permissions::from_mode(0o755))
            .map_err(|_| "Cannot set mountpoint permissions.")?;
        run_capture(
            &[
                "mount",
                "-o",
                "umask=0077",
                &parts["boot"],
                target.join("boot").to_str().unwrap(),
            ],
            None,
            Duration::from_secs(60),
        )?;
        let mut log = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(LOG)
            .map_err(|_| "Unable to open installation log.")?;
        setup_target(&mut req, &target, &mut log, &parts)?;
        save_wifi(&target, wifi)
    })();
    emit("stage", json!({"name":"cleanup"}));
    detach_target(&target)?;
    result?;
    emit("done", json!({}));
    Ok(())
}

fn main() {
    unsafe { libc::umask(0o077) };
    let result = check_live().and_then(|_| {
        let mut line = Zeroizing::new(String::new());
        io::stdin()
            .lock()
            .take(16_385)
            .read_line(&mut line)
            .map_err(|_| "Invalid request length.".to_string())?;
        require(
            line.len() <= 16384 && line.ends_with('\n'),
            "Invalid request length.",
        )?;
        let req = serde_json::from_str::<Value>(&line)
            .map_err(|_| "Invalid JSON request.".to_string())?;
        line.zeroize();
        let Value::Object(obj) = req else {
            return fail("Expected an installation request.");
        };
        let lock = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open("/run/vetrune-install.lock")
            .map_err(|_| "Unable to open installer lock.".to_string())?;
        if unsafe { flock(lock.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
            return fail("Another installation is running.");
        }
        if obj.get("op").and_then(Value::as_str) == Some("scan") {
            require(obj.len() == 1, "Scan does not accept installation options.")?;
            emit("scan", json!({"disks":disks()?}));
            Ok(())
        } else if obj.get("op").and_then(Value::as_str) == Some("install") {
            install(obj)
        } else {
            fail("Unknown operation.")
        }
    });
    if let Err(e) = result {
        emit("error", json!({"message":e}));
        std::process::exit(1);
    }
}

use std::os::fd::AsRawFd;
