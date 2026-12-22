//! Keep user documents separate from UI preferences. Lock a stable sibling
//! file because atomic saves replace the data file's inode.
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

pub struct Store {
    path: PathBuf,
    _lock: File,
}

pub fn open(app: &str) -> io::Result<(Store, Option<String>)> {
    let name = match app {
        "calendar" => "calendar.json",
        "notes" => "notes.json",
        "mail" => "mail.json",
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let absolute = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Missing HOME or XDG_DATA_HOME"))?;
    let dir = base.join("vetrune");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(format!(".{app}.lock")))?;
    lock.try_lock().map_err(|err| match err {
        fs::TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            crate::i18n::tr("This app is already open.").to_owned(),
        ),
        fs::TryLockError::Error(error) => error,
    })?;
    let path = dir.join(name);
    let contents = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(mut file) if file.metadata()?.is_file() => {
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            Some(text)
        }
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok((Store { path, _lock: lock }, contents))
}

impl Store {
    pub fn save(&self, text: &str) -> io::Result<()> {
        crate::preferences::replace_file(&self.path, text.as_bytes())
    }
}
