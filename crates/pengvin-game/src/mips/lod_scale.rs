//! Level of Detail: writes the title's `advancedGraphics.lodScale`, `graphics.lod_scale` or its preset's, into its
//! settings in memory at launch and holds its runtime world LOD scale at that value. Once the pause menu's row
//! changes it, `SettingsManager::set` carries it instead.
//!
//! The title keeps its settings manager behind `g_settings_manager_holder` (+8 the manager). The manager holds four
//! copies of the settings, at +0xC98, +0x1390, +0x1A88 and +0x2180, each with `advancedGraphics` at +0x90; in it
//! `lodScale` is at +0x44 and the texture LOD scales follow (+0x4C 0.25 `Mat_High`, +0x68 2.0 `LOD`). Its parser
//! allows `lodScale` from 0.1 to 1.0 only, and the title ignores the value in `settings.xml`, so this writes it in
//! place, from the streaming tick, and logs what each copy held before.
//!
//! `CSystemSettings_Apply` (+0x2243612) copies `advancedGraphics.lodScale` to the runtime world LOD scale global at
//! +0xA15E200, which per-frame LOD evaluation (`+0x45F460`, `+0x3E571F0`) reads. Later during startup, LOD init
//! (`+0x1DF5040`) broadcasts 1.0 over +0xA15E200..+0xA15E20C, overwriting the launch value (and a saved profile load
//! applies its parser-clamped value there too). Holding +0xA15E200 on the streaming tick keeps the launch value live
//! without interfering once the pause menu or console takes over via `SettingsManager::set`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use super::{At, get};

const HOLDER: usize = 0xAAD_3CE0;
const WORLD_SCALE: usize = 0xA15_E200;
const COPIES: [usize; 4] = [0xC98, 0x1390, 0x1A88, 0x2180];
const ADVANCED: usize = 0x90;
const WORLD_SCALE_LOG_LIMIT: u32 = 4;

struct State {
    /// The value last logged for the settings copies, so each new one is logged once.
    logged: AtomicU32,
    /// Set once a value other than the title's own was written: from then on 1.0 is written back too.
    wrote: AtomicBool,
    /// Number of runtime world LOD scale restorations logged so far.
    world_logs: AtomicU32,
}

impl State {
    const fn new() -> Self {
        Self {
            logged: AtomicU32::new(0),
            wrote: AtomicBool::new(false),
            world_logs: AtomicU32::new(0),
        }
    }
}

static STATE: State = State::new();

/// The title's 32 detail distance scales (`LodScale_InitDefaultTable`, +0x5EFEEE0), from which it makes each frame's
/// two live copies behind them. Entry 0 is 1.0 once they are filled.
const TABLE: usize = 0xA15_E080;
/// People (5) and the sets by model level of the main view (11 to 17) and of another view (25 to 31). Left out are
/// grass (4) and cars (8), which lose detail right in front of the player, and 18 to 24, which save nothing.
const OBJECTS: u32 = 1 << 5 | 0x7F << 11 | 0x7F << 25;

/// The bits `scale_objects` last wrote to each entry. 0 is none, as it never writes 0.
static SCALED: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];

