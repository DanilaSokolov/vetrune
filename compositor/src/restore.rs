//! Explicit, opt-in reopening after logout. A session record is data only:
//! never replay argv, a shell command, a file path, or even a client title.
use crate::{Smallvil, control, preferences};
use serde::{Deserialize, Serialize};
use smithay::{
    desktop::Window,
    utils::{Logical, Rectangle},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    fs, io,
    time::{Duration, Instant},
};

const FILE: &str = "last-session.json";
const APPS: &[&str] = &[
    "vetrune-files",
    "vetrune-terminal",
    "vetrune-editor",
    "vetrune-settings",
    "vetrune-notes",
    "vetrune-print",
    "vetrune-calendar",
    "vetrune-mail",
    "vetrune-monitor",
    "vetrune-store",
];

#[derive(Serialize, Deserialize)]
struct Session {
    workspace: u8,
    windows: Vec<Placement>,
}

#[derive(Serialize, Deserialize)]
struct Placement {
    app: String,
    workspace: u8,
    rect: [i32; 4],
    maximized: bool,
    minimized: bool,
}

pub(crate) struct Pending {
    since: Instant,
    placement: Placement,
}

fn app_id(window: &Window) -> Option<String> {
    let top = window.toplevel()?;
    with_states(top.wl_surface(), |s| {
        let data = s.data_map.get::<XdgToplevelSurfaceData>()?;
        let app = data.lock().ok()?.app_id.clone()?;
        APPS.contains(&app.as_str()).then_some(app)
    })
}

impl Smallvil {
    pub(crate) fn save_session(&self) -> io::Result<()> {
        let mut windows = Vec::new();
        for w in self.space.elements().rev() {
            if self.is_shell_window(w) || !control::is_managed_window(w) {
                continue;
            }
            let Some(app) = app_id(w) else { continue };
            if windows.iter().any(|p: &Placement| p.app == app) {
                continue;
            }
            let Some(mut rect) = self
                .maximized
                .get(w)
                .or_else(|| self.fullscreen_restore.get(w))
                .or_else(|| self.overview_restore.get(w))
                .copied()
                .or_else(|| self.space.element_geometry(w))
            else {
                continue;
            };
            if let Some(loc) = self.hidden.get(w).or_else(|| self.saved.get(w)) {
                rect.loc = *loc;
            }
            if rect.size.is_empty() {
                continue;
            }
            windows.push(Placement {
                app,
                workspace: self.workspace_of(w),
                rect: [rect.loc.x, rect.loc.y, rect.size.w, rect.size.h],
                maximized: self.maximized.contains_key(w),
                minimized: self.minimized.contains(w),
            });
        }
        let session = Session {
            workspace: self.current_workspace,
            windows,
        };
        preferences::write(FILE, &serde_json::to_vec(&session)?)
    }

    pub(crate) fn restore_session(&mut self) -> io::Result<String> {
        let path = preferences::path(FILE);
        if fs::metadata(&path)?.len() > 16384 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let session: Session = serde_json::from_slice(&fs::read(path)?)?;
        self.restoring
            .retain(|_, p| p.since.elapsed() < Duration::from_secs(30));
        self.set_workspace(session.workspace.min(3));
        let mut count = 0;
        for placement in session.windows.into_iter().rev() {
            let Some(&program) = APPS.iter().find(|&&app| app == placement.app) else {
                continue;
            };
            if self
                .space
                .elements()
                .any(|w| app_id(w).as_deref() == Some(program))
                || self.restoring.values().any(|p| p.placement.app == program)
            {
                continue;
            }
            match self.client(program).spawn() {
                Ok(mut child) => {
                    self.restoring.insert(
                        child.id(),
                        Pending {
                            since: Instant::now(),
                            placement,
                        },
                    );
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    count += 1;
                }
                Err(error) => eprintln!("Cannot reopen {program}: {error}"),
            }
        }
        Ok(count.to_string())
    }

    pub(crate) fn place_restored(&mut self, window: &Window) {
        if self.restoring.is_empty() {
            return;
        }
        let Some(pid) = window
            .toplevel()
            .and_then(|t| self.client_pid(t.wl_surface()))
        else {
            return;
        };
        let Some(pending) = self.restoring.remove(&pid) else {
            return;
        };
        let p = pending.placement;
        if pending.since.elapsed() > Duration::from_secs(30)
            || app_id(window).as_ref() != Some(&p.app)
        {
            return;
        }
        let [x, y, w, h] = p.rect;
        let rect: Rectangle<i32, Logical> = Rectangle::new(
            (x.clamp(-65536, 65536), y.clamp(-65536, 65536)).into(),
            (w.clamp(1, 16384), h.clamp(1, 16384)).into(),
        );
        let area = self.available_on(self.screen_for(rect));
        let header = crate::decoration::height(window);
        let w = rect.size.w.min(area.size.w.max(1));
        let h = rect.size.h.min((area.size.h - header).max(1));
        let x = x.clamp(area.loc.x, area.loc.x + (area.size.w - w).max(0));
        let y = y.clamp(
            area.loc.y + header,
            area.loc.y + (area.size.h - h).max(header),
        );
        let target = Rectangle::new((x, y).into(), (w, h).into());
        self.space.map_element(window.clone(), target.loc, false);
        control::configure_window(window, target);
        if p.maximized {
            self.maximize_window(window);
        }
        if p.minimized {
            self.minimize_window(window);
        }
        self.workspace_windows
            .insert(window.clone(), p.workspace.min(3));
        if p.minimized || p.workspace != self.current_workspace {
            self.focus_next_visible(Some(window));
        }
        self.pending_frame = true;
    }
}
