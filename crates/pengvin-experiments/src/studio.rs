use crate::{Options, Spec, lab::Lab, mesh, model::Scenario, source};
use crate::{host::Host, storage, studio_authorized};
use anyhow::{Context, Result, ensure};
use pengvin_mesh::{Role, now};
use serde_json::Value;
use std::{sync::mpsc, time::Duration};

pub struct Draft {
    pub title: String,
    pub baseline: String,
    pub candidate: String,
    pub machines: u32,
    pub scenario: i32,
    pub gpu: i32,
}

impl Draft {
    fn publish(self, lab: &Lab, services: &crate::Services) -> Result<i64> {
        ensure!(
            lab.can_publish()?,
            "You no longer have permission to publish experiments."
        );
        ensure!(
            !self.title.trim().is_empty() && self.title.chars().count() <= 140,
            "Enter a title of up to 140 characters."
        );
        ensure!(
            (1..=500).contains(&self.machines),
            "Choose between 1 and 500 machines."
        );
        let scenario = match self.scenario {
            0 => Scenario::RushHour,
            1 => Scenario::Downtown,
            2 => Scenario::Compilation,
            3 => Scenario::Startup,
            _ => anyhow::bail!("Choose a scenario."),
        };
        let checkout = source::checkout();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let sources = rt.block_on(source::Sources::open(&checkout, false));
        let (repo, baseline) = sources.studio_revision(&checkout, self.baseline.trim())?;
        let candidate = if self.candidate.trim().is_empty() {
            None
        } else {
            let (_, id) = sources.studio_revision(&repo, self.candidate.trim())?;
            ensure!(baseline != id, "Choose two different versions.");
            Some(
                source::revision(&repo, &id)
                    .context("Both versions must be in the same checkout.")?,
            )
        };
        let compare = candidate.is_some();
        let mut spec = Spec::options(
            baseline,
            candidate,
            &Options {
                scenario: Some(scenario),
                ..Default::default()
            },
        );
        spec.title = self.title.trim().to_owned();
        spec.settings.scenario = scenario;
        spec.sample.machines = self.machines;
        spec.target.vendor = match self.gpu {
            0 => None,
            1 => Some(crate::Vendor::Amd),
            2 => Some(crate::Vendor::Nvidia),
            3 => Some(crate::Vendor::Intel),
            _ => anyhow::bail!("Choose a GPU vendor."),
        };
        if compare {
            spec.order = vec![1, 0];
        }
        let bases = sources.bases();
        ensure!(
            !bases.is_empty(),
            "No source snapshot is available for experiments."
        );
        let blobs = tempfile::tempdir()?;
        let (experiment, inputs) = spec.prepare(&repo, &bases, blobs.path())?;
        crate::require_runtime(&inputs)?;
        for config in experiment.configs() {
            (services.validate)(&config)?;
        }
        rt.block_on(crate::preflight::verify(
            &experiment,
            &bases,
            blobs.path(),
            services,
        ))?;
        ensure!(
            lab.0.home.online() && lab.can_publish()?,
            "Publication is no longer allowed."
        );
        Ok(mesh::number(&mesh::publish(
            experiment,
            blobs.path(),
            inputs,
        )?))
    }
}

impl Lab {
    fn can_publish(&self) -> Result<bool> {
        let acl = self.0.permissions()?;
        let me = self.0.home.key()?.public();
        Ok(acl.allows(me, now(), Role::Create) && acl.allows(me, now(), Role::Execute))
    }
}

pub enum Action {
    Reports(bool),
    Read(String),
    Publish(Draft),
    Refresh,
    Detail(String),
    Close(i64),
    Priority(i64, i64),
    Move(i64, i64),
}

pub enum Change {
    Report(String, Value),
    Published(i64),
    AccessLost,
    Dashboard(Value),
    Detail(String, Value),
    Error(String),
}

