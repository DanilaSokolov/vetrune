//! Pixel export for the host-side wgpu compositor.

use crate::{wire, Smallvil};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                surface::render_elements_from_surface_tree, AsRenderElements, Element, Kind,
                RenderElement,
            },
            gles::{GlesError, GlesRenderer, GlesTexture},
            Bind, ExportMem, Frame, Offscreen, Renderer, Texture,
        },
    },
    desktop::Window,
    utils::{Buffer as BufferCoord, Physical, Point, Rectangle, Size},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    hash::{Hash, Hasher},
    sync::Arc,
};

type Surface =
    smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<GlesRenderer>;

struct Cached {
    scale: f64,
    logical_rect: [i32; 4],
    caption_pixels: Vec<u8>,
    caption: Option<crate::decoration::Caption>,
    commits: Vec<(
        smithay::backend::renderer::element::Id,
        smithay::backend::renderer::utils::CommitCounter,
        Rectangle<i32, Physical>,
    )>,
    revision: u64,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    kind: u8,
    pixels: Arc<Vec<u8>>,
    /// Damage in the new pixel buffer relative to the previous revision.
    /// The base revision is kept so consumers can reject a stale patch.
    damage: Option<(u64, [u32; 4])>,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    native: Option<Arc<crate::native::import::Imported>>,
}

/// Return the union of Smithay's surface damage for a stable element tree.
/// A missing element, geometry change or unknown damage deliberately falls
/// back to a complete update. Coordinates include the server-side caption.
fn damage_region(
    parts: &[Surface],
    old: &[(
        smithay::backend::renderer::element::Id,
        smithay::backend::renderer::utils::CommitCounter,
        Rectangle<i32, Physical>,
    )],
    scale: f64,
    size: Size<i32, Physical>,
    header: i32,
) -> Option<[u32; 4]> {
    if parts.len() != old.len() || !scale.is_finite() || !(0.1..=32.0).contains(&scale) {
        return None;
    }
    let mut region: Option<(i64, i64, i64, i64)> = None;
    for (part, (id, commit, previous_geometry)) in parts.iter().zip(old) {
        if part.id() != id || part.transform() != smithay::utils::Transform::Normal {
            return None;
        }
        let geometry = part.geometry(scale.into());
        if *previous_geometry != geometry {
            return None;
        }
        if *commit == part.current_commit() {
            continue;
        }
        let src = part.src();
        // Crop and filtered resampling may pull in neighboring texels.
        // Only patch exact, untransformed copies in the GLES staging pass.
        if src.loc.x.fract() != 0.
            || src.loc.y.fract() != 0.
            || src.size.w != f64::from(geometry.size.w)
            || src.size.h != f64::from(geometry.size.h)
        {
            return None;
        }
        let damage = part.damage_since(scale.into(), Some(*commit));
        if damage.is_empty() {
            return None;
        }
        for rect in damage.iter() {
            if rect.size.w <= 0 || rect.size.h <= 0 {
                continue;
            }
            let x0 = i64::from(geometry.loc.x) + i64::from(rect.loc.x);
            let y0 = i64::from(geometry.loc.y) + i64::from(rect.loc.y) + i64::from(header);
            let x1 = x0 + i64::from(rect.size.w);
            let y1 = y0 + i64::from(rect.size.h);
            region = Some(match region {
                Some((rx0, ry0, rx1, ry1)) => (rx0.min(x0), ry0.min(y0), rx1.max(x1), ry1.max(y1)),
                None => (x0, y0, x1, y1),
            });
        }
    }
    let (x0, y0, x1, y1) = region?;
    let x0 = x0.clamp(0, i64::from(size.w));
    let height = i64::from(size.h) + i64::from(header);
    let y0 = y0.clamp(0, height);
    let x1 = x1.clamp(x0, i64::from(size.w));
    let y1 = y1.clamp(y0, height);
    (x1 > x0 && y1 > y0).then_some([
        u32::try_from(x0).ok()?,
        u32::try_from(y0).ok()?,
        u32::try_from(x1 - x0).ok()?,
        u32::try_from(y1 - y0).ok()?,
    ])
}

