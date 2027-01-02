//! The TV table (ABI v1.13): mods' games in the title's console and their channels on its TVs.
//!
//! A TV's channel is a movie the title draws alone into a 1920x1088 picture, whichever TV it is
//! on, so a channel of a mod's is painted over that picture ([`pengvin_vk::screens`]). [`channels`]
//! puts it among the title's channels, which the player goes through as ever, and tells when a TV is
//! on it. The title gives its console's menu a picture of its own, where [`console`] adds the mods'
//! games.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use pengvin_vk::screens::{self, Paint, Rect, ScreenWatch, Style, Wanted};
use pengvin_mod::Utf8;
use pengvin_mod::actions::{ActionDesc, ActionFn, ActionId, KeyChord, PadChord};
use pengvin_mod::input::{
    BLOCK_ALL_PAD, BLOCK_KEYBOARD, BLOCK_MOUSE, PAD_DPAD_DOWN, PAD_VIEW, Pad, VK_F6,
};
use pengvin_mod::overlay::Overlay;
use pengvin_mod::tv::{
    TV_ABOUT_MOST, TV_ART_MOST, TV_CHANNEL, TV_CONTROLS, TV_DETAIL_MOST, TV_HEIGHT, TV_NAME_MOST, TV_WIDTH, TvApi, TvProgram,
};

use super::actions::ActionRegistry;
use super::callbacks::Callbacks;
use super::input::InputState;
use super::menu::ToastQueue;
use super::native_watch::watch_builtin_for;

mod channels;
mod console;
mod core;
mod display;
mod picture;
mod rows;
mod saved;
mod sound;

pub use saved::{SavedHotkey, TvHotkeyCapture, reset_tv_hotkey, saved_tv_hotkey};

use self::channels::{Ring, Watching};
use self::console::{Console, Page};
use self::core::{ALL, Core, Input, Leaves, Program, Release, Sight, Tell, Telling, View};
use self::display::Display;
use self::picture::Image;
use self::rows::{Line, Row, Rows};
use self::sound::Sounds;

/// The TV's name among those that may hold the input focus.
pub(super) const FOCUS: usize = usize::MAX;
/// The TV's section in the Mods settings; no mod's name starts with a dot.
pub(super) const SECTION: &str = ".tv";
const MOST_PROGRAMS: usize = 64;
/// A TV drawn this recently is worth drawing for.
const IN_VIEW: Duration = Duration::from_millis(500);
/// For how many frames in a row the title's clock, in milliseconds, stands still once it is paused.
const STANDS: u32 = 3;
/// How long a hint is there, in milliseconds.
const HINT: u32 = 8000;
/// Told once at the console, until one of ours is found.
const MORE_GAMES: &str = "Scroll past the last game for more";
/// How loud a game at the console is, whose own games follow no TV's volume either.
const GAME_GAIN: f32 = 0.5;

/// `MISC::_PICK_NEXT_SCRIPT_AREA_ENTRY(place, channel)`: the channel after `channel` there.
const NEXT: u64 = 0x7924_F9AB_59D0_3AFB;
/// `MISC::_PICK_PREVIOUS_SCRIPT_AREA_ENTRY(place, channel)`.
const PREVIOUS: u64 = 0x5266_63DE_0590_F705;
/// `MISC::_TRY_GET_LOCATION_MEDIA_INFO(channel, details)`: whether there are any. They begin with the
/// channel's number.
const DETAILS: u64 = 0xE303_B820_846F_6E53;
/// `MISC::_TRY_GET_MATCHING_DISPLAY_MEDIA_WITH_FILTER(.., channel as the fifth, ..)`: the title looks
/// for a movie.
const LOOK_UP: u64 = 0x8B0C_FD21_E25B_51C4;
/// `GRAPHICS::_SET_BINK_MOVIE_FROM_HASH(..)`: the movie made.
const MAKE: u64 = 0x41A3_B779_106F_0024;
/// `GRAPHICS::_QUEUE_BINK_MOVIE_DISPLAY_MEDIA(movie, ..)`: the movie that follows it.
const QUEUE: u64 = 0xE0FC_B7D6_D18D_9593;
/// `GRAPHICS::_UPDATE_BINK_MOVIE_ON_ENTITY(entity: 2 words, _, movie)`: a TV shows a movie, or none.
const SHOW: u64 = 0xB385_BE27_CFC7_0B7A;
/// `GRAPHICS::_SET_ENTITY_BINK_MOVIE_AUDIO(movie, entity: 2 words, decibels: f32, _)`.
const HEAR: u64 = 0xF8D3_2A36_91B1_74F6;
/// `GRAPHICS::RELEASE_BINK_MOVIE(movie)`.
const RELEASE: u64 = 0x1F33_DC2C_833F_D48B;
/// `GRAPHICS::SET_BINK_MOVIE_VOLUME(movie, volume: f32)`, 0 to 1.
const SET_VOLUME: u64 = 0x1EB7_555E_8329_0BD6;

/// `GRAPHICS::SET_BINK_MOVIE_TIME(movie, time: f32)`: 0 is its start.
const SET_TIME: u64 = 0x68E6_0CFD_8037_E898;

/// `MISC::GET_GAME_TIMER()`: stands still while the title is paused.
const CLOCK: u64 = 0x582C_0998_B098_1713;

