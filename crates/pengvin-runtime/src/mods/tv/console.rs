//! Our games in the menu of the title's console.
//!
//! The title draws that menu alone into a square picture that its TV stretches to 16:9. The chosen
//! game's card has a white outline, which tells the menu from other pictures of that size and which
//! game is chosen. While one of ours is, its page is painted over the title's, made in the same
//! style: the bar along the top and the cards of the title's games are cut from its own picture. A
//! game played on the TV goes over that.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pengvin_canvas::font::{Font, atlases};
use pengvin_canvas::paint::{Align, Canvas, Colour};
use pengvin_vk::screens::{self, Paint, Rect, ScreenWatch, Style, Wanted};
use pengvin_mod::tv::{TV_HEIGHT, TV_WIDTH, TvProgram};

use super::core::Program;
use super::lock;
use super::picture::{Image, black, fit, place, scale};

/// The title's own games in the menu.
pub(super) const GAMES: usize = 3;

/// The menu's picture, each way.
const SIDE: u32 = 2048;
const S: usize = SIDE as usize;
/// How much wider than tall the TV shows a pixel of it.
const STRETCH: f32 = 16.0 / 9.0;

/// Where the title draws: the cards, all as large as the first, and the outline of the chosen one.
const CARD_LEFT: [f32; GAMES] = [33.0, 700.0, 1367.0];
const CARD_WIDTH: usize = 648;
const CARD_TOP: usize = 1600;
const CARD_HEIGHT: usize = 395;
const OUTLINE: f32 = 6.0;
const OUTLINE_TOP: u32 = 1588;
const UNDERLINE_TOP: usize = 2041;
/// The bar with the tabs and the player's picture.
const BAR_HEIGHT: u32 = 190;
/// The part of the bar that lies on black: the chosen tab glows there.
const TABS_RIGHT: usize = 236;
/// The player's picture in the bar: its middle and half its width and height.
const FACE: [f32; 4] = [1978.0, 119.0, 37.0, 65.0];
const TEXT_LEFT: i32 = 35;

const WHOLE: Rect = Rect { x: 0, y: 0, width: SIDE, height: SIDE };
/// Rows across the outline's upper edge.
const EDGE: Rect = Rect { x: 0, y: OUTLINE_TOP, width: SIDE, height: 6 };
const BAR: Rect = Rect { x: 0, y: 0, width: SIDE, height: BAR_HEIGHT };
const CARDS: Rect = Rect { x: 0, y: CARD_TOP as u32, width: SIDE, height: CARD_HEIGHT as u32 };
/// How often the title's own bar and cards are read.
const LOOKS_EVERY: Duration = Duration::from_millis(400);
/// How long after a page could not be painted it is tried again.
const AGAIN_AFTER: Duration = Duration::from_secs(1);

type Rgb = [u8; 3];

/// Which of the title's games is outlined in [`EDGE`]'s pixels; `None` if this is not the menu.
fn chosen(edge: &[u8]) -> Option<usize> {
    let pixels = edge.as_chunks::<4>().0;
    let white = |row: &[[u8; 4]], card: usize| {
        let left = CARD_LEFT[card] as usize + 40;
        let along = row[left..left + CARD_WIDTH - 80].iter().step_by(8);
        let (all, white) = along.fold((0, 0), |(all, white), p| (all + 1, white + u32::from(p[..3].iter().all(|&c| c > 225))));
        (white * 20 >= all * 19, white * 4 >= all)
    };
    pixels.as_chunks::<S>().0.iter().find_map(|row| {
        let cards: [_; GAMES] = std::array::from_fn(|card| white(row, card));
        let at = cards.iter().position(|&(outlined, _)| outlined)?;
        // A row that is white all along is a white picture's.
        cards.iter().enumerate().all(|(card, &(_, light))| card == at || !light).then_some(at)
    })
}

