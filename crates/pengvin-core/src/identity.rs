use std::borrow::Cow;
use std::ffi::OsStr;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::LazyLock;

/// The home folder by each of its paths, and the names it and the user have. Longest first.
struct Home {
    paths: Vec<Vec<u8>>,
    users: Vec<Vec<u8>>,
}

static HOME: LazyLock<Home> = LazyLock::new(|| {
    let home = crate::paths::home();
    let homes = [home.canonicalize().unwrap_or_else(|_| home.clone()), home];
    let names = homes.iter().filter_map(|home| home.file_name().map(OsStr::to_owned)).chain(std::env::var_os("USER"));
    let longest_first = |mut all: Vec<Vec<u8>>| {
        all.sort_by_key(|one| std::cmp::Reverse(one.len()));
        all
    };
    Home {
        users: longest_first(names.map(OsStringExt::into_vec).filter(|name| !name.is_empty()).collect()),
        paths: longest_first(
            homes
                .iter()
                .map(|home| home.components().collect::<PathBuf>().into_os_string().into_vec())
                .filter(|home| home.len() > 1)
                .collect(),
        ),
    }
});

/// Folders with one of each user's name in them. `@home` is the usual Btrfs subvolume.
const OF_USERS: [&[u8]; 5] = [b"home", b"@home", b"media", b"mnt", b"users"];

fn is_slash(byte: u8) -> bool {
    matches!(byte, b'/' | b'\\')
}

/// Whether a word goes on with this text.
fn word_goes_on(text: &[u8]) -> bool {
    match text {
        [] => false,
        [byte, ..] if byte.is_ascii() => byte.is_ascii_alphanumeric(),
        _ => (2..=4)
            .find_map(|length| std::str::from_utf8(text.get(..length)?).ok()?.chars().next())
            .is_none_or(char::is_alphanumeric),
    }
}

/// Whether a file's name goes on with this text.
fn goes_on(text: &[u8]) -> bool {
    match text {
        [b'.', rest @ ..] => rest.first() != Some(&b'.') && goes_on(rest),
        [b'_' | b'-', ..] => true,
        _ => word_goes_on(text),
    }
}

/// The length of `path` at the start of the text, also as a Windows or an escaped path. Its last name can have an
/// ending, as in `robin.bak`.
fn path_length(text: &[u8], path: &[u8]) -> Option<usize> {
    let mut at = 0;
    for &byte in path {
        at += match byte {
            b'/' => text[at..].iter().take_while(|&&byte| is_slash(byte)).count(),
            _ => usize::from(text.get(at)?.eq_ignore_ascii_case(&byte)),
        }
        .checked_sub(1)? + 1;
    }
    (!word_goes_on(&text[at..])).then_some(at)
}

/// The text with the home folder as `~`, and with the user's name left out of other paths. The name alone stays: it can
/// be any word.
pub fn without_home(text: &[u8]) -> Cow<'_, [u8]> {
    let mut kept = Vec::new();
    let mut from = 0;
    for at in memchr::memchr2_iter(b'/', b'\\', text) {
        // A run of slashes is looked at once, from its first.
        if at < from || at > 0 && is_slash(text[at - 1]) {
            continue;
        }
        let begins = text[at] == b'/' && (at == 0 || !(goes_on(&text[at - 1..at]) || text[at - 1] == b'.'));
        let home = HOME.paths.iter().find_map(|home| path_length(&text[at..], home)).map(|length| at + length);
        let (name, end, instead): (_, _, &[u8]) = if let Some(end) = home.filter(|&end| begins && !goes_on(&text[end..])) {
            (at, end, b"~")
        } else if let Some(end) = home {
            let last = text[..end].iter().rposition(|&byte| is_slash(byte)).map_or(at, |slash| slash + 1);
            // The user can have a longer name than the folder.
            let user = HOME.users.iter().find_map(|user| path_length(&text[last..], user)).map_or(end, |length| last + length);
            (last, user.max(end), b"[user]")
        } else {
            let folder = text[..at].iter().rposition(|&byte| is_slash(byte)).map_or(at, |slash| slash + 1);
            if !OF_USERS.iter().any(|known| text[folder..at].eq_ignore_ascii_case(known)) {
                continue;
            }
            let name = at + text[at..].iter().take_while(|&&byte| is_slash(byte)).count();
            let Some(length) = HOME.users.iter().find_map(|user| path_length(&text[name..], user)) else {
                continue;
            };
            (name, name + length, b"[user]")
        };
        kept.extend_from_slice(&text[from..name]);
        kept.extend_from_slice(instead);
        from = end;
    }
    if from == 0 {
        return Cow::Borrowed(text);
    }
    kept.extend_from_slice(&text[from..]);
    Cow::Owned(kept)
}

const GONE: &[u8] = b"[withheld]";

/// The text as a log may keep it: [`without_home`], and without the network addresses of the PC and its devices.
pub fn for_log(text: &[u8]) -> Cow<'_, [u8]> {
    match without_home(text) {
        Cow::Borrowed(text) => without_addresses(text),
        Cow::Owned(text) => match without_addresses(&text) {
            Cow::Owned(text) => Cow::Owned(text),
            Cow::Borrowed(_) => Cow::Owned(text),
        },
    }
}

/// The text without MAC addresses however they are written, network devices named after one, and IP addresses. An IPv4
/// address on the internet looks like a version, so it only counts with a port or after a word such as `server`.
pub fn without_addresses(text: &[u8]) -> Cow<'_, [u8]> {
    let mut kept = Vec::new();
    let (mut from, mut at) = (0, 0);
    while at < text.len() {
        // Each word is looked at once, from its first letter: nothing else in it can start an address.
        let word = text[at..].iter().take_while(|byte| byte.is_ascii_alphanumeric()).count();
        let Some(length) = address(&text[..at], &text[at..], word) else {
            at += word.max(1);
            continue;
        };
        kept.extend_from_slice(&text[from..at]);
        kept.extend_from_slice(GONE);
        at += length;
        from = at;
    }
    if from == 0 {
        return Cow::Borrowed(text);
    }
    kept.extend_from_slice(&text[from..]);
    Cow::Owned(kept)
}

