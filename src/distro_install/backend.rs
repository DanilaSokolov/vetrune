//! Safe backend for the self-contained Debian/Fedora setup bundle.
//!
//! The bundle is the unchanged x86_64 desktop ELF followed by one native
//! package, a small ASCII trailer, and the fixed 16-byte setup marker. No
//! caller-provided executable, package-manager option, or shell command is
//! accepted here.
use crate::i18n::tr;
use std::{
    env,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const SETUP_MARKER: &[u8] = b"VETRUNE_SETUP_01";
const PAYLOAD_TRAILER: &[u8] = b"VETRUNE_PAYLOAD_01\n";
const TRAILER_WINDOW: u64 = 8192;
const DEB_MAGIC: &[u8] = b"!<arch>\n";
const RPM_MAGIC: &[u8] = &[0xed, 0xab, 0xee, 0xdb];
static DIRECTORY_SERIAL: AtomicU64 = AtomicU64::new(0);

fn message(key: &str) -> String {
    tr(key).to_owned()
}

fn failure(key: &str, detail: impl AsRef<str>) -> String {
    let detail = detail.as_ref().trim();
    if detail.is_empty() {
        return message(key);
    }
    format!("{}: {detail}", message(key))
}

struct PrivateDir(PathBuf);

impl PrivateDir {
    fn create() -> Result<Self, String> {
        for _ in 0..64 {
            let serial = DIRECTORY_SERIAL.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from("/tmp")
                .join(format!("vetrune-setup-{}-{serial}", std::process::id()));
            let mut builder = DirBuilder::new();
            builder.recursive(false).mode(0o700);
            match builder.create(&path) {
                Ok(()) => {
                    let result = (|| {
                        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
                        let meta = fs::symlink_metadata(&path)?;
                        if !meta.is_dir()
                            || meta.uid() != unsafe { libc::geteuid() }
                            || meta.mode() & 0o077 != 0
                        {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "private directory has unsafe metadata",
                            ));
                        }
                        Ok(())
                    })();
                    if result.is_ok() {
                        return Ok(Self(path));
                    }
                    let _ = fs::remove_dir(&path);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
        Err(message("Could not create private setup directory"))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        // This path is created by us below /tmp with a private mode.
        if self.0.parent() == Some(Path::new("/tmp")) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[derive(Clone, Copy)]
enum PackageKind {
    Debian,
    Fedora,
}

struct Embedded {
    work: PrivateDir,
    path: PathBuf,
    kind: PackageKind,
    size: u64,
    sha256: String,
}

/// Metadata and the verified private copy of the package embedded in the
/// currently running setup ELF. The private extraction directory is removed
/// when this value is dropped.
pub struct Package {
    pub distro: String,
    pub version: String,
    pub size: u64,
    pub manager: String,
    pub name: String,
    pub architecture: String,
    pub path: PathBuf,
    pub sha256: String,
    work: PrivateDir,
}

struct Host {
    id: String,
    version_id: String,
    major: u64,
}

impl Package {
    pub fn inspect() -> Result<Self, String> {
        if std::env::consts::ARCH != "x86_64" {
            return Err(message("Only x86_64 systems are supported"));
        }
        let host = host_info()?;
        let embedded = extract_embedded()?;
        let (name, version, architecture) = match embedded.kind {
            PackageKind::Debian => {
                if host.id != "debian" || host.major < 13 {
                    return Err(message("This package requires Debian 13 or newer"));
                }
                let name = deb_field(&embedded.path, "Package")?;
                let version = deb_field(&embedded.path, "Version")?;
                let architecture = deb_field(&embedded.path, "Architecture")?;
                if name != "vetrune-desktop" || architecture != "amd64" || version.is_empty() {
                    return Err(message("Vetrune package metadata is invalid"));
                }
                (name, version, architecture)
            }
            PackageKind::Fedora => {
                if host.id != "fedora" || host.major < 44 {
                    return Err(message("This package requires Fedora 44 or newer"));
                }
                let fields = rpm_fields(&embedded.path)?;
                if fields.len() < 3 {
                    return Err(message("Vetrune package metadata is invalid"));
                }
                let name = fields[0].clone();
                let version = fields[1].clone();
                let architecture = fields[2].clone();
                if name != "vetrune-desktop" || architecture != "x86_64" || version.is_empty() {
                    return Err(message("Vetrune package metadata is invalid"));
                }
                (name, version, architecture)
            }
        };
        let distro = format!(
            "{} {}",
            if host.id == "debian" {
                "Debian"
            } else {
                "Fedora"
            },
            host.version_id
        );
        Ok(Self {
            distro,
            version,
            size: embedded.size,
            manager: match embedded.kind {
                PackageKind::Debian => "APT".to_owned(),
                PackageKind::Fedora => "DNF".to_owned(),
            },
            name,
            architecture,
            path: embedded.path,
            sha256: embedded.sha256,
            work: embedded.work,
        })
    }

    pub fn install(
        &self,
        extras: &[String],
        log: impl Fn(String) + Send + Sync,
    ) -> Result<(), String> {
        let host = host_info()?;
        if std::env::consts::ARCH != "x86_64" {
            return Err(message("Only x86_64 systems are supported"));
        }
        match self.manager.as_str() {
            "APT" if host.id == "debian" && host.major >= 13 => {}
            "DNF" if host.id == "fedora" && host.major >= 44 => {}
            "APT" => return Err(message("This package requires Debian 13 or newer")),
            "DNF" => return Err(message("This package requires Fedora 44 or newer")),
            _ => return Err(message("Vetrune package metadata is invalid")),
        }
        if !self.path.starts_with(self.work.path()) || !self.path.is_file() {
            return Err(message("Embedded package is corrupt"));
        }

        log(message("Verifying package checksum…"));
        let actual = sha256sum(&self.path)?;
        if !actual.eq_ignore_ascii_case(&self.sha256) {
            return Err(message("SHA256 verification failed"));
        }

        if !super::valid_packages(extras) {
            return Err(message("Invalid package selection"));
        }
        log(message("Installing Vetrune Desktop…"));
        let mut command = privileged_command(match self.manager.as_str() {
            "APT" => "/usr/bin/apt-get",
            "DNF" => crate::packages::dnf_program()
                .ok_or_else(|| message("Package manager is unavailable"))?,
            _ => return Err(message("Vetrune package metadata is invalid")),
        });
        if self.manager == "APT" {
            command.args([
                "-y",
                "--no-install-recommends",
                "--no-remove",
                "install",
                "--",
            ]);
            command.arg(&self.path);
        } else {
            command.args(["-y", "install"]);
            command.arg(&self.path);
        }
        command.args(extras);
        let (status, output) = run_logged(command, &log)?;
        if !status.success() {
            return Err(failure("Package manager failed", last_line(&output)));
        }

        log(message("Verifying installed version…"));
        let installed = installed_version(self.manager.as_str())?;
        if installed.trim() != self.version.trim() {
            return Err(failure(
                "Package was installed but its version could not be verified",
                &installed,
            ));
        }
        if !Path::new("/usr/lib/vetrune/session").is_file()
            || !Path::new("/usr/share/wayland-sessions/vetrune.desktop").is_file()
        {
            return Err(message("Vetrune session was not installed"));
        }
        log(message("Installation finished successfully."));
        Ok(())
    }
}

fn host_info() -> Result<Host, String> {
    let text = fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .map_err(|_| message("Could not determine the Linux distribution"))?;
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim().trim_matches(['\'', '"']).to_owned())
        })
    };
    let id = field("ID").unwrap_or_default();
    let version_id = field("VERSION_ID").unwrap_or_default();
    let major = version_id
        .split('.')
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| message("Could not determine the Linux distribution version"))?;
    Ok(Host {
        id,
        version_id,
        major,
    })
}

