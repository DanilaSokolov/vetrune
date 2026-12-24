//! Package-manager events describe the current phase, not a combined ETA.
use crate::packages::Distro;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Preparing,
    Download,
    Checking,
    Install,
    Verifying,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing…",
            Self::Download => "Downloading…",
            Self::Checking => "Checking packages…",
            Self::Install => "Installing…",
            Self::Verifying => "Verifying installation…",
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub percent: Option<u8>,
    pub detail: String,
}

impl Progress {
    pub fn phase(phase: Phase) -> Self {
        Self {
            phase,
            ..Self::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Monitor {
    total: Option<usize>,
    current: usize,
}

impl Monitor {
    pub fn read(&mut self, distro: Distro, line: &str) -> Option<Progress> {
        match distro {
            Distro::Debian => apt(line),
            Distro::Arch => self.pacman(line.trim_start_matches(":: ")),
            Distro::Fedora => dnf(line),
            Distro::Unsupported => None,
        }
    }

    // pacman uses line-oriented messages when stdout is a pipe. A package
    // ordinal counts operations, not bytes or a percentage of elapsed time.
    fn pacman(&mut self, line: &str) -> Option<Progress> {
        if let Some(list) = line
            .strip_prefix("Packages (")
            .or_else(|| line.strip_prefix("Package ("))
        {
            self.total = list.split_once(')')?.0.parse().ok();
            return None;
        }
        if line.starts_with("Retrieving packages")
            || line.starts_with("downloading ")
            || line.ends_with(" downloading...")
        {
            return Some(Progress::phase(Phase::Download));
        }
        if line.starts_with("checking keys")
            || line.starts_with("checking package integrity")
            || line.starts_with("loading package files")
            || line.starts_with("checking for file conflicts")
            || line.starts_with("checking available disk space")
        {
            return Some(Progress::phase(Phase::Checking));
        }
        if line.starts_with("Processing package changes") {
            return Some(Progress::phase(Phase::Install));
        }
        for action in ["installing ", "upgrading ", "reinstalling ", "downgrading "] {
            if let Some(target) = line.strip_prefix(action) {
                self.current += 1;
                let target = target
                    .trim_end_matches("...")
                    .chars()
                    .take(128)
                    .collect::<String>();
                let detail = match self.total {
                    Some(n) if n >= self.current => format!("{}/{} · {}", self.current, n, target),
                    _ => target,
                };
                return Some(Progress {
                    detail,
                    ..Progress::phase(Phase::Install)
                });
            }
        }
        if line.starts_with("Running post-transaction hooks") {
            return Some(Progress::phase(Phase::Verifying));
        }
        None
    }
}

// DNF writes human-readable progress to stdout when attached to the PTY/pipe.
// Keep this deliberately tolerant across DNF4 and DNF5 translations: the
// transaction remains authoritative, while these events only drive the UI.
fn dnf(line: &str) -> Option<Progress> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    if line.eq_ignore_ascii_case("complete!") || line.starts_with("Complete!") {
        return Some(Progress::phase(Phase::Verifying));
    }
    let lower = line.to_ascii_lowercase();
    if lower.contains("download") || lower.contains("downloading") {
        return Some(Progress {
            phase: Phase::Download,
            percent: percentage(line),
            detail: detail(line),
        });
    }
    if lower.contains("installing")
        || lower.contains("upgrading")
        || lower.contains("reinstalling")
        || lower.contains("removing")
    {
        return Some(Progress {
            phase: Phase::Install,
            percent: percentage(line),
            detail: detail(line),
        });
    }
    if lower.contains("check") || lower.contains("verif") {
        return Some(Progress {
            phase: Phase::Checking,
            percent: percentage(line),
            detail: detail(line),
        });
    }
    percentage(line).map(|percent| Progress {
        phase: Phase::Download,
        percent: Some(percent),
        detail: detail(line),
    })
}

fn percentage(line: &str) -> Option<u8> {
    line.split_whitespace().find_map(|word| {
        let number = word.strip_suffix('%')?.parse::<u8>().ok()?;
        (number <= 100).then_some(number)
    })
}

fn detail(line: &str) -> String {
    line.trim_matches([' ', '\r', '\n', '|', '-', '='])
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect()
}

// APT::Status-Fd emits kind:target:percent:message. The target can have
// an architecture suffix, and the human-readable message can contain colons.
fn apt(line: &str) -> Option<Progress> {
    let (tag, rest) = line.split_once(':')?;
    let phase = match tag {
        "dlstatus" => Phase::Download,
        "pmstatus" => Phase::Install,
        _ => return None,
    };
    let (target, rest) = rest.split_once(':')?;
    let (field, message) = rest.split_once(':')?;
    let (percentage, message) = if phase == Phase::Install && field.parse::<f32>().is_err() {
        message.split_once(':')?
    } else {
        (field, message)
    };
    let percent = percentage.parse::<f32>().ok()?;
    if !(0.0..=100.0).contains(&percent) {
        return None;
    }
    let detail = if phase == Phase::Download {
        message
            .strip_prefix("Retrieving file ")
            .and_then(|s| s.split_once(" of "))
            .and_then(|(i, n)| Some((i.parse::<usize>().ok()?, n.parse::<usize>().ok()?)))
            .filter(|&(i, n)| i > 0 && i <= n)
            .map(|(i, n)| format!("{i}/{n}"))
            .unwrap_or_default()
    } else if target != "dpkg-exec" && target.len() <= 128 && !target.chars().any(char::is_control)
    {
        target.to_owned()
    } else {
        String::new()
    };
    Some(Progress {
        phase,
        percent: Some(percent as u8),
        detail,
    })
}
