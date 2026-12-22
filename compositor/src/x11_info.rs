//! Query the GLX context of an X11 client inside the current Vetrune session.
//! This deliberately does not infer acceleration from the compositor's GPU.
use std::{env, io, path::PathBuf, process::Command};

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let display = env::var("DISPLAY")
        .map_err(|_| "No X display. Start a terminal inside Vetrune with XWayland enabled.")?;
    let number = display
        .strip_prefix(':')
        .and_then(|n| n.parse::<u16>().ok())
        .ok_or("Expected a local XWayland display")?;
    let auth = PathBuf::from(
        env::var_os("XAUTHORITY").ok_or("Missing Xauthority. Run inside Vetrune Terminal.")?,
    );
    let prefix = format!("vetrune-X{number}-");
    if !auth.is_file()
        || !auth
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".auth"))
    {
        return Err("DISPLAY does not match the Vetrune XWayland session".into());
    }

    let forced = env::var("LIBGL_ALWAYS_SOFTWARE").unwrap_or_default();
    let result = Command::new("timeout")
        .args(["-k", "1", "8", "glxinfo", "-B"])
        .env("LC_ALL", "C")
        .output()?;
    match result.status.code() {
        Some(0) => {}
        Some(127) => return Err("Install glxinfo (mesa-utils on Arch Linux or Debian)".into()),
        Some(124 | 137) => return Err("Timed out opening a GLX context".into()),
        _ => {
            return Err(io::Error::other(format!(
                "GLX failed on {display}. Check XWayland and the OpenGL driver."
            ))
            .into())
        }
    }
    let text = String::from_utf8_lossy(&result.stdout);
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(key))
            .map(str::trim)
    };
    let renderer = field("OpenGL renderer string:").ok_or("No GLX renderer reported")?;
    let renderer_lower = renderer.to_lowercase();
    let software = [
        "llvmpipe",
        "softpipe",
        "swrast",
        "software rasterizer",
        "swiftshader",
    ]
    .iter()
    .any(|name| renderer_lower.contains(name));
    let acceleration = match field("Accelerated:") {
        _ if software => "software",
        Some("no") => "software",
        Some("yes") => "hardware",
        _ => "unknown (driver did not report acceleration)",
    };
    println!("XWayland {display}\nOpenGL renderer: {renderer}\nAcceleration: {acceleration}");
    let query = |args: &[&str]| {
        Command::new("timeout").args(["-k","1","5"]).args(args)
            .env("LC_ALL","C").output().ok().filter(|v| v.status.success())
            .map(|v| String::from_utf8_lossy(&v.stdout).into_owned())
    };
    let extensions = query(&["xdpyinfo","-queryExtensions"]);
    let globals = query(&["wayland-info"]);
    for (what, list) in [("DRI3", &extensions), ("Present",&extensions),
        ("zwp_linux_dmabuf_v1",&globals), ("wp_linux_drm_syncobj_manager_v1",&globals)] {
        let status = match list {
            None => "unknown (install xdpyinfo and wayland-info)",
            Some(s) if s.split(|c:char| !c.is_ascii_alphanumeric() && c!='_').any(|x| x==what) => "advertised",
            Some(_) => "absent",
        };
        println!("{what}: {status}");
    }
    if let Some(version) = field("OpenGL version string:") {
        println!("OpenGL: {version}");
    }
    if !forced.is_empty() {
        println!("LIBGL_ALWAYS_SOFTWARE={forced}");
    }
    Ok(())
}
