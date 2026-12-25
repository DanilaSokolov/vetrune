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
    utils::{Buffer as BufferCoord, Physical, Point, Rectangle, Scale, Size},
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
    #[cfg(all(target_os = "linux", feature = "drm"))]
    native: Option<Arc<crate::native::import::Imported>>,
}

#[derive(Default)]
pub struct Exporter {
    cache: HashMap<u64, Cached>,
    next_revision: u64,
    dock_target: Option<GlesTexture>,
    menubar_target: Option<GlesTexture>,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    pub(crate) device: Option<wgpu::Device>,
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
    let geometry = window.geometry();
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
    let scale: Scale<f64> = 1.0.into();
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
        .map(|part| (part.id().clone(), part.current_commit(), part.geometry(1.0.into())))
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
    let rgba = render_window(renderer, &parts, size, &mut None)?;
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
        let mut layers = Vec::with_capacity(state.space.elements().len());
        let mut seen = HashSet::new();
        let mut menubar = None;
        for window in state.stacked_windows() {
            let id = stable_id(window);
            seen.insert(id);
            let Some(location) = state.space.element_location(window) else {
                continue;
            };
            let geometry = window.geometry();
            let shell = state.is_shell_window(window);
            let visible = shell || state.is_visible_window(window);
            let panel = state.is_menubar_window(window);
            let kind = if panel {
                menubar = Some(id);
                wire::PANEL
            } else if shell { 1 } else { layer_kind(window) };
            let entry = self.cache.entry(id).or_insert_with(|| Cached {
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
                #[cfg(all(target_os = "linux", feature = "drm"))]
                native: None,
            });
            if visible && !geometry.size.is_empty() {
                let caption = if shell { None } else { state.caption(window) };
                let header = if caption.is_some() {
                    crate::decoration::HEIGHT
                } else {
                    0
                };
                let height = geometry.size.h + header;
                let offset = (-geometry.loc.x, -geometry.loc.y).into();
                let parts: Vec<Surface> = window.render_elements(renderer, offset, 1.0.into(), 1.0);
                if parts.is_empty() {
                    continue;
                }
                let commits: Vec<_> = parts
                    .iter()
                    .map(|p| (p.id().clone(), p.current_commit(), p.geometry(1.0.into())))
                    .collect();
                if entry.commits != commits
                    || entry.width != geometry.size.w as u32
                    || entry.height != height as u32
                    || entry.caption != caption
                    || entry.revision == 0
                {
                    let size = Size::new(geometry.size.w.max(1), geometry.size.h.max(1));
                    // Retain only the frequently updated strip.
                    let mut transient = None;
                    let target = if state.is_dock_window(window) {
                        &mut self.dock_target
                    } else if panel && size.h <= state.points(32) + 1 {
                        &mut self.menubar_target
                    } else {
                        &mut transient
                    };
                    #[cfg(all(target_os = "linux", feature = "drm"))]
                    let imported = {
                        entry.native = self.device.as_ref().and_then(|device| {
                            use smithay::backend::renderer::element::UnderlyingStorage;
                            let [part] = parts.as_slice() else {
                                return None;
                            };
                            if header != 0
                                || part.alpha() != 1.0
                                || part.transform() != smithay::utils::Transform::Normal
                                || part.geometry(1.0.into()) != Rectangle::from_size(size)
                                || part.src()
                                    != Rectangle::from_size((size.w as f64, size.h as f64).into())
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
                            .map(Arc::new)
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
                    let mut pixels = if imported {
                        Vec::new()
                    } else {
                        render_window(renderer, &parts, size, target)?
                    };
                    if entry.caption != caption {
                        entry.caption_pixels =
                            caption.as_ref().map(|c| c.pixels()).unwrap_or_default();
                    }
                    if !entry.caption_pixels.is_empty() {
                        let mut framed =
                            Vec::with_capacity(entry.caption_pixels.len() + pixels.len());
                        framed.extend_from_slice(&entry.caption_pixels);
                        framed.append(&mut pixels);
                        pixels = framed;
                    }
                    entry.caption = caption;
                    self.next_revision = self.next_revision.wrapping_add(1).max(1);
                    entry.revision = self.next_revision;
                    entry.pixels = Arc::new(pixels);
                    entry.commits = commits;
                }
                entry.x = location.x;
                entry.y = location.y - header;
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
                damage: None,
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
            let size: Size<i32, Physical> = (panel.geometry.size.w, panel.geometry.size.h).into();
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
                    .render_elements(renderer, (0, 0).into(), 1.0.into(), 1.);
            if parts.is_empty() {
                continue;
            }
            let commits: Vec<_> = parts
                .iter()
                .map(|p| (p.id().clone(), p.current_commit(), p.geometry(1.0.into())))
                .collect();
            let (width, height) = (size.w as u32, size.h as u32);
            let (x, y) = (panel.geometry.loc.x, panel.geometry.loc.y);
            if self
                .cache
                .get(&id)
                .is_none_or(|c| c.commits != commits || (c.width, c.height) != (width, height))
            {
                let pixels = Arc::new(render_window(renderer, &parts, size, &mut None)?);
                self.next_revision = self.next_revision.wrapping_add(1).max(1);
                self.cache.insert(
                    id,
                    Cached {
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
                revision: c.revision,
                kind: wire::PANEL,
                pixels: c.pixels.clone(),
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
            let index = if bar.height as i32 > state.points(32) + 1 || state.panel_menu {
                layers.len()
            } else {
                layers.iter().rposition(|l| l.kind == 1).map_or(0, |i| i + 1)
            };
            layers.insert(index, bar);
        }
        self.cache.retain(|id, _| seen.contains(id));
        let overlay = state
            .overlay
            .map(|r| [r.loc.x, r.loc.y, r.size.w, r.size.h]);
        Ok(wire::Frame {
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

fn stable_id(window: &Window) -> u64 {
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
            "vetrune-settings" => 3,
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
    window
        .toplevel()
        .is_some_and(crate::control::is_fullscreen)
        || window
            .x11_surface()
            .is_some_and(|surface| surface.is_fullscreen())
}

fn render_window(
    renderer: &mut GlesRenderer,
    parts: &[Surface],
    size: Size<i32, Physical>,
    target: &mut Option<GlesTexture>,
) -> Result<Vec<u8>, GlesError> {
    let dimensions = Size::<i32, BufferCoord>::new(size.w, size.h);
    if target.as_ref().map(Texture::size) != Some(dimensions) {
        *target = Some(renderer.create_buffer(Fourcc::Abgr8888, dimensions)?);
    }
    let mut framebuffer = renderer.bind(target.as_mut().unwrap())?;
    let mut frame = renderer.render(&mut framebuffer, size, smithay::utils::Transform::Normal)?;
    frame.clear([0.0, 0.0, 0.0, 0.0].into(), &[Rectangle::from_size(size)])?;
    for part in parts.iter().rev() {
        let geometry = part.geometry(1.0.into());
        let dst = Rectangle::new(geometry.loc, geometry.size);
        if !dst.size.is_empty() {
            part.draw(
                &mut frame,
                part.src(),
                dst,
                &[Rectangle::from_size(dst.size)],
                &[],
            )?;
        }
    }
    let _ = frame.finish()?;
    let mapping = renderer.copy_framebuffer(
        &framebuffer,
        Rectangle::<i32, BufferCoord>::from_size((size.w, size.h).into()),
        Fourcc::Abgr8888,
    )?;
    // Smithay maps the top of this offscreen target to the first readback
    // row for Transform::Normal. A second flip would invert the desktop.
    Ok(renderer.map_texture(&mapping)?.to_vec())
}
