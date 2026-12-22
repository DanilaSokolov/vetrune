//! Use a shared snapshot since the shell's active theme is thread-local.
use super::{Dict, ROOT};
use crate::settings::{AppScheme, Config};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, RwLock, mpsc},
};
use zbus::{
    object_server::SignalEmitter,
    zvariant::{OwnedValue, Value},
};

const APPEARANCE: &str = "org.freedesktop.appearance";
const KEYS: [&str; 3] = ["color-scheme", "contrast", "accent-color"];

#[derive(Clone, Copy, PartialEq)]
struct Appearance {
    scheme: u32,
    accent: [u8; 3],
}

impl Appearance {
    fn load() -> Self {
        let cfg = Config::load();
        let theme = crate::theme::resolve(&cfg);
        let dark = match cfg.app_scheme {
            AppScheme::Light => false,
            AppScheme::Dark => true,
            AppScheme::Theme => theme.surface.is_some_and(|c| c.intensity() < 0.5),
        };
        let c = theme.accent;
        Self {
            scheme: if dark { 1 } else { 2 },
            accent: [c.r(), c.g(), c.b()],
        }
    }

    fn value(self, key: &str) -> Option<OwnedValue> {
        match key {
            "color-scheme" => Some(self.scheme.into()),
            "contrast" => Some(0u32.into()),
            "accent-color" => {
                let [r, g, b] = self.accent.map(|v| f64::from(v) / 255.);
                Value::from((r, g, b)).try_into().ok()
            }
            _ => None,
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
enum Error {
    NotFound(String),
}

#[derive(Clone)]
pub(super) struct Settings(Arc<RwLock<Appearance>>);

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    fn read(&self, namespace: &str, key: &str) -> Result<OwnedValue, Error> {
        if namespace == APPEARANCE {
            if let Some(value) = self.current().value(key) {
                return Ok(value);
            }
        }
        Err(Error::NotFound(format!(
            "Unknown setting {namespace}.{key}"
        )))
    }

    fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, Dict> {
        if !namespaces.is_empty()
            && !namespaces.iter().any(|n| {
                n.is_empty()
                    || n == APPEARANCE
                    || n.strip_suffix('*')
                        .is_some_and(|prefix| APPEARANCE.starts_with(prefix))
            })
        {
            return HashMap::new();
        }
        let snapshot = self.current();
        let settings = KEYS
            .into_iter()
            .filter_map(|k| snapshot.value(k).map(|v| (k.to_owned(), v)))
            .collect();
        HashMap::from([(APPEARANCE.to_owned(), settings)])
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: OwnedValue,
    ) -> zbus::Result<()>;
}

static REFRESH: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();

pub(crate) fn refresh() {
    if let Some(sender) = REFRESH.get() {
        let _ = sender.try_send(());
    }
}

impl Settings {
    pub(super) fn new() -> Self {
        Self(Arc::new(RwLock::new(Appearance::load())))
    }

    fn current(&self) -> Appearance {
        *self.0.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn watch(&self, conn: &zbus::blocking::Connection) -> zbus::Result<()> {
        let emitter = SignalEmitter::new(conn.inner(), ROOT)?;
        let (sender, receiver) = mpsc::sync_channel(1);
        let _ = REFRESH.set(sender);
        refresh();
        while receiver.recv().is_ok() {
            let next = Appearance::load();
            let old = self.current();
            if old == next {
                continue;
            }
            *self.0.write().unwrap_or_else(|e| e.into_inner()) = next;
            for key in KEYS {
                if let Some(value) = next.value(key) {
                    if old.value(key).as_ref() != Some(&value) {
                        futures_lite::future::block_on(Self::setting_changed(
                            &emitter, APPEARANCE, key, value,
                        ))?;
                    }
                }
            }
        }
        Ok(())
    }
}
