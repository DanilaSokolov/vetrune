//! A single confirmed transaction. No shell, no credential cache and no
//! timeout that could interrupt dpkg or pacman while writing their databases.
use crate::packages::{Distro, Package};
use eframe::egui::Context;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
};
use zeroize::Zeroizing;

mod progress;
pub use progress::{Phase, Progress};

pub type Secret = Zeroizing<String>;

/// The authentication route is a closed enum: callers cannot provide an
/// executable path, shell fragment, or package-manager arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Pkexec,
    Sudo,
}

const PACMAN: &str = "/usr/bin/pacman";
const PKEXEC: &str = "/usr/bin/pkexec";
const POLKIT_PAM: &str = "/etc/pam.d/polkit-1";
const FINGERPRINT_POLKIT_BEGIN: &str = "# Vetrune fingerprint polkit begin";
const FINGERPRINT_POLKIT_END: &str = "# Vetrune fingerprint polkit end";
const POLKIT_AGENTS: &[&str] = &[
    "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
    "/usr/lib/policykit-1-gnome/polkit-gnome-authentication-agent-1",
    "/usr/libexec/polkit-gnome-authentication-agent-1",
];

/// Detect the native Vetrune Arch session where the fingerprint polkit policy
/// and its authentication agent are available. The greeter is intentionally
/// excluded because it is not a package-installation session.
pub fn pkexec_available(distro: Distro) -> bool {
    if distro != Distro::Arch
        || std::env::var_os("VETRUNE_SOCKET").is_none()
        || std::env::var_os("GREETD_SOCK").is_some()
        || !Path::new(PKEXEC).is_file()
        || !Path::new(PACMAN).is_file()
        || !POLKIT_AGENTS.iter().any(|path| Path::new(path).is_file())
    {
        return false;
    }
    fs::read_to_string(POLKIT_PAM).is_ok_and(|text| {
        text.contains(FINGERPRINT_POLKIT_BEGIN) && text.contains(FINGERPRINT_POLKIT_END)
    })
}

pub fn preferred_method(distro: Distro) -> Method {
    if pkexec_available(distro) {
        Method::Pkexec
    } else {
        Method::Sudo
    }
}

pub enum Event {
    Password(Sender<Secret>),
    Progress(Progress),
    Finished(Result<(), (&'static str, String)>),
}

pub fn demo() -> bool {
    Path::new("/etc/vetrune-demo").exists()
}

pub fn setup_command() -> Option<String> {
    if !demo() {
        return None;
    }
    let out = Command::new("/usr/bin/passwd").arg("-S").output().ok()?;
    if String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .nth(1)
        == Some("P")
    {
        return None;
    }
    let id = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    let id = id.trim();
    let id = if !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        id
    } else {
        "<container>"
    };
    Some(format!("docker exec -it -u root {id} passwd demo"))
}

pub fn start_with_method(
    ctx: Context,
    distro: Distro,
    pkg: Package,
    method: Method,
) -> Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = install(&ctx, &tx, distro, &pkg, method);
        let _ = tx.send(Event::Finished(result));
        ctx.request_repaint();
    });
    rx
}

