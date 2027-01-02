use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use pengvin_probe::Mutex;

use super::dlss::guides;
use super::{DXGI_R16G16B16A16_FLOAT, fresh_image};
use crate::d3d12x::{backend, sync};
use crate::upscaler::Provider;
use crate::vk::NativeImage;
use crate::vk::compute::Storage;
use crate::vk::ffi::*;

const GROUP: u32 = 8;
const SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/steady.raw.spv"));
const SPV_SANITIZED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/steady_sanitized.raw.spv"));
const SPV_STRANDS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/steady_strands.raw.spv"));

const SPV_GUIDED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/steady_guided.raw.spv"));

type GuidedPass = Storage<7, 0, 12, 6>;
type Pass = Storage<3, 0, 0, 2>;
type StrandsPass = Storage<5, 0, 0, 4>;

// Last push word of View in steady.comp.
const FLAGS: usize = 11;
const FLAG_STEADY_LIGHTS: u32 = 1;
const FLAG_SANITIZE: u32 = 2;
const FLAG_HISTORY: u32 = 4;
const FLAG_RENDER_PIXEL_MOTION: u32 = 8;

pengvin_core::switch!(
    STEADY_LIGHTS = "dev.gpu.steady_lights", Always, Live,
    "Upscalers get a light smaller than a pixel held down as the title's own TAAU does, so distant lights stay steady."
);

static SMOOTHER_HAIR: AtomicBool = AtomicBool::new(false);

/// Whether FSR 4 gets hair with the dots it is drawn with blended along the strands, so it stays smooth in motion.
pub fn smoother_hair(on: bool) {
    SMOOTHER_HAIR.store(on, Ordering::Relaxed);
}

/// What tells hair apart and how it moves, from the surfaces drawn with `depth` and `motion`.
struct Hair {
    surface: Arc<NativeImage>,
    motion: Arc<NativeImage>,
    guide: Option<Guide>,
}

struct Guide {
    pass: &'static GuidedPass,
    normal: Arc<NativeImage>,
    strand: Arc<NativeImage>,
    axes: [u32; 12],
    history: Option<super::hair_history::Pass>,
}

impl Hair {
    fn history(&self) -> Option<&super::hair_history::Pass> {
        self.guide.as_ref()?.history.as_ref()
    }

    fn of(
        color: &NativeImage, depth_source: &Arc<NativeImage>, motion: VkImage,
        frame: &super::camera::Projection, provider: Provider, graphics: bool,
    ) -> Option<Self> {
        let depth = depth_source.image;
        if crate::d3d12x::fine_hair::width().is_some() {
            let scale = (0.5 * frame.fov).tan();
            if [color.desc.width, color.desc.height] != frame.render || !scale.is_finite() || scale <= 0.0 || frame.output.contains(&0) {
                return None;
            }
            let [_, up, right, forward] = super::camera::hair_view(depth, motion, frame)?;
            let [surface, normal, strand, motion] = guides::hair_materials(depth, motion, frame.render)?;
            // Choose the ordinary upscaler input if the driver cannot run this optional pass.
            static GUIDED: OnceLock<Option<GuidedPass>> = OnceLock::new();
            let ctx = backend::get()?.ctx;
            let pass = GUIDED.get_or_init(|| {
                GuidedPass::new(ctx, SPV_GUIDED, "steady distant lights, defined hair")
                    .inspect_err(|why| tracing::warn!(%why, "Geometry-guided hair unavailable"))
                    .ok()
            }).as_ref()?;
            let aspect = frame.output[0] as f32 / frame.output[1] as f32;
            let mut axes = [
                right[0], right[1], right[2], scale * aspect,
                up[0], up[1], up[2], scale,
                forward[0], forward[1], forward[2], 0.0,
            ].map(f32::to_bits);
            if frame.render_pixel_motion {
                axes[FLAGS] |= FLAG_RENDER_PIXEL_MOTION;
            }
            let history = if graphics { super::hair_history::Pass::prepare(depth_source, frame) } else { None };
            return Some(Self { surface, motion, guide: Some(Guide { pass, normal, strand, axes, history }) });
        }
        if provider != Provider::Fsr4 || !SMOOTHER_HAIR.load(Ordering::Relaxed) {
            return None;
        }
        guides::ask();
        let size = [color.desc.width, color.desc.height];
        let [surface, _, _, motion] = guides::lighting_materials(crate::frame::current(), Some(depth), Some(motion), size)?;
        Some(Self { surface, motion, guide: None })
    }
}

pub(super) struct Lights {
    hair: Option<Hair>,
    color: Arc<NativeImage>,
    exposure: Arc<NativeImage>,
    steady_lights: bool,
    pub(super) steadied: Arc<NativeImage>,
    spatial: Arc<Spatial>,
    pub(super) sanitized: bool,
}

impl Lights {
    pub(super) fn of(
        graphics: bool, provider: Provider, color: &Arc<NativeImage>, exposure: Option<&Arc<NativeImage>>,
        depth: &Arc<NativeImage>, motion: VkImage, frame: &super::camera::Projection,
    ) -> Option<Self> {
        if !guides::sampled_2d(color) {
            return None;
        }
        let hair = Hair::of(color, depth, motion, frame, provider, graphics);
        let exposure = exposure.filter(|e| STEADY_LIGHTS.on() && guides::sampled_2d(e));
        let steady_lights = exposure.is_some();
        // Some providers supply no exposure. Only the guided shader can skip that read.
        // Keep its unused descriptor valid by binding the colour view there too.
        let exposure = exposure.or_else(|| hair.as_ref()?.guide.as_ref().map(|_| color))?;
        let spatial = image(color.desc.width, color.desc.height, graphics)?;
        let history = hair.as_ref().and_then(Hair::history);
        let steadied = history.map_or(&spatial.image, |pass| &pass.result).clone();
        let sanitized = super::sanitize_inputs(provider);
        Some(Self { hair, color: Arc::clone(color), exposure: Arc::clone(exposure), steady_lights, steadied, spatial, sanitized })
    }

