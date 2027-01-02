use crate::{
    Options, Services, Spec,
    analysis::{self, Metric},
    host::Host,
    lab::Lab,
    mesh,
    model::{self, Architecture, Experiment, Scenario, Target},
    preflight, source, storage,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(clap::Args, Serialize, Deserialize)]
pub struct Request {
    baseline: String,
    candidate: String,
    #[arg(long)]
    question: String,
    #[arg(long)]
    pr: Option<u32>,
    #[arg(long,value_enum,default_value_t=Metric::Fps)]
    metric: Metric,
    #[arg(long, default_value_t = 1.)]
    margin_pct: f64,
    #[arg(long,default_value_t=24,value_parser=clap::value_parser!(u32).range(2..=500))]
    max_pcs: u32,
    #[arg(long, value_delimiter = ',')]
    architecture: Vec<Architecture>,
    #[arg(long)]
    driver: Option<String>,
    #[arg(long)]
    gpu_model: Option<String>,
    #[arg(long, value_name = "KEY=VALUE", conflicts_with = "from_telemetry")]
    candidate_set: Vec<String>,
    #[arg(long)]
    from_telemetry: bool,
    #[arg(long, requires = "from_telemetry")]
    fix: Option<String>,
    #[arg(long, requires = "mesh")]
    share_builds: bool,
    #[arg(long)]
    preview: bool,
    #[arg(long, conflicts_with = "preview")]
    follow: bool,
}

#[derive(Serialize, Deserialize, Debug, Copy, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Step {
    Image,
    Pilot,
    Sample,
    Confirm,
    Reproduce,
    Bisect,
    Fix,
}

#[derive(Serialize, Deserialize, Clone)]
struct Job {
    step: Step,
    target: Target,
    good: String,
    candidate: String,
    bad: Option<String>,
    id: Option<i64>,
    revision: Option<String>,
    reused: bool,
    #[serde(default)]
    followup: bool,
}
impl Job {
    fn next(&self, step: Step) -> Self {
        Self {
            step,
            id: None,
            revision: None,
            reused: false,
            ..self.clone()
        }
    }
    fn spec(&self, r: &Request) -> Result<Spec> {
        let crash = matches!(self.step, Step::Reproduce | Step::Bisect | Step::Fix);
        let mut spec = Spec::options(
            self.good.clone(),
            Some(self.candidate.clone()),
            &Options::default(),
        );
        spec.target = self.target.clone();
        if spec.target.vram_gib.is_some() {
            spec.min_protocol = Some(model::RISK);
        }
        spec.elevated_risk = crash;
        spec.title = r.question.clone();
        spec.settings.scenario = match self.step {
            Step::Image => Scenario::Visual,
            Step::Reproduce | Step::Bisect | Step::Fix => Scenario::Stability,
            _ => match r.metric {
                Metric::Preparation => Scenario::Compilation,
                Metric::Startup => Scenario::Startup,
                _ => Scenario::Spin,
            },
        };
        spec.sample.machines = match self.step {
            Step::Image | Step::Pilot => 1,
            Step::Sample | Step::Confirm => r.max_pcs,
            _ => r.max_pcs.min(4),
        };
        spec.order = if self.step == Step::Confirm {
            vec![1, 0, 0, 1]
        } else {
            vec![1, 0]
        };
        for v in &mut spec.variants {
            v.config.defaults = true;
            v.config.resolution = Some([1920, 1080]);
            v.config.fg = Some("off".into());
        }
        crate::apply(&mut spec.variants[1].config, &r.candidate_set, false)?;
        for v in &mut spec.variants {
            v.config.normalize()?;
            crate::canonicalize_rt(&mut v.config);
        }
        Ok(spec)
    }
}

#[derive(Serialize, Deserialize)]
struct Investigation {
    id: String,
    mesh: bool,
    request: Request,
    pending: VecDeque<Job>,
    decisions: Vec<Value>,
    #[serde(default)]
    progress: Value,
    state: String,
}

pub fn alerts(base: &str, candidate: &str) -> Result<Vec<Value>> {
    signals(base, candidate, false)
}

