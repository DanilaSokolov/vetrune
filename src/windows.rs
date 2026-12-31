use std::env;
use std::ffi::OsStr;
use std::io::{Read, Write};

use std::os::unix::net::UnixStream;
use std::process::Command;

/// A normal, user-visible window reported by `wmctrl` or Vetrune IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: String,
    pub class: String,
    pub title: String,
    pub active: bool,
    pub minimized: bool,
}

impl WindowInfo {
    pub fn display_title(&self) -> &str {
        for (app, key) in [
            ("vetrune-apps", "Applications"),
            ("vetrune-store", "App Store"),
            ("vetrune-monitor", "System Monitor"),
            ("vetrune-notes", "Notes"),
            ("vetrune-print", "print.title"),
            ("vetrune-calendar", "Calendar"),
            ("vetrune-mail", "Mail"),
            ("vetrune-settings", "Settings"),
            ("vetrune-terminal", "Terminal"),
            ("vetrune-editor", "Text Editor"),
            (
                "vetrune-files",
                if self.title == "Trash" {
                    "Trash"
                } else {
                    "Files"
                },
            ),
        ] {
            if crate::class_matches(&self.class, app) {
                return crate::i18n::tr(key);
            }
        }
        &self.title
    }

    pub fn caption(&self) -> String {
        let prefix = if self.minimized {
            "−  "
        } else if self.active {
            "✓  "
        } else {
            ""
        };
        format!(
            "{prefix}{}",
            self.display_title().chars().take(38).collect::<String>()
        )
    }
}

fn list_x11() -> Vec<WindowInfo> {
    let output = match Command::new("wmctrl").arg("-lx").output() {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };

    parse_windows(&String::from_utf8_lossy(&output.stdout))
}

/// A second launch of a document store should restore its existing window,
/// including launches via desktop files or the command line.
pub fn activate_existing(app: &str) -> bool {
    let clients = if let Some(socket) = vetrune_socket() {
        let Ok(mut stream) = UnixStream::connect(socket) else {
            return false;
        };
        let mut text = String::new();
        if stream
            .set_read_timeout(Some(Duration::from_millis(600)))
            .is_err()
            || writeln!(stream, "list").is_err()
            || stream.take(1 << 20).read_to_string(&mut text).is_err()
        {
            return false;
        }
        parse_ipc_windows(&text)
    } else {
        list_x11()
    };
    if let Some(window) = clients.iter().find(|w| crate::class_matches(&w.class, app)) {
        activate(&window.id);
        true
    } else {
        false
    }
}

/// Activates a window by its `wmctrl` id.
pub fn activate(id: &str) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "activate", id);
        return;
    }

    let _ = Command::new("wmctrl").args(["-ia", id]).status();
}

/// Closes a window by its `wmctrl` id.
pub fn close(id: &str) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "close", id);
        return;
    }

    let _ = Command::new("wmctrl").args(["-ic", id]).status();
}

fn vetrune_socket() -> Option<std::ffi::OsString> {
    env::var_os("VETRUNE_SOCKET").filter(|path| !path.is_empty())
}

pub fn set_window_buttons(colors: vetrune_ui::window::ButtonColors) {
    if let Some(socket) = vetrune_socket()
        && let Ok(value) = serde_json::to_string(&colors)
    {
        send_wayland_command(&socket, "window-buttons", &value);
    }
}

pub fn dock_tooltip(rows: u16) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "dock-tooltip", &rows.to_string());
    }
}

pub fn dock_bounds(rect: eframe::egui::Rect, scale: f32, reserve: u8) {
    if let Some(socket) = vetrune_socket() {
        let scale = if crate::display::fractional_scale_mode() {
            1.0
        } else {
            scale
        };
        let [x, y, right, bottom] = [rect.left(), rect.top(), rect.right(), rect.bottom()]
            .map(|v| (v * scale).round() as i32);
        let (w, h) = (right - x, bottom - y);
        send_wayland_command(
            &socket,
            "dock-bounds",
            &format!("{x} {y} {w} {h} {reserve}"),
        );
    }
}

// Wayland window positions are private to the compositor. Ask only which
// shell surface received the drop, never for a global pointer position.
pub fn app_drop_target() -> Option<&'static str> {
    let mut stream = UnixStream::connect(vetrune_socket()?).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(300)))
        .ok()?;
    writeln!(stream, "app-drop").ok()?;
    let mut answer = String::new();
    stream.take(32).read_to_string(&mut answer).ok()?;
    match answer.trim() {
        "dock" => Some("dock"),
        "desktop" => Some("desktop"),
        _ => None,
    }
}

pub fn wayland() -> bool {
    vetrune_socket().is_some()
}

#[cfg(target_os = "linux")]
pub(crate) fn session_unlocked() -> bool {
    let Some(socket) = vetrune_socket() else {
        return false;
    };
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return false;
    };
    let mut response = String::new();
    stream
        .set_read_timeout(Some(Duration::from_millis(500)))
        .is_ok()
        && writeln!(stream, "session-unlocked").is_ok()
        && stream.take(16).read_to_string(&mut response).is_ok()
        && response == "yes"
}

