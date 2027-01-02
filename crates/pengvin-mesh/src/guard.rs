use crate::{Id, Role, Store, hex};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize, Deserialize)]
pub struct Incident {
    pub signature: Option<String>,
    pub gpu: bool,
}

#[derive(Default)]
pub struct Guard {
    pub repeated: bool,
    pub unsafe_cards: BTreeSet<Id>,
    failures: BTreeMap<Id, BTreeSet<Id>>,
}

impl Guard {
    pub fn record(&mut self, participant: Id, card: Id, incident: Incident) {
        if incident.gpu {
            self.unsafe_cards.insert(card);
        }
        if let Some(code) = incident.signature.filter(|s| hex(s, 64)) {
            let failed = self.failures.entry(code).or_default();
            failed.insert(participant);
            self.repeated |= failed.len() >= 4;
        }
    }
    pub fn paused(&self, completed: bool) -> bool {
        self.repeated && !completed
    }
}

impl Store {
    pub fn study_guard(&self, study: &str) -> Result<Guard> {
        Ok(self
            .study_guards([study])?
            .remove(study)
            .unwrap_or_default())
    }
    pub fn study_guards<'a>(
        &self,
        studies: impl IntoIterator<Item = &'a str>,
    ) -> Result<BTreeMap<Id, Guard>> {
        let mut claims = BTreeMap::new();
        for study in studies {
            let eligible = self.authorized_groups(study)?;
            if !eligible.is_empty() {
                claims.insert(study, eligible);
            }
        }
        let mut guards = BTreeMap::<Id, Guard>::new();
        if claims.is_empty() {
            return Ok(guards);
        }
        self.each_message(None, None, &["benchmark"], |_, author, item| {
            if item.role == Role::Telemetry
                && item.body["outcome"] == "failed"
                && let Some(attempt) = item.body["attempt"].as_str()
                && let Some((owner, group)) = claims
                    .get(item.thread.as_str())
                    .and_then(|c| c.get(attempt))
                && *owner == author
                && let Ok(incident) = serde_json::from_value(item.body["incident"].clone())
            {
                guards.entry(item.thread.clone()).or_default().record(
                    author.to_string(),
                    group.clone(),
                    incident,
                );
            }
            Ok(())
        })?;
        Ok(guards)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub revision: Id,
    pub metric: String,
    pub verdict: String,
}
impl Finding {
    pub fn valid(&self) -> bool {
        hex(&self.revision, 64)
            && matches!(
                self.metric.as_str(),
                "fps" | "low1" | "p99" | "vram" | "ram" | "startup" | "preparation"
            )
            && matches!(
                self.verdict.as_str(),
                "improvement" | "regression" | "equivalent" | "inconclusive" | "order_sensitive"
            )
    }
}