fn signals(base: &str, candidate: &str, wait: bool) -> Result<Vec<Value>> {
    let home = pengvin_mesh::Home::project();
    ensure!(home.online(), "Research network is off");
    let db = home.open()?;
    let acl = db.permissions()?;
    ensure!(
        acl.allows(
            home.key()?.public(),
            pengvin_mesh::now(),
            pengvin_mesh::Role::Telemetry
        ),
        "Telemetry permission required"
    );
    let mut alerts = Vec::new();
    let data = pengvin_mesh::analytics::summary(&db)?;
    if wait
        && [base, candidate]
            .iter()
            .any(|v| !data.iter().any(|row| row.revision.starts_with(*v)))
    {
        return Ok(alerts);
    }
    for row in pengvin_mesh::analytics::compare(&data, base, candidate)? {
        let (old, new) = (&row["before"], &row["after"]);
        let n = |r: &Value, k: &str| r[k].as_u64().unwrap_or(0);
        let rate = |v: &Value| n(v, "failures") as f64 / n(v, "sessions").max(1) as f64;
        let per_hour = row["extra_crashes_per_hour"].as_f64().unwrap_or_default();
        if n(old, "sessions") >= 5
            && n(new, "sessions") >= 5
            && n(new, "failures") >= 3
            && rate(new) >= rate(old) + 0.1
            && per_hour > 0.
        {
            alerts.push(json!({"architecture":new["gpu"],"driver":new["driver"],"baseline":old["revision"],"candidate":new["revision"],"before":rate(old),"after":rate(new),"extra_crashes_per_hour":per_hour}));
        }
    }
    alerts.sort_by(|a, b| {
        b["extra_crashes_per_hour"]
            .as_f64()
            .partial_cmp(&a["extra_crashes_per_hour"].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(alerts)
}

fn midpoint(repo: &Path, good: &str, bad: &str) -> Result<Option<String>> {
    let output = std::process::Command::new("git")
        .current_dir(repo)
        .args(["rev-list", "--first-parent", "--max-count=4097", bad, "--"])
        .output()?;
    ensure!(
        output.status.success(),
        "Could not walk the comparison history"
    );
    let text = String::from_utf8(output.stdout)?;
    let revisions = text.lines().collect::<Vec<_>>();
    let end = revisions
        .iter()
        .position(|id| *id == good)
        .context("Use a baseline on the candidate's first-parent history within 4096 changes")?;
    ensure!(end > 0, "No changes to isolate");
    Ok((end > 1).then(|| revisions[end / 2].to_owned()))
}

fn folder(path: &Path, mesh: bool) -> PathBuf {
    if mesh {
        pengvin_mesh::Home::project().dir
    } else {
        path.to_owned()
    }
    .join("investigations")
}
fn save(dir: &Path, plan: &Investigation) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, plan)?;
    file.as_file().sync_all()?;
    file.persist(dir.join(&plan.id))?;
    Ok(())
}

pub async fn start(
    path: &Path,
    repo: &Path,
    research: bool,
    services: &Services,
    mut r: Request,
) -> Result<()> {
    ensure!(
        model::printable(&r.question, 140) && !r.question.trim().is_empty(),
        "Enter a public question of up to 140 characters"
    );
    ensure!(
        r.margin_pct > 0. && r.margin_pct < 100.,
        "Invalid decision margin"
    );
    r.baseline = source::revision(repo, &r.baseline)?;
    r.candidate = source::revision(repo, &r.candidate)?;
    if r.from_telemetry {
        midpoint(repo, &r.baseline, &r.candidate)?;
    }
    r.fix = r
        .fix
        .as_deref()
        .map(|name| source::revision(repo, name))
        .transpose()?;
    let mut targets = Vec::new();
    if r.from_telemetry {
        ensure!(
            research,
            "Telemetry investigations run on the research network"
        );
        let mut updates = tokio::time::interval(Duration::from_secs(90));
        updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = updates.tick() => (),
                _ = tokio::signal::ctrl_c() => return Ok(()),
            }
            for alert in signals(&r.baseline, &r.candidate, r.follow)? {
                let Ok(arch) =
                    serde_json::from_value::<Architecture>(alert["architecture"].clone())
                else {
                    continue;
                };
                let Some(driver) = alert["driver"].as_str() else {
                    continue;
                };
                if (!r.architecture.is_empty() && !r.architecture.contains(&arch))
                    || r.driver.as_ref().is_some_and(|d| d != driver)
                {
                    continue;
                }
                let Some((family, version)) = driver.split_once(' ') else {
                    continue;
                };
                if version.is_empty() || !version.split('.').all(|part| part.parse::<u32>().is_ok())
                {
                    continue;
                }
                let module = match (arch.vendor(), family) {
                    (model::Vendor::Amd, "radv") => "amdgpu",
                    (model::Vendor::Nvidia, "nvk") => "nouveau",
                    (model::Vendor::Nvidia, "nvidia") => "nvidia",
                    _ => continue,
                };
                targets.push(Target {
                    gpu_model: r.gpu_model.clone().unwrap_or_default(),
                    driver: module.into(),
                    reported_driver: Some(driver.to_owned()),
                    architectures: vec![arch],
                    ..Default::default()
                });
            }
            if !targets.is_empty() {
                break;
            }
            ensure!(r.follow, "No matching rise in crash rates");
        }
        ensure!(
            targets.len() <= 8,
            "Choose a GPU or driver to narrow the investigation"
        );
    } else {
        let filter = Target {
            driver: r.driver.clone().unwrap_or_default(),
            gpu_model: r.gpu_model.clone().unwrap_or_default(),
            ..Default::default()
        };
        if r.architecture.is_empty() {
            targets.push(filter)
        } else {
            let machines = crate::machines(research, path)?;
            for arch in r.architecture.iter().collect::<BTreeSet<_>>() {
                targets.push(Target {
                    architectures: vec![*arch],
                    ..filter.clone()
                });
            }
            targets.sort_by_key(|t| {
                let count = machines
                    .iter()
                    .filter(|m| m.online && t.matches(&m.capabilities.hardware))
                    .count();
                (count == 0, count)
            });
        }
    }
    let mut key_targets = targets.clone();
    key_targets.sort_by_key(|t| (t.architectures.clone(), t.reported_driver.clone()));
    let id = model::digest(&serde_json::to_vec(&(
        &r.question,
        &r.baseline,
        &r.candidate,
        &r.candidate_set,
        r.pr,
        r.metric,
        r.max_pcs,
        r.margin_pct,
        r.from_telemetry,
        &r.fix,
        &key_targets,
        research,
        r.share_builds,
    ))?)[..16]
        .to_owned();
    let pending = targets
        .into_iter()
        .map(|target| Job {
            step: if r.from_telemetry {
                Step::Reproduce
            } else {
                Step::Image
            },
            target,
            good: r.baseline.clone(),
            candidate: r.candidate.clone(),
            bad: None,
            id: None,
            revision: None,
            reused: false,
            followup: false,
        })
        .collect();
    let follow = r.follow;
    let plan = Investigation {
        id: id.clone(),
        mesh: research,
        request: r,
        pending,
        decisions: Vec::new(),
        progress: Value::Null,
        state: "ready".into(),
    };
    if plan.request.preview {
        let bases = source::Sources::open(repo, false).await.bases();
        let tmp = tempfile::tempdir()?;
        for job in &plan.pending {
            let (exp, inputs) = job.spec(&plan.request)?.prepare(repo, &bases, tmp.path())?;
            crate::require_runtime(&inputs)?;
            for cfg in exp.configs() {
                (services.validate)(&cfg)?;
            }
        }
        return crate::export(&plan);
    }
    let dir = folder(path, research);
    storage::folder(&dir)?;
    let lock = storage::lock(&dir.join(format!("{id}.lock")))?
        .context("Investigation is already running")?;
    if !dir.join(&id).exists() {
        save(&dir, &plan)?;
    }
    drop(lock);
    advance(path, repo, research, services, &id, None, follow).await
}

