//! Compares the program's read-only code and the pointers the loader made with the program's file, for a crash dump.

use std::cell::UnsafeCell;
use std::ffi::{c_int, c_void};
use std::ops::Range;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::{RawSink, errno};
use crate::fault;

const BLOCK: usize = 4096;
const FILE: usize = 1 << 20;
const MEMORY: usize = 1 << 16;
const SHOWN: usize = 32;
const PATIENCE: Duration = Duration::from_secs(5);

const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const R_X86_64_RELATIVE: u64 = 8;
const RELA: usize = 24;

const FS_IOC_FIEMAP: libc::c_ulong = 0xc020_660b;
const ENCODED: u32 = 0x8;

#[repr(C, align(4096))]
struct Buffers(UnsafeCell<([u8; FILE], [u8; MEMORY])>);

// SAFETY: only the one thread that reports a crash uses them.
unsafe impl Sync for Buffers {}

static BUFFERS: Buffers = Buffers(UnsafeCell::new(([0; FILE], [0; MEMORY])));

/// Addresses are the file's own, without `base`.
struct Segment {
    at: usize,
    offset: usize,
    len: usize,
    code: bool,
}

pub(super) struct Program {
    pub base: usize,
    file: c_int,
    /// Its reads come from the page cache, which the code is mapped from too.
    cached: bool,
    segments: Vec<Segment>,
    read_only: Range<usize>,
    relocations: Range<usize>,
}

static PROGRAM: OnceLock<Option<Program>> = OnceLock::new();

/// Everything that needs memory or a lock, before a crash.
pub(super) fn prepare() {
    PROGRAM.get_or_init(|| {
        let mut program = Program {
            base: 0,
            file: -1,
            cached: false,
            segments: Vec::new(),
            read_only: 0..0,
            relocations: 0..0,
        };
        // SAFETY: `first` gets back the `Program`, which outlives the call.
        unsafe { libc::dl_iterate_phdr(Some(first), (&raw mut program).cast()) };
        let open = |flags| {
            // SAFETY: NUL-terminated static path.
            unsafe { libc::open(c"/proc/self/exe".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC | flags) }
        };
        program.file = open(libc::O_DIRECT);
        if program.file < 0 {
            program.cached = true;
            program.file = open(0);
        } else {
            let code = program.segments.iter().find(|segment| segment.code)?.offset;
            program.cached = compressed(program.file, code);
        }
        (program.file >= 0).then_some(program)
    });
}

pub(super) fn program() -> Option<&'static Program> {
    PROGRAM.get()?.as_ref()
}

/// The first object is the program itself.
unsafe extern "C" fn first(info: *mut libc::dl_phdr_info, _: usize, program: *mut c_void) -> c_int {
    // SAFETY: `dl_iterate_phdr`'s arguments; `program` is what `prepare` passed.
    let (info, program) = unsafe { (&*info, &mut *program.cast::<Program>()) };
    program.base = info.dlpi_addr as usize;
    if info.dlpi_phdr.is_null() {
        return 1;
    }
    // SAFETY: the object's program headers.
    let headers = unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum.into()) };
    for header in headers {
        let (at, len) = (header.p_vaddr as usize, header.p_memsz as usize);
        match header.p_type {
            libc::PT_LOAD => program.segments.push(Segment {
                at,
                offset: header.p_offset as usize,
                len: header.p_filesz as usize,
                code: header.p_flags & libc::PF_X != 0 && header.p_flags & libc::PF_W == 0,
            }),
            libc::PT_GNU_RELRO => program.read_only = at..at + len,
            libc::PT_DYNAMIC => {
                // SAFETY: the loaded program's own dynamic section.
                let entries = unsafe { std::slice::from_raw_parts((program.base + at) as *const [u64; 2], len / 16) };
                let value = |tag| entries.iter().find(|entry| entry[0] == tag).map_or(0, |entry| entry[1] as usize);
                let table = value(DT_RELA);
                let table = if table >= program.base { table - program.base } else { table };
                program.relocations = table..table + value(DT_RELASZ);
            }
            _ => {}
        }
    }
    1
}

fn compressed(file: c_int, offset: usize) -> bool {
    // A `fiemap` with room for one extent.
    let mut asked = [0u64; 11];
    asked[0] = offset as u64;
    asked[1] = 1;
    asked[3] = 1;
    // SAFETY: the header is 32 bytes and the one extent 56.
    let got = unsafe { libc::ioctl(file, FS_IOC_FIEMAP as _, asked.as_mut_ptr()) };
    got == 0 && asked[2] >> 32 != 0 && asked[9] as u32 & ENCODED != 0
}

#[derive(Default)]
struct Found {
    compared: usize,
    wrong: usize,
    unread: usize,
    late: bool,
}

impl Program {
    /// Async-signal-safe. Only for the one thread that reports.
    pub(super) fn compare(&self, sink: &mut RawSink) {
        // SAFETY: the caller is the only one here.
        let (file, memory) = unsafe { &mut *BUFFERS.0.get() };
        let until = Instant::now() + PATIENCE;
        if self.cached {
            sink.str("(the file is read through the page cache: a byte that is wrong there too does not show)\n");
        }
        let found = self.pointers(sink, file, until);
        say(sink, "relocated pointers", "pointers", &found);
        let found = self.code(sink, file, memory, until);
        say(sink, "read-only code", "bytes", &found);
        sink.flush();
    }

