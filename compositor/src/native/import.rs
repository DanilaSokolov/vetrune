//! Import linear single-plane DMA-BUFs as read-only Vulkan storage buffers.
//! A VkBuffer has no image-layout transition that could discard client data.
//! Raw submissions run on the seat, serialized with each worker's queue.
use super::Result;
use ash::{ext, khr, vk};
use smithay::backend::{
    allocator::{Buffer as _, Fourcc, Modifier},
    renderer::utils::Buffer,
};
use smithay::wayland::dmabuf::get_dmabuf;
use std::{
    cell::RefCell,
    collections::VecDeque,
    os::fd::{AsRawFd, IntoRawFd},
    sync::{Arc, Mutex},
};
use wgpu::hal::api::Vulkan;

const DMA: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
const MAX_PENDING: usize = 64;

#[derive(Clone)]
pub(crate) struct Route {
    pub(crate) device: wgpu::Device,
    pub(crate) gate: Option<Arc<Mutex<()>>>,
}

// All raw command pools live through completion. The acquire and release
// barriers are submitted on the very queue wgpu uses for its reads.
pub(super) struct PendingTransfer {
    raw: ash::Device,
    pool: vk::CommandPool,
    fence: vk::Fence,
}
impl PendingTransfer {
    pub(super) fn wait(self) -> Result<()> {
        // SAFETY: both the fence and the queue belong to the retained device.
        unsafe {
            self.raw.wait_for_fences(&[self.fence], true, u64::MAX)?;
        }
        Ok(())
    }
    fn ready(&self) -> bool {
        // SAFETY: the owning allocation retains the logical device.
        matches!(
            unsafe { self.raw.get_fence_status(self.fence) },
            Ok(true) | Err(vk::Result::ERROR_DEVICE_LOST)
        )
    }
}
impl Drop for PendingTransfer {
    fn drop(&mut self) {
        // Normally reaped after completion. Wait only during teardown, a
        // resource-pressure fallback or an error while constructing the import.
        unsafe {
            if !self.ready() {
                match self.raw.wait_for_fences(&[self.fence], true, u64::MAX) {
                    Ok(()) | Err(vk::Result::ERROR_DEVICE_LOST) => (),
                    Err(_) => {
                        let _ = self.raw.device_wait_idle();
                    }
                }
            }
            self.raw.destroy_fence(self.fence, None);
            self.raw.destroy_command_pool(self.pool, None);
        }
    }
}

struct PendingRelease {
    acquire: PendingTransfer,
    release: PendingTransfer,
    // Keep the wgpu buffer itself alive. Its raw VkBuffer appears in both
    // barriers, including the one after the final texture binding is dropped.
    buffer: Option<wgpu::Buffer>,
    raw: ash::Device,
    _device: wgpu::Device,
    handle: vk::Buffer,
    memory: vk::DeviceMemory,
    _client: Buffer,
}
impl PendingRelease {
    fn complete(&self) -> bool {
        self.release.ready() && self.acquire.ready()
    }
    fn finish(mut self) {
        drop(self.release);
        drop(self.acquire);
        // SAFETY: both barriers and preceding draws completed. wgpu owns
        // the wrapped buffer handle, never the imported memory.
        unsafe {
            if let Some(buffer) = self.buffer.take() {
                drop(buffer);
            } else {
                self.raw.destroy_buffer(self.handle, None);
            }
            self.raw.free_memory(self.memory, None);
        }
    }
}

thread_local! {
    static PENDING: RefCell<VecDeque<PendingRelease>> = const { RefCell::new(VecDeque::new()) };
    static HELD: RefCell<Vec<HeldImport>> = const { RefCell::new(Vec::new()) };
}

struct HeldImport {
    import: Arc<Imported>,
    gate: Arc<Mutex<()>>,
}

fn defer(release: PendingRelease) {
    // Bound retained client buffers even when the device falls behind.
    PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        if pending.len() >= MAX_PENDING {
            pending.pop_front().unwrap().finish();
        }
        pending.push_back(release);
    });
}

pub(crate) fn pending() -> bool {
    // Keep polling unsignalled releases even when no new input arrives.
    PENDING.with(|list| !list.borrow().is_empty())
        || HELD.with(|list| {
            list.borrow().iter().any(|held| {
                Arc::strong_count(&held.import) == 1 && Arc::strong_count(&held.import.token) == 1
            })
        })
}

pub(crate) fn poll_pending() {
    HELD.with(|held| {
        let mut held = held.borrow_mut();
        let mut index = 0;
        while index < held.len() {
            let ready = {
                let item = &held[index];
                Arc::strong_count(&item.import) == 1 && Arc::strong_count(&item.import.token) == 1
            };
            if !ready {
                index += 1;
                continue;
            }
            let gate = Arc::clone(&held[index].gate);
            if let Ok(_guard) = gate.try_lock().or_else(|e| match e {
                std::sync::TryLockError::Poisoned(err) => Ok(err.into_inner()),
                _ => Err(()),
            }) {
                let item = held.swap_remove(index);
                drop(item.import);
            } else {
                index += 1;
            };
        }
    });
    PENDING.with(|list| {
        let mut list = list.borrow_mut();
        // Transfers from multiple devices can complete out of submission order.
        let mut index = 0;
        while index < list.len() {
            if !list[index].complete() {
                index += 1;
                continue;
            }
            list.remove(index).unwrap().finish();
        }
    })
}

