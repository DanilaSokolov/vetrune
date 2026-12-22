//! Vetrune's system-bus authentication agent. Only polkitd can initiate
//! a conversation. The dialog never grants permissions itself.
mod dialog;
mod session;

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{Read, Write},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, Proxy},
    message::Header,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};
use zeroize::Zeroizing;

const SERVICE: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const OBJECT: &str = "/org/vetrune/AuthenticationAgent";
const LIMIT: usize = 65536;

enum Prompt {
    Request(String, bool),
    Message(String),
    Error(String),
    Done(bool),
    Cancelled,
}
enum Answer {
    Select(usize),
    Response(Zeroizing<String>),
    Cancel,
}
#[derive(Serialize, Deserialize)]
struct Challenge {
    action: String,
    message: String,
    cookie: String,
    uids: Vec<u32>,
}
struct Active {
    cookie: String,
    cancel: Arc<AtomicBool>,
}
struct Agent {
    owner: String,
    active: Arc<Mutex<Option<Active>>>,
}
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum Failure {
    NotAuthorized(String),
    Cancelled(String),
    Failed(String),
}
impl Agent {
    fn verify(&self, hdr: &Header<'_>) -> Result<(), Failure> {
        if hdr.sender().map(|s| s.as_str()) == Some(self.owner.as_str()) {
            Ok(())
        } else {
            Err(Failure::NotAuthorized(
                "Only the registered authority can call this agent".into(),
            ))
        }
    }
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    #[allow(clippy::too_many_arguments)]
    async fn begin_authentication(
        &self,
        action_id: String,
        mut message: String,
        _icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<(), Failure> {
        self.verify(&hdr)?;
        let uids: Vec<_> = identities
            .into_iter()
            .filter(|(kind, _)| kind == "unix-user")
            .filter_map(|(_, mut d)| u32::try_from(d.remove("uid")?).ok())
            .filter(|uid| *uid <= i32::MAX as u32)
            .take(64)
            .collect();
        if uids.is_empty() || cookie.is_empty() || cookie.contains(['\n', '\r', '\0']) {
            return Err(Failure::Failed("Invalid challenge".into()));
        }
        if let Some(path) = details.get("program") {
            message.push('\n');
            message.push_str(&path.escape_default().to_string());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut active = self.active.lock().unwrap();
            if active.is_some() {
                return Err(Failure::Cancelled("Another challenge is active".into()));
            }
            *active = Some(Active {
                cookie: cookie.clone(),
                cancel: cancel.clone(),
            });
        }
        let challenge = Challenge {
            action: action_id,
            message,
            cookie,
            uids,
        };
        // Keep the bus executor free to receive CancelAuthentication.
        let (tx, rx) = async_channel::bounded(1);
        let spawned = thread::Builder::new()
            .name("polkit-window".into())
            .spawn(move || {
                let _ = tx.try_send(show(challenge, cancel).unwrap_or(false));
            });
        let ok = spawned.is_ok() && rx.recv().await.unwrap_or(false);
        let active = self.active.lock().unwrap().take();
        if ok && active.is_some_and(|a| !a.cancel.load(Ordering::Acquire)) {
            Ok(())
        } else {
            Err(Failure::Cancelled("Authentication dismissed".into()))
        }
    }
    fn cancel_authentication(
        &self,
        cookie: String,
        #[zbus(header)] hdr: Header<'_>,
    ) -> Result<(), Failure> {
        self.verify(&hdr)?;
        if let Some(active) = self
            .active
            .lock()
            .unwrap()
            .as_ref()
            .filter(|a| a.cookie == cookie)
        {
            active.cancel.store(true, Ordering::Release);
        }
        Ok(())
    }
}

fn show(challenge: Challenge, cancel: Arc<AtomicBool>) -> std::io::Result<bool> {
    let data = Zeroizing::new(serde_json::to_vec(&challenge)?);
    if data.len() > LIMIT || cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--polkit-dialog")
        .env_remove("DISPLAY")
        .env_remove("XAUTHORITY")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    if child.stdin.take().unwrap().write_all(&data).is_ok() {
        while !cancel.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(120) {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status.success()),
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
    }
    let _ = child.kill();
    child.wait()?;
    Ok(false)
}

// Bind registration to the login session of this exact process. The unique
// bus owner is also the destination of registration, avoiding a name race.
fn register_and_wait() -> zbus::Result<()> {
    let conn = Connection::system()?;
    let manager = Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    let path: OwnedObjectPath = manager.call("GetSessionByPID", &(std::process::id(),))?;
    let session = Proxy::new(
        &conn,
        "org.freedesktop.login1",
        path,
        "org.freedesktop.login1.Session",
    )?;
    let id: String = session.get_property("Id")?;
    let proxy = Proxy::new(
        &conn,
        SERVICE,
        AUTHORITY,
        "org.freedesktop.PolicyKit1.Authority",
    )?;
    // Trigger D-Bus activation before obtaining the daemon's unique name.
    let _: String = proxy.get_property("BackendName")?;
    let dbus = Proxy::new(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )?;
    let mut changes = proxy.receive_owner_changed()?;
    let active = Arc::new(Mutex::new(None));
    let owner: String = dbus.call("GetNameOwner", &(SERVICE,))?;
    conn.object_server().at(
        OBJECT,
        Agent {
            owner: owner.clone(),
            active: active.clone(),
        },
    )?;
    let subject = (
        "unix-session",
        HashMap::from([("session-id", Value::from(id))]),
    );
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "C".into());
    conn.call_method(
        Some(owner.as_str()),
        AUTHORITY,
        Some("org.freedesktop.PolicyKit1.Authority"),
        "RegisterAuthenticationAgent",
        &(subject, locale, OBJECT),
    )?;
    // Wake on owner loss or a closed bus, with no periodic polling.
    let _ = changes.next();
    if let Some(challenge) = active.lock().unwrap().take() {
        challenge.cancel.store(true, Ordering::Release);
    }
    Ok(())
}

