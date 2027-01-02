//! Dynamic native UI pictures. The widget keeps a key. The renderer takes its own
//! texture reference, so removing that key cannot invalidate an existing draw.

use pengvin_game::mips::{Picture, StagedPicture};
use pengvin_loader::title_read;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use super::{BASE, KEY_EXISTS, NO_SLOT, Rect, STORE, STORE_VTABLE, Title, title};

const WRAP: usize = 0x403_6F20;
const FIND_STREAM: usize = 0x4F6_6960;
const ACQUIRE: usize = 0x196_99D0;
const RELEASE: usize = 0x19E_9F70;
const PREFIX: u64 = 0x5056_5458_0000_0000;
const MAX_OWNER: usize = 16 << 20;
const MAX_TOTAL: usize = 64 << 20;
static ACQUIRE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RELEASE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU64 = AtomicU64::new(1);
// Only pre-existing title keys need exceptions. Released pictures cost no tombstones.
static SKIPPED: LazyLock<RwLock<HashSet<u64>>> = LazyLock::new(RwLock::default);
// Serialize mutations, but never block the render thread on a pixel upload.
static WRITER: Mutex<()> = Mutex::new(());
static LIVE: LazyLock<RwLock<HashMap<u64, Arc<Entry>>>> = LazyLock::new(RwLock::default);

struct Entry {
    owner: usize,
    size: (u32, u32),
    picture: Picture,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.size.0 as usize * self.size.1 as usize * 4
    }
}

pub(crate) fn install(base: usize) -> Result<(), String> {
    if super::super::PICTURES.get() != Some(&true) {
        return Err("native picture hooks unavailable".into());
    }
    let acquire = &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec,
        0x88, 0, 0, 0,
    ];
    let release = &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec,
        0x28,
    ];
    (Title { base }).holds(&[
        (
            "stream lookup",
            FIND_STREAM,
            &[
                0x56, 0x48, 0x83, 0xec, 0x20, 0x65, 0x48, 0x8b, 4, 0x25, 0x58, 0, 0, 0,
            ],
        ),
        (
            "UI image wrap",
            WRAP,
            &[
                0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x60,
            ],
        ),
        (
            "UI direct texture",
            0x403_6FC0,
            &[0xe8, 0xab, 0x0b, 0x73, 0xfd],
        ),
        (
            "UI texture retain",
            0x176_7CBE,
            &[0xe8, 0xfd, 0xea, 0xd3, 0xff],
        ),
        (
            "UI no dictionary",
            0x176_7CEA,
            &[0xa9, 0xff, 0xff, 0x3f, 0, 0x74, 0x0a],
        ),
        (
            "texture reference",
            0x14A_67C0,
            &[0x66, 0xf0, 0xff, 0x41, 0x46, 0xc3],
        ),
        ("stream acquire", ACQUIRE, acquire),
        ("stream release", RELEASE, release),
    ])?;
    crate::mods::chain_builtin_detour(
        base + ACQUIRE,
        acquire,
        acquire_stream as *const () as usize,
        &ACQUIRE_ORIGINAL,
    )?;
    crate::mods::chain_builtin_detour(
        base + RELEASE,
        release,
        release_stream as *const () as usize,
        &RELEASE_ORIGINAL,
    )?;
    AVAILABLE.store(true, Ordering::Release);
    Ok(())
}

// The title requests a streaming dictionary on each new widget reference (+0x178).
// A private key never has such a request, even if a stale widget finally releases it.
pub(super) fn issued(key: u64) -> bool {
    let offset = key.wrapping_sub(PREFIX);
    if offset == 0 || offset & 0x7ff000 != 0 {
        return false;
    }
    let serial = ((offset >> 23) << 12) | (offset & 0xfff);
    serial < NEXT.load(Ordering::Acquire)
        && !SKIPPED
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
}

