//! FileChooser backend. The session portal alone mediates access to the selected files.
//! Each active request has a private dialog process, pipe pair and cancellation channel.
mod chooser;
#[cfg(target_os = "linux")]
mod parent;
#[cfg(not(target_os = "linux"))]
mod parent {
    pub(super) struct Binding;
    impl Binding {
        pub(super) fn attach(_parent: &str, _cc: &eframe::CreationContext<'_>) -> Option<Self> {
            None
        }
    }
}
pub(crate) mod settings;
mod share;
pub fn share_display() -> eframe::Result {
    share::run()
}

#[derive(Clone, Serialize, Deserialize)]
struct Consent {
    subtitle: String,
    body: String,
    deny: String,
}
use async_process::{Command, Stdio};
use futures_lite::{AsyncWriteExt, future};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use zbus::{
    Connection, fdo,
    message::Header,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const NAME: &str = "org.freedesktop.impl.portal.desktop.vetrune";
const ROOT: &str = "/org/freedesktop/portal/desktop";
type Dict = HashMap<String, OwnedValue>;
type Reply = (u32, Dict);
type Filter = (String, Vec<(u32, String)>);
type Choice = (String, String, Vec<(String, String)>, String);

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
enum Mode {
    Open,
    Save,
    Batch,
}
#[derive(Serialize, Deserialize)]
struct Options {
    consent: Option<Consent>,
    app: String,
    /// XDG portal window identifier (`wayland:<xdg-foreign handle>` or
    /// `x11:<XID>`). Keep it with the request all the way to the native
    /// chooser instead of dropping it at the D-Bus boundary.
    parent_window: String,
    title: String,
    modal: bool,
    mode: Mode,
    accept: String,
    multiple: bool,
    directory: bool,
    folder: Vec<u8>,
    file: Vec<u8>,
    name: String,
    files: Vec<Vec<u8>>,
    filters: Vec<Filter>,
    filter: usize,
    choices: Vec<Choice>,
}
#[derive(Serialize, Deserialize)]
struct Selection {
    uris: Vec<String>,
    filter: Option<Filter>,
    choices: Vec<(String, String)>,
}

fn take<T: TryFrom<OwnedValue> + Default>(opts: &mut Dict, k: &str) -> T {
    opts.remove(k)
        .and_then(|v| v.try_into().ok())
        .unwrap_or_default()
}

impl Options {
    fn new(mode: Mode, app: String, parent_window: String, title: String, mut opts: Dict) -> Self {
        let modal = if opts.contains_key("modal") {
            take(&mut opts, "modal")
        } else {
            true
        };
        let mut filters: Vec<Filter> = take(&mut opts, "filters");
        let mut filter = 0;
        if let Some(current) = opts
            .remove("current_filter")
            .and_then(|f| Filter::try_from(f).ok())
        {
            if filters.is_empty() {
                filters.push(current);
            } else {
                filter = filters.iter().position(|f| *f == current).unwrap_or(0);
            }
        }
        Self {
            consent: None,
            app,
            parent_window,
            title,
            modal,
            mode,
            filter,
            filters,
            accept: take(&mut opts, "accept_label"),
            multiple: mode == Mode::Open && take(&mut opts, "multiple"),
            directory: mode == Mode::Open && take(&mut opts, "directory"),
            name: take(&mut opts, "current_name"),
            folder: take(&mut opts, "current_folder"),
            file: take(&mut opts, "current_file"),
            files: take(&mut opts, "files"),
            choices: take(&mut opts, "choices"),
        }
    }
}

pub fn start() {
    std::thread::spawn(|| {
        let settings = settings::Settings::new();
        let result = zbus::blocking::connection::Builder::session().and_then(|b| {
            b.name(NAME)?
                .serve_at(ROOT, Backend)?
                .serve_at(ROOT, Access)?
                .serve_at(ROOT, settings.clone())?
                .build()
        });
        let shared = std::env::var_os("VETRUNE_SYSTEMD_SESSION").is_some();
        if shared {
            // Start the frontend after registering our backend. A failed
            // portal must not prevent XDG autostart.
            let status = std::process::Command::new("systemctl")
                .args(["--user", "start", "--no-block", "vetrune-session.target"])
                .status();
            if !status.is_ok_and(|s| s.success()) {
                eprintln!("Vetrune session: could not start vetrune-session.target");
            }
        }
        if let Err(e) = result.and_then(|conn| {
            if !shared {
                // A private preview bus was created before the display existed.
                let vars: HashMap<String, String> = [
                    "WAYLAND_DISPLAY",
                    "DISPLAY",
                    "XAUTHORITY",
                    "XDG_CURRENT_DESKTOP",
                    "XDG_SESSION_TYPE",
                    "XDG_RUNTIME_DIR",
                    "PIPEWIRE_RUNTIME_DIR",
                    "QT_QPA_PLATFORM",
                    "ELECTRON_OZONE_PLATFORM_HINT",
                ]
                .into_iter()
                .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_owned(), v)))
                .collect();
                let _ = conn.call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "UpdateActivationEnvironment",
                    &(vars,),
                );
            }
            settings.watch(&conn)
        }) {
            eprintln!("Vetrune Desktop Portal: {e}");
        }
    });
}

