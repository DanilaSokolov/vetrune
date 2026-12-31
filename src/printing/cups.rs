//! Small CUPS backend used by Vetrune Print.
//!
//! Commands are passed as argument vectors through `device_cmd`; no shell is
//! involved and CUPS credentials or command output are never logged.

use crate::{device_cmd, i18n::tr};
use std::{fs, path::PathBuf};

#[cfg(target_os = "linux")]
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Printer {
    pub name: String,
    pub paused: bool,
    pub default: bool,
    pub status: &'static str,
    current: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Job {
    pub id: String,
    pub owner: String,
    pub size: u64,
    pub status: JobStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JobStatus {
    Held,
    Printing,
    Queued,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub printers: Vec<Printer>,
    pub jobs: Vec<Job>,
}

pub(super) enum Action {
    Refresh,
    Add(String, String),
    Remove(String),
    Default(String),
    Pause(String, bool),
    Cancel(String),
    Hold(String, bool),
    Print(Ticket),
    Discover,
}

pub(super) struct Ticket {
    pub printer: String,
    pub path: PathBuf,
    pub copies: u32,
    pub duplex: bool,
    pub color: bool,
    pub paper: String,
    pub pages: String,
}

pub(super) enum Reply {
    Snapshot(Snapshot),
    Done(String),
    Discovered(Vec<String>),
}

const COMMAND_TIMEOUT: u64 = 20;

fn command(program: &str, args: &[String]) -> Result<String, String> {
    let resolved = resolve_program(program);
    let mut command_args = vec!["LC_ALL=C".to_owned(), "NO_COLOR=1".to_owned(), resolved];
    command_args.extend(args.iter().cloned());
    let refs: Vec<&str> = command_args.iter().map(String::as_str).collect();
    device_cmd::run("env", &refs, None, COMMAND_TIMEOUT).map_err(|error| {
        if command_missing(&error) && error.starts_with("env:") && program != "ippfind" {
            format!("{program} — {}", tr("device.missing"))
        } else if error.contains("Scheduler is not running")
            || error.contains("scheduler is not running")
            || error.contains("Unable to connect to server")
            || error.contains("Bad file descriptor")
        {
            tr("print.cups_offline").to_owned()
        } else {
            error
        }
    })
}

fn command_static(program: &str, args: &[&str]) -> Result<String, String> {
    command(
        program,
        &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
    )
}

fn resolve_program(program: &str) -> String {
    let absolute = PathBuf::from("/usr/sbin").join(program);
    if absolute.is_file() {
        absolute.to_string_lossy().into_owned()
    } else {
        program.to_owned()
    }
}

fn bad_input() -> String {
    tr("cups.invalid_input").to_owned()
}

fn valid_token(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.starts_with('-')
        && !value.chars().any(|c| c.is_control())
        && !value.contains(['\n', '\r'])
}

fn valid_printer(value: &str) -> bool {
    valid_token(value, 127)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn valid_job(value: &str) -> bool {
    let Some((printer, number)) = value.rsplit_once('-') else {
        return false;
    };
    valid_printer(printer)
        && !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && number.parse::<u64>().is_ok()
}

/// Validate CUPS page ranges such as `1,3-5` without accepting shell syntax.
pub(super) fn valid_pages(value: &str) -> bool {
    if value.is_empty() || value.len() > 256 {
        return false;
    }
    for part in value.split(',') {
        if part.is_empty() {
            return false;
        }
        let mut range = part.split('-');
        let Some(first) = range.next() else {
            return false;
        };
        if !positive_page(first) {
            return false;
        }
        if let Some(last) = range.next() {
            if !positive_page(last) || first.parse::<u64>().unwrap() > last.parse::<u64>().unwrap()
            {
                return false;
            }
        }
        if range.next().is_some() {
            return false;
        }
    }
    true
}

fn positive_page(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 9
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u64>().is_ok_and(|number| number > 0)
}

fn valid_uri(value: &str) -> bool {
    if !valid_token(value, 2048)
        || value.chars().any(char::is_whitespace)
        || value.contains(['?', '#'])
    {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let Ok(uri) = Url::parse(value) else {
            return false;
        };
        matches!(uri.scheme(), "ipp" | "ipps")
            && uri.host_str().is_some()
            && uri.username().is_empty()
            && uri.password().is_none()
    }
    #[cfg(not(target_os = "linux"))]
    {
        (value.starts_with("ipp://") || value.starts_with("ipps://")) && value[6..].contains('/')
    }
}

fn valid_path(path: &std::path::Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "pdf" | "jpg" | "jpeg" | "png" | "txt"
                )
            })
}

