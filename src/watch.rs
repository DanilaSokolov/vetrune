use eframe::egui;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use std::sync::mpsc::{self, Receiver, SyncSender};

#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt;

#[derive(Default)]
pub struct Watch {
    paths: Vec<PathBuf>,
    fingerprints: HashMap<PathBuf, Fingerprint>,
    initialized: bool,
    last_poll: Option<std::time::Instant>,
    #[cfg(target_os = "linux")]
    backend: Option<LinuxBackend>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    exists: bool,
    directory: bool,
    size: u64,
    modified_ns: Option<u128>,
}

impl Watch {
    const FALLBACK_POLL: std::time::Duration = std::time::Duration::from_millis(250);

    /// Refresh the watched set and report whether an event or set change was seen.
    ///
    /// On Linux, inotify wakes the egui context directly from its worker thread.
    /// The context clone is owned by that worker and is released by `Drop` after
    /// the worker has been joined; no detached thread can outlive this watcher.
    pub fn update(&mut self, ctx: &egui::Context, paths: &[PathBuf]) -> bool {
        let next_paths = normalize_paths(paths);
        let set_changed = !self.initialized || self.paths != next_paths;

        if set_changed {
            #[cfg(target_os = "linux")]
            {
                self.backend.take();
            }
            self.paths = next_paths;
            self.last_poll = None;
            self.fingerprints.clear();
            self.initialized = true;

            #[cfg(target_os = "linux")]
            {
                self.backend = LinuxBackend::new(&self.paths, ctx);
            }
        }

        #[cfg(target_os = "linux")]
        if let Some(backend) = self.backend.as_ref() {
            let event = backend.drain_events();
            if event && !backend.locations_match(&self.paths) {
                // A previously missing directory (or one of its ancestors) changed.
                self.backend = LinuxBackend::new(&self.paths, ctx);
                if self.backend.is_none() {
                    ctx.request_repaint_after(Self::FALLBACK_POLL);
                }
            }
            return set_changed || event;
        }

        if self.paths.is_empty() {
            return set_changed;
        }
        // Only build a metadata index if native notifications are unavailable.
        let now = std::time::Instant::now();
        if let Some(last) = self.last_poll {
            let remaining = Self::FALLBACK_POLL.saturating_sub(now.duration_since(last));
            if !remaining.is_zero() {
                ctx.request_repaint_after(remaining);
                return false;
            }
        }
        ctx.request_repaint_after(Self::FALLBACK_POLL);
        self.last_poll = Some(now);
        let current = snapshot(&self.paths);
        if !set_changed && current == self.fingerprints {
            false
        } else {
            self.fingerprints = current;
            true
        }
    }
}

fn normalize_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let current = std::env::current_dir().ok();
    let mut normalized: Vec<_> = paths
        .iter()
        .map(|path| {
            if path.is_absolute() {
                path.clone()
            } else if let Some(current) = &current {
                current.join(path)
            } else {
                path.clone()
            }
        })
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

fn snapshot(paths: &[PathBuf]) -> HashMap<PathBuf, Fingerprint> {
    let mut snapshot = HashMap::new();
    for path in paths {
        let value = fingerprint(path);
        let directory = value.exists && value.directory;
        snapshot.insert(path.clone(), value);

        // A directory mtime changes for entry creation/removal, but not when
        // an existing child is written. Include direct children for the
        // mtime fallback while still avoiding recursive scans and symlink
        // traversal.
        if directory {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    let child = entry.path();
                    snapshot.insert(child.clone(), fingerprint(&child));
                }
            }
        }
    }
    snapshot
}

fn fingerprint(path: &Path) -> Fingerprint {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Fingerprint {
            exists: false,
            directory: false,
            size: 0,
            modified_ns: None,
        };
    };
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos());
    Fingerprint {
        exists: true,
        directory: metadata.is_dir(),
        size: metadata.len(),
        modified_ns,
    }
}

