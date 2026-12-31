#![allow(irrefutable_let_patterns)]
mod bridge;
mod clipboard;
mod control;
mod decoration;
#[path = "../../shared/display_scale.rs"]
mod display;
mod export;
mod fractional;
mod grabs;
mod handlers;
mod idle;
mod input;
#[path = "../../shared/keyboard.rs"]
#[allow(dead_code)]
mod keyboard;
mod layers;
mod layout;
mod lock;
mod lock_art;
#[cfg_attr(not(feature = "drm"), allow(dead_code))]
#[path = "../../shared/monitors.rs"]
mod monitors;
#[cfg(all(target_os = "linux", feature = "drm"))]
mod native;
#[cfg(all(target_os = "linux", feature = "drm"))]
mod native_input;
#[path = "../../shared/preferences.rs"]
mod preferences;
mod readback;
mod rearrange;
#[cfg(all(target_os = "linux", feature = "drm"))]
#[path = "../../viewer/src/render.rs"]
mod render;
mod restore;
mod scene;
mod screencopy;
mod session;
#[path = "../../shared/session_proxy.rs"]
mod session_proxy;
#[cfg(all(target_os = "linux", feature = "drm"))]
mod sleep;
mod state;
mod title_pixels;
#[path = "../../ui/src/window_style.rs"]
mod window_style;
mod winit;
#[path = "../../shared/wire.rs"]
mod wire;
#[cfg(target_os = "linux")]
mod x11_info;
#[cfg(target_os = "linux")]
mod xwayland;
mod xwm;

use smithay::reexports::{
    calloop::{channel, EventLoop},
    wayland_server::{Display, DisplayHandle},
};
pub use state::Smallvil;
use std::time::{Duration, Instant};

const MAX_HZ: i32 = 180;

fn frame_interval(hz: u32) -> Duration {
    Duration::from_nanos(1_000_000_000u64.div_ceil(u64::from(hz)))
}

pub struct CalloopData {
    logout_requested: bool,
    idle: Option<idle::Idle>,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    touchpads: native_input::Touchpads,
    supervisor: session::Supervisor,
    state: Smallvil,
    display_handle: DisplayHandle,
    subscribers: control::Subscribers,
}

fn wait_for_frame(pending: bool, next: Instant, now: Instant) -> Option<Duration> {
    pending.then(|| next.saturating_duration_since(now))
}

type Draw = Box<dyn FnMut(&mut Smallvil) -> Result<bool, Box<dyn std::error::Error>>>;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    xwayland::native::exec_server()?;
    use tracing_subscriber::{filter::FilterExt, prelude::*};
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter.and(
            tracing_subscriber::filter::filter_fn(|meta| meta.target() != "vetrune"),
        )))
        .with(
            vetrune_log::Diagnostics.with_filter(tracing_subscriber::filter::filter_fn(|m| {
                m.target() == "vetrune"
            })),
        )
        .init();
    let _log = vetrune_log::start("compositor");
    let result = run_session();
    if result.is_err() {
        vetrune_log::error("failed");
    }
    result
}
fn nested_diagnostics(state: &Smallvil) {
    let (width, height) = state.pixel_size();
    let outputs = serde_json::json!([{
        "connector":"nested",
        "mode":format!("{width}x{height}"),
        "scale_milli":(state.primary_scale()*1000.0).round() as u32,
        "refresh_mhz":state.space.outputs().next().and_then(|o|o.current_mode()).map(|mode|mode.refresh).unwrap_or(0),
        "vrr":false,
        "path":"unknown"
    }]);
    vetrune_log::session("nested", outputs, state.power_hz);
}

