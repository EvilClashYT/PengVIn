use crate::{
    mesh::{Header, Measurement, Package, number, pack},
    model::{Capabilities, Progress},
};
use anyhow::{Context, Result, bail, ensure};
use pengvin_mesh::{Action, DAY, Home, Id, Role, Store, Study, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub struct Lab(pub(super) Store);

#[derive(Serialize, Deserialize)]
pub struct Machine {
    pub id: String,
    pub capabilities: Capabilities,
    pub compatible: Vec<i64>,
    pub experiment: Option<i64>,
    pub progress: Option<Progress>,
    pub seen: u64,
    pub online: bool,
}

#[derive(Default)]
struct Schedule {
    priorities: BTreeMap<Id, i8>,
    moves: Vec<(Id, Id)>,
    sequence: u64,
}
impl Schedule {
    fn read(db: &Store) -> Result<Self> {
        let acl = db.permissions()?;
        let mut changes = Vec::new();
        for (id, e) in db.list("schedule")? {
            if acl.trusted(&e)
                && let Action::Schedule {
                    study,
                    priority,
                    before,
                    sequence,
                } = e.action
            {
                changes.push((sequence, id, study, priority, before));
            }
        }
        changes.sort_unstable();
        let mut plan = Self::default();
        for (sequence, _, study, priority, before) in changes {
            plan.sequence = sequence;
            plan.priorities.insert(study.clone(), priority);
            if let Some(before) = before {
                plan.moves.push((study, before));
            }
        }
        Ok(plan)
    }
    fn rank(&self, id: &str) -> i8 {
        self.priorities.get(id).copied().unwrap_or(0)
    }
    fn arrange(&self, ids: &mut Vec<Id>) {
        for (item, before) in &self.moves {
            if let Some(i) = ids.iter().position(|x| x == item)
                && let Some(j) = ids.iter().position(|x| x == before)
            {
                let value = ids.remove(i);
                ids.insert(if i < j { j - 1 } else { j }, value);
            }
        }
        ids.sort_by_key(|id| -self.rank(id));
    }
}

pub fn prioritize(db:&Store,offers:&mut [crate::model::Offer])->Result<()> {
    let schedule=Schedule::read(db)?;
    if schedule.moves.is_empty(){
        let ranks=schedule.priorities.iter().map(|(id,rank)|(number(id),*rank)).collect::<BTreeMap<_,_>>();
        offers.sort_by_key(|o|(-ranks.get(&o.id).copied().unwrap_or(0), !o.experiment.target.specialized()));
    }
    Ok(())
}
pub fn ordered(db: &Store) -> Result<Vec<Id>> {
    let mut ids = db
        .studies()?
        .into_iter()
        .rev()
        .filter(|o| o.ready)
        .map(|o| o.id)
        .collect();
    Schedule::read(db)?.arrange(&mut ids);
    Ok(ids)
}

pub(super) fn listing(
    id: i64,
    position: usize,
    state: &str,
    exp: &crate::model::Experiment,
) -> Value {
    json!({
        "id": id,
        "position": position,
        "state": state,
        "target": exp.sample.machines,
        "revision": exp.revision(),
        "min_protocol": exp.min_protocol,
        "names": exp.plan.names(),
        "configs": exp.configs(),
        "builds": exp.plan.build_indices(),
        "order": exp.plan.order,
        "title": exp.title,
        "filter": exp.target,
        "settings": exp.settings,
        "passes": exp.plan.order.len(),
        "variants": exp.plan.builds().len(),
        "per_gpu": exp.sample.max_per_gpu,
    })
}

impl Lab {
    pub fn open() -> Result<Self> {
        Ok(Self(Home::project().open()?))
    }
    pub fn authorized(&self) -> Result<bool> {
        let author = self.0.home.key()?.public();
        let acl = self.0.permissions()?;
        Ok(
            [Role::Create, Role::Execute, Role::Telemetry, Role::Evidence, Role::Crashes, Role::Aggregate]
                .into_iter()
                .any(|r| acl.allows(author, now(), r)),
        )
    }
    pub fn version(&self) -> Result<i64> {
        self.0.high()
    }
    fn id(&self, n: i64) -> Result<Id> {
        let acl = self.0.permissions()?;
        let mut ids = self.0.list("study")?.into_iter().filter(|(id, e)| {
            number(id) == n && acl.trusted(e) && matches!(&e.action, Action::Study(_))
        });
        let (id, _) = ids.next().context("Unknown experiment")?;
        ensure!(ids.next().is_none(), "Ambiguous experiment");
        Ok(id)
    }
    fn package(&self, id: &str) -> Result<(Study, Header, Package)> {
        let event = self.0.get(id)?;
        let bytes = self.0.contents(&event)?;
        let Action::Study(study) = event.action else {
            bail!("Not an experiment")
        };
        let p = Package::decode(&self.0, id, &study, &bytes, false)?;
        let size = u32::from_le_bytes(bytes[..4].try_into()?) as usize;
        Ok((study, serde_json::from_slice(&bytes[4..4 + size])?, p))
    }
    pub fn plan(&self, id: i64) -> Result<Value> {
        let event = self.id(id)?;
        let (study, header, _) = self.package(&event)?;
        let mut plan = crate::describe(&header.experiment, &header.inputs);
        plan["id"] = id.into();
        plan["study"] = event.into();
        plan["issue"] = study.issue.into();
        Ok(plan)
    }
    pub fn queue(&self) -> Result<Vec<Value>> {
        let schedule = Schedule::read(&self.0)?;
        let acl = self.0.permissions()?;
        let open: BTreeMap<_, _> = self
            .0
            .studies()?
            .into_iter()
            .map(|o| (o.id, o.ready))
            .collect();
        let mut ids = self
            .0
            .list("study")?
            .into_iter()
            .rev()
            .filter_map(|(id, e)| {
                (acl.trusted(&e) && matches!(e.action, Action::Study(_))).then_some(id)
            })
            .collect();
        schedule.arrange(&mut ids);
        let mut out = Vec::new();
        for (pos, id) in ids.into_iter().enumerate() {
            let Ok((study, h, _)) = self.package(&id) else {
                continue;
            };
            let exp = h.experiment;
            let (done, running) = self.0.counts(&id)?;
            let state = match open.get(&id) {
                Some(true) if done < study.sample as usize => "open",
                Some(true) => "completed",
                Some(false) => "unsigned",
                _ if study.until <= now() => "expired",
                _ => "closed",
            };
            let mut row = listing(number(&id), pos, state, &exp);
            row["priority"] = schedule.rank(&id).into();
            row["study"] = id.into();
            row["target"] = study.sample.into();
            row["done"] = done.into();
            row["running"] = running.into();
            out.push(row);
        }
        let guards = self.0.study_guards(
            out.iter()
                .filter(|v| v["state"] == "open")
                .filter_map(|v| v["study"].as_str()),
        )?;
        for row in &mut out {
            if let Some(guard) = row["study"].as_str().and_then(|id| guards.get(id)) {
                if guard.paused(row["done"] != 0) {
                    row["state"] = "paused".into();
                }
                row["quarantined"] = guard.unsafe_cards.len().into();
            }
        }
        Ok(out)
    }
    fn schedule(&self, id: i64, level: Option<i8>, before: Option<i64>) -> Result<()> {
        let plan = Schedule::read(&self.0)?;
        let study = self.id(id)?;
        let before = before.map(|b| self.id(b)).transpose()?;
        let priority = level.unwrap_or_else(|| plan.rank(before.as_ref().unwrap_or(&study)));
        self.0.publish(
            &self.0.home.key()?,
            Action::Schedule {
                study,
                priority,
                before,
                sequence: plan.sequence + 1,
            },
            None,
        )?;
        Ok(())
    }
    pub fn move_before(&self, id: i64, before: i64) -> Result<()> {
        self.schedule(id, None, Some(before))
    }
    pub fn priority(&self, id: i64, level: i64) -> Result<()> {
        self.schedule(id, Some(level.try_into()?), None)
    }
    pub fn close(&self, id: i64) -> Result<()> {
        self.0.publish(
            &self.0.home.key()?,
            Action::Stop {
                study: self.id(id)?,
            },
            None,
        )?;
        Ok(())
    }
    fn again(
        &self,
        id: i64,
        edit: impl FnOnce(&mut crate::Experiment) -> Result<()>,
    ) -> Result<Id> {
        let (mut study, mut header, mut p) = self.package(&self.id(id)?)?;
        edit(&mut header.experiment)?;
        header.instance = pengvin_mesh::iroh::SecretKey::generate()
            .public()
            .to_string();
        study.until = now() + 7 * DAY;
        pack(&self.0, &self.0.home.key()?, study, header, |name| {
            p.data.remove(name).context("Missing input")
        })
    }
    pub fn repeat(&self, id: i64, abba: bool) -> Result<Id> {
        self.again(id, |exp| {
            for variant in &mut exp.plan.variants {
                crate::canonicalize_rt(&mut variant.config);
            }
            exp.min_protocol = exp.min_protocol.max(exp.plan.protocol());
            if exp.settings.scenario == crate::model::Scenario::RushHour {
                exp.min_protocol = exp.min_protocol.max(crate::model::FULL_RUSH_HOUR);
            }
            if abba {
                ensure!(exp.plan.variants.len() == 2, "ABBA requires two variants");
                exp.plan.order = vec![0, 1, 1, 0];
            }
            Ok(())
        })
    }
    pub fn pair_nvk(&self, id: i64, max: Option<u32>) -> Result<Id> {
        self.again(id, |exp| {
            ensure!(
                exp.sample.machines == 1 && exp.target.driver == "nouveau",
                "Expected a single PC running Nouveau"
            );
            if let Some(max) = max {
                exp.target.max_ram_gib = Some(max.into());
            }
            exp.settings
                .mesa
                .as_mut()
                .context("Expected an NVK build")?
                .alternate_nouveau()?;
            Ok(())
        })
    }
    pub fn machines(&self) -> Result<Vec<Machine>> {
        let active: BTreeSet<_> = ordered(&self.0)?.iter().map(|s| number(s)).collect();
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (id, author, item) in self.0.messages(None, &["participant"])? {
            if item.role != Role::Evidence || item.kind != "participant" || seen.contains(&author) {
                continue;
            }
            if let Ok(mut m) = serde_json::from_value::<Machine>(item.body)
                && m.capabilities.validate().is_ok()
            {
                seen.insert(author);
                m.id = author.to_string();
                m.seen = self.0.get(&id)?.time;
                let ttl = if m.experiment.is_some() { 60 } else { 180 };
                m.online = m.online && now() < m.seen.saturating_add(ttl);
                m.compatible.retain(|id| active.contains(id));
                if !m.online {
                    m.compatible.clear();
                }
                if !m.online || m.experiment.is_some_and(|id| !active.contains(&id)) {
                    m.experiment = None;
                    m.progress = None;
                }
                out.push(m);
            }
        }
        Ok(out)
    }
    fn rows(
        &self,
        full: bool,
        images: Option<&Path>,
        only: Option<&str>,
        shaders: Option<&Path>,
        (study, participant): (Option<i64>, Option<&str>),
    ) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut claims = BTreeMap::new();
        let mut packages = BTreeMap::new();
        for kind in ["measurement", "benchmark"] {
            self.0
                .each_message(None, only, &[kind], |id, author, item| {
                    if !pengvin_mesh::hex(&item.thread, 64)
                        || study.is_some_and(|id| number(&item.thread) != id)
                    {
                        return Ok(());
                    }
                    if !claims.contains_key(&item.thread) {
                        let Ok((_, h, _)) = self.package(&item.thread) else {
                            return Ok(());
                        };
                        packages.insert(item.thread.clone(), serde_json::to_vec(&h.experiment)?);
                        claims.insert(
                            item.thread.clone(),
                            self.0.authorized_attempts(&item.thread)?,
                        );
                    }
                    let eligible = &claims[&item.thread];
                    let (mut row, attempt, participant) = match (item.role, item.kind.as_str()) {
                        (Role::Evidence, "measurement") => {
                            let Ok(measurement) = serde_json::from_value::<Measurement>(item.body)
                            else {
                                return Ok(());
                            };
                            let Ok(machine) = measurement.participant(author) else {
                                return Ok(());
                            };
                            let record = measurement.record;
                            let attempt = pengvin_mesh::digest(record.lease.id.as_bytes());
                            let exp = &record.lease.offer.experiment;
                            if crate::mesh::study_id(&record.lease.id).ok()
                                != Some(item.thread.as_str())
                                || record.lease.offer.id != number(&item.thread)
                                || eligible.get(&attempt) != Some(&author)
                                || serde_json::to_vec(exp)? != packages[&item.thread]
                                || exp.validate().is_err()
                                || record.execution.validate(exp).is_err()
                            {
                                return Ok(());
                            }
                            if participant.is_some_and(|p| p != machine)
                                || seen.contains(&(author, item.thread.clone(), attempt.clone()))
                            {
                                return Ok(());
                            }
                            let mut row = if full {
                                record.study_detail()?
                            } else {
                                record.view(crate::model::Passes::Study)
                            };
                            if let Some(dir) = images {
                                row["images"] =
                                    serde_json::to_value(record.execution.images(dir, &id[..32])?)?;
                            }
                            if record.execution.outcome == crate::model::Outcome::Completed
                                && let Some(value) = measurement.shader_lists
                                && let Ok(lists) = serde_json::from_value::<crate::ShaderLists>(value)
                                && lists.decoded().is_ok()
                            {
                                row["unshipped_shaders"] = json!({"found": lists.found, "left_out": lists.left_out});
                                if let Some(dir) = shaders {
                                    ensure!(pengvin_mesh::hex(&id, 64), "invalid result id");
                                    row["shader_lists"] = serde_json::to_value(lists.export(dir, &id)?)?;
                                }
                            }
                            row["incident"] = serde_json::to_value(record.execution.incident())?;
                            row["crash_variant"] = record.execution.crash_variant().into();
                            row["image_match"] = record.image_match().into();
                            row["architecture"] =
                                serde_json::to_value(record.hardware.architecture)?;
                            row["vram_gib"] = record.hardware.vram.div_ceil(1 << 30).into();
                            row["measured_ms"] = record.execution.measured_ms().into();
                            row["active_seconds"] = record.active_seconds.into();
                            row["gpu"] = record.hardware.gpu.into();
                            row["cpu"] = record.hardware.cpu.into();
                            row["driver"] = record.hardware.driver.into();
                            (row, attempt, machine)
                        }
                        (Role::Telemetry, "benchmark") if item.body.is_object() => {
                            let attempt = item.body["attempt"].as_str().unwrap_or(&id).to_owned();
                            (item.body, attempt, author.to_string())
                        }
                        _ => return Ok(()),
                    };
                    if eligible.get(&attempt) != Some(&author)
                        || !seen.insert((author, item.thread.clone(), attempt))
                    {
                        return Ok(());
                    }
                    row["lease"] = id.clone().into();
                    row["id"] = number(&item.thread).into();
                    row["participant"] = participant.into();
                    row["at"] = self.0.get(&id)?.time.into();
                    out.push(row);
                    Ok(())
                })?;
        }
        out.sort_by_key(|row| std::cmp::Reverse(row["at"].as_u64()));
        Ok(out)
    }
    pub fn announce(&self, id: i64, result: &pengvin_mesh::guard::Finding) -> Result<()> {
        let study = self.id(id)?;
        let key = self.0.home.key()?;
        ensure!(
            self.package(&study)?.1.experiment.revision() == result.revision,
            "Study changed"
        );
        self.0.publish(
            &key,
            Action::Finding {
                study,
                result: result.clone(),
            },
            None,
        )?;
        Ok(())
    }
    pub fn observations(&self, id: i64) -> Result<(crate::model::Experiment, Vec<Value>)> {
        ensure!(self.authorized()?, "Research access required");
        let (_, header, _) = self.package(&self.id(id)?)?;
        let mut rows = self.rows(false, None, None, None, (Some(id), None))?;
        rows.reverse();
        Ok((header.experiment, rows))
    }
    pub fn run_detail(&self, key: &str) -> Result<Value> {
        self.rows(true, None, Some(key), None, (None, None))?
            .pop()
            .context("Result unavailable")
    }
    pub fn studio(&self) -> Result<Value> {
        if !self.authorized()? {
            return Ok(json!({"reset":true,"queue":[],"machines":[],"results":[]}));
        }
        Ok(
            json!({"reset":true,"queue":self.queue()?,"machines":self.machines()?,"results":self.rows(false,None,None,None,(None,None))?}),
        )
    }
    pub fn export_results(
        &self,
        id: Option<i64>,
        participant: Option<&str>,
        detailed: bool,
        images: Option<&Path>,
        shaders: Option<&Path>,
    ) -> Result<()> {
        let mut rows = self.rows(detailed, images, None, shaders, (id, participant))?;
        rows.retain(|r| {
            id.is_none_or(|n| r["id"] == n) && participant.is_none_or(|p| r["participant"] == p)
        });
        crate::export(&rows)
    }
}
