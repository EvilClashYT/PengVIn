use crate::{
    model::{Experiment, Hardware, Vendor},
    storage,
};
use anyhow::{Context, Result, ensure};
use pengvin_core::gpu::{AMD, INTEL, NVIDIA, gpus};
use pengvin_mesh::Home;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, time::Duration};

#[derive(Clone, Copy, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Limits {
    pub temperature: u32,
    pub reserve_gib: u32,
    pub crash_studies: bool,
    pub shared_builds: bool,
}

impl Limits {
    fn path() -> PathBuf {
        Home::project().dir.join("run-limits")
    }
    pub fn read() -> Result<Self> {
        match fs::read(Self::path()) {
            Ok(bytes) => {
                let limits: Self = serde_json::from_slice(&bytes)?;
                limits.validate()?;
                Ok(limits)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.temperature <= 110 && self.reserve_gib <= 65536,
            "Invalid run limits."
        );
        Ok(())
    }
    pub fn save(&self) -> Result<()> {
        self.validate()?;
        let dir = Home::project().dir;
        storage::folder(&dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, self)?;
        file.as_file().sync_all()?;
        file.persist(Self::path())?;
        Ok(())
    }
    pub fn allows(&self, exp: &Experiment) -> Result<()> {
        ensure!(
            !exp.settings.elevated_risk || self.crash_studies,
            "Crash investigations are off in Run limits."
        );
        Ok(())
    }
    pub(crate) fn monitor(&self, hardware: &Hardware) -> Result<Monitor> {
        let mut devices = Vec::new();
        if self.temperature > 0 {
            let vendor = match hardware.vendor {
                Vendor::Amd => AMD,
                Vendor::Nvidia => NVIDIA,
                Vendor::Intel => INTEL,
                Vendor::Other => anyhow::bail!("GPU sensors unavailable."),
            };
            devices = gpus()
                .into_iter()
                .filter(|c| c.vendor == vendor && c.device_id() == Some(hardware.device))
                .map(|c| c.sysfs)
                .collect();
            ensure!(!devices.is_empty(), "GPU sensors unavailable.");
        }
        Ok(Monitor {
            devices,
            limits: *self,
        })
    }
}

pub(crate) struct Monitor {
    devices: Vec<PathBuf>,
    limits: Limits,
}
impl Monitor {
    pub async fn check(&self) -> Result<()> {
        let limits = self.limits;
        if limits.reserve_gib != 0 {
            let space =
                rustix::fs::statvfs(storage::cache()).context("Cannot check free space.")?;
            ensure!(
                space.f_bavail.saturating_mul(space.f_frsize)
                    >= (u64::from(limits.reserve_gib) << 30),
                "Not enough free space for the selected limit."
            );
        }
        for path in &self.devices {
            let parse = |text: &str| {
                text.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v > 0.)
            };
            let mut temp = fs::read_dir(path.join("hwmon"))
                .ok()
                .and_then(|mut d| d.next()?.ok())
                .and_then(|e| fs::read_to_string(e.path().join("temp1_input")).ok())
                .and_then(|text| parse(&text))
                .map(|x| x / 1000.);
            if temp.is_none()
                && fs::read_link(path.join("driver")).is_ok_and(|d| d.ends_with("nvidia"))
            {
                let mut command = tokio::process::Command::new("nvidia-smi");
                let bus = path.file_name().context("Missing GPU address.")?;
                let out = tokio::time::timeout(
                    Duration::from_secs(2),
                    command
                        .kill_on_drop(true)
                        .arg("-i")
                        .arg(bus)
                        .args([
                            "--query-gpu=temperature.gpu",
                            "--format=csv,noheader,nounits",
                        ])
                        .output(),
                )
                .await
                .context("GPU sensors timed out.")?
                .context("GPU sensors unavailable.")?;
                if out.status.success() {
                    temp = parse(&String::from_utf8_lossy(&out.stdout));
                }
            }
            ensure!(
                temp.context("GPU temperature unavailable.")? < f64::from(limits.temperature),
                "GPU temperature limit reached."
            );
        }
        Ok(())
    }
    pub async fn until_limit(&self) -> String {
        if self.devices.is_empty() && self.limits.reserve_gib == 0 {
            return std::future::pending().await;
        }
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if let Err(e) = self.check().await {
                return e.to_string();
            }
        }
    }
}
