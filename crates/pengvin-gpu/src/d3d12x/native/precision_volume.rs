use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

// CS_GeneratePrecisionVolume (479c11b0).
const PRECISION_VOLUME: [u8; 32] = [
    0x4a, 0x07, 0xf0, 0xe8, 0x0f, 0xfa, 0x28, 0x47, 0x79, 0x3c, 0x33, 0xe3, 0x0f, 0x7d, 0x56, 0xd2,
    0x23, 0xbc, 0xb3, 0x1c, 0x99, 0x07, 0xb2, 0x5b, 0xbe, 0x52, 0x21, 0xdb, 0xb3, 0x5f, 0x47, 0xe3,
];

pub(super) fn matches(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == 9408
        && matches!(opts.workgroup_size, [2, 2, 8] | [32, 1, 1])
        && opts.user_sgpr_base == 0
        && opts.scratch_bytes == 0
        && !opts.vertex_buffer_extents.0
        && Sha256::digest(code)[..] == PRECISION_VOLUME
}
