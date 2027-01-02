//! Intel's D3D12 extension (`igdext64.dll`), answered on the model's recording device: through it the model learns that the
//! card has a matrix unit and hands over its kernels for it. Its Win64 entry points, by name, are in [`exports`].

use super::bridge::{Desc, FAIL, Obj, allocation, kernel_object, model_wants_xmx, pipeline, placeholder, program, queue, resource, root_blob};
use std::ffi::{CStr, c_char};
use std::ptr::{null, null_mut};

const INVALID: i32 = 0x8007_0057u32 as i32;
const NO_INTERFACE: i32 = 0x8000_4002u32 as i32;
/// Xe2's feature level, and the build number a current driver has.
const LEVEL: u32 = 5;
const DRIVER_BUILD: u32 = 9999;
const NAME: &[u8] = b"Intel(R) Arc(TM) Graphics";
const DRIVER: &[u8] = b"32.0.101.9999";

struct Context {
    device: Obj,
}

const fn wide<const N: usize>(text: &[u8]) -> [u16; N] {
    let mut out = [0; N];
    let mut i = 0;
    while i < text.len() {
        out[i] = text[i] as u16;
        i += 1;
    }
    out
}

static WIDE_NAME: [u16; NAME.len() + 1] = wide(NAME);
static WIDE_DRIVER: [u16; DRIVER.len() + 1] = wide(DRIVER);

unsafe extern "win64" fn versions(device: usize, list: *mut [u32; 3], count: *mut u32) -> i32 {
    const VERSIONS: [[u32; 3]; 6] = [[LEVEL, 0, 0], [LEVEL, 1, 0], [LEVEL, 4, 0], [LEVEL, 9, 0], [LEVEL, 19, 0], [LEVEL, 20, 0]];
    if device == 0 || count.is_null() {
        return INVALID;
    }
    unsafe {
        if list.is_null() {
            *count = VERSIONS.len() as u32;
        } else {
            let n = VERSIONS.len().min(*count as usize);
            std::ptr::copy_nonoverlapping(VERSIONS.as_ptr(), list, n);
        }
    }
    0
}

/// `INTCExtensionInfo`: the version asked for, then the card: clocks, generation, units, power, name and driver.
unsafe fn describe(info: *mut u8) -> bool {
    unsafe {
        let [level, api, _] = info.cast::<[u32; 3]>().read_unaligned();
        if level > LEVEL || (level == 0 && api == 0) {
            return false;
        }
        info.add(12).cast::<[u32; 6]>().write_unaligned([2500, 300, 20, 160, 25, 32]);
        info.add(36).cast::<[u16; 64]>().write_unaligned(wide(b"Xe2-HPG"));
        info.add(168).cast::<*const u16>().write_unaligned(WIDE_NAME.as_ptr());
        info.add(176).cast::<*const u16>().write_unaligned(WIDE_DRIVER.as_ptr());
        info.add(184).cast::<u32>().write_unaligned(DRIVER_BUILD);
    }
    true
}

unsafe extern "win64" fn create(device: Obj, out: *mut *mut Context, info: *mut u8, _: usize) -> i32 {
    if device.is_null() || out.is_null() || info.is_null() {
        return INVALID;
    }
    if !model_wants_xmx() {
        return FAIL;
    }
    unsafe {
        if !describe(info) {
            return NO_INTERFACE;
        }
        if (*out).is_null() {
            *out = Box::into_raw(Box::new(Context { device }));
        }
    }
    0
}

/// The form for either D3D version: D3D11's device comes first and is not there.
unsafe extern "win64" fn create_either(_: usize, device: Obj, out: *mut *mut Context, info: *mut u8, app: usize) -> i32 {
    unsafe { create(device, out, info, app) }
}

unsafe extern "win64" fn destroy(context: *mut *mut Context) -> i32 {
    unsafe {
        if !context.is_null() && !(*context).is_null() {
            drop(Box::from_raw(std::mem::replace(&mut *context, null_mut())));
        }
    }
    0
}