/// `PLAYER::PLAYER_PED_ID()`: 2 words, and `ENTITY::GET_ENTITY_COORDS(entity: 2 words, _)`.
const PLAYER: u64 = 0x6471_F11F_F69D_8A77;
const PLACE: u64 = 0x6C66_0BB2_5792_A0F9;
/// `ENTITY::DOES_ENTITY_EXIST(entity: 2 words)`.
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
/// How often the TVs that are on are looked for.
const LOOKED_FOR_EVERY: Duration = Duration::from_secs(1);

/// The script program that keeps each TV's channel for the player's save.
const KEEPS: u32 = 0x17CA_1D94;
/// Where the title's scripts are: the running one in a thread's block, its last call, that call's
/// program, and the program's number.
const RUNNING: u64 = 0x1478;
const LAST_CALL: u64 = 0x48;
const PROGRAM: u64 = 8;
const NUMBER: u64 = 0x10;

struct Unread;

impl ScreenWatch for Unread {
    fn read(&self, _: u64, _: &[u8]) {}
}

/// What is painted over the channel now.
struct Painter {
    /// The black behind a channel's picture, and that.
    ground: u64,
    picture: u64,
    view: View,
}

/// Our channels and the title's TVs.
#[derive(Default)]
struct Channels {
    ring: Ring,
    watching: Watching,
    /// The title's calls cannot all be followed: its TVs have only its own channels.
    unknown: bool,
    /// When its TVs were last looked for.
    looked_for: Option<Instant>,
}

pub(super) struct Tv {
    core: Mutex<Core>,
    display: Display,
    console: Console,
    sounds: Sounds,
    /// The game the display shows, 0 for none.
    on_display: AtomicU64,
    painter: Mutex<Painter>,
    channels: Mutex<Channels>,
    input: InputState,
    /// Held while an input is handed to a program, and while one that loses the controls is told:
    /// no press comes after its release.
    turn: Mutex<()>,
    /// Held while what follows the core is brought up to it: an older state never comes last.
    settling: Mutex<()>,
    /// The hotkey that fills the display.
    fill: AtomicU32,
    rows: Mutex<Rows>,
    line: Mutex<Line>,
    /// The list of buttons the title made last where a TV's is.
    list: AtomicU32,
    /// The gain of the channel the TV is on, an `f32`'s bits.
    gain: AtomicU32,
    next: AtomicU64,
    /// Whether there is anything to do each frame.
    used: AtomicBool,
    /// The title's clock at the last frame, and for how many frames it stood still.
    clock: Mutex<(u32, u32)>,
    /// The player used a pad last.
    on_pad: AtomicBool,
    /// How to leave the program that has the controls, as the player was told, and whether it filled
    /// the display then.
    leave_hint: Mutex<Option<(Leaves, String)>>,
    /// Whether the player was told [`MORE_GAMES`], and whether that is still to go.
    more_games: Mutex<(bool, bool)>,
}

/// What a mod lent of a program, checked and copied.
struct Given {
    desc: TvProgram,
    name: String,
    about: String,
    detail: String,
    art: Option<Image>,
    logo: Option<Image>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

impl Tv {
    pub fn new(input: InputState) -> Arc<Self> {
        Arc::new(Self {
            core: Mutex::default(),
            display: Display::default(),
            console: Console::default(),
            sounds: Sounds::default(),
            on_display: AtomicU64::new(0),
            painter: Mutex::new(Painter { ground: 0, picture: 0, view: View::default() }),
            channels: Mutex::default(),
            input,
            turn: Mutex::default(),
            settling: Mutex::default(),
            fill: AtomicU32::new(0),
            rows: Mutex::default(),
            line: Mutex::default(),
            list: AtomicU32::new(0),
            gain: AtomicU32::new(0),
            next: AtomicU64::new(1),
            used: AtomicBool::new(false),
            clock: Mutex::default(),
            on_pad: AtomicBool::new(false),
            leave_hint: Mutex::default(),
            more_games: Mutex::default(),
        })
    }

    /// Readies the TVs for the first program: the hotkey, the pictures and the title's calls.
    fn begin(self: &Arc<Self>, actions: &ActionRegistry) -> bool {
        let mut painter = lock(&self.painter);
        if painter.picture != 0 {
            return true;
        }
        let wanted = Wanted { width: TV_WIDTH, height: TV_HEIGHT, read: None, every: Duration::ZERO };
        painter.ground = screens::watch(wanted, Arc::new(Unread));
        painter.picture = screens::watch(wanted, Arc::new(Unread));
        if painter.ground == 0 || painter.picture == 0 || !self.console.begin() {
            screens::unwatch(std::mem::take(&mut painter.ground));
            screens::unwatch(std::mem::take(&mut painter.picture));
            return false;
        }
        drop(painter);
        // The title may call for as long as it runs, so this never goes.
        let user = Arc::into_raw(self.clone()) as usize;
        self.fill.store(register_fill(actions, Some(fill), user), Ordering::Release);
        let lists = [
            watch_builtin_for(rows::REGISTER, None, Some(list_made), user),
            watch_builtin_for(rows::PUT_TOGETHER, None, Some(text_made), user),
        ];
        if lists.contains(&0) {
            tracing::warn!("tv: this title's lists of buttons are not as known: what a channel takes is not shown");
        }
        let known = [
            watch_builtin_for(NEXT, Some(next_asked), None, user),
            watch_builtin_for(PREVIOUS, Some(next_asked), None, user),
            watch_builtin_for(DETAILS, Some(details_asked), None, user),
            watch_builtin_for(LOOK_UP, None, Some(movie_heard), user),
            watch_builtin_for(MAKE, None, Some(movie_heard), user),
            watch_builtin_for(QUEUE, None, Some(movie_heard), user),
            watch_builtin_for(SHOW, None, Some(movie_heard), user),
            watch_builtin_for(HEAR, None, Some(movie_heard), user),
            watch_builtin_for(RELEASE, None, Some(movie_heard), user),
            watch_builtin_for(SET_VOLUME, Some(volume_asked), None, user),
        ];
        if known.contains(&0) {
            lock(&self.channels).unknown = true;
            tracing::warn!("tv: this title's channels are not as known: mods' channels are not on its TVs");
        }
        if !self.sounds.follow(user, sound_ending, sound_heard) {
            tracing::info!("tv: this title's console menu cannot be followed: mods' games in it are silent");
        }
        self.used.store(true, Ordering::Release);
        true
    }

