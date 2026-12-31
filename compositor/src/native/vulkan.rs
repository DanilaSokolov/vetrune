//! One Vulkan device, with direct display WSI or a double-buffered KMS copy.
use super::{kms, Card, Result};
use crate::{render::Renderer, wire::Frame};
use ash::{ext, khr, vk};
use smithay::input::pointer::CursorIcon;
use std::{
    env,
    os::fd::{AsFd, AsRawFd},
    rc::Rc,
    sync::mpsc,
};
use wgpu::hal::api::Vulkan;

pub(super) struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    pub(super) device: wgpu::Device,
    pub(super) linear: bool,
    queue: wgpu::Queue,
    matched: bool,
}

// A DRM primary node is a stronger identifier than vendor or adapter order on
// multi-GPU systems. Older drivers lacking the extension can still use a copy.
fn matches_card(adapter: &wgpu::Adapter, card: &Card) -> Option<bool> {
    let stat = smithay::reexports::rustix::fs::fstat(card.as_fd()).ok()?;
    // SAFETY: only query the borrowed adapter and its own instance. No raw
    // handle escapes the callback and no Vulkan objects are modified.
    unsafe {
        adapter.as_hal::<Vulkan, _, _>(|hal| {
            let hal = hal?;
            let capabilities = hal.physical_device_capabilities();
            if !capabilities.supports_extension(ext::physical_device_drm::NAME)
                || capabilities.properties().api_version < vk::API_VERSION_1_1
            {
                return None;
            }
            let mut props = vk::PhysicalDeviceDrmPropertiesEXT::default();
            let mut info = vk::PhysicalDeviceProperties2::default().push_next(&mut props);
            hal.shared_instance()
                .raw_instance()
                .get_physical_device_properties2(hal.raw_physical_device(), &mut info);
            Some(
                props.has_primary == vk::TRUE
                    && libc::makedev(props.primary_major as _, props.primary_minor as _)
                        == stat.st_rdev,
            )
        })
    }
}

