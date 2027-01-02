pub use crate::executor::Tasks;
pub use crate::model::{FrameProgress, Mode, Pace, Progress, RouteProgress, Stage};
use crate::{
    Services,
    client::Client,
    executor::{Checkpoint, Executor, Source, Work},
    model::{Capabilities, Execution, Failure, Hardware, Lease, Offer, Outcome, Passes, Record, Stopped},
    sandbox, source, storage,
    wire::{Request, Response},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

#[derive(Clone, Copy)]
pub enum TimeLimit {
    Until(u64),
    Unlimited,
}

impl TimeLimit {
    pub fn deadline(self) -> Option<u64> {
        match self {
            Self::Until(end) => Some(end),
            Self::Unlimited => None,
        }
    }
}

pub enum Command {
    Refresh {
        profile: Option<String>,
    },
    Preview {
        id: i64,
    },
    Detail(String),
    Review {
        id: String,
        send: bool,
    },
    Run {
        id: i64,
    },
    Automatic {
        seconds: Option<u64>,
        profile: Option<String>,
    },
    Pause(std::sync::mpsc::Sender<()>),
    Hold,
    Continue,
    Resume,
    Stop,
    Exit,
}
pub struct Listing {
    pub blocked: Option<String>,
    pub offer: crate::model::Offer,
    pub seconds: u64,
    pub preparing: bool,
    pub completed: usize,
}
pub enum Event {
    Setup(Option<String>),
    StartResult(Result<()>),
    Closed(String),
    Public(Option<Vec<serde_json::Value>>),
    Available {
        offers: Vec<Listing>,
        unavailable_reason: Option<String>,
        gpu: String,
        profile: Option<String>,
    },
    History {
        rows: Vec<serde_json::Value>,
    },
    Detail {
        id: String,
        row: Result<serde_json::Value>,
    },
    Preview {
        id: i64,
        patches: Result<Vec<String>>,
    },
    Progress {
        id: i64,
        device: bool,
        title: String,
        progress: Progress,
        tasks: Option<Tasks>,
    },
    Automatic(Option<TimeLimit>),
    VersionMismatch {
        message: String,
    },
    Error {
        message: String,
    },
    Idle,
    Held,
    /// The title has the PC. `held`: the player had paused the run before that.
    Paused {
        held: bool,
    },
}
impl Event {
    fn progress(
        id: i64,
        experiment: &crate::model::Experiment,
        progress: Progress,
        tasks: Option<Tasks>,
    ) -> Self {
        Self::Progress {
            id,
            device: experiment.settings.scenario == crate::model::Scenario::Device,
            title: experiment.title.clone(),
            progress,
            tasks,
        }
    }
}
type Emit = Arc<dyn Fn(Event) -> Result<()> + Send + Sync>;
const REVIEW: &str = "review-screenshots-v1";
const HELD: i64 = 4;
const WITHHELD: i64 = 5;
pub fn reviews_screenshots() -> bool {
    storage::root().join(REVIEW).try_exists().unwrap_or(true)
}
pub fn review_screenshots(on: bool) -> Result<()> {
    let root = storage::root();
    let path = root.join(REVIEW);
    let result = if on {
        storage::folder(&root)?;
        std::fs::File::create_new(&path).map(drop)
    } else {
        std::fs::remove_file(&path)
    };
    match result {
        Err(error) if path.try_exists().ok() != Some(on) => {
            Err(error).context("Could not save the screenshot review choice")
        }
        _ => Ok(()),
    }
}
struct Download<'a> {
    client: &'a Client,
    experiment: i64,
    lease: Option<&'a str>,
}
impl Source for Download<'_> {
    fn shared(
        &self,
        source: &str,
        compiler: &str,
        output: &std::path::Path,
    ) -> Result<Option<crate::executor::Build>> {
        let (Client::Research(_), Some(ticket)) = (self.client, self.lease) else {
            return Ok(None);
        };
        crate::preflight::receive(crate::mesh::study_id(ticket)?, source, compiler, output)
    }
    async fn fetch(&self, payload: &str) -> Result<Vec<u8>> {
        let fetch = || {
            self.client.ask(Request::Fetch {
                lease: self.lease.map(str::to_owned),
                experiment: self.experiment,
                payload: payload.to_owned(),
            })
        };
        let response = match fetch().await {
            Err(error) if crate::wire::download_interrupted(&error) => fetch().await?,
            result => result?,
        };
        match response {
            Response::Delta(bytes) => Ok(bytes),
            _ => anyhow::bail!("invalid experiment download"),
        }
    }
}
pub(crate) fn store_findings(
    host: &str,
    findings: &[(i64, pengvin_mesh::guard::Finding)],
) -> Result<()> {
    let mut history = History::open(host)?;
    let tx = history.db.transaction()?;
    for (id, result) in findings.iter().take(128).rev() {
        if result.valid() {
            tx.execute("INSERT INTO findings SELECT ?4,?1,?2,?3 WHERE EXISTS(SELECT 1 FROM records WHERE host=?4 AND completed=?1 AND pending=0) ON CONFLICT(host,experiment,revision) DO UPDATE SET result=excluded.result WHERE findings.result!=excluded.result",params![id,result.revision,serde_json::to_string(result)?,host])?;
        }
    }
    tx.commit()?;
    Ok(())
}
struct History {
    db: Connection,
    host: String,
    version: std::cell::Cell<u64>,
}
impl History {
    fn open(host: &str) -> Result<Self> {
        let path = storage::root();
        storage::folder(&path)?;
        let research = host == pengvin_mesh::Home::project().root.to_string();
        let db = Connection::open(path.join(if research {
            "research-runs.sqlite"
        } else {
            "runs.sqlite"
        }))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS findings(host TEXT NOT NULL,experiment INTEGER NOT NULL,revision TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(host,experiment,revision));
            CREATE TABLE IF NOT EXISTS running(host TEXT PRIMARY KEY, id TEXT NOT NULL, at INTEGER NOT NULL, data BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS records(id TEXT PRIMARY KEY, host TEXT NOT NULL, at INTEGER NOT NULL, data BLOB NOT NULL, pending INTEGER NOT NULL, completed INTEGER);
            CREATE INDEX IF NOT EXISTS completed_experiments ON records(host, pending, completed);
            CREATE INDEX IF NOT EXISTS recent_records ON records(at DESC);
            CREATE TABLE IF NOT EXISTS summaries(id TEXT PRIMARY KEY REFERENCES records(id) ON DELETE CASCADE,view TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS attempts(id TEXT PRIMARY KEY REFERENCES records(id) ON DELETE CASCADE,at INTEGER NOT NULL);")?;
        Ok(Self {
            db,
            version: std::cell::Cell::default(),
            host: host.to_owned(),
        })
    }
    fn version(&self) -> Result<u64> {
        Ok(self
            .db
            .pragma_query_value(None, "data_version", |r| r.get(0))?)
    }
    fn claim(&self, host: &str) -> Result<Option<std::fs::File>> {
        let Some(lock) = storage::lock(&storage::root().join(format!("{host}.run.lock")))? else {
            return Ok(None);
        };
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO records SELECT id,host,at,data,1,NULL FROM running WHERE host=?1",
            [host],
        )?;
        tx.execute("DELETE FROM running WHERE host=?1", [host])?;
        tx.commit()?;
        Ok(Some(lock))
    }
    fn mark(
        &mut self,
        host: &str,
        lease: &Lease,
        hardware: &Hardware,
        stage: Stage,
        step: usize,
    ) -> Result<()> {
        let mut stopped = Stopped::at(&lease.offer.experiment, stage, step);
        stopped.reason = Some("PengVIn closed before the run finished".into());
        let record = Record {
            lease: lease.clone(),
            hardware: hardware.clone(),
            active_seconds: None,
            at: storage::now(),
            execution: Execution::failed(Failure::Interrupted, Some(stopped)),
        };
        self.db.execute(
            "INSERT OR REPLACE INTO running VALUES(?1,?2,?3,?4)",
            params![
                host,
                lease.id,
                record.at as i64,
                zstd::bulk::compress(&serde_json::to_vec(&record)?, 1)?
            ],
        )?;
        Ok(())
    }
    fn clear(&self, host: &str, lease: &str) -> Result<()> {
        self.db.execute("DELETE FROM running WHERE host=?1 AND id=?2", params![host, lease])?;
        Ok(())
    }
    fn add(&self, host: &str, r: &mut Record, review: bool) -> Result<()> {
        // Keep the record readable on disk even when the optional list pushes it over the limit.
        let mut data = serde_json::to_vec(r)?;
        if data.len() > crate::wire::RECORD_LIMIT && r.execution.shaders.take().is_some() {
            data = serde_json::to_vec(r)?;
        }
        self.db.execute(
            "INSERT INTO records VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO NOTHING",
            params![
                r.lease.id,
                host,
                r.at as i64,
                zstd::bulk::compress(&data, 3)?,
                if r.execution.outcome == Outcome::Cancelled {
                    3
                } else if review {
                    HELD
                } else {
                    1
                },
                (r.execution.outcome == Outcome::Completed).then_some(r.lease.offer.id)
            ],
        )?;
        Ok(())
    }
    fn summarize(&self, id: &str, record: &Record) -> Result<serde_json::Value> {
        let view = record.view(Passes::Study);
        self.db.execute(
            "INSERT OR REPLACE INTO summaries VALUES(?1,?2)",
            params![id, view.to_string()],
        )?;
        Ok(view)
    }
    /// Failures from before `since` no longer count here, the server has the last word.
    fn unavailable(&self, host: &str, since: u64) -> Result<HashSet<(i64, String)>> {
        let mut q = self.db.prepare(
            "SELECT r.id,r.completed IS NOT NULL AND r.pending<>2,json_extract(s.view,'$.id'),
                    json_extract(s.view,'$.revision'),CASE WHEN s.id IS NULL THEN r.data END
             FROM records r LEFT JOIN summaries s ON s.id=r.id AND json_type(s.view,'$.revision')='text'
             WHERE r.host=?1 AND r.pending IN (0,1,2,4,5) AND (r.completed IS NOT NULL OR r.at>=?2)",
        )?;
        let mut rows = q.query(params![host, since as i64])?;
        let mut attempts = std::collections::HashMap::new();
        while let Some(row) = rows.next()? {
            let key = if let Some(revision) = row.get::<_, Option<String>>(3)? {
                (row.get(2)?, revision)
            } else {
                let record = storage::record(row.get_ref(4)?.as_blob()?)?;
                self.summarize(row.get_ref(0)?.as_str()?, &record)?;
                (record.lease.offer.id, record.lease.offer.experiment.revision())
            };
            let count = attempts.entry(key).or_insert(0u32);
            if row.get::<_, bool>(1)? {
                *count = crate::model::FAILURE_LIMIT;
            } else {
                *count += 1;
            }
        }
        Ok(attempts
            .into_iter()
            .filter_map(|(key, count)| (count >= crate::model::FAILURE_LIMIT).then_some(key))
            .collect())
    }
    fn has_pending(&self, host: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM records WHERE host=?1 AND pending=1)",
            [host],
            |r| r.get(0),
        )?)
    }
    fn pending(&self, host: &str) -> Result<Vec<Record>> {
        let mut q=self.db.prepare("SELECT r.id,r.data FROM records r LEFT JOIN attempts a USING(id) WHERE r.host=?1 AND r.pending=1 ORDER BY a.at,r.at LIMIT 2")?;
        let mut rows = q.query([host])?;
        let mut pending = vec![];
        while let Some(row) = rows.next()? {
            self.db.execute(
                "INSERT OR REPLACE INTO attempts VALUES(?1,unixepoch())",
                [row.get::<_, String>(0)?],
            )?;
            pending.push(storage::record(&row.get::<_, Vec<u8>>(1)?)?);
        }
        Ok(pending)
    }
    fn sent(&self, id: &str, status: i64) -> Result<()> {
        self.db.execute("DELETE FROM attempts WHERE id=?1", [id])?;
        self.db.execute(
            "UPDATE records SET pending=?2 WHERE id=?1",
            params![id, status],
        )?;
        Ok(())
    }
    fn review(&self, id: &str, send: bool) -> Result<bool> {
        Ok(self.db.execute(
            "UPDATE records SET pending=?2 WHERE id=?1 AND pending=?3",
            params![id, if send { 1 } else { WITHHELD }, HELD],
        )? == 1)
    }
    fn attach_finding(&self, item: &mut serde_json::Value) -> Result<()> {
        if item["upload"] == 0
            && item["outcome"] == "completed"
            && item["quality_issue"].is_null()
            && let (Some(n), Some(revision)) = (item["id"].as_i64(), item["revision"].as_str())
            && let Some(text) = self
                .db
                .prepare_cached(
                    "SELECT result FROM findings WHERE experiment=?1 AND revision=?2 AND host=?3",
                )?
                .query_row(params![n, revision, self.host], |r| r.get::<_, String>(0))
                .optional()?
        {
            item["finding"] = serde_json::from_str(&text)?;
        }
        Ok(())
    }
    fn detail(&self, id: &str) -> Result<serde_json::Value> {
        let (data, pending): (Vec<u8>, i64) =
            self.db
                .query_row("SELECT data,pending FROM records WHERE id=?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        let mut row = storage::record(&data)?.study_detail()?;
        row["upload"] = pending.into();
        self.attach_finding(&mut row)?;
        Ok(row)
    }
    fn recent(&self) -> Result<Vec<serde_json::Value>> {
        self.version.set(self.version()?);
        let mut q = self.db.prepare(
            "SELECT r.id,r.pending,s.view,CASE WHEN s.id IS NULL THEN r.data END
             FROM records r LEFT JOIN summaries s ON s.id=r.id AND json_type(s.view,'$.revision')='text'
             WHERE r.pending=?1 OR r.id IN (SELECT id FROM records ORDER BY at DESC LIMIT 100)
             ORDER BY r.at DESC",
        )?;
        let mut items = q.query([HELD])?;
        let mut rows = Vec::new();
        while let Some(row) = items.next()? {
            let mut item: serde_json::Value = if let Some(view) = row.get::<_, Option<String>>(2)? {
                serde_json::from_str(&view)?
            } else {
                let record = storage::record(&row.get::<_, Vec<u8>>(3)?)?;
                self.summarize(&row.get::<_, String>(0)?, &record)?
            };
            item["upload"] = row.get::<_, i64>(1)?.into();
            self.attach_finding(&mut item)?;
            rows.push(item);
        }
        Ok(rows)
    }
    fn contains(&self, id: &str) -> Result<bool> {
        Ok(self
            .db
            .prepare("SELECT 1 FROM records WHERE id=?")?
            .exists([id])?)
    }
}

