//! GPU copy from the composed BGRA texture into a linear Vulkan DMA-BUF.
//! A slot is writable only after KMS has released the framebuffer reference.
use super::{Gpu, Result};
use crate::native::{
    import::Barrier,
    kms::{prime::PrimeFramebuffer, Scanout},
    Card,
};
use ash::{khr, vk};
use drm::buffer::DrmFourcc;
use std::{
    os::fd::{FromRawFd, OwnedFd},
    rc::Rc,
};
use wgpu::hal::api::Vulkan;

const DMA: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

struct Slot {
    raw: ash::Device,
    device: wgpu::Device,
    barrier: Barrier,
    memory: vk::DeviceMemory,
    buffer: Option<wgpu::Buffer>,
    fb: Option<Rc<PrimeFramebuffer>>,
    foreign: bool,
}
impl Drop for Slot {
    fn drop(&mut self) {
        // No asynchronous submit outlives copy(). wgpu owns the buffer
        // handle once wrapped. The KMS framebuffer has its own GEM reference.
        self.fb.take();
        unsafe {
            if let Some(buffer) = self.buffer.take() {
                drop(buffer);
            } else {
                self.raw.destroy_buffer(self.barrier.handle, None);
            }
            if self.memory != vk::DeviceMemory::null() {
                self.raw.free_memory(self.memory, None);
            }
        }
    }
}

impl Slot {
    fn new(gpu: &Gpu, card: &Card, width: u32, height: u32, stride: u32) -> Result<Self> {
        let (mut slot, fd) = Self::allocate(gpu, height, stride)?;
        slot.fb = Some(Rc::new(PrimeFramebuffer::new(
            card.clone(),
            fd,
            width,
            height,
            stride,
            DrmFourcc::Xrgb8888,
        )?));
        Ok(slot)
    }

    fn allocate(gpu: &Gpu, height: u32, stride: u32) -> Result<(Self, OwnedFd)> {
        let bytes = u64::from(stride) * u64::from(height);
        // SAFETY: use the selected DRM device and an allocation dedicated
        // to this export. Never export suballocated wgpu-managed memory.
        let (mut slot, fd) = unsafe {
            gpu.device.as_hal::<Vulkan, _, _>(|hal| -> Result<_> {
                let hal = hal.ok_or("Vulkan HAL unavailable")?;
                let raw = hal.raw_device();
                let instance = hal.shared_instance().raw_instance();
                let physical = hal.raw_physical_device();
                let mut props = vk::ExternalBufferProperties::default();
                instance.get_physical_device_external_buffer_properties(
                    physical,
                    &vk::PhysicalDeviceExternalBufferInfo::default()
                        .handle_type(DMA)
                        .usage(vk::BufferUsageFlags::TRANSFER_DST),
                    &mut props,
                );
                if !props
                    .external_memory_properties
                    .external_memory_features
                    .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
                {
                    return Err("linear DMA-BUF export unsupported".into());
                }
                let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(DMA);
                let handle = raw.create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(bytes)
                        .usage(vk::BufferUsageFlags::TRANSFER_DST)
                        .push_next(&mut ext),
                    None,
                )?;
                let mut slot = Self {
                    raw: raw.clone(),
                    device: gpu.device.clone(),
                    barrier: Barrier {
                        raw: raw.clone(),
                        queue: hal.raw_queue(),
                        family: hal.queue_family_index(),
                        handle,
                    },
                    memory: vk::DeviceMemory::null(),
                    buffer: None,
                    fb: None,
                    foreign: false,
                };
                let req = raw.get_buffer_memory_requirements(handle);
                let props = instance.get_physical_device_memory_properties(physical);
                let index = (0..props.memory_type_count)
                    .find(|&i| {
                        let flags = props.memory_types[i as usize].property_flags;
                        req.memory_type_bits & (1 << i) != 0
                            && flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                            && !flags.intersects(
                                vk::MemoryPropertyFlags::PROTECTED
                                    | vk::MemoryPropertyFlags::LAZILY_ALLOCATED,
                            )
                    })
                    .ok_or("no exportable local memory")?;
                let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(DMA);
                let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(handle);
                slot.memory = raw.allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(index)
                        .push_next(&mut dedicated)
                        .push_next(&mut export),
                    None,
                )?;
                raw.bind_buffer_memory(handle, slot.memory, 0)?;
                let fd = khr::external_memory_fd::Device::new(instance, raw).get_memory_fd(
                    &vk::MemoryGetFdInfoKHR::default()
                        .memory(slot.memory)
                        .handle_type(DMA),
                )?;
                Ok((slot, OwnedFd::from_raw_fd(fd)))
            })
        }?;
        // SAFETY: the handle is bound to this device for COPY_DST, and
        // remains owned by this slot until the last KMS flip completes.
        slot.buffer = Some(unsafe {
            gpu.device.create_buffer_from_hal::<Vulkan>(
                wgpu::hal::vulkan::Device::buffer_from_raw(slot.barrier.handle),
                &wgpu::BufferDescriptor {
                    label: Some("KMS DMA-BUF"),
                    size: bytes,
                    usage: wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            )
        });
        Ok((slot, fd))
    }

    fn copy(&mut self, gpu: &Gpu, texture: &wgpu::Texture, stride: u32) -> Result<()> {
        let access = vk::AccessFlags::TRANSFER_WRITE;
        let acquire = if self.foreign {
            Some(self.barrier.transfer(true, access)?)
        } else {
            None
        };
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: self.buffer.as_ref().unwrap(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        let index = gpu.queue.submit([encoder.finish()]);
        // No implicit fence is assumed on the KMS side. The ownership
        // release fence covers the texture copy as well as earlier draws.
        let release = self.barrier.transfer(false, access);
        self.device
            .poll(wgpu::PollType::WaitForSubmissionIndex(index))?;
        release?.wait()?;
        drop(acquire);
        self.foreign = true;
        Ok(())
    }
}

pub(super) struct Pair([Slot; 2]);
impl Pair {
    pub(super) fn new(gpu: &Gpu, card: &Card, w: u32, h: u32, stride: u32) -> Result<Self> {
        Ok(Self([
            Slot::new(gpu, card, w, h, stride)?,
            Slot::new(gpu, card, w, h, stride)?,
        ]))
    }

    pub(super) fn present(
        &mut self,
        gpu: &Gpu,
        texture: &wgpu::Texture,
        stride: u32,
        scanout: &mut Scanout,
        independent: bool,
    ) -> Result<bool> {
        if !scanout.poll_flip(!independent)? {
            return Ok(false);
        }
        let Some(slot) = self
            .0
            .iter_mut()
            .find(|s| Rc::strong_count(s.fb.as_ref().unwrap()) == 1)
        else {
            return Ok(false);
        };
        slot.copy(gpu, texture, stride)?;
        scanout.present_prime(slot.fb.as_ref().unwrap().clone(), independent)
    }
}
