use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

// CS_TemporalResolve2 for opaque surfaces with statistics of the frame (47d5ac13).
const TEMPORAL_MIRROR: [u8; 32] = [
    0x01, 0x7d, 0x15, 0xe5, 0x3c, 0xab, 0x42, 0xa8, 0x92, 0x57, 0x92, 0x0d, 0x34, 0xb0, 0xd9, 0xa7,
    0x3d, 0x42, 0xaa, 0x34, 0x3d, 0xd9, 0x98, 0x0d, 0xc4, 0x50, 0x41, 0x00, 0x63, 0x76, 0xdf, 0xef,
];

pub(super) fn matches(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == 11840
        && matches!(opts.workgroup_size, [8, 8, 1] | [64, 1, 1])
        && opts.user_sgpr_base == 0
        && opts.scratch_bytes == 0
        && !opts.vertex_buffer_extents.0
        && Sha256::digest(code)[..] == TEMPORAL_MIRROR
}
