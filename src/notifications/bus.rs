//! Freedesktop notifications service used by the Vetrune shell.
//!
//! The D-Bus connection is deliberately kept off the egui thread.  The shell
//! owns the presentation and calls [`Bus::poll`] once per frame.  Other
//! applications use the same D-Bus method as third-party clients.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use eframe::egui::Context;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

const QUEUE: usize = 256;

/// A notification received from an application.
#[derive(Clone, Debug)]
pub struct Notice {
    pub id: u32,
    pub app: String,
    pub icon: String,
    pub title: String,
    pub body: String,
    pub actions: Vec<(String, String)>,
    pub timeout: i32,
    pub urgency: u8,
    pub transient: bool,
}

/// Events consumed by the shell notification centre.
#[derive(Clone, Debug)]
pub enum Event {
    Show(Notice),
    Close(u32),
    Unavailable,
}

enum Control {
    Closed(u32, u32),
    Invoked(u32, String),
}

#[derive(Clone)]
pub struct Bus {
    events: Arc<std::sync::Mutex<Receiver<Event>>>,
    controls: SyncSender<Control>,
    active: Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
}

impl Bus {
    /// Start Vetrune's notification server on the user session bus.
    pub fn start(ctx: &Context) -> Self {
        let (event_tx, event_rx) = mpsc::sync_channel(QUEUE);
        let (control_tx, control_rx) = mpsc::sync_channel(QUEUE);
        let active = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let repaint = ctx.clone();
        let active_thread = active.clone();
        std::thread::Builder::new()
            .name("vetrune-notifications".into())
            .spawn(move || run_server(event_tx, control_rx, repaint, active_thread))
            .ok();
        Self {
            events: Arc::new(std::sync::Mutex::new(event_rx)),
            controls: control_tx,
            active,
        }
    }

    /// Poll one event without waiting or doing any D-Bus work on the UI thread.
    pub fn poll(&self) -> Option<Event> {
        let receiver = self.events.lock().ok()?;
        match receiver.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Tell clients that a notification was closed by Vetrune.
    pub fn closed(&self, id: u32, reason: u32) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&id);
        }
        let _ = self.controls.try_send(Control::Closed(id, reason));
    }

    /// Tell clients that the user invoked an action on a notification.
    pub fn invoke(&self, id: u32, key: String) {
        let _ = self
            .controls
            .try_send(Control::Invoked(id, clean(&key, 128)));
    }
}

/// Send a notification to the active desktop notification service.
///
/// This is asynchronous by design.  A missing session bus or a service that
/// has gone away is harmless and is never reported through stderr.
pub fn notify(app: String, icon: String, title: String, body: String) {
    let app = clean(&app, 128);
    let icon = clean(&icon, 256);
    let title = clean(&title, 256);
    let body = clean(&body, 4096);
    std::thread::Builder::new()
        .name("vetrune-notify".into())
        .spawn(move || send_notification(&app, &icon, &title, &body))
        .ok();
}

