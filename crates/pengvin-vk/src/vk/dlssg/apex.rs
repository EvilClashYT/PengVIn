use super::*;
use pengvin_linux::imports::Imports;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::mem::offset_of;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{NonNull, null, null_mut};

pub mod cuda;

pub const LIBRARY: &str = "libanr.so";
pub const PROVIDER: &str = "anr-sdk-linux-x64-0.2.1/bin";
pub const SHA: &str = "0b74460cc98e29e84721970e5da0e8bf8e2348c57e615cf2976f1c798d7e62c1";

pub fn verify(image: &[u8]) -> bool {
    sha256(image) == SHA
}

pub fn has_models(dir: &Path) -> bool {
    [
        "path_table.json",
        "size_table.json",
        "adapters/pack.nrx",
        "bridge/pack.nrx",
        "kernels/pack.nrx",
        "kernels-portable/pack.nrx",
    ]
    .iter()
    .all(|name| dir.join(name).is_file())
        && [
            "fg-lite-3840x2160-coopmat-nvidia-blackwell",
            "fg-lite-any-coopmat-nvidia-blackwell",
            "fg-lite-any-coopmat",
            "fg-lite-any-cuda",
            "fg-lite-any-packed",
            "fg-lite-any-portable-amd-rdna4",
            "fg-lite-any-portable-linalg",
            "fg-lite-any-portable",
            "fg-lite-any-portable-xmx8",
            "fg-lite-any-portable-xmx",
        ]
            .iter()
            .all(|prefix| {
                ["srgb8", "pq10", "scrgb16"].iter().all(|color| {
                    dir.join(format!("programs/{prefix}-{color}/pack.nrx"))
                        .is_file()
                })
            })
        && ["cuda", "dp4a", "e4m3-khr", "e4m3-khr-k32", "linalg", "portable", "xmx", "xmx8"]
            .iter()
            .all(|path| {
                dir.join(format!("programs/sr-anr-sr-{path}-any/pack.nrx"))
                    .is_file()
                    && dir
                        .join(format!("programs/rr-anr-rr-{path}-any/pack.nrx"))
                        .is_file()
            })
}

const ANR_API_VERSION: u32 = 1 << 22;
const ANR_RESULT_SUCCESS: i32 = 0;

const ANR_FEATURE_SR: u32 = 1;
const ANR_FEATURE_RR: u32 = 2;
const ANR_FEATURE_FG: u32 = 3;

const ANR_BACKEND_VULKAN: u32 = 2;

const ANR_RESOURCE_NONE: u32 = 0;
const ANR_RESOURCE_VULKAN_IMAGE: u32 = 3;
const ANR_RESOURCE_VULKAN_BUFFER: u32 = 4;

const ANR_TRANSFER_AUTO: u32 = 0;
const ANR_TRANSFER_SRGB: u32 = 1;
const ANR_TRANSFER_PQ: u32 = 2;

const ANR_LOG_ERROR: u32 = 1;
const ANR_LOG_WARN: u32 = 2;
const ANR_LOG_INFO: u32 = 3;

pub const ANR_FLAG_IS_HDR: u32 = 1 << 0;
pub const ANR_FLAG_MV_LOW_RES: u32 = 1 << 1;
pub const ANR_FLAG_MV_JITTERED: u32 = 1 << 2;
pub const ANR_FLAG_DEPTH_INVERTED: u32 = 1 << 3;
pub const ANR_FLAG_DEPTH_INFINITE: u32 = 1 << 4;
pub const ANR_FLAG_AUTO_EXPOSURE: u32 = 1 << 6;
pub const ANR_FLAG_DYNAMIC_RES: u32 = 1 << 8;
pub const ANR_FLAG_DISABLE_AUTO_HUD: u32 = 1 << 11;
pub const ANR_FLAG_ROUGHNESS_PERCEPTUAL: u32 = 1 << 13;

pub const ANR_ROUGHNESS_PACKED: u32 = 1;
const ANR_MODEL_SIZE_LARGE: u32 = 1;

