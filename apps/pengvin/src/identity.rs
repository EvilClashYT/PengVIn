use std::borrow::Cow;
use std::io::Write;
use std::net::Ipv6Addr;
use std::path::Path;

pub(crate) use pengvin_core::identity::{for_log, without_home};

pub(crate) const WITHHELD: char = '\0';

/// The kernel log without the network's traffic, addresses, serial numbers and the names of the user and the PC.
/// A name stays when `read` would no longer find the same in the log without it, such as a PC called `nouveau`.
pub(crate) fn without_private<T: PartialEq>(log: &[u8], read: impl Fn(&str) -> T) -> String {
    // A firewall's report of what it blocked, a security rule's with paths and programs, and network folders' servers.
    let blocked = |line: &str| ["SRC=", "DST=", " audit: ", " nfs: ", " CIFS: "].iter().any(|private| line.contains(private));
    let log = for_log(log);
    let log = String::from_utf8_lossy(&log);
    let mut cleaned = each_said(log.lines().filter(|line| !blocked(line)), |said| without_ids(&without_labels(said)));
    let found = read(&cleaned);
    let mut names = identity_secrets();
    names.extend(machine_id());
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    names.dedup();
    for name in names {
        let without = each_said(cleaned.lines(), |said| without_identity(said, std::slice::from_ref(&name)));
        if read(&without) == found {
            cleaned = without;
        }
    }
    cleaned.replace(WITHHELD, "[withheld]")
}

/// Changes what each line says and leaves its time.
fn each_said<'a>(lines: impl Iterator<Item = &'a str>, change: impl Fn(&str) -> String) -> String {
    lines
        .map(|line| {
            let (time, said) = line.split_at(line.find("kernel: ").map_or(0, |at| at + "kernel: ".len()));
            format!("{time}{}\n", change(said))
        })
        .collect()
}

/// Without the names people give their Bluetooth devices and disks, the country of a wireless card, and the options
/// the PC started with, which can hold all of them.
fn without_labels(said: &str) -> String {
    for start in ["ommand line: ", "ommand line parameters ", "ountry: ", "ountry code: ", "ountry code "] {
        if let Some((before, _)) = said.split_once(start) {
            return format!("{before}{start}{WITHHELD}");
        }
    }
    for (start, end) in [("input: ", " as /devices/virtual/"), ("BLUETOOTH HID", "] on "), ("device label ", " devid ")] {
        if let Some((before, rest)) = said.split_once(start)
            && let Some((_, after)) = rest.rsplit_once(end)
        {
            return format!("{before}{start}{WITHHELD}{end}{after}");
        }
    }
    said.to_owned()
}

/// Where the ID of one disk or card begins and ends in a word, such as in `luks-` or `GPU-` with one after it.
fn uuid(word: &str) -> Option<(usize, usize)> {
    const LENGTH: usize = 36;
    let bytes = word.as_bytes();
    let fits = |id: &[u8]| {
        id.iter().enumerate().all(|(at, byte)| if matches!(at, 8 | 13 | 18 | 23) { *byte == b'-' } else { byte.is_ascii_hexdigit() })
    };
    let at = bytes.windows(LENGTH).position(fits)?;
    Some((at, at + LENGTH))
}

/// A disk by its number, its name or its label: `eui.0123456789abcdef`, `/dev/disk/by-id/...`.
fn names_disk(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let number = ["eui.", "naa.", "wwn-", "nvme-eui.", "nqn."].iter().any(|kind| {
        word.strip_prefix(kind).is_some_and(|id| *kind == "nqn." || id.trim_start_matches("0x").bytes().take_while(u8::is_ascii_hexdigit).count() >= 12)
    });
    let named = ["by-id", "by-label", "by-partlabel", "by\\x2did", "by\\x2dlabel", "by\\x2dpartlabel"].iter().any(|by| word.contains(by));
    number || named
}

