//! StatusNotifierItem/AppIndicator host for the shell menu bar.
//!
//! D-Bus is kept on a worker thread.  The egui thread only consumes small
//! snapshots and sends click commands, so a broken indicator cannot block the
//! desktop or make a repaint wait on a service call.

#[cfg(target_os = "linux")]
use eframe::egui::{
    Button, Color32, ColorImage, Image, Sense, TextureHandle, TextureOptions, Vec2, vec2,
};
use eframe::egui::{Context, Ui};
#[cfg(target_os = "linux")]
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Mutex,
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    time::Duration,
};
#[cfg(target_os = "linux")]
use std::{path::PathBuf, sync::Arc};

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub status: String,
    pub icon_name: String,
    pub icon_path: Option<PathBuf>,
    pub pixmap: Option<Pixmap>,
    service: String,
    path: String,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq)]
pub struct Pixmap {
    pub width: usize,
    pub height: usize,
    pub rgba: Arc<[u8]>,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
enum Event {
    Upsert(Item),
    Remove(String),
    Menu { id: String, entries: Vec<MenuEntry> },
    Unavailable,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
enum Command {
    Refresh,
    Activate(String),
    Secondary(String),
    Context(String),
    MenuEvent(String, i32),
    Scroll(String, i32),
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq)]
struct MenuEntry {
    id: i32,
    label: String,
    enabled: bool,
    separator: bool,
}

#[cfg(target_os = "linux")]
pub struct Tray {
    events: Arc<Mutex<Receiver<Event>>>,
    commands: Arc<SyncSender<Command>>,
    items: Vec<Item>,
    textures: HashMap<String, TextureHandle>,
    menus: HashMap<String, Vec<MenuEntry>>,
    unavailable: bool,
}

#[cfg(not(target_os = "linux"))]
pub struct Tray;

impl Default for Tray {
    fn default() -> Self {
        // StatusArea is created before egui provides a Context.  Keep this
        // inert until the application factory explicitly starts one worker.
        Self::empty()
    }
}

impl Tray {
    #[cfg(target_os = "linux")]
    fn empty() -> Self {
        let (_event_tx, event_rx) = mpsc::sync_channel(128);
        let (command_tx, _command_rx) = mpsc::sync_channel(128);
        Self {
            events: Arc::new(Mutex::new(event_rx)),
            commands: Arc::new(command_tx),
            items: Vec::new(),
            textures: HashMap::new(),
            menus: HashMap::new(),
            unavailable: false,
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn empty() -> Self {
        Self
    }

    #[cfg(target_os = "linux")]
    pub fn new(ctx: Context) -> Self {
        let (event_tx, event_rx) = mpsc::sync_channel(128);
        let (command_tx, command_rx) = mpsc::sync_channel(128);
        let command_tx = Arc::new(command_tx);
        let wake = Arc::downgrade(&command_tx);
        std::thread::Builder::new()
            .name("vetrune-status-notifier".into())
            .spawn(move || run_worker(event_tx, command_rx, wake, ctx))
            .ok();
        Self {
            events: Arc::new(Mutex::new(event_rx)),
            commands: command_tx,
            items: Vec::new(),
            textures: HashMap::new(),
            menus: HashMap::new(),
            unavailable: false,
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn new(_ctx: Context) -> Self {
        Self
    }

    #[cfg(target_os = "linux")]
    pub fn poll(&mut self, ctx: &Context) {
        let Ok(receiver) = self.events.lock() else {
            return;
        };
        let mut pending = Vec::new();
        loop {
            match receiver.try_recv() {
                Ok(event) => pending.push(event),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        drop(receiver);
        let changed = !pending.is_empty();
        for event in pending {
            match event {
                Event::Upsert(item) => {
                    self.items.retain(|old| old.id != item.id);
                    self.items.push(item);
                    self.items.sort_by(|a, b| a.id.cmp(&b.id));
                    self.textures.clear();
                }
                Event::Remove(id) => {
                    self.items.retain(|item| item.id != id);
                    self.textures
                        .retain(|key, _| !key.starts_with(&format!("{id}:")));
                    self.menus.remove(&id);
                }
                Event::Menu { id, entries } => {
                    self.menus.insert(id, entries);
                }
                Event::Unavailable => self.unavailable = true,
            }
        }
        if changed {
            ctx.request_repaint();
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn poll(&mut self, _ctx: &Context) {}

    #[cfg(target_os = "linux")]
    pub fn show(&mut self, ui: &mut Ui) {
        for item in self.items.clone() {
            if item.status == "Passive" {
                continue;
            }
            let (rect, response) = ui.allocate_exact_size(vec2(27., 28.), Sense::click());
            let hover = ui.ctx().animate_bool(response.id, response.hovered());
            if hover > 0.01 {
                ui.painter()
                    .rect_filled(rect, 6., Color32::from_white_alpha((32. * hover) as u8));
            }
            if let Some(texture) = self.texture(ui.ctx(), &item) {
                ui.put(
                    rect.shrink(5.),
                    Image::new(texture).fit_to_exact_size(Vec2::splat(18.)),
                );
            } else {
                crate::glyph::draw(ui.painter(), rect.center(), 17., "grid", Color32::WHITE);
            }
            let response = response.on_hover_text(if item.title.is_empty() {
                &item.id
            } else {
                &item.title
            });
            let commands = self.commands.clone();
            let item_id = item.id.clone();
            let menu = self.menus.get(&item.id).cloned().unwrap_or_default();
            response.context_menu(|menu_ui| {
                if menu.is_empty() {
                    menu_ui.label(crate::i18n::tr("tray.no_menu"));
                    if menu_ui.button(crate::i18n::tr("tray.show")).clicked() {
                        let _ = commands.try_send(Command::Activate(item_id.clone()));
                        menu_ui.close();
                    }
                    if menu_ui.button(crate::i18n::tr("tray.open_menu")).clicked() {
                        let _ = commands.try_send(Command::Context(item_id.clone()));
                        menu_ui.close();
                    }
                } else {
                    for entry in &menu {
                        if entry.separator {
                            menu_ui.separator();
                            continue;
                        }
                        let hit = menu_ui.add_enabled(entry.enabled, Button::new(&entry.label));
                        if hit.clicked() {
                            let _ =
                                commands.try_send(Command::MenuEvent(item_id.clone(), entry.id));
                            menu_ui.close();
                        }
                    }
                }
            });
            if response.clicked() {
                let _ = self.commands.try_send(Command::Activate(item.id.clone()));
            }
            if response.secondary_clicked() {
                let _ = self.commands.try_send(Command::Context(item.id.clone()));
            }
            if response.middle_clicked() {
                let _ = self.commands.try_send(Command::Secondary(item.id.clone()));
            }
            if response.dragged() {
                let delta = response.drag_delta().y as i32;
                if delta != 0 {
                    let _ = self
                        .commands
                        .try_send(Command::Scroll(item.id.clone(), delta));
                }
            }
            if response.hovered() {
                let delta = ui.input(|input| input.raw_scroll_delta.y).round() as i32;
                if delta != 0 {
                    let _ = self
                        .commands
                        .try_send(Command::Scroll(item.id.clone(), delta));
                }
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn show(&mut self, _ui: &mut Ui) {}

    #[cfg(target_os = "linux")]
    fn texture(&mut self, ctx: &Context, item: &Item) -> Option<&TextureHandle> {
        let key = format!(
            "{}:{}:{}",
            item.id,
            item.icon_name,
            item.pixmap.as_ref().map_or(0, |p| p.rgba.len())
        );
        if !self.textures.contains_key(&key) {
            let image = item
                .pixmap
                .as_ref()
                .map(|p| ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.rgba))
                .or_else(|| {
                    let path = item.icon_path.as_deref()?;
                    let mut reader = image::ImageReader::open(path)
                        .ok()?
                        .with_guessed_format()
                        .ok()?;
                    let mut limits = image::Limits::default();
                    limits.max_image_width = Some(512);
                    limits.max_image_height = Some(512);
                    limits.max_alloc = Some(8 * 1024 * 1024);
                    reader.limits(limits);
                    let rgba = reader.decode().ok()?.to_rgba8();
                    Some(ColorImage::from_rgba_unmultiplied(
                        [rgba.width() as usize, rgba.height() as usize],
                        rgba.as_raw(),
                    ))
                })?;
            self.textures.insert(
                key.clone(),
                ctx.load_texture(key.clone(), image, TextureOptions::LINEAR),
            );
        }
        self.textures.get(&key)
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
struct Registry {
    wake: std::sync::Weak<SyncSender<Command>>,
    items: Arc<Mutex<HashMap<String, Registered>>>,
    host_registered: Arc<Mutex<bool>>,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
struct Registered {
    id: String,
    service: String,
    path: String,
    misses: u8,
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "org.kde.StatusNotifierWatcher", spawn = true)]
impl Registry {
    #[zbus(signal)]
    async fn status_notifier_item_registered(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let sender = header.sender().map(|name| name.to_string());
        let id = register_name(&self.items, &service, sender.as_deref()).ok_or_else(|| {
            zbus::fdo::Error::InvalidArgs("Invalid or excessive tray registration".into())
        })?;
        // Register before waking the worker. A full queue already guarantees
        // a refresh, even if the first registration races with going idle.
        if let Some(tx) = self.wake.upgrade() {
            let _ = tx.try_send(Command::Refresh);
        }
        let _ = emitter.status_notifier_item_registered(&id).await;
        Ok(())
    }

    fn register_status_notifier_host(&self, _host: String) -> zbus::fdo::Result<()> {
        if let Ok(mut registered) = self.host_registered.lock() {
            *registered = true;
        }
        Ok(())
    }

    #[zbus(property, name = "RegisteredStatusNotifierItems")]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items
            .lock()
            .map(|items| items.values().map(|item| item.id.clone()).collect())
            .unwrap_or_default()
    }

    #[zbus(property, name = "IsStatusNotifierHostRegistered")]
    fn is_status_notifier_host_registered(&self) -> bool {
        self.host_registered
            .lock()
            .map(|value| *value)
            .unwrap_or(false)
    }

    #[zbus(property, name = "ProtocolVersion")]
    fn protocol_version(&self) -> i32 {
        0
    }
}

#[cfg(target_os = "linux")]
fn run_worker(
    events: SyncSender<Event>,
    commands: Receiver<Command>,
    wake: std::sync::Weak<SyncSender<Command>>,
    ctx: Context,
) {
    use zbus::blocking::{Proxy, connection::Builder};
    let registry = Arc::new(Mutex::new(HashMap::<String, Registered>::new()));
    let host_registered = Arc::new(Mutex::new(false));
    let service = Registry {
        wake,
        items: registry.clone(),
        host_registered: host_registered.clone(),
    };
    let Ok(builder) = Builder::session() else {
        let _ = events.try_send(Event::Unavailable);
        ctx.request_repaint();
        return;
    };
    let Ok(connection) = builder
        .method_timeout(Duration::from_secs(2))
        .serve_at("/StatusNotifierWatcher", service)
        .and_then(|b| b.build())
    else {
        let _ = events.try_send(Event::Unavailable);
        ctx.request_repaint();
        return;
    };
    let mut owns_watcher = claim_watcher(&connection);
    if owns_watcher {
        if let Ok(mut host) = host_registered.lock() {
            *host = true;
        }
    }
    if !owns_watcher {
        let proxy = Proxy::new(
            &connection,
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        );
        if let Ok(proxy) = proxy {
            // Register the connection's unique owner rather than a fixed
            // well-known name.  Multiple Vetrune sessions can therefore
            // coexist without one host clobbering another on the bus.
            let host = connection
                .unique_name()
                .map(ToString::to_string)
                .unwrap_or_else(|| ":vetrune".to_owned());
            let _ = proxy.call::<_, _, ()>("RegisterStatusNotifierHost", &(host,));
        }
    }
    let mut known = HashMap::<String, Item>::new();
    loop {
        // If the session's previous watcher disappeared, take over the
        // well-known name instead of leaving indicators without a watcher.
        if !owns_watcher && claim_watcher(&connection) {
            owns_watcher = true;
            if let Ok(mut host) = host_registered.lock() {
                *host = true;
            }
        }
        if !owns_watcher {
            if let Ok(watcher) = Proxy::new(
                &connection,
                "org.kde.StatusNotifierWatcher",
                "/StatusNotifierWatcher",
                "org.kde.StatusNotifierWatcher",
            ) {
                if let Ok(names) =
                    watcher.get_property::<Vec<String>>("RegisteredStatusNotifierItems")
                {
                    let current: std::collections::HashSet<_> = names
                        .iter()
                        .filter_map(|n| register_name(&registry, n, None))
                        .collect();
                    let stale = registry
                        .lock()
                        .map(|items| {
                            items
                                .keys()
                                .filter(|id| !current.contains(*id))
                                .cloned()
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    for id in stale {
                        remove_registered(&registry, &events, &ctx, &id);
                        known.remove(&id);
                    }
                }
            }
        }
        // Our watcher wakes on registration. Keep the fallback poll for
        // external watchers and clients that omit icon change signals.
        let idle = owns_watcher && registry.lock().is_ok_and(|items| items.is_empty());
        let command = if idle {
            let Ok(command) = commands.recv() else { break };
            Some(command)
        } else {
            match commands.recv_timeout(Duration::from_secs(2)) {
                Ok(command) => Some(command),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        };
        if let Some(command) = command {
            handle_command(&connection, &registry, &events, &ctx, command);
        }
        while let Ok(command) = commands.try_recv() {
            handle_command(&connection, &registry, &events, &ctx, command);
        }
        refresh(&connection, &registry, &events, &ctx, &mut known);
    }
}

#[cfg(target_os = "linux")]
fn claim_watcher(connection: &zbus::blocking::Connection) -> bool {
    use zbus::fdo::{RequestNameFlags, RequestNameReply};
    matches!(
        connection.request_name_with_flags(
            "org.kde.StatusNotifierWatcher",
            RequestNameFlags::DoNotQueue.into(),
        ),
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner)
    )
}

#[cfg(target_os = "linux")]
fn handle_command(
    connection: &zbus::blocking::Connection,
    registry: &Arc<Mutex<HashMap<String, Registered>>>,
    events: &SyncSender<Event>,
    ctx: &Context,
    command: Command,
) {
    use zbus::blocking::Proxy;
    let item = registry.lock().ok().and_then(|items| match &command {
        Command::Refresh => None,
        Command::Activate(id)
        | Command::Secondary(id)
        | Command::Context(id)
        | Command::MenuEvent(id, _)
        | Command::Scroll(id, _) => items.get(id).cloned(),
    });
    let Some(item) = item else { return };
    let Ok(proxy) = Proxy::new(
        connection,
        item.service.as_str(),
        item.path.as_str(),
        // This is the protocol's well-known interface name.  It does not add
        // a KDE/Qt dependency and does not mean the shell links to KDE code.
        "org.kde.StatusNotifierItem",
    ) else {
        return;
    };
    match command {
        Command::Refresh => return,
        Command::Activate(_) => {
            let _ = proxy.call::<_, _, ()>("Activate", &(0i32, 0i32));
        }
        Command::Secondary(_) => {
            let _ = proxy.call::<_, _, ()>("SecondaryActivate", &(0i32, 0i32));
        }
        Command::Context(_) => {
            if !fetch_menu(connection, events, ctx, &item, &proxy) {
                // Legacy indicators without a DBusMenu still receive the
                // protocol-defined context-menu request as a fallback.
                let _ = proxy.call::<_, _, ()>("ContextMenu", &(0i32, 0i32));
            }
        }
        Command::MenuEvent(_, menu_id) => {
            let Ok(menu_path) = proxy.get_property::<zbus::zvariant::OwnedObjectPath>("Menu")
            else {
                return;
            };
            let Ok(menu_proxy) = Proxy::new(
                connection,
                item.service.as_str(),
                menu_path.as_str(),
                "com.canonical.dbusmenu",
            ) else {
                return;
            };
            let _ = menu_proxy.call::<_, _, ()>(
                "Event",
                &(menu_id, "clicked", zbus::zvariant::Value::from(""), 0u32),
            );
        }
        Command::Scroll(_, delta) => {
            let _ = proxy.call::<_, _, ()>("Scroll", &(delta, "vertical"));
        }
    }
}

#[cfg(target_os = "linux")]
type MenuNode = (
    i32,
    HashMap<String, zbus::zvariant::OwnedValue>,
    Vec<zbus::zvariant::OwnedValue>,
);

#[cfg(target_os = "linux")]
fn fetch_menu(
    connection: &zbus::blocking::Connection,
    events: &SyncSender<Event>,
    ctx: &Context,
    item: &Registered,
    item_proxy: &zbus::blocking::Proxy<'_>,
) -> bool {
    use zbus::blocking::Proxy;

    let Ok(menu_path) = item_proxy.get_property::<zbus::zvariant::OwnedObjectPath>("Menu") else {
        return false;
    };
    let Ok(menu_proxy) = Proxy::new(
        connection,
        item.service.as_str(),
        menu_path.as_str(),
        "com.canonical.dbusmenu",
    ) else {
        return false;
    };
    // Ayatana indicators commonly require AboutToShow before returning the
    // current layout.  An unsupported method is harmless; GetLayout remains
    // the compatibility path used by older AppIndicators.
    let _ = menu_proxy.call::<_, _, bool>("AboutToShow", &(0i32,));
    let properties = vec![
        "label".to_owned(),
        "enabled".to_owned(),
        "visible".to_owned(),
        "type".to_owned(),
        "children-display".to_owned(),
    ];
    let Ok((_, _, children)) =
        menu_proxy.call::<_, _, MenuNode>("GetLayout", &(0i32, -1i32, properties))
    else {
        return false;
    };
    let entries = children
        .into_iter()
        .filter_map(parse_menu_entry)
        .take(64)
        .collect::<Vec<_>>();
    if events
        .try_send(Event::Menu {
            id: item.id.clone(),
            entries,
        })
        .is_ok()
    {
        ctx.request_repaint();
    }
    true
}

#[cfg(target_os = "linux")]
fn parse_menu_entry(value: zbus::zvariant::OwnedValue) -> Option<MenuEntry> {
    let (id, properties, _children): MenuNode = value.try_into().ok()?;
    let visible = menu_property::<bool>(&properties, "visible").unwrap_or(true);
    if !visible {
        return None;
    }
    let kind = menu_property::<String>(&properties, "type").unwrap_or_default();
    if kind == "separator" {
        return Some(MenuEntry {
            id,
            label: String::new(),
            enabled: false,
            separator: true,
        });
    }
    let label = menu_property::<String>(&properties, "label")
        .map(|label| clean_menu_label(&label))
        .filter(|label| !label.is_empty())?;
    Some(MenuEntry {
        id,
        label,
        enabled: menu_property::<bool>(&properties, "enabled").unwrap_or(true),
        separator: false,
    })
}

#[cfg(target_os = "linux")]
fn menu_property<T>(
    properties: &HashMap<String, zbus::zvariant::OwnedValue>,
    name: &str,
) -> Option<T>
where
    T: TryFrom<zbus::zvariant::OwnedValue>,
{
    properties
        .get(name)
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| T::try_from(value).ok())
}

#[cfg(target_os = "linux")]
fn clean_menu_label(label: &str) -> String {
    label
        .chars()
        .filter(|character| !character.is_control())
        .take(128)
        .collect()
}

#[cfg(target_os = "linux")]
fn register_name(
    registry: &Arc<Mutex<HashMap<String, Registered>>>,
    name: &str,
    sender: Option<&str>,
) -> Option<String> {
    if name.len() > 1024 {
        return None;
    }
    let (service, path) = if name.starts_with('/') {
        (sender.unwrap_or(name).to_owned(), name.to_owned())
    } else if let Some((service, path)) = name.split_once('/') {
        (service.to_owned(), format!("/{path}"))
    } else {
        (name.to_owned(), "/StatusNotifierItem".to_owned())
    };
    zbus::names::BusName::try_from(service.as_str()).ok()?;
    zbus::zvariant::ObjectPath::try_from(path.as_str()).ok()?;
    let id = format!("{service}{path}");
    let mut items = registry.lock().ok()?;
    if items.len() >= 128 && !items.contains_key(&id) {
        return None;
    }
    items.entry(id.clone()).or_insert_with(|| Registered {
        id: id.clone(),
        service,
        path,
        misses: 0,
    });
    Some(id)
}

#[cfg(target_os = "linux")]
fn refresh(
    connection: &zbus::blocking::Connection,
    registry: &Arc<Mutex<HashMap<String, Registered>>>,
    events: &SyncSender<Event>,
    ctx: &Context,
    known: &mut HashMap<String, Item>,
) {
    let list = registry
        .lock()
        .map(|items| items.values().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    for registered in list {
        if owner_present(connection, &registered.service) == Some(false) {
            if let Some(removed) = remove_registered(registry, events, ctx, &registered.id) {
                known.remove(&removed.id);
                emit_unregistered(connection, &removed);
            }
            continue;
        }
        // Some StatusNotifierItem clients only expose IconName and ToolTip.
        // One GetAll avoids separate round-trips and tolerates missing Title.
        let props = connection
            .call_method(
                Some(registered.service.as_str()),
                registered.path.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &("org.kde.StatusNotifierItem",),
            )
            .and_then(|msg| {
                msg.body()
                    .deserialize::<HashMap<String, zbus::zvariant::OwnedValue>>()
            });
        let Ok(mut props) = props else {
            if let Some(removed) = mark_missed(registry, events, ctx, &registered.id) {
                known.remove(&removed.id);
                emit_unregistered(connection, &removed);
            }
            continue;
        };
        type Icons = Vec<(i32, i32, Vec<u8>)>;
        type Tip = (String, Icons, String, String);
        let title = menu_property::<String>(&props, "Title")
            .filter(|s| !s.is_empty())
            .or_else(|| {
                props
                    .remove("ToolTip")
                    .and_then(|v| Tip::try_from(v).ok())
                    .map(|t| t.2)
            })
            .unwrap_or_default();
        let status = menu_property::<String>(&props, "Status").unwrap_or_else(|| "Active".into());
        let icon_name = menu_property::<String>(&props, "IconName").unwrap_or_default();
        let theme_path = menu_property::<String>(&props, "IconThemePath");
        let pixmap = props
            .remove("IconPixmap")
            .and_then(|v| Icons::try_from(v).ok())
            .and_then(select_pixmap);
        let item = Item {
            id: registered.id.clone(),
            title,
            status,
            icon_name: icon_name.clone(),
            icon_path: resolve_icon(&icon_name, theme_path.as_deref()),
            pixmap,
            service: registered.service.clone(),
            path: registered.path.clone(),
        };
        if known.get(&item.id) != Some(&item) {
            if events.try_send(Event::Upsert(item.clone())).is_ok() {
                ctx.request_repaint();
                known.insert(item.id.clone(), item);
            }
        }
        if let Ok(mut items) = registry.lock() {
            if let Some(current) = items.get_mut(&registered.id) {
                current.misses = 0;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn emit_unregistered(connection: &zbus::blocking::Connection, item: &Registered) {
    let _ = connection.emit_signal(
        None::<&str>,
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "StatusNotifierItemUnregistered",
        &item.id,
    );
}

#[cfg(target_os = "linux")]
fn owner_present(connection: &zbus::blocking::Connection, service: &str) -> Option<bool> {
    use zbus::blocking::Proxy;
    let proxy = Proxy::new(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .ok()?;
    proxy.call::<_, _, bool>("NameHasOwner", &(service,)).ok()
}

#[cfg(target_os = "linux")]
fn remove_registered(
    registry: &Arc<Mutex<HashMap<String, Registered>>>,
    events: &SyncSender<Event>,
    ctx: &Context,
    id: &str,
) -> Option<Registered> {
    let removed = registry.lock().ok()?.remove(id)?;
    if events.send(Event::Remove(id.to_owned())).is_ok() {
        ctx.request_repaint();
    }
    Some(removed)
}

#[cfg(target_os = "linux")]
fn mark_missed(
    registry: &Arc<Mutex<HashMap<String, Registered>>>,
    events: &SyncSender<Event>,
    ctx: &Context,
    id: &str,
) -> Option<Registered> {
    let should_remove = registry
        .lock()
        .ok()
        .and_then(|mut items| {
            let item = items.get_mut(id)?;
            item.misses = item.misses.saturating_add(1);
            Some(item.misses >= 4)
        })
        .unwrap_or(false);
    if should_remove {
        remove_registered(registry, events, ctx, id)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn select_pixmap(mut pixmaps: Vec<(i32, i32, Vec<u8>)>) -> Option<Pixmap> {
    pixmaps.retain(|(w, h, bytes)| {
        *w > 0
            && *h > 0
            && *w <= 256
            && *h <= 256
            && bytes.len() >= (*w as usize).saturating_mul(*h as usize).saturating_mul(4)
    });
    let (width, height, bytes) = pixmaps
        .into_iter()
        .min_by_key(|(w, h, _)| (*w - 24).unsigned_abs() + (*h - 24).unsigned_abs())?;
    let expected = (width as usize) * (height as usize) * 4;
    let mut rgba = Vec::with_capacity(expected);
    for pixel in bytes[..expected].chunks_exact(4) {
        rgba.extend_from_slice(&[pixel[1], pixel[2], pixel[3], pixel[0]]);
    }
    Some(Pixmap {
        width: width as usize,
        height: height as usize,
        rgba: rgba.into(),
    })
}

#[cfg(target_os = "linux")]
fn resolve_icon(name: &str, theme_path: Option<&str>) -> Option<PathBuf> {
    if name.is_empty()
        || name.len() > 200
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
    {
        return None;
    }
    let mut bases = Vec::new();
    if let Some(path) = theme_path
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .filter(|path| trusted_icon_root(path))
    {
        bases.push(path);
    }
    if let Ok(data) = std::env::var("XDG_DATA_HOME") {
        bases.push(PathBuf::from(data).join("icons"));
    }
    bases.extend([
        PathBuf::from("/usr/share/icons"),
        PathBuf::from("/usr/share/pixmaps"),
    ]);
    for base in bases {
        for suffix in ["", ".png", ".svg"] {
            let candidate = base.join(format!("{name}{suffix}"));
            if !candidate.extension().is_some_and(|ext| ext == "svg") {
                if let Some(path) = trusted_icon_file(&candidate) {
                    return Some(path);
                }
            }
            for size in ["16x16", "22x22", "24x24", "32x32", "48x48", "scalable"] {
                for group in ["status", "apps", "panel", "places"] {
                    let candidate = base
                        .join("hicolor")
                        .join(size)
                        .join(group)
                        .join(format!("{name}{suffix}"));
                    if !candidate.extension().is_some_and(|ext| ext == "svg") {
                        if let Some(path) = trusted_icon_file(&candidate) {
                            return Some(path);
                        }
                    }
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn trusted_icon_root(path: &Path) -> bool {
    let standard = [Path::new("/usr/share"), Path::new("/usr/local/share")];
    if standard.iter().any(|root| path.starts_with(root)) {
        return true;
    }
    if let Ok(data) = std::env::var("XDG_DATA_HOME") {
        return path.starts_with(Path::new(&data));
    }
    false
}

#[cfg(target_os = "linux")]
fn trusted_icon_file(path: &Path) -> Option<PathBuf> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    let mut roots = vec![
        PathBuf::from("/usr/share"),
        PathBuf::from("/usr/local/share"),
    ];
    if let Ok(data) = std::env::var("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data));
    }
    roots
        .into_iter()
        .filter_map(|root| root.canonicalize().ok())
        .any(|root| canonical.starts_with(root))
        .then_some(canonical)
}
