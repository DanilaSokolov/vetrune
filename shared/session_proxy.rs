//! User proxy for newly launched clients. No shell fragments or credentials.
use serde::{Deserialize, Serialize};
use std::{net::IpAddr, process::Command};

pub const FILE: &str = "proxy.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Proxy {
    pub manual: bool,
    pub http: String,
    pub https: String,
    pub socks: String,
    pub bypass: String,
}

impl Default for Proxy {
    fn default() -> Self {
        Self {
            manual: false,
            http: String::new(),
            https: String::new(),
            socks: String::new(),
            bypass: "localhost,127.0.0.1,::1".into(),
        }
    }
}

fn endpoint(input: &str, socks: bool) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return Some(String::new());
    }
    let (scheme, address) = input
        .split_once("://")
        .unwrap_or((if socks { "socks5h" } else { "http" }, input));
    let valid = if socks {
        matches!(scheme, "socks5" | "socks5h")
    } else {
        matches!(scheme, "http" | "https")
    };
    let (host, port) = address.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    let hostname = host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    let ipv6 = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .is_some_and(|h| h.parse::<std::net::Ipv6Addr>().is_ok());
    if !valid || port == 0 || !(hostname || ipv6) {
        return None;
    }
    Some(format!("{scheme}://{host}:{port}"))
}

impl Proxy {
    pub fn load() -> Option<Self> {
        let data = std::fs::read(crate::preferences::path(FILE)).ok()?;
        let settings: Self = serde_json::from_slice(&data).ok()?;
        settings.normalized().ok()
    }

    pub fn normalized(&self) -> Result<Self, &'static str> {
        let mut result = Self {
            manual: self.manual,
            http: endpoint(&self.http, false).ok_or("proxy.endpoint")?,
            https: endpoint(&self.https, false).ok_or("proxy.endpoint")?,
            socks: endpoint(&self.socks, true).ok_or("proxy.endpoint")?,
            bypass: String::new(),
        };
        if self.manual
            && [&result.http, &result.https, &result.socks]
                .iter()
                .all(|s| s.is_empty())
        {
            return Err("proxy.empty");
        }
        let hosts: Vec<_> = self
            .bypass
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect();
        for host in &hosts {
            if let Some((addr, prefix)) = host.split_once('/') {
                let ip = addr.parse::<IpAddr>().map_err(|_| "proxy.invalid_bypass")?;
                let bits = prefix.parse::<u8>().map_err(|_| "proxy.invalid_bypass")?;
                if bits > if ip.is_ipv4() { 32 } else { 128 } {
                    return Err("proxy.invalid_bypass");
                }
            } else if !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:*[]".contains(&b))
            {
                return Err("proxy.invalid_bypass");
            }
        }
        result.bypass = hosts.join(",");
        Ok(result)
    }

    pub fn vars(&self) -> [(&'static str, &str); 8] {
        let value = |s| if self.manual { s } else { "" };
        [
            ("http_proxy", value(&self.http)),
            ("HTTP_PROXY", value(&self.http)),
            ("https_proxy", value(&self.https)),
            ("HTTPS_PROXY", value(&self.https)),
            ("all_proxy", value(&self.socks)),
            ("ALL_PROXY", value(&self.socks)),
            ("no_proxy", value(&self.bypass)),
            ("NO_PROXY", value(&self.bypass)),
        ]
    }

    // Only update the activation bus managed by this Vetrune login. A
    // nested preview shares the user's machine, not their proxy policy.
    pub fn publish(&self) -> bool {
        if std::env::var_os("VETRUNE_SYSTEMD_SESSION").is_none() {
            return true;
        }
        let Some(socket) = std::env::var_os("VETRUNE_SOCKET") else {
            return false;
        };
        let marker = std::path::Path::new(&socket).with_file_name("proxy-applied");
        if std::fs::write(marker, []).is_err() {
            return false;
        }
        let mut update = Command::new("timeout");
        update.args(["5", "dbus-update-activation-environment", "--systemd"]);
        for (key, val) in self.vars() {
            update.env(key, val).arg(key);
        }
        update.status().is_ok_and(|s| s.success())
    }
}

pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    if let Some(proxy) = Proxy::load() {
        for (name, value) in proxy.vars() {
            if value.is_empty() {
                command.env_remove(name);
            } else {
                command.env(name, value);
            }
        }
    }
    command
}
