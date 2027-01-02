use std::sync::Arc;

use super::{
    Image, Upscale, VK_D32_SFLOAT, VK_D32_SFLOAT_S8_UINT,
    dlss::{Frame, guides},
};

const FFX_HDR: u32 = 1 << 0;
const FFX_DISPLAY_RESOLUTION_MOTION: u32 = 1 << 1;
const FFX_JITTERED_MOTION: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_DEPTH_INFINITE: u32 = 1 << 4;
use crate::d3d12x::{backend, sync};
use crate::vk::dlssg::apex::{
    ANR_FLAG_AUTO_EXPOSURE, ANR_FLAG_DEPTH_INFINITE, ANR_FLAG_DEPTH_INVERTED, ANR_FLAG_IS_HDR,
    ANR_FLAG_MV_JITTERED, ANR_FLAG_MV_LOW_RES, ANR_FLAG_ROUGHNESS_PERCEPTUAL,
    ANR_ROUGHNESS_PACKED, AnrExtent2D, AnrFloat2, AnrFloat4x4, AnrResource, AnrRrEvalDesc,
    AnrSrEvalDesc, RrSession, SrSession, rr_available,
};
use crate::vk::dlssg::{OwnImage, barrier, image_barrier};
use crate::vk::ffi::*;
use crate::vk::{NativeImage, VkContext, VkError};

pub use crate::upscaler::{offer_apex as offer, request_apex as request};

/// ANR quality modes (1-to-1 with `AnrQualityMode` in `anr.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Quality {
    UltraPerformance = 0,
    Performance = 1,
    Balanced = 2,
    Quality = 3,
    UltraQuality = 4,
    Native = 5,
}

fn anr_flags(ffx: u32) -> u32 {
    let mut flags = ANR_FLAG_AUTO_EXPOSURE;
    if ffx & FFX_HDR != 0 {
        flags |= ANR_FLAG_IS_HDR;
    }
    if ffx & FFX_DISPLAY_RESOLUTION_MOTION == 0 {
        flags |= ANR_FLAG_MV_LOW_RES;
    }
    if ffx & FFX_JITTERED_MOTION != 0 {
        flags |= ANR_FLAG_MV_JITTERED;
    }
    if ffx & FFX_DEPTH_INVERTED != 0 {
        flags |= ANR_FLAG_DEPTH_INVERTED;
    }
    if ffx & FFX_DEPTH_INFINITE != 0 {
        flags |= ANR_FLAG_DEPTH_INFINITE;
    }
    flags
}

