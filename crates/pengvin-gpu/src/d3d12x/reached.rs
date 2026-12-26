use std::collections::{HashMap, hash_map::Entry};
use std::fmt::Write as _;

use super::{fault, sync};
use crate::vk::reach::{self, Place, Queue, Unended};
use crate::vk::trail;

const NAMED: usize = 12;

#[derive(Default)]
struct Lists {
    title: HashMap<u64, u64>,
    generated: HashMap<usize, trail::Recording>,
}

fn generation(recording: &trail::Recording) -> String {
    let mark = |at: Option<u32>| at.map_or_else(|| "none".to_owned(), |n| n.to_string());
    let mut out = format!(
        "frame generation list {} reached mark {}, confirmed {} of {}",
        recording.number, mark(recording.reached), mark(recording.ended), recording.count,
    );
    for step in &recording.steps {
        let [_, name, part, _] = step.programs;
        let _ = write!(out, " {}:{}({part})", step.at, String::from_utf8_lossy(&name.to_be_bytes()));
    }
    out
}

fn name(of: &Unended, lists: &Lists) -> String {
    let kernel = of.kernel();
    if let Some((ref kernel, at, count)) = kernel
        && let Some(recording) = lists.generated.get(&of.cmd)
    {
        return format!("{}, past the start of DLSS kernel {kernel}, {at} of {count}", generation(recording));
    }
    let work = match sync::close_of(of.cmd) {
        Some(closed) => match lists.title.get(&closed) {
            Some(number) => format!("list {number}"),
            None => format!("list closed {closed}"),
        },
        None => "work of our own".into(),
    };
    match kernel {
        Some((kernel, at, count)) => format!("{work}, past the start of DLSS kernel {kernel}, {at} of {count}"),
        None => work,
    }
}

fn placed(unended: &[Unended], place: Place, lists: &Lists) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut left = 0;
    for of in unended.iter().filter(|of| of.place() == place) {
        let name = name(of, lists);
        if names.last() == Some(&name) {
            continue;
        }
        if names.len() < NAMED {
            names.push(name);
        } else {
            left += 1;
        }
    }
    let mut out = names.join(", ");
    if left != 0 {
        let _ = write!(out, " and {left} more");
    }
    out
}

fn told(queue: &Queue, unended: &[Unended], lists: &Lists) -> String {
    let Queue { family, index, sent, begun, ended, refused, .. } = *queue;
    let mut out = format!("queue {family}.{index}: {sent} command buffers sent, {begun} begun, {ended} ended");
    for (place, what) in [
        (Place::Begun, "the card was in"),
        (Place::Sent, "it had not begun"),
        (Place::Refused, "the kernel refused"),
    ] {
        let names = placed(unended, place, lists);
        if !names.is_empty() {
            let _ = write!(out, "; {what} {names}");
        }
    }
    if refused != 0 {
        let _ = write!(out, "; a send failed with: {}", std::io::Error::from_raw_os_error(refused.abs()));
    }
    out
}

pub(super) fn tell() {
    let queues = reach::queues();
    if queues.iter().all(|queue| queue.sent == 0) {
        return;
    }
    let mut lists = Lists::default();
    for recording in trail::recent() {
        if let Some(cmd) = recording.generator {
            lists.generated.insert(cmd, recording);
            continue;
        }
        if let Some(closed) = recording.closed
            && let Entry::Vacant(place) = lists.title.entry(closed)
        {
            place.insert(recording.number);
        }
    }
    let unended = reach::unended();
    for queue in queues.iter().filter(|queue| queue.sent != 0) {
        let own: Vec<Unended> = unended
            .iter()
            .filter(|of| (of.family, of.index) == (queue.family, queue.index))
            .copied()
            .collect();
        let text = told(queue, &own, &lists);
        tracing::error!("device fault: {text}");
        fault::note(format!("by the card's own count, {text}"));
    }
}
