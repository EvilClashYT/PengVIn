//! A native `Target` adds nothing to the translation key, so keys cached before this type stay valid.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShaderStage {
    Compute,
    Vertex,
    Pixel,
    Mesh,
    Amplification,
    Geometry,
    Hull,
    Domain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HostGfx {
    #[default]
    Gfx10_3,
    Gfx11,
    Gfx12,
    Gfx10_1,
}

impl HostGfx {
    pub fn gfx10(self) -> bool {
        matches!(self, Self::Gfx10_1 | Self::Gfx10_3)
    }

    pub fn from_version(version: u32) -> Option<Self> {
        match version {
            0x0a01 => Some(Self::Gfx10_1),
            0x0a03 => Some(Self::Gfx10_3),
            0x0b00 | 0x0b05 | 0x0b07 => Some(Self::Gfx11),
            0x0c00 => Some(Self::Gfx12),
            _ => None,
        }
    }

    pub fn title_tsharp(self, mut t: [u32; 8]) -> [u32; 8] {
        if self != Self::Gfx12 {
            return t;
        }
        let base = t[1] >> 25 & 31;
        let last = t[3] >> 15 & 31;
        let moved = t[3] >> 12 & 7 | (base >> 4) << 3 | (last >> 4) << 4;
        t[1] = t[1] & !(31 << 25) | moved << 25;
        t[3] = t[3] & !(0xff << 12) | (base & 15) << 12 | (last & 15) << 16;
        t
    }

