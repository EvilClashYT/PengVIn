use crate::{Action, Id, Role, Store, Study, now};
use crate::{digest, iroh::PublicKey};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Serialize)]
pub struct Offer {
    pub id: Id,
    pub study: Study,
    pub ready: bool,
}

impl Store {
    pub fn studies(&self) -> Result<Vec<Offer>> {
        let permissions = self.permissions()?;
        let approvals = self.list("approve")?;
        let stops = self.list("stop")?;
        let mut out = Vec::new();
        for (id, event) in self.list("study")? {
            let Action::Study(study) = &event.action else {
                continue;
            };
            if study.until <= now() || !permissions.trusted(&event) {
                continue;
            }
            if stops.iter().any(|(_, stop)| {
                matches!(&stop.action,Action::Stop{study} if *study==id)
                    && (stop.author == event.author
                        || permissions.allows(stop.author, stop.time, Role::Execute))
            }) {
                continue;
            }
            let ready = approvals.iter().any(|(_, ev)| {
                matches!(&ev.action,Action::Approve{study} if *study==id) && permissions.trusted(ev)
            });

            out.push(Offer {
                id,
                study: study.clone(),
                ready,
            });
        }
        Ok(out)
    }

    pub fn available(&self, id: &str) -> Result<Offer> {
        let offer = self
            .studies()?
            .into_iter()
            .find(|o| o.id == id)
            .context("Study is no longer available")?;
        ensure!(offer.ready, "This study needs approval to run code");

        Ok(offer)
    }

    pub fn study_code(&self, id: &str) -> Result<(Study, Vec<u8>)> {
        let offer = self.available(id)?;
        let event = self.get(id)?;
        Ok((offer.study, self.contents(&event)?))
    }
}

const LEASE: u64 = 180;
const WAIT: u64 = 90;

struct Claim {
    author: PublicKey,
    requested: u64,
    group: Id,
    bucket: Id,
    permitted: Option<u64>,
    renewal: u64,
    finished: Option<bool>,
}

impl Claim {
    fn running(&self, at: u64) -> bool {
        self.finished.is_none() && self.permitted.is_some_and(|t| t + LEASE > at)
    }
    fn counted(&self, at: u64) -> bool {
        self.running(at) || self.permitted.is_some() && self.finished == Some(true)
    }
}

#[derive(Default)]
struct Occupancy {
    participants: BTreeSet<PublicKey>,
    groups: BTreeMap<Id, u32>,
    buckets: BTreeMap<Id, u32>,
    proven: BTreeSet<Id>,
}
impl Occupancy {
    fn include(&mut self, c: &Claim) {
        if c.finished == Some(true) {
            self.proven.insert(c.bucket.clone());
        }
        if self.participants.insert(c.author) {
            *self.groups.entry(c.group.clone()).or_default() += 1;
            *self.buckets.entry(c.bucket.clone()).or_default() += 1;
        }
    }
    fn space(&self, s: &Study, author: PublicKey, group: &str, bucket: &str) -> bool {
        !self.participants.contains(&author)
            && (self.proven.contains(bucket) || !self.buckets.contains_key(bucket))
            && self.participants.len() < s.sample as usize
            && s.per_gpu
                .is_none_or(|limit| self.groups.get(group).copied().unwrap_or(0) < limit)
            && (s.limits.is_empty()
                || s.limits
                    .get(bucket)
                    .is_some_and(|limit| self.buckets.get(bucket).copied().unwrap_or(0) < *limit))
    }
}