    /// The title's calls cannot be followed after all.
    pub fn unwatched(&self) {
        let mut channels = lock(&self.channels);
        (channels.unknown, channels.watching) = (true, Watching::default());
        drop(channels);
        self.sounds.lose();
    }

    /// Whether this mod has a program here.
    pub fn has_programs_of(&self, owner: usize) -> bool {
        lock(&self.core).programs().iter().any(|p| p.owner == owner)
    }

    /// Whether any mod has a program here.
    pub fn has_programs(&self) -> bool {
        !lock(&self.core).programs().is_empty()
    }

    fn add(self: &Arc<Self>, actions: &ActionRegistry, owner: usize, calls: &Arc<Callbacks>, given: Given) -> u64 {
        calls.install(|| {
            if lock(&self.core).programs().len() >= MOST_PROGRAMS || !self.begin(actions) {
                return 0;
            }
            let handle = self.next.fetch_add(1, Ordering::Relaxed);
            let Given { desc, name, about, detail, art, logo } = given;
            let channel = if desc.flags & TV_CHANNEL == 0 {
                0
            } else if let Some(channel) = self.new_channel(&name) {
                channel
            } else {
                return 0;
            };
            let program = Arc::new(Program {
                handle,
                owner,
                name,
                channel,
                about,
                detail,
                art,
                logo,
                desc,
                calls: calls.clone(),
                telling: Telling::default(),
                shown: AtomicU64::new(0),
                gone: AtomicBool::new(false),
            });
            let mut core = lock(&self.core);
            // Another mod may have added one since.
            if core.programs().len() >= MOST_PROGRAMS {
                drop(core);
                lock(&self.channels).ring.remove(channel);
                return 0;
            }
            core.add(program);
            handle
        })
    }

    /// A channel called `name` among the title's; `None` once there are more names than numbers.
    fn new_channel(&self, name: &str) -> Option<u32> {
        let mut channels = lock(&self.channels);
        let mut name = name.to_owned();
        loop {
            let id = crate::phone::new_label(&name)?;
            if !channels.ring.is_live(id) {
                channels.ring.add(id);
                return Some(id);
            }
            // Another mod's has the name: the space is not seen.
            name.push(' ');
        }
    }

    fn remove(&self, gone: impl Fn(&Program) -> bool) -> bool {
        let out = lock(&self.core).remove(gone);
        if !out.is_empty() {
            // The title may draw no more, and the mod wait for its thread to end.
            out.iter().for_each(|p| p.gone.store(true, Ordering::Release));
            self.display.wake();
            self.settle();
        }
        for program in &out {
            lock(&self.channels).ring.remove(program.channel);
            program.telling.stop();
        }
        !out.is_empty()
    }

    /// Takes a closing mod's programs out.
    pub fn close_owner(&self, owner: usize) {
        self.remove(|p| p.owner == owner);
    }

    /// Makes the focus and what is painted follow the core.
    fn settle(&self) {
        let _settling = lock(&self.settling);
        let (controls, view, page) = {
            let core = lock(&self.core);
            let page = core.page().map(|(game, paused)| {
                let games: Vec<_> = core.games().cloned().collect();
                let at = games.iter().position(|p| Arc::ptr_eq(p, game)).unwrap_or(0);
                let before = games[..at].iter().rev().take(console::GAMES - 1).cloned().collect();
                Page { game: game.clone(), before, paused }
            });
            (core.has_controls(), core.view(), page)
        };
        self.console.show(page);
        self.console.play(view.console);
        if controls {
            self.input.focus(FOCUS, true);
            self.input.block_title(FOCUS, BLOCK_KEYBOARD | BLOCK_MOUSE | BLOCK_ALL_PAD);
        } else {
            self.input.release_focus(FOCUS);
        }
        self.set_view(view);
    }

    fn set_view(&self, view: View) {
        let mut painter = lock(&self.painter);
        let was = std::mem::replace(&mut painter.view, view);
        self.on_display.store(view.display.unwrap_or(0), Ordering::Release);
        if was.channel == view.channel {
            return;
        }
        screens::paint(painter.picture, 0, picture::WHOLE, None);
        let ground = view.channel.map(|_| (picture::black(picture::WHOLE), Style::default()));
        screens::paint(painter.ground, 0, picture::WHOLE, ground);
    }

    /// Paints `fill`'s picture at `rect` if the TV is on `channel`, also once it is made.
    fn paint(&self, channel: u64, rect: Rect, fill: impl FnOnce(&mut [u8])) -> bool {
        if lock(&self.painter).view.channel != Some(channel) {
            return false;
        }
        let mut memory = screens::memory(Paint::bytes(rect, 0));
        fill(memory.bytes_mut());
        let painter = lock(&self.painter);
        painter.view.channel == Some(channel)
            && screens::paint(painter.picture, 0, rect, Some((memory, Style::default())))
    }

