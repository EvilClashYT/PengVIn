use std::sync::OnceLock;

use pengvin_shader::{
    Addresses, CompiledShader, Descriptors, HostGfx, LiteralSamplerSlot, ShaderOptions, ShaderStage, Target,
    Wave64, spirv::NvkFeatures,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Architecture {
    Rdna2,
    Rdna3,
    Rdna4,
    /// NVK where images are read by the numbers the engine keeps in the title's slots.
    Nvk,
    /// NVK where the card reads the title's own descriptor heap.
    NvkHeap,
    Arc,
}

impl Architecture {
    fn of(target: &Target) -> Option<Self> {
        if !target.fast_shaders && !target.automatic_shaders {
            return None;
        }
        if target.on_nvk() {
            let heap = target.nvk_features.has(NvkFeatures::TEXTURE_MIRROR);
            return Some(if heap { Self::NvkHeap } else { Self::Nvk });
        }
        if arc::runs_on(target) {
            return Some(Self::Arc);
        }
        match (target.nvidia_shapes, target.addresses, target.descriptors) {
            (false, Addresses::Identity, Descriptors::Raw) => Some(match target.gfx {
                HostGfx::Gfx10_1 => return None,
                HostGfx::Gfx10_3 => Self::Rdna2,
                HostGfx::Gfx11 => Self::Rdna3,
                HostGfx::Gfx12 => Self::Rdna4,
            }),
            _ => None,
        }
    }
}

struct Shader {
    architectures: &'static [Architecture],
    name: &'static str,
    stage: ShaderStage,
    matches: fn(&[u8], &ShaderOptions) -> bool,
    // Physical local size for kernels that process the same logical group with more lanes.
    workgroup_size: Option<[u32; 3]>,
    lds_dwords: u32,
    uses_raw_desc: bool,
    uses_demote: bool,
    explicit: bool,
    automatic: bool,
    streamed: bool,
    lays: bool,
    // The program's own samplers on NVK and Arc, as the title writes them, by the number of their specialization constant.
    samplers: &'static [[u32; 4]],
    variants: &'static [Variant],
}

struct Pair {
    architectures: &'static [Architecture],
    producer_stage: ShaderStage,
    producer_len: usize,
    producer: &'static str,
    pixel_len: usize,
    pixel: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PushLayout {
    Plain,
    MeshRows,
    QuadMask,
    DispatchRows,
}

struct Variant {
    wave64: Option<Wave64>,
    push: PushLayout,
    ftz: Option<bool>,
    bytes: &'static str,
    validation: &'static str,
    hash: &'static OnceLock<blake3::Hash>,
    compiles: &'static OnceLock<bool>,
}

impl Variant {
    fn bytes(&self) -> &'static [u8] {
        crate::embedded_assets::get(self.bytes)
    }

    fn validation(&self) -> &'static [u8] {
        crate::embedded_assets::get(self.validation)
    }

    fn hash(&self) -> blake3::Hash {
        *self.hash.get_or_init(|| blake3::hash(self.bytes()))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Module {
    shader: &'static Shader,
    variant: &'static Variant,
}

impl std::fmt::Debug for Module {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.shader.name)
    }
}

#[allow(unused_macros)]
macro_rules! modules {
    ($name:ident; $( ($stem:literal, $args:expr, $wave64:expr, $push:ident) => [$(($suffix:literal, $ftz:expr $(, $strip:literal)?)),+], )+) => {
        &[$($({
            static HASH: OnceLock<blake3::Hash> = OnceLock::new();
            static COMPILES: OnceLock<bool> = OnceLock::new();
            Variant {
                wave64: $wave64,
                push: PushLayout::$push,
                ftz: $ftz,
                bytes: concat!(stringify!($name), $stem, $suffix, ".spv"),
                validation: concat!(stringify!($name), $stem, $suffix, $($strip,)? ".spv"),
                hash: &HASH,
                compiles: &COMPILES,
            }
        },)+)+]
    };
}

mod animated_foliage;
mod antialias;
pub(super) mod arc;
mod cache_copy;
mod cascade;
mod compute;
mod deferred_textured_alpha_clip_mesh;
mod deferred_textured_alpha_clip_pixel;
mod deferred_textured_terrain_normal_tint_mesh;
mod depth_processing;
mod disocclusion;
mod fluid_projection;
mod foliage;
mod foliage_meshlets;
mod foliage_pixels;
mod linear_depth_skin;
mod material_tiles;
mod matmul;
mod output_composite;
mod people;
mod precision_volume;
mod prop_foliage_deferred_mesh_gfx103;
mod radix_scatter;
mod ray_bin_offsets;
mod s13;
mod temporal_mirror;
mod temporal_resolve;
mod terrain_material;
mod tiled_lighting;
mod transform_skin_d;
mod transmission_blur;
mod vehicle;
mod vehicle_nodeform_gfx103;
mod vehicle_nodeform_pixel;
mod vehicle_pixel;
mod vehicle_skin4_gfx103;
mod world_transform_mesh;

