//! What is on the TVs: the programs, the game the player started and the channel the TV is on, who
//! has the controls, and what each step changes. No drawing, input device or title here.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pengvin_mod::actions::{KeyChord, PadChord};
use pengvin_mod::input::{
    PAD_A, PAD_B, PAD_DPAD_DOWN, PAD_DPAD_LEFT, PAD_DPAD_RIGHT, PAD_DPAD_UP, PAD_VIEW, VK_DOWN, VK_ESCAPE, VK_F1,
    VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use pengvin_mod::tv::{
    TV_CHANNEL, TV_CONTROLS, TV_OFF, TV_PAUSED, TV_PLAYING, TV_WATCHING, TvProgram,
};

use super::sound::Sound;
use super::super::callbacks::Callbacks;
use super::super::input::{MAX_PAD_SLOTS, Pad, has_key};
use super::console::GAMES;
use super::lock;
use super::picture::Image;

/// A TV out of view for this long is one the player has left.
const LEFT_AFTER: Duration = Duration::from_millis(1500);
/// How far a stick is pushed to press the D-pad.
const PUSHED: f32 = 0.6;
/// How far one is pushed when the title may move in its console's menu.
const TOUCHED: f32 = 0.2;
/// How long the title sees View down when it gets it late.
const TAPPED: Duration = Duration::from_millis(100);
/// The console's menu was read this recently: what it shows is what the player sees.
const FRESH: Duration = Duration::from_millis(250);
/// Without a frame for this long the title does nothing with a press.
const STILL: Duration = Duration::from_millis(400);
/// How long the title may take to move in its console's menu.
const MOVES_WITHIN: Duration = Duration::from_millis(300);
/// Every button of a pad, and its sticks and triggers.
pub(super) const ALL: u32 = u32::MAX;

/// A mod's program, its callbacks copied out at `add`.
pub(super) struct Program {
    pub handle: u64,
    pub owner: usize,
    pub name: String,
    /// The number of its channel, 0 for a game.
    pub channel: u32,
    /// What the console's menu shows of a game.
    pub about: String,
    pub detail: String,
    pub art: Option<Image>,
    pub logo: Option<Image>,
    pub desc: TvProgram,
    pub calls: Arc<Callbacks>,
    pub telling: Telling,
    /// The title's frame its last picture came in.
    pub shown: AtomicU64,
    /// Taken out: nothing waits for the title's frames for it any more.
    pub gone: AtomicBool,
}

thread_local! {
    /// How many programs' callbacks run on this thread, one inside the other.
    static INSIDE: Cell<u32> = const { Cell::new(0) };
}

/// A program's callbacks under way.
#[derive(Default)]
pub(super) struct Telling {
    /// How many, and whether none is to start any more.
    now: Mutex<(u32, bool)>,
    ended: Condvar,
}

impl Telling {
    fn start(&self) -> Option<Told<'_>> {
        let mut now = lock(&self.now);
        if now.1 {
            return None;
        }
        now.0 += 1;
        INSIDE.set(INSIDE.get() + 1);
        Some(Told(self))
    }

    /// None starts from now on. Returns once those under way ended, or at once from inside one:
    /// two that waited for each other would never end.
    pub fn stop(&self) {
        let mut now = lock(&self.now);
        now.1 = true;
        if INSIDE.get() == 0 {
            drop(self.ended.wait_while(now, |now| now.0 > 0).unwrap_or_else(|e| e.into_inner()));
        }
    }
}

struct Told<'a>(&'a Telling);

impl Drop for Told<'_> {
    fn drop(&mut self) {
        INSIDE.set(INSIDE.get() - 1);
        lock(&self.0.now).0 -= 1;
        self.0.ended.notify_all();
    }
}

// SAFETY: what `desc` lent is taken out of it; `user` and the callbacks are the mod's to make
// callable from any thread, as the table says.
unsafe impl Send for Program {}
// SAFETY: as above.
unsafe impl Sync for Program {}

impl Program {
    pub fn is_channel(&self) -> bool {
        self.desc.flags & TV_CHANNEL != 0
    }

    fn call(&self, call: impl FnOnce(&TvProgram)) {
        let Some(_mod_open) = self.calls.enter() else { return };
        let Some(_told) = self.telling.start() else { return };
        call(&self.desc);
    }

