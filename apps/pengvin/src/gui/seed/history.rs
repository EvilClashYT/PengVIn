use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::process::ChildStdout;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pengvin_core::paths::state_home;
use pengvin_dist::swarm::SeedProgress;
use serde::{Deserialize, Serialize};

use super::{now, view::local_day};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct History {
    pub total: u64,
    pub last: u64,
    days: BTreeMap<i64, u64>,
}

impl History {
    pub fn load() -> io::Result<Self> {
        match fs::read(state_home().join("seed.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn totals(&self, at: u64) -> (u64, u64) {
        let today = local_day(at as i64);
        let monday = today - (today + 3).rem_euclid(7);
        let week = self
            .days
            .range(monday..=today)
            .fold(0u64, |v, (_, n)| v.saturating_add(*n));
        (self.days.get(&today).copied().unwrap_or_default(), week)
    }

    fn add(&mut self, at: u64, bytes: u64) {
        let day = local_day(at as i64);
        self.last = self.last.max(at);
        self.total = self.total.saturating_add(bytes);
        self.days.retain(|key, _| *key >= day - 6 && *key <= day);
        let count = self.days.entry(day).or_default();
        *count = count.saturating_add(bytes);
    }

    fn save(&self) -> io::Result<()> {
        let dir = state_home();
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("seed.lock"))?;
        lock.lock()?;
        let mut stored = Self::load()?;
        stored.total = stored.total.saturating_add(self.total);
        stored.last = stored.last.max(self.last);
        let today = local_day(stored.last as i64);
        for (day, amount) in &self.days {
            let count = stored.days.entry(*day).or_default();
            *count = count.saturating_add(*amount);
        }
        stored
            .days
            .retain(|key, _| *key >= today - 6 && *key <= today);
        let file = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(&file, &stored)?;
        file.persist(dir.join("seed.json"))?;
        Ok(())
    }
}

pub(super) fn read(
    stream: ChildStdout,
    history: Arc<Mutex<History>>,
    latest: Arc<Mutex<Option<SeedProgress>>>,
) {
    let mut previous = 0;
    let mut pending = History::default();
    let mut saved = Instant::now();
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let Ok(progress) = serde_json::from_str::<SeedProgress>(&line) else {
            continue;
        };
        let sent = progress.uploaded_bytes.saturating_sub(previous);
        previous = progress.uploaded_bytes;
        if sent > 0 {
            let at = now();
            history.lock().unwrap().add(at, sent);
            pending.add(at, sent);
        }
        let idle = progress.bytes_per_second == 0;
        *latest.lock().unwrap() = Some(progress);
        if pending.total > 0 && (idle || saved.elapsed() >= Duration::from_secs(15)) {
            if pending.save().is_ok() {
                pending = History::default();
            }
            saved = Instant::now();
        }
    }
    if pending.total > 0
        && let Err(error) = pending.save()
    {
        tracing::warn!(%error, "could not save upload history");
    }
}
