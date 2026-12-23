//! Atomic, per-user persistence for Vetrune preferences.
//!
//! The helper deliberately requires HOME even when XDG_CONFIG_HOME is set.
//! This keeps an unset login environment from silently writing to `/` or the
//! process working directory.
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

/// Per-session generation for invalidating cached authorizations.
pub(crate) fn lock_marker() -> Option<PathBuf> {
    let mut path = env::var_os("VETRUNE_SOCKET").filter(|value| !value.is_empty())?;
    path.push(".lock-epoch");
    Some(PathBuf::from(path))
}

fn root() -> io::Result<PathBuf> {
    let home = env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "HOME is not set; refusing to write Vetrune preferences",
            )
        })?;
    if !home.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "HOME must be an absolute path; refusing to write Vetrune preferences",
        ));
    }
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    Ok(base.join("vetrune"))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Return the canonical location for a preference file.
///
/// The sentinel path is intentionally unwritable when the environment is
/// incomplete. Callers that need an error should use [`write`].
pub fn path(name: &str) -> PathBuf {
    if !valid_name(name) {
        return PathBuf::from("/dev/null/vetrune/invalid-name");
    }
    root()
        .unwrap_or_else(|_| PathBuf::from("/dev/null/vetrune"))
        .join(name)
}

/// Atomically replace a preference file with mode 0600 contents.
pub fn write(name: &str, bytes: &[u8]) -> io::Result<()> {
    if !valid_name(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Vetrune preference name",
        ));
    }
    let directory = root()?;
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    dirs.mode(0o700);
    dirs.create(&directory)?;

    replace_file(&directory.join(name), bytes)
}

/// The caller supplies the final path in an existing, private directory.
pub(crate) fn replace_file(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_string_lossy();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = directory.join(format!(".{name}.tmp-{}-{stamp}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temporary)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(directory)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
