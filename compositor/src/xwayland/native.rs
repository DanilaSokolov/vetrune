//! Rootless Xwayland managed by the compositor. Keep the privileged XWM
//! socket separate from both the client sockets and the parent X display.
use super::{authority, socket_dir, Bridge, Event, OwnedPath};
use crate::{CalloopData, Smallvil};
use smithay::{
    reexports::calloop::{
        channel, generic::Generic, EventLoop, Interest, LoopHandle, Mode, PostAction,
        RegistrationToken,
    },
    xwayland::{xwm::XwmId, X11Wm, XWayland, XWaylandEvent},
};
use std::{
    env,
    ffi::OsString,
    fs, io,
    os::unix::{
        fs::{symlink, DirBuilderExt},
        process::CommandExt,
    },
    process::{Command, Stdio},
    time::Duration,
};

pub(crate) struct Server {
    number: u16,
    auth: OwnedPath,
    source: RegistrationToken,
    events: RegistrationToken,
}

impl Server {
    pub(crate) fn configure(&self, command: &mut Command) {
        command
            .env("DISPLAY", format!(":{}", self.number))
            .env("XAUTHORITY", &self.auth.0)
            .env("GDK_BACKEND", "wayland,x11");
    }
}

impl Smallvil {
    pub(crate) fn xwm_disconnected(&mut self, id: XwmId) {
        if self.xwm.as_ref().is_some_and(|wm| wm.id() == id) {
            self.xwm_failed = true;
        }
    }
}

// Smithay 0.7 owns Xwayland's socket setup and supports environment overrides,
// but no extra server arguments. Its private launch path points to this
// executable for one exec only, so the real server gets the same Xauthority
// as satellite. No shell, global PATH mutation or unauthenticated X server.
pub(crate) fn exec_server() -> io::Result<()> {
    let Some(path) = env::var_os("VETRUNE_X11_PATH") else {
        return Ok(());
    };
    let auth =
        env::var_os("VETRUNE_X11_AUTH").ok_or_else(|| io::Error::other("missing Xauthority"))?;
    if env::var_os("WAYLAND_SOCKET").is_none()
        || env::args_os().next().as_deref() != Some(std::ffi::OsStr::new("Xwayland"))
    {
        return Err(io::Error::other("invalid Xwayland launch"));
    }
    Err(Command::new("Xwayland")
        .env("PATH", path)
        .env_remove("VETRUNE_X11_PATH")
        .env_remove("VETRUNE_X11_AUTH")
        .args(env::args_os().skip(1))
        .args(["-nolisten", "tcp", "-auth"])
        .arg(auth)
        .exec())
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn launch(handle: &LoopHandle<'static, CalloopData>, state: &mut Smallvil) -> Result<()> {
    let sockets = socket_dir()?;
    let number = (1u16..=63)
        .find(|n| {
            !sockets.join(format!("X{n}")).symlink_metadata().is_ok()
                && !std::path::Path::new(&format!("/tmp/.X{n}-lock"))
                    .symlink_metadata()
                    .is_ok()
        })
        .ok_or("no free X display")?;
    let auth = authority(number)?;
    let dir = auth.0.with_extension("launch");
    let path = env::var_os("PATH").ok_or("missing PATH")?;
    let exe = env::current_exe()?;
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let link = dir.join("Xwayland");
    let result = symlink(exe, &link).and_then(|()| {
        let mut vars = vec![
            (OsString::from("PATH"), dir.clone().into_os_string()),
            ("VETRUNE_X11_PATH".into(), path),
            ("VETRUNE_X11_AUTH".into(), auth.0.clone().into_os_string()),
        ];
        for key in ["LIBGL_ALWAYS_SOFTWARE", "DRI_PRIME", "LP_NUM_THREADS"] {
            if let Some(value) = env::var_os(key) {
                vars.push((key.into(), value));
            }
        }
        XWayland::spawn(
            &state.display_handle,
            u32::from(number),
            vars,
            true,
            Stdio::null(),
            Stdio::inherit(),
            |_| {},
        )
    });
    let _ = fs::remove_file(link);
    let _ = fs::remove_dir(dir);
    let (server, client) = result?;

    // X11Wm and Wayland's xwayland-shell callbacks must share Smallvil.
    // The outer loop also owns DisplayHandle and subscribers, so drive the
    // XWM loop via its readiness fd instead of polling or a second thread.
    let events = EventLoop::<'static, Smallvil>::try_new()?;
    let inner = events.handle();
    let source = handle
        .insert_source(server, move |event, _, data| match event {
            XWaylandEvent::Ready {
                x11_socket,
                display_number,
            } => match X11Wm::start_wm(inner.clone(), x11_socket, client.clone()) {
                Ok(wm) => {
                    data.state.xwm = Some(wm);
                    eprintln!("Vetrune XWM ready on :{display_number}");
                }
                Err(err) => {
                    eprintln!("X11 window manager failed: {err}");
                    data.state.xwm_failed = true;
                }
            },
            XWaylandEvent::Error => data.state.xwm_failed = true,
        })
        .map_err(|e| e.error)?;
    state.xwm_loop = Some(events.handle());
    let events = handle
        .insert_source(
            Generic::new(events, Interest::READ, Mode::Level),
            |_, events, data| {
                // SAFETY: dispatch does not move the event loop or replace its poll fd.
                if let Err(err) =
                    unsafe { events.get_mut() }.dispatch(Duration::ZERO, &mut data.state)
                {
                    eprintln!("X11 event dispatch failed: {err}");
                    data.state.xwm_failed = true;
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| e.error)
        .inspect_err(|_| {
            handle.remove(source);
            state.xwm_loop = None;
        })?;
    state.xserver = Some(Server {
        number,
        auth,
        source,
        events,
    });
    Ok(())
}

pub(crate) fn start(
    event_loop: &mut EventLoop<'static, CalloopData>,
    data: &mut CalloopData,
    tx: channel::Sender<Event>,
) {
    match env::var("VETRUNE_XWAYLAND").as_deref() {
        Ok("0" | "false" | "off") => return,
        Ok("satellite") => (),
        _ => match launch(&event_loop.handle(), &mut data.state) {
            Ok(()) => return,
            Err(err) => eprintln!("Could not start integrated Xwayland: {err}"),
        },
    }
    fallback(&event_loop.handle(), &mut data.state, tx);
}

pub(crate) fn fallback(
    handle: &LoopHandle<CalloopData>,
    state: &mut Smallvil,
    tx: channel::Sender<Event>,
) {
    state.xwm_failed = false;
    state.xwm = None;
    state.xwm_loop = None;
    let reuse = state.xserver.take().map(|server| {
        handle.remove(server.source);
        handle.remove(server.events);
        (server.number, server.auth)
    });
    match Bridge::start(state, tx, reuse) {
        Ok(bridge) => state.xwayland = bridge,
        Err(err) => eprintln!("Wayland-only session: {err}"),
    }
    state.pending_frame = true;
}
