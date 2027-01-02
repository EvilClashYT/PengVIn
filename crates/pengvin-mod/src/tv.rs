//! ABI v1.13 TV: games a mod puts on the title's console, and channels on its TVs.
//!
//! A game follows the title's own in its console's menu, with its artwork and a few words, and
//! starts there as they do. A channel (`TV_CHANNEL`) is one more among those the player goes through
//! on any TV, under its own name, as loud as that TV. Either shows its pictures ([`TvApi::show`]) and
//! can be on the TV or fill the display, as the player likes. A game gets the keyboard, mouse and
//! pads in the title's place until the player leaves it; so does a channel with `TV_CONTROLS` once
//! the player uses it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use crate::Utf8;
use crate::input::Pad;

/// Not on. A program starts here, and is here again once the player goes to another channel or turns
/// the TV off; it need keep nothing.
pub const TV_OFF: u32 = 0;
/// On, with the controls.
pub const TV_PLAYING: u32 = 1;
/// A channel a TV is on, while the player has the controls.
pub const TV_WATCHING: u32 = 2;
/// A game the player left, to go on where it was when it is picked again.
pub const TV_PAUSED: u32 = 3;

/// `TvProgram::flags`: a channel of the title's TVs, on for as long as a TV is on it. A program
/// without it is a game in the console's menu.
pub const TV_CHANNEL: u32 = 1;
/// `TvProgram::flags`: a channel with something to control, which the player can use while watching
/// it. A game always has the controls.
pub const TV_CONTROLS: u32 = 2;

/// The largest picture, which is the TV's own.
pub const TV_WIDTH: u32 = 1920;
pub const TV_HEIGHT: u32 = 1088;
/// The most bytes of a program's name.
pub const TV_NAME_MOST: usize = 64;
/// The most bytes of `TvProgram::about` and `TvProgram::detail`.
pub const TV_ABOUT_MOST: usize = 240;
pub const TV_DETAIL_MOST: usize = 40;
/// The widest and tallest artwork.
pub const TV_ART_MOST: u32 = 2048;

/// A program, lent to `TvApi::add` for the call only; laid out as `pengvin_tv_program_t`. No control
/// characters in its texts. Its callbacks are to return at once: the title waits for them.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TvProgram {
    /// `size_of::<TvProgram>()`.
    pub size: u32,
    /// `TV_CHANNEL`, `TV_CONTROLS`, or 0.
    pub flags: u32,
    /// As the console's menu or the TV shows it: 1 to `TV_NAME_MOST` bytes.
    pub name: Utf8,
    /// The size of its pictures, at most `TV_WIDTH` x `TV_HEIGHT`. They are scaled to fill the
    /// TV's height or width, with black beside them.
    pub width: u32,
    pub height: u32,
    /// The shape the picture is shown in, such as 4 and 3 for a 320x200 game; both 0 for square
    /// pixels.
    pub shape_width: u32,
    pub shape_height: u32,
    /// What the console's menu says of a game, in at most three lines there; empty for nothing.
    pub about: Utf8,
    /// A few words under that, such as "Single Player".
    pub detail: Utf8,
    /// A picture behind the game's page in the console's menu and on its card there, cut to fill
    /// them: `art_height` packed rows of `art_width` RGBA pixels, alpha ignored, copied. The
    /// page's left is dark, under the logo and the words. Null for none.
    pub art: *const u8,
    pub art_width: u32,
    pub art_height: u32,
    /// The game's logo, over both, shown whole by its alpha; the name in its place if null.
    pub logo: *const u8,
    pub logo_width: u32,
    pub logo_height: u32,
    /// `TV_*`: where the program is now. On the script thread, where natives may be called.
    pub on_state: Option<unsafe extern "C" fn(user: usize, state: u32)>,
    /// A key, only while `TV_PLAYING`. Every press that came is followed by its release, also when
    /// the player leaves with it held. F1 leaves the program and never comes. On an input thread, or
    /// the script thread for what was held as the program lost the controls.
    pub on_key:
        Option<unsafe extern "C" fn(user: usize, vk: u8, down: bool, repeats: u16, modifiers: u8)>,
    /// The mouse, as `ModCallbacks::on_mouse` has it, only while `TV_PLAYING`. On an input thread.
    pub on_mouse: Option<unsafe extern "C" fn(user: usize, buttons: u8, dx: i32, dy: i32, wheel: i32)>,
    /// A pad's state each time the title asks for it, only while `TV_PLAYING`; all zero once when
    /// the player leaves. The View button leaves the program and never comes. Threads as `on_key`.
    pub on_pad: Option<unsafe extern "C" fn(user: usize, slot: u32, pad: *const Pad)>,
    pub user: usize,
}