struct Feed {
    host: iroh::EndpointId,
    browser: Option<Client>,
    participant: Option<Client>,
    history: History,
}

impl Feed {
    fn open(host: iroh::EndpointId) -> Result<Self> {
        let history = History::open(&host.to_string())?;
        history.claim(&host.to_string())?;
        Ok(Self {
            host,
            browser: None,
            participant: None,
            history,
        })
    }

    async fn participate(&mut self) -> Result<Client> {
        if let Some(client) = &self.participant {
            return Ok(client.clone());
        }
        let client = Client::new(self.host).await?;
        self.participant = Some(client.clone());
        Ok(client)
    }

    async fn query(&mut self, index: usize, automatic: bool) -> Result<Query> {
        if self.browser.is_none() {
            self.browser = Some(Client::browse(self.host).await?);
        }
        let browser = self.browser.clone().context("Experiments unavailable.")?;
        let host = browser.id();
        if automatic || self.history.has_pending(&host)? {
            self.participate().await?;
        } else if self.participant.is_none() && browser.participant().is_some() {
            let _ = self.participate().await;
        }
        let since = if automatic {
            0
        } else {
            storage::now().saturating_sub(86_400)
        };
        Ok(Query {
            index,
            browser,
            participant: self.participant.clone(),
            pending: self.history.pending(&host)?,
            unavailable: self.history.unavailable(&host, since)?,
        })
    }