// Constructed before the renderer, so exit and error paths both drain after
// every cached layer and presentation target has released its last owner.
pub(crate) struct Drain;
impl Drop for Drain {
    fn drop(&mut self) {
        HELD.with(|held| {
            for item in held.take() {
                let _guard = item.gate.lock().unwrap_or_else(|e| e.into_inner());
                drop(item.import);
            }
        });
        PENDING.with(|list| {
            for entry in list.take() {
                entry.finish();
            }
        });
    }
}

pub(super) fn open(adapter: &wgpu::Adapter) -> Option<(wgpu::Device, wgpu::Queue)> {
    let desc = crate::render::timing::descriptor(adapter);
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
    wrapped: Option<wgpu::Buffer>,
    acquire_pending: Option<PendingTransfer>,
    _client: Buffer,
}
impl Allocation {
    fn transfer(&self, acquire: bool) -> Result<PendingTransfer> {
        Barrier {
            raw: self.raw.clone(),
            queue: self.queue,
            family: self.family,
            handle: self.handle,
        }
        .transfer(acquire, vk::AccessFlags::SHADER_READ)
    }
}

pub(super) struct Barrier {
    pub(super) raw: ash::Device,
    pub(super) queue: vk::Queue,
    pub(super) family: u32,
    pub(super) handle: vk::Buffer,
}
impl Barrier {
    pub(super) fn transfer(&self, acquire: bool, read: vk::AccessFlags) -> Result<PendingTransfer> {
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
        // SAFETY: the pool is private to this submission and is retained by the
        // returned fence record. The acquire command is submitted to the same
        // queue that wgpu uses, so queue order places it before later client
        // reads. The release command is appended after all wgpu work and is
        // drained before ownership is returned to the client.
        unsafe {
            let pool = self.raw.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(self.family),
                None,
            )?;
            let submit = |fence| -> Result<()> {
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
                    fence,
                )?;
                Ok(())
            };
            let fence = self
                .raw
                .create_fence(&vk::FenceCreateInfo::default(), None)
                .inspect_err(|_| self.raw.destroy_command_pool(pool, None))?;
            if let Err(error) = submit(fence) {
                self.raw.destroy_fence(fence, None);
                self.raw.destroy_command_pool(pool, None);
                return Err(error);
            }
            Ok(PendingTransfer {
                raw: self.raw.clone(),
                pool,
                fence,
            })
        }
    }
}
impl Drop for Allocation {
    fn drop(&mut self) {
        if let Some(acquire) = self.acquire_pending.take() {
            match self.transfer(false) {
                Ok(release) => {
                    defer(PendingRelease {
                        acquire,
                        release,
                        raw: self.raw.clone(),
                        _device: self._device.clone(),
                        handle: self.handle,
                        memory: self.memory,
                        buffer: self.wrapped.take(),
                        _client: self._client.clone(),
                    });
                    return;
                }
                Err(error) => {
                    eprintln!("Vetrune Vulkan: release barrier failed: {error}");
                    // No release fence to wait on. Quiesce this device before
                    // freeing a buffer that may still be referenced by draws.
                    unsafe {
                        let _ = self.raw.device_wait_idle();
                    }
                    drop(acquire);
                }
            }
        }
        unsafe {
            if let Some(buffer) = self.wrapped.take() {
                drop(buffer);
            } else {
                self.raw.destroy_buffer(self.handle, None);
            }
            if self.memory != vk::DeviceMemory::null() {
                self.raw.free_memory(self.memory, None);
            }
        }
    }
}

// Commit blockers handle explicit sync. Also check the implicit fence
// before handing an allocation to Vulkan or a KMS plane.
pub(super) fn ready(fd: std::os::fd::BorrowedFd<'_>) -> bool {
    let mut poll = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll borrows one live descriptor and never waits on a client.
    (unsafe { libc::poll(&mut poll, 1, 0) }) == 1 && poll.revents == libc::POLLIN
}

pub(crate) struct Imported {
    // Drop the wgpu handle before freeing imported memory. The allocation
    // remains in the same thread-local synchronization domain.
    pub(crate) buffer: wgpu::Buffer,
    _allocation: Allocation,
    pub(crate) params: [u32; 4],
    pub(crate) token: Arc<()>,
}
impl Imported {
    pub(crate) fn matches(&self, route: &Route) -> bool {
        self._allocation._device == route.device
    }

    pub(crate) fn new(
        route: &Route,
        client: &Buffer,
        width: u32,
        height: u32,
    ) -> Option<Arc<Self>> {
        // A route gate serializes raw Vulkan import and destruction with the
        // worker that owns the same external-memory device. If it is busy,
        // fall back to the caller's normal import path rather than blocking
        // the compositor thread.
        let _gate = match route.gate.as_ref() {
            Some(gate) => Some(gate.try_lock().ok()?),
            None => None,
        };
        let device = &route.device;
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
        if !ready(fd) {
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
                    wrapped: None,
                    acquire_pending: None,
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
        allocation.acquire_pending = Some(allocation.transfer(true).ok()?);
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
        allocation.wrapped = Some(buffer.clone());
        let imported = Arc::new(Self {
            buffer,
            _allocation: allocation,
            params: [width, height, stride / 4, code],
            token: Arc::new(()),
        });
        if let Some(gate) = route.gate.clone() {
            HELD.with(|held| {
                held.borrow_mut().push(HeldImport {
                    import: Arc::clone(&imported),
                    gate,
                });
            });
        }
        Some(imported)
    }
}
