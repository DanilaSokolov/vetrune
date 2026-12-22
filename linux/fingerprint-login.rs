//! Privileged, Arch-only command. Installed as an ordinary binary (no setuid).
//! pkexec performs administrator authentication. No caller-supplied paths,
//! identities, PAM directives or commands are accepted.
use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

const PAM: &str = "/etc/pam.d/greetd";
const PAM_VENDOR: &str = "/usr/lib/pam.d/greetd";
const POLKIT: &str = "/etc/pam.d/polkit-1";
const POLKIT_VENDOR: &str = "/usr/lib/pam.d/polkit-1";
const BLOCK: &str = concat!(
    "# Vetrune fingerprint begin\n",
    // Only try biometrics for regular accounts. Failures of any guard
    // continue through the original distribution password path.
    "auth [success=ignore default=3] pam_succeed_if.so quiet uid >= 1000\n",
    "auth [success=ignore default=2] pam_shells.so\n",
    "auth [success=ignore default=1] pam_faillock.so preauth silent\n",
    "auth sufficient pam_fprintd.so max-tries=1 timeout=8\n",
    "# Vetrune fingerprint end\n"
);
const POLKIT_BLOCK: &str = concat!(
    "# Vetrune fingerprint polkit begin\n",
    "auth [success=ignore default=2] pam_succeed_if.so quiet uid >= 1000\n",
    "auth [success=ignore default=1] pam_faillock.so preauth silent\n",
    "auth sufficient pam_fprintd.so max-tries=1 timeout=8\n",
    "# Vetrune fingerprint polkit end\n"
);

fn update(text: &str, enable: bool) -> io::Result<String> {
    if text.matches(BLOCK).count() == 1 && !enable {
        return Ok(text.replacen(BLOCK, "", 1));
    }
    if !enable
        || text.contains("pam_fprintd.so")
        || text.contains("# Vetrune fingerprint")
        || text.contains('\\')
    {
        return Err(io::Error::other("Unmanaged or ambiguous PAM configuration"));
    }
    let mut guards = 0;
    let mut at = None;
    let mut offset = 0;
    let mut account = false;
    for line in text.split_inclusive('\n') {
        let fields: Vec<_> = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        match fields.as_slice() {
            ["auth", "required", "pam_securetty.so"] if at.is_none() && guards == 0 => guards = 1,
            ["auth", "requisite", "pam_nologin.so"] if at.is_none() && guards == 1 => guards = 2,
            ["auth", "include", "system-local-login"] if at.is_none() && guards == 2 => {
                at = Some(offset)
            }
            ["account", "include", "system-local-login"] => account = true,
            [] | ["session" | "password", ..] => {}
            _ => return Err(io::Error::other("Custom greetd policy")),
        }
        offset += line.len();
    }
    let pos = at
        .filter(|_| account)
        .ok_or_else(|| io::Error::other("Not the standard Arch greetd stack"))?;
    let mut out = text.to_string();
    out.insert_str(pos, BLOCK);
    Ok(out)
}

// Do not introduce an alternate login path on top of custom authentication
// (e.g. mandatory smart card or OTP). Only recognize stock Arch auth rules.
fn stock_auth(name: &str, expected: &[&str]) -> io::Result<()> {
    let mut actual = Vec::new();
    for raw in fs::read_to_string(format!("/etc/pam.d/{name}"))?.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.contains('\\') {
            return Err(io::Error::other("Multiline PAM policy"));
        }
        match line.split_whitespace().next() {
            Some("auth" | "-auth") => {
                actual.push(line.split_whitespace().collect::<Vec<_>>().join(" "))
            }
            None
            | Some("account" | "-account" | "password" | "-password" | "session" | "-session") => {
                ()
            }
            _ => return Err(io::Error::other("Unsupported PAM directive")),
        }
    }
    if actual != expected {
        return Err(io::Error::other("Custom system authentication policy"));
    }
    Ok(())
}

fn stock_system_auth() -> io::Result<()> {
    stock_auth(
        "system-auth",
        &[
            "auth required pam_faillock.so preauth",
            "-auth [success=2 default=ignore] pam_systemd_home.so",
            "auth [success=1 default=bad] pam_unix.so try_first_pass nullok",
            "auth [default=die] pam_faillock.so authfail",
            "auth optional pam_permit.so",
            "auth required pam_env.so",
            "auth required pam_faillock.so authsucc",
        ],
    )
}