pub fn start() {
    if crate::installer::demo()
        || std::env::var_os("VETRUNE_SOCKET").is_none()
        || std::env::var_os("WAYLAND_DISPLAY").is_none()
        || std::env::var_os("GREETD_SOCK").is_some()
    {
        return;
    }
    thread::spawn(|| {
        let mut delay = 1;
        loop {
            match register_and_wait() {
                Ok(()) => delay = 1,
                Err(e) => {
                    if delay == 1 {
                        eprintln!("Vetrune Polkit: registration unavailable: {e}");
                    }
                }
            }
            thread::sleep(Duration::from_secs(delay));
            delay = (delay * 2).min(60);
        }
    });
}

fn identity(uid: u32) -> String {
    let mut buf = vec![0u8; 16384];
    unsafe {
        let mut pwd = std::mem::zeroed();
        let mut result = std::ptr::null_mut();
        if libc::getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        ) == 0
            && !result.is_null()
            && !pwd.pw_name.is_null()
        {
            return format!(
                "{} (UID {uid})",
                std::ffi::CStr::from_ptr(pwd.pw_name).to_string_lossy()
            );
        }
    }
    format!("UID {uid}")
}

pub fn run_dialog() -> eframe::Result {
    // Only the desktop process can open this internal mode. Exit with it.
    let parent = unsafe { libc::getppid() };
    let ours = std::fs::read_link("/proc/self/exe");
    if parent <= 1
        || ours.is_err()
        || std::fs::read_link(format!("/proc/{parent}/exe")).ok() != ours.ok()
        || unsafe {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 || libc::getppid() != parent
        }
    {
        std::process::exit(1)
    }
    let mut data = Zeroizing::new(Vec::new());
    if std::io::stdin()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .is_err()
        || data.len() > LIMIT
    {
        std::process::exit(1)
    }
    let Ok(Challenge {
        action,
        message,
        cookie,
        uids,
    }) = serde_json::from_slice(&data)
    else {
        std::process::exit(1)
    };
    drop(data);
    let labels = uids.iter().copied().map(identity).collect();
    let (tx, prompts) = mpsc::channel();
    let (answers, rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        let Ok(Answer::Select(i)) = rx.recv() else {
            return false;
        };
        let Some(&uid) = uids.get(i) else {
            return false;
        };
        match session::authenticate(uid, cookie, &tx, &rx) {
            Ok(ok) => ok,
            Err(_) => {
                let _ = tx.send(Prompt::Error("Polkit service unavailable".into()));
                let _ = tx.send(Prompt::Done(false));
                false
            }
        }
    });
    dialog::run(action, message, labels, prompts, answers)?;
    // Polkit receives proof directly from its trusted PAM helper.
    std::process::exit(if worker.join().unwrap_or(false) { 0 } else { 1 });
}
