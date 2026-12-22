//! Import linear single-plane DMA-BUFs as read-only Vulkan storage buffers.
//! A VkBuffer has no image-layout transition that could discard client data.
//! All raw submissions and destruction happen on the compositor's sole queue thread.
use super::Result;
use ash::{ext, khr, vk};
use smithay::backend::{
    allocator::{Buffer as _, Fourcc, Modifier},
    renderer::utils::Buffer,
};
use smithay::wayland::dmabuf::get_dmabuf;
use std::os::fd::{AsRawFd, IntoRawFd};
use wgpu::hal::api::Vulkan;

const DMA: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

pub(super) fn open(adapter: &wgpu::Adapter) -> Option<(wgpu::Device, wgpu::Queue)> {
    let desc = wgpu::DeviceDescriptor::default();
    // SAFETY: mirror wgpu-hal's normal device creation, adding only supported
    // extensions and using the same queue and feature set in device_from_raw.
    unsafe {
        let open = adapter.as_hal::<Vulkan, _, _>(|a| {
            let a = a?;
            let caps = a.physical_device_capabilities();
            if caps.properties().api_version < vk::API_VERSION_1_1 {
                return None;
            }
            let mut exts = a.required_device_extensions(desc.required_features);
            for ext in [
                khr::external_memory_fd::NAME,
                ext::external_memory_dma_buf::NAME,
                ext::queue_family_foreign::NAME,
            ] {
                if !caps.supports_extension(ext) {
                    return None;
                }
                if !exts.contains(&ext) {
                    exts.push(ext);
                }
            }
            let instance = a.shared_instance().raw_instance();
            let physical = a.raw_physical_device();
            let mut props = vk::ExternalBufferProperties::default();
            instance.get_physical_device_external_buffer_properties(
                physical,
                &vk::PhysicalDeviceExternalBufferInfo::default()
                    .handle_type(DMA)
                    .usage(vk::BufferUsageFlags::STORAGE_BUFFER),
                &mut props,
            );
            let flags = props.external_memory_properties.external_memory_features;
            if !flags.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
                || flags.contains(vk::ExternalMemoryFeatureFlags::DEDICATED_ONLY)
            {
                return None;
            }
            let family = instance
                .get_physical_device_queue_family_properties(physical)
                .iter()
                .position(|p| {
                    p.queue_flags
                        .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
                })? as u32;
            let queues = [vk::DeviceQueueCreateInfo::default()
                .queue_family_index(family)
                .queue_priorities(&[1.])];
            let names = exts.iter().map(|e| e.as_ptr()).collect::<Vec<_>>();
            let info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&queues)
                .enabled_extension_names(&names);
            let mut features = a.physical_device_features(&exts, desc.required_features);
            let raw = instance
                .create_device(physical, &features.add_to_device_create(info), None)
                .ok()?;
            a.device_from_raw(
                raw,
                None,
                &exts,
                desc.required_features,
                &desc.memory_hints,
                family,
                0,
            )
            .ok()
        })?;
        adapter.create_device_from_hal::<Vulkan>(open, &desc).ok()
    }
}

struct Allocation {
    _device: wgpu::Device,
    raw: ash::Device,
    queue: vk::Queue,
    family: u32,
    handle: vk::Buffer,
    memory: vk::DeviceMemory,
    wrapped: bool,
    acquired: bool,
    _client: Buffer,
}
impl Allocation {
    fn transfer(&self, acquire: bool) -> Result<()> {
        let read = vk::AccessFlags::SHADER_READ;
        let none = vk::AccessFlags::empty();
        let foreign = vk::QUEUE_FAMILY_FOREIGN_EXT;
        let (src, dst, from, to) = if acquire {
            (foreign, self.family, none, read)
        } else {
            (self.family, foreign, read, none)
        };
        let barrier = vk::BufferMemoryBarrier::default()
            .buffer(self.handle)
            .size(vk::WHOLE_SIZE)
            .src_queue_family_index(src)
            .dst_queue_family_index(dst)
            .src_access_mask(from)
            .dst_access_mask(to);
        // SAFETY: the pool is private to this submission. Wait for the transfer
        // before destroying the pool or giving the wl_buffer back to its owner.
        unsafe {
            let pool = self.raw.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(self.family),
                None,
            )?;
            let submit = || -> Result<()> {
                let cmds = self.raw.allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .command_buffer_count(1),
                )?;
                let cmd = cmds[0];
                self.raw.begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )?;
                self.raw.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );
                self.raw.end_command_buffer(cmd)?;
                self.raw.queue_submit(
                    self.queue,
                    &[vk::SubmitInfo::default().command_buffers(&cmds)],
                    vk::Fence::null(),
                )?;
                self.raw.queue_wait_idle(self.queue)?;
                Ok(())
            };
            let result = submit();
            self.raw.destroy_command_pool(pool, None);
            result
        }
    }
}
impl Drop for Allocation {
    fn drop(&mut self) {
        if self.acquired {
            let _ = self.transfer(false);
        }
        // SAFETY: all GPU use ended with the release barrier. wgpu owns the
        // buffer handle after wrapping, never the external memory allocation.
        unsafe {
            if !self.wrapped {
                self.raw.destroy_buffer(self.handle, None);
            }
            if self.memory != vk::DeviceMemory::null() {
                self.raw.free_memory(self.memory, None);
            }
        }
    }
}