    fn disconnect(&mut self) {
        for client in [self.browser.take(), self.participant.take()]
            .into_iter()
            .flatten()
        {
            tokio::spawn(client.close());
        }
    }
}

struct Query {
    index: usize,
    browser: Client,
    participant: Option<Client>,
    pending: Vec<Record>,
    unavailable: HashSet<(i64, String)>,
}

struct Report {
    id: i64,
    progress: Progress,
    tasks: Option<Tasks>,
}
struct Active {
    _owners: Vec<std::fs::File>,
    feed: usize,
    offer: Offer,
    started: Instant,
    id: i64,
    hardware: Hardware,
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<(Lease, Execution, Checkpoint, Option<String>)>>,
}
fn start(
    owners: Vec<std::fs::File>,
    feed: usize,
    client: Client,
    mut worker: Executor,
    profile: Option<String>,
    caps: Capabilities,
    offer: Offer,
    tx: mpsc::UnboundedSender<Report>,
) -> Active {
    let (cancel, mut rx) = watch::channel(false);
    let started = Instant::now();
    let interrupt = cancel.clone();
    let id = offer.id;
    let saved = offer.clone();
    let mode = offer.experiment.settings.mode();
    let hardware = caps.hardware.clone();
    let device = hardware.clone();
    let task = tokio::spawn(async move {
        let current = (worker.services.profile)(profile.as_deref())?;
        ensure!(
            current.gpu == worker.profile.gpu,
            "Graphics card changed. Review the experiment again."
        );
        current.check(&offer.experiment)?;
        worker.profile = current;
        worker.checkpoint = Some(Checkpoint::new(
            &client.id(),
            offer.id,
            &offer.experiment,
            &caps.hardware,
            &worker,
        )?);
        let limits = crate::Limits::read()?;
        limits.allows(&offer.experiment)?;
        let monitor = limits.monitor(&device)?;
        monitor.check().await?;
        let host = client.id();
        let mut history = History::open(&host)?;
        let lease = client.reserve(&offer, caps, &mut rx).await?;
        if client
            .check(lease.offer.id, &lease.offer.experiment)
            .is_err()
            || lease.offer.id != offer.id
            || !same(&offer.experiment, &lease.offer.experiment)?
            || offer.deltas != lease.offer.deltas
        {
            let _ = client.release(lease.id).await;
            anyhow::bail!("experiment changed; review it again");
        }
        let initial = Progress {
            total: offer.deltas.len(),
            stage_started: Some(0),
            ..Progress::at(mode, Stage::Downloading, 0)
        };
        let (state, mut latest) = watch::channel(initial.clone());
        let mut previous = initial;
        let heartbeat = async {
            let mut tick = tokio::time::interval(Duration::from_secs(3));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last = None;

            loop {
                tick.tick().await;
                let elapsed = started.elapsed().as_secs();
                if last.is_some_and(|at| elapsed < at + 15)
                    && !latest.has_changed().unwrap_or(false)
                {
                    continue;
                }
                let mut progress = latest.borrow_and_update().clone();
                progress.elapsed = elapsed;
                let send = |progress| {
                    client.ask(Request::Progress {
                        lease: lease.id.clone(),
                        progress,
                    })
                };
                let response = match send(progress).await {
                    Ok(r) => r,
                    Err(_) if matches!(client, Client::Research(_)) => Response::Expired,
                    Err(_) => continue,
                };
                last = Some(elapsed);
                if matches!(response, Response::Expired) {
                    let _ = interrupt.send(true);
                    break;
                }
            }
        };
        let source = Download {
            client: &client,
            experiment: offer.id,
            lease: Some(&lease.id),
        };
        let input = Work {
            experiment: &lease.offer.experiment,
            deltas: &lease.offer.deltas,
            source: &source,
        };
        let mut stopped = None;
        let execution = {
            let run = worker.execute(&input, rx, |stage, pass, total, tasks| {
                let elapsed = started.elapsed().as_secs();
                if (stage, pass) != (previous.stage, previous.pass)
                    && matches!(stage, Stage::PreparingShaders | Stage::Benchmarking)
                    && let Err(error) = history.mark(&host, &lease, &device, stage, pass)
                {
                    eprintln!("Could not save experiment progress: {error}");
                }
                let same = stage == previous.stage
                    && pass == previous.pass
                    && !matches!(
                        tasks,
                        Some(Tasks::Benchmark {
                            frames: 0,
                            route: None,
                            ..
                        })
                    );
                let frames = if let Some(Tasks::Benchmark {
                    frames,
                    expected,
                    route,
                }) = tasks
                {
                    let old = previous.frames.filter(|_| same);
                    Some(FrameProgress {
                        done: frames,
                        advanced: old
                            .filter(|f| f.done == frames)
                            .map_or(elapsed, |f| f.advanced),
                        pace: Some(Pace {
                            expected,
                            route: route.map(|permille| RouteProgress {
                                permille,
                                advanced: old
                                    .and_then(|f| f.pace?.route)
                                    .filter(|r| r.permille == permille)
                                    .map_or(elapsed, |r| r.advanced),
                            }),
                        }),
                    })
                } else {
                    None
                };
                let shaders = if let Some(Tasks::Shaders(t)) = tasks {
                    Some(crate::model::ShaderProgress {
                        done: t.done,
                        total: t.total,
                        counts: Some(crate::model::ShaderCounts {
                            compiled: t.compiled,
                            cached: t.cached,
                            failed: t.failed,
                        }),
                        advanced: previous
                            .shaders
                            .filter(|p| same && p.done == t.done && p.total == t.total)
                            .map_or(elapsed, |p| p.advanced),
                    })
                } else {
                    None
                };
                let progress = Progress {
                    mode,
                    stage,
                    pass,
                    total,
                    elapsed,
                    shaders,
                    frames,
                    stage_started: if same {
                        previous.stage_started
                    } else {
                        Some(elapsed)
                    },
                };
                previous = progress.clone();
                let _ = state.send(progress.clone());
                let _ = tx.send(Report {
                    id,
                    progress,
                    tasks,
                });
            });
            tokio::pin!(run);
            tokio::select! {
                result=&mut run=>result,
                _=heartbeat=>(&mut run).await,
                reason=monitor.until_limit()=>{
                    stopped=Some(reason);
                    let _=interrupt.send(true);
                    (&mut run).await
                }
            }
        };
        Ok((
            (*lease).clone(),
            execution,
            worker.checkpoint.take().unwrap(),
            stopped,
        ))
    });
    Active {
        _owners: owners,
        feed,
        offer: saved,
        started,
        id,
        hardware,
        cancel,
        task,
    }
}
fn same(a: &crate::model::Experiment, b: &crate::model::Experiment) -> Result<bool> {
    Ok(serde_json::to_vec(a)? == serde_json::to_vec(b)?)
}
fn spawn_release(client: Client, lease: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let _ = client.release(lease).await;
    })
}
async fn uploads(pending: Vec<Record>, client: &Client) -> Vec<(String, i64)> {
    let mut completed = Vec::new();
    for record in pending {
        let id = record.lease.id.clone();
        match client.submit(record).await {
            Ok(Response::Accepted) => completed.push((id, 0)),
            Ok(Response::Expired) => completed.push((id, 2)),
            _ => continue,
        }
    }
    completed
}

