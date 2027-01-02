use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

// CS_MaterialTilesInitial (ec650a83).
const MATERIAL_TILES: [u8; 32] = [
    0x9d, 0xcd, 0x4f, 0x0e, 0x63, 0xe5, 0x82, 0x5d, 0xc6, 0x6a, 0x02, 0xea, 0x5b, 0x8b, 0xab, 0xad,
    0x00, 0x35, 0x13, 0x89, 0x53, 0x6a, 0x2d, 0xff, 0x20, 0xab, 0x55, 0xf2, 0xb0, 0x72, 0xdd, 0x80,
];

pub(super) fn matches(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == 9024
        && opts.workgroup_size == [8, 8, 1]
        && opts.user_sgpr_base == 0
        && opts.scratch_bytes == 0
        && !opts.vertex_buffer_extents.0
        && Sha256::digest(code)[..] == MATERIAL_TILES
}
