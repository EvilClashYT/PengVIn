use super::{Config, Endpoint, EndpointAddr, EndpointId, Home, bind, recent, sync, topic_key};
use anyhow::{Result, ensure};
use iroh_mainline_endpoint_discovery::{AddrIndex, Resolver};
use std::time::Duration;
use tokio::{task::JoinSet, time::timeout};

pub struct Mailbox {
    endpoint: Endpoint,
    home: Home,
    config: Config,
}

impl Mailbox {
    pub async fn open(home: Home, local: Option<(EndpointId, u16)>) -> Result<Self> {
        let peers = if let Some((id, port)) = local {
            vec![EndpointAddr::new(id).with_ip_addr(([127, 0, 0, 1], port).into())]
        } else {
            recent(&home.open()?)?
                .into_iter()
                .map(EndpointAddr::new)
                .collect()
        };
        let config = Config {
            isolated: local.is_some(),
            mail: true,
            peers,
            ..Default::default()
        };
        let endpoint = bind(&home, &config).await?;
        let mut session = Self {
            home,
            endpoint,
            config,
        };
        if let Err(error) = session.connect().await {
            session.endpoint.close().await;
            return Err(error);
        }
        Ok(session)
    }

    async fn connect(&mut self) -> Result<()> {
        if !self.exchange().await? && !self.config.isolated {
            self.config.peers = timeout(Duration::from_secs(15), self.discover()).await??;
            self.exchange().await?;
        }
        ensure!(
            !self.config.peers.is_empty(),
            "No peer is available. Reports are still queued."
        );
        Ok(())
    }

    async fn discover(&self) -> Result<Vec<EndpointAddr>> {
        let dht = n0_mainline::Dht::client()?;
        let index = AddrIndex::discover(dht.clone()).await?;
        let topic = n0_mainline::Id::from_bytes(&topic_key(&self.home)[..20])?;
        let local = self.home.machine()?.public();
        Ok(Resolver::new(dht, index)
            .resolve(topic)
            .await?
            .into_iter()
            .filter(|peer| *peer != local && *peer != self.endpoint.id())
            .take(6)
            .map(EndpointAddr::new)
            .collect())
    }

    async fn exchange(&mut self) -> Result<bool> {
        pengvin_link::Access::check()?;
        let mut jobs = JoinSet::new();
        let mut peers = std::mem::take(&mut self.config.peers).into_iter();
        loop {
            while jobs.len() < 3
                && let Some(peer) = peers.next()
            {
                let home = self.home.clone();
                let endpoint = self.endpoint.clone();
                let config = self.config.clone();
                jobs.spawn(async move {
                    sync::exchange(&endpoint, home, config, peer.clone())
                        .await
                        .map(|_| peer)
                });
            }
            let Some(result) = jobs.join_next().await else {
                break;
            };
            if let Ok(Ok(peer)) = result {
                self.config.peers.push(peer);
            }
            if self.config.peers.len() >= 3 {
                break;
            }
        }
        jobs.shutdown().await;
        Ok(!self.config.peers.is_empty())
    }

    pub async fn finish(mut self, send: bool) -> Result<()> {
        let result = if send {
            self.exchange().await
        } else {
            Ok(true)
        };
        self.endpoint.close().await;
        ensure!(
            result?,
            "No peer confirmed receipt. Reports are still queued."
        );
        Ok(())
    }
}
