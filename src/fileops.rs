use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Copy `src` into the existing directory `dir` and return the new path.
///
/// Directories are copied recursively.  Existing paths are never replaced,
/// and a directory cannot be copied into itself or one of its descendants.
pub fn copy_into(src: &Path, dir: &Path) -> io::Result<PathBuf> {
    let destination = child_path(src, dir)?;
    reject_recursive(src, dir)?;
    if destination.exists() {
        return Err(already_exists(&destination));
    }
    copy_tree(src, &destination)?;
    Ok(destination)
}

/// Move `src` into the existing directory `dir` and return the new path.
///
/// The operation never replaces an existing destination.  A cross-filesystem
/// move falls back to a copy followed by removal of the source.
pub fn move_into(src: &Path, dir: &Path) -> io::Result<PathBuf> {
    let destination = child_path(src, dir)?;
    reject_recursive(src, dir)?;
    move_no_replace(src, &destination)?;
    Ok(destination)
}

/// Move `src` to the freedesktop trash and return its path in `files`.
///
/// The corresponding metadata is written to the sibling `info` directory as
/// `<name>.trashinfo`.  Name collisions receive a numeric suffix rather than
/// replacing an existing trashed item.
pub fn trash(src: &Path) -> io::Result<PathBuf> {
    trash_into(src, trash_dirs()?)
}
fn trash_into(src: &Path, (files_dir, info_dir): (PathBuf, PathBuf)) -> io::Result<PathBuf> {
    let source = child_path(
        src,
        &fs::canonicalize(
            src.parent()
                .ok_or_else(|| io::Error::other("Missing parent"))?,
        )?,
    )?;

    fs::create_dir_all(&files_dir)?;
    fs::create_dir_all(&info_dir)?;

    let trash_root = fs::canonicalize(&files_dir)?;
    if trash_root.starts_with(&source) || source.starts_with(&trash_root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot trash an item already inside the trash",
        ));
    }

    let name = source
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "source has no file name"))?;
    let (destination, info_path) = unique_trash_paths(&files_dir, &info_dir, name);

    move_no_replace(&source, &destination)?;
    if let Err(error) = write_trash_info(&info_path, &source) {
        // Keep the operation recoverable if metadata creation fails.
        let _ = move_no_replace(&destination, &source);
        return Err(error);
    }
    Ok(destination)
}

/// Restore a trashed item to the path recorded in its `.trashinfo` file.
///
/// `src` is the item path returned by [`trash`].  The original destination is
/// never replaced, and the metadata is removed only after a successful move.
pub fn restore(src: &Path) -> io::Result<PathBuf> {
    let name = src.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "trashed item has no file name")
    })?;
    let files_dir = src
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "trashed item has no parent"))?;
    if files_dir.file_name().and_then(|item| item.to_str()) != Some("files") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not in a trash files directory",
        ));
    }
    let trash_dir = files_dir.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "trash files directory has no parent",
        )
    })?;
    let info_path = trash_dir
        .join("info")
        .join(format!("{}.trashinfo", name.to_string_lossy()));
    let original = read_trash_path(&info_path)?;

    move_no_replace(src, &original)?;
    if let Err(error) = fs::remove_file(&info_path) {
        // A stale metadata file is preferable to silently losing the restore
        // record; put the item back when possible.
        let _ = move_no_replace(&original, src);
        return Err(error);
    }
    Ok(original)
}

fn child_path(src: &Path, dir: &Path) -> io::Result<PathBuf> {
    let name = src
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "source has no file name"))?;
    Ok(dir.join(name))
}

fn reject_recursive(src: &Path, dir: &Path) -> io::Result<()> {
    let source = fs::canonicalize(src)?;
    let destination_dir = fs::canonicalize(dir)?;
    if source == destination_dir || destination_dir.starts_with(&source) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "operation would recurse into its source",
        ));
    }
    Ok(())
}

fn copy_tree(src: &Path, destination: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(src)?;
    if metadata.is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(src)?, destination);
    }
    if !metadata.is_dir() && !metadata.is_file() {
        return Err(io::Error::other("Unsupported special file"));
    }
    if metadata.is_dir() {
        fs::create_dir(destination)?;
        for item in fs::read_dir(src)? {
            let item = item?;
            copy_tree(&item.path(), &destination.join(item.file_name()))?;
        }
    } else {
        copy_file_no_replace(src, destination)?;
    }
    Ok(())
}

