use std::fmt::Write;

use pengvin_core::diagnostics::crash::Target;
use pengvin_linux::crash::external::Operation;
use pengvin_linux::mem::SPACE;
use pengvin_loader::TitleFrames;
use pengvin_profile::unwind::{RSP, Registers};

use super::modules::{Code, Modules};
use super::process::{Memory, Region, within};
use crate::run::plan::GAME_EXE;

const TIMESTAMP: u32 = 1_794_606_036;
const RSI: usize = 6;

const FREE_REFUSED: u64 = 0x3bf4;

const NODE_UPDATE: u64 = 0xc_7b00;
const NODE_UPDATED: u64 = 0xc_7b14;
const TREE_UPDATE: u64 = 0x4f6_23a0;
const TREE_SLOT: u64 = 0x10;

const TASK_POOL: u64 = 0x9fe_efc0;
const POOL_SIZE: u64 = 0x8;
const POOL_COUNT: u64 = 0xc;
const POOL_STATES: u64 = 0x28;
const POOL_LIVE: u64 = 0x30;

const INTERPRET: u64 = 0x3de_2550;
const INTERPRET_THREAD: u64 = 0x58;
const THREAD_INSTANCE: u64 = 0x8;
const THREAD_CALL: u64 = 0x48;
const THREAD_FIRST_CALL: u64 = 0x50;
const INSTANCE_PROGRAM: u64 = 0x270;
const CALL: u64 = 0x38;
const CALL_PROGRAM: u64 = 0x8;
const CALLS: u64 = 4;
const PROGRAM_NAME: u64 = 0x10;
const PROGRAM_MARK: u64 = 0x24;
const PROGRAM_CODE: u64 = 0xe8;
const LONGEST_PROGRAM: u64 = 1 << 24;

pub struct Title<'a> {
    base: u64,
    image: &'a TitleFrames,
    modules: &'a Modules,
    regions: &'a [Region],
    memory: Memory,
    frames: &'a [Registers],
}

impl<'a> Title<'a> {
    pub fn of(
        pid: i32,
        modules: &'a Modules,
        regions: &'a [Region],
        frames: &'a [Registers],
    ) -> Option<Self> {
        let (base, image) = modules.all().iter().find_map(|module| match &module.code {
            Code::Title(image) if module.name == GAME_EXE => Some((module.start, image)),
            _ => None,
        })?;
        (image.timestamp() == TIMESTAMP).then_some(())?;
        Some(Self {
            base,
            image,
            modules,
            regions,
            memory: Memory::of(pid)?,
            frames,
        })
    }

    pub fn notes(&self, mod_archives: bool) -> Vec<String> {
        let mut notes = self.freed();
        notes.extend(self.updated());
        notes.extend(self.script(mod_archives));
        notes
    }

    fn offset(&self, at: u64) -> Option<u64> {
        self.image.holds(at).then(|| at - self.base)
    }

    fn function(&self, index: usize) -> Option<u64> {
        let rip = self.frames.get(index)?.rip;
        let within = if index == 0 { rip } else { rip.checked_sub(1)? };
        self.image
            .function(within)
            .map(|(begin, _)| u64::from(begin))
    }

    fn task(&self, at: u64) -> Option<String> {
        let pool = self.memory.u64(self.base + TASK_POOL, 0)?;
        let into = at.checked_sub(self.memory.u64(pool, 0)?)?;
        let size = u64::from(self.memory.u32(pool, POOL_SIZE)?);
        let count = u64::from(self.memory.u32(pool, POOL_COUNT)?);
        let index = into.checked_div(size).filter(|&index| index < count)?;
        let live = self.memory.u32(pool, POOL_LIVE)?;
        let state = self
            .memory
            .u32(self.memory.u64(pool, POOL_STATES)?, 4 * index)?;
        let state = if state & live == live { "live" } else { "free" };
        Some(match into % size {
            0 => format!("task {index}, {state}"),
            inner => format!("task {index}+{inner:x}, {state}"),
        })
    }

