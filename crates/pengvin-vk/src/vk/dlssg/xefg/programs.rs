use super::*;
use crate::root_signature::{ParsedParam, ParsedRootSignature, parse_dxbc_rts0};

/// Ids of the programs the matrix unit's model hands over, past those of the archive.
pub(super) const TRANSLATED: u32 = 8000;
const MATRIX: u32 = 9000;

const KINDS: [VkDescriptorType; 5] = [
    VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
    VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER,
    VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,
    VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
    VK_DESCRIPTOR_TYPE_SAMPLER,
];

fn slot(entry: u32) -> Option<(u32, VkDescriptorType)> {
    Some((entry & 65535, *KINDS.get((entry >> 16) as usize)?))
}

pub const ARCHIVE: &str = "xefg-vulkan.bin";
pub const ARCHIVE_SHA: &str = "daee2cdffd826c2d6158c2104a49228e8e28d246cc1e9c0d7c5c06827da21963";
const PACKAGE_SHA: &str = "ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c";
pub const DLL: &str = "libxess_fg.dll";
pub const DLL_SHA: &str = "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27";

pub(super) struct Program {
    pub id: u32,
    pub words: Vec<u32>,
    pub push: u32,
    /// Its storage images name a format, which must be made that of the image.
    pub typed: bool,
    pub bindings: Vec<(u32, VkDescriptorType)>,
}

pub(super) struct Library {
    pub base: usize,
    programs: BTreeMap<String, Program>,
}

static LIB: OnceLock<Library> = OnceLock::new();

pub(super) fn library() -> Option<&'static Library> {
    LIB.get()
}

pub fn verify_dll(image: &[u8]) -> bool {
    sha256(image) == DLL_SHA
}

pub fn extract(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if sha256(bytes) != PACKAGE_SHA {
        return Err("XeFG: unsupported shader package".into());
    }
    const TABLE: usize = 0x54da90;
    const BINDINGS: usize = 0x54d300;
    const DATA: usize = 0x180001200;
    let mut start: usize = 0xa00298;
    let mut programs = Vec::new();
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    for at in (TABLE..TABLE + 83 * 40).step_by(40) {
        let hash = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize - DATA;
        let n = word(at + 24);
        let first = BINDINGS + word(at + 32) * 4;
        programs.extend_from_slice(&bytes[hash..hash + 64]);
        for field in [8, 24, 28, 36] {
            programs.extend_from_slice(&bytes[at + field..at + field + 4]);
        }
        programs.extend_from_slice(&bytes[first..first + word(at + 36) * 4]);
        programs.extend_from_slice(&bytes[start..start + n]);
        start = (start + n).next_multiple_of(8);
    }
    Ok(programs)
}

/// # Safety
/// `base` is the mapped base of the XeFG library the archive was made for, and stays mapped for the rest of the process.
pub unsafe fn install(base: usize, mut bytes: &[u8]) -> Result<(), String> {
    if sha256(bytes) != ARCHIVE_SHA || base == 0 {
        return Err("XeFG: unsupported Vulkan program archive".into());
    }
    let mut programs = BTreeMap::new();
    while !bytes.is_empty() {
        let hash = std::str::from_utf8(&bytes[..64]).unwrap();
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let id = word(64);
        let n = word(68) as usize;
        let push = word(72);
        let count = word(76) as usize;
        let bindings = (0..count)
            .map(|i| slot(word(80 + i * 4)).unwrap())
            .collect();
        let start = 80 + count * 4;
        let words = bytes[start..start + n]
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect();
        programs.insert(
            hash.to_owned(),
            Program {
                id,
                words,
                push,
                typed: true,
                bindings,
            },
        );
        bytes = &bytes[start + n..];
    }
    LIB.set(Library { base, programs })
        .map_err(|_library| "XeFG is already installed".into())
}

pub(super) struct Kernel {
    pub program: &'static Program,
    pub slots: Vec<(usize, usize, bool)>,
    pub sampler: Option<crate::root_signature::StaticSamplerDesc1>,
    /// One of Intel's own kernels, which the layer runs. Its bindings are its surfaces in order, the sampler last.
    pub matrix: bool,
}

