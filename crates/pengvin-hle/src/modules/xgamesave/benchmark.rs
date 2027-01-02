use super::{container_dir, manifest, xuser};
use std::{fs, io, path::Path};

const SETTINGS: &[u8] = br#"{"$0x8c1c3948":{"$0x1141d443":6,"$0x112b5803":0}}"#;

fn checksum(bytes: &[u8], mut sum: u32) -> u32 {
    for &byte in bytes {
        sum = sum.wrapping_add(byte as i8 as u32).wrapping_mul(1025);
        sum ^= sum >> 6;
    }
    sum = sum.wrapping_mul(9);
    (sum ^ (sum >> 11)).wrapping_mul(32769)
}

fn put(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn player() -> [u8; 1644] {
    let settings = [(190, 28), (200, 0xc00), (191, 28), (230, 32), (1200, 1)];
    let mut data = [0; 1644];
    put(&mut data, 0, settings.len() as u32);
    put(&mut data, 4, 3);
    let records = &mut data[12..12 + settings.len() * 8];
    for (pair, (key, value)) in records.as_chunks_mut::<8>().0.iter_mut().zip(settings) {
        put(pair, 0, key);
        put(pair, 4, value);
    }
    let sum = checksum(records, 0);
    put(&mut data, 8, sum);
    data
}

fn record(name: &str, label: &str, kind: u32, payload: &[u8]) -> (Vec<u8>, [u8; 296]) {
    const PREFIX: usize = 0x170;
    let time = 1_700_000_000u64;
    let size = (PREFIX + payload.len()) as u32;
    let mut data = vec![0; PREFIX];
    data[..4].copy_from_slice(b"ASAV");
    put(&mut data, 4, 2);
    put(&mut data, 8, kind);
    put(&mut data, 12, 1);
    put(&mut data, 20, PREFIX as u32);
    put(&mut data, 28, size);
    data[32..40].copy_from_slice(&time.to_le_bytes());
    for (pair, ch) in data[40..296].as_chunks_mut::<2>().0.iter_mut().zip(label.encode_utf16()) {
        pair.copy_from_slice(&ch.to_le_bytes());
    }
    data[296..296 + name.len()].copy_from_slice(name.as_bytes());
    put(&mut data, 360, size);
    let sum = checksum(&data, 0x4bf672ed);
    put(&mut data, 352, sum);
    data.extend_from_slice(payload);

    let mut header = [0; 296];
    put(&mut header, 0, 6);
    put(&mut header, 4, size);
    put(&mut header, 8, checksum(&data, 0));
    header[16..24].copy_from_slice(&time.to_le_bytes());
    put(&mut header, 32, size);
    header[36..292].copy_from_slice(&data[40..296]);
    let sum = [16..24, 36..292, 24..28, 28..32, 32..36, 8..12]
        .into_iter()
        .fold(0, |sum, field| checksum(&header[field], sum));
    put(&mut header, 12, sum);
    (data, header)
}

pub(super) fn profile_root(game: &Path, saves: &Path) -> std::path::PathBuf {
    let title = crate::runtime::Title::from_dir(game).id;
    saves
        .join(format!("{title:08X}/saves/{:016X}", xuser::XUID))
        .join("00000000-0000-0000-0000-00007952987a")
}

/// Copies what a VIrage run takes from a title data folder (`<data>/<title id>`) into the run's
/// temporary data folder `saves`: `storage/settings` and the profile settings, never a save.
/// Returns each source name, relative to `source`, and its copy.
pub fn copy_title_settings(game: &Path, saves: &Path, source: &Path) -> io::Result<Vec<(String, std::path::PathBuf)>> {
    if source.join("settings.ini").exists() {
        return Err(io::Error::other(
            "settings.ini is another port's settings file, which PengVIn cannot apply; use a folder without it",
        ));
    }
    let title = crate::runtime::Title::from_dir(game).id;
    let mut copied = Vec::new();
    if source.join("storage/settings").exists() {
        let to = saves.join(format!("{title:08X}/storage/settings"));
        copy_tree(&source.join("storage/settings"), &to)?;
        copied.push(("storage/settings".to_owned(), to));
    }
    let root = profile_root(game, saves);
    let folders = |dir: &Path| -> io::Result<Vec<std::path::PathBuf>> {
        let mut found = match fs::read_dir(dir) {
            Ok(entries) => entries.map(|e| e.map(|e| e.path())).collect::<io::Result<Vec<_>>>()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        found.sort_unstable();
        Ok(found)
    };
    let mut profiles = 0;
    for user in folders(&source.join("saves"))? {
        for scid in folders(&user).unwrap_or_default() {
            for container in folders(&scid).unwrap_or_default() {
                let name = container.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                if !name.starts_with("SettingsProfileSettings~") {
                    continue;
                }
                profiles += 1;
                if profiles > 1 {
                    return Err(io::Error::other("profile settings of more than one user; keep one"));
                }
                let to = container_dir(&root, "SettingsProfileSettings");
                if to.exists() {
                    fs::remove_dir_all(&to)?;
                }
                copy_tree(&container, &to)?;
                let readable = folders(&to)?
                    .iter()
                    .filter(|dir| dir.is_dir())
                    .any(|dir| matches!(super::load(dir), Ok(Some(_))));
                if !readable {
                    return Err(io::Error::other(format!("{name} is not a save container PengVIn reads")));
                }
                let relative = container.strip_prefix(source).map_err(io::Error::other)?;
                copied.push((relative.to_string_lossy().into_owned(), to));
            }
        }
    }
    if copied.is_empty() {
        return Err(io::Error::other("no storage/settings or profile settings there"));
    }
    Ok(copied)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(from, to)?;
    }
    Ok(())
}

pub fn benchmark_autosave(game: &Path, saves: &Path) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let dir = container_dir(&profile_root(game, saves), "SARC0000");
    let mut versions = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && let Some(id) = entry.file_name().to_str().and_then(super::version_number)
        {
            versions.push((id, entry.path()));
        }
    }
    versions.sort_unstable_by_key(|(number, _)| std::cmp::Reverse(*number));
    for (_, dir) in versions {
        let Some((name, _, blobs)) = super::load(&dir)? else {
            continue;
        };
        if name != "SARC0000" {
            continue;
        }
        let read = |name: &str| -> io::Result<Vec<u8>> {
            let index = blobs
                .iter()
                .position(|key| key == name)
                .ok_or(io::ErrorKind::InvalidData)?;
            fs::read(dir.join(index.to_string()))
        };
        return Ok((read("Save Game Data")?, read("Save Game Header")?));
    }
    Err(io::ErrorKind::NotFound.into())
}

pub fn install_experiment_profile(
    game: &Path,
    saves: &Path,
    story: Option<(&[u8], &[u8])>,
) -> io::Result<()> {
    let root = profile_root(game, saves);
    let write = |name: &str, data: &[u8], header: &[u8]| -> io::Result<()> {
        let container = container_dir(&root, name);
        fs::create_dir_all(&container)?;
        let dir = container.join("v1");
        fs::create_dir(&dir)?;
        fs::write(dir.join("0"), data)?;
        fs::write(dir.join("1"), header)?;
        fs::write(
            dir.join("manifest"),
            manifest(name, name, &["Save Game Data", "Save Game Header"]),
        )
    };
    for (name, label, kind, payload) in [
        ("Player", "Player", 3, player().as_slice()),
        ("SettingsProfileSettings", "Profile Settings", 2, SETTINGS),
    ] {
        let (data, header) = record(name, label, kind, payload);
        write(name, &data, &header)?;
    }
    if let Some((data, header)) = story {
        write("SARC0000", data, header)?;
    }
    Ok(())
}
