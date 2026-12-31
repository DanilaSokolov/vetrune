use serde::{Deserialize, Serialize};
use std::{fs, io, path::PathBuf};

const DEFAULT_BACKGROUND: [u8; 3] = [0x0d, 0x13, 0x1f];
const DEFAULT_FOREGROUND: [u8; 3] = [0xda, 0xe2, 0xf1];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum Cursor {
    #[default]
    Bar,
    Block,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum Scheme {
    #[default]
    Theme,
    Dark,
    Light,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum Shell {
    #[default]
    Bash,
    Sh,
    Zsh,
    Fish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub(super) enum ProfileKind {
    #[default]
    Ssh,
    Container,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ConnectionProfile {
    pub name: String,
    pub kind: ProfileKind,
    /// SSH host or container name. This is passed as one argv item and never
    /// interpreted as shell syntax.
    pub target: String,
    pub user: String,
    pub port: u16,
    pub color: [u8; 3],
}

impl Default for ConnectionProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: ProfileKind::Ssh,
            target: String::new(),
            user: String::new(),
            port: 22,
            color: [93, 145, 255],
        }
    }
}

impl Shell {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Sh => "sh",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
        }
    }

    /// Return a shell executable only from the trusted system directories.
    /// This intentionally does not interpret a user supplied command string.
    pub(super) fn path(self) -> Option<PathBuf> {
        ["/bin", "/usr/bin", "/usr/local/bin"]
            .into_iter()
            .map(|directory| PathBuf::from(directory).join(self.name()))
            .find(|path| is_executable(path))
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Config {
    pub font_size: u8,
    pub line_height: u16,
    pub padding: u8,
    pub scrollback: usize,
    pub scroll_on_input: bool,
    pub cursor: Cursor,
    pub blink: bool,
    pub scheme: Scheme,
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub shell: Shell,
    pub profiles: Vec<ConnectionProfile>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_size: 14,
            line_height: 134,
            padding: 18,
            scrollback: 4096,
            scroll_on_input: true,
            cursor: Cursor::Bar,
            blink: false,
            scheme: Scheme::Theme,
            background: DEFAULT_BACKGROUND,
            foreground: DEFAULT_FOREGROUND,
            shell: Shell::Bash,
            profiles: Vec::new(),
        }
    }
}

impl Config {
    pub(super) fn validate(&self) -> io::Result<()> {
        if !(10..=28).contains(&self.font_size) {
            return Err(invalid("font_size must be between 10 and 28"));
        }
        if !(100..=180).contains(&self.line_height) {
            return Err(invalid("line_height must be between 100 and 180"));
        }
        if self.padding > 36 {
            return Err(invalid("padding must be between 0 and 36"));
        }
        if self.scrollback > 20_000 {
            return Err(invalid("scrollback must be between 0 and 20000"));
        }
        if self.profiles.len() > 32 {
            return Err(invalid("profiles must contain at most 32 entries"));
        }
        let mut names = std::collections::HashSet::new();
        for profile in &self.profiles {
            let identifier = |s: &str| {
                !s.starts_with('-')
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            };
            if profile.name.trim().is_empty()
                || profile.name.chars().any(char::is_control)
                || !names.insert(profile.name.trim())
                || profile.target.is_empty()
                || !(identifier(&profile.target)
                    || (profile.kind == ProfileKind::Ssh
                        && profile.target.parse::<std::net::Ipv6Addr>().is_ok()))
                || !identifier(&profile.user)
                || profile.name.chars().count() > 48
                || profile.target.chars().count() > 255
                || profile.user.chars().count() > 128
                || (profile.kind == ProfileKind::Ssh && profile.port == 0)
            {
                return Err(invalid("invalid connection profile"));
            }
        }
        Ok(())
    }

    pub(super) fn load() -> io::Result<Self> {
        let path = path();
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let config = serde_json::from_str::<Self>(&text)
            .map_err(|error| invalid(format!("invalid terminal configuration: {error}")))?;
        config.validate()?;
        Ok(config)
    }

    pub(super) fn save(&self) -> io::Result<()> {
        self.validate()?;
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|error| {
            io::Error::other(format!("serialize terminal configuration: {error}"))
        })?;
        bytes.push(b'\n');
        crate::preferences::write("terminal.json", &bytes)
    }
}

pub(super) fn path() -> PathBuf {
    crate::preferences::path("terminal.json")
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn is_executable(path: &std::path::Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
