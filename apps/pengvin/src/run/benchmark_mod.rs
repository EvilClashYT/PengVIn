//! `--benchmark-mod`: a benchmark a mod brings, run from start to close without anybody at the PC.
//!
//! The mod registers two console commands. `benchmark-run` is called once, before the title's first
//! instruction, so the mod can prepare the title and start its benchmark when the world is there.
//! `benchmark-status` replies `off`, `running` or `ended CODE`, and the run exits with that code.
//! A third one, `benchmark-results`, is optional: once the benchmark ended it replies a JSON list of
//! [`Score`], which the launcher's Benchmarks page lists.
//! A mod may bring presets in `benchmarks.toml` beside its `mod.toml`: see [`Preset`]. The run then has the
//! preset's settings, and `benchmark-run` gets the preset's id as its argument.
//! The title's saves are a temporary folder with the shared benchmark save, or empty when this
//! computer does not have it, so the mod may change the world as it likes.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use pengvin_linux::thread::{self, Class};
use pengvin_runtime::mods::{ModStatus, discover_packages};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::channel::Message;
use super::child::Exit;
use super::console;
use super::failure::{At, Failure};
use super::session::Asked;
use crate::settings::{Flag, Precompile, Settings, SettingsLayer};

/// The title closed before the benchmark ended, as `--bench` has it.
const UNFINISHED: u8 = 15;
const LOOK: Duration = Duration::from_secs(1);
/// While it loads, the title can show a player for a moment and go back to its menu.
const SETTLED: Duration = Duration::from_secs(5);
const WORLD_LIMIT: Duration = Duration::from_secs(300);
const SILENCE_LIMIT: Duration = Duration::from_secs(120);

/// The mod's presets, beside its `mod.toml`.
const PRESETS: &str = "benchmarks.toml";

static ASKED: OnceLock<Pick> = OnceLock::new();
static DISPLAY: OnceLock<Display> = OnceLock::new();

/// The benchmark of a mod, as it is or with one of its presets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

/// Settings a mod's benchmark asks for, for one run:
///
/// ```toml
/// [[preset]]
/// id = "reference-4k"
/// name = "Reference 4K"
/// description = "Four routes at 4K, about 10 minutes."
/// [preset.settings]
/// title.console = "series-x"
/// display.output = "3840x2160"
/// ```
///
/// The settings are config keys: any of `display` and `graphics`, and `title.console`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    settings: toml::Table,
}

/// The presets of the mod in `dir`, none without the file.
pub fn presets(dir: &Path) -> Result<Vec<Preset>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        preset: Vec<Preset>,
    }
    let text = match std::fs::read_to_string(dir.join(PRESETS)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{PRESETS}: {error}")),
    };
    let file: File = toml::from_str(&text).map_err(|error| format!("{PRESETS}: {error}"))?;
    let fits = |text: &str, most: usize| text.chars().count() <= most && !text.chars().any(char::is_control);
    for (at, preset) in file.preset.iter().enumerate() {
        let id = &preset.id;
        if id.is_empty() || !fits(id, 64) || preset.name.trim().is_empty() || !fits(&preset.name, 32) || !fits(&preset.description, 320) {
            return Err(format!("{PRESETS}: preset {id:?} needs an id, a name of up to 32 characters and a description of up to 320"));
        }
        if file.preset[..at].iter().any(|other| other.id == *id) {
            return Err(format!("{PRESETS}: two presets are {id}"));
        }
        preset.flag()?;
    }
    Ok(file.preset)
}

impl Preset {
    fn flag(&self) -> Result<Flag, String> {
        let failed = |why: String| format!("{PRESETS}: preset {}: {why}", self.id);
        for (key, value) in &self.settings {
            let own = match (key.as_str(), value) {
                ("display" | "graphics", _) => None,
                ("title", toml::Value::Table(title)) => title.keys().find(|key| *key != "console").map(|part| format!("title.{part}")),
                _ => Some(key.clone()),
            };
            if let Some(key) = own {
                return Err(failed(format!("a preset cannot set {key}")));
            }
        }
        Flag::of_config(format!("--benchmark-preset {}", self.id), &self.settings.to_string()).map_err(failed)
    }
}

/// One result of a mod's benchmark, as `benchmark-results` replies it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    /// The route or scene it ran.
    pub name: String,
    pub average_fps: Option<f64>,
    pub low_1_percent_fps: Option<f64>,
    /// The mod stands by the figures.
    pub valid: bool,
    /// Its page for the player, relative to the mod's data folder.
    #[serde(default)]
    pub report: Option<String>,
}