    pub fn host_tsharp(self, mut t: [u32; 8]) -> [u32; 8] {
        if self != Self::Gfx12 {
            return t;
        }
        let moved = t[1] >> 25 & 31;
        let base = t[3] >> 12 & 15 | (moved >> 3 & 1) << 4;
        let last = t[3] >> 16 & 15 | (moved >> 4 & 1) << 4;
        t[1] = t[1] & !(31 << 25) | base << 25;
        t[3] = t[3] & !(0xff << 12) | (moved & 7) << 12 | last << 15;
        t
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct PixelPaths {
    pub early_depth: bool,
}

impl PixelPaths {
    pub fn hash<H: std::hash::Hasher>(self, state: &mut H) {
        let Self { early_depth } = self;
        if early_depth {
            state.write(b"pengvin-ps-early-depth-v1");
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Descriptors {
    Raw,
    Indexed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Addresses {
    Identity,
    Rebased,
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wave64 {
    Native,
    Paired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RayNodes {
    Native,
    Lowered,
    Structures,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DenormIndependence {
    Bits32Only,
    All,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LdsLimits {
    pub compute: u32,
    pub mesh: u32,
    pub task: u32,
}

impl LdsLimits {
    pub const DEFAULT: Self = Self {
        compute: 65_536,
        mesh: 28_672,
        task: 65_536,
    };

    pub const fn for_stage(self, stage: ShaderStage) -> u32 {
        match stage {
            ShaderStage::Mesh => self.mesh,
            ShaderStage::Amplification => self.task,
            _ => self.compute,
        }
    }
}

impl Default for LdsLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NvkFeatures(pub u32);

impl NvkFeatures {
    pub const TEXTURE_MIRROR: u32 = 1 << 0;
    pub const BUFFER_MIRROR: u32 = 1 << 1;
    pub const CONSTANT_BUFFERS: u32 = 1 << 2;
    pub const NULL_WINDOW: u32 = 1 << 3;
    pub const NIR_MODULES: u32 = 1 << 4;
    pub const WAVE_PHASES: u32 = 1 << 5;
    pub const JOINED_GROUPS: u32 = 1 << 6;

    pub fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Target {
    pub gfx: HostGfx,
    pub nir: bool,
    pub recode: bool,
    pub card_formats: bool,
    pub mesh_via_compute: bool,
    pub rdna1_compact_streams: bool,
    pub rdna1_box_unroll: bool,
    pub rdna1_box_keys: bool,
    pub descriptors: Descriptors,
    pub addresses: Addresses,
    pub wave64: Wave64,
    pub ray_nodes: RayNodes,
    pub compute_derivative_groups: [bool; 2],
    /// `PackHalf2x16` may not round toward zero (Vulkan leaves it to the driver; RADV's does), so results are corrected.
    pub pack_half_not_rtz: bool,
    pub native_mix_f16: bool,
    pub storage_input_output16: bool,
    /// `shaderRoundingModeRTZFloat16`; without it an all-RTZ program is translated as mixed (host nearest, `v_cvt_f16_f32` RTZ itself).
    pub rounds_halves_toward_zero: bool,
    /// The card works on halves and rounds to them itself (Arc). The module asks it to keep their denormals, which it
    /// flushes otherwise; only `PackSnorm2x16` still needs a NaN taken out, for which it gives -1. A mixed FMA to a half is
    /// the f32 one and a conversion, worked out in integers only for lanes whose f32 lies halfway between two halves.
    /// Hashed only when set.
    pub card_halves: bool,
    /// With `card_halves`, where the driver has the mixed FMA of three f32 to a half (`RADV.alu`, as in `native_mix_f16`,
    /// which also stands for operations that it does not have). Hashed only when set.
    pub cuts_to_half: bool,
    /// Linked half inputs fall back to packed per-vertex reads for local P2 rounding only with fragment shader barycentrics.
    pub fragment_barycentric: bool,
    /// GFX11 takes `native_buffers` and `card_formats` as GFX12 does, with STRIDE_SCALE and the compression bits given as 0.
    /// Set on GFX11.0 only: Mesa gives GFX11.5 (GFX1156) RESOURCE_LEVEL in word 3 bit 24, which that `V#` clears.
    pub gfx11_native_buffers: bool,
    /// GFX11's `v_fma_mix*` flush f32 denormal inputs themselves under DenormFlushToZero; set on GFX11.0 only, as GFX11.5/11.7 are untested.
    pub gfx11_mix_flushes_denormals: bool,
    pub stencil_export: bool,
    pub lds_limits: LdsLimits,
    pub uniform_mesh_outputs: bool,
    /// Without `turns`: a sine or cosine of 32 bits takes off the nearest quarter turn, which loses nothing, and ends in one
    /// short polynomial (`turns.rs`): within 3 ULP, exact at quarter turns, a third of the instructions.
    pub short_turns: bool,
    /// A vertex program that runs as a mesh shader in two halves names its meshlet's own counts where they are proven
    /// (`exact.rs`). Without it each asks for 128 vertices and 128 primitives and culls those it does not have.
    pub proven_mesh_counts: bool,
    /// With `proven_mesh_counts`: a program whose two waves may count differently names the counts its first wave sends, not
    /// the largest allowed. A third of the title's mesh programs are such.
    pub sent_mesh_counts: bool,
    /// Guard `OpGroupNonUniformShuffle` with an active-lane ballot: an inactive source lane reads `SubgroupLocalInvocationId` and returns 0.
    pub guarded_lane_shuffle: bool,
    pub widen_rcp_f16: bool,
    /// NVIDIA's analyses that shrink the module: the dominator cache across diamonds, branchless lane regions and
    /// hoisted exports (#755 U14). Hashed only when set, as `f2i_sat` is.
    pub nvidia_shapes: bool,
    pub nvidia_sm: u8,
    pub nvidia_tuning: u32,
    pub shared_loads: bool,
    /// Loads of title memory are made ahead of their range check, at title address 0 where the first word is out of range,
    /// and each word is then kept or zeroed. Only for a driver that reads an unbound address as zero.
    pub reads_ahead: bool,
    /// A range check compares the bytes a read needs with the bytes left behind its offset, which every read at that offset
    /// shares, instead of its end with the limit: one compare of 32 bits a word instead of an add and a compare of 64.
    pub bytes_left: bool,
    /// Which sums of a buffer's range check are left out where they cannot change what is read, a bit each ([`LEAN_ZEROS`],
    /// [`LEAN_VIEWS`], [`LEAN_ROWS`]). Only with `reads_ahead`.
    pub lean_checks: u8,
    /// How a program translated for whole waves keeps its lane masks on a card whose compiler finds a lane's flow itself, a
    /// bit each ([`MASKS_FLAGS`], [`MASKS_IDLE`], [`MASKS_SHARED`]). Hashed only when set.
    pub lane_masks: u8,
    pub compute_ssa: bool,
    pub nvk_ir: bool,
    pub nvk_constants: bool,
    pub nvk_blocks: bool,
    pub nvk_vectors: bool,
    pub nvk_texel_slots: bool,
    pub nvk_features: NvkFeatures,
    pub texel_windows: bool,
    pub card_windows: bool,
    pub joined_images: bool,
    pub card_cells: bool,
    /// Such an access reads its element once whatever the format is, and only a format with channels under 32 bits runs the
    /// code that takes the words apart (`mem/short_formats.rs`). Only with `format_arms` and `reads_ahead`.
    pub short_formats: bool,
    /// Atomics on both words of a texel go through its R64_UINT view (`VK_EXT_shader_image_atomic_int64`). Set only for
    /// the programs with such atomics.
    pub wide_atomics: bool,
    /// A buffer access in its descriptor's format selects on the format first (`mem/format_arms.rs`). Set only for the
    /// programs with few such accesses.
    pub format_arms: bool,
    /// Every image array of set 0 begins at the same place, so a slot needs nothing added for its type.
    pub flat_images: bool,
    pub short_stores: bool,
    pub lane_textures: bool,
    /// RADV's sine and cosine of turns (`RADV.alu`); without them the translation computes them itself (`turns.rs`).
    pub turns: bool,
    /// Use the host's `Log2` for `v_log_f32` on RADV and Arc. Other drivers use compensated f32 arithmetic.
    pub log2: bool,
    /// `shaderDenormFlushToZeroFloat32`; where it is missing or not settable for f32 alone, the translation flushes itself.
    pub flushes_f32_denormals: bool,
    /// Startup-probed host hardware FTZ for f32 arithmetic/comparison/transcendental outputs when
    /// `shaderDenormFlushToZeroFloat32` is false: dirty f32 inputs still flush via `fp_clean` (so
    /// preserving ops and any driver constant-folding to algebraic identities never forward a
    /// subnormal), while software output settles are elided.
    pub partial_hw_f32_flush: bool,
    pub keeps_f32_denormals: bool,
    /// `denormBehaviorIndependence`: f32 flushes while halves and doubles keep denormals, as the console does.
    pub denorm_independence: DenormIndependence,
    /// Float conversions and `OpFMul` keep a NaN's sign and payload (RADV); NVIDIA's give a canonical NaN and no Vulkan
    /// property says which, so without it NaN-carrying conversions and `omod` scaling are built from integer operations.
    pub keeps_nan_payloads: bool,
    /// Split `v_cvt_f32_u32` / `v_cvt_f64_u32` into 16-bit halves instead of one `OpConvertUToF(a)`.
    /// NVIDIA's SPIR-V compiler (620.85.02) miscompiles `OpBitFieldSExtract(u32)` (`v_bfe_i32`, SDWA `sext`,
    /// `s_sext_i32_i8/i16`) feeding `OpConvertUToF` into a signed conversion; RADV does not need this.
    pub split_utof: bool,
    /// RADV's saturating f32 to integer conversions (`RADV.alu`), defined for every source so no NIR pass folds them to poison.
    pub f2i_sat: bool,
    /// An image minimum or maximum whose result nobody reads first reads its texel, and is left out where it would not change
    /// it: many lanes at few texels wait for each other in an Intel card's atomics, not in its reads.
    pub reads_before_minmax: bool,
    /// RADV's single-precision add and multiply rounded toward zero (`RADV.alu`), which the console's ray nodes use;
    /// without them [`RayNodes::Lowered`] works the rounding out. Hashed only with lowered nodes.
    pub rtz_f32: bool,
    /// Integer absolute values as `x < 0 ? -x : x` instead of GLSL `SAbs`: on Ada with driver 620.85.02, NVIDIA's
    /// compiler leaves an all-zero instruction in the place of one `SAbs` of `TAA2`'s resolve (`7b1e86f0`), and the
    /// card stops on it with Xid 13 "Illegal Instruction Encoding". Hashed only when set.
    pub abs_as_select: bool,
    pub constant_phi_as_select: bool,
    /// A vertex program run as a mesh shader has its reads of title memory put next to each other (`ir/group_reads.rs`): the
    /// Intel compiler keeps their order, and then sends several before it waits for the first. Only for a driver that reads
    /// address 0 as zero.
    pub grouped_mesh_reads: bool,
    pub view_facts: bool,
    pub root_buffers: bool,
    pub half_by_bit: bool,
    /// A mesh program names a triangle it drops by three equal indices, which gives no pixel, and has no cull flag. The flag
    /// costs 32 bytes for each primitive in Intel's geometry memory, and the groups that run at once are the ones that fit.
    pub cull_by_area: bool,
    /// A program that asks for the sine and the cosine of one angle works both out at once. Hashed only when set.
    pub shared_turns: bool,
    /// A paired mesh program takes the number of its group from the card where the title sends it from one wave, and then
    /// from one lane, to the others: two exchanges between the halves less. Hashed only when set.
    pub known_mesh_group: bool,
    /// A paired wave's subgroup reads once, as one value for all its lanes, which half of which wave it is, so the lane masks
    /// chosen by it stay scalars and a lane's bit of one is `OpGroupNonUniformInverseBallot`. Hashed only when set.
    pub uniform_halves: bool,
    /// The driver may flatten the short selections on whether a lane is active: a branch costs an Arc card more than the
    /// selects it saves. Compute programs only. Hashed only when set.
    pub flatten_lanes: bool,
    pub pixels: PixelPaths,
    pub fold_waves: bool,
    /// A barrier behind an early exit of a paired wave64 compute program stays a plain barrier where the values prove that
    /// all waves of the group reach it (`group_uniform.rs`). Without it such a program runs as a loop over its blocks.
    pub proven_barriers: bool,
    pub card_math: bool,
    /// The card has no per-pixel sample mask a draw can set (patched RADV's `vkCmdSetQuadMaskPENGVIN` writes the
    /// console's `PA_SC_AA_MASK`), so every pixel stage demotes the pixels of its quad that push word `QUAD_HIDDEN` hides.
    pub quad_mask_word: bool,
    /// `rayTraversalPrimitiveCulling`: lets lifted ray queries emit `RayFlagsSkipAABBsKHR` (`0x200`)
    /// so drivers eliminate dead AABB traversal branches and outer proceed loops on opaque rays.
    pub ray_traversal_primitive_culling: bool,
    pub fast_shaders: bool,
    pub automatic_shaders: bool,
    pub lane_flow: bool,
    pub lane_ir: bool,
    /// Programs that would become a loop over their blocks end with a return inside the branch instead: a card that spills
    /// pays for every live register at each turn of such a loop.
    pub early_returns: bool,
    pub whole_waves: WholeWaves,
    pub lone_lanes: bool,
    pub image_handles: bool,
    /// Shared memory comes in steps (1, 2, 4, 8 KiB and on). Where a program's own is exactly a step, the extra word for
    /// accesses past the end would take the next one and halve the groups a core can hold: such a program skips them
    /// instead. Hashed only for such a program.
    pub stepped_lds: bool,
    /// A program with ray queries keeps the masks of its lanes as each lane's own flag.
    pub ray_lanes: bool,
    /// Rays are told that no structure holds anything but triangles.
    pub ray_triangles: bool,
    /// An Intel Arc card. It changes no translation, only which hand-written programs run, so it is not in the key.
    pub arc: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct WholeWaves {
    pub pixels: bool,
    pub compute: bool,
    pub geometry: bool,
}

impl WholeWaves {
    pub fn has(self, stage: ShaderStage) -> bool {
        match stage {
            ShaderStage::Pixel => self.pixels,
            ShaderStage::Compute => self.compute,
            _ => self.geometry,
        }
    }
}

impl Default for Target {
    fn default() -> Self {
        Self {
            gfx: HostGfx::Gfx10_3,
            nir: false,
            recode: false,
            card_formats: false,
            mesh_via_compute: false,
            rdna1_compact_streams: true,
            rdna1_box_unroll: true,
            rdna1_box_keys: true,
            descriptors: Descriptors::Raw,
            addresses: Addresses::Identity,
            wave64: Wave64::Native,
            ray_nodes: RayNodes::Native,
            compute_derivative_groups: [false; 2],
            pack_half_not_rtz: false,
            native_mix_f16: false,
            grouped_mesh_reads: false,
            storage_input_output16: true,
            rounds_halves_toward_zero: true,
            card_halves: false,
            cuts_to_half: false,
            fragment_barycentric: true,
            gfx11_native_buffers: false,
            gfx11_mix_flushes_denormals: false,
            stencil_export: true,
            lds_limits: LdsLimits::DEFAULT,
            uniform_mesh_outputs: false,
            proven_mesh_counts: false,
            sent_mesh_counts: false,
            guarded_lane_shuffle: false,
            widen_rcp_f16: false,
            nvidia_shapes: false,
            nvidia_sm: 0,
            nvidia_tuning: 0,
            shared_loads: true,
            reads_ahead: false,
            bytes_left: false,
            lean_checks: 0,
            short_turns: false,
            lane_masks: 0,
            compute_ssa: false,
            nvk_ir: false,
            nvk_constants: false,
            nvk_blocks: false,
            nvk_vectors: false,
            nvk_texel_slots: false,
            nvk_features: NvkFeatures(0),
            texel_windows: false,
            card_windows: false,
            joined_images: false,
            card_cells: false,
            short_formats: false,
            wide_atomics: false,
            format_arms: false,
            flat_images: false,
            short_stores: false,
            lane_textures: false,
            turns: true,
            log2: true,
            flushes_f32_denormals: true,
            partial_hw_f32_flush: false,
            keeps_f32_denormals: true,
            denorm_independence: DenormIndependence::Bits32Only,
            keeps_nan_payloads: true,
            split_utof: false,
            f2i_sat: false,
            reads_before_minmax: false,
            rtz_f32: false,
            abs_as_select: false,
            constant_phi_as_select: false,
            view_facts: false,
            root_buffers: false,
            half_by_bit: false,
            cull_by_area: false,
            shared_turns: false,
            known_mesh_group: false,
            uniform_halves: false,
            flatten_lanes: false,
            pixels: PixelPaths::default(),
            fold_waves: false,
            proven_barriers: false,
            card_math: false,
            quad_mask_word: false,
            ray_traversal_primitive_culling: false,
            fast_shaders: true,
            automatic_shaders: false,
            lane_flow: false,
            lane_ir: false,
            early_returns: false,
            whole_waves: WholeWaves::default(),
            lone_lanes: false,
            image_handles: false,
            stepped_lds: false,
            ray_lanes: false,
            ray_triangles: false,
            arc: false,
        }
    }
}

/// A word whose guard also chose the address is not selected again: address 0 and the 2 MiB behind it are bound to nothing
/// and read as zero.
pub const LEAN_ZEROS: u8 = 1;
/// What the title's program says of a table slot stands for the mode and the stride of its V#, which is asked once whether it
/// is of that kind: one of another kind has no records.
pub const LEAN_VIEWS: u8 = 2;
/// The words of one row of a constant buffer share one compare.
pub const LEAN_ROWS: u8 = 4;

/// EXEC, VCC and the masks saved in scalar registers are a flag of each lane where no instruction needs their words.
pub const MASKS_FLAGS: u8 = 1;
/// A register keeps no old value for lanes that do not read it again before they write it.
pub const MASKS_IDLE: u8 = 2;
/// A value is worked out once for all blocks behind the one that has it.
pub const MASKS_SHARED: u8 = 4;
/// A program leaves at each of its ends where that keeps the code behind a join from standing in every arm.
pub const MASKS_RETURNS: u8 = 8;

impl Target {
    pub fn tunes(&self, bit: u32) -> bool {
        bit < 32 && self.nvidia_tuning & (1 << bit) != 0
    }

    /// An Arc card with one table for all images: the backend picks the compute programs its lanes take, the rest keep their waves.
    pub fn picks_lanes(&self) -> bool {
        self.joined_images && !self.nvidia_shapes && !self.nvk_ir
    }

    pub fn rdna1_boxes(&self) -> bool {
        self.gfx == HostGfx::Gfx10_1 && self.ray_nodes == RayNodes::Lowered && self.rtz_f32
    }

    pub fn compact_mesh_streams(&self) -> bool {
        self.mesh_via_compute
            && (self.nvk_ir || self.gfx == HostGfx::Gfx10_1 && self.rdna1_compact_streams)
    }

    /// Whether the title's slots hold T#s whose moved words (`tsharp`) the translation has to follow.
    pub fn moves_tsharp_words(&self) -> bool {
        self.gfx == HostGfx::Gfx12 && self.descriptors == Descriptors::Raw
    }

    pub fn native(&self) -> bool {
        self.native_lanes() && self.ray_nodes == RayNodes::Native
    }

    pub fn rounds_halves_itself(&self) -> bool {
        self.fragment_barycentric && !self.lane_ir
    }

    pub fn native_lanes(&self) -> bool {
        self.descriptors == Descriptors::Raw
            && self.addresses == Addresses::Identity
            && self.wave64 == Wave64::Native
    }

    pub fn indexed_nvidia(&self) -> bool {
        self.descriptors == Descriptors::Indexed
            && match self.addresses {
                Addresses::Rebased => self.nvidia_shapes,
                Addresses::Direct => self.nvk_ir,
                Addresses::Identity => false,
            }
    }

    pub fn reads_views(&self) -> bool {
        self.nvk_ir
            || self.lane_ir
            || self.picks_lanes()
            || self.view_facts
            || self.root_buffers
            || self.card_windows
            || self.lean_checks & LEAN_VIEWS != 0
    }

    pub fn joins_groups(&self) -> bool {
        self.nvk_ir && self.lane_ir && self.nvk_features.has(NvkFeatures::JOINED_GROUPS)
    }

    pub fn unported(&self) -> Option<&'static str> {
        if self.addresses == Addresses::Rebased && self.descriptors == Descriptors::Raw {
            // The card reads title addresses in its own descriptor words unrebased; the arena's base and size are in set 0, which only indexed descriptors declare.
            Some("rebased addresses with raw descriptors (#755 U10: rebased takes indexed descriptors)")
        } else if self.nir && self.descriptors == Descriptors::Indexed {
            Some("indexed descriptors in a NIR module, whose image instructions take the card's descriptors")
        } else {
            None
        }
    }

    pub fn declares_f32_flush(&self) -> bool {
        self.flushes_f32_denormals && self.denorm_independence != DenormIndependence::None
    }

    pub fn elides_arithmetic_f32_flush(&self) -> bool {
        self.declares_f32_flush() || self.partial_hw_f32_flush
    }

    /// Whether `bytes` of shared memory fill one of the card's allocation steps (`stepped_lds`).
    pub fn fills_lds_step(&self, bytes: u32) -> bool {
        const STEPS: [u32; 11] = [1, 2, 4, 8, 16, 24, 32, 48, 64, 96, 128];
        self.stepped_lds && bytes.is_multiple_of(1024) && STEPS.contains(&(bytes / 1024))
    }

    pub fn hash_stepped_lds<H: std::hash::Hasher>(&self, lds_bytes: u32, state: &mut H) {
        if self.fills_lds_step(lds_bytes) {
            state.write(b"pengvin-target-stepped-lds-v2");
        }
    }

    pub fn hash_seams<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.native() {
            return;
        }
        state.write(b"pengvin-target-seams-v1");
        state.write(&[
            self.descriptors as u8,
            self.addresses as u8,
            self.wave64 as u8,
            self.ray_nodes as u8,
        ]);
    }

    pub fn hash_nir<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.nir {
            state.write(b"pengvin-nir");
            state.write(&crate::NIR_VERSION.to_le_bytes());
        }
    }

    pub fn recodes(&self) -> bool {
        self.recode && self.native_lanes() && !self.nvidia_shapes && !self.mesh_via_compute
    }

    /// Whether this is NVK reading the title's memory at its own addresses and images by their numbers.
    pub fn on_nvk(&self) -> bool {
        self.nvk_ir
            && self.lane_ir
            && self.image_handles
            && self.addresses == Addresses::Direct
            && self.descriptors == Descriptors::Indexed
    }

    pub fn joins_dispatches(&self) -> bool {
        self.nvk_ir && self.lane_ir && self.image_handles
    }

    pub fn card_buffers(&self) -> bool {
        self.card_formats && matches!(self.gfx, HostGfx::Gfx11 | HostGfx::Gfx12)
    }

    pub fn hash_grouped_mesh_reads<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.grouped_mesh_reads {
            state.write(b"pengvin-target-grouped-mesh-reads-v1");
        }
    }

    pub fn hash_recode<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.recodes() {
            state.write(b"pengvin-recode-compact-v1");
            state.write(&crate::RECODE_VERSION.to_le_bytes());
            state.write(b"pengvin-recode-stores");
            state.write(b"pengvin-early-loads");
        }
        if self.card_buffers() {
            state.write(b"pengvin-card-formats");
        }
    }

    pub fn hash_nvk_features<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.nvidia_sm != 0 || self.nvidia_tuning != 0 {
            state.write(b"pengvin-nvidia-target-v1");
            state.write_u8(self.nvidia_sm);
            state.write(&self.nvidia_tuning.to_le_bytes());
        }
        if self.nvk_features.0 != 0 {
            state.write(b"pengvin-nvk-features-v2");
            state.write(&self.nvk_features.0.to_le_bytes());
        }
    }

    pub fn hash_f2i_sat<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.f2i_sat {
            state.write(b"pengvin-target-f2i-sat-v1");
        }
    }

    pub fn hash_reads_before_minmax<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.reads_before_minmax {
            state.write(b"pengvin-target-reads-before-minmax-v1");
        }
    }

    pub fn hash_rtz_f32<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.rtz_f32 && self.ray_nodes == RayNodes::Lowered {
            state.write(b"pengvin-target-rtz-f32-v1");
        }
    }

    pub fn hash_ray_traversal_primitive_culling<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.ray_traversal_primitive_culling && self.ray_nodes == RayNodes::Structures {
            state.write(b"pengvin-target-ray-cull-v1");
        }
    }

    pub fn hash_card_halves<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.card_halves {
            state.write(b"pengvin-target-card-halves-v1");
        }
        if self.cuts_to_half {
            state.write(b"pengvin-target-cuts-to-half-v2");
        }
    }

    pub fn hash_abs_as_select<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.abs_as_select {
            state.write(b"pengvin-target-abs-as-select-v1");
        }
    }

