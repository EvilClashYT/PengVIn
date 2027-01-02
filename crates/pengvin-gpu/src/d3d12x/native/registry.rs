#[allow(unused_macros)]
macro_rules! variants {
    (Mesh, $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            ("", [], None, Plain) => [("", Some(true), ".validation")],
        }
    };
    (Pixel, $emit:ident, $($shader:tt)*) => {
        variants!(Mesh, $emit, $($shader)*)
    };
    (Pixel(Quad, F32), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            ("", [], None, Plain) => [("", Some(true), ".validation")],
            (".quad", ["-DPENGVIN_QUAD_MASK"], None, QuadMask) => [("", Some(true), ".validation")],
        }
    };
    (Mesh(Module, Card), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".module", ["-DPENGVIN_NVK"], None, Plain) => [("", None)],
        }
    };
    (Mesh(Arc, F32), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".arc", [], Some(Wave64::Paired), Plain) => [("", Some(true))],
        }
    };
    (Mesh(Grid, F32), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".rows", [], None, MeshRows) => [("", None)],
        }
    };
    (Mesh(Stream, Card), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".stream", ["-DPENGVIN_NVK"], None, Plain) => [("", None)],
        }
    };
    (Pixel(Module, Card), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".module", ["-DPENGVIN_NVK"], None, Plain) => [("", None)],
        }
    };
    (Pixel(Arc, F32), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".arc", [], None, Plain) => [("", Some(true))],
        }
    };
    (Compute(Raw, Integer), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".identity.native", ["-DPENGVIN_GFX12"], Some(Wave64::Native), Plain) => [("", None, ".validation")],
        }
    };
    (Compute(Native, Integer), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".identity.native", [], Some(Wave64::Native), Plain) => [("", None, ".validation")],
        }
    };
    (Compute(Module, Card), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".module", ["-DPENGVIN_NVK"], None, Plain) => [("", None)],
        }
    };
    (Compute(Module, Rows), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".module", ["-DPENGVIN_NVK"], None, Plain) => [("", None)],
            (".rows", ["-DPENGVIN_NVK", "-DPENGVIN_ROWS"], None, DispatchRows) => [("", None)],
        }
    };
    (Compute(Arc, F32), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".arc", [], None, Plain) => [("", Some(false)), (".ftz", Some(true))],
        }
    };
    (Compute(ArcPaired, Integer), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".arc", [], Some(Wave64::Paired), Plain) => [("", None)],
        }
    };
    (Compute(Raw, F32), $emit:ident, $($shader:tt)*) => {
        $emit! {
            $($shader)*;
            (".identity", [], None, Plain) => [
                ("", Some(false), ".validation"),
                (".ftz", Some(true), ".validation")
            ],
        }
    };
}

const FOG_MARCH_SAMPLERS: &[[u32; 4]] = &[
    [0x0092, 0x00c0_0000, 0x1450_0000, 0],
    [0x0092, 0x00c0_0000, 0x1850_0000, 0],
    [0x0180, 0x00c0_0000, 0x1450_0000, 0],
    [0x0000, 0x00c0_0000, 0x1450_0000, 0],
    [0x0000, 0x00c0_0000, 0x1850_0000, 0],
    [0x01b6, 0x00c0_0000, 0x1850_0000, 0],
    [0x0092, 0x00c0_0000, 0x1400_0000, 0],
    [0x3092, 0x00c0_0000, 0x1850_0000, 0],
];

// Without clouds there is no layer sampler, and the title's programs reach the ground before the noise.
const FOG_MARCH_CLEAR_SAMPLERS: &[[u32; 4]] = &[
    [0x0092, 0x00c0_0000, 0x1450_0000, 0],
    [0x0092, 0x00c0_0000, 0x1850_0000, 0],
    [0x0000, 0x00c0_0000, 0x1450_0000, 0],
    [0x01b6, 0x00c0_0000, 0x1850_0000, 0],
    [0x0000, 0x00c0_0000, 0x1850_0000, 0],
    [0x0092, 0x00c0_0000, 0x1400_0000, 0],
    [0x3092, 0x00c0_0000, 0x1850_0000, 0],
];

