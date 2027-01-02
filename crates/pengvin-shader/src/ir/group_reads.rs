//! Puts a mesh program's reads of title memory next to each other, so that a host whose compiler keeps their order
//! sends several before it waits for the first.
//!
//! First the short selections that hold such reads and otherwise pure work become straight code: a read whose lane
//! would not have come there goes to title address 0, which does not fault, and a select keeps the value the branch
//! would have kept. Then, inside each straight piece, the reads and what their addresses need are ordered by how
//! many reads they wait for. Nothing crosses a store to memory, a barrier, a call or an image access.

use std::collections::{HashMap, HashSet};

use super::builder::encode_string;
use super::ops::*;
use super::pure;

/// The longest selection, in instructions, that becomes straight code.
const LONGEST: usize = 400;
/// The same for a selection without a read: a longer one is cheaper to jump over.
const LONGEST_PURE: usize = 16;
/// Reads put together at a time.
const WINDOW: usize = 6;
/// Values a piece may keep alive at once after the reads moved, unless it did already.
const ALIVE: usize = 40;

const GLSL_MODF: u32 = 35;
const GLSL_FREXP: u32 = 51;

type Inst = Vec<u32>;

fn op(inst: &[u32]) -> u32 {
    inst[0] & 0xffff
}

fn make(op: u32, args: &[u32]) -> Inst {
    let mut inst = vec![((args.len() as u32 + 1) << 16) | op];
    inst.extend_from_slice(args);
    inst
}

struct Module {
    bound: u32,
    bool_ty: u32,
    u64_ty: u32,
    nowhere: u32,
    glsl: u32,
    /// Storage class and pointee of each pointer type.
    pointers: HashMap<u32, (u32, u32)>,
    /// Types `OpSelect` takes with a scalar condition.
    plain: HashSet<u32>,
    type_of: HashMap<u32, u32>,
    /// The address each pointer into title memory was made from.
    address_of: HashMap<u32, u32>,
    zeros: HashSet<u32>,
    constants: HashSet<u32>,
    /// Whole variables: two pointers into one array may name the same element, two of these never do.
    variables: HashSet<u32>,
    /// Pointers with an index that only the program knows, in bounds perhaps only where the program uses them.
    indexed: HashSet<u32>,
}

impl Module {
    fn new(bound: u32, insts: &[Inst]) -> Option<Self> {
        let glsl_name = encode_string("GLSL.std.450");
        let mut m = Self {
            bound,
            bool_ty: 0,
            u64_ty: 0,
            nowhere: 0,
            glsl: 0,
            pointers: HashMap::new(),
            plain: HashSet::new(),
            type_of: HashMap::new(),
            address_of: HashMap::new(),
            zeros: HashSet::new(),
            constants: HashSet::new(),
            variables: HashSet::new(),
            indexed: HashSet::new(),
        };
        for i in insts {
            match op(i) {
                OP_EXT_INST_IMPORT if i[2..] == glsl_name[..] => m.glsl = i[1],
                OP_TYPE_BOOL => m.bool_ty = i[1],
                OP_TYPE_INT if i[2] == 64 && i[3] == 0 => m.u64_ty = i[1],
                OP_TYPE_POINTER => {
                    m.pointers.insert(i[1], (i[2], i[3]));
                }
                OP_CONSTANT if i[1] == m.u64_ty && i[3..] == [0, 0] => m.nowhere = i[2],
                OP_VARIABLE | OP_ACCESS_CHAIN | OP_CONVERT_U_TO_PTR => {
                    m.type_of.insert(i[2], i[1]);
                    if op(i) == OP_CONVERT_U_TO_PTR {
                        m.address_of.insert(i[2], i[3]);
                    }
                }
                _ => {}
            }
            match op(i) {
                OP_CONSTANT => {
                    m.constants.insert(i[2]);
                    if i[3..].iter().all(|&word| word == 0) {
                        m.zeros.insert(i[2]);
                    }
                }
                OP_VARIABLE => {
                    m.variables.insert(i[2]);
                }
                OP_ACCESS_CHAIN
                    if m.indexed.contains(&i[3]) || i[4..].iter().any(|index| !m.constants.contains(index)) =>
                {
                    m.indexed.insert(i[2]);
                }
                _ => {}
            }
            if matches!(op(i), OP_TYPE_BOOL | OP_TYPE_INT | OP_TYPE_FLOAT | OP_TYPE_VECTOR) {
                m.plain.insert(i[1]);
            }
        }
        (m.bool_ty != 0 && m.nowhere != 0).then_some(m)
    }

    fn id(&mut self) -> u32 {
        self.bound += 1;
        self.bound - 1
    }

    fn class(&self, ptr: u32) -> u32 {
        self.type_of.get(&ptr).and_then(|t| self.pointers.get(t)).map_or(u32::MAX, |p| p.0)
    }