/// A program that is not in the archive, translated. Models come and go, their programs stay the same few.
fn translated(hash: String, blob: &[u8], signature: &ParsedRootSignature) -> Option<&'static Program> {
    static KNOWN: Mutex<BTreeMap<String, &'static Program>> = Mutex::new(BTreeMap::new());
    let mut known = lock(&KNOWN);
    if let Some(program) = known.get(&hash) {
        return Some(program);
    }
    let constants = signature.parameters.iter().find_map(|p| match &p.body {
        ParsedParam::Constants(c) => Some([c.register_space, c.shader_register, c.num_32bit_values]),
        _ => None,
    });
    let (words, bindings) = matrix::translate(blob, constants.unwrap_or_default())?;
    let program = Program {
        id: TRANSLATED + known.len() as u32,
        words,
        push: constants.map_or(0, |[.., size]| size * 4),
        typed: false,
        bindings: bindings.into_iter().map(slot).collect::<Option<_>>()?,
    };
    Some(known.entry(hash).or_insert(Box::leak(Box::new(program))))
}

impl Kernel {
    /// `xmx`: for the matrix unit's model, which has programs the archive lacks.
    pub fn new(blob: &[u8], xmx: bool) -> Option<Self> {
        let hash = sha256(blob);
        let signature = parse_dxbc_rts0(blob)?;
        let program = match library()?.programs.get(&hash) {
            None if xmx => translated(hash, blob, &signature)?,
            found => found?,
        };
        let mut arrays = std::collections::BTreeSet::new();
        let mut bindings = BTreeMap::new();
        let mut array_bindings = std::collections::BTreeSet::new();
        let mut code = &program.words[5..];
        while !code.is_empty() {
            match code[0] & 65535 {
                71 if code[2] == 33 => {
                    bindings.insert(code[1], code[3]);
                }
                25 if code[5] == 1 => {
                    arrays.insert(code[1]);
                }
                32 if arrays.contains(&code[3]) => {
                    arrays.insert(code[1]);
                }
                59 if arrays.contains(&code[1]) => {
                    array_bindings.insert(*bindings.get(&code[2])?);
                }
                _ => (),
            }
            code = &code[(code[0] >> 16) as usize..];
        }
        let mut slots = Vec::new();
        for &(binding, kind) in &program.bindings {
            if kind == VK_DESCRIPTOR_TYPE_SAMPLER {
                slots.push((0, 0, false));
                continue;
            }
            let mut found = None;
            for (table, p) in signature.parameters.iter().enumerate() {
                if let ParsedParam::Table(ranges) = &p.body {
                    let mut offset = 0;
                    for r in ranges {
                        if r.offset_in_descriptors_from_table_start != u32::MAX {
                            offset = r.offset_in_descriptors_from_table_start;
                        }
                        let base = r.range_type * 64 + r.base_shader_register;
                        if r.register_space == 0
                            && (base..base + r.num_descriptors).contains(&binding)
                        {
                            found = Some((table, (offset + binding - base) as usize));
                        }
                        offset += r.num_descriptors;
                    }
                }
            }
            let (table, slot) = found?;
            slots.push((table, slot, array_bindings.contains(&binding)));
        }
        Some(Self {
            program,
            slots,
            sampler: signature.samplers.first().copied(),
            matrix: false,
        })
    }

    /// One of Intel's kernels. Its surface `k` is the only descriptor of the root signature's `k`-th table.
    pub fn matrix(code: &[u8], options: &[u8], root: &[u8]) -> Result<Self, String> {
        static KNOWN: Mutex<BTreeMap<[u32; 51], &'static Program>> = Mutex::new(BTreeMap::new());
        let signature = parse_dxbc_rts0(root).ok_or("unreadable root signature")?;
        let mut slots = Vec::new();
        let mut bindings = Vec::new();
        for (table, p) in signature.parameters.iter().enumerate() {
            let ParsedParam::Table(ranges) = &p.body else { continue };
            let [range] = ranges.as_slice() else { return Err(format!("table {table} has {} ranges", ranges.len())) };
            if range.num_descriptors != 1 {
                return Err(format!("table {table} has {} descriptors", range.num_descriptors));
            }
            let kind = match range.range_type {
                0 => VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE,
                1 => VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                2 => VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER,
                kind => return Err(format!("table {table} is of kind {kind}")),
            };
            bindings.push((bindings.len() as u32, kind));
            slots.push((table, 0, false));
        }
        let sampler = signature.samplers.first().copied();
        if sampler.is_some() {
            bindings.push((bindings.len() as u32, VK_DESCRIPTOR_TYPE_SAMPLER));
            slots.push((0, 0, false));
        }
        let words = pengvin_win32::vk_thunk::xmx::kernel(code, options)?;
        let mut known = lock(&KNOWN);
        let id = MATRIX + known.len() as u32;
        let program = *known.entry(words).or_insert_with(|| {
            Box::leak(Box::new(Program { id, words: words.to_vec(), push: 0, typed: false, bindings: bindings.clone() }))
        });
        if program.bindings != bindings {
            return Err("one kernel with two root signatures".into());
        }
        Ok(Self { program, slots, sampler, matrix: true })
    }
}
