use crate::{
    model::{self, Capabilities, Experiment, Lease, Listing, Offer, Outcome, Passes, Record},
    save,
    wire::{Request, Response},
};
use anyhow::{Context, Result, bail, ensure};
use pengvin_mesh::{Action, DAY, Home, Id, Receipt, Role, Store, Study, digest, now};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    pub(super) experiment: Experiment,
    audience: Vec<String>,
    salt: String,
    pub(super) instance: String,
    pub(super) inputs: Vec<serde_json::Value>,
}

pub(super) struct Package {
    id: Id,
    salt: String,
    pub(super) experiment: Experiment,
    pub(super) data: BTreeMap<String, Vec<u8>>,
}

fn parts(exp: &Experiment) -> BTreeMap<String, usize> {
    let mut files: BTreeMap<_, _> = exp
        .plan
        .builds()
        .into_iter()
        .flat_map(|v| &v.deltas)
        .map(|d| (d.payload.clone(), d.bytes))
        .collect();
    if exp.save.is_some() {
        files.insert(save::ID.into(), save::BYTES);
    }
    files
}

pub(super) fn number(id: &str) -> i64 {
    i64::from_str_radix(&id[..13], 16).expect("study id")
}

pub fn publish(mut exp: Experiment, path: &Path, inputs: Vec<serde_json::Value>) -> Result<Id> {
    exp.validate()?;
    ensure!(exp.seal.is_none(), "Only unsigned inputs can be proposed");
    let db = Home::project().open()?;
    let key = db.home.key()?;
    let salt = iroh::SecretKey::generate().public().to_string();
    let audience = exp
        .target
        .machines
        .drain(..)
        .map(|machine| digest(format!("{salt}/{machine}").as_bytes()))
        .collect();
    if exp.save.is_some() {
        save::Save::stage(path)?;
    }
    let study = Study {
        title: exp.title.clone(),
        per_gpu: exp.sample.max_per_gpu,
        limits: limits(&exp, &salt),
        until: now() + 7 * DAY,
        issue: None,
        sample: exp.sample.machines,
    };
    pack(
        &db,
        &key,
        study,
        Header {
            experiment: exp,
            audience,
            salt,
            instance: iroh::SecretKey::generate().public().to_string(),
            inputs,
        },
        |name| Ok(fs::read(path.join(name))?),
    )
}

