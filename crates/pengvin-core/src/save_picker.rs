//! The boot screen's Saves picker: a playthrough, then one of its story saves to start the title from. It is drawn
//! over the title's own picture, and has the keyboard and the pads for as long as it is open.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

const ENTER: u8 = 0x0d;
const ESC: u8 = 0x1b;
const PAGE_UP: u8 = 0x21;
const PAGE_DOWN: u8 = 0x22;
const LEFT: u8 = 0x25;
const UP: u8 = 0x26;
const RIGHT: u8 = 0x27;
const DOWN: u8 = 0x28;
/// The rows Page Up and Page Down move by.
const PAGE: usize = 5;
/// How long a pad's direction is held before it repeats, and how often it does.
const REPEAT_AFTER: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(90);

pub struct Save {
    pub playthrough: usize,
    /// What the pick answers with.
    pub key: String,
    pub title: String,
    pub detail: String,
}

/// The panel's own text, in the language the player reads.
pub struct Labels {
    pub heading: String,
    pub caption: String,
    pub playthrough: String,
    /// In place of the saves of a playthrough that has none.
    pub empty: String,
    /// What the keyboard's keys do, and a pad's buttons.
    pub keys: String,
    pub buttons: String,
}

pub struct Listing {
    pub labels: Arc<Labels>,
    pub playthroughs: Vec<String>,
    /// The playthrough it opens on.
    pub active: usize,
    pub saves: Vec<Save>,
}

/// The pads' buttons and left sticks together, as the picker reads them.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Pad {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub previous: bool,
    pub next: bool,
    pub accept: bool,
    pub cancel: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Up,
    Down,
    Left,
    Right,
}

struct Picker {
    listing: Listing,
    playthrough: usize,
    selected: usize,
    /// The last input came from a pad: the hints show its buttons, else the keyboard's keys.
    by_pad: bool,
    answer: mpsc::Sender<Option<(usize, String)>>,
}

#[derive(Default)]
struct Pads {
    was: Pad,
    /// The direction held, when it began and when it last moved the highlight.
    held: Option<(Step, Instant, Instant)>,
    /// A pad's buttons were down as the picker opened or closed: none counts until all are let go.
    settling: bool,
}

static OPEN: AtomicBool = AtomicBool::new(false);
/// The pads are the picker's: gameplay's input asks without taking a lock.
static HAS_PADS: AtomicBool = AtomicBool::new(false);
static PICKER: Mutex<Option<Picker>> = Mutex::new(None);
static PADS: Mutex<Option<Pads>> = Mutex::new(None);

fn picker() -> MutexGuard<'static, Option<Picker>> {
    PICKER.lock().unwrap_or_else(|e| e.into_inner())
}

fn pads() -> MutexGuard<'static, Option<Pads>> {
    PADS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Shows the picker and waits for its answer: the playthrough's index and the save's key, or `None` when it was
