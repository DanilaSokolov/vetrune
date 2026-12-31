//! The shell and compositor use the same on-disk keyboard profile.
//! A missing binding disables that action. Validate the entire profile before use.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, fs, io};

pub const FILE: &str = "keyboard.json";
#[rustfmt::skip]
pub const KEYS: &[&str] = &[
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M",
    "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
    "Space", "Tab", "Enter", "Escape", "Backspace", "Delete",
    "Home", "End", "PageUp", "PageDown", "Left", "Right", "Up", "Down",
    ",", ".", "/", "-", "=", "[", "]",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapsLock {
    #[default]
    Normal,
    Control,
    Escape,
    SwapControl,
    Disabled,
}

impl CapsLock {
    pub const ALL: [Self; 5] = [
        Self::Normal,
        Self::Control,
        Self::Escape,
        Self::SwapControl,
        Self::Disabled,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Normal => "Caps Lock",
            Self::Control => "Ctrl",
            Self::Escape => "Esc",
            Self::SwapControl => "keyboard.swap",
            Self::Disabled => "keyboard.caps_off",
        }
    }

    pub fn xkb_options(self) -> Option<String> {
        Some(
            match self {
                Self::Normal => return None,
                Self::Control => "ctrl:nocaps",
                Self::Escape => "caps:escape",
                Self::SwapControl => "ctrl:swapcaps",
                Self::Disabled => "caps:none",
            }
            .into(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Apps,
    Files,
    Terminal,
    Settings,
    Displays,
    Layout,
    Next,
    Previous,
    Minimize,
    Zoom,
    Fullscreen,
    Desktop,
    Overview,
    Workspace1,
    Workspace2,
    Workspace3,
    Workspace4,
    WorkspaceNext,
    WorkspacePrevious,
    TileLeft,
    TileRight,
    Close,
    Lock,
}

impl Action {
    pub const ALL: [Self; 23] = [
        Self::Apps,
        Self::Files,
        Self::Terminal,
        Self::Settings,
        Self::Displays,
        Self::Layout,
        Self::Next,
        Self::Previous,
        Self::Minimize,
        Self::Zoom,
        Self::Fullscreen,
        Self::Desktop,
        Self::Overview,
        Self::Workspace1,
        Self::Workspace2,
        Self::Workspace3,
        Self::Workspace4,
        Self::WorkspaceNext,
        Self::WorkspacePrevious,
        Self::TileLeft,
        Self::TileRight,
        Self::Close,
        Self::Lock,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Apps => "Applications",
            Self::Files => "Files",
            Self::Terminal => "Terminal",
            Self::Settings => "Settings",
            Self::Displays => "Displays",
            Self::Layout => "English / Russian",
            Self::Next => "Next window",
            Self::Previous => "Previous window",
            Self::Minimize => "Minimize",
            Self::Zoom => "Zoom / Restore",
            Self::Fullscreen => "Toggle full screen",
            Self::Desktop => "Show / Restore Desktop",
            Self::Overview => "Window overview",
            Self::Workspace1 => "Workspace 1",
            Self::Workspace2 => "Workspace 2",
            Self::Workspace3 => "Workspace 3",
            Self::Workspace4 => "Workspace 4",
            Self::WorkspaceNext => "Next workspace",
            Self::WorkspacePrevious => "Previous workspace",
            Self::TileLeft => "Tile window left",
            Self::TileRight => "Tile window right",
            Self::Close => "Close window",
            Self::Lock => "keyboard.lock",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
    pub key: String,
}

impl Default for Binding {
    fn default() -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            logo: true,
            key: "Space".into(),
        }
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (enabled, label) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.logo, "Super"),
        ] {
            if enabled {
                write!(f, "{label} + ")?;
            }
        }
        f.write_str(&self.key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyboard {
    pub rate: i32,
    pub delay: i32,
    #[serde(default)]
    pub caps_lock: CapsLock,
    pub bindings: BTreeMap<Action, Binding>,
}

impl Default for Keyboard {
    fn default() -> Self {
        use Action::*;
        let ctrl = |key: &str| Binding {
            ctrl: true,
            logo: false,
            key: key.into(),
            ..Binding::default()
        };
        let alt = |key: &str| Binding {
            alt: true,
            logo: false,
            key: key.into(),
            ..Binding::default()
        };
        let logo = |key: &str| Binding {
            key: key.into(),
            ..Binding::default()
        };
        let bindings = BTreeMap::from([
            (Apps, logo("Space")),
            (Files, logo("E")),
            (
                Terminal,
                Binding {
                    alt: true,
                    ..ctrl("T")
                },
            ),
            (Settings, logo(",")),
            (Displays, logo("P")),
            (Layout, ctrl("Space")),
            (Next, alt("Tab")),
            (
                Previous,
                Binding {
                    shift: true,
                    ..alt("Tab")
                },
            ),
            (Minimize, logo("M")),
            (Zoom, logo("Up")),
            (Fullscreen, logo("F11")),
            (Desktop, logo("D")),
            (Overview, logo("W")),
            (Workspace1, logo("1")),
            (Workspace2, logo("2")),
            (Workspace3, logo("3")),
            (Workspace4, logo("4")),
            (WorkspaceNext, logo("Right")),
            (WorkspacePrevious, logo("Left")),
            (TileLeft, logo("[")),
            (TileRight, logo("]")),
            (Close, alt("F4")),
            (Lock, logo("L")),
        ]);
        Self {
            rate: 25,
            delay: 200,
            caps_lock: CapsLock::default(),
            bindings,
        }
    }
}

impl Keyboard {
    pub fn load() -> Result<Self, String> {
        let bytes = match fs::read(crate::preferences::path(FILE)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let config: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self) -> Result<(), String> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::preferences::write(FILE, &bytes).map_err(|e| e.to_string())
    }

    pub fn conflict(&self) -> Option<(Action, Action)> {
        self.bindings.iter().find_map(|(&action, binding)| {
            self.bindings
                .range(..action)
                .find(|(_, other)| *other == binding)
                .map(|(&first, _)| (first, action))
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(0..=60).contains(&self.rate) || !(100..=1500).contains(&self.delay) {
            return Err("keyboard.invalid".into());
        }
        for b in self.bindings.values() {
            if !KEYS.contains(&b.key.as_str())
                || !(b.ctrl || b.alt || b.logo)
                || (b.ctrl && b.alt && b.key.starts_with('F') && b.key.len() > 1)
            {
                return Err("keyboard.invalid".into());
            }
        }
        if self.conflict().is_some() {
            return Err("keyboard.conflict".into());
        }
        Ok(())
    }

    /// Match the unmodified Latin XKB symbol, even in the Russian group.
    pub fn resolve(
        &self,
        key: u32,
        ctrl: bool,
        alt: bool,
        shift: bool,
        logo: bool,
    ) -> Option<Action> {
        if !ctrl && !alt && !logo {
            return None;
        }
        let key = match key {
            0xfe20 => 0xff09, // ISO_Left_Tab
            0x41..=0x5a => key + 32,
            _ => key,
        };
        let lookup = |shift| {
            self.bindings.iter().find_map(|(&action, b)| {
                ((b.ctrl, b.alt, b.shift, b.logo) == (ctrl, alt, shift, logo)
                    && keysym(&b.key) == Some(key))
                .then_some(action)
            })
        };
        lookup(shift).or_else(|| {
            // Preserve the original Ctrl+Shift+Space variant until explicitly rebound.
            if shift && ctrl && !logo && !alt && key == 32 && lookup(false) == Some(Action::Layout)
            {
                Some(Action::Layout)
            } else {
                None
            }
        })
    }
}

fn keysym(key: &str) -> Option<u32> {
    Some(match key {
        "Space" => 0x20,
        "Tab" => 0xff09,
        "Enter" => 0xff0d,
        "Escape" => 0xff1b,
        "Backspace" => 0xff08,
        "Delete" => 0xffff,
        "Home" => 0xff50,
        "End" => 0xff57,
        "PageUp" => 0xff55,
        "PageDown" => 0xff56,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        k if k.len() == 1 => k.as_bytes()[0].to_ascii_lowercase() as u32,
        k => 0xffbd + k.strip_prefix('F')?.parse::<u8>().ok()? as u32,
    })
}
