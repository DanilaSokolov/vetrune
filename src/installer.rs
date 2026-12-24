//! A single confirmed transaction. No shell and no
//! timeout that could interrupt dpkg or pacman while writing their databases.
use crate::packages::{Distro, Package};
use eframe::egui::Context;
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
};
use zeroize::Zeroizing;

mod credentials;
pub use credentials::{Credentials, Remember};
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

fn dnf_program() -> Option<&'static str> {
    crate::packages::dnf_program()
}

// The system PAM policy chooses the available credentials. A password-only
// setup is just as valid as one with an enrolled fingerprint.
pub fn pkexec_available(distro: Distro) -> bool {
    let manager = match distro {
        Distro::Arch => PACMAN,
        Distro::Debian => "/usr/bin/apt-get",
        Distro::Fedora => dnf_program().unwrap_or("/usr/bin/dnf"),
        _ => return false,
    };
    Path::new(manager).is_file()
        && Path::new(PKEXEC).is_file()
        && !demo()
        && std::env::var_os("VETRUNE_SOCKET").is_some()
        && std::env::var_os("GREETD_SOCK").is_none()
        && Path::new("/run/dbus/system_bus_socket").exists()
}

pub fn preferred_method(distro: Distro) -> Method {
    if pkexec_available(distro) {
        Method::Pkexec
    } else {
        Method::Sudo
    }
}

pub enum Event {
    Password(Sender<(Secret, Remember)>),
    KeyringAvailable,
    CredentialWarning(&'static str),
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
    credentials: Credentials,
    reuse: Remember,
) -> Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut auth = Authorization {
            credentials,
            reuse,
            rejected: false,
            pending: None,
        };
        let result = install(&ctx, &tx, distro, &pkg, method, &mut auth);
        if result.is_ok() {
            if let Some((secret, mode)) = auth.pending.take()
                && auth.credentials.save(mode, secret).is_err()
            {
                let _ = tx.send(Event::CredentialWarning("store.auth.save_failed"));
            }
        } else if auth.rejected
            && auth.reuse != Remember::Never
            && auth.credentials.forget().is_err()
        {
            let _ = tx.send(Event::CredentialWarning("store.auth.delete_failed"));
        }
        let _ = tx.send(Event::Finished(result));
        ctx.request_repaint();
    });
    rx
}

struct Authorization {
    credentials: Credentials,
    reuse: Remember,
    rejected: bool,
    pending: Option<(Secret, Remember)>,
}

impl Authorization {
    fn password(&mut self, ctx: &Context, tx: &Sender<Event>) -> Option<Secret> {
        if let Some(secret) = self.credentials.get(self.reuse) {
            return Some(secret);
        }
        let (send, receive) = mpsc::channel();
        tx.send(Event::Password(send)).ok()?;
        ctx.request_repaint();
        // Show the prompt immediately even if the session bus is slow.
        if !demo() {
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                if credentials::unlocked() && tx.send(Event::KeyringAvailable).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
        let (secret, mode) = receive.recv().ok()?;
        if secret.is_empty() || secret.contains(['\r', '\n', '\0']) {
            return None;
        }
        if self.reuse == Remember::Always
            && mode != Remember::Always
            && self.credentials.forget().is_err()
        {
            let _ = tx.send(Event::CredentialWarning("store.auth.delete_failed"));
            ctx.request_repaint();
        }
        if mode != Remember::Never {
            self.pending = Some((secret.clone(), mode));
        }
        Some(secret)
    }
}

fn install(
    ctx: &Context,
    tx: &Sender<Event>,
    distro: Distro,
    pkg: &Package,
    method: Method,
    auth: &mut Authorization,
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
        (Distro::Debian, Method::Sudo | Method::Pkexec)
            if pkg.source == "APT"
                && name.len() >= 2
                && name.as_bytes()[0].is_ascii_alphanumeric()
                && !name.ends_with('-')
                && name.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b"+-.".contains(&b)
                }) =>
        {
            if method == Method::Pkexec {
                if !pkexec_available(distro) {
                    return Err(("Polkit agent unavailable", String::new()));
                }
                command = Command::new(PKEXEC);
                command.arg("--disable-internal-agent");
                stdin = Stdio::null();
            } else {
                command = Command::new("/usr/bin/sudo");
                command.args(["-k", "-S", "-p", "vetrune-store-auth\n", "--"]);
                stdin = Stdio::piped();
            }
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
        (Distro::Fedora, Method::Sudo | Method::Pkexec)
            if pkg.source == "DNF" && crate::packages::valid_fedora_package_name(name) =>
        {
            let Some(manager) = dnf_program() else {
                return Err(("Package manager unavailable", String::new()));
            };
            if method == Method::Pkexec {
                if !pkexec_available(distro) {
                    return Err(("Polkit agent unavailable", String::new()));
                }
                command = Command::new(PKEXEC);
                command.arg("--disable-internal-agent");
                stdin = Stdio::null();
            } else {
                command = Command::new("/usr/bin/sudo");
                command.args(["-k", "-S", "-p", "vetrune-store-auth\n", "--"]);
                stdin = Stdio::piped();
            }
            command.args([
                manager,
                "-y",
                "--refresh",
                "--setopt=install_weak_deps=False",
                "--setopt=clean_requirements_on_remove=False",
                "install",
                "--",
                name,
            ]);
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
        if method == Method::Sudo && line.trim() == PROMPT {
            if let Some(mut stdin) = input.take() {
                if let Some(password) = auth.password(ctx, tx) {
                    let _ = stdin
                        .write_all(password.as_bytes())
                        .and_then(|_| stdin.write_all(b"\n"));
                } else {
                    cancelled = true;
                }
            } else {
                // Never replay credentials on a second sudo prompt.
                auth.rejected = true;
            }
        } else if !line.trim().is_empty() {
            if method == Method::Sudo
                && line.starts_with("sudo:")
                && (line.contains("incorrect password") || line.contains("authentication failure"))
            {
                auth.rejected = true;
            }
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
