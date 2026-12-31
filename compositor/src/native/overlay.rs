//! Conservative KMS overlay-plane support.
//!
//! bypass::candidate_for checks visibility, source format and geometry.
//! Keep the client framebuffer until the blocking atomic commit has
//! replaced it or disabled the plane. Probe each transition with TEST_ONLY.

use drm::Device as _;
use drm::{
    buffer::DrmFourcc,
    control::{
        atomic::AtomicModeReq,
        plane,
        property::{self, ValueType},
        AtomicCommitFlags, Device as ControlDevice, PlaneType, ResourceHandle,
    },
    ClientCapability,
};
use std::{error::Error, fmt, io};

use super::{
    bypass::{ClientFrame, Key},
    kms::Output,
    Card,
};

const XRGB8888: u32 = DrmFourcc::Xrgb8888 as u32;

#[derive(Debug)]
pub(super) enum OverlayError {
    Rejected(&'static str),
    Kms(io::Error),
}

impl fmt::Display for OverlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(reason) => write!(f, "KMS overlay rejected: {reason}"),
            Self::Kms(error) => write!(f, "KMS overlay commit failed: {error}"),
        }
    }
}

impl Error for OverlayError {}

impl From<io::Error> for OverlayError {
    fn from(error: io::Error) -> Self {
        Self::Kms(error)
    }
}

#[derive(Clone)]
struct PlaneProperty {
    handle: property::Handle,
    info: property::Info,
    original: u64,
}

#[derive(Clone)]
struct PlaneProperties {
    crtc_id: PlaneProperty,
    fb_id: PlaneProperty,
    src_x: PlaneProperty,
    src_y: PlaneProperty,
    src_w: PlaneProperty,
    src_h: PlaneProperty,
    crtc_x: PlaneProperty,
    crtc_y: PlaneProperty,
    crtc_w: PlaneProperty,
    crtc_h: PlaneProperty,
    zpos: Option<PlaneProperty>,
    alpha: Option<PlaneProperty>,
    pixel_blend_mode: Option<PlaneProperty>,
}

fn find_property(card: &Card, handle: impl ResourceHandle, name: &[u8]) -> Option<PlaneProperty> {
    let properties = card.get_properties(handle).ok()?;
    let found = properties.iter().find_map(|(id, value)| {
        let info = card.get_property(*id).ok()?;
        (info.name().to_bytes() == name).then_some(PlaneProperty {
            handle: *id,
            info,
            original: *value,
        })
    });
    found
}

fn required_property(card: &Card, handle: plane::Handle, name: &[u8]) -> Option<PlaneProperty> {
    let prop = find_property(card, handle, name)?;
    (prop.info.mutable() && prop.info.atomic()).then_some(prop)
}

fn is_overlay_plane(card: &Card, handle: plane::Handle) -> bool {
    let Some(prop) = find_property(card, handle, b"type") else {
        return false;
    };
    let value = prop.original;
    match prop.info.value_type() {
        ValueType::Enum(values) => values
            .get_value_from_raw_value(value)
            .is_some_and(|entry| entry.name().to_bytes().eq_ignore_ascii_case(b"Overlay")),
        _ => value == PlaneType::Overlay as u64,
    }
}

fn max_property_value(info: &property::Info) -> Option<u64> {
    match info.value_type() {
        ValueType::UnsignedRange(_, max) => Some(max),
        ValueType::SignedRange(_, max) if max >= 0 => Some(max as u64),
        _ => None,
    }
}

fn blend_none_value(info: &property::Info) -> Option<u64> {
    let ValueType::Enum(values) = info.value_type() else {
        return None;
    };
    values
        .values()
        .1
        .iter()
        .find(|entry| {
            entry.name().to_bytes().eq_ignore_ascii_case(b"None")
                || entry.name().to_bytes().eq_ignore_ascii_case(b"none")
        })
        .map(|entry| entry.value())
}

fn plane_properties(card: &Card, handle: plane::Handle) -> Option<PlaneProperties> {
    Some(PlaneProperties {
        crtc_id: required_property(card, handle, b"CRTC_ID")?,
        fb_id: required_property(card, handle, b"FB_ID")?,
        src_x: required_property(card, handle, b"SRC_X")?,
        src_y: required_property(card, handle, b"SRC_Y")?,
        src_w: required_property(card, handle, b"SRC_W")?,
        src_h: required_property(card, handle, b"SRC_H")?,
        crtc_x: required_property(card, handle, b"CRTC_X")?,
        crtc_y: required_property(card, handle, b"CRTC_Y")?,
        crtc_w: required_property(card, handle, b"CRTC_W")?,
        crtc_h: required_property(card, handle, b"CRTC_H")?,
        zpos: find_property(card, handle, b"zpos")
            .filter(|prop| prop.info.mutable() && prop.info.atomic()),
        alpha: find_property(card, handle, b"alpha")
            .filter(|prop| prop.info.mutable() && prop.info.atomic()),
        pixel_blend_mode: find_property(card, handle, b"pixel blend mode")
            .filter(|prop| prop.info.mutable() && prop.info.atomic()),
    })
}

/// A single output-bound overlay plane.  One controller owns one plane and
/// never steals the primary or cursor plane.
pub(super) struct OverlayController {
    card: Card,
    crtc: drm::control::crtc::Handle,
    output_size: (u32, u32),
    handle: plane::Handle,
    properties: PlaneProperties,
    active: Option<ClientFrame>,
}

