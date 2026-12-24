//! Read-only package metadata backends for the guest distribution.
//!
//! The public functions are blocking by design: callers should invoke them from
//! their worker thread. No command is passed through a shell, and none of the
//! backends can install, update, or remove a package.

mod appstream;
pub(crate) mod catalog;
pub(crate) mod popular;
pub(crate) mod updates;

use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    path::Path,
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_RESULTS: usize = 100;
const MAX_AUR_RESULTS: usize = 30;
const MAX_QUERY_CHARS: usize = 256;
const MAX_PACKAGE_NAME_CHARS: usize = 128;
const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const LOCAL_TIMEOUT: Duration = Duration::from_secs(8);
const DNF_TIMEOUT: Duration = Duration::from_secs(30);
const AUR_TIMEOUT: Duration = Duration::from_secs(12);

const E_UNSUPPORTED: &str = "Package search is not supported on this distribution";
const E_INVALID_QUERY: &str = "Invalid package search query";
const E_QUERY_TOO_LONG: &str = "Package search query is too long";
const E_COMMAND_UNAVAILABLE: &str = "Package manager is unavailable";
const E_COMMAND_TIMEOUT: &str = "Package manager timed out";
const E_SEARCH_FAILED: &str = "Package search failed";
const E_INSTALLED_FAILED: &str = "Installed package state is unavailable";
const E_AUR_REQUIRES_ARCH: &str = "AUR search is available only on Arch";
const E_AUR_QUERY_SHORT: &str = "AUR search requires at least two characters";
const E_AUR_FAILED: &str = "AUR search is unavailable";
const E_AUR_RESPONSE: &str = "AUR returned an invalid response";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Distro {
    Arch,
    Debian,
    Fedora,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub source: String,
    pub installed: bool,
}

/// Detect only the distributions for which this backend has a native reader.
pub fn detect() -> Distro {
    let release = fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    let id = release.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "ID").then(|| value.trim().trim_matches(['"', '\'']))
    });
    match id {
        Some("arch" | "archarm") => Distro::Arch,
        Some("debian") => Distro::Debian,
        Some("fedora") => Distro::Fedora,
        _ => Distro::Unsupported,
    }
}

/// Select the DNF executable available on the host. Fedora currently ships
/// both the DNF 4 compatibility binary and DNF5, depending on the release.
/// Returning a fixed, trusted path keeps every caller shell-free.
pub(crate) fn dnf_program() -> Option<&'static str> {
    ["/usr/bin/dnf5", "/usr/bin/dnf"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
}

/// Search installed/repository metadata. Run this blocking function from a
/// worker thread when called by the GUI.
pub fn search(distro: Distro, query: &str, aur: bool) -> (Vec<Package>, Vec<String>) {
    let mut errors = Vec::new();
    let Some(query) = checked_query(query, &mut errors) else {
        return (Vec::new(), errors);
    };

    let mut packages = match distro {
        Distro::Arch => arch_search(&query, &mut errors),
        Distro::Debian => debian_search(&query, &mut errors),
        Distro::Fedora => fedora_search(&query, &mut errors),
        Distro::Unsupported => {
            add_error(&mut errors, E_UNSUPPORTED);
            Vec::new()
        }
    };

    packages.truncate(MAX_RESULTS);
    if aur {
        if distro == Distro::Arch {
            let mut aur_packages = aur_search(&query, &mut errors);
            aur_packages.truncate(MAX_AUR_RESULTS);
            packages.extend(aur_packages);
            let q = query.to_lowercase();
            packages.sort_by_key(|p| rank(&p.name, &q));
        } else if distro != Distro::Unsupported {
            add_error(&mut errors, E_AUR_REQUIRES_ARCH);
        }
    }
    (packages, errors)
}

/// Load a category from one batched local metadata query.
///
/// Missing names are intentionally ignored. The input is expected to come
/// from a static UI list; it is still validated before becoming an argument.
/// Never consults AUR. DNF may refresh metadata for enabled repositories.
pub fn category(distro: Distro, names: &[&str]) -> (Vec<Package>, Vec<String>) {
    let mut errors = Vec::new();
    let names = unique_names(names, &mut errors);
    if names.is_empty() {
        return (Vec::new(), errors);
    }

    match distro {
        Distro::Arch => arch_category(&names, &mut errors),
        Distro::Debian => debian_category(&names, &mut errors),
        Distro::Fedora => fedora_category(&names, &mut errors),
        Distro::Unsupported => {
            add_error(&mut errors, E_UNSUPPORTED);
            (Vec::new(), errors)
        }
    }
}

