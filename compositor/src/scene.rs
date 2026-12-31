use crate::Smallvil;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                surface::{WaylandSurfaceRenderElement, WaylandSurfaceTexture},
                AsRenderElements, Element, Id, RenderElement,
            },
            gles::{
                ffi, GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTarget,
                GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType,
            },
            Bind, Frame, ImportMem, Offscreen, Renderer, Texture,
        },
    },
    desktop::{PopupManager, Window},
    utils::{Buffer as BufferCoord, Logical, Physical, Rectangle, Scale, Size, Transform},
    wayland::{
        compositor::{get_children, with_states},
        shell::{wlr_layer::Layer as WlrLayer, xdg::XdgToplevelSurfaceData},
    },
};
use std::time::Instant;
type Rect = Rectangle<i32, Physical>;
type Surface = WaylandSurfaceRenderElement<GlesRenderer>;
struct Material {
    shade: GlesPixelProgram,
    tint: GlesPixelProgram,
    solid_clip: GlesPixelProgram,
    clip: GlesTexProgram,
    lens: GlesTexProgram,
    scratch: Option<GlesTexture>,
    shadows: bool,
    screen: Size<i32, Physical>,
    scale: f64,
}
impl Material {
    fn new(renderer: &mut GlesRenderer, screen: Size<i32, Physical>) -> Result<Self, GlesError> {
        let radius = || UniformName::new("radius", UniformType::_1f);
        let shade = renderer.compile_custom_pixel_shader(
            include_str!("shadow.frag"),
            &[radius(), UniformName::new("output_scale", UniformType::_1f)],
        )?;
        let tint = renderer.compile_custom_pixel_shader(include_str!("tint.frag"), &[radius()])?;
        let solid_clip = renderer.compile_custom_pixel_shader(
            include_str!("window_solid.frag"),
            &[
                UniformName::new("clip_origin", UniformType::_2f),
                UniformName::new("clip_extent", UniformType::_2f),
                UniformName::new("viewport", UniformType::_2f),
                radius(),
                UniformName::new("color", UniformType::_4f),
            ],
        )?;
        let clip = renderer.compile_custom_texture_shader(
            include_str!("window.frag"),
            &[
                UniformName::new("clip_origin", UniformType::_2f),
                UniformName::new("clip_extent", UniformType::_2f),
                UniformName::new("viewport", UniformType::_2f),
                radius(),
            ],
        )?;
        let lens = renderer.compile_custom_texture_shader(
            include_str!("glass.frag"),
            &[
                radius(),
                UniformName::new("extent", UniformType::_2f),
                UniformName::new("viewport", UniformType::_2f),
            ],
        )?;

        Ok(Self {
            shade,
            tint,
            solid_clip,
            clip,
            lens,
            scratch: None,
            shadows: true,
            screen,
            scale: 1.0,
        })
    }
    fn shadow(
        &self,
        f: &mut GlesFrame<'_, '_>,
        r: Rect,
        radius: f32,
        alpha: f32,
    ) -> Result<(), GlesError> {
        if !self.shadows {
            return Ok(());
        }
        let margin = (62. * self.scale).round() as i32;
        let dst = Rect::new(
            (r.loc.x - margin, r.loc.y - margin).into(),
            (r.size.w + margin * 2, r.size.h + margin * 2).into(),
        );
        let size = (dst.size.w, dst.size.h).into();
        f.render_pixel_shader_to(
            &self.shade,
            Rectangle::from_size(size).to_f64(),
            dst,
            size,
            None,
            alpha,
            &[
                Uniform::new("radius", radius),
                Uniform::new("output_scale", self.scale as f32),
            ],
        )
    }
    fn glass(&self, f: &mut GlesFrame<'_, '_>, r: Rect, radius: f32) -> Result<(), GlesError> {
        let Some(scratch) = &self.scratch else {
            let size = (r.size.w, r.size.h).into();
            return f.render_pixel_shader_to(
                &self.tint,
                Rectangle::from_size(size).to_f64(),
                r,
                size,
                None,
                1.,
                &[Uniform::new("radius", radius)],
            );
        };
        let (w, h) = (self.screen.w, self.screen.h);
        let x = (r.loc.x - 48).max(0);
        let y = (h - r.loc.y - r.size.h - 48).max(0);
        let cw = (r.loc.x + r.size.w + 48).min(w) - x;
        let ch = (h - r.loc.y + 48).min(h) - y;
        if cw <= 0 || ch <= 0 {
            return Ok(());
        }
        // Both rectangles are clipped to the same framebuffer size. Only the current
        // texture binding is changed and restored, leaving Smithay's GL state intact.
        f.with_context(|gl| unsafe {
            let mut old = 0;
            gl.GetIntegerv(ffi::TEXTURE_BINDING_2D, &mut old);
            gl.BindTexture(ffi::TEXTURE_2D, scratch.tex_id());
            gl.CopyTexSubImage2D(ffi::TEXTURE_2D, 0, x, y, x, y, cw, ch);
            gl.BindTexture(ffi::TEXTURE_2D, old as u32);
        })?;
        f.render_texture_from_to(
            scratch,
            Rectangle::from_size((w as f64, h as f64).into()),
            r,
            &[Rectangle::from_size(r.size)],
            &[],
            Transform::Normal,
            1.,
            Some(&self.lens),
            &[
                Uniform::new("radius", radius),
                Uniform::new("viewport", (w as f32, h as f32)),
                Uniform::new("extent", (r.size.w as f32, r.size.h as f32)),
            ],
        )
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Appear,
    Hide,
    Restore,
    Close,
    Resize,
    Idle,
}
struct Layer {
    window: Window,
    caption: Option<(crate::decoration::Caption, GlesTexture)>,
    caption_scale_milli: u32,
    parts: Vec<Surface>,
    bounds: Rect,
    from: Rect,
    mode: Motion,
    since: Instant,
    app: String,
    desktop: bool,
    // The dock is a shell surface, but it must be composited between the
    // wallpaper shell and client windows. Keeping this separate from
    // `desktop` also prevents window shadows/glass from being applied to it.
    dock: bool,
    hidden: bool,
    popup_ids: Vec<Id>,
}

struct ExternalLayer {
    surface: smithay::desktop::LayerSurface,
    parts: Vec<Surface>,
    bounds: Rect,
    layer: WlrLayer,
}
impl Layer {
    fn start(&mut self, mode: Motion) {
        self.mode = mode;
        self.since = Instant::now();
    }
    fn draw(
        &mut self,
        f: &mut GlesFrame<'_, '_>,
        material: &Material,
        active: bool,
    ) -> Result<(), GlesError> {
        let r = self.bounds;
        let scale = material.scale as f32;
        let duration = match self.mode {
            Motion::Hide | Motion::Restore => 0.43,
            Motion::Close => 0.17,
            _ => 0.26,
        };
        let t = (self.since.elapsed().as_secs_f32() / duration).min(1.);
        let smooth = |x: f32| x * x * (3. - 2. * x);
        let mut dest = r;
        let mut genie = 0.;
        let mut strength = 1.;
        match self.mode {
            Motion::Appear | Motion::Close => {
                let amount = if self.mode == Motion::Appear {
                    (1. - t).powi(3) * (5. * t).cos()
                } else {
                    smooth(t)
                };
                let dx = (r.size.w as f32 * 0.046 * amount) as i32;
                let dy = (r.size.h as f32 * 0.046 * amount) as i32;
                dest.loc.x += dx;
                dest.loc.y += dy + (amount * 16. * scale) as i32;
                dest.size.w -= 2 * dx;
                dest.size.h -= 2 * dy;
                strength = 1. - amount.max(0.);
            }
            Motion::Resize => {
                let k = smooth(t);
                let mix = |a: i32, b: i32| (a as f32 + (b - a) as f32 * k).round() as i32;
                dest = Rect::new(
                    (mix(self.from.loc.x, r.loc.x), mix(self.from.loc.y, r.loc.y)).into(),
                    (
                        mix(self.from.size.w, r.size.w),
                        mix(self.from.size.h, r.size.h),
                    )
                        .into(),
                );
            }
            Motion::Restore | Motion::Hide => {
                genie = if self.mode == Motion::Hide { t } else { 1. - t };
                strength = 1. - genie;
            }
            Motion::Idle => {}
        }
        if t >= 1. && self.mode != Motion::Close {
            self.mode = Motion::Idle;
        }
        if self.hidden && self.mode == Motion::Idle {
            return Ok(());
        }
        let sx = dest.size.w as f32 / r.size.w.max(1) as f32;
        let sy = dest.size.h as f32 / r.size.h.max(1) as f32;
        let fullscreen = crate::control::is_fullscreen_window(&self.window);
        let client_window = !self.desktop && !self.dock && !fullscreen && genie < 0.01;
        let base_radius = if self.app.starts_with("vetrune-") {
            crate::display::WINDOW_RADIUS * scale
        } else {
            18. * scale
        };
        let radius = base_radius * sx;
        if client_window {
            material.shadow(f, dest, radius, strength * if active { 1. } else { 0.63 })?;
            if self.app == "vetrune-apps" {
                material.glass(f, dest, 26. * sx * scale)?;
            } else if self.app == "vetrune-terminal" {
                // Extend the lens under the solid pane to hide its lower corners.
                let mut header = dest;
                let height = crate::display::TERMINAL_HEADER + crate::display::WINDOW_RADIUS;
                header.size.h = header.size.h.min((height * sy * scale).ceil() as i32);
                material.glass(f, header, radius)?;
            }
        }
        if let Some((_caption, texture)) = &self.caption {
            let h = (crate::decoration::HEIGHT as f64 * material.scale)
                .round()
                .max(1.) as i32;
            let dst = Rect::new(
                dest.loc,
                (dest.size.w, (h as f32 * sy).round() as i32).into(),
            );
            if !dst.size.is_empty() && genie < 0.98 {
                f.render_texture_from_to(
                    texture,
                    Rectangle::from_size((r.size.w as f64, h as f64).into()),
                    dst,
                    &[Rectangle::from_size(dst.size)],
                    &[],
                    Transform::Normal,
                    strength.clamp(0., 1.),
                    None,
                    &[],
                )?;
            }
        }
        let clip = || {
            vec![
                Uniform::new("clip_origin", (dest.loc.x as f32, dest.loc.y as f32)),
                Uniform::new("clip_extent", (dest.size.w as f32, dest.size.h as f32)),
                Uniform::new(
                    "viewport",
                    (material.screen.w as f32, material.screen.h as f32),
                ),
                Uniform::new("radius", radius),
            ]
        };
        let mut clipping = false;
        let parts_result = (|| {
            for part in self.parts.iter().rev() {
                let should_clip =
                    client_window && !self.popup_ids.iter().any(|popup_id| popup_id == part.id());
                if should_clip != clipping {
                    if should_clip {
                        f.override_default_tex_program(material.clip.clone(), clip());
                    } else {
                        f.clear_tex_program_override();
                    }
                    clipping = should_clip;
                }
                let g = part.geometry(Scale::from(material.scale));
                let dst = Rect::new(
                    (
                        dest.loc.x + ((g.loc.x - r.loc.x) as f32 * sx) as i32,
                        dest.loc.y + ((g.loc.y - r.loc.y) as f32 * sy) as i32,
                    )
                        .into(),
                    ((g.size.w as f32 * sx) as i32, (g.size.h as f32 * sy) as i32).into(),
                );
                if dst.size.is_empty() {
                    continue;
                }
                if should_clip {
                    let color = match part.texture() {
                        WaylandSurfaceTexture::SolidColor(color) => Some(color.components()),
                        WaylandSurfaceTexture::Texture(_) => None,
                    };
                    if let Some(color) = color {
                        let size = (dst.size.w, dst.size.h).into();
                        f.render_pixel_shader_to(
                            &material.solid_clip,
                            Rectangle::from_size(size).to_f64(),
                            dst,
                            size,
                            None,
                            part.alpha(),
                            &[
                                Uniform::new("clip_origin", (dest.loc.x as f32, dest.loc.y as f32)),
                                Uniform::new(
                                    "clip_extent",
                                    (dest.size.w as f32, dest.size.h as f32),
                                ),
                                Uniform::new(
                                    "viewport",
                                    (material.screen.w as f32, material.screen.h as f32),
                                ),
                                Uniform::new("radius", radius),
                                Uniform::new("color", color),
                            ],
                        )?;
                        continue;
                    }
                }
                if genie <= 0.001 {
                    part.draw(f, part.src(), dst, &[Rectangle::from_size(dst.size)], &[])?;
                    continue;
                }
                let kind = crate::export::layer_kind(&self.window);
                let dock = material.screen.w as f32 / 2. + scale * crate::wire::dock_offset(kind);
                let source = part.src();
                let n = dst.size.h.clamp(72, 360);
                let y_at = |v: f32| {
                    let y = dst.loc.y as f32 + dst.size.h as f32 * v;
                    let k = smooth(((genie - 0.2 + 0.2 * v) / 0.8).clamp(0., 1.));
                    (y + (material.screen.h as f32 + (v * 18. - 60.) * scale - y) * k).round()
                        as i32
                };
                for j in 0..n {
                    let a = j as f32 / n as f32;
                    let b = (j + 1) as f32 / n as f32;
                    let y0 = y_at(a);
                    let y1 = y_at(b);
                    if y1 <= y0 {
                        continue;
                    }
                    let k = smooth((genie * (1. + 1.5 * a * a)).min(1.));
                    let x = (dst.loc.x as f32 * (1. - k) + (dock - 12.) * k) as i32;
                    let w = (dst.size.w as f32 * (1. - k) + 24. * k) as i32;
                    let strip = Rect::new((x, y0).into(), (w, y1 - y0).into());
                    let mut crop = source;
                    crop.loc.y += source.size.h * a as f64;
                    crop.size.h = source.size.h / n as f64;
                    part.draw(f, crop, strip, &[Rectangle::from_size(strip.size)], &[])?;
                }
            }
            Ok::<(), GlesError>(())
        })();
        if clipping {
            f.clear_tex_program_override();
        }
        parts_result
    }
}
pub struct Scene {
    material: Material,
    layers: Vec<Layer>,
    external: Vec<ExternalLayer>,
    // Cache the stable desktop including shadows and glass, excluding the Dock.
    cache: Option<GlesTexture>,
    cache_dirty: bool,
    dock_frames: usize,
    dirty: bool,
    tooltip_rows: u16,
    overlay: Option<Rect>,
    flat_overlay: bool,
    scale: f64,
}
impl Scene {
    pub fn new(r: &mut GlesRenderer, size: Size<i32, Physical>) -> Result<Self, GlesError> {
        Ok(Self {
            material: Material::new(r, size)?,
            layers: vec![],
            external: vec![],
            cache: None,
            cache_dirty: true,
            dock_frames: 0,
            dirty: true,
            tooltip_rows: 0,
            overlay: None,
            flat_overlay: false,
            scale: 0.0,
        })
    }
    pub fn animating(&self) -> bool {
        self.layers.iter().any(|layer| layer.mode != Motion::Idle)
    }