macro_rules! shaders {
    (@group) => { None };
    (@group $group:expr) => { Some($group) };
    (@streamed Stream) => { true };
    (@streamed $($lanes:ident)?) => { false };
    (@samplers) => { &[] };
    (@samplers $samplers:expr) => { $samplers };
    (@check compute::$program:ident) => { |code, opts| compute::$program.matches(code, opts) };
    (@check tiled_lighting::$program:ident) => { |code, opts| tiled_lighting::$program.matches(code, opts) };
    (@check $module:ident::$check:ident) => { $module::$check };
    ($($name:ident($($build:tt)*) {
        stage: $stage:ident $(($lanes:ident, $math:ident))?,
        matches: $module:ident::$check:ident,
        architectures: $architectures:expr,
        $(workgroup_size: $group:expr,)?
        lds_dwords: $lds_dwords:expr,
        uses_raw_desc: $uses_raw_desc:expr,
        $(uses_demote: $uses_demote:expr,)?
        $(explicit: $explicit:expr,)?
        $(automatic: $automatic:expr,)?
        $(lays: $lays:expr,)?
        $(samplers: $samplers:expr,)?
    })*) => {
        static SHADERS: &[Shader] = &[
            $(Shader {
                name: stringify!($name),
                stage: ShaderStage::$stage,
                matches: shaders!(@check $module::$check),
                variants: variants!($stage $(($lanes, $math))?, modules, $name),
                architectures: $architectures,
                workgroup_size: shaders!(@group $($group)?),
                lds_dwords: $lds_dwords,
                uses_raw_desc: $uses_raw_desc,
                uses_demote: false $(|| $uses_demote)?,
                explicit: false $(|| $explicit)?,
                automatic: false $(|| $automatic)?,
                streamed: shaders!(@streamed $($lanes)?),
                lays: false $(|| $lays)?,
                samplers: shaders!(@samplers $($samplers)?),
            },)*
        ];
    };
}

include!("registry.rs");

pub(super) use temporal_resolve::fix_low_gi;

static PAIRS: &[Pair] = &[
    Pair {
        architectures: &[Architecture::Rdna2],
        producer_stage: ShaderStage::Mesh,
        producer_len: 4376,
        producer: "deferred_textured_alpha_clip_mesh",
        pixel_len: 4760,
        pixel: "deferred_textured_alpha_clip_pixel",
    },
    Pair {
        architectures: &[Architecture::Rdna4],
        producer_stage: ShaderStage::Mesh,
        producer_len: 4376,
        producer: "deferred_textured_alpha_clip_mesh_gfx12",
        pixel_len: 4760,
        pixel: "deferred_textured_alpha_clip_pixel_gfx12",
    },
];

fn select_shader(
    shader: &'static Shader,
    architecture: Architecture,
    code: &[u8],
    opts: &ShaderOptions,
) -> Option<Module> {
    if code.is_empty()
        || opts.entry_point != "main"
        || opts.dispatch_threads
        || shader.lays != (opts.stage == ShaderStage::Pixel && opts.ps_unused_channels == u32::MAX)
        || shader.streamed != (opts.stage == ShaderStage::Mesh && opts.target.mesh_via_compute)
        || opts.mesh_draws
        || opts.variants.is_some()
        || opts.harness.is_some()
        || opts.probe.is_some()
        || opts.full_buffers
        || opts.card_range.is_some()
        || opts.card_check.is_some()
    {
        return None;
    }
    let push = match (opts.stage, opts.mesh_rows, opts.target.quad_mask_word && !opts.no_hidden_pixels) {
        (ShaderStage::Compute, false, _) if opts.dispatch_rows => PushLayout::DispatchRows,
        (ShaderStage::Mesh, true, _) => PushLayout::MeshRows,
        (_, true, _) => return None,
        (ShaderStage::Pixel, false, true) => PushLayout::QuadMask,
        _ => PushLayout::Plain,
    };
    if shader.stage != opts.stage
        || (opts.target.automatic_shaders && !shader.automatic)
        || !shader.architectures.contains(&architecture)
        || !(shader.matches)(code, opts)
    {
        return None;
    }
    let variant = shader.variants.iter().find(|v| {
        v.push == push
            && v.wave64
                .is_none_or(|wave| opts.wave64 && wave == opts.target.wave64)
            && v.ftz
                .is_none_or(|ftz| ftz == opts.target.declares_f32_flush())
    })?;
    Some(Module { shader, variant })
}