fn read_at(path: &Path, offset: u64, length: usize) -> Result<Vec<u8>, String> {
    let mut file =
        File::open(path).map_err(|_| message("Embedded setup executable is unreadable"))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| message("Embedded setup executable is unreadable"))?;
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes)
        .map_err(|_| message("Embedded setup executable is truncated"))?;
    Ok(bytes)
}

fn extract_embedded() -> Result<Embedded, String> {
    let executable =
        env::current_exe().map_err(|_| message("Could not locate the running setup executable"))?;
    let total = fs::metadata(&executable)
        .map_err(|_| message("Embedded setup executable is unreadable"))?
        .len();
    let marker_len = SETUP_MARKER.len() as u64;
    if total < marker_len + PAYLOAD_TRAILER.len() as u64 {
        return Err(message("Embedded package marker is missing"));
    }
    if read_at(&executable, total - marker_len, SETUP_MARKER.len())? != SETUP_MARKER {
        return Err(message("Embedded package marker is missing"));
    }
    let header = read_at(&executable, 0, 20)?;
    if header.get(0..4) != Some(b"\x7fELF")
        || header.get(4) != Some(&2)
        || header.get(5) != Some(&1)
        || header.get(18..20) != Some(&[0x3e, 0x00])
    {
        return Err(message("Setup executable is not an x86_64 ELF"));
    }
    let tail_start = total.saturating_sub(TRAILER_WINDOW);
    let tail = read_at(&executable, tail_start, (total - tail_start) as usize)?;
    let marker_relative = tail.len() - SETUP_MARKER.len();
    let trailer_relative = tail[..marker_relative]
        .windows(PAYLOAD_TRAILER.len())
        .rposition(|window| window == PAYLOAD_TRAILER)
        .ok_or_else(|| message("Embedded package metadata is invalid"))?;
    let trailer_offset = tail_start + trailer_relative as u64;
    let fields = tail[trailer_relative + PAYLOAD_TRAILER.len()..marker_relative]
        .split(|byte| *byte == b'\n')
        .collect::<Vec<_>>();
    if fields.len() != 4 || !fields[3].is_empty() {
        return Err(message("Embedded package metadata is invalid"));
    }
    let desktop_size = parse_u64(fields[0])?;
    let package_size = parse_u64(fields[1])?;
    let digest = std::str::from_utf8(fields[2])
        .ok()
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| message("Embedded package metadata is invalid"))?
        .to_ascii_lowercase();
    if desktop_size < 20
        || package_size == 0
        || desktop_size.checked_add(package_size) != Some(trailer_offset)
    {
        return Err(message("Embedded package metadata is invalid"));
    }
    let magic = read_at(
        &executable,
        desktop_size,
        DEB_MAGIC.len().max(RPM_MAGIC.len()),
    )?;
    let kind = if magic.starts_with(DEB_MAGIC) {
        PackageKind::Debian
    } else if magic.starts_with(RPM_MAGIC) {
        PackageKind::Fedora
    } else {
        return Err(message("Embedded package format is unsupported"));
    };
    let work = PrivateDir::create()?;
    let path = work.path().join(match kind {
        PackageKind::Debian => "vetrune-desktop.deb",
        PackageKind::Fedora => "vetrune-desktop.rpm",
    });
    let mut source =
        File::open(&executable).map_err(|_| message("Embedded setup executable is unreadable"))?;
    source
        .seek(SeekFrom::Start(desktop_size))
        .map_err(|_| message("Embedded package is corrupt"))?;
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|_| message("Could not extract embedded package"))?;
    let copied = io::copy(&mut source.take(package_size), &mut destination)
        .map_err(|_| message("Could not extract embedded package"))?;
    destination
        .sync_all()
        .map_err(|_| message("Could not extract embedded package"))?;
    if copied != package_size {
        return Err(message("Embedded package is truncated"));
    }
    let actual = sha256sum(&path)?;
    if !actual.eq_ignore_ascii_case(&digest) {
        return Err(message("SHA256 verification failed"));
    }
    Ok(Embedded {
        work,
        path,
        kind,
        size: package_size,
        sha256: digest,
    })
}