fn discover_uris(output: &str) -> Vec<String> {
    let mut result = Vec::new();
    for token in output.split_whitespace() {
        let uri = token.trim();
        if valid_uri(uri) && !result.iter().any(|item| item == uri) {
            result.push(uri.to_owned());
            if result.len() == 128 {
                break;
            }
        }
    }
    result
}

fn parse_default(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("system default destination:"))
        .map(str::trim)
        .filter(|name| valid_printer(name))
        .map(str::to_owned)
}

fn parse_printers(text: &str, default: Option<&str>) -> Vec<Printer> {
    let mut result = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("printer ") else {
            continue;
        };
        let Some((name, state)) = rest.split_once(' ') else {
            continue;
        };
        if !valid_printer(name) {
            continue;
        }
        // CUPS prints "now printing <job>." without the usual "is" prefix.
        let state = state.strip_prefix("is ").unwrap_or(state);
        let paused = state.starts_with("disabled");
        let current = state
            .strip_prefix("now printing ")
            .or_else(|| state.strip_prefix("printing "))
            .and_then(|text| text.split_whitespace().next())
            .map(|job| job.trim_end_matches('.').to_owned());
        let status = if paused {
            "cups.status.disabled"
        } else if state.starts_with("idle") {
            "cups.status.idle"
        } else if current.is_some() {
            "cups.status.printing"
        } else {
            "cups.status.ready"
        };
        result.push(Printer {
            current,
            name: name.to_owned(),
            paused,
            default: default.is_some_and(|d| d.eq_ignore_ascii_case(name)),
            status,
        });
    }
    result
}

fn parse_job_header(line: &str) -> Option<Job> {
    if line.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let mut fields = line.split_whitespace();
    let id = fields.next()?;
    let owner = fields.next()?;
    if !valid_job(id) || owner.chars().any(char::is_control) {
        return None;
    }
    let size = fields
        .find_map(|field| field.parse::<u64>().ok())
        .unwrap_or(0);
    Some(Job {
        id: id.to_owned(),
        owner: owner.to_owned(),
        size,
        status: JobStatus::Queued,
    })
}

fn parse_jobs(text: &str, printers: &[Printer]) -> Vec<Job> {
    let mut jobs: Vec<Job> = Vec::new();
    for line in text.lines() {
        if let Some(mut job) = parse_job_header(line) {
            if printers.iter().any(|p| p.current.as_ref() == Some(&job.id)) {
                job.status = JobStatus::Printing;
            }
            jobs.push(job);
        } else if let Some(job) = jobs.last_mut() {
            let detail = line.trim_start();
            if detail
                .strip_prefix("Alerts:")
                .is_some_and(|v| v.contains("job-hold-until"))
            {
                job.status = JobStatus::Held;
            } else if detail.starts_with("State:")
                && detail.to_ascii_lowercase().contains("processing")
            {
                job.status = JobStatus::Printing;
            }
        }
    }
    jobs
}

fn snapshot() -> Result<Snapshot, String> {
    let printers_text = match command_static("lpstat", &["-p"]) {
        Ok(text) => text,
        Err(error) if no_destinations(&error) => String::new(),
        Err(error) => return Err(error),
    };
    let default = match command_static("lpstat", &["-d"]) {
        Ok(text) => parse_default(&text),
        Err(error) if no_destinations(&error) => None,
        Err(error) => return Err(error),
    };
    let jobs_text = match command_static("lpstat", &["-W", "not-completed", "-l", "-o"]) {
        Ok(text) => text,
        Err(error) if no_destinations(&error) => String::new(),
        Err(error) => return Err(error),
    };
    let printers = parse_printers(&printers_text, default.as_deref());
    let jobs = parse_jobs(&jobs_text, &printers);
    Ok(Snapshot { printers, jobs })
}

fn no_destinations(error: &str) -> bool {
    error.contains("No destinations added")
}

fn command_missing(error: &str) -> bool {
    error.contains(tr("device.missing"))
        || error.contains("No such file")
        || error.contains("not found")
}

fn done(message: &'static str) -> Result<Reply, String> {
    Ok(Reply::Done(tr(message).to_owned()))
}