    pub fn hash_constant_phi_as_select<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.constant_phi_as_select {
            state.write(b"pengvin-target-constant-phi-as-select-v1");
        }
    }

    pub fn hash_cull_by_area<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.cull_by_area {
            state.write(b"pengvin-target-cull-by-area-v1");
        }
    }

    pub fn hash_uniform_halves<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.uniform_halves {
            state.write(b"pengvin-target-uniform-halves-v1");
        }
    }

    pub fn hash_flatten_lanes<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.flatten_lanes {
            state.write(b"pengvin-target-flatten-lanes-v1");
        }
    }

    pub fn hash_half_by_bit<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.half_by_bit {
            state.write(b"pengvin-target-half-by-bit-v1");
        }
    }

    pub fn hash_shared_turns<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.shared_turns {
            state.write(b"pengvin-target-shared-turns-v1");
        }
    }

    pub fn hash_known_mesh_group<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.known_mesh_group {
            state.write(b"pengvin-target-known-mesh-group-v1");
        }
    }

    pub fn hash_fold_waves<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.fold_waves {
            state.write(b"pengvin-target-fold-waves-v1");
        }
    }

    pub fn hash_proven_barriers<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.proven_barriers {
            state.write(b"pengvin-target-proven-barriers-v1");
        }
    }

    pub fn hash_card_math<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.card_math {
            state.write(b"pengvin-target-card-math-v1");
        }
    }

    pub fn hash_short_stores<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.short_stores {
            state.write(b"pengvin-target-short-stores-v1");
        }
    }

    pub fn hash_lone_lanes<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.lane_ir && self.lone_lanes {
            state.write(b"pengvin-target-lone-lanes-v1");
        }
    }

    pub fn hash_early_returns<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.early_returns {
            state.write(b"pengvin-target-early-returns-v1");
        }
    }

    pub fn hash_nvidia_shapes<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.nvidia_shapes {
            state.write(b"pengvin-target-nvidia-shapes-v1");
        }
    }

    pub fn hash_proven_mesh_counts<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.proven_mesh_counts {
            state.write(b"pengvin-target-proven-mesh-counts-v1");
        }
        if self.sent_mesh_counts {
            state.write(b"pengvin-target-sent-mesh-counts-v1");
        }
    }

    pub fn hash_shared_loads<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.nvidia_shapes && !self.shared_loads {
            state.write(b"pengvin-target-shared-loads-off-v1");
        }
    }

    pub fn hash_reads_ahead<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.reads_ahead {
            state.write(b"pengvin-target-reads-ahead-v1");
        }
    }

    pub fn hash_lean_checks<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.lean_checks != 0 {
            state.write(b"pengvin-target-lean-checks-v1");
            state.write(&[self.lean_checks]);
        }
    }

    pub fn hash_short_turns<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.short_turns {
            state.write(b"pengvin-target-short-turns-v1");
        }
    }

    pub fn hash_short_formats<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.short_formats {
            state.write(b"pengvin-target-short-formats-v1");
        }
    }

    pub fn hash_lane_masks<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.lane_masks != 0 {
            state.write(b"pengvin-target-lane-masks-v1");
            state.write(&[self.lane_masks]);
        }
    }

    pub fn hash_bytes_left<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.bytes_left {
            state.write(b"pengvin-target-bytes-left-v1");
        }
    }

    pub fn hash_lane_textures<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.lane_textures {
            state.write(b"pengvin-target-lane-textures-v1");
        }
    }

    pub fn hash_wide_atomics<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.wide_atomics {
            state.write(b"pengvin-target-wide-image-atomics-v1");
        }
    }

    pub fn hash_format_arms<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.format_arms {
            state.write(b"pengvin-target-format-arms-v1");
        }
    }

    pub fn hash_partial_hw_f32_flush<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.partial_hw_f32_flush {
            state.write(b"pengvin-target-partial-hw-f32-flush-v1");
        }
    }

    pub fn default_extra_facts(&self) -> bool {
        self.stencil_export
            && self.lds_limits == LdsLimits::DEFAULT
            && !self.uniform_mesh_outputs
            && !self.guarded_lane_shuffle
            && !self.widen_rcp_f16
            && self.turns
            && self.log2
            && self.flushes_f32_denormals
            && self.denorm_independence == DenormIndependence::Bits32Only
            && self.keeps_nan_payloads
            && !self.split_utof
    }

    pub fn hash_extra_facts<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.default_extra_facts() {
            return;
        }
        state.write(b"pengvin-target-facts-v1");
        std::hash::Hash::hash(&self.stencil_export, state);
        std::hash::Hash::hash(&self.lds_limits, state);
        std::hash::Hash::hash(&self.uniform_mesh_outputs, state);
        std::hash::Hash::hash(&self.guarded_lane_shuffle, state);
        std::hash::Hash::hash(&self.widen_rcp_f16, state);
        // The slot of the retired deferred-store fact, still written as false so every cached key stays valid.
        std::hash::Hash::hash(&false, state);
        std::hash::Hash::hash(&self.turns, state);
        std::hash::Hash::hash(&self.log2, state);
        std::hash::Hash::hash(&self.flushes_f32_denormals, state);
        std::hash::Hash::hash(&self.denorm_independence, state);
        std::hash::Hash::hash(&self.keeps_nan_payloads, state);
        std::hash::Hash::hash(&self.split_utof, state);
    }
}
