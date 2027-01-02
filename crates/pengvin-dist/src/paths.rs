//! Data and cache directories for release distribution, honoring XDG base directories.

use std::env;
use std::path::PathBuf;

pub fn home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn data_home() -> PathBuf {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(".local/share"))
        .join("PengVIn")
}

pub fn cache_home() -> PathBuf {
    env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(".cache"))
        .join("PengVIn")
}

pub fn dist_dir() -> PathBuf {
    data_home().join("dist")
}

pub fn bundles_dir() -> PathBuf {
    dist_dir().join("bundles")
}

pub fn staging_dir() -> PathBuf {
    dist_dir().join("staging")
}

pub fn latest_record_path() -> PathBuf {
    dist_dir().join("latest.bep44.json")
}

pub fn store_dir() -> PathBuf {
    data_home().join("mirrors/dist")
}

pub fn radicle_mirror() -> PathBuf {
    data_home().join("mirrors/radicle")
}

pub fn radicle_store() -> PathBuf {
    let rad_home = env::var_os("RAD_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".radicle"));
    rad_home.join("storage").join(crate::radicle::RID)
}

pub fn src_dir() -> PathBuf {
    data_home().join("src")
}

pub fn dht_cache_path() -> PathBuf {
    cache_home().join("dht-nodes.txt")
}

pub fn rqbit_dht_cache_path() -> PathBuf {
    cache_home().join("rqbit-dht.json")
}

pub fn store_lock_path() -> PathBuf {
    dist_dir().join("store.lock")
}

pub fn discovered_record_path() -> PathBuf {
    dist_dir().join("discovered.bep44.json")
}
