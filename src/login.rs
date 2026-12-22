//! A local greetd client. Authentication, account checks and privileges stay with PAM/greetd.
use eframe::egui::Context;
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    sync::mpsc,
    thread,
};
use zeroize::Zeroizing;

enum Command {
    Begin(String),
    Answer(Zeroizing<String>),
    Cancel,
}
pub enum Status {
    Prompt { text: String, secret: bool },
    Error(String),
    Info(String),
    Started,
    Idle,
}
pub struct Client {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Status>,
}

const SYSTEM_SESSION: &str = "/usr/lib/vetrune/session";
const LOCAL_SESSION: &str = "/usr/local/lib/vetrune/session";

fn session_path() -> io::Result<&'static str> {
    [SYSTEM_SESSION, LOCAL_SESSION]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Vetrune session is not installed"))
}

#[cfg(target_os = "linux")]
fn connect() -> io::Result<UnixStream> {
    use std::os::fd::AsRawFd;
    let path = std::env::var_os("GREETD_SOCK").ok_or(io::ErrorKind::NotConnected)?;
    let socket = UnixStream::connect(path)?;
    let mut cred = libc::ucred {
        pid: 0,
        uid: !0,
        gid: !0,
    };
    let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
    // The endpoint must be the privileged system daemon, never a user session.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if result != 0 || cred.uid != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    socket.set_write_timeout(Some(std::time::Duration::from_secs(5)))?;
    socket.set_read_timeout(Some(std::time::Duration::from_secs(120)))?;
    Ok(socket)
}
#[cfg(not(target_os = "linux"))]
fn connect() -> io::Result<UnixStream> {
    Err(io::ErrorKind::Unsupported.into())
}

fn exchange(stream: &mut UnixStream, request: &[u8]) -> io::Result<Value> {
    let mut len = [0u8; 4];
    stream.write_all(&(request.len() as u32).to_ne_bytes())?;
    stream.write_all(request)?;
    stream.read_exact(&mut len)?;
    let len = u32::from_ne_bytes(len) as usize;
    if !(2..=65536).contains(&len) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}
impl Client {
    pub fn new(ctx: Context) -> Self {
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        thread::spawn(move || {
            let notify = |s| {
                let _ = tx.send(s);
                ctx.request_repaint();
            };
            let mut socket = None;
            while let Ok(command) = rx.recv() {
                let result = handle(&mut socket, command, &notify);
                match result {
                    Ok(Status::Started) => {
                        notify(Status::Started);
                        break;
                    }
                    Ok(s) => notify(s),
                    Err(_) => {
                        socket = None;
                        notify(Status::Error(
                            crate::i18n::for_language("Cannot contact greetd", crate::i18n::ru())
                                .into(),
                        ));
                    }
                }
            }
        });
        Self { commands, events }
    }
    pub fn begin(&self, name: String) {
        let _ = self.commands.send(Command::Begin(name));
    }
    pub fn respond(&self, text: String) {
        let _ = self.commands.send(Command::Answer(Zeroizing::new(text)));
    }
    pub fn cancel(&self) {
        let _ = self.commands.send(Command::Cancel);
    }
    pub fn poll(&self) -> Option<Status> {
        self.events.try_recv().ok()
    }
}
fn handle(
    socket: &mut Option<UnixStream>,
    command: Command,
    notify: &impl Fn(Status),
) -> io::Result<Status> {
    if socket.is_none() {
        if !matches!(command, Command::Begin(_)) {
            return Ok(Status::Idle);
        }
        *socket = Some(connect()?);
    }
    let stream = socket.as_mut().unwrap();
    let mut reply = match command {
        Command::Begin(name) => exchange(
            stream,
            &serde_json::to_vec(&json!({"type":"create_session","username":name}))?,
        )?,
        Command::Answer(text) => {
            // Serialize straight into a temporary buffer. Keep the answer out of
            // JSON value trees, shell arguments, environment, logs and files.
            let mut buf = Zeroizing::new(Vec::with_capacity(80 + 6 * text.len()));
            buf.extend_from_slice(br#"{"type":"post_auth_message_response","response":"#);
            serde_json::to_writer(&mut *buf, text.as_str())?;
            buf.push(b'}');
            drop(text);
            exchange(stream, &buf)?
        }
        Command::Cancel => {
            exchange(stream, br#"{"type":"cancel_session"}"#)?;
            return Ok(Status::Idle);
        }
    };
    let mut starting = false;
    loop {
        match reply["type"].as_str() {
            Some("auth_message") => {
                let text = reply["auth_message"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(220)
                    .collect();
                match reply["auth_message_type"].as_str() {
                    Some(kind @ ("secret" | "visible")) => {
                        return Ok(Status::Prompt {
                            text,
                            secret: kind == "secret",
                        });
                    }
                    Some("info" | "error") => {
                        notify(Status::Info(text));
                        reply = exchange(
                            stream,
                            br#"{"type":"post_auth_message_response","response":null}"#,
                        )?;
                    }
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                }
            }
            Some("success") if !starting => {
                // Fixed root-installed entry point. No interpolation of account data.
                starting = true;
                let session = session_path()?;
                reply = exchange(
                    stream,
                    &serde_json::to_vec(&json!({
                        "type": "start_session",
                        "cmd": [session],
                        "env": ["XDG_CURRENT_DESKTOP=Vetrune", "XDG_SESSION_TYPE=wayland"]
                    }))?,
                )?;
            }
            Some("success") => return Ok(Status::Started),
            Some("error") => {
                let _ = exchange(stream, br#"{"type":"cancel_session"}"#);
                let key = if starting {
                    "Could not start the Vetrune session"
                } else {
                    "Sign-in failed. Try again."
                };
                return Ok(Status::Error(
                    crate::i18n::for_language(key, crate::i18n::ru()).into(),
                ));
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}
