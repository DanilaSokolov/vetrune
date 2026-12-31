//! The Wayland canvas can be resized independently of the host display.
use crate::i18n::tr;
use eframe::egui::*;
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

mod panel;
mod profiles;
mod scale_control;
#[cfg(target_os = "linux")]
pub mod xvfb;
pub(crate) use panel::DisplayPanel;

#[path = "../shared/display_scale.rs"]
mod pixels;
pub use pixels::{TERMINAL_HEADER, WINDOW_RADIUS};

/// The compositor's fractional Wayland path owns the native output scale.
/// `zoom_factor` must stay at one there because egui-winit already receives
/// the compositor scale through the Wayland fractional-scale protocol.
pub fn fractional_scale_mode() -> bool {
    matches!(env::var("VETRUNE_FRACTIONAL_SCALE").as_deref(), Ok("1"))
}

fn parse_scale_120(value: &str) -> Option<u32> {
    let value = value.trim().parse::<u32>().ok()?;
    // The compositor contract is an integer multiplier in 1/120 units.
    // Keep the range conservative enough to avoid absurd window sizes while
    // covering 75% through 300% output scales.
    (90..=360).contains(&value).then_some(value)
}

fn primary_scale_120() -> Option<u32> {
    env::var("VETRUNE_PRIMARY_SCALE")
        .ok()
        .and_then(|value| parse_scale_120(&value))
}

static LIVE_SCALE_120: AtomicU32 = AtomicU32::new(0);

fn physical_scale() -> f32 {
    let live = LIVE_SCALE_120.load(Ordering::Relaxed);
    (live != 0)
        .then_some(live as f32 / 120.0)
        .or_else(|| primary_scale_120().map(|value| value as f32 / 120.0))
        .unwrap_or(1.0)
}

pub fn scale() -> f32 {
    let (w, h) = size();
    if fractional_scale_mode() {
        physical_scale()
    } else {
        pixels::scale(w as u32, h as u32)
    }
}

pub fn zoom() -> f32 {
    if fractional_scale_mode() {
        1.0
    } else {
        scale()
    }
}

pub fn physical_pixels_per_point(ctx: &Context) -> f32 {
    // Use the density of this frame even when the IPC notification and
    // Wayland's scale event arrive in different event-loop iterations.
    ctx.pixels_per_point()
}

pub fn window([w, h]: [f32; 2]) -> [f32; 2] {
    // `eframe` creates the native window before the app-creator callback runs;
    // `theme::init` therefore cannot set egui's zoom before this size is
    // consumed. Pre-scale the bootstrap size once so a 4K/5K window does not
    // start at half (or less) of its intended content width. egui-winit will
    // account for the zoom on later viewport commands, so callers must pass
    // logical design points here and must not multiply them again.
    let zoom = zoom();
    let requested = vec2(w, h).max(Vec2::splat(1.));
    let logical = if fractional_scale_mode() || manual_scale() {
        requested.min(usable(scale()))
    } else {
        requested
    };
    [(logical.x * zoom).round(), (logical.y * zoom).round()]
}

fn usable(physical_scale: f32) -> Vec2 {
    let (width, height) = size();
    let logical = vec2(width as f32, height as f32) / physical_scale.max(f32::EPSILON);
    // Reserve the menu bar. On short screens the Dock can overlap a
    // floating window, but the title and confirmation must stay reachable.
    vec2((logical.x - 8.).max(1.), (logical.y - 44.).max(1.))
}

// One root window per built-in app process. Keep the design minimum in
// points so a new monitor can replace the startup pixel constraints.
static MINIMUM: OnceLock<Vec2> = OnceLock::new();

pub fn minimum(points: [f32; 2]) -> [f32; 2] {
    let _ = MINIMUM.set(points.into());
    window(points)
}

pub fn output_path() -> Option<std::path::PathBuf> {
    if !fractional_scale_mode() {
        MINIMUM.get()?;
    }
    let socket = std::path::PathBuf::from(env::var_os("VETRUNE_SOCKET")?);
    Some(socket.with_file_name(format!("vetrune-output-{}", std::process::id())))
}

pub(crate) fn scale_path() -> std::path::PathBuf {
    crate::preferences::path(pixels::FILE)
}

pub fn manual_scale() -> bool {
    env::var("VETRUNE_NATIVE_DISPLAYS").as_deref() != Ok("1") && pixels::override_tenths().is_some()
}

// Accessible from the desktop menu even if a large scale clips Settings.
pub fn reset_scale() -> io::Result<()> {
    persist_scale(None)
}

