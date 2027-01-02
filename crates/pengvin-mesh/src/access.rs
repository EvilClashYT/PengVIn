use crate::{
    Action, Event, Grant, Id, Person, Role, Store,
    iroh::{PublicKey, SecretKey},
    now,
};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

pub struct Permissions {
    pub root: PublicKey,
    pub active: BTreeMap<Id, (PublicKey, u64, Grant)>,
}

impl Permissions {
    pub(crate) fn load(store: &Store) -> Result<Self> {
        let root = store.home.root;
        let at = now();
        let mut result = Self {
            root,
            active: BTreeMap::new(),
        };
        let revoked: BTreeSet<_> = store
            .list("revoke")?
            .into_iter()
            .filter_map(|(_, ev)| {
                if let Action::Revoke { grant } = ev.action {
                    Some((grant, ev.author))
                } else {
                    None
                }
            })
            .collect();
        for (id, event) in store.list("grant")? {
            if let Action::Grant(grant) = event.action
                && event.author == root
                && event.time <= at
                && grant.until > at
                && !revoked.contains(&(id.clone(), root))
            {
                result.active.insert(id, (root, event.time, grant));
            }
        }
        Ok(result)
    }

    pub fn allows(&self, author: PublicKey, at: u64, role: Role) -> bool {
        author == self.root
            || self.active.values().any(|(_, start, g)| {
                g.person.author == author
                    && g.roles.contains(&role)
                    && *start <= at
                    && at < g.until
                    && g.until > now()
            })
    }

    pub fn trusted(&self, ev: &Event) -> bool {
        ev.time <= now()
            && ev
                .action
                .role()
                .is_none_or(|role| self.allows(ev.author, ev.time, role))
    }

    pub fn recipients(&self, role: Role) -> Vec<String> {
        self.active
            .values()
            .filter(|(_, _, g)| g.roles.contains(&role) && g.until > now())
            .map(|(_, _, g)| g.person.inbox.clone())
            .chain(
                (self.root == crate::Home::project().root && role != Role::Aggregate)
                    .then(|| include_str!("../receiver").trim().to_owned()),
            )
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

impl Store {
    pub fn grant(
        &self,
        signer: &SecretKey,
        person: Person,
        mut roles: Vec<Role>,
        until: u64,
    ) -> Result<Id> {
        roles.sort();
        roles.dedup();
        ensure!(
            signer.public() == self.home.root,
            "Only the owner can grant access"
        );
        self.publish(
            signer,
            Action::Grant(Grant {
                person,
                roles,
                until,
            }),
            None,
        )
    }

    pub fn permitted_change(&self, ev: &Event, target: &Event, role: Role) -> Result<bool> {
        Ok(ev.author == target.author || self.permissions()?.allows(ev.author, ev.time, role))
    }

    pub(crate) fn check_publish(&self, event: &Event) -> Result<()> {
        let acl = self.permissions()?;
        ensure!(acl.trusted(event), "Permission not granted");
        match &event.action {
            Action::Grant(_) | Action::Revoke { .. } => ensure!(
                event.author == self.home.root,
                "Only the owner can change access"
            ),
            Action::Finding { study, .. } | Action::Build { study, .. } => {
                let e = self.get(study)?;
                ensure!(
                    e.author == event.author
                        && acl.trusted(&e)
                        && matches!(e.action, Action::Study(_)),
                    "Only the study author can publish builds and results"
                );
            }
            Action::Approve { study } => {
                let e = self.get(study)?;
                ensure!(
                    matches!(e.action, Action::Study(_)) && acl.trusted(&e) && e.block.is_some(),
                    "No code to approve"
                );
                self.contents(&e)?;
            }
            Action::Stop { study } => {
                let e = self.get(study)?;
                ensure!(
                    matches!(e.action, Action::Study(_))
                        && self.permitted_change(event, &e, Role::Execute)?,
                    "Cannot stop this study"
                );
            }
            Action::Withdraw { parcel } => {
                let e = self.get(parcel)?;
                ensure!(
                    matches!(e.action, Action::Parcel { .. }) && event.author == e.author,
                    "Not your submission"
                );
            }
            _ => (),
        }
        Ok(())
    }
}