pub struct Subscription(mpsc::Sender<Action>);
impl Subscription {
    pub fn send(&self, action: Action) -> bool {
        self.0.send(action).is_ok()
    }
    pub fn open(
        services: crate::Services,
        notify: impl Fn(Change) + Send + 'static,
    ) -> Result<Option<Self>> {
        let path = storage::root().join("host");
        let research = pengvin_mesh::Home::project().online();
        if research && !crate::lab::Lab::open()?.authorized()? {
            return Ok(None);
        }
        if !research && !path.join("host-id").is_file() {
            return Ok(None);
        }
        if !research {
            studio_authorized(&path)?;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("experiments-studio".into())
            .spawn(move || {
                if research {
                    let result = (|| -> Result<()> {
                        let lab = crate::lab::Lab::open()?;
                        let mut reports = false;
                        let mut revision = None;
                        let mut deadline = std::time::Instant::now();
                        loop {
                            let action = match rx.recv_timeout(Duration::from_secs(1)) {
                                Ok(a) => Some(a),
                                Err(mpsc::RecvTimeoutError::Timeout) => None,
                                Err(_) => return Ok(()),
                            };
                            if !pengvin_mesh::Home::project().online() || !lab.authorized()? {
                                notify(Change::AccessLost);
                                return Ok(());
                            }
                            let update = (|| -> Result<()> {
                                let version = lab.version()?;
                                match action {
                                    None if revision == Some(version)
                                        && std::time::Instant::now() < deadline =>
                                    {
                                        return Ok(());
                                    }
                                    Some(Action::Reports(on)) => reports = on,
                                    Some(Action::Read(id)) if reports => {
                                        let data = lab.report(&id)?;
                                        notify(Change::Report(id, data));
                                        return Ok(());
                                    }
                                    Some(Action::Publish(draft)) => {
                                        let id = draft.publish(&lab, &services)?;
                                        notify(Change::Published(id));
                                    }
                                    Some(Action::Detail(key)) => {
                                        notify(Change::Detail(key.clone(), lab.run_detail(&key)?))
                                    }
                                    Some(Action::Close(id)) => lab.close(id)?,
                                    Some(Action::Priority(id, level)) => lab.priority(id, level)?,
                                    Some(Action::Move(id, before)) => {
                                        lab.move_before(id, before)?
                                    }
                                    _ => (),
                                }
                                let mut dashboard = lab.studio()?;
                                dashboard["publish"] = lab.can_publish()?.into();
                                dashboard["can_read"] = lab.can_read()?.into();
                                if reports {
                                    dashboard["reports"] = lab.reports()?;
                                }
                                dashboard["synced"] = lab.0.last_sync()?.into();
                                dashboard["research"] = true.into();
                                notify(Change::Dashboard(dashboard));
                                revision = Some(version);
                                deadline = std::time::Instant::now() + Duration::from_secs(15);
                                Ok(())
                            })();
                            if let Err(e) = update {
                                notify(Change::Error(e.to_string()));
                            }
                        }
                    })();
                    if let Err(e) = result {
                        notify(Change::Error(e.to_string()));
                    }
                    return;
                }
                let mut host = match Host::open(&path) {
                    Ok(host) => host,
                    Err(error) => {
                        notify(Change::Error(error.to_string()));
                        return;
                    }
                };
                let mut cursor = None;
                let mut revision = None;
                let mut deadline = std::time::Instant::now();
                loop {
                    let action = match rx.recv_timeout(Duration::from_secs(1)) {
                        Ok(action) => Some(action),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(_) => break,
                    };
                    let result = (|| -> Result<()> {
                        let version = host.version()?;
                        match action {
                            None if revision == Some(version)
                                && std::time::Instant::now() < deadline =>
                            {
                                return Ok(());
                            }
                            Some(Action::Detail(key)) => {
                                let row = host.run_detail(&key)?;
                                notify(Change::Detail(key, row));
                                return Ok(());
                            }
                            Some(Action::Close(id)) => host.close(id)?,
                            Some(Action::Priority(id, level)) => host.priority(id, level)?,
                            Some(Action::Move(id, before)) => host.move_before(id, before)?,
                            _ => (),
                        }
                        let data = host.studio(&mut cursor)?;
                        revision = Some(version);
                        deadline = std::time::Instant::now() + Duration::from_secs(15);
                        notify(Change::Dashboard(data));
                        Ok(())
                    })();
                    if let Err(error) = result {
                        notify(Change::Error(error.to_string()));
                    }
                }
            })?;
        Ok(Some(Self(tx)))
    }
}

const KINDS: &[&str] = &["performance", "stability", "bug", "crash"];

fn readable(item: &pengvin_mesh::Receipt) -> bool {
    matches!(
        (item.kind.as_str(), item.role),
        ("performance" | "stability", Role::Telemetry) | ("bug" | "crash", Role::Crashes)
    )
}

impl Lab {
    fn can_read(&self) -> Result<bool> {
        let acl = self.0.permissions()?;
        let me = self.0.home.key()?.public();
        Ok([Role::Telemetry, Role::Crashes]
            .into_iter()
            .any(|r| acl.allows(me, now(), r)))
    }

