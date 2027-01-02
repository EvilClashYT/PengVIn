//! Apex NR's kernels for NVIDIA cards. Its library hands over their source and expects `VK_NV_cuda_kernel_launch`.
//! NVK runs finished kernels through `VK_NVX_binary_import`, so `ptxas` compiles them first.
use super::*;
use crate::vk::cuda::{Architecture, compiled_in};
use ash::vk::{CuFunctionCreateInfoNVX, CuLaunchInfoNVX, CuModuleCreateInfoNVX, StructureType};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The version is part of the name, so another compiler makes the kernels anew.
pub const COMPILER: &str = "ptxas-12.9.86";
pub(super) const EXTENSION: &CStr = c"VK_NV_cuda_kernel_launch";
pub(crate) const IMPORT: &CStr = c"VK_NVX_binary_import";

const FEATURES: VkStructureType = 1_000_307_003;
const PROPERTIES: VkStructureType = 1_000_307_004;

type CreateModule = unsafe extern "system" fn(VkDevice, *const CuModuleCreateInfoNVX<'static>, *const c_void, *mut u64) -> VkResult;
type CreateFunction = unsafe extern "system" fn(VkDevice, *const CuFunctionCreateInfoNVX<'static>, *const c_void, *mut u64) -> VkResult;
type Destroy = unsafe extern "system" fn(VkDevice, u64, *const c_void);
type Launch = unsafe extern "system" fn(VkCommandBuffer, *const CuLaunchInfoNVX<'static>);

struct Kernels {
    create_module: CreateModule,
    create_function: CreateFunction,
    destroy_module: Destroy,
    destroy_function: Destroy,
    launch: Launch,
    get_properties: PFN_vkGetPhysicalDeviceProperties2,
    get_features: PFN_vkGetPhysicalDeviceFeatures2,
    compiler: PathBuf,
    compiled: PathBuf,
    architecture: Architecture,
}

static KERNELS: OnceLock<Kernels> = OnceLock::new();
/// After a refused kernel Apex NR takes its cooperative matrix network by itself. Later sessions then skip the kernels.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// RTX 40 and 50 multiply FP8 matrices, and RTX 30 run the same network on FP16 ones. The library has no kernels for RTX 20.
pub fn runs_on(architecture: Architecture) -> bool {
    architecture != Architecture::Turing
}

pub(super) fn prepare(ctx: &VkContext, provider: &Path) {
    if let Some(kernels) = ctx.extensions.apex_kernels.and_then(|architecture| load(ctx, provider, architecture)) {
        let _ = KERNELS.set(kernels);
    }
}

fn load(ctx: &VkContext, provider: &Path, architecture: Architecture) -> Option<Kernels> {
    let package = provider.ancestors().nth(Path::new(PROVIDER).components().count())?;
    let compiler = package.join(COMPILER);
    if !compiler.is_file() {
        tracing::warn!("Apex NR runs its slower network: {COMPILER} is missing. Run `{} setup apex-nr`", pengvin_core::paths::program());
        return None;
    }
    let device = ctx.inst.get_device_proc_addr;
    // SAFETY: the device has `VK_NVX_binary_import`, whose commands these are.
    unsafe {
        // as for DLSS, only PengVIn's NVK: others let go of a kernel's code while it is still needed
        device(ctx.device, c"vkGetNvkCudaVersionPENGVIN".as_ptr())?;
        Some(Kernels {
            create_module: load_device_fn(device, ctx.device, c"vkCreateCuModuleNVX")?,
            create_function: load_device_fn(device, ctx.device, c"vkCreateCuFunctionNVX")?,
            destroy_module: load_device_fn(device, ctx.device, c"vkDestroyCuModuleNVX")?,
            destroy_function: load_device_fn(device, ctx.device, c"vkDestroyCuFunctionNVX")?,
            launch: load_device_fn(device, ctx.device, c"vkCmdCuLaunchKernelNVX")?,
            get_properties: ctx.inst.get_physical_device_properties2,
            get_features: ctx.inst.get_physical_device_features2,
            compiler,
            compiled: compiled_in(package, architecture),
            architecture,
        })
    }
}

/// For the commands below, which the library only gets once the kernels are set.
fn kernels() -> &'static Kernels {
    KERNELS.get().unwrap()
}

pub(super) fn offered() -> bool {
    KERNELS.get().is_some()
}

pub(super) fn instance_proc(name: &[u8]) -> Option<*const ()> {
    offered().then_some(())?;
    Some(match name {
        b"vkGetPhysicalDeviceProperties2" | b"vkGetPhysicalDeviceProperties2KHR" => properties as *const (),
        b"vkGetPhysicalDeviceFeatures2" | b"vkGetPhysicalDeviceFeatures2KHR" => features as *const (),
        _ => return device_proc(name),
    })
}

pub(super) fn device_proc(name: &[u8]) -> Option<*const ()> {
    offered().then_some(())?;
    Some(match name {
        b"vkCreateCudaModuleNV" => create_module as *const (),
        b"vkGetCudaModuleCacheNV" => module_cache as *const (),
        b"vkCreateCudaFunctionNV" => create_function as *const (),
        b"vkDestroyCudaModuleNV" => destroy_module as *const (),
        b"vkDestroyCudaFunctionNV" => destroy_function as *const (),
        b"vkCmdCudaLaunchKernelNV" => launch as *const (),
        _ => return None,
    })
}

/// # Safety
/// `next` must be null or point to a valid Vulkan `pNext` chain that is written to, and `T` be what a struct of `kind`
/// holds after its `pNext`.
unsafe fn fill<T>(mut next: *mut c_void, kind: VkStructureType, value: T) {
    while let Some(header) = unsafe { next.cast::<VkNextHeader>().as_mut() } {
        if header.s_type == kind {
            unsafe { next.byte_add(size_of::<VkNextHeader>()).cast::<T>().write(value) };
            return;
        }
        next = header.p_next.cast_mut();
    }
}

fn is_ours(card: VkPhysicalDevice) -> bool {
    VK_HOST.get().is_some_and(|host| host.physical_device == card)
}

unsafe extern "system" fn properties(card: VkPhysicalDevice, out: *mut VkPhysicalDeviceProperties2) {
    let kernels = kernels();
    let sm = kernels.architecture.sm();
    unsafe { (kernels.get_properties)(card, out) };
    if is_ours(card) {
        unsafe { fill((*out).pNext, PROPERTIES, [sm % 10, sm / 10]) };
    }
}

unsafe extern "system" fn features(card: VkPhysicalDevice, out: *mut VkPhysicalDeviceFeatures2) {
    unsafe { (kernels().get_features)(card, out) };
    if is_ours(card) {
        unsafe { fill((*out).pNext, FEATURES, VK_TRUE) };
    }
}

// The structs of both extensions have the same fields in the same places. Only their type numbers differ.

unsafe extern "system" fn create_module(
    device: VkDevice,
    info: *const CuModuleCreateInfoNVX<'static>,
    allocator: *const c_void,
    module: *mut u64,
) -> VkResult {
    if REFUSED.load(Ordering::Acquire) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let mut asked = unsafe { info.read() };
    let source = unsafe { std::slice::from_raw_parts(asked.p_data.cast::<u8>(), asked.data_size) };
    let kernel = match kernels().compile(source) {
        Ok(made) => made,
        Err(why) => {
            tracing::warn!("Apex NR runs its slower network: a kernel can't be compiled: {why}");
            REFUSED.store(true, Ordering::Release);
            return VK_ERROR_INITIALIZATION_FAILED;
        }
    };
    asked.s_type = StructureType::CU_MODULE_CREATE_INFO_NVX;
    asked.data_size = kernel.len();
    asked.p_data = kernel.as_ptr().cast();
    let result = unsafe { (kernels().create_module)(device, &asked, allocator, module) };
    if result != VK_SUCCESS {
        tracing::warn!(?result, "Apex NR runs its slower network: the driver refused one of its modules");
        REFUSED.store(true, Ordering::Release);
    }
    result
}

/// The library can keep what the driver made of a kernel. Ours are on disk already.
unsafe extern "system" fn module_cache(_: VkDevice, _: u64, size: *mut usize, _: *mut c_void) -> VkResult {
    unsafe { *size = 0 };
    VK_SUCCESS
}

unsafe extern "system" fn create_function(
    device: VkDevice,
    info: *const CuFunctionCreateInfoNVX<'static>,
    allocator: *const c_void,
    function: *mut u64,
) -> VkResult {
    let mut asked = unsafe { info.read() };
    asked.s_type = StructureType::CU_FUNCTION_CREATE_INFO_NVX;
    let result = unsafe { (kernels().create_function)(device, &asked, allocator, function) };
    if result != VK_SUCCESS {
        tracing::warn!(?result, "Apex NR runs its slower network: the driver refused one of its kernels");
        REFUSED.store(true, Ordering::Release);
    }
    result
}

unsafe extern "system" fn destroy_module(device: VkDevice, module: u64, allocator: *const c_void) {
    unsafe { (kernels().destroy_module)(device, module, allocator) };
}

unsafe extern "system" fn destroy_function(device: VkDevice, function: u64, allocator: *const c_void) {
    unsafe { (kernels().destroy_function)(device, function, allocator) };
}

unsafe extern "system" fn launch(cmd: VkCommandBuffer, info: *const CuLaunchInfoNVX<'static>) {
    let mut asked = unsafe { info.read() };
    asked.s_type = StructureType::CU_LAUNCH_INFO_NVX;
    unsafe { (kernels().launch)(cmd, &asked) };
}

/// A kept kernel ends with its own digest. NVK trusts the sizes in it, so a damaged one must not get that far.
fn kept(file: &Path) -> Option<Vec<u8>> {
    let mut kernel = std::fs::read(file).ok()?;
    let digest = kernel.split_off(kernel.len().checked_sub(64)?);
    (sha256(&kernel).as_bytes() == digest).then_some(kernel)
}

impl Kernels {
    fn compile(&self, source: &[u8]) -> Result<Vec<u8>, String> {
        // the library counts the closing zero of its text, which the compiler refuses
        let source = source.strip_suffix(&[0]).unwrap_or(source);
        let file = self.compiled.join(format!("{}-{COMPILER}.cubin", sha256(source)));
        if let Some(kernel) = kept(&file) {
            return Ok(kernel);
        }
        let kernel = self.run(source)?;
        // Where the folder is read-only, as in an experiment, every start compiles again.
        let _ = self.keep(&kernel, &file);
        Ok(kernel)
    }

    fn run(&self, source: &[u8]) -> Result<Vec<u8>, String> {
        let text = |why: std::io::Error| why.to_string();
        let work = tempfile::tempdir().map_err(text)?;
        let (from, to) = (work.path().join("kernel.ptx"), work.path().join("kernel.cubin"));
        std::fs::write(&from, source).map_err(text)?;
        // its messages quote Apex NR's source, which stays out of our log
        let status = Command::new(&self.compiler)
            .args(["-m64", "-O3", &format!("-arch=sm_{}", self.architecture.sm()), "-o"])
            .args([&to, &from])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(text)?;
        if !status.success() {
            return Err(format!("{COMPILER} ended with {status}"));
        }
        std::fs::read(&to).map_err(text)
    }

    fn keep(&self, kernel: &[u8], file: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.compiled)?;
        let part = tempfile::NamedTempFile::new_in(&self.compiled)?;
        std::fs::write(&part, [kernel, sha256(kernel).as_bytes()].concat())?;
        part.persist(file)?;
        Ok(())
    }
}