impl Gpu {
    pub(super) fn new(card: &Card) -> Result<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let filter = env::var("VETRUNE_GPU").unwrap_or_default().to_lowercase();
        let (matched, adapter) = instance
            .enumerate_adapters(wgpu::Backends::VULKAN)
            .into_iter()
            .filter_map(|adapter| {
                let info = adapter.get_info();
                if !matches!(
                    info.device_type,
                    wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu
                ) {
                    return None;
                }
                let vendor = match info.vendor {
                    0x1002 => "AMD",
                    0x10de => "NVIDIA",
                    0x8086 => "Intel",
                    _ => "",
                };
                if filter != "auto"
                    && !format!("{vendor} {}", info.name)
                        .to_lowercase()
                        .contains(&filter)
                {
                    return None;
                }
                let matched = matches_card(&adapter, card);
                if matched == Some(false) {
                    return None;
                }
                Some((matched == Some(true), adapter))
            })
            .max_by_key(|(matched, _)| *matched)
            .ok_or("no matching hardware Vulkan adapter")?;
        let external = if matched && env::var("VETRUNE_ZERO_COPY").as_deref() != Ok("0") {
            super::import::open(&adapter)
        } else {
            None
        };
        let linear = external.is_some();
        let (device, queue) = match external {
            Some(pair) => pair,
            None => pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?,
        };
        eprintln!("Vetrune Vulkan linear DMA-BUF support: {linear}");
        eprintln!(
            "Vetrune Vulkan: {} ({})",
            adapter.get_info().name,
            adapter.get_info().driver
        );
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            matched,
            linear,
        })
    }
    pub(super) fn name(&self) -> String {
        self.adapter.get_info().name
    }
    pub(super) fn presentation(
        &self,
        card: Card,
        mode: &kms::Output,
        previous: &[Presentation],
    ) -> Result<Presentation> {
        self.presentation_inner(card, mode, previous, false)
    }
    /// Create a KMS-copy presentation whose final pixels can be shared with
    /// mirror outputs on this or another GPU. Direct WSI has no readable
    /// compositor image, so a mirror source must use this path.
    pub(super) fn mirror_source(
        &self,
        card: Card,
        mode: &kms::Output,
        previous: &[Presentation],
    ) -> Result<Presentation> {
        self.presentation_inner(card, mode, previous, true)
    }
    fn presentation_inner(
        &self,
        card: Card,
        mode: &kms::Output,
        previous: &[Presentation],
        mirror_source: bool,
    ) -> Result<Presentation> {
        let (w, h) = mode.mode.size();
        let (width, height) = (w as u32, h as u32);
        let choice = env::var("VETRUNE_DRM_PRESENT").unwrap_or_else(|_| "auto".into());
        let vrr = mode.vrr;
        let direct = match choice.as_str() {
            "auto" if vrr => {
                eprintln!("Vetrune presentation: VRR output requires KMS copy");
                None
            }
            "direct" if vrr => {
                return Err("direct Vulkan presentation cannot control a VRR CRTC".into());
            }
            "direct" if mirror_source => {
                return Err("mirror source presentation requires KMS copy".into());
            }
            "auto" | "direct" if !mirror_source => {
                match self.direct(card.clone(), mode, previous) {
                    Ok(output) => Some(output),
                    Err(e) if choice == "auto" => {
                        eprintln!("Direct Vulkan display unavailable ({e}), using KMS copy");
                        None
                    }
                    Err(e) => return Err(e),
                }
            }
            "auto" | "direct" => None,
            "copy" => None,
            _ => return Err("VETRUNE_DRM_PRESENT must be auto, direct or copy".into()),
        };
        let (target, format) = if let Some(output) = direct {
            eprintln!("Vetrune presentation: Vulkan DRM display");
            let format = output.config.format;
            (Target::Direct(output), format)
        } else {
            eprintln!("Vetrune presentation: Vulkan render + KMS XRGB8888 copy");
            let format = wgpu::TextureFormat::Bgra8Unorm;
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("KMS composition"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let stride = (4 * width).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
            let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("KMS staging"),
                size: u64::from(stride) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let view = texture.create_view(&Default::default());
            (
                Target::Copy {
                    texture,
                    view,
                    staging,
                    stride,
                    scanout: kms::Scanout::new(card, mode)?,
                },
                format,
            )
        };
        let renderer = Renderer::new(&self.device, format, self.linear);
        let pointer = [
            pointer(self, &renderer, CursorIcon::Default),
            pointer(self, &renderer, CursorIcon::EwResize),
            pointer(self, &renderer, CursorIcon::NsResize),
            pointer(self, &renderer, CursorIcon::NwseResize),
            pointer(self, &renderer, CursorIcon::NeswResize),
        ];
        Ok(Presentation {
            target,
            renderer,
            pointer,
            mirror_format: format,
            mirror_renderer: None,
            readback: None,
            capture_readback: mirror_source,
            failures: 0,
        })
    }

    fn direct(&self, card: Card, mode: &kms::Output, previous: &[Presentation]) -> Result<Direct> {
        if !self.matched {
            return Err("VK_EXT_physical_device_drm did not match the card".into());
        }
        let fd = card.as_fd().as_raw_fd();
        let connector_id = u32::from(mode.connector);
        let (w, h) = mode.mode.size();
        let (width, height) = (w as u32, h as u32);
        // SAFETY: both handles belong to this Vulkan instance. Direct retains
        // the instance and seat fd until after the last swapchain is destroyed.
        let hal = unsafe { self.instance.as_hal::<Vulkan>() }.ok_or("missing Vulkan HAL")?;
        let physical = unsafe {
            self.adapter
                .as_hal::<Vulkan, _, _>(|a| a.map(|a| a.raw_physical_device()))
        }
        .ok_or("missing Vulkan adapter")?;
        let shared = hal.shared_instance();
        for ext in [
            ext::acquire_drm_display::NAME,
            ext::direct_mode_display::NAME,
            khr::display::NAME,
        ] {
            if !shared.extensions().contains(&ext) {
                return Err(format!("missing {ext:?}").into());
            }
        }
        let acquire =
            ext::acquire_drm_display::Instance::new(shared.entry(), shared.raw_instance());
        let api = khr::display::Instance::new(shared.entry(), shared.raw_instance());
        // SAFETY: connector_id and fd come from the same seat-owned card.
        let display = unsafe { acquire.get_drm_display(physical, fd, connector_id) }?;
        if display == vk::DisplayKHR::null() {
            return Err("connector has no Vulkan display".into());
        }
        let modes = unsafe { api.get_display_mode_properties(physical, display) }?;
        let selected = modes
            .iter()
            .filter(|m| {
                let size = m.parameters.visible_region;
                size.width == width
                    && size.height == height
                    && m.parameters.refresh_rate.abs_diff(mode.refresh) <= 1
            })
            .min_by_key(|m| m.parameters.refresh_rate.abs_diff(mode.refresh))
            .ok_or("no corresponding Vulkan display mode")?;
        let refresh_rate = selected.parameters.refresh_rate;
        let planes = unsafe { api.get_physical_device_display_plane_properties(physical) }?;
        let mut plane = None;
        for (i, props) in planes.iter().enumerate() {
            if props.current_display != vk::DisplayKHR::null() && props.current_display != display {
                continue;
            }
            let index = i as u32;
            if previous.iter().any(|p| {
                matches!(
                    &p.target,
                    Target::Direct(d)
                        if d.plane == index
                            && Rc::ptr_eq(&card.0, &d._lease._card.0)
                )
            }) {
                continue;
            }
            if !unsafe { api.get_display_plane_supported_displays(physical, index) }?
                .contains(&display)
            {
                continue;
            }
            let caps = unsafe {
                api.get_display_plane_capabilities(physical, selected.display_mode, index)
            }?;
            if caps
                .supported_alpha
                .contains(vk::DisplayPlaneAlphaFlagsKHR::OPAQUE)
                && width >= caps.min_dst_extent.width
                && width <= caps.max_dst_extent.width
                && height >= caps.min_dst_extent.height
                && height <= caps.max_dst_extent.height
            {
                plane = Some(index);
                break;
            }
        }
        let plane = plane.ok_or("no compatible Vulkan display plane")?;
        // wgpu 25 acquires the display internally and can panic on a failed
        // acquisition (e.g. unplug between enumeration and surface creation).
        // Keep the failure local and release any partially acquired display.
        let lease = DisplayLease {
            api: ext::direct_mode_display::Instance::new(shared.entry(), shared.raw_instance()),
            physical,
            display,
            _instance: self.instance.clone(),
            _card: card,
        };
        let surface = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            self.instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::Drm {
                    fd,
                    plane,
                    connector_id,
                    width,
                    height,
                    refresh_rate,
                })
        }))
        .map_err(|_| "Vulkan display acquisition failed")??;
        let caps = surface.get_capabilities(&self.adapter);
        let mut config = surface
            .get_default_config(&self.adapter, width, height)
            .ok_or("adapter cannot present to this display")?;
        if let Some(fmt) = caps.formats.iter().find(|f| {
            matches!(
                f,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            )
        }) {
            config.format = *fmt;
        }
        config.present_mode = wgpu::PresentMode::Fifo;
        if caps.usages.contains(wgpu::TextureUsages::COPY_SRC) {
            config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            surface.configure(&self.device, &config)
        }))
        .map_err(|_| "Vulkan display vanished during configuration")?;
        Ok(Direct {
            plane,
            surface,
            config,
            _lease: lease,
        })
    }
}

