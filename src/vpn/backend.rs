//! NetworkManager owns tunnel configuration and secrets. Identify profiles by
//! UUID even when a provider supplies several profiles with identical names.
use crate::{device_cmd, i18n::tr};
use std::{
    io::{Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Kind {
    #[default]
    WireGuard,
    OpenVpn,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::WireGuard => "WireGuard",
            Self::OpenVpn => "OpenVPN",
        }
    }
}

#[derive(Clone)]
pub(super) struct Profile {
    pub uuid: String,
    pub name: String,
    pub kind: Kind,
    pub active: bool,
}

#[derive(Clone, PartialEq)]
pub(super) struct Details {
    pub name: String,
    pub no_default4: bool,
    pub no_default6: bool,
    pub dns4: String,
    pub dns6: String,
    pub autoconnect: bool,
    pub username: String,
}

pub(super) enum Action {
    List,
    Choose,
    Import(Option<Kind>, PathBuf),
    Create(Kind, String, Zeroizing<String>),
    Connect(Profile, Zeroizing<String>),
    Disconnect(Profile),
    Remove(Profile),
    Edit(Profile),
    Save(Profile, Details, Details),
}
pub(super) enum Response {
    Profiles(Vec<Profile>),
    File(Option<PathBuf>),
    Editing(Profile, Details),
}

fn nm(args: &[&str]) -> Result<String, String> {
    device_cmd::run("nmcli", args, None, 12)
}

fn list() -> Result<Vec<Profile>, String> {
    let raw = nm(&[
        "-t",
        "-e",
        "no",
        "-f",
        "NAME,UUID,TYPE,ACTIVE",
        "connection",
        "show",
    ])?;
    let mut result = Vec::new();
    for line in raw.lines() {
        let mut fields = line.rsplitn(4, ':');
        let (Some(active), Some(kind), Some(uuid), Some(name)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if uuid.len() != 36 || !uuid.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
            continue;
        }
        let kind = match kind {
            "wireguard" => Kind::WireGuard,
            "vpn"
                if nm(&["-g", "vpn.service-type", "connection", "show", "uuid", uuid])?.trim()
                    == "org.freedesktop.NetworkManager.openvpn" =>
            {
                Kind::OpenVpn
            }
            _ => continue,
        };
        result.push(Profile {
            uuid: uuid.into(),
            name: name.into(),
            kind,
            active: active == "yes",
        });
    }
    Ok(result)
}

fn read(p: &Profile) -> Result<Details, String> {
    let fields = if p.kind == Kind::OpenVpn {
        "connection.id,ipv4.never-default,ipv6.never-default,ipv4.dns,ipv6.dns,connection.autoconnect,vpn.user-name"
    } else {
        "connection.id,ipv4.never-default,ipv6.never-default,ipv4.dns,ipv6.dns,connection.autoconnect"
    };
    let raw = nm(&[
        "-e",
        "no",
        "-g",
        fields,
        "connection",
        "show",
        "uuid",
        &p.uuid,
    ])?;
    let f: Vec<_> = raw.lines().collect();
    if f.len() != if p.kind == Kind::OpenVpn { 7 } else { 6 } || f[0] != p.name {
        return Err(tr("vpn.changed").into());
    }
    Ok(Details {
        name: f[0].into(),
        no_default4: f[1] == "yes",
        no_default6: f[2] == "yes",
        dns4: f[3].into(),
        dns6: f[4].into(),
        autoconnect: f[5] == "yes",
        username: f.get(6).copied().unwrap_or("").into(),
    })
}

fn save(p: &Profile, old: &Details, new: &Details) -> Result<(), String> {
    if read(p)? != *old {
        return Err(tr("vpn.changed").into());
    }
    let mut args = vec!["connection", "modify", "uuid", &p.uuid];
    if new.name.trim().is_empty()
        || new
            .name
            .chars()
            .chain(new.username.chars())
            .any(char::is_control)
    {
        return Err(tr("vpn.invalid_name").into());
    }
    if old.name != new.name {
        args.extend(["connection.id", new.name.trim()]);
    }
    if old.username != new.username && p.kind == Kind::OpenVpn {
        args.extend(["vpn.user-name", new.username.trim()]);
    }
    for (field, prev, next, v4) in [
        ("ipv4.dns", &old.dns4, &new.dns4, true),
        ("ipv6.dns", &old.dns6, &new.dns6, false),
    ] {
        if prev == next {
            continue;
        }
        if !next.trim().is_empty()
            && !next
                .split(',')
                .all(|s| s.trim().parse::<IpAddr>().is_ok_and(|a| a.is_ipv4() == v4))
        {
            return Err(tr("vpn.invalid_dns").into());
        }
        args.extend([field, next.trim()]);
    }
    for (field, prev, next) in [
        ("ipv4.never-default", old.no_default4, new.no_default4),
        ("ipv6.never-default", old.no_default6, new.no_default6),
        ("connection.autoconnect", old.autoconnect, new.autoconnect),
    ] {
        if next != prev {
            args.extend([field, if next { "yes" } else { "no" }]);
        }
    }
    if args.len() > 4 {
        nm(&args)?;
    }
    Ok(())
}