struct SampledView(&'static VkContext, VkImageView, Arc<NativeImage>);

impl Drop for SampledView {
    fn drop(&mut self) {
        unsafe { (self.0.dev.destroy_image_view)(self.0.device, self.1, std::ptr::null()) };
    }
}

struct InputView {
    image: VkImage,
    view: VkImageView,
    format: VkFormat,
    width: u32,
    height: u32,
    aspect: u32,
}

fn repaired_view(image: &OwnImage, desc: Image, format: VkFormat) -> InputView {
    InputView {
        image: image.image,
        view: image.view,
        format,
        width: desc.description[2],
        height: desc.description[3],
        aspect: VK_IMAGE_ASPECT_COLOR_BIT,
    }
}

fn sampled(
    ctx: &'static VkContext,
    cached: &mut Option<Arc<SampledView>>,
    image: Image,
    source: &Arc<NativeImage>,
) -> Result<InputView, String> {
    if source.effective_usage & VK_IMAGE_USAGE_SAMPLED_BIT == 0 {
        return Err("Apex NR SR input lacks sampled usage".into());
    }
    let format = source.format_info.vk_format;
    let aspect = match format {
        VK_D32_SFLOAT | VK_D32_SFLOAT_S8_UINT => VK_IMAGE_ASPECT_DEPTH_BIT,
        _ => VK_IMAGE_ASPECT_COLOR_BIT,
    };
    let width = image.description[2];
    let height = image.description[3];
    if source.desc.mip_levels == 1 && source.desc.array_layers == 1 {
        let view = if aspect == VK_IMAGE_ASPECT_DEPTH_BIT {
            source.depth_view.unwrap_or(source.default_view)
        } else {
            source.default_view
        };
        if view != 0 {
            *cached = None;
            return Ok(InputView {
                image: source.image,
                view,
                format,
                width,
                height,
                aspect,
            });
        }
    }
    if let Some(view) = cached
        && Arc::ptr_eq(&view.2, source)
    {
        return Ok(InputView {
            image: source.image,
            view: view.1,
            format,
            width,
            height,
            aspect,
        });
    }
    let usage = VkImageViewUsageCreateInfo {
        sType: VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO,
        pNext: std::ptr::null(),
        usage: VK_IMAGE_USAGE_SAMPLED_BIT,
    };
    let create = VkImageViewCreateInfo {
        sType: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        pNext: (&raw const usage).cast(),
        flags: 0,
        image: source.image,
        viewType: VK_IMAGE_VIEW_TYPE_2D,
        format,
        components: VkComponentMapping::default(),
        subresourceRange: VkImageSubresourceRange::whole(aspect, 1, 1),
    };
    let mut view = VK_NULL_HANDLE;
    VkError::check("Apex NR SR input view", unsafe {
        (ctx.dev.create_image_view)(ctx.device, &create, std::ptr::null(), &mut view)
    })
    .map_err(|why| why.to_string())?;
    *cached = Some(Arc::new(SampledView(ctx, view, source.clone())));
    Ok(InputView {
        image: source.image,
        view,
        format,
        width,
        height,
        aspect,
    })
}

fn guide_resource(info: crate::vk::ngx::NgxImageViewInfoVk) -> AnrResource {
    AnrResource::vk_image(
        info.image,
        info.image_view,
        info.format,
        info.width,
        info.height,
        info.subresource_range.aspectMask,
        VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
    )
}

pub struct Upscaler {
    ctx: &'static VkContext,
    quality: Quality,
    flags: u32,
    render: [u32; 2],
    output: [u32; 2],
    sr: Option<Arc<SrSession>>,
    rr: Option<Arc<RrSession>>,
    ray: Option<(guides::Native, guides::ApexRrGuard)>,
    last_rr: Option<bool>,
    sampled: [Option<Arc<SampledView>>; 3],
    scratch: Option<(VkFormat, [u32; 2], Arc<OwnImage>)>,
    frames: u64,
}

fn valid_dimensions(render: [u32; 2], output: [u32; 2]) -> Result<(), String> {
    if (0..2).any(|i| render[i] == 0 || output[i] == 0 || render[i] > output[i]) {
        return Err(format!(
            "Apex NR SR: unsupported dimensions {render:?} to {output:?}"
        ));
    }
    Ok(())
}

impl Upscaler {
    pub fn new(
        quality: Quality,
        context_flags: u32,
        render: [u32; 2],
        output: [u32; 2],
        reconstruct: bool,
    ) -> Result<Self, String> {
        valid_dimensions(render, output)?;
        let ctx = backend::get().ok_or("no Vulkan backend")?.ctx;
        let flags = anr_flags(context_flags);
        let sr = Arc::new(SrSession::new(ctx, render, output, quality as u32, flags)?);
        let ray = (reconstruct && rr_available())
            .then(|| (guides::Native::new(), guides::ApexRrGuard::new()));
        if reconstruct && ray.is_none() {
            tracing::warn!("Apex NR RR unavailable on this device, using Apex NR SR");
        }
        Ok(Self {
            ctx,
            quality,
            flags,
            render,
            output,
            sr: Some(sr),
            rr: None,
            ray,
            last_rr: None,
            sampled: Default::default(),
            scratch: None,
            frames: 0,
        })
    }

    pub fn needs_camera(&self) -> bool {
        self.ray.is_some()
    }

    fn scratch(&mut self, format: VkFormat, size: [u32; 2]) -> Result<Arc<OwnImage>, String> {
        if let Some((f, s, image)) = &self.scratch
            && (*f, *s) == (format, size)
        {
            return Ok(image.clone());
        }
        let image = Arc::new(OwnImage::new(
            self.ctx,
            size,
            format,
            VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
            VK_IMAGE_ASPECT_COLOR_BIT,
            "Apex NR SR aliased output",
        )?);
        self.scratch = Some((format, size, image.clone()));
        Ok(image)
    }

    pub fn record(&mut self, u: &Upscale, frame: &Frame) -> Result<(String, bool), String> {
        valid_dimensions(frame.render, frame.output)?;
        let ctx = self.ctx;
        let cmd = u.cmd;
        let [color, motion, depth] = u.inputs.as_ref().ok_or("missing Apex NR SR inputs")?;
        let destination = u.destination.as_ref().ok_or("missing Apex NR SR output")?;
        let flags = anr_flags(frame.context_flags);
        let mut reset = frame.reset || self.frames == 0;
        if self.output != frame.output
            || self.flags != flags
            || frame.render[0] > self.render[0]
            || frame.render[1] > self.render[1]
        {
            self.sr = None;
            self.rr = None;
            self.render = if self.output != frame.output {
                frame.render
            } else {
                [
                    self.render[0].max(frame.render[0]),
                    self.render[1].max(frame.render[1]),
                ]
            };
            self.output = frame.output;
            self.flags = flags;
            reset = true;
        }
        let guide_data = match self.ray.as_mut() {
            Some((ray, _)) => match ray.prepare_apex(u, frame) {
                Ok(data) => data,
                Err(why) => {
                    tracing::warn!(%why, "Apex NR RR guides failed, using Apex NR SR");
                    self.ray = None;
                    self.rr = None;
                    None
                }
            },
            None => None,
        };
        let mut use_rr = guide_data.is_some();
        if use_rr && self.rr.is_none() {
            match RrSession::new(
                ctx,
                self.render,
                frame.output,
                self.quality as u32,
                flags | ANR_FLAG_ROUGHNESS_PERCEPTUAL,
            ) {
                Ok(session) => {
                    self.rr = Some(Arc::new(session));
                    // Drop SR session once RR is live to save VRAM; recreated if guides vanish.
                    self.sr = None;
                }
                Err(why) => {
                    tracing::warn!(%why, "Apex NR RR unavailable, using Apex NR SR");
                    self.ray = None;
                    use_rr = false;
                }
            }
        }
        if !use_rr && self.sr.is_none() {
            self.sr = Some(Arc::new(SrSession::new(
                ctx,
                self.render,
                frame.output,
                self.quality as u32,
                flags,
            )?));
        }
        if self.last_rr != Some(use_rr) {
            reset = true;
        }
        let color_view = match &u.repaired[0] {
            Some(rep) => repaired_view(rep, u.color, VK_FORMAT_R16G16B16A16_SFLOAT),
            None => sampled(ctx, &mut self.sampled[0], u.color, color)?,
        };
        let depth_view = sampled(ctx, &mut self.sampled[1], u.depth, depth)?;
        let motion_view = match &u.repaired[1] {
            Some(rep) => repaired_view(rep, u.motion, VK_FORMAT_R16G16_SFLOAT),
            None => sampled(ctx, &mut self.sampled[2], u.motion, motion)?,
        };
        let inputs = [color_view, depth_view, motion_view];
        let out_format = if u.output_view != 0 {
            VK_FORMAT_R16G16B16A16_SFLOAT
        } else {
            destination.format_info.vk_format
        };
        let (out_image, out_view, out_size, scratch) = if inputs[0].image == u.output.image {
            let image = self.scratch(out_format, frame.output)?;
            (image.image, image.view, frame.output, Some(image))
        } else {
            let view = if u.output_view != 0 {
                u.output_view
            } else {
                destination
                    .typed_storage_view()
                    .map_err(|why| why.to_string())?
            };
            (
                u.output.image,
                view,
                [u.output.description[2], u.output.description[3]],
                None,
            )
        };
        sync::hold(
            cmd,
            (
                self.sr.clone(),
                self.rr.clone(),
                u.inputs.clone(),
                u.repaired.clone(),
                self.sampled.clone(),
                destination.clone(),
                scratch.clone(),
            ),
        );
        if let Some(first) = scratch.as_ref().and_then(|image| image.to_general()) {
            barrier(ctx, cmd, &[first]);
        }
        let transition = |from, to, rr_guides: Option<&crate::vk::ngx::Reconstruction>| {
            let mut list: smallvec::SmallVec<[VkImageMemoryBarrier2; 8]> =
                smallvec::SmallVec::new();
            for input in &inputs {
                let mut range = VkImageSubresourceRange::whole(input.aspect, 1, 1);
                if input.format == VK_D32_SFLOAT_S8_UINT {
                    range.aspectMask |= VK_IMAGE_ASPECT_STENCIL_BIT;
                }
                list.push(image_barrier(input.image, range, from, to));
            }
            if let Some(rr) = rr_guides {
                for g in rr
                    .materials
                    .into_iter()
                    .chain(rr.hit_distance)
                    .chain(rr.depth)
                {
                    list.push(image_barrier(g.image, g.subresource_range, from, to));
                }
            }
            barrier(ctx, cmd, &list);
        };
        let scale = frame.motion_scale.map(|v| if v == 0.0 { 1.0 } else { v });
        let pre_exposure = if frame.pre_exposure > 0.0 {
            frame.pre_exposure
        } else {
            1.0
        };
        let (camera_near, camera_far) = match (
            frame.near > 0.0 && frame.near.is_finite(),
            frame.far > 0.0 && frame.far.is_finite(),
        ) {
            (true, true) => (frame.near.min(frame.far), frame.near.max(frame.far)),
            (true, false) => (frame.near, 0.0),
            (false, true) => (frame.far, 0.0),
            (false, false) => (0.0, 0.0),
        };
        let rr_ref = if use_rr { guide_data.as_ref() } else { None };
        let depth_res = rr_ref
            .and_then(|rr| rr.depth)
            .map(guide_resource)
            .unwrap_or_else(|| {
                AnrResource::vk_image(
                    inputs[1].image,
                    inputs[1].view,
                    inputs[1].format,
                    inputs[1].width,
                    inputs[1].height,
                    inputs[1].aspect,
                    VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                )
            });
        let base = AnrSrEvalDesc {
            color: AnrResource::vk_image(
                inputs[0].image,
                inputs[0].view,
                inputs[0].format,
                inputs[0].width,
                inputs[0].height,
                inputs[0].aspect,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            ),
            depth: depth_res,
            motion_vectors: AnrResource::vk_image(
                inputs[2].image,
                inputs[2].view,
                inputs[2].format,
                inputs[2].width,
                inputs[2].height,
                inputs[2].aspect,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            ),
            output: AnrResource::vk_image(
                out_image,
                out_view,
                out_format,
                out_size[0],
                out_size[1],
                VK_IMAGE_ASPECT_COLOR_BIT,
                VK_IMAGE_LAYOUT_GENERAL,
            ),
            render_subrect: AnrExtent2D {
                width: frame.render[0],
                height: frame.render[1],
            },
            jitter_offset: AnrFloat2 {
                x: frame.jitter[0],
                y: frame.jitter[1],
            },
            motion_scale: AnrFloat2 {
                x: scale[0],
                y: scale[1],
            },
            pre_exposure,
            exposure_scale: 1.0,
            camera_near,
            camera_far,
            reset: u32::from(reset),
            ..Default::default()
        };
        transition(
            VK_IMAGE_LAYOUT_GENERAL,
            VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            rr_ref,
        );
        let (result, path_name) = if let (Some(rr_session), Some(rr)) = (self.rr.as_ref(), rr_ref) {
            let desc = AnrRrEvalDesc {
                base,
                normals: guide_resource(rr.materials[0]),
                diffuse_albedo: guide_resource(rr.materials[1]),
                specular_albedo: guide_resource(rr.materials[2]),
                specular_hit_distance: rr
                    .hit_distance
                    .map_or_else(AnrResource::default, guide_resource),
                roughness_mode: ANR_ROUGHNESS_PACKED,
                has_world_to_view: 1,
                world_to_view: AnrFloat4x4 {
                    m: rr.view.as_flattened().try_into().unwrap(),
                },
                has_view_to_clip: 1,
                view_to_clip: AnrFloat4x4 {
                    m: rr.projection.as_flattened().try_into().unwrap(),
                },
                ..Default::default()
            };
            // SAFETY: `cmd` is recording on `ctx`, all images/views/sessions are held via
            // `sync::hold` until GPU retirement, and inputs/guides were transitioned above.
            (unsafe { rr_session.evaluate(cmd, &desc) }, rr_session.path_name.clone())
        } else {
            let sr = self.sr.as_ref().ok_or("missing Apex NR SR session")?;
            // SAFETY: `cmd` is recording on `ctx`, all images/views/sessions are held via
            // `sync::hold` until GPU retirement, and inputs were transitioned above.
            (unsafe { sr.evaluate(cmd, &base) }, sr.path_name.clone())
        };
        transition(
            VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            VK_IMAGE_LAYOUT_GENERAL,
            rr_ref,
        );
        result?;
        if rr_ref.is_some() {
            super::raw::reconstructed();
        }
        if let Some(image) = scratch {
            let layers = VkImageSubresourceLayers::single(VK_IMAGE_ASPECT_COLOR_BIT, 0, 0);
            let copy = VkImageCopy2::whole(layers, layers, [out_size[0], out_size[1], 1]);
            unsafe {
                ctx.copy_image(
                    cmd,
                    (image.image, VK_IMAGE_LAYOUT_GENERAL),
                    (u.output.image, VK_IMAGE_LAYOUT_GENERAL),
                    &[copy],
                );
            }
            barrier(ctx, cmd, &[]);
        }
        self.last_rr = Some(rr_ref.is_some());
        self.frames += 1;
        Ok((path_name, rr_ref.is_some()))
    }
}
