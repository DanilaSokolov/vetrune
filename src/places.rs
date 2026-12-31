//! Network locations belong to the login session, not to a Files window.
#[cfg(target_os = "linux")]
mod backend;
mod form;

use crate::i18n::tr;
use eframe::egui::{self, Context, Ui};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc,
};
use zeroize::Zeroizing;

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Protocol {
    #[default]
    Smb,
    Sftp,
    WebDav,
    Nfs,
}

impl Protocol {
    fn title(self) -> &'static str {
        match self {
            Self::Smb => "SMB",
            Self::Sftp => "SFTP",
            Self::WebDav => "WebDAV",
            Self::Nfs => "NFS",
        }
    }
}

// Only these fields can ever go into a bookmark or a session record.
#[derive(Default, Clone, Serialize, Deserialize)]
struct Place {
    protocol: Protocol,
    host: String,
    port: Option<u16>,
    path: String,
    user: String,
    label: String,
    domain: String,
}

impl Place {
    fn title(&self) -> &str {
        if self.label.is_empty() {
            self.path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.host)
        } else {
            &self.label
        }
    }
}

#[derive(Clone)]
struct Row {
    place: Place,
    root: PathBuf,
    mounted: bool,
    pinned: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct NetworkModeBookmark {
    pub id: String,
    pub name: String,
    pub mounted: bool,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Task {
    Connect(Place, Zeroizing<String>, bool),
    Disconnect(Place),
    Pin(Place, bool),
}

#[derive(Default)]
pub struct Places {
    rows: Vec<Row>,
    form: Option<form::Form>,
    message: String,
    job: Option<mpsc::Receiver<Result<Option<PathBuf>, String>>>,
    changed: bool,
}

pub fn check_path(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    backend::check_path(path)?;
    #[cfg(not(target_os = "linux"))]
    let _ = path;
    Ok(())
}

/// Return the names of saved Places for context selectors. A context stores
/// only this display name. Connecting a share still happens from Files, where
/// its password and explicit confirmation are available.
pub(crate) fn network_mode_bookmarks() -> Vec<NetworkModeBookmark> {
    #[cfg(target_os = "linux")]
    {
        let mut bookmarks: Vec<NetworkModeBookmark> = backend::rows()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row.pinned)
            .map(|row| NetworkModeBookmark {
                id: row.place.id(),
                name: row.place.title().to_owned(),
                mounted: row.mounted,
            })
            .collect();
        bookmarks.sort_unstable_by_key(|bookmark| bookmark.name.to_lowercase());
        bookmarks.dedup_by(|left, right| left.id == right.id);
        bookmarks
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// Files resolves the saved ID itself and asks before starting a new mount.
pub(crate) fn open_network_mode_bookmark(id: &str) -> io::Result<()> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut child = crate::session_proxy::command("vetrune-files")
        .arg("--place")
        .arg(id)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Save an SSH profile as a password-free Places bookmark. The password is
/// deliberately omitted so Files asks for it when the user explicitly opens
/// the bookmark. This is the bridge used by Terminal's "Open in Files" action.
pub fn save_sftp_bookmark(
    label: &str,
    host: &str,
    user: &str,
    port: u16,
    path: &str,
) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        let id = backend::save_sftp_bookmark(label, host, user, port, path)?;
        return open_network_mode_bookmark(&id);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (label, host, user, port, path);
        Err(io::Error::other(tr("device.linux")))
    }
}

impl Places {
    #[cfg(target_os = "linux")]
    pub fn open_saved(&mut self, id: &str) -> io::Result<Option<PathBuf>> {
        let row = backend::rows()?
            .into_iter()
            .find(|r| r.pinned && r.place.id() == id)
            .ok_or(io::ErrorKind::NotFound)?;
        if row.mounted {
            return Ok(Some(row.root));
        }
        self.form = Some(form::Form::new(row.place, true));
        Ok(None)
    }
    pub fn is_remote(&self, path: &Path) -> bool {
        #[cfg(target_os = "linux")]
        if backend::base().is_some_and(|dir| path.starts_with(dir)) {
            return true;
        }
        self.rows.iter().any(|row| path.starts_with(&row.root))
    }
    pub fn display_path(&self, path: &Path) -> Option<String> {
        let row = self.rows.iter().find(|row| path.starts_with(&row.root))?;
        let suffix = path.strip_prefix(&row.root).ok()?;
        let mut name = row.place.title().to_owned();
        if !suffix.as_os_str().is_empty() {
            name.push('/');
            name.push_str(&suffix.to_string_lossy());
        }
        Some(name)
    }
    pub fn modal(&self) -> bool {
        self.form.is_some()
    }
    pub fn add(&mut self) {
        if self.job.is_none() {
            self.form = Some(form::Form::new(Place::default(), true));
            self.message.clear();
        }
    }
    pub fn watch(&self, paths: &mut Vec<PathBuf>) {
        #[cfg(target_os = "linux")]
        if let Some(base) = backend::base() {
            paths.push(base.join("updates"));
            paths.push(crate::preferences::path("places"));
        }
        #[cfg(not(target_os = "linux"))]
        let _ = paths;
    }
    pub fn refresh(&mut self) {
        self.changed = true;
    }

