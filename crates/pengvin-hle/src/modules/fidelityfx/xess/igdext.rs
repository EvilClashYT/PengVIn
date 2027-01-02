//! Where `libxess_fg.dll` finds Intel's D3D12 extension: a folder it is told by an environment variable, the DLL in it, and
//! that DLL's entry points, which [`pengvin_gpu::vk::dlssg::xefg::igdext`] answers.

use crate::{HleExport, HleModule};
use pengvin_win32 as win;

const DLL: &str = "igdext64.dll";
const FOLDER_VARIABLE: &str = "INTC_ALT_DRIVER_EXTENSIONS_PATH";
const FOLDER: &str = r"C:\Windows\System32";

/// Whether the parts for the matrix unit are installed.
pub(crate) fn served() -> bool {
    pengvin_gpu::settings::settings().xefg.as_ref().is_some_and(|asked| asked.translator.is_some())
}

pub(crate) fn module() -> HleModule {
    let exports = pengvin_gpu::vk::dlssg::xefg::igdext::exports();
    HleModule {
        name: "igdext",
        dlls: &[DLL],
        exports: exports.into_iter().map(|(name, address)| HleExport { name, address }).collect(),
    }
}

/// # Safety
/// `text` is null or a NUL-terminated wide string.
unsafe fn read(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller's string.
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }
}

pub(super) unsafe extern "win64" fn access(path: *const u16, _: i32) -> i32 {
    if unsafe { read(path) }.to_ascii_lowercase().ends_with(DLL) { 0 } else { -1 }
}

pub(super) unsafe extern "win64" fn getenv(required: *mut usize, buffer: *mut u16, count: usize, name: *const u16) -> i32 {
    const EINVAL: i32 = 22;
    const ERANGE: i32 = 34;
    if unsafe { read(name) } != FOLDER_VARIABLE {
        type Getenv = unsafe extern "win64" fn(*mut usize, *mut u16, usize, *const u16) -> i32;
        let Some(others) = win::stubs::resolve("ucrtbase.dll", "_wgetenv_s") else { return EINVAL };
        // SAFETY: the C runtime's own function by its name, called as we were.
        return unsafe { std::mem::transmute::<usize, Getenv>(others)(required, buffer, count, name) };
    }
    if required.is_null() {
        return EINVAL;
    }
    let text: Vec<u16> = FOLDER.encode_utf16().chain([0]).collect();
    // SAFETY: the C runtime's contract: `buffer` holds `count` units, or both are empty to ask for the size.
    unsafe {
        *required = text.len();
        if buffer.is_null() || count == 0 {
            return 0;
        }
        if count < text.len() {
            *buffer = 0;
            return ERANGE;
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), buffer, text.len());
    }
    0
}