fn add(name: String, uri: String) -> Result<Reply, String> {
    if !valid_printer(&name) || !valid_uri(&uri) {
        return Err(bad_input());
    }
    let existing = match command_static("lpstat", &["-p"]) {
        Ok(text) => parse_printers(&text, None)
            .iter()
            .any(|printer| printer.name.eq_ignore_ascii_case(&name)),
        Err(error) if no_destinations(&error) => false,
        Err(error) => return Err(error),
    };
    if existing {
        return Err(tr("cups.printer_exists").to_owned());
    }
    let args = [
        "-p".into(),
        name,
        "-E".into(),
        "-v".into(),
        uri,
        "-m".into(),
        "everywhere".into(),
    ];
    command("lpadmin", &args)?;
    done("cups.printer_added")
}

fn print(ticket: Ticket) -> Result<Reply, String> {
    crate::places::check_path(&ticket.path).map_err(|e| e.to_string())?;
    if !valid_printer(&ticket.printer)
        || !valid_path(&ticket.path)
        || !(1..=999).contains(&ticket.copies)
        || (!ticket.pages.is_empty() && !valid_pages(&ticket.pages))
    {
        return Err(bad_input());
    }
    let paper = ticket.paper.trim();
    if !paper.is_empty()
        && (!valid_token(paper, 32)
            || !paper
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)))
    {
        return Err(bad_input());
    }
    let path = fs::canonicalize(&ticket.path).map_err(|_| tr("cups.invalid_file").to_owned())?;
    let mut args = vec![
        "-d".into(),
        ticket.printer,
        "-n".into(),
        ticket.copies.to_string(),
    ];
    args.extend([
        "-o".into(),
        if ticket.duplex {
            "sides=two-sided-long-edge".into()
        } else {
            "sides=one-sided".into()
        },
        "-o".into(),
        if ticket.color {
            "print-color-mode=color".into()
        } else {
            "print-color-mode=monochrome".into()
        },
    ]);
    if !paper.is_empty() {
        args.extend(["-o".into(), format!("media={paper}")]);
    }
    if !ticket.pages.is_empty() {
        args.extend(["-P".into(), ticket.pages]);
    }
    let path = path
        .to_str()
        .ok_or_else(|| tr("cups.invalid_file").to_owned())?;
    args.push(path.to_owned());
    let output = command("lp", &args)?;
    let id = output
        .split_whitespace()
        .find(|id| valid_job(id))
        .filter(|id| valid_job(id))
        .ok_or_else(|| tr("cups.job_unknown").to_owned())?;
    Ok(Reply::Done(id.to_owned()))
}

pub(super) fn execute(action: Action) -> Result<Reply, String> {
    match action {
        Action::Refresh => snapshot().map(Reply::Snapshot),
        Action::Discover => {
            let output = match command_static(
                "ippfind",
                &["-T", "3", "_ipp._tcp", "_ipps._tcp", "--print"],
            ) {
                Ok(output) => output,
                Err(error) if command_missing(&error) => command_static("lpinfo", &["-v"])?,
                Err(error) if error == format!("env — {}", tr("device.failed")) => String::new(),
                Err(error) => return Err(error),
            };
            Ok(Reply::Discovered(discover_uris(&output)))
        }
        Action::Add(name, uri) => add(name, uri),
        Action::Remove(name) => {
            if !valid_printer(&name) {
                return Err(bad_input());
            }
            command("lpadmin", &["-x".into(), name])?;
            done("cups.printer_removed")
        }
        Action::Default(name) => {
            if !valid_printer(&name) {
                return Err(bad_input());
            }
            command("lpoptions", &["-d".into(), name])?;
            done("cups.default_changed")
        }
        Action::Pause(name, paused) => {
            if !valid_printer(&name) {
                return Err(bad_input());
            }
            command_static(if paused { "cupsdisable" } else { "cupsenable" }, &[&name])?;
            done(if paused {
                "cups.paused"
            } else {
                "cups.resumed"
            })
        }
        Action::Cancel(job) => {
            if !valid_job(&job) {
                return Err(bad_input());
            }
            command("cancel", &[job])?;
            done("cups.job_cancelled")
        }
        Action::Hold(job, hold) => {
            if !valid_job(&job) {
                return Err(bad_input());
            }
            command(
                "lp",
                &[
                    "-i".into(),
                    job,
                    "-H".into(),
                    if hold { "hold".into() } else { "resume".into() },
                ],
            )?;
            done(if hold {
                "cups.job_held"
            } else {
                "cups.job_released"
            })
        }
        Action::Print(ticket) => print(ticket),
    }
}
