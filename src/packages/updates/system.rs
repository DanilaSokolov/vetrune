//! Distribution-specific, read-only package plans. No user input, package
//! names or repository URLs are ever passed to a privileged command.
use super::{ERROR, Group, Update};
use crate::packages::{self, Distro};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::OnceLock,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Pacman,
    Apt,
    Dnf,
}

pub fn backend() -> Option<Backend> {
    static PLATFORM: OnceLock<Option<Backend>> = OnceLock::new();
    *PLATFORM.get_or_init(|| match packages::detect() {
        Distro::Arch => Some(Backend::Pacman),
        Distro::Debian => Some(Backend::Apt),
        Distro::Unsupported => {
            let fedora = std::fs::read_to_string("/etc/os-release")
                .unwrap_or_default()
                .lines()
                .any(|line| {
                    line.strip_prefix("ID=")
                        .is_some_and(|id| id.trim_matches(['"', '\'']) == "fedora")
                });
            fedora.then_some(Backend::Dnf)
        }
    })
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pacman => "Arch Linux · pacman",
            Self::Apt => "Debian · APT",
            Self::Dnf => "Fedora · DNF5",
        }
    }
    pub fn file(self) -> &'static str {
        match self {
            Self::Pacman => "arch.json",
            Self::Apt => "debian.json",
            Self::Dnf => "fedora.json",
        }
    }

    pub fn transaction(self, refresh: bool) -> Option<[&'static str; 2]> {
        match (self, refresh) {
            (Self::Pacman, false) => Some(["/usr/bin/pacman", "-Syu"]),
            (Self::Apt, false) => Some(["/usr/bin/apt-get", "upgrade"]),
            (Self::Apt, true) => Some(["/usr/bin/apt-get", "update"]),
            (Self::Dnf, false) => Some(["/usr/bin/dnf5", "upgrade"]),
            _ => None,
        }
    }
}

fn output(program: &str, args: &[&str]) -> Result<String, &'static str> {
    let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let result = packages::run_command(program, &args, Duration::from_secs(180))
        .map_err(|_| "Package manager is unavailable")?;
    if result.timed_out {
        return Err("updates.timeout");
    }
    if !result.status.is_some_and(|s| s.success()) {
        return Err(ERROR);
    }
    String::from_utf8(result.stdout).map_err(|_| "updates.invalid_response")
}

fn update(name: &str, old: &str, new: &str) -> Update {
    let group = if name.starts_with("linux-image-")
        || name.starts_with("linux-headers-")
        || name == "kernel"
        || name.starts_with("kernel-")
    {
        Group::Kernel
    } else if name.starts_with("firmware-") || name.ends_with("-firmware") {
        Group::Firmware
    } else if name.starts_with("libnvidia") || name.starts_with("xserver-xorg-video-") {
        Group::Driver
    } else {
        Group::for_package(name, &BTreeSet::new())
    };
    Update {
        name: name.into(),
        old: old.into(),
        new: new.into(),
        group,
        summary: String::new(),
    }
}

pub(super) fn plan(backend: Backend) -> Result<Vec<Update>, &'static str> {
    let mut rows = vec![];
    match backend {
        Backend::Apt => {
            // Never claim a clean system if the APT index has not been downloaded.
            if !std::fs::read_dir("/var/lib/apt/lists").is_ok_and(|files| {
                files
                    .flatten()
                    .any(|f| f.file_name().to_string_lossy().contains("_Packages"))
            }) {
                return Err("updates.apt.empty");
            }
            let text = output("/usr/bin/apt-get", &["-s", "upgrade"])?;
            for line in text.lines().filter_map(|l| l.strip_prefix("Inst ")) {
                let mut fields = line.split_whitespace();
                let name = fields.next().ok_or(ERROR)?;
                let old = fields.next().ok_or(ERROR)?.trim_matches(['[', ']']);
                let new = fields
                    .next()
                    .and_then(|s| s.strip_prefix('('))
                    .ok_or(ERROR)?;
                rows.push(update(name, old, new));
            }
        }
        Backend::Dnf => {
            let installed = output(
                "/usr/bin/rpm",
                &["-qa", "--qf", "%{NAME}.%{ARCH} %{VERSION}-%{RELEASE}\\n"],
            )?;
            let versions: HashMap<_, _> = installed
                .lines()
                .filter_map(|l| l.split_once(' '))
                .collect();
            let text = output(
                "/usr/bin/dnf5",
                &[
                    "--quiet",
                    "--refresh",
                    "repoquery",
                    "--upgrades",
                    "--latest-limit=1",
                    "--queryformat=%{name}.%{arch} %{version}-%{release}\\n",
                ],
            )?;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let (name, new) = line.split_once(' ').ok_or("updates.invalid_response")?;
                let old = versions.get(name).copied().unwrap_or("—");
                let base = name.rsplit_once('.').map_or(name, |(base, _)| base);
                let mut row = update(base, old, new);
                row.name = name.to_owned();
                rows.push(row);
            }
        }
        Backend::Pacman => return Err(ERROR),
    }
    rows.sort_by(|a, b| (a.group, &a.name).cmp(&(b.group, &b.name)));
    Ok(rows)
}

pub fn firmware_available() -> bool {
    super::available() && !crate::installer::demo() && Path::new("/usr/bin/fwupdmgr").is_file()
}