    fn drawn(&self) -> Option<Instant> {
        screens::last_drawn(lock(&self.painter).picture)
    }

    /// Silences the movies under our channels, and all of them while a game is on; on the script
    /// thread.
    fn silence(&self, game: bool) {
        let mut channels = lock(&self.channels);
        let Channels { ring, watching, .. } = &mut *channels;
        let volumes = watching.settle(ring, game);
        drop(channels);
        for (movie, volume) in volumes {
            set_volume(movie, volume);
        }
    }

    /// The program whose channel the player's TV is on: a home has more than one, and the title draws
    /// those in view.
    fn tuned(&self, now: Instant) -> Option<u64> {
        self.look_for_tvs(now);
        self.start_films_over(now);
        let several = {
            let mut channels = lock(&self.channels);
            let mut tvs = channels.watching.tvs(now);
            match (tvs.next(), tvs.next()) {
                (Some(one), Some(other)) => Ok([one, other].into_iter().chain(tvs).collect()),
                (one, _) => Err(one),
            }
        };
        // Without the lock: a mod may watch what this calls.
        let tv = several.map_or_else(|one| one, nearest)?;
        let (channel, gain) = lock(&self.channels).watching.channel(tv)?;
        self.gain.store(gain.to_bits(), Ordering::Release);
        lock(&self.core).programs().iter().find(|p| p.is_channel() && p.channel == channel).map(|p| p.handle)
    }

    /// Finds the TVs that are gone without having been turned off, as with another save.
    fn look_for_tvs(&self, now: Instant) {
        let tvs = {
            let mut channels = lock(&self.channels);
            if channels.looked_for.is_some_and(|at| now.saturating_duration_since(at) < LOOKED_FOR_EVERY) {
                return;
            }
            channels.looked_for = Some(now);
            channels.watching.all()
        };
        // Without the lock, as in `tuned`.
        for tv in tvs {
            let gone = call(EXISTS, &tv).is_some_and(|exists| exists as u8 == 0);
            lock(&self.channels).watching.found(tv, !gone);
        }
    }

    /// Keeps the title's films under our channels from ending.
    fn start_films_over(&self, now: Instant) {
        let films = {
            let mut channels = lock(&self.channels);
            let Channels { ring, watching, .. } = &mut *channels;
            watching.start_over(ring, now)
        };
        // Without the lock, as in `tuned`.
        for film in films {
            call(SET_TIME, &[u64::from(film), 0]);
        }
    }

    /// How the player gets out of what `leaves` says, on what they play with.
    fn leave_hint(&self, actions: &ActionRegistry, leaves: Leaves) -> String {
        let on_keys = !self.on_pad.load(Ordering::Relaxed);
        let on_pad = |chord| {
            ActionRegistry::format_pad_for_family(chord, super::active_pad_family(), rico::keyboard_events::switch_labels())
        };
        let leave = if on_keys { "F1".to_owned() } else { on_pad(PadChord::new(PAD_VIEW)) };
        let to = match leaves {
            Leaves::Watched => return format!("{leave}: back to the TV"),
            Leaves::Filling => "back to the TV",
            Leaves::OnTv => "full screen",
        };
        let fill = actions.get_binding(self.fill.load(Ordering::Acquire)).and_then(|(key, pad)| match on_keys {
            true => key.is_bound().then(|| ActionRegistry::format_key(key)),
            false => pad.is_bound().then(|| on_pad(pad)),
        });
        let fill = fill.map(|button| format!("  ·  {button}: {to}")).unwrap_or_default();
        format!("{leave}: leave{fill}")
    }

    /// One frame of the title, on the script thread. Tells the player how to leave while a program
    /// has the controls, and once what the console's menu has more.
    pub fn tick(&self, actions: &ActionRegistry, toasts: &ToastQueue) {
        if !self.used.load(Ordering::Acquire) {
            return;
        }
        // A display's frame is the one that takes its picture.
        if !self.has_overlay() {
            self.display.framed();
        }
        let now = Instant::now();
        let paused = self.is_paused();
        {
            let mut core = lock(&self.core);
            core.paused = paused;
            // What the player watched is as it was once the title goes on.
            if paused && !core.has_controls() {
                return;
            }
        }
        let channel = self.tuned(now);
        let list = self.list.load(Ordering::Acquire);
        let buttons = channel.is_some() && rows::are_a_tvs(list);
        let close_up = buttons && rows::are_close_up(list);
        let sight = Sight { tv: self.drawn(), channel, buttons, console: self.console.seen() };
        let row = if buttons { lock(&self.rows).pressed() } else { None };
        let turn = lock(&self.turn);
        let (released, rows, page, more_games, sound, game) = {
            let mut core = lock(&self.core);
            core.elsewhere = self.is_elsewhere();
            let released = core.tick(now, sight);
            match row {
                Some(Row::Use) => _ = core.take_controls(now),
                Some(Row::Fill) => _ = core.fill_or_not(now),
                Some(Row::Open) => _ = core.open(now),
                None => {}
            }
            let rows = match core.watched(now) {
                _ if core.has_controls() => rows::Wanted::Hidden,
                Some(_) if close_up => rows::Wanted::Open,
                Some(p) if p.desc.flags & TV_CONTROLS != 0 => rows::Wanted::UseAndFill,
                Some(_) => rows::Wanted::Fill,
                None => rows::Wanted::None,
            };
            let page = core.page().map(|(game, _)| game.clone());
            let more_games = core.at_menu(now) && page.is_none() && core.games().next().is_some();
            (released, rows, page, more_games, core.sound.take(), core.game_plays())
        };
        released.into_iter().for_each(Release::tell);
        drop(turn);
        lock(&self.rows).show(list, rows);
        lock(&self.line).show(list, page.as_ref().map(|game| (game.handle, game.name.as_str())));
        self.sounds.tick(now, sound, call);
        self.settle();
        self.silence(game);
        let news = lock(&self.core).news();
        let starts = news.iter().any(Tell::plays);
        news.into_iter().for_each(Tell::tell);
        let leaves = {
            let mut core = lock(&self.core);
            core.heard();
            core.leaves()
        };
        let mut hint = lock(&self.leave_hint);
        if starts || hint.as_ref().map(|(leaves, _)| *leaves) != leaves {
            if let Some((_, old)) = hint.take() {
                toasts.withdraw(&old);
            }
            *hint = leaves.map(|leaves| (leaves, self.leave_hint(actions, leaves)));
            if let Some((_, new)) = &*hint {
                toasts.push(new, HINT);
            }
        }
        drop(hint);
        let mut told = lock(&self.more_games);
        if more_games && !told.0 {
            toasts.push(MORE_GAMES, HINT);
            *told = (true, true);
        } else if !more_games && std::mem::take(&mut told.1) {
            toasts.withdraw(MORE_GAMES);
        }
    }