unsafe extern "win64" fn feature(_: *mut Context, id: u32, data: *mut u32, size: u32) -> i32 {
    if data.is_null() {
        return INVALID;
    }
    // 0: matrix unit, dot products, no emulated 64 bit atomics; 1: kernels of 16 lanes (Xe2), its memory messages, no translation
    let answer: &[u32] = if id < 2 { &[1, 1, 0] } else { &[] };
    for i in 0..size as usize / 4 {
        unsafe { data.add(i).write(answer.get(i).copied().unwrap_or(0)) };
    }
    0
}

#[repr(C)]
struct PipelineDesc {
    d3d12: *const usize,
    code: *const u8,
    size: usize,
    kind: u32,
    options: *const c_char,
}

unsafe extern "win64" fn compute_pipeline(context: *mut Context, desc: *const PipelineDesc, _: usize, out: *mut Obj) -> i32 {
    if context.is_null() || desc.is_null() || out.is_null() {
        return INVALID;
    }
    unsafe {
        let (device, desc) = ((*context).device, &*desc);
        if desc.d3d12.is_null() {
            return INVALID;
        }
        match desc.kind {
            // plain DXBC or DXIL
            0 | 5 => pipeline(device, desc.d3d12, 0, out),
            2 if !desc.code.is_null() && (1..=16 << 20).contains(&desc.size) => {
                let options = if desc.options.is_null() { &[][..] } else { CStr::from_ptr(desc.options).to_bytes() };
                let root = root_blob((*desc.d3d12) as Obj);
                kernel_object(device, std::slice::from_raw_parts(desc.code, desc.size), options, root, out)
            }
            kind => {
                tracing::error!(kind, size = desc.size, "XeFG: a kernel of a kind that is not known");
                *out = program(device, None);
                0
            }
        }
    }
}

/// `INTC_D3D12_RESOURCE_DESC`: the plain descriptor, then an option for tiled resources.
#[repr(C)]
struct PlainDesc {
    d3d12: *const Desc,
    _mip_pack: i32,
}

/// `INTC_D3D12_RESOURCE_DESC_0001`. `INTC_D3D12_RESOURCE_DESC_0002` has one more option behind it.
#[repr(C)]
struct ResourceDesc {
    plain: PlainDesc,
    _atomics: i32,
}

const _: () = assert!(size_of::<PlainDesc>() == 16 && size_of::<ResourceDesc>() == 24);

/// Also `INTC_D3D12_CreateCommittedResource1`, whose descriptor is the later one. Unlike `ID3D12Device4`'s function of that
/// name it takes no protected session.
unsafe extern "win64" fn committed(c: *mut Context, heap: usize, flags: usize, d: *const ResourceDesc, state: u32, clear: usize, iid: usize, out: *mut Obj) -> i32 {
    unsafe {
        if c.is_null() || d.is_null() || (*d).plain.d3d12.is_null() || out.is_null() {
            return INVALID;
        }
        resource((*c).device, heap, flags, (*d).plain.d3d12, state, clear, iid, out)
    }
}
unsafe extern "win64" fn placed(c: *mut Context, heap: usize, at: usize, d: *const ResourceDesc, state: u32, clear: usize, iid: usize, out: *mut Obj) -> i32 {
    unsafe {
        if c.is_null() || d.is_null() || (*d).plain.d3d12.is_null() || out.is_null() {
            return INVALID;
        }
        resource((*c).device, heap, at, (*d).plain.d3d12, state, clear, iid, out)
    }
}
unsafe extern "win64" fn heap(c: *mut Context, d: *const usize, iid: usize, out: *mut Obj) -> i32 {
    unsafe {
        if c.is_null() || d.is_null() || *d == 0 || out.is_null() {
            return INVALID;
        }
        placeholder((*c).device, *d, iid, out)
    }
}
unsafe extern "win64" fn command_queue(c: *mut Context, d: *const usize, iid: usize, out: *mut Obj) -> i32 {
    unsafe {
        if c.is_null() || d.is_null() || *d == 0 || out.is_null() {
            return INVALID;
        }
        queue((*c).device, *d, iid, out)
    }
}
unsafe extern "win64" fn sizes(out: *mut u64, _: *mut Context, mask: u32, n: u32, d: *const ResourceDesc) -> *mut u64 {
    if out.is_null() {
        return out;
    }
    let descs: Option<Vec<Desc>> = (0..n as usize)
        .map(|i| unsafe {
            let plain = if d.is_null() { null() } else { (*d.add(i)).plain.d3d12 };
            (!plain.is_null()).then(|| plain.read_unaligned())
        })
        .collect();
    unsafe {
        let Some(descs) = descs else {
            // D3D12's answer to a descriptor it cannot take.
            out.write(u64::MAX);
            out.add(1).write(65536);
            return out;
        };
        allocation(null_mut(), out, mask, n, descs.as_ptr())
    }
}
unsafe extern "win64" fn visible_memory(_: *mut Context, total: *mut u64, free: *mut u64) {
    for out in [total, free] {
        if !out.is_null() {
            unsafe { *out = 0 }
        }
    }
}
extern "win64" fn done() -> i32 {
    0
}
extern "win64" fn refused() -> i32 {
    FAIL
}

