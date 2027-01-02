use crate::{
    Action, BLOCK_LIMIT, Block, Event, Id, Permissions, digest, hex,
    iroh::{PublicKey, SecretKey},
    now,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    pub dir: PathBuf,
    pub root: PublicKey,
}

impl Home {
    pub(crate) fn accepts_builds(&self) -> bool {
        std::fs::read(self.dir.join("run-limits"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .is_some_and(|v| v["shared_builds"] == true)
    }
    pub fn project() -> Self {
        Self {
            dir: pengvin_core::paths::data_home().join("research"),
            root: include_str!("../owner")
                .trim()
                .parse()
                .expect("research owner"),
        }
    }

    pub fn open(&self) -> Result<Store> {
        Store::open(self.clone())
    }

    pub fn key(&self) -> Result<SecretKey> {
        pengvin_link::key(&self.dir.join("keys/author"))
    }

    pub fn machine(&self) -> Result<SecretKey> {
        pengvin_link::key(&self.dir.join("keys/transport"))
    }

    pub fn block_path(&self, block: &Block) -> Result<PathBuf> {
        ensure!(hex(&block.id, 64), "Invalid attachment");
        Ok(self.dir.join("blocks").join(&block.id))
    }
}

pub struct Store {
    pub home: Home,
    pub(crate) db: Connection,
}

pub(crate) fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    Ok(())
}

impl Store {
    pub fn open(home: Home) -> Result<Self> {
        private_dir(&home.dir.join("blocks"))?;
        let db = Connection::open(home.dir.join("index.sqlite"))?;
        db.busy_timeout(Duration::from_secs(8))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
        PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS metadata(name TEXT PRIMARY KEY,value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,kind TEXT NOT NULL,at INTEGER NOT NULL,author TEXT NOT NULL,body BLOB NOT NULL,block TEXT,bytes INTEGER NOT NULL,expires INTEGER,local INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS timeline ON events(kind,at,id);
        CREATE INDEX IF NOT EXISTS attachments ON events(block);
        CREATE INDEX IF NOT EXISTS expiry ON events(expires);
        CREATE TABLE IF NOT EXISTS missing(id TEXT PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,attempt INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS cursors(peer TEXT PRIMARY KEY,seq INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS trials(study TEXT NOT NULL,claim TEXT PRIMARY KEY,started INTEGER NOT NULL,status TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS sent(token TEXT PRIMARY KEY,event TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS mailboxes(tag TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS copied(id TEXT PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE);
        CREATE TABLE IF NOT EXISTS received(id TEXT NOT NULL REFERENCES events(id) ON DELETE CASCADE,reader TEXT NOT NULL,category TEXT NOT NULL,PRIMARY KEY(id,reader));
        CREATE TABLE IF NOT EXISTS peers(id TEXT PRIMARY KEY,addr BLOB NOT NULL,seen INTEGER NOT NULL);")?;
        db.execute(
            "INSERT OR IGNORE INTO metadata VALUES('root',?)",
            [home.root.to_string()],
        )?;
        let actual: String =
            db.query_row("SELECT value FROM metadata WHERE name='root'", [], |r| {
                r.get(0)
            })?;
        ensure!(
            actual == home.root.to_string(),
            "This database belongs to another network"
        );
        db.execute(
            "INSERT OR IGNORE INTO metadata VALUES('instance',lower(hex(randomblob(16))))",
            [],
        )?;
        Ok(Self { home, db })
    }

    pub fn instance(&self) -> Result<String> {
        Ok(self.db.query_row(
            "SELECT value FROM metadata WHERE name='instance'",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn catalog_version(&self) -> Result<(i64, i64)> {
        Ok(self.db.query_row(
            "SELECT coalesce(max(seq),0),count(*) FROM events
             WHERE kind IN ('study','approve','stop','schedule','grant','revoke','finish')
             AND (expires IS NULL OR expires>?)
             AND NOT EXISTS (SELECT 1 FROM missing WHERE missing.id=events.id)",
            [now() as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn last_sync(&self) -> Result<Option<u64>> {
        Ok(self
            .db
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM metadata WHERE name='last_sync'",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn high(&self) -> Result<i64> {
        Ok(self
            .db
            .query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?)
    }

    pub fn get(&self, id: &str) -> Result<Event> {
        let bytes: Vec<u8> = self
            .db
            .query_row(
                "SELECT body FROM events WHERE id=?1 AND (expires IS NULL OR expires>?2)",
                params![id, now() as i64],
                |r| r.get(0),
            )
            .optional()?
            .context("Event unavailable")?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn list(&self, kind: &str) -> Result<Vec<(Id, Event)>> {
        let mut q=self.db.prepare("SELECT id,body FROM events WHERE kind=?1 AND (expires IS NULL OR expires>?2) AND NOT EXISTS(SELECT 1 FROM missing m WHERE m.id=events.id) ORDER BY at DESC,id DESC")?;
        let mut rows = q.query(params![kind, now() as i64])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            entries.push((
                row.get(0)?,
                serde_json::from_slice(row.get_ref(1)?.as_blob()?)?,
            ));
        }
        Ok(entries)
    }

    pub fn permissions(&self) -> Result<Permissions> {
        Permissions::load(self)
    }

    pub fn publish(&self, key: &SecretKey, action: Action, content: Option<&[u8]>) -> Result<Id> {
        let block = content.map(|bytes| Block {
            id: digest(bytes),
            bytes: bytes.len() as u64,
        });
        let event = Event::sign(self.home.root, key, action, block)?;
        let id = event.verify(self.home.root)?;
        self.check_publish(&event)?;
        if let (Some(bytes), Some(b)) = (content, &event.block) {
            ensure!(b.bytes <= BLOCK_LIMIT, "File exceeds limit");
            let mut tmp = tempfile::NamedTempFile::new_in(self.home.dir.join("blocks"))?;
            tmp.write_all(bytes)?;
            tmp.as_file().sync_all()?;
            tmp.persist(self.home.block_path(b)?)?;
        }
        self.insert(&id, &event, true)?;
        Ok(id)
    }

    pub(crate) fn insert(&self, id: &str, event: &Event, local: bool) -> Result<bool> {
        if matches!(event.action, Action::Grant(_) | Action::Revoke { .. })
            && event.author != self.home.root
        {
            return Ok(false);
        }
        let tx = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        let expires = match &event.action {
            Action::Parcel { until, .. } => {
                if *until <= now() || self.withdrawn(id, event.author)? {
                    return Ok(false);
                }
                Some(*until)
            }
            Action::Claim { .. } | Action::Permit { .. } | Action::Finish { .. } => {
                Some(event.time + 22 * crate::DAY)
            }
            Action::Renew { .. } => Some(event.time + 300),
            Action::Stop { .. } | Action::Schedule { .. } | Action::Approve { .. } => {
                Some(event.time + 31 * crate::DAY)
            }
            Action::Grant(g) => Some(g.until),
            Action::Revoke { .. } => Some(event.time + 31 * crate::DAY),
            Action::Study(s) => Some(s.until + 14 * crate::DAY),
            Action::Finding { .. } => Some(event.time + 14 * crate::DAY),
            Action::Build { .. } => Some(event.time + 7 * crate::DAY),
            Action::Withdraw { parcel } => {
                self.db.execute(
                    "UPDATE events SET expires=0 WHERE id=? AND author=? AND kind='parcel'",
                    params![parcel, event.author.to_string()],
                )?;
                Some(event.time + 32 * crate::DAY)
            }
        };
        if expires.is_some_and(|at| at <= now()) {
            return Ok(false);
        }
        let body = serde_json::to_vec(event)?;
        let count=self.db.execute("INSERT OR IGNORE INTO events(id,kind,at,author,body,block,bytes,expires,local) VALUES(?,?,?,?,?,?,?,?,?)",params![id,event.action.kind(),event.time as i64,event.author.to_string(),body,event.block.as_ref().map(|v|&v.id), event.block.as_ref().map_or(0,|b|b.bytes as i64),expires.map(|v|v as i64),local])?;
        if event.block.is_some() {
            if local {
                self.db.execute("DELETE FROM missing WHERE id=?", [id])?;
            } else if count == 1 {
                self.db.execute("INSERT INTO missing(id) VALUES(?)", [id])?;
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(count == 1)
    }

    pub(crate) fn withdrawn(&self, id: &str, author: PublicKey) -> Result<bool> {
        let mut q = self
            .db
            .prepare_cached("SELECT body FROM events WHERE kind='withdraw' AND author=?")?;
        let mut rows = q.query([author.to_string()])?;
        while let Some(row) = rows.next()? {
            let ev: Event = serde_json::from_slice(row.get_ref(0)?.as_blob()?)?;
            if matches!(ev.action,Action::Withdraw{parcel} if parcel==id) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn contents(&self, event: &Event) -> Result<Vec<u8>> {
        let block = event.block.as_ref().context("Missing attachment")?;
        let mut bytes = Vec::new();
        fs::File::open(self.home.block_path(block)?)?
            .take(block.bytes + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == block.bytes && digest(&bytes) == block.id,
            "Attachment verification failed"
        );
        Ok(bytes)
    }

    pub fn prune(&self) -> Result<()> {
        let tx = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        let cutoff = now() as i64;
        let mut q = self
            .db
            .prepare("SELECT id,block FROM events WHERE expires<=?")?;
        let expired = q
            .query_map([cutoff], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(q);
        self.db
            .execute("DELETE FROM events WHERE expires<=?", [cutoff])?;
        self.db.execute(
            "DELETE FROM sent WHERE NOT EXISTS(SELECT 1 FROM events e WHERE e.id=sent.event)",
            [],
        )?;
        self.db.execute(
            "DELETE FROM trials WHERE started<?",
            [now().saturating_sub(22 * crate::DAY) as i64],
        )?;
        for (_, block) in expired {
            if let Some(hash) = block
                && !self
                    .db
                    .prepare_cached("SELECT 1 FROM events WHERE block=?")?
                    .exists([&hash])?
                && hex(&hash, 64)
            {
                let _ = fs::remove_file(self.home.dir.join("blocks").join(hash));
            }
        }
        self.db.execute(
            "DELETE FROM peers WHERE seen<?",
            [now().saturating_sub(7 * crate::DAY) as i64],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }
}
