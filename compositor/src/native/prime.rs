//! PRIME framebuffer ownership for a Vulkan image exported as a DMA-BUF.
//!
//! This module deliberately does not import a DMA-BUF into wgpu.  Wgpu hides
//! the Vulkan image allocation, and pretending that an arbitrary DMA-BUF is a
//! `SurfaceTexture` would make the lifetime of the KMS framebuffer unsafe.
//! The Vulkan side must export an image and hand its `OwnedFd` to
//! [`PrimeFramebuffer::new`].  The returned object keeps the GEM handle,
//! framebuffer and fd alive until the page flip has completed.

use drm::{
    buffer::{Buffer as DrmBuffer, DrmFourcc, Handle},
    control::{framebuffer, Device as ControlDevice},
};
use std::{
    io,
    os::fd::{AsFd, OwnedFd},
};

use super::super::Card;

/// A single-plane linear PRIME buffer suitable for a legacy KMS primary plane.
/// The fd must refer to a buffer with the same dimensions, format and pitch.
pub(in crate::native) struct PrimeFramebuffer {
    pub(in crate::native) card: Card,
    pub(in crate::native) framebuffer: framebuffer::Handle,
    handle: Handle,
    fd: OwnedFd,
    size: (u32, u32),
    pitch: u32,
    format: DrmFourcc,
}

struct PrimeBuffer {
    size: (u32, u32),
    pitch: u32,
    format: DrmFourcc,
    handle: Handle,
}

impl DrmBuffer for PrimeBuffer {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn format(&self) -> DrmFourcc {
        self.format
    }
    fn pitch(&self) -> u32 {
        self.pitch
    }
    fn handle(&self) -> Handle {
        self.handle
    }
}

impl PrimeFramebuffer {
    /// Import a Vulkan-exported DMA-BUF into a KMS framebuffer.
    ///
    /// This is metadata-only.  It does not map or copy pixels on the CPU.  A
    /// failure means that the caller should keep using the existing KMS-copy
    /// path.  `Xrgb8888` is the only format accepted by the dumb primary path
    /// today, which avoids accidentally presenting an alpha or tiled buffer.
    pub(in crate::native) fn new(
        card: Card,
        fd: OwnedFd,
        width: u32,
        height: u32,
        pitch: u32,
        format: DrmFourcc,
    ) -> io::Result<Self> {
        if width == 0
            || height == 0
            || pitch < width.saturating_mul(4)
            || format != DrmFourcc::Xrgb8888
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported PRIME framebuffer",
            ));
        }
        let handle = card.prime_fd_to_buffer(fd.as_fd())?;
        let buffer = PrimeBuffer {
            size: (width, height),
            pitch,
            format,
            handle,
        };
        let framebuffer = match card.add_framebuffer(&buffer, 24, 32) {
            Ok(framebuffer) => framebuffer,
            Err(error) => {
                let _ = card.close_buffer(handle);
                return Err(error);
            }
        };
        Ok(Self {
            card,
            framebuffer,
            handle,
            fd,
            size: (width, height),
            pitch,
            format,
        })
    }

    pub(in crate::native) fn size(&self) -> (u32, u32) {
        self.size
    }
    pub(in crate::native) fn pitch(&self) -> u32 {
        self.pitch
    }
    pub(in crate::native) fn format(&self) -> DrmFourcc {
        self.format
    }
}

impl Drop for PrimeFramebuffer {
    fn drop(&mut self) {
        let _ = self.card.destroy_framebuffer(self.framebuffer);
        let _ = self.card.close_buffer(self.handle);
        // Keep the order explicit. The fd is the reference exported by the
        // producer and may be needed by the driver until the GEM handle is
        // closed. It is closed automatically after this destructor returns.
        let _ = self.fd.as_fd();
    }
}
