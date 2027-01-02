//! The rows of ours in the list of buttons the title shows at its TV: the title draws them, picks
//! their buttons for what the player holds, and tells when one is pressed. And the line under the
//! list at its console, which names the game.

use super::call;

/// `PLAYER::_REGISTER_INTERACTION_GROUP(kind, ..)`: a new list.
pub(super) const REGISTER: u64 = 0x4C94_1FA2_C856_14FE;
/// The kind of list a TV has. The couch before it has one as well.
pub(super) const KIND: u32 = 0xAF7C_55A7;
/// `PLAYER::_GET_PLAYER_GROUP_OPTION_BY_NAME(list, name)`: a row, 0 for none.
const FIND: u64 = 0xE6BE_ECFB_D2FD_1986;
/// `PLAYER::_ADD_INTERACTION_OPTION(list, name)`: the row, whose button goes with its name.
const ADD: u64 = 0xA484_B343_073A_BC02;
/// `PLAYER::_REQUEST_INTERACTION_GROUP_REMOVE_OPTION(list, name)`.
const REMOVE: u64 = 0x3F46_B351_D999_4B21;
/// `PLAYER::_SET_PLAYER_ACTION_PROMPT_LABEL(row, text)`.
const LABEL: u64 = 0x6377_BDA0_9140_EF83;
/// `PLAYER::_GRANT_INTERACTION(row)`: shows it.
const GRANT: u64 = 0x1E21_83CF_A847_6A5B;
/// `PLAYER::_HALT_INTERACTION_GROUP(list)`, and what ends that.
const HALT_LIST: u64 = 0xEE18_0F2C_60D9_9935;
const GRANT_LIST: u64 = 0x2BE0_C75F_0255_927C;
/// `PLAYER::_GET_LOCAL_PLAYER_INPUT_FOR_INTERACTION(row)`: the control its button is.
const CONTROL: u64 = 0x53D9_A003_883D_029E;
/// `PLAYER::_IS_INTERACTION_GROUP_VALID(list)`.
const IS_THERE: u64 = 0x930F_936E_10AE_013E;
/// `PLAYER::_GET_PLAYER_GROUP_NUM_ACTIONS(list)`, and the row at a place among those.
const ROWS: u64 = 0x446D_D3A2_6013_05CF;
const ROW_AT: u64 = 0xCA41_C9B9_C49C_CCF3;
/// `HUD::_CREATE_LOCALIZED_TEXT(_, text, parts)`: one of the title's texts with parts put in.
pub(super) const PUT_TOGETHER: u64 = 0x2383_CE86_E9D5_2467;
/// `PLAYER::_SET_PLAYER_ACTION_LABEL_FOR_HASH(row, text, line, _)`: what the lines around a row say.
const SAY: u64 = 0x1932_244C_80CF_42D2;
/// The line under the list.
const UNDER: u32 = 0x1425_3E66;
/// The text of that line at the console: “Console”, and the game as its part.
pub(super) const CONSOLE: u32 = 0x38B6_AFDA;
/// `PAD::IS_CONTROL_JUST_PRESSED(_, control)`.
const PRESSED: u64 = 0xE224_B6D0_A7FB_E8EF;

/// The title's row for the TV's channels: a list without it is not a TV's.
const CHANNELS: u32 = 0x10E2_0AB0;
/// Its row that hides the buttons, in the close-up only.
const HIDE: u32 = 0xC914_5053;

/// What a row of ours does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Row {
    Use,
    Fill,
    /// Both.
    Open,
}

/// The rows, the first on top. The close-up shows none of the second name, and there the left mouse
/// button, which fills the display from the couch, is the other's.
const ALL: [(Row, u32, &str); 3] =
    [(Row::Use, 0x4C05_9837, "Use"), (Row::Fill, 0x6ED8_30B6, "Full Screen"), (Row::Open, 0x4C05_9837, "Full Screen")];

/// Which rows the player is to see at the TV.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum Wanted {
    #[default]
    None,
    Fill,
    UseAndFill,
    Open,
    /// Not the title's either: a program has the controls.
    Hidden,
}

impl Wanted {
    fn has(self, row: Row) -> bool {
        match row {
            Row::Use => self == Self::UseAndFill,
            Row::Fill => matches!(self, Self::Fill | Self::UseAndFill),
            Row::Open => self == Self::Open,
        }
    }
}

/// On the script thread only.
#[derive(Default)]
pub(super) struct Rows {
    list: u32,
    shown: Wanted,
    /// The control of each row that is there.
    controls: [Option<u32>; ALL.len()],
}

/// Whether the player is at a TV whose buttons are in `list`, the newest there is: the title takes
/// it away once they leave.
pub(super) fn are_a_tvs(list: u32) -> bool {
    list != 0 && has(list, CHANNELS)
}