/// Brings the objects' entries to `share` of the title's own, and again once the title has filled its table anew. An
/// entry that still holds what this wrote is left alone, so none is scaled twice.
///
/// # Safety
/// `table` is the title's table, 32 aligned `f32` in its writable data.
unsafe fn scale_objects(table: *mut f32, share: f32, scaled: &[AtomicU32; 32]) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    if share >= 1.0 {
        return;
    }
    // SAFETY: the caller's.
    let own: [f32; 32] = std::array::from_fn(|i| unsafe { table.add(i).read_volatile() });
    let theirs = (0..32)
        .filter(|&i| OBJECTS >> i & 1 != 0 && own[i].to_bits() != scaled[i].load(Ordering::Relaxed));
    if own[0] != 1.0 || theirs.clone().next().is_none() {
        return;
    }
    if theirs.clone().any(|i| !(0.01..=4.0).contains(&own[i])) {
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "object_detail: the title's detail table is not as expected, waiting: {own:?}"
            );
        }
        return;
    }
    for i in theirs {
        let value = own[i] * share;
        // SAFETY: the caller's.
        unsafe { table.add(i).write_volatile(value) };
        scaled[i].store(value.to_bits(), Ordering::Relaxed);
    }
    let times = LOGGED.load(Ordering::Relaxed);
    if times < WORLD_SCALE_LOG_LIMIT {
        LOGGED.store(times + 1, Ordering::Relaxed);
        tracing::info!(
            again = times != 0,
            "object_detail: objects and people keep their detail to {share} of the title's own distance"
        );
    }
}

pub(super) fn apply(t: &At) {
    // SAFETY: the title's own table, on the one thread that runs the streaming tick.
    unsafe { scale_objects(t.addr(TABLE) as *mut f32, t.object_detail, &SCALED) };
    // SAFETY: the title's holder, its manager, settings copies, and runtime world LOD scale global.
    unsafe {
        apply_to(
            t.addr(HOLDER),
            t.addr(WORLD_SCALE),
            (t.launch_lod)(),
            &STATE,
        )
    };
}

/// # Safety
/// `world_scale_addr` points to a readable/writable `f32`, and `holder_addr` points to a readable pointer
/// (either null or pointing to a `SettingsManager` holder layout matching the title's).
unsafe fn apply_to(
    holder_addr: usize,
    world_scale_addr: usize,
    launch_lod: Option<f32>,
    state: &State,
) {
    // A pick goes through `SettingsManager::set` (pengvin_menu::engine), which sees it only if the copies still hold the old value.
    let Some(scale) = launch_lod else { return };
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }
    if scale == 1.0 && !state.wrote.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: by the caller.
    unsafe {
        hold_world_scale(world_scale_addr, scale, state);
        let holder = get::<usize>(holder_addr);
        if holder == 0 {
            return;
        }
        let manager = get::<usize>(holder + 8);
        if manager == 0 {
            return;
        }
        let first = state.logged.swap(scale.to_bits(), Ordering::Relaxed) != scale.to_bits();
        for (i, copy) in COPIES.into_iter().enumerate() {
            let advanced = manager + copy + ADVANCED;
            let (lod, high, lod_tex) = (
                get::<f32>(advanced + 0x44),
                get::<f32>(advanced + 0x4C),
                get::<f32>(advanced + 0x68),
            );
            if first {
                tracing::info!(
                    "lod_scale: settings copy {i} held lodScale {lod}, Mat_High {high}, LOD {lod_tex}; writing {scale}"
                );
            }
            // Only a copy laid out as expected: texLodScale_Mat_High is 0.25 and texLodScale_LOD 2.0 by default.
            if high == 0.25 && lod_tex == 2.0 && lod != scale {
                ((advanced + 0x44) as *mut f32).write_unaligned(scale);
                state.wrote.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// # Safety
/// `world_scale_addr` points to the title's runtime world LOD scale `f32`.
unsafe fn hold_world_scale(world_scale_addr: usize, scale: f32, state: &State) {
    let at = world_scale_addr as *mut u32;
    let want = scale.to_bits();
    // SAFETY: the title's f32 global, written at the width of CSystemSettings_Apply's vmovss store.
    let was = unsafe { at.read_volatile() };
    if was != want {
        // SAFETY: as above.
        unsafe { at.write_volatile(want) };
        state.wrote.store(true, Ordering::Relaxed);
        if state.world_logs.fetch_add(1, Ordering::Relaxed) < WORLD_SCALE_LOG_LIMIT {
            tracing::info!(
                "lod_scale: world LOD scale set to {scale} (was {})",
                f32::from_bits(was)
            );
        }
    }
}