#[derive(Default)]
pub struct Exporter {
    cache: HashMap<u64, Cached>,
    next_revision: u64,
    dock_target: Option<GlesTexture>,
    menubar_target: Option<GlesTexture>,
    scale: f32,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    pub(crate) routes: Vec<(
        Rectangle<i32, smithay::utils::Logical>,
        crate::native::import::Route,
    )>,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    pub(crate) bypassed: HashSet<u64>,
}

pub(crate) struct TeleportFrame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) revision: u64,
    pub(crate) rgba: Vec<u8>,
}

pub(crate) enum TeleportCapture {
    Closed,
    Same,
    Frame(TeleportFrame),
}

/// Composite into a dedicated output-sized target. Never modify the local
/// viewer cache or rely on CPU pixels being present for DMA-BUF clients.
pub(crate) fn capture_teleport_output(
    state: &Smallvil,
    renderer: &mut GlesRenderer,
    id: &str,
    last_revision: Option<u64>,
) -> Result<TeleportCapture, GlesError> {
    let Some(output) = state.teleport_output(id) else {
        return Ok(TeleportCapture::Closed);
    };
    let Some(display) = state
        .space
        .outputs()
        .find(|o| state.space.output_geometry(o) == Some(output))
    else {
        return Ok(TeleportCapture::Closed);
    };
    let Some(mode) = display.current_mode() else {
        return Ok(TeleportCapture::Closed);
    };
    let (w, h) = (mode.size.w, mode.size.h);
    let scale = display.current_scale().fractional_scale();
    if state.lock.is_some()
        || output.size.is_empty()
        || w > 8192
        || h > 8192
        || i64::from(w) * i64::from(h) > 16_000_000
    {
        return Ok(TeleportCapture::Closed);
    }
    let mut parts: Vec<Surface> = Vec::new();
    for window in state.stacked_windows().rev() {
        if !(state.is_shell_window(window) || state.is_visible_window(window)) {
            continue;
        }
        let Some(rect) = state.space.element_geometry(window) else {
            continue;
        };
        if !rect.overlaps(output) {
            continue;
        }
        let app = crate::control::window_app_id(window)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if app.contains("polkit")
            || [
                "vetrune-greeter",
                "vetrune-lock",
                "vetrune-install",
                "vetrune-setup",
                "vetrune-portal",
            ]
            .iter()
            .any(|prefix| app.starts_with(prefix))
        {
            return Ok(TeleportCapture::Closed);
        }
        if app.starts_with("vetrune-share") || app.starts_with("vetrune-teleport") {
            continue;
        }
        let origin = rect.loc - window.geometry().loc - output.loc;
        let offset: Point<i32, Physical> = origin.to_physical_precise_round(scale);
        let tree: Vec<Surface> = window.render_elements(renderer, offset, scale.into(), 1.0);
        parts.extend(tree);
    }
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    (w, h).hash(&mut hash);
    for part in &parts {
        part.id().hash(&mut hash);
        let rect = part.geometry(scale.into());
        (rect.loc.x, rect.loc.y, rect.size.w, rect.size.h).hash(&mut hash);
        format!("{:?}", part.current_commit()).hash(&mut hash);
    }
    let revision = hash.finish().max(1);
    if last_revision == Some(revision) {
        return Ok(TeleportCapture::Same);
    }
    let rgba = render_window(renderer, &parts, scale, Size::new(w, h), &mut None)?;
    Ok(TeleportCapture::Frame(TeleportFrame {
        width: w as u32,
        height: h as u32,
        revision,
        rgba,
    }))
}