struct Available {
    worker: Executor,
    catalogs: Vec<Catalog>,
    unavailable_reason: Option<String>,
}

struct Catalog {
    feed: usize,
    blocked: std::collections::HashMap<i64, String>,
    /// Kept for chosen PCs. The launcher doesn't list these: Automatic gives them to the PCs they are for.
    reserved: HashSet<i64>,
    unavailable_reason: Option<String>,
    estimates: std::collections::HashMap<i64, (u64, usize, bool)>,
    offers: Vec<Offer>,
    caps: Capabilities,
}

struct Refreshed {
    listing: Result<Available>,
    uploaded: Vec<(usize, String, i64)>,
    failed: Vec<usize>,
}

/// Shown while the server doesn't answer. The launcher takes it down again when the list arrives.
pub const UNREACHABLE: &str = "Couldn’t reach the server. PengVIn will try again.";

/// Whether to ask the server again after `ticks` without an answer: at every tick for the first five minutes, then
/// every five minutes for as long as it takes.
fn asks_again(ticks: u32) -> bool {
    ticks <= 15 || ticks.is_multiple_of(15)
}

fn is_version_mismatch(error: &anyhow::Error) -> bool {
    use iroh::endpoint::{ConnectError, ConnectingError, ConnectionError, TransportErrorCode};
    const NO_APPLICATION_PROTOCOL: u8 = 120;
    let is_alpn = |source: &ConnectionError| {
        matches!(
            source,
            ConnectionError::ConnectionClosed(close)
                if close.error_code == TransportErrorCode::crypto(NO_APPLICATION_PROTOCOL)
        )
    };
    matches!(
        error.downcast_ref::<ConnectError>(),
        Some(
            ConnectError::Connection { source, .. }
            | ConnectError::Connecting {
                source: ConnectingError::ConnectionError { source, .. },
                ..
            },
        ) if is_alpn(source)
    ) || matches!(
        error.downcast_ref::<ConnectingError>(),
        Some(ConnectingError::ConnectionError { source, .. }) if is_alpn(source)
    )
}

#[derive(Debug)]
struct NoProfile(anyhow::Error);

impl std::fmt::Display for NoProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for NoProfile {}

fn catalog_error(error: anyhow::Error) -> anyhow::Error {
    let message = if is_version_mismatch(&error) {
        "The experiments server and this launcher use different versions."
    } else {
        UNREACHABLE
    };
    error.context(message)
}

async fn catalog(browser: &Client) -> Result<(u16, Vec<crate::model::Listing>)> {
    let mut rows = Vec::new();
    let mut offset = 0;
    loop {
        let (protocol, Response::Catalog { listings, more }) = browser
            .ask_versioned(Request::Browse { offset })
            .await
            .map_err(catalog_error)?
        else {
            anyhow::bail!("Experiments unavailable.")
        };
        ensure!(listings.len() <= 128, "Invalid catalog page");
        for row in &listings {
            browser.check(row.id, &row.experiment)?;
        }
        rows.extend(listings);
        if !more || offset >= 16_384 {
            return Ok((protocol, rows));
        }
        offset += 128;
    }
}

fn public_queue(listings: &[crate::model::Listing]) -> Vec<serde_json::Value> {
    listings
        .iter()
        .filter(|row| matches!(row.experiment.reserved(None), Ok(false)))
        .take(1024)
        .enumerate()
        .map(|(pos, row)| crate::lab::listing(row.id, pos, "public", &row.experiment))
        .collect()
}

async fn list(
    queries: Vec<Query>,
    emit: Emit,
    until: Option<u64>,
    services: Services,
    profile: Option<String>,
    refresh_sources: bool,
    failed: &mut Vec<usize>,
) -> Result<Available> {
    let mut incoming = tokio::task::JoinSet::new();
    for query in queries {
        incoming.spawn(async move {
            let rows = catalog(&query.browser).await;
            (query, rows)
        });
    }
    let checkout = source::checkout();
    let (mut sources, catalogs) =
        tokio::join!(source::Sources::open(&checkout, refresh_sources), async {
            let mut replies = Vec::new();
            while let Some(result) = incoming.join_next().await {
                let (query, result) = result?;
                if matches!(&query.browser, Client::Host(_)) {
                    let rows = match &result {
                        Ok((_, rows)) => Some(public_queue(rows)),
                        Err(error) => {
                            eprintln!("Public experiments: {error:#}");
                            None
                        }
                    };
                    emit(Event::Public(rows))?;
                }
                replies.push((query, result));
            }
            Ok::<_, anyhow::Error>(replies)
        });
    let mut replies = Vec::new();
    let mut rejected = Vec::new();
    for (query, result) in catalogs? {
        match result {
            Ok((protocol, rows)) => replies.push((query, protocol, rows)),
            Err(error) => {
                failed.push(query.index);
                rejected.push(error);
            }
        }
    }
    if replies.is_empty() {
        return Err(rejected
            .pop()
            .unwrap_or_else(|| anyhow::anyhow!(UNREACHABLE)));
    }
    let bases = sources.bases();
    ensure!(
        !bases.is_empty(),
        "No source snapshot is available for experiments."
    );
    let profile = (services.profile)(profile.as_deref()).map_err(NoProfile)?;
    let compiler = sandbox::last_compiler().unwrap_or_else(|| "unknown".into());
    let mut worker = Executor::new(services, profile, bases, compiler)?;
    let caps = Capabilities {
        protocol: crate::model::PROTOCOL,
        mesa: crate::mesa::available(&worker.profile).map(crate::mesa::recipe),
        schedule: Vec::new(),
        until,
        hardware: worker.hardware.clone(),
        bases: worker.bases.iter().map(|b| b.id.clone()).collect(),
        cached: worker.cached(),
        save_cached: crate::save::Save::cached().is_some(),
    };
    caps.validate()?;
    let locality = crate::cache::Locality::read(&caps.hardware);
    let mut catalogs = Vec::new();
    for (query, protocol, rows) in replies {
        let mut capabilities = caps.clone();
        capabilities.protocol = protocol;
        match select(
            &query,
            capabilities,
            rows,
            &mut sources,
            &mut worker,
            &locality,
        )
        .await
        {
            Ok(catalog) => catalogs.push(catalog),
            Err(error) => {
                failed.push(query.index);
                rejected.push(error);
            }
        }
    }
    if catalogs.is_empty() {
        return Err(rejected
            .pop()
            .unwrap_or_else(|| anyhow::anyhow!(UNREACHABLE)));
    }
    catalogs.sort_by_key(|c| c.feed);
    let mut ids = HashSet::new();
    let mut duplicate = HashSet::new();
    for item in catalogs.iter().flat_map(|c| &c.offers) {
        if !ids.insert(item.id) {
            duplicate.insert(item.id);
        }
    }
    let mut prior = HashSet::new();
    for catalog in &mut catalogs {
        let mut keys = Vec::new();
        catalog.offers.retain(|o| {
            if duplicate.contains(&o.id) {
                return false;
            }
            let e = &o.experiment;
            let key = (e.title.clone(), e.revision());
            if prior.contains(&key) {
                return false;
            }
            keys.push(key);
            true
        });
        prior.extend(keys);
    }
    let unavailable_reason = if !failed.is_empty() {
        Some("Some experiments couldn’t be loaded. Retrying…".into())
    } else if !duplicate.is_empty() {
        Some("Experiments with conflicting IDs were hidden.".into())
    } else {
        catalogs
            .iter_mut()
            .find_map(|c| c.unavailable_reason.take())
    };
    Ok(Available {
        worker,
        catalogs,
        unavailable_reason,
    })
}

