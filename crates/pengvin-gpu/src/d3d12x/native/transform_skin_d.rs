use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

use super::vehicle::mesh_abi;

// The executable bytes of graphics entries 17020 and 18689 after stripping archive padding.
const CODE_BYTES: usize = 35_096;
const TRANSFORM_SKIN_D: [u8; 32] = [
    0x89, 0x98, 0xa7, 0x9b, 0x7a, 0x11, 0x59, 0xd0, 0x69, 0xa1, 0xed, 0x4b, 0x92, 0x4b, 0x33, 0xd1,
    0xad, 0x00, 0x01, 0x68, 0x0a, 0x15, 0x80, 0xf9, 0x38, 0x22, 0xde, 0xf5, 0x1c, 0x14, 0xbb, 0xa7,
];

pub(super) fn matches(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == CODE_BYTES
        && mesh_abi(opts, 128)
        && !opts.mesh_table
        && opts.row_param.is_none()
        && opts.vs_out_config == 10
        && opts.ps_in_control == 6
        && opts.ps_input_cntl == [0, 1, 2, 3, 0x404, 0x0308_0005]
        && opts.pixel_reads.0 == Some([0xdf, 0xcf, 0xcf, 0x4f])
        && Sha256::digest(code)[..] == TRANSFORM_SKIN_D
}
