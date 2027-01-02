mod mail;
mod sync;

pub use mail::Mailbox;

use crate::{
    Home,
    iroh::{
        Endpoint, EndpointAddr, EndpointId, address_lookup::memory::MemoryLookup,
        endpoint::presets, protocol::Router,
    },
};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_lite::StreamExt;
use iroh_gossip::{Event, Gossip, TopicId};
use iroh_mainline_address_lookup::DhtAddressLookup;
use iroh_mainline_endpoint_discovery::{AddrIndex, Publisher, Resolver};
use std::{collections::BTreeSet, path::Path, sync::Arc, time::Duration};
use tokio::{
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{MissedTickBehavior, interval},
};

const ALPN: &[u8] = b"pengvin/research/1";

#[derive(Clone, Debug)]
pub struct Config {
    pub isolated: bool,
    pub parcels: bool,
    pub(crate) mail: bool,
    pub cache: u64,
    pub peers: Vec<EndpointAddr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            isolated: false,
            parcels: false,
            mail: false,
            cache: 1 << 30,
            peers: Vec::new(),
        }
    }
}

pub fn ticket(addr: &EndpointAddr) -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(addr)?))
}

pub fn parse(input: &str) -> Result<EndpointAddr> {
    ensure!(input.len() <= 8192, "Invalid ticket");
    Ok(serde_json::from_slice(
        &URL_SAFE_NO_PAD.decode(input.trim())?,
    )?)
}

async fn bind(home: &Home, config: &Config) -> Result<Endpoint> {
    pengvin_link::Access::check()?;
    let key = if config.mail {
        home.alias("diagnostics-transport")?
    } else {
        home.machine()?
    };
    let memory = MemoryLookup::from_endpoint_info(config.peers.iter().cloned());
    let builder = if config.isolated {
        for addr in &config.peers {
            local(addr)?;
        }
        Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")?
    } else if config.mail {
        Endpoint::builder(presets::N0)
            .clear_address_lookup()
            .address_lookup(DhtAddressLookup::builder())
    } else {
        Endpoint::builder(presets::N0)
            .clear_address_lookup()
            .address_lookup(DhtAddressLookup::builder().secret_key(key.clone()))
    };
    Ok(builder
        .secret_key(key)
        .address_lookup(memory)
        .bind()
        .await?)
}

fn local(addr: &EndpointAddr) -> Result<()> {
    ensure!(
        addr.relay_urls().next().is_none()
            && addr.ip_addrs().next().is_some()
            && addr.ip_addrs().all(|a| a.ip().is_loopback()),
        "Local ticket required"
    );
    Ok(())
}

pub async fn synchronize(home: Home, config: Config, addr: EndpointAddr) -> Result<usize> {
    if config.isolated {
        local(&addr)?;
    }
    let endpoint = bind(&home, &config).await?;
    let result = sync::exchange(&endpoint, home, config, addr).await;
    endpoint.close().await;
    result
}

fn topic_key(home: &Home) -> [u8; 32] {
    *blake3::hash(format!("pengvin/research/1/{}", home.root).as_bytes()).as_bytes()
}

fn recent(store: &crate::Store) -> Result<Vec<EndpointId>> {
    let mut known = store
        .db
        .prepare("SELECT id FROM peers ORDER BY seen DESC LIMIT 12")?;
    let rows = known.query_map([], |row| row.get::<_, String>(0))?;
    let mut peers = Vec::new();
    if store.home.root == Home::project().root
        && let Ok(seed) = include_str!("../../replica").trim().parse::<EndpointId>()
        && seed != store.home.machine()?.public()
    {
        peers.push(seed);
    }
    for row in rows {
        if let Ok(id) = row?.parse() {
            if !peers.contains(&id) {
                peers.push(id);
            }
        }
    }
    Ok(peers)
}

