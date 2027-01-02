use std::sync::Once;

use super::{backend::*, barriers, light_cache};

pengvin_core::switch!(
    CLEAR_RAY_LIGHT = "dev.gpu.arc_clear_ray_light", Intel, Launch,
    "Clears the light of the screen probes' rays each frame, so a ray without an answer is black and not blue."
);

/// `CS_ScreenProbes_EvaluateRayRequests`, the first pass of a frame that writes light for the probes' rays.
const EVALUATE: u32 = 0x86e5_0f87;
const RAYS_PER_PROBE: u32 = 128;
const GROUPS_PER_PROBE: u32 = 4;
/// The last descriptor word of the rays' light.
const LIGHT_FORMAT: u32 = 0x1101_4204;

pub(super) fn first_writer(program: u32) -> bool {
    program == EVALUATE && CLEAR_RAY_LIGHT.on()
}

/// Where the card finds the rays' light, and its bytes, if the pass's tables are the known ones.
fn light(global: u32, pass: u32, groups: u32) -> Option<VkDeviceAddressRange> {
    let (_, probes) = light_cache::buffer(pass, 4, 12)?;
    let rays = probes.checked_mul(RAYS_PER_PROBE)?;
    let requests = light_cache::buffer(pass, 13, 4)?;
    let (address, count) = light_cache::buffer(pass, 12, 4)?;
    let (_, words) = light_cache::descriptor(pass, 12)?;
    let known = probes.checked_mul(GROUPS_PER_PROBE) == Some(groups)
        && light_cache::buffer(global, 7, 4) == Some(requests)
        && requests.1 == rays
        && count == rays
        && address != requests.0
        && address.is_multiple_of(4)
        && words[3] == LIGHT_FORMAT;
    known.then(|| VkDeviceAddressRange { address, size: u64::from(count) * 4 })
}

/// Makes the light of all rays black before [`EVALUATE`] runs. The title keeps other data in this memory between two
/// frames and reads the light of every ray it asked for. On Arc some rays get no answer, and then the other data shows:
/// -1.0 is bright blue. Why those rays get none is not known, so this hides them and does not bring their light back.
pub(super) fn clear(vk: &VkBackend, cmd: VkCommandBuffer, global: u32, pass: u32, groups: Option<u32>) -> bool {
    static CLEARED: Once = Once::new();
    static MISSED: Once = Once::new();
    let Some(range) = groups.and_then(|groups| light(global, pass, groups)) else {
        MISSED.call_once(|| tracing::warn!(?groups, "ray light: not found, a frame like this one is not cleared"));
        return false;
    };
    barriers::full_barrier(cmd);
    unsafe { (vk.fns.cmd_fill_memory)(cmd, &range, 0, 0) };
    barriers::full_barrier(cmd);
    CLEARED.call_once(|| tracing::info!(bytes = range.size, "ray light: cleared before its first writer"));
    true
}