fn checked_query(query: &str, errors: &mut Vec<String>) -> Option<String> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    if query.chars().any(char::is_control) {
        add_error(errors, E_INVALID_QUERY);
        return None;
    }
    if query.chars().count() > MAX_QUERY_CHARS {
        add_error(errors, E_QUERY_TOO_LONG);
        return None;
    }
    Some(query.to_owned())
}

fn unique_names(names: &[&str], errors: &mut Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut valid = Vec::new();
    for name in names {
        if !valid_package_name(name) {
            add_error(errors, E_INVALID_QUERY);
            continue;
        }
        if seen.insert(*name) {
            valid.push((*name).to_owned());
        }
    }
    valid
}

fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_PACKAGE_NAME_CHARS
        && !name.starts_with('-')
        && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn add_error(errors: &mut Vec<String>, key: &str) {
    if !errors.iter().any(|old| old == key) {
        errors.push(key.to_owned());
    }
}

#[derive(Debug)]
struct CommandOutput {
    status: Option<ExitStatus>,
    stdout: Vec<u8>,
    timed_out: bool,
}

fn run_command(program: &str, args: &[String], timeout: Duration) -> io::Result<CommandOutput> {
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = thread::spawn(move || read_limited(stdout));
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    };
    let stdout = reader.join().unwrap_or_else(|_| Ok(Vec::new()))?;
    Ok(CommandOutput {
        status,
        stdout,
        timed_out,
    })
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
                "command output too large",
            ));
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}

fn command_text(
    program: &str,
    args: &[String],
    timeout: Duration,
    errors: &mut Vec<String>,
    unavailable_key: &str,
    timeout_key: &str,
) -> Option<CommandOutput> {
    match run_command(program, args, timeout) {
        Ok(output) if output.timed_out => {
            add_error(errors, timeout_key);
            None
        }
        Ok(output) => Some(output),
        Err(_) => {
            add_error(errors, unavailable_key);
            None
        }
    }
}

fn rank(name: &str, q: &str) -> (bool, bool, usize) {
    (name != q, !name.starts_with(q), name.len())
}

fn fedora_search(query: &str, errors: &mut Vec<String>) -> Vec<Package> {
    let Some(program) = dnf_program() else {
        add_error(errors, E_COMMAND_UNAVAILABLE);
        return Vec::new();
    };
    let Some(pattern) = fedora_query_pattern(query, errors) else {
        return Vec::new();
    };
    let args = vec![
        "-q".to_owned(),
        "repoquery".to_owned(),
        "--available".to_owned(),
        "--latest-limit=1".to_owned(),
        "--queryformat".to_owned(),
        "%{name}|%{evr}|%{summary}\\n".to_owned(),
        "--".to_owned(),
        pattern,
    ];
    let Some(output) = command_text(
        program,
        &args,
        DNF_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        return Vec::new();
    };
    if !output.status.is_some_and(|status| status.success()) {
        add_error(errors, E_SEARCH_FAILED);
        return Vec::new();
    }
    let mut packages = fedora_rows(&output.stdout, errors);
    let q = query.to_lowercase();
    packages.sort_by_key(|p| rank(&p.name.to_lowercase(), &q));
    packages.dedup_by(|a, b| a.name == b.name);
    let installed = rpm_installed(errors);
    for package in &mut packages {
        package.installed = installed.contains(&package.name);
    }
    packages.truncate(MAX_RESULTS);
    packages
}

fn fedora_category(names: &[String], errors: &mut Vec<String>) -> (Vec<Package>, Vec<String>) {
    let Some(program) = dnf_program() else {
        add_error(errors, E_COMMAND_UNAVAILABLE);
        return (Vec::new(), errors.clone());
    };
    let mut args = vec![
        "-q".to_owned(),
        "repoquery".to_owned(),
        "--available".to_owned(),
        "--latest-limit=1".to_owned(),
        "--queryformat".to_owned(),
        "%{name}|%{evr}|%{summary}\\n".to_owned(),
        "--".to_owned(),
    ];
    args.extend(names.iter().cloned());
    let Some(output) = command_text(
        program,
        &args,
        DNF_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        return (Vec::new(), errors.clone());
    };
    if !output.status.is_some_and(|status| status.success()) {
        add_error(errors, E_SEARCH_FAILED);
        return (Vec::new(), errors.clone());
    }
    let installed = rpm_installed(errors);
    let wanted = names.iter().collect::<HashSet<_>>();
    let mut packages = fedora_rows(&output.stdout, errors)
        .into_iter()
        .filter(|package| wanted.contains(&package.name))
        .collect::<Vec<_>>();
    for package in &mut packages {
        package.installed = installed.contains(&package.name);
    }
    packages.sort_by_key(|p| names.iter().position(|name| name == &p.name));
    packages.truncate(MAX_RESULTS);
    (packages, errors.clone())
}