    /// Whether the title's pause menu or map is up, on the script thread: its scripts run on under it.
    fn is_paused(&self) -> bool {
        let Some(time) = call(CLOCK, &[]) else { return false };
        let mut clock = lock(&self.clock);
        *clock = (time as u32, if time as u32 == clock.0 { clock.1.saturating_add(1) } else { 0 });
        clock.1 >= STANDS
    }

    /// Whether a mod has the player's input.
    fn is_elsewhere(&self) -> bool {
        !matches!(self.input.focus_owner(), 0 | FOCUS)
    }

    fn core_for_input(&self) -> MutexGuard<'_, Core> {
        let mut core = lock(&self.core);
        core.elsewhere = self.is_elsewhere();
        core
    }

    /// Whether a press of the key is the TV's hotkey.
    fn is_hotkey(&self, actions: &ActionRegistry, vk: u8, modifiers: u8) -> bool {
        let bound = actions.get_binding(self.fill.load(Ordering::Acquire));
        bound.is_some_and(|(key, _)| key.is_bound() && key == KeyChord::new(vk, modifiers))
    }

    /// Hands a key on. Whether the TV took it from the title and its mods.
    pub fn key(&self, actions: &ActionRegistry, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
        if !self.used.load(Ordering::Acquire) {
            return false;
        }
        self.on_pad.store(false, Ordering::Relaxed);
        let _turn = lock(&self.turn);
        let hotkey = down && self.is_hotkey(actions, vk, modifiers);
        let input = self.core_for_input().key(vk, down, repeats, hotkey, Instant::now());
        self.hand_on(input, |p| p.key(vk, down, repeats, modifiers))
    }

    pub fn mouse(&self, buttons: u8, (dx, dy): (i32, i32), wheel: i32) -> bool {
        if !self.used.load(Ordering::Acquire) {
            return false;
        }
        let _turn = lock(&self.turn);
        let input = self.core_for_input().mouse(Instant::now());
        self.hand_on(input, |p| p.mouse(buttons, dx, dy, wheel))
    }

    /// Hands a pad's state on: the buttons the title and its mods are not to see, all of them
    /// while the TV has the controls. Presses View on it when they get that late.
    pub fn pad(&self, slot: usize, state: &mut Option<Pad>) -> u32 {
        if !self.used.load(Ordering::Acquire) {
            return 0;
        }
        let pad = *state;
        if pad.is_some_and(|pad| pad.buttons != 0) {
            self.on_pad.store(true, Ordering::Relaxed);
        }
        let _turn = lock(&self.turn);
        let now = Instant::now();
        let (input, kept, tapped) = {
            let mut core = self.core_for_input();
            let (input, kept) = core.pad(slot, pad.as_ref(), now);
            (input, kept, core.is_tapped(slot, now))
        };
        let mut given = pad.filter(|_| kept != ALL).unwrap_or_default();
        given.buttons &= !kept;
        if self.hand_on(input, |p| p.pad(slot as u32, &given)) {
            return u32::MAX;
        }
        if let Some(state) = state.as_mut().filter(|_| tapped) {
            state.buttons |= PAD_VIEW;
        }
        kept
    }

    fn hand_on(&self, input: Input, to: impl FnOnce(&Program)) -> bool {
        match input {
            Input::Title => return false,
            Input::Program(program) => to(&program),
            Input::Taken(release) => {
                release.into_iter().for_each(Release::tell);
                self.settle();
            }
        }
        true
    }

    fn program(&self, owner: usize, handle: u64) -> Option<Arc<Program>> {
        lock(&self.core).programs().iter().find(|p| p.handle == handle && p.owner == owner).cloned()
    }

    /// Waits for a frame of the title since the program's last picture.
    fn wait(&self, owner: usize, handle: u64, most: Duration) -> bool {
        self.program(owner, handle).is_some_and(|p| self.display.wait(p.shown.load(Ordering::Acquire), most, &p.gone))
    }

