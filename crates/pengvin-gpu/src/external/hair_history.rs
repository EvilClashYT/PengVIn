//! Stabilize the brightness of moving hair after filtering along strands.
//! Each frame keeps motion, depth, filtered brightness and recent changes in brightness.
use std::sync::{Arc, OnceLock};

use pengvin_probe::Mutex;

use super::{
    DXGI_R16G16B16A16_FLOAT, camera::Projection, dlss::guides, fresh_image, upscaler_dispatches,
};
use crate::d3d12x::{backend, sync};
use crate::vk::NativeImage;
use crate::vk::compute::Storage;
use crate::vk::ffi::*;

type Kernel = Storage<10, 0, 3, 7>;
const SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hair_history.raw.spv"));

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

#[derive(Clone)]
struct History {
    detail: Arc<NativeImage>,
    changes: Arc<NativeImage>,
}

#[derive(Clone, Copy)]
struct Frame {
    sequence: u64,
    jitter: [f32; 2],
    output: [u32; 2],
}

struct Cache {
    buffers: [History; 2],
    result: Arc<NativeImage>,
    last: Option<Frame>,
}

pub(super) struct Pass {
    kernel: &'static Kernel,
    depth: Arc<NativeImage>,
    buffers: [History; 2],
    pub(super) result: Arc<NativeImage>,
    targets: [VkImageView; 3],
    constants: [u32; 3],
    current: Frame,
}

impl Pass {
    pub(super) fn prepare(depth: &Arc<NativeImage>, frame: &Projection) -> Option<Self> {
        if !frame.render_pixel_motion {
            return None;
        }
        let jitter = frame.jitter;
        if !jitter.iter().all(|v| v.is_finite() && v.abs() <= 1.0) {
            return None;
        }
        let format = depth.format_info.vk_format;
        if !matches!(
            format as u32,
            super::VK_D32_SFLOAT_S8_UINT | super::VK_D32_SFLOAT | super::VK_R32_SFLOAT
        ) {
            return None;
        }
        let depth = guides::sampled(depth.clone(), format as i32, frame.render)?;
        let ctx = backend::get()?.ctx;
        static KERNEL: OnceLock<Option<Kernel>> = OnceLock::new();
        let kernel = KERNEL
            .get_or_init(|| Kernel::new(ctx, SPV, "moving hair detail").ok())
            .as_ref()?;
        // As with the spatial pass, reuse is ordered on the graphics queue. Commands
        // retain their own references if a change of size replaces this set.
        let mut slot = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if slot
            .as_ref()
            .is_none_or(|c| [c.result.desc.width, c.result.desc.height] != frame.render)
        {
            // Release the previous size before allocating five replacement images.
            *slot = None;
            let [w, h] = frame.render;
            let make = |name| fresh_image(w, h, DXGI_R16G16B16A16_FLOAT, name);
            // Only two channels are needed. Fall back to four on devices that
            // cannot write RG8 directly from a compute shader.
            const DXGI_R8G8_UNORM: u32 = 49;
            const DXGI_R8G8B8A8_UNORM: u32 = 28;
            let usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT;
            let format = if crate::vk::image::view_usage(ctx, VK_FORMAT_R8G8_UNORM, usage, false) == usage {
                DXGI_R8G8_UNORM
            } else {
                DXGI_R8G8B8A8_UNORM
            };
            let history = || {
                Some(History {
                    detail: make("hair detail")?,
                    changes: fresh_image(w, h, format, "hair brightness changes")?,
                })
            };
            *slot = Some(Cache {
                buffers: [history()?, history()?],
                result: make("colour with steady hair detail")?,
                last: None,
            });
        }
        let cache = slot.as_mut()?;
        let current = Frame { sequence: upscaler_dispatches(), jitter, output: frame.output };
        let mut constants = [0; 3];
        if let Some(last) = cache.last.take()
            && last.sequence.wrapping_add(1) == current.sequence
            && last.output == current.output
            && !frame.reset
        {
            // The title samples at pixel centre minus jitter. Motion is already
            // in render pixels and points back to the unjittered previous view.
            constants = [
                (last.jitter[0] - jitter[0]).to_bits(),
                (last.jitter[1] - jitter[1]).to_bits(),
                1,
            ];
        }
        let targets = [
            cache.buffers[1].detail.typed_storage_view().ok()?,
            cache.result.typed_storage_view().ok()?,
            cache.buffers[1].changes.typed_storage_view().ok()?,
        ];
        let images = cache.buffers.iter().flat_map(|h| [&h.detail, &h.changes]);
        for image in images.chain([&cache.result]) {
            if image.default_view == 0 {
                return None;
            }
            image.note_use();
        }
        let pass = Self {
            kernel,
            depth,
            buffers: cache.buffers.clone(),
            result: cache.result.clone(),
            targets,
            constants,
            current,
        };
        cache.buffers.swap(0, 1);
        Some(pass)
    }