/// Every entry point the model looks up for D3D12.
pub fn exports() -> Vec<(&'static str, usize)> {
    vec![
        ("_INTC_D3D12_GetSupportedVersions", versions as *const () as usize),
        ("_INTC_D3D12_CreateDeviceExtensionContext", create as *const () as usize),
        ("_INTC_D3D12_CreateDeviceExtensionContext1", create as *const () as usize),
        ("_INTC_CreateDeviceExtensionContext", create_either as *const () as usize),
        ("_INTC_CreateDeviceExtensionContext1", create_either as *const () as usize),
        ("_INTC_DestroyDeviceExtensionContext", destroy as *const () as usize),
        ("_INTC_D3D12_CheckFeatureSupport", feature as *const () as usize),
        ("_INTC_D3D12_CreateComputePipelineState", compute_pipeline as *const () as usize),
        ("_INTC_D3D12_CreateCommittedResource", committed as *const () as usize),
        ("_INTC_D3D12_CreateCommittedResource1", committed as *const () as usize),
        ("_INTC_D3D12_CreatePlacedResource", placed as *const () as usize),
        ("_INTC_D3D12_CreateHeap", heap as *const () as usize),
        ("_INTC_D3D12_CreateCommandQueue", command_queue as *const () as usize),
        ("_INTC_D3D12_GetResourceAllocationInfo", sizes as *const () as usize),
        ("_INTC_D3D12_QueryCpuVisibleVidmem", visible_memory as *const () as usize),
    ]
    .into_iter()
    .chain(
        [
            "_INTC_D3D12_SetFeatureSupport",
            "_INTC_D3D12_AddShaderBinariesPath",
            "_INTC_D3D12_RemoveShaderBinariesPath",
            "_INTC_D3D12_SetApplicationInfo",
            "_INTC_D3D12_SetNumGeneratedFrames",
            "_INTC_D3D12_SetPresentSequenceNumber",
            "_INTC_D3D12_SetEventMarker",
            "_INTC_D3D12_SetDriverEventMetadata",
        ]
        .map(|name| (name, done as *const () as usize)),
    )
    .chain(
        [
            "_INTC_D3D12_RegisterApplicationCallbacks",
            "_INTC_D3D12_RegisterApplicationCallbacks1",
            "_INTC_D3D12_SetDeviceParams",
            "_INTC_D3D12_CreateStateObject",
            "_INTC_D3D12_GetCachedBlob",
            "_INTC_D3D12_CreateReservedResource",
            "_INTC_D3D12_GetLatencyReductionStatus",
            "_INTC_D3D12_LatencyReductionExt",
            "_INTC_D3D12_RenderSubmitStart",
        ]
        .map(|name| (name, refused as *const () as usize)),
    )
    .collect()
}