impl Store {
    fn requests(&self, id: &str) -> Result<BTreeMap<Id, Claim>> {
        let owner = self.get(id)?.author;
        let mut claims = BTreeMap::new();
        for (key, e) in self.list("claim")? {
            if let Action::Claim {
                study,
                group,
                bucket,
                ..
            } = e.action
                && study == id
                && e.time <= now()
            {
                claims.insert(
                    key,
                    Claim {
                        author: e.author,
                        requested: e.time,
                        group,
                        bucket,
                        permitted: None,
                        renewal: 0,
                        finished: None,
                    },
                );
            }
        }
        if claims.is_empty() {
            return Ok(claims);
        }
        for (_, e) in self.list("permit")? {
            if let Action::Permit { claim } = e.action
                && e.author == owner
                && e.time <= now()
                && let Some(c) = claims.get_mut(&claim)
            {
                c.permitted.get_or_insert(e.time);
            }
        }
        for (_, e) in self.list("renew")? {
            if let Action::Renew { claim } = e.action
                && let Some(c) = claims.get_mut(&claim)
                && e.author == c.author
                && e.time <= now()
            {
                c.renewal = c.renewal.max(e.time);
            }
        }
        for (_, e) in self.list("finish")? {
            if let Action::Finish { claim, completed } = e.action
                && let Some(c) = claims.get_mut(&claim)
                && e.author == c.author
                && e.time <= now()
            {
                c.finished.get_or_insert(completed);
            }
        }
        Ok(claims)
    }
    pub(crate) fn authorized_groups(&self, id: &str) -> Result<BTreeMap<Id, (PublicKey, Id)>> {
        Ok(self.requests(id)?.into_iter().filter_map(|(claim,c)| c.permitted.map(|_| (digest(format!("{id}{claim}").as_bytes()),(c.author,c.group)))).collect())
    }
    pub fn authorized_attempts(&self, id: &str) -> Result<BTreeMap<Id, PublicKey>> {
        Ok(self
            .requests(id)?
            .into_iter()
            .filter_map(|(claim, c)| {
                c.permitted
                    .map(|_| (digest(format!("{id}{claim}").as_bytes()), c.author))
            })
            .collect())
    }
    pub fn counts(&self, id: &str) -> Result<(usize, usize)> {
        let claims = self.requests(id)?;
        let at = now();
        let mut done = BTreeSet::new();
        let mut running = BTreeSet::new();
        for c in claims.values().filter(|c| c.counted(at)) {
            if c.running(at) {
                running.insert(c.author);
            } else {
                done.insert(c.author);
            }
        }
        Ok((done.len(), running.difference(&done).count()))
    }
    pub fn room(&self, id: &str, group: &str, bucket: &str) -> Result<bool> {
        let study = self.available(id)?.study;
        let own = self.home.alias(id)?.public();
        let mut slots = Occupancy::default();
        let at = now();
        for c in self.requests(id)?.values().filter(|c| c.counted(at)) {
            slots.include(c);
        }
        Ok(slots.space(
            &study,
            own,
            &digest(format!("{id}/group/{group}").as_bytes()),
            bucket,
        ))
    }
    pub fn claim(&self, id: &str, group: &str, bucket: Id) -> Result<Id> {
        ensure!(self.room(id, group, &bucket)?, "No seat available");
        self.publish(
            &self.home.alias(id)?,
            Action::Claim {
                study: id.into(),
                group: digest(format!("{id}/group/{group}").as_bytes()),
                bucket,
                nonce: crate::iroh::SecretKey::generate().public().to_string(),
            },
            None,
        )
    }
    pub fn granted(&self, id: &str, claim: &str) -> Result<bool> {
        let signer = self.home.alias(id)?.public();
        if self.available(id).is_err() {
            return Ok(false);
        }
        Ok(self
            .requests(id)?
            .get(claim)
            .is_some_and(|c| c.author == signer && c.running(now() + 15)))
    }
    pub fn renew(&self, id: &str, claim: &str) -> Result<()> {
        self.publish(
            &self.home.alias(id)?,
            Action::Renew {
                claim: claim.into(),
            },
            None,
        )?;
        Ok(())
    }
    pub fn finish(&self, id: &str, claim: &str, completed: bool) -> Result<()> {
        self.publish(
            &self.home.alias(id)?,
            Action::Finish {
                claim: claim.into(),
                completed,
            },
            None,
        )?;
        Ok(())
    }
    pub(crate) fn coordinate(&self) -> Result<()> {
        let key = self.home.key()?;
        if !self
            .permissions()?
            .allows(key.public(), now(), Role::Create)
        {
            return Ok(());
        }
        for offer in self.studies()? {
            if !offer.ready || self.get(&offer.id)?.author != key.public() {
                continue;
            }
            let tx = rusqlite::Transaction::new_unchecked(
                &self.db,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let at = now();
            let mut slots = Occupancy::default();
            let mut waiting = Vec::new();
            for (id, c) in self.requests(&offer.id)? {
                if c.counted(at) {
                    slots.include(&c);
                    if c.running(at) && c.permitted.is_some_and(|t| c.renewal > t && at >= t + 45) {
                        self.publish(&key, Action::Permit { claim: id }, None)?;
                    }
                } else if c.finished.is_none() && c.permitted.is_none() && at < c.requested + WAIT {
                    waiting.push((id, c));
                }
            }
            waiting.sort_by(|(a, x), (b, y)| (x.requested, a).cmp(&(y.requested, b)));
            if waiting.is_empty() {
                tx.commit()?;
                continue;
            }
            let guard = self.study_guard(&offer.id)?;
            for (id, c) in waiting {
                if !guard.paused(!slots.proven.is_empty())
                    && !guard.unsafe_cards.contains(&c.group)
                    && slots.space(&offer.study, c.author, &c.group, &c.bucket)
                {
                    self.publish(&key, Action::Permit { claim: id }, None)?;
                    slots.include(&c);
                }
            }
            tx.commit()?;
        }
        Ok(())
    }
}
impl Store {
    pub fn can_try(
        &self,
        study: &str,
        automatic: bool,
        limit: u32,
        session_limit: u32,
    ) -> Result<bool> {
        let at = now();
        let (done,failed):(bool,u32)=self.db.query_row("SELECT count(*) FILTER (WHERE status IN ('done','gpu'))>0,count(*) FILTER (WHERE status IN ('running','failed') AND started>=?2) FROM trials WHERE study=?1",rusqlite::params![study,if automatic {0}else{at.saturating_sub(86400) as i64}],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if done || failed >= limit {
            return Ok(false);
        }
        if !automatic {
            return Ok(true);
        }
        let recent: u32 = self.db.query_row(
            "SELECT count(*) FROM trials WHERE status IN ('running','failed','gpu') AND started>=?",
            [at.saturating_sub(3600) as i64],
            |r| r.get(0),
        )?;
        Ok(recent < session_limit)
    }
    pub fn start_trial(&self, study: &str, claim: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO trials VALUES(?,?,?,'running')",
            rusqlite::params![study, claim, now() as i64],
        )?;
        Ok(())
    }
    pub fn trial_open(&self, claim: &str) -> Result<bool> {
        Ok(self
            .db
            .prepare("SELECT 1 FROM trials WHERE claim=? AND status='running'")?
            .exists([claim])?)
    }
    pub fn end_trial(&self, claim: &str, status: &str) -> Result<()> {
        self.db.execute(
            "UPDATE trials SET status=? WHERE claim=? AND status='running'",
            [status, claim],
        )?;
        Ok(())
    }
}