    pub(super) fn record(
        self,
        cmd: VkCommandBuffer,
        groups: [u32; 3],
        spatial: &NativeImage,
        surface: &NativeImage,
        motion: &NativeImage,
        source: &NativeImage,
    ) {
        let views = [
            spatial.default_view,
            surface.default_view,
            motion.default_view,
            self.depth.default_view,
            self.buffers[0].detail.default_view,
            self.buffers[0].changes.default_view,
            source.default_view,
            self.targets[0],
            self.targets[1],
            self.targets[2],
        ];
        // SAFETY: the directional pass has just made its writes visible. It holds
        // spatial, source, surface and motion. The command retains the remaining images below.
        unsafe { self.kernel.dispatch(cmd, views, [], self.constants, groups) };
        sync::memory_barrier(cmd);
        // Preparation can be abandoned, for example if the spatial pass has no
        // target. Only a recorded pass makes the next frame eligible for reuse.
        if let Some(cache) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && Arc::ptr_eq(&cache.buffers[0].detail, &self.buffers[1].detail)
        {
            cache.last = Some(self.current);
        }
        sync::hold(cmd, self);
    }
}

impl Pass {
    pub(super) fn shutter_guide(&self) -> Option<Arc<NativeImage>> {
        (self.constants[2] != 0).then(|| self.buffers[1].detail.clone())
    }
}

/// Apply a short exposure across the moving hair and gaps between strands.
/// This runs on the title's packed FSR 4 output on the graphics queue.
pub(super) fn shutter(
    cmd: VkCommandBuffer,
    output: &Arc<NativeImage>,
    guide: Arc<NativeImage>,
    frame: &Projection,
) -> Option<()> {
    let [w, h] = frame.output;
    let usage = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_STORAGE_BIT;
    if [output.desc.width, output.desc.height] != [w, h]
        || output.desc.image_type != VK_IMAGE_TYPE_2D
        || output.desc.array_layers != 1
        || output.desc.samples != 1
        || output.effective_usage & usage != usage
        || output.format_info.vk_format as u32 != super::VK_E5B9G9R9_UFLOAT
        || !output.allows_view_format(VK_FORMAT_R32_UINT)
        || output.format_info.storage_view_format != VK_FORMAT_R32_UINT
    {
        return None;
    }
    let ctx = backend::get()?.ctx;
    let source = output.storage_view(0, 0).ok()?;
    static KERNEL: OnceLock<Option<Storage<3, 0, 2, 1>>> = OnceLock::new();
    let kernel = KERNEL
        .get_or_init(|| {
            Storage::new(
                ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/hair_shutter.raw.spv")),
                "moving hair exposure",
            )
            .ok()
        })
        .as_ref()?;
    static TARGET: Mutex<Option<Arc<NativeImage>>> = Mutex::new(None);
    let mut slot = TARGET.lock().unwrap_or_else(|e| e.into_inner());
    if slot
        .as_ref()
        .is_none_or(|t| [t.desc.width, t.desc.height] != [w, h])
    {
        *slot = None;
        *slot = fresh_image(w, h, super::DXGI_R32_UINT, "hair exposure");
    }
    let scratch = slot.as_ref()?.clone();
    drop(slot);
    scratch.note_use();
    let target = scratch.typed_storage_view().ok()?;
    let views = [guide.default_view, source, target];
    let groups = [w.div_ceil(8), h.div_ceil(8), 1];
    let layers = VkImageSubresourceLayers::single(VK_IMAGE_ASPECT_COLOR_BIT, 0, 0);
    let region = VkImageCopy2::whole(layers, layers, [w, h, 1]);
    sync::memory_barrier(cmd);
    // SAFETY: disjoint 32-bit storage views cover the full output. The shader
    // writes every pixel, and both images stay live through the ordered copy.
    unsafe { kernel.dispatch(cmd, views, [], frame.jitter.map(f32::to_bits), groups) };
    sync::memory_barrier(cmd);
    unsafe {
        ctx.copy_image(
            cmd,
            (scratch.image, VK_IMAGE_LAYOUT_GENERAL),
            (output.image, VK_IMAGE_LAYOUT_GENERAL),
            &[region],
        )
    };
    sync::memory_barrier(cmd);
    sync::hold(cmd, (guide, scratch, output.clone()));
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(w, h, "Hair exposure active at 40% shutter"));
    Some(())
}