async fn select(
    query: &Query,
    mut caps: Capabilities,
    listings: Vec<crate::model::Listing>,
    sources: &mut source::Sources,
    worker: &mut Executor,
    locality: &crate::cache::Locality,
) -> Result<Catalog> {
    let browser = &query.browser;
    let participant = query.participant.as_ref();
    let unavailable = &query.unavailable;
    let mut blocked = std::collections::HashMap::new();
    let mut kept = HashSet::new();
    let mut offers = Vec::new();
    let mut estimates = std::collections::HashMap::new();
    let mut unavailable_reason = None;
    let own = browser.participant();
    let automatic = caps.until.is_some();
    let limits = crate::Limits::read()?;
    let mut stays = HashSet::new();
    for row in listings {
        if offers.len() == 1024 {
            break;
        }
        if unavailable.contains(&(row.id, row.experiment.revision())) || !caps.matches(&row) {
            continue;
        }
        for build in row.experiment.plan.builds() {
            if caps.bases.len() >= Capabilities::BASE_LIMIT {
                break;
            }
            if let Some(base) = sources.resolve(build, &caps.bases).await {
                caps.bases.push(base.id.clone());
                if !worker.bases.iter().any(|known| known.id == base.id) {
                    worker.bases.push(base);
                }
            }
        }
        let Some(offer) = caps.offer(row) else {
            unavailable_reason.get_or_insert_with(|| {
                "Experiments for this card need a newer PengVIn version.".into()
            });
            continue;
        };
        let reserved = !automatic && browser.reserved(&offer.experiment, own.as_deref())?;
        if reserved {
            stays.insert(offer.id);
        }
        if let Err(reason) = limits
            .allows(&offer.experiment)
            .and_then(|_| worker.profile.check(&offer.experiment))
        {
            if automatic {
                unavailable_reason.get_or_insert_with(|| reason.to_string());
            } else if !reserved {
                blocked.insert(offer.id, reason.to_string());
                estimates.insert(offer.id, (0, 0, false));
                offers.push(offer);
            }
            continue;
        }
        let hints = worker.hints(&offer.experiment)?;
        let completed = Checkpoint::new(
            &browser.id(),
            offer.id,
            &offer.experiment,
            &caps.hardware,
            worker,
        )?
        .completed(&offer.experiment);
        if reserved && completed == 0 {
            kept.insert(offer.id);
        }
        let estimate = locality.estimate(
            &offer,
            &hints,
            &caps.cached,
            // NVIDIA's own driver, whose preparation takes far longer than NVK's on the same card, on Nouveau or on
            // NVIDIA's kernel driver.
            worker.hardware.vendor == crate::model::Vendor::Nvidia
                && !matches!(crate::cache::driver_name(&worker.hardware.driver), "nouveau" | crate::model::NVK_RM),
            completed,
        );
        estimates.insert(
            offer.id,
            (
                estimate.seconds,
                completed,
                estimate.cold > 0
                    && offer.experiment.settings.warm()
                    && !offer.experiment.settings.probe(),
            ),
        );
        if automatic {
            caps.schedule.push(estimate);
        }
        offers.push(offer);
    }
    if !automatic {
        // The server may refuse one this PC has already tried, so those leave the list.
        if let Some(client) = participant
            && let Ok(Response::Available(rows)) = client.ask(Request::List(caps.clone())).await
            && rows.len() < crate::model::LISTED
        {
            let open: HashSet<_> = rows.into_iter().map(|o| o.id).collect();
            offers.retain(|o| {
                open.contains(&o.id) || stays.contains(&o.id) || blocked.contains_key(&o.id)
            });
        }
    } else if let Some(client) = participant {
        let Response::Available(rows) = client.ask(Request::List(caps.clone())).await? else {
            anyhow::bail!("Experiments unavailable.")
        };
        let mut known: std::collections::HashMap<_, _> =
            offers.into_iter().map(|o| (o.id, o)).collect();
        offers = rows
            .into_iter()
            .filter_map(|o| known.remove(&o.id))
            .collect();
    }
    Ok(Catalog {
        feed: query.index,
        blocked,
        reserved: kept,
        unavailable_reason,
        estimates,
        offers,
        caps,
    })
}
async fn preview(client: &Client, offer: &Offer) -> Result<Vec<String>> {
    client.check(offer.id, &offer.experiment)?;
    let blobs = Download {
        client,
        experiment: offer.id,
        lease: None,
    };
    let mut patches = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for delta in &offer.deltas {
        if seen.insert(&delta.payload) {
            patches.push(source::preview(delta, &blobs.fetch(&delta.payload).await?)?);
        }
    }
    Ok(patches)
}

#[derive(Default)]
struct AutomaticFailures(Vec<AutomaticFailure>);

struct AutomaticFailure {
    at: Instant,
    lease: String,
    accepted: bool,
}

impl AutomaticFailures {
    fn record(&mut self, lease: &str) {
        self.0.push(AutomaticFailure {
            at: Instant::now(),
            lease: lease.to_owned(),
            accepted: false,
        });
    }

    fn uploaded(&mut self, lease: &str, status: i64) {
        if status == 0 && let Some(failure) = self.0.iter_mut().find(|f| f.lease == lease) {
            failure.accepted = true;
        }
    }

    fn blocked(&mut self, now: Instant) -> bool {
        self.0.retain(|f| now.duration_since(f.at) < Duration::from_secs(3600));
        // List and Reserve enforce the host cooldown after accepted uploads.
        // Locally stop Automatic if three failures could not be uploaded to the host.
        let limit = crate::model::SESSION_FAILURE_LIMIT as usize;
        self.0.len() >= limit && self.0.iter().any(|f| !f.accepted)
    }
}

struct Session {
    emit: Emit,
    pauses: Vec<std::sync::mpsc::Sender<()>>,
    feeds: Vec<Feed>,
    partial: bool,
    version: (i64, i64),
    next_feed: usize,
    services: Services,
    profile: Option<String>,
    ready: Option<Available>,
    setup_failed: bool,
    active: Option<Active>,
    refreshing: Option<tokio::task::JoinHandle<Refreshed>>,
    refresh: bool,
    refresh_sources: bool,
    automatic: Option<TimeLimit>,
    failed: HashSet<(i64, String)>,
    missed: HashSet<(i64, String)>,
    failures: AutomaticFailures,
    transient_error: bool,
    unanswered: u32,
    passed: usize,
    paused: bool,
    held: bool,
    resume: Option<(usize, Offer)>,
    exiting: bool,
    retain: bool,
    reports: mpsc::UnboundedSender<Report>,
}

