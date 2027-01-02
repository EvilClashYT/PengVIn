use std::path::PathBuf;

pub fn preferences() -> PathBuf {
    crate::paths::config_home().join("gui.json")
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    #[default]
    #[serde(rename = "radicle", alias = "bittorrent")]
    BitTorrent,
    #[serde(rename = "radicle-signed")]
    Radicle,
    GitHub,
    GitLab,
    Custom,
}

impl Host {
    pub fn signed(self) -> bool {
        matches!(self, Self::BitTorrent | Self::Radicle)
    }

    fn configured() -> Option<Self> {
        #[derive(serde::Deserialize)]
        struct Preferences {
            #[serde(default)]
            update_source: Source,
        }
        #[derive(Default, serde::Deserialize)]
        struct Source {
            #[serde(default)]
            host: Host,
        }
        match std::fs::read(preferences()) {
            Ok(bytes) => serde_json::from_slice::<Preferences>(&bytes)
                .ok()
                .map(|p| p.update_source.host),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Self::default()),
            Err(_) => None,
        }
    }

    pub fn p2p_enabled() -> bool {
        Self::configured().is_some_and(|host| host != Self::Radicle)
    }
}