    fn place(&self, at: u64) -> String {
        if let Some(offset) = self.offset(at) {
            return format!("title+{offset:x}");
        }
        if let Some(task) = self.task(at) {
            return task;
        }
        let stack = self
            .frames
            .first()
            .and_then(|frame| within(self.regions, frame.gpr[RSP]))
            .is_some_and(|stack| (stack.start..stack.end).contains(&at));
        match super::owner(self.regions, self.modules, at) {
            (Target::Null, _) => "null".to_owned(),
            (Target::Unmapped, _) => "unmapped".to_owned(),
            (Target::Module, name) if name.is_empty() => "in a mapped file".to_owned(),
            (Target::Module, name) => format!("in {name}"),
            _ if stack => "on the thread's stack".to_owned(),
            _ if SPACE.contains(&(at as usize)) => "title memory".to_owned(),
            _ => "memory outside the title's".to_owned(),
        }
    }

    fn pointer(&self, at: u64) -> String {
        if at >> 47 != 0 {
            let text = at
                .to_le_bytes()
                .iter()
                .all(|byte| (b' '..=b'~').contains(byte));
            let what = if text { "text" } else { "a value" };
            return format!("{what} that is no address");
        }
        let place = self.place(at);
        let holds = match self.memory.u64(at, 0) {
            None => return format!("{at:#x}: {place}"),
            Some(0) => "zeroed".to_owned(),
            Some(first) => match self.offset(first) {
                Some(class) => format!("class title+{class:x}"),
                None if within(self.regions, first).is_some() => "starts with a pointer".to_owned(),
                None => "no class".to_owned(),
            },
        };
        format!("{at:#x}: {place}, {holds}")
    }

    fn freed(&self) -> Vec<String> {
        let Some(frame) = self
            .frames
            .first()
            .filter(|frame| self.offset(frame.rip) == Some(FREE_REFUSED))
        else {
            return Vec::new();
        };
        let at = frame.gpr[RSI];
        let mut notes = vec![format!("Refused to free {}", self.pointer(at))];
        notes.extend(super::nearby_mapping(self.regions, at, Operation::Read));
        notes
    }

    fn updated(&self) -> Option<String> {
        let [_, node, above, ..] = self.frames else {
            return None;
        };
        (self.offset(node.rip) == Some(NODE_UPDATED)).then_some(())?;
        let owner = above.gpr[RSI];
        let from = match self.function(2)? {
            NODE_UPDATE => format!("child of {}", self.pointer(owner)),
            TREE_UPDATE => format!(
                "slot {} of its tree",
                self.memory.u32(owner, TREE_SLOT)? as i32
            ),
            _ => return None,
        };
        Some(format!("Updated {}; {from}", self.pointer(node.gpr[RSI])))
    }

    fn named(&self, program: u64) -> Option<Option<u32>> {
        let name = self.memory.u32(program, PROGRAM_NAME)?;
        let mark = self.memory.u32(program, PROGRAM_MARK)?;
        Some((mark.rotate_right(12) == name).then_some(name))
    }

    fn script(&self, mod_archives: bool) -> Option<String> {
        let at = (0..self.frames.len()).find(|&index| self.function(index) == Some(INTERPRET))?;
        let frame = &self.frames[at];
        let thread = self.memory.u64(frame.gpr[RSP], INTERPRET_THREAD)?;
        let instance = self.memory.u64(thread, THREAD_INSTANCE)?;
        let program = self.memory.u64(instance, INSTANCE_PROGRAM)?;
        let name = self.named(program)?;
        let Some(name) = name else {
            return Some("In a script of a mod".to_owned());
        };
        let mut text = format!("In script {name:#010x}");
        let first = self.memory.u64(thread, THREAD_FIRST_CALL)?;
        let last = self.memory.u64(thread, THREAD_CALL)?;
        let calls = (0..CALLS)
            .map_while(|depth| last.checked_sub(depth * CALL))
            .take_while(|&call| call >= first);
        for (depth, call) in calls.enumerate() {
            let Some((program, saved)) = self
                .memory
                .u64(call, CALL_PROGRAM)
                .zip(self.memory.u64(call, 0))
            else {
                break;
            };
            let Some((name, code)) = self
                .named(program)
                .zip(self.memory.u64(program, PROGRAM_CODE))
            else {
                break;
            };
            let running = frame.gpr[RSI].wrapping_sub(code);
            let offset = if at == 0 && depth == 0 && running < LONGEST_PROGRAM {
                running
            } else {
                saved.wrapping_sub(code)
            };
            let link = if depth == 0 { "at" } else { "from" };
            let _ = match name {
                Some(name) => write!(text, " {link} {name:#010x}+{offset:x}"),
                None => write!(text, " {link} unnamed+{offset:x}"),
            };
        }
        if mod_archives {
            text.push_str(", with archives of a mod");
        }
        Some(text)
    }
}
