use crate::cpu_only::Registry;
use std::ops::Range;
use std::sync::OnceLock;

static REGISTRY: Registry = Registry::new();

/// The stream pager's window for the card, and where the window that shows the CPU the same bytes starts.
static CPU_VIEW: OnceLock<(Range<usize>, usize)> = OnceLock::new();

/// Names the CPU's window at `cpu` for the GPU-only window `card`. Set once: both last as long as the title.
pub fn set_cpu_view(card: Range<usize>, cpu: usize) {
    let _ = CPU_VIEW.set((card, cpu));
}

/// Where the CPU reaches the `len` bytes the card has at `at`: `at` itself outside a window with a CPU view.
pub fn cpu_view(at: usize, len: usize) -> usize {
    match CPU_VIEW.get() {
        Some((card, cpu)) if at >= card.start && at.checked_add(len).is_some_and(|end| end <= card.end) => {
            cpu + (at - card.start)
        }
        _ => at,
    }
}

pub fn register(at: usize, len: usize) -> bool {
    let added = REGISTRY.add(at, len);
    if added {
        tracing::info!(at = format_args!("{at:#x}"), len, "GPU-only twin reservation");
    }
    added
}

pub fn contains(at: usize, len: usize) -> bool {
    REGISTRY.holds(at, len)
}

pub fn touches(at: usize, len: usize) -> bool {
    REGISTRY.touches(at, len)
}

pub fn release(at: usize, len: usize) {
    REGISTRY.carve(at, len);
}