shaders! {
    cascade("cascade.mesh", ["-g0"]) {
        stage: Mesh(Grid, F32),
        matches: cascade::matches,
        architectures: &[Architecture::Rdna2, Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: false,
    }
    vehicle("vehicle.mesh", []) {
        stage: Mesh,
        matches: vehicle::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }
    vehicle_skin4("vehicle.mesh", ["-DPENGVIN_SKIN4"]) {
        stage: Mesh,
        matches: vehicle_skin4_gfx103::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }
    vehicle_nodeform("vehicle.mesh", ["-DPENGVIN_NO_DEFORM"]) {
        stage: Mesh,
        matches: vehicle_nodeform_gfx103::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }
    vehicle_gfx103("vehicle.mesh", ["-DPENGVIN_GFX103"]) {
        stage: Mesh,
        matches: vehicle::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }
    vehicle_skin4_gfx103("vehicle.mesh", ["-DPENGVIN_GFX103", "-DPENGVIN_SKIN4"]) {
        stage: Mesh,
        matches: vehicle_skin4_gfx103::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }
    vehicle_nodeform_gfx103("vehicle.mesh", ["-DPENGVIN_GFX103", "-DPENGVIN_NO_DEFORM"]) {
        stage: Mesh,
        matches: vehicle_nodeform_gfx103::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }
    vehicle_pixel("vehicle.frag", []) {
        stage: Pixel,
        matches: vehicle_pixel::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }
    vehicle_nodeform_pixel("vehicle.frag", ["-DPENGVIN_NO_DEFORM"]) {
        stage: Pixel,
        matches: vehicle_nodeform_pixel::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }
    vehicle_pixel_gfx12("vehicle.frag", ["-DPENGVIN_GFX12"]) {
        stage: Pixel(Quad, F32),
        matches: vehicle_pixel::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }
    vehicle_nodeform_pixel_gfx12("vehicle.frag", ["-DPENGVIN_GFX12", "-DPENGVIN_NO_DEFORM"]) {
        stage: Pixel(Quad, F32),
        matches: vehicle_nodeform_pixel::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    cloud_density_gfx103("cloud_density.comp", ["-DPENGVIN_GFX103"]) {
        stage: Compute(Raw, F32),
        matches: compute::CLOUDS,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    cloud_density("cloud_density.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::CLOUDS,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    cloud_density_gfx11("cloud_density.comp", ["-DPENGVIN_GFX11"]) {
        stage: Compute(Raw, F32),
        matches: compute::CLOUDS,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    // Selected on no card: the ray_bin_offsets replay times the parallel kernel against it.
    ray_bin_offsets("ray_bin_offsets.comp", []) {
        stage: Compute(Raw, Integer),
        matches: ray_bin_offsets::matches,
        architectures: &[],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }
    ray_bin_offsets_gfx12("ray_bin_offsets.comp", ["-DPARALLEL_TILES"]) {
        stage: Compute(Raw, Integer),
        matches: ray_bin_offsets::matches,
        architectures: &[Architecture::Rdna3, Architecture::Rdna4],
        workgroup_size: [512, 1, 1],
        lds_dwords: 2 * 8 * 64 + 2 * 8,
        uses_raw_desc: true,
        automatic: true,
    }
    ray_bin_offsets_gfx103("ray_bin_offsets.comp", ["-DPENGVIN_GFX103", "-DPARALLEL_TILES"]) {
        stage: Compute(Native, Integer),
        matches: ray_bin_offsets::matches,
        architectures: &[Architecture::Rdna2],
        workgroup_size: [512, 1, 1],
        lds_dwords: 2 * 8 * 64 + 2 * 8,
        uses_raw_desc: true,
        automatic: true,
    }

    radix_scatter("radix_scatter.comp", ["-DAHEAD=16"]) {
        stage: Compute(Raw, F32),
        matches: radix_scatter::matches,
        architectures: &[Architecture::Rdna3, Architecture::Rdna4],
        lds_dwords: 264,
        uses_raw_desc: true,
        automatic: true,
    }

    radix_scatter_gfx103("radix_scatter.comp", ["-DTYPED_BUFFER_GFX103", "-DAHEAD=16"]) {
        stage: Compute(Raw, F32),
        matches: radix_scatter::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 264,
        uses_raw_desc: true,
        automatic: true,
    }

    s13("s13.comp", []) {
        stage: Compute(Raw, F32),
        matches: s13::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    s13_gfx103("s13.comp", ["-DPENGVIN_GFX103"]) {
        stage: Compute(Raw, F32),
        matches: s13::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    jump_flood("jump_flood.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::JUMP_FLOOD,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    wind_field("wind_field.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::WIND_FIELD,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 216,
        uses_raw_desc: true,
        automatic: true,
    }

    fluid_projection("fluid_projection.comp", []) {
        stage: Compute(Raw, F32),
        matches: fluid_projection::matches,
        architectures: &[Architecture::Rdna2, Architecture::Rdna3, Architecture::Rdna4],
        lds_dwords: 216,
        uses_raw_desc: true,
    }

    temporal_resolve("temporal_resolve.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::TEMPORAL,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    temporal_resolve_gfx103("temporal_resolve.comp", ["-DPENGVIN_GFX103"]) {
        stage: Compute(Raw, F32),
        matches: compute::TEMPORAL,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    temporal_resolve_gfx11("temporal_resolve.comp", ["-DPENGVIN_GFX11"]) {
        stage: Compute(Raw, F32),
        matches: compute::TEMPORAL,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    ped_skinning_gfx103("ped_skinning.comp", ["-DPED_GFX103"]) {
        stage: Compute(Raw, F32),
        matches: compute::SKINNING,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    ped_skinning_gfx11("ped_skinning.comp", ["-DPED_NATIVE_RAW"]) {
        stage: Compute(Raw, F32),
        matches: compute::SKINNING,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    ped_skinning_gfx12("ped_skinning.comp", ["-DPED_GFX12"]) {
        stage: Compute(Raw, F32),
        matches: compute::SKINNING,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    probe_shadow_gfx103("probe_shadow.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::PROBE_SHADOW,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    screen_probes_gfx103("screen_probes.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::SCREEN_PROBES,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    ray_binning_gfx103("ray_binning.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::RAY_BINNING,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    ray_binning_mirrors_gfx103("ray_binning.comp", ["-DPLANAR_CAR_MIRRORS"]) {
        stage: Compute(Raw, F32),
        matches: compute::RAY_BINNING_MIRRORS,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    ray_binning_gfx11("ray_binning.comp", ["-DRAY_BINNING_GFX11"]) {
        stage: Compute(Raw, F32),
        matches: compute::RAY_BINNING,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    ray_binning_mirrors_gfx11("ray_binning.comp", ["-DRAY_BINNING_GFX11", "-DPLANAR_CAR_MIRRORS"]) {
        stage: Compute(Raw, F32),
        matches: compute::RAY_BINNING_MIRRORS,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    ray_binning_gfx12("ray_binning.comp", ["-DRAY_BINNING_GFX12"]) {
        stage: Compute(Raw, F32),
        matches: compute::RAY_BINNING,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    ray_binning_mirrors_gfx12("ray_binning.comp", ["-DRAY_BINNING_GFX12", "-DPLANAR_CAR_MIRRORS"]) {
        stage: Compute(Raw, F32),
        matches: compute::RAY_BINNING_MIRRORS,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    rigid_skinning_velocity_gfx103("rigid_skinning_velocity.comp", ["-DPENGVIN_GFX103"]) {
        stage: Compute(Raw, F32),
        matches: compute::RIGID,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    rigid_skinning_velocity_gfx11("rigid_skinning_velocity.comp", ["-DPENGVIN_GFX11"]) {
        stage: Compute(Raw, F32),
        matches: compute::RIGID,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    rigid_skinning_velocity_gfx12("rigid_skinning_velocity.comp", ["-DPENGVIN_GFX12"]) {
        stage: Compute(Raw, F32),
        matches: compute::RIGID,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    terrain_material("terrain_material.frag", []) {
        stage: Pixel(Quad, F32),
        matches: terrain_material::matches,
        architectures: &[Architecture::Rdna3, Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
    }

    terrain_material_gfx103("terrain_material.frag", ["-DPENGVIN_GFX103"]) {
        stage: Pixel(Quad, F32),
        matches: terrain_material::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
    }

    terrain_material_nvk("terrain_material.frag", []) {
        stage: Pixel(Module, Card),
        matches: terrain_material::matches,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
    }

    terrain_material_nvk_heap("terrain_material.frag", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: terrain_material::matches,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
    }

    deferred_textured_alpha_clip_mesh("deferred_textured_alpha_clip.mesh", []) {
        stage: Mesh,
        matches: deferred_textured_alpha_clip_mesh::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        explicit: true,
    }

    deferred_textured_alpha_clip_pixel("deferred_textured_alpha_clip.frag", []) {
        stage: Pixel,
        matches: deferred_textured_alpha_clip_pixel::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
        explicit: true,
    }

    deferred_textured_alpha_clip_mesh_gfx12("deferred_textured_alpha_clip.mesh", ["-DPENGVIN_GFX12"]) {
        stage: Mesh,
        matches: deferred_textured_alpha_clip_mesh::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        explicit: true,
    }

    deferred_textured_alpha_clip_pixel_gfx12("deferred_textured_alpha_clip.frag", ["-DPENGVIN_GFX12"]) {
        stage: Pixel,
        matches: deferred_textured_alpha_clip_pixel::matches,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
        explicit: true,
    }

    deferred_textured_terrain_normal_tint_mesh("deferred_textured_terrain_normal_tint.mesh", []) {
        stage: Mesh,
        matches: deferred_textured_terrain_normal_tint_mesh::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    final_gather_gfx103("final_gather.comp", ["-DPENGVIN_GFX103"]) {
        stage: Compute(Raw, F32),
        matches: compute::GATHER,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    final_gather_transmission_gfx103("final_gather.comp", ["-DPENGVIN_GFX103", "-DFINAL_GATHER_TRANSMISSION"]) {
        stage: Compute(Raw, F32),
        matches: compute::TRANSMISSION,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    final_gather_gfx11("final_gather.comp", ["-DPENGVIN_GFX11"]) {
        stage: Compute(Raw, F32),
        matches: compute::GATHER,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    final_gather_transmission_gfx11("final_gather.comp", ["-DPENGVIN_GFX11", "-DFINAL_GATHER_TRANSMISSION"]) {
        stage: Compute(Raw, F32),
        matches: compute::TRANSMISSION,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    final_gather_regular_gfx12("final_gather.comp", ["-DPENGVIN_GFX12"]) {
        stage: Compute(Raw, F32),
        matches: compute::GATHER,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    final_gather_gfx12("final_gather.comp", ["-DPENGVIN_GFX12", "-DFINAL_GATHER_TRANSMISSION"]) {
        stage: Compute(Raw, F32),
        matches: compute::TRANSMISSION,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    irradiance_cache_shade_verify_gfx103("irradiance_cache_shade_verify.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::SHADE_VERIFY,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    irradiance_cache_shade_verify_gfx11("irradiance_cache_shade_verify.comp", ["-DPENGVIN_GFX11"]) {
        stage: Compute(Raw, F32),
        matches: compute::SHADE_VERIFY,
        architectures: &[Architecture::Rdna3],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    irradiance_cache_shade_verify_gfx12("irradiance_cache_shade_verify.comp", ["-DPENGVIN_GFX12"]) {
        stage: Compute(Raw, F32),
        matches: compute::SHADE_VERIFY,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    foliage("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u"]) {
        stage: Pixel(Quad, F32),
        matches: foliage::matches,
        architectures: &[Architecture::Rdna3, Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
    }

    foliage_gfx103("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DPENGVIN_GFX103"]) {
        stage: Pixel(Quad, F32),
        matches: foliage::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
    }

    animated_foliage("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u"]) {
        stage: Pixel(Quad, F32),
        matches: animated_foliage::matches,
        architectures: &[Architecture::Rdna3, Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
    }

    animated_foliage_gfx103("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DPENGVIN_GFX103"]) {
        stage: Pixel(Quad, F32),
        matches: animated_foliage::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        uses_demote: true,
    }

    prop_foliage_deferred_mesh_gfx103("prop_foliage_deferred.mesh", []) {
        stage: Mesh,
        matches: prop_foliage_deferred_mesh_gfx103::matches,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
    }

    prop_foliage_nvk("foliage_meshlets.comp", []) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::props,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    prop_foliage_nvk_branches("foliage_meshlets.comp", ["-DBRANCHES"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::props,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    prop_foliage_nvk_wind("foliage_meshlets.comp", ["-DWIND"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::props,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    prop_foliage_nvk_heap("foliage_meshlets.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::props,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    prop_foliage_nvk_heap_branches("foliage_meshlets.comp", ["-DBRANCHES", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::props,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    prop_foliage_nvk_heap_wind("foliage_meshlets.comp", ["-DWIND", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::props,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    skinned_foliage_nvk("foliage_meshlets.comp", ["-DSKINNED"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::skinned,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    skinned_foliage_nvk_branches("foliage_meshlets.comp", ["-DSKINNED", "-DBRANCHES"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::skinned,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    skinned_foliage_nvk_wind("foliage_meshlets.comp", ["-DSKINNED", "-DWIND"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::skinned,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    skinned_foliage_nvk_heap("foliage_meshlets.comp", ["-DSKINNED", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::skinned,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    skinned_foliage_nvk_heap_branches("foliage_meshlets.comp", ["-DSKINNED", "-DBRANCHES", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::skinned,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    skinned_foliage_nvk_heap_wind("foliage_meshlets.comp", ["-DSKINNED", "-DWIND", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::skinned,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shadow_nvk("foliage_meshlets.comp", ["-DSHADOW"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::shadows,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shadow_nvk_branches("foliage_meshlets.comp", ["-DSHADOW", "-DBRANCHES"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::shadows,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shadow_nvk_wind("foliage_meshlets.comp", ["-DSHADOW", "-DWIND"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::shadows,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shadow_nvk_heap("foliage_meshlets.comp", ["-DSHADOW", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::shadows,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shadow_nvk_heap_branches("foliage_meshlets.comp", ["-DSHADOW", "-DBRANCHES", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::shadows,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shadow_nvk_heap_wind("foliage_meshlets.comp", ["-DSHADOW", "-DWIND", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Stream, Card),
        matches: foliage_meshlets::shadows,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 0,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_nvk("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::foliage,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_nvk_heap("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::foliage,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shade_nvk("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DSHADE"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::foliage_shade,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_shade_nvk_heap("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DSHADE", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::foliage_shade,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_lay_nvk("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DLAY"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::foliage_lay,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    foliage_lay_nvk_heap("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DLAY", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::foliage_lay,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    animated_foliage_nvk("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::animated_foliage,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    animated_foliage_nvk_heap("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::animated_foliage,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    animated_foliage_shade_nvk("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DSHADE"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::animated_foliage_shade,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    animated_foliage_shade_nvk_heap("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DSHADE", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::animated_foliage_shade,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    animated_foliage_lay_nvk("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DLAY"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::animated_foliage_lay,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    animated_foliage_lay_nvk_heap("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DLAY", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::animated_foliage_lay,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_foliage_nvk("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DMARCHED"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_foliage,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_foliage_nvk_heap("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DMARCHED", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_foliage,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_foliage_shade_nvk("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DMARCHED", "-DSHADE"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_foliage_shade,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_foliage_shade_nvk_heap("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DMARCHED", "-DSHADE", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_foliage_shade,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_foliage_lay_nvk("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DMARCHED", "-DLAY"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_foliage_lay,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_foliage_lay_nvk_heap("foliage.frag", ["-DCAMERA=320u", "-DJITTER=192u", "-DMARCHED", "-DLAY", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_foliage_lay,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_animated_foliage_nvk("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DMARCHED"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_animated_foliage,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_animated_foliage_nvk_heap("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DMARCHED", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_animated_foliage,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_animated_foliage_shade_nvk("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DMARCHED", "-DSHADE"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_animated_foliage_shade,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_animated_foliage_shade_nvk_heap("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DMARCHED", "-DSHADE", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_animated_foliage_shade,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_animated_foliage_lay_nvk("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DMARCHED", "-DLAY"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_animated_foliage_lay,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    marched_animated_foliage_lay_nvk_heap("foliage.frag", ["-DCAMERA=384u", "-DJITTER=224u", "-DMARCHED", "-DLAY", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: foliage_pixels::marched_animated_foliage_lay,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        uses_demote: true,
        lays: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    tiled_plain_nvk("tiled_lighting.frag", []) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::PLAIN,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_plain_nvk_heap("tiled_lighting.frag", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::PLAIN,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_plain_nvk("tiled_lighting.frag", ["-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_PLAIN,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_plain_nvk_heap("tiled_lighting.frag", ["-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_PLAIN,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_leaf_nvk("tiled_lighting.frag", ["-DTRANSLUCENT"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::LEAF,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_leaf_nvk_heap("tiled_lighting.frag", ["-DTRANSLUCENT", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::LEAF,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_leaf_nvk("tiled_lighting.frag", ["-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_LEAF,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_leaf_nvk_heap("tiled_lighting.frag", ["-DTRANSLUCENT", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_LEAF,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_cloth_nvk("tiled_lighting.frag", ["-DSHEEN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::CLOTH,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_cloth_nvk_heap("tiled_lighting.frag", ["-DSHEEN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::CLOTH,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_cloth_nvk("tiled_lighting.frag", ["-DSHEEN", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_CLOTH,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_cloth_nvk_heap("tiled_lighting.frag", ["-DSHEEN", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_CLOTH,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_lacquer_nvk("tiled_lighting.frag", ["-DLACQUER"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::LACQUER,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_lacquer_nvk_heap("tiled_lighting.frag", ["-DLACQUER", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::LACQUER,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_lacquer_nvk("tiled_lighting.frag", ["-DLACQUER", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_LACQUER,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_lacquer_nvk_heap("tiled_lighting.frag", ["-DLACQUER", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_LACQUER,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_hair_nvk("tiled_lighting.frag", ["-DHAIR", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_HAIR,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_hair_nvk_heap("tiled_lighting.frag", ["-DHAIR", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_HAIR,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_ground_nvk("tiled_lighting.frag", ["-DGLINTS", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_GROUND,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_ground_nvk_heap("tiled_lighting.frag", ["-DGLINTS", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_GROUND,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_grass_nvk("tiled_lighting.frag", ["-DGLINTS", "-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_GRASS,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_grass_nvk_heap("tiled_lighting.frag", ["-DGLINTS", "-DTRANSLUCENT", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_GRASS,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_plain_nvk("tiled_lighting.frag", ["-DWET"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_PLAIN,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_plain_nvk_heap("tiled_lighting.frag", ["-DWET", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_PLAIN,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_plain_nvk("tiled_lighting.frag", ["-DWET", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_PLAIN,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_plain_nvk_heap("tiled_lighting.frag", ["-DWET", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_PLAIN,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_leaf_nvk("tiled_lighting.frag", ["-DWET", "-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_LEAF,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_leaf_nvk_heap("tiled_lighting.frag", ["-DWET", "-DTRANSLUCENT", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_LEAF,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_leaf_nvk("tiled_lighting.frag", ["-DWET", "-DTRANSLUCENT"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_LEAF,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_leaf_nvk_heap("tiled_lighting.frag", ["-DWET", "-DTRANSLUCENT", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_LEAF,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_ground_nvk("tiled_lighting.frag", ["-DWET", "-DGLINTS", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_GROUND,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_ground_nvk_heap("tiled_lighting.frag", ["-DWET", "-DGLINTS", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_GROUND,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_ground_nvk("tiled_lighting.frag", ["-DWET", "-DGLINTS"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_GROUND,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_ground_nvk_heap("tiled_lighting.frag", ["-DWET", "-DGLINTS", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_GROUND,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_grass_nvk("tiled_lighting.frag", ["-DWET", "-DGLINTS", "-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_GRASS,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_grass_nvk_heap("tiled_lighting.frag", ["-DWET", "-DGLINTS", "-DTRANSLUCENT", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_GRASS,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_grass_nvk("tiled_lighting.frag", ["-DWET", "-DGLINTS", "-DTRANSLUCENT"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_GRASS,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_grass_nvk_heap("tiled_lighting.frag", ["-DWET", "-DGLINTS", "-DTRANSLUCENT", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_GRASS,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_grass_nvk("tiled_lighting.frag", ["-DGLINTS", "-DTRANSLUCENT"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::GRASS,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_grass_nvk_heap("tiled_lighting.frag", ["-DGLINTS", "-DTRANSLUCENT", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::GRASS,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_glowing_nvk("tiled_lighting.frag", ["-DEMISSIVE"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::GLOWING,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_glowing_nvk_heap("tiled_lighting.frag", ["-DEMISSIVE", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::GLOWING,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_glowing_nvk("tiled_lighting.frag", ["-DEMISSIVE", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_GLOWING,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_glowing_nvk_heap("tiled_lighting.frag", ["-DEMISSIVE", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_GLOWING,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_glowing_nvk("tiled_lighting.frag", ["-DWET", "-DEMISSIVE", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_GLOWING,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_glowing_nvk_heap("tiled_lighting.frag", ["-DWET", "-DEMISSIVE", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_GLOWING,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_glowing_nvk("tiled_lighting.frag", ["-DWET", "-DEMISSIVE"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_GLOWING,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_glowing_nvk_heap("tiled_lighting.frag", ["-DWET", "-DEMISSIVE", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_GLOWING,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_cloth_nvk("tiled_lighting.frag", ["-DWET", "-DSHEEN", "-DSUN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_CLOTH,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_cloth_nvk_heap("tiled_lighting.frag", ["-DWET", "-DSHEEN", "-DSUN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::SUNLIT_WET_CLOTH,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_cloth_nvk("tiled_lighting.frag", ["-DWET", "-DSHEEN"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_CLOTH,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_cloth_nvk_heap("tiled_lighting.frag", ["-DWET", "-DSHEEN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Pixel(Module, Card),
        matches: tiled_lighting::WET_CLOTH,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    irradiance_cache_shade_gfx103("irradiance_cache_shade_verify.comp", ["-DIRRADIANCE_CACHE_SHADE"]) {
        stage: Compute(Raw, F32),
        matches: compute::SHADE,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    irradiance_cache_shade_gfx12("irradiance_cache_shade_verify.comp", ["-DPENGVIN_GFX12", "-DIRRADIANCE_CACHE_SHADE"]) {
        stage: Compute(Raw, F32),
        matches: compute::SHADE,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    primary_shade_gfx103("primary_shade.comp", []) {
        stage: Compute(Raw, F32),
        matches: compute::PRIMARY_SHADE,
        architectures: &[Architecture::Rdna2],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    primary_shade_gfx12("primary_shade.comp", ["-DPENGVIN_GFX12"]) {
        stage: Compute(Raw, F32),
        matches: compute::PRIMARY_SHADE,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 0,
        uses_raw_desc: true,
        automatic: true,
    }

    final_gather_nvk("light_gather.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::GATHER,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x1b6, 0x00c0_0000, 0x1850_0000, 0]],
    }

    final_gather_nvk_heap("light_gather.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::GATHER,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x1b6, 0x00c0_0000, 0x1850_0000, 0]],
    }

    final_gather_transmission_nvk("light_gather.comp", ["-DFINAL_GATHER_TRANSMISSION"]) {
        stage: Compute(Module, Card),
        matches: compute::TRANSMISSION,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x1b6, 0x00c0_0000, 0x1850_0000, 0]],
    }

    final_gather_transmission_nvk_heap("light_gather.comp", ["-DFINAL_GATHER_TRANSMISSION", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::TRANSMISSION,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x1b6, 0x00c0_0000, 0x1850_0000, 0]],
    }

    temporal_resolve_nvk("light_history.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::TEMPORAL,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0]],
    }

    temporal_resolve_nvk_heap("light_history.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::TEMPORAL,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0]],
    }

    antialias_nvk("antialias.comp", []) {
        stage: Compute(Module, Card),
        matches: antialias::matches,
        architectures: &[Architecture::Nvk],
        lds_dwords: 600,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    antialias_nvk_heap("antialias.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: antialias::matches,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 600,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    antialias_measuring_nvk("antialias.comp", ["-DSTATS"]) {
        stage: Compute(Module, Card),
        matches: antialias::matches,
        architectures: &[Architecture::Nvk],
        lds_dwords: 890,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    antialias_measuring_nvk_heap("antialias.comp", ["-DPENGVIN_NVK_HEAP", "-DSTATS"]) {
        stage: Compute(Module, Card),
        matches: antialias::matches,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 890,
        uses_raw_desc: false,
        explicit: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    tiled_sun_shadow_nvk("tiled_sun_shadow.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::TILED_SUN_SHADOW,
        architectures: &[Architecture::Nvk],
        lds_dwords: 4,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0], [0x3092, 0x00c0_0000, 0x1850_0000, 0], [0x1b6, 0x00c0_0000, 0x1400_0000, 0]],
    }

    tiled_sun_shadow_nvk_heap("tiled_sun_shadow.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::TILED_SUN_SHADOW,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 4,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0], [0x3092, 0x00c0_0000, 0x1850_0000, 0], [0x1b6, 0x00c0_0000, 0x1400_0000, 0]],
    }

    tiled_sun_shadow_checkered_nvk("tiled_sun_shadow.comp", ["-DCHECKERED"]) {
        stage: Compute(Module, Card),
        matches: compute::TILED_SUN_SHADOW_CHECKERED,
        architectures: &[Architecture::Nvk],
        lds_dwords: 4,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0], [0x3092, 0x00c0_0000, 0x1850_0000, 0], [0x1b6, 0x00c0_0000, 0x1400_0000, 0]],
    }

    tiled_sun_shadow_checkered_nvk_heap("tiled_sun_shadow.comp", ["-DPENGVIN_NVK_HEAP", "-DCHECKERED"]) {
        stage: Compute(Module, Card),
        matches: compute::TILED_SUN_SHADOW_CHECKERED,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 4,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0], [0x3092, 0x00c0_0000, 0x1850_0000, 0], [0x1b6, 0x00c0_0000, 0x1400_0000, 0]],
    }

    fog_march_nvk("fog_march.comp", ["-DLIST=2", "-DCLOUDS"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH,
        architectures: &[Architecture::Nvk],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_SAMPLERS,
    }

    fog_march_nvk_heap("fog_march.comp", ["-DLIST=2", "-DCLOUDS", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_SAMPLERS,
    }

    fog_march_local_nvk("fog_march.comp", ["-DLIST=3", "-DCLOUDS", "-DLOCAL_FOG"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_LOCAL,
        architectures: &[Architecture::Nvk],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_SAMPLERS,
    }

    fog_march_local_nvk_heap("fog_march.comp", ["-DLIST=3", "-DCLOUDS", "-DLOCAL_FOG", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_LOCAL,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_SAMPLERS,
    }

    fog_march_clear_nvk("fog_march.comp", ["-DLIST=0"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR,
        architectures: &[Architecture::Nvk],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    fog_march_clear_nvk_heap("fog_march.comp", ["-DLIST=0", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    fog_march_clear_local_nvk("fog_march.comp", ["-DLIST=1", "-DLOCAL_FOG"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR_LOCAL,
        architectures: &[Architecture::Nvk],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    fog_march_clear_local_nvk_heap("fog_march.comp", ["-DLIST=1", "-DLOCAL_FOG", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR_LOCAL,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    fog_march_clear_16_nvk("fog_march.comp", ["-DLIST=16"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR_16,
        architectures: &[Architecture::Nvk],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    fog_march_clear_16_nvk_heap("fog_march.comp", ["-DLIST=16", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR_16,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    fog_march_clear_local_17_nvk("fog_march.comp", ["-DLIST=17", "-DLOCAL_FOG"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR_LOCAL_17,
        architectures: &[Architecture::Nvk],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    fog_march_clear_local_17_nvk_heap("fog_march.comp", ["-DLIST=17", "-DLOCAL_FOG", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::FOG_MARCH_CLEAR_LOCAL_17,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 1016,
        uses_raw_desc: false,
        samplers: FOG_MARCH_CLEAR_SAMPLERS,
    }

    ped_skinning_nvk("ped_skinning.comp", []) {
        stage: Compute(Module, Rows),
        matches: compute::SKINNING,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_skinning_nvk_heap("ped_skinning.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Rows),
        matches: compute::SKINNING,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_base_nvk("ped_standard_skinning.comp", []) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_BASE,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_base_nvk_heap("ped_standard_skinning.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_BASE,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_dq_nvk("ped_standard_skinning.comp", ["-DPED_STANDARD_DQ"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_DQ,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_dq_nvk_heap("ped_standard_skinning.comp", ["-DPENGVIN_NVK_HEAP", "-DPED_STANDARD_DQ"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_DQ,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_delta_nvk("ped_standard_skinning.comp", ["-DPED_STANDARD_DELTA"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_DELTA,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_delta_nvk_heap("ped_standard_skinning.comp", ["-DPENGVIN_NVK_HEAP", "-DPED_STANDARD_DELTA"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_DELTA,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_morph_nvk("ped_standard_skinning.comp", ["-DPED_STANDARD_MORPH"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_MORPH,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_morph_nvk_heap("ped_standard_skinning.comp", ["-DPENGVIN_NVK_HEAP", "-DPED_STANDARD_MORPH"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_MORPH,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    ped_standard_skinning_wind_dq_nvk("ped_standard_skinning.comp", ["-DPED_STANDARD_WIND", "-DPED_STANDARD_DQ"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_WIND_DQ,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    ped_standard_skinning_wind_dq_nvk_heap("ped_standard_skinning.comp", ["-DPENGVIN_NVK_HEAP", "-DPED_STANDARD_WIND", "-DPED_STANDARD_DQ"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_WIND_DQ,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    ped_standard_skinning_wind_morph_nvk("ped_standard_skinning.comp", ["-DPED_STANDARD_WIND", "-DPED_STANDARD_MORPH"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_WIND_MORPH,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    ped_standard_skinning_wind_morph_nvk_heap("ped_standard_skinning.comp", ["-DPENGVIN_NVK_HEAP", "-DPED_STANDARD_WIND", "-DPED_STANDARD_MORPH"]) {
        stage: Compute(Module, Rows),
        matches: compute::PED_STANDARD_WIND_MORPH,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    rigid_skinning_velocity_nvk("rigid_skinning_velocity.comp", []) {
        stage: Compute(Module, Rows),
        matches: compute::RIGID,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    rigid_skinning_velocity_nvk_heap("rigid_skinning_velocity.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Rows),
        matches: compute::RIGID,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    s13_nvk("s13.comp", []) {
        stage: Compute(Module, Card),
        matches: s13::matches,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    s13_nvk_heap("s13.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: s13::matches,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    probe_shadow_nvk("probe_shadow.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::PROBE_SHADOW,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    probe_shadow_nvk_heap("probe_shadow.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::PROBE_SHADOW,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    screen_probes_nvk("screen_probes.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::SCREEN_PROBES,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    screen_probes_nvk_heap("screen_probes.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::SCREEN_PROBES,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
    }

    probe_gather_primary_nvk("probe_gather.comp", ["-DPRIMARY"]) {
        stage: Compute(Module, Card),
        matches: compute::PROBE_GATHER_PRIMARY,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1850_0000, 0]],
    }

    probe_gather_primary_nvk_heap("probe_gather.comp", ["-DPRIMARY", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::PROBE_GATHER_PRIMARY,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1850_0000, 0]],
    }

    probe_gather_cache_nvk("probe_gather.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::PROBE_GATHER_CACHE,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1850_0000, 0]],
    }

    probe_gather_cache_nvk_heap("probe_gather.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::PROBE_GATHER_CACHE,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1850_0000, 0]],
    }

    ray_binning_nvk("ray_binning.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::RAY_BINNING,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    ray_binning_mirrors_nvk("ray_binning.comp", ["-DPLANAR_CAR_MIRRORS"]) {
        stage: Compute(Module, Card),
        matches: compute::RAY_BINNING_MIRRORS,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    ray_binning_nvk_heap("ray_binning.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::RAY_BINNING,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    ray_binning_mirrors_nvk_heap("ray_binning.comp", ["-DPENGVIN_NVK_HEAP", "-DPLANAR_CAR_MIRRORS"]) {
        stage: Compute(Module, Card),
        matches: compute::RAY_BINNING_MIRRORS,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    irradiance_cache_shade_nvk("irradiance_cache_shade_verify.comp", ["-DIRRADIANCE_CACHE_SHADE"]) {
        stage: Compute(Module, Card),
        matches: compute::SHADE,
        architectures: &[Architecture::Nvk],
        lds_dwords: 2,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    irradiance_cache_shade_nvk_heap("irradiance_cache_shade_verify.comp", ["-DIRRADIANCE_CACHE_SHADE", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::SHADE,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 2,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    irradiance_cache_shade_verify_nvk("irradiance_cache_shade_verify.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::SHADE_VERIFY,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    irradiance_cache_shade_verify_nvk_heap("irradiance_cache_shade_verify.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::SHADE_VERIFY,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    primary_shade_nvk("primary_shade.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::PRIMARY_SHADE,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    primary_shade_nvk_heap("primary_shade.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::PRIMARY_SHADE,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    cloud_density_nvk("cloud_density.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::CLOUDS,
        architectures: &[Architecture::Nvk],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0]],
    }

    cloud_density_nvk_heap("cloud_density.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::CLOUDS,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 0,
        uses_raw_desc: false,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0]],
    }

    ray_bin_offsets_nvk("ray_bin_offsets.comp", []) {
        stage: Compute(Module, Card),
        matches: ray_bin_offsets::matches,
        architectures: &[Architecture::Nvk],
        lds_dwords: 3 * 64 * 8 + 2 * 8 + 1,
        uses_raw_desc: false,
    }

    ray_bin_offsets_nvk_heap("ray_bin_offsets.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: ray_bin_offsets::matches,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 3 * 64 * 8 + 2 * 8 + 1,
        uses_raw_desc: false,
    }

    radix_scatter_nvk("radix_scatter.comp", ["-DAHEAD=16"]) {
        stage: Compute(Module, Card),
        matches: radix_scatter::matches,
        architectures: &[Architecture::Nvk],
        lds_dwords: 264,
        uses_raw_desc: false,
    }

    radix_scatter_nvk_heap("radix_scatter.comp", ["-DAHEAD=16", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: radix_scatter::matches,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 264,
        uses_raw_desc: false,
    }

    shadow_dilate_3_gfx12("shadow_dilate.comp", ["-DPENGVIN_GFX12", "-DREACH=3"]) {
        stage: Compute(Raw, F32),
        matches: compute::SHADOW_DILATE_3,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 448,
        uses_raw_desc: true,
        automatic: true,
    }

    shadow_dilate_1_gfx12("shadow_dilate.comp", ["-DPENGVIN_GFX12", "-DREACH=1"]) {
        stage: Compute(Raw, F32),
        matches: compute::SHADOW_DILATE_1,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 256,
        uses_raw_desc: true,
        automatic: true,
    }

    shadow_dilate_gfx12("shadow_dilate.comp", ["-DPENGVIN_GFX12"]) {
        stage: Compute(Raw, F32),
        matches: compute::SHADOW_DILATE_5,
        architectures: &[Architecture::Rdna4],
        lds_dwords: 2432,
        uses_raw_desc: true,
        automatic: true,
    }

    shadow_dilate_nvk("shadow_dilate.comp", []) {
        stage: Compute(Module, Card),
        matches: compute::SHADOW_DILATE_5,
        architectures: &[Architecture::Nvk],
        lds_dwords: 2304,
        uses_raw_desc: false,
    }

    shadow_dilate_nvk_heap("shadow_dilate.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: compute::SHADOW_DILATE_5,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 2304,
        uses_raw_desc: false,
    }

    fluid_projection_nvk("fluid_projection.comp", []) {
        stage: Compute(Module, Card),
        matches: fluid_projection::matches,
        architectures: &[Architecture::Nvk],
        lds_dwords: 216,
        uses_raw_desc: false,
    }

    fluid_projection_nvk_heap("fluid_projection.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: fluid_projection::matches,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 216,
        uses_raw_desc: false,
    }

    transform_skin_d_nvk("transform_skin_d.mesh", []) {
        stage: Mesh(Module, Card),
        matches: transform_skin_d::matches,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 1536,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    transform_skin_d_nvk_heap("transform_skin_d.mesh", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: transform_skin_d::matches,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 1536,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    transmission_blur_across_nvk("transmission_blur.comp", []) {
        stage: Compute(Module, Card),
        matches: transmission_blur::across,
        architectures: &[Architecture::Nvk],
        lds_dwords: 514,
        uses_raw_desc: false,
    }

    transmission_blur_across_nvk_heap("transmission_blur.comp", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: transmission_blur::across,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 514,
        uses_raw_desc: false,
    }

    transmission_blur_down_nvk("transmission_blur.comp", ["-DDOWN"]) {
        stage: Compute(Module, Card),
        matches: transmission_blur::down,
        architectures: &[Architecture::Nvk],
        lds_dwords: 387,
        uses_raw_desc: false,
    }

    transmission_blur_down_nvk_heap("transmission_blur.comp", ["-DDOWN", "-DPENGVIN_NVK_HEAP"]) {
        stage: Compute(Module, Card),
        matches: transmission_blur::down,
        architectures: &[Architecture::NvkHeap],
        lds_dwords: 387,
        uses_raw_desc: false,
    }

    linear_depth_skin_nvk("linear_depth_skin.mesh", []) {
        stage: Mesh(Module, Card),
        matches: linear_depth_skin::matches,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 1536,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    linear_depth_skin_nvk_heap("linear_depth_skin.mesh", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: linear_depth_skin::matches,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 1536,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    linear_depth_skin_alpha_clip_nvk("linear_depth_skin.mesh", ["-DPENGVIN_ALPHA_CLIP"]) {
        stage: Mesh(Module, Card),
        matches: linear_depth_skin::alpha_clip,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 1536,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    linear_depth_skin_alpha_clip_nvk_heap("linear_depth_skin.mesh", ["-DPENGVIN_ALPHA_CLIP", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: linear_depth_skin::alpha_clip,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 1536,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    vehicle_nvk("vehicle.mesh", []) {
        stage: Mesh(Module, Card),
        matches: vehicle::matches,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
    }

    vehicle_nvk_heap("vehicle.mesh", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: vehicle::matches,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
    }

    vehicle_skin4_nvk("vehicle.mesh", ["-DPENGVIN_SKIN4"]) {
        stage: Mesh(Module, Card),
        matches: vehicle_skin4_gfx103::matches,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
    }

    vehicle_skin4_nvk_heap("vehicle.mesh", ["-DPENGVIN_SKIN4", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: vehicle_skin4_gfx103::matches,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
    }

    vehicle_nodeform_nvk("vehicle.mesh", ["-DPENGVIN_NO_DEFORM"]) {
        stage: Mesh(Module, Card),
        matches: vehicle_nodeform_gfx103::matches,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
    }

    vehicle_nodeform_nvk_heap("vehicle.mesh", ["-DPENGVIN_NO_DEFORM", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: vehicle_nodeform_gfx103::matches,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
    }

    exposure_grid_arc("exposure_grid.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::EXPOSURE_GRID,
        architectures: &[Architecture::Arc],
        workgroup_size: [128, 1, 1],
        lds_dwords: 2432,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x0000_0092, 0x00c0_0000, 0x1450_0000, 0]],
    }

    cache_copy_rays_arc("cache_copy.comp", ["-DRAYS"]) {
        stage: Compute(Arc, F32),
        matches: cache_copy::rays,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    cache_copy_primary_rays_arc("cache_copy.comp", ["-DPRIMARY_RAYS"]) {
        stage: Compute(Arc, F32),
        matches: cache_copy::primary_rays,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    cache_copy_light_arc("cache_copy.comp", ["-DLIGHT"]) {
        stage: Compute(Arc, F32),
        matches: cache_copy::light,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    cache_copy_primary_light_arc("cache_copy.comp", ["-DPRIMARY_LIGHT"]) {
        stage: Compute(Arc, F32),
        matches: cache_copy::primary_light,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    depth_processing_arc("depth_processing.comp", []) {
        stage: Compute(Arc, F32),
        matches: depth_processing::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 25,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x0000_0092, 0x00c0_0000, 0x1400_0000, 0], [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0]],
    }

    disocclusion_arc("disocclusion.comp", []) {
        stage: Compute(Arc, F32),
        matches: disocclusion::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 200,
        uses_raw_desc: false,
        automatic: true,
    }

    matmul_arc("matmul.comp", []) {
        stage: Compute(Arc, F32),
        matches: matmul::aligned,
        architectures: &[Architecture::Arc],
        lds_dwords: 1024,
        uses_raw_desc: false,
        automatic: true,
    }

    matmul_transposed_arc("matmul.comp", ["-DTRANSPOSED"]) {
        stage: Compute(Arc, F32),
        matches: matmul::transposed,
        architectures: &[Architecture::Arc],
        lds_dwords: 1024,
        uses_raw_desc: false,
        automatic: true,
    }

    material_tiles_arc("material_tiles.comp", []) {
        stage: Compute(Arc, F32),
        matches: material_tiles::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 16,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x0000_0092, 0x00c0_0000, 0x1400_0000, 0]],
    }

    temporal_resolve_arc("temporal_resolve.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: compute::TEMPORAL,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x0000_0092, 0x00c0_0000, 0x1400_0000, 0], [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0]],
    }

    ray_bin_offsets_arc("ray_bin_offsets.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(ArcPaired, Integer),
        matches: ray_bin_offsets::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 8 * (2 * 2 + 1),
        uses_raw_desc: false,
        automatic: true,
    }

    ped_skinning_arc("ped_skinning.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: compute::SKINNING,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    rigid_skinning_velocity_arc("rigid_skinning_velocity.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: compute::RIGID,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    s13_arc("s13.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: s13::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    cascade_arc("cascade.mesh", ["-DPENGVIN_ARC", "-g0"]) {
        stage: Mesh(Arc, F32),
        matches: cascade::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    fluid_projection_arc("fluid_projection.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: fluid_projection::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 216,
        uses_raw_desc: false,
        automatic: true,
    }

    sky_camera_arc("sky_radiance.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::SKY_CAMERA,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0180, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
        ],
    }

    sky_cache_arc("sky_radiance.comp", ["-DCACHE"]) {
        stage: Compute(Arc, F32),
        matches: compute::SKY_CACHE,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0180, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
        ],
    }

    raster_tile_counts_arc("raster_tiles.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::RASTER_TILE_COUNTS,
        architectures: &[Architecture::Arc],
        lds_dwords: 25 * 32,
        uses_raw_desc: false,
        automatic: true,
    }

    raster_tile_lists_arc("raster_tiles.comp", ["-DWRITE"]) {
        stage: Compute(Arc, F32),
        matches: compute::RASTER_TILE_LISTS,
        architectures: &[Architecture::Arc],
        lds_dwords: 25 * 32,
        uses_raw_desc: false,
        automatic: true,
    }

    fog_march_0_arc("fog_march_arc.comp", ["-DEXACT", "-DCLASS=0u"]) {
        stage: Compute(Arc, F32),
        matches: compute::FOG_MARCH_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
            [0x0000_0180, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_3092, 0x00c0_0000, 0x1850_0000, 0],
        ],
    }

    fog_march_1_arc("fog_march_arc.comp", ["-DEXACT", "-DCLASS=1u"]) {
        stage: Compute(Arc, F32),
        matches: compute::FOG_MARCH_1,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
            [0x0000_0180, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_3092, 0x00c0_0000, 0x1850_0000, 0],
        ],
    }

    fog_march_2_arc("fog_march_arc.comp", ["-DEXACT", "-DCLASS=2u"]) {
        stage: Compute(Arc, F32),
        matches: compute::FOG_MARCH_2,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
            [0x0000_0180, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_3092, 0x00c0_0000, 0x1850_0000, 0],
        ],
    }

    fog_march_3_arc("fog_march_arc.comp", ["-DEXACT", "-DCLASS=3u"]) {
        stage: Compute(Arc, F32),
        matches: compute::FOG_MARCH_3,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
            [0x0000_0180, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_3092, 0x00c0_0000, 0x1850_0000, 0],
        ],
    }

    tiled_sun_shadow_arc("tiled_sun_shadow.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: compute::TILED_SUN_SHADOW,
        architectures: &[Architecture::Arc],
        lds_dwords: 4,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0], [0x3092, 0x00c0_0000, 0x1850_0000, 0], [0x1b6, 0x00c0_0000, 0x1400_0000, 0]],
    }

    tiled_sun_shadow_checkered_arc("tiled_sun_shadow.comp", ["-DPENGVIN_ARC", "-DCHECKERED"]) {
        stage: Compute(Arc, F32),
        matches: compute::TILED_SUN_SHADOW_CHECKERED,
        architectures: &[Architecture::Arc],
        lds_dwords: 4,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0], [0x92, 0x00c0_0000, 0x1400_0000, 0], [0x3092, 0x00c0_0000, 0x1850_0000, 0], [0x1b6, 0x00c0_0000, 0x1400_0000, 0]],
    }

    final_gather_arc("final_gather.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: compute::GATHER,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x0000_0092, 0x00c0_0000, 0x1450_0000, 0], [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0]],
    }

    final_gather_transmission_arc("final_gather.comp", ["-DPENGVIN_ARC", "-DFINAL_GATHER_TRANSMISSION"]) {
        stage: Compute(Arc, F32),
        matches: compute::TRANSMISSION,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x0000_0092, 0x00c0_0000, 0x1450_0000, 0], [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0]],
    }

    strands_centered_0_arc("hair_strands.comp", ["-DSTRAND_CENTER"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_centered_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_centered_nodes_0_arc("hair_strands.comp", ["-DSTRAND_CENTER", "-DSTRAND_NODES"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_centered_nodes_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_clustered_0_arc("hair_strands.comp", ["-DSTRAND_CLUSTER"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_clustered_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_clustered_nodes_0_arc("hair_strands.comp", ["-DSTRAND_CLUSTER", "-DSTRAND_NODES"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_clustered_nodes_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_guided_0_arc("hair_strands.comp", ["-DSTRAND_GUIDE"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_guided_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_guided_2_arc("hair_strands.comp", ["-DSTRAND_GUIDE", "-DSTRAND_PAINTED"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_guided_2,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_guided_nodes_0_arc("hair_strands.comp", ["-DSTRAND_GUIDE", "-DSTRAND_NODES"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_guided_nodes_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_scattered_0_arc("hair_strands.comp", []) {
        stage: Compute(Arc, F32),
        matches: people::strands_scattered_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_scattered_2_arc("hair_strands.comp", ["-DSTRAND_PAINTED"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_scattered_2,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    strands_scattered_nodes_0_arc("hair_strands.comp", ["-DSTRAND_NODES"]) {
        stage: Compute(Arc, F32),
        matches: people::strands_scattered_nodes_0,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0, 0x00c0_0000, 0x1450_0000, 0]],
    }

    precision_volume_arc("precision_volume.comp", []) {
        stage: Compute(Arc, F32),
        matches: precision_volume::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0180, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    probe_filter_arc("probe_filter.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::PROBE_FILTER,
        architectures: &[Architecture::Arc],
        lds_dwords: 257,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1450_0000, 0]],
    }

    probe_inject_arc("probe_inject.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::PROBE_INJECT,
        architectures: &[Architecture::Arc],
        lds_dwords: 1029,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1850_0000, 0], [0x92, 0x00c0_0000, 0x1450_0000, 0], [0x3092, 0x00c0_0000, 0x1850_0000, 0]],
    }

    temporal_mirror_arc("temporal_mirror.comp", []) {
        stage: Compute(Arc, F32),
        matches: temporal_mirror::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 257,
        uses_raw_desc: false,
        automatic: true,
    }

    density_shadow_arc("density_shadow.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::DENSITY_SHADOW,
        architectures: &[Architecture::Arc],
        lds_dwords: 256,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x180, 0x00c0_0000, 0x1450_0000, 0], [0, 0x00c0_0000, 0x1850_0000, 0]],
    }

    bloom_karis_arc("bloom.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::BLOOM_KARIS,
        architectures: &[Architecture::Arc],
        lds_dwords: 2048,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1850_0000, 0]],
    }

    bloom_optical_arc("bloom.comp", ["-DLENS"]) {
        stage: Compute(Arc, F32),
        matches: compute::BLOOM_OPTICAL,
        architectures: &[Architecture::Arc],
        lds_dwords: 2048,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[[0x92, 0x00c0_0000, 0x1850_0000, 0]],
    }

    cull_clusters_arc("meshlet_cull.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::CULL_CLUSTERS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    cull_clusters_previous_arc("meshlet_cull.comp", []) {
        stage: Compute(Arc, F32),
        matches: compute::CULL_CLUSTERS_PREVIOUS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    cull_clusters_shadows_arc("meshlet_cull.comp", ["-DPARABOLOID"]) {
        stage: Compute(Arc, F32),
        matches: compute::CULL_CLUSTERS_SHADOWS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    cull_batched_clusters_arc("meshlet_cull.comp", ["-DBATCH"]) {
        stage: Compute(Arc, F32),
        matches: compute::CULL_BATCHED_CLUSTERS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
    }

    output_composite_arc("output_composite.frag", []) {
        stage: Pixel(Arc, F32),
        matches: output_composite::matches,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
        ],
    }

    tiled_plain_arc("tiled_lighting.frag", ["-DPENGVIN_ARC"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::PLAIN,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_plain_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_PLAIN,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_leaf_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DTRANSLUCENT"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::LEAF,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_leaf_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_LEAF,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_cloth_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DSHEEN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::CLOTH,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_cloth_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DSHEEN", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_CLOTH,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_lacquer_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DLACQUER"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::LACQUER,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_lacquer_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DLACQUER", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_LACQUER,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_hair_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DHAIR", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_HAIR,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_ground_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DGLINTS", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_GROUND,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_grass_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DGLINTS", "-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_GRASS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_plain_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::WET_PLAIN,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_plain_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_WET_PLAIN,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_leaf_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_WET_LEAF,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_leaf_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DTRANSLUCENT"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::WET_LEAF,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_ground_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DGLINTS", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_WET_GROUND,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_ground_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DGLINTS"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::WET_GROUND,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_grass_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DGLINTS", "-DTRANSLUCENT", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_WET_GRASS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_grass_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DGLINTS", "-DTRANSLUCENT"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::WET_GRASS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_grass_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DGLINTS", "-DTRANSLUCENT"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::GRASS,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_glowing_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DEMISSIVE"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::GLOWING,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_glowing_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DEMISSIVE", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_GLOWING,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_glowing_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DEMISSIVE", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_WET_GLOWING,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_glowing_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DEMISSIVE"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::WET_GLOWING,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_sunlit_wet_cloth_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DSHEEN", "-DSUN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::SUNLIT_WET_CLOTH,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    tiled_wet_cloth_arc("tiled_lighting.frag", ["-DPENGVIN_ARC", "-DWET", "-DSHEEN"]) {
        stage: Pixel(Arc, F32),
        matches: tiled_lighting::WET_CLOTH,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x92, 0x00c0_0000, 0x1450_0000, 0],
            [0x92, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1850_0000, 0],
            [0x92, 0x00c0_0000, 0x1400_0000, 0],
            [0x1b6, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    irradiance_cache_shade_verify_arc("irradiance_cache_shade_verify.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: compute::SHADE_VERIFY,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    irradiance_cache_shade_arc("irradiance_cache_shade_verify.comp", ["-DPENGVIN_ARC", "-DIRRADIANCE_CACHE_SHADE"]) {
        stage: Compute(Arc, F32),
        matches: compute::SHADE,
        architectures: &[Architecture::Arc],
        lds_dwords: 8,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    primary_shade_arc("primary_shade.comp", ["-DPENGVIN_ARC"]) {
        stage: Compute(Arc, F32),
        matches: compute::PRIMARY_SHADE,
        architectures: &[Architecture::Arc],
        lds_dwords: 0,
        uses_raw_desc: false,
        automatic: true,
        samplers: &[
            [0x0000_0092, 0x00c0_0000, 0x1450_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_01b6, 0x00c0_0000, 0x1850_0000, 0],
            [0, 0x00c0_0000, 0x1450_0000, 0],
            [0, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_3092, 0x00c0_0000, 0x1850_0000, 0],
            [0x0000_0092, 0x00c0_0000, 0x1400_0000, 0],
        ],
    }

    deferred_textured_terrain_normal_tint_mesh_nvk("deferred_textured_terrain_normal_tint.mesh", []) {
        stage: Mesh(Module, Card),
        matches: deferred_textured_terrain_normal_tint_mesh::matches,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    deferred_textured_terrain_normal_tint_mesh_nvk_heap("deferred_textured_terrain_normal_tint.mesh", ["-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: deferred_textured_terrain_normal_tint_mesh::matches,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    deferred_textured_terrain_normal_tint_sway_mesh_nvk("deferred_textured_terrain_normal_tint.mesh", ["-DPENGVIN_SWAY_ONLY"]) {
        stage: Mesh(Module, Card),
        matches: deferred_textured_terrain_normal_tint_mesh::matches_sway,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    deferred_textured_terrain_normal_tint_sway_mesh_nvk_heap("deferred_textured_terrain_normal_tint.mesh", ["-DPENGVIN_SWAY_ONLY", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: deferred_textured_terrain_normal_tint_mesh::matches_sway,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    world_transform_wind_nvk("world_transform.mesh", ["-DPENGVIN_PALETTE", "-DPENGVIN_TEXTURED", "-DPENGVIN_WORN", "-DPENGVIN_WIND"]) {
        stage: Mesh(Module, Card),
        matches: world_transform_mesh::matches_wind,
        architectures: &[Architecture::Nvk],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

    world_transform_wind_nvk_heap("world_transform.mesh", ["-DPENGVIN_PALETTE", "-DPENGVIN_TEXTURED", "-DPENGVIN_WORN", "-DPENGVIN_WIND", "-DPENGVIN_NVK_HEAP"]) {
        stage: Mesh(Module, Card),
        matches: world_transform_mesh::matches_wind,
        architectures: &[Architecture::NvkHeap],
        workgroup_size: [32, 1, 1],
        lds_dwords: 384,
        uses_raw_desc: false,
        samplers: &[[0x92, 0x00c0_0000, 0x1400_0000, 0]],
    }

}
