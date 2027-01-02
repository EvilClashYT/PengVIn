//! Starts the title straight into the world, with no save, by changing its mapped code: VIrage's
//! `crates/virage/src/boot.rs` (GPL-3.0), for 1.0.2.1.
//! Without the startup screens and the prologue the title starts a new game; it lists no save, no
//! story save is written, and the gameplay HUD is not drawn.

use std::sync::atomic::{AtomicUsize, Ordering};

const PHASE3_WAIT: (usize, &[u8]) = (0x21B7097, &[0x84, 0xC0, 0x75, 0x18]); // test al, al; jne
const PHASE13_WAIT: (usize, &[u8]) = (0x21B75BD, &[0x84, 0xC0, 0x75, 0x22]);
/// The call that submits the front-end graph; also tells that the code is in place.
const SUBMIT_GRAPH: (usize, &[u8]) = (0x21B8E70, &[0xE8, 0x2B, 0x0A, 0x15, 0x00]);
const START_SCRIPT_SLOT: usize = 0x6C32278;
/// What the slot holds until the game sets it: `xor eax, eax; ret`.
const START_SCRIPT_STUB: (usize, &[u8]) = (0x4810, &[0x31, 0xC0, 0xC3]);
const SCRIPT_FADE_OUT: (usize, &[u8]) = (0x3CE15F0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x70]);
const SAVE_CATALOG: (usize, &[u8]) = (0x28D12FB, &[0xE8, 0x2C, 0xE3, 0xD0, 0x02]);
// Save writes (Codex, mission 11). The shared request still queues its worker, as the
// game expects; each worker (Xbox container and file) first calls a small helper we put
// in the code's padding. For a SARC (story save) or GA name it marks the request finished
// (state 5) and returns success before any storage is opened; other names (profile)
// write as before. Completing at admission instead overflowed a stack at the autosave.
const XBOX_WORKER: (usize, &[u8]) = (
    0x28D1F3C,
    &[
        0xE8, 0xEF, 0x00, 0x00, 0x00, 0x84, 0xC0, 0x0F, 0x84, 0xAC, 0x00, 0x00, 0x00, 0x8B, 0x96,
        0x58, 0x07, 0x00, 0x00, 0x48, 0x8B, 0x8E, 0x48, 0x06, 0x00, 0x00, 0x45, 0x31, 0xC0, 0x31,
        0xFF, 0xE8, 0xA0, 0xF9, 0x4F, 0x02, 0x48, 0x8D, 0x5C, 0x24, 0x28, 0x48, 0x89, 0xD9, 0x89,
        0x43, 0x08,
    ],
);
// Written at 0x28D1F49, over `mov edx; mov rcx; xor r8d` only: `call helper;
// test al, al; jz +7; xor eax, eax; jmp`. `jz` lands on the title's own
// `xor edi, edi; call 0x144DD1900` at 0x28D1F59, left where it was, so a
// thread already inside that call returns to the instruction it expects even
// when the patch is written live or rolled back (#52).
const XBOX_WORKER_NEW: (usize, &[u8]) = (
    0x28D1F49,
    &[0xE8, 0xBA, 0xDD, 0xD2, 0x02, 0x84, 0xC0, 0x74, 0x07, 0x31, 0xC0, 0xE9, 0x95, 0x00, 0x00, 0x00],
);
const XBOX_HELPER: (usize, &[u8]) = (
    0x55FFD08,
    &[
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
    ],
);
const XBOX_HELPER_NEW: &[u8] = &[
    0x81, 0xBE, 0xD8, 0x03, 0x00, 0x00, 0x53, 0x41, 0x52, 0x43, 0x74, 0x1E, 0x66, 0x81, 0xBE, 0xD8,
    0x03, 0x00, 0x00, 0x47, 0x41, 0x74, 0x13, 0x8B, 0x96, 0x58, 0x07, 0x00, 0x00, 0x48, 0x8B, 0x8E,
    0x48, 0x06, 0x00, 0x00, 0x45, 0x31, 0xC0, 0x31, 0xC0, 0xC3, 0xC7, 0x06, 0x05, 0x00, 0x00, 0x00,
    0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3,
];
const FILE_WORKER: (usize, &[u8]) = (
    0x28D2219,
    &[
        0x4C, 0x8B, 0x86, 0x98, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x8E, 0xD8, 0x03, 0x00, 0x00, 0x48,
        0x8D, 0x15, 0x71, 0xAB, 0xEA, 0x03, 0x48, 0x8D, 0x4C, 0x24, 0x40, 0xE8, 0xE8, 0xA9, 0x57,
        0x02,
    ],
);
// Written over the 26 bytes before the title's call at 0x28D2233, which stays
// in place for the same reason (#52): `call helper; test al, al; jz` to that
// call; `mov dword [rsi], 5; mov edi, 1; jmp`; a 4-byte NOP.
const FILE_WORKER_NEW: &[u8] = &[
    0xE8, 0x67, 0xD0, 0xD2, 0x02, 0x84, 0xC0, 0x74, 0x11, 0xC7, 0x06, 0x05, 0x00, 0x00, 0x00, 0xBF,
    0x01, 0x00, 0x00, 0x00, 0xEB, 0x2D, 0x0F, 0x1F, 0x40, 0x00,
];
const FILE_HELPER: (usize, &[u8]) = (
    0x55FF285,
    &[
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
    ],
);
const FILE_HELPER_NEW: &[u8] = &[
    0x81, 0xBE, 0xD8, 0x03, 0x00, 0x00, 0x53, 0x41, 0x52, 0x43, 0x74, 0x28, 0x66, 0x81, 0xBE, 0xD8,
    0x03, 0x00, 0x00, 0x47, 0x41, 0x74, 0x1D, 0x4C, 0x8B, 0x86, 0x98, 0x00, 0x00, 0x00, 0x4C, 0x8D,
    0x8E, 0xD8, 0x03, 0x00, 0x00, 0x48, 0x8D, 0x15, 0xEE, 0xDA, 0x17, 0x01, 0x48, 0x8D, 0x4C, 0x24,
    0x48, 0x31, 0xC0, 0xC3, 0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3,
];
const HUD_RENDER: (usize, &[u8]) = (0xFDAD31, &[0xE8, 0x5A, 0xAC, 0x2D, 0x02]);