/// Capture only the selected visible toplevel.  This path deliberately does
/// not visit the desktop, Dock, panels, lock surface, or any other window.
pub(crate) fn capture_teleport(
    state: &Smallvil,
    renderer: &mut GlesRenderer,
    id: &str,
    last_revision: Option<u64>,
) -> Result<TeleportCapture, GlesError> {
    if state.lock.is_some() {
        return Ok(TeleportCapture::Closed);
    }
    let Some(window) = state.teleport_window(id) else {
        return Ok(TeleportCapture::Closed);
    };
    let logical = window.geometry();
    let scale = state.scale_for_rect(state.space.element_geometry(&window).unwrap_or(logical));
    let geometry: Rectangle<i32, Physical> = logical.to_physical_precise_round(scale);
    // A peer can request arbitrarily large dimensions through a stale or
    // malicious window state. Keep the readback bounded before allocating a
    // target or producing a response.
    const MAX_DIMENSION: i32 = 8192;
    const MAX_AREA: i64 = 16_000_000;
    if geometry.size.is_empty()
        || geometry.size.w > MAX_DIMENSION
        || geometry.size.h > MAX_DIMENSION
        || i64::from(geometry.size.w.max(0)) * i64::from(geometry.size.h.max(0)) > MAX_AREA
    {
        return Ok(TeleportCapture::Closed);
    }
    let offset: Point<i32, Physical> = (-geometry.loc.x, -geometry.loc.y).into();

    // `Window::render_elements` prepends popup surfaces. Teleport is a
    // toplevel-only protocol, so deliberately render only the Wayland
    // toplevel tree. X11 surfaces are excluded by `teleport_candidate`.
    let Some(top) = window.toplevel() else {
        return Ok(TeleportCapture::Closed);
    };
    let parts: Vec<Surface> = render_elements_from_surface_tree(
        renderer,
        top.wl_surface(),
        offset,
        scale,
        1.0,
        Kind::Unspecified,
    );
    if parts.is_empty() {
        return Ok(TeleportCapture::Closed);
    }
    let commits: Vec<_> = parts
        .iter()
        .map(|part| {
            (
                part.id().clone(),
                part.current_commit(),
                part.geometry(scale.into()),
            )
        })
        .collect();
    let mut hasher = DefaultHasher::new();
    format!("{commits:?}").hash(&mut hasher);
    geometry.size.w.hash(&mut hasher);
    geometry.size.h.hash(&mut hasher);
    let revision = hasher.finish().max(1);
    if last_revision == Some(revision) {
        return Ok(TeleportCapture::Same);
    }
    let size = Size::new(geometry.size.w.max(1), geometry.size.h.max(1));
    let rgba = render_window(renderer, &parts, scale, size, &mut None)?;
    Ok(TeleportCapture::Frame(TeleportFrame {
        width: size.w as u32,
        height: size.h as u32,
        revision,
        rgba,
    }))
}

