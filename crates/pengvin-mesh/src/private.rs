use crate::{
    Action, DAY, Home, Id, Role, Store, digest,
    iroh::{PublicKey, SecretKey},
    now,
    store::private_dir,
};
use age::{secrecy::ExposeSecret, x25519};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub author: PublicKey,
    pub inbox: String,
    proof: crate::iroh::Signature,
}

impl Person {
    pub fn check(&self) -> Result<()> {
        self.author.verify(
            format!("pengvin/research/inbox/1/{}", self.inbox).as_bytes(),
            &self.proof,
        )?;
        self.inbox
            .parse::<x25519::Recipient>()
            .map_err(|s| anyhow!(s))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub role: Role,
    pub kind: String,
    pub thread: String,
    pub body: serde_json::Value,
    pub reply_to: Option<String>,
}

impl Receipt {
    pub fn response(&self) -> Option<(&str, Option<&str>)> {
        if self.kind != "reply" {
            return None;
        }
        let (text, fixed) = if let Some(text) = self.body.as_str() {
            (text, None)
        } else {
            let build = self.body["fixed_in"].as_str()?;
            if self.role != Role::Crashes
                || !(7..=40).contains(&build.len())
                || !crate::hex(build, build.len())
            {
                return None;
            }
            (self.body["text"].as_str()?, Some(build))
        };
        (!text.trim().is_empty() && text.chars().count() <= pengvin_core::diagnostics::TEXT_LIMIT)
            .then_some((text, fixed))
    }
}

fn inbox(path: &Path) -> Result<x25519::Identity> {
    let parent = path.parent().context("No key directory")?;
    private_dir(parent)?;
    if !path.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(
            x25519::Identity::generate()
                .to_string()
                .expose_secret()
                .as_bytes(),
        )?;
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(path) {
            Ok(_) => (),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.error.into()),
        }
    }
    fs::read_to_string(path)?
        .trim()
        .parse()
        .map_err(|_| anyhow!("Could not open inbox key"))
}

impl Home {
    pub fn person(&self) -> Result<Person> {
        let key = self.key()?;
        let inbox = inbox(&self.dir.join("keys/inbox"))?.to_public().to_string();
        let proof = key.sign(format!("pengvin/research/inbox/1/{inbox}").as_bytes());
        Ok(Person {
            author: key.public(),
            inbox,
            proof,
        })
    }

    pub fn alias(&self, domain: &str) -> Result<SecretKey> {
        pengvin_link::key(
            &self
                .dir
                .join("keys/aliases")
                .join(digest(domain.as_bytes())),
        )
    }

    fn reply_key(&self, thread: &str) -> Result<x25519::Identity> {
        inbox(
            &self
                .dir
                .join("keys/replies")
                .join(digest(thread.as_bytes())),
        )
    }
}

fn encrypt(message: &impl Serialize, recipients: &[String]) -> Result<Vec<u8>> {
    ensure!(!recipients.is_empty(), "No active readers for this report");
    let readers = recipients
        .iter()
        .map(|s| s.parse::<x25519::Recipient>().map_err(|s| anyhow!(s)))
        .collect::<Result<Vec<_>>>()?;
    let cipher = age::Encryptor::with_recipients(readers.iter().map(|r| r as &dyn age::Recipient))?;
    let mut output = Vec::new();
    let mut writer = cipher.wrap_output(&mut output)?;
    serde_json::to_writer(&mut writer, message)?;
    writer.finish()?;
    Ok(output)
}

fn decrypt(
    root: PublicKey,
    author: PublicKey,
    bytes: &[u8],
    key: &x25519::Identity,
) -> Result<Receipt> {
    let decryptor = age::Decryptor::new(bytes)?;
    let mut stream = decryptor.decrypt(std::iter::once(key as &dyn age::Identity))?;
    let mut plain = Vec::new();
    stream.read_to_end(&mut plain)?;
    let (group, sender, item): (PublicKey, PublicKey, Receipt) = serde_json::from_slice(&plain)?;
    ensure!(group == root && sender == author, "Invalid sender");
    Ok(item)
}