struct Access;
#[zbus::interface(name = "org.freedesktop.impl.portal.Access")]
impl Access {
    #[allow(clippy::too_many_arguments)]
    #[zbus(out_args("response", "results"))]
    async fn access_dialog(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        subtitle: String,
        body: String,
        mut options: Dict,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] hdr: Header<'_>,
    ) -> fdo::Result<(u32, Dict)> {
        let deny = take(&mut options, "deny_label");
        let grant = take(&mut options, "grant_label");
        let mut opt = Options::new(Mode::Open, app_id, parent_window, title, options);
        opt.accept = grant;
        opt.consent = Some(Consent {
            subtitle,
            body,
            deny,
        });
        serve(conn, hdr, handle, opt).await
    }
}

struct Backend;
struct Request {
    owner: String,
    cancel: async_channel::Sender<()>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    async fn close(&self, #[zbus(header)] hdr: Header<'_>) -> fdo::Result<()> {
        if hdr.sender().map(|s| s.as_str()) != Some(self.owner.as_str()) {
            return Err(fdo::Error::AccessDenied("Unexpected request owner".into()));
        }
        let _ = self.cancel.try_send(());
        Ok(())
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl Backend {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        4
    }

    #[allow(clippy::too_many_arguments)]
    #[zbus(out_args("response", "results"))]
    async fn open_file(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Dict,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] hdr: Header<'_>,
    ) -> fdo::Result<(u32, Dict)> {
        serve(
            conn,
            hdr,
            handle,
            Options::new(Mode::Open, app_id, parent_window, title, options),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    #[zbus(out_args("response", "results"))]
    async fn save_file(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Dict,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] hdr: Header<'_>,
    ) -> fdo::Result<(u32, Dict)> {
        serve(
            conn,
            hdr,
            handle,
            Options::new(Mode::Save, app_id, parent_window, title, options),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    #[zbus(out_args("response", "results"))]
    async fn save_files(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Dict,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] hdr: Header<'_>,
    ) -> fdo::Result<(u32, Dict)> {
        serve(
            conn,
            hdr,
            handle,
            Options::new(Mode::Batch, app_id, parent_window, title, options),
        )
        .await
    }
}

async fn serve(
    conn: &Connection,
    hdr: Header<'_>,
    handle: OwnedObjectPath,
    options: Options,
) -> fdo::Result<Reply> {
    let bus = fdo::DBusProxy::new(conn).await?;
    let owner = bus
        .get_name_owner("org.freedesktop.portal.Desktop".try_into().unwrap())
        .await?;
    if hdr.sender().map(|s| s.as_str()) != Some(owner.as_str())
        || !handle
            .as_str()
            .starts_with("/org/freedesktop/portal/desktop/request/")
    {
        return Err(fdo::Error::AccessDenied(
            "Expected the desktop portal".into(),
        ));
    }
    let (cancel, rx) = async_channel::bounded(1);
    let server = conn.object_server();
    if !server
        .at(
            handle.clone(),
            Request {
                owner: owner.to_string(),
                cancel,
            },
        )
        .await?
    {
        return Err(fdo::Error::Failed("Duplicate request".into()));
    }
    let reply = future::or(
        async {
            let _ = rx.recv().await;
            (1, Dict::new())
        },
        async {
            match invoke(options).await {
                Ok(Some(result)) => (0, result),
                Ok(None) => (1, Dict::new()),
                Err(err) => {
                    eprintln!("Vetrune portal dialog: {err}");
                    (2, Dict::new())
                }
            }
        },
    )
    .await;
    let _ = server.remove::<Request, _>(handle).await;
    Ok(reply)
}

async fn invoke(
    options: Options,
) -> Result<Option<Dict>, Box<dyn std::error::Error + Send + Sync>> {
    // Keep the dialog protocol in sync with this process across a package
    // upgrade. The path returned by current_exe may already be unlinked.
    let mut command = Command::new("/proc/self/exe");
    command
        .arg("--portal-dialog")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn()?;
    let input = serde_json::to_vec(&options)?;
    child
        .stdin
        .take()
        .ok_or("missing pipe")?
        .write_all(&input)
        .await?;
    let out = child.output().await?;
    if !out.status.success() {
        return Err("dialog failed".into());
    }
    if out.stdout.is_empty() {
        return Ok(None);
    }
    let selected: Selection = serde_json::from_slice(&out.stdout)?;
    let mut result = Dict::new();
    if options.consent.is_none() {
        result.insert("uris".into(), Value::from(selected.uris).try_into()?);
    }
    if let Some(filter) = selected.filter {
        result.insert("current_filter".into(), Value::from(filter).try_into()?);
    }
    if !selected.choices.is_empty() {
        result.insert("choices".into(), Value::from(selected.choices).try_into()?);
    }
    Ok(Some(result))
}

/// Reuse the Vetrune chooser in a worker without a second GUI event loop.
pub(crate) fn vpn_file() -> Result<Option<std::path::PathBuf>, String> {
    let mut options = Options::new(
        Mode::Open,
        "vetrune-settings".into(),
        String::new(),
        crate::i18n::tr("vpn.import").into(),
        Dict::new(),
    );
    options.filters.push((
        "VPN (.conf, .ovpn)".into(),
        vec![(0, "*.conf".into()), (0, "*.ovpn".into())],
    ));
    let Some(mut result) = async_io::block_on(invoke(options)).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let uris: Vec<String> = take(&mut result, "uris");
    let file = uris
        .first()
        .and_then(|s| url::Url::parse(s).ok())
        .and_then(|url| url.to_file_path().ok())
        .ok_or_else(|| crate::i18n::tr("vpn.invalid_file").to_owned())?;
    Ok(Some(file))
}

pub(crate) fn nearby_file() -> Result<Option<std::path::PathBuf>, String> {
    select_file("vetrune-files", "nearby.choose")
}

pub(crate) fn select_file(
    app: &str,
    title: &'static str,
) -> Result<Option<std::path::PathBuf>, String> {
    let options = Options::new(
        Mode::Open,
        app.into(),
        String::new(),
        crate::i18n::tr(title).into(),
        Dict::new(),
    );
    let Some(mut result) = async_io::block_on(invoke(options)).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let uris: Vec<String> = take(&mut result, "uris");
    uris.first()
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.to_file_path().ok())
        .map(Some)
        .ok_or_else(|| crate::i18n::tr("nearby.invalid").to_owned())
}

/// Print and Scan share the native chooser. Saving never replaces a document.
pub(crate) fn print_file(scan: bool) -> Result<Option<std::path::PathBuf>, String> {
    let mut options = Options::new(
        if scan { Mode::Save } else { Mode::Open },
        "vetrune-print".into(),
        String::new(),
        crate::i18n::tr(if scan { "print.save" } else { "print.choose" }).into(),
        Dict::new(),
    );
    if scan {
        options.name = chrono::Local::now()
            .format("Scan-%Y-%m-%d-%H%M%S.pdf")
            .to_string();
    } else {
        options.filters.push((
            "PDF, PNG, JPEG, TXT".into(),
            ["*.pdf", "*.png", "*.jpg", "*.jpeg", "*.txt"]
                .into_iter()
                .map(|s| (0, s.to_owned()))
                .collect(),
        ));
    }
    let Some(mut result) = async_io::block_on(invoke(options)).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let uris: Vec<String> = take(&mut result, "uris");
    let mut path = uris
        .first()
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.to_file_path().ok())
        .ok_or_else(|| crate::i18n::tr("cups.invalid_file").to_owned())?;
    if scan
        && !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    {
        path.as_mut_os_string().push(".pdf");
    }
    Ok(Some(path))
}

pub fn dialog() -> eframe::Result {
    use std::io::Read;
    let Ok(options) = serde_json::from_reader(std::io::stdin().lock().take(4 * 1024 * 1024)) else {
        std::process::exit(2)
    };
    chooser::run(options)
}
