//! The functions a loaded library takes from others, and pointing one of them somewhere else for that library alone.

use std::ffi::{CStr, CString, OsStr, c_char, c_int, c_void};
use std::io;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{NonNull, null};

const DT_NULL: u64 = 0;
const DT_PLTRELSZ: u64 = 2;
const DT_STRTAB: u64 = 5;
const DT_SYMTAB: u64 = 6;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_JMPREL: u64 = 23;
const R_X86_64_GLOB_DAT: u32 = 6;
const R_X86_64_JUMP_SLOT: u32 = 7;

#[repr(C)]
#[derive(Clone, Copy)]
struct Dyn {
    tag: u64,
    value: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rela {
    offset: u64,
    info: u64,
    _addend: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Symbol {
    name: u32,
    _rest: [u8; 20],
}

#[repr(C)]
struct LinkMap {
    addr: usize,
    name: *const c_char,
    ld: *const Dyn,
}

struct LinkInfo {
    map_ptr: usize,
    base: usize,
    dynamic: usize,
    path: CString,
}

/// Owned `RTLD_NOLOAD` loader reference that keeps the inspected library mapped until dropped.
struct Pinned(NonNull<c_void>);

impl Pinned {
    fn open(path: &CStr) -> Option<Self> {
        if path.to_bytes().is_empty() {
            return None;
        }
        // SAFETY: `path` is NUL-terminated; `RTLD_NOLOAD` only increments the refcount of an
        // already-loaded object without running initializers or changing its symbol scope.
        NonNull::new(unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_NOLOAD) })
            .map(Self)
    }

    fn link_info(&self) -> Option<LinkInfo> {
        // SAFETY: `self.0` is a live `dlopen` handle owned by `self`.
        unsafe { link_info(self.0.as_ptr()) }
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        // SAFETY: balances the `RTLD_NOLOAD` reference acquired in `Pinned::open`.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

/// Reads a live `dlopen` handle's `link_map` identity, load address, `PT_DYNAMIC`, and path.
///
/// # Safety
/// `handle` must be a valid, open `dlopen` handle whose library stays loaded for the call.
unsafe fn link_info(handle: *mut c_void) -> Option<LinkInfo> {
    if handle.is_null() {
        return None;
    }
    let mut map: *const LinkMap = null();
    // SAFETY: `handle` is valid per caller precondition and `map` is writable.
    if unsafe { libc::dlinfo(handle, libc::RTLD_DI_LINKMAP, (&raw mut map).cast()) } != 0
        || map.is_null()
    {
        return None;
    }
    // SAFETY: `dlinfo(RTLD_DI_LINKMAP)` returned a valid `link_map` pointer for `handle`.
    let link = unsafe { &*map };
    if link.name.is_null() || link.ld.is_null() {
        return None;
    }
    // SAFETY: `l_name` is a NUL-terminated string owned by the dynamic linker while loaded.
    let path = unsafe { CStr::from_ptr(link.name) }.to_owned();
    Some(LinkInfo {
        map_ptr: map as usize,
        base: link.addr,
        dynamic: link.ld as usize,
        path,
    })
}

pub struct Imports {
    _pinned: Pinned,
    pub path: CString,
    base: usize,
    dynamic: usize,
    read_only: Range<usize>,
}

struct NameSearch<'a> {
    file: &'a OsStr,
    path: Option<CString>,
}

struct ObjectSearch {
    base: usize,
    dynamic: usize,
    found: Option<(CString, Range<usize>)>,
}

impl Imports {
    /// The imports of the loaded library whose file is called `file`.
    pub fn of(file: &str) -> Option<Imports> {
        let mut search = NameSearch {
            file: OsStr::new(file),
            path: None,
        };
        // SAFETY: `visit_name` gets the `NameSearch` it expects, which outlives the walk.
        unsafe { libc::dl_iterate_phdr(Some(visit_name), (&raw mut search).cast()) };
        let path = search.path?;
        let pinned = Pinned::open(&path)?;
        Self::from_pinned(pinned, None)
    }

    /// The imports of the specific loaded library referred to by `handle`.
    ///
    /// # Safety
    /// `handle` must be a valid, open `dlopen` handle whose library stays loaded for the call.
    pub unsafe fn of_handle(handle: *mut c_void) -> Option<Imports> {
        // SAFETY: caller guarantees `handle` is valid and stays loaded for this call.
        let expected = unsafe { link_info(handle) }?;
        let pinned = Pinned::open(&expected.path)?;
        Self::from_pinned(pinned, Some(expected.map_ptr))
    }

    fn from_pinned(pinned: Pinned, expected_map: Option<usize>) -> Option<Imports> {
        let info = pinned.link_info()?;
        if expected_map.is_some_and(|want| want != info.map_ptr) {
            return None;
        }
        let mut search = ObjectSearch {
            base: info.base,
            dynamic: info.dynamic,
            found: None,
        };
        // SAFETY: `visit_object` gets the `ObjectSearch` it expects, and `pinned` keeps the object loaded.
        unsafe { libc::dl_iterate_phdr(Some(visit_object), (&raw mut search).cast()) };
        let (path, read_only) = search.found?;
        Some(Imports {
            _pinned: pinned,
            path,
            base: info.base,
            dynamic: info.dynamic,
            read_only,
        })
    }

    fn address(&self, value: u64) -> usize {
        let value = value as usize;
        if value < self.base {
            self.base + value
        } else {
            value
        }
    }