pub(super) fn pack(
    db: &Store,
    key: &iroh::SecretKey,
    study: Study,
    header: Header,
    mut load: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<Id> {
    header.experiment.validate()?;
    let files = parts(&header.experiment);
    let meta = serde_json::to_vec(&header)?;
    ensure!(meta.len() <= 1 << 20, "Study metadata too large");
    let mut bytes = (meta.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&meta);
    for (id, size) in files {
        let data = load(&id)?;
        ensure!(
            data.len() == size && digest(&data) == id,
            "Invalid source delta"
        );
        bytes.extend_from_slice(&data);
    }
    let id = db.publish(key, Action::Study(study), Some(&bytes))?;
    if db.permissions()?.allows(key.public(), now(), Role::Execute) {
        db.publish(key, Action::Approve { study: id.clone() }, None)?;
    }
    Ok(id)
}

fn limits(exp: &Experiment, salt: &str) -> BTreeMap<String, u32> {
    exp.target
        .distribution
        .iter()
        .map(|(a, n)| (digest(format!("{salt}/{a:?}").as_bytes()), *n))
        .collect()
}
impl Package {
    fn bucket(&self, caps: &Capabilities) -> String {
        let arch = caps
            .hardware
            .architecture
            .map(|a| format!("{a:?}"))
            .unwrap_or_default();
        digest(format!("{}/{arch}", self.salt).as_bytes())
    }
    fn read(db: &Store, id: &str) -> Result<Self> {
        let (study, bytes) = db.study_code(id)?;
        Self::decode(db, id, &study, &bytes, true)
    }

    pub(super) fn decode(
        db: &Store,
        id: &str,
        study: &Study,
        bytes: &[u8],
        player: bool,
    ) -> Result<Self> {
        let len = u32::from_le_bytes(
            bytes
                .first_chunk()
                .context("Missing study header")?
                .to_owned(),
        ) as usize;
        ensure!(
            len <= 1 << 20 && 4 + len <= bytes.len(),
            "Invalid study header"
        );
        let head: Header = serde_json::from_slice(&bytes[4..4 + len])?;
        let experiment = head.experiment;
        ensure!(
            experiment.seal.is_none()
                && experiment.title == study.title
                && experiment.sample.machines == study.sample
                && experiment.sample.max_per_gpu == study.per_gpu
                && limits(&experiment, &head.salt) == study.limits
                && experiment.target.machines.is_empty(),
            "Study does not match the signed listing"
        );
        experiment.validate()?;
        if player && !head.audience.is_empty() {
            let machine = db.home.alias("research-participant")?.public();
            ensure!(
                head.audience
                    .contains(&digest(format!("{}/{machine}", head.salt).as_bytes())),
                "Not selected for this study"
            );
        }
        let mut remaining = &bytes[4 + len..];
        let mut data = BTreeMap::new();
        for (name, size) in parts(&experiment) {
            let (part, tail) = remaining
                .split_at_checked(size)
                .context("Incomplete source delta")?;
            ensure!(digest(part) == name, "Source delta verification failed");
            data.insert(name, part.to_vec());
            remaining = tail;
        }
        ensure!(remaining.is_empty(), "Trailing study data");
        Ok(Self {
            id: id.to_owned(),
            salt: head.salt,
            experiment,
            data,
        })
    }

    fn listing(&self) -> Listing {
        Listing {
            id: number(&self.id),
            experiment: self.experiment.clone(),
            full_gpus: Vec::new(),
        }
    }

    fn fits(&self, db: &Store, caps: &Capabilities) -> Result<bool> {
        if let Some(until) = caps.until {
            let Some(schedule) = caps.schedule.iter().find(|e| e.id == number(&self.id)) else {
                return Ok(false);
            };
            if now().saturating_add(schedule.seconds) > until {
                return Ok(false);
            }
        }
        Ok(db.can_try(
            &self.id,
            caps.until.is_some(),
            model::FAILURE_LIMIT,
            model::SESSION_FAILURE_LIMIT,
        )? && db.room(&self.id, &caps.gpu_key(), &self.bucket(caps))?)
    }
}

fn active(db: &Store) -> Result<Vec<Id>> {
    crate::lab::ordered(db)
}

fn find(db: &Store, id: i64) -> Result<Id> {
    let mut all = active(db)?.into_iter().filter(|s| number(s) == id);
    let found = all
        .next()
        .context("Study was stopped or permission expired")?;
    ensure!(all.next().is_none(), "Ambiguous study number");
    Ok(found)
}

#[derive(Clone)]
pub struct Client {
    home: Home,
    held: Arc<Mutex<BTreeMap<Id, (u64, Capabilities)>>>,
}

pub(super) fn study_id(lease: &str) -> Result<&str> {
    ensure!(
        pengvin_mesh::hex(lease, 128),
        "Invalid playtest reservation"
    );
    Ok(&lease[..64])
}

#[derive(Serialize, Deserialize)]
pub(super) struct Measurement {
    machine: iroh::PublicKey,
    proof: iroh::Signature,
    pub(super) record: Record,
    // Older readers reject extra fields inside Execution but ignore extra envelope fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) shader_lists: Option<serde_json::Value>,
}

impl Measurement {
    fn binding(lease: &str, author: iroh::PublicKey) -> String {
        format!("pengvin/research/measurement/1/{author}/{lease}")
    }

    pub(super) fn participant(&self, author: iroh::PublicKey) -> Result<String> {
        self.machine.verify(
            Self::binding(&self.record.lease.id, author).as_bytes(),
            &self.proof,
        )?;
        Ok(self.machine.to_string())
    }

    fn body(
        db: &Store,
        study: &str,
        record: &Record,
        shaders: Option<model::ShaderLists>,
    ) -> Result<serde_json::Value> {
        let machine = db.home.alias("research-participant")?;
        let author = db.home.alias(study)?.public();
        let proof = machine.sign(Self::binding(&record.lease.id, author).as_bytes());
        let mut body = serde_json::json!({"machine": machine.public(), "proof": proof,"record": record});
        if let Some(lists) = shaders {
            body["shader_lists"] = serde_json::to_value(lists)?;
        }
        Ok(body)
    }
}

fn activity(
    db: &Store,
    caps: &Capabilities,
    id: Option<i64>,
    progress: Option<model::Progress>,
    compatible: Vec<i64>,
) -> Result<()> {
    let period = if id.is_some() { 15 } else { 45 };
    let token = format!("participant:{}:{}", id.unwrap_or(0), now() / period);
    if db.sent(&token)?.is_some() || db.permissions()?.recipients(Role::Evidence).is_empty() {
        return Ok(());
    }
    let machine = db.home.alias("research-participant")?.public();
    let mut capabilities = caps.clone();
    capabilities.schedule.clear();
    capabilities.until = None;
    let item = crate::lab::Machine {
        id: machine.to_string(),
        capabilities,
        compatible,
        experiment: id,
        progress,
        seen: now(),
        online: true,
    };
    let body = serde_json::to_value(item)?;
    db.submit(
        &token,
        Receipt {
            role: Role::Evidence,
            thread: "research-participant".into(),
            kind: "participant".into(),
            body,
            reply_to: None,
        },
        false,
    )?;
    Ok(())
}

impl Client {
    pub async fn browse(root: iroh::EndpointId) -> Result<Self> {
        pengvin_link::Access::experiments()?;
        let home = Home::project();
        ensure!(root == home.root, "Unknown project");
        Ok(Self {
            home,
            held: Default::default(),
        })
    }
    pub async fn new(root: iroh::EndpointId) -> Result<Self> {
        Self::browse(root).await
    }
    pub fn id(&self) -> String {
        self.home.root.to_string()
    }

    pub fn check(&self, id: i64, experiment: &Experiment) -> Result<()> {
        let db = self.home.open()?;
        let package = Package::read(&db, &find(&db, id)?)?;
        ensure!(
            serde_json::to_vec(experiment)? == serde_json::to_vec(&package.experiment)?,
            "Experiment changed"
        );
        Ok(())
    }

    pub async fn reserve(
        &self,
        offer: &Offer,
        caps: Capabilities,
        cancel: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<Box<Lease>> {
        ensure!(!*cancel.borrow(), "Experiment interrupted");
        let Response::Reserved(lease) = self
            .ask(Request::Reserve {
                id: offer.id,
                capabilities: caps,
            })
            .await?
        else {
            bail!("Study is no longer available")
        };
        let id = lease.id.clone();
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(750));
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(75);
        loop {
            tokio::select! {
                _=cancel.wait_for(|v| *v)=>break,
                _=tokio::time::sleep_until(deadline)=>break,
                _=interval.tick()=>{
                    let db=self.home.open()?;
                    let study=study_id(&id)?;
                    if db.available(study).is_err(){break;}
                    if db.granted(study,&id[64..])? {
                        db.start_trial(study,&id[64..])?;
                        return Ok(lease);
                    }
                }
            }
        }
        self.release(id).await?;
        bail!(if *cancel.borrow() {
            "Experiment interrupted"
        } else {
            "The experiment author did not confirm a slot."
        })
    }
    pub async fn release(&self, lease: Id) -> Result<Response> {
        self.ask(Request::Release { lease }).await
    }
    pub async fn ask_versioned(&self, msg: Request) -> Result<(u16, Response)> {
        Ok((model::PROTOCOL, self.ask(msg).await?))
    }
    pub async fn ask(&self, msg: Request) -> Result<Response> {
        let client = self.clone();
        tokio::task::spawn_blocking(move || {
            let prioritize = matches!(&msg,Request::List(caps) if caps.until.is_some());
            let mut reply = client.dispatch(msg)?;
            if prioritize
                && let Response::Available(offers) = &mut reply
                && offers.len() > 1
            {
                crate::lab::prioritize(&client.home.open()?, offers)?;
            }
            Ok(reply)
        })
        .await?
    }

    fn dispatch(&self, msg: Request) -> Result<Response> {
        pengvin_link::Access::experiments()?;
        ensure!(self.home.online(), "Research network is off");
        let db = self.home.open()?;
        Ok(match msg {
            Request::Browse { offset } => {
                let ids = active(&db)?;
                let listings = ids
                    .iter()
                    .skip(offset as usize)
                    .take(128)
                    .filter_map(|id| Package::read(&db, id).ok().map(|p| p.listing()))
                    .collect();
                let mut findings=Vec::new();
                if offset==0 {
                    let acl=db.permissions()?;
                    for (_,event) in db.list("finding")?.into_iter().rev(){
                        if findings.len()==128 {break;}
                        if let Action::Finding{study,result}=&event.action && acl.trusted(&event) && db.get(study).is_ok_and(|owner|owner.author==event.author && acl.trusted(&owner) && matches!(owner.action,Action::Study(_))) {
                            findings.push((number(study),result.clone()));
                        }
                    }
                }
                Response::page(listings, ids.len() > offset as usize + 128, findings)
            }
            Request::List(caps) => {
                caps.validate()?;
                let mut offers = Vec::new();
                for id in active(&db)? {
                    if let Ok(p) = Package::read(&db, &id)
                        && p.fits(&db, &caps)?
                        && let Some(o) = caps.offer(p.listing())
                    {
                        offers.push(o)
                    }
                }
                if caps.until.is_some() {
                    activity(
                        &db,
                        &caps,
                        None,
                        None,
                        offers.iter().map(|o| o.id).collect(),
                    )?;
                }
                Response::Available(offers)
            }
            Request::Reserve {
                id,
                capabilities: caps,
            } => {
                caps.validate()?;
                let package = Package::read(&db, &find(&db, id)?)?;
                ensure!(package.fits(&db, &caps)?, "Study is full");
                ensure!(
                    !db.permissions()?.recipients(Role::Telemetry).is_empty(),
                    "No authorized researchers"
                );
                let offer = caps
                    .offer(package.listing())
                    .context("This PC does not match the study")?;
                let claim = db.claim(&package.id, &caps.gpu_key(), package.bucket(&caps))?;
                let ticket = format!("{}{claim}", package.id);
                self.held
                    .lock()
                    .unwrap()
                    .insert(ticket.clone(), (now(), caps));
                Response::Reserved(Box::new(Lease { id: ticket, offer }))
            }
            Request::Fetch {
                experiment,
                payload,
                lease,
            } => {
                let id = find(&db, experiment)?;
                ensure!(
                    lease
                        .as_ref()
                        .is_none_or(|l| study_id(l).ok() == Some(id.as_str())),
                    "Study changed"
                );
                let mut p = Package::read(&db, &id)?;
                Response::Delta(p.data.remove(&payload).context("Missing source delta")?)
            }
            Request::Progress { lease, progress } => {
                let study = study_id(&lease)?;
                if !db.granted(study, &lease[64..])? {
                    return Ok(Response::Expired);
                }
                if let Some((at, caps)) = self.held.lock().unwrap().get_mut(&lease) {
                    if now() >= *at + 45 {
                        db.renew(study, &lease[64..])?;
                        *at = now();
                    }
                    let _ = activity(&db, caps, Some(number(study)), Some(progress), Vec::new());
                }
                Response::Accepted
            }
            Request::Release { lease } => {
                let id = study_id(&lease)?;
                self.held.lock().unwrap().remove(&lease);
                db.finish(id, &lease[64..], false)?;
                db.end_trial(&lease[64..], "cancelled")?;
                Response::Accepted
            }
            Request::Submit { .. } => bail!("Missing result"),
            Request::Offline => Response::Accepted,
        })
    }

    pub async fn submit(&self, mut record: Record) -> Result<Response> {
        let client = self.clone();
        tokio::task::spawn_blocking(move || {
            pengvin_link::Access::experiments()?;
            ensure!(client.home.online(), "Research network is off");
            let db = client.home.open()?;
            let id = study_id(&record.lease.id)?.to_string();
            let exp = &record.lease.offer.experiment;
            if db.get(&id).is_err() {
                return Ok(Response::Unavailable);
            }
            ensure!(number(&id) == record.lease.offer.id, "Study changed");
            let ev = db.get(&id)?;
            let Action::Study(study) = &ev.action else {
                bail!("Not a study");
            };
            let package = Package::decode(&db, &id, study, &db.contents(&ev)?, true)?;
            ensure!(
                serde_json::to_vec(exp)? == serde_json::to_vec(&package.experiment)?,
                "Study changed"
            );
            if let Some(log) = &mut record.execution.build_log {
                *log = log.shared();
            }
            let shaders = record.execution.shaders.take()
                .filter(|_| record.execution.outcome == Outcome::Completed);
            let run = &record.execution;
            run.validate(exp)?;
            let summary = serde_json::json!({
                "attempt": digest(record.lease.id.as_bytes()),
                "outcome": run.outcome,
                "incident": run.incident(),
                "crash_variant": run.crash_variant(),
                "image_match": record.image_match(),
                "output_mismatch": run.output_mismatch(exp),
                "driver": record.hardware.driver,
                "vram_gib": record.hardware.vram.div_ceil(1 << 30),
                "metrics": run.metrics(exp,Passes::Study),
                "architecture": record.hardware.architecture,
                "vendor": record.hardware.vendor,
                "revision": exp.revision(),
                "quality_issue": run.quality_issue(exp),
                "measured_ms": run.measured_ms(),
                "active_seconds": record.active_seconds,
                "mode": exp.settings.mode(),
                "scenario": exp.settings.scenario,
                "cache": exp.settings.cache,
            });
            let key = format!("benchmark:{}", record.lease.id);
            let metric = db.submit(
                &key,
                Receipt {
                    role: Role::Telemetry,
                    kind: "benchmark".into(),
                    thread: id.clone(),
                    body: summary,
                    reply_to: None,
                },
                false,
            )?;
            let details = if !db.permissions()?.recipients(Role::Evidence).is_empty() {
                let details = Receipt {
                    role: Role::Evidence,
                    kind: "measurement".into(),
                    thread: id.clone(),
                    body: Measurement::body(&db, &id, &record, shaders)?,
                    reply_to: None,
                };
                Some(db.submit(&format!("evidence:{key}"), details, false)?)
            } else {
                None
            };
            let claim = &record.lease.id[64..];
            if db.trial_open(claim)? {
                let completed = run.outcome == Outcome::Completed && run.issue(exp).is_none();
                db.finish(&id, claim, completed)?;
                db.end_trial(
                    claim,
                    if run.gpu_failed() {
                        "gpu"
                    } else if run.transient_download() {
                        "download"
                    } else if run.outcome == Outcome::Completed {
                        "done"
                    } else {
                        "failed"
                    },
                )?;
                client.held.lock().unwrap().remove(&record.lease.id);
            }
            if !db.copied(&metric)?
                || details
                    .as_ref()
                    .is_some_and(|e| !db.copied(e).unwrap_or(false))
            {
                return Ok(Response::Unavailable);
            }
            Ok(Response::Accepted)
        })
        .await?
    }
}