    fn pointee(&self, ptr: u32) -> u32 {
        self.pointers[&self.type_of[&ptr]].1
    }

    fn title_read(&self, i: &[u32]) -> bool {
        op(i) == OP_LOAD && self.class(i[3]) == SC_PHYSICAL_STORAGE_BUFFER
    }

    /// Whether `i` makes a pointer into title memory, from an address or from the start of one of `made`.
    fn makes_pointer(&self, i: &[u32], made: &HashSet<u32>) -> bool {
        op(i) == OP_CONVERT_U_TO_PTR
            || op(i) == OP_ACCESS_CHAIN && made.contains(&i[3]) && i[4..].iter().all(|index| self.zeros.contains(index))
    }

    /// Whether `ptr` is a whole variable of the function.
    fn local(&self, ptr: u32) -> bool {
        self.class(ptr) == SC_FUNCTION && self.variables.contains(&ptr)
    }

    /// Whether `i` can be made earlier without any effect but its result.
    fn movable(&self, i: &[u32]) -> bool {
        match op(i) {
            OP_LOAD => {
                i.get(4).is_none_or(|mask| mask & (MEM_ACCESS_VOLATILE | MEM_ACCESS_MAKE_POINTER_VISIBLE) == 0)
                    && (self.local(i[3])
                        || matches!(
                            self.class(i[3]),
                            SC_PHYSICAL_STORAGE_BUFFER | SC_INPUT | SC_PUSH_CONSTANT | SC_UNIFORM
                        ))
            }
            OP_STORE => i.len() == 3 && self.local(i[1]) && self.plain.contains(&self.pointee(i[1])),
            OP_CONVERT_U_TO_PTR => self.pointers.get(&i[1]).is_some_and(|p| p.0 == SC_PHYSICAL_STORAGE_BUFFER),
            OP_EXT_INST => i[3] == self.glsl && !matches!(i[4], GLSL_MODF | GLSL_FREXP),
            OP_PHI => false,
            OP_GROUP_NON_UNIFORM_INVERSE_BALLOT => true,
            OP_GROUP_NON_UNIFORM_BALLOT => false,
            op => pure(op) != 0,
        }
    }

    /// Whether `i` can also be made in a lane that would not have come to it. Reads of title memory go to address 0 there.
    fn harmless(&self, i: &[u32]) -> bool {
        self.movable(i) && (op(i) != OP_LOAD || self.title_read(i) || !self.indexed.contains(&i[3]))
    }
}

/// The pointer `ptr` to `address`, or to address 0 where `cond` is false.
fn switched(m: &mut Module, out: &mut Vec<Inst>, ty: u32, ptr: u32, address: u32, cond: u32) {
    let at = m.id();
    out.push(make(OP_SELECT, &[m.u64_ty, at, cond, address, m.nowhere]));
    out.push(make(OP_CONVERT_U_TO_PTR, &[ty, ptr, at]));
    m.address_of.insert(ptr, at);
}

/// One arm of a selection as straight code: its instructions, and the last value it stores to each variable.
fn arm(m: &mut Module, body: &[Inst], cond: u32) -> (Vec<Inst>, Vec<(u32, u32)>) {
    let mut out = Vec::with_capacity(body.len() + 4);
    let mut stored: Vec<(u32, u32)> = Vec::new();
    let mut made: HashSet<u32> = HashSet::new();
    for i in body {
        match op(i) {
            OP_STORE => match stored.iter_mut().find(|s| s.0 == i[1]) {
                Some(s) => s.1 = i[2],
                None => stored.push((i[1], i[2])),
            },
            OP_LOAD if stored.iter().any(|s| s.0 == i[3]) => {
                let value = stored.iter().find(|s| s.0 == i[3]).map_or(0, |s| s.1);
                out.push(make(OP_COPY_OBJECT, &[i[1], i[2], value]));
            }
            OP_CONVERT_U_TO_PTR => {
                made.insert(i[2]);
                switched(m, &mut out, i[1], i[2], i[3], cond);
            }
            // A pointer from before the selection keeps its address in lanes that do not come here.
            OP_LOAD if m.title_read(i) && !made.contains(&i[3]) => {
                let (ty, address) = (m.type_of[&i[3]], m.address_of[&i[3]]);
                let ptr = m.id();
                m.type_of.insert(ptr, ty);
                switched(m, &mut out, ty, ptr, address, cond);
                let mut read = i.clone();
                read[3] = ptr;
                out.push(read);
            }
            _ => {
                if m.makes_pointer(i, &made) {
                    made.insert(i[2]);
                }
                out.push(i.clone());
            }
        }
    }
    (out, stored)
}

