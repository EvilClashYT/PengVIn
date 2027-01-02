use super::{ALPN, Config};
use crate::{
    Action, Block, EVENT_LIMIT, Event, Home, Id, Store, hex,
    iroh::{
        Endpoint, EndpointAddr, PublicKey,
        endpoint::{Connection, RecvStream, SendStream},
        protocol::{AcceptError, ProtocolHandler},
    },
    now,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::BTreeSet, io::Write, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::Semaphore,
    time::timeout,
};

const PAGE: usize = 256;
const TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize)]
struct Hello {
    root: PublicKey,
    instance: String,
    #[serde(default)]
    builds: bool,
}

#[derive(Serialize, Deserialize)]
struct Row {
    seq: i64,
    event: Event,
}

struct Exchange {
    db: Store,
    from: RecvStream,
    to: SendStream,
    cursor: String,
    builds: bool,
    config: Config,
    reader: Option<crate::private::Reader>,
}

impl Exchange {
    async fn send<T: Serialize>(&mut self, msg: T) -> Result<()> {
        let bytes = serde_json::to_vec(&msg)?;
        self.to.write_u32(bytes.len() as u32).await?;
        self.to.write_all(&bytes).await?;
        Ok(())
    }

    async fn read<T: DeserializeOwned>(&mut self) -> Result<T> {
        let len = self.from.read_u32().await? as usize;
        ensure!(len <= EVENT_LIMIT + 128, "Oversized event");
        let mut data = vec![0u8; len];
        self.from.read_exact(&mut data).await?;
        Ok(serde_json::from_slice(&data)?)
    }

    fn next(&self, cursor: i64, top: i64) -> Result<Option<Row>> {
        let one:Option<(i64,Vec<u8>)>=self.db.db.query_row("SELECT seq,body FROM events WHERE seq>? AND seq<=? AND (expires IS NULL OR expires>?) AND (? OR kind NOT IN ('build','finding')) ORDER BY seq LIMIT 1",params![cursor,top,now() as i64,self.builds],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        one.map(|(seq, data)| {
            Ok(Row {
                seq,
                event: serde_json::from_slice(&data)?,
            })
        })
        .transpose()
    }

    fn stored(&self, id: &str) -> Result<bool> {
        Ok(self.db.db.prepare_cached("SELECT 1 FROM events e WHERE e.id=? AND block IS NOT NULL AND (expires IS NULL OR expires>?) AND NOT EXISTS(SELECT 1 FROM missing m WHERE m.id=e.id)")?.exists(params![id,now() as i64])?)
    }

    async fn push(&mut self) -> Result<()> {
        let top = self.db.high()?;
        for _ in 0..64 {
            if !self.send_page(top).await? {
                return Ok(());
            }
        }
        anyhow::bail!("More updates are waiting")
    }

    async fn send_page(&mut self, top: i64) -> Result<bool> {
        let mut cursor: i64 = self.read().await?;
        ensure!(cursor >= 0, "Invalid cursor");
        let mut sent = BTreeSet::new();
        for _ in 0..PAGE {
            let Some(row) = self.next(cursor, top)? else {
                break;
            };
            cursor = row.seq;
            if row.event.block.is_some() {
                sent.insert(row.event.verify(self.db.home.root)?);
            }
            self.send(Some(&row)).await?;
        }
        self.send(None::<Row>).await?;
        let requested: Vec<Id> = self.read().await?;
        ensure!(requested.len() <= PAGE, "Too many attachments");
        let mut unique = BTreeSet::new();
        for id in requested {
            ensure!(
                hex(&id, 64) && unique.insert(id.clone()),
                "Invalid attachment request"
            );
            let block = if self.stored(&id)? {
                self.db.get(&id).ok().and_then(|event| event.block)
            } else {
                None
            };
            let Some(block) = block else {
                self.send(false).await?;
                continue;
            };
            let path = self.db.home.block_path(&block)?;
            let Ok(file) = tokio::fs::File::open(&path).await else {
                self.send(false).await?;
                continue;
            };
            self.send(true).await?;
            ensure!(
                tokio::io::copy(&mut file.take(block.bytes), &mut self.to).await? == block.bytes,
                "Incomplete attachment"
            );
            sent.insert(id);
        }
        let acknowledged: Vec<Id> = self.read().await?;
        ensure!(acknowledged.len() <= 2 * PAGE, "Too many receipts");
        {
            let tx = self.db.db.unchecked_transaction()?;
            for id in acknowledged {
                ensure!(sent.remove(&id), "Unexpected receipt");
                tx.execute(
                    "INSERT OR IGNORE INTO copied SELECT id FROM events WHERE id=? AND local=1",
                    [id],
                )?;
            }
            tx.commit()?;
        }
        let more = self.next(cursor, top)?.is_some();
        self.send(more).await?;
        Ok(more)
    }

    fn space(&self) -> Result<u64> {
        let total:i64=self.db.db.query_row("SELECT coalesce(sum(bytes),0) FROM events e WHERE local=0 AND block IS NOT NULL AND NOT EXISTS(SELECT 1 FROM missing m WHERE m.id=e.id)",[],|r|r.get(0))?;
        Ok(self.config.cache.saturating_sub(total as u64))
    }

    fn subscribed(&self, ev: &Event, acl: &crate::Permissions) -> Result<bool> {
        if let Action::Build{study,..}=&ev.action {
            return Ok(!self.config.mail && (self.config.parcels || self.db.home.accepts_builds())
                && self.db.get(study).is_ok_and(|e|e.author==ev.author && acl.trusted(&e) && matches!(e.action,Action::Study(ref s) if s.until > now())));
        }
        if let Action::Parcel {
            until,
            mailbox,
            delivery,
        } = &ev.action
        {
            if *until <= now() {
                return Ok(false);
            }
            if self.config.parcels {
                return Ok(true);
            }
            if let Some(tag) = mailbox {
                return Ok(self
                    .db
                    .db
                    .prepare_cached("SELECT 1 FROM mailboxes WHERE tag=?")?
                    .exists([tag])?);
            }
            if self.config.mail {
                return Ok(false);
            }
            return Ok(self
                .reader
                .as_ref()
                .zip(delivery.as_deref())
                .is_some_and(|(reader, address)| reader.addressed(ev, address, acl)));
        }
        Ok(!self.config.mail
            || matches!(
                ev.action,
                Action::Grant(_) | Action::Revoke { .. } | Action::Withdraw { .. }
            ))
    }

    fn missing(&self) -> Result<Vec<(Id, Block)>> {
        let mut remaining = self.space()?;
        if remaining == 0 {
            return Ok(Vec::new());
        }
        let acl = self.db.permissions()?;
        let mut q=self.db.db.prepare("SELECT e.id,e.body FROM missing m JOIN events e USING(id) WHERE (expires IS NULL OR expires>?) AND bytes<=? ORDER BY m.attempt, CASE kind WHEN 'study' THEN 1 ELSE 2 END,e.seq DESC")?;
        let mut rows = q.query(params![now() as i64, remaining as i64])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let event: Event = serde_json::from_slice(row.get_ref(1)?.as_blob()?)?;
            if !self.subscribed(&event, &acl)? || !acl.trusted(&event) {
                continue;
            }
            if let Some(b) = event.block
                && b.bytes <= remaining
            {
                remaining -= b.bytes;
                result.push((row.get(0)?, b));
                if result.len() == PAGE {
                    break;
                }
            }
        }
        Ok(result)
    }