fn persist_scale(value: Option<u32>) -> io::Result<()> {
    if value.is_some_and(|n| !(750..=3000).contains(&n)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let setting = value.map_or_else(|| "auto".to_owned(), |n| n.to_string());
    crate::preferences::write(pixels::FILE, setting.as_bytes())?;
    crate::windows::session_command("scale-reload");
    Ok(())
}

fn apply_scale(ctx: &Context, value: Option<u32>) -> io::Result<()> {
    persist_scale(value)?;
    sync_output(ctx, output_path().as_deref());
    ctx.request_repaint();
    Ok(())
}

// One inotify subscription covers both the per-window output size and
// the user preference, including shells with no per-window metadata.
pub fn sync_output(ctx: &Context, path: Option<&std::path::Path>) {
    let old_zoom = zoom();
    let old_scale = scale();
    let old_size = size();
    if let Some((w, h, output_scale)) = path
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| parse_output(&s))
    {
        LIVE.store(
            ((w as u32) << 16) | h as u32,
            std::sync::atomic::Ordering::Relaxed,
        );
        if fractional_scale_mode() {
            if let Some(output_scale) = output_scale {
                LIVE_SCALE_120.store(output_scale, Ordering::Relaxed);
            } else if let Some(primary) = primary_scale_120() {
                LIVE_SCALE_120.store(primary, Ordering::Relaxed);
            }
        }
    }
    pixels::reload();
    let next_zoom = zoom();
    let next_scale = scale();
    let next_size = size();
    if old_zoom == next_zoom && old_scale == next_scale && old_size == next_size {
        return;
    }
    let ratio = next_zoom / ctx.zoom_factor();
    if (next_zoom - ctx.zoom_factor()).abs() > 0.001 {
        ctx.set_zoom_factor(next_zoom);
    }
    let Some(&minimum) = MINIMUM.get() else {
        return;
    };
    let (w, h) = next_size;
    let minimum = if fractional_scale_mode() || manual_scale() {
        minimum.min(usable(next_scale))
    } else {
        minimum
    };
    // egui applies the pending zoom on the next pass. Viewport commands in
    // this pass still use the old scale. Never resize a maximized surface.
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(minimum * ratio));
    let fixed = ctx.input(|i| {
        let v = i.viewport();
        v.maximized == Some(true) || v.fullscreen == Some(true) || v.minimized == Some(true)
    });
    if !fixed {
        let content_scale = if fractional_scale_mode() {
            next_scale
        } else {
            next_zoom
        };
        let available = vec2(w as f32, h as f32) / content_scale - vec2(0., 136.);
        let logical = ctx
            .screen_rect()
            .size()
            .max(minimum)
            .min(available.max(minimum));
        if !fractional_scale_mode() || logical != ctx.screen_rect().size() {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(logical * ratio));
        }
    }
}

pub fn watch_output(ctx: &Context, watch: &mut crate::watch::Watch) {
    let output = output_path();
    let mut paths = vec![scale_path()];
    paths.extend(output.iter().cloned());
    if watch.update(ctx, &paths) {
        sync_output(ctx, output.as_deref());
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

fn valid_size(w: usize, h: usize) -> bool {
    (1024..=5120).contains(&w.max(h)) && (720..=2880).contains(&w.min(h))
}

fn parse(s: &str) -> Option<(usize, usize)> {
    let (w, h) = s.trim().split_once('x')?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    valid_size(w, h).then_some((w, h))
}

fn parse_output(s: &str) -> Option<(usize, usize, Option<u32>)> {
    let (dimensions, scale) = s
        .trim()
        .split_once('@')
        .map_or((s.trim(), None), |(size, scale)| {
            (size, parse_scale_120(scale))
        });
    let (w, h) = parse(dimensions)?;
    Some((w, h, scale))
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
    if fractional_scale_mode() {
        // Logical extents use ceil, so multiplying them back by the scale
        // can overshoot the actual output by a pixel. The monitored output
        // descriptor supplies the exact physical dimensions.
        let density = (ctx.pixels_per_point() * 120.).round() as u32;
        return (90..=360).contains(&density)
            && LIVE_SCALE_120.swap(density, Ordering::Relaxed) != density;
    }
    let pixels = ctx.screen_rect().size() * ctx.pixels_per_point();
    let (w, h) = (pixels.x.round() as usize, pixels.y.round() as usize);
    if !valid_size(w, h) || size() == (w, h) {
        return false;
    }
    LIVE.store(
        ((w as u32) << 16) | h as u32,
        std::sync::atomic::Ordering::Relaxed,
    );
    ctx.set_zoom_factor(zoom());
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
    if fractional_scale_mode() {
        let scale = scale();
        [w as f32 / scale, h as f32 / scale]
    } else {
        [w as f32, h as f32]
    }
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
    pub fn confirm_scale(&mut self, ctx: &Context) {
        self.panel.scale_control.confirm(ctx);
    }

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
        self.panel.scale_control.show(ui, w as u32, h as u32);
        self.panel.scale_control.x11_mode(ui);
        ui.add_space(8.);
        ui.separator();
        ui.strong(tr("Desktop resolution"));
        ui.add_space(8.);
        ui.label(format!("{}   {w} × {h}", tr("Current resolution")));
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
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
                    .add(crate::theme::palette().primary_action(tr(if live {
                        "Apply"
                    } else {
                        "Save resolution"
                    })))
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