const ANR_VK_FLAG_COOPERATIVE_MATRIX_ENABLED: u32 = 1 << 0;
const ANR_VK_FLAG_FLOAT8_ENABLED: u32 = 1 << 2;
const ANR_VK_FLAG_CUDA_LAUNCH_ENABLED: u32 = 1 << 3;
const ANR_VK_FLAG_PUSH_DESCRIPTOR_ENABLED: u32 = 1 << 4;
const ANR_VK_FLAG_STORAGE_8BIT_ENABLED: u32 = 1 << 7;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AnrExtent2D {
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AnrOffset2D {
    pub x: u32,
    pub y: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AnrRect2D {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AnrFloat2 {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AnrFloat3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AnrFloat4x4 {
    pub m: [f32; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AnrResource {
    pub kind: u32,
    pub native_format: u32,
    pub native_handle: *mut c_void,
    pub native_handle_u64: u64,
    pub native_view_u64: u64,
    pub width: u32,
    pub height: u32,
    pub mip_level: u32,
    pub array_layer: u32,
    pub state_or_layout: u32,
    pub aspect_mask: u32,
    pub buffer_size: u64,
}

impl Default for AnrResource {
    fn default() -> Self {
        Self {
            kind: ANR_RESOURCE_NONE,
            native_format: 0,
            native_handle: null_mut(),
            native_handle_u64: 0,
            native_view_u64: 0,
            width: 0,
            height: 0,
            mip_level: 0,
            array_layer: 0,
            state_or_layout: 0,
            aspect_mask: 0,
            buffer_size: 0,
        }
    }
}

impl AnrResource {
    pub fn vk_image(
        image: VkImage,
        view: VkImageView,
        format: VkFormat,
        width: u32,
        height: u32,
        aspect_mask: u32,
        layout: VkImageLayout,
    ) -> Self {
        if image == 0 {
            return Self::default();
        }
        Self {
            kind: ANR_RESOURCE_VULKAN_IMAGE,
            native_format: format as u32,
            native_handle: null_mut(),
            native_handle_u64: image,
            native_view_u64: view,
            width,
            height,
            mip_level: 0,
            array_layer: 0,
            state_or_layout: layout as u32,
            aspect_mask,
            buffer_size: 0,
        }
    }

    pub fn vk_buffer(buffer: VkBuffer, size_bytes: u64) -> Self {
        if buffer == 0 {
            return Self::default();
        }
        Self {
            kind: ANR_RESOURCE_VULKAN_BUFFER,
            native_format: 0,
            native_handle: null_mut(),
            native_handle_u64: buffer,
            native_view_u64: 0,
            width: 0,
            height: 0,
            mip_level: 0,
            array_layer: 0,
            state_or_layout: 0,
            aspect_mask: 0,
            buffer_size: size_bytes,
        }
    }
}

type AnrLogCallback = unsafe extern "C" fn(u32, *const c_char, *mut c_void);

#[repr(C)]
struct AnrInitDesc {
    struct_size: u32,
    p_next: *const c_void,
    api_version: u32,
    backend: u32,
    app_id: u64,
    app_name: *const c_char,
    asset_dir: *const c_char,
    program_dir: *const c_char,
    kernel_dir: *const c_char,
    portable_kernel_dir: *const c_char,
    adapter_dir: *const c_char,
    fg_adapter_dir: *const c_char,
    path_table_path: *const c_char,
    size_table_path: *const c_char,
    log_level: u32,
    log_callback: Option<AnrLogCallback>,
    log_user_data: *mut c_void,
    d3d12_device: *mut c_void,
    vk_instance: *mut c_void,
    vk_physical_device: *mut c_void,
    vk_device: *mut c_void,
    vk_get_instance_proc_addr: *mut c_void,
    vk_get_device_proc_addr: *mut c_void,
    vk_instance_extensions: *const *const c_char,
    vk_instance_extension_count: u32,
    vk_device_extensions: *const *const c_char,
    vk_device_extension_count: u32,
    vk_flags: u32,
    flags: u32,
}

#[repr(C)]
struct AnrFeatureCaps {
    struct_size: u32,
    p_next: *mut c_void,
    feature: u32,
    supported: u32,
    max_generated_frames: u32,
    hw_flip_metering_supported: u32,
    hw_flip_metering_backend: u32,
    min_scale: f32,
    max_scale: f32,
    gpu_vendor_id: u32,
    gpu_device_id: u32,
    gpu_name: [c_char; 128],
    gpu_architecture: [c_char; 64],
    selected_path: [c_char; 64],
    reason: [c_char; 256],
}

impl Default for AnrFeatureCaps {
    fn default() -> Self {
        Self {
            struct_size: size_of::<Self>() as u32,
            p_next: null_mut(),
            feature: 0,
            supported: 0,
            max_generated_frames: 0,
            hw_flip_metering_supported: 0,
            hw_flip_metering_backend: 0,
            min_scale: 0.0,
            max_scale: 0.0,
            gpu_vendor_id: 0,
            gpu_device_id: 0,
            gpu_name: [0; 128],
            gpu_architecture: [0; 64],
            selected_path: [0; 64],
            reason: [0; 256],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AnrSrCreateParams {
    default_near_plane: f32,
    default_far_plane: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AnrFgCreateParams {
    backbuffer_format: u32,
    transfer: u32,
    nits_per_unit: f32,
    max_generated_frames: u32,
    disable_scene_cut: u32,
    cut_turn_degrees: f32,
    enable_hudless_check: u32,
    model_size_hint: u32,
}

#[repr(C)]
struct AnrCreateFeatureDesc {
    struct_size: u32,
    p_next: *const c_void,
    feature: u32,
    command_list: *mut c_void,
    render_size: AnrExtent2D,
    output_size: AnrExtent2D,
    quality_mode: u32,
    flags: u32,
    model: *const c_char,
    program_path: *const c_char,
    execution_path: *const c_char,
    sr: AnrSrCreateParams,
    fg: AnrFgCreateParams,
}

#[repr(C)]
struct AnrFeatureInfo {
    struct_size: u32,
    p_next: *mut c_void,
    feature: u32,
    render_size: AnrExtent2D,
    output_size: AnrExtent2D,
    vram_bytes: u64,
    evaluate_count: u64,
    recent_gpu_ms: f64,
    using_native_bridge: u32,
    model_name: [c_char; 64],
    path_name: [c_char; 64],
    precision: [c_char; 16],
}

impl Default for AnrFeatureInfo {
    fn default() -> Self {
        Self {
            struct_size: size_of::<Self>() as u32,
            p_next: null_mut(),
            feature: 0,
            render_size: AnrExtent2D::default(),
            output_size: AnrExtent2D::default(),
            vram_bytes: 0,
            evaluate_count: 0,
            recent_gpu_ms: 0.0,
            using_native_bridge: 0,
            model_name: [0; 64],
            path_name: [0; 64],
            precision: [0; 16],
        }
    }
}

#[repr(C)]
pub struct AnrSrEvalDesc {
    pub struct_size: u32,
    pub p_next: *const c_void,
    pub color: AnrResource,
    pub depth: AnrResource,
    pub motion_vectors: AnrResource,
    pub output: AnrResource,
    pub exposure: AnrResource,
    pub reactive_mask: AnrResource,
    pub transparency_mask: AnrResource,
    pub color_offset: AnrOffset2D,
    pub depth_offset: AnrOffset2D,
    pub motion_offset: AnrOffset2D,
    pub output_offset: AnrOffset2D,
    pub render_subrect: AnrExtent2D,
    pub jitter_offset: AnrFloat2,
    pub motion_scale: AnrFloat2,
    pub pre_exposure: f32,
    pub exposure_scale: f32,
    pub camera_near: f32,
    pub camera_far: f32,
    pub has_view_to_clip: u32,
    pub view_to_clip: AnrFloat4x4,
    pub reset: u32,
    pub has_flags_override: u32,
    pub flags_override: u32,
}

impl Default for AnrSrEvalDesc {
    fn default() -> Self {
        Self {
            struct_size: size_of::<Self>() as u32,
            p_next: null(),
            color: AnrResource::default(),
            depth: AnrResource::default(),
            motion_vectors: AnrResource::default(),
            output: AnrResource::default(),
            exposure: AnrResource::default(),
            reactive_mask: AnrResource::default(),
            transparency_mask: AnrResource::default(),
            color_offset: AnrOffset2D::default(),
            depth_offset: AnrOffset2D::default(),
            motion_offset: AnrOffset2D::default(),
            output_offset: AnrOffset2D::default(),
            render_subrect: AnrExtent2D::default(),
            jitter_offset: AnrFloat2::default(),
            motion_scale: AnrFloat2 { x: 1.0, y: 1.0 },
            pre_exposure: 1.0,
            exposure_scale: 1.0,
            camera_near: 0.0,
            camera_far: 0.0,
            has_view_to_clip: 0,
            view_to_clip: AnrFloat4x4::default(),
            reset: 0,
            has_flags_override: 0,
            flags_override: 0,
        }
    }
}

#[repr(C)]
pub struct AnrRrEvalDesc {
    pub struct_size: u32,
    pub p_next: *const c_void,
    pub base: AnrSrEvalDesc,
    pub diffuse_albedo: AnrResource,
    pub specular_albedo: AnrResource,
    pub normals: AnrResource,
    pub roughness: AnrResource,
    pub specular_hit_distance: AnrResource,
    pub specular_motion_vectors: AnrResource,
    pub diffuse_albedo_offset: AnrOffset2D,
    pub specular_albedo_offset: AnrOffset2D,
    pub normals_offset: AnrOffset2D,
    pub roughness_offset: AnrOffset2D,
    pub hit_distance_offset: AnrOffset2D,
    pub roughness_mode: u32,
    pub has_world_to_view: u32,
    pub world_to_view: AnrFloat4x4,
    pub has_view_to_clip: u32,
    pub view_to_clip: AnrFloat4x4,
}

impl Default for AnrRrEvalDesc {
    fn default() -> Self {
        Self {
            struct_size: size_of::<Self>() as u32,
            p_next: null(),
            base: AnrSrEvalDesc::default(),
            diffuse_albedo: AnrResource::default(),
            specular_albedo: AnrResource::default(),
            normals: AnrResource::default(),
            roughness: AnrResource::default(),
            specular_hit_distance: AnrResource::default(),
            specular_motion_vectors: AnrResource::default(),
            diffuse_albedo_offset: AnrOffset2D::default(),
            specular_albedo_offset: AnrOffset2D::default(),
            normals_offset: AnrOffset2D::default(),
            roughness_offset: AnrOffset2D::default(),
            hit_distance_offset: AnrOffset2D::default(),
            roughness_mode: ANR_ROUGHNESS_PACKED,
            has_world_to_view: 0,
            world_to_view: AnrFloat4x4::default(),
            has_view_to_clip: 0,
            view_to_clip: AnrFloat4x4::default(),
        }
    }
}

#[repr(C)]
struct AnrFgEvalDesc {
    struct_size: u32,
    p_next: *const c_void,
    backbuffer: AnrResource,
    depth: AnrResource,
    motion_vectors: AnrResource,
    output_interpolated: AnrResource,
    hudless: AnrResource,
    ui: AnrResource,
    output_real: AnrResource,
    output_disable_interpolation: AnrResource,
    backbuffer_offset: AnrOffset2D,
    hudless_offset: AnrOffset2D,
    depth_rect: AnrRect2D,
    motion_rect: AnrRect2D,
    multi_frame_count: u32,
    multi_frame_index: u32,
    interpolation_t: f32,
    frame_id: u64,
    motion_scale: AnrFloat2,
    jitter_offset: AnrFloat2,
    camera_near: f32,
    camera_far: f32,
    transfer: u32,
    is_hdr: u32,
    depth_inverted: u32,
    depth_infinite: u32,
    motion_jittered: u32,
    invert_x_axis: u32,
    invert_y_axis: u32,
    reset: u32,
    use_backbuffer_hud: u32,
    has_clip_matrices: u32,
    clip_to_prev_clip: AnrFloat4x4,
    prev_clip_to_clip: AnrFloat4x4,
    has_camera_basis: u32,
    camera_right: AnrFloat3,
    camera_up: AnrFloat3,
    camera_forward: AnrFloat3,
    out_interpolation_disabled: *mut u32,
}

impl Default for AnrFgEvalDesc {
    fn default() -> Self {
        Self {
            struct_size: size_of::<Self>() as u32,
            p_next: null(),
            backbuffer: AnrResource::default(),
            depth: AnrResource::default(),
            motion_vectors: AnrResource::default(),
            output_interpolated: AnrResource::default(),
            hudless: AnrResource::default(),
            ui: AnrResource::default(),
            output_real: AnrResource::default(),
            output_disable_interpolation: AnrResource::default(),
            backbuffer_offset: AnrOffset2D::default(),
            hudless_offset: AnrOffset2D::default(),
            depth_rect: AnrRect2D::default(),
            motion_rect: AnrRect2D::default(),
            multi_frame_count: 1,
            multi_frame_index: 1,
            interpolation_t: 0.0,
            frame_id: 0,
            motion_scale: AnrFloat2 { x: 1.0, y: 1.0 },
            jitter_offset: AnrFloat2::default(),
            camera_near: 0.1,
            camera_far: 1000.0,
            transfer: ANR_TRANSFER_AUTO,
            is_hdr: 0,
            depth_inverted: 0,
            depth_infinite: 0,
            motion_jittered: 0,
            invert_x_axis: 0,
            invert_y_axis: 0,
            reset: 0,
            use_backbuffer_hud: 0,
            has_clip_matrices: 0,
            clip_to_prev_clip: AnrFloat4x4::default(),
            prev_clip_to_clip: AnrFloat4x4::default(),
            has_camera_basis: 0,
            camera_right: AnrFloat3::default(),
            camera_up: AnrFloat3::default(),
            camera_forward: AnrFloat3::default(),
            out_interpolation_disabled: null_mut(),
        }
    }
}

type FnGetApiVersion = unsafe extern "C" fn() -> u32;
type FnResultString = unsafe extern "C" fn(i32) -> *const c_char;
type FnGetLastError = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type FnInit = unsafe extern "C" fn(*const AnrInitDesc, *mut *mut c_void) -> i32;
type FnShutdown = unsafe extern "C" fn(*mut c_void) -> i32;
type FnQueryCapabilities = unsafe extern "C" fn(*mut c_void, u32, *mut AnrFeatureCaps) -> i32;
type FnCreateFeature =
    unsafe extern "C" fn(*mut c_void, *const AnrCreateFeatureDesc, *mut *mut c_void) -> i32;
type FnDestroyFeature = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
type FnGetFeatureInfo =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut AnrFeatureInfo) -> i32;
type FnEvaluateSr =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const AnrSrEvalDesc) -> i32;
type FnEvaluateRr =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const AnrRrEvalDesc) -> i32;
type FnEvaluateFg =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const AnrFgEvalDesc) -> i32;
type FnGetInterface = unsafe extern "C" fn(u32, *mut AnrInterface) -> i32;

#[repr(C)]
struct AnrInterface {
    struct_size: u32,
    api_version: u32,
    get_api_version: Option<FnGetApiVersion>,
    result_string: Option<FnResultString>,
    get_last_error: Option<FnGetLastError>,
    get_required_vulkan_extensions: *const c_void,
    init: Option<FnInit>,
    shutdown: Option<FnShutdown>,
    query_capabilities: Option<FnQueryCapabilities>,
    get_optimal_settings: *const c_void,
    create_feature: Option<FnCreateFeature>,
    destroy_feature: Option<FnDestroyFeature>,
    get_feature_info: Option<FnGetFeatureInfo>,
    evaluate_sr: Option<FnEvaluateSr>,
    evaluate_rr: Option<FnEvaluateRr>,
    evaluate_fg: Option<FnEvaluateFg>,
    evaluate: *const c_void,
    pacer_and_presenter: [*const c_void; 15],
}

const _: () = {
    assert!(size_of::<AnrResource>() == 64);
    assert!(size_of::<AnrInitDesc>() == 216);
    assert!(offset_of!(AnrInitDesc, vk_instance) == 136);
    assert!(offset_of!(AnrInitDesc, vk_flags) == 204);
    assert!(offset_of!(AnrInitDesc, flags) == 208);
    assert!(size_of::<AnrFeatureCaps>() == 568);
    assert!(offset_of!(AnrFeatureCaps, max_generated_frames) == 24);
    assert!(offset_of!(AnrFeatureCaps, selected_path) == 244);
    assert!(offset_of!(AnrFeatureCaps, reason) == 308);
    assert!(size_of::<AnrCreateFeatureDesc>() == 120);
    assert!(offset_of!(AnrCreateFeatureDesc, sr) == 80);
    assert!(offset_of!(AnrCreateFeatureDesc, fg) == 88);
    assert!(size_of::<AnrFeatureInfo>() == 216);
    assert!(offset_of!(AnrFeatureInfo, model_name) == 68);
    assert!(offset_of!(AnrFeatureInfo, path_name) == 132);
    assert!(size_of::<AnrSrEvalDesc>() == 616);
    assert!(offset_of!(AnrSrEvalDesc, color) == 16);
    assert!(offset_of!(AnrSrEvalDesc, jitter_offset) == 504);
    assert!(offset_of!(AnrSrEvalDesc, reset) == 604);
    assert!(offset_of!(AnrSrEvalDesc, flags_override) == 612);
    assert!(size_of::<AnrRrEvalDesc>() == 1200);
    assert!(offset_of!(AnrRrEvalDesc, base) == 16);
    assert!(offset_of!(AnrRrEvalDesc, diffuse_albedo) == 632);
    assert!(offset_of!(AnrRrEvalDesc, normals) == 760);
    assert!(offset_of!(AnrRrEvalDesc, specular_hit_distance) == 888);
    assert!(offset_of!(AnrRrEvalDesc, roughness_mode) == 1056);
    assert!(offset_of!(AnrRrEvalDesc, has_world_to_view) == 1060);
    assert!(offset_of!(AnrRrEvalDesc, view_to_clip) == 1132);
    assert!(size_of::<AnrFgEvalDesc>() == 840);
    assert!(offset_of!(AnrFgEvalDesc, backbuffer) == 16);
    assert!(offset_of!(AnrFgEvalDesc, multi_frame_count) == 576);
    assert!(offset_of!(AnrFgEvalDesc, motion_scale) == 600);
    assert!(offset_of!(AnrFgEvalDesc, has_clip_matrices) == 660);
    assert!(offset_of!(AnrFgEvalDesc, out_interpolation_disabled) == 832);
    assert!(size_of::<AnrInterface>() == 248);
    assert!(offset_of!(AnrInterface, init) == 40);
    assert!(offset_of!(AnrInterface, get_feature_info) == 88);
    assert!(offset_of!(AnrInterface, evaluate_sr) == 96);
    assert!(offset_of!(AnrInterface, evaluate_rr) == 104);
    assert!(offset_of!(AnrInterface, evaluate_fg) == 112);
};

struct Library(NonNull<c_void>);

// SAFETY: Dynamic library handle is process-wide and kept alive for the lifetime of `API`.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    fn open(path: &Path) -> Result<Self, String> {
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| "Apex NR: invalid library path".to_owned())?;
        // SAFETY: `c_path` is NUL-terminated and points to the verified `libanr.so`.
        NonNull::new(unsafe { libc::dlopen(c_path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) })
            .map(Self)
            .ok_or_else(|| format!("Apex NR: failed to load {}: {}", path.display(), dl_error()))
    }

    fn symbol(&self, name: &CStr) -> Result<NonNull<c_void>, String> {
        // SAFETY: `self.0` is an open dlopen handle and `name` is NUL-terminated.
        NonNull::new(unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) }).ok_or_else(|| {
            format!(
                "Apex NR: missing {}: {}",
                name.to_string_lossy(),
                dl_error()
            )
        })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by `dlopen` and is owned exclusively by `Library`.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

fn dl_error() -> String {
    // SAFETY: `dlerror` returns null or a thread-local NUL-terminated string.
    let err = unsafe { libc::dlerror() };
    if err.is_null() {
        "unknown dynamic loader error".to_owned()
    } else {
        unsafe { CStr::from_ptr(err) }
            .to_string_lossy()
            .into_owned()
    }
}

struct Api {
    _lib: Library,
    asset_dir: CString,
    result_string: FnResultString,
    get_last_error: FnGetLastError,
    init: FnInit,
    _shutdown: FnShutdown,
    query_capabilities: FnQueryCapabilities,
    create_feature: FnCreateFeature,
    destroy_feature: FnDestroyFeature,
    get_feature_info: FnGetFeatureInfo,
    evaluate_sr: FnEvaluateSr,
    evaluate_rr: FnEvaluateRr,
    evaluate_fg: FnEvaluateFg,
}

struct Shared {
    ctx: *mut c_void,
    fg_supported: bool,
    fg_max_generated: u32,
    sr_supported: bool,
    sr_path: String,
    sr_reason: String,
    rr_supported: bool,
    rr_path: String,
    rr_reason: String,
}

// SAFETY: AnrContext is shared across graphics/upscaler calls synchronized by callers.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

static FAILED: AtomicBool = AtomicBool::new(false);
static API: OnceLock<Api> = OnceLock::new();
static SHARED: OnceLock<Result<Shared, String>> = OnceLock::new();

/// Apex NR takes a released generator down in a later call, five seconds on: it frees the generator's buffers and reads
/// them again right after. That is some 10,000 blocks, 1 MB together. A new generator in the same call frees up to a
/// gigabyte of its own, so only the last blocks wait for the end of the call.
#[derive(Default)]
struct Freed {
    blocks: VecDeque<*mut c_void>,
    bytes: usize,
}

impl Freed {
    const BLOCKS: usize = 1 << 18;
    const BYTES: usize = 64 << 20;

    fn push(&mut self, memory: *mut c_void) {
        // SAFETY: `memory` is an allocation until `pop` frees it.
        self.bytes += unsafe { libc::malloc_usable_size(memory) };
        self.blocks.push_back(memory);
        while self.blocks.len() > Self::BLOCKS || self.bytes > Self::BYTES {
            self.pop();
        }
    }

    fn pop(&mut self) -> bool {
        let Some(memory) = self.blocks.pop_front() else {
            return false;
        };
        // SAFETY: Apex NR gave this allocation up in `free`, which kept it from being freed then.
        unsafe {
            self.bytes = self.bytes.saturating_sub(libc::malloc_usable_size(memory));
            libc::free(memory);
        }
        true
    }
}

impl Drop for Freed {
    fn drop(&mut self) {
        while self.pop() {}
    }
}

thread_local! {
    static FREED: RefCell<Option<Freed>> = const { RefCell::new(None) };
}

struct Held;

impl Held {
    fn new() -> Self {
        FREED.replace(Some(Freed::default()));
        Self
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        FREED.take();
    }
}

/// Apex NR's `free`.
unsafe extern "C" fn free(memory: *mut c_void) {
    if memory.is_null() {
        return;
    }
    let held = FREED.try_with(|freed| {
        freed
            .try_borrow_mut()
            .is_ok_and(|mut freed| freed.as_mut().map(|freed| freed.push(memory)).is_some())
    });
    if held != Ok(true) {
        // SAFETY: the caller frees an allocation of its own.
        unsafe { libc::free(memory) };
    }
}

static RELEASED: AtomicBool = AtomicBool::new(false);

struct Call {
    _held: Option<Held>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

// Serialize ANR native calls: creation, evaluation, and destruction share an AnrContext.
fn anr_lock() -> Call {
    static ANR: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let lock = ANR.lock().unwrap_or_else(|e| e.into_inner());
    Call {
        _held: RELEASED.load(Ordering::Relaxed).then(Held::new),
        _lock: lock,
    }
}

/// # Safety
/// `handle` is a feature of `anr_ctx` that no recorded or running work uses, and is not used again.
unsafe fn release(api: &Api, anr_ctx: *mut c_void, handle: *mut c_void) -> i32 {
    RELEASED.store(true, Ordering::Relaxed);
    let _lock = anr_lock();
    // SAFETY: as above; the lock keeps other calls out.
    unsafe { (api.destroy_feature)(anr_ctx, handle) }
}

struct FeatureGuard {
    api: &'static Api,
    anr_ctx: *mut c_void,
    handle: *mut c_void,
    kind: &'static str,
}

impl FeatureGuard {
    fn into_raw(mut self) -> *mut c_void {
        std::mem::replace(&mut self.handle, null_mut())
    }
}

impl Drop for FeatureGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let code = unsafe { release(self.api, self.anr_ctx, self.handle) };
            tracing::info!(code, kind = self.kind, "Apex NR feature released after failed setup");
        }
    }
}

/// Points the library's `free` and `dlsym` at ours, before anything in it runs.
fn redirect_imports(lib: &Library) -> Result<(), String> {
    // SAFETY: `lib` is an open handle from `dlopen` and stays loaded for this call.
    let imports = unsafe { Imports::of_handle(lib.0.as_ptr()) }
        .ok_or("Apex NR: its library is not among the loaded ones")?;
    let free: unsafe extern "C" fn(*mut c_void) = free;
    let dlsym: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void = anr_dlsym;
    for (name, ours) in [(c"free", free as usize), (c"dlsym", dlsym as usize)] {
        let slots = imports.slots(name);
        if slots.is_empty() {
            return Err(format!("Apex NR: its library does not call {name:?} the way PengVIn knows"));
        }
        // SAFETY: the slots are the library's own of `name`, and ours has the same signature.
        unsafe { imports.point(&slots, ours) }
            .map_err(|error| format!("Apex NR: can't redirect its {name:?}: {error}"))?;
    }
    Ok(())
}

pub fn device_supported(ctx: &VkContext) -> bool {
    ctx.vulkan_memory_model && ctx.subgroups.control
}

pub fn installed() -> bool {
    API.get().is_some()
}

pub fn available() -> bool {
    API.get().is_some() && !FAILED.load(Ordering::Acquire)
}

pub fn sr_available() -> bool {
    API.get().is_some()
        && VkContext::global().map_or(true, device_supported)
        && SHARED
            .get()
            .is_none_or(|res| res.as_ref().is_ok_and(|s| s.sr_supported))
}

pub fn rr_available() -> bool {
    API.get().is_some()
        && VkContext::global().map_or(true, device_supported)
        && SHARED
            .get()
            .is_none_or(|res| res.as_ref().is_ok_and(|s| s.rr_supported))
}

pub(super) fn failed(why: &str) {
    turn_off(&FAILED, "Apex NR", why);
}

fn c_buf_str(buf: &[c_char]) -> String {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..len].iter().map(|&b| b as u8).collect();
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

unsafe extern "C" fn anr_log(level: u32, message: *const c_char, _user_data: *mut c_void) {
    if message.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    match level {
        ANR_LOG_ERROR => tracing::error!(target: "anr", "{text}"),
        ANR_LOG_WARN => tracing::warn!(target: "anr", "{text}"),
        ANR_LOG_INFO => tracing::info!(target: "anr", "{text}"),
        _ => tracing::debug!(target: "anr", "{text}"),
    }
}

fn anr_error(api: &Api, ctx: *mut c_void, code: i32) -> String {
    let result_name = unsafe { (api.result_string)(code) };
    let result_name = if result_name.is_null() {
        format!("{code}")
    } else {
        unsafe { CStr::from_ptr(result_name) }
            .to_string_lossy()
            .into_owned()
    };
    let detail = if ctx.is_null() {
        null()
    } else {
        unsafe { (api.get_last_error)(ctx) }
    };
    if detail.is_null() {
        return format!("{result_name} ({code})");
    }
    let detail = unsafe { CStr::from_ptr(detail) }.to_string_lossy();
    let detail = detail.trim();
    if detail.is_empty() {
        format!("{result_name} ({code})")
    } else {
        format!("{result_name} ({code}): {detail}")
    }
}

pub fn install(dir: &Path) -> Result<(), String> {
    if API.get().is_some() {
        return Ok(());
    }
    // Serialize installation through API publication so concurrent callers cannot race on GOT patching.
    static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _install_guard = INSTALL.lock().unwrap_or_else(|e| e.into_inner());
    if API.get().is_some() {
        return Ok(());
    }
    if !has_models(dir) {
        return Err(format!(
            "Apex NR 0.2.1 models missing from {}",
            dir.display()
        ));
    }
    let lib_path = dir.join(LIBRARY);
    let image = std::fs::read(&lib_path)
        .map_err(|e| format!("Apex NR: failed to read {}: {e}", lib_path.display()))?;
    if !verify(&image) {
        return Err(format!(
            "Apex NR: {} checksum mismatch",
            lib_path.display()
        ));
    }
    let lib = Library::open(&lib_path)?;
    redirect_imports(&lib)?;
    let get_iface = lib.symbol(c"anrGetInterface")?;
    let get_iface: FnGetInterface = unsafe { std::mem::transmute(get_iface.as_ptr()) };
    let mut iface = AnrInterface {
        struct_size: size_of::<AnrInterface>() as u32,
        api_version: ANR_API_VERSION,
        get_api_version: None,
        result_string: None,
        get_last_error: None,
        get_required_vulkan_extensions: null(),
        init: None,
        shutdown: None,
        query_capabilities: None,
        get_optimal_settings: null(),
        create_feature: None,
        destroy_feature: None,
        get_feature_info: None,
        evaluate_sr: None,
        evaluate_rr: None,
        evaluate_fg: None,
        evaluate: null(),
        pacer_and_presenter: [null(); 15],
    };
    let code = unsafe { get_iface(ANR_API_VERSION, &mut iface) };
    if code != ANR_RESULT_SUCCESS {
        return Err(format!("Apex NR: anrGetInterface failed ({code})"));
    }
    let asset_dir = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| "Apex NR: invalid asset directory path".to_owned())?;
    let api = Api {
        _lib: lib,
        asset_dir,
        result_string: iface
            .result_string
            .ok_or("Apex NR: missing anrResultString")?,
        get_last_error: iface
            .get_last_error
            .ok_or("Apex NR: missing anrGetLastError")?,
        init: iface.init.ok_or("Apex NR: missing anrInit")?,
        _shutdown: iface.shutdown.ok_or("Apex NR: missing anrShutdown")?,
        query_capabilities: iface
            .query_capabilities
            .ok_or("Apex NR: missing anrQueryCapabilities")?,
        create_feature: iface
            .create_feature
            .ok_or("Apex NR: missing anrCreateFeature")?,
        destroy_feature: iface
            .destroy_feature
            .ok_or("Apex NR: missing anrDestroyFeature")?,
        get_feature_info: iface
            .get_feature_info
            .ok_or("Apex NR: missing anrGetFeatureInfo")?,
        evaluate_sr: iface
            .evaluate_sr
            .ok_or("Apex NR: missing anrEvaluateSr")?,
        evaluate_rr: iface
            .evaluate_rr
            .ok_or("Apex NR: missing anrEvaluateRr")?,
        evaluate_fg: iface
            .evaluate_fg
            .ok_or("Apex NR: missing anrEvaluateFg")?,
    };
    let _ = API.set(api);
    Ok(())
}

