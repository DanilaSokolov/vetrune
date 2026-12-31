//! The compositor owns both the lock scene and its keyboard. No client
//! surface or control socket command can submit credentials or unlock.
use crate::{Smallvil, preferences, wire};
use smithay::{
    input::keyboard::{keysyms::*, xkb},
    utils::SERIAL_COUNTER,
};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const HELPER: &str = "/usr/lib/vetrune/lock-auth";
static SERIAL: AtomicU64 = AtomicU64::new(1);
pub fn available() -> bool {
    std::env::var_os("VETRUNE_LOGIN_SESSION").is_some()
        && std::env::var_os("VETRUNE_LIVE_STARTED").is_none()
        && Path::new(HELPER).is_file()
        && Path::new("/etc/pam.d/vetrune-lock").is_file()
        && unsafe { libc::getuid() } != 0
}
struct Attempt {
    child: Child,
    until: Instant,
    finger: bool,
}
impl Drop for Attempt {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub struct Lock {
    user: String,
    ru: bool,
    finger: bool,
    keys: xkb::State,
    password: Zeroizing<String>,
    attempt: Option<Attempt>,
    retry_at: Instant,
    status: &'static str,
    card: Option<wire::Layer>,
    minute: i64,
}

impl Smallvil {
    pub(crate) fn lock_session(&mut self) -> bool {
        if self.lock.is_some() {
            return true;
        }
        if !available() {
            return false;
        }
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let Some(map) = xkb::Keymap::new_from_names(
            &context,
            "",
            "",
            "us,ru",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        ) else {
            return false;
        };
        self.teleport_epoch.set_locked(true);
        self.cancel_teleport();
        let keys = xkb::State::new(&map);
        if let Some(path) = preferences::lock_marker() {
            let epoch = self.start_time.elapsed().as_nanos().to_le_bytes();
            if let Err(error) = preferences::replace_file(&path, &epoch) {
                eprintln!("Could not invalidate temporary Store credentials: {error}");
            }
        }
        self.clear_clipboard();
        let user = Command::new("/usr/bin/id")
            .arg("-un")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        let ru = fs::read_to_string(preferences::path("language"))
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_default()
            .starts_with("ru");
        let finger = Path::new("/etc/pam.d/vetrune-fingerprint").is_file()
            && fs::read(preferences::path("lock-fingerprint")).is_ok_and(|v| v == b"1");
        let keyboard = self.seat.get_keyboard().unwrap();
        // Popups may have an active input grab. End it before clearing focus.
        keyboard.unset_grab(self);
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(
                self,
                SERIAL_COUNTER.next_serial(),
                self.start_time.elapsed().as_millis() as u32,
            );
        }
        // Release keys that were forwarded before locking. Locked input never
        // enters the application's XKB state (including its tracing hooks).
        for key in keyboard.pressed_keys() {
            let time = self.start_time.elapsed().as_millis() as u32;
            keyboard.input::<(), _>(
                self,
                key,
                smithay::backend::input::KeyState::Released,
                SERIAL_COUNTER.next_serial(),
                time,
                |_, _, _| smithay::input::keyboard::FilterResult::Forward,
            );
        }
        keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        self.swallowed.clear();
        self.alt_tab_cycle.clear();
        self.lock = Some(Lock {
            user,
            ru,
            keys,
            finger,
            password: Zeroizing::new(String::with_capacity(512)),
            attempt: None,
            retry_at: Instant::now(),
            status: "",
            card: None,
            minute: -1,
        });
        self.force_redraw = true;
        self.pending_frame = true;
        true
    }
    pub(crate) fn lock_timeout(&self) -> Option<Duration> {
        let lock = self.lock.as_ref()?;
        if lock.attempt.is_some() {
            return Some(Duration::from_millis(80));
        }
        #[cfg(all(target_os = "linux", feature = "drm"))]
        if self.screens.sleeping() {
            return None;
        }
        // The lock card displays minutes. Align the next wake with the clock
        // boundary even if an unrelated input event interrupted the wait.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Some(Duration::from_millis(
            60_000 - (now.as_millis() % 60_000) as u64,
        ))
    }

    pub fn tick_lock(&mut self) {
        let Some(lock) = &mut self.lock else { return };
        if lock.poll() {
            self.lock = None;
            self.teleport_epoch.set_locked(false);
            self.force_redraw = true;
            self.pending_frame = true;
            self.focus_next_visible(None);
        } else if lock.card.is_none() {
            self.pending_frame = true;
        }
    }
}
impl Lock {
    fn tr(&self, key: &str) -> &'static str {
        let lines = if self.ru {
            include_str!("../../locales/ru/lock.tsv")
        } else {
            include_str!("../../locales/en/lock.tsv")
        };
        lines
            .lines()
            .filter_map(|s| s.split_once('\t'))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
            .unwrap_or("")
    }
    fn poll(&mut self) -> bool {
        let now = Instant::now();
        let minute = unsafe { libc::time(std::ptr::null_mut()) } as i64 / 60;
        if self.minute != minute {
            self.minute = minute;
            self.card = None
        }
        if let Some(job) = &mut self.attempt {
            match job.child.try_wait() {
                Ok(None) if now < job.until => return false,
                Ok(Some(status)) if status.success() && now < job.until => return true,
                _ => {
                    self.status = if job.finger {
                        "lock_retry"
                    } else {
                        "lock_failed"
                    };
                    self.attempt = None;
                    self.retry_at = now + Duration::from_secs(1);
                    self.card = None;
                }
            }
        }
        false
    }
    fn start(&mut self, finger: bool) {
        if Instant::now() < self.retry_at
            || (finger && !self.finger)
            || (!finger && self.password.is_empty())
        {
            return;
        }
        let child = Command::new(HELPER)
            .arg(if finger { "fingerprint" } else { "password" })
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        self.status = "lock_error";
        if let Ok(child) = child {
            let mut job = Attempt {
                child,
                until: Instant::now() + Duration::from_secs(30),
                finger,
            };
            let sent = job.child.stdin.take().is_some_and(|mut input| {
                finger || input.write_all(self.password.as_bytes()).is_ok()
            });
            if sent {
                self.attempt = Some(job);
                self.status = if finger { "lock_touch" } else { "lock_wait" };
            }
        }
        self.password.zeroize();
    }
    #[allow(non_upper_case_globals)]
    pub fn key(&mut self, key: xkb::Keycode, down: bool) {
        self.keys.update_key(
            key,
            if down {
                xkb::KeyDirection::Down
            } else {
                xkb::KeyDirection::Up
            },
        );
        if !down {
            return;
        }
        let sym = self.keys.key_get_one_sym(key).raw();
        let ctrl = self
            .keys
            .mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE);
        if self.attempt.is_some() {
            if sym == KEY_Escape && self.attempt.as_ref().is_some_and(|a| a.finger) {
                self.attempt = None;
                self.status = "";
                self.card = None;
            }
            return;
        }
        self.status = "";
        match sym {
            KEY_F9 => self.start(true),
            KEY_Return | KEY_KP_Enter => self.start(false),
            KEY_Escape => self.password.zeroize(),
            KEY_BackSpace => {
                self.password.pop();
            }
            KEY_space if ctrl => {
                let group = self.keys.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE);
                self.keys.update_mask(0, 0, 0, 0, 0, 1 - group.min(1));
            }
            _ if !ctrl => {
                if let Some(c) =
                    char::from_u32(self.keys.key_get_utf32(key)).filter(|c| !c.is_control())
                {
                    if self.password.len() + c.len_utf8() <= 512 {
                        self.password.push(c)
                    }
                }
            }
            _ => (),
        }
        self.card = None;
    }
    pub fn frame(&mut self, width: u32, height: u32, eco_glass: bool) -> wire::Frame {
        if self.card.is_none() {
            let seconds = unsafe { libc::time(std::ptr::null_mut()) };
            let mut tm = std::mem::MaybeUninit::uninit();
            let time = if unsafe { libc::localtime_r(&seconds, tm.as_mut_ptr()) }.is_null() {
                String::new()
            } else {
                let tm = unsafe { tm.assume_init() };
                format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
            };
            let layout = if self.keys.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE) == 1 {
                "RU"
            } else {
                "EN"
            };
            let caps = if self
                .keys
                .mod_name_is_active(xkb::MOD_NAME_CAPS, xkb::STATE_MODS_EFFECTIVE)
            {
                " · Caps Lock"
            } else {
                ""
            };
            let status = if self.status.is_empty() {
                format!("{layout}{caps}  ·  Ctrl + Space")
            } else {
                self.tr(self.status).to_owned()
            };
            let pixels = crate::lock_art::draw(
                760,
                520,
                &self.user,
                &time,
                &status,
                self.password.chars().count(),
                self.ru,
                self.finger,
            );
            self.card = Some(wire::Layer {
                id: wire::LOCK_CARD,
                kind: 1,
                revision: SERIAL.fetch_add(1, Ordering::Relaxed),
                width: 760,
                height: 520,
                pixels: Arc::new(pixels),
                ..Default::default()
            });
        }
        wire::Frame {
            scale_milli: crate::display::override_tenths().unwrap_or_default(),
            eco_glass,
            width,
            height,
            layers: vec![
                wire::Layer {
                    id: wire::LOCK_BACKDROP,
                    revision: 1,
                    kind: 1,
                    width: 1,
                    height: 1,
                    pixels: Arc::new(vec![16, 27, 48, 255]),
                    ..Default::default()
                },
                self.card.as_ref().unwrap().clone(),
            ],
            ..Default::default()
        }
    }
}