fn copy_file_no_replace(src: &Path, destination: &Path) -> io::Result<()> {
    let mut input = File::open(src)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    if let Err(error) = io::copy(&mut input, &mut output) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    output.flush()?;
    Ok(())
}

fn move_no_replace(src: &Path, destination: &Path) -> io::Result<()> {
    if destination.exists() {
        return Err(already_exists(destination));
    }
    #[cfg(target_os = "linux")]
    let moved = crate::files::rename_noreplace(src, destination);
    #[cfg(not(target_os = "linux"))]
    let moved = fs::rename(src, destination);
    match moved {
        Ok(()) => Ok(()),
        Err(error) if error.raw_os_error() == Some(cross_device_error()) => {
            copy_tree(src, destination)?;
            remove_tree(src)
        }
        Err(error) => Err(error),
    }
}

fn remove_tree(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn already_exists(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("destination already exists: {}", path.display()),
    )
}

#[cfg(unix)]
const fn cross_device_error() -> i32 {
    18 // EXDEV on Linux and the BSDs.
}

#[cfg(windows)]
const fn cross_device_error() -> i32 {
    17 // ERROR_NOT_SAME_DEVICE as returned by std::fs::rename.
}

#[cfg(not(any(unix, windows)))]
const fn cross_device_error() -> i32 {
    -1
}

pub(crate) fn trash_dirs() -> io::Result<(PathBuf, PathBuf)> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory is not set"))?;
    let root = PathBuf::from(home).join(".local/share/Trash");
    Ok((root.join("files"), root.join("info")))
}

fn unique_trash_paths(
    files_dir: &Path,
    info_dir: &Path,
    name: &std::ffi::OsStr,
) -> (PathBuf, PathBuf) {
    let base = PathBuf::from(name);
    for index in 0u64.. {
        let candidate_name = if index == 0 {
            base.clone()
        } else {
            let suffix = format!(".{}", index);
            let mut candidate = base.clone();
            candidate.as_mut_os_string().push(suffix);
            candidate
        };
        let destination = files_dir.join(&candidate_name);
        let info = info_dir.join(format!("{}.trashinfo", candidate_name.to_string_lossy()));
        if fs::symlink_metadata(&destination).is_err() && fs::symlink_metadata(&info).is_err() {
            return (destination, info);
        }
    }
    unreachable!("u64 namespace exhausted")
}

fn write_trash_info(path: &Path, original: &Path) -> io::Result<()> {
    let mut info = OpenOptions::new().write(true).create_new(true).open(path)?;
    let deletion_date = utc_timestamp(SystemTime::now());
    write!(
        info,
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode_path(original),
        deletion_date
    )?;
    info.flush()
}

fn read_trash_path(info_path: &Path) -> io::Result<PathBuf> {
    let mut text = String::new();
    File::open(info_path)?.read_to_string(&mut text)?;
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix("Path="))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "trash info has no Path"))?;
    let path = percent_decode_path(value)?;
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "trash Path must be absolute",
        ));
    }
    Ok(path)
}

fn percent_encode_path(path: &Path) -> String {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = path.to_string_lossy().into_owned().into_bytes();

    let mut encoded = String::with_capacity(bytes.len());
    for byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(hex_digit(byte >> 4));
            encoded.push(hex_digit(byte & 0x0f));
        }
    }
    encoded
}

fn percent_decode_path(value: &str) -> io::Result<PathBuf> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid percent escape in trash Path",
                ));
            }
            let high = from_hex(bytes[index + 1])?;
            let low = from_hex(bytes[index + 2])?;
            decoded.push(high << 4 | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(decoded)
            .map(PathBuf::from)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8 in trash Path"))
    }
}

fn hex_digit(value: u8) -> char {
    b"0123456789ABCDEF"[(value & 0x0f) as usize] as char
}

fn from_hex(value: u8) -> io::Result<u8> {
    match value {
        b'0'..=b'9' => Ok(value - b'0'),
        b'a'..=b'f' => Ok(value - b'a' + 10),
        b'A'..=b'F' => Ok(value - b'A' + 10),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid percent escape in trash Path",
        )),
    }
}