/// Labels named by something other than a phi, and how often.
fn label_uses(insts: &[Inst]) -> HashMap<u32, u32> {
    let mut uses = HashMap::new();
    for i in insts {
        let named: &[u32] = match op(i) {
            OP_BRANCH => &i[1..2],
            OP_BRANCH_CONDITIONAL => &i[2..4],
            OP_SELECTION_MERGE => &i[1..2],
            OP_LOOP_MERGE => &i[1..3],
            OP_SWITCH => &i[2..],
            _ => &[],
        };
        for &label in named {
            *uses.entry(label).or_insert(0) += 1;
        }
    }
    uses
}

/// The arms of the selection whose merge instruction is at `at`, each with its label, and where its merge block starts.
fn arms(m: &Module, insts: &[Inst], at: usize, uses: &HashMap<u32, u32>) -> Option<(Vec<std::ops::Range<usize>>, usize)> {
    let branch = insts.get(at + 1)?;
    if op(&insts[at]) != OP_SELECTION_MERGE || op(branch) != OP_BRANCH_CONDITIONAL {
        return None;
    }
    let (merge, yes, no) = (insts[at][1], branch[2], branch[3]);
    if uses.get(&merge) != Some(&3) || yes == merge || yes == no {
        return None;
    }
    let mut out = Vec::new();
    let mut k = at + 2;
    for label in [yes, no] {
        if label == merge {
            continue;
        }
        if insts.get(k)?[..] != [(2 << 16) | OP_LABEL, label] || uses.get(&label) != Some(&1) {
            return None;
        }
        let start = k + 1;
        k = start;
        while m.harmless(insts.get(k)?) {
            k += 1;
        }
        if insts[k][..] != [(2 << 16) | OP_BRANCH, merge] {
            return None;
        }
        out.push(start..k);
        k += 1;
    }
    let length: usize = out.iter().map(|r| r.len()).sum();
    let mut reads = false;
    for range in &out {
        let mut made = HashSet::new();
        for i in &insts[range.clone()] {
            if m.makes_pointer(i, &made) {
                made.insert(i[2]);
            } else if m.title_read(i) {
                if !made.contains(&i[3]) && !m.address_of.contains_key(&i[3]) {
                    return None;
                }
                reads = true;
            }
        }
    }
    let longest = if reads { LONGEST } else { LONGEST_PURE };
    (length <= longest && insts.get(k)?[..] == [(2 << 16) | OP_LABEL, merge]).then_some((out, k))
}

/// Makes every selection straight that can be, inner ones first. Returns whether any was.
fn straighten(m: &mut Module, insts: &mut Vec<Inst>) -> bool {
    let uses = label_uses(insts);
    let mut out: Vec<Inst> = Vec::with_capacity(insts.len());
    let mut renamed: HashMap<u32, u32> = HashMap::new();
    let (mut at, mut label) = (0, 0);
    while at < insts.len() {
        if op(&insts[at]) == OP_LABEL {
            label = insts[at][1];
        }
        let Some((ranges, merge_at)) = arms(m, insts, at, &uses) else {
            out.push(std::mem::take(&mut insts[at]));
            at += 1;
            continue;
        };
        let merge = insts[at][1];
        let (cond, yes, no) = (insts[at + 1][1], insts[at + 1][2], insts[at + 1][3]);
        let (code, then) = arm(m, &insts[ranges[0].clone()], cond);
        out.extend(code);
        let mut other = Vec::new();
        if let Some(range) = ranges.get(1) {
            let not = m.id();
            out.push(make(OP_LOGICAL_NOT, &[m.bool_ty, not, cond]));
            let (code, stored) = arm(m, &insts[range.clone()], not);
            out.extend(code);
            other = stored;
        }
        let find = |list: &[(u32, u32)], var: u32| list.iter().find(|s| s.0 == var).map(|s| s.1);
        let vars: Vec<u32> =
            then.iter().map(|s| s.0).chain(other.iter().map(|s| s.0).filter(|&v| find(&then, v).is_none())).collect();
        for var in vars {
            let ty = m.pointee(var);
            let mut side = |m: &mut Module, value: Option<u32>| {
                value.unwrap_or_else(|| {
                    let old = m.id();
                    out.push(make(OP_LOAD, &[ty, old, var]));
                    old
                })
            };
            let (a, b) = (side(m, find(&then, var)), side(m, find(&other, var)));
            let picked = m.id();
            out.push(make(OP_SELECT, &[ty, picked, cond, a, b]));
            out.push(make(OP_STORE, &[var, picked]));
        }
        at = merge_at + 1;
        while op(&insts[at]) == OP_PHI {
            let phi = &insts[at];
            let from = |wanted: &dyn Fn(u32) -> bool| phi[3..].chunks_exact(2).find(|p| wanted(p[1])).map_or(0, |p| p[0]);
            let a = from(&|l| l == yes);
            let b = if no == merge { from(&|l| l != yes) } else { from(&|l| l == no) };
            out.push(make(OP_SELECT, &[phi[1], phi[2], cond, a, b]));
            at += 1;
        }
        renamed.insert(merge, label);
    }
    for i in out.iter_mut().filter(|i| op(i) == OP_PHI) {
        for parent in i[4..].iter_mut().step_by(2) {
            while let Some(&to) = renamed.get(parent) {
                *parent = to;
            }
        }
    }
    *insts = out;
    !renamed.is_empty()
}