#[cfg(target_os = "linux")]
struct LinuxBackend {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    events: Receiver<()>,
    worker: Option<std::thread::JoinHandle<()>>,
    fd: i32,
    wake_read: i32,
    wake_write: i32,
    locations: Vec<(PathBuf, Option<std::ffi::OsString>)>,
}

#[cfg(target_os = "linux")]
struct WatchSpec {
    wd: i32,
    filter: Option<std::ffi::OsString>,
}

#[cfg(target_os = "linux")]
impl LinuxBackend {
    fn new(paths: &[PathBuf], ctx: &egui::Context) -> Option<Self> {
        if paths.is_empty() {
            return None;
        }
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return None;
        }

        let mut wake = [0_i32; 2];
        if unsafe { libc::pipe2(wake.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } < 0 {
            unsafe { libc::close(fd) };
            return None;
        }

        let locations = resolved_locations(paths);
        let mut specs = Vec::new();
        for (root, filter) in &locations {
            let root_bytes = root.as_os_str().as_bytes();
            let Ok(root_c) = std::ffi::CString::new(root_bytes) else {
                continue;
            };
            let mask = libc::IN_MODIFY
                | libc::IN_CLOSE_WRITE
                | libc::IN_ATTRIB
                | libc::IN_CREATE
                | libc::IN_DELETE
                | libc::IN_MOVED_FROM
                | libc::IN_MOVED_TO
                | libc::IN_DELETE_SELF
                | libc::IN_MOVE_SELF;
            let wd = unsafe { libc::inotify_add_watch(fd, root_c.as_ptr(), mask) };
            if wd >= 0 {
                specs.push(WatchSpec {
                    wd,
                    filter: filter.clone(),
                });
            }
        }

        if specs.is_empty() || specs.len() != locations.len() {
            unsafe { libc::close(fd) };
            unsafe {
                libc::close(wake[0]);
                libc::close(wake[1]);
            }
            return None;
        }

        let (tx, events) = mpsc::sync_channel(1);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread_ctx = ctx.clone();
        let worker = std::thread::spawn(move || {
            inotify_worker(fd, wake[0], specs, thread_stop, tx, thread_ctx);
        });

        Some(Self {
            stop,
            events,
            worker: Some(worker),
            fd,
            wake_read: wake[0],
            wake_write: wake[1],
            locations,
        })
    }

    fn locations_match(&self, paths: &[PathBuf]) -> bool {
        resolved_locations(paths) == self.locations
    }

    fn drain_events(&self) -> bool {
        self.events.try_recv().is_ok()
    }
}

#[cfg(target_os = "linux")]
impl Drop for LinuxBackend {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let byte = [0_u8; 1];
        unsafe {
            let _ = libc::write(self.wake_write, byte.as_ptr().cast(), byte.len());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        unsafe { libc::close(self.fd) };
        unsafe {
            libc::close(self.wake_read);
            libc::close(self.wake_write);
        }
    }
}

#[cfg(target_os = "linux")]
fn watch_location(path: &Path) -> Option<(PathBuf, Option<std::ffi::OsString>)> {
    if path.is_dir() {
        return Some((path.to_path_buf(), None));
    }

    let mut cursor = path.to_path_buf();
    let mut first_missing = None;
    while !cursor.exists() {
        let name = cursor.file_name()?.to_os_string();
        first_missing = Some(name);
        cursor = cursor.parent()?.to_path_buf();
    }

    if first_missing.is_none() {
        let parent = path.parent()?.to_path_buf();
        return Some((parent, path.file_name().map(|name| name.to_os_string())));
    }

    Some((cursor, first_missing))
}

#[cfg(target_os = "linux")]
fn resolved_locations(paths: &[PathBuf]) -> Vec<(PathBuf, Option<std::ffi::OsString>)> {
    let mut locations = Vec::new();
    for path in paths {
        let Some(location) = watch_location(path) else {
            continue;
        };
        if !locations.contains(&location) {
            locations.push(location);
        }
    }
    locations
}