impl Exporter {
    #[cfg(all(target_os = "linux", feature = "drm"))]
    pub(crate) fn imported(&self, id: u64) -> Option<&Arc<crate::native::import::Imported>> {
        self.cache.get(&id)?.native.as_ref()
    }
    pub fn capture(
        &mut self,
        state: &Smallvil,
        renderer: &mut GlesRenderer,
        size: Size<i32, Physical>,
    ) -> Result<wire::Frame, GlesError> {
        let scale = state.primary_scale() as f32;
        if self.scale != scale {
            self.cache.clear();
            self.dock_target = None;
            self.menubar_target = None;
            self.scale = scale;
        }
        let mut layers = Vec::with_capacity(state.space.elements().len());
        let mut seen = HashSet::new();
        let mut menubar = None;
        for window in state.stacked_windows() {
            let id = stable_id(window);
            #[cfg(all(target_os = "linux", feature = "drm"))]
            if self.bypassed.contains(&id) {
                continue;
            }
            seen.insert(id);
            let Some(location) = state.space.element_location(window) else {
                continue;
            };
            let logical = window.geometry();
            let shell = state.is_shell_window(window);
            let scale = if shell {
                state.primary_scale()
            } else {
                state.scale_for_rect(Rectangle::new(location, logical.size))
            };
            // Preserve the full X11 texture across a mixed-DPI desktop.
            // Each KMS viewport downsamples it at most once, even when the
            // window straddles the boundary between outputs.
            #[cfg(all(target_os = "linux", feature = "drm"))]
            let scale = match (&state.xserver, window.x11_surface()) {
                (Some(server), Some(_)) if state.viewer.is_none() => server.scale(),
                _ => scale,
            };
            let geometry: Rectangle<i32, Physical> = logical.to_physical_precise_round(scale);
            let position: Point<i32, Physical> = location.to_physical_precise_round(scale);
            let visible = shell || state.is_visible_window(window);
            let panel = state.is_menubar_window(window);
            let kind = if panel {
                menubar = Some(id);
                wire::PANEL
            } else if shell {
                1
            } else {
                layer_kind(window)
            };
            let entry = self.cache.entry(id).or_insert_with(|| Cached {
                scale,
                logical_rect: [0; 4],
                caption: None,
                caption_pixels: Vec::new(),
                commits: Vec::new(),
                revision: 0,
                x: location.x,
                y: location.y,
                width: geometry.size.w.max(0) as u32,
                height: geometry.size.h.max(0) as u32,
                kind,
                pixels: Arc::new(Vec::new()),
                damage: None,
                #[cfg(all(target_os = "linux", feature = "drm"))]
                native: None,
            });
            // Damage is valid for one exported frame only. Do not carry a
            // previous patch into an unchanged frame or a hidden layer.
            entry.damage = None;
            if visible && !geometry.size.is_empty() {
                let caption = if shell { None } else { state.caption(window) };
                let logical_header = caption.as_ref().map_or(0, |_| crate::decoration::HEIGHT);
                let header = (logical_header as f64 * scale).round() as i32;
                let height = geometry.size.h.saturating_add(header);
                if geometry.size.w > 16384
                    || height > 16384
                    || i64::from(geometry.size.w) * i64::from(height) > 34_000_000
                {
                    continue;
                }
                let offset = (-geometry.loc.x, -geometry.loc.y).into();
                let parts: Vec<Surface> =
                    window.render_elements(renderer, offset, scale.into(), 1.0);
                if parts.is_empty() {
                    continue;
                }
                let commits: Vec<_> = parts
                    .iter()
                    .map(|p| (p.id().clone(), p.current_commit(), p.geometry(scale.into())))
                    .collect();
                // A buffer may belong to only one Vulkan device. Windows
                // crossing an output edge need ordinary shared pixels.
                #[cfg(all(target_os = "linux", feature = "drm"))]
                let route = self
                    .routes
                    .iter()
                    .find(|(bounds, _)| {
                        let rect = Rectangle::new(location, logical.size);
                        bounds.intersection(rect) == Some(rect)
                    })
                    .map(|(_, route)| route);
                #[cfg(all(target_os = "linux", feature = "drm"))]
                let moved = entry
                    .native
                    .as_ref()
                    .is_some_and(|old| route.is_none_or(|r| !old.matches(r)));
                #[cfg(not(all(target_os = "linux", feature = "drm")))]
                let moved = false;
                let shape_changed = moved
                    || entry.scale != scale
                    || entry.width != geometry.size.w as u32
                    || entry.height != height as u32
                    || entry.caption != caption
                    || entry.revision == 0;
                if shape_changed || entry.commits != commits {
                    let size = Size::new(geometry.size.w.max(1), geometry.size.h.max(1));
                    let previous_revision = entry.revision;
                    let patch = (!shape_changed && previous_revision != 0)
                        .then(|| damage_region(&parts, &entry.commits, scale, size, header))
                        .flatten();
                    // Retain only the frequently updated strip.
                    let mut transient = None;
                    let target = if state.is_dock_window(window) {
                        &mut self.dock_target
                    } else if panel && size.h <= (32. * state.primary_scale()).round() as i32 + 1 {
                        &mut self.menubar_target
                    } else {
                        &mut transient
                    };
                    #[cfg(all(target_os = "linux", feature = "drm"))]
                    let imported = {
                        entry.native = route
                            .filter(|_| !moved || entry.commits != commits)
                            .and_then(|device| {
                                use smithay::backend::renderer::element::UnderlyingStorage;
                                let [part] = parts.as_slice() else {
                                    return None;
                                };
                                if header != 0
                                    || part.alpha() != 1.0
                                    || part.transform() != smithay::utils::Transform::Normal
                                    || part.geometry(scale.into()) != Rectangle::from_size(size)
                                    || part.src()
                                        != Rectangle::from_size(
                                            (size.w as f64, size.h as f64).into(),
                                        )
                                {
                                    return None;
                                }
                                let UnderlyingStorage::Wayland(buffer) =
                                    part.underlying_storage(renderer)?
                                else {
                                    return None;
                                };
                                crate::native::import::Imported::new(
                                    device,
                                    buffer,
                                    size.w as u32,
                                    size.h as u32,
                                )
                            });
                        if entry.native.is_some() {
                            static FIRST: std::sync::Once = std::sync::Once::new();
                            FIRST.call_once(|| {
                                eprintln!("Vetrune zero-copy: linear DMA-BUF -> Vulkan storage")
                            });
                        }
                        entry.native.is_some()
                    };
                    #[cfg(not(all(target_os = "linux", feature = "drm")))]
                    let imported = false;
                    if entry.caption != caption || entry.scale != scale {
                        entry.caption_pixels = caption
                            .as_ref()
                            .map(|c| c.pixels(scale))
                            .unwrap_or_default();
                    }
                    entry.pixels = if imported {
                        Arc::default()
                    } else {
                        render_cached(
                            renderer,
                            &parts,
                            scale,
                            size,
                            target,
                            &entry.caption_pixels,
                            patch,
                            &mut entry.pixels,
                        )?
                    };
                    entry.caption = caption;
                    self.next_revision = self.next_revision.wrapping_add(1).max(1);
                    entry.revision = self.next_revision;
                    entry.commits = commits;
                    entry.damage = patch.map(|rect| (previous_revision, rect));
                }
                entry.scale = scale;
                entry.logical_rect = [
                    location.x,
                    location.y - logical_header,
                    logical.size.w,
                    logical.size.h + logical_header,
                ];
                entry.x = position.x;
                entry.y = position.y - header;
                entry.width = geometry.size.w.max(0) as u32;
                entry.height = height as u32;
                entry.kind = kind;
            }
            if entry.revision == 0 {
                continue;
            }
            layers.push(wire::Layer {
                id,
                revision: entry.revision,
                x: entry.x,
                y: entry.y,
                width: entry.width,
                height: entry.height,
                kind: entry.kind,
                fullscreen: is_fullscreen(window),
                tooltip_rows: if state.is_dock_window(window) {
                    state.dock_tooltip_rows
                } else {
                    0
                },
                hidden: !visible,
                pixels: entry.pixels.clone(),
                damage: entry.damage,
                logical_rect: Some(entry.logical_rect),
                destination: None,
            });
        }
        // Render layer-shell trees separately from xdg windows. Keep panels
        // above the desktop wallpaper and below or above windows by role.
        use smithay::wayland::shell::wlr_layer::Layer;
        let mut bottom = usize::from(layers.first().is_some_and(|l| l.kind == 1));
        for panel in state.layers.mapped_layers() {
            let mut hash = DefaultHasher::new();
            "layer-shell".hash(&mut hash);
            panel.surface.wl_surface().hash(&mut hash);
            let id = hash.finish();
            let scale = panel.output.current_scale().fractional_scale();
            let size: Size<i32, Physical> = panel.geometry.size.to_physical_precise_round(scale);
            if size.is_empty()
                || size.w > 16384
                || size.h > 16384
                || i64::from(size.w) * i64::from(size.h) > 34_000_000
            {
                continue;
            }
            let parts: Vec<Surface> =
                panel
                    .surface
                    .render_elements(renderer, (0, 0).into(), scale.into(), 1.);
            if parts.is_empty() {
                continue;
            }
            let commits: Vec<_> = parts
                .iter()
                .map(|p| (p.id().clone(), p.current_commit(), p.geometry(scale.into())))
                .collect();
            let (width, height) = (size.w as u32, size.h as u32);
            let rect = panel.geometry;
            let logical_rect = [rect.loc.x, rect.loc.y, rect.size.w, rect.size.h];
            let (x, y): (i32, i32) = rect.loc.to_physical_precise_round(scale).into();
            if let Some(cached) = self.cache.get_mut(&id) {
                cached.damage = None;
            }
            let previous = self.cache.get(&id);
            let shape_changed =
                previous.is_none_or(|c| c.scale != scale || (c.width, c.height) != (width, height));
            let patch = (!shape_changed)
                .then(|| damage_region(&parts, &previous?.commits, scale, size, 0))
                .flatten()
                .zip(previous.map(|c| c.revision));
            if shape_changed || previous.is_none_or(|c| c.commits != commits) {
                let mut prior = self
                    .cache
                    .get_mut(&id)
                    .map(|c| std::mem::take(&mut c.pixels))
                    .unwrap_or_default();
                let pixels = render_cached(
                    renderer,
                    &parts,
                    scale,
                    size,
                    &mut None,
                    &[],
                    patch.map(|(rect, _)| rect),
                    &mut prior,
                )?;
                self.next_revision = self.next_revision.wrapping_add(1).max(1);
                self.cache.insert(
                    id,
                    Cached {
                        scale,
                        logical_rect,
                        caption_pixels: Vec::new(),
                        caption: None,
                        commits,
                        revision: self.next_revision,
                        x,
                        y,
                        width,
                        height,
                        kind: wire::PANEL,
                        pixels,
                        damage: patch.map(|(rect, base)| (base, rect)),
                        #[cfg(all(target_os = "linux", feature = "drm"))]
                        native: None,
                    },
                );
            }
            seen.insert(id);
            let c = &self.cache[&id];
            let layer = wire::Layer {
                id,
                x,
                y,
                width,
                height,
                logical_rect: Some(logical_rect),
                revision: c.revision,
                kind: wire::PANEL,
                pixels: c.pixels.clone(),
                damage: c.damage,
                ..Default::default()
            };
            if matches!(panel.layer, Layer::Background | Layer::Bottom) {
                layers.insert(bottom, layer);
                bottom += 1;
            } else {
                layers.push(layer);
            }
        }
        // Keep the root and Dock adjacent for damage tracking. An expanded
        // transparent panel contains menus that must composite above clients.
        if let Some(i) = layers.iter().position(|l| Some(l.id) == menubar) {
            let bar = layers.remove(i);
            let index = if bar.height as i32 > (32. * state.primary_scale()).round() as i32 + 1
                || state.panel_menu
            {
                layers.len()
            } else {
                layers
                    .iter()
                    .rposition(|l| l.kind == 1)
                    .map_or(0, |i| i + 1)
            };
            layers.insert(index, bar);
        }
        self.cache.retain(|id, _| seen.contains(id));
        let overlay = state
            .overlay
            .map(|r| [r.loc.x, r.loc.y, r.size.w, r.size.h]);
        Ok(wire::Frame {
            scale_milli: (state.primary_scale() * 1000.).round() as u32,
            width: size.w.max(0) as u32,
            height: size.h.max(0) as u32,
            overlay,
            flat_overlay: overlay.is_some() && state.flat_overlay,
            eco_glass: state.eco_glass(),
            fps_limit: state.power_hz,
            cursor: Default::default(),
            layers,
        })
    }
}