unsafe extern "win64" fn acquire_stream(key: u64) {
    if !issued(key) {
        // SAFETY: the checked original function and its unmodified argument.
        let original: extern "win64" fn(u64) =
            unsafe { std::mem::transmute(ACQUIRE_ORIGINAL.load(Ordering::Acquire)) };
        original(key);
    }
}

unsafe extern "win64" fn release_stream(key: u64) {
    if !issued(key) {
        // SAFETY: as in acquire_stream.
        let original: extern "win64" fn(u64) =
            unsafe { std::mem::transmute(RELEASE_ORIGINAL.load(Ordering::Acquire)) };
        original(key);
    }
}

pub(super) fn size(key: u64) -> Option<(u32, u32)> {
    LIVE.read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .map(|p| p.size)
}

pub(super) fn asset(context: usize, data: usize, key: u64, place: usize) -> Option<usize> {
    let renderer = title::read::<u64>(context as u64 + 0x18).filter(|&p| p != 0)?;
    let flags = title::read::<u32>(data as u64 + 0x10)?;
    let rect = Rect(title::read::<[f32; 4]>(place as u64)?);
    // WRAP can re-enter lookup. Pin the initial reference without keeping the
    // registry locked while calling the title.
    let entry = LIVE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)?
        .clone();
    // WRAP with no streaming key and no dictionary takes the ordinary direct path
    // through 0x1767c00, which retains the texture at +0x46 before returning.
    let args = [
        renderer,
        entry.picture.texture(),
        0,
        u64::from(flags),
        u64::from(NO_SLOT),
        0,
        (&raw const rect) as u64,
        0,
    ];
    // SAFETY: our Arc keeps the initial reference alive through the native retain.
    let found =
        unsafe { title_read::call_win64_guarded_at(BASE.load(Ordering::Acquire) + WRAP, &args) };
    match found {
        Ok(value) => Some(value as usize),
        Err(why) => {
            tracing::warn!(?why, "native texture: renderer could not retain picture");
            None
        }
    }
}

struct UiLock(Title);

impl UiLock {
    fn acquire() -> Option<Self> {
        let t = Title {
            base: BASE.load(Ordering::Acquire),
        };
        if let Err(why) = t.lock() {
            tracing::error!(?why, "native texture: UI lock unavailable");
            return None;
        }
        Some(Self(t))
    }
}

impl Drop for UiLock {
    fn drop(&mut self) {
        if let Err(why) = self.0.unlock() {
            AVAILABLE.store(false, Ordering::Release);
            tracing::error!(?why, "native texture: UI unlock failed");
        }
    }
}

fn store_ready(t: Title) -> bool {
    let store = t.base + STORE;
    title::read::<usize>(store as u64) == Some(t.base + STORE_VTABLE)
        && title::read::<u32>(store as u64 + 0x98).is_some_and(|n| n != 0)
}

fn unused(t: Title, key: u64) -> Option<bool> {
    let store = t.base + STORE;
    // SAFETY: checked store, title functions and script thread. Check both name spaces.
    let lookup = |rva, args| unsafe {
        title_read::call_win64_guarded_at(t.base + rva, &args)
            .inspect_err(|why| tracing::error!(?why, "native texture: key lookup failed"))
            .ok()
    };
    Some(
        lookup(KEY_EXISTS, [store as u64, key, 0, 0, 0, 0, 0, 0])? as u8 == 0
            && lookup(FIND_STREAM, [key, 0, 0, 0, 0, 0, 0, 0])? == 0,
    )
}

// At 0x4f66ac0 the title indexes by the low 12 bits and compares the top 41.
// Keep the ignored bits clear so even a stream lookup distinguishes our keys.
fn candidate(t: Title) -> Option<(u64, u64)> {
    // Recheck under the UI lock after staging.
    if !store_ready(t) {
        return None;
    }
    for serial in NEXT.load(Ordering::Relaxed)..=u64::from(u32::MAX) {
        let key = PREFIX + ((serial >> 12) << 23) + (serial & 0xfff);
        if unused(t, key)? {
            return Some((serial, key));
        }
        SKIPPED
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key);
        NEXT.store(serial + 1, Ordering::Release);
    }
    None
}

