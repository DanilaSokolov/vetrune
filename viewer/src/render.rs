//! WGPU scene renderer shared by the macOS (Metal) and Linux (Vulkan) hosts.
//!
//! The Linux desktop remains the source of the window surfaces.  This module only
//! consumes an immutable [`crate::wire::Frame`] snapshot, uploads changed RGBA
//! surfaces, and composites them in a GPU render pass.  The host chooses the
//! backend when it creates the `wgpu::Device` (`Metal` on macOS, `Vulkan` on
//! Linux).  No X11, Wayland, or platform window types are used here.

use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use crate::wire::Frame;

#[path = "damage.rs"]
mod damage;
#[path = "metrics.rs"]
mod metrics;
#[path = "occlusion.rs"]
mod occlusion;
#[path = "timing.rs"]
pub(crate) mod timing;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    /// Clip-space position.  We calculate this on the CPU so one small vertex
    /// buffer can serve every pipeline and every target size.
    position: [f32; 2],
    /// Texture coordinates.  They are top-down, matching an RGBA frame sent by
    /// the Docker side and wgpu's `write_texture` origin.
    uv: [f32; 2],
    /// x = corner radius in pixels, y = opacity, z/w = panel dimensions.
    aux: [f32; 4],
    /// Normalized coordinates inside the destination quad.  This stays local
    /// even when `uv` samples a sub-rectangle of the shell texture (overlay).
    mask_uv: [f32; 2],
}

struct CachedTexture {
    texture: Option<wgpu::Texture>,

    bind_group: wgpu::BindGroup,
    // Dropped after the binding. Retains the producer until the last output
    // finishes using its buffer, including an in-progress close animation.
    _owner: Option<std::sync::Arc<dyn std::any::Any>>,
    revision: u64,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Stable,
    Open,
    Hide,
    Restore,
    Resize,
    Close,
}
struct Motion {
    started: Instant,
    hidden: bool,
    phase: Phase,
    from: [f32; 4],
    to: [f32; 4],
    kind: u8,
    fullscreen: bool,
}
#[derive(Clone, Copy)]
enum Op {
    Image(u64),
    Shadow,
    Glass(u64, [f32; 4]),
    EcoGlass,
}

pub struct Renderer {
    // Only used on a physical output without a host window manager.
    pub(crate) cursor: Option<(wgpu::BindGroup, [f32; 4])>,
    scene_format: wgpu::TextureFormat,
    scene_texture: Option<wgpu::Texture>,
    scene_view: Option<wgpu::TextureView>,
    scene_size: [u32; 2],
    sampler: wgpu::Sampler,
    texture_layout: wgpu::BindGroupLayout,
    texture_pipeline: wgpu::RenderPipeline,
    linear_pipeline: Option<wgpu::RenderPipeline>,
    present_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    glass_pipeline: wgpu::RenderPipeline,
    eco_glass_pipeline: wgpu::RenderPipeline,
    scratch: Option<(wgpu::Texture, wgpu::BindGroup)>,
    scene_bind_group: Option<wgpu::BindGroup>,
    vertex_buffer: Option<wgpu::Buffer>,
    vertex_capacity: usize,
    clear_pipeline: wgpu::RenderPipeline,
    history: damage::History,
    opacity: occlusion::OpaqueCache,
    stats: metrics::Stats,
    textures: HashMap<u64, CachedTexture>,
    motions: HashMap<u64, Motion>,
    eco_glass: bool,
}

