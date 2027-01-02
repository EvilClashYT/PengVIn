//! A game's pictures over the whole display, drawn in the mods' overlay pass.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use pengvin_mod::overlay::Overlay;
use pengvin_mod::tv::TvProgram;

use super::{lock, picture};

/// A small picture is enlarged to about this size in whole steps, so its pixels stay squares when
/// the overlay smooths it to the display's size.
const ENLARGED: u32 = 1280;

#[derive(Default)]
struct Picture {
    program: u64,
    size: (u32, u32),
    /// Where it goes on a display of a size.
    shape: (u32, u32),
    rgba: Vec<u8>,
    number: u64,
}

/// The overlay's canvas, and the number of the picture on it.
#[derive(Default)]
struct Canvas {
    id: u32,
    size: (u32, u32),
    number: u64,
}

#[derive(Default)]
pub(super) struct Display {
    picture: Mutex<Picture>,
    /// The last picture's memory, for the next one.
    spare: Mutex<Vec<u8>>,
    canvas: Mutex<Canvas>,
    /// The title's frames, counted as each has taken its picture.
    frame: Mutex<u64>,
    framed: Condvar,
}

impl Display {
    pub fn frame(&self) -> u64 {
        *lock(&self.frame)
    }

    /// The title drew a frame.
    pub fn framed(&self) {
        *lock(&self.frame) += 1;
        self.framed.notify_all();
    }

    /// Waits for a frame after `shown`. False if none came within `most`, or once `gone` is set.
    pub fn wait(&self, shown: u64, most: Duration, gone: &AtomicBool) -> bool {
        let still = |frame: &mut u64| *frame == shown && !gone.load(Ordering::Acquire);
        let waited = self.framed.wait_timeout_while(lock(&self.frame), most, still);
        !waited.unwrap_or_else(|e| e.into_inner()).1.timed_out() && !gone.load(Ordering::Acquire)
    }

    /// Has those that wait look whether they are gone.
    pub fn wake(&self) {
        // Not between a look and the wait after it.
        drop(lock(&self.frame));
        self.framed.notify_all();
    }

    /// `program`'s picture from now on, of the rows `row` gives. The frame it came in.
    pub fn show<'a>(&self, program: u64, desc: &TvProgram, row: impl Fn(u32) -> &'a [u8]) -> u64 {
        let from = (desc.width, desc.height);
        let steps = (ENLARGED / from.0.max(from.1)).max(1);
        let size = (from.0 * steps, from.1 * steps);
        let mut spare = lock(&self.spare);
        spare.resize(size.0 as usize * size.1 as usize * 4, 0);
        picture::scale(&mut spare, size, from, row);
        let mut picture = lock(&self.picture);
        let number = picture.number + 1;
        let rgba = std::mem::take(&mut *spare);
        *spare = std::mem::replace(&mut *picture, Picture { program, size, shape: picture::shape(desc), rgba, number }).rgba;
        self.frame()
    }

    /// Covers the display with `program`'s last picture, black beside it.
    pub fn draw(&self, program: u64, surface: &Overlay) {
        let picture = lock(&self.picture);
        self.paint(program, surface, &picture);
        // With the picture held: one shown from here on is the next frame's.
        self.framed();
    }

    fn paint(&self, program: u64, surface: &Overlay, picture: &Picture) {
        let ctx = surface.ctx;
        let mut canvas = lock(&self.canvas);
        // SAFETY: `surface` and its calls are live for this pass; the picture is lent for the call.
        unsafe {
            (surface.rect)(ctx, 0.0, 0.0, surface.width, surface.height, 0.0, 0.0, 0.0, 1.0, 0.0);
            if picture.program != program {
                return;
            }
            let fill = |canvas: &Canvas| {
                (surface.canvas_update)(ctx, canvas.id, picture.rgba.as_ptr(), picture.rgba.len(), picture.size.0 * 4) != 0
            };
            if canvas.number != picture.number || canvas.id == 0 {
                if canvas.id == 0 || canvas.size != picture.size || !fill(&canvas) {
                    if canvas.id != 0 {
                        (surface.canvas_destroy)(ctx, canvas.id);
                    }
                    let id = (surface.canvas_create)(ctx, picture.size.0, picture.size.1);
                    *canvas = Canvas { id, size: picture.size, number: 0 };
                    if id == 0 || !fill(&canvas) {
                        return;
                    }
                }
                canvas.number = picture.number;
            }
            let [x, y, w, h] = picture::fit(picture.shape, (surface.width, surface.height));
            (surface.canvas_draw)(ctx, canvas.id, x, y, w, h, 1.0, 1.0, 1.0, 1.0);
        }
    }
}