pub(super) fn wire_cursor(icon: smithay::input::pointer::CursorIcon) -> wire::CursorIcon {
    use smithay::input::pointer::CursorIcon::*;
    match icon {
        EwResize => wire::CursorIcon::EwResize,
        NsResize => wire::CursorIcon::NsResize,
        NwseResize => wire::CursorIcon::NwseResize,
        NeswResize => wire::CursorIcon::NeswResize,
        _ => wire::CursorIcon::Default,
    }
}

pub(crate) fn stable_id(window: &Window) -> u64 {
    let mut hasher = DefaultHasher::new();
    window.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn layer_kind(window: &Window) -> u8 {
    let Some(top) = window.toplevel() else {
        return 0;
    };
    with_states(top.wl_surface(), |states| {
        let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() else {
            return 0;
        };
        let Ok(attrs) = data.lock() else { return 0 };
        match attrs.app_id.as_deref().unwrap_or_default() {
            "vetrune-files" if attrs.title.as_deref() == Some("Trash") => 6,
            "vetrune-files" => 2,
            "vetrune-settings" | "vetrune-displays" => 3,
            "vetrune-apps" => 4,
            "vetrune-terminal" => 5,
            "vetrune-store" => 7,
            "vetrune-editor" => 8,
            "vetrune-calendar" => 9,
            "vetrune-notes" => 10,
            "vetrune-mail" => 11,
            _ => 0,
        }
    })
}

fn is_fullscreen(window: &Window) -> bool {
    window.toplevel().is_some_and(crate::control::is_fullscreen)
        || window
            .x11_surface()
            .is_some_and(|surface| surface.is_fullscreen())
}

// Maintain a complete pixel snapshot so a lagging output can reject a patch
// and still upload the newest version. Do not mutate a frame held by a worker.
fn render_cached(
    renderer: &mut GlesRenderer,
    parts: &[Surface],
    scale: f64,
    size: Size<i32, Physical>,
    target: &mut Option<GlesTexture>,
    caption: &[u8],
    patch: Option<[u32; 4]>,
    prior: &mut Arc<Vec<u8>>,
) -> Result<Arc<Vec<u8>>, GlesError> {
    let stride = size.w as usize * 4;
    let header = caption.len() / stride;
    if let Some([x, y, w, h]) = patch {
        if prior.len() == caption.len() + stride * size.h as usize
            && caption.len() % stride == 0
            && y as usize >= header
            && (y + h) as usize <= header + size.h as usize
            && x + w <= size.w as u32
            && ((w as i32) < size.w || (h as i32) < size.h)
        {
            let area = Rectangle::new(
                (x as i32, y as i32 - header as i32).into(),
                (w as i32, h as i32).into(),
            );
            let pixels = render_region(renderer, parts, scale, size, target, area)?;
            let mut result = std::mem::take(prior);
            let data = Arc::make_mut(&mut result);
            for (row, line) in pixels.chunks_exact(w as usize * 4).enumerate() {
                let start = (y as usize + row) * stride + x as usize * 4;
                data[start..start + line.len()].copy_from_slice(line);
            }
            return Ok(result);
        }
    }
    let mut pixels = render_window(renderer, parts, scale, size, target)?;
    if !caption.is_empty() {
        let mut framed = Vec::with_capacity(caption.len() + pixels.len());
        framed.extend_from_slice(caption);
        framed.append(&mut pixels);
        pixels = framed;
    }
    Ok(Arc::new(pixels))
}

fn render_window(
    renderer: &mut GlesRenderer,
    parts: &[Surface],
    scale: f64,
    size: Size<i32, Physical>,
    target: &mut Option<GlesTexture>,
) -> Result<Vec<u8>, GlesError> {
    render_region(
        renderer,
        parts,
        scale,
        size,
        target,
        Rectangle::from_size(size),
    )
}

fn render_region(
    renderer: &mut GlesRenderer,
    parts: &[Surface],
    scale: f64,
    size: Size<i32, Physical>,
    target: &mut Option<GlesTexture>,
    area: Rectangle<i32, Physical>,
) -> Result<Vec<u8>, GlesError> {
    let dimensions = Size::<i32, BufferCoord>::new(size.w, size.h);
    if target.as_ref().map(Texture::size) != Some(dimensions) {
        *target = Some(renderer.create_buffer(Fourcc::Abgr8888, dimensions)?);
    }
    let mut framebuffer = renderer.bind(target.as_mut().unwrap())?;
    let mut frame = renderer.render(&mut framebuffer, size, smithay::utils::Transform::Normal)?;
    frame.clear([0.0, 0.0, 0.0, 0.0].into(), &[area])?;
    for part in parts.iter().rev() {
        let geometry = part.geometry(scale.into());
        let dst = Rectangle::new(geometry.loc, geometry.size);
        if let Some(mut local) = dst.intersection(area) {
            local.loc -= dst.loc;
            part.draw(&mut frame, part.src(), dst, &[local], &[])?;
        }
    }
    let _ = frame.finish()?;
    let started = crate::readback::Path::Layer.start();
    let mapping = renderer.copy_framebuffer(
        &framebuffer,
        Rectangle::<i32, BufferCoord>::new(
            (area.loc.x, area.loc.y).into(),
            (area.size.w, area.size.h).into(),
        ),
        Fourcc::Abgr8888,
    )?;
    // Smithay maps the top of this offscreen target to the first readback
    // row for Transform::Normal. A second flip would invert the desktop.
    let pixels = renderer.map_texture(&mapping)?.to_vec();
    crate::readback::Path::Layer.finish(started, pixels.len() as u64);
    Ok(pixels)
}