impl Renderer {
    /// Build pipelines.  `format` must be the format used by the host surface.
    /// `Rgba8Unorm` is deliberately used for the offscreen scene because frame
    /// pixels are already premultiplied and must not be gamma-converted twice.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, linear: bool) -> Self {
        let scene_format = wgpu::TextureFormat::Rgba8Unorm;
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vetrune-renderer-texture-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("vetrune-renderer-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let texture_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vetrune-renderer-texture-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("texture.wgsl").into()),
        });
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vetrune-renderer-shadow-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shadow.wgsl").into()),
        });
        let glass_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vetrune-renderer-glass-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("glass.wgsl").into()),
        });
        let eco_glass_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vetrune-renderer-eco-glass-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("eco_glass.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vetrune-renderer-pipeline-layout"),
            bind_group_layouts: &[&texture_layout],
            push_constant_ranges: &[],
        });
        let vertex = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 8,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 16,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 32,
                    shader_location: 3,
                },
            ],
        };
        let blend = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        });
        let pipeline = |device: &wgpu::Device,
                        module: &wgpu::ShaderModule,
                        label: &'static str,
                        entry: &'static str,
                        target: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: if matches!(
                    entry,
                    "fs_clear" | "fs_linear" | "fs_eco_glass" | "fs_shadow"
                ) {
                    None
                } else {
                    Some(&layout)
                },
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    buffers: &[vertex.clone()],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        Self {
            cursor: None,
            linear_pipeline: linear.then(|| {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Linear DMA-BUF"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("linear.wgsl").into()),
                });
                pipeline(
                    device,
                    &module,
                    "Vetrune linear storage",
                    "fs_linear",
                    scene_format,
                )
            }),
            scene_format,
            scene_texture: None,
            scene_view: None,
            scene_size: [0, 0],
            sampler,
            texture_layout,
            texture_pipeline: pipeline(
                device,
                &texture_shader,
                "vetrune-texture-pipeline",
                "fs_texture",
                scene_format,
            ),
            present_pipeline: pipeline(
                device,
                &texture_shader,
                "vetrune-present-pipeline",
                if format.is_srgb() {
                    "fs_srgb"
                } else {
                    "fs_texture"
                },
                format,
            ),
            shadow_pipeline: pipeline(
                device,
                &shadow_shader,
                "vetrune-shadow-pipeline",
                "fs_shadow",
                scene_format,
            ),
            glass_pipeline: pipeline(
                device,
                &glass_shader,
                "vetrune-glass-pipeline",
                "fs_glass",
                scene_format,
            ),
            eco_glass_pipeline: pipeline(
                device,
                &eco_glass_shader,
                "vetrune-eco-glass-pipeline",
                "fs_eco_glass",
                scene_format,
            ),
            scratch: None,
            scene_bind_group: None,
            vertex_buffer: None,
            vertex_capacity: 0,
            clear_pipeline: pipeline(
                device,
                &texture_shader,
                "Vetrune damage clear",
                "fs_clear",
                scene_format,
            ),
            history: damage::History::default(),
            opacity: occlusion::OpaqueCache::default(),
            stats: metrics::Stats::new(device),
            textures: HashMap::new(),
            motions: HashMap::new(),
            eco_glass: false,
        }
    }

    /// Toggle the low-cost Liquid Glass treatment.
    ///
    /// Changing the glass shader invalidates both the lens and retained scene.
    pub(crate) fn set_eco_glass(&mut self, enabled: bool) {
        if self.eco_glass == enabled {
            return;
        }
        self.eco_glass = enabled;
        if enabled {
            self.scratch = None;
        }
        self.history.clear();
    }

    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        frame: &Frame,
    ) -> bool {
        let (fw, fh) = (frame.width, frame.height);
        if width == 0 || height == 0 || fw == 0 || fh == 0 {
            return false;
        }
        let started = self.stats.start();
        self.set_eco_glass(frame.eco_glass);
        // Drop all outgoing windows immediately, including ongoing close animations.
        if frame
            .layers
            .first()
            .is_some_and(|l| l.id == crate::wire::LOCK_BACKDROP)
        {
            self.motions.clear();
            self.history.clear();
            self.textures
                .retain(|id, _| matches!(*id, crate::wire::LOCK_CARD | crate::wire::LOCK_BACKDROP));
        }
        let now = Instant::now();
        let eco_glass = self.eco_glass;
        // Vetrune Power sends its effective budget in every frame. Apply
        // changes to in-progress transitions as well as newly opened windows.
        let reserve = frame.fps_limit == 30;
        let saver = frame.fps_limit == 60;
        let shadows = !reserve;
        let active = frame
            .layers
            .iter()
            .rev()
            .find(|l| !l.hidden && !matches!(l.kind, 1 | crate::wire::PANEL))
            .map(|l| l.id);
        let mut animating = false;
        let mut ops = Vec::new();
        let mut vertices = Vec::new();
        let mut add = |op: Op, r: [f32; 4], uv: [f32; 4], aux: [f32; 4]| {
            ops.push(op);
            vertices.extend(quad(frame_ndc(fw, fh, r), uv, aux));
        };
        let ui_scale = if frame.scale_milli == 0 {
            crate::display::automatic(fw, fh)
        } else {
            frame.scale_milli as f32 / 1000.
        };
        let live: HashSet<_> = frame.layers.iter().map(|l| l.id).collect();
        let mut order = Vec::new();
        for layer in &frame.layers {
            let id = layer.id;
            let [dw, dh] = layer.destination.unwrap_or([layer.width, layer.height]);
            let dest = if id == crate::wire::LOCK_BACKDROP {
                [0., 0., fw as f32, fh as f32]
            } else if id == crate::wire::LOCK_CARD {
                let scale = ui_scale
                    .min(fw as f32 / layer.width as f32)
                    .min(fh as f32 / layer.height as f32);
                let (w, h) = (layer.width as f32 * scale, layer.height as f32 * scale);
                [(fw as f32 - w) * 0.5, (fh as f32 - h) * 0.5, w, h]
            } else {
                [layer.x as f32, layer.y as f32, dw as f32, dh as f32]
            };
            let motion = self.motions.entry(id).or_insert(Motion {
                started: now,
                kind: layer.kind,
                from: dest,
                to: dest,
                phase: if matches!(layer.kind, 1 | crate::wire::PANEL) || layer.hidden {
                    Phase::Stable
                } else {
                    Phase::Open
                },
                hidden: layer.hidden,
                fullscreen: layer.fullscreen,
            });
            if layer.hidden != motion.hidden {
                motion.phase = if layer.hidden {
                    Phase::Hide
                } else {
                    Phase::Restore
                };
                motion.started = now;
            } else if motion.to != dest {
                if (motion.to[2] == fw as f32 || dest[2] == fw as f32)
                    && motion.to[2] != dest[2]
                    && !matches!(layer.kind, 1 | crate::wire::PANEL)
                {
                    motion.from = motion.to;
                    motion.started = now;
                    motion.phase = Phase::Resize;
                } else if motion.phase == Phase::Resize {
                    motion.phase = Phase::Stable;
                }
            }
            if reserve {
                motion.phase = Phase::Stable;
            }
            motion.hidden = layer.hidden;
            motion.to = dest;
            motion.kind = layer.kind;
            motion.fullscreen = layer.fullscreen;
            order.push(id);
        }
        // Keep the GPU copy for the exit transition, not the client connection.
        self.motions.retain(|id, m| {
            if live.contains(id) {
                return true;
            }
            if reserve
                || m.hidden
                || !self.textures.contains_key(id)
                || matches!(m.kind, 1 | crate::wire::PANEL)
            {
                return false;
            }
            if m.phase != Phase::Close {
                m.phase = Phase::Close;
                m.started = now;
            }
            if now.duration_since(m.started).as_millis() >= if saver { 85 } else { 170 } {
                return false;
            }
            order.push(*id);
            true
        });
        let stable = frame.overlay.is_none()
            && !frame.layers.iter().any(|l| {
                l.tooltip_rows > 0
                    || matches!(l.id, crate::wire::LOCK_BACKDROP | crate::wire::LOCK_CARD)
            })
            && self.motions.values().all(|m| m.phase == Phase::Stable);
        let culled = if stable {
            self.opacity.culled_ids(frame)
        } else {
            HashSet::new()
        };
        self.update_textures(device, queue, frame, &culled);
        // A covered surface can change without an upload. Its old texture
        // must never reappear as a close animation above the covering window.
        self.textures
            .retain(|id, _| self.motions.contains_key(id) && !culled.contains(id));
        let tooltip = frame.layers.iter().find(|l| {
            l.kind == 1 && !l.hidden && l.tooltip_rows > 0 && u32::from(l.tooltip_rows) < l.height
        });
        for id in order {
            if culled.contains(&id) {
                continue;
            }
            let m = self.motions.get_mut(&id).unwrap();
            let duration = match m.phase {
                Phase::Hide | Phase::Restore => 0.43,
                Phase::Close => 0.17,
                _ => 0.26,
            };
            let duration = if saver { duration * 0.5 } else { duration };
            let t = (now.duration_since(m.started).as_secs_f32() / duration).min(1.);
            if t >= 1. {
                m.phase = Phase::Stable
            }
            if !self.textures.contains_key(&id) {
                // An offscreen layer still has a motion record, so crossing a
                // GPU boundary does not replay the window-open animation.
                m.phase = Phase::Stable;
                continue;
            }
            if m.phase == Phase::Stable && m.hidden {
                continue;
            }
            animating |= m.phase != Phase::Stable;
            let k = t * t * (3. - 2. * t);
            let mut r = m.to;
            let mut alpha = 1.;
            let mut genie = 0.;
            match m.phase {
                Phase::Open | Phase::Close => {
                    let a = if m.phase == Phase::Open {
                        (1. - t).powi(3) * (5. * t).cos()
                    } else {
                        k
                    };
                    let (dx, dy) = (r[2] * 0.046 * a, r[3] * 0.046 * a);
                    r = [
                        r[0] + dx,
                        r[1] + dy + 16. * a,
                        r[2] - 2. * dx,
                        r[3] - 2. * dy,
                    ];
                    alpha = 1. - a.max(0.);
                }
                Phase::Hide => genie = t,
                Phase::Restore => genie = 1. - t,
                Phase::Resize => {
                    for i in 0..4 {
                        r[i] = m.from[i] + (r[i] - m.from[i]) * k;
                    }
                }
                _ => (),
            }
            let [x, y, w, h] = r;
            if genie > 0.001 {
                let dock = fw as f32 / 2. + crate::wire::dock_offset(m.kind) * ui_scale;
                let base = fh as f32 - 51. * ui_scale;
                let n = 72;
                let edge = |v: f32| {
                    let a = (genie * (1. + 1.5 * v * v)).min(1.);
                    let a = a * a * (3. - 2. * a);
                    let y = (y + h * v) * (1. - genie) + base * genie;
                    (x * (1. - a) + (dock - 12.) * a, y, w * (1. - a) + 24. * a)
                };
                for j in 0..n {
                    let a = j as f32 / n as f32;
                    let b = (j + 1) as f32 / n as f32;
                    let (left, top, width) = edge(a);
                    let (_, bottom, _) = edge(b);
                    add(
                        Op::Image(id),
                        [left, top, width, bottom - top],
                        [0., a, 1., b - a],
                        [0., 1. - genie.powi(4), 0., 0.],
                    );
                }
                continue;
            }
            let full = [0., 0., 1., 1.];
            // Keep the shader mask and its shadow on exactly the same SDF.
            // Third-party server-decorated windows use a physical radius;
            // built-ins retain the display-scaled radius used by the UI.
            // Fullscreen surfaces must stay square and cover the output.
            let window = !matches!(m.kind, 1 | crate::wire::PANEL) && !m.fullscreen;
            let radius = if m.kind == 0 {
                18.
            } else {
                crate::display::WINDOW_RADIUS * ui_scale
            };
            let radius = (radius * w / m.to[2].max(1.)).min(w.min(h) * 0.5);
            if window {
                if shadows {
                    let intensity = if active == Some(id) { 1. } else { 0.63 };
                    add(
                        Op::Shadow,
                        [x - 62., y - 62., w + 124., h + 124.],
                        full,
                        [radius, alpha * intensity, w, h],
                    );
                }
                let sx = w / m.to[2] * ui_scale;
                let sy = h / m.to[3] * ui_scale;
                if m.kind == 4 {
                    let glass = if eco_glass {
                        Op::EcoGlass
                    } else {
                        Op::Glass(id, r)
                    };
                    add(glass, r, full, [26. * sx, alpha, w, h]);
                } else if m.kind == 5 {
                    let radius = crate::display::WINDOW_RADIUS;
                    let height = h.min((crate::display::TERMINAL_HEADER + radius) * sy);
                    let glass = if eco_glass {
                        Op::EcoGlass
                    } else {
                        Op::Glass(id, [x, y, w, height])
                    };
                    add(
                        glass,
                        [x, y, w, height],
                        full,
                        [radius * sx, alpha, w, height],
                    );
                }
            }
            if let Some(dock) = tooltip.filter(|l| l.id == id) {
                let cut = f32::from(dock.tooltip_rows);
                let v = cut / h;
                add(
                    Op::Image(id),
                    [x, y + cut, w, h - cut],
                    [0., v, 1., 1. - v],
                    [0., alpha, 0., 0.],
                );
            } else if window {
                add(Op::Image(id), r, full, [radius, alpha, w, h]);
            } else {
                add(Op::Image(id), r, full, [0., alpha, 0., 0.]);
            }
        }
        // Reuse the same texture after the last client, including closing
        // windows. The shell's menus and notifications retain their own pass.
        if let Some(dock) = tooltip {
            let cut = f32::from(dock.tooltip_rows);
            add(
                Op::Image(dock.id),
                [dock.x as f32, dock.y as f32, dock.width as f32, cut],
                [0., 0., 1., cut / dock.height as f32],
                [0., 1., 0., 0.],
            );
        }
        if let Some(([x, y, w, h], desk)) =
            frame.overlay.zip(frame.layers.iter().find(|l| l.kind == 1))
        {
            let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
            if shadows && !frame.flat_overlay {
                add(
                    Op::Shadow,
                    [x - 62., y - 62., w + 124., h + 124.],
                    [0., 0., 1., 1.],
                    [18., 0.62, w, h],
                );
            }
            add(
                Op::Image(desk.id),
                [x, y, w, h],
                [x / fw as f32, y / fh as f32, w / fw as f32, h / fh as f32],
                [18., 1., w, h],
            );
        }
        vertices.extend(quad(
            frame_ndc(width, height, letterbox(fw, fh, width, height)),
            [0., 0., 1., 1.],
            [0., 1., 0., 0.],
        ));
        if let Some((_, rect)) = &self.cursor {
            vertices.extend(quad(
                frame_ndc(width, height, *rect),
                [0., 0., 1., 1.],
                [0., 1., 0., 0.],
            ));
        }
        let clear_offset = vertices.len() as u32;
        vertices.extend(quad([-1., 1., 2., -2.], [0., 0., 1., 1.], [0.; 4]));
        // A full-size copy is only needed by an actual refractive pass.
        // Deciding after animation/visibility culling also covers closing windows.
        self.ensure_scene(
            device,
            fw,
            fh,
            ops.iter().any(|op| matches!(op, Op::Glass(..))),
        );
        // Reuse the vertex allocation between frames.  Dock magnification
        // changes only the contents, while creating a Metal buffer for every
        // pointer event forces an avoidable CPU/GPU synchronization point.
        let vertex_bytes = bytemuck::cast_slice(&vertices);
        if self.vertex_capacity < vertex_bytes.len() {
            let capacity = vertex_bytes.len().next_power_of_two();
            self.vertex_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Vetrune quads"),
                size: capacity as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.vertex_capacity = capacity;
        }
        let buffer = self
            .vertex_buffer
            .as_ref()
            .expect("vertex buffer allocated");
        queue.write_buffer(buffer, 0, vertex_bytes);
        let mut encoder = device.create_command_encoder(&Default::default());
        let scene = self.scene_texture.as_ref().unwrap();
        let scene_view = self.scene_view.as_ref().unwrap();
        let scene_bind = self
            .scene_bind_group
            .as_ref()
            .expect("scene bind group initialized");
        let plan = self
            .history
            .prepare(frame, &ops, &culled, stable && !animating);
        let full = [0, 0, fw, fh];
        let partial = plan.dirty.is_some_and(|area| area != full);
        self.stats.partial += u64::from(partial);
        self.stats.reused += u64::from(plan.dirty.is_none());
        self.stats.culled += culled.len() as u64;
        self.stats.begin(device, &mut encoder);
        if let Some(area) = plan.dirty {
            self.stats.pixels += u64::from(area[2]) * u64::from(area[3]);
            let mut start = 0;
            let mut first = true;
            // Rebuild damaged pixels from black, including transparent roots.
            // Never read a previous composition as a lower layer.
            while first || start < ops.len() {
                if !first {
                    if let Op::Glass(_, rect) = ops[start] {
                        let Some(bounds) = damage::lens(frame, rect, 0) else {
                            start += 1;
                            continue;
                        };
                        let Some(section) = damage::intersect(bounds, area) else {
                            start += 1;
                            continue;
                        };
                        if plan.hit && plan.cache.is_some_and(|(i, _)| i == start) {
                            self.stats.copy += self.history.copy(
                                device,
                                &mut encoder,
                                scene,
                                bounds,
                                section,
                                true,
                            );
                            self.stats.hits += 1;
                            start += 1;
                            continue;
                        }
                        let [x, y, width, height] = damage::lens(frame, rect, 48).unwrap();
                        let origin = wgpu::Origin3d { x, y, z: 0 };
                        let (scratch, _) = self.scratch.as_ref().expect("full glass backdrop");
                        encoder.copy_texture_to_texture(
                            wgpu::TexelCopyTextureInfo {
                                origin,
                                ..scene.as_image_copy()
                            },
                            wgpu::TexelCopyTextureInfo {
                                origin,
                                ..scratch.as_image_copy()
                            },
                            wgpu::Extent3d {
                                width,
                                height,
                                depth_or_array_layers: 1,
                            },
                        );
                        self.stats.copy += u64::from(width) * u64::from(height) * 4;
                    }
                }
                let mut pass = begin(&mut encoder, scene_view, first && !partial);
                pass.set_vertex_buffer(0, buffer.slice(..));
                if partial {
                    let [x, y, w, h] = area;
                    pass.set_scissor_rect(x, y, w, h);
                    if first {
                        pass.set_pipeline(&self.clear_pipeline);
                        pass.draw(clear_offset..clear_offset + 6, 0..1);
                    }
                }
                let mut save = None;
                let initial = start;
                while start < ops.len() {
                    if matches!(ops[start], Op::Glass(..)) && (first || start > initial) {
                        break;
                    }
                    match ops[start] {
                        Op::Image(id) => {
                            let entry = &self.textures[&id];
                            let renderer = if entry.texture.is_none() {
                                self.linear_pipeline.as_ref().unwrap()
                            } else {
                                &self.texture_pipeline
                            };
                            pass.set_pipeline(renderer);
                            pass.set_bind_group(0, &entry.bind_group, &[]);
                        }
                        Op::Shadow => pass.set_pipeline(&self.shadow_pipeline),
                        Op::Glass(..) => {
                            let (_, backdrop) = self.scratch.as_ref().expect("full glass backdrop");
                            pass.set_pipeline(&self.glass_pipeline);
                            pass.set_bind_group(0, backdrop, &[]);
                            if let Some((i, bounds)) = plan.cache {
                                if i == start && !partial {
                                    save = Some(bounds);
                                }
                            }
                        }
                        Op::EcoGlass => pass.set_pipeline(&self.eco_glass_pipeline),
                    }
                    let offset = start as u32 * 6;
                    pass.draw(offset..offset + 6, 0..1);
                    start += 1;
                    if save.is_some() {
                        break;
                    }
                }
                drop(pass);
                first = false;
                if let Some(bounds) = save {
                    self.stats.copy +=
                        self.history
                            .copy(device, &mut encoder, scene, bounds, bounds, false);
                }
            }
        }
        {
            let mut pass = begin(&mut encoder, target, true);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.set_pipeline(&self.present_pipeline);
            pass.set_bind_group(0, scene_bind, &[]);
            let offset = ops.len() as u32 * 6;
            pass.draw(offset..offset + 6, 0..1);
            if let Some((cursor, _)) = &self.cursor {
                pass.set_bind_group(0, cursor, &[]);
                pass.draw(offset + 6..offset + 12, 0..1);
            }
        }
        if let Some(timer) = &mut self.stats.timer {
            timer.end(&mut encoder);
        }
        queue.submit([encoder.finish()]);
        if let Some(timer) = &mut self.stats.timer {
            timer.submitted(queue);
        }
        self.report(started);
        animating
    }
    fn ensure_scene(&mut self, device: &wgpu::Device, width: u32, height: u32, glass: bool) {
        if !glass {
            self.scratch = None;
        }
        if self.scene_size == [width, height] && (!glass || self.scratch.is_some()) {
            return;
        }
        // The scene and its backdrop cache no longer contain the old output
        // after a resize. Force a complete redraw before scissor reuse can be
        // considered again.
        self.history.clear();
        let descriptor = wgpu::TextureDescriptor {
            label: Some("vetrune-scene-texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.scene_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        };
        if self.scene_size != [width, height] {
            let texture = device.create_texture(&descriptor);
            let view = texture.create_view(&Default::default());
            self.scene_bind_group = Some(self.bind_for_view(device, &view));
            self.scene_view = Some(view);
            self.scene_texture = Some(texture);
            self.scene_size = [width, height];
        }
        if glass {
            let scratch = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("glass backdrop"),
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                ..descriptor
            });
            let view = scratch.create_view(&Default::default());
            self.scratch = Some((scratch, self.bind_for_view(device, &view)));
        }
    }

    #[allow(dead_code)]
    pub(crate) fn forget_layer(&mut self, id: u64) {
        if self.motions.remove(&id).is_some() || self.textures.contains_key(&id) {
            self.textures.remove(&id);
            self.history.clear();
        }
    }

    #[allow(dead_code)]
    pub(crate) fn bind_linear(
        &mut self,
        device: &wgpu::Device,
        layer: &crate::wire::Layer,
        storage: &wgpu::Buffer,
        params: [u32; 4],
        owner: std::sync::Arc<dyn std::any::Any>,
    ) {
        if self
            .textures
            .get(&layer.id)
            .is_some_and(|entry| entry.revision == layer.revision && entry.texture.is_none())
        {
            return;
        }
        use wgpu::util::DeviceExt;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Linear DMA-BUF geometry"),
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let layout = self
            .linear_pipeline
            .as_ref()
            .expect("native storage pipeline")
            .get_bind_group_layout(0);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Linear DMA-BUF view"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: storage.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        self.textures.insert(
            layer.id,
            CachedTexture {
                texture: None,
                bind_group,
                _owner: Some(owner),
                width: layer.width,
                height: layer.height,
                revision: layer.revision,
            },
        );
    }

    fn update_textures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame,
        culled: &HashSet<u64>,
    ) {
        for layer in &frame.layers {
            if matches!(frame.fps_limit, 30 | 60)
                && layer.hidden
                && self
                    .motions
                    .get(&layer.id)
                    .is_some_and(|m| m.phase == Phase::Stable)
            {
                self.textures.remove(&layer.id);
                continue;
            }
            if culled.contains(&layer.id) {
                continue;
            }
            if layer.pixels.len() != (layer.width as usize * layer.height as usize * 4) {
                // A formerly local layer may now be bound on another device.
                if self
                    .textures
                    .get(&layer.id)
                    .is_some_and(|old| old.revision != layer.revision)
                {
                    self.textures.remove(&layer.id);
                }
                continue;
            }
            // A separate presentation device can cover just one rectangle of
            // the desktop. Keep pixels shared on the CPU until the window (or
            // its shadow) intersects that output. Re-entry forces a full upload.
            if layer.kind != 1
                && !matches!(
                    layer.id,
                    crate::wire::LOCK_BACKDROP | crate::wire::LOCK_CARD
                )
                && (i64::from(layer.x) + i64::from(layer.destination.map_or(layer.width, |d| d[0]))
                    < -64
                    || i64::from(layer.y)
                        + i64::from(layer.destination.map_or(layer.height, |d| d[1]))
                        < -64
                    || i64::from(layer.x) > i64::from(frame.width) + 64
                    || i64::from(layer.y) > i64::from(frame.height) + 64)
            {
                self.textures.remove(&layer.id);
                continue;
            }
            let recreate = self.textures.get(&layer.id).is_none_or(|cached| {
                cached.texture.is_none()
                    || cached.width != layer.width
                    || cached.height != layer.height
            });
            if recreate {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("vetrune-window-texture"),
                    size: wgpu::Extent3d {
                        width: layer.width.max(1),
                        height: layer.height.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                let view = texture.create_view(&Default::default());
                let bind_group = self.bind_for_view(device, &view);
                self.textures.insert(
                    layer.id,
                    CachedTexture {
                        texture: Some(texture),
                        _owner: None,
                        bind_group,
                        revision: u64::MAX,
                        width: layer.width,
                        height: layer.height,
                    },
                );
            }
            if let Some(cached) = self.textures.get_mut(&layer.id) {
                if recreate || cached.revision != layer.revision {
                    // The viewer may coalesce several frames. Only apply a patch if the
                    // GPU still holds the exact base that the receiver decoded against.
                    let [x, y, w, h] = match layer.damage {
                        Some((base, rect)) if !recreate && base == cached.revision => rect,
                        _ => [0, 0, layer.width, layer.height],
                    };
                    if w == 0 || h == 0 {
                        cached.revision = layer.revision;
                        continue;
                    }
                    let start = (y as usize * layer.width as usize + x as usize) * 4;
                    let len = ((h as usize - 1) * layer.width as usize + w as usize) * 4;
                    self.stats.upload += u64::from(w) * u64::from(h) * 4;
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: cached.texture.as_ref().unwrap(),
                            mip_level: 0,
                            origin: wgpu::Origin3d { x, y, z: 0 },
                            aspect: wgpu::TextureAspect::All,
                        },
                        &layer.pixels[start..start + len],
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(4 * layer.width),
                            rows_per_image: Some(h),
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                    cached.revision = layer.revision;
                }
            }
        }
    }

    pub(crate) fn bind_for_view(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vetrune-renderer-texture-bind"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
            ],
        })
    }
}

fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    clear: bool,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Vetrune layer pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: if clear {
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

fn quad(rect: [f32; 4], uv: [f32; 4], aux: [f32; 4]) -> [Vertex; 6] {
    let (x, y, w, h) = (rect[0], rect[1], rect[2], rect[3]);
    let (u, v, uw, vh) = (uv[0], uv[1], uv[2], uv[3]);
    [
        Vertex {
            position: [x, y],
            uv: [u, v],
            aux,
            mask_uv: [0., 0.],
        },
        Vertex {
            position: [x + w, y],
            uv: [u + uw, v],
            aux,
            mask_uv: [1., 0.],
        },
        Vertex {
            position: [x + w, y + h],
            uv: [u + uw, v + vh],
            aux,
            mask_uv: [1., 1.],
        },
        Vertex {
            position: [x, y],
            uv: [u, v],
            aux,
            mask_uv: [0., 0.],
        },
        Vertex {
            position: [x + w, y + h],
            uv: [u + uw, v + vh],
            aux,
            mask_uv: [1., 1.],
        },
        Vertex {
            position: [x, y + h],
            uv: [u, v + vh],
            aux,
            mask_uv: [0., 1.],
        },
    ]
}

fn frame_ndc(fw: u32, fh: u32, r: [f32; 4]) -> [f32; 4] {
    [
        r[0] / fw as f32 * 2.0 - 1.0,
        1.0 - r[1] / fh as f32 * 2.0,
        r[2] / fw as f32 * 2.0,
        -r[3] / fh as f32 * 2.0,
    ]
}

fn letterbox(fw: u32, fh: u32, tw: u32, th: u32) -> [f32; 4] {
    let scale = (tw as f32 / fw as f32).min(th as f32 / fh as f32);
    let w = fw as f32 * scale;
    let h = fh as f32 * scale;
    [(tw as f32 - w) / 2.0, (th as f32 - h) / 2.0, w, h]
}