type Snapshot = (String, Vec<WindowInfo>, u8);
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Feed {
    latest: Option<Arc<Mutex<Option<Snapshot>>>>,
    last_x11: Option<Instant>,
}

impl Feed {
    pub fn take(&mut self, ctx: &eframe::egui::Context) -> Option<Snapshot> {
        let Some(socket) = vetrune_socket() else {
            let interval = Duration::from_secs(1);
            let elapsed = self.last_x11.map_or(interval, |t| t.elapsed());
            if elapsed < interval {
                ctx.request_repaint_after(interval - elapsed);
                return None;
            }
            self.last_x11 = Some(Instant::now());
            ctx.request_repaint_after(interval);
            return Some((String::new(), list_x11(), 1));
        };
        let latest = self.latest.get_or_insert_with(|| {
            let slot = Arc::new(Mutex::new(None));
            let weak = Arc::downgrade(&slot);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                while weak.strong_count() != 0 {
                    if let Ok(mut stream) = UnixStream::connect(&socket)
                        && writeln!(stream, "subscribe").is_ok()
                    {
                        while let Ok(snapshot) = read_snapshot(&mut stream) {
                            let Some(slot) = weak.upgrade() else { return };
                            // Coalesce changes that arrive within a single UI frame.
                            if slot.lock().unwrap().replace(snapshot).is_none() {
                                ctx.request_repaint();
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
            slot
        });
        latest.lock().unwrap().take()
    }
}

fn read_snapshot(reader: &mut impl Read) -> std::io::Result<Snapshot> {
    use std::io::ErrorKind::InvalidData;
    let mut size = [0; 4];
    reader.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > 1 << 20 {
        return Err(InvalidData.into());
    }
    let mut buf = vec![0; size];
    reader.read_exact(&mut buf)?;
    let text = std::str::from_utf8(&buf).map_err(|_| InvalidData)?;
    let (layout, windows) = text.split_once('\n').ok_or(InvalidData)?;
    let (workspace, windows) = windows
        .split_once('\n')
        .and_then(|(header, body)| {
            let index = header
                .strip_prefix("workspace=")?
                .split_whitespace()
                .next()?
                .parse::<u8>()
                .ok()?;
            (1..=4).contains(&index).then_some((index, body))
        })
        .unwrap_or((1, windows));
    Ok((layout.to_owned(), parse_ipc_windows(windows), workspace))
}

#[test]
fn framed_snapshots_are_bounded_and_separate() {
    let mut bytes = &b"\0\0\0\x03EN\n\0\0\0\x03RU\n\xff\xff\xff\xff"[..];
    assert_eq!(read_snapshot(&mut bytes).unwrap().0, "EN");
    assert_eq!(read_snapshot(&mut bytes).unwrap().0, "RU");
    assert!(read_snapshot(&mut bytes).is_err());
}

pub fn minimize(id: &str) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "minimize", id);
    }
}

pub fn fullscreen(id: &str) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "fullscreen", id);
    }
}

pub fn zoom(id: &str) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "zoom", id);
    } else {
        let _ = Command::new("wmctrl")
            .args(["-ir", id, "-b", "toggle,maximized_vert,maximized_horz"])
            .status();
    }
}

pub fn can_lock() -> bool {
    wayland() && env::var_os("VETRUNE_CAN_LOCK").is_some()
}

pub fn lock() {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "lock", "");
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn lock_for_sleep() -> bool {
    let Some(socket) = vetrune_socket() else {
        return false;
    };
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return false;
    };
    let mut response = String::new();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .is_ok()
        && writeln!(stream, "lock").is_ok()
        && stream.take(64).read_to_string(&mut response).is_ok()
        && response == "locked"
}

pub fn session_command(command: &str) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, command, "");
    }
}

pub fn toggle_desktop() {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "desktop", "");
    }
}

pub fn keyboard_command(command: &str) -> Result<String, String> {
    let expected = match command {
        "layout-set EN" => "EN",
        "layout-set RU" => "RU",
        "keyboard-reload" => "ok",
        _ => return Err("Unknown keyboard command".into()),
    };
    let socket = vetrune_socket().ok_or("Vetrune Wayland session unavailable")?;
    let request = || -> std::io::Result<String> {
        let mut stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(Duration::from_millis(350)))?;
        writeln!(stream, "{command}")?;
        let mut answer = String::new();
        stream.take(512).read_to_string(&mut answer)?;
        Ok(answer.trim().to_owned())
    };
    let reply = request().map_err(|e| e.to_string())?;
    if reply == expected {
        Ok(reply)
    } else {
        Err(reply)
    }
}

pub fn toggle_layout() {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(&socket, "toggle-layout", "");
    }
}