struct DisplayLease {
    api: ext::direct_mode_display::Instance,
    physical: vk::PhysicalDevice,
    display: vk::DisplayKHR,
    _instance: wgpu::Instance,
    _card: Card,
}
impl Drop for DisplayLease {
    fn drop(&mut self) {
        // SAFETY: the surface field has been dropped, the parent instance
        // and card are still alive and this is the only display owner.
        unsafe {
            let _ = (self.api.fp().release_display_ext)(self.physical, self.display);
        }
    }
}
struct Direct {
    plane: u32,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    _lease: DisplayLease,
}
enum Target {
    Direct(Direct),
    Copy {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        staging: wgpu::Buffer,
        stride: u32,
        scanout: kms::Scanout,
    },
}

/// Keep the primary's staging buffer mapped only until this batch has
/// reached every mirror. A map is CPU-accessible even across devices and
/// avoids allocating and copying a second full-resolution image each frame.
pub(super) struct MirrorFrame {
    width: u32,
    height: u32,
    stride: usize,
    staging: wgpu::Buffer,
}

impl Drop for MirrorFrame {
    fn drop(&mut self) {
        self.staging.unmap();
    }
}

impl MirrorFrame {
    fn read(
        gpu: &Gpu,
        texture: &wgpu::Texture,
        staging: &wgpu::Buffer,
        stride: u32,
    ) -> Result<Self> {
        let size = texture.size();
        let mut commands = gpu.device.create_command_encoder(&Default::default());
        commands.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(size.height),
                },
            },
            size,
        );
        gpu.queue.submit([commands.finish()]);
        let (tx, rx) = mpsc::sync_channel(1);
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |status| {
                let _ = tx.send(status);
            });
        gpu.device.poll(wgpu::PollType::Wait)?;
        rx.recv()??;
        Ok(Self {
            width: size.width,
            height: size.height,
            stride: stride as usize,
            staging: staging.clone(),
        })
    }
}