impl TvProgram {
    /// The `size` of a v1.13 program: the smallest a host accepts, whatever this struct grows to.
    pub const SIZE_V1_13: u32 = 144;
}

/// Raw C-ABI v1.13 table for the title's TVs. Any thread.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TvApi {
    pub ctx: usize,
    /// Lists a program: a nonzero handle, or 0 if refused (a `size` below
    /// `TvProgram::SIZE_V1_13`, an unknown flag, a text, picture or artwork out of range, 64 programs
    /// of every mod together, or all of the 64 screen watchers taken, of which the first program
    /// takes 5). A mod's programs go when it shuts down.
    pub add: unsafe extern "C" fn(ctx: usize, program: *const TvProgram) -> u64,
    /// Takes one of this mod's programs out of the menu or the channels, and off the TV. Returns once none of its
    /// callbacks runs, or at once from inside any program's; none starts from then on. Not under a
    /// lock its callbacks wait for.
    pub remove: unsafe extern "C" fn(ctx: usize, program: u64) -> bool,
    /// Puts a picture on the TV: the program's `height` rows of `width` RGBA pixels, `stride` bytes
    /// apart (0: packed), alpha ignored. They are copied. False when the program is not on the TV
    /// or no TV is in view, so there is nobody to draw for.
    pub show: unsafe extern "C" fn(ctx: usize, program: u64, rgba: *const u8, stride: u32) -> bool,
    /// Ends the game that is on from its own side, as its Quit does: it is `TV_OFF` at the next frame,
    /// and the console's menu is back. A channel that plays gives the controls back. False when there
    /// is nothing to leave.
    pub leave: unsafe extern "C" fn(ctx: usize, program: u64) -> bool,
    /// The gain, 0 to 1, for the samples a program plays: the volume the player has the TV at for a
    /// channel, that of the console's games for a game.
    pub volume: unsafe extern "C" fn(ctx: usize) -> f32,
    /// Waits until the title has drawn a frame since the program's last `show`, or `most` ms went by;
    /// false if they did, and at once when the program is removed or its mod shuts down, also for one
    /// that waits already. A program that waits after each picture is as smooth as the title, and
    /// draws none that nobody sees. Not on the title's own threads.
    pub wait: unsafe extern "C" fn(ctx: usize, program: u64, most: u32) -> bool,
}

impl TvApi {
    /// A table whose calls all refuse; hosts fill the real one.
    pub fn unsupported(ctx: usize) -> Self {
        unsafe extern "C" fn add(_: usize, _: *const TvProgram) -> u64 {
            0
        }
        unsafe extern "C" fn one(_: usize, _: u64) -> bool {
            false
        }
        unsafe extern "C" fn show(_: usize, _: u64, _: *const u8, _: u32) -> bool {
            false
        }
        unsafe extern "C" fn volume(_: usize) -> f32 {
            0.0
        }
        unsafe extern "C" fn wait(_: usize, _: u64, _: u32) -> bool {
            false
        }
        Self { ctx, add, remove: one, show, leave: one, volume, wait }
    }
}

/// A game or app of a Rust mod: what [`TvProgram`]'s callbacks tell it.
pub trait Program: Send + Sync + 'static {
    /// One `TV_*`: where it is now. On the script thread, where natives may be called.
    fn state(&self, _state: u32) {}
    /// See [`TvProgram::on_key`].
    fn key(&self, _vk: u8, _down: bool, _repeats: u16, _modifiers: u8) {}
    /// See [`TvProgram::on_mouse`].
    fn mouse(&self, _buttons: u8, _dx: i32, _dy: i32, _wheel: i32) {}
    /// See [`TvProgram::on_pad`].
    fn pad(&self, _slot: u32, _pad: &Pad) {}
}

/// How a program is listed, and the size of its pictures.
#[derive(Clone, Copy, Debug, Default)]
pub struct Listing<'a> {
    pub name: &'a str,
    /// `TV_CHANNEL` for a channel, with `TV_CONTROLS` if the player can use it; 0 for a game.
    pub flags: u32,
    /// The width and height of its pictures, at most `TV_WIDTH` x `TV_HEIGHT`.
    pub size: (u32, u32),
    /// The shape they are shown in; both 0 for square pixels.
    pub shape: (u32, u32),
    /// See [`TvProgram::about`].
    pub about: &'a str,
    /// See [`TvProgram::detail`].
    pub detail: &'a str,
    /// The width, height and RGBA pixels of [`TvProgram::art`].
    pub art: Option<(u32, u32, &'a [u8])>,
    /// The same of [`TvProgram::logo`].
    pub logo: Option<(u32, u32, &'a [u8])>,
}

/// A program [`Tv::add`] listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
    id: u64,
    /// Of one of its pictures.
    bytes: u64,
}