    fn show(&self, owner: usize, handle: u64, rgba: *const u8, stride: usize) -> bool {
        let Some(program) = self.program(owner, handle) else { return false };
        let (width, height) = (program.desc.width, program.desc.height);
        let row = width as usize * 4;
        let stride = if stride == 0 { row } else { stride };
        if rgba.is_null() || stride < row {
            return false;
        }
        // SAFETY: the mod lends `height` rows of `width` pixels, `stride` bytes apart.
        let row = |y: u32| unsafe { std::slice::from_raw_parts(rgba.add(y as usize * stride), row) };
        if self.on_display.load(Ordering::Acquire) == handle {
            program.shown.store(self.display.show(handle, &program.desc, row), Ordering::Release);
            return true;
        }
        if lock(&self.painter).view.console == Some(handle) {
            let painted = self.console.show_game(&program.desc, row);
            program.shown.store(self.display.frame(), Ordering::Release);
            return painted;
        }
        let rect = picture::place(&program.desc);
        let in_view = self.drawn().is_some_and(|at| at.elapsed() < IN_VIEW);
        let painted = in_view
            && self.paint(handle, rect, |out| {
                picture::scale(out, (rect.width, rect.height), (width, height), row);
            });
        // Also for a picture nobody sees: the program waits for a frame after it all the same.
        program.shown.store(self.display.frame(), Ordering::Release);
        painted
    }

    pub fn has_overlay(&self) -> bool {
        self.on_display.load(Ordering::Acquire) != 0
    }

    pub fn overlay(&self, surface: &Overlay) {
        let program = self.on_display.load(Ordering::Acquire);
        // The title's pause menu comes over a channel the player only watches.
        if program != 0 && !lock(&self.core).is_covered(Instant::now()) {
            self.display.draw(program, surface);
        }
    }

    fn leave(&self, owner: usize, handle: u64) -> bool {
        let left = {
            let mut core = lock(&self.core);
            if !core.programs().iter().any(|p| p.handle == handle && p.owner == owner) {
                return false;
            }
            core.quit(handle)
        };
        self.settle();
        left
    }

    fn gain(&self) -> f32 {
        if lock(&self.core).game_plays() { GAME_GAIN } else { f32::from_bits(self.gain.load(Ordering::Acquire)) }
    }
}

/// Makes the title's call `hash`, on the script thread: its result.
fn call(hash: u64, args: &[u64]) -> Option<u64> {
    super::natives::call(hash, args).map(|[result, ..]| result)
}

/// The same, for a result of 2 words.
fn call_for_two(hash: u64, args: &[u64]) -> Option<[u64; 2]> {
    super::natives::call(hash, args).map(|[a, b, ..]| [a, b])
}

/// The one of `things` nearest the player.
fn nearest(things: Vec<[u64; 2]>) -> Option<[u64; 2]> {
    let place = |[a, b]: [u64; 2]| {
        let [xy, z] = call_for_two(PLACE, &[a, b, 1])?;
        Some([xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits))
    };
    let player = place(call_for_two(PLAYER, &[])?)?;
    let away = |thing| place(thing).map_or(f32::MAX, |at| at.iter().zip(player).map(|(a, b)| (a - b).powi(2)).sum());
    things.into_iter().map(|thing| (thing, away(thing))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(thing, _)| thing)
}

fn set_volume(movie: u32, volume: f32) {
    let args = [u64::from(movie), u64::from(volume.to_bits())];
    call(SET_VOLUME, &args);
}

/// The TVs a built-in callback was registered with.
///
/// # Safety
/// `user` is what [`Tv::begin`] leaked.
unsafe fn tv<'a>(user: usize) -> &'a Tv {
    // SAFETY: as the caller promises.
    unsafe { &*(user as *const Tv) }
}

unsafe extern "C" fn fill(user: usize, _: ActionId) {
    // SAFETY: registered with it.
    let tv = unsafe { tv(user) };
    if !tv.is_elsewhere() && !crate::phone::holds() && lock(&tv.core).fill_or_not(Instant::now()) {
        tv.settle();
    }
}

/// The program of the script that runs on this thread.
fn running() -> Option<u32> {
    let read = |at: u64| {
        let mut word = [0; 8];
        pengvin_loader::title_read::read(at, &mut word).then(|| u64::from_le_bytes(word))
    };
    let block = pengvin_loader::title_read::title_tls_block() as u64;
    let thread = read((block != 0).then_some(block)?.checked_add(RUNNING)?)?;
    let program = read(read(thread.checked_add(LAST_CALL)?)?.checked_add(PROGRAM)?)?;
    read(program.checked_add(NUMBER)?).map(|number| number as u32)
}

/// The title makes a list of buttons.
unsafe extern "C" fn list_made(user: usize, _: u64, args: *const u64, argc: u32, results: *const u64) {
    // SAFETY: as in `next_asked`; the native left the list's number there.
    let (tv, args, list) = unsafe {
        (tv(user), given_args(args, argc), if results.is_null() { 0 } else { *results } as u32)
    };
    if args.first().is_some_and(|&kind| kind as u32 == rows::KIND) {
        tv.list.store(list, Ordering::Release);
        lock(&tv.line).new_list();
        // Also when it has the number of one that went, as with another save.
        *lock(&tv.rows) = Rows::default();
    }
}

