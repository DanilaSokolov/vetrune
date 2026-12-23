//! The Wayland canvas can be resized independently of the host display.
use crate::i18n::tr;
use eframe::egui::*;
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    sync::OnceLock,
    time::Duration,
};

mod panel;
#[cfg(target_os = "linux")]
pub mod xvfb;
use panel::DisplayPanel;

#[path = "../shared/display.rs"]
mod pixels;
pub use pixels::{TERMINAL_HEADER, WINDOW_RADIUS};

pub fn scale() -> f32 {
    let (w, h) = size();
    pixels::scale(w as u32, h as u32)
}

pub fn window([w, h]: [f32; 2]) -> [f32; 2] {
    // `eframe` creates the native window before the app-creator callback runs;
    // `theme::init` therefore cannot set egui's zoom before this size is
    // consumed. Pre-scale the bootstrap size once so a 4K/5K window does not
    // start at half (or less) of its intended content width. egui-winit will
    // account for the zoom on later viewport commands, so callers must pass
    // logical design points here and must not multiply them again.
    let zoom = scale();
    [(w.max(1.) * zoom).round(), (h.max(1.) * zoom).round()]
}

// One root window per built-in app process. Keep the design minimum in
// points so a new monitor can replace the startup pixel constraints.
static MINIMUM: OnceLock<Vec2> = OnceLock::new();

pub fn minimum(points: [f32; 2]) -> [f32; 2] {
    let _ = MINIMUM.set(points.into());
    window(points)
}

pub fn output_path() -> Option<std::path::PathBuf> {
    MINIMUM.get()?;
    let socket = std::path::PathBuf::from(env::var_os("VETRUNE_SOCKET")?);
    Some(socket.with_file_name(format!("vetrune-output-{}", std::process::id())))
}

// Existing inotify subscriptions wake the app when its dominant output
// changes, even when the user is not interacting with its contents.
pub fn sync_output(ctx: &Context, path: &std::path::Path) {
    let Some((w, h)) = fs::read_to_string(path).ok().and_then(|s| parse(&s)) else {
        return;
    };
    let old = scale();
    LIVE.store(
        ((w as u32) << 16) | h as u32,
        std::sync::atomic::Ordering::Relaxed,
    );
    let next = scale();
    if old == next {
        return;
    }
    let Some(&minimum) = MINIMUM.get() else {
        return;
    };
    let ratio = next / ctx.zoom_factor();
    // egui applies the pending zoom on the next pass. Viewport commands in
    // this pass still use the old scale. Never resize a maximized surface.
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(minimum * ratio));
    let fixed = ctx.input(|i| {
        let v = i.viewport();
        v.maximized == Some(true) || v.fullscreen == Some(true) || v.minimized == Some(true)
    });
    if !fixed {
        let available = vec2(w as f32, h as f32) / next - vec2(0., 136.);
        let logical = ctx
            .screen_rect()
            .size()
            .max(minimum)
            .min(available.max(minimum));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(logical * ratio));
    }
    ctx.set_zoom_factor(next);
}

pub fn watch_output(ctx: &Context, watch: &mut crate::watch::Watch) {
    if let Some(path) = output_path()
        && watch.update(ctx, std::slice::from_ref(&path))
    {
        sync_output(ctx, &path);
    }
}

/// Round a logical coordinate to a physical pixel boundary and convert it
/// back to points. This keeps thin strokes stable at fractional scale factors.
pub fn snap(value: f32, pixels_per_point: f32) -> f32 {
    if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        (value * pixels_per_point).round() / pixels_per_point
    } else {
        value
    }
}

pub fn snap_pos(ctx: &Context, position: Pos2) -> Pos2 {
    let ppp = ctx.pixels_per_point();
    pos2(snap(position.x, ppp), snap(position.y, ppp))
}

/// Include headroom for the Dock hover wave. Decode once per size class.
pub fn icon_tier(points: f32) -> u32 {
    let px = (points * scale() * 1.25).ceil() as u32;
    [32, 48, 64, 96, 128, 192, 256, 384, 512]
        .into_iter()
        .find(|n| *n >= px)
        .unwrap_or(512)
}

