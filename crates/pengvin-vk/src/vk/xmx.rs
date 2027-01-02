//! The matrix unit (XMX) of Intel's Arc B cards. Intel's libraries have kernels for it that no Vulkan driver takes. The
//! xess-xmx layer (`VK_LAYER_XESS_xmx`), which the player puts into PengVIn's folder, runs them on an unchanged driver. Without
//! it, or where it does not know the driver, the libraries stay on their DP4a shaders.

use std::ffi::{CStr, c_void};
use std::path::PathBuf;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use pengvin_probe::Mutex;
use pengvin_win32::vk_thunk::xmx;

use super::VkError;
use super::context::VkContext;
use super::ffi::*;

pengvin_core::switch!(
    pub XESS = "dev.gpu.xess_xmx", Intel, Launch,
    "XeSS runs on the matrix unit of Arc B cards, when its parts are installed."
);

const LAYER: &CStr = c"VK_LAYER_XESS_xmx";
const SELF_TEST_DEPTH: u32 = 19;
const SELF_TEST: u64 = 0x7fa1_5952_0041_4e43;
/// What the layer leaves in the kernels' folder when it knows the driver's compiled shaders.
const ANSWER: &str = "layer_canary";
/// Where the layer lists the kernels it could not compile or replace. It leaves the empty shader in their place.
const REFUSED: &str = "compile_failed.txt";
/// The parts and the driver that list is of.
const TRIED: &str = "tried_with";

#[derive(Debug, Clone)]
pub struct Asked {
    /// Where the kernels go.
    pub folder: PathBuf,
    /// Names the installed layer, compiler and library. Others have another name.
    pub parts: String,
}

static LAYERED: AtomicBool = AtomicBool::new(false);

type EnumerateLayers = unsafe extern "C" fn(*mut u32, *mut ash::vk::LayerProperties) -> VkResult;

fn kernels() -> Option<&'static Asked> {
    crate::settings::settings().xmx_kernels.as_ref()
}

pub(crate) fn instance_layer(lib: &VulkanLibrary) -> Option<&'static CStr> {
    kernels()?;
    // SAFETY: the loader's global command, by its C signature.
    let list = unsafe { lib.load_instance_fn::<EnumerateLayers>(0, c"vkEnumerateInstanceLayerProperties") }?;
    let layers = VkError::enumerate("vkEnumerateInstanceLayerProperties", |count, out| unsafe { list(count, out) }).ok()?;
    layers.iter().any(|l| l.layer_name_as_c_str() == Ok(LAYER)).then_some(LAYER)
}

pub(crate) fn instance_made(layered: bool) {
    LAYERED.store(layered, Ordering::Release);
}

/// Whether XeSS may be told of the matrix unit. None when its parts are not installed or not asked for.
pub fn xess(ctx: &VkContext) -> Option<Result<(), String>> {
    kernels().filter(|_| XESS.on())?;
    Some(ready(ctx))
}

/// Whether the layer runs Intel's kernels on this device, by its own self-test.
pub fn ready(ctx: &VkContext) -> Result<(), String> {
    static READY: OnceLock<Result<(), String>> = OnceLock::new();
    READY.get_or_init(|| check(ctx)).clone()
}

fn check(ctx: &VkContext) -> Result<(), String> {
    let Asked { folder, parts } = kernels().ok_or("its parts are not installed")?;
    if ctx.driver_id != VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA
        || !pengvin_core::gpu::arc_b(ctx.properties.vendor_id, ctx.properties.device_id)
    {
        return Err("only Arc B cards on Mesa's driver".into());
    }
    if !LAYERED.load(Ordering::Acquire) {
        return Err(format!("the Vulkan instance was made without {}", LAYER.to_string_lossy()));
    }
    if ctx.dev.cmd_push_descriptor_set_khr.is_none() {
        return Err("the device has no push descriptors".into());
    }
    std::fs::create_dir_all(folder).map_err(|why| format!("{}: {why}", folder.display()))?;
    let (answer, tried) = (folder.join(ANSWER), folder.join(TRIED));
    let with = format!("{parts} {:02x?}", ctx.properties.pipeline_cache_uuid);
    if std::fs::read_to_string(&tried).is_ok_and(|before| before == with) {
        taken()?;
    }
    // The answer is of an earlier start, the list of other parts or another driver.
    for old in [&answer, &folder.join(REFUSED)] {
        if let Err(why) = std::fs::remove_file(old)
            && why.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!("{}: {why}", old.display()));
        }
    }
    std::fs::write(&tried, with).map_err(|why| format!("{}: {why}", tried.display()))?;
    let layout = ctx.pipeline_layout(&[], &[]).map_err(|e| e.to_string())?;
    layout.uncached(&xmx::marked(SELF_TEST_DEPTH, SELF_TEST)).map_err(|e| e.to_string())?;
    if !answer.is_file() {
        return Err("the layer does not know this driver".into());
    }
    xmx::kernels_in(folder.clone());
    Ok(())
}

/// After pipelines of kernels are made: whether the layer has put the kernels in them.
pub fn taken() -> Result<(), String> {
    match kernels().map(|asked| asked.folder.join(REFUSED)) {
        Some(list) if list.exists() => Err(format!(
            "a kernel could not be compiled for this card, see {}. Remove that file to try again at the next start",
            list.display()
        )),
        _ => Ok(()),
    }
}