fn select_in(shaders: &'static [Shader], code: &[u8], opts: &ShaderOptions) -> Option<Module> {
    let architecture = Architecture::of(&opts.target)?;
    shaders
        .iter()
        .filter(|shader| !shader.explicit)
        .find_map(|shader| select_shader(shader, architecture, code, opts))
}

pub(super) fn select(code: &[u8], opts: &ShaderOptions) -> Option<Module> {
    let module = select_in(SHADERS, code, opts)?;
    if module.on_arc() {
        arc::chosen(module.shader.name);
    }
    Some(module)
}

pub(super) fn steps(module: &Module, code: &[u8], opts: &ShaderOptions) -> Option<[Module; 2]> {
    let architecture = Architecture::of(&opts.target)?;
    let step = |name: &str| {
        SHADERS
            .iter()
            .filter(|shader| shader.name.strip_prefix(module.shader.name) == Some(name))
            .find_map(|shader| select_shader(shader, architecture, code, opts))
    };
    Some([step("_branches")?, step("_wind")?])
}

pub(super) fn measuring(code: &[u8], opts: &ShaderOptions) -> Option<Module> {
    let architecture = Architecture::of(&opts.target)?;
    SHADERS
        .iter()
        .filter(|shader| shader.name.starts_with("antialias_measuring"))
        .find_map(|shader| select_shader(shader, architecture, code, opts))
}

fn select_pair_in(
    shaders: &'static [Shader],
    pairs: &[Pair],
    producer_code: &[u8],
    producer_opts: &ShaderOptions,
    pixel_code: &[u8],
    pixel_opts: &ShaderOptions,
) -> Option<(Module, Module)> {
    let architecture = Architecture::of(&producer_opts.target)?;
    if Architecture::of(&pixel_opts.target) != Some(architecture) {
        return None;
    }
    pairs.iter().find_map(|pair| {
        if !pair.architectures.contains(&architecture)
            || pair.producer_stage != producer_opts.stage
            || pixel_opts.stage != ShaderStage::Pixel
            || pair.producer_len != producer_code.len()
            || pair.pixel_len != pixel_code.len()
        {
            return None;
        }
        let producer = shaders.iter().find(|s| s.name == pair.producer)?;
        let pixel = shaders.iter().find(|s| s.name == pair.pixel)?;
        let prod_mod = select_shader(producer, architecture, producer_code, producer_opts)?;
        let px_mod = select_shader(pixel, architecture, pixel_code, pixel_opts)?;
        Some((prod_mod, px_mod))
    })
}

pub(super) fn select_pair(
    producer_code: &[u8],
    producer_opts: &ShaderOptions,
    pixel_code: &[u8],
    pixel_opts: &ShaderOptions,
) -> Option<(Module, Module)> {
    select_pair_in(
        SHADERS,
        PAIRS,
        producer_code,
        producer_opts,
        pixel_code,
        pixel_opts,
    )
}

/// Of Arc's programs, or of all the others.
pub(super) fn hash(automatic: bool, arc: bool) -> Option<blake3::Hash> {
    if SHADERS.is_empty() {
        return None;
    }
    let mut h = blake3::Hasher::new();
    let shaders = SHADERS
        .iter()
        .filter(|s| s.architectures.contains(&Architecture::Arc) == arc);
    for shader in shaders.filter(|s| !automatic || s.automatic) {
        h.update(shader.name.as_bytes());
        h.update(&[0]);
        for variant in shader.variants {
            h.update(Module { shader, variant }.hash().as_bytes());
        }
    }
    Some(h.finalize())
}

impl Module {
    fn on_arc(&self) -> bool {
        self.shader.architectures.contains(&Architecture::Arc)
    }

    pub(super) fn hash(&self) -> blake3::Hash {
        let bytes = self.variant.hash();
        if self.shader.samplers.is_empty() {
            return bytes;
        }
        let mut h = blake3::Hasher::new();
        h.update(bytes.as_bytes());
        for word in self.shader.samplers.as_flattened() {
            h.update(&word.to_le_bytes());
        }
        h.finalize()
    }

    pub(super) fn compiles(&self, opts: &ShaderOptions) -> bool {
        *self.variant.compiles.get_or_init(|| {
            self.compile(opts)
                .inspect_err(|why| tracing::error!(module = ?self, %why, "our own shader is no module of the driver's, its draws keep the title's program"))
                .is_ok()
        })
    }