async fn discover(
    endpoint: Endpoint,
    hash: [u8; 32],
    sender: iroh_gossip::GossipSender,
) -> Result<()> {
    let dht = n0_mainline::Dht::client()?;
    let index = AddrIndex::discover(dht.clone()).await?;
    let publisher = Publisher::new(endpoint.secret_key().clone(), dht.clone(), index.clone());
    let topic = n0_mainline::Id::from_bytes(&hash[..20])?;
    publisher.add_infohash(topic);
    let resolver = Resolver::new(dht, index);
    let mut ticks = interval(Duration::from_secs(120));
    loop {
        ticks.tick().await;
        let peers = resolver
            .resolve(topic)
            .await?
            .into_iter()
            .filter(|peer| *peer != endpoint.id())
            .take(12)
            .collect::<Vec<_>>();
        if !peers.is_empty() {
            sender.join_peers(peers).await?;
        }
    }
}

pub async fn serve(
    home: Home,
    config: Config,
    output: Option<&Path>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let store = home.open()?;
    store.prune()?;
    let endpoint = bind(&home, &config).await?;
    let gossip = Gossip::builder().spawn(endpoint.clone());
    let handler = sync::Handler {
        home: home.clone(),
        config: config.clone(),
        slots: Arc::new(Semaphore::new(6)),
    };
    let router = Router::builder(endpoint.clone())
        .accept(iroh_gossip::ALPN, gossip.clone())
        .accept(ALPN, handler)
        .spawn();
    let hash = topic_key(&home);
    let mut peers: BTreeSet<_> = config.peers.iter().map(|a| a.id).collect();
    if !config.isolated {
        peers.extend(recent(&store)?);
    }
    let (sender, mut receiver) = gossip
        .subscribe(TopicId::from_bytes(hash), peers.iter().copied().collect())
        .await?
        .split();
    let mut discovery = JoinSet::new();
    if !config.isolated {
        discovery.spawn(discover(endpoint.clone(), hash, sender.clone()));
    }
    if let Some(out) = output {
        if !config.isolated {
            let _ = tokio::time::timeout(Duration::from_secs(12), endpoint.online()).await;
        }
        let mut addr = endpoint.addr();
        if config.isolated {
            addr = EndpointAddr::new(endpoint.id());
            for socket in endpoint.bound_sockets() {
                if socket.ip().is_loopback() {
                    addr = addr.with_ip_addr(socket);
                }
            }
            local(&addr)?;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(Path::new(".")))?;
        std::io::Write::write_all(&mut tmp, ticket(&addr)?.as_bytes())?;
        tmp.persist(out)?;
    }
    let mut jobs: JoinSet<(EndpointId, bool)> = JoinSet::new();
    let mut active = BTreeSet::new();
    let mut queue = peers.clone();
    let bootstrap = peers.clone();
    let mut high = 0;
    let mut ticks = interval(Duration::from_secs(2));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut rounds = 0u64;
    let mut guard = JoinSet::new();
    let mut checked = None;
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            result = jobs.join_next(), if !jobs.is_empty() => {
                if let Some(Ok((peer, ok))) = result {
                    active.remove(&peer);
                    if ok && !config.isolated {
                        store.db.execute(
                            "INSERT OR REPLACE INTO peers VALUES(?,x'',?)",
                            rusqlite::params![peer.to_string(), crate::now() as i64],
                        )?;
                    }
                }
                continue;
            }
            Some(event) = receiver.next() => {
                match event? {
                    Event::NeighborUp(peer) => {
                        peers.insert(peer);
                        queue.insert(peer);
                    }
                    Event::NeighborDown(peer) => {
                        peers.remove(&peer);
                        queue.remove(&peer);
                    }
                    Event::Received(msg) if peers.contains(&msg.delivered_from) => {
                        queue.insert(msg.delivered_from);
                    }
                    Event::Lagged => queue.extend(peers.iter().copied()),
                    _ => (),
                }
                continue;
            }
            _ = ticks.tick() => ()
        }
        if pengvin_link::Access::check().is_err() || *stop.borrow() {
            break;
        }
        rounds += 1;
        store.coordinate()?;
        let latest = store.high()?;
        if latest != high {
            high = latest;
            let _ = sender
                .broadcast_neighbors(
                    serde_json::to_vec(&(endpoint.id(), high, crate::now()))?.into(),
                )
                .await;
        }
        if rounds.is_multiple_of(15) {
            queue.extend(peers.iter().copied());
            if peers.is_empty() {
                queue.extend(bootstrap.iter().copied());
            }
        }
        if rounds.is_multiple_of(300) {
            store.prune()?;
        }
        if let Some(Ok(Ok(state))) = guard.try_join_next() {
            checked = Some(state);
        }
        if (rounds == 1 || rounds.is_multiple_of(30)) && guard.is_empty() {
            let pending: i64 = store
                .db
                .query_row("SELECT count(*) FROM missing", [], |r| r.get(0))?;
            let state = (latest, pending, crate::now() / crate::DAY);
            if checked != Some(state) {
                let home = home.clone();
                guard.spawn_blocking(move || -> Result<_> {
                    let db = home.open()?;
                    crate::analytics::share(&db)?;
                    Ok(state)
                });
            }
        }
        if rounds.is_multiple_of(60) && !config.isolated && discovery.try_join_next().is_some() {
            discovery.spawn(discover(endpoint.clone(), hash, sender.clone()));
        }
        while active.len() < 3
            && let Some(peer) = queue.pop_first()
        {
            if peer == endpoint.id() || !active.insert(peer) {
                continue;
            }
            let addr = config
                .peers
                .iter()
                .find(|addr| addr.id == peer)
                .cloned()
                .unwrap_or_else(|| EndpointAddr::new(peer));
            let (ep, home, cfg) = (endpoint.clone(), home.clone(), config.clone());
            jobs.spawn(async move { (peer, sync::exchange(&ep, home, cfg, addr).await.is_ok()) });
        }
    }
    jobs.shutdown().await;
    discovery.shutdown().await;
    router.shutdown().await?;
    Ok(())
}

