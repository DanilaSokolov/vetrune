//! The statistics feeds supply order only. Package names are drawn from the
//! app catalog, and APT/pacman (or the live ISO index) resolves every result.
use super::{Distro, catalog::GROUPS, run_command};
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::{
    collections::HashSet,
    env, fs,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    time::Duration,
};

const TTL: Duration = Duration::from_secs(24 * 3600);
const PKGSTATS: &str = "https://pkgstats.archlinux.de/api/packages?limit=5000";
const POPCON: &str = "https://popcon.debian.org/by_vote.gz";

#[derive(Clone, PartialEq, Eq)]
pub struct Ranking {
    pub names: Vec<String>,
    pub ranked: bool,
}

fn candidates() -> Vec<&'static str> {
    // Interleave categories so the offline page does not consist solely of browsers.
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for i in 0..GROUPS.iter().map(|g| g.2.len()).max().unwrap_or(0) {
        for (_, _, group) in &GROUPS[1..] {
            if let Some(&name) = group.get(i)
                && !matches!(
                    name,
                    "python"
                        | "python3"
                        | "nodejs"
                        | "gcc"
                        | "gdb"
                        | "cmake"
                        | "rust"
                        | "rustc"
                        | "cargo"
                        | "ffmpeg"
                )
                && seen.insert(name)
            {
                names.push(name);
            }
        }
    }
    names
}

fn cache_path(distro: Distro) -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".cache"))
        })?;
    let file = match distro {
        Distro::Arch => "arch-v1.json",
        Distro::Debian => "debian-v1.json",
        Distro::Fedora => "fedora-v1.json",
        Distro::Unsupported => return None,
    };
    Some(base.join("vetrune/popular").join(file))
}

fn cached(path: &std::path::Path) -> Option<(Vec<String>, bool)> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let names: Vec<String> = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let mut seen = HashSet::new();
    if names.len() < 5
        || names.len() > 256
        || !names
            .iter()
            .all(|p| super::appstream::valid_name(p) && seen.insert(p))
    {
        return None;
    }
    let fresh = meta.modified().ok()?.elapsed().is_ok_and(|age| age < TTL);
    Some((names, fresh))
}

#[derive(Deserialize)]
struct Stats {
    #[serde(rename = "packagePopularities")]
    packages: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    name: String,
    popularity: f64,
}

fn download(distro: Distro, apps: &[&str]) -> Option<Vec<String>> {
    let url = match distro {
        Distro::Arch => PKGSTATS,
        Distro::Debian => POPCON,
        // Fedora has no stable, distribution-wide popularity feed. The
        // curated catalog remains available offline instead of pretending
        // that a Debian or Arch ranking applies to Fedora.
        Distro::Fedora => return None,
        Distro::Unsupported => return None,
    };
    let args = [
        "--disable",
        "--silent",
        "--fail",
        "--proto",
        "=https",
        "--connect-timeout",
        "4",
        "--max-time",
        "14",
        "--max-filesize",
        "8388608",
        "--user-agent",
        "vetrune-desktop/0.1",
        "--",
        url,
    ]
    .map(str::to_owned);
    let response = run_command("curl", &args, Duration::from_secs(16)).ok()?;
    if response.timed_out || !response.status?.success() {
        return None;
    }
    let desktop = super::appstream::desktop_packages(distro);
    // Minimal live systems may have no AppStream data.
    let mut wanted: HashSet<_> = if desktop.is_empty() {
        apps.iter().copied().collect()
    } else {
        desktop.iter().map(String::as_str).collect()
    };
    let mut names = Vec::new();
    if distro == Distro::Arch {
        let mut items = serde_json::from_slice::<Stats>(&response.stdout)
            .ok()?
            .packages;
        items.sort_by(|a, b| b.popularity.total_cmp(&a.popularity));
        for entry in items {
            if (0.0..=100.0).contains(&entry.popularity) && wanted.remove(entry.name.as_str()) {
                names.push(entry.name);
            }
        }
    } else {
        // Popcon's by_vote report is ordered by regular usage. Read to EOF
        // to verify gzip integrity before replacing a previously good cache.
        let mut data = GzDecoder::new(&response.stdout[..]).take(32 * 1024 * 1024);
        for line in BufReader::new(&mut data).split(b'\n') {
            let line = line.ok()?;
            let mut fields = line
                .split(|c| c.is_ascii_whitespace())
                .filter(|s| !s.is_empty());
            let Some(rank) = fields.next() else {
                continue;
            };
            if !rank.iter().all(u8::is_ascii_digit) {
                continue;
            }
            let name = std::str::from_utf8(fields.next()?).ok()?;
            let votes = std::str::from_utf8(fields.nth(1)?)
                .ok()?
                .parse::<u64>()
                .ok()?;
            if votes > 0 && wanted.remove(name) {
                names.push(name.to_owned());
            }
        }
        if data.limit() == 0 {
            return None;
        }
    }
    names.truncate(256);
    (names.len() >= 5).then_some(names)
}

/// Blocking. Read the local snapshot first on a worker, then refresh if requested.
pub fn load(distro: Distro, online: bool) -> Ranking {
    let apps = candidates();
    let path = cache_path(distro);
    let previous = path.as_deref().and_then(cached);
    if online
        && !previous.as_ref().is_some_and(|(_, fresh)| *fresh)
        && let Some(names) = download(distro, &apps)
    {
        if let Some(path) = path
            && let Some(dir) = path.parent()
            && fs::create_dir_all(dir).is_ok()
            && let Ok(data) = serde_json::to_vec(&names)
        {
            let _ = crate::preferences::replace_file(&path, &data);
        }
        return Ranking {
            names,
            ranked: true,
        };
    }
    if let Some((names, _)) = previous {
        return Ranking {
            names,
            ranked: true,
        };
    }
    Ranking {
        names: apps.into_iter().map(String::from).collect(),
        ranked: false,
    }
}
