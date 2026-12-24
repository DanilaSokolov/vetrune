//! Shared, read-only hardware inventory. The helper repeats discovery as root.
//! Paths and hardware identities never cross the privilege boundary.
mod devices;
mod processor;
mod wifi;

use serde::Serialize;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub(crate) enum Kind {
    Aspm,
    Usb,
    Wifi,
    Nvme,
    Gpu,
    Epp,
    Boost,
    Sleep,
}

impl Kind {
    pub(crate) const ALL: [Self; 8] = [
        Self::Aspm,
        Self::Usb,
        Self::Wifi,
        Self::Nvme,
        Self::Gpu,
        Self::Epp,
        Self::Boost,
        Self::Sleep,
    ];
    pub(crate) const fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Knob {
    pub kind: Kind,
    pub id: String,
    #[serde(skip)]
    pub path: PathBuf,
    #[serde(skip)]
    pub identity: String,
    pub current: String,
    pub saving: String,
    pub status: Option<String>,
}

fn read(path: &Path) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}
fn writable(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o200 != 0)
}
pub(crate) fn scan(root: &Path, mask: u8) -> Vec<Knob> {
    let mut all = Vec::new();
    if mask & (Kind::Aspm.bit() | Kind::Usb.bit() | Kind::Nvme.bit() | Kind::Gpu.bit()) != 0 {
        devices::scan(root, mask, &mut all);
    }
    if mask & (Kind::Epp.bit() | Kind::Boost.bit() | Kind::Sleep.bit()) != 0 {
        processor::scan(root, &mut all);
    }
    if mask & Kind::Wifi.bit() != 0 {
        wifi::scan(root, &mut all);
    }
    all.retain(|v| v.kind.bit() & mask != 0);
    all
}
pub(crate) fn wifi_available() -> bool {
    wifi::available()
}
pub(crate) fn set_wifi(knob: &Knob, value: &str) -> std::io::Result<()> {
    wifi::set(knob, value)
}