fn fedora_rows(bytes: &[u8], errors: &mut Vec<String>) -> Vec<Package> {
    let mut packages = Vec::new();
    let mut seen = HashSet::new();
    for line in String::from_utf8_lossy(bytes)
        .split("\\n")
        .flat_map(str::lines)
    {
        let mut fields = line.splitn(3, '|');
        let Some(name) = fields.next().map(str::trim) else {
            continue;
        };
        if !valid_fedora_package_name(name) || !seen.insert(name.to_owned()) {
            continue;
        }
        let version = fields.next().map(str::trim).unwrap_or_default();
        let summary = fields.next().map(str::trim).unwrap_or_default();
        if version.len() > MAX_PACKAGE_NAME_CHARS * 2 || summary.chars().any(char::is_control) {
            add_error(errors, E_SEARCH_FAILED);
            continue;
        }
        packages.push(Package {
            name: name.to_owned(),
            version: version.to_owned(),
            summary: summary.chars().take(512).collect(),
            source: "DNF".to_owned(),
            installed: false,
        });
    }
    packages
}

pub(crate) fn valid_fedora_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PACKAGE_NAME_CHARS
        && !name.ends_with(".rpm")
        && !name.contains("..")
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+-._".contains(&byte))
}

fn fedora_query_pattern(query: &str, errors: &mut Vec<String>) -> Option<String> {
    if query.is_empty()
        || !query
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+-._".contains(&byte))
    {
        add_error(errors, E_INVALID_QUERY);
        return None;
    }
    Some(format!("*{query}*"))
}

fn debian_search(query: &str, errors: &mut Vec<String>) -> Vec<Package> {
    let literal = regex_literal(query);
    let args = vec![
        "--names-only".to_owned(),
        "search".to_owned(),
        "--".to_owned(),
        literal,
    ];
    let Some(output) = command_text(
        "apt-cache",
        &args,
        LOCAL_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        return Vec::new();
    };
    if !output.status.is_some_and(|status| status.success()) && output.stdout.is_empty() {
        add_error(errors, E_SEARCH_FAILED);
        return Vec::new();
    }
    let mut fallback = HashMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((name, summary)) = line.trim().split_once(" - ") else {
            continue;
        };
        if valid_package_name(name) {
            fallback
                .entry(name.to_owned())
                .or_insert_with(|| summary.trim().to_owned());
        }
    }
    if fallback.is_empty() {
        return Vec::new();
    }
    let q = query.to_lowercase();
    let mut names = fallback.keys().cloned().collect::<Vec<_>>();
    names.sort_unstable_by(|a, b| rank(a, &q).cmp(&rank(b, &q)).then_with(|| a.cmp(b)));
    names.truncate(MAX_RESULTS);
    debian_metadata(&names, &fallback, errors)
}

fn debian_category(names: &[String], errors: &mut Vec<String>) -> (Vec<Package>, Vec<String>) {
    let packages = debian_metadata(names, &HashMap::new(), errors);
    (packages, errors.clone())
}

fn debian_metadata(
    names: &[String],
    fallback: &HashMap<String, String>,
    errors: &mut Vec<String>,
) -> Vec<Package> {
    let mut args = vec![
        "--no-all-versions".to_owned(),
        "show".to_owned(),
        "--".to_owned(),
    ];
    args.extend(names.iter().cloned());
    let Some(output) = command_text(
        "apt-cache",
        &args,
        LOCAL_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        return Vec::new();
    };
    let mut packages = Vec::new();
    let installed = dpkg_installed(names, errors);
    for fields in apt_stanzas(&output.stdout) {
        // APT can also return installed-only entries from dpkg's status file.
        if fallback.is_empty() && !fields.contains_key("Filename") {
            continue;
        }
        let Some(name) = fields.get("Package").cloned() else {
            continue;
        };
        if !names.iter().any(|wanted| wanted == &name) {
            continue;
        }
        let version = fields.get("Version").cloned().unwrap_or_default();
        let summary = fields
            .get("Description")
            .and_then(|value| value.lines().next())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .or_else(|| fallback.get(&name).cloned())
            .unwrap_or_default();
        packages.push(Package {
            name: name.clone(),
            version,
            summary,
            source: "APT".to_owned(),
            installed: installed.contains(&name),
        });
        if packages.len() >= MAX_RESULTS {
            break;
        }
    }
    packages
}