fn is_reader(role: Role) -> bool {
    matches!(
        role,
        Role::Aggregate | Role::Telemetry | Role::Crashes | Role::Evidence
    )
}

pub(crate) struct Reader {
    key: x25519::Identity,
    author: PublicKey,
    root: PublicKey,
    pub cursor: Id,
}

impl Reader {
    pub fn open(db: &Store, relay: bool) -> Result<Option<Self>> {
        if relay {
            return Ok(None);
        }
        let author = db.home.key()?.public();
        let acl = db.permissions()?;
        let grants = acl
            .active
            .iter()
            .filter(|(_, (_, _, g))| {
                g.person.author == author && g.roles.iter().copied().any(is_reader)
            })
            .map(|(id, _)| id.as_str())
            .collect::<String>();
        if grants.is_empty() && author != db.home.root {
            return Ok(None);
        }
        let key = inbox(&db.home.dir.join("keys/inbox"))?;
        let cursor = digest(format!("{grants}:{}", key.to_public()).as_bytes());
        Ok(Some(Self {
            key,
            author,
            root: db.home.root,
            cursor,
        }))
    }

    pub fn addressed(&self, event: &crate::Event, address: &str, acl: &crate::Permissions) -> bool {
        let Some(block) = &event.block else {
            return false;
        };
        let Ok(encoded) = URL_SAFE_NO_PAD.decode(address) else {
            return false;
        };
        let Ok(plain) = age::decrypt(&self.key, &encoded) else {
            return false;
        };
        let Ok((root, sender, id, role)) =
            serde_json::from_slice::<(PublicKey, PublicKey, Id, Role)>(&plain)
        else {
            return false;
        };
        root == self.root
            && event.author == sender
            && block.id == id
            && is_reader(role)
            && acl.allows(self.author, now(), role)
    }
}

