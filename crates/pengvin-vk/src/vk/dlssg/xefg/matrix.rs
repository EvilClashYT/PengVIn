//! XeFG on the matrix unit of Intel's Arc B cards (XMX). For it the model hands over two kinds of programs that no Vulkan
//! driver takes: Intel's own kernels, which the layer of [`crate::vk::xmx`] runs, and DXIL, which dxil-spirv translates in
//! memory. `pengvin setup xefg` builds the second, the player puts the layer there. Without them XeFG stays on its DP4a programs.

use super::*;
use crate::vk::xmx;

pengvin_core::switch!(
    pub XMX = "dev.gpu.xefg_xmx", Intel, Live,
    "XeFG at 2x runs on the matrix unit of Arc B cards, when its parts are installed."
);

pengvin_core::switch!(
    pub FRAMES = "dev.gpu.xefg_xmx_frames", Intel, Live,
    "XeFG at 3x and more runs on the matrix unit of Arc B cards as well, as at 2x."
);

pub const TRANSLATOR: &str = "libpengvin_dxil.so";

static READY: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
static TRANSLATE: OnceLock<Translate> = OnceLock::new();

/// Before the model's library is loaded: whether it may be told of the matrix unit. None when its parts are not installed.
pub fn prepare(ctx: &VkContext) -> Option<Result<(), String>> {
    let translator = crate::settings::settings().xefg.as_ref()?.translator.as_ref()?;
    let checked = xmx::ready(ctx).and_then(|()| open(translator)).map(|translate| {
        let _ = TRANSLATE.set(translate);
    });
    READY.store(checked.is_ok(), Ordering::Release);
    Some(checked)
}

pub fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// The matrix unit's model works in 8 bit colour. It makes the middle frame, and others from the same flow
/// ([`super::flow::Motion`]).
pub(super) fn wanted(frames: usize, hdr: bool) -> bool {
    (frames == 1 || FRAMES.on()) && !hdr && XMX.on() && ready() && !FAILED.load(Ordering::Acquire)
}

pub(super) fn failed(why: &str) {
    if !FAILED.swap(true, Ordering::AcqRel) {
        tracing::warn!(why, "XeFG: the matrix unit is off for this run, DP4a takes over");
    }
}

type Done = unsafe extern "C" fn(*mut c_void, *const u32, usize);
/// Code and its size, the root constants (space, register, words), the bindings and their number, then who takes the words.
type Translate = unsafe extern "C" fn(*const u8, usize, u32, u32, u32, *mut u32, *mut u32, *mut c_void, Done) -> i32;

fn open(path: &Path) -> Result<Translate, String> {
    let name = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|why| format!("{}: {why}", path.display()))?;
    // SAFETY: a library setup built, open for the rest of the process, and its one function by the type it has in
    // translate.cpp.
    unsafe {
        let library = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if library.is_null() {
            return Err(format!("{} could not be loaded", path.display()));
        }
        let function = libc::dlsym(library, c"pengvin_translate".as_ptr());
        if function.is_null() {
            return Err(format!("{} has no pengvin_translate", path.display()));
        }
        Ok(std::mem::transmute::<*mut c_void, Translate>(function))
    }
}

/// `code`'s SPIR-V and its bindings, both as they are in the archive. `constants`: space, register and words.
pub(super) fn translate(code: &[u8], constants: [u32; 3]) -> Option<(Vec<u32>, Vec<u32>)> {
    unsafe extern "C" fn done(out: *mut c_void, words: *const u32, count: usize) {
        // SAFETY: `out` is the vector below, `words` holds `count` words for the length of the call.
        unsafe { (*out.cast::<Vec<u32>>()).extend_from_slice(std::slice::from_raw_parts(words, count)) }
    }
    let translate = TRANSLATE.get()?;
    let [space, register, size] = constants;
    let (mut words, mut bindings, mut count) = (Vec::<u32>::new(), vec![0; 32], 32);
    // SAFETY: the buffers live through the call and are as large as it is told.
    let made = unsafe {
        translate(code.as_ptr(), code.len(), space, register, size, bindings.as_mut_ptr(), &mut count, (&raw mut words).cast(), done)
    };
    bindings.truncate(count as usize);
    (made != 0 && words.len() > 5).then_some((words, bindings))
}
