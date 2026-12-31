//! Structured, bounded diagnostics for unprivileged Vetrune components.
//! No free-form messages or arguments are accepted by the persistent sink.
mod snapshot;
mod store;
use serde_json::{json, Value};
pub use snapshot::{safe_snapshot, snapshot};
use std::{
    backtrace::Backtrace,
    panic,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
        OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub use store::{crashes, debug_enabled, events, set_debug, state_dir};
use tracing_subscriber::prelude::*;

pub const BUILD: &str = env!("VETRUNE_REVISION");
pub const COMPONENTS: &[&str] = &[
    "diagnostics",
    "desktop",
    "settings",
    "files",
    "terminal",
    "editor",
    "apps",
    "store",
    "monitor",
    "notes",
    "mail",
    "calendar",
    "print",
    "compositor",
    "viewer",
    "share",
    "teleport",
    "power",
    "portal",
    "installer",
    "gallery",
    "tour",
    "recovery",
    "relay",
    "greeter",
    "polkit",
];
pub const EVENTS: &[&str] = &[
    "started",
    "stopped",
    "failed",
    "panic",
    "debug_enabled",
    "debug_disabled",
    "debug_session",
    "trace_session",
    "queue_overflow",
    "xwayland_exited",
    "xwayland_restarted",
    "xwayland_restart_failed",
    "session_save_failed",
    "proxy_unavailable",
    "session_ready",
    "outputs_changed",
    "output_failed",
    "modeset_failed",
    "layout_fallback",
    "dpms_failed",
    "power_limit_changed",
    "software_renderer",
    "renderer_failed",
    "vulkan_wsi",
    "kms_copy",
    "prime_enabled",
    "prime_fallback",
    "overlay_unavailable",
    "overlay_enabled",
    "direct_scanout",
    "composition_resumed",
    "worker_started",
    "frame_timeout",
    "frame_recovered",
    "profile_changed",
    "power_apply_failed",
    "profile_applied",
    "storage_error",
    "portal_failed",
    "notification_failed",
    "configuration_loaded",
    "shell_exited",
    "shell_restarted",
    "shell_restart_failed",
    "session_ended",
    "report_saved",
    "report_previewed",
    "capture_requested",
    "display_request",
];
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

enum Message {
    Event(&'static str, &'static str, u64),
    Session(Value),
    Flush(mpsc::Sender<()>, bool),
}

struct Logger {
    tx: SyncSender<Message>,
}
static LOGGER: OnceLock<Logger> = OnceLock::new();
static DROPPED: AtomicU64 = AtomicU64::new(0);
fn send(message: Message) {
    if let Some(log) = LOGGER.get() {
        if log.tx.try_send(message).is_err() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Only the compositor sends an update, on configuration or path changes.
pub fn session(kind: &str, outputs: Value, fps: u32) {
    send(Message::Session(
        json!({"pid":std::process::id(),"session":kind,"outputs":outputs,"fps_limit":fps}),
    ));
}

fn worker(component: &'static str, rx: mpsc::Receiver<Message>) {
    let dir = state_dir().ok();
    let mut seq = 0u64;
    let mut write = |level: &str, event: &str, ts: u64| {
        seq += 1;
        let record = json!({"ts":ts,"component":component,"event":event,"level":level,"pid":std::process::id(),"seq":seq});
        if let Some(dir) = &dir {
            let _ = store::append(dir, &record);
        }
        store::journal(level, component, event);
    };
    while let Ok(msg) = rx.recv() {
        if DROPPED.swap(0, Ordering::Relaxed) > 0 {
            write("WARN", "queue_overflow", now());
        }
        match msg {
            Message::Event(level, event, ts) => {
                if !matches!(level, "DEBUG" | "TRACE") || verbose() {
                    write(level, event, ts);
                }
            }
            Message::Session(data) => {
                if let Some(dir) = &dir {
                    let _ = store::replace(dir, "session.json", &data);
                }
            }
            Message::Flush(tx, exit) => {
                let _ = tx.send(());
                if exit {
                    break;
                }
            }
        }
    }
}

fn flush(exit: bool) {
    let Some(logger) = LOGGER.get() else { return };
    let (tx, rx) = mpsc::channel();
    if logger.tx.try_send(Message::Flush(tx, exit)).is_ok() {
        let _ = rx.recv_timeout(Duration::from_millis(250));
    }
}

fn capture(info: &panic::PanicHookInfo<'_>, component: &str) {
    // Do not evaluate a panic payload. It can include document contents.
    send(Message::Event("ERROR", "panic", now()));
    flush(false);
    let location = info.location();
    let trace = Backtrace::force_capture().to_string();
    let frames: Vec<_> = trace
        .lines()
        .map(str::trim)
        .filter(|s| {
            s.split_once(':')
                .is_some_and(|(id, _)| id.parse::<usize>().is_ok())
                && !s.contains('/')
        })
        .take(48)
        .map(|s| s.chars().take(320).collect::<String>())
        .collect();
    let data = json!({
        "ts":now(),"component":component,"pid":std::process::id(),
        "line":location.map(|l|l.line()),"column":location.map(|l|l.column()),
        "location":location.and_then(|l|std::path::Path::new(l.file()).file_name()?.to_str()),
        "backtrace":frames, "snapshot":snapshot(),"events":events(40,None),
    });
    let _ = store::save_crash(&data);
    eprintln!("Vetrune {component}: Rust panic. Run vetrune-diag crashes for local diagnostics.");
}

struct Name(Option<&'static str>);
impl tracing::field::Visit for Name {
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "event_code" {
            self.0 = EVENTS.iter().find(|&&s| s == value).copied();
        }
    }
}

pub struct Diagnostics;
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Diagnostics {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() != "vetrune" {
            return;
        }
        let mut name = Name(None);
        event.record(&mut name);
        if let Some(code) = name.0 {
            send(Message::Event(
                event.metadata().level().as_str(),
                code,
                now(),
            ));
        }
    }
}

pub fn info(code: &'static str) {
    tracing::info!(target:"vetrune",event_code=code);
}
pub fn warn(code: &'static str) {
    tracing::warn!(target:"vetrune",event_code=code);
}
pub fn error(code: &'static str) {
    tracing::error!(target:"vetrune",event_code=code);
}
// No periodic polling. Check the flag at most once a second, only on demand.
fn verbose() -> bool {
    static CACHE: AtomicU64 = AtomicU64::new(0);
    let second = now() / 1000;
    let cached = CACHE.load(Ordering::Relaxed);
    if cached >> 1 == second {
        return cached & 1 == 1;
    }
    let enabled = debug_enabled();
    CACHE.store((second << 1) | u64::from(enabled), Ordering::Relaxed);
    enabled
}
pub fn debug(code: &'static str) {
    tracing::debug!(target:"vetrune",event_code=code);
}
pub fn trace(code: &'static str) {
    tracing::trace!(target:"vetrune",event_code=code);
}

pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        info("stopped");
        flush(true);
    }
}

pub fn init(component: &'static str) -> Option<Guard> {
    let _ = tracing_subscriber::registry()
        .with(
            Diagnostics.with_filter(tracing_subscriber::filter::filter_fn(|meta| {
                meta.target() == "vetrune"
            })),
        )
        .try_init();
    start(component)
}

/// Use after registering Diagnostics alongside a component's existing subscriber.
pub fn start(component: &'static str) -> Option<Guard> {
    if !COMPONENTS.contains(&component) || unsafe { libc::getuid() != libc::geteuid() } {
        return None;
    }
    let (tx, rx) = mpsc::sync_channel(256);
    std::thread::Builder::new()
        .name("vetrune-log".into())
        .spawn(move || worker(component, rx))
        .ok()?;
    LOGGER.set(Logger { tx }).ok()?;
    panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("vetrune-log") {
            return;
        }
        capture(info, component)
    }));
    info("started");
    debug("debug_session");
    trace("trace_session");
    Some(Guard)
}