const NOP5: [u8; 5] = [0x0F, 0x1F, 0x44, 0x00, 0x00];
const EMPTY_CATALOG: [u8; 5] = [0x31, 0xC0, 0x90, 0x90, 0x90]; // xor eax, eax

const PROLOGUE_SCRIPTS: [u32; 5] = [
    0xF024C932, // introcredits: the opening cinematic
    0xB5DDD565, // introprologue: the prologue mission
    0x889F3695, // compoundpttyhouselockup: the prison
    0xCBC14F15, // compoundpttyabandonedcommunitycenter
    0x71BD9CF7, // started with introprologue
];

type StartScript = unsafe extern "win64" fn(u64, *mut core::ffi::c_void) -> u64;

static START_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static INSTALLED: AtomicUsize = AtomicUsize::new(0);

/// Whether this process starts straight into the world.
pub(crate) fn installed() -> bool {
    INSTALLED.load(Ordering::Acquire) != 0
}

unsafe extern "win64" fn start_script(name: u64, arguments: *mut core::ffi::c_void) -> u64 {
    if PROLOGUE_SCRIPTS.contains(&(name as u32)) {
        return 0;
    }
    // SAFETY: the title's own function, stored before this one went into the slot.
    unsafe {
        let original: StartScript = core::mem::transmute(START_ORIGINAL.load(Ordering::Acquire));
        original(name, arguments)
    }
}

/// The pointer is filled while the title starts up: wait for it, then take its place.
fn wrap_start_script(base: usize) {
    let slot = (base + START_SCRIPT_SLOT) as *mut usize;
    let stub = base + START_SCRIPT_STUB.0;
    for _ in 0..600_000 {
        // SAFETY: in the title's image, size checked by `install`.
        let current = unsafe { slot.read_volatile() };
        if current != 0 && current != stub {
            START_ORIGINAL.store(current, Ordering::Release);
            // SAFETY: as above.
            unsafe { slot.write_volatile(start_script as *const () as usize) };
            tracing::info!("virage: prologue scripts refused");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    tracing::error!("virage: the start-script pointer was never set; the prologue is not refused");
}

/// # Safety
/// The title of `size` bytes is mapped at `base` and no title thread runs yet.
pub(crate) unsafe fn install(base: usize, size: usize) -> Result<(), String> {
    let sites = [
        ("phase 3 wait", PHASE3_WAIT),
        ("phase 13 wait", PHASE13_WAIT),
        ("front-end graph", SUBMIT_GRAPH),
        ("start-script stub", START_SCRIPT_STUB),
        ("script fade out", SCRIPT_FADE_OUT),
        ("save catalogue", SAVE_CATALOG),
        ("xbox worker", XBOX_WORKER),
        ("xbox helper", XBOX_HELPER),
        ("file worker", FILE_WORKER),
        ("file helper", FILE_HELPER),
        ("HUD render", HUD_RENDER),
    ];
    // Check every site first, so another build is left entirely as it is.
    for (name, (rva, bytes)) in sites {
        if rva + bytes.len() > size || START_SCRIPT_SLOT + 8 > size {
            return Err(format!("{name}: outside the title image"));
        }
        // SAFETY: inside the mapped image, checked just above.
        if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } != bytes {
            return Err(format!("{name} (+{rva:#x}) is not the code 1.0.2.1 has there"));
        }
    }
    let writes: [(usize, &[u8]); 10] = [
        (PHASE3_WAIT.0 + 2, &[0xEB]),
        (PHASE13_WAIT.0 + 2, &[0xEB]),
        (SUBMIT_GRAPH.0, &NOP5),
        (SCRIPT_FADE_OUT.0, &[0xC3]),
        (SAVE_CATALOG.0, &EMPTY_CATALOG),
        (XBOX_HELPER.0, XBOX_HELPER_NEW),
        (FILE_HELPER.0, FILE_HELPER_NEW),
        (XBOX_WORKER_NEW.0, XBOX_WORKER_NEW.1),
        (FILE_WORKER.0, FILE_WORKER_NEW),
        (HUD_RENDER.0, &NOP5),
    ];
    for (rva, new) in writes {
        // SAFETY: a checked site, and by contract nothing executes it yet.
        unsafe {
            let old = std::slice::from_raw_parts((base + rva) as *const u8, new.len()).to_vec();
            pengvin_loader::detour::patch(base + rva, &old, new).map_err(|e| format!("+{rva:#x}: {e}"))?;
        }
    }
    INSTALLED.store(1, Ordering::Release);
    std::thread::spawn(move || wrap_start_script(base));
    tracing::info!("virage: startup screens, script fade-outs, saves, save writes and HUD disabled");
    Ok(())
}
