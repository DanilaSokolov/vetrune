//! Debian Live installation using the read-only system image as the source.
//! The live overlay (including login rules, credentials and machine ID) is never copied.
use super::*;
use std::os::unix::fs::symlink;

const IMAGE: &str = "/run/live/medium/live/filesystem.squashfs";
pub(super) const KERNELS: &[&str] = &["linux-image-amd64", "linux-image-rt-amd64"];
pub(super) const DRIVERS: &[&str] = &[
    "mesa-vulkan-drivers",
    "libgl1-mesa-dri",
    "firmware-amd-graphics",
    "firmware-intel-graphics",
    "firmware-nvidia-graphics",
];

pub(super) fn live() -> bool {
    Path::new(IMAGE).is_file()
        && read_text("/etc/os-release").is_some_and(|s| s.lines().any(|l| l == "ID=debian"))
}

pub(super) fn check_media() -> Result<()> {
    let meta = fs::symlink_metadata(IMAGE).map_err(|_| "Missing Debian Live filesystem.")?;
    require(
        meta.is_file()
            && meta.uid() == 0
            && meta.mode() & 0o022 == 0
            && meta.len() > 100_000_000
            && Path::new("/usr/lib/vetrune/bin/desktop").is_file(),
        "Invalid Debian Live medium.",
    )
}

pub(super) fn valid_package(s: &str) -> bool {
    s.len() >= 2
        && !s.starts_with("linux-image-")
        && !s.ends_with(['-', '+'])
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b))
}

fn io_error(e: io::Error) -> String {
    format!("Debian setup: {e}")
}
fn write(path: impl AsRef<Path>, data: impl AsRef<[u8]>) -> Result<()> {
    fs::write(path, data).map_err(io_error)
}
fn remove(path: impl AsRef<Path>) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_error(e)),
        _ => Ok(()),
    }
}

fn execute(log: &mut File, args: &[&str], input: Option<&[u8]>) -> Result<()> {
    // Never put a password on a command line or in a diagnostic.
    let label = if args[0] == "chroot" {
        args[2]
    } else {
        args[0]
    };
    writeln!(log, "Running {label}").map_err(io_error)?;
    let mut child = env_command(args[0])
        .args(&args[1..])
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("LC_ALL", "C.UTF-8")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::from(log.try_clone().map_err(io_error)?))
        .stderr(Stdio::from(log.try_clone().map_err(io_error)?))
        .spawn()
        .map_err(io_error)?;
    if let Some(bytes) = input {
        child
            .stdin
            .take()
            .ok_or("Missing credential pipe.")?
            .write_all(bytes)
            .map_err(io_error)?;
    }
    let status = child.wait().map_err(io_error)?;
    require(status.success(), format!("{label}: {status}. See {LOG}"))
}

fn packages(req: &Map<String, Value>) -> Result<Vec<&str>> {
    let mut add = vec![];
    for name in std::iter::once(req["kernel"].as_str().unwrap()).chain(
        ["drivers", "packages"].iter().flat_map(|field| {
            req[*field]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
        }),
    ) {
        if run_capture(
            &["dpkg-query", "-W", "-f=${db:Status-Status}", name],
            None,
            Duration::from_secs(10),
        )
        .as_deref()
            != Ok("installed")
        {
            add.push(name);
        }
    }
    if !add.is_empty() {
        let time = Duration::from_secs(300);
        run_capture(
            &["apt-get", "-o", "APT::Update::Error-Mode=any", "update"],
            None,
            time,
        )
        .map_err(|_| "Debian repository unavailable. Check the network or skip extra packages.")?;
        let mut argv = vec![
            "apt-get",
            "--simulate",
            "--no-install-recommends",
            "--no-remove",
            "install",
            "--",
        ];
        argv.extend_from_slice(&add);
        run_capture(&argv, None, time).map_err(|_| "Selected Debian packages are unavailable.")?;
    }
    Ok(add)
}

