use crate::{
    mesh,
    model::{Capabilities, Experiment, Lease, Offer, Record},
    wire::{self, Request, Response},
};
use anyhow::Result;
use iroh::EndpointId;
use tokio::sync::watch;

#[derive(Clone)]
pub enum Client {
    Host(wire::Client),
    Research(mesh::Client),
}

impl Client {
    pub async fn browse(host: EndpointId) -> Result<Self> {
        if host == pengvin_mesh::Home::project().root {
            Ok(Self::Research(mesh::Client::browse(host).await?))
        } else {
            Ok(Self::Host(wire::Client::browse(host).await?))
        }
    }
    pub async fn new(host: EndpointId) -> Result<Self> {
        if host == pengvin_mesh::Home::project().root {
            Ok(Self::Research(mesh::Client::new(host).await?))
        } else {
            Ok(Self::Host(wire::Client::new(host).await?))
        }
    }
    pub async fn close(self) {
        if let Self::Host(h) = self {
            h.close().await
        }
    }
    pub fn id(&self) -> String {
        match self {
            Self::Host(h) => h.id(),
            Self::Research(m) => m.id(),
        }
    }
    pub fn participant(&self) -> Option<String> {
        match self {
            Self::Host(h) => h.participant(),
            Self::Research(_) => None,
        }
    }
    pub fn check(&self, id: i64, exp: &Experiment) -> Result<()> {
        match self {
            Self::Host(_) => exp.authorize(id),
            Self::Research(m) => m.check(id, exp),
        }
    }
    pub fn reserved(&self, exp: &Experiment, own: Option<&str>) -> Result<bool> {
        match self {
            Self::Host(_) => exp.reserved(own),
            Self::Research(_) => Ok(false),
        }
    }
    pub async fn ask(&self, msg: Request) -> Result<Response> {
        match self {
            Self::Host(h) => h.ask(msg).await,
            Self::Research(m) => m.ask(msg).await,
        }
    }
    pub async fn ask_versioned(&self, msg: Request) -> Result<(u16, Response)> {
        let (version, page) = match self {
            Self::Host(h) => h.ask_versioned(msg).await?,
            Self::Research(m) => m.ask_versioned(msg).await?,
        };
        if let Response::Update{listings,more,findings}=page {
            let host=self.id();
            if version>=crate::model::RISK && let Ok(Err(e))=tokio::task::spawn_blocking(move||crate::session::store_findings(&host,&findings)).await {
                eprintln!("Could not save study results: {e}");
            }
            return Ok((version, Response::Catalog { listings, more }));
        }
        Ok((version, page))
    }
    pub async fn reserve(
        &self,
        offer: &Offer,
        caps: Capabilities,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<Box<Lease>> {
        match self {
            Self::Host(h) => h.reserve(offer, caps, cancel).await,
            Self::Research(m) => m.reserve(offer, caps, cancel).await,
        }
    }
    pub async fn release(&self, id: String) -> Result<Response> {
        match self {
            Self::Host(h) => h.release(id).await,
            Self::Research(m) => m.release(id).await,
        }
    }
    pub async fn submit(&self, record: Record) -> Result<Response> {
        match self {
            Self::Host(h) => h.submit(record.lease.id, record.execution).await,
            Self::Research(m) => m.submit(record).await,
        }
    }
}