const DEFAULT: (usize, usize) = (1920, 1080);
const MODES: &[(usize, usize)] = &[
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1280, 1024),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1680, 1050),
    DEFAULT,
    (1920, 1200),
    (2240, 1400),
    (2560, 1440),
    (2560, 1600),
    (3440, 1440),
    (3840, 2160),
    (5120, 2880),
];

fn config() -> std::path::PathBuf {
    crate::preferences::path("resolution")
}

fn parse(s: &str) -> Option<(usize, usize)> {
    let (w, h) = s.trim().split_once('x')?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    ((1024..=5120).contains(&w) && (720..=2880).contains(&h)).then_some((w, h))
}

fn saved() -> Option<(usize, usize)> {
    fs::read_to_string(config()).ok().and_then(|v| parse(&v))
}

fn automatic_size() -> Resolution {
    env::var("VETRUNE_HOST_RESOLUTION")
        .ok()
        .and_then(|s| parse(&s))
        .unwrap_or(DEFAULT)
}

// Each app is its own process. The shell's physical size follows Wayland
// configure events without changing startup preferences for other sessions.
static LIVE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn resize_shell(ctx: &Context) -> bool {
    if !crate::windows::wayland() {
        return false;
    }
    let pixels = ctx.screen_rect().size() * ctx.pixels_per_point();
    let (w, h) = (pixels.x.round() as usize, pixels.y.round() as usize);
    if !(1024..=5120).contains(&w) || !(720..=2880).contains(&h) || size() == (w, h) {
        return false;
    }
    LIVE.store(
        ((w as u32) << 16) | h as u32,
        std::sync::atomic::Ordering::Relaxed,
    );
    ctx.set_zoom_factor(scale());
    true
}

pub fn size() -> (usize, usize) {
    let current = LIVE.load(std::sync::atomic::Ordering::Relaxed);
    if current != 0 {
        return ((current >> 16) as usize, (current & 65535) as usize);
    }
    static SIZE: OnceLock<(usize, usize)> = OnceLock::new();
    *SIZE.get_or_init(|| {
        // Applications launched by an existing shell inherit its startup
        // environment. Query the compositor once for the current canvas.
        if nested()
            && env::var_os("WAYLAND_DISPLAY").is_some()
            && let Ok(size) = request_size(None)
        {
            return size;
        }
        match env::var("VETRUNE_RESOLUTION").as_deref() {
            Ok("auto") => automatic_size(),
            Ok(value) if let Some(size) = parse(value) => size,
            _ => saved().unwrap_or_else(automatic_size),
        }
    })
}

pub fn viewport() -> [f32; 2] {
    let (w, h) = size();
    [w as f32, h as f32]
}

fn nested() -> bool {
    crate::windows::wayland() && env::var("VETRUNE_NATIVE_DISPLAYS").as_deref() != Ok("1")
}

type Resolution = (usize, usize);

fn request_size(change: Option<Resolution>) -> io::Result<Resolution> {
    let socket = env::var_os("VETRUNE_SOCKET").ok_or(io::ErrorKind::NotConnected)?;
    let mut stream = UnixStream::connect(socket)?;
    let timeout = if change.is_some() {
        Duration::from_secs(2)
    } else {
        Duration::from_millis(350)
    };
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    if let Some((w, h)) = change {
        writeln!(stream, "resolution {w}x{h}")?;
    } else {
        writeln!(stream, "resolution")?;
    }
    let mut reply = String::new();
    stream.take(64).read_to_string(&mut reply)?;
    parse(&reply).ok_or(io::ErrorKind::InvalidData.into())
}

fn persist(selection: Option<Resolution>) -> io::Result<()> {
    let value = selection.map_or_else(|| "auto\n".into(), |(w, h)| format!("{w}x{h}\n"));
    crate::preferences::write("resolution", value.as_bytes())
}

type Applied = io::Result<(Resolution, io::Result<()>)>;