/// What is kept of the title's menu.
#[derive(Clone, Default)]
struct Look {
    /// The menu's screen, when it was last read and the game chosen then.
    screen: u64,
    seen: Option<(Instant, usize)>,
    /// The bar as last read, and the least light each of its pixels had behind any game: what
    /// stays light is the bar's own.
    bar: Vec<Rgb>,
    light: Vec<u8>,
    cards: Vec<Rgb>,
}

fn rgb(rgba: &[u8]) -> impl Iterator<Item = Rgb> {
    rgba.as_chunks::<4>().0.iter().map(|&[r, g, b, _]| [r, g, b])
}

impl Look {
    fn read(&mut self, part: Rect, screen: u64, rgba: &[u8]) {
        if part == EDGE {
            if let Some(game) = chosen(rgba) {
                self.screen = screen;
                self.seen = Some((Instant::now(), game));
            }
            return;
        }
        // The other parts only tell of the menu while it is up.
        let up = self.screen == screen && self.seen.is_some_and(|(at, _)| at.elapsed() < LOOKS_EVERY / 4);
        if !up {
            return;
        }
        if part == CARDS {
            self.cards = rgb(rgba).collect();
            return;
        }
        self.bar = rgb(rgba).collect();
        self.light.resize(self.bar.len(), u8::MAX);
        for (light, pixel) in self.light.iter_mut().zip(&self.bar) {
            *light = (*light).min(pixel.iter().copied().min().unwrap_or(0));
        }
    }
}

struct Reader {
    part: Rect,
    look: Arc<Mutex<Look>>,
}

impl ScreenWatch for Reader {
    fn read(&self, screen: u64, rgba: &[u8]) {
        lock(&self.look).read(self.part, screen, rgba);
    }
}

/// A page to show: the chosen game, those before it, and whether it is paused.
#[derive(Clone)]
pub(super) struct Page {
    pub game: Arc<Program>,
    /// Nearest first; the title's last game comes after them.
    pub before: Vec<Arc<Program>>,
    pub paused: bool,
}

impl PartialEq for Page {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.game, &other.game)
            && self.paused == other.paused
            && self.before.len() == other.before.len()
            && self.before.iter().zip(&other.before).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

#[derive(Default)]
struct Shown {
    watcher: u64,
    /// The watchers that lay a game over the page: the black behind it, and its picture.
    ground: u64,
    picture: u64,
    /// The game on the TV, and the screen that is.
    game: Option<(u64, u64)>,
    wanted: Option<Page>,
    /// The screen the page is painted on, 0 for none.
    on: u64,
    drawing: bool,
    /// When it could not be painted.
    failed: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Console {
    look: Arc<Mutex<Look>>,
    shown: Arc<Mutex<Shown>>,
}

impl Console {
    /// Watches for the menu. False if the watches are all taken.
    pub fn begin(&self) -> bool {
        let watch = |part: Rect, every: Duration| {
            let wanted = Wanted { width: SIDE, height: SIDE, read: Some(part), every };
            screens::watch(wanted, Arc::new(Reader { part, look: self.look.clone() }))
        };
        let watches = [watch(EDGE, Duration::ZERO), watch(BAR, LOOKS_EVERY), watch(CARDS, LOOKS_EVERY)];
        if watches.contains(&0) {
            watches.into_iter().for_each(|w| _ = screens::unwatch(w));
            return false;
        }
        let mut shown = lock(&self.shown);
        // Laid in the order they were made.
        [shown.watcher, shown.ground, shown.picture] = watches;
        true
    }

    /// When the menu was last seen, and which of the title's games was chosen.
    pub fn seen(&self) -> Option<(Instant, usize)> {
        lock(&self.look).seen
    }

    /// Has the TV ready for the pictures of `game`, or shows the menu.
    pub fn play(&self, game: Option<u64>) {
        let screen = lock(&self.look).screen;
        let to = game.map(|game| (game, screen));
        let mut shown = lock(&self.shown);
        let was = std::mem::replace(&mut shown.game, to);
        if was == to {
            return;
        }
        if let Some((_, screen)) = was {
            screens::paint(shown.picture, screen, WHOLE, None);
            screens::paint(shown.ground, screen, WHOLE, None);
        }
        if to.is_some() {
            screens::paint(shown.ground, screen, WHOLE, Some((black(WHOLE), Style::default())));
        }
    }