#[cfg(target_os = "linux")]
fn inotify_worker(
    fd: i32,
    wake_read: i32,
    specs: Vec<WatchSpec>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    tx: SyncSender<()>,
    ctx: egui::Context,
) {
    let mut buffer = vec![0_u8; 64 * 1024];
    while !stop.load(std::sync::atomic::Ordering::Acquire) {
        let mut poll_fds = [
            libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake_read,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let ready = unsafe { libc::poll(poll_fds.as_mut_ptr(), poll_fds.len() as _, -1) };
        if ready <= 0 {
            continue;
        }
        if poll_fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            break;
        }
        if poll_fds[0].revents & libc::POLLIN == 0 {
            continue;
        }
        let count =
            unsafe { libc::read(fd, buffer.as_mut_ptr().cast::<libc::c_void>(), buffer.len()) };
        if count <= 0 {
            continue;
        }
        if relevant_events(&buffer[..count as usize], &specs) && tx.try_send(()).is_ok() {
            ctx.request_repaint();
        }
    }
}

#[cfg(target_os = "linux")]
fn relevant_events(bytes: &[u8], specs: &[WatchSpec]) -> bool {
    let header_size = std::mem::size_of::<libc::inotify_event>();
    let mut offset = 0;
    while offset + header_size <= bytes.len() {
        let event = unsafe {
            std::ptr::read_unaligned(bytes.as_ptr().add(offset).cast::<libc::inotify_event>())
        };
        let record_size = header_size.saturating_add(event.len as usize);
        if record_size == 0 || offset + record_size > bytes.len() {
            break;
        }
        let mask = event.mask;
        let relevant_mask = libc::IN_MODIFY
            | libc::IN_CLOSE_WRITE
            | libc::IN_ATTRIB
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF
            | libc::IN_Q_OVERFLOW;
        if mask
            & (libc::IN_Q_OVERFLOW | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED)
            != 0
        {
            return true;
        }
        if mask & relevant_mask != 0 {
            let name = if event.len == 0 {
                None
            } else {
                let start = offset + header_size;
                let raw = &bytes[start..start + event.len as usize];
                let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
                Some(std::ffi::OsStr::from_bytes(&raw[..end]))
            };
            if specs.iter().any(|spec| {
                spec.wd == event.wd
                    && spec
                        .filter
                        .as_deref()
                        .map_or(true, |filter| name == Some(filter))
            }) {
                return true;
            }
        }
        offset += record_size;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{Watch, normalize_paths};
    use eframe::egui::Context;
    use std::path::PathBuf;

    #[test]
    fn first_update_reports_ready_and_empty_set() {
        let mut watch = Watch::default();
        assert!(watch.update(&Context::default(), &[]));
        assert!(!watch.update(&Context::default(), &[]));
    }

    #[test]
    fn paths_are_normalized_and_deduplicated() {
        let path = PathBuf::from("watch-target");
        let paths = normalize_paths(&[path.clone(), path]);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].is_absolute() || paths[0] == PathBuf::from("watch-target"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inotify_tracks_new_parents_and_atomic_replacement() {
        use std::{
            fs,
            time::{Duration, Instant},
        };
        let root = std::env::temp_dir().join(format!("vetrune-watch-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("sub/language");
        let ctx = Context::default();
        let mut watch = Watch::default();
        let mut changed = || watch.update(&ctx, std::slice::from_ref(&path));
        assert!(changed());
        let mut expect_event = || {
            let until = Instant::now() + Duration::from_secs(2);
            while !changed() {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        fs::create_dir(path.parent().unwrap()).unwrap();
        expect_event();
        for language in ["ru", "en"] {
            fs::write(root.join("temp"), language).unwrap();
            fs::rename(root.join("temp"), &path).unwrap();
            expect_event();
        }
        assert!(watch.backend.is_some());
        drop(watch);
        fs::remove_dir_all(root).unwrap();
    }
}