fn without_ids(said: &str) -> String {
    // A USB device's, and NVIDIA's for a card's board.
    for serial in ["SerialNumber: ", "Serial Number: "] {
        if let Some((before, _)) = said.split_once(serial) {
            return format!("{}{serial}{WITHHELD}", without_ids(before));
        }
    }
    let apart = |c: char| c.is_whitespace() || matches!(c, '=' | '(' | ')' | '[' | ']' | '"' | '\'' | ',' | ';' | '<' | '>');
    said.split_inclusive(apart)
        .map(|part| {
            let word = part.trim_end_matches(apart);
            let rest = &part[word.len()..];
            let bare = word.trim_end_matches([':', '.']);
            if names_disk(word) || bare.contains("::") && bare.parse::<Ipv6Addr>().is_ok() {
                return format!("{WITHHELD}{rest}");
            }
            let (mut kept, mut word) = (String::new(), word);
            while let Some((start, end)) = uuid(word) {
                kept.push_str(&word[..start]);
                kept.push(WITHHELD);
                word = &word[end..];
            }
            format!("{kept}{word}{rest}")
        })
        .collect()
}

/// The random ID Linux gave this PC when it was installed. Never written anywhere as it is.
fn machine_id() -> Option<String> {
    let root = crate::setup::tool::host();
    ["etc/machine-id", "var/lib/dbus/machine-id"].iter().find_map(|file| {
        let id = std::fs::read_to_string(root.join(file)).ok()?.trim().to_ascii_lowercase();
        (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && id.bytes().any(|b| b != b'0')).then_some(id)
    })
}

/// What tells this PC from others in logs, the same until Linux is installed again. It can't be turned back into the
/// ID it is made from: that is random and too long to guess, unlike the address of a network card.
pub(crate) fn pc_id() -> Option<String> {
    machine_id().map(|id| hashed(&id))
}

fn hashed(id: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(format!("PengVIn log ID 1\n{id}"));
    hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Cleans a log that another program writes itself, once this is dropped: also when that program failed.
pub(crate) struct Cleaned<'a>(pub(crate) &'a Path);

impl Drop for Cleaned<'_> {
    fn drop(&mut self) {
        if let Err(error) = clean_file(self.0) {
            tracing::warn!(%error, "Could not remove private data from a build log");
        }
    }
}

fn clean_file(path: &Path) -> std::io::Result<()> {
    let text = std::fs::read(path)?;
    let Cow::Owned(cleaned) = for_log(&text) else {
        return Ok(());
    };
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    file.write_all(&cleaned)?;
    file.as_file().set_permissions(std::fs::metadata(path)?.permissions())?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Marks each whole-word, case-insensitive occurrence of a secret as withheld; `zen` in `zen1` stays.
pub(crate) fn without_identity(text: &str, secrets: &[String]) -> String {
    let mut text = text.to_owned();
    let mut secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    // Longest first, so `arch.local` goes whole rather than leaving `.local` after `arch`.
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in secrets {
        if secret.is_empty() {
            continue;
        }
        loop {
            let lower = text.to_ascii_lowercase();
            let bytes = lower.as_bytes();
            let hit = lower.match_indices(secret).find(|&(start, _)| {
                (start == 0 || !bytes[start - 1].is_ascii_alphanumeric())
                    && bytes
                        .get(start + secret.len())
                        .is_none_or(|next| !next.is_ascii_alphanumeric())
            });
            match hit {
                Some((start, _)) => text.replace_range(start..start + secret.len(), &WITHHELD.to_string()),
                None => break,
            }
        }
    }
    text
}

pub(crate) fn identity_secrets() -> Vec<String> {
    let mut secrets: Vec<String> = ["USER", "LOGNAME", "HOSTNAME"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .collect();
    if let Ok(hostname) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        secrets.push(hostname);
    }
    let secrets: Vec<String> = secrets.into_iter().map(|text| text.trim().to_ascii_lowercase()).collect();
    let labels: Vec<String> = secrets
        .iter()
        .filter(|name| name.contains('.'))
        .flat_map(|name| name.split('.').map(str::to_owned))
        .collect();
    secrets
        .into_iter()
        .chain(labels)
        .filter(|text| !text.is_empty())
        .collect()
}