struct VkHost {
    instance: VkInstance,
    physical_device: VkPhysicalDevice,
    device: VkDevice,
    gipa: PFN_vkGetInstanceProcAddr,
    gdpa: PFN_vkGetDeviceProcAddr,
    allocate_memory: PFN_vkAllocateMemory,
    free_memory: PFN_vkFreeMemory,
    device_wait_idle: PFN_vkDeviceWaitIdle,
    queue_wait_idle: PFN_vkQueueWaitIdle,
    enumerate_device_extensions: PFN_vkEnumerateDeviceExtensionProperties,
    memory_properties: PFN_vkGetPhysicalDeviceMemoryProperties,
    memory_properties2: PFN_vkGetPhysicalDeviceMemoryProperties2,
    protected_memory_types: u32,
    fp8_emulated: bool,
}

static VK_HOST: OnceLock<VkHost> = OnceLock::new();

#[repr(C)]
struct VkNextHeader {
    s_type: VkStructureType,
    p_next: *const c_void,
}

const VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO: VkStructureType = 1_000_127_001;
const VK_STRUCTURE_TYPE_MEMORY_PRIORITY_ALLOCATE_INFO_EXT: VkStructureType = 1_000_238_001;
const VK_MEMORY_PROPERTY_PROTECTED: VkFlags = 0x0000_0020;