struct MirrorRenderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    texture: Option<wgpu::Texture>,
    bind_group: Option<wgpu::BindGroup>,
}

impl MirrorRenderer {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Vetrune mirror layout"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Vetrune mirror shader"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
struct Params {
    scale: vec2<f32>,
};
@group(0) @binding(0) var mirror_sampler: sampler;
@group(0) @binding(1) var mirror_texture: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: Params;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    let positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, 1.0), vec2<f32>(1.0, -1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, -1.0),
    );
    var output: VertexOut;
    let position = positions[index] * params.scale;
    output.position = vec4<f32>(position, 0.0, 1.0);
    output.uv = vec2<f32>((positions[index].x + 1.0) * 0.5,
                          (1.0 - positions[index].y) * 0.5);
    return output;
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    return textureSample(mirror_texture, mirror_sampler, input.uv);
}
"#
                .into(),
            ),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Vetrune mirror pipeline layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Vetrune mirror pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Vetrune mirror sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Vetrune mirror parameters"),
            size: 8,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            sampler,
            params,
            texture: None,
            bind_group: None,
        }
    }

    fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        target_width: u32,
        target_height: u32,
        source: &MirrorFrame,
    ) {
        let recreate = self.texture.as_ref().is_none_or(|texture| {
            let size = texture.size();
            size.width != source.width || size.height != source.height
        });
        if recreate {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Vetrune mirror source"),
                size: wgpu::Extent3d {
                    width: source.width,
                    height: source.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Vetrune mirror bind group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.params.as_entire_binding(),
                    },
                ],
            }));
            self.texture = Some(texture);
        }
        let texture = self.texture.as_ref().unwrap();
        queue.write_texture(
            texture.as_image_copy(),
            &source.staging.slice(..).get_mapped_range(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(source.stride as u32),
                rows_per_image: Some(source.height),
            },
            texture.size(),
        );
        let source_ratio = source.width as f32 / source.height as f32;
        let target_ratio = target_width as f32 / target_height as f32;
        let (scale_x, scale_y) = if source_ratio > target_ratio {
            (1.0, target_ratio / source_ratio)
        } else {
            (source_ratio / target_ratio, 1.0)
        };
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&[scale_x, scale_y]));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Vetrune mirror pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, self.bind_group.as_ref().unwrap(), &[]);
            pass.draw(0..6, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}