fn dpkg_installed(names: &[String], errors: &mut Vec<String>) -> HashSet<String> {
    let mut args = vec![
        "-W".to_owned(),
        "-f=${binary:Package}\t${Version}\t${Status}\n".to_owned(),
        "--".to_owned(),
    ];
    args.extend(names.iter().cloned());
    let Some(output) = command_text(
        "dpkg-query",
        &args,
        LOCAL_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        add_error(errors, E_INSTALLED_FAILED);
        return HashSet::new();
    };
    let mut installed = HashSet::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut columns = line.split('\t');
        let Some(name) = columns.next() else { continue };
        let _version = columns.next();
        if columns
            .next()
            .is_some_and(|status| status == "install ok installed")
        {
            installed.insert(name.to_owned());
            installed.insert(
                name.split_once(':')
                    .map_or(name, |(base, _)| base)
                    .to_owned(),
            );
        }
    }
    installed
}

fn rpm_installed(errors: &mut Vec<String>) -> HashSet<String> {
    let args = vec!["-qa".to_owned(), "--qf".to_owned(), "%{NAME}\\n".to_owned()];
    let Some(output) = command_text(
        "/usr/bin/rpm",
        &args,
        LOCAL_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        add_error(errors, E_INSTALLED_FAILED);
        return HashSet::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .split("\\n")
        .flat_map(str::lines)
        .map(str::trim)
        .filter(|name| valid_fedora_package_name(name))
        .map(str::to_owned)
        .collect()
}

fn apt_stanzas(bytes: &[u8]) -> Vec<HashMap<String, String>> {
    let text = String::from_utf8_lossy(bytes);
    let mut all = Vec::new();
    let mut fields = HashMap::new();
    let mut description = None;
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if !fields.is_empty() {
                if let Some(value) = description.take() {
                    fields.insert("Description".to_owned(), value);
                }
                all.push(fields);
                fields = HashMap::new();
            }
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim_start();
            if key == "Description" {
                description = Some(value.to_owned());
            } else {
                fields.insert(key.to_owned(), value.to_owned());
            }
        } else if line.starts_with(' ')
            && description.is_some()
            && let Some(value) = description.as_mut()
        {
            value.push('\n');
            value.push_str(line.trim());
        }
    }
    all
}

fn arch_search(query: &str, errors: &mut Vec<String>) -> Vec<Package> {
    let args = vec!["-Ss".to_owned(), "--".to_owned(), regex_literal(query)];
    let Some(output) = command_text(
        "pacman",
        &args,
        LOCAL_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        return Vec::new();
    };
    if !output.status.is_some_and(|status| status.success()) && output.stdout.is_empty() {
        return Vec::new();
    }
    let mut packages = parse_pacman_search(&output.stdout);
    let q = query.to_lowercase();
    packages.sort_by_key(|p| rank(&p.name, &q));
    let installed = pacman_installed(errors);
    for package in &mut packages {
        package.installed = installed.contains(&package.name);
    }
    packages.truncate(MAX_RESULTS);
    packages
}

fn arch_category(names: &[String], errors: &mut Vec<String>) -> (Vec<Package>, Vec<String>) {
    let mut args = vec!["-Si".to_owned(), "--".to_owned()];
    args.extend(names.iter().cloned());
    let Some(output) = command_text(
        "pacman",
        &args,
        LOCAL_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        return (Vec::new(), errors.clone());
    };
    let installed = pacman_installed(errors);
    let wanted = names.iter().collect::<HashSet<_>>();
    let mut packages = Vec::new();
    for fields in pacman_stanzas(&output.stdout) {
        let Some(name) = fields.get("Name").cloned() else {
            continue;
        };
        if !wanted.contains(&name) {
            continue;
        }
        packages.push(Package {
            installed: installed.contains(&name),
            name,
            version: fields.get("Version").cloned().unwrap_or_default(),
            summary: fields.get("Description").cloned().unwrap_or_default(),
            source: fields
                .get("Repository")
                .cloned()
                .unwrap_or_else(|| "pacman".to_owned()),
        });
        if packages.len() >= MAX_RESULTS {
            break;
        }
    }
    (packages, errors.clone())
}

