//! Sudo credentials belong to one Store window. Only an explicit opt-in can
//! create an entry in the user's unlocked Secret Service collection.
use super::Secret;
use crate::preferences;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

const PREF: &str = "store-use-keyring";
const TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Remember {
    #[default]
    Never,
    Minutes,
    Always,
}

struct Temporary {
    secret: Secret,
    deadline: Instant,
    created: SystemTime,
}

impl Temporary {
    fn valid(&self) -> bool {
        // Linux's monotonic clock can pause during suspend.
        Instant::now() < self.deadline && self.created.elapsed().is_ok_and(|age| age < TTL)
    }
}

fn persistent_allowed() -> bool {
    !super::demo() && !std::path::Path::new("/.dockerenv").exists()
}

#[derive(Clone, Default)]
pub struct Credentials(Arc<Mutex<Option<Temporary>>>);

impl Credentials {
    pub fn preference_path() -> std::path::PathBuf {
        preferences::path(PREF)
    }

    pub fn temporary(&self) -> bool {
        if let Ok(mut slot) = self.0.lock() {
            if slot.as_ref().is_some_and(Temporary::valid) {
                return true;
            }
            *slot = None;
        }
        false
    }

    pub fn mode(&self) -> Remember {
        if self.temporary() {
            return Remember::Minutes;
        }
        if persistent_allowed()
            && std::fs::read(Self::preference_path()).as_deref().ok() == Some(b"1")
        {
            Remember::Always
        } else {
            Remember::Never
        }
    }

    pub(super) fn get(&self, mode: Remember) -> Option<Secret> {
        match mode {
            Remember::Minutes => self
                .0
                .lock()
                .ok()?
                .as_ref()
                .filter(|entry| entry.valid())
                .map(|entry| entry.secret.clone()),
            Remember::Always if self.mode() == Remember::Always => {
                keyring(Operation::Read).ok().flatten()
            }
            _ => None,
        }
    }

    pub(super) fn save(&self, mode: Remember, secret: Secret) -> Result<(), ()> {
        match mode {
            Remember::Never => {}
            Remember::Minutes => {
                let until = Instant::now() + TTL;
                *self.0.lock().map_err(|_| ())? = Some(Temporary {
                    secret,
                    deadline: until,
                    created: SystemTime::now(),
                });
                let cache = Arc::downgrade(&self.0);
                // Expire even when the window is hidden and no frames are painted.
                std::thread::spawn(move || {
                    std::thread::sleep(until.saturating_duration_since(Instant::now()));
                    if let Some(cache) = cache.upgrade()
                        && let Ok(mut slot) = cache.lock()
                        && slot.as_ref().is_some_and(|entry| entry.deadline == until)
                    {
                        *slot = None;
                    }
                });
            }
            Remember::Always => {
                keyring(Operation::Write(&secret))?;
                if preferences::write(PREF, b"1").is_err() {
                    let _ = keyring(Operation::Clear);
                    return Err(());
                }
            }
        }
        Ok(())
    }

    pub fn forget(&self) -> Result<(), ()> {
        *self.0.lock().map_err(|_| ())? = None;
        if Self::has_keyring_entry() {
            // A locked collection must not re-enable reuse on next launch.
            preferences::write(PREF, b"delete").map_err(|_| ())?;
            keyring(Operation::Clear)?;
            preferences::write(PREF, b"0").map_err(|_| ())?;
        }
        Ok(())
    }

    pub fn has_keyring_entry() -> bool {
        persistent_allowed()
            && std::fs::read(Self::preference_path()).is_ok_and(|p| p == b"1" || p == b"delete")
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Operation<'a> {
    Probe,
    Read,
    Write(&'a str),
    Clear,
}

pub(super) fn unlocked() -> bool {
    keyring(Operation::Probe).is_ok()
}

#[cfg(not(target_os = "linux"))]
fn keyring(_: Operation<'_>) -> Result<Option<Secret>, ()> {
    Err(())
}

// Called only from a worker. Never unlock a collection on the user's behalf.
#[cfg(target_os = "linux")]
fn keyring(op: Operation<'_>) -> Result<Option<Secret>, ()> {
    use secret_service::{EncryptionType, blocking::SecretService};
    use std::collections::HashMap;
    if !persistent_allowed() || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return Err(());
    }
    let bus = zbus::blocking::connection::Builder::session()
        .map_err(|_| ())?
        .method_timeout(Duration::from_secs(4))
        .build()
        .map_err(|_| ())?;
    let service = SecretService::connect_with_existing(EncryptionType::Dh, bus).map_err(|_| ())?;
    let collection = service.get_default_collection().map_err(|_| ())?;
    collection.ensure_unlocked().map_err(|_| ())?;
    let machine = std::fs::read_to_string("/etc/machine-id").map_err(|_| ())?;
    if machine.trim().is_empty() {
        return Err(());
    }
    let uid = unsafe { libc::getuid() }.to_string();
    let attrs = HashMap::from([
        ("application", "org.vetrune.Store"),
        ("purpose", "sudo-install"),
        ("machine", machine.trim()),
        ("uid", uid.as_str()),
    ]);
    match op {
        Operation::Probe => {}
        Operation::Write(secret) => {
            collection
                .create_item(
                    "Vetrune Store · sudo",
                    attrs,
                    secret.as_bytes(),
                    true,
                    "text/plain",
                )
                .map_err(|_| ())?;
        }
        Operation::Read => {
            let items = collection.search_items(attrs).map_err(|_| ())?;
            let [item] = items.as_slice() else {
                return Err(());
            };
            item.ensure_unlocked().map_err(|_| ())?;
            let bytes = zeroize::Zeroizing::new(item.get_secret().map_err(|_| ())?);
            let text = std::str::from_utf8(&bytes).map_err(|_| ())?;
            if text.is_empty() || text.len() > 2048 || text.contains(['\r', '\n', '\0']) {
                return Err(());
            }
            return Ok(Some(Secret::new(text.to_owned())));
        }
        Operation::Clear => {
            for item in collection.search_items(attrs).map_err(|_| ())? {
                item.ensure_unlocked().map_err(|_| ())?;
                item.delete().map_err(|_| ())?;
            }
        }
    }
    Ok(None)
}