impl Session {
    fn history(&self) -> Result<()> {
        let mut rows = Vec::new();
        for feed in &self.feeds {
            rows.extend(feed.history.recent()?);
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r["at"].as_u64()));
        (self.emit)(Event::History { rows })
    }
    fn record_feed(&self, id: &str) -> Result<usize> {
        let mut found = None;
        for (index, feed) in self.feeds.iter().enumerate() {
            if feed.history.contains(id)? {
                ensure!(found.is_none(), "Ambiguous result ID");
                found = Some(index);
            }
        }
        found.context("Result unavailable")
    }
    fn pending(&self) -> Result<bool> {
        for feed in &self.feeds {
            if feed.history.has_pending(&feed.host.to_string())? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn catalog_changed(&self) -> Result<bool> {
        Ok(self.browsing()
            && pengvin_mesh::Home::project().open()?.catalog_version()? != self.version)
    }
    fn waiting(&self) -> bool {
        self.transient_error || self.partial
    }
    fn browsing(&self) -> bool {
        self.feeds.iter().any(|f| f.browser.is_some()) || self.automatic.is_some()
    }
    fn offer(&self, id: i64) -> Option<(&Catalog, &Offer)> {
        self.ready
            .as_ref()?
            .catalogs
            .iter()
            .find_map(|c| c.offers.iter().find(|o| o.id == id).map(|o| (c, o)))
    }
    fn invalidate(&mut self) {
        if let Some(task) = self.refreshing.take() {
            task.abort();
        }
        self.ready = None;
        self.refresh = self.browsing();
        self.passed = 0;
    }
    fn pass_card(&mut self) -> bool {
        let more = self.automatic.is_some() && self.passed + 1 < self.services.cards;
        if more {
            self.passed += 1;
            (self.services.next_card)();
            self.refresh = true;
        } else {
            self.passed = 0;
        }
        more
    }
    async fn refresh(&mut self) -> Result<()> {
        if !self.refresh
            || self.paused
            || self.held
            || self.exiting
            || self.active.is_some()
            || self.refreshing.is_some()
        {
            return Ok(());
        }
        self.refresh = false;
        self.version = pengvin_mesh::Home::project()
            .open()
            .and_then(|db| db.catalog_version())
            .unwrap_or((-1, -1));
        let profile = self.profile.clone();
        let services = self.services.clone();
        let until = self
            .automatic
            .map(|limit| limit.deadline().unwrap_or(u64::MAX));
        let mut queries = Vec::new();
        let mut failed = Vec::new();
        for (index, feed) in self.feeds.iter_mut().enumerate() {
            match feed.query(index, until.is_some()).await {
                Ok(q) => queries.push(q),
                Err(e) => {
                    if feed.host != pengvin_mesh::Home::project().root {
                        (self.emit)(Event::Public(None))?;
                    }
                    eprintln!("Experiment catalog unavailable: {e}");
                    failed.push(index);
                }
            }
        }
        let refresh_sources = std::mem::take(&mut self.refresh_sources);
        let emit = self.emit.clone();
        self.refreshing = Some(tokio::spawn(async move {
            let mut transfers = tokio::task::JoinSet::new();
            for query in &mut queries {
                if !query.pending.is_empty()
                    && let Some(client) = query.participant.clone()
                {
                    let pending = std::mem::take(&mut query.pending);
                    let index = query.index;
                    transfers.spawn(async move { (index, uploads(pending, &client).await) });
                }
            }
            let listing = list(
                queries,
                emit,
                until,
                services,
                profile,
                refresh_sources,
                &mut failed,
            )
            .await;
            let mut uploaded = Vec::new();
            while let Some(result) = transfers.join_next().await {
                if let Ok((index, batch)) = result {
                    uploaded.extend(batch.into_iter().map(|(id, status)| (index, id, status)));
                }
            }
            Refreshed {
                listing,
                uploaded,
                failed,
            }
        }));
        Ok(())
    }
    async fn available(&mut self, result: Refreshed) -> Result<()> {
        let changed = self.feeds.iter().any(|feed| {
            feed.history
                .version()
                .is_ok_and(|v| v != feed.history.version.get())
        });
        if changed || !result.uploaded.is_empty() {
            for (feed, id, status) in result.uploaded {
                self.feeds[feed].history.sent(&id, status)?;
                self.failures.uploaded(&id, status);
            }
            self.history()?;
        }
        self.partial = !result.failed.is_empty();
        for index in result.failed {
            self.feeds[index].disconnect();
        }
        let available = result.listing?;
        (self.emit)(Event::Available {
            offers: available
                .catalogs
                .iter()
                .flat_map(|catalog| {
                    catalog
                        .offers
                        .iter()
                        .filter(|o| !catalog.reserved.contains(&o.id))
                        .map(|o| {
                            let (seconds, completed, preparing) = catalog.estimates[&o.id];
                            Listing {
                                blocked: catalog.blocked.get(&o.id).cloned(),
                                offer: o.clone(),
                                seconds,
                                preparing,
                                completed,
                            }
                        })
                })
                .collect(),
            gpu: available.worker.hardware.gpu.clone(),
            unavailable_reason: available.unavailable_reason.clone(),
            profile: self.profile.clone(),
        })?;
        let available = self.ready.insert(available);
        self.transient_error = false;
        self.unanswered = 0;
        if self.automatic.is_some() && self.failures.blocked(Instant::now()) {
            return self.stop_automatic("Automatic runs stopped after three consecutive failures.");
        }
        if let Some((feed, saved)) = self.resume.take() {
            let resume = available
                .catalogs
                .iter()
                .find(|c| c.feed == feed)
                .filter(|c| !c.blocked.contains_key(&saved.id))
                .and_then(|c| {
                    c.offers.iter().find(|o| {
                        o.id == saved.id && same(&o.experiment, &saved.experiment).unwrap_or(false)
                    })
                })
                .cloned();
            if let Some(offer) = resume {
                return self.begin(feed, offer).await;
            }
            if self.automatic.is_none() {
                (self.emit)(Event::Error {
                    message: "Experiment no longer available.".into(),
                })?;
            }
        }
        if self
            .automatic
            .is_some_and(|limit| limit.deadline().is_none_or(|end| end > storage::now()))
            && let Some((feed, offer)) = available
                .catalogs
                .iter()
                .filter_map(|catalog| {
                    catalog
                        .offers
                        .iter()
                        .find(|o| {
                            let key = (o.id, o.experiment.revision());
                            !catalog.blocked.contains_key(&o.id)
                                && !self.failed.contains(&key)
                                && !self.missed.contains(&key)
                        })
                        .map(|o| (catalog.feed, o))
                })
                .min_by_key(|(feed, _)| *feed != self.next_feed)
                .map(|(feed, offer)| (feed, offer.clone()))
        {
            self.next_feed = (feed + 1) % self.feeds.len();
            self.begin(feed, offer).await
        } else if self.pass_card() {
            Ok(())
        } else {
            (self.emit)(Event::Idle)
        }
    }
    async fn check_setup(&mut self) -> Result<String> {
        let result = sandbox::ready().await;
        self.setup_failed = result.is_err();
        (self.emit)(Event::Setup(result.as_ref().err().map(ToString::to_string)))?;
        result
    }
    async fn begin(&mut self, feed: usize, offer: Offer) -> Result<()> {
        ensure!(
            !offer.experiment.settings.launches_title() || crate::profile_confirmed(),
            "Confirm the title’s terms before starting a run."
        );
        let current = self.ready.as_ref().context("Experiments unavailable.")?;
        let limits = crate::Limits::read()?;
        limits.allows(&offer.experiment)?;
        let monitor = match limits.monitor(&current.worker.hardware) {
            Ok(monitor) => monitor,
            Err(e) => return self.stop_automatic(&e.to_string()),
        };
        if let Err(e) = monitor.check().await {
            return self.stop_automatic(&e.to_string());
        }
        let compiler = match self.check_setup().await {
            Ok(id) => id,
            Err(error) => {
                if self.automatic.is_some() {
                    self.interrupt(false, false)?;
                }
                return Err(error);
            }
        };
        let client = self.feeds[feed].participate().await?;
        let owners = self
            .feeds
            .iter()
            .map(|f| {
                f.history
                    .claim(&f.host.to_string())?
                    .context("An experiment is already running.")
            })
            .collect::<Result<Vec<_>>>()?;
        let mut available = self.ready.take().context("Experiments unavailable.")?;
        let caps = available
            .catalogs
            .into_iter()
            .find(|c| c.feed == feed)
            .context("Experiment no longer available.")?
            .caps;
        available.worker.toolchain = compiler;
        self.invalidate();
        let _ = self.reports.send(Report {
            id: offer.id,
            tasks: None,
            progress: Progress::at(offer.experiment.settings.mode(), Stage::Reserving, 0),
        });
        self.active = Some(start(
            owners,
            feed,
            client,
            available.worker,
            self.profile.clone(),
            caps,
            offer,
            self.reports.clone(),
        ));
        Ok(())
    }
    fn idle(&self) -> Result<()> {
        (self.emit)(if self.paused {
            Event::Paused { held: self.held }
        } else if self.held {
            Event::Held
        } else {
            Event::Idle
        })
    }
    fn stop_automatic(&mut self, message: &str) -> Result<()> {
        self.automatic = None;
        (self.emit)(Event::Automatic(None))?;
        (self.emit)(Event::Error {
            message: message.into(),
        })?;
        self.idle()
    }
    async fn finish(
        &mut self,
        job: Active,
        result: Result<(Lease, Execution, Checkpoint, Option<String>)>,
    ) -> Result<()> {
        let retain = std::mem::take(&mut self.retain);
        self.refresh = true;
        let (lease, execution, checkpoint, stop) = match result {
            Ok(done) => done,
            Err(error) => {
                self.missed.insert((job.id, job.offer.experiment.revision()));
                if !*job.cancel.borrow() && self.automatic.is_none() {
                    (self.emit)(Event::Error {
                        message: error.to_string(),
                    })?;
                }
                return self.idle();
            }
        };
        if execution.outcome == Outcome::Failed {
            let key = (job.id, job.offer.experiment.revision());
            if execution.transient_download() {
                // Transient download interruption: retry on the next tick instead of
                // permanently skipping the experiment or tripping the AFK failure fuse.
                self.missed.insert(key);
            } else {
                self.failed.insert(key);
                if self.automatic.is_some() {
                    self.failures.record(&lease.id);
                }
            }
        } else if execution.outcome == Outcome::Completed {
            self.failures = AutomaticFailures::default();
        }
        let feed = &self.feeds[job.feed];
        let cancelled = execution.outcome == Outcome::Cancelled;
        if cancelled {
            feed.history.clear(&feed.host.to_string(), &lease.id)?;
        }
        if cancelled && let Some(client) = feed.participant.clone() {
            let release = spawn_release(client, lease.id.clone());
            if !self.paused {
                let _ = tokio::time::timeout(Duration::from_secs(2), release).await;
            }
        }
        if let Some(reason) = stop
            && cancelled
        {
            self.held = false;
            self.resume = None;
            checkpoint.clear();
            return self.stop_automatic(&reason);
        }
        if !cancelled {
            self.held = false;
            self.resume = None;
            (self.services.next_card)();
        }
        if !cancelled || retain {
            let mut record = Record {
                lease,
                execution,
                hardware: job.hardware,
                active_seconds: Some(job.started.elapsed().as_secs()),
                at: storage::now(),
            };
            let review = !cancelled && record.execution.shares_images() && reviews_screenshots();
            feed.history.add(&feed.host.to_string(), &mut record, review)?;
            feed.history
                .clear(&feed.host.to_string(), &record.lease.id)?;
            if retain || record.execution.outcome == Outcome::Completed {
                checkpoint.clear();
            }
            self.history()?;
            if self.automatic.is_some() && record.execution.gpu_failed() {
                return self.stop_automatic("Automatic runs stopped after a GPU failure.");
            }
            if !cancelled && !self.paused && !self.held {
                if let Some(message) = record.execution.failure_message() {
                    if self.automatic.is_none() {
                        (self.emit)(Event::Error {
                            message: message.into(),
                        })?;
                    }
                    return self.idle();
                }
                if review {
                    return self.idle();
                }
                let experiment = &record.lease.offer.experiment;
                let progress = Progress::at(
                    experiment.settings.mode(),
                    Stage::Uploading,
                    job.started.elapsed().as_secs(),
                );
                return (self.emit)(Event::progress(job.id, experiment, progress, None));
            }
        }
        self.idle()
    }
    fn interrupt(&mut self, stop: bool, pause: bool) -> Result<()> {
        self.paused |= pause;
        self.retain |= stop && self.active.is_some();
        self.invalidate();
        if !pause || self.exiting {
            self.held = false;
            self.resume = None;
            self.automatic = None;
            (self.emit)(Event::Automatic(None))?;
        }
        if let Some(job) = &self.active {
            let _ = job.cancel.send(true);
        } else {
            self.idle()?;
        }
        if !self.exiting {
            for client in self.feeds.iter().filter_map(|f| f.participant.clone()) {
                tokio::spawn(async move {
                    let _ = client.ask(Request::Offline).await;
                });
            }
        }
        Ok(())
    }
    async fn disconnect(&mut self) -> Result<()> {
        self.exiting = true;
        self.interrupt(false, true)?;
        for feed in &mut self.feeds {
            feed.disconnect();
        }
        Ok(())
    }
    async fn command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Exit => {
                self.exiting = true;
                self.interrupt(false, true)?;
            }
            Command::Hold => {
                if let Some(job) = &self.active {
                    self.resume = Some((job.feed, job.offer.clone()));
                    self.held = true;
                    self.invalidate();
                    if let Some(job) = &self.active {
                        let _ = job.cancel.send(true);
                    }
                } else {
                    self.idle()?;
                }
            }
            Command::Continue if self.held => {
                self.held = false;
                self.invalidate();
                self.idle()?;
            }
            Command::Continue => (),
            Command::Pause(ack) => {
                self.pauses.push(ack);
                if let Some(job) = &self.active {
                    self.resume = Some((job.feed, job.offer.clone()));
                }
                self.interrupt(false, true)?;
            }
            Command::Stop => self.interrupt(true, false)?,
            Command::Resume => {
                self.paused = false;
                self.refresh = self.browsing();
                self.idle()?;
            }
            Command::Refresh { profile } => {
                self.refresh_sources = true;
                self.unanswered = 0;
                self.profile = profile;
                self.invalidate();
                self.refresh = true;
                if self.setup_failed {
                    let _ = self.check_setup().await;
                } else {
                    let blocker = crate::display::Display::open().err().map(|e| e.to_string());
                    (self.emit)(Event::Setup(blocker))?;
                }
            }
            Command::Detail(id) => {
                let row = self
                    .record_feed(&id)
                    .and_then(|feed| self.feeds[feed].history.detail(&id));
                (self.emit)(Event::Detail { id, row })?;
            }
            Command::Review { id, send } => {
                let feed = self.record_feed(&id)?;
                if self.feeds[feed].history.review(&id, send)? {
                    self.history()?;
                    if send {
                        self.refresh = true;
                    } else if let Ok(client) = self.feeds[feed].participate().await {
                        spawn_release(client, id.clone());
                    }
                }
                let row = self
                    .record_feed(&id)
                    .and_then(|feed| self.feeds[feed].history.detail(&id));
                (self.emit)(Event::Detail { id, row })?;
            }
            Command::Preview { id } => {
                let Some((offer, client)) = self
                    .offer(id)
                    .and_then(|(c, o)| Some((o.clone(), self.feeds[c.feed].browser.clone()?)))
                else {
                    return (self.emit)(Event::Preview {
                        id,
                        patches: Err(anyhow::anyhow!("Experiment no longer available.")),
                    });
                };
                let emit = self.emit.clone();
                tokio::spawn(async move {
                    let patches = preview(&client, &offer).await;
                    let _ = emit(Event::Preview { id, patches });
                });
            }
            Command::Run { id } => {
                ensure!(
                    !self.paused && !self.held && self.active.is_none(),
                    "Another activity is running."
                );
                let (catalog, offer) = self.offer(id).context("Experiment no longer available.")?;
                if let Some(reason) = catalog.blocked.get(&id) {
                    anyhow::bail!("{reason}");
                }
                self.begin(catalog.feed, offer.clone()).await?;
            }
            Command::Automatic { seconds, profile } => {
                ensure!(
                    !self.paused
                        && !self.held
                        && self.active.is_none()
                        && seconds.is_none_or(|s| (60..=43_200).contains(&s)),
                    "Invalid automatic run duration."
                );
                self.check_setup().await?;
                self.profile = profile;
                self.refresh_sources = true;
                self.automatic = Some(match seconds {
                    Some(s) => TimeLimit::Until(storage::now() + s),
                    None => TimeLimit::Unlimited,
                });
                self.failed.clear();
                self.missed.clear();
                self.failures = AutomaticFailures::default();
                (self.emit)(Event::Automatic(self.automatic))?;
                self.invalidate();
            }
        }
        Ok(())
    }
}

