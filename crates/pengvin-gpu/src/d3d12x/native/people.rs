//! The strands of people's hair, by the title's program for each hair style.
use pengvin_shader::ShaderOptions;
use sha2::{Digest, Sha256};

const fn digest(hex: &str) -> [u8; 32] {
    const fn nibble(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => panic!("a digest is written in lower case hex"),
        }
    }
    let hex = hex.as_bytes();
    assert!(hex.len() == 64);
    let mut out = [0; 32];
    let mut at = 0;
    while at < 32 {
        out[at] = nibble(hex[2 * at]) << 4 | nibble(hex[2 * at + 1]);
        at += 1;
    }
    out
}

struct Program {
    bytes: usize,
    vgprs: u16,
    float_mode: u8,
    wave64: bool,
    digest: [u8; 32],
}

impl Program {
    fn matches(&self, code: &[u8], o: &ShaderOptions) -> bool {
        code.len() == self.bytes
            && o.target.arc
            && o.wave64 == self.wave64
            && o.vgprs == self.vgprs
            && o.float_mode == self.float_mode
            && o.user_sgpr_count == 10
            && o.user_sgpr_base == 0
            && o.compute_rsrc2 == 0x94
            && o.lds_bytes == 0
            && o.scratch_bytes == 0
            && o.workgroup_size == [if self.wave64 { 64 } else { 32 }, 1, 1]
            && !o.vertex_buffer_extents.0
            && o.table_cbvs.0.is_empty()
            && Sha256::digest(code)[..] == self.digest
    }
}

macro_rules! programs {
    ($($name:ident: $bytes:literal, $vgprs:literal, $float_mode:literal, $wave64:literal, $digest:literal;)*) => {
        $(pub(super) fn $name(code: &[u8], o: &ShaderOptions) -> bool {
            const DIGEST: [u8; 32] = digest($digest);
            Program { bytes: $bytes, vgprs: $vgprs, float_mode: $float_mode, wave64: $wave64, digest: DIGEST }.matches(code, o)
        })*
    };
}

programs! {
    strands_centered_0: 15104, 128, 0xcc, false, "6ace915422e115814fbcdf3cc899bf5592ddaed7bea27ec4229fedee19574691";
    strands_centered_nodes_0: 14656, 128, 0xcc, false, "c7f937761a5092a99aca086477db22d52ab15d03d14cabeb8ff8808865fcb99d";
    strands_clustered_0: 16256, 128, 0xcc, false, "ec066f5d38da2c414d9841cab2f2a567e689506025b3248b42dc3a7aa2d0a3e1";
    strands_clustered_nodes_0: 15680, 128, 0xcc, false, "7e7e21ade4f98c82679bca11b2e189c21b30112a72370d119ac04aede63804b4";
    strands_guided_0: 11840, 128, 0xcc, false, "d1e079fcfff8fa445db40310cd050a78612d9e65ec14d3c3b321c14bdb587374";
    strands_guided_2: 12160, 112, 0xcc, false, "809d5e0e1669aa8cf8f36ff8d7a937803f296eb3febcc6506dea102694ec845a";
    strands_guided_nodes_0: 11392, 128, 0xcc, false, "ab31bad4207f6a6bfc9ae244c0381a8bda696fa56fce88b1231d4ca8872a148d";
    strands_scattered_0: 14592, 128, 0xc0, false, "ab74bfc1d2551a89dceb4f1386c12e760e13f59a4030fdc5786caa63071a4780";
    strands_scattered_2: 14912, 128, 0xc0, false, "ac990311e344110e21ea506c807d9b940f2f504844aca9fcc50876b4f0a4b774";
    strands_scattered_nodes_0: 14080, 128, 0xc0, false, "18c2fc4025592df3c71f619678f8e45e839a0119f4d41e3e4a7331ff9bcf61d3";
}
