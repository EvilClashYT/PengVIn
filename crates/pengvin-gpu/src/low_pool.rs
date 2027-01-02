//! The title's pool of tables below 4 GiB, on an Intel card.
//!
//! The title asks for its 185 MiB in one call and maps them as five regions (title+0x1e86440), each with a protection
//! of its own. In the order of the pool's pages:
//!
//! | MiB        | protection | the title's CPU sees |
//! |------------|------------|----------------------|
//! | 0 to 47    | 0x2404     | write-combined       |
//! | 47 to 147  | 0x2004     | cached               |
//! | 147 to 157 | 0x1004     | cached               |
//! | 157 to 158 | 0x1404     | write-combined       |
//! | 158 to 185 | 0x8404     | write-combined       |
//!
//! In RAM each read of them by an Intel card crosses the bus, since the card keeps no RAM in its caches. On the card
//! the CPU's view is write-combined, and its stores there become visible in no fixed order. So only what the title
//! maps that way itself goes to the card. The rest stays in RAM, cached, with the order the title counts on.

/// The size of the one pool [`CACHED`] fits. A pool of another size stays in RAM.
const POOL: usize = 0xb90_0000;

/// The two regions the title maps cached, out to whole blocks of 2 MiB.
static CACHED: [std::ops::Range<u64>; 1] = [0x2e0_0000..0x9e0_0000];

/// The parts that stay in RAM, if the pool first mapped at `at` is the pool of tables and goes to the card.
pub fn goes_to_card(at: usize, bytes: usize) -> Option<&'static [std::ops::Range<u64>]> {
    let intel = crate::device_vendor_id() == Some(pengvin_core::gpu::INTEL);
    (intel && at < 1 << 32 && bytes == POOL).then_some(&CACHED)
}
