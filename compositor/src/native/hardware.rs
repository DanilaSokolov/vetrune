//! Read-only checks for kernel features needed by the direct DRM backend.
//!
//! The compositor must not try to load modules or rewrite boot/modprobe
//! configuration.  These checks only report the effective values exported by
//! sysfs, so an administrator can fix the system through the normal NVIDIA
//! configuration path without Vetrune making an implicit privileged change.

use std::{fs, path::Path};

const NVIDIA_DRM: &str = "/sys/module/nvidia_drm";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BooleanParameter {
    Enabled,
    Disabled,
    Unknown,
}

fn parameter(name: &str) -> BooleanParameter {
    let path = Path::new(NVIDIA_DRM).join("parameters").join(name);
    let Ok(value) = fs::read_to_string(path) else {
        return BooleanParameter::Unknown;
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" | "1" | "true" => BooleanParameter::Enabled,
        "n" | "no" | "0" | "false" => BooleanParameter::Disabled,
        _ => BooleanParameter::Unknown,
    }
}

/// Warn about NVIDIA settings which commonly prevent a direct KMS session.
///
/// An absent module is not an error: the machine may use another DRM driver,
/// or NVIDIA may simply be unused.  When the module is loaded, however, the
/// effective values are authoritative and are worth reporting before libseat
/// opens the first DRM card.
pub(super) fn warn_nvidia_drm() {
    if !Path::new(NVIDIA_DRM).is_dir() {
        return;
    }

    match parameter("modeset") {
        BooleanParameter::Disabled => eprintln!("Vetrune DRM: NVIDIA nvidia_drm.modeset=0; direct KMS may fail. Enable it in the system's NVIDIA module configuration; Vetrune will not change it."),
        BooleanParameter::Unknown => eprintln!("Vetrune DRM: cannot read effective NVIDIA nvidia_drm.modeset from sysfs; verify that DRM KMS is enabled."),
        BooleanParameter::Enabled => {}
    }
    match parameter("fbdev") {
        BooleanParameter::Disabled => eprintln!("Vetrune DRM: NVIDIA nvidia_drm.fbdev=0; framebuffer-console handoff/resume may be unavailable. Enable it only through the system's NVIDIA configuration if your setup requires it; Vetrune will not change it."),
        BooleanParameter::Unknown => eprintln!("Vetrune DRM: cannot read effective NVIDIA nvidia_drm.fbdev from sysfs; verify framebuffer-console handoff if VT resume is unreliable."),
        BooleanParameter::Enabled => {}
    }
}