    pub fn render(
        &mut self,
        state: &Smallvil,
        r: &mut GlesRenderer,
        target: &mut GlesTarget<'_>,
        buffer_age: usize,
        size: Size<i32, Physical>,
    ) -> Result<Option<Rect>, GlesError> {
        if size != self.material.screen {
            self.material = Material::new(r, size)?;
            self.cache = None;
            self.cache_dirty = true;
            self.dirty = true;
        }
        // Wayland geometry is logical. Winit has one output, so all layers
        // in this scene share the primary fractional scale.
        let display_scale = state.primary_scale().max(0.25);
        self.material.scale = display_scale;
        let scale_changed = self.scale != display_scale;
        if scale_changed {
            self.scale = display_scale;
            self.cache_dirty = true;
            self.dirty = true;
        }
        let shadows = state.power_hz != 30;
        if self.material.shadows != shadows {
            self.material.shadows = shadows;
            self.cache_dirty = true;
            self.dirty = true;
        }
        if self.material.scratch.is_none() != state.eco_glass() {
            self.material.scratch = if state.eco_glass() {
                None
            } else {
                Some(r.import_memory(
                    &vec![0; (size.w * size.h * 4) as usize],
                    Fourcc::Abgr8888,
                    (size.w, size.h).into(),
                    false,
                )?)
            };
            self.cache_dirty = true;
            self.dirty = true;
        }
        let mut old = std::mem::take(&mut self.layers);
        if scale_changed {
            // Render elements retain physical offsets from their creation
            // scale. Force their reconstruction even when the top-level
            // surface stayed at the origin and its geometry looks unchanged.
            for layer in &mut old {
                layer.parts.clear();
                layer.caption = None;
                layer.caption_scale_milli = 0;
            }
        }
        for win in state.stacked_windows() {
            let mut popup_ids = Vec::new();
            if let Some(top) = win.toplevel() {
                for (popup, _) in PopupManager::popups_for_surface(top.wl_surface()) {
                    collect_surface_tree_ids(popup.wl_surface(), &mut popup_ids);
                }
            }
            let dock = state.is_dock_window(win);
            // `is_shell_window` intentionally covers both shell surfaces.
            // The main shell remains the desktop layer; the dock is kept as a
            // distinct layer so it can be inserted below application clients.
            let desk = state.is_shell_window(win) && !dock;
            let Some(loc) = state.space.element_location(win) else {
                // A window can be destroyed by an XWayland callback between
                // collecting Space elements and rebuilding the scene.  It is
                // safe to drop it from this frame; the next callback will
                // rebuild the layer list.
                continue;
            };
            let geometry = win.geometry();
            let output_scale = Scale::from(display_scale);
            // Workspace switching keeps the element in Space so its client
            // remains alive, but it must not enter the render scene or input
            // hit-testing while another workspace is active.
            let hidden =
                loc.x == -20000 || (!state.is_visible_window(win) && !state.is_shell_window(win));
            let offset = (loc - geometry.loc).to_physical_precise_round(output_scale);
            // Hide decorations while waiting for the fullscreen configure ACK.
            // The committed buffer still determines the drawable bounds.
            let header = if desk || dock || state.fullscreen_restore.contains_key(win) {
                0
            } else {
                crate::decoration::height(win)
            };
            let logical_bounds = Rectangle::<i32, Logical>::new(
                (loc.x, loc.y - header).into(),
                (geometry.size.w, geometry.size.h + header).into(),
            );
            let bounds = logical_bounds.to_physical_precise_round(output_scale);
            let idx = old.iter().position(|l| &l.window == win);
            if idx.is_some_and(|i| i != 0) {
                self.dirty = true;
                self.cache_dirty = true;
            }
            let mut layer = if let Some(i) = idx {
                old.remove(i)
            } else {
                if bounds.size.is_empty() || hidden {
                    continue;
                }
                let app = if let Some(top) = win.toplevel() {
                    with_states(top.wl_surface(), |s| {
                        s.data_map
                            .get::<XdgToplevelSurfaceData>()
                            .and_then(|data| data.lock().ok())
                            .and_then(|data| data.app_id.clone())
                            .unwrap_or_default()
                    })
                } else {
                    // X11 clients have no xdg app_id.  The class is stable
                    // enough for the generic visual policy and, importantly,
                    // avoids treating an absent xdg role as a fatal error.
                    win.x11_surface()
                        .map(|surface| surface.class())
                        .unwrap_or_default()
                };
                self.dirty = true;
                if !dock {
                    self.cache_dirty = true;
                }
                Layer {
                    window: win.clone(),
                    caption: None,
                    caption_scale_milli: 0,
                    parts: Vec::new(),
                    bounds,
                    from: bounds,
                    mode: if desk || dock {
                        Motion::Idle
                    } else {
                        Motion::Appear
                    },
                    since: Instant::now(),
                    app,
                    desktop: desk,
                    dock,
                    hidden: false,
                    popup_ids: popup_ids.clone(),
                }
            };
            if layer.popup_ids != popup_ids {
                layer.popup_ids = popup_ids;
                self.dirty = true;
                if !layer.dock {
                    self.cache_dirty = true;
                }
            }
            if hidden != layer.hidden {
                layer.hidden = hidden;
                layer.start(if hidden {
                    Motion::Hide
                } else {
                    Motion::Restore
                });
                if !layer.dock {
                    self.cache_dirty = true;
                }
            }
            if !hidden && !bounds.size.is_empty() {
                let caption = if header > 0 { state.caption(win) } else { None };
                let caption_scale_milli = (display_scale * 1000.).round() as u32;
                if layer.caption.as_ref().map(|(caption, _)| caption) != caption.as_ref()
                    || layer.caption_scale_milli != caption_scale_milli
                {
                    self.dirty = true;
                    if !layer.dock {
                        self.cache_dirty = true;
                    }
                    layer.caption = if let Some(info) = caption {
                        let texture = r.import_memory(
                            &info.pixels(display_scale),
                            Fourcc::Abgr8888,
                            (
                                bounds.size.w,
                                (header as f64 * display_scale).round() as i32,
                            )
                                .into(),
                            false,
                        )?;
                        Some((info, texture))
                    } else {
                        None
                    };
                    layer.caption_scale_milli = caption_scale_milli;
                }
                if layer.bounds != bounds {
                    self.dirty = true;
                    self.cache_dirty = true;
                    if !layer.dock
                        && !layer.desktop
                        && layer.bounds.size != bounds.size
                        && (bounds.size.w == size.w || layer.bounds.size.w == size.w)
                    {
                        layer.from = layer.bounds;
                        layer.start(Motion::Resize);
                    }
                    layer.bounds = bounds;
                }
                let parts: Vec<Surface> = win.render_elements(r, offset, output_scale, 1.);
                if parts.len() != layer.parts.len()
                    || parts.iter().zip(&layer.parts).any(|(a, b)| {
                        a.id() != b.id()
                            || a.current_commit() != b.current_commit()
                            || a.geometry(output_scale) != b.geometry(output_scale)
                    })
                {
                    self.dirty = true;
                    if !layer.dock {
                        self.cache_dirty = true;
                    }
                }
                if !parts.is_empty() {
                    layer.parts = parts;
                }
            }
            self.layers.push(layer);
        }
        if let Some(index) = self.layers.iter().position(|l| {
            state.is_menubar_window(&l.window)
                && (state.panel_menu
                    || l.bounds.size.h
                        > (state.points(32) as f64 * display_scale).round() as i32 + 1)
        }) {
            let panel = self.layers.remove(index);
            self.layers.push(panel);
        }
        let mut old_external = std::mem::take(&mut self.external);
        let mut external = Vec::new();
        let layer_scale = Scale::from(display_scale);
        if scale_changed {
            old_external.clear();
        }
        for info in state.layers.mapped_layers() {
            let bounds = Rect::new(
                info.geometry.loc.to_physical_precise_round(layer_scale),
                info.geometry.size.to_physical_precise_round(layer_scale),
            );
            if bounds.size.is_empty() {
                continue;
            }
            let parts: Vec<Surface> = info
                .surface
                .render_elements(r, bounds.loc, layer_scale, 1.0);
            if parts.is_empty() {
                continue;
            }
            let changed = old_external
                .iter()
                .find(|old| old.surface.wl_surface() == info.surface.wl_surface())
                .map_or(true, |old| {
                    old.bounds != bounds
                        || old.layer != info.layer
                        || old.parts.len() != parts.len()
                        || old.parts.iter().zip(&parts).any(|(a, b)| {
                            a.id() != b.id()
                                || a.current_commit() != b.current_commit()
                                || a.geometry(layer_scale) != b.geometry(layer_scale)
                        })
                });
            if changed {
                self.dirty = true;
                self.cache_dirty = true;
            }
            external.push(ExternalLayer {
                surface: info.surface,
                parts,
                bounds,
                layer: info.layer,
            });
        }
        if old_external.len() != external.len() {
            self.dirty = true;
            self.cache_dirty = true;
        }
        self.external = external;
        for mut l in old {
            if l.hidden || l.desktop || l.dock {
                self.dirty = true;
                if !l.dock {
                    self.cache_dirty = true;
                }
                continue;
            }
            self.cache_dirty = true;
            if l.mode != Motion::Close {
                l.start(Motion::Close);
            }
            if l.since.elapsed().as_millis() < 170 {
                self.layers.push(l);
            } else {
                self.dirty = true;
            }
        }
        // A client animation changes the cached composition on every frame.
        // Dock-only motion deliberately leaves the cache intact.
        if self
            .layers
            .iter()
            .any(|l| !l.dock && l.mode != Motion::Idle)
        {
            self.cache_dirty = true;
            self.dirty = true;
        }
        if self.tooltip_rows != state.dock_tooltip_rows {
            self.tooltip_rows = state.dock_tooltip_rows;
            self.dirty = true;
        }
        if self.overlay != state.overlay || self.flat_overlay != state.flat_overlay {
            self.cache_dirty = true;
            self.flat_overlay = state.flat_overlay;
            self.dirty = true;
            self.overlay = state.overlay;
        }
        if !state.force_redraw && !self.dirty && !self.animating() {
            return Ok(None);
        }

        let full = Rect::from_size(size);
        let dock_bounds = self
            .layers
            .iter()
            .find(|l| l.dock && !l.hidden)
            .and_then(|l| l.bounds.intersection(full));
        let overlap_margin = (64. * display_scale).round() as i32;
        // The strip already includes the wave, tooltip and all Dock shadows.
        // Keep normal stacking if a client (including its shadow or a popup)
        // can cover the strip. Do not cache in-flight genie/resize animations.
        let cacheable = self.external.is_empty()
            && self.overlay.is_none()
            && !self.animating()
            && dock_bounds.is_some_and(|dock| {
                self.layers
                    .iter()
                    .filter(|l| !l.dock && !l.desktop && !l.hidden)
                    .all(|l| {
                        !expand_rect(l.bounds, overlap_margin).overlaps(dock)
                            && l.parts
                                .iter()
                                .all(|p| !p.geometry(layer_scale).overlaps(dock))
                    })
            });
        if !cacheable {
            self.cache_dirty = true;
            self.dock_frames = 0;
            let mut f = r.render(target, size, Transform::Flipped180)?;
            f.clear([0.04, 0.09, 0.19, 1.].into(), &[Rectangle::from_size(size)])?;
            let mut lower = !self.layers.iter().any(|l| l.desktop && !l.hidden);
            if lower {
                draw_external(&mut f, &self.external, false, layer_scale)?;
            }
            let active = self
                .layers
                .iter()
                .rposition(|l| !l.hidden && !l.dock && !l.desktop);
            let mut tooltip = None;
            for (i, l) in self.layers.iter_mut().enumerate() {
                let cut = i32::from(self.tooltip_rows);
                if l.dock && !l.hidden && cut > 0 && cut < l.bounds.size.h {
                    let y = l.bounds.loc.y + cut;
                    draw_dock_band(&mut f, l, y, l.bounds.loc.y + l.bounds.size.h, layer_scale)?;
                    tooltip = Some((i, y));
                } else {
                    l.draw(&mut f, &self.material, Some(i) == active)?;
                    if l.desktop && !l.hidden && !lower {
                        draw_external(&mut f, &self.external, false, layer_scale)?;
                        lower = true;
                    }
                }
            }
            if let Some((i, y)) = tooltip {
                let dock = &self.layers[i];
                draw_dock_band(&mut f, dock, dock.bounds.loc.y, y, layer_scale)?;
            }
            draw_external(&mut f, &self.external, true, layer_scale)?;
            if let Some(rect) = self.overlay {
                if let Some(shell) = self.layers.iter().find(|l| l.desktop) {
                    if !state.flat_overlay {
                        self.material
                            .shadow(&mut f, rect, 18. * display_scale as f32, 0.62)?;
                    }
                    material_overlay(&mut f, rect, &shell.parts, layer_scale)?;
                }
            }
            let _ = f.finish()?;
            self.dirty = false;
            return Ok(Some(full));
        }

        let damage = if self.cache_dirty || self.cache.is_none() || state.force_redraw {
            full
        } else {
            dock_bounds.unwrap_or(full)
        };
        if self.cache_dirty || self.cache.is_none() {
            self.rebuild_cache(r, size)?;
        }
        let cache = self.cache.as_ref().expect("scene cache is initialized");
        let mut f = r.render(target, size, Transform::Flipped180)?;
        // A buffer from the last full frame or a subsequent Dock-only frame
        // already contains the same background. Always repair unknown buffers.
        let repair = if buffer_age != 0 && buffer_age <= self.dock_frames.saturating_add(1) {
            damage
        } else {
            full
        };
        self.dock_frames = if damage == full {
            0
        } else {
            self.dock_frames.saturating_add(1)
        };
        f.render_texture_from_to(
            cache,
            Rectangle::from_size((size.w as f64, size.h as f64).into()),
            full,
            &[repair],
            &[full],
            Transform::Flipped180,
            1.,
            None,
            &[],
        )?;

        // With no client overlap this is the cheap path: the dock is the only
        // dynamic layer that needs to be drawn after the cached composition.
        for l in self.layers.iter_mut().filter(|l| l.dock) {
            l.draw(&mut f, &self.material, false)?;
        }
        draw_external(&mut f, &self.external, true, layer_scale)?;
        let _ = f.finish()?;
        self.dirty = false;
        Ok(Some(damage))
    }