pub(super) fn install(mut req: Map<String, Value>) -> Result<()> {
    let mut log = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(LOG)
        .map_err(io_error)?;
    for tool in [
        "unsquashfs",
        "sfdisk",
        "udevadm",
        "lsblk",
        "wipefs",
        "mount",
        "umount",
        "chroot",
        "blkid",
        "mkfs.fat",
        "mkfs.ext4",
        "mkfs.btrfs",
        "mkswap",
        "grub-install",
        "update-grub",
        "useradd",
        "chpasswd",
        "dpkg-query",
        "apt-get",
        "update-initramfs",
    ] {
        require(
            command_exists(tool),
            format!("Missing required tool: {tool}"),
        )?;
    }
    verify_disk(&req)?;
    require(
        unsafe { libc::unshare(libc::CLONE_NEWNS) } == 0,
        "Cannot isolate installer mounts.",
    )?;
    execute(&mut log, &["mount", "--make-rprivate", "/"], None)?;
    execute(&mut log, &["unsquashfs", "-s", IMAGE], None)?;
    let wifi = parse_profile(req["wifi_uuid"].as_str().unwrap_or(""))?;
    let Some(Value::String(password)) = req.remove("password") else {
        return fail("Missing password.");
    };
    let password = Zeroizing::new(password);
    let add = packages(&req)?;
    let plan = verify_disk(&req)?;
    emit("stage", json!({"name":"partition"}));
    let parts = partition(&req, &plan)?;
    let tmp = Builder::new()
        .prefix("vetrune-root-")
        .tempdir_in("/run")
        .map_err(io_error)?;
    let root = tmp.path().to_str().ok_or("Invalid mount path.")?;
    execute(&mut log, &["mount", &parts["root"], root], None)?;
    // Never let TempDir recursively remove a mounted guest filesystem.
    let target = tmp.keep();
    let result = (|| {
        unsafe { libc::umask(0o022) };
        if let Some(home) = parts.get("home") {
            let dir = target.join("home");
            fs::create_dir(&dir).map_err(io_error)?;
            execute(&mut log, &["mount", home, dir.to_str().unwrap()], None)?;
        }
        emit("stage", json!({"name":"packages"}));
        execute(
            &mut log,
            &[
                "unsquashfs",
                "-no-progress",
                "-processors",
                "3",
                "-f",
                "-d",
                target.to_str().unwrap(),
                IMAGE,
            ],
            None,
        )?;
        emit("stage", json!({"name":"configure"}));
        configure(&target, &req, &password, &parts, &add, &mut log)?;
        save_wifi(&target, wifi)?;
        emit("stage", json!({"name":"bootloader"}));
        let root = target.to_str().unwrap();
        execute(
            &mut log,
            &[
                "chroot",
                root,
                "grub-install",
                "--target=x86_64-efi",
                "--efi-directory=/boot/efi",
                "--bootloader-id=Vetrune",
                "--no-uefi-secure-boot",
                "--force-extra-removable",
            ],
            None,
        )?;
        execute(&mut log, &["chroot", root, "update-grub"], None)?;
        require(
            target.join("boot/efi/EFI/BOOT/BOOTX64.EFI").is_file()
                && read_text(target.join("boot/grub/grub.cfg"))
                    .is_some_and(|cfg| cfg.contains("vmlinuz-") && cfg.contains("initrd.img-")),
            "Debian boot files are incomplete.",
        )?;
        execute(&mut log, &["sync", "-f", root], None)
    })();
    emit("stage", json!({"name":"cleanup"}));
    if let Err(e) = &result {
        writeln!(log, "{e}").ok();
    }
    detach_target(&target)?;
    result?;
    emit("done", json!({}));
    Ok(())
}