/// # Safety
/// `next` must be null or point to a valid Vulkan `pNext` chain.
unsafe fn has_import_memory(mut next: *const c_void) -> bool {
    while let Some(header) = unsafe { next.cast::<VkNextHeader>().as_ref() } {
        if matches!(
            header.s_type,
            1_000_057_000 // VK_STRUCTURE_TYPE_IMPORT_MEMORY_WIN32_HANDLE_INFO_NV
            | 1_000_073_000 // VK_STRUCTURE_TYPE_IMPORT_MEMORY_WIN32_HANDLE_INFO_KHR
            | 1_000_074_000 // VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR
            | 1_000_129_003 // VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID
            | 1_000_178_000 // VK_STRUCTURE_TYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT
            | 1_000_311_005 // VK_STRUCTURE_TYPE_IMPORT_METAL_BUFFER_INFO_EXT
            | 1_000_364_000 // VK_STRUCTURE_TYPE_IMPORT_MEMORY_ZIRCON_HANDLE_INFO_FUCHSIA
            | 1_000_366_001 // VK_STRUCTURE_TYPE_IMPORT_MEMORY_BUFFER_COLLECTION_FUCHSIA
            | 1_000_452_003 // VK_STRUCTURE_TYPE_IMPORT_NATIVE_BUFFER_INFO_OHOS
            | 1_000_529_002 // VK_STRUCTURE_TYPE_IMPORT_SCREEN_BUFFER_INFO_QNX
            | 1_000_602_000 // VK_STRUCTURE_TYPE_IMPORT_MEMORY_METAL_HANDLE_INFO_EXT
        ) {
            return true;
        }
        next = header.p_next;
    }
    false
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkMemoryDedicatedAllocateInfo {
    s_type: VkStructureType,
    p_next: *const c_void,
    image: VkImage,
    buffer: VkBuffer,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkMemoryPriorityAllocateInfoExt {
    s_type: VkStructureType,
    p_next: *const c_void,
    priority: f32,
}

#[derive(Clone, Copy)]
enum PrefixNode {
    Dedicated(VkMemoryDedicatedAllocateInfo),
    Priority(VkMemoryPriorityAllocateInfoExt),
}

/// # Safety
/// `next` must be null or point to a valid Vulkan `pNext` chain.
unsafe fn has_allocate_flags(mut next: *const c_void) -> bool {
    while let Some(header) = unsafe { next.cast::<VkNextHeader>().as_ref() } {
        if header.s_type == VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO {
            return true;
        }
        next = header.p_next;
    }
    false
}

unsafe extern "system" fn anr_allocate_memory(
    device: VkDevice,
    info: *const VkMemoryAllocateInfo,
    alloc: *const c_void,
    out: *mut VkDeviceMemory,
) -> VkResult {
    let Some(host) = VK_HOST.get() else {
        return VK_ERROR_INITIALIZATION_FAILED;
    };
    if info.is_null() || out.is_null() {
        return unsafe { (host.allocate_memory)(device, info, alloc, out) };
    }
    let asked = unsafe { &*info };
    let mut zeroed_flags = VkMemoryAllocateFlagsInfo {
        sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO,
        pNext: asked.pNext,
        flags: VK_MEMORY_ALLOCATE_ZERO_INITIALIZE_BIT_EXT,
        deviceMask: 0,
    };
    // Stack storage for up to two known prefix structs (dedicated + priority) ahead of
    // VkMemoryAllocateFlagsInfo so caller-owned const structs are never mutated.
    let mut prefix: [Option<PrefixNode>; 2] = [None, None];
    let is_protected = asked.memoryTypeIndex >= 32
        || (host.protected_memory_types >> asked.memoryTypeIndex) & 1 != 0;
    let p_next = if pengvin_win32::vk_thunk::ZEROES_MEMORY.load(Ordering::Relaxed)
        && device == host.device
        && !is_protected
        && !unsafe { has_import_memory(asked.pNext) }
    {
        if !unsafe { has_allocate_flags(asked.pNext) } {
            (&raw const zeroed_flags).cast()
        } else {
            let mut cur = asked.pNext;
            let mut count = 0usize;
            let mut found = false;
            while let Some(header) = unsafe { cur.cast::<VkNextHeader>().as_ref() } {
                if header.s_type == VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO {
                    let existing = unsafe { &*cur.cast::<VkMemoryAllocateFlagsInfo>() };
                    zeroed_flags.pNext = existing.pNext;
                    zeroed_flags.flags = existing.flags | VK_MEMORY_ALLOCATE_ZERO_INITIALIZE_BIT_EXT;
                    zeroed_flags.deviceMask = existing.deviceMask;
                    found = true;
                    break;
                }
                if count == prefix.len() {
                    break;
                }
                match header.s_type {
                    VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO => {
                        prefix[count] = Some(PrefixNode::Dedicated(unsafe {
                            *cur.cast::<VkMemoryDedicatedAllocateInfo>()
                        }));
                    }
                    VK_STRUCTURE_TYPE_MEMORY_PRIORITY_ALLOCATE_INFO_EXT => {
                        prefix[count] = Some(PrefixNode::Priority(unsafe {
                            *cur.cast::<VkMemoryPriorityAllocateInfoExt>()
                        }));
                    }
                    _ => break,
                }
                count += 1;
                cur = header.p_next;
            }
            if found {
                let mut head: *const c_void = (&raw const zeroed_flags).cast();
                for slot in prefix[..count].iter_mut().rev() {
                    head = match slot.as_mut() {
                        Some(PrefixNode::Dedicated(node)) => {
                            node.p_next = head;
                            (&raw const *node).cast()
                        }
                        Some(PrefixNode::Priority(node)) => {
                            node.p_next = head;
                            (&raw const *node).cast()
                        }
                        None => head,
                    };
                }
                head
            } else {
                asked.pNext
            }
        }
    } else {
        asked.pNext
    };
    let ci = VkMemoryAllocateInfo {
        sType: asked.sType,
        pNext: p_next,
        allocationSize: asked.allocationSize,
        memoryTypeIndex: asked.memoryTypeIndex,
    };
    let result = unsafe { (host.allocate_memory)(device, &raw const ci, alloc, out) };
    if result == VK_SUCCESS
        && device == host.device
        && let Some(hooks) = pengvin_win32::vk_thunk::MEMORY_HOOKS.get()
    {
        (hooks.allocated)(device, unsafe { *out }, asked.allocationSize);
    }
    result
}

unsafe extern "system" fn anr_free_memory(
    device: VkDevice,
    memory: VkDeviceMemory,
    alloc: *const c_void,
) {
    let Some(host) = VK_HOST.get() else {
        return;
    };
    if memory != VK_NULL_HANDLE
        && device == host.device
        && let Some(hooks) = pengvin_win32::vk_thunk::MEMORY_HOOKS.get()
    {
        (hooks.freeing)(device, memory);
    }
    unsafe { (host.free_memory)(device, memory, alloc) };
}

unsafe extern "system" fn anr_device_wait_idle(device: VkDevice) -> VkResult {
    if let Some(result) = pengvin_win32::vk_thunk::SWAPCHAIN_HOOKS
        .get()
        .and_then(|hooks| (hooks.wait_device)(device))
    {
        return result;
    }
    let Some(host) = VK_HOST.get() else {
        return VK_ERROR_INITIALIZATION_FAILED;
    };
    unsafe { (host.device_wait_idle)(device) }
}

unsafe extern "system" fn anr_queue_wait_idle(queue: VkQueue) -> VkResult {
    if let Some(result) = pengvin_win32::vk_thunk::SWAPCHAIN_HOOKS
        .get()
        .and_then(|hooks| (hooks.wait_idle)(queue))
    {
        return result;
    }
    let Some(host) = VK_HOST.get() else {
        return VK_ERROR_INITIALIZATION_FAILED;
    };
    unsafe { (host.queue_wait_idle)(queue) }
}

unsafe extern "system" fn anr_memory_properties(
    phys: VkPhysicalDevice,
    props: *mut VkPhysicalDeviceMemoryProperties,
) {
    if let Some(host) = VK_HOST.get() {
        unsafe {
            (host.memory_properties)(phys, props);
            pengvin_win32::vk_thunk::prefer_device_local_host_memory_in(props.cast());
        }
    }
}

unsafe extern "system" fn anr_memory_properties2(
    phys: VkPhysicalDevice,
    props: *mut VkPhysicalDeviceMemoryProperties2,
) {
    if let Some(host) = VK_HOST.get() {
        unsafe {
            (host.memory_properties2)(phys, props);
            pengvin_win32::vk_thunk::prefer_device_local_host_memory_in(
                (&raw mut (*props).memoryProperties).cast(),
            );
        }
    }
}

fn is_shader_float8_ext(ext: &VkExtensionProperties) -> bool {
    const TARGET: &[u8] = b"VK_EXT_shader_float8\0";
    ext.extensionName
        .iter()
        .take(TARGET.len())
        .zip(TARGET)
        .all(|(&a, &b)| a as u8 == b)
}

unsafe extern "system" fn anr_enumerate_device_extensions(
    phys: VkPhysicalDevice,
    layer: *const c_char,
    count: *mut u32,
    props: *mut VkExtensionProperties,
) -> VkResult {
    let Some(host) = VK_HOST.get() else {
        return VK_ERROR_INITIALIZATION_FAILED;
    };
    if !(host.fp8_emulated || cuda::offered()) || phys != host.physical_device || !layer.is_null() || count.is_null() {
        return unsafe { (host.enumerate_device_extensions)(phys, layer, count, props) };
    }
    let mut list = Vec::new();
    let mut completed = false;
    for _ in 0..8 {
        let mut total = 0u32;
        let res =
            unsafe { (host.enumerate_device_extensions)(phys, null(), &mut total, null_mut()) };
        if res != VK_SUCCESS {
            return res;
        }
        list.resize(total as usize, VkExtensionProperties::default());
        let res = unsafe {
            (host.enumerate_device_extensions)(phys, null(), &mut total, list.as_mut_ptr())
        };
        if res == VK_SUCCESS {
            list.truncate(total as usize);
            completed = true;
            break;
        }
        if res != VK_INCOMPLETE {
            return res;
        }
    }
    if !completed {
        unsafe { *count = 0 };
        return VK_INCOMPLETE;
    }
    if host.fp8_emulated {
        list.retain(|ext| !is_shader_float8_ext(ext));
    }
    if cuda::offered() {
        let mut ext = VkExtensionProperties { specVersion: 2, ..Default::default() };
        for (to, from) in ext.extensionName.iter_mut().zip(cuda::EXTENSION.to_bytes()) {
            *to = *from as c_char;
        }
        list.push(ext);
    }
    if props.is_null() {
        unsafe { *count = list.len() as u32 };
        return VK_SUCCESS;
    }
    let cap = unsafe { *count } as usize;
    let copied = list.len().min(cap);
    unsafe {
        std::ptr::copy_nonoverlapping(list.as_ptr(), props, copied);
        *count = copied as u32;
    }
    if copied < list.len() {
        VK_INCOMPLETE
    } else {
        VK_SUCCESS
    }
}

unsafe extern "system" fn anr_get_device_proc_addr(
    device: VkDevice,
    name: *const c_char,
) -> Option<PFN_vkVoidFunction> {
    let host = VK_HOST.get()?;
    if device == host.device
        && !name.is_null()
        && let Some(ptr) = cuda::device_proc(unsafe { CStr::from_ptr(name) }.to_bytes())
    {
        return Some(unsafe { std::mem::transmute::<*const (), PFN_vkVoidFunction>(ptr) });
    }
    let real = unsafe { (host.gdpa)(device, name) }?;
    if device != host.device || name.is_null() {
        return Some(real);
    }
    let sym = unsafe { CStr::from_ptr(name) }.to_bytes();
    let wrapped: Option<*const ()> = match sym {
        b"vkGetDeviceProcAddr" => Some(anr_get_device_proc_addr as *const ()),
        b"vkAllocateMemory" => Some(anr_allocate_memory as *const ()),
        b"vkFreeMemory" => Some(anr_free_memory as *const ()),
        b"vkDeviceWaitIdle" => Some(anr_device_wait_idle as *const ()),
        b"vkQueueWaitIdle" => Some(anr_queue_wait_idle as *const ()),
        _ => None,
    };
    Some(match wrapped {
        Some(ptr) => unsafe { std::mem::transmute::<*const (), PFN_vkVoidFunction>(ptr) },
        None => real,
    })
}

/// The library's embedded NRI opens the Vulkan loader itself and starts from its `vkGetInstanceProcAddr`, the only name
/// `libanr.so` ever looks up.
unsafe extern "C" fn anr_dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void {
    let found = unsafe { libc::dlsym(library, name) };
    if !found.is_null()
        && VK_HOST.get().is_some()
        && unsafe { CStr::from_ptr(name) } == c"vkGetInstanceProcAddr"
    {
        return anr_get_instance_proc_addr as *const () as *mut c_void;
    }
    found
}

unsafe extern "system" fn anr_get_instance_proc_addr(
    instance: VkInstance,
    name: *const c_char,
) -> Option<PFN_vkVoidFunction> {
    let host = VK_HOST.get()?;
    if instance == host.instance
        && !name.is_null()
        && let Some(ptr) = cuda::instance_proc(unsafe { CStr::from_ptr(name) }.to_bytes())
    {
        return Some(unsafe { std::mem::transmute::<*const (), PFN_vkVoidFunction>(ptr) });
    }
    let real = unsafe { (host.gipa)(instance, name) }?;
    if (instance != host.instance && instance != 0) || name.is_null() {
        return Some(real);
    }
    let sym = unsafe { CStr::from_ptr(name) }.to_bytes();
    let wrapped: Option<*const ()> = match sym {
        b"vkGetDeviceProcAddr" => Some(anr_get_device_proc_addr as *const ()),
        b"vkAllocateMemory" => Some(anr_allocate_memory as *const ()),
        b"vkFreeMemory" => Some(anr_free_memory as *const ()),
        b"vkDeviceWaitIdle" => Some(anr_device_wait_idle as *const ()),
        b"vkQueueWaitIdle" => Some(anr_queue_wait_idle as *const ()),
        b"vkGetPhysicalDeviceMemoryProperties" => Some(anr_memory_properties as *const ()),
        b"vkGetPhysicalDeviceMemoryProperties2" | b"vkGetPhysicalDeviceMemoryProperties2KHR" => {
            Some(anr_memory_properties2 as *const ())
        }
        b"vkEnumerateDeviceExtensionProperties" if host.fp8_emulated || cuda::offered() => {
            Some(anr_enumerate_device_extensions as *const ())
        }
        _ => None,
    };
    Some(match wrapped {
        Some(ptr) => unsafe { std::mem::transmute::<*const (), PFN_vkVoidFunction>(ptr) },
        None => real,
    })
}

fn init_vk_host(ctx: &VkContext) -> Result<(), String> {
    if VK_HOST.get().is_some() {
        return Ok(());
    }
    let resolve = |name: &CStr| -> Result<PFN_vkVoidFunction, String> {
        unsafe { (ctx.inst.get_device_proc_addr)(ctx.device, name.as_ptr()) }
            .or_else(|| unsafe { (ctx.lib.get_instance_proc_addr)(ctx.instance, name.as_ptr()) })
            .ok_or_else(|| format!("Apex NR: missing Vulkan entry {}", name.to_string_lossy()))
    };
    let allocate_memory: PFN_vkAllocateMemory =
        unsafe { std::mem::transmute(resolve(c"vkAllocateMemory")?) };
    let free_memory: PFN_vkFreeMemory = unsafe { std::mem::transmute(resolve(c"vkFreeMemory")?) };
    let device_wait_idle: PFN_vkDeviceWaitIdle =
        unsafe { std::mem::transmute(resolve(c"vkDeviceWaitIdle")?) };
    let queue_wait_idle: PFN_vkQueueWaitIdle =
        unsafe { std::mem::transmute(resolve(c"vkQueueWaitIdle")?) };
    let type_count = (ctx.memory_properties.memoryTypeCount as usize).min(32);
    let protected_memory_types = (0..type_count)
        .filter(|&k| {
            ctx.memory_properties.memoryTypes[k].propertyFlags & VK_MEMORY_PROPERTY_PROTECTED != 0
        })
        .fold(0u32, |mask, k| mask | (1u32 << k));
    let _ = VK_HOST.set(VkHost {
        instance: ctx.instance,
        physical_device: ctx.physical_device,
        device: ctx.device,
        gipa: ctx.lib.get_instance_proc_addr,
        gdpa: ctx.inst.get_device_proc_addr,
        allocate_memory,
        free_memory,
        device_wait_idle,
        queue_wait_idle,
        enumerate_device_extensions: ctx.inst.enumerate_device_extension_properties,
        memory_properties: ctx.inst.get_physical_device_memory_properties,
        memory_properties2: ctx.inst.get_physical_device_memory_properties2,
        protected_memory_types,
        fp8_emulated: ctx.extensions.fp8_emulated,
    });
    Ok(())
}

fn shared(ctx: &VkContext) -> Result<(&'static Api, &'static Shared), String> {
    if !device_supported(ctx) {
        return Err(
            "Apex NR requires Vulkan memory model and subgroup size control".to_owned(),
        );
    }
    let api = API.get().ok_or("Apex NR is not installed")?;
    let s = SHARED
        .get_or_init(|| {
            init_vk_host(ctx)?;
            cuda::prepare(ctx, Path::new(std::ffi::OsStr::from_bytes(api.asset_dir.as_bytes())));
            let mut dev_exts: Vec<*const c_char> = Vec::new();
            let mut vk_flags = 0u32;
            if ctx.extensions.cooperative_matrix {
                dev_exts.push(c"VK_KHR_cooperative_matrix".as_ptr());
                vk_flags |= ANR_VK_FLAG_COOPERATIVE_MATRIX_ENABLED;
            }
            if ctx.extensions.apex_float8 {
                dev_exts.push(c"VK_EXT_shader_float8".as_ptr());
                vk_flags |= ANR_VK_FLAG_FLOAT8_ENABLED;
            }
            if cuda::offered() {
                dev_exts.push(cuda::EXTENSION.as_ptr());
                vk_flags |= ANR_VK_FLAG_CUDA_LAUNCH_ENABLED;
            }
            if ctx.extensions.push_descriptor {
                dev_exts.push(c"VK_KHR_push_descriptor".as_ptr());
                vk_flags |= ANR_VK_FLAG_PUSH_DESCRIPTOR_ENABLED;
            }
            if ctx.extensions.storage_8bit {
                dev_exts.push(c"VK_KHR_8bit_storage".as_ptr());
                vk_flags |= ANR_VK_FLAG_STORAGE_8BIT_ENABLED;
            }
            if pengvin_win32::vk_thunk::ZEROES_MEMORY.load(Ordering::Relaxed) {
                dev_exts.push(c"VK_EXT_zero_initialize_device_memory".as_ptr());
            }
            let init = AnrInitDesc {
                struct_size: size_of::<AnrInitDesc>() as u32,
                p_next: null(),
                api_version: ANR_API_VERSION,
                backend: ANR_BACKEND_VULKAN,
                app_id: 0x5045_4e47,
                app_name: c"PengVIn".as_ptr(),
                asset_dir: api.asset_dir.as_ptr(),
                program_dir: null(),
                kernel_dir: null(),
                portable_kernel_dir: null(),
                adapter_dir: null(),
                fg_adapter_dir: null(),
                path_table_path: null(),
                size_table_path: null(),
                log_level: ANR_LOG_INFO,
                log_callback: Some(anr_log),
                log_user_data: null_mut(),
                d3d12_device: null_mut(),
                vk_instance: ctx.instance as *mut c_void,
                vk_physical_device: ctx.physical_device as *mut c_void,
                vk_device: ctx.device as *mut c_void,
                vk_get_instance_proc_addr: anr_get_instance_proc_addr as *const () as *mut c_void,
                vk_get_device_proc_addr: anr_get_device_proc_addr as *const () as *mut c_void,
                vk_instance_extensions: null(),
                vk_instance_extension_count: 0,
                vk_device_extensions: dev_exts.as_ptr(),
                vk_device_extension_count: dev_exts.len() as u32,
                vk_flags,
                flags: 0,
            };
            let _lock = anr_lock();
            let mut handle: *mut c_void = null_mut();
            let code = unsafe { (api.init)(&init, &mut handle) };
            if code != ANR_RESULT_SUCCESS || handle.is_null() {
                return Err(format!(
                    "Apex NR Vulkan initialization failed: {}",
                    anr_error(api, handle, code)
                ));
            }
            let mut fg_caps = AnrFeatureCaps::default();
            let fg_code = unsafe { (api.query_capabilities)(handle, ANR_FEATURE_FG, &mut fg_caps) };
            let fg_supported = fg_code == ANR_RESULT_SUCCESS && fg_caps.supported != 0;
            let fg_max_generated = fg_caps.max_generated_frames.clamp(1, 5);
            let fg_path = c_buf_str(&fg_caps.selected_path);
            let fg_reason = c_buf_str(&fg_caps.reason);

            let mut sr_caps = AnrFeatureCaps::default();
            let sr_code = unsafe { (api.query_capabilities)(handle, ANR_FEATURE_SR, &mut sr_caps) };
            let sr_supported = sr_code == ANR_RESULT_SUCCESS && sr_caps.supported != 0;
            let sr_path = c_buf_str(&sr_caps.selected_path);
            let sr_reason = c_buf_str(&sr_caps.reason);

            let mut rr_caps = AnrFeatureCaps::default();
            let rr_code = unsafe { (api.query_capabilities)(handle, ANR_FEATURE_RR, &mut rr_caps) };
            let rr_supported = rr_code == ANR_RESULT_SUCCESS && rr_caps.supported != 0;
            let rr_path = c_buf_str(&rr_caps.selected_path);
            let rr_reason = c_buf_str(&rr_caps.reason);

            tracing::info!(
                gpu = %c_buf_str(&fg_caps.gpu_name),
                arch = %c_buf_str(&fg_caps.gpu_architecture),
                fg = fg_supported,
                fg_max = fg_max_generated,
                fg_path = %fg_path,
                fg_reason = %fg_reason,
                sr = sr_supported,
                sr_path = %sr_path,
                sr_reason = %sr_reason,
                rr = rr_supported,
                rr_path = %rr_path,
                rr_reason = %rr_reason,
                "Apex NR 0.2.1 initialized on Vulkan"
            );
            Ok(Shared {
                ctx: handle,
                fg_supported,
                fg_max_generated,
                sr_supported,
                sr_path,
                sr_reason,
                rr_supported,
                rr_path,
                rr_reason,
            })
        })
        .as_ref()
        .map_err(Clone::clone)?;
    Ok((api, s))
}

pub(super) fn multi_frame_max(ctx: &VkContext) -> Result<u32, String> {
    let (_, s) = shared(ctx)?;
    if !s.fg_supported {
        return Err("Apex NR FG unavailable on this device".to_owned());
    }
    Ok(s.fg_max_generated)
}

pub(super) struct Engine {
    api: &'static Api,
    anr_ctx: *mut c_void,
    handle: *mut c_void,
    size: [u32; 2],
    format: VkFormat,
    pq: bool,
    cut: Option<cut::Cut>,
    /// What Apex NR fills when bars surround the title's picture: it always writes from the corner.
    inset: Option<OwnImage>,
    frame_id: u64,
}

// SAFETY: owned and driven solely by the presenter thread.
unsafe impl Send for Engine {}

impl Engine {
    pub(super) fn new(
        ctx: &'static VkContext,
        size: [u32; 2],
        format: VkFormat,
        render: [u32; 2],
        pq: bool,
    ) -> Result<Self, String> {
        let (api, s) = shared(ctx)?;
        if !s.fg_supported {
            return Err("Apex NR FG unavailable on this device".to_owned());
        }
        let cut = cut::Cut::new(ctx, format)
            .inspect_err(|why| {
                tracing::warn!(%why, "Apex NR: scene cuts are not held back from generated frames")
            })
            .ok();
        let started = Instant::now();
        let desc = AnrCreateFeatureDesc {
            struct_size: size_of::<AnrCreateFeatureDesc>() as u32,
            p_next: null(),
            feature: ANR_FEATURE_FG,
            command_list: null_mut(),
            // FG: {0, 0} uses full output_size as internal FG resolution (passing SR's render_size shrinks FG internally).
            render_size: AnrExtent2D { width: 0, height: 0 },
            output_size: AnrExtent2D {
                width: size[0],
                height: size[1],
            },
            quality_mode: 3,
            flags: ANR_FLAG_DISABLE_AUTO_HUD | if pq { ANR_FLAG_IS_HDR } else { 0 },
            model: null(),
            program_path: null(),
            // only SR and RR take the library's own kernels
            execution_path: if cuda::offered() { c"coopmat".as_ptr() } else { null() },
            sr: AnrSrCreateParams {
                default_near_plane: 0.1,
                default_far_plane: 10000.0,
            },
            fg: AnrFgCreateParams {
                backbuffer_format: format as u32,
                transfer: if pq { ANR_TRANSFER_PQ } else { ANR_TRANSFER_SRGB },
                nits_per_unit: 80.0,
                max_generated_frames: s.fg_max_generated,
                disable_scene_cut: 0,
                cut_turn_degrees: 45.0,
                enable_hudless_check: 0,
                model_size_hint: ANR_MODEL_SIZE_LARGE,
            },
        };
        let mut guard: Option<FeatureGuard> = None;
        let mut create_err: Option<String> = None;
        let submitted = ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
            let mut desc = desc;
            desc.command_list = super::super::tape::driver(cmd) as *mut c_void;
            let mut handle: *mut c_void = null_mut();
            let code = {
                let _lock = anr_lock();
                let code = unsafe { (api.create_feature)(s.ctx, &desc, &mut handle) };
                if code != ANR_RESULT_SUCCESS || handle.is_null() {
                    create_err = Some(anr_error(api, s.ctx, code));
                }
                code
            };
            if code == ANR_RESULT_SUCCESS && !handle.is_null() {
                guard = Some(FeatureGuard {
                    api,
                    anr_ctx: s.ctx,
                    handle,
                    kind: "FG",
                });
            }
            if let Some(cut) = &cut {
                cut.clear(cmd);
            }
            Ok(())
        });
        if let Err(why) = submitted {
            return Err(format!("Apex NR FG creation submission failed: {why}"));
        }
        let Some(guard) = guard else {
            let err = create_err.unwrap_or_else(|| "unknown error".to_owned());
            return Err(format!("Apex NR FG creation failed: {err}"));
        };
        let handle = guard.into_raw();
        let mut info = AnrFeatureInfo::default();
        {
            let _lock = anr_lock();
            let _ = unsafe { (api.get_feature_info)(s.ctx, handle, &mut info) };
        }
        tracing::info!(
            ?size,
            format,
            ?render,
            pq,
            model = %c_buf_str(&info.model_name),
            path = %c_buf_str(&info.path_name),
            precision = %c_buf_str(&info.precision),
            vram_mib = info.vram_bytes >> 20,
            ms = started.elapsed().as_millis() as u64,
            "Apex NR 0.2.1 FG feature created"
        );
        Ok(Self {
            api,
            anr_ctx: s.ctx,
            handle,
            size,
            format,
            pq,
            cut,
            inset: None,
            frame_id: 0,
        })
    }

    pub(super) fn fits(&self, size: [u32; 2], format: VkFormat, pq: bool) -> bool {
        self.size == size && self.format == format && self.pq == pq
    }

    pub(super) fn generate(
        &mut self,
        cmd: VkCommandBuffer,
        g: &Generation,
        back: &OwnImage,
        out: &OwnImage,
        generated: &[VkImage],
        mut emit: impl FnMut(usize, VkImage, bool),
    ) -> usize {
        let count = generated.len().max(1);
        let v = &g.values;
        let flags = g.values.upscaler_flags;
        let mv_size = if flags & FFX_DISPLAY_RESOLUTION_MOTION_VECTORS != 0 {
            g.picture.size
        } else {
            v.render
        };
        let depth_aspect = match g.inputs.depth.format {
            VK_FORMAT_D32_SFLOAT | VK_FORMAT_D32_SFLOAT_S8_UINT => VK_IMAGE_ASPECT_DEPTH_BIT,
            _ => VK_IMAGE_ASPECT_COLOR_BIT,
        };
        let (near, far) = planes(v.near, v.far)
            .filter(|(_, far)| far.is_finite())
            .unwrap_or((v.near, v.far));
        if g.picture.size != out.size && self.inset.is_none() {
            let usage = VK_IMAGE_USAGE_STORAGE_BIT
                | VK_IMAGE_USAGE_SAMPLED_BIT
                | VK_IMAGE_USAGE_TRANSFER_SRC_BIT
                | VK_IMAGE_USAGE_TRANSFER_DST_BIT
                | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
            match OwnImage::new(
                out.ctx,
                g.picture.size,
                out.format,
                usage,
                VK_IMAGE_ASPECT_COLOR_BIT,
                "generated picture",
            ) {
                Ok(image) => self.inset = Some(image),
                Err(why) => {
                    failed(&format!("no image for the generated picture: {why}"));
                    for (k, &image) in generated.iter().enumerate() {
                        emit(k, image, false);
                    }
                    return 0;
                }
            }
        }
        let inset = self.inset.as_ref().filter(|_| g.picture.size != out.size);
        if let Some(fresh) = inset.and_then(OwnImage::to_general) {
            barrier(out.ctx, cmd, &[fresh]);
        }
        let filled = inset.unwrap_or(out);
        self.frame_id += 1;
        let frame_id = self.frame_id;
        let back_res = AnrResource::vk_image(
            back.image,
            back.view,
            back.format,
            back.size[0],
            back.size[1],
            VK_IMAGE_ASPECT_COLOR_BIT,
            VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        );
        let back_offset = AnrOffset2D {
            x: g.picture.at[0],
            y: g.picture.at[1],
        };
        let mut desc = AnrFgEvalDesc {
            backbuffer: back_res,
            depth: AnrResource::vk_image(
                g.inputs.depth.image,
                g.inputs.depth.view,
                g.inputs.depth.format,
                g.inputs.depth.size[0],
                g.inputs.depth.size[1],
                depth_aspect,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            ),
            motion_vectors: AnrResource::vk_image(
                g.inputs.motion.image,
                g.inputs.motion.view,
                g.inputs.motion.format,
                g.inputs.motion.size[0],
                g.inputs.motion.size[1],
                VK_IMAGE_ASPECT_COLOR_BIT,
                VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            ),
            output_interpolated: AnrResource::vk_image(
                filled.image,
                filled.view,
                filled.format,
                filled.size[0],
                filled.size[1],
                VK_IMAGE_ASPECT_COLOR_BIT,
                VK_IMAGE_LAYOUT_GENERAL,
            ),
            hudless: back_res,
            output_disable_interpolation: self
                .cut
                .as_ref()
                .map_or_else(AnrResource::default, |cut| AnrResource::vk_buffer(cut.buffer(), 16)),
            backbuffer_offset: back_offset,
            hudless_offset: back_offset,
            depth_rect: AnrRect2D {
                x: 0,
                y: 0,
                width: v.render[0].min(g.inputs.depth.size[0]),
                height: v.render[1].min(g.inputs.depth.size[1]),
            },
            motion_rect: AnrRect2D {
                x: 0,
                y: 0,
                width: mv_size[0].min(g.inputs.motion.size[0]),
                height: mv_size[1].min(g.inputs.motion.size[1]),
            },
            multi_frame_count: count as u32,
            multi_frame_index: 1,
            frame_id,
            motion_scale: AnrFloat2 {
                x: v.motion_scale[0],
                y: v.motion_scale[1],
            },
            jitter_offset: AnrFloat2 {
                x: v.jitter[0],
                y: v.jitter[1],
            },
            camera_near: near,
            camera_far: far,
            transfer: if self.pq {
                ANR_TRANSFER_PQ
            } else {
                ANR_TRANSFER_SRGB
            },
            is_hdr: u32::from(self.pq),
            depth_inverted: u32::from(flags & FFX_DEPTH_INVERTED != 0),
            depth_infinite: u32::from(flags & FFX_DEPTH_INFINITE != 0),
            motion_jittered: u32::from(flags & FFX_MOTION_VECTORS_JITTER_CANCELLATION != 0),
            reset: u32::from(v.reset),
            use_backbuffer_hud: 0,
            has_clip_matrices: 1,
            clip_to_prev_clip: AnrFloat4x4 {
                m: g.camera.clip_to_prev_clip.as_flattened().try_into().unwrap(),
            },
            prev_clip_to_clip: AnrFloat4x4 {
                m: g.camera.prev_clip_to_clip.as_flattened().try_into().unwrap(),
            },
            has_camera_basis: u32::from(v.camera.is_some()),
            camera_right: v.camera.map_or_else(AnrFloat3::default, |pose| AnrFloat3 {
                x: pose[2][0],
                y: pose[2][1],
                z: pose[2][2],
            }),
            camera_up: v.camera.map_or_else(AnrFloat3::default, |pose| AnrFloat3 {
                x: pose[1][0],
                y: pose[1][1],
                z: pose[1][2],
            }),
            camera_forward: v.camera.map_or_else(AnrFloat3::default, |pose| AnrFloat3 {
                x: pose[3][0],
                y: pose[3][1],
                z: pose[3][2],
            }),
            ..Default::default()
        };

        let mut bypassed = 0u32;
        desc.out_interpolation_disabled = &raw mut bypassed;

        let mut made = count;
        let mut transitioned_back = true;
        for k in 0..count {
            if k < made {
                if transitioned_back {
                    transition(cmd, back, &g.inputs, true);
                    transitioned_back = false;
                }
                desc.multi_frame_index = k as u32 + 1;
                bypassed = 0;
                let eval_err = {
                    let _lock = anr_lock();
                    let code = unsafe {
                        (self.api.evaluate_fg)(
                            self.anr_ctx,
                            self.handle,
                            super::super::tape::driver(cmd) as *mut c_void,
                            &desc,
                        )
                    };
                    (code != ANR_RESULT_SUCCESS).then(|| anr_error(self.api, self.anr_ctx, code))
                };
                let stop = eval_err.is_some() || bypassed != 0 || k + 1 == count;
                if stop || inset.is_some() {
                    transition(cmd, back, &g.inputs, false);
                    transitioned_back = true;
                }
                if let Some(err) = eval_err {
                    made = k;
                    failed(&format!("anrEvaluateFg failed: {err}"));
                } else if bypassed != 0 {
                    // ANR already bypassed interpolation on this real frame; report substituted
                    // frames as ungenerated and skip remaining phases to avoid repeated
                    // unsynchronized cut-buffer fills in 3x+ MFG.
                    made = k;
                    if v.reset && k == 0 {
                        tracing::info!(
                            values = ?g.values,
                            camera = ?g.camera,
                            frames = generated.len(),
                            "Apex NR FG: restarting interpolation history"
                        );
                    }
                } else {
                    if let Some(inset) = inset {
                        place(cmd, inset, g.picture.at, back, out);
                    }
                    if let (Some(cut), true) = (&self.cut, k < generated.len()) {
                        let held = if transitioned_back {
                            VK_IMAGE_LAYOUT_GENERAL
                        } else {
                            VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL
                        };
                        cut.record(cmd, (back.view, held), out);
                    }
                    if v.reset && k == 0 {
                        tracing::info!(
                            values = ?g.values,
                            camera = ?g.camera,
                            frames = generated.len(),
                            "Apex NR FG: restarting interpolation history"
                        );
                    }
                }
            }
            if let Some(&image) = generated.get(k) {
                emit(k, image, k < made);
            }
        }
        made.min(generated.len())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let code = unsafe { release(self.api, self.anr_ctx, self.handle) };
            tracing::info!(code, "Apex NR FG feature released");
        }
    }
}

