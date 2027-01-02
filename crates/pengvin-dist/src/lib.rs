//! Signed serverless release distribution for PengVIn:
//! - Discovery via BitTorrent Mainline DHT mutable items (BEP-44), signed with the maintainer's
//!   Ed25519 key and monotonically versioned with `seq`.
//! - Transfer via ephemeral, trackerless BitTorrent (Mainline DHT + PEX + ut_metadata) carrying
//!   SHA-256-verified Git source bundles (`base` for first installs, cumulative `delta` for updates).
//! - Zero persistent background daemon: the swarm runs only during download and compilation, or
//!   while the launcher window is open if the player opts in.

pub mod check;
pub mod cli;
pub mod dht;
pub mod git;
pub mod manifest;
pub mod paths;
pub mod publish;
pub mod swarm;

mod download;
mod peers;
mod radicle;
mod rendezvous;
mod relay;
