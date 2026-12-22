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
#[derive(Clone, Copy, PartialEq)]
pub(super) enum System {
    Fedora,
}
impl System {
    fn detect() -> Option<Self> {
        let release = fs::read_to_string("/etc/os-release").ok()?;
        let id = release
            .lines()
            .find_map(|s| s.strip_prefix("ID="))?
            .trim_matches('"');
        let system = match id {
            "fedora"
                if (Path::new("/run/initramfs/live").is_dir()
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
            Self::Fedora => "Fedora 44",
        }
    }
    pub(super) fn engine(self) -> &'static str {
        match self {
            Self::Fedora => "Anaconda",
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
    pub(super) fn launch(self, ru: bool, items: &[String], boost: bool) -> Result<(), String> {
        if Self::detect() != Some(self) {
            return Err(tr("The Live medium is unavailable.").into());
        }
        let uid = self.user()?;
        if unsafe { libc::geteuid() } != uid {
            return Err(tr("The installer must run in the Live user session.").into());
        }
        let dest = plan_file(uid);
        let mut file = OpenOptions::new()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(&dest)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(&(items, boost)).map_err(std::io::Error::other)?)?;
            file.sync_all()?;
            Command::new(self.command())
                .env("LANGUAGE", if ru { "ru:en" } else { "en" })
                .env("LANG", if ru { "ru_RU.UTF-8" } else { "en_US.UTF-8" })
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

fn read_plan(system: System) -> Result<(Vec<String>, bool), Box<dyn std::error::Error>> {
    let uid = system.user()?;
    let path = plan_file(uid);
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        // The native desktop entry also supports an unmodified installation.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), false)),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o077 != 0 || meta.len() > 16384 {
        return Err("Invalid Live selection file".into());
    }
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Plan {
        WithPower(Vec<String>, bool),
        Legacy(Vec<String>),
    }
    let (packages, boost) = match serde_json::from_reader(file.take(16385))? {
        Plan::WithPower(items, boost) => (items, boost),
        Plan::Legacy(items) => (items, false),
    };
    if !super::valid_packages(&packages) {
        return Err("Invalid package selection".into());
    }
    Ok((packages, boost))
}

fn checked(command: &mut Command) -> Result<(), Box<dyn std::error::Error>> {
    let status = command.current_dir("/").status()?;
    if !status.success() {
        return Err(format!("{}: {status}", command.get_program().to_string_lossy()).into());
    }
    Ok(())
}

pub fn apply() -> Result<(), Box<dyn std::error::Error>> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("Root installer hook required".into());
    }
    let system = System::detect().ok_or("Live media required")?;
    let (items, boost) = read_plan(system)?;
    if items.is_empty() && !boost {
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
            checked(
                Command::new("/usr/bin/dnf")
                    .arg("--installroot")
                    .arg(&target)
                    .args(["--releasever=44", "-y", "install"])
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
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o644)
            .open(etc.join("vetrune-power-profile"))?;
        file.write_all(b"auto-boost\n")?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}
