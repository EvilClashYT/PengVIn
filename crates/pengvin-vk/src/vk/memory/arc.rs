use super::VkContext;

pengvin_core::switch!(
    ARC_TARGETS = "dev.gpu.arc_targets", Intel, Launch,
    "Keeps depth, and render targets that would lie partly in RAM, in memory of the card of their own."
);

pub(super) fn targets_on_card(ctx: &VkContext) -> bool {
    ctx.host().intel() && ARC_TARGETS.on()
}

/// Whether a target with the title's resource `flags` (0x1 colour, 0x2 depth) may stay at the title's address where
/// [`super::targets_on_card`] holds. The title maps its render targets over each other, 1337 MiB of images in 396 MiB
/// of pages, and images of ours share nothing. Depth would share 74 MiB.
pub fn stays_in_title_memory(ctx: &VkContext, flags: u32) -> bool {
    flags & 0x3 == 0x1 && targets_on_card(ctx)
}