fn run_server(
    events: SyncSender<Event>,
    controls: Receiver<Control>,
    ctx: Context,
    active: Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
) {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = active;
        let _ = events.try_send(Event::Unavailable);
        ctx.request_repaint();
        let _ = controls.recv();
    }

    #[cfg(target_os = "linux")]
    {
        use zbus::blocking::connection::Builder;

        let service = NotificationService::new(events.clone(), ctx.clone(), active);
        let connection = match Builder::session().and_then(|builder| {
            builder
                .name("org.freedesktop.Notifications")?
                .serve_at("/org/freedesktop/Notifications", service)?
                .build()
        }) {
            Ok(connection) => connection,
            Err(_) => {
                let _ = events.try_send(Event::Unavailable);
                ctx.request_repaint();
                return;
            }
        };

        loop {
            match controls.recv() {
                Ok(Control::Closed(id, reason)) => {
                    let _ = connection.emit_signal(
                        None::<&str>,
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "NotificationClosed",
                        &(id, reason),
                    );
                }
                Ok(Control::Invoked(id, key)) => {
                    let _ = connection.emit_signal(
                        None::<&str>,
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "ActionInvoked",
                        &(id, key),
                    );
                }
                Err(mpsc::RecvError) => break,
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct NotificationService {
    events: SyncSender<Event>,
    repaint: Context,
    next_id: std::sync::atomic::AtomicU32,
    active: Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
}

#[cfg(target_os = "linux")]
impl NotificationService {
    fn new(
        events: SyncSender<Event>,
        repaint: Context,
        active: Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
    ) -> Self {
        Self {
            events,
            repaint,
            next_id: std::sync::atomic::AtomicU32::new(1),
            active,
        }
    }

    fn id(&self, replaces: u32) -> u32 {
        if replaces != 0
            && self
                .active
                .lock()
                .map(|set| set.contains(&replaces))
                .unwrap_or(false)
        {
            return replaces;
        }
        for _ in 0..1024 {
            let id = self
                .next_id
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                .max(1);
            match self.active.lock() {
                Ok(mut set) => {
                    if set.insert(id) {
                        return id;
                    }
                }
                Err(_) => return id,
            }
        }
        self.next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .max(1)
    }

    fn push(&self, event: Event) {
        if let Err(std::sync::mpsc::TrySendError::Full(event)) = self.events.try_send(event) {
            if let Event::Show(notice) = event {
                if let Ok(mut active) = self.active.lock() {
                    active.remove(&notice.id);
                }
            }
        }
        self.repaint.request_repaint();
    }
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "org.freedesktop.Notifications", spawn = true)]
impl NotificationService {
    #[zbus(signal)]
    async fn notification_closed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = self.id(replaces_id);
        let actions = actions
            .chunks_exact(2)
            .map(|pair| (clean(&pair[0], 128), clean(&pair[1], 256)))
            .take(16)
            .collect();
        self.push(Event::Show(Notice {
            id,
            app: clean(&app_name, 128),
            icon: clean(&app_icon, 256),
            title: clean(&summary, 256),
            body: clean(&body, 4096),
            actions,
            timeout: expire_timeout.clamp(-1, 86_400_000),
            urgency: hints
                .get("urgency")
                .and_then(|value| u8::try_from(value).ok())
                .unwrap_or(1)
                .min(2),
            transient: hints
                .get("transient")
                .and_then(|value| bool::try_from(value).ok())
                .unwrap_or(false),
        }));
        id
    }

    fn close_notification(&self, id: u32) -> zbus::fdo::Result<()> {
        if self
            .active
            .lock()
            .map(|mut set| set.remove(&id))
            .unwrap_or(false)
        {
            self.push(Event::Close(id));
        }
        Ok(())
    }

    fn get_capabilities(&self) -> Vec<String> {
        ["actions", "body", "persistence"]
            .into_iter()
            .map(String::from)
            .collect()
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "Vetrune Notifications".into(),
            "Vetrune Project".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.3".into(),
        )
    }
}

#[cfg(target_os = "linux")]
fn send_notification(app: &str, icon: &str, title: &str, body: &str) {
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::OwnedValue;
    let Ok(connection) = Connection::session() else {
        return;
    };
    let Ok(proxy) = Proxy::new(
        &connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    ) else {
        return;
    };
    let _: zbus::Result<u32> = proxy.call(
        "Notify",
        &(
            app,
            0u32,
            icon,
            title,
            body,
            Vec::<String>::new(),
            std::collections::HashMap::<String, OwnedValue>::new(),
            5000i32,
        ),
    );
}

#[cfg(not(target_os = "linux"))]
fn send_notification(_app: &str, _icon: &str, _title: &str, _body: &str) {}

fn clean(value: &str, max: usize) -> String {
    value
        .chars()
        .filter(|ch| *ch != '\0' && *ch != '\u{2028}' && *ch != '\u{2029}')
        .take(max)
        .collect()
}