/// What the title really ran with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub output: [u32; 2],
    pub upscaler: String,
    pub frame_generation: bool,
}

/// A run's scores as they are kept in [`folder`], one file a run.
#[derive(Serialize, Deserialize)]
pub struct Kept {
    pub display: Option<Display>,
    /// Runs are compared only when these are equal.
    pub settings: serde_json::Value,
    pub results: Vec<Score>,
}

/// Where the scores of the mod `id` are kept, beside PengVIn's own benchmark reports.
pub fn folder(id: &str) -> PathBuf {
    pengvin_core::paths::data_home().join("benchmarks").join("mods").join(id)
}

/// In the title's process, once the patches told what it runs with.
pub fn shows(display: Display) {
    let _ = DISPLAY.set(display);
}

/// Keeps the scores of `run`, if the mod gave any.
pub(super) fn keep(id: &str, run: &str, said: &[Message], settings: serde_json::Value) -> Result<(), Failure> {
    let ended = said.iter().find_map(|message| match message {
        Message::ModBenchmarkEnded { results, display, .. } if !results.is_empty() => Some((results, display)),
        _ => None,
    });
    let Some((results, display)) = ended else { return Ok(()) };
    let kept = json!({ "display": display, "settings": settings, "results": results });
    let folder = folder(id);
    std::fs::create_dir_all(&folder).at(folder.display())?;
    let file = folder.join(format!("{run}.json"));
    std::fs::write(&file, format!("{kept:#}\n")).at(file.display())
}

/// Sets `asked` up for the benchmark `pick`, or refuses before anything compiles.
pub(super) fn set_up(asked: &mut Asked, pick: &Pick) -> Result<(), Failure> {
    // First, so that --set and the rest still change what it sets.
    asked.flags.insert(0, flag(&pick.id));
    let dir = check(&asked.resolve()?.settings, &pick.id)?;
    let Some(name) = &pick.preset else { return Ok(()) };
    let known = presets(&dir).map_err(Failure::Config)?;
    let Some(preset) = known.iter().find(|preset| preset.id == *name) else {
        let ids: Vec<&str> = known.iter().map(|preset| preset.id.as_str()).collect();
        let has = if ids.is_empty() { "no presets".to_owned() } else { ids.join(", ") };
        return Err(Failure::Config(format!("The mod {} has no preset {name}. It has {has}.", pick.id)));
    };
    asked.flags.insert(1, preset.flag().map_err(Failure::Config)?);
    asked.resolve().map(|_| ())
}

fn flag(id: &str) -> Flag {
    let mut layer = SettingsLayer::default();
    layer.audio.mute = Some(true);
    layer.display.frame_interval = Some(pengvin_game::frame_rate::Interval::Ms(0.));
    layer.title.skip_press_play = Some(true);
    layer.run.precompile = Some(Precompile::All);
    Flag::new(format!("--benchmark-mod {id}"), layer)
}

/// The folder of the mod, which must load at the start.
fn check(settings: &Settings, id: &str) -> Result<PathBuf, Failure> {
    let found = settings
        .title
        .mods
        .as_deref()
        .and_then(|root| discover_packages(root).all.into_iter().find(|found| found.id == id))
        .ok_or_else(|| Failure::Config(format!("There is no mod {id} in the mods folder.")))?;
    match found.status {
        ModStatus::Active => Ok(found.dir),
        ModStatus::Disabled => Err(Failure::Config(format!("The mod {id} is off. Turn it on first."))),
        ModStatus::Failed(why) => Err(Failure::Config(format!("The mod {id} cannot load: {why}"))),
    }
}

/// In the title's process, before it starts.
pub fn install(pick: Pick) {
    let _ = ASKED.set(pick);
}

pub(super) fn asked() -> bool {
    ASKED.get().is_some()
}

/// Before the title's first instruction. A mod that refuses keeps the title from starting.
pub(super) fn start() -> anyhow::Result<()> {
    let Some(Pick { id, preset }) = ASKED.get() else { return Ok(()) };
    if let Err(error) = console::run_now(&format!("mod.{id}.benchmark-run"), preset.as_slice()) {
        let why = match error.code.as_str() {
            "unknown_command" => format!("{id} has no automatic benchmark"),
            _ => error.message,
        };
        tell(&Message::ModBenchmarkLost { why: why.clone() });
        anyhow::bail!("{why}");
    }
    thread::spawn(Class::Background, "mod benchmark", 0, move || {
        tell(&match follow(id) {
            Ok(code) => Message::ModBenchmarkEnded { code, results: results(id), display: DISPLAY.get().cloned() },
            Err(why) => Message::ModBenchmarkLost { why },
        });
        pengvin_win32::psm::end_title("the mod's benchmark ended");
    })?;
    Ok(())
}

