//! Read only at the boundaries to keep the meter out of the workload.
#[cfg(not(any(target_os = "linux", windows)))]
pub fn detect() -> Result<String, String> {
    Err("Unsupported system".into())
}

#[cfg(target_os = "linux")]
pub fn detect() -> Result<String, String> {
    use std::{env, fs, os::unix::fs::FileTypeExt, path::PathBuf, process::Command};
    let socket = env::var_os("VETRUNE_SOCKET").ok_or("No Vetrune session")?;
    if !fs::metadata(socket).is_ok_and(|m| m.file_type().is_socket())
        || env::var_os("WAYLAND_DISPLAY").is_none()
    {
        return Err("No Vetrune Wayland session".into());
    }
    let exe = env::var_os("VETRUNE_BIN_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/usr/lib/vetrune/bin"))
        .join("desktop");
    let output = Command::new(exe)
        .arg("--power-json")
        .output()
        .map_err(|e| format!("Vetrune Power: {e}"))?;
    if !output.status.success() {
        return Err("Vetrune Power query failed".into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let mode = value["profile"]["selected"]
        .as_str()
        .ok_or("Unknown Vetrune Power profile")?;
    let last = &value["last_session_report"];
    if last["plan"]["selected"] != mode || last["compositor"] != true {
        return Err("Profile has not been confirmed by the compositor".into());
    }
    let mut name = format!("Vetrune {mode}");
    if value["experimental"] == true {
        name.push_str(" + experimental");
        let tuning = &value["battery_session"];
        let bits = tuning["selected"].as_u64().unwrap_or_default();
        if bits != 0 {
            // Adaptive may alternate between light and saving while keeping the same selection.
            let phase = tuning["phase"].as_str().unwrap_or("unknown");
            let state = match phase {
                "saving" | "light" => "active",
                other => other,
            };
            name.push_str(&format!(" + tuning {bits:#x} ({state})"));
        }
    }
    Ok(name)
}

#[cfg(windows)]
pub fn detect() -> Result<String, String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::{Foundation::LocalFree, System::Power::PowerGetActiveScheme};
    let mut ptr = null_mut();
    // SAFETY: the API allocates a GUID for the active scheme. Copy and release it once.
    let guid = unsafe {
        let error = PowerGetActiveScheme(null_mut(), &mut ptr);
        if error != 0 || ptr.is_null() {
            return Err(format!("PowerGetActiveScheme failed ({error})"));
        }
        let id = *ptr;
        LocalFree(ptr.cast());
        id
    };
    let id = (u128::from(guid.data1) << 96)
        | (u128::from(guid.data2) << 80)
        | (u128::from(guid.data3) << 64)
        | u128::from(u64::from_be_bytes(guid.data4));
    Ok(match id {
        0x381b4222_f694_41f0_9685_ff5bb260df2e => "balanced".into(),
        0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c => "high-performance".into(),
        0xa1841308_3541_4fab_bc81_f71556f20b4a => "power-saver".into(),
        0xe9a42b02_d5df_448d_aa00_03f14749eb61 => "ultimate-performance".into(),
        _ => format!("custom {id:032x}"),
    })
}