enum Backend {
    Host(Host),
    Mesh(Lab),
}
impl Backend {
    fn open(path: &Path, research: bool) -> Result<Self> {
        if research {
            let home = pengvin_mesh::Home::project();
            ensure!(home.online(), "Research network is off");
            let db = home.open()?;
            let key = home.key()?.public();
            let acl = db.permissions()?;
            ensure!(
                [
                    pengvin_mesh::Role::Create,
                    pengvin_mesh::Role::Execute,
                    pengvin_mesh::Role::Telemetry
                ]
                .iter()
                .all(|r| acl.allows(key, pengvin_mesh::now(), *r)),
                "Investigation permission required"
            );
            Ok(Self::Mesh(Lab::open()?))
        } else {
            Ok(Self::Host(Host::open(path)?))
        }
    }
    fn rows(&self, id: i64) -> Result<(Experiment, Vec<Value>)> {
        match self {
            Self::Host(h) => h.observations(id),
            Self::Mesh(l) => l.observations(id),
        }
    }
    fn queue(&self) -> Result<Vec<Value>> {
        match self {
            Self::Host(h) => h
                .queue()?
                .into_iter()
                .map(|r| Ok(serde_json::to_value(r)?))
                .collect(),
            Self::Mesh(l) => l.queue(),
        }
    }
    fn announce(&self, id: i64, result: &pengvin_mesh::guard::Finding) -> Result<()> {
        match self {
            Self::Host(h) => h.announce(id, result),
            Self::Mesh(l) => l.announce(id, result),
        }
    }
    fn close(&mut self, id: i64) -> Result<()> {
        match self {
            Self::Host(h) => h.close(id),
            Self::Mesh(l) => l.close(id),
        }
    }
    fn reuse(&self, exp: &Experiment) -> Result<Option<i64>> {
        let revision = exp.revision();
        let target = serde_json::to_value(&exp.target)?;
        let mut ids = self
            .queue()?
            .into_iter()
            .filter(|q| {
                q["revision"] == revision
                    && q["state"] == "completed"
                    && q["filter"] == target
                    && q["target"] == exp.sample.machines
                    && q["per_gpu"]
                        == serde_json::to_value(exp.sample.max_per_gpu).unwrap_or_default()
            })
            .filter_map(|q| q["id"].as_i64())
            .collect::<Vec<_>>();
        ids.sort_unstable();
        for id in ids.into_iter().rev().take(8) {
            let (prev, rows) = self.rows(id)?;
            let now = storage::now();
            if prev.min_protocol == exp.min_protocol
                && prev.revision() == revision
                && rows
                    .iter()
                    .filter(|r| {
                        r["outcome"] == "completed"
                            && r["revision"] == revision
                            && r["quality_issue"].is_null()
                            && r["at"]
                                .as_u64()
                                .is_some_and(|t| t <= now && now - t <= 86400)
                    })
                    .count()
                    == exp.sample.machines as usize
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

async fn publish(
    backend: &Backend,
    job: &mut Job,
    repo: &Path,
    r: &Request,
    services: &Services,
    investigation: &str,
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let bases = source::Sources::open(repo, false).await.bases();
    let blobs = match backend {
        Backend::Host(h) => h.blobs.as_path(),
        Backend::Mesh(_) => tmp.path(),
    };
    let (exp, mut inputs) = job.spec(r)?.prepare(repo, &bases, blobs)?;
    crate::require_runtime(&inputs)?;
    for cfg in exp.configs() {
        (services.validate)(&cfg)?;
    }
    job.revision = Some(exp.revision());
    if let Some(id) = backend.reuse(&exp)? {
        job.id = Some(id);
        job.reused = true;
        return Ok(());
    }
    for input in &mut inputs {
        input["investigation"] = investigation.into();
        input["step"] = serde_json::to_value(job.step)?;
        input["pull_request"] = r.pr.into();
    }
    let checked = preflight::verify(&exp, &bases, blobs, services).await?;
    job.id = Some(match backend {
        Backend::Host(h) => h.create(&exp, &inputs)?,
        Backend::Mesh(_) => {
            let id = mesh::publish(exp, blobs, inputs)?;
            if r.share_builds
                && let Err(e) = checked.share(&id)
            {
                eprintln!("Published without the shared build: {e}");
            }
            mesh::number(&id)
        }
    });
    Ok(())
}

fn crashes(rows: &[Value], variant: u64) -> usize {
    rows.iter()
        .filter(|r| r["outcome"] == "failed" && r["crash_variant"] == variant)
        .filter_map(|r| r["participant"].as_str())
        .collect::<BTreeSet<_>>()
        .len()
}

fn decide(
    plan: &mut Investigation,
    repo: &Path,
    job: &Job,
    rows: &[Value],
    report: &analysis::Report,
    accept: Option<i64>,
    full: bool,
) -> Result<bool> {
    let mut decision = json!({"pull_request":plan.request.pr,"experiment":job.id,"step":job.step,"target":job.target,"reused":job.reused,"analysis":report});
    let mut next = None;
    let mark;
    match job.step {
        Step::Image => {
            if report.images_equal != Some(true)
                && (accept != job.id || report.images_equal.is_none())
            {
                plan.progress["blocker"] = "review_images".into();
                plan.state = "review_images".into();
                return Ok(false);
            }
            next = Some(job.next(Step::Pilot));
            mark = if report.images_equal == Some(true) {
                "images_match"
            } else {
                "images_accepted"
            };
        }
        Step::Pilot => {
            if report.overall.pcs != 1 {
                plan.state = "missing_metric".into();
                return Ok(false);
            }
            next = Some(job.next(Step::Sample));
            mark = "pilot_measured";
        }
        Step::Sample | Step::Confirm => {
            mark = report.overall.verdict;
            if job.step == Step::Sample
                && matches!(mark, "inconclusive" | "order_sensitive")
                && full
            {
                next = Some(job.next(Step::Confirm));
            }
            if next.is_none() && !job.followup {
                let mut suspects = Vec::new();
                for (kind, groups) in &report.groups {
                    for (label, estimate) in groups {
                        if estimate.verdict != "regression" || estimate.pcs == report.overall.pcs {
                            continue;
                        }
                        let mut check = job.next(Step::Sample);
                        check.followup = true;
                        match kind.as_str() {
                            "architecture" if check.target.architectures.is_empty() => {
                                let Ok(arch) =
                                    serde_json::from_value::<Architecture>(label.as_str().into())
                                else {
                                    continue;
                                };
                                check.target.architectures = vec![arch];
                            }
                            "driver"
                                if check.target.driver.is_empty()
                                    && model::printable(label, 128)
                                    && !label.starts_with("nvk-rm ") =>
                            {
                                check.target.driver = label.clone()
                            }
                            "vram_gib" if check.target.vram_gib.is_none() => {
                                let Ok(gib) = label.parse::<u64>() else {
                                    continue;
                                };
                                if gib == 0 {
                                    continue;
                                }
                                check.target.vram_gib = Some(gib);
                            }
                            _ => continue,
                        }
                        suspects.push((estimate.pcs, check));
                    }
                }
                suspects.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
                plan.pending
                    .extend(suspects.into_iter().take(2).map(|(_, job)| job));
            }
        }
        Step::Reproduce | Step::Bisect | Step::Fix => {
            let failures = crashes(rows, 1);
            if crashes(rows, 0) > 0 || (failures < 2 && (report.failed > 0 || !full)) {
                plan.progress["blocker"] = "review_crashes".into();
                plan.state = "review_crashes".into();
                return Ok(false);
            }
            if job.step == Step::Fix {
                mark = if failures >= 2 {
                    "fix_failed"
                } else {
                    "not_reproduced_with_fix"
                };
            } else if failures == 0 && job.step == Step::Reproduce {
                mark = "not_reproduced";
            } else {
                let (good, bad) = if failures >= 2 {
                    (&job.good, &job.candidate)
                } else {
                    (
                        &job.candidate,
                        job.bad.as_ref().context("Missing failing version")?,
                    )
                };
                if let Some(mid) = midpoint(repo, good, bad)? {
                    let mut probe = job.next(Step::Bisect);
                    probe.good = good.clone();
                    probe.bad = Some(bad.clone());
                    probe.candidate = mid;
                    next = Some(probe);
                    mark = "narrowed";
                } else {
                    mark = "suspected_change";
                    decision["suspect"] = bad.as_str().into();
                    if let Some(fix) = &plan.request.fix {
                        let mut check = job.next(Step::Fix);
                        check.good = plan.request.baseline.clone();
                        check.candidate = fix.clone();
                        next = Some(check);
                    }
                }
            }
        }
    }
    decision["result"] = mark.into();
    plan.decisions.push(decision);
    plan.pending.pop_front();
    if let Some(job) = next {
        plan.pending.push_front(job);
    }
    plan.state = if plan.pending.is_empty() {
        "finished"
    } else {
        "ready"
    }
    .into();
    Ok(true)
}

pub async fn advance(
    path: &Path,
    repo: &Path,
    research: bool,
    services: &Services,
    id: &str,
    accept: Option<i64>,
    follow: bool,
) -> Result<()> {
    ensure!(model::hex(id, 16), "Invalid investigation id");
    let dir = folder(path, research);
    let _lock =
        storage::lock(&dir.join(format!("{id}.lock")))?.context("Investigation already running")?;
    let mut plan: Investigation = serde_json::from_slice(&fs::read(dir.join(id))?)?;
    ensure!(
        plan.id == id && plan.mesh == research,
        "Different investigation"
    );
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut prior = None;
    while let Some(active) = plan.pending.front_mut() {
        let mut db = Backend::open(path, research)?;
        if active.id.is_none() {
            publish(&db, active, repo, &plan.request, services, id).await?;
            plan.state = "waiting".into();
            save(&dir, &plan)?;
            eprintln!(
                "Investigation {id}: experiment {}",
                plan.pending[0].id.unwrap()
            );
        }
        let job = plan.pending[0].clone();
        let n = job.id.context("Missing experiment")?;
        let queues = db.queue()?;
        let q = queues
            .iter()
            .find(|q| q["id"] == n)
            .context("Experiment not available")?;
        ensure!(
            q["revision"] == job.revision.as_deref().unwrap_or_default(),
            "Experiment changed during the investigation"
        );
        let full = q["state"] == "completed";
        let gate = matches!(q["state"].as_str(), Some("paused" | "closed" | "expired"));
        let (exp, mut rows) = db.rows(n)?;
        rows.retain(|row| row["revision"] == exp.revision());
        let report = analysis::analyze(&exp, &rows, plan.request.metric, plan.request.margin_pct)?;
        let done = q["done"].as_u64().unwrap_or_default();
        let missing = q["target"]
            .as_u64()
            .unwrap_or_default()
            .saturating_sub(done);
        let running = q["running"].as_u64().unwrap_or_default();
        let times = rows
            .iter()
            .filter(|r| r["outcome"] == "completed")
            .filter_map(|r| r["at"].as_u64())
            .collect::<Vec<_>>();
        let eta = if full {
            Some(0)
        } else if let (Some(first), Some(last)) = (times.iter().min(), times.iter().max())
            && last > first
            && times.len() >= 3
            && storage::now().saturating_sub(*last) < 3600
        {
            Some(
                (last - first)
                    .saturating_mul(missing)
                    .div_ceil((times.len() - 1) as u64),
            )
        } else {
            None
        };
        let blocker = if gate || q["state"] == "unsigned" {
            q["state"].clone()
        } else if report.gpu_faults > 0 {
            "gpu_fault".into()
        } else if running == 0 && missing > 0 {
            "waiting_for_participants".into()
        } else {
            Value::Null
        };
        plan.progress = json!({"experiment":n,"step":job.step,"pairs":report.overall.pcs,"completed":done,"remaining":missing,"running":running,"failed":report.failed,"next_pcs":report.overall.next_pcs,"estimated_seconds_left_in_stage":eta,"blocker":blocker});
        let crash = plan.request.from_telemetry && crashes(&rows, 1) >= 2;
        let enough = matches!(job.step, Step::Sample | Step::Confirm)
            && matches!(
                report.overall.verdict,
                "regression" | "equivalent" | "improvement"
            );
        if report.gpu_faults > 0 && !gate && !full && !job.reused {
            db.close(n)?;
        }
        if report.gpu_faults > 0 || (gate && !(q["state"] == "paused" && crash)) {
            plan.state = if report.gpu_faults > 0 {
                "gpu_fault"
            } else {
                "paused"
            }
            .into();
            save(&dir, &plan)?;
            break;
        }
        let synced = rows
            .iter()
            .filter(|r| {
                r["outcome"] == "completed"
                    && r["quality_issue"].is_null()
                    && r["output_mismatch"].is_null()
            })
            .filter_map(|r| r["participant"].as_str())
            .collect::<BTreeSet<_>>()
            .len() as u64;
        let missing_evidence = full && synced < done;
        if missing_evidence {
            plan.state = "waiting_for_evidence".into();
            plan.progress["blocker"] = "waiting_for_evidence".into();
        }
        if !missing_evidence && (full || enough || crash) {
            if !full && !gate && !job.reused {
                db.close(n)?;
            }
            let more = decide(&mut plan, repo, &job, &rows, &report, accept, full)?;
            save(&dir, &plan)?;
            if more
                && !job.reused
                && matches!(job.step, Step::Sample | Step::Confirm)
                && report.overall.pcs >= 6
            {
                let finding = pengvin_mesh::guard::Finding {
                    revision: exp.revision(),
                    metric: report.metric.key().into(),
                    verdict: report.overall.verdict.into(),
                };
                if let Err(e) = db.announce(n, &finding) {
                    eprintln!("Participant update unavailable: {e}");
                }
            }
            if more {
                prior = None;
                continue;
            }
            break;
        }
        if !missing_evidence {
            plan.state = "waiting".into();
        }
        let progress = (n, rows.len(), q["running"].as_u64());
        if prior != Some(progress) {
            save(&dir, &plan)?;
            eprintln!(
                "Experiment {n}: {} pairs, {} failures, {} to next decision",
                report.overall.pcs, report.failed, report.overall.next_pcs
            );
            prior = Some(progress);
        }
        if !follow {
            break;
        }
        drop(db);
        tokio::select! {_=tick.tick()=>(),_=tokio::signal::ctrl_c()=>break}
    }
    let mut result = serde_json::to_value(&plan)?;
    if let Some(number) = plan.request.pr {
        result["pull_request"] =
            format!("https://git.pengvin.dev/pengvin/pengvin/pulls/{number}").into();
    }
    let decisions = plan
        .decisions
        .iter()
        .filter(|row| {
            matches!(
                row["step"].as_str(),
                Some("sample" | "confirm" | "reproduce" | "bisect" | "fix")
            ) && row["result"] != "narrowed"
        })
        .map(|row| {
            json!({
                "experiment":row["experiment"],"target":row["target"],"decision":row["result"],
                "change_pct":row["analysis"]["overall"]["change_pct"],"suspect":row["suspect"]
            })
        })
        .collect::<Vec<_>>();
    let spent = plan
        .decisions
        .iter()
        .filter(|row| row["reused"] != true)
        .try_fold(0u64, |total, row| {
            total.checked_add(row["analysis"]["active_seconds"].as_u64()?)
        });
    let answered = decisions
        .iter()
        .filter(|row| {
            matches!(
                row["decision"].as_str(),
                Some("improvement" | "equivalent" | "regression" | "fix_failed")
            )
        })
        .count();
    result["completed_stages"] = json!({
        "decisions":answered,
        "active_seconds":spent,
        "decisions_per_pc_hour":spent.filter(|&s| s>0).map(|s|answered as f64*3600./s as f64)
    });
    result["conclusions"] = decisions.into();
    crate::export(&result)
}
