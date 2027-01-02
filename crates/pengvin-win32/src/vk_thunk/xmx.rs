//! Intel's private Vulkan interfaces, through which `libxess.dll` hands over its kernels for the matrix unit (XMX) of Arc
//! cards. Mesa has none of them. The xess-xmx layer (`VK_LAYER_XESS_xmx`) runs the kernels, and what the DLL asks is put
//! into the layer's terms here: a structure that says whether the card has the unit, kernels as shader modules, and a
//! descriptor push of its own. Until [`offer`] the DLL is told there is no matrix unit and takes its DP4a shaders.

use std::ffi::{CStr, c_char, c_void};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::OnceLock;

use super::{Allocator, PfnSysvVoid, PfnWin64Void, wrappers};

const PROPERTIES: u32 = 0x3032_68d1;
const KERNEL_MODULE: u32 = 0x3032_68d0;
/// The descriptor set number by which the layer knows a push for one of its kernels.
pub const PUSH_SET: u32 = 0x5845_5353;
const MAGIC: u32 = 0x584d_5843;
/// The workgroup depth by which the layer knows the shader that stands for a kernel.
const KERNEL_DEPTH: u32 = 23;

static OFFERED: AtomicBool = AtomicBool::new(false);
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static KERNELS: AtomicU32 = AtomicU32::new(0);
static PUSHES: AtomicU32 = AtomicU32::new(0);

/// Whether `libxess.dll` is told of the matrix unit. It asks when a context is made.
pub fn offer(on: bool) {
    OFFERED.store(on, Ordering::Release);
}

pub fn offered() -> bool {
    OFFERED.load(Ordering::Acquire)
}

/// The kernels `libxess.dll` has handed over, and how often it ran one.
pub fn used() -> [u32; 2] {
    [&KERNELS, &PUSHES].map(|count| count.load(Ordering::Relaxed))
}

/// Where the layer reads the kernels.
pub fn kernels_in(folder: PathBuf) {
    let _ = FOLDER.set(folder);
}

/// The empty shader by which the layer knows a kernel: its workgroup depth, then the layer's mark and `value` as constants.
pub const fn marked(depth: u32, value: u64) -> [u32; 51] {
    [
        0x0723_0203, 0x0001_0000, 0, 9, 0,
        0x0002_0011, 1, // OpCapability Shader
        0x0003_000e, 0, 1, // OpMemoryModel Logical GLSL450
        0x0005_000f, 5, 1, 0x6e69_616d, 0, // OpEntryPoint GLCompute %1 "main"
        0x0006_0010, 1, 17, 1, 1, depth, // OpExecutionMode %1 LocalSize 1 1 depth
        0x0002_0013, 2, // %2 void
        0x0003_0021, 3, 2, // %3 fn void
        0x0004_0015, 4, 32, 0, // %4 uint
        0x0004_002b, 4, 5, MAGIC,
        0x0004_002b, 4, 6, value as u32,
        0x0004_002b, 4, 7, (value >> 32) as u32,
        0x0005_0036, 2, 1, 0, 3, // OpFunction
        0x0002_00f8, 8, // OpLabel
        0x0001_00fd, // OpReturn
        0x0001_0038, // OpFunctionEnd
    ]
}