/// Secondary command buffers for kernels. The layer keeps descriptor pools for every command buffer a kernel was recorded in
/// until that buffer is freed, about 0.3 MB each, and the title records its lists into many. These are few and used again.
struct Recorder {
    ctx: &'static VkContext,
    execute: unsafe extern "system" fn(VkCommandBuffer, u32, *const VkCommandBuffer),
    /// Held while a buffer is recorded: a pool belongs to one thread at a time.
    pool: Mutex<VkCommandPool>,
    free: Mutex<Vec<VkCommandBuffer>>,
}

/// A buffer in use, until the list that runs it has finished on the card and drops this.
pub struct Lease {
    from: Arc<Recorder>,
    cmd: VkCommandBuffer,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.from.free.lock().unwrap_or_else(|e| e.into_inner()).push(self.cmd);
    }
}

#[repr(C)]
struct Inheritance {
    kind: VkStructureType,
    next: *const c_void,
    render_pass: u64,
    subpass: u32,
    framebuffer: u64,
    occlusion: u32,
    query_flags: u32,
    statistics: u32,
}

const _: () = assert!(size_of::<Inheritance>() == 56 && std::mem::offset_of!(Inheritance, framebuffer) == 32);

impl Recorder {
    fn new(ctx: &'static VkContext) -> Result<Arc<Self>, VkError> {
        // SAFETY: a device command by its own signature.
        let execute = unsafe { load_device_fn(ctx.inst.get_device_proc_addr, ctx.device, c"vkCmdExecuteCommands") }
            .ok_or_else(|| VkError::Loader("missing vkCmdExecuteCommands".into()))?;
        let info = VkCommandPoolCreateInfo {
            sType: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
            pNext: null(),
            flags: VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
            queueFamilyIndex: ctx.graphics_queue().family(),
        };
        let mut pool = VK_NULL_HANDLE;
        // SAFETY: a live device; the pool lives as long as the process.
        VkError::check("vkCreateCommandPool", unsafe { (ctx.dev.create_command_pool)(ctx.device, &info, null(), &mut pool) })?;
        Ok(Arc::new(Self { ctx, execute, pool: Mutex::new(pool), free: Mutex::new(Vec::new()) }))
    }

    /// A buffer that is open for recording. `pool` is the locked pool.
    fn begin(self: &Arc<Self>, pool: VkCommandPool) -> Result<Lease, VkError> {
        let dev = &self.ctx.dev;
        let again = self.free.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let cmd = match again {
            Some(cmd) => cmd,
            None => {
                let info = VkCommandBufferAllocateInfo {
                    sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                    pNext: null(),
                    commandPool: pool,
                    level: VK_COMMAND_BUFFER_LEVEL_SECONDARY,
                    commandBufferCount: 1,
                };
                let mut cmd = 0;
                // SAFETY: our pool.
                VkError::check("vkAllocateCommandBuffers", unsafe { (dev.allocate_command_buffers)(self.ctx.device, &info, &mut cmd) })?;
                cmd
            }
        };
        let lease = Lease { from: Arc::clone(self), cmd };
        let inherit = Inheritance {
            kind: VK_STRUCTURE_TYPE_COMMAND_BUFFER_INHERITANCE_INFO,
            next: null(),
            render_pass: 0,
            subpass: 0,
            framebuffer: 0,
            occlusion: 0,
            query_flags: 0,
            statistics: 0,
        };
        let info = VkCommandBufferBeginInfo {
            sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            pNext: null(),
            // The title may hand in a closed list again while it is still queued.
            flags: VK_COMMAND_BUFFER_USAGE_SIMULTANEOUS_USE_BIT,
            pInheritanceInfo: (&raw const inherit).cast(),
        };
        // SAFETY: no list on the card runs the buffer any more, and beginning it empties it.
        unsafe {
            VkError::check("vkResetCommandBuffer", (dev.reset_command_buffer)(cmd, 0))?;
            VkError::check("vkBeginCommandBuffer", (dev.begin_command_buffer)(cmd, &info))?;
        }
        Ok(lease)
    }
}

/// Lets `work` record kernels into a buffer of ours that `cmd` then runs. `cmd` is the driver's, open, on the graphics queue
/// and outside a render pass. The lease has to live until `cmd` has finished on the card.
pub fn record(ctx: &'static VkContext, cmd: VkCommandBuffer, work: impl FnOnce(VkCommandBuffer) -> Result<(), String>) -> Result<Lease, String> {
    static RECORDER: OnceLock<Result<Arc<Recorder>, String>> = OnceLock::new();
    let recorder = RECORDER.get_or_init(|| Recorder::new(ctx).map_err(|e| e.to_string())).as_ref().map_err(Clone::clone)?;
    let pool = recorder.pool.lock().unwrap_or_else(|e| e.into_inner());
    let lease = recorder.begin(*pool).map_err(|e| e.to_string())?;
    let done = work(lease.cmd);
    // SAFETY: the buffer `begin` opened, run by an open primary outside a render pass.
    unsafe {
        VkError::check("vkEndCommandBuffer", (ctx.dev.end_command_buffer)(lease.cmd)).map_err(|e| e.to_string())?;
        done?;
        (recorder.execute)(cmd, 1, &lease.cmd);
    }
    Ok(lease)
}