    async fn receive(&mut self, id: &str, b: &Block) -> Result<bool> {
        let path = self.db.home.block_path(b)?;
        let mut tmp = tempfile::NamedTempFile::new_in(self.db.home.dir.join("blocks"))?;
        let mut remaining = b.bytes;
        let mut buf = vec![0u8; 64 << 10];
        let mut hash = blake3::Hasher::new();
        while remaining > 0 {
            let len = remaining.min(buf.len() as u64) as usize;
            self.from.read_exact(&mut buf[..len]).await?;
            hash.update(&buf[..len]);
            tmp.write_all(&buf[..len])?;
            remaining -= len as u64;
        }
        ensure!(
            hash.finalize().to_hex().as_str() == b.id,
            "Corrupt attachment"
        );
        tmp.as_file().sync_all()?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if self.stored(id)? {
            return Ok(true);
        }
        if self.space()? < b.bytes || self.db.get(id).is_err() {
            return Ok(false);
        }
        tmp.persist(path)?;
        tx.execute("DELETE FROM missing WHERE id=?", [id])?;
        tx.commit()?;
        Ok(true)
    }

    async fn pull(&mut self) -> Result<usize> {
        let mut total = 0;
        for _ in 0..64 {
            let (added, more) = self.receive_page().await?;
            total += added;
            if !more {
                return Ok(total);
            }
        }
        anyhow::bail!("More updates are waiting")
    }

