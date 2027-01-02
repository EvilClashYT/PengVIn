use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

const PROGRAM: [u8; 32] = [
    0x9d, 0x27, 0x65, 0x3a, 0xf3, 0xe2, 0xee, 0xfc, 0x5d, 0x99, 0x79, 0x05, 0xe0, 0xc1, 0x13, 0xa5,
    0xa3, 0xfa, 0xc0, 0xba, 0x32, 0x71, 0xea, 0x60, 0x9b, 0x3b, 0x3a, 0x2c, 0xcc, 0x69, 0x77, 0x1b,
];

/// Whether the pipeline is the kind this program was written for. The place on the screen has to come in at location 0,
/// its two whole values once more, not blended, at location 1.
fn fits(opts: &ShaderOptions) -> bool {
    opts.user_sgpr_base == 32
        && opts.ps_input_cntl.len() == 1
        && opts.ps_input_cntl[0] & 0x3f == 0
        && opts.ps_in_control >> 9 & 0x1f == 0
        && matches!(opts.ps_input_splits[..], [(0, _)])
        && opts.ps_z_format == 0
        && opts.ps_output_kinds == [0; 8]
        && !opts.ps_per_sample
        && !opts.ps_dual_source
        && opts.pixel_offsets.is_none()
        && opts.row_param.is_none()
}

pub(super) fn matches(code: &[u8], opts: &ShaderOptions) -> bool {
    code.len() == 5272 && fits(opts) && Sha256::digest(code)[..] == PROGRAM
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registers of the title's one pipeline with this program.
    #[test]
    fn takes_only_the_pipeline_of_the_title() {
        let mut opts = ShaderOptions {
            wave64: true,
            user_sgpr_base: 32,
            user_sgpr_count: 10,
            ps_input_addr: 0x8002,
            ps_in_control: 1,
            ps_input_cntl: vec![0],
            ps_input_splits: vec![(0, 7)],
            ps_col_format: 4,
            ps_shader_mask: 0xf,
            db_shader_control: 0x10,
            ..ShaderOptions::default()
        };
        assert!(fits(&opts));
        opts.ps_input_splits.clear();
        assert!(!fits(&opts));
    }
}