    fn start(&mut self, ctx: &Context, task: Task) {
        if self.job.is_some() {
            return;
        }
        self.message.clear();
        let (send, recv) = mpsc::channel();
        self.job = Some(recv);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            let result = backend::execute(task);
            #[cfg(not(target_os = "linux"))]
            let result = {
                drop(task);
                Err(tr("device.linux").to_owned())
            };
            let _ = send.send(result);
            ctx.request_repaint();
        });
    }

    pub fn poll(&mut self, changed: bool, error: &mut String) -> (Option<PathBuf>, Vec<PathBuf>) {
        let mut open = None;
        if let Some(rx) = &self.job {
            let result = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(tr("places.failed").into())),
                _ => None,
            };
            if let Some(result) = result {
                self.job = None;
                self.changed = true;
                match result {
                    Ok(path) => {
                        self.form = None;
                        open = path;
                        error.clear();
                    }
                    Err(e) if self.form.is_some() => self.message = e,
                    Err(e) => *error = e,
                }
            }
        }
        if !changed && !self.changed {
            return (open, vec![]);
        }
        self.changed = false;
        #[cfg(target_os = "linux")]
        let mut removed = Vec::new();
        #[cfg(not(target_os = "linux"))]
        let removed = Vec::new();
        #[cfg(target_os = "linux")]
        if let Ok(new) = backend::rows() {
            for row in &self.rows {
                if row.mounted && !new.iter().any(|r| r.mounted && r.root == row.root) {
                    removed.push(row.root.clone());
                }
            }
            self.rows = new;
        }
        (open, removed)
    }
    pub fn show(&mut self, ctx: &Context) {
        let Some(form) = &mut self.form else { return };
        match form.show(ctx, self.job.is_some(), &self.message) {
            Some(form::Submit::Cancel) => self.form = None,
            Some(form::Submit::Connect(place, password, pin)) => {
                self.start(ctx, Task::Connect(place, password, pin))
            }
            None => {}
        }
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn height(&self) -> f32 {
        34. + self.rows.len() as f32 * 35.
    }
    pub fn sidebar(&mut self, ui: &mut Ui, current: &Path, writing: bool) -> Option<PathBuf> {
        use egui::*;
        let mut open = None;
        let enabled = !self.busy();
        let width = ui.available_width();
        let (rect, add) = ui.allocate_exact_size(vec2(width, 30.), Sense::click());
        add.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, enabled, tr("places.connect_title"))
        });
        if add.hovered() && enabled {
            ui.painter()
                .rect_filled(rect, 10, Color32::from_black_alpha(10));
        }
        let accent = crate::theme::accent();
        crate::glyph::draw(
            ui.painter(),
            rect.left_center() + vec2(19., 0.),
            17.,
            "network",
            accent,
        );
        ui.painter().text(
            rect.left_center() + vec2(37., 0.),
            Align2::LEFT_CENTER,
            tr("places.sidebar"),
            FontId::proportional(14.),
            accent,
        );
        crate::glyph::draw(
            ui.painter(),
            rect.right_center() - vec2(13., 0.),
            14.,
            "plus",
            accent,
        );
        if add
            .on_hover_text(format!("{}  ·  Ctrl+K", tr("places.connect_title")))
            .clicked()
            && enabled
        {
            self.add();
        }
        let mut task = None;
        for row in &self.rows {
            let (r, _) = ui.allocate_exact_size(vec2(width, 31.), Sense::hover());
            let left = r.with_max_x(r.right() - 29.);
            let h = ui.interact(left, ui.id().with(&row.root), Sense::click());
            if h.hovered() || current.starts_with(&row.root) {
                ui.painter().rect_filled(r, 9, crate::theme::selection());
            }
            let tint = if row.mounted {
                crate::theme::accent()
            } else {
                Color32::GRAY
            };
            crate::glyph::draw(
                ui.painter(),
                left.left_center() + vec2(17., 0.),
                17.,
                "network",
                tint,
            );
            let name = left.with_min_x(left.left() + 32.);
            let title = row.place.title();
            h.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, title));
            let mut job = text::LayoutJob::simple_singleline(
                title.into(),
                FontId::proportional(13.),
                Color32::from_rgb(37, 39, 46),
            );
            job.wrap = text::TextWrapping::truncate_at_width(name.width());
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(
                name.left_center() - vec2(0., galley.size().y / 2.),
                galley,
                Color32::GRAY,
            );
            let button = crate::theme::palette().icon_button_at(
                ui,
                Id::new(("place-menu", &row.root)),
                r.right_center() - vec2(14., 0.),
                if row.mounted { "eject" } else { "more" },
                tr(if row.mounted { "Disconnect" } else { "More" }),
                false,
            );
            let info = format!(
                "{}  ·  {}\n{}{}",
                row.place.title(),
                row.place.protocol.title(),
                row.place.host,
                row.place.path
            );
            let mut activate = enabled && h.clicked();
            let can_disconnect = enabled && !writing;
            if row.mounted && button.clicked() && can_disconnect {
                task = Some(Task::Disconnect(row.place.clone()));
            }
            let menu = |ui: &mut Ui| {
                ui.set_min_width(180.);
                ui.weak(&info);
                if ui
                    .add_enabled(
                        enabled,
                        Button::new(tr(if row.mounted {
                            "Open"
                        } else {
                            "places.connect"
                        })),
                    )
                    .clicked()
                {
                    activate = true;
                    ui.close();
                }
                if row.mounted
                    && ui
                        .add_enabled(can_disconnect, Button::new(tr("Disconnect")))
                        .clicked()
                {
                    task = Some(Task::Disconnect(row.place.clone()));
                    ui.close();
                }
                if ui
                    .add_enabled(
                        enabled,
                        Button::new(tr(if row.pinned {
                            "places.unpin"
                        } else {
                            "places.pin"
                        })),
                    )
                    .clicked()
                {
                    task = Some(Task::Pin(row.place.clone(), !row.pinned));
                    ui.close();
                }
            };
            if !row.mounted
                && (button.clicked()
                    || Popup::is_id_open(ui.ctx(), Popup::default_response_id(&button)))
            {
                Popup::menu(&button).show(menu);
            } else {
                Popup::context_menu(&h).show(menu);
            }
            h.on_hover_text(info);

            if activate {
                if row.mounted {
                    open = Some(row.root.clone());
                } else {
                    self.message.clear();
                    self.form = Some(form::Form::new(row.place.clone(), row.pinned));
                }
            }
        }
        if let Some(task) = task {
            self.start(ui.ctx(), task);
        }
        open
    }
}
