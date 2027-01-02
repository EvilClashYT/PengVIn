use super::vehicle::mesh_abi;
use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

const WORLD_TRANSFORM_WIND: [u8; 32] = [
    0xcd, 0x47, 0xaa, 0xc4, 0xba, 0x95, 0xb0, 0x35, 0x99, 0x8e, 0xee, 0xf2, 0x6b, 0xb3, 0xd4, 0xf5,
    0x60, 0x7c, 0x48, 0x99, 0x67, 0x17, 0x89, 0x83, 0x4d, 0xae, 0x06, 0x7e, 0x54, 0x1d, 0x0e, 0x44,
];

/// What the draw's pixel shader takes of the mesh's outputs.
fn outputs(opts: &ShaderOptions, count: u32, taken: u32, controls: &[u32], reads: [u64; 4]) -> bool {
    opts.vs_out_config == count
        && opts.ps_in_control == taken
        && opts.ps_input_cntl == controls
        && opts.pixel_reads.0 == Some(reads)
}

/// Too long for the title's own program to stay in the mesh stage: `Staging::by_compute`.
pub(super) fn matches_wind(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == 32_728
        && mesh_abi(opts, 128)
        && outputs(opts, 10, 6, &[0, 1, 2, 3, 0x404, 0x0308_0005], [0xdf, 0xcf, 0xcf, 0x4f])
        && Sha256::digest(code)[..] == WORLD_TRANSFORM_WIND
}