fn tell(message: &Message) {
    tracing::info!(?message, "mod benchmark: over");
    if let Some(channel) = crate::CHANNEL.get() {
        channel.send(message);
    }
}

/// From its own thread. The title's thread answers.
fn follow(id: &str) -> Result<u8, String> {
    wait_for_world()?;
    let mut answered = Instant::now();
    loop {
        std::thread::sleep(LOOK);
        match console::ask(&format!("mod.{id}.benchmark-status")) {
            Ok(status) => {
                answered = Instant::now();
                if let Some(code) = ended(&status)? {
                    return Ok(code);
                }
            }
            Err(error) if error.code != "timeout" => return Err(error.message),
            Err(_) if answered.elapsed() >= SILENCE_LIMIT => return Err("the title stopped answering".into()),
            Err(_) => {}
        }
    }
}

fn results(id: &str) -> Vec<Score> {
    let command = format!("mod.{id}.benchmark-results");
    let why = match console::ask(&command) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(results) => return results,
            Err(error) => error.to_string(),
        },
        // The mod shows its results itself.
        Err(error) if error.code == "unknown_command" => return Vec::new(),
        Err(error) => error.message,
    };
    tracing::warn!(%why, command, "mod benchmark: no results");
    Vec::new()
}

fn wait_for_world() -> Result<(), String> {
    let began = Instant::now();
    let mut since = None;
    loop {
        if !pengvin_runtime::script_hook::player_exists() {
            since = None;
        } else if since.get_or_insert_with(Instant::now).elapsed() >= SETTLED {
            return Ok(());
        }
        if began.elapsed() >= WORLD_LIMIT {
            return Err(format!("the world did not load in {} minutes", WORLD_LIMIT.as_secs() / 60));
        }
        std::thread::sleep(LOOK);
    }
}

/// The code of `ended CODE`, nothing while it runs.
fn ended(status: &str) -> Result<Option<u8>, String> {
    if status == "running" {
        return Ok(None);
    }
    status
        .strip_prefix("ended ")
        .and_then(|code| code.parse().ok())
        .map(Some)
        .ok_or_else(|| format!("the benchmark replied {status:?}"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
enum Verdict {
    Ended { code: u8 },
    Lost { why: String },
    Unfinished,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModBenchmarked {
    #[serde(rename = "mod")]
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<String>,
    #[serde(flatten)]
    verdict: Verdict,
}

impl ModBenchmarked {
    pub(super) fn new(pick: &Pick, said: &[Message]) -> Self {
        let verdict = said
            .iter()
            .find_map(|message| match message {
                Message::ModBenchmarkEnded { code, .. } => Some(Verdict::Ended { code: *code }),
                Message::ModBenchmarkLost { why } => Some(Verdict::Lost { why: why.clone() }),
                _ => None,
            })
            .unwrap_or(Verdict::Unfinished);
        Self { id: pick.id.clone(), preset: pick.preset.clone(), verdict }
    }

    /// Why there is no result, when there is none.
    pub(crate) fn trouble(&self) -> Option<String> {
        match &self.verdict {
            Verdict::Ended { code: 0 } => None,
            Verdict::Lost { why } => Some(why.clone()),
            verdict => Some(verdict.to_string()),
        }
    }

    /// The title's own exit unless it closed cleanly, then the benchmark's.
    pub(super) fn exit(&self, title: Exit) -> ExitCode {
        match self.verdict {
            _ if title != Exit::Code(0) => title.into(),
            Verdict::Ended { code } => ExitCode::from(code),
            Verdict::Lost { .. } | Verdict::Unfinished => ExitCode::from(UNFINISHED),
        }
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended { code: 0 } => f.write_str("done"),
            Self::Ended { code } => write!(f, "ended with code {code}"),
            Self::Lost { why } => write!(f, "lost: {why}"),
            Self::Unfinished => f.write_str("the title closed before the benchmark ended"),
        }
    }
}

impl fmt::Display for ModBenchmarked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "benchmark {}: {}", self.id, self.verdict)
    }
}