/// The title puts a text together.
unsafe extern "C" fn text_made(user: usize, _: u64, args: *const u64, argc: u32, _: *const u64) {
    // SAFETY: as in `next_asked`.
    let (tv, args) = unsafe { (tv(user), given_args(args, argc)) };
    if let &[_, text, part, ..] = args
        && text as u32 == rows::CONSOLE
    {
        lock(&tv.line).made(part);
    }
}

/// The title goes to the next or previous channel.
unsafe extern "C" fn next_asked(user: usize, hash: u64, args: *const u64, argc: u32, results: *mut u64) -> bool {
    // SAFETY: watched with it, and the watch's own arguments.
    let (tv, args) = unsafe { (tv(user), given_args(args, argc)) };
    let &[place, from, ..] = args else { return false };
    // Without the lock: a mod may have hooked what this calls.
    let mut ring = {
        let channels = lock(&tv.channels);
        if channels.unknown || results.is_null() {
            return false;
        }
        channels.ring.clone()
    };
    let step = |native: u64| move |from: u32| call(native, &[place, from.into()]).map(|id| id as u32);
    let from = from as u32;
    let to = if hash == NEXT { ring.next(from, step(NEXT)) } else { ring.previous(from, step(NEXT), step(PREVIOUS)) };
    lock(&tv.channels).ring.found_join(&ring);
    if let Some(to) = to {
        // SAFETY: the native's first result.
        unsafe { *results = to.into() };
    }
    to.is_some()
}

/// The title asks for a channel's details: ours have another's. The save never hears of ours, and
/// keeps the title's usual channel.
unsafe extern "C" fn details_asked(user: usize, _: u64, args: *const u64, argc: u32, results: *mut u64) -> bool {
    // SAFETY: as in `next_asked`.
    let (tv, args) = unsafe { (tv(user), given_args(args, argc)) };
    let &[id, details, ..] = args else { return false };
    let Some(like) = lock(&tv.channels).ring.stands_for(id as u32).filter(|_| !results.is_null()) else {
        return false;
    };
    let had = running().is_some_and(|program| program != KEEPS)
        && call(DETAILS, &[like.into(), details]).is_some_and(|had| had as u8 != 0)
        && pengvin_loader::title_read::write(details as usize, &(id as u32).to_le_bytes());
    // SAFETY: the native's first result.
    unsafe { *results = had.into() };
    true
}

/// The title did something with the movies of its TVs. Of a word, the upper half is whatever was
/// there.
unsafe extern "C" fn movie_heard(user: usize, hash: u64, args: *const u64, argc: u32, results: *const u64) {
    // SAFETY: as in `next_asked`; a native that gives a result left it there.
    let (tv, args, result) = unsafe {
        (tv(user), given_args(args, argc), if results.is_null() { u64::MAX } else { *results } as u32)
    };
    let mut channels = lock(&tv.channels);
    if channels.unknown {
        return;
    }
    let (watching, now) = (&mut channels.watching, Instant::now());
    match (hash, args) {
        (LOOK_UP, &[_, _, _, _, channel, ..]) if result != 0 => watching.looked_up(channel as u32),
        (MAKE, &[film, ..]) => watching.made(film as u32, result),
        (QUEUE, &[movie, film, ..]) => watching.queued(movie as u32, film as u32, result),
        (SHOW, &[a, b, _, movie, ..]) => watching.shown([a, b], movie as u32, now),
        (HEAR, &[movie, a, b, decibels, ..]) => watching.heard([a, b], movie as u32, f32::from_bits(decibels as u32)),
        (RELEASE, &[movie, ..]) => watching.released(movie as u32, now),
        _ => {}
    }
}

/// The title sets a movie's volume: one under a channel of ours stays silent, its volume kept for
/// when that is gone.
unsafe extern "C" fn volume_asked(user: usize, _: u64, args: *const u64, argc: u32, _: *mut u64) -> bool {
    // SAFETY: as in `next_asked`.
    let (tv, args) = unsafe { (tv(user), given_args(args, argc)) };
    let &[movie, volume, ..] = args else { return false };
    let (movie, volume) = (movie as u32, f32::from_bits(volume as u32));
    let silent = {
        let mut channels = lock(&tv.channels);
        let Channels { ring, watching, .. } = &mut *channels;
        watching.volume(movie, volume, ring)
    };
    if silent {
        set_volume(movie, 0.0);
    }
    silent
}

/// A watched call's arguments.
///
/// # Safety
/// `args` holds `argc` words for as long as the call runs.
unsafe fn given_args<'a>(args: *const u64, argc: u32) -> &'a [u64] {
    // SAFETY: as the caller promises.
    if args.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(args, argc as usize) } }
}

unsafe extern "C" fn sound_ending(user: usize, hash: u64, args: *const u64, argc: u32, _: *mut u64) -> bool {
    // SAFETY: watched with it, and the watch's own arguments.
    let (tv, args) = unsafe { (tv(user), given_args(args, argc)) };
    tv.sounds.ending(hash, args, call);
    false
}

unsafe extern "C" fn sound_heard(user: usize, hash: u64, args: *const u64, argc: u32, results: *const u64) {
    // SAFETY: as in `sound_ending`; a native that gives a result left it there.
    unsafe {
        let result = if results.is_null() { u64::MAX } else { *results };
        tv(user).sounds.heard(hash, given_args(args, argc), result);
    }
}

// --- The table ---

/// # Safety
/// `ctx` must be the mod's pinned context address, live for every copy of the table.
pub(super) unsafe fn api(ctx: usize) -> TvApi {
    TvApi { ctx, add: add_ffi, remove: remove_ffi, show: show_ffi, leave: leave_ffi, volume: volume_ffi, wait: wait_ffi }
}

