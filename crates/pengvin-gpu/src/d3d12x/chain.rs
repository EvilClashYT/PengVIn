//! Reference capture of the cloud and rain steps, taken with a frame witness: everything each step reads, and what it
//! leaves behind. The `frame-chain` example compares against it.
//!
//! The number a file name starts with can repeat for two frames; the title's own counter, in the common constants, does
//! not. `.gpu` files are buffers and descriptor tables as the card has them right before the dispatch, 32 bytes to a
//! table slot. The `.bin` next to one is what the CPU saw while the step was recorded, which can be a frame older.
//!
//! The files of a step are written once the card has run it, the `.tsv` that lists them last. A list that never runs,
//! or runs again before its copies are read, leaves none.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use super::backend::{VkBackend, VkCommandBuffer};
use super::host_textures::HostTexture;
use super::{crumbs, readback, release_slots, streamed, sync, textures};
use crate::vk::NativeImage;
use crate::vk::ffi::*;

struct Pass {
    program: u32,
    /// (user register, table slot) of each image it reads.
    reads: &'static [(usize, u64)],
    writes: &'static [(usize, u64)],
    /// (user register, table slot) of each buffer it reads.
    buffers: &'static [(usize, u64)],
}

const PASSES: [Pass; 3] = [
    Pass {
        program: 0x87f4_2a97,
        reads: &[(4, 24), (4, 26), (4, 70), (5, 1)],
        writes: &[(5, 2), (5, 3)],
        buffers: &[(4, 9), (4, 101), (5, 0)],
    },
    Pass {
        program: 0xe124_1f51,
        reads: &[(5, 1), (5, 2), (5, 3), (5, 4), (5, 5), (5, 6), (5, 7)],
        writes: &[(5, 8), (5, 9)],
        buffers: &[(4, 101), (5, 0)],
    },
    Pass {
        program: 0x8eb0_2629,
        reads: &[(4, 59), (4, 62), (4, 68)],
        writes: &[(5, 0)],
        buffers: &[(4, 101)],
    },
];

const SLOT: u64 = 32;
const MOST_IN_A_BUFFER: u64 = 1 << 20;
const MOST_AT_ONCE: usize = 512 << 20;

static PARENT: OnceLock<PathBuf> = OnceLock::new();
static CALLS: AtomicU32 = AtomicU32::new(0);

pub fn open(dir: &Path) -> Result<(), String> {
    if PARENT.set(dir.join("chain")).is_err() {
        return Err("the chain capture is already open".into());
    }
    Ok(())
}

/// A new folder for this start of the title, made at the first step recorded, so no file of an earlier start is in it.
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    let make = || {
        let parent = PARENT.get()?;
        let made = std::fs::create_dir_all(parent).and_then(|()| {
            (1u32..)
                .map(|n| parent.join(n.to_string()))
                .find_map(|dir| match std::fs::create_dir(&dir) {
                    Ok(()) => Some(Ok(dir)),
                    Err(why) if why.kind() == ErrorKind::AlreadyExists => None,
                    Err(why) => Some(Err(why)),
                })
                .unwrap_or_else(|| Err(ErrorKind::AlreadyExists.into()))
        });
        match made {
            Ok(dir) => {
                tracing::info!(dir = %dir.display(), "chain capture");
                Some(dir)
            }
            Err(why) => {
                tracing::error!(parent = %parent.display(), %why, "no folder for the chain capture");
                None
            }
        }
    };
    FOLDER.get_or_init(make).as_deref()
}

#[inline]
pub(super) fn wanted(armed: bool, program: impl FnOnce() -> Option<u32>) -> Option<u32> {
    (armed && PARENT.get().is_some()).then(program).flatten().filter(|id| PASSES.iter().any(|pass| pass.program == *id))
}

pub(super) fn next() -> u32 {
    CALLS.fetch_add(1, Ordering::Relaxed)
}

fn words(at: u64) -> Option<[u32; 8]> {
    let mut raw = [0; 32];
    crumbs::peek(at, &mut raw).then(|| std::array::from_fn(|k| u32::from_le_bytes(raw[4 * k..][..4].try_into().unwrap())))
}