    fn rebuild_cache(
        &mut self,
        r: &mut GlesRenderer,
        size: Size<i32, Physical>,
    ) -> Result<(), GlesError> {
        let cache_size = Size::<i32, BufferCoord>::new(size.w, size.h);
        if self
            .cache
            .as_ref()
            .map_or(true, |cache| cache.size() != cache_size)
        {
            self.cache = Some(r.create_buffer(Fourcc::Abgr8888, cache_size)?);
        }
        let cache = self.cache.as_mut().expect("cache allocated");
        let mut framebuffer = r.bind(cache)?;
        // Glass reads gl_FragCoord and copies a bottom-origin rectangle.
        // Match the swapchain orientation, then flip on sampling the cache.
        let mut f = r.render(&mut framebuffer, size, Transform::Flipped180)?;
        f.clear([0.04, 0.09, 0.19, 1.].into(), &[Rectangle::from_size(size)])?;
        let active = self
            .layers
            .iter()
            .rposition(|l| !l.hidden && !l.dock && !l.desktop);
        for (i, l) in self.layers.iter_mut().enumerate() {
            if !l.dock {
                l.draw(&mut f, &self.material, Some(i) == active)?;
            }
        }
        let _ = f.finish()?;
        self.cache_dirty = false;
        Ok(())
    }
}

fn expand_rect(r: Rect, amount: i32) -> Rect {
    Rect::new(
        (r.loc.x - amount, r.loc.y - amount).into(),
        (r.size.w + 2 * amount, r.size.h + 2 * amount).into(),
    )
}

fn collect_surface_tree_ids(surface: &WlSurface, ids: &mut Vec<Id>) {
    ids.push(Id::from(surface));
    for child in get_children(surface) {
        collect_surface_tree_ids(&child, ids);
    }
}

fn draw_external(
    f: &mut GlesFrame<'_, '_>,
    layers: &[ExternalLayer],
    upper: bool,
    scale: Scale<f64>,
) -> Result<(), GlesError> {
    for layer in layers.iter().filter(|layer| {
        matches!(
            (upper, layer.layer),
            (false, WlrLayer::Background | WlrLayer::Bottom)
                | (true, WlrLayer::Top | WlrLayer::Overlay)
        )
    }) {
        for part in layer.parts.iter().rev() {
            let dst = part.geometry(scale);
            if !dst.is_empty() {
                part.draw(f, part.src(), dst, &[Rect::from_size(dst.size)], &[])?;
            }
        }
    }
    Ok(())
}

// The Dock never has a window animation or decorations. Clip using damage
// relative to each part so the transparent tooltip is blended exactly once.
fn draw_dock_band(
    f: &mut GlesFrame<'_, '_>,
    dock: &Layer,
    top: i32,
    bottom: i32,
    scale: Scale<f64>,
) -> Result<(), GlesError> {
    for part in dock.parts.iter().rev() {
        let dst = part.geometry(scale);
        let start = (top - dst.loc.y).max(0);
        let end = (bottom - dst.loc.y).min(dst.size.h);
        if start < end {
            let damage = Rect::new((0, start).into(), (dst.size.w, end - start).into());
            part.draw(f, part.src(), dst, &[damage], &[])?;
        }
    }
    Ok(())
}

fn material_overlay(
    f: &mut GlesFrame<'_, '_>,
    r: Rect,
    parts: &[Surface],
    scale: Scale<f64>,
) -> Result<(), GlesError> {
    // Copy the shell's popup, excluding the rounded corners, above client windows.
    let mut damage = vec![];
    let radius = (18. * scale.x).round() as i32;
    let radius = radius.min(r.size.h / 2).min(r.size.w / 2);
    for row in 0..radius {
        let dy = (radius - row) as f32 - 0.5;
        let side = (radius as f32 - ((radius * radius) as f32 - dy * dy).sqrt()).round() as i32;
        for y in [r.loc.y + row, r.loc.y + r.size.h - row - 1] {
            damage.push(Rect::new(
                (r.loc.x + side, y).into(),
                (r.size.w - 2 * side, 1).into(),
            ));
        }
    }
    damage.push(Rect::new(
        (r.loc.x, r.loc.y + radius).into(),
        (r.size.w, r.size.h - 2 * radius).into(),
    ));
    for s in parts.iter().rev() {
        s.draw(f, s.src(), s.geometry(scale), &damage, &[])?;
    }
    Ok(())
}
