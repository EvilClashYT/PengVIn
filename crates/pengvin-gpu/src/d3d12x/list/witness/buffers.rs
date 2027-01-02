use pengvin_probe::{Mutex, MutexGuard};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::d3d12x::views::DEFAULT_MAPPING;
use crate::object::This;
use crate::resource;

pub(super) const ROWS: &str = "change\twhat\thandle\tgeneration\tat\tbytes\tslot\tkind\tformat\tfirst";
const RAW: u32 = 1;
const TYPED: u32 = 2;
const MOST_EACH: u32 = 0x3fff;

#[derive(Clone, Copy)]
struct Made {
    generation: u64,
    at: u64,
    bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    handle: u64,
    generation: u64,
    kind: &'static str,
    format: u32,
    first: u64,
    bytes: u64,
}

#[derive(Clone, Copy)]
enum Change {
    Created(u64, Made),
    Released(u64, Made),
    Viewed(u64, Option<View>),
}

struct Known {
    newest: u64,
    live: BTreeMap<u64, Made>,
    views: BTreeMap<u64, View>,
    base: Arc<Vec<Change>>,
    changes: Vec<Change>,
}

/// The buffers and views when the recording began, and what changed since then.
pub(super) struct Taken {
    base: Arc<Vec<Change>>,
    changes: Vec<Change>,
}

static KEEPS: AtomicBool = AtomicBool::new(false);
static FOLLOWS: AtomicBool = AtomicBool::new(false);
static CHANGES: AtomicU64 = AtomicU64::new(0);
static WINDOW: AtomicU64 = AtomicU64::new(0);
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<Known>> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}

fn with(work: impl FnOnce(&mut Known)) {
    if KEEPS.load(Ordering::Acquire)
        && let Some(known) = held().as_mut()
    {
        work(known);
    }
}

pub(super) fn keep() {
    *held() = Some(Known { newest: 0, live: BTreeMap::new(), views: BTreeMap::new(), base: Arc::default(), changes: Vec::new() });
    KEEPS.store(true, Ordering::Release);
}

pub(super) fn begins() {
    with(|known| {
        let mut made: Vec<_> = known.live.iter().map(|(&handle, &made)| (handle, made)).collect();
        made.sort_unstable_by_key(|(_, made)| made.generation);
        let made = made.into_iter().map(|(handle, made)| Change::Created(handle, made));
        let views = known.views.iter().map(|(&slot, &view)| Change::Viewed(slot, Some(view)));
        known.base = Arc::new(made.chain(views).collect());
        known.changes.clear();
        CHANGES.store(0, Ordering::Release);
        FOLLOWS.store(true, Ordering::Release);
        WINDOW.fetch_add(1, Ordering::Release);
    });
}

/// Which recording is running or ran last. The count of changes starts over with each one.
pub(super) fn window() -> u64 {
    WINDOW.load(Ordering::Acquire)
}

pub(super) fn ends() {
    with(|known| {
        FOLLOWS.store(false, Ordering::Release);
        (known.base, known.changes) = (Arc::default(), Vec::new());
    });
}

/// How many changes came before the call that is being recorded.
pub(super) fn count() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

pub(super) fn taken() -> Option<Taken> {
    let known = held();
    known.as_ref().map(|known| Taken { base: Arc::clone(&known.base), changes: known.changes.clone() })
}

impl Known {
    fn tell(&mut self, change: Change) {
        if FOLLOWS.load(Ordering::Relaxed) {
            self.changes.push(change);
            CHANGES.store(self.changes.len() as u64, Ordering::Release);
        }
    }

    fn show(&mut self, slot: u64, view: Option<View>) {
        let before = match view {
            Some(view) => self.views.insert(slot, view),
            None => self.views.remove(&slot),
        };
        if before != view {
            self.tell(Change::Viewed(slot, view));
        }
    }
}

pub(crate) fn created(handle: u64, at: u64, bytes: u64) {
    with(|known| {
        known.newest += 1;
        let made = Made { generation: known.newest, at, bytes };
        known.live.insert(handle, made);
        known.tell(Change::Created(handle, made));
    });
}