    fn reports(&self) -> Result<Value> {
        let mut rows = Vec::new();
        self.0.recent_messages(KINDS, None, 200, |id, _, item| {
            if !readable(&item) { return Ok(()); }
            let data = item.body;
            let label = |paths: &[&str]| {
                paths.iter()
                    .find_map(|path| data.pointer(path)?.as_str().filter(|s| !s.is_empty()))
                    .unwrap_or_default()
                    .chars()
                    .take(128)
                    .collect::<String>()
            };
            rows.push(serde_json::json!({
                "id": id,
                "time": self.0.get(&id)?.time,
                "kind": item.kind,
                "gpu": label(&["/configuration/gpu", "/environment/gpu", "/gpu", "/environment/gpu_arch"]),
                "version": label(&["/revision", "/environment/revision"]),
                "fps": data["fps"].as_f64(),
                "outcome": label(&["/outcome", "/payload/data/outcome"]),
                "signature": label(&["/signature", "/payload/data/crash/signature"]),
                "category": label(&["/payload/data/category"]),
            }));
            Ok(())
        })?;
        Ok(rows.into())
    }

    fn report(&self, id: &str) -> Result<Value> {
        let (_, author, item) = self
            .0
            .messages(Some(id), KINDS)?
            .pop()
            .filter(|(_, _, m)| readable(m))
            .context("Report no longer available.")?;
        let mut files = Vec::new();
        if item.kind == "bug"
            && self
                .0
                .permissions()?
                .allows(self.0.home.key()?.public(), now(), Role::Evidence)
        {
            self.0
                .recent_messages(&["attachments"], Some(author), 1, |_, _, attachment| {
                    if attachment.role == Role::Evidence
                        && attachment.thread == item.thread
                        && let Some(parts) = attachment.body.as_array()
                        && let Some(entries) = item
                            .body
                            .pointer("/payload/data/files")
                            .and_then(Value::as_array)
                        && parts.len() == entries.len()
                        && entries.len() <= pengvin_core::diagnostics::MAX_FILES
                    {
                        files = entries.clone();
                    }
                    Ok(())
                })?;
        }
        Ok(serde_json::json!({"kind":item.kind, "data":item.body, "files":files}))
    }
}

pub fn report_json(id: &str) -> Result<Vec<u8>> {
    let lab = Lab::open()?;
    ensure!(lab.0.home.online(), "Sharing is paused.");
    let (_, _, item) = lab
        .0
        .messages(Some(id), KINDS)?
        .pop()
        .filter(|(_, _, m)| readable(m))
        .context("Report no longer available.")?;
    Ok(serde_json::to_vec_pretty(&item.body)?)
}

pub fn report_file(
    id: &str,
    index: usize,
) -> Result<(pengvin_core::diagnostics::Attachment, Vec<u8>)> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let lab = Lab::open()?;
    ensure!(lab.0.home.online(), "Sharing is paused.");
    let (_, author, item) = lab
        .0
        .messages(Some(id), &["bug"])?
        .pop()
        .filter(|(_, _, m)| readable(m))
        .context("Report no longer available.")?;
    let meta: pengvin_core::diagnostics::Attachment =
        serde_json::from_value(item.body["payload"]["data"]["files"][index].clone())?;
    ensure!(
        index < pengvin_core::diagnostics::MAX_FILES
            && meta.bytes <= pengvin_core::diagnostics::FILE_BYTES as u64,
        "Invalid attachment."
    );
    let mut data = None;
    lab.0
        .recent_messages(&["attachments"], Some(author), 1, |_, _, file| {
            if file.role == Role::Evidence
                && file.thread == item.thread
                && let Some(content) = file.body[index].as_str()
                && content.len() == 4 * (meta.bytes as usize).div_ceil(3)
            {
                data = Some(STANDARD.decode(content)?);
            }
            Ok(())
        })?;
    Ok((meta, data.context("Attachment no longer available.")?))
}
