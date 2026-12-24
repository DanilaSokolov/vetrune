//! The live user chooses packages. The native installer controls the disk,
//! account, bootloader and target mount. Only its root hook applies the plan.
use crate::i18n::tr;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};
use zeroize::Zeroizing;

const MAX_WIFI_PROFILE_BYTES: u64 = 1024 * 1024;
const WIFI_PROFILE_DIRS: [&str; 2] = [
    "/etc/NetworkManager/system-connections",
    "/run/NetworkManager/system-connections",
];
#[derive(Clone, Copy, PartialEq)]
pub(super) enum System {
    Fedora,
}
impl System {
    fn detect() -> Option<Self> {
        let release = fs::read_to_string("/etc/os-release").ok()?;
        let field = |name: &str| {
            release.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key == name).then(|| value.trim_matches(['"', '\'']).to_owned())
            })
        };
        let id = field("ID").unwrap_or_default();
        // The Live post-install hook pins the target release to Fedora 44.
        // Never use those repositories for a derivative or a different release.
        let system = match () {
            _ if id == "fedora"
                && field("VERSION_ID").as_deref() == Some("44")
                && (Path::new("/run/initramfs/live").is_dir()
                    || Path::new("/run/initramfs/livedev").exists())
                && fs::read_to_string("/proc/cmdline")
                    .ok()?
                    .split_whitespace()
                    .any(|v| {
                        matches!(v, "rd.live.image" | "rd.live.image=1")
                            || v.starts_with("root=live:")
                    }) =>
            {
                Self::Fedora
            }
            _ => return None,
        };
        Path::new(system.command()).is_file().then_some(system)
    }
    fn command(self) -> &'static str {
        match self {
            Self::Fedora => "/usr/bin/liveinst",
        }
    }
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Fedora => tr("Fedora 44"),
        }
    }
    pub(super) fn engine(self) -> &'static str {
        match self {
            Self::Fedora => tr("Anaconda"),
        }
    }

    fn user(self) -> Result<u32, String> {
        let account = match self {
            Self::Fedora => "liveuser",
        };
        fs::read_to_string("/etc/passwd")
            .map_err(|e| e.to_string())?
            .lines()
            .find_map(|line| {
                let mut fields = line.split(':');
                if fields.next()? != account {
                    return None;
                }
                fields.nth(1)?.parse::<u32>().ok().filter(|uid| *uid > 0)
            })
            .ok_or_else(|| tr("The installer must run in the Live user session.").into())
    }
    pub(super) fn launch(
        self,
        ru: bool,
        items: &[String],
        boost: bool,
        wifi_uuid: Option<&str>,
    ) -> Result<(), String> {
        if Self::detect() != Some(self) {
            return Err(tr("The Live medium is unavailable.").into());
        }
        let uid = self.user()?;
        if unsafe { libc::geteuid() } != uid {
            return Err(tr("The installer must run in the Live user session.").into());
        }
        let runtime = PathBuf::from(format!("/run/user/{uid}"));
        let metadata = fs::symlink_metadata(&runtime)
            .map_err(|_| tr("The Live runtime directory is unavailable."))?;
        if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
            return Err(tr("The Live runtime directory is not private.").into());
        }
        if let Some(uuid) = wifi_uuid
            && !crate::arch_install::wifi::valid_uuid(uuid)
        {
            return Err("Invalid Wi-Fi profile identifier".into());
        }
        let dest = plan_file(uid);
        let mut file = OpenOptions::new()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(&dest)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            file.write_all(
                &serde_json::to_vec(&(items, boost, wifi_uuid)).map_err(std::io::Error::other)?,
            )?;
            file.sync_all()?;
            Command::new(self.command())
                .env("LANGUAGE", if ru { "ru:en" } else { "en" })
                .env("LANG", if ru { "ru_RU.UTF-8" } else { "en_US.UTF-8" })
                .env("VETRUNE_INSTALLER", self.engine())
                .status()
        })();
        let _ = fs::remove_file(dest);
        let status = result.map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("{} · {status}", self.engine()));
        }
        Ok(())
    }
}

fn plan_file(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}/vetrune-install.json"))
}

pub fn run() -> eframe::Result {
    let Some(system) = System::detect().filter(|_| unsafe { libc::geteuid() } != 0) else {
        eprintln!(
            "{}",
            tr("Start from the Fedora Live USB as a regular user.")
        );
        std::process::exit(2)
    };
    super::open(Some(system))
}

fn read_plan(
    system: System,
) -> Result<(Vec<String>, bool, Option<String>), Box<dyn std::error::Error>> {
    let uid = system.user()?;
    let path = plan_file(uid);
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        // The native desktop entry also supports an unmodified installation.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), false, None));
        }
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o077 != 0 || meta.len() > 16384 {
        return Err("Invalid Live selection file".into());
    }
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Plan {
        WithWifi(Vec<String>, bool, Option<String>),
        WithPower(Vec<String>, bool),
        Legacy(Vec<String>),
    }
    let (packages, boost, wifi_uuid) = match serde_json::from_reader(file.take(16385))? {
        Plan::WithWifi(items, boost, uuid) => (items, boost, uuid),
        Plan::WithPower(items, boost) => (items, boost, None),
        Plan::Legacy(items) => (items, false, None),
    };
    if !super::valid_packages(&packages) {
        return Err("Invalid package selection".into());
    }
    if let Some(uuid) = wifi_uuid.as_deref()
        && !crate::arch_install::wifi::valid_uuid(uuid)
    {
        return Err("Invalid Wi-Fi profile identifier".into());
    }
    Ok((packages, boost, wifi_uuid))
}

