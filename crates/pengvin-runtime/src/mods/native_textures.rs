//! ABI 1.11. Only the script thread may enter the title's texture allocator.
use crate::phone::picture::native;
use pengvin_mod::native_textures::NativeTexturesApi;

pub(super) fn api(ctx: usize) -> NativeTexturesApi {
    NativeTexturesApi {
        ctx,
        create,
        update,
        release,
    }
}

const SIDE: u32 = 1024;

unsafe extern "C" fn create(
    ctx: usize,
    width: u32,
    height: u32,
    rgba: *const u8,
    len: usize,
) -> u64 {
    if !(1..=SIDE).contains(&width)
        || !(1..=SIDE).contains(&height)
        || rgba.is_null()
        || len != width as usize * height as usize * 4
        || !super::natives::on_script_thread()
        || unsafe { super::graphics_ctx(ctx) }.is_none()
    {
        return 0;
    }
    // SAFETY: the mod lends len readable bytes for this call.
    native::create(ctx, width, height, unsafe {
        std::slice::from_raw_parts(rgba, len)
    })
    .unwrap_or(0)
}

unsafe extern "C" fn update(ctx: usize, key: u64, rgba: *const u8, len: usize) -> bool {
    if rgba.is_null()
        || len == 0
        || len > SIDE as usize * SIDE as usize * 4
        || !super::natives::on_script_thread()
        || unsafe { super::graphics_ctx(ctx) }.is_none()
    {
        return false;
    }
    // SAFETY: the mod lends len readable bytes for this call.
    native::update(ctx, key, unsafe { std::slice::from_raw_parts(rgba, len) })
}

unsafe extern "C" fn release(ctx: usize, key: u64) -> bool {
    super::natives::on_script_thread()
        && unsafe { super::graphics_ctx(ctx) }.is_some()
        && native::release(ctx, key)
}