/// The most values of the piece that are alive at once in this order. A value a variable takes counts to the end.
fn alive(piece: &[Inst], needs: &[Vec<usize>], order: &[usize]) -> usize {
    let mut last = vec![0; order.len()];
    for (at, &k) in order.iter().enumerate() {
        let end = if op(&piece[k]) == OP_STORE { order.len() - 1 } else { at };
        for &d in &needs[k] {
            last[d] = last[d].max(end);
        }
    }
    let mut ends = vec![0usize; order.len() + 1];
    let (mut now, mut most) = (0usize, 0);
    for (at, &k) in order.iter().enumerate() {
        now += 1;
        most = most.max(now);
        ends[last[k].max(at)] += 1;
        now -= ends[at];
    }
    most
}

/// The new order of one straight piece, if it has reads to put together.
fn order(m: &Module, piece: &[Inst]) -> Option<Vec<usize>> {
    let read: Vec<bool> = piece.iter().map(|i| m.title_read(i)).collect();
    if read.iter().filter(|&&r| r).count() < 2 {
        return None;
    }
    let mut made: HashMap<u32, usize> = HashMap::new();
    let mut stored: HashMap<u32, usize> = HashMap::new();
    let mut loaded: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut needs: Vec<Vec<usize>> = Vec::with_capacity(piece.len());
    for (k, i) in piece.iter().enumerate() {
        let store = op(i) == OP_STORE;
        // A literal that equals an id only adds a need that is not there.
        let mut need: Vec<usize> = i[if store { 1 } else { 3 }..].iter().filter_map(|id| made.get(id).copied()).collect();
        if store {
            need.extend(stored.insert(i[1], k));
            need.extend(loaded.remove(&i[1]).unwrap_or_default());
        } else {
            if op(i) == OP_LOAD && m.class(i[3]) == SC_FUNCTION {
                need.extend(stored.get(&i[3]));
                loaded.entry(i[3]).or_default().push(k);
            }
            made.insert(i[2], k);
        }
        needs.push(need);
    }
    let mut depth = vec![0u32; piece.len()];
    for k in 0..piece.len() {
        depth[k] = needs[k].iter().map(|&d| depth[d] + u32::from(read[d])).max().unwrap_or(0);
    }
    let mut feeds = read;
    for k in (0..piece.len()).rev() {
        if feeds[k] {
            for &d in &needs[k] {
                feeds[d] = true;
            }
        }
    }
    let mut front: Vec<usize> = (0..piece.len()).filter(|&k| feeds[k]).collect();
    front.sort_by_key(|&k| depth[k]);
    front.extend((0..piece.len()).filter(|&k| !feeds[k]));
    let before: Vec<usize> = (0..piece.len()).collect();
    (alive(piece, &needs, &front) <= ALIVE.max(alive(piece, &needs, &before))).then_some(front)
}

/// A program with a loop stays as it is: those are the large ones, which keep more in registers than they win.
pub(crate) fn group_reads(words: &mut Vec<u32>) {
    let mut insts: Vec<Inst> = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let len = (words[at] >> 16) as usize;
        insts.push(words[at..at + len].to_vec());
        at += len;
    }
    if insts.iter().any(|i| op(i) == OP_LOOP_MERGE) {
        return;
    }
    let Some(mut m) = Module::new(words[3], &insts) else {
        return;
    };
    while straighten(&mut m, &mut insts) {}

    let mut out = words[..5].to_vec();
    let mut piece: Vec<Inst> = Vec::new();
    let mut reads = 0;
    let mut inside = false;
    let flush = |piece: &mut Vec<Inst>, out: &mut Vec<u32>| {
        match order(&m, piece) {
            Some(order) => order.iter().for_each(|&k| out.extend_from_slice(&piece[k])),
            None => piece.iter().for_each(|i| out.extend_from_slice(i)),
        }
        piece.clear();
    };
    for i in insts {
        inside |= op(&i) == OP_FUNCTION;
        if inside && m.movable(&i) {
            if m.title_read(&i) {
                if reads == WINDOW {
                    flush(&mut piece, &mut out);
                    reads = 0;
                }
                reads += 1;
            }
            piece.push(i);
        } else {
            flush(&mut piece, &mut out);
            reads = 0;
            out.extend_from_slice(&i);
        }
    }
    flush(&mut piece, &mut out);
    out[3] = m.bound;
    *words = out;
}
