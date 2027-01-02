mod access;
pub mod analytics;
pub mod cli;
mod event;
pub mod guard;
pub mod network;
mod private;
mod store;
mod task;

pub use access::Permissions;
pub use event::*;
pub use pengvin_link::iroh;
pub use private::{Person, Receipt};
pub use store::{Home, Store};
pub use task::*;

pub type Id = String;

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn digest(bytes: &[u8]) -> Id {
    blake3::hash(bytes).to_hex().to_string()
}
