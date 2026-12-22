//! Desktop and Dock links store catalog IDs only. Resolve them again before launch.
use std::{collections::HashSet, fs, io};

#[derive(Clone)]
pub struct Shortcut {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub window_class: String,
}

#[derive(Clone, Copy)]
pub enum Location {
    Desktop,
    Dock,
}

impl Location {
    pub fn key(self) -> &'static str {
        match self {
            Self::Desktop => "desktop-apps",
            Self::Dock => "dock-pins",
        }
    }

    fn ids(self) -> io::Result<Vec<String>> {
        let text = match fs::read_to_string(crate::preferences::path(self.key())) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut seen = HashSet::new();
        Ok(text
            .lines()
            .filter(|id| valid_id(id) && seen.insert(*id))
            .map(str::to_owned)
            .collect())
    }

    pub fn load(self) -> Vec<Shortcut> {
        crate::launcher::shortcuts(&self.ids().unwrap_or_default())
    }

    pub fn contains(self, id: &str) -> bool {
        self.ids()
            .is_ok_and(|ids| ids.iter().any(|entry| entry == id))
    }

    pub fn set(self, id: &str, add: bool) -> io::Result<()> {
        if !valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid application id",
            ));
        }
        if matches!(self, Self::Dock) && crate::dock::fixed(id) {
            return Ok(());
        }
        let mut ids = self.ids()?;
        if ids.iter().any(|entry| entry == id) == add {
            return Ok(());
        }
        if add {
            ids.push(id.to_owned());
        } else {
            ids.retain(|entry| entry != id);
        }
        crate::preferences::write(self.key(), ids.join("\n").as_bytes())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control)
}