/// Safe handle over [`TvApi`].
#[derive(Clone, Copy)]
pub struct Tv<'a> {
    pub(crate) api: &'a TvApi,
}

unsafe extern "C" fn on_state<P: Program>(user: usize, state: u32) {
    // SAFETY: `Tv::add` leaked a `P` there.
    let program = unsafe { &*(user as *const P) };
    let _ = catch_unwind(AssertUnwindSafe(|| program.state(state)));
}
unsafe extern "C" fn on_key<P: Program>(user: usize, vk: u8, down: bool, repeats: u16, modifiers: u8) {
    // SAFETY: as above.
    let program = unsafe { &*(user as *const P) };
    let _ = catch_unwind(AssertUnwindSafe(|| program.key(vk, down, repeats, modifiers)));
}
unsafe extern "C" fn on_mouse<P: Program>(user: usize, buttons: u8, dx: i32, dy: i32, wheel: i32) {
    // SAFETY: as above.
    let program = unsafe { &*(user as *const P) };
    let _ = catch_unwind(AssertUnwindSafe(|| program.mouse(buttons, dx, dy, wheel)));
}
unsafe extern "C" fn on_pad<P: Program>(user: usize, slot: u32, pad: *const Pad) {
    // SAFETY: as above; the host lends the pad for the call.
    let (program, pad) = unsafe { (&*(user as *const P), &*pad) };
    let _ = catch_unwind(AssertUnwindSafe(|| program.pad(slot, pad)));
}

/// The number of bytes of a picture.
fn bytes(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * 4
}

/// The pixels, width and height the host is given of `image`; `None` when they do not go together.
fn image(image: Option<(u32, u32, &[u8])>) -> Option<(*const u8, u32, u32)> {
    let Some((width, height, rgba)) = image else {
        return Some((std::ptr::null(), 0, 0));
    };
    (rgba.len() as u64 == bytes(width, height)).then_some((rgba.as_ptr(), width, height))
}

impl Tv<'_> {
    /// Lists `program`, which is kept until the title closes. See [`TvApi::add`].
    pub fn add<P: Program>(&self, listing: &Listing<'_>, program: Arc<P>) -> Option<Handle> {
        let (art, art_width, art_height) = image(listing.art)?;
        let (logo, logo_width, logo_height) = image(listing.logo)?;
        let (width, height) = listing.size;
        let user = Arc::into_raw(program);
        let desc = TvProgram {
            size: size_of::<TvProgram>() as u32,
            flags: listing.flags,
            name: Utf8::new(listing.name),
            width,
            height,
            shape_width: listing.shape.0,
            shape_height: listing.shape.1,
            about: Utf8::new(listing.about),
            detail: Utf8::new(listing.detail),
            art,
            art_width,
            art_height,
            logo,
            logo_width,
            logo_height,
            on_state: Some(on_state::<P>),
            on_key: Some(on_key::<P>),
            on_mouse: Some(on_mouse::<P>),
            on_pad: Some(on_pad::<P>),
            user: user as usize,
        };
        // SAFETY: `desc` and what it lends live across the call; the host copies them.
        let id = unsafe { (self.api.add)(self.api.ctx, &desc) };
        if id == 0 {
            // SAFETY: from `into_raw` above, and the host kept nothing of it.
            drop(unsafe { Arc::from_raw(user) });
        }
        (id != 0).then_some(Handle { id, bytes: bytes(width, height) })
    }

    /// See [`TvApi::remove`].
    pub fn remove(&self, program: Handle) -> bool {
        // SAFETY: plain values.
        unsafe { (self.api.remove)(self.api.ctx, program.id) }
    }

    /// Puts a picture on the TV, `rgba` its packed rows. False for any other size than the program's,
    /// and as [`TvApi::show`] says.
    pub fn show(&self, program: Handle, rgba: &[u8]) -> bool {
        // SAFETY: `rgba` holds a whole picture; the host copies it before returning.
        rgba.len() as u64 == program.bytes
            && unsafe { (self.api.show)(self.api.ctx, program.id, rgba.as_ptr(), 0) }
    }

    /// Waits, at most `most_ms`, for the title to draw a frame since the program's last picture.
    /// See [`TvApi::wait`].
    pub fn wait(&self, program: Handle, most_ms: u32) -> bool {
        // SAFETY: plain values.
        unsafe { (self.api.wait)(self.api.ctx, program.id, most_ms) }
    }

    /// See [`TvApi::leave`].
    pub fn leave(&self, program: Handle) -> bool {
        // SAFETY: plain values.
        unsafe { (self.api.leave)(self.api.ctx, program.id) }
    }

    /// See [`TvApi::volume`].
    pub fn volume(&self) -> f32 {
        // SAFETY: a plain value.
        unsafe { (self.api.volume)(self.api.ctx) }
    }
}