fn configure(
    target: &Path,
    req: &Map<String, Value>,
    password: &str,
    parts: &HashMap<String, String>,
    add: &[&str],
    log: &mut File,
) -> Result<()> {
    let root = target.to_str().unwrap();
    let host = req["hostname"].as_str().unwrap();
    let user = req["username"].as_str().unwrap();
    let tz = req["timezone"].as_str().unwrap();
    let lang = req["locale"].as_str().unwrap();
    let fsname = req["layout"]["fs"].as_str().unwrap();
    let mut fstab = String::new();
    for (role, dir, kind, opts, pass) in [
        (
            "root",
            "/",
            fsname,
            "defaults",
            if fsname == "ext4" { 1 } else { 0 },
        ),
        (
            "home",
            "/home",
            fsname,
            "defaults",
            if fsname == "ext4" { 2 } else { 0 },
        ),
        ("boot", "/boot/efi", "vfat", "umask=0077", 2),
        ("swap", "none", "swap", "sw", 0),
    ] {
        if let Some(device) = parts.get(role) {
            let uuid = run_capture(
                &["blkid", "-s", "UUID", "-o", "value", device],
                None,
                Duration::from_secs(15),
            )?;
            require(
                !uuid.is_empty() && uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
                "Invalid partition UUID.",
            )?;
            fstab.push_str(&format!("UUID={uuid} {dir} {kind} {opts} 0 {pass}\n"));
        }
    }
    write(target.join("etc/fstab"), fstab)?;
    let efi = target.join("boot/efi");
    fs::create_dir_all(&efi).map_err(io_error)?;
    execute(
        log,
        &[
            "mount",
            "-o",
            "umask=0077",
            &parts["boot"],
            efi.to_str().unwrap(),
        ],
        None,
    )?;
    for p in ["dev", "proc", "sys"] {
        let dir = target.join(p);
        fs::create_dir_all(&dir).map_err(io_error)?;
        execute(
            log,
            &["mount", "--rbind", &format!("/{p}"), dir.to_str().unwrap()],
            None,
        )?;
    }
    fs::create_dir_all(target.join("run")).map_err(io_error)?;
    execute(
        log,
        &[
            "mount",
            "-t",
            "tmpfs",
            "tmpfs",
            target.join("run").to_str().unwrap(),
        ],
        None,
    )?;
    fs::create_dir_all(target.join("run/udev")).map_err(io_error)?;
    execute(
        log,
        &[
            "mount",
            "--bind",
            "/run/udev",
            target.join("run/udev").to_str().unwrap(),
        ],
        None,
    )?;
    write(target.join("etc/hostname"), format!("{host}\n"))?;
    write(
        target.join("etc/hosts"),
        format!(
            "127.0.0.1 localhost\n127.0.1.1 {host}\n::1 localhost ip6-localhost ip6-loopback\n"
        ),
    )?;
    remove(target.join("etc/localtime"))?;
    symlink(
        format!("/usr/share/zoneinfo/{tz}"),
        target.join("etc/localtime"),
    )
    .map_err(io_error)?;
    write(target.join("etc/timezone"), format!("{tz}\n"))?;
    write(target.join("etc/locale.conf"), format!("LANG={lang}\n"))?;
    if !target.join("etc/default/locale").is_symlink() {
        write(target.join("etc/default/locale"), format!("LANG={lang}\n"))?;
    }
    remove(target.join("etc/machine-id"))?;
    write(target.join("etc/machine-id"), "")?;
    remove(target.join("var/lib/dbus/machine-id"))?;
    fs::create_dir_all(target.join("var/lib/dbus")).map_err(io_error)?;
    symlink("/etc/machine-id", target.join("var/lib/dbus/machine-id")).map_err(io_error)?;
    for p in [
        "usr/share/applications/vetrune-live-installer.desktop",
        "usr/local/lib/vetrune-live/vetrune-install-helper",
        "usr/local/lib/vetrune-live/greetd.toml",
        "usr/local/lib/vetrune-live/session",
        "etc/systemd/system/greetd.service.d/vetrune-live.conf",
    ] {
        remove(target.join(p))?;
    }
    remove(target.join("etc/greetd/config.toml"))?;
    fs::create_dir_all(target.join("etc/greetd")).map_err(io_error)?;
    write(
        target.join("etc/greetd/config.toml"),
        "[terminal]\nvt = 1\n\n[default_session]\ncommand = \"/usr/lib/vetrune/greeter\"\nuser = \"greeter\"\n",
    )?;
    // Debian's Live tools divert update-initramfs. Purge them before building the installed initramfs.
    execute(
        log,
        &[
            "chroot",
            root,
            "dpkg",
            "--no-triggers",
            "--purge",
            "live-boot",
            "live-boot-initramfs-tools",
            "live-config",
            "live-config-systemd",
            "live-tools",
        ],
        None,
    )?;
    // Coalesce the pending Live package triggers into a single rebuild.
    execute(
        log,
        &[
            "chroot",
            root,
            "dpkg-trigger",
            "--no-await",
            "--by-package=initramfs-tools",
            "update-initramfs",
        ],
        None,
    )?;
    execute(log, &["chroot", root, "dpkg", "--configure", "-a"], None)?;
    let has_greeter = fs::read_to_string(target.join("etc/passwd"))
        .map(|passwd| passwd.lines().any(|line| line.starts_with("greeter:")))
        .unwrap_or(false);
    if !has_greeter {
        execute(
            log,
            &[
                "chroot",
                root,
                "useradd",
                "--system",
                "--home-dir",
                "/var/lib/vetrune-greeter",
                "--create-home",
                "--shell",
                "/usr/sbin/nologin",
                "greeter",
            ],
            None,
        )?;
    }
    if !add.is_empty() {
        remove(target.join("etc/resolv.conf"))?;
        fs::copy("/etc/resolv.conf", target.join("etc/resolv.conf")).map_err(io_error)?;
        execute(log, &["chroot", root, "apt-get", "update"], None)?;
        let mut cmd = vec![
            "chroot",
            root,
            "apt-get",
            "-y",
            "--no-install-recommends",
            "--no-remove",
            "install",
            "--",
        ];
        cmd.extend_from_slice(add);
        execute(log, &cmd, None)?;
        write(target.join("etc/resolv.conf"), "")?;
    }
    execute(
        log,
        &[
            "chroot",
            root,
            "useradd",
            "-m",
            "-s",
            "/bin/bash",
            "-G",
            "sudo,audio,video,plugdev,netdev",
            user,
        ],
        None,
    )?;
    let credential = Zeroizing::new(format!("{user}:{password}\n"));
    execute(
        log,
        &["chroot", root, "chpasswd"],
        Some(credential.as_bytes()),
    )?;
    execute(log, &["chroot", root, "passwd", "-l", "root"], None)?;
    // Seed first login only for the new account. Write as that user.
    let home = format!("/home/{user}");
    let prefs = format!("{home}/.config/vetrune");
    execute(
        log,
        &[
            "chroot",
            root,
            "runuser",
            "-u",
            user,
            "--",
            "mkdir",
            "-p",
            "-m",
            "0700",
            &prefs,
            &format!("{home}/Desktop"),
            &format!("{home}/Documents"),
            &format!("{home}/Downloads"),
        ],
        None,
    )?;
    let mut first_login = vec![
        ("tour", "pending:0\n"),
        (
            "language",
            if lang == "ru_RU.UTF-8" {
                "ru\n"
            } else {
                "en\n"
            },
        ),
    ];
    if req.get("auto_boost").and_then(Value::as_bool) == Some(true) {
        first_login.push(("power-profile", "{\"mode\":\"auto-boost\",\"revision\":0}\n"));
    }
    for (file, value) in first_login {
        let path = format!("{prefs}/{file}");
        execute(
            log,
            &["chroot", root, "runuser", "-u", user, "--", "tee", &path],
            Some(value.as_bytes()),
        )?;
        execute(
            log,
            &[
                "chroot", root, "runuser", "-u", user, "--", "chmod", "0600", &path,
            ],
            None,
        )?;
    }
    execute(
        log,
        &[
            "chroot",
            root,
            "systemctl",
            "enable",
            "NetworkManager.service",
            "greetd.service",
        ],
        None,
    )?;
    execute(
        log,
        &[
            "chroot",
            root,
            "systemctl",
            "set-default",
            "graphical.target",
        ],
        None,
    )?;
    write(
        target.join("etc/default/grub.d/vetrune.cfg"),
        "GRUB_TIMEOUT=3\nGRUB_DISTRIBUTOR=Vetrune\nGRUB_DISABLE_OS_PROBER=true\n",
    )?;
    require(
        target.join("usr/lib/vetrune/session").is_file()
            && target
                .join("usr/share/wayland-sessions/vetrune.desktop")
                .is_file(),
        "Missing installed Vetrune session.",
    )
}
