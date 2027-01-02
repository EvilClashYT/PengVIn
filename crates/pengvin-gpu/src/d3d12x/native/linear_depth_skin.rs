use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

use super::vehicle::mesh_abi;

// Executables after trimming the padding in the shipped pipeline database.
const LINEAR_DEPTH: [u8; 32] = [
    0x89, 0x6e, 0xa6, 0x4d, 0x9a, 0x0d, 0x55, 0xec, 0x7e, 0xde, 0x14, 0x53, 0xf0, 0x89, 0xdd, 0xe1,
    0x0e, 0x85, 0xa6, 0xbe, 0xd5, 0x7a, 0x6c, 0x77, 0x75, 0xf8, 0x00, 0xc4, 0x34, 0xd0, 0x38, 0x64,
];
const LINEAR_DEPTH_ALPHA_CLIP: [u8; 32] = [
    0x08, 0x72, 0xf4, 0x55, 0x61, 0xc4, 0xbc, 0x7c, 0xf7, 0xc9, 0xce, 0xb3, 0xa5, 0x82, 0x72, 0x4f,
    0xa2, 0xf9, 0xeb, 0x2e, 0xbc, 0xd1, 0xee, 0x59, 0xb7, 0xa8, 0x47, 0x94, 0x17, 0x89, 0xcf, 0xd3,
];

fn matches_abi(opts: &ShaderOptions, reads: [u64; 4]) -> bool {
    mesh_abi(opts, 128)
        && !opts.mesh_table
        && opts.row_param.is_none()
        && opts.vs_out_config == 0
        && opts.ps_in_control == 0
        && opts.ps_input_cntl.is_empty()
        && opts.pixel_reads.0 == Some(reads)
}

// Graphics entries 13780 and 13908 export the projection-relative position.
pub(super) fn matches(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == 20_504 && matches_abi(opts, [1, 1, 1, 0]) && Sha256::digest(code)[..] == LINEAR_DEPTH
}

// Graphics entries 14122 and 14223 also export the alpha-clip UV.
pub(super) fn alpha_clip(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == 20_568 && matches_abi(opts, [3, 1, 1, 1]) && Sha256::digest(code)[..] == LINEAR_DEPTH_ALPHA_CLIP
}