/// Puts a generated picture where the title's is in the window, with the rendered frame's bars.
fn place(cmd: VkCommandBuffer, inset: &OwnImage, at: [u32; 2], back: &OwnImage, out: &OwnImage) {
    let ctx = out.ctx;
    copy(ctx, cmd, back.image, out.image, VK_IMAGE_ASPECT_COLOR_BIT, out.size);
    barrier(ctx, cmd, &[]);
    if at[0].saturating_add(inset.size[0]) <= out.size[0]
        && at[1].saturating_add(inset.size[1]) <= out.size[1]
    {
        let layers = VkImageSubresourceLayers::single(VK_IMAGE_ASPECT_COLOR_BIT, 0, 0);
        let mut region = VkImageCopy2::whole(layers, layers, [inset.size[0], inset.size[1], 1]);
        region.dstOffset = VkOffset3D { x: at[0] as i32, y: at[1] as i32, z: 0 };
        let general = VK_IMAGE_LAYOUT_GENERAL;
        // SAFETY: same format, the picture lies inside the window, all three images are in GENERAL.
        unsafe { ctx.copy_image(cmd, (inset.image, general), (out.image, general), &[region]) };
        barrier(ctx, cmd, &[]);
    }
}

fn transition(cmd: VkCommandBuffer, back: &OwnImage, inputs: &Inputs, entering: bool) {
    let barriers = [back, &inputs.depth, &inputs.motion].map(|image| {
        let (old, new) = if entering {
            (VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL)
        } else {
            (VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_IMAGE_LAYOUT_GENERAL)
        };
        let mut range = image.range();
        if image.format == VK_FORMAT_D32_SFLOAT_S8_UINT {
            range.aspectMask |= VK_IMAGE_ASPECT_STENCIL_BIT;
        }
        image_barrier(image.image, range, old, new)
    });
    barrier(back.ctx, cmd, &barriers);
}