enum Held {
    Own(Arc<NativeImage>),
    Streamed(u32, Arc<HostTexture>),
}

impl Held {
    fn image(&self) -> Option<&NativeImage> {
        match self {
            Self::Own(image) => Some(image),
            Self::Streamed(_, texture) => texture.image(),
        }
    }
}

fn image(words: &[u32; 8]) -> Result<Held, String> {
    let (va, first, id) = release_slots::exact_view(words).ok_or("no view with these words")?;
    if streamed::is_handle(va) {
        let texture = streamed::viewed_texture(va, words, first)
            .ok_or_else(|| format!("streamed texture {va:x} no longer has this view"))?;
        texture.image().ok_or_else(|| format!("streamed texture {va:x} has no image"))?;
        return Ok(Held::Streamed(first, texture));
    }
    textures::from_slot(va, id).map(Held::Own).ok_or_else(|| format!("no image {id:x} at {va:x}"))
}

fn save(dir: &Path, name: &str, bytes: &[u8]) {
    if let Err(why) = std::fs::write(dir.join(name), bytes) {
        tracing::error!(name, %why, "chain capture not written");
    }
}

/// A file made of what the card copied: where it starts, how long it is, and the parts that were copied into it.
struct File {
    name: String,
    start: usize,
    len: usize,
    parts: Vec<(usize, usize)>,
}

impl File {
    /// The copied parts in their places, zeroes between them.
    fn bytes(&self, read: &[u8]) -> Vec<u8> {
        let mut out = vec![0; self.len];
        for &(at, len) in &self.parts {
            out[at..at + len].copy_from_slice(&read[self.start + at..][..len]);
        }
        out
    }
}

/// What one step's copies need, laid out one behind the other.
#[derive(Default)]
struct Copies {
    images: Vec<(VkImage, Vec<VkBufferImageCopy2>)>,
    memory: Vec<(u64, u64, u64)>,
    files: Vec<File>,
    total: usize,
}

impl Copies {
    fn memory(&mut self, name: String, va: u64, bytes: u64) {
        let len = bytes as usize;
        self.memory.push((va, self.total as u64, bytes));
        self.files.push(File { name, start: self.total, len, parts: vec![(0, len)] });
        self.total += len.next_multiple_of(16);
    }

    fn image(&mut self, name: String, image: &NativeImage) {
        let (d, info) = (&image.desc, &image.format_info);
        let block = info.block_dim.max(1);
        let start = self.total;
        let (mut copies, mut parts) = (Vec::new(), Vec::new());
        for level in 0..d.mip_levels {
            let size = [d.width, d.height, d.depth].map(|n| (n >> level).max(1));
            let texels = size[0].div_ceil(block) as usize * size[1].div_ceil(block) as usize * size[2] as usize;
            let bytes = texels * info.element_bytes as usize;
            for layer in 0..d.array_layers {
                let layers = VkImageSubresourceLayers::single(info.aspect_mask(), level, layer);
                copies.push(VkBufferImageCopy2::packed(self.total as u64, layers, size));
                parts.push((self.total - start, bytes));
                self.total += bytes.next_multiple_of(16);
            }
        }
        self.files.push(File { name, start, len: self.total - start, parts });
        self.images.push((image.image, copies));
    }
}