fn install(
    ctx: &Context,
    tx: &Sender<Event>,
    distro: Distro,
    pkg: &Package,
    method: Method,
) -> Result<(), (&'static str, String)> {
    let invalid = || ("Invalid package name", String::new());
    let name = &pkg.name;
    if pkg.installed
        || pkg.source == "AUR"
        || distro != crate::packages::detect()
        || name.is_empty()
        || name.len() > 128
        || name.starts_with(['-', '.'])
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-._@".contains(&b))
    {
        return Err(invalid());
    }
    const PROMPT: &str = "vetrune-store-auth";
    let mut command;
    let stdin;
    match (distro, method) {
        (Distro::Debian, Method::Sudo)
            if pkg.source == "APT"
                && name.len() >= 2
                && name.as_bytes()[0].is_ascii_alphanumeric()
                && !name.ends_with('-')
                && name.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b"+-.".contains(&b)
                }) =>
        {
            command = Command::new("/usr/bin/sudo");
            // Send a password only if sudo actually asks for it. In particular,
            // passwordless policies must never pass a secret on to a package script.
            command.args(["-k", "-S", "-p", "vetrune-store-auth\n", "--"]);
            command.args([
                "/usr/bin/apt-get",
                "-y",
                "--no-remove",
                "--no-install-recommends",
                "-o",
                "APT::Status-Fd=1",
                "install",
                "--",
                name,
            ]);
            stdin = Stdio::piped();
        }
        (Distro::Arch, Method::Sudo | Method::Pkexec)
            if !pkg.source.is_empty()
                && pkg
                    .source
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) =>
        {
            let package = format!("{}/{name}", pkg.source);
            if method == Method::Pkexec {
                if !pkexec_available(distro) {
                    return Err(("Polkit agent unavailable", String::new()));
                }
                // pkexec delegates authentication to the active Vetrune polkit
                // agent; no password enters this process or pacman.
                command = Command::new(PKEXEC);
                command.args([
                    "--disable-internal-agent",
                    PACMAN,
                    "-S",
                    "--needed",
                    "--noconfirm",
                    "--",
                ]);
                command.arg(package);
                stdin = Stdio::null();
            } else {
                command = Command::new("/usr/bin/sudo");
                command.args(["-k", "-S", "-p", "vetrune-store-auth\n", "--", PACMAN]);
                command.args(["-S", "--needed", "--noconfirm", "--"]);
                command.arg(package);
                stdin = Stdio::piped();
            }
        }
        (Distro::Debian, Method::Pkexec) => {
            return Err(("Polkit agent unavailable", String::new()));
        }
        _ => return Err(invalid()),
    }
    let mut child = command
        .current_dir("/")
        .env("LC_ALL", "C")
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            (
                if method == Method::Pkexec {
                    "Cannot start pkexec"
                } else {
                    "Cannot start sudo"
                },
                e.to_string(),
            )
        })?;
    // Drain stdout concurrently. Only stderr is allowed to trigger a password
    // prompt, and the last diagnostic remains available if the transaction fails.
    let stdout = child.stdout.take().unwrap();
    let events = tx.clone();
    let repaint = ctx.clone();
    let output = std::thread::spawn(move || {
        let mut monitor = progress::Monitor::default();
        let mut previous = Progress::default();
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            let Some(next) = monitor.read(distro, String::from_utf8_lossy(&line).trim()) else {
                continue;
            };
            if next != previous {
                previous = next;
                let _ = events.send(Event::Progress(previous.clone()));
                repaint.request_repaint();
            }
        }
    });
    let mut input = child.stdin.take();
    let mut details = String::new();
    let mut cancelled = false;
    for line in BufReader::new(child.stderr.take().unwrap())
        .lines()
        .map_while(Result::ok)
    {
        if line.trim_end().ends_with(PROMPT) {
            if let Some(mut stdin) = input.take() {
                let (send, receive) = mpsc::channel();
                let _ = tx.send(Event::Password(send));
                ctx.request_repaint();
                if let Ok(password) = receive.recv() {
                    if !password.contains(['\r', '\n', '\0']) {
                        let _ = stdin
                            .write_all(password.as_bytes())
                            .and_then(|_| stdin.write_all(b"\n"));
                    }
                } else {
                    cancelled = true;
                }
            }
        } else if !line.trim().is_empty() {
            details = line.chars().filter(|c| !c.is_control()).take(300).collect();
        }
    }
    let status = child.wait();
    // Never let stale progress overwrite completion.
    let _ = output.join();
    if !status.is_ok_and(|s| s.success()) {
        if cancelled {
            return Err(("Cancelled", String::new()));
        }
        return Err(("Installation failed", details));
    }
    let _ = tx.send(Event::Progress(Progress::phase(Phase::Verifying)));
    ctx.request_repaint();
    if !crate::packages::is_installed(distro, name) {
        return Err(("Could not verify installation", String::new()));
    }
    Ok(())
}