// Both clients use .conf. Inspect only the beginning of a profile selected
// for import, on the worker, and never put configuration lines into errors.
fn detect_kind(file: &Path) -> Result<Kind, String> {
    if file
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("ovpn"))
    {
        return Ok(Kind::OpenVpn);
    }
    const HEADER_LIMIT: usize = 16 * 1024;
    let mut bytes = Zeroizing::new(Vec::with_capacity(HEADER_LIMIT));
    std::fs::File::open(file)
        .and_then(|f| f.take(HEADER_LIMIT as u64).read_to_end(&mut bytes))
        .map_err(|_| tr("vpn.invalid_file").to_owned())?;
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.eq_ignore_ascii_case("[Interface]") {
            return Ok(Kind::WireGuard);
        }
        if matches!(
            line.split_ascii_whitespace().next(),
            Some("client" | "dev" | "remote" | "tls-client" | "proto")
        ) {
            return Ok(Kind::OpenVpn);
        }
    }
    Err(tr("vpn.unknown_format").into())
}

fn import(kind: Option<Kind>, file: &Path) -> Result<(), String> {
    let path = file
        .to_str()
        .filter(|_| file.is_absolute() && file.is_file())
        .ok_or_else(|| tr("vpn.invalid_file").to_owned())?;
    let kind = match kind {
        Some(kind) => kind,
        None => detect_kind(file)?,
    };
    let t = if kind == Kind::WireGuard {
        "wireguard"
    } else {
        "openvpn"
    };
    // Never forward parser errors containing configuration fragments.
    nm(&["connection", "import", "type", t, "file", path])
        .map_err(|_| tr("vpn.import_failed").to_owned())?;
    Ok(())
}

pub(super) fn execute(action: Action) -> Result<Response, String> {
    match action {
        Action::List => {}
        Action::Choose => {
            #[cfg(target_os = "linux")]
            return crate::portal::vpn_file().map(Response::File);
            #[cfg(not(target_os = "linux"))]
            return Err(tr("device.linux").into());
        }
        Action::Import(kind, file) => import(kind, &file)?,
        Action::Create(kind, name, config) => {
            let name = name.trim();
            if name.is_empty()
                || name.len() > 15
                || name.starts_with(['-', '.'])
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            {
                return Err(tr("vpn.invalid_interface").into());
            }
            let err = |_| tr("vpn.invalid_file").to_owned();
            let dir = tempfile::Builder::new()
                .prefix("vetrune-vpn-")
                .tempdir()
                .map_err(err)?;
            let ext = if kind == Kind::WireGuard {
                "conf"
            } else {
                "ovpn"
            };
            let path = dir.path().join(format!("{name}.{ext}"));
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&path)
                .map_err(err)?;
            file.write_all(config.as_bytes()).map_err(err)?;
            drop(file);
            import(Some(kind), &path)?;
        }
        Action::Edit(p) => return Ok(Response::Editing(p.clone(), read(&p)?)),
        Action::Save(p, old, new) => save(&p, &old, &new)?,
        Action::Disconnect(p) => {
            nm(&["connection", "down", "uuid", &p.uuid])?;
        }
        Action::Remove(p) => {
            if !list()?
                .iter()
                .any(|item| item.uuid == p.uuid && item.name == p.name && !item.active)
            {
                return Err(tr("vpn.changed").into());
            }
            nm(&["connection", "delete", "uuid", &p.uuid])?;
        }
        Action::Connect(p, password) => {
            let mut args = vec!["--wait", "35", "connection", "up", "uuid", &p.uuid];
            let mut input = Zeroizing::new(String::new());
            if p.kind == Kind::OpenVpn && !password.is_empty() {
                if password.chars().any(char::is_control) {
                    return Err(tr("vpn.invalid_password").into());
                }
                args.extend(["passwd-file", "/dev/stdin"]);
                input.push_str("vpn.secrets.password:");
                input.push_str(&password);
                input.push('\n');
            }
            device_cmd::run(
                "nmcli",
                &args,
                (!input.is_empty()).then_some(input.as_bytes()),
                40,
            )?;
        }
    }
    list().map(Response::Profiles)
}