    async fn receive_page(&mut self) -> Result<(usize, bool)> {
        let mut cursor: i64 = self
            .db
            .db
            .query_row(
                "SELECT seq FROM cursors WHERE peer=?",
                [&self.cursor],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        self.send(cursor).await?;
        let mut added = 0;
        let mut receipts = Vec::<Id>::new();
        let mut parcels = Vec::new();
        for i in 0..=PAGE {
            let Some(row) = self.read::<Option<Row>>().await? else {
                break;
            };
            ensure!(i < PAGE && row.seq > cursor, "Invalid sequence");
            let ev = row.event;
            let id = ev.verify(self.db.home.root)?;
            if matches!(ev.action, Action::Parcel { .. }) {
                parcels.push((id, ev));
            } else if !self.config.mail
                || matches!(
                    ev.action,
                    Action::Grant(_) | Action::Revoke { .. } | Action::Withdraw { .. }
                )
            {
                added += usize::from(self.db.insert(&id, &ev, false)?);
                if ev.block.is_some() && self.stored(&id)? {
                    receipts.push(id);
                }
            }
            cursor = row.seq;
        }
        if !parcels.is_empty() {
            let acl = self.db.permissions()?;
            self.reader =
                crate::private::Reader::open(&self.db, self.config.parcels || self.config.mail)?;
            for (id, ev) in parcels {
                if self.subscribed(&ev, &acl)? {
                    added += usize::from(self.db.insert(&id, &ev, false)?);
                    if self.stored(&id)? {
                        receipts.push(id);
                    }
                }
            }
        }
        let pending = self.missing()?;
        self.send(pending.iter().map(|(id, _)| id).collect::<Vec<_>>())
            .await?;
        for (id, b) in pending {
            if self.read::<bool>().await? && self.receive(&id, &b).await? {
                receipts.push(id);
            } else {
                self.db.db.execute(
                    "UPDATE missing SET attempt=? WHERE id=?",
                    params![now() as i64, id],
                )?;
            }
        }
        self.send(receipts).await?;
        let more = self.read::<bool>().await?;
        self.db.db.execute("INSERT INTO cursors VALUES(?,?) ON CONFLICT(peer) DO UPDATE SET seq=max(seq,excluded.seq)",params![self.cursor,cursor])?;
        Ok((added, more))
    }

    async fn run(
        home: Home,
        config: Config,
        connection: &Connection,
        incoming: bool,
    ) -> Result<usize> {
        let (to, from) = if incoming {
            connection.accept_bi().await?
        } else {
            connection.open_bi().await?
        };
        let db = home.open()?;
        let hello = Hello {
            root: home.root,
            instance: db.instance()?,
            builds: true,
        };
        let reader = crate::private::Reader::open(&db, config.parcels)?;
        let mut subscription = if config.mail {
            "mail"
        } else if config.parcels {
            "relay"
        } else {
            reader.as_ref().map_or("player", |r| r.cursor.as_str())
        }
        .to_owned();
        if !config.mail && !config.parcels && home.accepts_builds() {
            subscription.push_str(":builds");
        }
        let mut stream = Self {
            db,
            to,
            from,
            reader,
            cursor: String::new(),
            builds: false,
            config,
        };
        stream.send(&hello).await?;
        let other: Hello = stream.read().await?;
        ensure!(
            other.root == home.root && hex(&other.instance, 32) && other.instance != hello.instance,
            "Unrelated network or self"
        );
        stream.builds = other.builds;
        stream.cursor = format!(
            "v2:{}:{}:{}",
            connection.remote_id(),
            other.instance,
            subscription
        );
        let count = if incoming {
            stream.push().await?;
            stream.pull().await?
        } else {
            let count = stream.pull().await?;
            stream.push().await?;
            count
        };
        stream.send(true).await?;
        ensure!(stream.read::<bool>().await?, "Exchange interrupted");
        stream.to.finish()?;
        if !stream.config.isolated && !stream.config.mail {
            stream.db.db.execute(
                "INSERT OR REPLACE INTO metadata VALUES('last_sync', ?)",
                [crate::now().to_string()],
            )?;
        }
        stream.db.prune()?;
        if incoming {
            let _ = timeout(Duration::from_secs(2), stream.to.stopped()).await;
        }
        Ok(count)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Handler {
    pub home: Home,
    pub config: Config,
    pub slots: Arc<Semaphore>,
}

impl ProtocolHandler for Handler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let Ok(_slot) = self.slots.try_acquire() else {
            return Ok(());
        };
        let _ = timeout(
            TIMEOUT,
            Exchange::run(self.home.clone(), self.config.clone(), &conn, true),
        )
        .await;
        Ok(())
    }
}

pub(super) async fn exchange(
    endpoint: &Endpoint,
    home: Home,
    config: Config,
    peer: EndpointAddr,
) -> Result<usize> {
    let conn = timeout(Duration::from_secs(15), endpoint.connect(peer, ALPN))
        .await
        .context("Peer unavailable")??;
    let result = timeout(TIMEOUT, Exchange::run(home, config, &conn, false)).await;
    conn.close(0u32.into(), b"done");
    result.context("Transfer timed out")?
}