pub(super) struct Presentation {
    target: Target,
    renderer: Renderer,
    pointer: [wgpu::BindGroup; 5],
    mirror_format: wgpu::TextureFormat,
    mirror_renderer: Option<MirrorRenderer>,
    readback: Option<MirrorFrame>,
    capture_readback: bool,
    failures: u8,
}
impl Presentation {
    pub(super) fn vrr_active(&self) -> bool {
        matches!(&self.target, Target::Copy { scanout, .. } if scanout.vrr_active())
    }
    pub(super) fn take_mirror_frame(&mut self) -> Option<MirrorFrame> {
        self.readback.take()
    }
    fn render_mirror(
        &mut self,
        gpu: &Gpu,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        source: &MirrorFrame,
    ) {
        let format = self.mirror_format;
        let renderer = self
            .mirror_renderer
            .get_or_insert_with(|| MirrorRenderer::new(&gpu.device, format));
        renderer.draw(&gpu.device, &gpu.queue, target, width, height, source);
    }
    /// Present the already-composited primary image with exact aspect-fit
    /// letterboxing. The source pixels are uploaded to the destination GPU,
    /// so this works even when the outputs do not share a physical device.
    pub(super) fn draw_mirror(&mut self, gpu: &Gpu, source: &MirrorFrame) -> Result<(bool, bool)> {
        let (width, height) = match &self.target {
            Target::Direct(direct) => (direct.config.width, direct.config.height),
            Target::Copy { texture, .. } => {
                let size = texture.size();
                (size.width, size.height)
            }
        };
        if matches!(&self.target, Target::Direct(_)) {
            let image = match &mut self.target {
                Target::Direct(direct) => match direct.surface.get_current_texture() {
                    Ok(frame) => frame,
                    Err(wgpu::SurfaceError::Timeout) if self.failures < 3 => {
                        self.failures += 1;
                        return Ok((true, false));
                    }
                    Err(e) => return Err(e.into()),
                },
                Target::Copy { .. } => unreachable!(),
            };
            self.failures = 0;
            let view = image.texture.create_view(&Default::default());
            self.render_mirror(gpu, &view, width, height, source);
            image.present();
            return Ok((false, true));
        }

        if width == source.width && height == source.height {
            if let Target::Copy { scanout, .. } = &mut self.target {
                scanout.present(&source.staging.slice(..).get_mapped_range(), source.stride)?;
                return Ok((false, true));
            }
        }

        let view = match &self.target {
            Target::Copy { texture, .. } => texture.create_view(&Default::default()),
            Target::Direct(_) => unreachable!(),
        };
        self.render_mirror(gpu, &view, width, height, source);
        if let Target::Copy {
            texture,
            staging,
            stride,
            scanout,
            ..
        } = &mut self.target
        {
            let frame = MirrorFrame::read(gpu, texture, staging, *stride)?;
            scanout.present(&frame.staging.slice(..).get_mapped_range(), frame.stride)?;
        }
        Ok((false, true))
    }
    pub(super) fn prepare(&mut self, gpu: &Gpu, frame: &Frame, layers: &crate::export::Exporter) {
        for layer in &frame.layers {
            if let Some(import) = layers.imported(layer.id) {
                self.renderer.bind_linear(
                    &gpu.device,
                    layer,
                    &import.buffer,
                    import.params,
                    import.clone(),
                );
            }
        }
    }
    pub(super) fn try_scanout(
        &mut self,
        state: &crate::Smallvil,
        gl: &mut super::GlesRenderer,
    ) -> Result<bool> {
        let Target::Copy { scanout, .. } = &mut self.target else {
            return Ok(false);
        };
        let Some(buffer) = super::bypass::candidate(state, gl) else {
            return Ok(false);
        };
        scanout.try_client(buffer)
    }
    pub(super) fn draw(
        &mut self,
        gpu: &Gpu,
        frame: &Frame,
        cursor: Option<[f32; 2]>,
        icon: CursorIcon,
        capture: Option<(&mut crate::screencopy::Capture, &smithay::output::Output)>,
    ) -> Result<(bool, bool)> {
        let (width, height) = (frame.width, frame.height);
        let scale = if frame.scale_milli == 0 {
            crate::display::automatic(width, height)
        } else {
            frame.scale_milli as f32 / 1000.
        };
        self.renderer.cursor = cursor.map(|[x, y]| {
            let index = super::cursor::icon_index(icon);
            let hotspot = super::cursor::hotspot(icon, scale);
            (
                self.pointer[index].clone(),
                [
                    x - hotspot.0 as f32,
                    y - hotspot.1 as f32,
                    16. * scale,
                    22. * scale,
                ],
            )
        });
        let (device, queue) = (&gpu.device, &gpu.queue);
        match &mut self.target {
            Target::Direct(direct) => {
                let image = match direct.surface.get_current_texture() {
                    Ok(frame) => frame,
                    Err(wgpu::SurfaceError::Timeout) if self.failures < 3 => {
                        self.failures += 1;
                        return Ok((true, false));
                    }
                    // A removed connector can invalidate this surface entirely.
                    // Re-enumerate it before attempting another configuration.
                    Err(e) => return Err(e.into()),
                };
                self.failures = 0;
                let view = image.texture.create_view(&Default::default());
                let more = self
                    .renderer
                    .draw(device, queue, &view, width, height, frame);
                if let Some((capture, out)) = capture {
                    let fmt = direct.config.format.remove_srgb_suffix();
                    if direct.config.usage.contains(wgpu::TextureUsages::COPY_SRC)
                        && matches!(
                            fmt,
                            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                        )
                    {
                        let stride =
                            (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
                        let staging = device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("Portal readback"),
                            size: u64::from(stride) * u64::from(height),
                            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                            mapped_at_creation: false,
                        });
                        if let Ok(read) = MirrorFrame::read(gpu, &image.texture, &staging, stride) {
                            capture.submit(
                                out,
                                &read.staging.slice(..).get_mapped_range(),
                                read.stride,
                                fmt == wgpu::TextureFormat::Rgba8Unorm,
                                false,
                            );
                        }
                    }
                }
                image.present();
                Ok((more, true))
            }
            Target::Copy {
                texture,
                view,
                staging,
                stride,
                scanout,
            } => {
                let more = self
                    .renderer
                    .draw(device, queue, view, width, height, frame);
                let frame = MirrorFrame::read(gpu, texture, staging, *stride)?;
                scanout.present(&frame.staging.slice(..).get_mapped_range(), frame.stride)?;
                if let Some((capture, out)) = capture {
                    capture.submit(
                        out,
                        &frame.staging.slice(..).get_mapped_range(),
                        frame.stride,
                        false,
                        false,
                    );
                }
                if self.capture_readback {
                    self.readback = Some(frame);
                }
                Ok((more, true))
            }
        }
    }
}

// Draw a high contrast pointer in the final pass, outside the cached scene.
fn pointer(gpu: &Gpu, renderer: &Renderer, icon: CursorIcon) -> wgpu::BindGroup {
    let mut pixels = [0u8; super::cursor::CURSOR_WIDTH * super::cursor::CURSOR_HEIGHT * 4];
    super::cursor::paint_rgba(icon, &mut pixels);
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("VT pointer"),
        size: wgpu::Extent3d {
            width: super::cursor::CURSOR_WIDTH as u32,
            height: super::cursor::CURSOR_HEIGHT as u32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.queue.write_texture(
        texture.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some((super::cursor::CURSOR_WIDTH * 4) as u32),
            rows_per_image: None,
        },
        texture.size(),
    );
    renderer.bind_for_view(&gpu.device, &texture.create_view(&Default::default()))
}