pub(crate) struct Imported {
    // The allocation drops before the handle, retaining the device and client
    // through the last queue operation. Renderer drops all bind groups first.
    _allocation: Allocation,
    pub(crate) buffer: wgpu::Buffer,
    pub(crate) params: [u32; 4],
}
impl Imported {
    pub(crate) fn new(
        device: &wgpu::Device,
        client: &Buffer,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let dma = get_dmabuf(client).ok()?;
        let format = dma.format();
        if format.modifier != Modifier::Linear
            || dma.y_inverted()
            || dma.num_planes() != 1
            || dma.size() != (width as i32, height as i32).into()
            || dma.offsets().next()? != 0
        {
            return None;
        }
        let code = match format.code {
            Fourcc::Abgr8888 => 0,
            Fourcc::Argb8888 => 1,
            Fourcc::Xbgr8888 => 2,
            Fourcc::Xrgb8888 => 3,
            _ => return None,
        };
        let stride = dma.strides().next()?;
        let bytes = u64::from(stride) * u64::from(height);
        if stride % 4 != 0
            || stride < width.checked_mul(4)?
            || bytes == 0
            || bytes > u64::from(device.limits().max_storage_buffer_binding_size)
        {
            return None;
        }
        let fd = dma.handles().next()?;
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // Only sample a completed producer. Leave busy buffers to EGL's
        // implicit fence handling rather than blocking input on a client.
        if unsafe { libc::poll(&mut poll, 1, 0) } != 1 || poll.revents != libc::POLLIN {
            return None;
        }
        let owned = fd.try_clone_to_owned().ok()?;
        // SAFETY: DMA-BUF supports SEEK_END to query allocation size. No mapped
        // client data is read on the CPU and the descriptor stays live.
        let capacity = unsafe { libc::lseek(owned.as_raw_fd(), 0, libc::SEEK_END) };
        if capacity < 0 {
            return None;
        }
        unsafe {
            libc::lseek(owned.as_raw_fd(), 0, libc::SEEK_SET);
        }
        // SAFETY: import only a validated range of an explicit linear DMA-BUF,
        // with a compatible memory type and the external-memory enabled device.
        let mut allocation = unsafe {
            device.as_hal::<Vulkan, _, _>(|hal| {
                let hal = hal?;
                let raw = hal.raw_device();
                let fd_api =
                    khr::external_memory_fd::Device::new(hal.shared_instance().raw_instance(), raw);
                let mut props = vk::MemoryFdPropertiesKHR::default();
                fd_api
                    .get_memory_fd_properties(DMA, owned.as_raw_fd(), &mut props)
                    .ok()?;
                let mut external = vk::ExternalMemoryBufferCreateInfo::default().handle_types(DMA);
                let desc = vk::BufferCreateInfo::default()
                    .size(bytes)
                    .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
                    .push_next(&mut external);
                let handle = raw.create_buffer(&desc, None).ok()?;
                let mut alloc = Allocation {
                    _device: device.clone(),
                    raw: raw.clone(),
                    queue: hal.raw_queue(),
                    family: hal.queue_family_index(),
                    handle,
                    memory: vk::DeviceMemory::null(),
                    wrapped: false,
                    acquired: false,
                    _client: client.clone(),
                };
                let req = raw.get_buffer_memory_requirements(handle);
                let mask = props.memory_type_bits & req.memory_type_bits;
                if mask == 0 || req.size > capacity as u64 {
                    return None;
                }
                let mut import = vk::ImportMemoryFdInfoKHR::default()
                    .handle_type(DMA)
                    .fd(owned.as_raw_fd());
                let info = vk::MemoryAllocateInfo::default()
                    .allocation_size(capacity as u64)
                    .memory_type_index(mask.trailing_zeros())
                    .push_next(&mut import);
                alloc.memory = raw.allocate_memory(&info, None).ok()?;
                let _ = owned.into_raw_fd();
                raw.bind_buffer_memory(handle, alloc.memory, 0).ok()?;
                Some(alloc)
            })
        }?;
        allocation.transfer(true).ok()?;
        allocation.acquired = true;
        // SAFETY: Buffer was created by this device for fragment read-only
        // storage, is producer-initialized, and remains bound for its lifetime.
        let buffer = unsafe {
            device.create_buffer_from_hal::<Vulkan>(
                wgpu::hal::vulkan::Device::buffer_from_raw(allocation.handle),
                &wgpu::BufferDescriptor {
                    label: Some("Vetrune DMA-BUF"),
                    size: bytes,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                },
            )
        };
        allocation.wrapped = true;
        Some(Self {
            _allocation: allocation,
            buffer,
            params: [width, height, stride / 4, code],
        })
    }
}