pub struct Service {
    stop: watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(thread) = self.thread.take() {
            std::thread::spawn(move || {
                let _ = thread.join();
            });
        }
    }
}

impl Home {
    pub fn shares_reports(&self) -> bool {
        self.dir.join("connected").is_file()
    }
    pub fn online(&self) -> bool {
        match pengvin_link::Access::current() {
            pengvin_link::Access::Blocked => false,
            pengvin_link::Access::Experiments => true,
            pengvin_link::Access::Ask => self.shares_reports() || self.relay(),
        }
    }
    pub fn relay(&self) -> bool {
        self.dir.join("relay").is_file()
    }
    pub fn configure(&self, share: bool, relay: bool) -> Result<()> {
        if share || relay {
            pengvin_link::Access::check()?;
        }
        crate::store::private_dir(&self.dir)?;
        for (name, on) in [("connected", share), ("relay", relay)] {
            let path = self.dir.join(name);
            if on {
                std::fs::write(path, [])?;
            } else if path.try_exists()? {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    pub fn connect(
        &self,
        on_end: impl FnOnce(Result<()>) + Send + 'static,
    ) -> Result<Option<Service>> {
        if !self.online() {
            return Ok(None);
        }
        let (stop, rx) = watch::channel(false);
        let home = self.clone();
        let cfg = Config {
            parcels: self.relay(),
            ..Default::default()
        };
        let thread = std::thread::Builder::new()
            .name("pengvin-network".into())
            .spawn(move || {
                let result =
                    crate::cli::runtime().and_then(|rt| rt.block_on(serve(home, cfg, None, rx)));
                on_end(result);
            })?;
        Ok(Some(Service {
            stop,
            thread: Some(thread),
        }))
    }
}