fn checked(command: &mut Command) -> Result<(), Box<dyn std::error::Error>> {
    let status = command.current_dir("/").status()?;
    if !status.success() {
        return Err(format!("{}: {status}", command.get_program().to_string_lossy()).into());
    }
    Ok(())
}

fn connection_value<'a>(text: &'a str, field: &str) -> Option<&'a str> {
    let mut in_connection = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_connection = line == "[connection]";
        } else if in_connection
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == field
        {
            return Some(value.trim());
        }
    }
    None
}

fn selected_profile(text: &str, uuid: &str) -> bool {
    connection_value(text, "uuid").is_some_and(|v| v.eq_ignore_ascii_case(uuid))
        && matches!(
            connection_value(text, "type"),
            Some("wifi" | "802-11-wireless")
        )
}

// Only a system profile or the temporary Live user's own Wi-Fi may be imported.
// Device certificates, identities and secret-agent credentials cannot follow it.
fn portable_profile(
    bytes: &[u8],
    uuid: &str,
) -> Result<Zeroizing<String>, Box<dyn std::error::Error>> {
    let text = std::str::from_utf8(bytes)?;
    if !selected_profile(text, uuid) {
        return Err("The selected Wi-Fi profile changed".into());
    }
    let mut output = Zeroizing::new(String::new());
    let mut section = "";
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            section = trimmed;
        }
        if section == "[802-1x]" {
            return Err("Enrol this enterprise Wi-Fi connection after setup".into());
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            match (section, key.trim()) {
                ("[connection]", "permissions") => {
                    if value
                        .split(';')
                        .any(|v| !matches!(v.trim(), "" | "user:liveuser:"))
                    {
                        return Err("Wi-Fi connection belongs to a different account".into());
                    }
                    continue;
                }
                ("[wifi-security]" | "[802-11-wireless-security]", "psk-flags")
                    if value.trim() != "0" =>
                {
                    return Err("Wi-Fi credentials belong to a secret agent".into());
                }
                _ => {}
            }
        }
        output.push_str(line);
        output.push('\n');
    }
    Ok(output)
}

fn read_profile(path: &Path) -> Result<Zeroizing<Vec<u8>>, Box<dyn std::error::Error>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != 0
        || metadata.mode() & 0o077 != 0
        || metadata.len() > MAX_WIFI_PROFILE_BYTES
    {
        return Err("Wi-Fi profile permissions are unsafe".into());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_WIFI_PROFILE_BYTES + 1)
        .read_to_end(&mut *bytes)?;
    if bytes.len() as u64 > MAX_WIFI_PROFILE_BYTES {
        return Err("Wi-Fi profile is too large".into());
    }
    Ok(bytes)
}