fn parse_u64(bytes: &[u8]) -> Result<u64, String> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| message("Embedded package metadata is invalid"))
}

fn command_output(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|_| message("Required package metadata tool is unavailable"))?;
    if !output.status.success() {
        return Err(failure(
            "Could not read package metadata",
            String::from_utf8_lossy(&output.stderr),
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| message("Package metadata is not valid UTF-8"))
}

fn deb_field(path: &Path, field: &str) -> Result<String, String> {
    let path = path
        .to_str()
        .ok_or_else(|| message("Embedded package path is invalid"))?;
    Ok(command_output("/usr/bin/dpkg-deb", &["-f", path, field])?
        .trim()
        .to_owned())
}

fn rpm_fields(path: &Path) -> Result<Vec<String>, String> {
    let path = path
        .to_str()
        .ok_or_else(|| message("Embedded package path is invalid"))?;
    let output = command_output(
        "/usr/bin/rpm",
        &[
            "-qp",
            "--qf",
            "%{NAME}\n%{VERSION}-%{RELEASE}\n%{ARCH}\n",
            path,
        ],
    )?;
    Ok(output
        .split("\\n")
        .flat_map(str::lines)
        .map(str::trim)
        .map(str::to_owned)
        .collect())
}

fn sha256sum(path: &Path) -> Result<String, String> {
    let path = path
        .to_str()
        .ok_or_else(|| message("Embedded package path is invalid"))?;
    let output = Command::new("/usr/bin/sha256sum")
        .arg(path)
        .output()
        .map_err(|_| message("SHA256 utility is unavailable"))?;
    if !output.status.success() {
        return Err(failure(
            "Could not calculate package checksum",
            String::from_utf8_lossy(&output.stderr),
        ));
    }
    let digest = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(message("SHA256 utility returned an invalid checksum"));
    }
    Ok(digest)
}