fn stock_polkit() -> io::Result<()> {
    let _ = metadata(POLKIT_VENDOR, 32768)?;
    let text = fs::read_to_string(POLKIT_VENDOR)?;
    let mut directives = Vec::new();
    for raw in text.lines() {
        let line = raw
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if line.is_empty() {
            continue;
        }
        if line.starts_with("@include") {
            return Err(io::Error::other(
                "Unsupported @include in polkit authentication policy",
            ));
        }
        if line.starts_with("auth ")
            || line.starts_with("-auth ")
            || line.starts_with("account ")
            || line.starts_with("password ")
            || line.starts_with("session ")
        {
            directives.push(line.to_owned());
        } else {
            return Err(io::Error::other(
                "Unsupported directive in polkit authentication policy",
            ));
        }
    }
    let expected = vec![
        "auth include system-auth".to_owned(),
        "account include system-auth".to_owned(),
        "password include system-auth".to_owned(),
        "session include system-auth".to_owned(),
    ];
    if directives != expected {
        return Err(io::Error::other("Custom polkit authentication policy"));
    }
    Ok(())
}

fn metadata(path: &str, max_len: u64) -> io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file()
        || meta.uid() != 0
        || meta.gid() != 0
        || meta.mode() & 0o022 != 0
        || meta.nlink() != 1
        || meta.len() > max_len
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(meta)
}

fn atomic_replace(path: &str, text: &str) -> io::Result<()> {
    let temp = format!("{path}.vetrune.{}", std::process::id());
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        f.write_all(text.as_bytes())?;
        f.set_permissions(fs::Permissions::from_mode(0o644))?;
        f.sync_all()?;
        // Hard-linking creates the destination only if it is still absent;
        // unlike rename, it cannot replace a concurrently-created override.
        fs::hard_link(&temp, path)?;
        let _ = fs::remove_file(&temp);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn polkit_update(enable: bool) -> io::Result<()> {
    if enable {
        stock_polkit()?;
        stock_system_auth()?;
        for module in ["pam_fprintd", "pam_succeed_if", "pam_faillock"] {
            if !Path::new(&format!("/usr/lib/security/{module}.so")).is_file() {
                return Err(io::ErrorKind::NotFound.into());
            }
        }
        if Path::new(POLKIT).try_exists()? {
            return Err(io::Error::other("Existing polkit override"));
        }
        return atomic_replace(
            POLKIT,
            &format!(
                "#%PAM-1.0\n{POLKIT_BLOCK}auth include system-auth\naccount include system-auth\npassword include system-auth\nsession include system-auth\n"
            ),
        );
    }
    let meta = metadata(POLKIT, 32768)?;
    let text = fs::read_to_string(POLKIT)?;
    let expected = format!(
        "#%PAM-1.0\n{POLKIT_BLOCK}auth include system-auth\naccount include system-auth\npassword include system-auth\nsession include system-auth\n"
    );
    if text != expected {
        return Err(io::Error::other("Polkit policy was not managed by Vetrune"));
    }
    if fs::symlink_metadata(POLKIT)?.ino() != meta.ino() {
        return Err(io::Error::other("PAM changed during update"));
    }
    fs::remove_file(POLKIT)
}
fn main() -> io::Result<()> {
    let (polkit, enable) = match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [arg] if arg == "enable" => (false, true),
        [arg] if arg == "disable" => (false, false),
        [arg] if arg == "polkit-enable" => (true, true),
        [arg] if arg == "polkit-disable" => (true, false),
        _ => {
            return Err(io::Error::other(
                "Expected enable, disable, polkit-enable or polkit-disable",
            ));
        }
    };
    if !Path::new("/etc/arch-release").is_file() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if polkit {
        return polkit_update(enable);
    }
    if !Path::new(PAM).is_file() && Path::new(PAM_VENDOR).is_file() {
        return Err(io::Error::other(
            "Vendor greetd PAM is read-only; configure /etc/pam.d/greetd",
        ));
    }
    if enable {
        stock_auth("system-local-login", &["auth include system-login"])?;
        stock_auth(
            "system-login",
            &[
                "auth required pam_shells.so",
                "auth requisite pam_nologin.so",
                "auth include system-auth",
            ],
        )?;
        stock_system_auth()?;
        for module in [
            "pam_fprintd",
            "pam_nologin",
            "pam_shells",
            "pam_succeed_if",
            "pam_faillock",
        ] {
            if !Path::new(&format!("/usr/lib/security/{module}.so")).is_file() {
                return Err(io::ErrorKind::NotFound.into());
            }
        }
    }
    let meta = fs::symlink_metadata(PAM)?;
    if !meta.is_file()
        || meta.uid() != 0
        || meta.gid() != 0
        || meta.mode() & 0o022 != 0
        || meta.nlink() != 1
        || meta.len() > 32768
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let original = fs::read_to_string(PAM)?;
    let modified = update(&original, enable)?;
    let temp = format!("/etc/pam.d/.greetd.vetrune.{}", std::process::id());
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        f.write_all(modified.as_bytes())?;
        f.set_permissions(meta.permissions())?;
        f.sync_all()?;
        if fs::read_to_string(PAM)? != original || fs::symlink_metadata(PAM)?.ino() != meta.ino() {
            return Err(io::Error::other("PAM changed during update"));
        }
        fs::rename(&temp, PAM)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
