use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// An item in a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
    pub size: u64,
}

/// Return whether a regular file is suitable for opening in the text editor.
///
/// This deliberately uses the file contents instead of the filename: a text
/// document can have no extension, while an arbitrary binary can be renamed
/// to look like one. The bounded read keeps opening a large file responsive,
/// and rejects NUL/control-heavy or non-UTF-8 data before it reaches the
/// editor.
pub fn is_text_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut sample = Vec::with_capacity(8192);
    if file.take(8192).read_to_end(&mut sample).is_err() {
        return false;
    }
    if sample.is_empty() {
        return true;
    }
    if let Err(error) = std::str::from_utf8(&sample)
        && !(error.error_len().is_none() && metadata.len() > sample.len() as u64)
    {
        return false;
    }
    !sample.iter().any(|byte| {
        *byte == 0
            || (*byte < 0x20 && !matches!(*byte, b'\n' | b'\r' | b'\t' | 0x0c))
            || *byte == 0x7f
    })
}

/// List the immediate children of `path`.
///
/// Hidden entries are those whose name starts with `.`.  Directories are
/// returned before non-directories; names are used as a deterministic
/// tie-breaker within each group.
pub fn list(path: &Path, hidden: bool) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();

    for item in fs::read_dir(path)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }

        let metadata = item.metadata()?;
        entries.push(Entry {
            path: item.path(),
            name,
            dir: metadata.is_dir(),
            size: metadata.len(),
        });
    }

    entries.sort_by(|left, right| {
        right
            .dir
            .cmp(&left.dir)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

/// Create a directory named `name` below `parent`.
pub fn mkdir(parent: &Path, name: &str) -> io::Result<()> {
    valid(name)?;
    fs::create_dir(parent.join(name))
}

/// Create an empty regular file named `name` below `parent`.
///
/// `create_new` makes the no-overwrite guarantee atomic. In particular, an
/// existing destination or a final-component symlink is rejected instead of
/// being opened or replaced. The parent is kept separate from the user name,
/// so a name cannot escape the current directory through `..` or `/`.
pub fn create_file(parent: &Path, name: &str) -> io::Result<()> {
    valid(name)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(parent.join(name))
        .map(|_| ())
}

/// Rename `path` to `name` in the same parent directory.
///
/// On Linux this uses `renameat2(..., RENAME_NOREPLACE)`, so the destination
/// cannot replace an existing file, even in the presence of a race.  Other
/// platforms use the best equivalent available in the standard library and
/// reject an already existing destination before renaming.
pub fn rename(path: &Path, name: &str) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    valid(name)?;
    let destination = parent.join(name);

    #[cfg(target_os = "linux")]
    {
        return rename_noreplace(path, &destination);
    }

    #[cfg(not(target_os = "linux"))]
    {
        if destination.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "rename destination already exists",
            ));
        }
        fs::rename(path, destination)
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn rename_noreplace(path: &Path, destination: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};
    use std::os::unix::ffi::OsStrExt;

    const AT_FDCWD: c_int = -100;
    const RENAME_NOREPLACE: u32 = 1;

    fn c_path(path: &Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "path contains an embedded NUL")
        })
    }

    unsafe extern "C" {
        fn renameat2(
            oldfd: c_int,
            old: *const c_char,
            newfd: c_int,
            new: *const c_char,
            flags: u32,
        ) -> c_int;
    }

    let old = c_path(path)?;
    let new = c_path(destination)?;
    // SAFETY: both C strings are NUL-terminated and remain alive for the
    // duration of the syscall.  The arguments are the Linux renameat2 ABI.
    let result = unsafe {
        renameat2(
            AT_FDCWD,
            old.as_ptr() as *const c_char,
            AT_FDCWD,
            new.as_ptr() as *const c_char,
            RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock before epoch")
                .as_nanos();
            let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "desktop-files-{}-{}-{}",
                std::process::id(),
                stamp,
                suffix
            ));
            fs::create_dir(&path).expect("create test directory");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn list_hides_dot_entries_and_puts_directories_first() {
        let root = TempDir::new();
        fs::create_dir(root.0.join("z-dir")).unwrap();
        fs::write(root.0.join("a-file"), b"123").unwrap();
        fs::write(root.0.join(".hidden"), b"hidden").unwrap();

        let visible = list(&root.0, false).unwrap();
        assert_eq!(
            visible
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["z-dir", "a-file"]
        );
        assert!(visible[0].dir);
        assert_eq!(visible[1].size, 3);

        let all = list(&root.0, true).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].name, "z-dir");
        assert_eq!(all[1].name, ".hidden");
    }

    #[test]
    fn mkdir_creates_child_directory() {
        let root = TempDir::new();
        mkdir(&root.0, "new-dir").unwrap();
        assert!(root.0.join("new-dir").is_dir());
    }

    #[test]
    fn rename_does_not_replace_existing_destination() {
        let root = TempDir::new();
        fs::write(root.0.join("source"), b"source").unwrap();
        fs::write(root.0.join("destination"), b"destination").unwrap();

        let error = rename(&root.0.join("source"), "destination").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(root.0.join("source")).unwrap(), b"source");
        assert_eq!(
            fs::read(root.0.join("destination")).unwrap(),
            b"destination"
        );
    }

    #[test]
    fn rename_moves_to_new_name() {
        let root = TempDir::new();
        fs::write(root.0.join("source"), b"source").unwrap();

        rename(&root.0.join("source"), "renamed").unwrap();
        assert!(!root.0.join("source").exists());
        assert_eq!(fs::read(root.0.join("renamed")).unwrap(), b"source");
    }
}

fn valid(name: &str) -> io::Result<()> {
    if name.trim().is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter a single name without /",
        ));
    }
    Ok(())
}