fn pacman_installed(errors: &mut Vec<String>) -> HashSet<String> {
    let args = vec!["-Q".to_owned()];
    let Some(output) = command_text(
        "pacman",
        &args,
        LOCAL_TIMEOUT,
        errors,
        E_COMMAND_UNAVAILABLE,
        E_COMMAND_TIMEOUT,
    ) else {
        add_error(errors, E_INSTALLED_FAILED);
        return HashSet::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn parse_pacman_search(bytes: &[u8]) -> Vec<Package> {
    let mut packages = Vec::new();
    let mut seen = HashSet::new();
    let mut current: Option<Package> = None;
    for line in String::from_utf8_lossy(bytes).lines() {
        if line.chars().next().is_some_and(char::is_whitespace) {
            if let Some(package) = current.as_mut()
                && package.summary.is_empty()
            {
                package.summary = line.trim().to_owned();
            }
            continue;
        }
        if let Some(package) = current.take()
            && seen.insert((package.source.clone(), package.name.clone()))
        {
            packages.push(package);
        }
        let Some((source, rest)) = line.split_once('/') else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let Some(version) = parts.next() else {
            continue;
        };
        if !valid_package_name(name) {
            continue;
        }
        current = Some(Package {
            name: name.to_owned(),
            version: version.to_owned(),
            summary: String::new(),
            source: source.to_owned(),
            installed: false,
        });
    }
    if let Some(package) = current
        && seen.insert((package.source.clone(), package.name.clone()))
    {
        packages.push(package);
    }
    packages
}

fn pacman_stanzas(bytes: &[u8]) -> Vec<HashMap<String, String>> {
    let mut all = Vec::new();
    let mut fields = HashMap::new();
    for line in String::from_utf8_lossy(bytes)
        .lines()
        .chain(std::iter::once(""))
    {
        if line.trim().is_empty() {
            if !fields.is_empty() {
                all.push(fields);
                fields = HashMap::new();
            }
        } else if let Some((key, value)) = line.split_once(':') {
            fields.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    all
}

fn aur_search(query: &str, errors: &mut Vec<String>) -> Vec<Package> {
    if query.chars().count() < 2 {
        add_error(errors, E_AUR_QUERY_SHORT);
        return Vec::new();
    }
    let url = format!(
        "https://aur.archlinux.org/rpc/v5/search/{}?by=name-desc",
        percent_encode(query)
    );
    let args = vec![
        "--disable".to_owned(),
        "--connect-timeout".to_owned(),
        "5".to_owned(),
        "--max-time".to_owned(),
        "10".to_owned(),
        "--fail".to_owned(),
        "--silent".to_owned(),
        "--show-error".to_owned(),
        "--path-as-is".to_owned(),
        "--user-agent".to_owned(),
        "vetrune-desktop/0.1".to_owned(),
        "--".to_owned(),
        url,
    ];
    let Some(output) = command_text(
        "curl",
        &args,
        AUR_TIMEOUT,
        errors,
        E_AUR_FAILED,
        E_AUR_FAILED,
    ) else {
        return Vec::new();
    };
    if !output.status.is_some_and(|status| status.success()) {
        add_error(errors, E_AUR_FAILED);
        return Vec::new();
    }
    let Ok(value) = serde_json::from_slice::<Value>(&output.stdout) else {
        add_error(errors, E_AUR_RESPONSE);
        return Vec::new();
    };
    if value["version"].as_u64() != Some(5) || value["type"].as_str() != Some("search") {
        add_error(errors, E_AUR_RESPONSE);
        return Vec::new();
    }
    let Some(results) = value["results"].as_array() else {
        add_error(errors, E_AUR_RESPONSE);
        return Vec::new();
    };
    let installed = pacman_installed(errors);
    let mut hits = results
        .iter()
        .filter_map(|item| {
            Some(Package {
                name: item["Name"].as_str()?.to_owned(),
                version: item["Version"].as_str().unwrap_or_default().to_owned(),
                summary: item["Description"].as_str().unwrap_or_default().to_owned(),
                source: "AUR".to_owned(),
                installed: installed.contains(item["Name"].as_str()?),
            })
        })
        .collect::<Vec<_>>();
    let q = query.to_lowercase();
    hits.sort_by_key(|p| rank(&p.name, &q));
    hits.truncate(MAX_AUR_RESULTS);
    hits
}

fn regex_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if "\\.^$|()[]{}*+?".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(*byte as char);
        } else {
            encoded.push('%');
            encoded.push(hex(byte >> 4));
            encoded.push(hex(byte & 0x0f));
        }
    }
    encoded
}

fn hex(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        _ => (b'A' + nibble - 10) as char,
    }
}

/// Re-read the local package database after the transaction has exited.
pub fn is_installed(distro: Distro, name: &str) -> bool {
    let mut errors = Vec::new();
    match distro {
        Distro::Debian => dpkg_installed(&[name.to_owned()], &mut errors).contains(name),
        Distro::Arch => pacman_installed(&mut errors).contains(name),
        Distro::Fedora => rpm_installed(&mut errors).contains(name),
        Distro::Unsupported => false,
    }
}