pub struct Handle(mpsc::UnboundedSender<Command>);
impl Handle {
    pub fn send(&self, c: Command) {
        let _ = self.0.send(c);
    }
    pub fn stop_for_play(&self) {
        let (ack, wait) = std::sync::mpsc::channel();
        self.send(Command::Pause(ack));
        let _ = wait.recv();
    }
    pub fn resume(&self) {
        self.send(Command::Resume);
    }
    pub fn close(&self) {
        self.send(Command::Exit);
    }
    pub fn start(
        services: Services,
        profile: Option<String>,
        notify: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let host = crate::official()?;
        let (tx, input) = mpsc::unbounded_channel();
        let emit: Emit = Arc::new(move |event| {
            notify(event);
            Ok(())
        });
        std::thread::Builder::new()
            .name("experiments".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(3)
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|runtime| {
                        runtime.block_on(run(host, services, profile, input, emit.clone()))
                    });
                let message = result
                    .err()
                    .map(|error| error.to_string())
                    .unwrap_or_default();
                let _ = emit(Event::Closed(message));
            })?;
        Ok(Self(tx))
    }
}
async fn run(
    host: iroh::EndpointId,
    services: Services,
    profile: Option<String>,
    mut input: mpsc::UnboundedReceiver<Command>,
    emit: Emit,
) -> Result<()> {
    use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
    let changes = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    inotify::add_watch(
        &changes,
        pengvin_link::Access::experiments()?,
        WatchFlags::DELETE_SELF | WatchFlags::MOVE_SELF | WatchFlags::MODIFY,
    )?;
    let access = unsafe { tokio::io::unix::AsyncFd::register(changes) }?;
    let disabled = pengvin_link::Access::p2p_disabled();
    tokio::pin!(disabled);
    pengvin_link::Access::experiments()?;
    let feeds = vec![
        Feed::open(host)?,
        Feed::open(pengvin_mesh::Home::project().root)?,
    ];
    let (reports, mut progress_events) = mpsc::unbounded_channel();
    let mut session = Session {
        feeds,
        partial: false,
        version: (-1, -1),
        next_feed: 0,
        services,
        emit: emit.clone(),
        pauses: Vec::new(),
        profile,
        ready: None,
        setup_failed: false,
        active: None,
        refreshing: None,
        refresh: false,
        refresh_sources: true,
        automatic: None,
        failed: HashSet::new(),
        missed: HashSet::new(),
        failures: AutomaticFailures::default(),
        transient_error: false,
        unanswered: 0,
        passed: 0,
        paused: false,
        held: false,
        resume: None,
        exiting: false,
        retain: false,
        reports,
    };
    session.history()?;
    if session.pending()? {
        session.refresh = true;
    }
    let period = Duration::from_secs(20);
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    while !session.exiting || session.active.is_some() {
        let deadline = session
            .automatic
            .and_then(TimeLimit::deadline)
            .map(|end| Duration::from_secs(end.saturating_sub(storage::now())));
        let result: Result<()> = async {
            if deadline == Some(Duration::ZERO) { session.interrupt(false,false)?; }
            session.refresh().await?;
            tokio::select! { biased;
                _ = access.readable(), if !session.exiting => session.disconnect().await?,
                () = &mut disabled, if !session.exiting => session.disconnect().await?,
                _ = async {tokio::time::interval_at(tokio::time::Instant::now()+deadline.unwrap(),period).tick().await}, if deadline.is_some() && session.automatic.is_some()=>session.interrupt(false,false)?,
                c = input.recv(), if !session.exiting => {
                    let command = c.unwrap_or(Command::Exit);
                    let starting = matches!(command, Command::Run { .. } | Command::Automatic { .. });
                    let result = session.command(command).await;
                    if starting {
                        emit(Event::StartResult(result))?;
                    } else {
                        result?;
                    }
                }
                event = progress_events.recv() => {
                    if let Some(report) = event && let Some(active) = &session.active && report.id == active.id {
                        emit(Event::progress(active.id, &active.offer.experiment, report.progress, report.tasks))?;
                    }
                },
                result = async { (&mut session.active.as_mut().unwrap().task).await }, if session.active.is_some() => {
                    let job = session.active.take().unwrap();
                    session.finish(job,result.unwrap_or_else(|e| Err(e.into()))).await?;
                },
                _ = tick.tick(), if (session.browsing() || session.waiting()) && !session.exiting => {
                    session.missed.clear();
                    let waiting = session.waiting();
                    if waiting && session.automatic.is_none() {
                        session.unanswered = session.unanswered.saturating_add(1);
                    }
                    let retry_browse = waiting && asks_again(session.unanswered);
                    session.refresh = !session.paused && (
                        session.automatic.is_some()
                        || retry_browse
                        || session.pending()?
                        || session.catalog_changed()?
                    );
                },
                result = async { session.refreshing.as_mut().unwrap().await }, if session.refreshing.is_some() => {
                    session.refreshing = None;
                    session.available(result?).await?;
                }
            }
            Ok(())
        }.await;
        if let Err(e) = result {
            let message = e.to_string();
            let mismatch = is_version_mismatch(&e);
            session.transient_error = !mismatch && message == UNREACHABLE;
            if session.transient_error {
                eprintln!("Experiments server: {e:#}");
            }
            let event = if mismatch {
                Event::VersionMismatch { message }
            } else {
                Event::Error { message }
            };
            emit(event)?;
            if session.active.is_none() {
                session.idle()?;
            }
            if e.is::<NoProfile>() {
                session.pass_card();
            }
        }
        if session.active.is_none() {
            for ack in session.pauses.drain(..) {
                let _ = ack.send(());
            }
        }
    }
    for client in session.feeds.into_iter().filter_map(|f| f.participant) {
        let _ = tokio::time::timeout(Duration::from_secs(2), client.ask(Request::Offline)).await;
    }
    Ok(())
}
