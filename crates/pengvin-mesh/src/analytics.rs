use crate::{DAY, Id, Receipt, Role, Store, digest, now};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cohort {
    pub revision: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    pub gpu: String,
    pub driver: String,
    pub sessions: u64,
    pub seconds: u64,
    pub failures: u64,
    pub per_hour: Option<f64>,
    pub fps: Option<f64>,
    pub reasons: BTreeMap<String, u64>,
    #[serde(skip)]
    frames: f64,
    #[serde(skip)]
    measured: f64,
    #[serde(skip)]
    samples: u64,
}

pub fn summary(store: &Store) -> Result<Vec<Cohort>> {
    grouped(store, "")
}

pub fn grouped(store: &Store, dimension: &str) -> Result<Vec<Cohort>> {
    let acl = store.permissions()?;
    let key = store.home.key()?.public();
    if !acl.allows(key, now(), Role::Telemetry) {
        if !acl.allows(key, now(), Role::Aggregate) || !dimension.is_empty() {
            return Ok(Vec::new());
        }
        return shared(store);
    }
    let mut groups = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let label = |value: &serde_json::Value| match value {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => Some(text.chars().take(128).collect::<String>()),
        serde_json::Value::Number(_) | serde_json::Value::Bool(_) => Some(value.to_string()),
        serde_json::Value::Array(v) if v.len() == 2 => {
            Some(format!("{}×{}", v[0].as_u64()?, v[1].as_u64()?))
        }
        _ => None,
    };
    store.each_message(
        None,
        None,
        &["stability", "performance"],
        |_, author, item| {
            if item.role != crate::Role::Telemetry
                || !seen.insert((author, item.thread, item.kind.clone()))
            {
                return Ok(());
            }
            let data = item.body;
            let field = |name: &str| label(&data[name]).unwrap_or_else(|| "?".into());
            let values = match dimension {
                "" => BTreeSet::from([String::new()]),
                "mods" => {
                    let Some(mods) = data["mods"].as_array() else {
                        return Ok(());
                    };
                    if mods.is_empty() {
                        BTreeSet::from(["0".to_owned()])
                    } else {
                        mods.iter()
                            .take(128)
                            .filter_map(|entry| {
                                Some(format!(
                                    "{} {}",
                                    label(&entry["name"])?,
                                    label(&entry["version"])?
                                ))
                            })
                            .collect()
                    }
                }
                _ => label(&data["configuration"][dimension])
                    .into_iter()
                    .collect(),
            };
            for value in values {
                let key = (field("revision"), field("gpu"), field("driver"), value);
                let group = groups.entry(key.clone()).or_insert_with(|| Cohort {
                    revision: key.0,
                    gpu: key.1,
                    driver: key.2,
                    group: key.3,
                    ..Default::default()
                });
                let seconds = data["seconds"].as_u64().unwrap_or_default().min(86400 * 7);
                if item.kind == "performance" {
                    if let Some(fps) = data["fps"].as_f64().filter(|v| (0.0..10000.0).contains(v)) {
                        group.frames += fps * seconds as f64;
                        group.measured += seconds as f64;
                        group.samples += 1;
                    }
                    continue;
                }
                group.sessions += 1;
                group.seconds += seconds;
                if matches!(
                    data["outcome"].as_str(),
                    Some("failed" | "device_lost" | "startup_failed")
                ) {
                    group.failures += 1;
                    let cause = ["signature", "fault", "outcome"]
                        .into_iter()
                        .find(|name| data[*name].is_string())
                        .unwrap_or("outcome");
                    *group.reasons.entry(field(cause)).or_default() += 1;
                }
            }
            Ok(())
        },
    )?;
    let mut out = groups.into_values().collect::<Vec<_>>();
    for row in &mut out {
        row.per_hour = (row.seconds > 0).then(|| row.failures as f64 * 3600.0 / row.seconds as f64);
        row.fps = (row.measured > 0.0).then(|| row.frames / row.measured);
    }
    out.sort_by_key(|row| std::cmp::Reverse(row.failures));
    Ok(out)
}