    pub(super) fn shutter_guide(&self) -> Option<Arc<NativeImage>> {
        self.hair.as_ref()?.history()?.shutter_guide()
    }

    pub(super) fn record(&mut self, cmd: VkCommandBuffer) -> Result<(), String> {
        let ctx = backend::get().ok_or("no Vulkan backend")?.ctx;
        let d = &self.steadied.desc;
        let groups = [d.width.div_ceil(GROUP), d.height.div_ceil(GROUP), 1];
        if let Some(Hair { surface, motion, guide }) = self.hair.take() {
            if let Some(Guide { pass, normal, strand, mut axes, history }) = guide {
                // Preserve the provider's colour handling outside hair, even without exposure.
                if self.steady_lights { axes[FLAGS] |= FLAG_STEADY_LIGHTS; }
                if self.sanitized { axes[FLAGS] |= FLAG_SANITIZE; }
                if history.is_some() { axes[FLAGS] |= FLAG_HISTORY; }
                let views = [
                    self.color.default_view, self.exposure.default_view, surface.default_view, motion.default_view,
                    normal.default_view, strand.default_view, self.spatial.target,
                ];
                sync::memory_barrier(cmd);
                // SAFETY: all six sampled views match the bindings in steady.comp, the output is a
                // storage view and the command buffer retains the images through completion.
                unsafe { pass.dispatch(cmd, views, [], axes, groups) };
                sync::memory_barrier(cmd);
                if let Some(history) = history {
                    history.record(cmd, groups, &self.spatial.image, &surface, &motion, &self.color);
                }
                sync::hold(cmd, (Arc::clone(&self.color), Arc::clone(&self.exposure), Arc::clone(&self.spatial), surface, motion, normal, strand));
                static FIRST: std::sync::Once = std::sync::Once::new();
                FIRST.call_once(|| tracing::info!(?groups, "Geometry-guided hair active"));
                return Ok(());
            }
            static PASS: OnceLock<Result<StrandsPass, String>> = OnceLock::new();
            let pass = PASS
                .get_or_init(|| Storage::new(ctx, SPV_STRANDS, "steady distant lights, smooth hair").map_err(|why| why.to_string()))
                .as_ref()
                .map_err(Clone::clone)?;
            let views =
                [self.color.default_view, self.exposure.default_view, surface.default_view, motion.default_view, self.spatial.target];
            sync::memory_barrier(cmd);
            unsafe { pass.dispatch(cmd, views, [], [], groups) };
            sync::memory_barrier(cmd);
            sync::hold(cmd, (Arc::clone(&self.color), Arc::clone(&self.exposure), Arc::clone(&self.spatial), surface, motion));
            return Ok(());
        }
        static PASSES: [OnceLock<Result<Pass, String>>; 2] = [const { OnceLock::new() }; 2];
        let pass = PASSES[usize::from(self.sanitized)]
            .get_or_init(|| {
                let (code, label) = if self.sanitized {
                    (SPV_SANITIZED, "steady distant lights, sanitized")
                } else {
                    (SPV, "steady distant lights")
                };
                Storage::new(ctx, code, label).map_err(|why| why.to_string())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        sync::memory_barrier(cmd);
        unsafe { pass.dispatch(cmd, [self.color.default_view, self.exposure.default_view, self.spatial.target], [], [], groups) };
        sync::memory_barrier(cmd);
        sync::hold(cmd, (Arc::clone(&self.color), Arc::clone(&self.exposure), Arc::clone(&self.spatial)));
        Ok(())
    }
}

// Only the pool and outstanding commands hold Spatial. An upscaler can keep
// the underlying image for cached descriptors long after a command retires.
struct Spatial {
    image: Arc<NativeImage>,
    target: VkImageView,
}

fn image(width: u32, height: u32, graphics: bool) -> Option<Arc<Spatial>> {
    // Graphics lists share one queue, so their barriers order reuse of a single
    // image. Compute lists can run concurrently. Only lend them an image once
    // every command holding it has retired, keeping at most three for reuse.
    static GRAPHICS: Mutex<Vec<Arc<Spatial>>> = Mutex::new(Vec::new());
    static COMPUTE: Mutex<Vec<Arc<Spatial>>> = Mutex::new(Vec::new());
    let pool = if graphics { &GRAPHICS } else { &COMPUTE };
    let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
    pool.retain(|s| [s.image.desc.width, s.image.desc.height] == [width, height]);
    let spatial = if let Some(s) = pool.iter().find(|s| graphics || Arc::strong_count(s) == 1) {
        s.clone()
    } else {
        let image = fresh_image(width, height, DXGI_R16G16B16A16_FLOAT, "the upscaler's colour with steady lights")?;
        let target = image.typed_storage_view().ok()?;
        let spatial = Arc::new(Spatial { image, target });
        if pool.len() < 3 {
            pool.push(spatial.clone());
        }
        spatial
    };
    spatial.image.note_use();
    Some(spatial)
}