struct Placement {
    staged: StagedPicture,
    key: u64,
    picture: Option<Picture>,
}

unsafe extern "C" fn place(arg: usize) {
    // SAFETY: the caller holds the title UI lock and owns this placement.
    let request = unsafe { &mut *(arg as *mut Placement) };
    request.picture = unsafe { request.staged.place(request.key) };
}

pub(crate) fn create(owner: usize, width: u32, height: u32, rgba: &[u8]) -> Option<u64> {
    let _writer = WRITER.try_lock().ok()?;
    if !AVAILABLE.load(Ordering::Acquire)
        || !store_ready(Title {
            base: BASE.load(Ordering::Acquire),
        })
    {
        return None;
    }
    {
        let live = LIVE.read().unwrap_or_else(|e| e.into_inner());
        let mine = live.values().filter(|e| e.owner == owner);
        if live.len() >= 256
            || mine.clone().count() >= 64
            || live.values().map(|e| e.bytes()).sum::<usize>() + rgba.len() > MAX_TOTAL
            || mine.map(|e| e.bytes()).sum::<usize>() + rgba.len() > MAX_OWNER
        {
            return None;
        }
    }
    // SAFETY: called from the checked mod tick. No UI lock during GPU staging.
    let staged = unsafe { StagedPicture::stage(width as u16, height as u16, rgba) }?;
    let mut request = Placement {
        staged,
        key: 0,
        picture: None,
    };
    let serial = {
        let ui = UiLock::acquire()?;
        let (serial, key) = candidate(ui.0)?;
        request.key = key;
        // SAFETY: the placement lives across this synchronous call, like the static icons.
        let result = unsafe { crate::mods::guard::run_guarded(place, (&raw mut request) as usize) };
        if let Err(why) = result {
            AVAILABLE.store(false, Ordering::Release);
            tracing::error!(?why, "native texture: title placement failed");
            return None;
        }
        serial
    };
    let key = request.key;
    let picture = request.picture?;
    LIVE.write().unwrap_or_else(|e| e.into_inner()).insert(
        key,
        Arc::new(Entry {
            owner,
            size: (width, height),
            picture,
        }),
    );
    NEXT.store(serial + 1, Ordering::Release);
    tracing::debug!(key, width, height, "registered native texture");
    Some(key)
}

pub(crate) fn update(owner: usize, key: u64, rgba: &[u8]) -> bool {
    let Ok(_writer) = WRITER.try_lock() else {
        return false;
    };
    let entry = LIVE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .filter(|entry| entry.owner == owner && entry.bytes() == rgba.len())
        .cloned();
    entry.is_some_and(|entry| entry.picture.update(rgba))
}

pub(crate) fn release(owner: usize, key: u64) -> bool {
    let Ok(_writer) = WRITER.try_lock() else {
        return false;
    };
    // Do not wait for WRAP or take the UI lock while a renderer is borrowing
    // the initial reference. Restore a busy key before any reader can see a gap.
    let entry = {
        let mut live = LIVE.write().unwrap_or_else(|e| e.into_inner());
        let std::collections::hash_map::Entry::Occupied(slot) = live.entry(key) else {
            return false;
        };
        if slot.get().owner != owner {
            return false;
        }
        match Arc::try_unwrap(slot.remove()) {
            Ok(entry) => entry,
            Err(entry) => {
                live.insert(key, entry);
                return false;
            }
        }
    };
    let Some(_ui) = UiLock::acquire() else {
        // The title has not seen the release. Keep the key available for retry.
        LIVE.write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::new(entry));
        return false;
    };
    // SAFETY: the script tick owns the UI lock and there are no outstanding
    // borrows. Renderer references already retained by the title are independent.
    if let Err(why) = unsafe { entry.picture.release() } {
        // The title might already have decremented its reference.
        AVAILABLE.store(false, Ordering::Release);
        tracing::error!(?why, key, "native texture: title release failed");
        return false;
    }
    true
}
