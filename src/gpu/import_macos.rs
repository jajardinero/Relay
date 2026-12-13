//! VideoToolbox pictures brought to the GPU. Apple silicon shares one memory between CPU and
//! GPU, so the NV12 planes are copied straight from the locked `CVPixelBuffer` into two
//! textures (luma `R8`, chroma `RG8`) that the shared conversion shaders sample, as on Linux.
use anyhow::ensure;

use super::GpuContext;
use crate::session::gfx::hw::HardwareFrame;

pub struct Imported {
    pub planes: Vec<wgpu::Texture>,
}

impl Imported {
    /// Uploaded textures need no ownership transfer, unlike Vulkan's foreign DMA-BUFs.
    pub fn acquire(&self, _encoder: &mut wgpu::CommandEncoder) {}
    pub fn release(&self, _encoder: &mut wgpu::CommandEncoder) {}
}

pub fn import(context: &GpuContext, frame: &HardwareFrame) -> anyhow::Result<Imported> {
    let locked = frame.planes()?;
    let mut planes = Vec::with_capacity(2);
    for index in 0..2 {
        let plane = locked.plane(index)?;
        let format = if index == 0 {
            wgpu::TextureFormat::R8Unorm
        } else {
            wgpu::TextureFormat::Rg8Unorm
        };
        if index == 0 {
            ensure!(
                plane.width >= frame.desc.width && plane.height >= frame.desc.height,
                "VideoToolbox luma plane smaller than its picture"
            );
        }
        let size = wgpu::Extent3d {
            width: plane.width,
            height: plane.height,
            depth_or_array_layers: 1,
        };
        let texture = context.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("VideoToolbox plane"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Queued writes land before the next submission, which is the conversion's.
        context.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            plane.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(plane.bytes_per_row),
                rows_per_image: Some(plane.height),
            },
            size,
        );
        planes.push(texture);
    }
    Ok(Imported { planes })
}