fn privileged_command(program: &str) -> Command {
    let mut command = Command::new("/usr/bin/pkexec");
    command.args(["--disable-internal-agent", program]);
    command
}

fn run_logged(
    mut command: Command,
    log: &(impl Fn(String) + Sync),
) -> Result<(ExitStatus, String), String> {
    command
        .current_dir("/")
        .env("LC_ALL", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| failure("Could not start package manager", error.to_string()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| message("Could not capture package manager output"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| message("Could not capture package manager output"))?;
    let details = Mutex::new(String::new());
    let status = std::thread::scope(|scope| {
        scope.spawn(|| drain(stdout, log, &details));
        scope.spawn(|| drain(stderr, log, &details));
        child.wait()
    })
    .map_err(|error| failure("Could not wait for package manager", error.to_string()))?;
    Ok((status, details.into_inner().unwrap_or_default()))
}

fn drain<R: Read>(reader: R, log: &impl Fn(String), details: &Mutex<String>) {
    for line in BufReader::new(reader).lines().map_while(Result::ok) {
        let line = line.trim().to_owned();
        if line.is_empty() {
            continue;
        }
        log(line.clone());
        if let Ok(mut last) = details.lock() {
            *last = line;
        }
    }
}

fn last_line(text: &str) -> &str {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

fn installed_version(manager: &str) -> Result<String, String> {
    match manager {
        "APT" => Ok(command_output(
            "/usr/bin/dpkg-query",
            &["-W", "-f=${db:Status-Status} ${Version}", "vetrune-desktop"],
        )?
        .trim()
        .strip_prefix("installed ")
        .unwrap_or_default()
        .to_owned()),
        "DNF" => Ok(command_output(
            "/usr/bin/rpm",
            &["-q", "--qf", "%{VERSION}-%{RELEASE}", "vetrune-desktop"],
        )?
        .trim()
        .to_owned()),
        _ => Err(message("Vetrune package metadata is invalid")),
    }
}