    /// Where the library keeps the address of the function `name`.
    pub fn slots(&self, name: &CStr) -> Vec<usize> {
        let (mut symbols, mut strings) = (0, 0);
        let mut tables = [(0, 0); 2];
        let mut at = self.dynamic as *const Dyn;
        loop {
            // SAFETY: `_pinned` keeps the library mapped; its dynamic section ends in `DT_NULL`.
            let entry = unsafe { at.read() };
            match entry.tag {
                DT_NULL => break,
                DT_SYMTAB => symbols = self.address(entry.value),
                DT_STRTAB => strings = self.address(entry.value),
                DT_JMPREL => tables[0].0 = self.address(entry.value),
                DT_PLTRELSZ => tables[0].1 = entry.value as usize,
                DT_RELA => tables[1].0 = self.address(entry.value),
                DT_RELASZ => tables[1].1 = entry.value as usize,
                _ => {}
            }
            // SAFETY: this entry was not the last.
            at = unsafe { at.add(1) };
        }
        if symbols == 0 || strings == 0 {
            return Vec::new();
        }
        tables
            .into_iter()
            .filter(|&(table, _)| table != 0)
            .flat_map(|(table, bytes)| {
                (0..bytes / size_of::<Rela>())
                    // SAFETY: `_pinned` keeps the library mapped and the dynamic section gives the table's size.
                    .map(move |i| unsafe { (table as *const Rela).add(i).read() })
            })
            .filter(|rela| matches!(rela.info as u32, R_X86_64_GLOB_DAT | R_X86_64_JUMP_SLOT))
            .filter(|rela| {
                // SAFETY: a relocation names an entry of the library's symbol table.
                let symbol = unsafe {
                    (symbols as *const Symbol)
                        .add((rela.info >> 32) as usize)
                        .read()
                };
                // SAFETY: a symbol's name is a NUL-terminated string of the library's string table.
                let named =
                    unsafe { CStr::from_ptr((strings + symbol.name as usize) as *const c_char) };
                named == name
            })
            .map(|rela| self.base + rela.offset as usize)
            .collect()
    }

    /// Puts the address `to` into `slots`.
    ///
    /// # Safety
    /// `slots` are this library's, of a function with the signature of the one at `to`, which is
    /// never unloaded. The caller must have exclusive access to `slots` and their containing pages
    /// (no concurrent reads, calls through those slots, or `mprotect`/GOT writes on another thread).
    pub unsafe fn point(&self, slots: &[usize], to: usize) -> io::Result<()> {
        let page = page_size();
        for &slot in slots {
            let start = (slot & !(page - 1)) as *mut c_void;
            // SAFETY: `_pinned` keeps the page mapped; it is the library's own table of addresses.
            if unsafe { libc::mprotect(start, page, libc::PROT_READ | libc::PROT_WRITE) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the page is writable now, and the slot holds an aligned address.
            unsafe { (slot as *mut usize).write(to) };
            if self.read_only.contains(&slot)
                // SAFETY: as above, back to what the loader had made it.
                && unsafe { libc::mprotect(start, page, libc::PROT_READ) } != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

unsafe extern "C" fn visit_name(
    info: *mut libc::dl_phdr_info,
    _: usize,
    search: *mut c_void,
) -> c_int {
    // SAFETY: the loader gives a valid description, and `Imports::of` its own `NameSearch`.
    let (info, search) = unsafe { (&*info, &mut *search.cast::<NameSearch>()) };
    if info.dlpi_name.is_null() {
        return 0;
    }
    // SAFETY: the loader's names are NUL-terminated.
    let path = unsafe { CStr::from_ptr(info.dlpi_name) };
    if Path::new(OsStr::from_bytes(path.to_bytes())).file_name() != Some(search.file) {
        return 0;
    }
    search.path = Some(path.to_owned());
    1
}

unsafe extern "C" fn visit_object(
    info: *mut libc::dl_phdr_info,
    _: usize,
    search: *mut c_void,
) -> c_int {
    // SAFETY: the loader gives a valid description, and `from_pinned` its own `ObjectSearch`.
    let (info, search) = unsafe { (&*info, &mut *search.cast::<ObjectSearch>()) };
    let base = info.dlpi_addr as usize;
    if base != search.base || info.dlpi_name.is_null() {
        return 0;
    }
    let headers =
        // SAFETY: the loader gives the library's program headers and their number.
        unsafe { std::slice::from_raw_parts(info.dlpi_phdr, usize::from(info.dlpi_phnum)) };
    let Some(dynamic) = headers.iter().find(|h| h.p_type == libc::PT_DYNAMIC) else {
        return 0;
    };
    if base + dynamic.p_vaddr as usize != search.dynamic {
        return 0;
    }
    // SAFETY: the loader's names are NUL-terminated.
    let path = unsafe { CStr::from_ptr(info.dlpi_name) };
    let page = page_size();
    let read_only = headers
        .iter()
        .find(|h| h.p_type == libc::PT_GNU_RELRO)
        .map(|h| {
            let start = base + h.p_vaddr as usize;
            start & !(page - 1)..(start + h.p_memsz as usize) & !(page - 1)
        })
        .unwrap_or(0..0);
    search.found = Some((path.to_owned(), read_only));
    1
}

fn page_size() -> usize {
    // SAFETY: only reads a constant of the system.
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
}