fn find_profile_in_dir(
    directory: &Path,
    uuid: &str,
) -> Result<Option<PathBuf>, Box<dyn std::error::Error>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let directory_metadata = fs::symlink_metadata(directory)?;
    if !directory_metadata.is_dir()
        || directory_metadata.file_type().is_symlink()
        || directory_metadata.uid() != 0
    {
        return Err("Wi-Fi profile directory is unsafe".into());
    }
    for entry in entries.take(512) {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.uid() != 0
            || metadata.len() > MAX_WIFI_PROFILE_BYTES
            || metadata.mode() & 0o077 != 0
        {
            continue;
        }
        let bytes = read_profile(&path)?;
        if std::str::from_utf8(&bytes).is_ok_and(|text| selected_profile(text, uuid)) {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn find_live_profile(uuid: &str) -> Result<Option<PathBuf>, Box<dyn std::error::Error>> {
    for directory in WIFI_PROFILE_DIRS {
        if let Some(path) = find_profile_in_dir(Path::new(directory), uuid)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn ensure_directory(path: &Path, mode: u32) -> Result<(), Box<dyn std::error::Error>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.uid() != 0 {
                return Err("NetworkManager profile directory is unsafe".into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn target_profile_dir(target: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let etc = target.join("etc");
    let etc_metadata = fs::symlink_metadata(&etc)?;
    if !etc_metadata.is_dir()
        || etc_metadata.file_type().is_symlink()
        || etc_metadata.uid() != 0
        || fs::canonicalize(&etc)? != etc
    {
        return Err("Target etc directory is unsafe".into());
    }
    let network_manager = etc.join("NetworkManager");
    ensure_directory(&network_manager, 0o755)?;
    let profiles = network_manager.join("system-connections");
    ensure_directory(&profiles, 0o700)?;
    if fs::canonicalize(&profiles)?.parent() != Some(network_manager.as_path()) {
        return Err("Target NetworkManager directory is unsafe".into());
    }
    Ok(profiles)
}

fn restorecon(target: &Path, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let Some(program) = [
        "/usr/sbin/restorecon",
        "/sbin/restorecon",
        "/usr/bin/restorecon",
    ]
    .into_iter()
    .find(|candidate| target.join(candidate.trim_start_matches('/')).is_file()) else {
        return Ok(());
    };
    let relative = path
        .strip_prefix(target)
        .map_err(|_| "Wi-Fi profile path is outside target")?;
    let relative = Path::new("/").join(relative);
    let status = Command::new("/usr/bin/chroot")
        .arg(target)
        .arg(program)
        .args(["-F", relative.to_str().ok_or("Invalid Wi-Fi profile path")?])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if !status.success() {
        return Err("Could not apply SELinux label to Wi-Fi profile".into());
    }
    Ok(())
}

fn transfer_wifi_profile(target: &Path, uuid: &str) -> Result<(), Box<dyn std::error::Error>> {
    let active = Command::new("/usr/bin/nmcli")
        .env("LC_ALL", "C")
        .args([
            "--wait",
            "10",
            "-t",
            "-f",
            "UUID,TYPE",
            "connection",
            "show",
            "--active",
        ])
        .output()?;
    if !active.status.success()
        || !std::str::from_utf8(&active.stdout)?.lines().any(|line| {
            line.split_once(':').is_some_and(|(id, kind)| {
                id.eq_ignore_ascii_case(uuid) && matches!(kind, "wifi" | "802-11-wireless")
            })
        })
    {
        return Err("Selected Wi-Fi is no longer active".into());
    }
    let source = find_live_profile(uuid)?.ok_or("Selected Wi-Fi profile is unavailable")?;
    let profile = portable_profile(&read_profile(&source)?, uuid)?;
    let profiles = target_profile_dir(target)?;
    // If Anaconda or the user already created this exact profile, leave it
    // untouched. The transfer never replaces an existing connection or file.
    if find_profile_in_dir(&profiles, uuid)?.is_some() {
        return Ok(());
    }
    let destination = profiles.join(format!("vetrune-live-{uuid}.nmconnection"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&destination)?;
    let metadata = file.metadata()?;
    if metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
        let _ = fs::remove_file(&destination);
        return Err("Wi-Fi profile permissions are unsafe".into());
    }
    if let Err(error) = (|| {
        file.write_all(profile.as_bytes())?;
        file.sync_all()?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        restorecon(target, &destination)
    })() {
        let _ = fs::remove_file(&destination);
        return Err(error);
    }
    Ok(())
}

pub fn apply() -> Result<(), Box<dyn std::error::Error>> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("Root installer hook required".into());
    }
    let system = System::detect().ok_or("Live media required")?;
    let (items, boost, wifi_uuid) = read_plan(system)?;
    if items.is_empty() && !boost && wifi_uuid.is_none() {
        return Ok(());
    }
    let target = fs::canonicalize(std::env::args_os().nth(2).ok_or("Missing target")?)?;
    let mounted = fs::read_to_string("/proc/self/mountinfo")?
        .lines()
        .any(|line| {
            line.split_ascii_whitespace()
                .nth(4)
                .is_some_and(|s| Path::new(s) == target)
        });
    if !mounted
        || target == Path::new("/")
        || !target.join("usr/lib/vetrune/session").is_file()
        || !target
            .join("usr/share/wayland-sessions/vetrune.desktop")
            .is_file()
    {
        return Err("Expected an installed Vetrune system on a separate mount".into());
    }
    match system {
        System::Fedora if !items.is_empty() => {
            let Some(dnf) = crate::packages::dnf_program() else {
                return Err("DNF is unavailable in the Live environment".into());
            };
            checked(
                Command::new(dnf)
                    .arg("--installroot")
                    .arg(&target)
                    .args([
                        "--releasever=44",
                        "--setopt=install_weak_deps=False",
                        "--setopt=keepcache=False",
                        "-y",
                        "install",
                    ])
                    .args(&items),
            )?;
        }
        System::Fedora => {}
    }
    if boost {
        // Anaconda creates accounts itself. Set a default in the new system
        // only. A saved per-user preference always wins.
        let etc = target.join("etc");
        if fs::canonicalize(&etc)? != etc {
            return Err("Unexpected target configuration directory".into());
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(etc.join("vetrune-power-profile"))?;
        file.write_all(b"auto-boost\n")?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
    }
    if let Some(uuid) = wifi_uuid.as_deref()
        && let Err(error) = transfer_wifi_profile(&target, uuid)
    {
        // Wi-Fi transfer is an optional convenience. Anaconda and the main
        // installation remain successful if the selected profile vanished,
        // SELinux relabeling is unavailable, or the target already differs.
        eprintln!("Vetrune: Wi-Fi profile was not transferred: {error}");
    }
    Ok(())
}