/// Whether the TV of `list` is seen close up.
pub(super) fn are_close_up(list: u32) -> bool {
    has(list, HIDE)
}

fn has(list: u32, name: u32) -> bool {
    call(FIND, &[list.into(), name.into()]).is_some_and(|row| row as u32 != 0)
}

fn is_there(list: u32) -> bool {
    list != 0 && call(IS_THERE, &[list.into()]).is_some_and(|there| there as u8 != 0)
}

impl Rows {
    /// Shows `wanted` in a TV's `list`: the title makes one for each of its views.
    pub fn show(&mut self, list: u32, wanted: Wanted) {
        if list != self.list {
            // The last one went with its rows.
            *self = Self { list, ..Self::default() };
        }
        if wanted == self.shown || !is_there(list) {
            return;
        }
        for ((row, name, text), control) in ALL.into_iter().zip(&mut self.controls) {
            match (wanted.has(row), control.is_some()) {
                (true, false) => *control = add(list, name, text),
                (false, true) => {
                    call(REMOVE, &[list.into(), name.into()]);
                    *control = None;
                }
                _ => {}
            }
        }
        match (self.shown == Wanted::Hidden, wanted == Wanted::Hidden) {
            (false, true) => _ = call(HALT_LIST, &[list.into()]),
            (true, false) => _ = call(GRANT_LIST, &[list.into()]),
            _ => {}
        }
        self.shown = wanted;
    }

    /// The row the player pressed in this frame.
    pub fn pressed(&self) -> Option<Row> {
        let hit = |control: &Option<u32>| {
            control.and_then(|control| call(PRESSED, &[0, control.into()])).is_some_and(|hit| hit as u8 != 0)
        };
        ALL.iter().zip(&self.controls).find(|(_, control)| hit(control)).map(|((row, ..), _)| *row)
    }
}

/// The control of the new row, unless the title has one of that name itself.
fn add(list: u32, name: u32, text: &str) -> Option<u32> {
    if has(list, name) {
        return None;
    }
    let text = crate::phone::new_label(text)?;
    let row = call(ADD, &[list.into(), name.into()]).filter(|&row| row as u32 != 0)? & u64::from(u32::MAX);
    call(LABEL, &[row, text.into()]);
    call(GRANT, &[row]);
    call(CONTROL, &[row]).map(|control| control as u32)
}

/// A script's array of one text's hash, as the title hands it to [`PUT_TOGETHER`].
type Part = [u64; 8];
const PART_COUNT: usize = 1;
const PART_START: usize = 5;
const PART_FIRST: usize = 6;
const PART_HASH: usize = 7;

/// The line under the console's list, on the script thread only.
#[derive(Default)]
pub(super) struct Line {
    /// The part the title last made it with, and ours of the same make: the text may look at it for
    /// as long as it is shown.
    titles: Option<Part>,
    part: Box<Part>,
    /// The program it names, 0 for the title's game.
    names: u64,
}

impl Line {
    /// The title made a new list, whose line it has yet to make.
    pub fn new_list(&mut self) {
        (self.titles, self.names) = (None, 0);
    }

    /// The title made the line with the part at `at`.
    pub fn made(&mut self, at: u64) {
        let mut bytes = [0; size_of::<Part>()];
        self.new_list();
        if at != 0 && pengvin_loader::title_read::read(at, &mut bytes) {
            let part: Part = std::array::from_fn(|word| u64::from_le_bytes(*bytes.as_chunks().0.get(word).unwrap_or(&[0; 8])));
            let is_known = part[PART_COUNT] as u32 == 1 && part[PART_START] == at + PART_FIRST as u64 * 8;
            self.titles = is_known.then_some(part);
        }
    }

    /// Names `game`, a program and what it is called, in the line of `list`, or the title's again.
    pub fn show(&mut self, list: u32, game: Option<(u64, &str)>) {
        let names = game.map_or(0, |(handle, _)| handle);
        let Some(titles) = self.titles.filter(|_| names != self.names && is_there(list)) else { return };
        *self.part = titles;
        self.part[PART_START] = (&raw const self.part[PART_FIRST]).addr() as u64;
        if let Some((_, name)) = game {
            let Some(name) = crate::phone::new_label(name) else { return };
            self.part[PART_HASH] = name.into();
        }
        self.names = names;
        let part = self.part.as_ptr().addr() as u64;
        let Some(text) = call(PUT_TOGETHER, &[0, CONSOLE.into(), part]) else { return };
        let rows = call(ROWS, &[list.into()]).unwrap_or(0) as u32;
        for row in (0..rows).filter_map(|at| call(ROW_AT, &[list.into(), at.into()])) {
            call(SAY, &[row & u64::from(u32::MAX), text, UNDER.into(), 0]);
        }
    }
}