    pub(super) fn compile(&self, opts: &ShaderOptions) -> Result<CompiledShader, String> {
        let strip = opts.strip_custom_ext_for_validation;
        let bytes = if strip { self.variant.validation() } else { self.variant.bytes() };
        let mut words: Vec<u32> = bytes.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect();
        let mut literal_samplers = Vec::new();
        if opts.target.on_nvk() {
            let module = pengvin_shader::lift(&words)?;
            for (number, word_offset) in module.specialized {
                let ssharp = *self.shader.samplers.get(number as usize).ok_or_else(|| format!("no sampler {number}"))?;
                literal_samplers.push(LiteralSamplerSlot { ssharp, compare: ssharp[0] >> 12 & 7 != 0, word_offset });
            }
            words = module.words;
        } else if self.on_arc() {
            literal_samplers = arc::sampler_slots(&words, self.shader.samplers);
        }
        Ok(CompiledShader {
            stage: self.shader.stage,
            words,
            entry_point: opts.entry_point.clone(),
            workgroup_size: self.shader.workgroup_size.unwrap_or(opts.workgroup_size),
            lds_dwords: self.shader.lds_dwords,
            uses_raw_desc: self.shader.uses_raw_desc && !strip,
            uses_bvh64: false,
            uses_demote: self.shader.uses_demote || self.variant.push == PushLayout::QuadMask,
            wave64: opts.wave64,
            harness_points: Vec::new(),
            literal_samplers,
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// NVK as the backend sets it up, with images read by number or from the title's own heap.
    pub(in crate::d3d12x) fn nvk_target(heap: bool) -> Target {
        Target {
            lane_ir: true,
            image_handles: true,
            nvk_features: NvkFeatures(if heap { NvkFeatures::TEXTURE_MIRROR } else { 0 }),
            ..crate::vk::host::nvk_target(7)
        }
    }

    #[test]
    fn the_terrain_meshes_lift_for_both_ways_nvk_reads_images() {
        for (name, architecture) in [
            ("deferred_textured_terrain_normal_tint_mesh_nvk", Architecture::Nvk),
            ("deferred_textured_terrain_normal_tint_mesh_nvk_heap", Architecture::NvkHeap),
            ("deferred_textured_terrain_normal_tint_sway_mesh_nvk", Architecture::Nvk),
            ("deferred_textured_terrain_normal_tint_sway_mesh_nvk_heap", Architecture::NvkHeap),
        ] {
            let target = nvk_target(architecture == Architecture::NvkHeap);
            assert!(Architecture::of(&target) == Some(architecture), "{name}");
            let shader = SHADERS.iter().find(|shader| shader.name == name).unwrap();
            assert!(shader.architectures == [architecture] && !shader.streamed && !shader.explicit, "{name}");
            let [variant] = shader.variants else { panic!("{name}: one module") };
            let opts = ShaderOptions { stage: ShaderStage::Mesh, target, workgroup_size: [128, 1, 1], ..ShaderOptions::default() };
            let compiled = Module { shader, variant }.compile(&opts).unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!(compiled.workgroup_size, [32, 1, 1], "{name}");
            assert!(!compiled.uses_raw_desc, "{name}");
            let samplers: Vec<_> = compiled.literal_samplers.iter().map(|slot| (slot.ssharp, slot.compare)).collect();
            assert_eq!(samplers, [([0x92, 0x00c0_0000, 0x1400_0000, 0], false)], "{name}");
        }
    }
}

#[cfg(test)]
mod world_transform_tests {
    use super::*;

    /// NVK as the backend sets it up, with images read by number or from the title's own heap.
    pub(in crate::d3d12x) fn nvk_target(heap: bool) -> Target {
        Target {
            lane_ir: true,
            image_handles: true,
            nvk_features: NvkFeatures(if heap { NvkFeatures::TEXTURE_MIRROR } else { 0 }),
            ..crate::vk::host::nvk_target(7)
        }
    }

    #[test]
    fn the_world_transform_meshes_lift_for_both_ways_nvk_reads_images() {
        let programs = ["_wind"];
        for (program, gathers) in programs.map(|program| (program, program == "_wind")) {
            for (suffix, architecture) in [("nvk", Architecture::Nvk), ("nvk_heap", Architecture::NvkHeap)] {
                let name = format!("world_transform{program}_{suffix}");
                let target = nvk_target(architecture == Architecture::NvkHeap);
                assert!(Architecture::of(&target) == Some(architecture), "{name}");
                let shader = SHADERS.iter().find(|shader| shader.name == name).unwrap();
                assert!(shader.architectures == [architecture] && !shader.streamed && !shader.explicit, "{name}");
                let [variant] = shader.variants else { panic!("{name}: one module") };
                let opts = ShaderOptions { stage: ShaderStage::Mesh, target, workgroup_size: [128, 1, 1], ..ShaderOptions::default() };
                let compiled = Module { shader, variant }.compile(&opts).unwrap_or_else(|why| panic!("{name}: {why}"));
                assert_eq!(compiled.workgroup_size, [32, 1, 1], "{name}");
                assert!(!compiled.uses_raw_desc, "{name}");
                let samplers: Vec<_> = compiled.literal_samplers.iter().map(|slot| (slot.ssharp, slot.compare)).collect();
                let gather = ([0x92, 0x00c0_0000, 0x1400_0000, 0], false);
                assert_eq!(samplers, if gathers { vec![gather] } else { vec![] }, "{name}");
            }
        }
    }
}

#[cfg(test)]
mod linear_depth_skin_tests {
    use super::*;

    pub(in crate::d3d12x) fn nvk_target(heap: bool) -> Target {
        Target {
            lane_ir: true,
            image_handles: true,
            nvk_features: NvkFeatures(if heap { NvkFeatures::TEXTURE_MIRROR } else { 0 }),
            ..crate::vk::host::nvk_target(7)
        }
    }

    #[test]
    fn linear_depth_skin_modules_lift_as_direct_meshes() {
        for (heap, arch, architecture) in [
            (false, "nvk", Architecture::Nvk),
            (true, "nvk_heap", Architecture::NvkHeap),
        ] {
            let target = nvk_target(heap);
            assert!(Architecture::of(&target) == Some(architecture));
            let opts = ShaderOptions { stage: ShaderStage::Mesh, target, ..ShaderOptions::default() };
            for stem in ["linear_depth_skin", "linear_depth_skin_alpha_clip"] {
                let name = format!("{stem}_{arch}");
                let shader = SHADERS.iter().find(|shader| shader.name == name).unwrap();
                assert!(shader.architectures == [architecture] && !shader.streamed && !shader.explicit);
                let [variant] = shader.variants else { panic!("{name} must have one module") };
                let compiled = Module { shader, variant }.compile(&opts).unwrap();
                assert_eq!(compiled.stage, ShaderStage::Mesh);
                assert_eq!(compiled.workgroup_size, [32, 1, 1]);
                assert_eq!(compiled.lds_dwords, 1536);
                assert!(!compiled.uses_raw_desc);
                let [gather] = compiled.literal_samplers.as_slice() else { panic!("{name} must have one literal sampler") };
                assert_eq!(gather.ssharp, [0x92, 0x00c0_0000, 0x1400_0000, 0]);
                assert!(!gather.compare);
            }
        }
    }
}

#[cfg(test)]
mod transform_skin_tests {
    use super::*;

    pub(in crate::d3d12x) fn nvk_target(heap: bool) -> Target {
        Target {
            lane_ir: true,
            image_handles: true,
            nvk_features: NvkFeatures(if heap { NvkFeatures::TEXTURE_MIRROR } else { 0 }),
            ..crate::vk::host::nvk_target(7)
        }
    }

    #[test]
    fn transform_skin_d_lifts_as_a_direct_mesh_on_both_nvk_targets() {
        for (heap, name, architecture) in [
            (false, "transform_skin_d_nvk", Architecture::Nvk),
            (true, "transform_skin_d_nvk_heap", Architecture::NvkHeap),
        ] {
            let target = nvk_target(heap);
            assert!(Architecture::of(&target) == Some(architecture));
            let shader = SHADERS.iter().find(|shader| shader.name == name).unwrap();
            assert!(shader.architectures == [architecture] && !shader.streamed && !shader.explicit);
            let [variant] = shader.variants else { panic!("{name} must have one module") };
            let opts = ShaderOptions { stage: ShaderStage::Mesh, target, ..ShaderOptions::default() };
            let compiled = Module { shader, variant }.compile(&opts).unwrap();
            assert_eq!(compiled.stage, ShaderStage::Mesh);
            assert_eq!(compiled.workgroup_size, [32, 1, 1]);
            assert!(!compiled.uses_raw_desc);
            let [gather] = compiled.literal_samplers.as_slice() else { panic!("{name} must have one gather sampler") };
            assert_eq!(gather.ssharp, [0x92, 0x00c0_0000, 0x1400_0000, 0]);
            assert!(!gather.compare);
        }
    }
}

#[cfg(test)]
mod ray_bin_tests {
    use super::*;

    const RAY_BIN_NVK: [(&str, NvkFeatures); 2] = [
        ("ray_bin_offsets_nvk", NvkFeatures(0)),
        ("ray_bin_offsets_nvk_heap", NvkFeatures(NvkFeatures::TEXTURE_MIRROR)),
    ];

    #[test]
    fn ray_bin_offsets_nvk_modules_lift() {
        for (name, _) in RAY_BIN_NVK {
            let shader = SHADERS.iter().find(|shader| shader.name == name).unwrap();
            let [variant] = shader.variants else {
                panic!("{name} should have one module");
            };
            let words = crate::vk::shader_words(variant.bytes());
            let lifted = pengvin_shader::lift(&words).unwrap_or_else(|err| panic!("{name}: {err}"));
            assert!(!lifted.words.is_empty());
            assert!(lifted.specialized.is_empty());
        }
    }

    #[test]
    #[ignore = "reads the title's shaders.rpf from PENGVIN_TEST_GAME or config.toml's game"]
    fn shipped_ray_bin_offsets_selects_nvk_modules() {
        use crate::d3d12x::{first_use, shipped::Shipped};
        use pengvin_shader::{
            fspx_compute_slices,
            spirv::{program_id, table_cbv_resources},
        };

        let game = std::env::var_os("PENGVIN_TEST_GAME")
            .map(std::path::PathBuf::from)
            .or_else(|| pengvin_core::paths::configured("game"))
            .expect("PENGVIN_TEST_GAME or game in config.toml");
        let db = Shipped::open(&game).unwrap();
        let entry = (0..db.compute_count())
            .map(|index| db.compute(index).unwrap())
            .find(|entry| program_id(entry.code) == 0xdfd3007e)
            .expect("shipped dfd3007e program");
        let flags = first_use::roots()[&entry.source()];
        let program = fspx_compute_slices(entry.packet, entry.hash, entry.code, entry.meta, flags).unwrap();
        let mut opts = ShaderOptions::from_native(&program);
        opts.table_cbvs = table_cbv_resources(&program.used).into();
        opts.target = crate::vk::host::nvk_target(7);
        opts.target.lane_ir = true;
        opts.target.image_handles = true;
        opts.target.fast_shaders = true;
        opts.target.automatic_shaders = false;
        let code = program.patched_code();
        for (name, features) in RAY_BIN_NVK {
            opts.target.nvk_features = features;
            let module = select(&code, &opts).unwrap_or_else(|| panic!("{name} was not selected"));
            assert_eq!(module.shader.name, name);
            let shader = module.compile(&opts).unwrap();
            assert_eq!(shader.workgroup_size, [64, 1, 1]);
            assert_eq!(shader.lds_dwords, 1553);
            assert!(!shader.uses_raw_desc);
        }
    }
}

#[cfg(test)]
mod fog_march_tests {
    use super::*;
    use crate::d3d12x::shipped::Shipped;
    use pengvin_core::switch::{self, Host};
    use pengvin_shader::spirv::{StageInputs, program_id, translate_gfx10_to_spirv};

    struct FogMarch {
        program: u32,
        kernel: compute::Kernel,
        /// For `Architecture::Nvk` and `Architecture::NvkHeap`.
        names: [&'static str; 2],
        samplers: &'static [[u32; 4]],
    }

    const FOG_MARCHES: [FogMarch; 6] = [
        FogMarch { program: 0x5707_1f64, kernel: compute::FOG_MARCH_CLEAR, names: ["fog_march_clear_nvk", "fog_march_clear_nvk_heap"], samplers: FOG_MARCH_CLEAR_SAMPLERS },
        FogMarch { program: 0xb62e_062a, kernel: compute::FOG_MARCH_CLEAR_LOCAL, names: ["fog_march_clear_local_nvk", "fog_march_clear_local_nvk_heap"], samplers: FOG_MARCH_CLEAR_SAMPLERS },
        FogMarch { program: 0x3489_092f, kernel: compute::FOG_MARCH, names: ["fog_march_nvk", "fog_march_nvk_heap"], samplers: FOG_MARCH_SAMPLERS },
        FogMarch { program: 0x7415_700a, kernel: compute::FOG_MARCH_LOCAL, names: ["fog_march_local_nvk", "fog_march_local_nvk_heap"], samplers: FOG_MARCH_SAMPLERS },
        FogMarch { program: 0xfc60_24b1, kernel: compute::FOG_MARCH_CLEAR_16, names: ["fog_march_clear_16_nvk", "fog_march_clear_16_nvk_heap"], samplers: FOG_MARCH_CLEAR_SAMPLERS },
        FogMarch { program: 0xa829_9766, kernel: compute::FOG_MARCH_CLEAR_LOCAL_17, names: ["fog_march_clear_local_17_nvk", "fog_march_clear_local_17_nvk_heap"], samplers: FOG_MARCH_CLEAR_SAMPLERS },
    ];

    fn nvk() -> Target {
        Target {
            addresses: Addresses::Direct,
            descriptors: Descriptors::Indexed,
            nvk_ir: true,
            lane_ir: true,
            image_handles: true,
            ..Target::default()
        }
    }

    fn compares(samplers: &[[u32; 4]]) -> Vec<([u32; 4], bool)> {
        samplers.iter().map(|&s| (s, s[0] == 0x3092)).collect()
    }

    fn lift_fog_marches() {
        for march in &FOG_MARCHES {
            for (name, architecture) in march.names.into_iter().zip([Architecture::Nvk, Architecture::NvkHeap]) {
                let shader = SHADERS.iter().find(|shader| shader.name == name).unwrap();
                assert!(shader.architectures == [architecture], "{name}");
                let [variant] = shader.variants else { panic!("{name}: expected one variant") };
                let opts = ShaderOptions { stage: ShaderStage::Compute, target: nvk(), workgroup_size: [8, 4, 1], ..ShaderOptions::default() };
                let module = Module { shader, variant }.compile(&opts).unwrap_or_else(|why| panic!("{name}: {why}"));
                assert_eq!(module.workgroup_size, [8, 4, 1], "{name}");
                assert_eq!(module.lds_dwords, 1016, "{name}");
                let mut samplers: Vec<_> = module.literal_samplers.iter().map(|s| (s.ssharp, s.compare)).collect();
                samplers.sort_unstable();
                let mut expected = compares(march.samplers);
                expected.sort_unstable();
                assert_eq!(samplers, expected, "{name}");
            }
        }
    }

    #[test]
    fn fog_march_modules_lift() {
        lift_fog_marches();
    }

    #[test]
    #[ignore = "reads the title's shaders.rpf from PENGVIN_TEST_GAME"]
    fn fog_march_modules_lift_and_match_shipped_programs() {
        lift_fog_marches();
        let game = std::env::var_os("PENGVIN_TEST_GAME").expect("PENGVIN_TEST_GAME is the title's directory");
        let archive = Shipped::open(std::path::Path::new(&game)).unwrap();
        let mut seen = [false; FOG_MARCHES.len()];
        for index in 0..archive.compute_count() {
            let cs = archive.compute(index).unwrap();
            let id = program_id(cs.code);
            let Some(which) = FOG_MARCHES.iter().position(|march| march.program == id) else { continue };
            let march = &FOG_MARCHES[which];
            let prog = pengvin_shader::fspx_compute_slices(cs.packet, cs.hash, cs.code, cs.meta, None).unwrap();
            let opts = ShaderOptions { target: nvk(), ..StageInputs::for_pipeline(&prog).into_options(prog.stage) };
            for (k, other) in FOG_MARCHES.iter().enumerate() {
                assert_eq!(other.kernel.recognizes(cs.code, &opts), k == which, "{id:08x} at entry {index} against {:08x}", other.program);
            }
            if std::mem::replace(&mut seen[which], true) {
                continue;
            }
            let stock = translate_gfx10_to_spirv(cs.code, &opts).unwrap();
            let samplers: Vec<_> = stock.literal_samplers.iter().map(|s| (s.ssharp, s.compare)).collect();
            assert_eq!(samplers, compares(march.samplers), "{id:08x}: original sampler order");

            // The registry picks our module for the program on each layout, and only with the switch on.
            let picks = |host| {
                switch::install(host, &Default::default());
                let picked = [0, NvkFeatures::TEXTURE_MIRROR].map(|features| {
                    let target = Target { fast_shaders: true, nvk_features: NvkFeatures(features), ..nvk() };
                    select(cs.code, &ShaderOptions { target, ..opts.clone() }).map(|module| module.shader.name)
                });
                switch::install(Host::Other, &Default::default());
                picked
            };
            assert_eq!(picks(Host::Nvk), march.names.map(Some), "{id:08x}");
            assert_eq!(picks(Host::Other), [None; 2], "{id:08x}");
            println!("{id:08x} entry {index}: {} and {}", march.names[0], march.names[1]);
        }
        assert_eq!(seen, [true; FOG_MARCHES.len()]);
    }
}

#[cfg(test)]
mod ped_standard_skinning_tests {
    use super::*;

    const ENTRIES: &[(usize, &str, &str)] = &[
        (736, "ped_standard_skinning_base_nvk", "ped_standard_skinning_base_nvk_heap"),
        (737, "ped_standard_skinning_dq_nvk", "ped_standard_skinning_dq_nvk_heap"),
        (738, "ped_standard_skinning_delta_nvk", "ped_standard_skinning_delta_nvk_heap"),
        (741, "ped_standard_skinning_morph_nvk", "ped_standard_skinning_morph_nvk_heap"),
        (744, "ped_standard_skinning_wind_morph_nvk", "ped_standard_skinning_wind_morph_nvk_heap"),
        (745, "ped_standard_skinning_wind_dq_nvk", "ped_standard_skinning_wind_dq_nvk_heap"),
    ];

    fn target(heap: bool) -> Target {
        let mut target = crate::vk::host::nvk_target(7);
        target.fast_shaders = true;
        target.lane_ir = true;
        target.image_handles = true;
        target.descriptors = Descriptors::Indexed;
        if heap {
            target.nvk_features.0 |= NvkFeatures::TEXTURE_MIRROR;
        } else {
            target.nvk_features.0 &= !NvkFeatures::TEXTURE_MIRROR;
        }
        target
    }

    fn assert_lifts(module: Module, opts: &ShaderOptions) {
        let compiled = module.compile(opts).unwrap();
        assert_eq!(compiled.stage, ShaderStage::Compute);
        assert_eq!(compiled.workgroup_size, [32, 1, 1]);
        assert_eq!(compiled.lds_dwords, 0);
        assert!(!compiled.wave64);
        assert_eq!(compiled.words.first(), Some(&u32::from_le_bytes(*b"PVIR")));
        assert!(compiled.words.len() > 5);
        assert_eq!(compiled.literal_samplers.len(), module.shader.samplers.len());
        for &ssharp in module.shader.samplers {
            assert!(compiled.literal_samplers.iter().any(|sampler| sampler.ssharp == ssharp));
        }
    }

    #[test]
    fn ped_standard_skinning_modules_lift_for_each_nvk_layout() {
        for &(_, nvk, heap) in ENTRIES {
            for (name, is_heap) in [(nvk, false), (heap, true)] {
                let shader = SHADERS.iter().find(|shader| shader.name == name).unwrap();
                let target = target(is_heap);
                assert!(shader.architectures == [Architecture::of(&target).unwrap()]);
                assert_eq!(shader.variants.len(), 2);
                for push in [PushLayout::Plain, PushLayout::DispatchRows] {
                    let variant = shader.variants.iter().find(|v| v.push == push).unwrap();
                    let opts = ShaderOptions {
                        target,
                        wave64: false,
                        workgroup_size: [32, 1, 1],
                        dispatch_rows: push == PushLayout::DispatchRows,
                        ..ShaderOptions::default()
                    };
                    assert_lifts(Module { shader, variant }, &opts);
                }
            }
        }
    }

    #[test]
    #[ignore = "reads the title's shipped compute entries"]
    fn ped_standard_skinning_selects_and_lifts_shipped_programs() {
        use crate::d3d12x::shipped::Shipped;
        use pengvin_shader::{fspx_compute_slices, spirv::StageInputs};

        let game = std::env::var_os("PENGVIN_TEST_GAME")
            .map(std::path::PathBuf::from)
            .or_else(|| pengvin_core::paths::configured("game").map(std::path::PathBuf::from))
            .expect("set PENGVIN_TEST_GAME or configure game");
        let db = Shipped::open(&game).unwrap();
        for &(entry, nvk, heap) in ENTRIES {
            let shipped = db.compute(entry).unwrap();
            let program = fspx_compute_slices(shipped.packet, shipped.hash, shipped.code, shipped.meta, None).unwrap();
            let mut changed = program.code.clone();
            *changed.last_mut().unwrap() ^= 1;

            for (name, is_heap) in [(nvk, false), (heap, true)] {
                for dispatch_rows in [false, true] {
                    let mut opts = StageInputs::for_pipeline(&program).into_options(program.stage);
                    opts.target = target(is_heap);
                    opts.dispatch_rows = dispatch_rows;
                    let module = select(&program.code, &opts).expect(name);
                    assert_eq!(module.shader.name, name);
                    assert!(module.variant.push == if dispatch_rows { PushLayout::DispatchRows } else { PushLayout::Plain });
                    assert_lifts(module, &opts);

                    assert!(select(&changed, &opts).is_none());
                    opts.compute_rsrc2 ^= 2;
                    assert!(select(&program.code, &opts).is_none());
                    opts.compute_rsrc2 ^= 2;
                    let mut cbvs = opts.table_cbvs.clone();
                    for cbv in &mut cbvs.0 {
                        cbv.table_offset_dwords ^= 4;
                    }
                    std::mem::swap(&mut opts.table_cbvs, &mut cbvs);
                    assert!(select(&program.code, &opts).is_none());
                    opts.table_cbvs = cbvs;
                    for gfx in [HostGfx::Gfx10_3, HostGfx::Gfx11, HostGfx::Gfx12] {
                        opts.target = Target {
                            gfx,
                            addresses: Addresses::Identity,
                            descriptors: Descriptors::Raw,
                            fast_shaders: true,
                            ..Target::default()
                        };
                        assert!(select(&program.code, &opts).is_none());
                    }
                }
            }
        }
    }
}
