//! Supervise the shell independently of the Wayland server. The compositor
//! keeps its seat, lock, socket, clients and XWM across a shell failure.
use crate::{CalloopData, Smallvil};
use smithay::reexports::calloop::{channel, EventLoop};
use std::time::{Duration, Instant};

/// Let responsive clients flush their state before the Wayland socket closes.
/// Only explicit logout enters here. A stalled client cannot hold up teardown.
pub fn finish_logout(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
) -> Result<(), Box<dyn std::error::Error>> {
    use smithay::utils::IsAlive;
    let windows: Vec<_> = data.state.space.elements().cloned().collect();
    for window in &windows {
        if data.state.is_shell_window(window) {
            if let Some(top) = window.toplevel() {
                if data.state.shell.as_ref() == Some(top.wl_surface()) {
                    top.send_close();
                }
            }
        } else {
            data.state.close_window(window);
        }
    }
    data.display_handle.flush_clients()?;
    let deadline = Instant::now() + Duration::from_millis(750);
    while windows.iter().any(|window| window.alive()) {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        event_loop.dispatch(remaining, data)?;
        data.display_handle.flush_clients()?;
    }
    Ok(())
}

pub(crate) struct Supervisor {
    tx: channel::Sender<u32>,
    started: Instant,
    failures: u8,
    retry: Option<Instant>,
}

impl Supervisor {
    pub fn install(
        event_loop: &EventLoop<CalloopData>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let (tx, rx) = channel::channel();
        event_loop.handle().insert_source(rx, |event, _, data| {
            let channel::Event::Msg(pid) = event else {
                return;
            };
            if pid != data.state.shell_pid || data.state.stopped {
                return;
            }
            let state = &mut data.state;
            vetrune_log::warn("shell_exited");
            state.shell_pid = 0;
            state.shell = None;
            state.dock_surface = None;
            state.menubar_surface = None;
            state.panel_menu = false;
            state.dock_bounds = None;
            state.dock_reserve = 108;
            state.dock_tooltip_rows = 0;
            state.overlay = None;
            state.passive_overlay = false;
            state.flat_overlay = false;
            state.pending_frame = true;
            state.force_redraw = true;
            if data.supervisor.started.elapsed() >= Duration::from_secs(60) {
                data.supervisor.failures = 0;
            }
            data.supervisor.failed();
        })?;
        Ok(Self {
            tx,
            started: Instant::now(),
            failures: 0,
            retry: None,
        })
    }

    fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
        // Never spin on a broken theme, package or missing shared library.
        // Leave existing clients usable even if recovery mode also fails.
        self.retry = match self.failures {
            1..=3 => Some(Instant::now() + Duration::from_millis(200 << (self.failures - 1))),
            _ => {
                eprintln!("Shell restart limit reached. Waiting for shell-restart or logout.");
                None
            }
        };
    }

    pub fn deadline(&self) -> Option<Duration> {
        self.retry
            .map(|time| time.saturating_duration_since(Instant::now()))
    }

    pub fn recover(&mut self, state: &mut Smallvil) -> String {
        self.failures = 0;
        self.start(state, true)
            .map_or_else(|e| e.to_string(), |_| "ok".into())
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }

    pub fn tick(&mut self, state: &mut Smallvil) {
        if self.deadline() == Some(Duration::ZERO) && !state.stopped {
            self.retry = None;
            if let Err(error) = self.start(state, true) {
                vetrune_log::error("shell_restart_failed");
                eprintln!("Shell restart failed: {error}");
                self.failed();
            }
        }
    }

    pub fn start(&mut self, state: &mut Smallvil, recovering: bool) -> std::io::Result<()> {
        let mut command = state.client("desktop");
        for key in [
            "VETRUNE_CAN_LOCK",
            "VETRUNE_DOCK_SURFACE",
            "VETRUNE_MENUBAR_SURFACE",
            "VETRUNE_RECOVERING",
        ] {
            command.env_remove(key);
        }
        if crate::lock::available() {
            command.env("VETRUNE_CAN_LOCK", "1");
        }
        if recovering {
            command.env("VETRUNE_RECOVERING", "1");
        }
        if self.failures >= 3 {
            command.arg("--recovery-shell");
        } else {
            command
                .env("VETRUNE_DOCK_SURFACE", "1")
                .env("VETRUNE_MENUBAR_SURFACE", "1");
        }
        let mut shell = command.spawn()?;
        self.started = Instant::now();
        self.retry = None;
        let pid = shell.id();
        state.shell_pid = pid;
        if recovering {
            vetrune_log::info("shell_restarted");
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let status = shell.wait();
            eprintln!("Shell {pid} exited: {status:?}");
            let _ = tx.send(pid);
        });
        Ok(())
    }
}