fn run_session() -> Result<(), Box<dyn std::error::Error>> {
    let direct = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        #[cfg(target_os = "linux")]
        [arg] if arg == "--xwayland-info" => return x11_info::run(),
        [arg] if arg == "--drm" => true,
        _ => return Err("Usage: vetrune-compositor [--drm | --xwayland-info]".into()),
    };
    if direct && !cfg!(all(target_os = "linux", feature = "drm")) {
        return Err(
            "Direct output requires Linux and a compositor built with --features drm".into(),
        );
    }
    if direct && std::env::var_os("VETRUNE_SOCKET").is_none() {
        return Err("Start via linux-native.sh --drm to set up a private runtime".into());
    }
    if direct && !std::path::Path::new("/dev/dri").is_dir() {
        return Err(
            "No /dev/dri devices. Use --drm from a physical Linux VT with a KMS driver.".into(),
        );
    }
    let mut event_loop = EventLoop::<CalloopData>::try_new()?;
    let display = Display::<Smallvil>::new()?;
    let display_handle = display.handle();
    let state = Smallvil::new(
        &mut event_loop,
        display,
        if direct { "seat0" } else { "winit" },
    )?;
    let mut data = CalloopData {
        logout_requested: false,
        idle: (direct && lock::available()).then(idle::Idle::new),
        #[cfg(all(target_os = "linux", feature = "drm"))]
        touchpads: native_input::Touchpads::new(),
        supervisor: session::Supervisor::install(&event_loop)?,
        state,
        display_handle,
        subscribers: Default::default(),
    };
    #[cfg(all(target_os = "linux", feature = "drm"))]
    let _drain = native::import::Drain;
    let mut draw: Draw = if direct {
        #[cfg(all(target_os = "linux", feature = "drm"))]
        {
            native::init(&mut event_loop, &mut data)?
        }
        #[cfg(not(all(target_os = "linux", feature = "drm")))]
        unreachable!()
    } else {
        Box::new(winit::init_winit(&mut event_loop, &mut data)?)
    };

    let (tx, requests) = channel::channel();
    control::listen(tx.clone(), data.state.teleport_epoch.clone())?;
    if !direct {
        bridge::listen(tx.clone())?;
    }
    #[cfg(target_os = "linux")]
    let (xwayland_tx, xwayland_events) = channel::channel::<xwayland::Event>();
    #[cfg(target_os = "linux")]
    {
        let retry_tx = xwayland_tx.clone();
        let mut restart_attempt = 0u32;
        event_loop
            .handle()
            .insert_source(xwayland_events, move |event, _, data| match event {
                channel::Event::Msg(xwayland::Event::Exited { pid }) => {
                    let current = data
                        .state
                        .xwayland
                        .as_ref()
                        .is_some_and(|bridge| bridge.is_pid(pid));
                    if !current {
                        return;
                    }
                    let stopped = data
                        .state
                        .xwayland
                        .as_mut()
                        .is_some_and(|bridge| bridge.mark_exited(pid));
                    if stopped {
                        vetrune_log::warn("xwayland_exited");
                        eprintln!("xwayland-satellite exited; scheduling an automatic restart");
                        data.state.pending_frame = true;
                        xwayland::schedule_retry(retry_tx.clone(), restart_attempt);
                        restart_attempt = restart_attempt.saturating_add(1);
                    }
                }
                channel::Event::Msg(xwayland::Event::Retry) => {
                    let socket_name = data.state.socket_name.clone();
                    let resolution = data.state.output_size();
                    let result = data.state.xwayland.as_mut().map(|bridge| {
                        bridge.restart(socket_name.as_os_str(), resolution, retry_tx.clone())
                    });
                    match result {
                        Some(Ok(())) => {
                            vetrune_log::info("xwayland_restarted");
                            eprintln!("xwayland-satellite restarted");
                            if let Some(bridge) = data.state.xwayland.as_ref() {
                                xwayland::schedule_stability(retry_tx.clone(), bridge.pid());
                            }
                            data.state.pending_frame = true;
                        }
                        Some(Err(error)) => {
                            vetrune_log::warn("xwayland_restart_failed");
                            eprintln!("xwayland-satellite restart failed: {error}");
                            xwayland::schedule_retry(retry_tx.clone(), restart_attempt);
                            restart_attempt = restart_attempt.saturating_add(1);
                        }
                        None => {}
                    }
                }
                channel::Event::Msg(xwayland::Event::Stable { pid }) => {
                    if data
                        .state
                        .xwayland
                        .as_ref()
                        .is_some_and(|bridge| bridge.is_alive(pid))
                    {
                        eprintln!("xwayland-satellite stable; resetting restart backoff");
                        restart_attempt = 0;
                    }
                }
                channel::Event::Closed => return,
            })?;
    }
    event_loop
        .handle()
        .insert_source(requests, move |event, _, data| {
            use control::Request::*;
            match event {
                channel::Event::Msg(Capture(line, reply)) => {
                    if !data.state.stopped {
                        // On denial the sender drops and the client receives EOF.
                        let _ = data.state.teleport_request(&line, reply);
                    }
                }
                channel::Event::Msg(Command(line, reply)) => {
                    if data.state.stopped {
                        let _ = reply.send(String::new());
                        return;
                    }
                    if line.trim() == "teleport-list" {
                        let response = if data.state.lock.is_some() {
                            "closed".to_owned()
                        } else {
                            data.state.teleport_list()
                        };
                        let _ = reply.send(response);
                        return;
                    }
                    if line.trim() == "teleport-outputs" {
                        let response = if data.state.lock.is_some() {
                            "closed".to_owned()
                        } else {
                            data.state.teleport_outputs()
                        };
                        let _ = reply.send(response);
                        return;
                    }
                    if line.trim() == "lock" {
                        let _ = reply.send(
                            if data.state.lock_session() {
                                "locked"
                            } else {
                                "unavailable"
                            }
                            .into(),
                        );
                        return;
                    }
                    if data.state.lock.is_some() {
                        let _ = reply.send(String::new());
                        return;
                    }
                    if line.trim() == "session-unlocked" {
                        #[cfg(all(target_os = "linux", feature = "drm"))]
                        if direct && data.state.screens.suspended {
                            let _ = reply.send(String::new());
                            return;
                        }
                        let _ = reply.send("yes".into());
                        return;
                    }
                    if line.trim() == "end-session" {
                        if let Err(e) = data.state.save_session() {
                            vetrune_log::warn("session_save_failed");
                            eprintln!("Could not save session: {e}");
                        }
                        data.logout_requested = true;
                        data.state.stopped = true;
                        let _ = reply.send("ok".into());
                        return;
                    }
                    #[cfg(all(target_os = "linux", feature = "drm"))]
                    if direct && line.trim() == "touchpad-reload" {
                        data.touchpads.reload();
                        let _ = reply.send("ok".into());
                        return;
                    }
                    if line.trim() == "restore-session" {
                        let _ = reply.send(
                            data.state
                                .restore_session()
                                .unwrap_or_else(|e| e.to_string()),
                        );
                        return;
                    }
                    if line.trim() == "shell-retry" {
                        data.supervisor.reset();
                        let _ = reply.send("ok".into());
                        return;
                    }
                    if line.trim() == "shell-restart" && data.state.shell_pid == 0 {
                        let _ = reply.send(data.supervisor.recover(&mut data.state));
                        return;
                    }
                    if line.trim() == "keyboard-reload" {
                        let result = match data.state.reload_keyboard() {
                            Ok(()) => "ok".to_owned(),
                            Err(error) => format!("error {error}"),
                        };
                        let _ = reply.send(result);
                        return;
                    }
                    if line.trim() == "idle-reload" {
                        if let Some(idle) = &mut data.idle {
                            idle.reload();
                            let _ = reply.send("ok".into());
                        } else {
                            let _ = reply.send("unavailable".into());
                        }
                        return;
                    }
                    if line.trim() == "scale-reload" {
                        let _ = reply.send(
                            if data.state.reload_scale() {
                                "ok"
                            } else {
                                "unchanged"
                            }
                            .into(),
                        );
                        return;
                    }
                    if let Some(value) = line.trim().strip_prefix("layout-set ") {
                        let name = value.trim().to_ascii_uppercase();
                        let result = data.state.set_layout(&name).unwrap_or("invalid");
                        data.state.pending_frame = true;
                        let _ = reply.send(result.into());
                        return;
                    }
                    if !direct && (line.trim() == "resolution" || line.starts_with("resolution ")) {
                        if let Some(request) = line.trim().strip_prefix("resolution ") {
                            let Some((w, h)) = request
                                .split_once('x')
                                .and_then(|(w, h)| {
                                    Some((w.parse::<i32>().ok()?, h.parse::<i32>().ok()?))
                                })
                                .filter(|(w, h)| {
                                    (1024..=5120).contains(w) && (720..=2880).contains(h)
                                })
                            else {
                                let _ = reply.send("invalid".into());
                                return;
                            };
                            data.state.resize_nested(w, h);
                        }
                        let (w, h) = data.state.pixel_size();
                        let _ = reply.send(format!("{w}x{h}"));
                        return;
                    }
                    if let Some(value) = line.trim().strip_prefix("power-fps ") {
                        let result = match value.trim() {
                            "30" => Some(30),
                            "60" => Some(60),
                            "90" => Some(90),
                            "180" => Some(180),
                            _ => None,
                        };
                        if let Some(hz) = result {
                            if data.state.power_hz != hz {
                                data.state.power_hz = hz;
                                vetrune_log::info("power_limit_changed");
                                if !direct {
                                    nested_diagnostics(&data.state);
                                }
                                data.state.pending_frame = true;
                                data.state.force_redraw = true;
                            }
                            let _ = reply.send("ok".into());
                        } else {
                            let _ = reply.send(String::new());
                        }
                        return;
                    }
                    #[cfg(all(target_os = "linux", feature = "drm"))]
                    if direct && (line.trim() == "displays" || line.starts_with("displays ")) {
                        vetrune_log::trace("display_request");
                        data.state.pending_frame |= data.state.screens.request(line.trim(), reply);
                        return;
                    }
                    if !matches!(line.trim(), "list" | "snapshot" | "layout" | "frames") {
                        data.state.pending_frame = true;
                    }
                    let _ = reply.send(data.state.control(&line));
                }
                channel::Event::Msg(Subscribe(stream)) => {
                    data.subscribers.subscribe(stream, &mut data.state)
                }
                channel::Event::Msg(Viewer(sink)) => {
                    data.state.viewer = sink;
                    data.state.pending_frame = true;
                    data.state.force_redraw = true;
                }
                channel::Event::Closed => data.state.stopped = true,
            }
        })?;
    println!("Wayland socket: {:?}", data.state.socket_name);
    #[cfg(target_os = "linux")]
    xwayland::native::start(&mut event_loop, &mut data, xwayland_tx.clone());
    // Use the same environment as clients, including the real XWayland
    // authority. The compositor itself may still be connected to Xvfb.
    if std::env::var_os("VETRUNE_SYSTEMD_SESSION").is_some() {
        let mut update = data.state.client("timeout");
        update.args([
            "5",
            "dbus-update-activation-environment",
            "--systemd",
            "WAYLAND_DISPLAY",
            "XDG_CURRENT_DESKTOP=Vetrune",
            "XDG_SESSION_TYPE=wayland",
            "VETRUNE_SOCKET",
            "VETRUNE_FRACTIONAL_SCALE",
            "VETRUNE_PRIMARY_SCALE",
            "VETRUNE_NATIVE_DISPLAYS",
            "QT_QPA_PLATFORM",
            "ELECTRON_OZONE_PLATFORM_HINT",
        ]);
        for key in ["DISPLAY", "XAUTHORITY"] {
            if update.get_envs().any(|(k, v)| k == key && v.is_some()) {
                update.arg(key);
            } else {
                update.arg(format!("{key}="));
            }
        }
        if !update.status().is_ok_and(|status| status.success()) {
            return Err("Failed to configure the user activation environment".into());
        }
        if session_proxy::Proxy::load().is_some_and(|proxy| !proxy.publish()) {
            vetrune_log::warn("proxy_unavailable");
            eprintln!("Vetrune: proxy unavailable for D-Bus activated applications");
        }
    }
    #[cfg(all(target_os = "linux", feature = "drm"))]
    if direct && lock::available() {
        sleep::install(&event_loop)?;
    }
    data.supervisor.start(&mut data.state, false)?;
    vetrune_log::info("session_ready");
    if !direct {
        nested_diagnostics(&data.state);
    }
    if direct && std::env::var_os("VETRUNE_LOGIN_SESSION").is_some() {
        let runtime = std::env::var_os("VETRUNE_SESSION_DIR")
            .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
            .ok_or("missing runtime")?;
        std::fs::write(
            std::path::PathBuf::from(runtime).join("session-ready"),
            b"1",
        )?;
    }

    // No periodic timer. Input and client messages wake poll even when a
    // frame deadline is pending. Slow frames are never replayed to catch up.
    let mut next = Instant::now();
    while !data.state.stopped {
        let timeout = wait_for_frame(data.state.pending_frame, next, Instant::now());
        #[cfg(all(target_os = "linux", feature = "drm"))]
        let timeout = timeout
            .into_iter()
            .chain(native::import::pending().then_some(Duration::from_millis(4)))
            .min();
        #[cfg(all(target_os = "linux", feature = "drm"))]
        let timeout = timeout
            .into_iter()
            .chain(
                data.state
                    .screens
                    .deadline()
                    .map(|t| t.saturating_duration_since(Instant::now())),
            )
            .min();
        let timeout = timeout
            .into_iter()
            .chain(data.state.lock_timeout())
            .chain(
                data.idle
                    .as_ref()
                    .filter(|_| data.state.lock.is_none())
                    .and_then(idle::Idle::deadline),
            )
            .chain(data.supervisor.deadline())
            .chain(data.state.clipboard.timeout())
            .min();
        event_loop.dispatch(timeout, &mut data)?;
        data.supervisor.tick(&mut data.state);
        if let Some(idle) = &mut data.idle {
            idle.poll(&mut data.state);
        }
        #[cfg(target_os = "linux")]
        if data.state.xwm_failed {
            xwayland::native::fallback(&event_loop.handle(), &mut data.state, xwayland_tx.clone());
        }
        data.state.dispatch_clipboard(&event_loop.handle());
        let locked = data.state.lock.is_some();
        data.state.tick_lock();
        if locked && data.state.lock.is_none() {
            if let Some(idle) = &mut data.idle {
                idle.input();
            }
        }
        let now = Instant::now();
        #[cfg(all(target_os = "linux", feature = "drm"))]
        let output_due = data.state.screens.deadline().is_some_and(|t| t <= now);
        #[cfg(not(all(target_os = "linux", feature = "drm")))]
        let output_due = false;
        if output_due || (data.state.pending_frame && now >= next) {
            next = now + frame_interval(data.state.power_hz);
            if data.state.space.outputs().nth(1).is_some() {
                data.state.update_moved_scales();
            }
            data.state.pending_frame = draw(&mut data.state)?;
            #[cfg(all(target_os = "linux", feature = "drm"))]
            if let Some(t) = data.state.screens.event_at {
                next = next.min(t);
            }
            // Output removed, presentation failed or the seat was locked.
            // Never defer a capture into another session or mode.
            data.state.capture.fail();
            if data.state.lock.is_none() {
                data.subscribers.publish(&mut data.state);
            }
        }
        #[cfg(all(target_os = "linux", feature = "drm"))]
        native::import::poll_pending();
        data.display_handle.flush_clients()?;
    }
    data.state.teleport_epoch.set_locked(true);
    data.state.cancel_teleport();
    if data.logout_requested {
        session::finish_logout(&mut event_loop, &mut data)?;
    }
    data.state.clear_output_files();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_sleeps_until_an_event_and_busy_frames_are_capped() {
        let now = Instant::now();
        assert_eq!(wait_for_frame(false, now, now), None);
        let interval = frame_interval(MAX_HZ as u32);
        assert_eq!(wait_for_frame(true, now + interval, now), Some(interval));
        assert_eq!(
            wait_for_frame(true, now, now + interval),
            Some(Duration::ZERO)
        );
        assert!(interval * 180 >= Duration::from_secs(1));
        assert!(interval * 179 < Duration::from_secs(1));
    }
}