pub struct Settings {
    selection: Option<Resolution>,
    current: Resolution,
    pending: Option<std::sync::mpsc::Receiver<Applied>>,
    message: String,
    panel: DisplayPanel,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            current: size(),
            selection: saved(),
            pending: None,
            message: String::new(),
            panel: DisplayPanel::default(),
        }
    }
}

impl Settings {
    pub fn show(&mut self, ui: &mut Ui) {
        if self.panel.show(ui) {
            return;
        }
        let live = nested();
        if let Some(rx) = &self.pending {
            use std::sync::mpsc::TryRecvError;
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(150))
                }
                result => {
                    self.pending = None;
                    self.message = match result {
                        Ok(Ok((size, saved))) => {
                            self.current = size;
                            match saved {
                                Ok(()) => tr("display.applied").into(),
                                Err(e) => format!("{} · {e}", tr("display.not_saved")),
                            }
                        }
                        _ => tr("display.failed").into(),
                    };
                }
            }
        }
        let (w, h) = self.current;
        ui.strong(tr("Desktop resolution"));
        ui.add_space(8.);
        ui.label(format!("{}   {w} × {h}", tr("Current resolution")));
        ui.label(format!(
            "{}   {:.0}%",
            tr("Interface scale"),
            pixels::scale(w as u32, h as u32) * 100.
        ));
        ui.add_space(10.);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                let (w, h) = automatic_size();
                let auto = format!("{} · {w} × {h}", tr("Automatic"));
                ComboBox::from_id_salt("desktop-resolution")
                    .width(232.)
                    .selected_text(
                        self.selection
                            .map_or_else(|| auto.clone(), |(x, y)| format!("{x} × {y}")),
                    )
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_value(&mut self.selection, None, auto)
                            .changed()
                        {
                            self.message.clear();
                        }
                        for &(x, y) in MODES {
                            if ui
                                .selectable_value(
                                    &mut self.selection,
                                    Some((x, y)),
                                    format!("{x} × {y}"),
                                )
                                .changed()
                            {
                                self.message.clear();
                            }
                        }
                    });
                if ui
                    .button(tr(if live { "Apply" } else { "Save resolution" }))
                    .clicked()
                {
                    if live {
                        let selection = self.selection;
                        let target = selection.unwrap_or_else(automatic_size);
                        let ctx = ui.ctx().clone();
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.pending = Some(rx);
                        self.message.clear();
                        std::thread::spawn(move || {
                            let result = request_size(Some(target)).and_then(|size| {
                                if size != target {
                                    return Err(io::ErrorKind::InvalidData.into());
                                }
                                Ok((size, persist(selection)))
                            });
                            let _ = tx.send(result);
                            ctx.request_repaint();
                        });
                    } else {
                        self.message = match persist(self.selection) {
                            Ok(()) => tr("Resolution saved").to_owned(),
                            Err(err) => err.to_string(),
                        };
                    }
                }
            });
            if self.pending.is_some() {
                ui.spinner();
            }
        });
        ui.add_space(12.);
        ui.label(tr(if live { "display.live" } else { "Restart the desktop session to apply the resolution. This changes the desktop canvas, not the monitor refresh rate." }));
        if env::var_os("VETRUNE_RESOLUTION_OVERRIDE").is_some() {
            ui.label(tr(
                "VETRUNE_RESOLUTION overrides saved settings at startup.",
            ));
        }
        if !self.message.is_empty() {
            ui.strong(&self.message);
        }
    }
}

/// Snap both edges after conversion to physical pixels. A fractional zoom
/// otherwise leaves a sharp PNG between framebuffer samples.
pub fn icon_rect(p: &Painter, center: Pos2, side: f32, image: Vec2) -> Rect {
    let ppp = p.ctx().pixels_per_point();
    let pixels = image * (side * ppp / image.max_elem());
    let origin = center * ppp - pixels * 0.5;
    Rect::from_min_size(
        pos2(origin.x.round() / ppp, origin.y.round() / ppp),
        vec2(pixels.x.round() / ppp, pixels.y.round() / ppp),
    )
}
