//! Session mounts and password-free bookmarks. No shell or user-provided mount targets.
use super::{Place, Protocol, Row, Task};
use crate::{i18n::tr, preferences};
use std::{
    fs::{self, DirBuilder, File},
    io::{self, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, String>;
fn msg(key: &str) -> String {
    tr(key).into()
}

pub(super) fn base() -> Option<&'static Path> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        dir.is_absolute().then(|| dir.join("vetrune-places"))
    })
    .as_deref()
}

fn private(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    // SAFETY: geteuid takes no pointers.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

impl Place {
    fn normalize(&mut self) -> Result<()> {
        self.host = self.host.trim().to_ascii_lowercase();
        if self.host.starts_with('[') && self.host.ends_with(']') {
            self.host = self.host[1..self.host.len() - 1].to_owned();
        }
        if self.host.parse::<std::net::IpAddr>().is_err()
            && (self.host.len() > 253
                || self.host.split('.').any(|part| {
                    part.is_empty()
                        || part.len() > 63
                        || part.starts_with('-')
                        || part.ends_with('-')
                        || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }))
        {
            return Err(msg("places.invalid_host"));
        }
        self.path = self.path.trim().into();
        if !self.path.starts_with('/')
            || self.path.contains('\\')
            || self.path.len() > 4096
            || self.path.split('/').any(|c| matches!(c, ".." | "."))
            || (self.protocol == Protocol::Nfs && self.path.contains([',', ':']))
        {
            return Err(msg("places.invalid_path"));
        }
        self.path = format!(
            "/{}",
            self.path
                .split('/')
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join("/")
        );
        if self.protocol == Protocol::Smb && self.path == "/" {
            return Err(msg("places.share"));
        }
        if self.protocol != Protocol::Smb {
            self.domain.clear();
        }
        if self.protocol == Protocol::Nfs {
            self.port = None;
            self.user.clear();
        }
        if self.protocol == Protocol::Sftp && self.user.trim().is_empty() {
            return Err(msg("places.sftp_user_required"));
        }
        if self.port == Some(0) {
            return Err(msg("places.invalid_port"));
        }
        if [self.user.as_str(), &self.domain, &self.label, &self.path]
            .iter()
            .any(|v| v.chars().any(char::is_control))
        {
            return Err(msg("places.invalid"));
        }
        Ok(())
    }

    pub(super) fn id(&self) -> String {
        // Changing the display label must not remount the share.
        let bytes = serde_json::to_vec(&(
            self.protocol,
            &self.host,
            self.port,
            &self.path,
            &self.user,
            &self.domain,
        ))
        .unwrap();
        let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
        digest.as_ref()[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn server(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }
    fn source(&self) -> String {
        if self.protocol == Protocol::Nfs {
            format!("{}:{}", self.server(), self.path)
        } else {
            format!("vetrune-{}", self.id())
        }
    }
}

// Inspect procfs, never stat a remote directory on the GUI thread.
fn mounted(table: &str, root: &Path, p: &Place) -> io::Result<bool> {
    let target = root
        .to_str()
        .ok_or(io::ErrorKind::InvalidInput)?
        .replace('\\', "\\134")
        .replace(' ', "\\040");
    for line in table.lines().rev() {
        let Some((before, after)) = line.split_once(" - ") else {
            continue;
        };
        if before.split_ascii_whitespace().nth(4) != Some(&target) {
            continue;
        }
        let mut fields = after.split_ascii_whitespace();
        let kind = fields.next().unwrap_or_default();
        let source = fields.next().unwrap_or_default();
        let expected = p.source().replace(' ', "\\040");
        let valid = if p.protocol == Protocol::Nfs {
            matches!(kind, "nfs" | "nfs4")
        } else {
            kind == "fuse.rclone"
        };
        if valid && source == expected {
            return Ok(true);
        }
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(false)
}

fn table() -> io::Result<String> {
    fs::read_to_string("/proc/self/mountinfo")
}

fn read(path: &Path) -> io::Result<Place> {
    let mut p: Place = serde_json::from_slice(&fs::read(path)?)?;
    p.normalize().map_err(io::Error::other)?;
    Ok(p)
}

pub(super) fn check_path(path: &Path) -> io::Result<()> {
    let Some(dir) = base() else { return Ok(()) };
    let Ok(relative) = path.strip_prefix(dir) else {
        return Ok(());
    };
    let missing = || io::Error::other(msg("places.offline"));
    let id = relative
        .iter()
        .next()
        .and_then(|id| id.to_str())
        .ok_or_else(missing)?;
    if id.len() != 32
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(missing());
    }
    let place = read(&dir.join(format!("{id}.json"))).map_err(|_| missing())?;
    if place.id() != id || !mounted(&table()?, &dir.join(id), &place)? {
        return Err(missing());
    }
    Ok(())
}

pub(super) fn rows() -> io::Result<Vec<Row>> {
    let Some(dir) = base() else {
        return Ok(Vec::new());
    };
    let table = table()?;
    let mut rows = Vec::<Row>::new();
    let pins = preferences::path("places");
    for folder in [pins.as_path(), dir] {
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let file = entry.path();
            if file.extension().is_none_or(|ext| ext != "json")
                || !entry.file_type().is_ok_and(|t| t.is_file())
            {
                continue;
            }
            let Ok(place) = read(&file) else { continue };
            let id = place.id();
            if file.file_stem().is_none_or(|s| s != id.as_str()) {
                continue;
            }
            let root = dir.join(&id);
            if rows.iter().any(|r| r.root == root) {
                continue;
            }
            let pinned = folder == pins;
            let live = mounted(&table, &root, &place).unwrap_or(false);
            if pinned || live {
                rows.push(Row {
                    place,
                    root,
                    pinned,
                    mounted: live,
                });
            }
        }
    }
    rows.sort_by_cached_key(|row| row.place.title().to_lowercase());
    Ok(rows)
}

fn unlink(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn pin(place: &Place, save: bool) -> io::Result<()> {
    let dir = preferences::path("places");
    let path = dir.join(format!("{}.json", place.id()));
    if save {
        private(&dir)?;
        preferences::replace_file(&path, &serde_json::to_vec(place)?)
    } else {
        unlink(&path)
    }
}

pub(super) fn save_sftp_bookmark(
    label: &str,
    host: &str,
    user: &str,
    port: u16,
    path: &str,
) -> io::Result<String> {
    let mut place = Place {
        protocol: Protocol::Sftp,
        host: host.to_owned(),
        port: (port != 22).then_some(port),
        path: path.to_owned(),
        user: user.to_owned(),
        label: label.to_owned(),
        domain: String::new(),
    };
    place.normalize().map_err(io::Error::other)?;
    pin(&place, true)?;
    Ok(place.id())
}

pub(super) fn execute(task: Task) -> Result<Option<PathBuf>> {
    let dir = base().ok_or_else(|| msg("places.runtime"))?;
    let runtime = |_| msg("places.runtime");
    private(dir.parent().unwrap()).map_err(runtime)?;
    private(dir).map_err(runtime)?;
    let (mut place, connect) = match task {
        Task::Connect(p, secret, save) => (p, Some((secret, save))),
        Task::Disconnect(p) => (p, None),
        Task::Pin(p, save) => {
            pin(&p, save).map_err(|_| msg("places.save_error"))?;
            return Ok(None);
        }
    };
    place.normalize()?;
    let id = place.id();
    let root = dir.join(&id);
    let record = dir.join(format!("{id}.json"));
    let lock = File::open(dir).map_err(runtime)?;
    lock.try_lock().map_err(|_| msg("places.busy"))?;
    let active =
        || mounted(&table().map_err(runtime)?, &root, &place).map_err(|_| msg("places.conflict"));
    if let Some((password, save)) = connect {
        if !active()? {
            private(&root).map_err(runtime)?;
            if fs::read_dir(&root).map_err(runtime)?.next().is_some() {
                return Err(msg("places.conflict"));
            }
            preferences::replace_file(&record, &serde_json::to_vec(&place).unwrap())
                .map_err(runtime)?;
            let attempt = if place.protocol == Protocol::Nfs {
                nfs(&place, &root)
            } else {
                fuse(&place, &root, password)
            };
            if !active()? {
                let _ = unlink(&record);
                let _ = fs::remove_dir(&root);
                attempt?;
                return Err(msg("places.failed"));
            }
        }
        // Publish only after the kernel reports the mount, so already-open
        // Files windows also pick up a new, unpinned connection.
        let _ = preferences::replace_file(&dir.join("updates"), b"");
        pin(&place, save).map_err(|_| msg("places.save_error"))?;
        Ok(Some(root))
    } else {
        if active()? {
            check_path(&root).map_err(|_| msg("places.conflict"))?;
            let mut cmd = if place.protocol == Protocol::Nfs {
                let mut cmd = Command::new("systemd-mount");
                cmd.arg("--umount");
                cmd
            } else {
                let mut cmd = Command::new("fusermount3");
                cmd.arg("-u");
                cmd
            };
            let result = run(cmd.arg("--").arg(&root), 45, "places.in_use");
            if active()? {
                result?;
                return Err(msg("places.in_use"));
            }
        }
        unlink(&record).map_err(runtime)?;
        let _ = preferences::replace_file(&dir.join("updates"), b"");
        let _ = fs::remove_dir(&root);
        Ok(None)
    }
}

fn run(cmd: &mut Command, timeout: u64, error: &str) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| {
            format!(
                "{} · {}",
                cmd.get_program().to_string_lossy(),
                tr("device.missing")
            )
        })?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(msg(error))
                };
            }
            Ok(None) if start.elapsed() < Duration::from_secs(timeout) => {
                std::thread::sleep(Duration::from_millis(80))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(msg("device.timeout"));
            }
        }
    }
}

