use crate::{Id, Person, digest, now};
use anyhow::{Result, ensure};
use pengvin_link::iroh::{PublicKey, SecretKey, Signature};
use serde::{Deserialize, Serialize};

pub const EVENT_LIMIT: usize = 64 << 10;
pub const BLOCK_LIMIT: u64 = 256 << 20;
pub const DAY: u64 = 86400;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Aggregate,
    Telemetry,
    Crashes,
    Evidence,
    Create,
    Execute,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub person: Person,
    pub roles: Vec<Role>,
    pub until: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Study {
    pub title: String,
    pub per_gpu: Option<u32>,
    pub limits: std::collections::BTreeMap<String, u32>,
    pub until: u64,
    pub issue: Option<Id>,
    pub sample: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Grant(Grant),
    Revoke {
        grant: Id,
    },
    Study(Study),
    Finding {
        study: Id,
        result: crate::guard::Finding,
    },
    Build {
        study: Id,
        source: Id,
        platform: Id,
        binary: Id,
    },
    Approve {
        study: Id,
    },
    Stop {
        study: Id,
    },
    Schedule {
        study: Id,
        priority: i8,
        before: Option<Id>,
        sequence: u64,
    },
    Claim {
        study: Id,
        group: Id,
        bucket: Id,
        nonce: Id,
    },
    Permit {
        claim: Id,
    },
    Renew {
        claim: Id,
    },
    Finish {
        claim: Id,
        completed: bool,
    },
    Parcel {
        until: u64,
        mailbox: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery: Option<String>,
    },
    Withdraw {
        parcel: Id,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub id: Id,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub author: PublicKey,
    pub time: u64,
    pub action: Action,
    pub block: Option<Block>,
    pub signature: Signature,
}

fn text(value: &str, max: usize) -> Result<()> {
    ensure!(
        !value.trim().is_empty()
            && value.len() <= max
            && !value
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')),
        "Invalid text"
    );
    Ok(())
}

pub fn hex(s: &str, size: usize) -> bool {
    s.len() == size
        && s.bytes()
            .all(|x| x.is_ascii_digit() || (b'a'..=b'f').contains(&x))
}

fn reference(id: &str) -> Result<()> {
    ensure!(hex(id, 64), "Invalid event id");
    Ok(())
}

impl Action {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Grant(_) => "grant",
            Self::Revoke { .. } => "revoke",
            Self::Study(_) => "study",
            Self::Finding { .. } => "finding",
            Self::Build { .. } => "build",
            Self::Approve { .. } => "approve",
            Self::Stop { .. } => "stop",
            Self::Schedule { .. } => "schedule",
            Self::Claim { .. } => "claim",
            Self::Permit { .. } => "permit",
            Self::Renew { .. } => "renew",
            Self::Finish { .. } => "finish",
            Self::Parcel { .. } => "parcel",
            Self::Withdraw { .. } => "withdraw",
        }
    }

    pub fn role(&self) -> Option<Role> {
        match self {
            Self::Study(_) | Self::Schedule { .. } | Self::Permit { .. } => Some(Role::Create),
            Self::Approve { .. } | Self::Build { .. } | Self::Finding { .. } => Some(Role::Execute),
            _ => None,
        }
    }

    fn validate(&self, time: u64, block: Option<&Block>) -> Result<()> {
        if let Some(b) = block {
            reference(&b.id)?;
            ensure!((1..=BLOCK_LIMIT).contains(&b.bytes), "Attachment too large");
        }
        let attachment = match self {
            Self::Grant(grant) => {
                grant.person.check()?;
                ensure!(
                    !grant.roles.is_empty()
                        && grant.roles.len() <= 6
                        && grant.roles.windows(2).all(|p| p[0] < p[1]),
                    "Invalid permissions"
                );
                ensure!(
                    (time + 1..=time + 30 * DAY).contains(&grant.until),
                    "Access must expire within 30 days"
                );
                false
            }
            Self::Revoke { grant } => {
                reference(grant)?;
                false
            }
            Self::Study(study) => {
                text(&study.title, 180)?;
                ensure!(
                    (time + 1..=time + 7 * DAY).contains(&study.until)
                        && (1..=1000000).contains(&study.sample),
                    "Invalid study duration or sample"
                );
                ensure!(
                    study.per_gpu.is_none_or(|v| v > 0)
                        && study.limits.len() <= 128
                        && study.limits.iter().all(|(k, v)| hex(k, 64) && *v > 0),
                    "Invalid sample limits"
                );
                if let Some(issue) = &study.issue {
                    text(issue, 128)?;
                }
                true
            }
            Self::Finding { study, result } => {
                reference(study)?;
                ensure!(result.valid(), "Invalid investigation result");
                false
            }
            Self::Build {
                study,
                source,
                platform,
                binary,
            } => {
                reference(study)?;
                reference(platform)?;
                reference(binary)?;
                ensure!(hex(source, 40), "Invalid source snapshot");
                true
            }
            Self::Approve { study } | Self::Stop { study } => {
                reference(study)?;
                false
            }
            Self::Schedule {
                study,
                priority,
                before,
                sequence,
            } => {
                reference(study)?;
                ensure!(
                    (-1..=1).contains(priority) && *sequence > 0 && *sequence < i64::MAX as u64,
                    "Invalid schedule"
                );
                if let Some(id) = before {
                    reference(id)?;
                    ensure!(study != id, "Cannot move a study before itself");
                }
                false
            }
            Self::Claim {
                study,
                group,
                bucket,
                nonce,
            } => {
                for id in [study, group, bucket, nonce] {
                    reference(id)?;
                }
                false
            }
            Self::Permit { claim } | Self::Renew { claim } | Self::Finish { claim, .. } => {
                reference(claim)?;
                false
            }
            Self::Parcel {
                until,
                mailbox,
                delivery,
            } => {
                if let Some(address) = delivery {
                    ensure!(
                        mailbox.is_none() && !address.is_empty() && address.len() <= 48 << 10,
                        "Invalid delivery address"
                    );
                }
                if let Some(id) = mailbox {
                    reference(id)?;
                }
                ensure!(
                    (time + 1..=time + 30 * DAY).contains(until),
                    "Invalid retention"
                );
                true
            }
            Self::Withdraw { parcel } => {
                reference(parcel)?;
                false
            }
        };
        ensure!(
            attachment == block.is_some(),
            "Unexpected or missing attachment"
        );
        Ok(())
    }
}

impl Event {
    fn message(
        root: PublicKey,
        author: PublicKey,
        time: u64,
        action: &Action,
        block: Option<&Block>,
    ) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            "pengvin/research/1",
            root,
            author,
            time,
            action,
            block,
        ))?)
    }

    pub fn sign(
        root: PublicKey,
        key: &SecretKey,
        action: Action,
        block: Option<Block>,
    ) -> Result<Self> {
        let author = key.public();
        let time = now();
        let signature = key.sign(&Self::message(root, author, time, &action, block.as_ref())?);
        Ok(Self {
            author,
            time,
            action,
            block,
            signature,
        })
    }

    pub fn verify(&self, root: PublicKey) -> Result<Id> {
        ensure!(self.time <= now() + 300, "Event dated in the future");
        self.action.validate(self.time, self.block.as_ref())?;
        let message = Self::message(
            root,
            self.author,
            self.time,
            &self.action,
            self.block.as_ref(),
        )?;
        ensure!(
            serde_json::to_vec(self)?.len() <= EVENT_LIMIT,
            "Event too large"
        );
        self.author.verify(&message, &self.signature)?;
        Ok(digest(&message))
    }
}
