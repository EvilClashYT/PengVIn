use anyhow::{Result, ensure};
use pengvin_core::updates::Host;
use std::{fs, io::Write, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Ask,
    Experiments,
    Blocked,
}

impl Access {
    fn path() -> PathBuf {
        pengvin_core::paths::config_home().join("iroh")
    }

    fn saved() -> Self {
        match fs::read(Self::path()) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::Ask,
            Ok(value) if value == b"experiments\n" => Self::Experiments,
            _ => Self::Blocked,
        }
    }

    pub fn current() -> Self {
        if Host::p2p_enabled() {
            Self::saved()
        } else {
            Self::Blocked
        }
    }

    pub async fn p2p_disabled() {
        let period = std::time::Duration::from_millis(500);
        let mut poll = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        while Host::p2p_enabled() {
            poll.tick().await;
        }
    }

    pub fn check() -> Result<()> {
        ensure!(
            Self::current() != Self::Blocked,
            "Iroh connections are blocked in Settings > Privacy."
        );
        Ok(())
    }

    pub fn experiments() -> Result<PathBuf> {
        ensure!(
            Self::current() == Self::Experiments,
            "Open Experiments to allow browsing."
        );
        Ok(Self::path())
    }

    pub fn save(self) -> Result<()> {
        if !Host::p2p_enabled() || self == Self::saved() {
            return Ok(());
        }
        let path = Self::path();
        if self == Self::Ask {
            return Ok(fs::remove_file(path)?);
        }
        let folder = pengvin_core::paths::config_home();
        fs::create_dir_all(&folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        if self == Self::Blocked {
            writeln!(file, "blocked")?;
            file.persist(path)?;
        } else {
            writeln!(file, "experiments")?;
            file.persist_noclobber(path)?;
        }
        Ok(())
    }
}