    /// Puts a picture of the game on the TV there, `row` giving its rows.
    pub fn show_game<'a>(&self, desc: &TvProgram, row: impl Fn(u32) -> &'a [u8]) -> bool {
        let Some(on) = lock(&self.shown).game else { return false };
        let rect = on_screen(place(desc));
        let mut memory = screens::memory(Paint::bytes(rect, 0));
        scale(memory.bytes_mut(), (rect.width, rect.height), (desc.width, desc.height), row);
        let shown = lock(&self.shown);
        shown.game == Some(on) && screens::paint(shown.picture, on.1, rect, Some((memory, Style::default())))
    }

    /// Shows `page` over the menu, or the title's own.
    pub fn show(&self, page: Option<Page>) {
        let screen = lock(&self.look).screen;
        let mut shown = lock(&self.shown);
        let again = shown.failed.is_some_and(|at| at.elapsed() >= AGAIN_AFTER);
        if shown.wanted == page && (shown.on == 0 || shown.on == screen) && !again {
            return;
        }
        shown.failed = None;
        if shown.on != 0 && (page.is_none() || shown.on != screen) {
            screens::paint(shown.watcher, shown.on, WHOLE, None);
            shown.on = 0;
        }
        shown.wanted = page;
        if shown.wanted.is_none() || std::mem::replace(&mut shown.drawing, true) {
            return;
        }
        // A page takes longer to draw than a frame may.
        let (look, to) = (self.look.clone(), self.shown.clone());
        let drawn = std::thread::Builder::new().name("console menu".into()).spawn(move || keep_drawing(&look, &to));
        if drawn.is_err() {
            (shown.drawing, shown.failed) = (false, Some(Instant::now()));
        }
    }
}

/// A place on a TV in the menu's picture, which the TV stretches.
fn on_screen(tv: Rect) -> Rect {
    let (x, y) = (|v: u32| v * SIDE / TV_WIDTH, |v: u32| v * SIDE / TV_HEIGHT);
    Rect { x: x(tv.x), y: y(tv.y), width: x(tv.width).max(1), height: y(tv.height).max(1) }
}

/// Draws the page wanted until that is the one shown.
fn keep_drawing(look: &Mutex<Look>, to: &Mutex<Shown>) {
    loop {
        let page = {
            let mut shown = lock(to);
            let Some(page) = shown.wanted.clone() else {
                shown.drawing = false;
                return;
            };
            page
        };
        // A copy: the title's frame waits for this lock.
        let look = lock(look).clone();
        let pixels = draw(&page, &look);
        let mut memory = screens::memory(Paint::bytes(WHOLE, 0));
        for (to, &[r, g, b]) in memory.bytes_mut().as_chunks_mut::<4>().0.iter_mut().zip(&pixels) {
            *to = [r, g, b, 255];
        }
        let mut shown = lock(to);
        if shown.wanted.as_ref() == Some(&page) {
            // The menu may have moved to another screen since the page before was painted.
            if shown.on != 0 && shown.on != look.screen {
                screens::paint(shown.watcher, shown.on, WHOLE, None);
                shown.on = 0;
            }
            if screens::paint(shown.watcher, look.screen, WHOLE, Some((memory, Style::default()))) {
                shown.on = look.screen;
            } else {
                shown.failed = Some(Instant::now());
            }
            shown.drawing = false;
            return;
        }
    }
}

fn mix(under: &mut Rgb, over: Rgb, part: f32) {
    for (under, over) in under.iter_mut().zip(over) {
        *under = (f32::from(*under) + (f32::from(over) - f32::from(*under)) * part + 0.5) as u8;
    }
}