fn nfs(p: &Place, root: &Path) -> Result<()> {
    run(
        Command::new("systemd-mount")
            .args([
                "--collect",
                "--automount=no",
                "--type=nfs",
                "--options=nosuid,nodev,noexec,hard,retry=0",
                "--property=TimeoutSec=30s",
                "--",
            ])
            .arg(p.source())
            .arg(root),
        90,
        "places.nfs_error",
    )
}

fn fuse(p: &Place, root: &Path, password: Zeroizing<String>) -> Result<()> {
    // The config has no directory entry. The probe and mount read the same
    // descriptor through procfs. It closes on every return, including failure.
    let mut config =
        tempfile::tempfile_in(root.parent().unwrap()).map_err(|_| msg("places.runtime"))?;
    let mut settings = Zeroizing::new(String::from("[vetrune]\n"));
    let remote = match p.protocol {
        Protocol::Smb => {
            settings.push_str("type = smb\n");
            format!("vetrune:{}", p.path.trim_start_matches('/'))
        }
        Protocol::Sftp => {
            let hosts = PathBuf::from(
                std::env::var_os("HOME").ok_or_else(|| msg("places.sftp_known_hosts_required"))?,
            )
            .join(".ssh/known_hosts");
            if !hosts.is_file() {
                return Err(msg("places.sftp_known_hosts_required"));
            }
            settings.push_str("type = sftp\nshell_type = none\ndisable_hashcheck = true\nknown_hosts_file = ~/.ssh/known_hosts\n");
            if password.is_empty() {
                settings.push_str("key_use_agent = true\n");
            }
            format!("vetrune:{}", p.path)
        }
        Protocol::WebDav => {
            let mut url = url::Url::parse(&format!("https://{}", p.server()))
                .map_err(|_| msg("places.invalid_host"))?;
            url.set_port(p.port)
                .map_err(|_| msg("places.invalid_port"))?;
            url.path_segments_mut()
                .unwrap()
                .clear()
                .extend(p.path.trim_start_matches('/').split('/'));
            settings.push_str(&format!("type = webdav\nvendor = other\nurl = {url}\n"));
            "vetrune:".into()
        }
        Protocol::Nfs => unreachable!(),
    };
    if p.protocol != Protocol::WebDav {
        settings.push_str(&format!("host = {}\n", p.host));
        if let Some(port) = p.port {
            settings.push_str(&format!("port = {port}\n"));
        }
    }
    if !p.user.is_empty() {
        settings.push_str(&format!("user = {}\n", p.user));
    } else if p.protocol == Protocol::Smb {
        settings.push_str("user = guest\n");
    }
    if !p.domain.is_empty() {
        settings.push_str(&format!("domain = {}\n", p.domain));
    }
    if !password.is_empty() {
        let encoded = Zeroizing::new(crate::device_cmd::run(
            "rclone",
            &["obscure", "-", "--config", "/dev/null"],
            Some(password.as_bytes()),
            5,
        )?);
        settings.push_str("pass = ");
        settings.push_str(encoded.trim());
        settings.push('\n');
    }
    drop(password);
    config
        .write_all(settings.as_bytes())
        .map_err(|_| msg("places.runtime"))?;
    drop(settings);
    let command = |mode: &str| {
        let mut cmd = Command::new("rclone");
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"RCLONE_") {
                cmd.env_remove(key);
            }
        }
        cmd.arg(mode)
            .arg(&remote)
            .args([
                "--ask-password=false",
                "--retries=1",
                "--low-level-retries=1",
                "--contimeout=8s",
                "--timeout=20s",
                "--config",
            ])
            .arg(format!(
                "/proc/{}/fd/{}",
                std::process::id(),
                config.as_raw_fd()
            ));
        cmd
    };
    // A FUSE mount alone can succeed even when the share is unreachable.
    run(&mut command("lsf"), 30, "places.probe")?;
    if !Path::new("/dev/fuse").exists() {
        return Err(msg("places.fuse"));
    }
    run(
        command("mount")
            .arg(root)
            .args([
                "--daemon",
                "--daemon-wait=20s",
                "--vfs-cache-mode=off",
                "--dir-cache-time=5s",
                "--umask=077",
                "--devname",
            ])
            .arg(p.source()),
        35,
        "places.fuse",
    )
}