fn utc_timestamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = seconds / 86_400;
    let day_seconds = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        day_seconds / 3_600,
        day_seconds / 60 % 60,
        day_seconds % 60
    )
}

// Howard Hinnant's Gregorian calendar conversion, with the Unix epoch as day 0.
fn civil_from_days(days_since_epoch: i64) -> (i64, i64, i64) {
    let shifted = days_since_epoch + 719_468;
    let era = if shifted >= 0 {
        shifted / 146_097
    } else {
        (shifted - 146_096) / 146_097
    };
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "desktop-fileops-{}-{}",
                std::process::id(),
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
    fn trash_collision_restore_and_purge() {
        let root = TempDir::new();
        let base = fs::canonicalize(&root.0).unwrap();
        let dirs = (base.join("files"), base.join("info"));
        let a = base.join("report 1.txt");
        fs::write(&a, b"first").unwrap();
        let one = trash_into(&a, dirs.clone()).unwrap();
        fs::write(&a, b"second").unwrap();
        assert!(restore(&one).is_err());
        let two = trash_into(&a, dirs.clone()).unwrap();
        assert_ne!(one, two);
        assert_eq!(restore(&one).unwrap(), a);
        assert_eq!(fs::read(&a).unwrap(), b"first");
        assert!(empty_snapshot(std::slice::from_ref(&a), dirs.clone()).is_err());
        empty_snapshot(std::slice::from_ref(&two), dirs.clone()).unwrap();
        assert!(!two.exists());
        assert_eq!(fs::read_dir(&dirs.1).unwrap().count(), 0);
    }
    #[test]
    fn trash_does_not_follow_links() {
        let root = TempDir::new();
        let base = fs::canonicalize(&root.0).unwrap();
        let dirs = (base.join("files"), base.join("info"));
        let file = base.join("valuable");
        let link = base.join("shortcut");
        fs::write(&file, b"untouched").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let item = trash_into(&link, dirs.clone()).unwrap();
        empty_snapshot(&[item], dirs).unwrap();
        assert_eq!(fs::read(file).unwrap(), b"untouched");
    }
    #[test]
    fn copy_and_move_reject_existing_destinations() {
        let root = TempDir::new();
        let source = root.0.join("source");
        let target = root.0.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(&source, b"source").unwrap();
        fs::write(target.join("source"), b"old").unwrap();

        assert_eq!(
            copy_into(&source, &target).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            move_into(&source, &target).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&source).unwrap(), b"source");
    }

    #[test]
    fn copy_rejects_copying_directory_into_itself() {
        let root = TempDir::new();
        let source = root.0.join("source");
        let nested = source.join("nested");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&nested).unwrap();
        fs::write(source.join("file"), b"data").unwrap();

        assert_eq!(
            copy_into(&source, &nested).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn copy_directory_recursively() {
        let root = TempDir::new();
        let source = root.0.join("source");
        let target = root.0.join("target");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::create_dir(source.join("nested")).unwrap();
        fs::write(source.join("nested/file"), b"data").unwrap();

        let copied = copy_into(&source, &target).unwrap();
        assert_eq!(fs::read(copied.join("nested/file")).unwrap(), b"data");
    }

    #[test]
    fn info_path_round_trips_percent_encoding() {
        let path = Path::new("/tmp/a file-é");
        let encoded = percent_encode_path(path);
        assert_eq!(percent_decode_path(&encoded).unwrap(), path);
    }
}

pub fn trash_count() -> usize {
    trash_dirs()
        .and_then(|(dir, _)| fs::read_dir(dir))
        .map(|it| it.count())
        .unwrap_or(0)
}
pub fn empty(paths: &[PathBuf]) -> io::Result<()> {
    empty_snapshot(paths, trash_dirs()?)
}
fn empty_snapshot(paths: &[PathBuf], (dir, info): (PathBuf, PathBuf)) -> io::Result<()> {
    if fs::canonicalize(&dir)? != dir || fs::canonicalize(&info)? != info {
        return Err(io::Error::other("Unexpected Trash location"));
    }
    for path in paths {
        if path.parent() != Some(dir.as_path()) {
            return Err(io::Error::other("Outside Trash"));
        }
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("Missing name"))?;
        let meta = info.join(format!("{}.trashinfo", name.to_string_lossy()));
        remove_tree(path)?;
        if let Err(e) = fs::remove_file(meta)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
    }
    Ok(())
}