/// 0 at `from`, 1 at `to`, smooth in between.
fn ease(from: f32, to: f32, at: f32) -> f32 {
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of the pixel at `x`, `y` a rectangle with round corners covers, `[left, top, width,
/// height]`; its corners are round on the TV.
fn covers([left, top, width, height]: [f32; 4], x: usize, y: usize) -> f32 {
    const ROUND: f32 = 8.0;
    let dx = ((x as f32 + 0.5 - left - width / 2.0).abs() - width / 2.0) + ROUND;
    let dy = ((y as f32 + 0.5 - top - height / 2.0).abs() - height / 2.0) / STRETCH + ROUND;
    let beyond = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - ROUND;
    (0.5 - beyond).clamp(0.0, 1.0)
}

/// The page, each row packed.
fn draw(page: &Page, look: &Look) -> Vec<Rgb> {
    let mut out = vec![[0; 3]; S * S];
    let game = &*page.game;
    background(&mut out, game.art.as_ref());
    logo(&mut out, game, [TEXT_LEFT as f32, 350.0, 770.0, 590.0], false);
    words(&mut out, page);

    // The chosen card is the last in view, those before it to its left.
    let last = GAMES - 1;
    let mut row = std::iter::once(game).chain(page.before.iter().map(|p| &**p));
    let mut titles = (0..GAMES).rev();
    glow(&mut out, CARD_LEFT[last]);
    for left in CARD_LEFT.into_iter().rev() {
        let place = [left, CARD_TOP as f32, CARD_WIDTH as f32, CARD_HEIGHT as f32];
        match row.next() {
            Some(game) => {
                match &game.art {
                    Some(art) => art.cover(place, 0..S, STRETCH, |x, y, color| mix(&mut out[y * S + x], color, 0.8 * covers(place, x, y))),
                    None => for_each(place, |x, y| mix(&mut out[y * S + x], [44, 48, 60], covers(place, x, y))),
                }
                logo(&mut out, game, inset(place, 0.2, 0.16), true);
            }
            None => {
                let card = titles.next().unwrap_or(0);
                if look.cards.len() == S * CARD_HEIGHT {
                    let from = CARD_LEFT[card] as usize;
                    for_each(place, |x, y| {
                        let color = look.cards[(y - CARD_TOP) * S + from + (x - left as usize)];
                        mix(&mut out[y * S + x], color, covers(place, x, y));
                    });
                }
            }
        }
        mirror(&mut out, left as usize);
    }
    outline(&mut out, CARD_LEFT[last]);
    bar(&mut out, look);
    out
}

/// The game's artwork, dark to the left, under the words, dimmed under the bar, and gone before the
/// cards.
fn background(out: &mut [Rgb], art: Option<&Image>) {
    const PLAIN: Rgb = [52, 57, 72];
    const AT_ONCE: usize = 8;
    const ROWS: usize = CARD_TOP / AT_ONCE;
    let across: Vec<f32> = (0..S).map(|x| ease(150.0, 1000.0, x as f32)).collect();
    let part = &|x: usize, y: usize| across[x] * (1.0 - ease(1340.0, 1590.0, y as f32)) * (0.4 + 0.6 * ease(60.0, 330.0, y as f32));
    let place = [0.0, 0.0, SIDE as f32, CARD_TOP as f32];
    std::thread::scope(|threads| {
        for (i, out) in out[..CARD_TOP * S].as_chunks_mut::<{ ROWS * S }>().0.iter_mut().enumerate() {
            let top = i * ROWS;
            threads.spawn(move || match art {
                Some(art) => art.cover(place, top..top + ROWS, STRETCH, |x, y, color| {
                    mix(&mut out[(y - top) * S + x], color, part(x, y));
                }),
                None => out.iter_mut().enumerate().for_each(|(at, pixel)| mix(pixel, PLAIN, part(at % S, top + at / S))),
            });
        }
    });
}

fn inset([x, y, w, h]: [f32; 4], across: f32, down: f32) -> [f32; 4] {
    [x + w * across, y + h * down, w * (1.0 - 2.0 * across), h * (1.0 - 2.0 * down)]
}

fn for_each([left, top, width, height]: [f32; 4], mut at: impl FnMut(usize, usize)) {
    for y in top.max(0.0) as usize..((top + height).ceil() as usize).min(S) {
        for x in left.max(0.0) as usize..((left + width).ceil() as usize).min(S) {
            at(x, y);
        }
    }
}

/// The game's logo in `place`, or its name; in the middle, or to the left of it.
fn logo(out: &mut [Rgb], game: &Program, place: [f32; 4], centered: bool) {
    let [left, top, width, height] = place;
    if let Some(logo) = &game.logo {
        let [x, y, w, h] = fit(logo.size, (width, height / STRETCH));
        let x = if centered { left + x } else { left };
        logo.draw([x, top + y * STRETCH, w, h * STRETCH], |x, y, [r, g, b, a]| {
            if x < S && y < S {
                mix(&mut out[y * S + x], [r, g, b], f32::from(a) / 255.0);
            }
        });
        return;
    }
    let mut lines = Text::new(width as usize, (height / STRETCH) as usize);
    let size = (width / lines.0.scaled_text_width(Font::Value, &game.name, 1.0).max(1) as f32).clamp(1.5, 4.5);
    let (x, align) = if centered { (width as i32 / 2, Align::Center) } else { (0, Align::Left) };
    let name = lines.0.fit_scaled_text(Font::Value, &game.name, f64::from(size), width as i32);
    lines.0.scaled_text(x, (height / STRETCH / 2.0 + 8.0 * size) as i32, Font::Value, f64::from(size), &name, WHITE, align);
    lines.lay(out, left as usize, top as usize);
}

const WHITE: Colour = Colour(255, 255, 255, 255);

/// Words in the TV's proportions, light on nothing, laid over the page stretched.
struct Text(Canvas);

impl Text {
    fn new(width: usize, height: usize) -> Self {
        let atlas = atlases().first().expect("the font has its scales");
        Self(Canvas::new(width, height, Colour(0, 0, 0, 255), atlas))
    }

    fn lay(&self, out: &mut [Rgb], left: usize, top: usize) {
        let Canvas { width, height, pixels, .. } = &self.0;
        for y in 0..(*height as f32 * STRETCH) as usize {
            let at = ((y as f32 + 0.5) / STRETCH - 0.5).max(0.0);
            let (upper, lower, part) = (at as usize, (at as usize + 1).min(height - 1), at.fract());
            for x in 0..*width {
                let light = |row: usize| f32::from(pixels[row * width + x][0]) / 255.0;
                let light = light(upper) + (light(lower) - light(upper)) * part;
                if light > 0.0 && top + y < S && left + x < S {
                    mix(&mut out[(top + y) * S + left + x], [255; 3], light);
                }
            }
        }
    }
}

/// `text` in at most `most` lines no wider than `width`.
fn lines(c: &Canvas, text: &str, size: f64, width: i32, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let longer = lines.last().map(|line| format!("{line} {word}"));
        match longer.filter(|l| lines.len() == most || c.scaled_text_width(Font::Value, l, size) <= width) {
            Some(longer) => *lines.last_mut().expect("it was made longer") = longer,
            None => lines.push(word.into()),
        }
    }
    lines.iter().map(|line| c.fit_scaled_text(Font::Value, line, size, width)).collect()
}