pub(crate) fn released(handle: u64) {
    with(|known| {
        if let Some(made) = known.live.remove(&handle) {
            known.tell(Change::Released(handle, made));
        }
    });
}

pub(in crate::d3d12x) fn viewed(slot: u64, resource: This, view: Option<&[u32; 10]>, uav: bool) {
    if slot == 0 {
        return;
    }
    with(|known| {
        let handle = resource as u64;
        let view = known.live.get(&handle).zip(view).and_then(|(made, words)| view_of(handle, made, words, uav));
        known.show(slot, view);
    });
}

/// The slots of a descriptor heap that is gone. Another heap may get the same addresses.
pub(in crate::d3d12x) fn dropped(from: u64, bytes: u64) {
    with(|known| {
        let gone: Vec<_> = known.views.range(from..from.saturating_add(bytes)).map(|(&slot, _)| slot).collect();
        for slot in gone {
            known.show(slot, None);
        }
    });
}

/// Both ranges are read before anything changes, since they may overlap.
pub(in crate::d3d12x) fn copied(to: u64, from: u64, bytes: u64) {
    with(|known| {
        let mut after: BTreeMap<_, _> = known.views.range(to..to.saturating_add(bytes)).map(|(&slot, _)| (slot, None)).collect();
        after.extend(known.views.range(from..from.saturating_add(bytes)).map(|(&slot, &view)| (slot - from + to, Some(view))));
        for (slot, view) in after {
            known.show(slot, view);
        }
    });
}

fn view_of(handle: u64, made: &Made, words: &[u32; 10], uav: bool) -> Option<View> {
    const BUFFER_VIEW: u32 = 1;
    let (first, count, stride, mapping) = if uav { (2, 4, 5, DEFAULT_MAPPING) } else { (4, 6, 7, words[2]) };
    let first = u64::from(words[first]) | u64::from(words[first + 1]) << 32;
    let (format, stride, flags) = (words[0], words[stride], words[8]);
    let (kind, each) = if flags & RAW != 0 {
        ("raw", 4)
    } else if stride != 0 && (format == 0 || flags & TYPED == 0) {
        ("structured", stride)
    } else {
        let each = resource::element(format)?.0 as u32;
        if mapping & 0xfff != DEFAULT_MAPPING & 0xfff || !matches!(stride, 0) && stride != each {
            return None;
        }
        ("typed", each)
    };
    let first = first.checked_mul(u64::from(each))?;
    let count = (made.bytes.checked_sub(first)? / u64::from(each)).min(u64::from(words[count]));
    (words[1] == BUFFER_VIEW && count != 0 && each <= MOST_EACH).then(|| View {
        handle,
        generation: made.generation,
        kind,
        format: if kind == "structured" { stride } else { format },
        first,
        bytes: count * u64::from(each),
    })
}

impl Change {
    fn row(&self, change: usize, out: &mut String) {
        let _ = match self {
            Self::Created(handle, made) => write!(out, "{change}\tcreated\t{handle:x}\t{}\t{:x}\t{}\t0\t\t0\t0", made.generation, made.at, made.bytes),
            Self::Released(handle, made) => write!(out, "{change}\treleased\t{handle:x}\t{}\t{:x}\t{}\t0\t\t0\t0", made.generation, made.at, made.bytes),
            Self::Viewed(slot, Some(view)) => write!(
                out,
                "{change}\tviewed\t{:x}\t{}\t0\t{}\t{slot:x}\t{}\t{}\t{}",
                view.handle, view.generation, view.bytes, view.kind, view.format, view.first
            ),
            Self::Viewed(slot, None) => write!(out, "{change}\tcleared\t0\t0\t0\t0\t{slot:x}\t\t0\t0"),
        };
    }
}

impl Taken {
    pub(super) fn rows(&self) -> impl Iterator<Item = String> + '_ {
        let base = self.base.iter().map(|own| (0, own));
        let later = self.changes.iter().zip(1..).map(|(own, change)| (change, own));
        base.chain(later).map(|(change, own)| {
            let mut row = String::new();
            own.row(change, &mut row);
            row
        })
    }
}
