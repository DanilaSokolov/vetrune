//! Vulkan presentation via direct display WSI or a double-buffered KMS copy.
//! Mixed-refresh WSI outputs each own a logical device and a render thread.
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

use super::{bypass, overlay::OverlayController};
mod export;
mod worker;
use worker::Worker;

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
            None => pollster::block_on(
                adapter.request_device(&crate::render::timing::descriptor(&adapter)),
            )?,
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
        independent: bool,
    ) -> Result<Presentation> {
        self.presentation_inner(card, mode, previous, false, independent)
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
        self.presentation_inner(card, mode, previous, true, false)
    }
    fn presentation_inner(
        &self,
        card: Card,
        mode: &kms::Output,
        previous: &[Presentation],
        mirror_source: bool,
        independent: bool,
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
                let create = || -> Result<Target> {
                    if independent {
                        // wgpu 25 holds a device-wide fence during swapchain acquisition.
                        // A separate thread on the same device would still block submit.
                        let gpu = self.isolated(&card)?;
                        let Direct {
                            plane,
                            surface,
                            config,
                            _lease: lease,
                        } = gpu.direct(card.clone(), mode, previous)?;
                        let format = config.format;
                        let worker = Worker::start(gpu, surface, config, &mode.name)?;
                        return Ok(Target::Worker {
                            worker,
                            plane,
                            format,
                            lease,
                        });
                    }
                    Ok(Target::Direct(self.direct(card.clone(), mode, previous)?))
                };
                match create() {
                    Ok(output) => Some(output),
                    Err(e) if choice == "auto" => {
                        vetrune_log::warn("kms_copy");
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
        let overlay = if direct.is_none()
            && !mirror_source
            && !mode.mirror
            && env::var("VETRUNE_ZERO_COPY").as_deref() != Ok("0")
            && env::var("VETRUNE_KMS_OVERLAY").as_deref() == Ok("1")
            && !previous.iter().any(|p| {
                p.overlay
                    .as_ref()
                    .is_some_and(|(c, _)| Rc::ptr_eq(&card.0, &c.0))
            }) {
            match OverlayController::discover(card.clone(), mode) {
                Ok(Some(plane)) => Some((card.clone(), plane)),
                Ok(None) => {
                    eprintln!(
                        "Vetrune {}: no free compatible KMS overlay plane",
                        mode.name
                    );
                    None
                }
                Err(e) => {
                    eprintln!("Vetrune {}: KMS overlay discovery failed ({e})", mode.name);
                    None
                }
            }
        } else {
            None
        };
        let (target, format) = if let Some(output) = direct {
            vetrune_log::info("vulkan_wsi");
            eprintln!("Vetrune presentation: Vulkan DRM display");
            let format = match &output {
                Target::Direct(d) => d.config.format,
                Target::Worker { format, .. } => *format,
                _ => unreachable!(),
            };
            (output, format)
        } else {
            eprintln!(
                "Vetrune presentation: Vulkan render + KMS XRGB8888 on {}",
                mode.name
            );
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
            let requested = env::var("VETRUNE_KMS_PRIME").as_deref() == Ok("1");
            let prime = if requested && self.linear && !mirror_source && !mode.mirror {
                match export::Pair::new(self, &card, width, height, stride) {
                    Ok(pair) => Some(Box::new(pair)),
                    Err(e) => {
                        vetrune_log::warn("prime_fallback");
                        eprintln!(
                            "Vetrune {}: DMA-BUF export unavailable ({e}), using KMS copy",
                            mode.name
                        );
                        None
                    }
                }
            } else {
                if requested {
                    eprintln!("Vetrune {}: KMS PRIME disabled (external memory enabled={}, mirror={}), using KMS copy",mode.name,self.linear,mirror_source || mode.mirror);
                }
                None
            };
            let view = texture.create_view(&Default::default());
            (
                Target::Copy {
                    texture,
                    view,
                    staging: None,
                    prime,
                    stride,
                    scanout: kms::Scanout::new(card, mode)?,
                },
                format,
            )
        };
        let painter =
            (!matches!(&target, Target::Worker { .. })).then(|| Painter::new(self, format));
        Ok(Presentation {
            overlay,
            offload: None,
            target,
            painter,
            mirror_format: format,
            mirror_renderer: None,
            readback: None,
            capture_readback: mirror_source,
            failures: 0,
        })
    }

    fn isolated(&self, card: &Card) -> Result<Self> {
        // Request a fresh adapter handle on the same physical DRM card.
        // Request the same DMA-BUF extensions on this independent queue.
        let adapter = self
            .instance
            .enumerate_adapters(wgpu::Backends::VULKAN)
            .into_iter()
            .find(|a| matches_card(a, card) == Some(true))
            .ok_or("cannot match the output to its Vulkan adapter")?;
        let external = self.linear.then(|| super::import::open(&adapter)).flatten();
        let linear = external.is_some();
        let (device, queue) = match external {
            Some(pair) => pair,
            None => pollster::block_on(
                adapter.request_device(&crate::render::timing::descriptor(&adapter)),
            )?,
        };
        Ok(Self {
            instance: self.instance.clone(),
            adapter,
            device,
            queue,
            linear,
            matched: true,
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
            if previous.iter().any(|p| match &p.target {
                Target::Direct(d) => d.plane == index && Rc::ptr_eq(&card.0, &d._lease._card.0),
                Target::Worker { plane, lease, .. } => {
                    *plane == index && Rc::ptr_eq(&card.0, &lease._card.0)
                }
                Target::Copy { .. } => false,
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
    Worker {
        // Drop order matters: join the worker and destroy the surface before
        // releasing its display or closing the seat fd.
        worker: Worker,
        plane: u32,
        format: wgpu::TextureFormat,
        lease: DisplayLease,
    },
    Copy {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        staging: Option<wgpu::Buffer>,
        stride: u32,
        // Restore the CRTC and release KMS references before freeing slots.
        scanout: kms::Scanout,
        prime: Option<Box<export::Pair>>,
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
        let started = crate::readback::Path::Output.start();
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
        crate::readback::Path::Output.finish(started, u64::from(size.height) * u64::from(stride));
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

fn staging_buffer(gpu: &Gpu, stride: u32, height: u32) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("KMS staging"),
        size: u64::from(stride) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

struct Rendered {
    more: bool,
    readback: Option<MirrorFrame>,
    rgba: bool,
}

struct Painter {
    renderer: Renderer,
    pointer: [wgpu::BindGroup; 5],
}

impl Painter {
    fn new(gpu: &Gpu, format: wgpu::TextureFormat) -> Self {
        let renderer = Renderer::new(&gpu.device, format, gpu.linear);
        let pointer = [
            pointer(gpu, &renderer, CursorIcon::Default),
            pointer(gpu, &renderer, CursorIcon::EwResize),
            pointer(gpu, &renderer, CursorIcon::NsResize),
            pointer(gpu, &renderer, CursorIcon::NwseResize),
            pointer(gpu, &renderer, CursorIcon::NeswResize),
        ];

        Self { renderer, pointer }
    }

    fn direct(
        &mut self,
        gpu: &Gpu,
        surface: &wgpu::Surface<'static>,
        config: &wgpu::SurfaceConfiguration,
        frame: &Frame,
        capture: bool,
        failures: &mut u8,
    ) -> Result<Option<Rendered>> {
        let image = match surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Timeout) if *failures < 3 => {
                *failures += 1;
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        *failures = 0;
        let (width, height) = (frame.width, frame.height);
        let view = image.texture.create_view(&Default::default());
        let more = self
            .renderer
            .draw(&gpu.device, &gpu.queue, &view, width, height, frame);
        let fmt = config.format.remove_srgb_suffix();
        let readback = if capture
            && config.usage.contains(wgpu::TextureUsages::COPY_SRC)
            && matches!(
                fmt,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            ) {
            let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
            let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Portal readback"),
                size: u64::from(stride) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            MirrorFrame::read(gpu, &image.texture, &staging, stride).ok()
        } else {
            None
        };
        image.present();
        Ok(Some(Rendered {
            more,
            readback,
            rgba: fmt == wgpu::TextureFormat::Rgba8Unorm,
        }))
    }

    fn set_cursor(&mut self, frame: &Frame, cursor: Option<[f32; 2]>, icon: CursorIcon) {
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
    }
}

pub(super) struct Presentation {
    // Disable overlays before dropping the primary and its DRM resources.
    overlay: Option<(Card, OverlayController)>,
    offload: Option<bypass::Key>,
    target: Target,
    painter: Option<Painter>,
    mirror_format: wgpu::TextureFormat,
    mirror_renderer: Option<MirrorRenderer>,
    readback: Option<MirrorFrame>,
    capture_readback: bool,
    failures: u8,
}
impl Presentation {
    pub(super) fn threaded(&self) -> bool {
        matches!(&self.target, Target::Worker { .. })
    }

    pub(super) fn retiring_client(&self) -> bool {
        matches!(&self.target,Target::Copy{scanout,..} if scanout.retiring_client())
    }

    pub(super) fn busy(&self) -> bool {
        matches!(&self.target, Target::Worker { worker, .. } if worker.busy())
    }

    pub(super) fn completion(
        &mut self,
        overdue: Option<&smithay::reexports::calloop::ping::Ping>,
    ) -> Result<Option<(bool, bool)>> {
        match &mut self.target {
            Target::Worker { worker, .. } => worker.completion(overdue),
            _ => Ok(None),
        }
    }

    pub(super) fn dispatch(
        &mut self,
        frame: &Frame,
        cursor: Option<[f32; 2]>,
        icon: CursorIcon,
    ) -> Result<()> {
        let Target::Worker { worker, .. } = &mut self.target else {
            return Err("no independent renderer".into());
        };
        worker.submit(frame, cursor, icon, false)
    }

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
            Target::Worker { .. } => return Err("mirrored outputs must be synchronized".into()),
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
                Target::Copy { .. } | Target::Worker { .. } => unreachable!(),
            };
            self.failures = 0;
            let view = image.texture.create_view(&Default::default());
            self.render_mirror(gpu, &view, width, height, source);
            image.present();
            return Ok((false, true));
        }

        if width == source.width && height == source.height {
            if let Target::Copy { scanout, .. } = &mut self.target {
                scanout.present(
                    &source.staging.slice(..).get_mapped_range(),
                    source.stride,
                    false,
                )?;
                return Ok((false, true));
            }
        }

        let view = match &self.target {
            Target::Copy { texture, .. } => texture.create_view(&Default::default()),
            Target::Direct(_) | Target::Worker { .. } => unreachable!(),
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
            let staging = staging.get_or_insert_with(|| staging_buffer(gpu, *stride, height));
            let frame = MirrorFrame::read(gpu, texture, staging, *stride)?;
            scanout.present(
                &frame.staging.slice(..).get_mapped_range(),
                frame.stride,
                false,
            )?;
        }
        Ok((false, true))
    }
    pub(super) fn route(&self, gpu: &Gpu) -> Option<super::import::Route> {
        match &self.target {
            Target::Worker { worker, .. } => worker.route.clone(),
            _ => gpu.linear.then(|| super::import::Route {
                device: gpu.device.clone(),
                gate: None,
            }),
        }
    }

    pub(super) fn prepare(&mut self, gpu: &Gpu, frame: &Frame, layers: &crate::export::Exporter) {
        let Some(route) = self.route(gpu) else {
            return;
        };
        if let Target::Worker { worker, .. } = &mut self.target {
            worker.staged.clear();
            for (index, layer) in frame.layers.iter().enumerate() {
                if let Some(import) = layers.imported(layer.id).filter(|i| i.matches(&route)) {
                    worker.staged.push(worker::Binding {
                        index,
                        buffer: import.buffer.clone(),
                        params: import.params,
                        token: import.token.clone(),
                    });
                }
            }
            return;
        }
        let Some(painter) = self.painter.as_mut() else {
            return;
        };
        for layer in &frame.layers {
            if let Some(import) = layers.imported(layer.id).filter(|i| i.matches(&route)) {
                painter.renderer.bind_linear(
                    &gpu.device,
                    layer,
                    &import.buffer,
                    import.params,
                    import.clone(),
                );
            }
        }
    }
    pub(super) fn diagnostics_path(&self) -> &'static str {
        if let Some(key) = self.offload {
            return if key.fullscreen { "scanout" } else { "overlay" };
        }
        match &self.target {
            Target::Copy { prime: Some(_), .. } => "prime",
            Target::Copy { .. } => "kms",
            Target::Worker { .. } => "worker",
            Target::Direct(_) => "wsi",
        }
    }

    pub(super) fn scanning(&self) -> bool {
        self.offload.is_some_and(|k| k.fullscreen)
    }

    pub(super) fn disarm(&mut self) -> Result<()> {
        if let Some((_, plane)) = &mut self.overlay {
            plane.deactivate()?;
        }
        if self.offload.is_some() {
            vetrune_log::debug("composition_resumed");
        }
        self.offload = None;
        Ok(())
    }

    // Run before scene export. An accepted buffer must never be re-imported
    // into Vulkan or read back by GLES for the same presentation.
    pub(super) fn offload(
        &mut self,
        state: &crate::Smallvil,
        gl: &mut super::GlesRenderer,
        output: &smithay::output::Output,
        independent: bool,
        due: bool,
    ) -> Result<bypass::Step> {
        let Target::Copy { scanout, .. } = &mut self.target else {
            return Ok(Default::default());
        };
        // When leaving scanout, retire the final client even if the new
        // composition then becomes idle and has no further damage.
        if independent && scanout.retiring_client() && !state.capture.pending() {
            scanout.poll_flip(false)?;
        }
        let Some((key, buffer)) = bypass::candidate_for(state, gl, output, self.overlay.is_some())
        else {
            self.disarm()?;
            return Ok(Default::default());
        };
        let same = self.offload == Some(key);
        let settled = scanout.poll_flip(!independent)?;
        if !settled || (!due && !same) {
            return Ok(bypass::Step {
                skip: Some(key.id),
                deferred: true,
                ..Default::default()
            });
        }
        if !same {
            let accepted = if key.fullscreen {
                if let Some((_, plane)) = &mut self.overlay {
                    plane.deactivate()?;
                }
                if independent {
                    scanout.try_client_independent(buffer)?
                } else {
                    scanout.try_client(buffer)?
                }
            } else if let Some((card, plane)) = &mut self.overlay {
                bypass::import(card, buffer).is_some_and(|frame| match plane.activate(key, frame) {
                    Ok(()) => true,
                    Err(error) => {
                        static WARN: std::sync::Once = std::sync::Once::new();
                        WARN.call_once(|| {
                            eprintln!(
                                "Vetrune {}: overlay unavailable ({error}), using composition",
                                output.name()
                            )
                        });
                        false
                    }
                })
            } else {
                false
            };
            if !accepted {
                self.disarm()?;
                return Ok(Default::default());
            }
            if self
                .offload
                .is_none_or(|old| old.fullscreen != key.fullscreen)
            {
                vetrune_log::info(if key.fullscreen {
                    "direct_scanout"
                } else {
                    "overlay_enabled"
                });
                eprintln!(
                    "Vetrune zero-copy: {} on {}",
                    if key.fullscreen {
                        "fullscreen DMA-BUF -> KMS PRIME"
                    } else {
                        "KMS overlay"
                    },
                    output.name()
                );
            }
            self.offload = Some(key);
            if let Some(painter) = &mut self.painter {
                painter.renderer.forget_layer(key.id);
            }
        }
        Ok(bypass::Step {
            skip: Some(key.id),
            direct: key.fullscreen,
            updated: !same,
            deferred: false,
        })
    }
    pub(super) fn draw(
        &mut self,
        gpu: &Gpu,
        frame: &Frame,
        cursor: Option<[f32; 2]>,
        icon: CursorIcon,
        capture: Option<(&mut crate::screencopy::Capture, &smithay::output::Output)>,
        independent: bool,
    ) -> Result<(bool, bool)> {
        let (width, height) = (frame.width, frame.height);
        if let Target::Worker { worker, .. } = &mut self.target {
            // Lock and screencopy are barriers. Drain any older desktop
            // work before presenting and acknowledging the requested frame.
            let Some(result) = worker.barrier(frame, cursor, icon, capture.is_some())? else {
                return Ok((true, false));
            };
            if let (Some((capture, out)), Some(read)) = (capture, result.readback) {
                capture.submit(
                    out,
                    &read.staging.slice(..).get_mapped_range(),
                    read.stride,
                    result.rgba,
                    false,
                );
            }
            return Ok((result.more, true));
        }
        let painter = self.painter.as_mut().expect("local output renderer");
        painter.set_cursor(frame, cursor, icon);
        let (device, queue) = (&gpu.device, &gpu.queue);
        match &mut self.target {
            Target::Worker { .. } => unreachable!(),
            Target::Direct(direct) => {
                let Some(result) = painter.direct(
                    gpu,
                    &direct.surface,
                    &direct.config,
                    frame,
                    capture.is_some(),
                    &mut self.failures,
                )?
                else {
                    return Ok((true, false));
                };
                if let (Some((capture, out)), Some(read)) = (capture, result.readback) {
                    capture.submit(
                        out,
                        &read.staging.slice(..).get_mapped_range(),
                        read.stride,
                        result.rgba,
                        false,
                    );
                }
                Ok((result.more, true))
            }
            Target::Copy {
                texture,
                view,
                staging,
                prime,
                stride,
                scanout,
            } => {
                if independent && !scanout.poll_flip(false)? {
                    // Both scanout buffers are in use. Retry with the newest
                    // scene rather than rendering and queuing an obsolete one.
                    return Ok((true, false));
                }
                let more = painter
                    .renderer
                    .draw(device, queue, view, width, height, frame);
                let mut retire_prime = false;
                if capture.is_none() && !self.capture_readback {
                    if let Some(pair) = prime {
                        match pair.present(gpu, texture, *stride, scanout, independent) {
                            Ok(accepted) => {
                                if accepted {
                                    static FIRST: std::sync::Once = std::sync::Once::new();
                                    FIRST.call_once(|| {
                                        vetrune_log::info("prime_enabled");
                                        eprintln!("Vetrune Vulkan: DMA-BUF -> KMS PRIME")
                                    });
                                    staging.take();
                                }
                                return Ok((more || !accepted, accepted));
                            }
                            Err(e) => {
                                eprintln!(
                                    "Vetrune Vulkan: DMA-BUF present failed ({e}), using KMS copy"
                                );
                                // A previous slot may still be on screen. Retire it
                                // only after the fallback flip has completed.
                                vetrune_log::warn("prime_fallback");
                                retire_prime = true;
                            }
                        }
                    }
                }
                let staging = staging.get_or_insert_with(|| staging_buffer(gpu, *stride, height));
                let frame = MirrorFrame::read(gpu, texture, staging, *stride)?;
                if !scanout.present(
                    &frame.staging.slice(..).get_mapped_range(),
                    frame.stride,
                    independent && !retire_prime,
                )? {
                    return Ok((true, false));
                }
                if retire_prime {
                    prime.take();
                }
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