impl Store {
    pub fn sent(&self, token: &str) -> Result<Option<Id>> {
        Ok(self
            .db
            .query_row("SELECT s.event FROM sent s JOIN events e ON e.id=s.event WHERE s.token=? AND e.expires>unixepoch()", [token], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn submit(&self, token: &str, mut item: Receipt, replies: bool) -> Result<Id> {
        ensure!(
            is_reader(item.role) && item.role != Role::Aggregate,
            "Invalid recipient group"
        );
        if let Some(id) = self.sent(token)? {
            return Ok(id);
        }
        let readers = self.permissions()?.recipients(item.role);
        item.reply_to = if replies {
            Some(self.home.reply_key(&item.thread)?.to_public().to_string())
        } else {
            None
        };
        if let Some(owner) = &item.reply_to {
            self.db.execute(
                "INSERT OR IGNORE INTO mailboxes VALUES(?)",
                [digest(owner.as_bytes())],
            )?;
        }
        let signer = self.home.alias(&item.thread)?;
        self.post_private(token, &signer, &item, &readers)
    }

    pub(crate) fn post_private(
        &self,
        token: &str,
        signer: &SecretKey,
        item: &Receipt,
        readers: &[String],
    ) -> Result<Id> {
        let author = signer.public();
        let bytes = encrypt(&(self.home.root, author, item), readers)?;
        let delivery = if item.kind == "reply" {
            None
        } else {
            let routing = (self.home.root, author, digest(&bytes), item.role);
            Some(URL_SAFE_NO_PAD.encode(encrypt(&routing, readers)?))
        };
        let tx = self.db.unchecked_transaction()?;
        if let Some(id) = self.sent(token)? {
            return Ok(id);
        }
        let mailbox = (item.kind == "reply").then(|| digest(readers[0].as_bytes()));
        let id = self.publish(
            signer,
            Action::Parcel {
                until: now()
                    + if item.kind == "participant" {
                        180
                    } else {
                        14 * DAY
                    },
                mailbox,
                delivery,
            },
            Some(&bytes),
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO sent VALUES(?,?)",
            params![token, id],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn copied(&self, id: &str) -> Result<bool> {
        Ok(self
            .db
            .prepare_cached("SELECT 1 FROM copied WHERE id=?")?
            .exists([id])?)
    }

    pub fn withdraw_all(&self, thread: &str) -> Result<()> {
        let author = self.home.alias(thread)?;
        let mut q = self.db.prepare(
            "SELECT id FROM events WHERE local=1 AND author=? AND kind='parcel' AND expires>?",
        )?;
        let ids = q
            .query_map(params![author.public().to_string(), now() as i64], |r| {
                r.get(0)
            })?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        drop(q);
        for parcel in ids {
            self.publish(&author, Action::Withdraw { parcel }, None)?;
        }
        self.prune()
    }

    pub fn withdraw(&self, token: &str, thread: &str) -> Result<()> {
        if let Some(parcel) = self.sent(token)?
            && self.get(&parcel).is_ok()
        {
            self.publish(&self.home.alias(thread)?, Action::Withdraw { parcel }, None)?;
            self.prune()?;
        }
        Ok(())
    }

    pub fn reply(&self, id: &str, text: String, fixed_in: Option<String>) -> Result<Id> {
        let key = inbox(&self.home.dir.join("keys/inbox"))?;
        let ev = self.get(id)?;
        ensure!(
            matches!(ev.action, Action::Parcel { mailbox: None, .. }),
            "Not a private message"
        );
        let item = decrypt(self.home.root, ev.author, &self.contents(&ev)?, &key)?;
        let signer = self.home.key()?;
        ensure!(
            is_reader(item.role)
                && self
                    .permissions()?
                    .allows(signer.public(), now(), item.role),
            "Not authorized to reply"
        );
        let recipient = item.reply_to.context("Replies disabled")?;
        let reply = Receipt {
            kind: "reply".into(),
            thread: item.thread,
            body: match fixed_in {
                Some(build) => serde_json::json!({"text": text, "fixed_in": build}),
                None => text.into(),
            },
            role: item.role,
            reply_to: None,
        };
        ensure!(
            reply.response().is_some(),
            "Enter a reply and check the commit ID."
        );
        let token = digest(&serde_json::to_vec(&(id, &reply.body))?);
        self.post_private(&token, &signer, &reply, &[recipient])
    }

    pub fn inbox(&self, thread: Option<&str>) -> Result<Vec<(Id, PublicKey, Receipt)>> {
        self.read_mail(thread, None, &[])
    }

    pub fn messages(
        &self,
        only: Option<&str>,
        kinds: &[&str],
    ) -> Result<Vec<(Id, PublicKey, Receipt)>> {
        self.read_mail(None, only, kinds)
    }

    fn read_mail(
        &self,
        thread: Option<&str>,
        only: Option<&str>,
        kinds: &[&str],
    ) -> Result<Vec<(Id, PublicKey, Receipt)>> {
        let mut results = Vec::new();
        self.each_message(thread, only, kinds, |id, author, item| {
            results.push((id, author, item));
            Ok(())
        })?;
        Ok(results)
    }

    pub fn each_message(
        &self,
        thread: Option<&str>,
        only: Option<&str>,
        kinds: &[&str],
        visit: impl FnMut(Id, PublicKey, Receipt) -> Result<()>,
    ) -> Result<()> {
        self.scan_mail(thread, only, kinds, None, usize::MAX, visit)
    }

    pub fn recent_messages(
        &self,
        kinds: &[&str],
        sender: Option<PublicKey>,
        limit: usize,
        visit: impl FnMut(Id, PublicKey, Receipt) -> Result<()>,
    ) -> Result<()> {
        self.scan_mail(None, None, kinds, sender, limit, visit)
    }

    fn scan_mail(
        &self,
        thread: Option<&str>,
        only: Option<&str>,
        kinds: &[&str],
        sender: Option<PublicKey>,
        mut left: usize,
        mut visit: impl FnMut(Id, PublicKey, Receipt) -> Result<()>,
    ) -> Result<()> {
        let permissions = self.permissions()?;
        let author = self.home.key()?.public();
        if thread.is_none()
            && ![
                Role::Aggregate,
                Role::Crashes,
                Role::Telemetry,
                Role::Evidence,
            ]
            .into_iter()
            .any(|r| permissions.allows(author, now(), r))
        {
            return Ok(());
        }
        let key = match thread {
            Some(t) => self.home.reply_key(t)?,
            None => inbox(&self.home.dir.join("keys/inbox"))?,
        };
        let reader = digest(key.to_public().to_string().as_bytes());
        let target = thread.map(|_| &reader);
        let categories = kinds
            .iter()
            .map(|kind| digest(kind.as_bytes()))
            .collect::<Vec<_>>();
        let mut stmt=self.db.prepare("SELECT e.id,e.body,r.category FROM events e LEFT JOIN received r ON e.id=r.id AND r.reader=?1 WHERE e.kind='parcel' AND e.expires>?2 AND (?3 IS NULL OR e.id=?3) AND (?4 IS NULL OR e.author=?4) ORDER BY e.at DESC,e.id DESC")?;
        let mut rows = stmt.query(params![
            reader,
            now() as i64,
            only,
            sender.map(|key| key.to_string())
        ])?;
        let mut index = Vec::new();
        while left > 0
            && let Some(row) = rows.next()?
        {
            let known: Option<String> = row.get(2)?;
            if known
                .as_ref()
                .is_some_and(|k| k.is_empty() || !categories.is_empty() && !categories.contains(k))
            {
                continue;
            }
            let ev: crate::Event = serde_json::from_slice(row.get_ref(1)?.as_blob()?)?;
            if !matches!(&ev.action,Action::Parcel{mailbox,..} if mailbox.as_ref()==target) {
                continue;
            }
            let id: String = row.get(0)?;
            let Ok(bytes) = self.contents(&ev) else {
                continue;
            };
            let result = decrypt(self.home.root, ev.author, &bytes, &key);
            if known.is_none() {
                index.push((
                    id.clone(),
                    result
                        .as_ref()
                        .map(|r| digest(r.kind.as_bytes()))
                        .unwrap_or_default(),
                ));
            }
            let Ok(item) = result else { continue };
            if !is_reader(item.role) || !kinds.is_empty() && !kinds.contains(&item.kind.as_str()) {
                continue;
            }
            let allowed = match thread {
                Some(t) => {
                    item.thread == t
                        && item.kind == "reply"
                        && permissions.allows(ev.author, ev.time, item.role)
                }
                None if item.role == Role::Aggregate => {
                    item.kind == "totals"
                        && item.reply_to.is_none()
                        && permissions.allows(author, now(), Role::Aggregate)
                        && permissions.allows(ev.author, ev.time, Role::Telemetry)
                }
                None => permissions.allows(author, now(), item.role) && item.kind != "reply",
            };
            if allowed {
                visit(id, ev.author, item)?;
                left -= 1;
            }
        }
        drop(rows);
        if !index.is_empty() {
            let tx = self
                .db
                .is_autocommit()
                .then(|| self.db.unchecked_transaction())
                .transpose()?;
            let mut save = self.db.prepare_cached(
                "INSERT OR IGNORE INTO received SELECT id,?2,?3 FROM events WHERE id=?1",
            )?;
            for (id, category) in index {
                save.execute(params![id, reader, category])?;
            }
            if let Some(tx) = tx {
                tx.commit()?;
            }
        }
        Ok(())
    }
}