/// The game's name, what is said of it, and the line under that.
fn words(out: &mut [Rgb], page: &Page) {
    const TOP: usize = 1070;
    const WIDTH: i32 = 760;
    const NAME: f64 = 2.0;
    const ABOUT: f64 = 1.7;
    const DETAIL: f64 = 1.95;
    let game = &*page.game;
    let mut text = Text::new(WIDTH as usize, 260);
    let c = &mut text.0;
    let name = c.fit_scaled_text(Font::Value, &game.name, NAME, WIDTH);
    // Twice, a pixel apart: the title's is bold.
    c.scaled_text(0, 30, Font::Value, NAME, &name, WHITE, Align::Left);
    c.scaled_text(1, 30, Font::Value, NAME, &name, WHITE, Align::Left);
    let soft = Colour(255, 255, 255, 205);
    let mut baseline = 80;
    for line in lines(c, &game.about, ABOUT, WIDTH, 3) {
        c.scaled_text(0, baseline, Font::Value, ABOUT, &line, soft, Align::Left);
        baseline += 30;
    }
    let detail = match (page.paused, game.detail.is_empty()) {
        (true, true) => "Paused".to_owned(),
        (true, false) => format!("{}  ·  Paused", game.detail),
        (false, _) => game.detail.clone(),
    };
    let detail = c.fit_scaled_text(Font::Value, &detail, DETAIL, WIDTH);
    c.scaled_text(0, baseline + 24, Font::Value, DETAIL, &detail, soft, Align::Left);
    text.lay(out, TEXT_LEFT as usize, TOP);
}