/// Copies what the pass is about to read (`after` false) or has written (`after` true). True if anything was recorded.
pub(super) fn copy(vk: &VkBackend, cmd: VkCommandBuffer, program: u32, call: u32, user: &[u32], after: bool) -> bool {
    let Some(pass) = PASSES.iter().find(|pass| pass.program == program) else { return false };
    let Some(dir) = folder() else { return false };
    let when = if after { "after" } else { "before" };
    let stem = format!("{:06}-{call:04}-{program:08x}-{when}", crate::frame::current());
    let mut notes = format!("user\t{}\n", user.iter().map(|word| format!("{word:x}")).collect::<Vec<_>>().join(","));
    let mut copies = Copies::default();
    let mut seen = Vec::new();
    let reads = if after { &[][..] } else { pass.reads };
    if !after {
        for &(register, slot) in pass.buffers {
            let row = words(u64::from(user[register]) + slot * SLOT);
            let Some(row) = row else {
                notes += &format!("buffer\t{register}\t{slot}\tunreadable descriptor\n");
                continue;
            };
            let at = u64::from(row[0]) | u64::from(row[1] & 0xffff) << 32;
            let stride = row[1] >> 16 & 0x3fff;
            let bytes = u64::from(row[2]) * u64::from(stride.max(1));
            let mut data = vec![0; bytes.min(MOST_IN_A_BUFFER) as usize];
            let read = bytes <= MOST_IN_A_BUFFER && crumbs::peek(at, &mut data);
            notes += &format!("buffer\t{register}\t{slot}\t{at:x}\t{stride}\t{bytes}\t{read}\n");
            // What the CPU cannot read may not be mapped for the card either.
            if read {
                copies.memory(format!("{stem}-b{register}-{slot}.gpu"), at, bytes);
                seen.push((format!("{stem}-b{register}-{slot}.bin"), data));
            }
        }
        let slots = || pass.buffers.iter().chain(pass.reads).chain(pass.writes);
        for (register, &table) in user.iter().enumerate() {
            let Some(last) = slots().filter(|at| at.0 == register).map(|at| at.1).max() else { continue };
            let (table, bytes) = (u64::from(table), (last + 1) * SLOT);
            if crumbs::peek(table, &mut vec![0; bytes as usize]) {
                copies.memory(format!("{stem}-s{register}.gpu"), table, bytes);
            } else {
                notes += &format!("table\t{register}\tunreadable\n");
            }
        }
    }
    let mut held = Vec::new();
    for (&(register, slot), kind) in reads.iter().map(|at| (at, 't')).chain(pass.writes.iter().map(|at| (at, 'u'))) {
        let row = words(u64::from(user[register]) + slot * SLOT);
        let shown = row.map_or_else(|| "unreadable".to_owned(), |row| row.map(|word| format!("{word:x}")).join(","));
        let found = match row.as_ref().ok_or_else(|| "unreadable descriptor".to_owned()).and_then(image) {
            Ok(found) => found,
            Err(why) => {
                notes += &format!("missing\t{kind}\t{register}\t{slot}\t{shown}\t{why}\n");
                continue;
            }
        };
        let Some(image) = found.image() else { continue };
        let first = if let Held::Streamed(first, _) = &found { *first as i64 } else { -1 };
        let (d, info) = (&image.desc, &image.format_info);
        let aspect = info.aspect_mask();
        if d.samples != 1 || aspect != VK_IMAGE_ASPECT_COLOR_BIT || image.effective_usage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT == 0 {
            notes += &format!("skipped\t{kind}\t{register}\t{slot}\taspect {aspect:x} usage {:x}\n", image.effective_usage);
            continue;
        }
        notes += &format!(
            "image\t{kind}\t{register}\t{slot}\t{shown}\t{:x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{first}\n",
            image.image, d.image_type, d.dxgi_format, info.vk_format, d.width, d.height, d.depth, d.mip_levels, d.array_layers, d.samples
        );
        copies.image(format!("{stem}-{kind}{register}-{slot}.img"), image);
        held.push(found);
    }
    let Copies { images, memory, files, total } = copies;
    if files.is_empty() || total > MOST_AT_ONCE {
        tracing::error!(stem, total, "nothing the chain capture can copy");
        return false;
    }
    let land = move |read: &[u8]| {
        for file in files {
            save(dir, &file.name, &file.bytes(read));
        }
        for (name, bytes) in seen {
            save(dir, &name, &bytes);
        }
        save(dir, &format!("{stem}.tsv"), notes.as_bytes());
    };
    let recorded = readback::capture_regions(vk, cmd, total, Box::new(land), &images, &memory);
    if recorded {
        // As long as the list, whatever becomes of `land`: the copies read these images each time the list runs.
        sync::hold(cmd, held);
    }
    recorded
}