/// dismissed or one is open already.
pub fn ask(listing: Listing) -> Option<(usize, String)> {
    let (answer, answered) = mpsc::channel();
    {
        let mut open = picker();
        if open.is_some() {
            return None;
        }
        let playthrough = listing.active.min(listing.playthroughs.len().saturating_sub(1));
        *open = Some(Picker { listing, playthrough, selected: 0, by_pad: false, answer });
        *pads() = Some(Pads { settling: true, ..Pads::default() });
        HAS_PADS.store(true, Ordering::Release);
        OPEN.store(true, Ordering::Release);
    }
    answered.recv().ok().flatten()
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// Closes the picker unanswered: the screen it is over went away.
pub fn dismiss() {
    if is_open() {
        close(&mut picker(), None);
    }
}

impl Picker {
    fn rows(&self) -> impl Iterator<Item = &Save> {
        self.listing.saves.iter().filter(|save| save.playthrough == self.playthrough)
    }

    fn step(&mut self, step: Step, by: usize) {
        let rows = self.rows().count();
        match step {
            Step::Up => self.selected = self.selected.saturating_sub(by),
            Step::Down => self.selected = (self.selected + by).min(rows.saturating_sub(1)),
            Step::Left if self.playthrough > 0 => {
                self.playthrough -= 1;
                self.selected = 0;
            }
            Step::Right if self.playthrough + 1 < self.listing.playthroughs.len() => {
                self.playthrough += 1;
                self.selected = 0;
            }
            Step::Left | Step::Right => {}
        }
    }

    fn picked(&self) -> Option<(usize, String)> {
        self.rows().nth(self.selected).map(|save| (self.playthrough, save.key.clone()))
    }

}

fn close(open: &mut Option<Picker>, answer: Option<(usize, String)>) {
    let Some(picker) = open.take() else { return };
    OPEN.store(false, Ordering::Release);
    if let Some(pads) = pads().as_mut() {
        pads.settling = true;
    }
    let _ = picker.answer.send(answer);
}

/// A fresh press of `vk` while the picker is open. True when it closed the picker: the keys still held are not the
/// title's.
pub fn press(vk: u8) -> bool {
    let mut open = picker();
    let Some(picker) = open.as_mut() else { return false };
    picker.by_pad = false;
    match vk {
        UP => picker.step(Step::Up, 1),
        DOWN => picker.step(Step::Down, 1),
        PAGE_UP => picker.step(Step::Up, PAGE),
        PAGE_DOWN => picker.step(Step::Down, PAGE),
        LEFT => picker.step(Step::Left, 1),
        RIGHT => picker.step(Step::Right, 1),
        ENTER => {
            if let Some(answer) = picker.picked() {
                close(&mut open, Some(answer));
                return true;
            }
        }
        ESC => {
            close(&mut open, None);
            return true;
        }
        _ => {}
    }
    false
}

/// Whether the pads are the picker's and not the title's: while it is open, and after it until every button that
/// was down is let go.
pub fn has_pads() -> bool {
    HAS_PADS.load(Ordering::Acquire)
}

/// The pads as they are at `now`, while the picker has them.
pub fn pad(now: Instant, pad: Pad) {
    let mut state = pads();
    let Some(pads) = state.as_mut() else { return };
    let was = std::mem::replace(&mut pads.was, pad);
    if pads.settling {
        pads.settling = pad != Pad::default();
        pads.held = None;
        if !pads.settling && !is_open() {
            *state = None;
            HAS_PADS.store(false, Ordering::Release);
        }
        return;
    }
    let held = [(pad.up, Step::Up), (pad.down, Step::Down), (pad.left, Step::Left), (pad.right, Step::Right)]
        .into_iter()
        .find_map(|(down, step)| down.then_some(step));
    let moved = match (held, pads.held) {
        (Some(step), Some((before, since, last))) if step == before => {
            let due = now.duration_since(since) >= REPEAT_AFTER && now.duration_since(last) >= REPEAT_EVERY;
            if due {
                pads.held = Some((step, since, now));
            }
            // Only the highlight repeats: a playthrough is turned to one press at a time.
            due && matches!(step, Step::Up | Step::Down)
        }
        (Some(step), _) => {
            pads.held = Some((step, now, now));
            true
        }
        (None, _) => {
            pads.held = None;
            false
        }
    };
    let pressed = |now: bool, before: bool| now && !before;
    let turn = match (pressed(pad.previous, was.previous), pressed(pad.next, was.next)) {
        (true, false) => Some(Step::Left),
        (false, true) => Some(Step::Right),
        _ => None,
    };
    let (accept, cancel) = (pressed(pad.accept, was.accept), pressed(pad.cancel, was.cancel));
    let step = held.filter(|_| moved).or(turn);
    if step.is_none() && !accept && !cancel {
        return;
    }
    drop(state);
    let mut open = picker();
    let Some(picker) = open.as_mut() else { return };
    picker.by_pad = true;
    if let Some(step) = step {
        picker.step(step, 1);
    }
    if cancel {
        close(&mut open, None);
    } else if accept && let Some(answer) = picker.picked() {
        close(&mut open, Some(answer));
    }
}

/// What the picker shows.
pub struct View {
    pub labels: Arc<Labels>,
    pub playthrough: String,
    /// Whether there is a playthrough before and after the one shown.
    pub turns: [bool; 2],
    /// Every save of the playthrough shown: its title and its detail.
    pub rows: Vec<(String, String)>,
    pub selected: usize,
    pub by_pad: bool,
}

pub fn view() -> Option<View> {
    if !is_open() {
        return None;
    }
    let open = picker();
    let picker = open.as_ref()?;
    Some(View {
        labels: picker.listing.labels.clone(),
        playthrough: picker.listing.playthroughs.get(picker.playthrough).cloned().unwrap_or_default(),
        turns: [picker.playthrough > 0, picker.playthrough + 1 < picker.listing.playthroughs.len()],
        rows: picker.rows().map(|save| (save.title.clone(), save.detail.clone())).collect(),
        selected: picker.selected,
        by_pad: picker.by_pad,
    })
}