/// The length of an address at the start of `text`, whose first word is `word` long.
fn address(before: &[u8], text: &[u8], word: usize) -> Option<usize> {
    match (word, text.get(word)) {
        (0, _) if text.starts_with(b"::") => ipv6(before, text),
        (2, Some(b':' | b'-' | b'_')) => mac(text).or_else(|| ipv6(before, text)),
        (1..=4, Some(b':')) => ipv6(before, text),
        (1..=3, Some(b'.')) => ipv4(before, text),
        (4, Some(b'.')) => dotted_mac(text),
        (12, _) => plain_mac(before, text),
        (15, _) => device_of_mac(text),
        _ => None,
    }
}

fn hex_digits(text: &[u8]) -> usize {
    text.iter().take_while(|byte| byte.is_ascii_hexdigit()).count()
}

/// Whether a name or number ends before this text.
fn ends(text: &[u8]) -> bool {
    !text.first().is_some_and(u8::is_ascii_alphanumeric)
}

/// Six or more bytes with the same sign between them: also what a firewall writes, and the longer ones of FireWire.
fn mac(text: &[u8]) -> Option<usize> {
    let sign = *text.get(2).filter(|sign| matches!(sign, b':' | b'-' | b'_'))?;
    let byte = |at: usize| text.get(at..at + 2).is_some_and(|byte| hex_digits(byte) == 2) && ends(&text[at + 2..]);
    if !byte(0) {
        return None;
    }
    let mut end = 2;
    while text.get(end) == Some(&sign) && byte(end + 1) {
        end += 3;
    }
    (end >= 17).then_some(end)
}

/// `0123.4567.89ab`, as network switches write it.
fn dotted_mac(text: &[u8]) -> Option<usize> {
    let whole = text.get(..14)?;
    let fits = whole.iter().enumerate().all(|(at, byte)| if at % 5 == 4 { *byte == b'.' } else { byte.is_ascii_hexdigit() });
    (fits && whole.iter().any(u8::is_ascii_alphabetic) && ends(&text[14..]) && text.get(14) != Some(&b'.')).then_some(14)
}

/// The last word before this text, without what stands between them.
fn word_before(before: &[u8]) -> &[u8] {
    let end = before.iter().rposition(|byte| !matches!(byte, b' ' | b'=' | b':' | b'"' | b'(' | b'[')).map_or(0, |at| at + 1);
    if end == before.len() {
        return &[];
    }
    let start = before[..end].iter().rposition(|byte| !byte.is_ascii_alphabetic()).map_or(0, |at| at + 1);
    &before[start..end]
}

fn follows(before: &[u8], words: &[&str]) -> bool {
    let word = word_before(before);
    words.iter().any(|known| word.eq_ignore_ascii_case(known.as_bytes()))
}

/// Twelve digits without signs between them, which only a word before them tells from another number.
fn plain_mac(before: &[u8], text: &[u8]) -> Option<usize> {
    (hex_digits(text) == 12 && ends(&text[12..]) && follows(before, &["mac", "addr", "address", "hwaddr", "bssid", "bdaddr"]))
        .then_some(12)
}

/// `enx0123456789ab`, a network device's name by its address.
fn device_of_mac(text: &[u8]) -> Option<usize> {
    let kind = text.get(..3)?;
    let known = [b"enx", b"wlx", b"wwx"].iter().any(|known| kind.eq_ignore_ascii_case(*known));
    (known && hex_digits(&text[3..]) == 12 && ends(&text[15..])).then_some(15)
}

fn ipv6(before: &[u8], text: &[u8]) -> Option<usize> {
    // `a::b` in the name of a function.
    if before.ends_with(b"::") {
        return None;
    }
    let mut end = text.iter().take_while(|byte| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.')).count();
    if !ends(&text[end..]) || text.get(end) == Some(&b'_') {
        return None;
    }
    while end > 2 && matches!(text[end - 1], b'.' | b':') && text[end - 2] != b':' {
        end -= 1;
    }
    let whole = text[..end].iter().filter(|&&byte| byte == b':').count() >= 2 && text[..end].iter().any(u8::is_ascii_digit);
    let address: Ipv6Addr = std::str::from_utf8(&text[..end]).ok().filter(|_| whole)?.parse().ok()?;
    (!address.is_loopback() && !address.is_unspecified()).then_some(end)
}

fn ipv4(before: &[u8], text: &[u8]) -> Option<usize> {
    if !text.first().is_some_and(u8::is_ascii_digit) || before.ends_with(b".") {
        return None;
    }
    let mut end = text.iter().take(16).take_while(|byte| byte.is_ascii_digit() || **byte == b'.').count();
    if text[end - 1] == b'.' {
        end -= 1;
    }
    if !ends(&text[end..]) {
        return None;
    }
    let address: Ipv4Addr = std::str::from_utf8(&text[..end]).ok()?.parse().ok()?;
    if address.is_loopback() || address.is_unspecified() {
        return None;
    }
    let port = text.get(end) == Some(&b':') && text.get(end + 1).is_some_and(u8::is_ascii_digit);
    let named = || follows(before, &["address", "addr", "ip", "server", "peer", "host", "gateway", "src", "dst"]);
    let [first, second, ..] = address.octets();
    let shared = first == 100 && second & 0xc0 == 64;
    (address.is_private() || address.is_link_local() || shared || port || named()).then_some(end)
}