/// Leaves one of Intel's kernels where the layer looks for it. The driver gets the returned shader in its place.
pub fn kernel(code: &[u8], options: &[u8]) -> Result<[u32; 51], String> {
    let folder = FOLDER.get().ok_or("no folder for the kernels")?;
    // The layer looks for the files by this name: FNV-1a over the kernel and its options.
    let hash = code.iter().chain(options).fold(0xcbf2_9ce4_8422_2325, |h: u64, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    for (kind, bytes) in [("spv", code), ("opt", options)] {
        let file = folder.join(format!("{hash:016x}.{kind}"));
        if std::fs::metadata(&file).is_ok_and(|m| m.len() == bytes.len() as u64) {
            continue;
        }
        // Two threads may hand over the same kernel at once.
        tempfile::NamedTempFile::new_in(folder)
            .and_then(|mut part| {
                part.write_all(bytes)?;
                part.persist(&file)?;
                Ok(())
            })
            .map_err(|why| format!("{}: {why}", file.display()))?;
    }
    Ok(marked(KERNEL_DEPTH, hash))
}

#[repr(C)]
struct Link {
    kind: u32,
    next: *mut Link,
}

/// The first structure of `kind` in the chain after `head`, and the one that points to it. Nothing is written.
///
/// # Safety
/// `head` is null or the start of a valid `pNext` chain.
unsafe fn find(head: *const Link, kind: u32) -> Option<(*const Link, *mut Link)> {
    let mut parent = head;
    // SAFETY: the caller's chain, walked link by link.
    unsafe {
        while !parent.is_null() && !(*parent).next.is_null() {
            let link = (*parent).next;
            if (*link).kind == kind {
                return Some((parent, link));
            }
            parent = link;
        }
    }
    None
}

/// Runs `host` without Intel's structure in the chain, then answers it.
///
/// # Safety
/// `props` is the chain of a `vkGetPhysicalDeviceProperties2` call.
pub(super) unsafe fn properties(props: *mut c_void, host: impl FnOnce()) {
    // SAFETY: the caller's chain.
    let Some((parent, link)) = (unsafe { find(props.cast(), PROPERTIES) }) else {
        return host();
    };
    let parent = parent.cast_mut();
    // SAFETY: this chain is the call's output, which the caller lets us write.
    unsafe { (*parent).next = (*link).next };
    host();
    // Supported, matrix unit, one more the DLL wants, kernels of 16 lanes (Xe2), and one it does not want.
    let answer: [u32; 5] = if offered() { [1, 1, 1, 1, 0] } else { [0; 5] };
    // SAFETY: the structure holds five words after its header of 16 bytes.
    unsafe {
        (*parent).next = link;
        link.cast::<u8>().add(16).cast::<[u32; 5]>().write(answer);
    }
}

#[repr(C)]
struct ModuleInfo {
    kind: u32,
    next: *mut Link,
    flags: u32,
    size: usize,
    code: *const u32,
}

#[repr(C)]
struct KernelInfo {
    kind: u32,
    next: *mut Link,
    options: *const c_char,
}

const _: () = assert!(size_of::<ModuleInfo>() == 40 && size_of::<KernelInfo>() == 24);

pub(super) unsafe extern "win64" fn create_module(device: usize, info: *const c_void, alloc: Allocator, module: *mut u64) -> i32 {
    const INITIALIZATION_FAILED: i32 = -3;
    let host = |info: *const c_void| {
        // SAFETY: forwarded to the driver.
        unsafe { wrappers::vkCreateShaderModule(device, info, alloc, module) }
    };
    // SAFETY: the DLL's create info, which is only read.
    let Some((_, link)) = (unsafe { find(info.cast(), KERNEL_MODULE) }) else {
        return host(info);
    };
    // SAFETY: `kind` names the structure; its options are null or a C string; the code is `size` bytes.
    unsafe {
        let asked = &*info.cast::<ModuleInfo>();
        let options = (*link.cast::<KernelInfo>()).options;
        let options = if options.is_null() { &[][..] } else { CStr::from_ptr(options).to_bytes() };
        match kernel(std::slice::from_raw_parts(asked.code.cast(), asked.size), options) {
            Ok(words) => {
                KERNELS.fetch_add(1, Ordering::Relaxed);
                // The DLL's structures stay as they are. What it chained before its own describes the kernel, not this shader.
                let ours = ModuleInfo { kind: asked.kind, next: (*link).next, flags: asked.flags, size: size_of_val(&words), code: words.as_ptr() };
                host((&raw const ours).cast())
            }
            Err(why) => {
                tracing::warn!(%why, "XeSS: a kernel for the matrix unit could not be written");
                INITIALIZATION_FAILED
            }
        }
    }
}

static HOST_PUSH: AtomicUsize = AtomicUsize::new(0);

/// `vkCmdPushXeSSDescriptorsINTEL`, which no driver has, over the driver's own descriptor push.
pub(super) fn entry(name: &str, find: impl Fn(&CStr) -> Option<PfnSysvVoid>) -> Option<PfnWin64Void> {
    if name != "vkCmdPushXeSSDescriptorsINTEL" || !offered() {
        return None;
    }
    HOST_PUSH.store(find(c"vkCmdPushDescriptorSetKHR")? as usize, Ordering::Release);
    // SAFETY: function pointer cast to opaque `PfnWin64Void`.
    Some(unsafe { std::mem::transmute::<*const (), PfnWin64Void>(push as *const ()) })
}

unsafe extern "win64" fn push(cmd: usize, count: u32, writes: *const c_void) {
    const COMPUTE: u32 = 1;
    type Push = unsafe extern "C" fn(usize, u32, u64, u32, u32, *const c_void);
    // SAFETY: stored before this address is handed out.
    let host: Push = unsafe { std::mem::transmute(HOST_PUSH.load(Ordering::Acquire)) };
    PUSHES.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the layer takes this push by its set number, without a layout, for the next dispatch.
    unsafe { host(cmd, COMPUTE, 0, PUSH_SET, count, writes) }
}
