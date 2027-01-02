use super::{DriverRules, ShaderRules};
use crate::vk::context::MAX_FAMILY_QUEUES;
use crate::vk::host::{CompilePolicy, HeadroomRule};

pub(super) const RULES: DriverRules = DriverRules {
    lists_swapchain_images_by_use: false,
    orders_presents_with_overlay: false,
    headroom: HeadroomRule {
        share: 32,
        clamp: None,
    },
    mesh_batches: crate::vk::host::MeshBatches::Never,
    spills_to_system_only_memory: false,
    quad_control: crate::vk::host::QuadControlUses { mesh_multi_draw: false, fragment_quad_derivatives: false },
    spills_textures_on_budget: true,
    keeps_written_buffers: false,
    compile: CompilePolicy {
        // The compiler takes gigabytes on the title's largest programs: 16 at once went past 22 GiB. One compile took at
        // most 497 bytes a word (418,062 to 1,212,503 words, the whole process' peak).
        precompile_heavy_bytes_per_word: 640,
        ..super::nvidia::RULES.compile
    },
    imports_title_memory: false,
    compute_queues: [MAX_FAMILY_QUEUES; 2],
    probes_f32_flush: false,
    neural_reconstruction: false,
    copies_into_ram: false,
    shader: ShaderRules {
        pack_half_not_rtz: true,
        uniform_mesh_outputs: false,
        guarded_lane_shuffle: false,
        widen_rcp_f16: false,
        nvidia_shapes: false,
        compute_ssa: false,
        // Measured on a B570: conversions keep a NaN's bits, and its logarithm is under 1 ulp off, at most 8e-8 where the
        // result nears zero.
        keeps_nan_payloads: true,
        split_utof: false,
        log2: true,
        abs_as_select: false,
        constant_phi_as_select: false,
    },
    imports_dma_buf_heap: true,
};