// ------------------------------------------------------------------------- Super Resolution (SR)

pub struct SrSession {
    api: &'static Api,
    anr_ctx: *mut c_void,
    handle: *mut c_void,
    pub path_name: String,
    pub model_name: String,
}

// SAFETY: callers serialize command buffer recording and drop after GPU retirement.
unsafe impl Send for SrSession {}
unsafe impl Sync for SrSession {}

impl SrSession {
    pub fn new(
        ctx: &'static VkContext,
        render: [u32; 2],
        output: [u32; 2],
        quality_mode: u32,
        flags: u32,
    ) -> Result<Self, String> {
        let (api, s) = shared(ctx)?;
        if !s.sr_supported {
            let reason = if s.sr_reason.is_empty() {
                "unsupported on this device"
            } else {
                &s.sr_reason
            };
            return Err(format!("Apex NR SR unavailable on this device: {reason}"));
        }
        let started = Instant::now();
        let desc = AnrCreateFeatureDesc {
            struct_size: size_of::<AnrCreateFeatureDesc>() as u32,
            p_next: null(),
            feature: ANR_FEATURE_SR,
            command_list: null_mut(),
            render_size: AnrExtent2D {
                width: render[0],
                height: render[1],
            },
            output_size: AnrExtent2D {
                width: output[0],
                height: output[1],
            },
            quality_mode,
            flags: flags | ANR_FLAG_DYNAMIC_RES,
            model: null(),
            program_path: null(),
            execution_path: null(),
            sr: AnrSrCreateParams {
                default_near_plane: 0.1,
                default_far_plane: 10000.0,
            },
            fg: AnrFgCreateParams {
                backbuffer_format: 0,
                transfer: ANR_TRANSFER_AUTO,
                nits_per_unit: 80.0,
                max_generated_frames: 5,
                disable_scene_cut: 0,
                cut_turn_degrees: 45.0,
                enable_hudless_check: 0,
                model_size_hint: 0,
            },
        };
        let create_flags = desc.flags;
        let mut guard: Option<FeatureGuard> = None;
        let mut create_err: Option<String> = None;
        let submitted = ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
            let mut desc = desc;
            desc.command_list = super::super::tape::driver(cmd) as *mut c_void;
            let mut handle: *mut c_void = null_mut();
            let code = {
                let _lock = anr_lock();
                let code = unsafe { (api.create_feature)(s.ctx, &desc, &mut handle) };
                if code != ANR_RESULT_SUCCESS || handle.is_null() {
                    create_err = Some(anr_error(api, s.ctx, code));
                }
                code
            };
            if code == ANR_RESULT_SUCCESS && !handle.is_null() {
                guard = Some(FeatureGuard {
                    api,
                    anr_ctx: s.ctx,
                    handle,
                    kind: "SR",
                });
            }
            Ok(())
        });
        if let Err(why) = submitted {
            return Err(format!("Apex NR SR creation submission failed: {why}"));
        }
        let Some(guard) = guard else {
            let err = create_err.unwrap_or_else(|| "unknown error".to_owned());
            return Err(format!("Apex NR SR creation failed: {err}"));
        };
        let handle = guard.into_raw();
        let mut info = AnrFeatureInfo::default();
        {
            let _lock = anr_lock();
            let _ = unsafe { (api.get_feature_info)(s.ctx, handle, &mut info) };
        }
        let model_name = c_buf_str(&info.model_name);
        let precision = c_buf_str(&info.precision);
        let full_path = c_buf_str(&info.path_name);
        let path_name = if !precision.is_empty() {
            precision.to_ascii_uppercase()
        } else {
            s.sr_path
                .strip_prefix("vulkan-portable-")
                .or_else(|| s.sr_path.strip_prefix("vulkan-"))
                .unwrap_or(&s.sr_path)
                .to_owned()
        };
        tracing::info!(
            ?render,
            ?output,
            quality_mode,
            flags = format_args!("{create_flags:#x}"),
            model = %model_name,
            path = %full_path,
            precision = %precision,
            vram_mib = info.vram_bytes >> 20,
            ms = started.elapsed().as_millis() as u64,
            "Apex NR 0.2.1 SR feature created"
        );
        Ok(Self {
            api,
            anr_ctx: s.ctx,
            handle,
            path_name,
            model_name,
        })
    }

    /// # Safety
    /// `cmd` must be a valid recording command buffer belonging to this Vulkan device, and every
    /// Vulkan resource referenced by `desc` plus this session must stay alive and in the declared
    /// layouts until the recorded GPU work completes.
    pub unsafe fn evaluate(&self, cmd: VkCommandBuffer, desc: &AnrSrEvalDesc) -> Result<(), String> {
        let _lock = anr_lock();
        let code = unsafe {
            (self.api.evaluate_sr)(
                self.anr_ctx,
                self.handle,
                super::super::tape::driver(cmd) as *mut c_void,
                desc,
            )
        };
        if code != ANR_RESULT_SUCCESS {
            return Err(format!(
                "anrEvaluateSr failed: {}",
                anr_error(self.api, self.anr_ctx, code)
            ));
        }
        Ok(())
    }
}