impl OverlayController {
    /// Discover an unused XRGB8888 overlay plane compatible with `output`.
    /// A plane attached to a different CRTC is never borrowed.
    pub(super) fn discover(card: Card, output: &Output) -> io::Result<Option<Self>> {
        // `select_all` normally enables this first, but the guard keeps the
        // module safe when it is wired into another DRM startup path.
        card.set_client_capability(ClientCapability::Atomic, true)?;
        let resources = card.resource_handles()?;
        let output_size = (
            u32::from(output.mode.size().0),
            u32::from(output.mode.size().1),
        );
        for handle in card.plane_handles()? {
            let info = match card.get_plane(handle) {
                Ok(info) => info,
                Err(_) => continue,
            };
            if !resources
                .filter_crtcs(info.possible_crtcs())
                .contains(&output.crtc)
                || !is_overlay_plane(&card, handle)
                || !info.formats().contains(&XRGB8888)
            {
                continue;
            }
            // A plane already attached to any CRTC may belong to another
            // compositor component. Never steal it, even when the CRTC
            // happens to match this output.
            if info.crtc().is_some() {
                continue;
            }
            let Some(properties) = plane_properties(&card, handle) else {
                continue;
            };
            return Ok(Some(Self {
                card,
                crtc: output.crtc,
                output_size,
                handle,
                properties,
                active: None,
            }));
        }
        Ok(None)
    }

    fn request_for(&self, key: Key, frame: &ClientFrame) -> AtomicModeReq {
        let plane = self.handle.into();
        let mut request = AtomicModeReq::new();
        let add = |request: &mut AtomicModeReq, prop: &PlaneProperty, value: u64| {
            request.add_raw_property(plane, prop.handle, value);
        };
        let [x, y, w, h] = key.dst.map(|n| n as u64);
        let p = &self.properties;
        for (property, value) in [
            (&p.crtc_id, u64::from(u32::from(self.crtc))),
            (&p.fb_id, u64::from(u32::from(frame.fb))),
            (&p.src_x, 0),
            (&p.src_y, 0),
            (&p.src_w, w << 16),
            (&p.src_h, h << 16),
            (&p.crtc_x, x),
            (&p.crtc_y, y),
            (&p.crtc_w, w),
            (&p.crtc_h, h),
        ] {
            add(&mut request, property, value);
        }
        if let Some(zpos) = &self.properties.zpos {
            // Keep the driver's established ordering.  Forcing the maximum
            // zpos can put an overlay above a hardware cursor on drivers that
            // expose cursor zpos as mutable; an unchanged value preserves the
            // driver's cursor ordering while TEST_ONLY validates the plane.
            add(&mut request, zpos, zpos.original);
        }
        if let Some(alpha) = &self.properties.alpha {
            // If the driver exposes alpha, explicitly request full opacity.
            // A driver with a smaller range cannot represent this safe path.
            if max_property_value(&alpha.info).is_some_and(|max| max >= u64::from(u16::MAX)) {
                add(&mut request, alpha, u64::from(u16::MAX));
            }
        }
        if let Some(blend) = &self.properties.pixel_blend_mode {
            if let Some(none) = blend_none_value(&blend.info) {
                add(&mut request, blend, none);
            }
        }
        request
    }

    fn validate_driver_properties(&self) -> Result<(), OverlayError> {
        if let Some(alpha) = &self.properties.alpha {
            if !max_property_value(&alpha.info).is_some_and(|max| max >= u64::from(u16::MAX)) {
                return Err(OverlayError::Rejected(
                    "driver alpha range cannot represent opaque output",
                ));
            }
        }
        if let Some(blend) = &self.properties.pixel_blend_mode {
            if blend_none_value(&blend.info).is_none() {
                return Err(OverlayError::Rejected(
                    "driver has no opaque pixel blend mode",
                ));
            }
        }
        Ok(())
    }

    fn disable_request(&self) -> AtomicModeReq {
        let plane = self.handle.into();
        let mut request = AtomicModeReq::new();
        request.add_raw_property(plane, self.properties.crtc_id.handle, 0);
        request.add_raw_property(plane, self.properties.fb_id.handle, 0);
        for property in [
            self.properties.zpos.as_ref(),
            self.properties.alpha.as_ref(),
            self.properties.pixel_blend_mode.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            request.add_raw_property(plane, property.handle, property.original);
        }
        request
    }

    fn test_request(&self, request: AtomicModeReq) -> Result<(), OverlayError> {
        self.card
            .atomic_commit(AtomicCommitFlags::TEST_ONLY, request)
            .map_err(OverlayError::Kms)
    }

    pub(super) fn activate(&mut self, key: Key, frame: ClientFrame) -> Result<(), OverlayError> {
        let [x, y, w, h] = key.dst;
        if key.fullscreen
            || x < 0
            || y < 0
            || w <= 0
            || h <= 0
            || x.saturating_add(w) as u32 > self.output_size.0
            || y.saturating_add(h) as u32 > self.output_size.1
        {
            return Err(OverlayError::Rejected("invalid overlay bounds"));
        }
        self.validate_driver_properties()?;
        let request = self.request_for(key, &frame);
        self.test_request(request.clone())?;
        self.card
            .atomic_commit(AtomicCommitFlags::empty(), request)?;
        self.active = Some(frame);
        Ok(())
    }

    /// Disable the overlay and return composition to the primary plane.
    /// The source lifetime is released only after the disable commit succeeds.
    pub(super) fn deactivate(&mut self) -> Result<(), OverlayError> {
        if self.active.is_none() {
            return Ok(());
        }
        let request = self.disable_request();
        self.test_request(request.clone())?;
        self.card
            .atomic_commit(AtomicCommitFlags::empty(), request)
            .map_err(OverlayError::Kms)?;
        self.active = None;
        Ok(())
    }
}

impl Drop for OverlayController {
    fn drop(&mut self) {
        let _ = self.deactivate();
    }
}
