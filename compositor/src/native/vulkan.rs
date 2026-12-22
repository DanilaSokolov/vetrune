//! One Vulkan device, with direct display WSI or a double-buffered KMS copy.
use super::{kms, Card, Result};
use crate::{render::Renderer, wire::Frame};
use ash::{ext, khr, vk};
use std::{
    env,
    os::fd::{AsFd, AsRawFd},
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
    pub(super) fn presentation(
        &self,
        card: Card,
        mode: &kms::Output,
        previous: &[Presentation],
    ) -> Result<Presentation> {
        let (w, h) = mode.mode.size();
        let (width, height) = (w as u32, h as u32);
        let choice = env::var("VETRUNE_DRM_PRESENT").unwrap_or_else(|_| "auto".into());
        let direct = match choice.as_str() {
            "auto" | "direct" => match self.direct(card.clone(), mode, previous) {
                Ok(output) => Some(output),
                Err(e) if choice == "auto" => {
                    eprintln!("Direct Vulkan display unavailable ({e}), using KMS copy");
                    None
                }
                Err(e) => return Err(e),
            },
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
        let pointer = pointer(self, &renderer);
        Ok(Presentation {
            target,
            renderer,
            pointer,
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
            if previous
                .iter()
                .any(|p| matches!(&p.target, Target::Direct(d) if d.plane==index))
            {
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

pub(super) struct Presentation {
    target: Target,
    renderer: Renderer,
    pointer: wgpu::BindGroup,
    failures: u8,
}
impl Presentation {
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
    ) -> Result<(bool, bool)> {
        let (width, height) = (frame.width, frame.height);
        let scale = crate::display::scale(width, height);
        self.renderer.cursor =
            cursor.map(|[x, y]| (self.pointer.clone(), [x, y, 16. * scale, 22. * scale]));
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
                let mut commands = device.create_command_encoder(&Default::default());
                commands.copy_texture_to_buffer(
                    texture.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: staging,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(*stride),
                            rows_per_image: Some(height),
                        },
                    },
                    texture.size(),
                );
                queue.submit([commands.finish()]);
                let (tx, rx) = mpsc::sync_channel(1);
                staging
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |status| {
                        let _ = tx.send(status);
                    });
                device.poll(wgpu::PollType::Wait)?;
                rx.recv()??;
                let result =
                    scanout.present(&staging.slice(..).get_mapped_range(), *stride as usize);
                staging.unmap();
                result?;
                Ok((more, true))
            }
        }
    }
}

// Draw a high contrast pointer in the final pass, outside the cached scene.
fn pointer(gpu: &Gpu, renderer: &Renderer) -> wgpu::BindGroup {
    let mut pixels = [0u8; 16 * 22 * 4];
    for (y, line) in super::cursor::POINTER.iter().enumerate() {
        for (x, c) in line.bytes().enumerate() {
            if c == b' ' {
                continue;
            }
            let color = if c == b'#' {
                [255; 4]
            } else {
                [18, 21, 28, 255]
            };
            let i = (y * 16 + x) * 4;
            pixels[i..i + 4].copy_from_slice(&color);
        }
    }
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("VT pointer"),
        size: wgpu::Extent3d {
            width: 16,
            height: 22,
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
            bytes_per_row: Some(64),
            rows_per_image: None,
        },
        texture.size(),
    );
    renderer.bind_for_view(&gpu.device, &texture.create_view(&Default::default()))
}