impl Drop for SrSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let code = unsafe { release(self.api, self.anr_ctx, self.handle) };
            tracing::info!(code, "Apex NR SR feature released");
        }
    }
}

// ------------------------------------------------------------------------- Ray Reconstruction (RR)

pub struct RrSession {
    api: &'static Api,
    anr_ctx: *mut c_void,
    handle: *mut c_void,
    pub path_name: String,
    pub model_name: String,
}

// SAFETY: callers serialize command buffer recording and drop after GPU retirement.
unsafe impl Send for RrSession {}
unsafe impl Sync for RrSession {}

impl RrSession {
    pub fn new(
        ctx: &'static VkContext,
        render: [u32; 2],
        output: [u32; 2],
        quality_mode: u32,
        flags: u32,
    ) -> Result<Self, String> {
        let (api, s) = shared(ctx)?;
        if !s.rr_supported {
            let reason = if s.rr_reason.is_empty() {
                "unsupported on this device"
            } else {
                &s.rr_reason
            };
            return Err(format!("Apex NR RR unavailable on this device: {reason}"));
        }
        let started = Instant::now();
        let desc = AnrCreateFeatureDesc {
            struct_size: size_of::<AnrCreateFeatureDesc>() as u32,
            p_next: null(),
            feature: ANR_FEATURE_RR,
            command_list: null_mut(),
            render_size: AnrExtent2D {
                width: render[0],
                height: render[1],
            },
            output_size: AnrExtent2D {
                width: output[0],
                height: output[1],
            },
            quality_mode,
            flags: flags | ANR_FLAG_DYNAMIC_RES | ANR_FLAG_ROUGHNESS_PERCEPTUAL,
            model: null(),
            program_path: null(),
            execution_path: null(),
            sr: AnrSrCreateParams {
                default_near_plane: 0.1,
                default_far_plane: 10000.0,
            },
            fg: AnrFgCreateParams {
                backbuffer_format: 0,
                transfer: ANR_TRANSFER_AUTO,
                nits_per_unit: 80.0,
                max_generated_frames: 5,
                disable_scene_cut: 0,
                cut_turn_degrees: 45.0,
                enable_hudless_check: 0,
                model_size_hint: 0,
            },
        };
        let create_flags = desc.flags;
        let mut guard: Option<FeatureGuard> = None;
        let mut create_err: Option<String> = None;
        let submitted = ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
            let mut desc = desc;
            desc.command_list = super::super::tape::driver(cmd) as *mut c_void;
            let mut handle: *mut c_void = null_mut();
            let code = {
                let _lock = anr_lock();
                let code = unsafe { (api.create_feature)(s.ctx, &desc, &mut handle) };
                if code != ANR_RESULT_SUCCESS || handle.is_null() {
                    create_err = Some(anr_error(api, s.ctx, code));
                }
                code
            };
            if code == ANR_RESULT_SUCCESS && !handle.is_null() {
                guard = Some(FeatureGuard {
                    api,
                    anr_ctx: s.ctx,
                    handle,
                    kind: "RR",
                });
            }
            Ok(())
        });
        if let Err(why) = submitted {
            return Err(format!("Apex NR RR creation submission failed: {why}"));
        }
        let Some(guard) = guard else {
            let err = create_err.unwrap_or_else(|| "unknown error".to_owned());
            return Err(format!("Apex NR RR creation failed: {err}"));
        };
        let handle = guard.into_raw();
        let mut info = AnrFeatureInfo::default();
        {
            let _lock = anr_lock();
            let _ = unsafe { (api.get_feature_info)(s.ctx, handle, &mut info) };
        }
        let model_name = c_buf_str(&info.model_name);
        let precision = c_buf_str(&info.precision);
        let full_path = c_buf_str(&info.path_name);
        let path_name = if !precision.is_empty() {
            precision.to_ascii_uppercase()
        } else {
            s.rr_path
                .strip_prefix("vulkan-portable-")
                .or_else(|| s.rr_path.strip_prefix("vulkan-"))
                .unwrap_or(&s.rr_path)
                .to_owned()
        };
        tracing::info!(
            ?render,
            ?output,
            quality_mode,
            flags = format_args!("{create_flags:#x}"),
            model = %model_name,
            path = %full_path,
            precision = %precision,
            vram_mib = info.vram_bytes >> 20,
            ms = started.elapsed().as_millis() as u64,
            "Apex NR 0.2.1 RR feature created"
        );
        Ok(Self {
            api,
            anr_ctx: s.ctx,
            handle,
            path_name,
            model_name,
        })
    }

    /// # Safety
    /// `cmd` must be a valid recording command buffer belonging to this Vulkan device, and every
    /// Vulkan resource referenced by `desc` plus this session must stay alive and in the declared
    /// layouts until the recorded GPU work completes.
    pub unsafe fn evaluate(&self, cmd: VkCommandBuffer, desc: &AnrRrEvalDesc) -> Result<(), String> {
        let _lock = anr_lock();
        let code = unsafe {
            (self.api.evaluate_rr)(
                self.anr_ctx,
                self.handle,
                super::super::tape::driver(cmd) as *mut c_void,
                desc,
            )
        };
        if code != ANR_RESULT_SUCCESS {
            return Err(format!(
                "anrEvaluateRr failed: {}",
                anr_error(self.api, self.anr_ctx, code)
            ));
        }
        Ok(())
    }
}

impl Drop for RrSession {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let code = unsafe { release(self.api, self.anr_ctx, self.handle) };
            tracing::info!(code, "Apex NR RR feature released");
        }
    }
}
