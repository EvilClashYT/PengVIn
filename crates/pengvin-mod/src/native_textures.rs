//! ABI v1.11 mod-owned native image properties.

/// Raw C-ABI v1.11 table for asynchronous native image creation and updates.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeTexturesApi {
    pub ctx: usize,
    pub create: unsafe extern "C" fn(
        ctx: usize,
        width: u32,
        height: u32,
        rgba: *const u8,
        len: usize,
    ) -> u64,
    pub update: unsafe extern "C" fn(ctx: usize, key: u64, rgba: *const u8, len: usize) -> bool,
    pub release: unsafe extern "C" fn(ctx: usize, key: u64) -> bool,
}

impl NativeTexturesApi {
    /// An unsupported table for hosts predating ABI v1.11.
    pub const fn unsupported(ctx: usize) -> Self {
        Self {
            ctx,
            create: unsupported_create,
            update: unsupported_update,
            release: unsupported_release,
        }
    }
}

unsafe extern "C" fn unsupported_create(_: usize, _: u32, _: u32, _: *const u8, _: usize) -> u64 {
    0
}
unsafe extern "C" fn unsupported_update(_: usize, _: u64, _: *const u8, _: usize) -> bool {
    false
}
unsafe extern "C" fn unsupported_release(_: usize, _: u64) -> bool {
    false
}