/// The light above the chosen card.
fn glow(out: &mut [Rgb], left: f32) {
    let (right, bottom) = (left + CARD_WIDTH as f32, OUTLINE_TOP as f32);
    for_each([left - 50.0, bottom - 130.0, CARD_WIDTH as f32 + 100.0, 130.0], |x, y| {
        let (x_at, y_at) = (x as f32, y as f32);
        let across = ease(left - 50.0, left + 50.0, x_at) * (1.0 - ease(right - 50.0, right + 50.0, x_at));
        mix(&mut out[y * S + x], [255; 3], 0.2 * across * ease(bottom - 130.0, bottom + 30.0, y_at));
    });
}

/// The outline of the chosen card, and the line under it.
fn outline(out: &mut [Rgb], left: f32) {
    let top = OUTLINE_TOP as f32;
    let around = [left - OUTLINE, top, CARD_WIDTH as f32 + 2.0 * OUTLINE, CARD_HEIGHT as f32 + 2.0 * (CARD_TOP as f32 - top)];
    let within = [around[0] + 3.5, top + 5.5, around[2] - 7.0, around[3] - 11.0];
    for_each(around, |x, y| mix(&mut out[y * S + x], [255; 3], (covers(around, x, y) - covers(within, x, y)).max(0.0)));
    for_each([around[0], UNDERLINE_TOP as f32, around[2], 5.0], |x, y| out[y * S + x] = [255; 3]);
}

/// The card at `left` in the shelf under it, blurred along.
fn mirror(out: &mut [Rgb], left: usize) {
    const FROM: usize = CARD_TOP + CARD_HEIGHT + 8;
    const BLUR: usize = 12;
    for y in FROM..S {
        let source = (2 * (CARD_TOP + CARD_HEIGHT) - y - 4) * S + left;
        let row = out[source..source + CARD_WIDTH].to_vec();
        for x in 0..CARD_WIDTH {
            let near = &row[x.saturating_sub(BLUR)..(x + BLUR).min(CARD_WIDTH)];
            let sum = near.iter().fold([0u32; 3], |sum, p| std::array::from_fn(|i| sum[i] + u32::from(p[i])));
            let color = sum.map(|c| (c / near.len() as u32) as u8);
            mix(&mut out[y * S + left + x], color, 0.7 - 0.25 * (y - FROM) as f32 / (S - FROM) as f32);
        }
    }
}

/// The title's bar: what stays light behind every game, and the player's picture whole.
fn bar(out: &mut [Rgb], look: &Look) {
    for (at, (color, &light)) in look.bar.iter().zip(&look.light).enumerate() {
        let (x, y) = (at % S, at / S);
        let face = ((x as f32 - FACE[0]) / FACE[2]).hypot((y as f32 - FACE[1]) / FACE[3]);
        if face < 1.0 {
            mix(&mut out[at], *color, ((1.0 - face) * FACE[2]).min(1.0));
        } else if x < TABS_RIGHT {
            mix(&mut out[at], [255; 3], f32::from(light) / 255.0);
        } else {
            mix(&mut out[at], [255; 3], ease(150.0, 240.0, f32::from(light)));
        }
    }
}