fn send_wayland_command(socket: &OsStr, command: &str, id: &str) {
    if id.bytes().any(|byte| byte == b'\n' || byte == b'\r') {
        return;
    }

    if let Ok(mut stream) = UnixStream::connect(socket) {
        let request = if id.is_empty() {
            format!("{command}\n")
        } else {
            format!("{command} {id}\n")
        };
        let _ = stream.write_all(request.as_bytes());
    }
}

fn parse_windows(output: &str) -> Vec<WindowInfo> {
    output.lines().filter_map(parse_window_line).collect()
}

fn parse_ipc_windows(output: &str) -> Vec<WindowInfo> {
    output.lines().filter_map(parse_ipc_window_line).collect()
}

fn parse_ipc_window_line(line: &str) -> Option<WindowInfo> {
    let mut fields = line.splitn(4, '\t');
    let id = fields.next()?.trim();
    let class = fields.next()?.trim();
    let title = fields.next()?.trim();
    let status = fields.next().unwrap_or_default();

    if id.is_empty() || class.is_empty() || title.is_empty() || class == "desktop.desktop" {
        return None;
    }

    Some(WindowInfo {
        id: id.to_owned(),
        class: class.to_owned(),
        title: title.to_owned(),
        active: status == "active",
        minimized: status == "minimized",
    })
}

fn parse_window_line(line: &str) -> Option<WindowInfo> {
    let mut fields = line.split_whitespace();
    let id = fields.next()?;
    let _desktop = fields.next()?;
    let class = fields.next()?;
    let _host = fields.next()?;
    let title = fields.collect::<Vec<_>>().join(" ");

    if title.is_empty() || class == "desktop.desktop" {
        return None;
    }

    Some(WindowInfo {
        id: id.to_owned(),
        class: class.to_owned(),
        title,
        active: false,
        minimized: false,
    })
}

#[cfg(test)]
mod tests {
    use super::{WindowInfo, parse_ipc_windows, parse_windows};

    #[test]
    fn parses_ids_and_titles_with_spaces() {
        let windows = parse_windows(
            "0x03e00007  0 XTerm host Terminal\n0x0400000a  1 org.vetrune.Settings host Vetrune Settings\n",
        );

        assert_eq!(
            windows,
            vec![
                WindowInfo {
                    id: "0x03e00007".into(),
                    class: "XTerm".into(),
                    title: "Terminal".into(),
                    active: false,
                    minimized: false,
                },
                WindowInfo {
                    id: "0x0400000a".into(),
                    class: "org.vetrune.Settings".into(),
                    title: "Vetrune Settings".into(),
                    active: false,
                    minimized: false,
                },
            ]
        );
    }

    #[test]
    fn excludes_desktop_and_malformed_lines() {
        let windows = parse_windows(
            "0x001  0 desktop.desktop host Desktop\nnot-a-window\n0x002  0 Firefox host Browser\n",
        );

        assert_eq!(
            windows,
            vec![WindowInfo {
                id: "0x002".into(),
                class: "Firefox".into(),
                title: "Browser".into(),
                active: false,
                minimized: false,
            }]
        );
    }

    #[test]
    fn understands_stacking_status() {
        let entries = parse_ipc_windows(
            "1\tapp\tMy window\tactive\n2\tapp\tHidden\tminimized\n3\tapp\tNormal\tnormal",
        );
        assert!(entries[0].active && !entries[0].minimized);
        assert!(entries[1].minimized && !entries[1].active);
        assert!(!entries[2].minimized && !entries[2].active);
    }

    #[test]
    fn parses_wayland_ipc_rows() {
        let windows =
            parse_ipc_windows("foot-1\tfoot\tTerminal\nthunar-2\torg.xfce.Thunar\tFiles\n");

        assert_eq!(
            windows,
            vec![
                WindowInfo {
                    id: "foot-1".into(),
                    class: "foot".into(),
                    title: "Terminal".into(),
                    active: false,
                    minimized: false,
                },
                WindowInfo {
                    id: "thunar-2".into(),
                    class: "org.xfce.Thunar".into(),
                    title: "Files".into(),
                    active: false,
                    minimized: false,
                },
            ]
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum OverlayKind {
    Menu,
    Center,
    Banner,
}

pub fn overlay(layer: Option<(eframe::egui::Rect, OverlayKind)>) {
    if let Some(socket) = vetrune_socket() {
        let command = match layer {
            Some((_, OverlayKind::Banner)) => "banner",
            Some((_, OverlayKind::Center)) => "notifications",
            _ => "overlay",
        };
        let args = layer
            .map(|(r, _)| {
                format!(
                    "{} {} {} {}",
                    r.left().round() as i32,
                    r.top().round() as i32,
                    r.width().round() as i32,
                    r.height().round() as i32
                )
            })
            .unwrap_or_default();
        send_wayland_command(&socket, command, &args);
    }
}

/// Only a menu takes input outside the bar. Hover tooltips are passive.
pub fn panel_overlay(open: bool) {
    if let Some(socket) = vetrune_socket() {
        send_wayland_command(
            &socket,
            "panel-overlay",
            if open { "open" } else { "closed" },
        );
    }
}
