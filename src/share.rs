//! The presenter owns the lease. Closing its descriptor releases quiet mode
//! even if the presenter crashes. Neither the PIN nor the source is persisted.
pub(crate) mod projector;
use crate::i18n::tr;
use eframe::egui::*;
use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

pub const ID: &str = "vetrune-share";
pub const TITLE: &str = "Vetrune Share";
pub fn launch() -> io::Result<()> {
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .arg("--share")
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn path() -> Option<PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let meta = runtime.metadata().ok()?;
    if !runtime.is_absolute()
        || !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
    {
        return None;
    }
    let mut key = DefaultHasher::new();
    std::env::var_os("VETRUNE_SOCKET")?.hash(&mut key);
    Some(runtime.join(format!("vetrune-share-{:x}", key.finish())))
}

pub(crate) struct Lease(File);
impl Lease {
    pub fn start(viewers: Option<usize>) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path().ok_or_else(|| io::Error::other("missing private runtime directory"))?)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("invalid lease"));
        }
        file.try_lock().map_err(io::Error::other)?;
        file.write_all_at(&[viewers.map_or(255, |n| n as u8), 0], 0)?;
        Ok(Self(file))
    }
    pub fn update(&self, viewers: usize) -> io::Result<()> {
        self.0.write_all_at(&[viewers as u8], 0)
    }
    pub fn stopped(&self) -> bool {
        let mut byte = [0];
        self.0.read_exact_at(&mut byte, 1).is_err() || byte[0] != 0
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // IN_CLOSE_WRITE can be delivered before the kernel releases flock.
        // Unlock explicitly, then closing the descriptor wakes the panel.
        let _ = self.0.unlock();
    }
}

#[derive(Default)]
pub struct Indicator {
    watch: crate::watch::Watch,
    path: Option<PathBuf>,
    status: Option<u8>,
    checked: Option<std::time::Instant>,
}
impl Indicator {
    pub fn update(&mut self, ctx: &Context) -> bool {
        if self.path.is_none() {
            self.path = path();
        }
        let Some(path) = &self.path else { return false };
        let recheck = std::time::Duration::from_secs(1);
        if self.watch.update(ctx, std::slice::from_ref(path))
            || (self.status.is_some() && self.checked.is_none_or(|last| last.elapsed() >= recheck))
        {
            self.checked = Some(std::time::Instant::now());
            self.status = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .ok()
                .and_then(|file| {
                    if !matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
                        return None;
                    }
                    let mut status = [0];
                    file.read_exact_at(&mut status, 0).ok()?;
                    Some(status[0])
                });
        }
        if self.status.is_some() {
            ctx.request_repaint_after(recheck.saturating_sub(self.checked.unwrap().elapsed()));
        }
        self.status.is_some()
    }
    pub fn button(&self, ui: &mut Ui) {
        let active = self.status.is_some();
        let (r, h) =
            ui.allocate_exact_size(vec2(if active { 72. } else { 27. }, 27.), Sense::click());
        h.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, TITLE));
        if active || h.hovered() {
            ui.painter().rect_filled(
                r,
                8,
                if active {
                    Color32::from_rgb(177, 39, 63)
                } else {
                    Color32::from_white_alpha(38)
                },
            );
        }
        crate::glyph::draw(
            ui.painter(),
            r.left_center() + vec2(14., 0.),
            18.,
            "monitor",
            Color32::WHITE,
        );
        if let Some(n) = self.status {
            if n != 255 {
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    n.to_string(),
                    FontId::proportional(13.),
                    Color32::WHITE,
                );
            }
            let stop = Rect::from_center_size(r.right_center() - vec2(12., 0.), Vec2::splat(22.));
            let response = ui.interact(stop, ui.id().with("share-stop"), Sense::click());
            response
                .widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tr("teleport.stop")));
            ui.painter().rect_filled(stop.shrink(5.), 2, Color32::WHITE);
            if response.on_hover_text(tr("teleport.stop")).clicked()
                && let Some(path) = &self.path
                && let Ok(f) = OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(path)
            {
                let _ = f.write_all_at(&[1], 1);
            }
        }
        if h.on_hover_text(tr("share.title")).clicked() {
            let _ = launch();
        }
    }
}

#[derive(Default)]
pub struct Join {
    address: String,
    pending: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    error: String,
}
impl Join {
    pub fn ui(&mut self, ui: &mut Ui) {
        if let Some(rx) = &self.pending
            && let Ok(result) = rx.try_recv()
        {
            self.error = result.err().unwrap_or_default();
            self.pending = None;
        }
        ui.add_space(18.);
        ui.heading(tr("share.join"));
        ui.label(tr("share.joinHint"));
        ui.add_space(12.);
        let mut start = None;
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            if ui
                .add(crate::theme::palette().primary_action(tr("share.invite")))
                .clicked()
            {
                start = Some(None);
            }
            ui.add_space(15.);
            ui.label(tr("share.orLink"));
            let edit = ui.add(
                TextEdit::singleline(&mut self.address)
                    .hint_text("https://192.168.1.20:39743/")
                    .desired_width(400.)
                    .char_limit(96),
            );
            if ui.add(vetrune_ui::action(tr("share.open"))).clicked()
                || edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
            {
                start = Some(Some(self.address.trim().to_string()));
            }
        });
        if let Some(input) = start {
            self.error.clear();
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending = Some(rx);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(open(input));
                ctx.request_repaint();
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(Color32::from_rgb(169, 45, 61), &self.error);
        }
    }
}
fn open(input: Option<String>) -> Result<(), String> {
    let invalid = || tr("share.invalid").to_owned();
    let url = if let Some(address) = input {
        let ip = address
            .strip_prefix("https://")
            .and_then(|s| s.strip_suffix('/').unwrap_or(s).strip_suffix(":39743"))
            .and_then(|s| s.parse::<std::net::Ipv4Addr>().ok())
            .ok_or_else(invalid)?;
        if !crate::teleport::lan::interfaces()
            .iter()
            .any(|lan| lan.permits(ip))
        {
            return Err(invalid());
        }
        format!("https://{ip}:39743/")
    } else {
        let Some(path) = crate::portal::select_file(ID, "share.invite")? else {
            return Ok(());
        };
        // Never open arbitrary user-supplied HTML. Extract the invitation
        // data, validate it, and regenerate the page from our local template.
        let safe = crate::teleport::session::import_invitation(&path).map_err(|_| invalid())?;
        url::Url::from_file_path(safe)
            .map_err(|_| invalid())?
            .to_string()
    };
    let status = std::process::Command::new("xdg-open")
        .arg(url)
        .status()
        .map_err(|_| tr("share.browser").to_owned())?;
    if status.success() {
        Ok(())
    } else {
        Err(tr("share.browser").into())
    }
}