const MINIMUM: u64 = 5;

pub fn share(store: &Store) -> Result<Option<Id>> {
    let acl = store.permissions()?;
    let readers = acl.recipients(Role::Aggregate);
    if readers.is_empty() {
        return Ok(None);
    }
    let key = store.home.key()?;
    if !acl.allows(key.public(), now(), Role::Telemetry) {
        return Ok(None);
    }
    let day = now() / DAY;
    let audience = digest(&serde_json::to_vec(&readers)?);
    let token = format!("totals:{}:{day}:{audience}", key.public());
    if let Some(id) = store.sent(&token)? {
        return Ok(Some(id));
    }
    let mut rows = summary(store)?;
    rows.retain_mut(|row| {
        if row.sessions < MINIMUM {
            return false;
        }
        row.reasons.retain(|_, count| *count >= MINIMUM);
        if row.samples < MINIMUM {
            row.fps = None;
        }
        true
    });
    if rows.is_empty() {
        return Ok(None);
    }
    let totals = Receipt {
        role: Role::Aggregate,
        kind: "totals".into(),
        thread: format!("totals:{day}"),
        body: serde_json::to_value(rows)?,
        reply_to: None,
    };
    store
        .post_private(&token, &key, &totals, &readers)
        .map(Some)
}

fn shared(store: &Store) -> Result<Vec<Cohort>> {
    let mut best = None;
    store.each_message(None, None, &["totals"], |id, _, item| {
        if item.role != Role::Aggregate {
            return Ok(());
        }
        let Ok(rows) = serde_json::from_value::<Vec<Cohort>>(item.body) else {
            return Ok(());
        };
        if rows.is_empty()
            || rows.iter().any(|r| {
                r.sessions < MINIMUM
                    || !r.group.is_empty()
                    || r.failures > r.sessions
                    || r.reasons.values().any(|n| *n < MINIMUM)
            })
        {
            return Ok(());
        }
        let day = store.get(&id)?.time / DAY;
        let size = rows.iter().map(|r| u128::from(r.sessions)).sum::<u128>();
        let rank = (day, size, id);
        if best.as_ref().is_none_or(|(previous, _)| rank > *previous) {
            best = Some((rank, rows));
        }
        Ok(())
    })?;
    Ok(best.map(|(_, rows)| rows).unwrap_or_default())
}

pub fn regressions(store: &Store, base: &str, candidate: &str) -> Result<Vec<serde_json::Value>> {
    let data = summary(store)?;
    compare(&data, base, candidate)
}

pub fn compare(data: &[Cohort], base: &str, candidate: &str) -> Result<Vec<serde_json::Value>> {
    let resolve = |query: &str| -> Result<String> {
        let ids = data
            .iter()
            .filter(|g| g.revision.starts_with(query))
            .map(|g| &g.revision)
            .collect::<BTreeSet<_>>();
        anyhow::ensure!(
            !query.is_empty() && ids.len() == 1,
            "Choose a unique revision with measurements"
        );
        Ok((*ids.first().unwrap()).clone())
    };
    let base = resolve(base)?;
    let candidate = resolve(candidate)?;
    let mut rows = Vec::new();
    for new in data.iter().filter(|c| c.revision == candidate) {
        let Some(old) = data
            .iter()
            .find(|c| c.revision == base && c.gpu == new.gpu && c.driver == new.driver)
        else {
            continue;
        };
        let rate_delta = new.per_hour.zip(old.per_hour).map(|(a, b)| a - b);
        let fps_delta = new.fps.zip(old.fps).map(|(a, b)| a - b);
        let fresh: Vec<&Id> = new
            .reasons
            .keys()
            .filter(|k| !old.reasons.contains_key(*k))
            .collect();
        rows.push(serde_json::json!({"before":old,"after":new,"new_signatures":fresh,"fps_change":fps_delta,"extra_crashes_per_hour":rate_delta}));
    }
    Ok(rows)
}