/// Registers the hotkey between the TV and the whole display; `user` is what `callback` gets.
fn register_fill(actions: &ActionRegistry, callback: Option<ActionFn>, user: usize) -> ActionId {
    let desc = ActionDesc {
        id: Utf8::new("fill"),
        label: Utf8::new("Full Screen"),
        description: Utf8::new("What you play or watch fills your display, or goes back to the TV."),
        default_key: KeyChord::new(VK_F6, 0),
        default_pad: PadChord::new(PAD_VIEW | PAD_DPAD_DOWN),
        // Away from a TV the key is the title's.
        consume: false,
        callback,
        user,
        ..ActionDesc::default()
    };
    // SAFETY: the strings are static, and `user` lives as long as `callback` may be called.
    unsafe { actions.register_builtin(SECTION, &desc, core::leaves_by) }
}

unsafe extern "C" fn add_ffi(ctx: usize, program: *const TvProgram) -> u64 {
    // SAFETY: `ctx` is the mod's own context, as the host gave it.
    let Some(c) = (unsafe { super::caller(ctx) }) else {
        return 0;
    };
    if program.is_null() || !program.is_aligned() {
        return 0;
    }
    // SAFETY: the leading `size` says how much the mod lends.
    if unsafe { (&raw const (*program).size).read() } < TvProgram::SIZE_V1_13 {
        return 0;
    }
    // SAFETY: `size` covers the v1.13 fields.
    let desc = unsafe { program.read() };
    // SAFETY: what it points to is lent for the call.
    let Some(given) = (unsafe { given(desc) }) else {
        return 0;
    };
    let handle = c.session.tv.add(&c.session.actions, c.owner(), &c.calls, given);
    // What a mod adds as it starts is recorded once all have started.
    if handle != 0 && c.calls.active() {
        super::saved_settings::note_tv(&c.session.root, &c.identity.id);
    }
    handle
}

/// Copies what `desc` lends, and takes it out of it. `None` for an unknown flag, or if any of it is
/// out of range.
///
/// # Safety
/// Its texts and artwork are as long as it says.
unsafe fn given(desc: TvProgram) -> Option<Given> {
    if desc.flags & !(TV_CHANNEL | TV_CONTROLS) != 0 {
        return None;
    }
    if !(1..=TV_WIDTH).contains(&desc.width) || !(1..=TV_HEIGHT).contains(&desc.height) {
        return None;
    }
    // SAFETY: as the caller promises.
    let text = |of: &Utf8, most: usize| {
        unsafe { of.text(most) }.filter(|t| !t.contains(char::is_control)).map(|t| t.trim().to_owned())
    };
    let image = |rgba: *const u8, (width, height): (u32, u32)| {
        if rgba.is_null() {
            return Some(None);
        }
        let sides = 1..=TV_ART_MOST;
        (sides.contains(&width) && sides.contains(&height)).then(|| {
            // SAFETY: as the caller promises.
            let bytes = unsafe { std::slice::from_raw_parts(rgba, width as usize * height as usize * 4) };
            Some(Image::new((width, height), bytes))
        })
    };
    Some(Given {
        name: text(&desc.name, TV_NAME_MOST).filter(|name| !name.is_empty())?,
        about: text(&desc.about, TV_ABOUT_MOST)?,
        detail: text(&desc.detail, TV_DETAIL_MOST)?,
        art: image(desc.art, (desc.art_width, desc.art_height))?,
        logo: image(desc.logo, (desc.logo_width, desc.logo_height))?,
        desc: TvProgram {
            name: Utf8::empty(),
            about: Utf8::empty(),
            detail: Utf8::empty(),
            art: std::ptr::null(),
            logo: std::ptr::null(),
            ..desc
        },
    })
}

unsafe extern "C" fn remove_ffi(ctx: usize, program: u64) -> bool {
    // SAFETY: as in `add_ffi`.
    let Some(c) = (unsafe { super::caller(ctx) }) else {
        return false;
    };
    c.session.tv.remove(|p| p.handle == program && p.owner == c.owner())
}

unsafe extern "C" fn show_ffi(ctx: usize, program: u64, rgba: *const u8, stride: u32) -> bool {
    // SAFETY: as in `add_ffi`.
    let Some(c) = (unsafe { super::caller(ctx) }) else {
        return false;
    };
    c.session.tv.show(c.owner(), program, rgba, stride as usize)
}

unsafe extern "C" fn leave_ffi(ctx: usize, program: u64) -> bool {
    // SAFETY: as in `add_ffi`.
    let Some(c) = (unsafe { super::caller(ctx) }) else {
        return false;
    };
    c.session.tv.leave(c.owner(), program)
}

unsafe extern "C" fn wait_ffi(ctx: usize, program: u64, most: u32) -> bool {
    // SAFETY: as in `add_ffi`.
    let Some(c) = (unsafe { super::caller(ctx) }) else {
        return false;
    };
    c.session.tv.wait(c.owner(), program, Duration::from_millis(most.into()))
}

unsafe extern "C" fn volume_ffi(ctx: usize) -> f32 {
    // SAFETY: as in `add_ffi`.
    unsafe { super::caller(ctx) }.map_or(0.0, |c| c.session.tv.gain())
}

const _: () = assert!(size_of::<TvProgram>() == TvProgram::SIZE_V1_13 as usize);