    pub fn key(&self, vk: u8, down: bool, repeats: u16, modifiers: u8) {
        self.call(|d| {
            if let Some(on_key) = d.on_key {
                // SAFETY: the mod's callback with its own `user`, while the mod is open.
                unsafe { on_key(d.user, vk, down, repeats, modifiers) }
            }
        });
    }

    pub fn mouse(&self, buttons: u8, dx: i32, dy: i32, wheel: i32) {
        self.call(|d| {
            if let Some(on_mouse) = d.on_mouse {
                // SAFETY: as in `key`.
                unsafe { on_mouse(d.user, buttons, dx, dy, wheel) }
            }
        });
    }

    pub fn pad(&self, slot: u32, pad: &Pad) {
        self.call(|d| {
            if let Some(on_pad) = d.on_pad {
                // SAFETY: as in `key`; the pad is lent for the call.
                unsafe { on_pad(d.user, slot, pad) }
            }
        });
    }

    fn state(&self, state: u32) {
        self.call(|d| {
            if let Some(on_state) = d.on_state {
                // SAFETY: as in `key`.
                unsafe { on_state(d.user, state) }
            }
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Level {
    Playing,
    Watching,
    Paused,
}

/// Where programs' pictures go, by their handles.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct View {
    /// The channel on the title's TVs, in place of the movie under it.
    pub channel: Option<u64>,
    /// A game on the TV its console is at.
    pub console: Option<u64>,
    /// Over the whole display.
    pub display: Option<u64>,
}

/// What a program that loses the controls is still to be told: the keys and pads it saw held.
pub(super) struct Release {
    program: Arc<Program>,
    keys: [u64; 4],
    pads: u32,
}

impl Release {
    pub fn tell(self) {
        for vk in (0..=u8::MAX).filter(|&vk| has_key(&self.keys, vk)) {
            self.program.key(vk, false, 0, 0);
        }
        for slot in (0..MAX_PAD_SLOTS as u32).filter(|slot| self.pads & (1 << slot) != 0) {
            self.program.pad(slot, &Pad::default());
        }
    }
}

/// A state a program is to be told, once the lock is let go.
pub(super) struct Tell(Arc<Program>, u32);

impl Tell {
    pub fn tell(self) {
        self.0.state(self.1);
    }

    /// Whether the program has the controls from now on.
    pub fn plays(&self) -> bool {
        self.1 == TV_PLAYING
    }
}

/// Whom an input goes to.
pub(super) enum Input {
    /// The title and its mods, as if there were no TV.
    Title,
    /// Nobody further: the TV itself took it.
    Taken(Option<Release>),
    Program(Arc<Program>),
}

/// What the title shows of its TVs.
#[derive(Clone, Copy, Default)]
pub(super) struct Sight {
    /// When it last drew a channel.
    pub tv: Option<Instant>,
    /// The program whose channel its TV is on.
    pub channel: Option<u64>,
    /// The player has the TV's buttons.
    pub buttons: bool,
    /// When its console's menu was last read, and which of its games is chosen there.
    pub console: Option<(Instant, usize)>,
}

type On = Option<(Arc<Program>, Level)>;

/// What F1 and View leave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Leaves {
    /// A program with the controls, on its TV or over the display.
    OnTv,
    Filling,
    /// The display, filled by a channel the player only watches.
    Watched,
}

#[derive(Default)]
pub(super) struct Core {
    programs: Vec<Arc<Program>>,
    /// The game the player started at the console, playing or paused.
    game: On,
    /// The program whose channel the TV is on, playing or watched.
    channel: On,
    /// A game is on its TV, not over the display; a channel is over the display.
    game_on_tv: bool,
    channel_fills: bool,
    told: Vec<(Arc<Program>, Level)>,
    /// The program that plays knows it: only then does it get input.
    ready: bool,
    /// What programs that ended themselves are still to be told.
    released: Vec<Release>,
    /// A mod has the player's input, so the console's menu does not get it.
    pub elsewhere: bool,
    /// Programs that ended themselves and are still to hear it, even if picked again by then.
    ended: Vec<Arc<Program>>,
    /// The keys the playing program saw pressed, and the pads it was given.
    held: [u64; 4],
    given: u32,
    /// Each pad's buttons at its last poll, sticks as the D-pad, and those the title is not to see
    /// until they are let go.
    pads: [u32; MAX_PAD_SLOTS],
    kept: [u32; MAX_PAD_SLOTS],
    /// The pads the title is not to see at all until they are let go.
    whole: [bool; MAX_PAD_SLOTS],
    /// The pads whose View button is down, and whether another was pressed with it.
    leaving_pads: [Option<bool>; MAX_PAD_SLOTS],
    /// When View was let go that is the title's after all.
    tapped: [Option<Instant>; MAX_PAD_SLOTS],
    seen: Option<Instant>,
    console: Option<(Instant, usize)>,
    /// The game of ours the console's menu shows in place of the title's.
    page: Option<Arc<Program>>,
    /// Since when that menu goes back to the title's games, and the one it showed then.
    leaving: Option<(Instant, usize)>,
    /// What the console's menu is to sound like for a move or choice we took from it.
    pub sound: Option<Sound>,
    ticked: Option<Instant>,
    /// The player has the TV's buttons.
    buttons: bool,
    /// The title is paused, and its keys are its own.
    pub paused: bool,
}

/// Whether the player leaves a program or its full screen by `key`, whatever is held beside it, or by `pad`.
pub fn leaves_by(key: KeyChord, pad: PadChord) -> bool {
    matches!(key.vk, VK_ESCAPE | VK_F1) || matches!(pad.buttons, PAD_B | PAD_VIEW)
}

fn set_key(keys: &mut [u64; 4], vk: u8, down: bool) {
    let bit = 1 << (vk & 63);
    let word = &mut keys[usize::from(vk >> 6)];
    if down { *word |= bit } else { *word &= !bit }
}

fn as_buttons(pad: &Pad) -> u32 {
    let mut buttons = pad.buttons;
    for (pushed, button) in [
        (pad.left_y > PUSHED, PAD_DPAD_UP),
        (pad.left_y < -PUSHED, PAD_DPAD_DOWN),
        (pad.left_x < -PUSHED, PAD_DPAD_LEFT),
        (pad.left_x > PUSHED, PAD_DPAD_RIGHT),
    ] {
        if pushed {
            buttons |= button;
        }
    }
    buttons
}

fn within(at: Option<Instant>, now: Instant, limit: Duration) -> bool {
    at.is_some_and(|at| now.saturating_duration_since(at) < limit)
}

fn is(on: &On, program: &Arc<Program>) -> bool {
    on.as_ref().is_some_and(|(p, _)| Arc::ptr_eq(p, program))
}

impl Core {
    pub fn programs(&self) -> &[Arc<Program>] {
        &self.programs
    }

    pub fn add(&mut self, program: Arc<Program>) {
        self.programs.push(program);
    }

    /// Takes out the programs `gone` picks. The caller retires them.
    pub fn remove(&mut self, gone: impl Fn(&Program) -> bool) -> Vec<Arc<Program>> {
        let (out, kept) = std::mem::take(&mut self.programs).into_iter().partition(|p| gone(p));
        self.programs = kept;
        let stays = |on: &On| on.clone().filter(|(p, _)| !gone(p));
        // A program that goes hears nothing more.
        let _ = self.set(stays(&self.game), stays(&self.channel));
        self.page = self.page.take().filter(|p| !gone(p));
        self.told.retain(|(p, _)| !gone(p));
        out
    }

    fn playing(&self) -> Option<&Arc<Program>> {
        let on = [&self.game, &self.channel].into_iter().flatten();
        on.filter(|(_, level)| *level == Level::Playing).map(|(p, _)| p).next()
    }

    /// Whether the keyboard, mouse and pads are the TV's and not the title's.
    pub fn has_controls(&self) -> bool {
        self.playing().is_some()
    }

    /// Whether a game has the TV to itself.
    pub fn game_plays(&self) -> bool {
        self.game.as_ref().is_some_and(|(_, level)| *level == Level::Playing)
    }

    fn set(&mut self, game: On, channel: On) -> Option<Release> {
        let had = self.playing().cloned();
        (self.game, self.channel) = (game, channel);
        self.ready = self.knows();
        let program = had.filter(|p| !self.playing().is_some_and(|now| Arc::ptr_eq(now, p)))?;
        self.keep_buttons();
        self.leaving_pads = [None; MAX_PAD_SLOTS];
        Some(Release { program, keys: std::mem::take(&mut self.held), pads: std::mem::take(&mut self.given) })
    }

    /// Whether the program that plays was told so.
    fn knows(&self) -> bool {
        let knows = |p: &Arc<Program>| self.told.iter().any(|(t, l)| Arc::ptr_eq(t, p) && *l == Level::Playing);
        self.playing().is_some_and(knows)
    }

    /// The buttons down now stay the TV's until they are let go.
    fn keep_buttons(&mut self) {
        self.kept = self.pads;
    }

    /// The pads in use now stay the TV's until they are let go.
    fn keep_pads(&mut self) {
        self.whole = self.pads.map(|buttons| buttons != 0);
    }

    /// Whether the title goes on: it is neither paused nor held up.
    fn moves(&self, now: Instant) -> bool {
        !self.paused && within(self.ticked, now, STILL)
    }

    /// Whether the player looks at a TV.
    fn at_a_tv(&self, now: Instant) -> bool {
        within(self.seen, now, LEFT_AFTER)
    }

    /// The channel of a mod's the player looks at while the title has the controls.
    pub fn watched(&self, now: Instant) -> Option<&Arc<Program>> {
        let (program, level) = self.channel.as_ref()?;
        let free = *level == Level::Watching && !self.game_plays() && !self.elsewhere && !self.at_menu(now);
        (free && self.buttons && self.at_a_tv(now) && self.moves(now)).then_some(program)
    }

    /// Gives the channel the player looks at the controls. False if there is none to give them to.
    pub fn take_controls(&mut self, now: Instant) -> bool {
        let Some(program) = self.watched(now).filter(|p| p.desc.flags & TV_CONTROLS != 0).cloned() else {
            return false;
        };
        self.keep_buttons();
        let _ = self.set(self.game.clone(), Some((program, Level::Playing)));
        true
    }

    /// Moves what the player plays or watches between the TV and the whole display.
    pub fn fill_or_not(&mut self, now: Instant) -> bool {
        if self.game_plays() {
            self.game_on_tv ^= true;
        } else if self.watched(now).is_some() || self.has_controls() {
            self.channel_fills ^= true;
        } else {
            return false;
        }
        true
    }

    /// Fills the display with the channel, and gives the player its controls if it takes any.
    pub fn open(&mut self, now: Instant) -> bool {
        if self.take_controls(now) {
            self.channel_fills = true;
            return true;
        }
        self.fill_or_not(now)
    }

    /// The buttons that go back or leave take a watched channel off the display first.
    fn unfill(&mut self, now: Instant) -> bool {
        let fills = self.channel_fills && self.watched(now).is_some();
        self.channel_fills &= !fills;
        fills
    }

    /// View at a watched channel: the title does not see the pad until it is let go, as another button
    /// makes it a hotkey. Alone it takes the channel off the display, or is the title's if it does not
    /// fill it. Whether the title is not to see `slot`.
    fn view_waits(&mut self, slot: usize, pressed: u32, now: Instant) -> bool {
        let view = self.pads[slot] & PAD_VIEW != 0;
        match self.leaving_pads[slot] {
            None if pressed & PAD_VIEW == 0 || self.watched(now).is_none() => return false,
            None => self.leaving_pads[slot] = Some(false),
            Some(more) if view => self.leaving_pads[slot] = Some(more || pressed & !PAD_VIEW != 0),
            Some(more) => {
                self.leaving_pads[slot] = None;
                if !more && !self.unfill(now) {
                    self.tapped[slot] = Some(now);
                }
                self.keep_buttons();
            }
        }
        true
    }

    /// Whether the title is to see View down on `slot`, which waited until it was let go.
    pub fn is_tapped(&self, slot: usize, now: Instant) -> bool {
        self.tapped.get(slot).is_some_and(|&at| within(at, now, TAPPED))
    }

    /// What the player can leave with F1 or View, for the hint that says so.
    pub fn leaves(&self) -> Option<Leaves> {
        let fills = self.view().display.is_some();
        match self.has_controls() {
            true if fills => Some(Leaves::Filling),
            true => Some(Leaves::OnTv),
            false => fills.then_some(Leaves::Watched),
        }
    }

    /// The player leaves the program that has the controls: a channel plays on, a game waits.
    fn leave_playing(&mut self) -> Option<Release> {
        let to = |on: &On, level| on.clone().map(|(p, was)| (p, if was == Level::Playing { level } else { was }));
        let (game, channel) = (to(&self.game, Level::Paused), to(&self.channel, Level::Watching));
        self.set(game, channel)
    }

    /// The player's own way out: a channel is on the TV again too, whose buttons say what is next.
    fn let_go(&mut self) -> Option<Release> {
        self.channel_fills = false;
        self.leave_playing()
    }

    /// `handle` ends itself, or gives the controls back if it is a channel: that is the player's to
    /// change. What it held is let go at the next frame, never inside its own call.
    pub fn quit(&mut self, handle: u64) -> bool {
        if self.playing().is_some_and(|p| p.handle == handle && p.is_channel()) {
            let release = self.leave_playing();
            self.released.extend(release);
            return true;
        }
        let Some((program, _)) = self.game.clone().filter(|(p, _)| p.handle == handle) else {
            return false;
        };
        let told = self.told.len();
        self.told.retain(|(p, _)| !Arc::ptr_eq(p, &program));
        if self.told.len() < told {
            self.ended.push(program);
        }
        let release = self.set(None, self.channel.clone());
        self.released.extend(release);
        true
    }

    /// Whether the console's menu is up.
    pub fn at_menu(&self, now: Instant) -> bool {
        within(self.console.map(|(at, _)| at), now, LEFT_AFTER)
    }

    /// The game of ours the console's menu shows, and whether it waits where the player left it.
    pub fn page(&self) -> Option<(&Arc<Program>, bool)> {
        let page = self.page.as_ref()?;
        let paused = is(&self.game, page) && !self.game_plays();
        Some((page, paused))
    }

    /// The games the console's menu has after the title's own.
    pub fn games(&self) -> impl Iterator<Item = &Arc<Program>> {
        self.programs.iter().filter(|p| !p.is_channel())
    }

    /// Whether the console's menu shows one of ours and takes the player's input for it.
    fn on_page(&self, now: Instant) -> bool {
        self.page.is_some() && self.leaving.is_none() && !self.elsewhere && self.moves(now)
    }

    /// Moves in the console's menu, ours lying between the title's last game and its first, which
    /// follow each other there. False when the title is to move itself.
    fn turn(&mut self, by: isize, now: Instant) -> bool {
        const LAST: usize = GAMES - 1;
        let Some((read, game)) = self.console.filter(|_| self.moves(now)) else {
            return false;
        };
        let games: Vec<_> = self.games().cloned().collect();
        if self.leaving.is_some() || self.elsewhere || games.is_empty() {
            return false;
        }
        let Some(page) = &self.page else {
            let to = match (by > 0, game) {
                (true, LAST) => 0,
                (false, 0) => games.len() - 1,
                _ => return false,
            };
            if !within(Some(read), now, FRESH) {
                return false;
            }
            self.page = Some(games[to].clone());
            self.sound = Some(Sound::Move);
            return true;
        };
        let at = games.iter().position(|p| Arc::ptr_eq(p, page)).unwrap_or(0);
        if let Some(to) = at.checked_add_signed(by).and_then(|to| games.get(to)) {
            self.page = Some(to.clone());
            self.sound = Some(Sound::Move);
            return true;
        }
        if game == if by > 0 { 0 } else { LAST } {
            self.page = None;
            self.sound = Some(Sound::Move);
            self.keep_pads();
            return true;
        }
        self.leaving = Some((now, game));
        false
    }

    /// Starts the game the console's menu shows.
    fn play_page(&mut self) -> Option<Release> {
        let page = self.page.clone()?;
        self.sound = Some(Sound::Choose);
        self.keep_buttons();
        self.set(Some((page, Level::Playing)), self.channel.clone())
    }

    /// A key while no program has the controls.
    fn menu_key(&mut self, vk: u8, repeats: u16, now: Instant) -> Input {
        let by = match vk {
            VK_LEFT | b'A' => -1,
            VK_RIGHT | b'D' => 1,
            // What would move in the title's menu, or start its game, behind ours.
            VK_UP | VK_DOWN | b'W' | b'S' | VK_RETURN | VK_SPACE if self.on_page(now) => {
                let plays = repeats == 0 && matches!(vk, VK_RETURN | VK_SPACE);
                return Input::Taken(if plays { self.play_page() } else { None });
            }
            _ => return Input::Title,
        };
        if repeats > 0 {
            return if self.on_page(now) { Input::Taken(None) } else { Input::Title };
        }
        if self.turn(by, now) { Input::Taken(None) } else { Input::Title }
    }

    /// `slot`'s pad while no program has the controls: whether the title is not to see it, and what
    /// a program is to be told.
    fn menu_pad(&mut self, slot: usize, pad: &Pad, pressed: u32, now: Instant) -> Option<Option<Release>> {
        let moved = pad.left_x.abs().max(pad.left_y.abs()) > TOUCHED;
        let used = self.pads[slot] != 0 || moved;
        self.whole[slot] &= used;
        if self.whole[slot] {
            return Some(None);
        }
        if pressed & PAD_B != 0 && self.unfill(now) {
            self.keep_buttons();
            return None;
        }
        for (button, by) in [(PAD_DPAD_LEFT, -1), (PAD_DPAD_RIGHT, 1)] {
            if pressed & button != 0 {
                return self.turn(by, now).then_some(None);
            }
        }
        if !self.on_page(now) {
            return None;
        }
        if pressed & PAD_A != 0 {
            return Some(self.play_page());
        }
        const MOVES: u32 = PAD_DPAD_UP | PAD_DPAD_DOWN | PAD_DPAD_LEFT | PAD_DPAD_RIGHT | PAD_A;
        (moved || self.pads[slot] & MOVES != 0).then_some(None)
    }

    /// A key; `hotkey` if it is one of the TV's own, which no program gets.
    pub fn key(&mut self, vk: u8, down: bool, repeats: u16, hotkey: bool, now: Instant) -> Input {
        if !down {
            if !has_key(&self.held, vk) {
                return Input::Title;
            }
            set_key(&mut self.held, vk, false);
            return self.playing().cloned().map_or(Input::Title, Input::Program);
        }
        let Some(program) = self.playing().cloned() else {
            if matches!(vk, VK_ESCAPE | VK_F1) && repeats == 0 && self.unfill(now) {
                return Input::Taken(None);
            }
            return self.menu_key(vk, repeats, now);
        };
        if vk == VK_F1 {
            return Input::Taken(if repeats == 0 { self.let_go() } else { None });
        }
        // Held since before the program had the controls, or too early: not its press.
        if hotkey || !self.ready || (repeats > 0 && !has_key(&self.held, vk)) {
            return Input::Taken(None);
        }
        set_key(&mut self.held, vk, true);
        Input::Program(program)
    }

    pub fn mouse(&self, now: Instant) -> Input {
        match self.playing() {
            None if self.on_page(now) => Input::Taken(None),
            None => Input::Title,
            Some(_) if !self.ready => Input::Taken(None),
            Some(program) => Input::Program(program.clone()),
        }
    }

    /// `slot`'s pad now, and the buttons whoever gets it is not to see.
    pub fn pad(&mut self, slot: usize, pad: Option<&Pad>, now: Instant) -> (Input, u32) {
        if slot >= MAX_PAD_SLOTS {
            return (Input::Title, 0);
        }
        let buttons = pad.map_or(0, as_buttons);
        let pressed = buttons & !std::mem::replace(&mut self.pads[slot], buttons);
        self.kept[slot] &= buttons;
        let Some(program) = self.playing().cloned() else {
            if self.view_waits(slot, pressed, now) {
                return (Input::Taken(None), 0);
            }
            return match pad.and_then(|pad| self.menu_pad(slot, pad, pressed, now)) {
                Some(release) => (Input::Taken(release), 0),
                None => (Input::Title, self.kept[slot]),
            };
        };
        // View alone leaves, as it is let go; with another button it is a hotkey.
        let view = &mut self.leaving_pads[slot];
        if let Some(more) = view {
            *more |= pressed & !PAD_VIEW != 0;
            if buttons & PAD_VIEW != 0 {
                return (Input::Taken(None), 0);
            }
            if view.take() == Some(false) {
                return (Input::Taken(self.let_go()), 0);
            }
            self.keep_buttons();
        } else if pressed & PAD_VIEW != 0 {
            *view = Some(false);
            if self.given & (1 << slot) == 0 {
                return (Input::Taken(None), 0);
            }
            // It hears that all it held is let go.
            self.given &= !(1 << slot);
            return (Input::Program(program), ALL);
        }
        let given = self.given & (1 << slot) != 0;
        if !self.ready || (pad.is_none() && !given) {
            return (Input::Taken(None), 0);
        }
        // A pad that is gone is told once.
        self.given = self.given & !(1 << slot) | u32::from(pad.is_some()) << slot;
        (Input::Program(program), self.kept[slot])
    }

    /// One frame of the title: what programs that lost the controls are to be told.
    pub fn tick(&mut self, now: Instant, sight: Sight) -> Vec<Release> {
        let mut released = std::mem::take(&mut self.released);
        self.look(now, sight);
        released.extend(self.follow(now, sight.channel));
        released
    }

    fn look(&mut self, now: Instant, sight: Sight) {
        // The title was paused: what was in view then is again once it draws.
        if let Some(last) = self.ticked.replace(now)
            && now.saturating_duration_since(last) >= STILL
        {
            let (at_a_tv, at_menu) = (self.at_a_tv(last), self.at_menu(last));
            self.seen = self.seen.map(|seen| if at_a_tv { now } else { seen });
            self.console = self.console.map(|(read, game)| (if at_menu { now } else { read }, game));
        }
        self.seen = self.seen.max(sight.tv);
        self.buttons = sight.buttons;
        if sight.console.is_some_and(|(read, _)| self.console.is_none_or(|(had, _)| read > had)) {
            self.console = sight.console;
        }
        if let Some((since, from)) = self.leaving
            && (!within(Some(since), now, MOVES_WITHIN) || self.console.is_none_or(|(_, game)| game != from))
        {
            self.leaving = None;
            self.page = None;
        }
        if !self.at_menu(now) {
            self.page = None;
            self.leaving = None;
        }
    }

    /// The programs follow what the player looks at, and the channel the TV is on.
    fn follow(&mut self, now: Instant, channel: Option<u64>) -> Option<Release> {
        let game = self.game.clone().map(|(p, l)| (p, if self.at_menu(now) { l } else { Level::Paused }));
        let at_a_tv = self.at_a_tv(now);
        let on = channel.and_then(|c| self.programs.iter().find(|p| p.handle == c && p.is_channel())).cloned();
        let channel = on.map(|p| {
            let stays = is(&self.channel, &p) && at_a_tv;
            let level = self.channel.as_ref().filter(|_| stays).map_or(Level::Watching, |(_, level)| *level);
            (p, level)
        });
        // Over the display it would hide what the player turned to.
        let stays = self.buttons || channel.as_ref().is_some_and(|(_, level)| *level == Level::Playing);
        self.channel_fills &= stays && at_a_tv && channel.is_some();
        self.set(game, channel)
    }

    pub fn view(&self) -> View {
        let game = self.game.as_ref().filter(|_| self.game_plays()).map(|(p, _)| p.handle);
        let channel = self.channel.as_ref().map(|(p, _)| p.handle);
        View {
            channel,
            console: game.filter(|_| self.game_on_tv),
            display: if game.is_some() { game.filter(|_| !self.game_on_tv) } else { channel.filter(|_| self.channel_fills) },
        }
    }

    /// Whether the title stands still under a channel over the display: its pause menu is up.
    pub fn is_covered(&self, now: Instant) -> bool {
        !self.has_controls() && !self.moves(now)
    }

    /// What the programs have not been told yet, in order.
    pub fn news(&mut self) -> Vec<Tell> {
        let mut news: Vec<_> = self.ended.drain(..).map(|p| Tell(p, TV_OFF)).collect();
        let on: Vec<_> = [&self.game, &self.channel].into_iter().flatten().cloned().collect();
        let gone = self.told.iter().filter(|(p, _)| !on.iter().any(|(o, _)| Arc::ptr_eq(o, p)));
        news.extend(gone.map(|(p, _)| Tell(p.clone(), TV_OFF)));
        for (program, level) in &on {
            if self.told.iter().any(|(p, l)| Arc::ptr_eq(p, program) && l == level) {
                continue;
            }
            let state = match level {
                Level::Playing => TV_PLAYING,
                Level::Watching => TV_WATCHING,
                Level::Paused => TV_PAUSED,
            };
            news.push(Tell(program.clone(), state));
        }
        self.told = on;
        news
    }

    /// What [`Self::news`] gave has been told.
    pub fn heard(&mut self) {
        self.ready = self.knows();
    }
}