    fn code(&self, sink: &mut RawSink, file: &mut [u8], memory: &mut [u8], until: Instant) -> Found {
        let mut found = Found::default();
        for segment in self.segments.iter().filter(|segment| segment.code) {
            let end = segment.offset + segment.len;
            let mut at = segment.offset;
            while at < end {
                if Instant::now() > until {
                    found.late = true;
                    return found;
                }
                let block = at & !(BLOCK - 1);
                let to = (block + self.read(block, file)).min(end);
                if to <= at {
                    found.unread += end - at;
                    break;
                }
                for from in (at..to).step_by(MEMORY) {
                    let len = (to - from).min(MEMORY);
                    let (right, now) = (&file[from - block..][..len], &mut memory[..len]);
                    let address = segment.at + (from - segment.offset);
                    if !fault::read(self.base + address, now) {
                        found.unread += len;
                        continue;
                    }
                    found.compared += len;
                    if right == now {
                        continue;
                    }
                    for (i, (&right, &now)) in right.iter().zip(now.iter()).enumerate().filter(|(_, (a, b))| a != b) {
                        found.wrong += 1;
                        if found.wrong <= SHOWN {
                            place(sink, "wrong code", address + i);
                            sink.hex_byte(right);
                            sink.str(" memory ");
                            sink.hex_byte(now);
                            sink.str("\n");
                        }
                    }
                }
                at = to;
            }
        }
        found
    }

    /// The loader wrote `base` and the addend of the file's table into each of these.
    fn pointers(&self, sink: &mut RawSink, file: &mut [u8], until: Instant) -> Found {
        let mut found = Found::default();
        let Some(segment) = self.segments.iter().find(|s| (s.at..s.at + s.len).contains(&self.relocations.start)) else {
            return found;
        };
        let mut at = segment.offset + (self.relocations.start - segment.at);
        let end = at + self.relocations.len();
        while at + RELA <= end {
            if Instant::now() > until {
                found.late = true;
                break;
            }
            let block = at & !(BLOCK - 1);
            let to = (block + self.read(block, file)).min(end);
            if to < at + RELA {
                found.unread += (end - at) / RELA;
                break;
            }
            let entries = (to - at) / RELA;
            for entry in file[at - block..][..entries * RELA].as_chunks::<RELA>().0 {
                let word = |i: usize| u64::from_le_bytes(std::array::from_fn(|byte| entry[i * 8 + byte]));
                let address = word(0) as usize;
                if word(1) != R_X86_64_RELATIVE || !self.read_only.contains(&address) {
                    continue;
                }
                let mut now = [0u8; 8];
                if !fault::read(self.base + address, &mut now) {
                    found.unread += 1;
                    continue;
                }
                found.compared += 1;
                let (right, now) = ((self.base as u64).wrapping_add(word(2)), u64::from_le_bytes(now));
                if right != now {
                    found.wrong += 1;
                    if found.wrong <= SHOWN {
                        place(sink, "wrong pointer", address);
                        sink.hex64(right);
                        sink.str(" memory ");
                        sink.hex64(now);
                        sink.str("\n");
                    }
                }
            }
            at += entries * RELA;
        }
        found
    }

    /// Fills `out` from `offset`, a whole block, and returns how much the file had.
    fn read(&self, offset: usize, out: &mut [u8]) -> usize {
        let mut got = 0;
        while got < out.len() {
            let rest = &mut out[got..];
            // SAFETY: `pread` into our own buffer.
            let n = unsafe { libc::pread(self.file, rest.as_mut_ptr().cast(), rest.len(), (offset + got) as libc::off_t) };
            if n < 0 && errno() == i64::from(libc::EINTR) {
                continue;
            }
            if n <= 0 {
                break;
            }
            got += n as usize;
            if !got.is_multiple_of(BLOCK) {
                break;
            }
        }
        got
    }

    /// The program's code that the word `at` points into, without `base`.
    pub(super) fn code_at(&self, at: usize) -> Option<usize> {
        let address = at.checked_sub(self.base)?;
        self.segments.iter().any(|s| s.code && (s.at..s.at + s.len).contains(&address)).then_some(address)
    }
}

fn place(sink: &mut RawSink, what: &str, address: usize) {
    sink.str(what);
    sink.str(" program+");
    sink.hex64(address as u64);
    sink.str(": file ");
}

fn say(sink: &mut RawSink, what: &str, unit: &str, found: &Found) {
    sink.str(what);
    sink.str(" against the file: ");
    sink.u64_dec(found.wrong as u64);
    sink.str(" wrong, ");
    sink.u64_dec(found.compared as u64);
    sink.str(" ");
    sink.str(unit);
    sink.str(" compared, ");
    sink.u64_dec(found.unread as u64);
    sink.str(if found.late { " unread, stopped after 5 s\n" } else { " unread\n" });
}
