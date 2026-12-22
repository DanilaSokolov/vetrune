//! Xvfb may create a 1280×1024 RandR output even with a larger root window.
//! Input is confined to the active CRTC. Set its mode before starting VNC.
use x11rb::{
    connection::Connection,
    protocol::randr::{ConnectionExt, ModeInfo, SetConfig},
};

pub fn sync() -> Result<(), Box<dyn std::error::Error>> {
    let (conn, index) = x11rb::connect(Some(":99"))?;
    let screen = &conn.setup().roots[index];
    let root = screen.root;
    let (width, height) = (screen.width_in_pixels, screen.height_in_pixels);
    if (usize::from(width), usize::from(height)) != super::size() {
        return Err("Xvfb screen does not match the preview resolution".into());
    }
    conn.randr_query_version(1, 3)?.reply()?;
    let resources = conn.randr_get_screen_resources_current(root)?.reply()?;
    let ([crtc], [output]) = (&resources.crtcs[..], &resources.outputs[..]) else {
        return Ok(());
    };
    let info = conn
        .randr_get_crtc_info(*crtc, resources.config_timestamp)?
        .reply()?;
    if info.outputs != [*output] || (info.width, info.height) == (width, height) {
        return Ok(());
    }
    let mode = if let Some(m) = resources
        .modes
        .iter()
        .find(|m| (m.width, m.height) == (width, height))
    {
        m.id
    } else {
        let name = format!("{width}x{height}");
        let timings = ModeInfo {
            width,
            height,
            name_len: name.len() as u16,
            hsync_start: width + 8,
            hsync_end: width + 16,
            htotal: width + 24,
            vsync_start: height + 1,
            vsync_end: height + 4,
            vtotal: height + 8,
            dot_clock: (u32::from(width) + 24) * (u32::from(height) + 8) * 60,
            ..Default::default()
        };
        conn.randr_create_mode(root, timings, name.as_bytes())?
            .reply()?
            .mode
    };
    let supported = conn.randr_get_output_info(*output, 0)?.reply()?.modes;
    if !supported.contains(&mode) {
        conn.randr_add_output_mode(*output, mode)?.check()?;
    }
    let timestamp = conn
        .randr_get_screen_resources_current(root)?
        .reply()?
        .config_timestamp;
    let result = conn
        .randr_set_crtc_config(
            *crtc,
            0,
            timestamp,
            0,
            0,
            mode,
            info.rotation,
            &info.outputs,
        )?
        .reply()?;
    if result.status != SetConfig::SUCCESS {
        return Err("Xvfb rejected the requested RandR mode".into());
    }
    Ok(())
}
