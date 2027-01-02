//! VIrage benchmark tracks (GPL-3.0): the TOML files,
//! read as they are. The rules, defaults and fingerprint are those of its `virage/track_config.py`.

macro_rules! built_in {
    ($name:literal) => {
        ($name, include_str!(concat!("../../../config/routes/virage/", $name, ".toml")))
    };
}

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use toml::{Table, Value};

/// seconds, x, y, z, pitch in degrees, yaw in degrees.
pub type CameraSample = [f64; 6];
pub type Point = [f64; 3];

/// The shipped tracks: VIrage v0.7.3 (commit 1e32ffd), GPL-3.0, byte for byte (THIRD-PARTY.md).
const BUILT_IN: [(&str, &str); 10] = [
    built_in!("atlantic-day-night"),
    built_in!("atlantic"),
    built_in!("virage-reference"),
    built_in!("zones/abismo-key-road"),
    built_in!("zones/atlantic-coast"),
    built_in!("zones/emerald-spring"),
    built_in!("zones/fast-drive"),
    built_in!("zones/jason-house"),
    built_in!("zones/port-gellhorn-road"),
    built_in!("zones/vice-city-downtown-1"),
];
/// Where the shipped tracks are read from: no file has this path.
const BUILT_IN_ROOT: &str = "/pengvin-built-in/virage";

/// The shipped track VIrage calls `name`, unless a file of that name exists.
pub fn built_in(name: &Path) -> Option<PathBuf> {
    let text = name.to_str()?;
    (name.extension().is_none() && !name.exists() && BUILT_IN.iter().any(|(known, _)| *known == text))
        .then(|| Path::new(BUILT_IN_ROOT).join(format!("{text}.toml")))
}

fn built_in_text(path: &Path) -> Option<&'static str> {
    let name = path.strip_prefix(BUILT_IN_ROOT).ok()?.with_extension("");
    BUILT_IN.iter().find(|(known, _)| name == Path::new(known)).map(|&(_, text)| text)
}

/// What the flight reports besides its camera: VIrage's `scenario.jsonl` events.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScenarioEvent {
    pub kind: ScenarioKind,
    /// From 1; 0 before the first pass and after the last.
    pub pass: u32,
    pub position: [f32; 3],
    /// The title's clock, read back.
    pub hour: Option<i64>,
    /// The title's weather, read back.
    pub weather_hash: Option<u32>,
    /// Why the flight stopped (`kind` = error).
    pub error: Option<SceneError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioKind {
    Anchor,
    Pass,
    Teleport,
    Warmup,
    Flight,
    Quarter,
    Half,
    ThreeQuarters,
    Finish,
    Session,
    Error,
}

impl ScenarioKind {
    /// The mark of the measured flight this event is: 0 its start, 4 its finish.
    pub fn mark(self) -> Option<usize> {
        match self {
            Self::Flight => Some(0),
            Self::Quarter => Some(1),
            Self::Half => Some(2),
            Self::ThreeQuarters => Some(3),
            Self::Finish => Some(4),
            _ => None,
        }
    }

    /// VIrage's `event` and `name`.
    pub fn virage(self) -> (&'static str, &'static str) {
        match self {
            Self::Anchor => ("anchor", "player"),
            Self::Pass => ("pass", ""),
            Self::Teleport => ("setup", "teleport"),
            Self::Warmup => ("phase", "warmup"),
            Self::Flight => ("phase", "flight"),
            Self::Quarter => ("checkpoint", "quarter"),
            Self::Half => ("checkpoint", "half"),
            Self::ThreeQuarters => ("checkpoint", "three_quarters"),
            Self::Finish => ("finish", "flyover"),
            Self::Session => ("finish", "session"),
            Self::Error => ("error", ""),
        }
    }
}

/// VIrage's names for what stops a flight: its `error` events, and `record.py`'s checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneError {
    PlayerOrSceneUnavailable,
    ScriptCameraNotCreated,
    FlightPositionMismatch,
    FlightClockReadbackMismatch,
    CameraNotOnRoute,
    /// The world started away from `[start_state]`.
    AnchorMismatch,
    /// A quarter of the flight was more than 1 s off.
    PhaseDuration,
}

impl SceneError {
    pub fn name(self) -> &'static str {
        match self {
            Self::PlayerOrSceneUnavailable => "player_or_scene_unavailable",
            Self::ScriptCameraNotCreated => "script_camera_not_created",
            Self::FlightPositionMismatch => "flight_position_mismatch",
            Self::FlightClockReadbackMismatch => "flight_clock_readback_mismatch",
            Self::CameraNotOnRoute => "camera_not_on_route",
            Self::AnchorMismatch => "anchor_mismatch",
            Self::PhaseDuration => "phase_duration",
        }
    }

    /// `run.json`'s `failure.code`.
    pub fn failure_code(self) -> &'static str {
        match self {
            Self::AnchorMismatch | Self::PhaseDuration => "scenario_mismatch",
            _ => "scenario_error",
        }
    }
}

/// One row of VIrage's `p<pass>-flight-camera.csv`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraRow {
    pub pass: u32,
    pub seconds: f64,
    pub position: [f32; 3],
    pub route_error_m: f32,
    pub route_yaw_deg: f32,
    pub camera_yaw: f32,
    pub camera_yaw_error: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weather {
    Sunny,
    Overcast,
    Fog,
}

impl Weather {
    pub fn hash(self) -> u32 {
        match self {
            Self::Sunny => 0x614A_1F91,
            Self::Overcast => 0xBB89_8D2D,
            Self::Fog => 0xD61B_DE01,
        }
    }
}

/// One pass as it is flown. Every route is flown by the camera.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pass {
    pub track: String,
    pub track_sha256: String,
    /// The included track that supplied the pass, in a track made of tracks.
    pub part: Option<String>,
    pub part_sha256: Option<String>,
    pub name: String,
    /// The variables `[environment]` asks for; PengVIn refuses a track with any.
    pub environment_names: BTreeSet<String>,
    pub pedestrian_density: Option<f64>,
    pub vehicle_density: Option<f64>,
    pub seconds: u32,
    pub requested_speed_mps: Option<f64>,
    /// `[start_state]`, checked before the first pass only.
    pub anchor: Option<Point>,
    pub anchor_radius: f64,
    pub start: Point,
    pub via: Vec<Point>,
    pub end: Point,
    #[serde(skip)]
    pub path: Option<Vec<CameraSample>>,
    pub path_samples: Option<usize>,
    /// Of the path as VIrage hands it to its plugin (`camera_path_csv`).
    pub path_sha256: Option<String>,
    /// VIrage's pass id: `camera-path-v1` or `camera-flyover-v1`.
    pub id: String,
    /// The route's length over the pass's time.
    pub target_speed_mps: f64,
    /// Read and checked; the camera moves by elapsed time and does not use it.
    pub step_ms: u32,
    pub hour: u32,
    pub hour_after_half: Option<u32>,
    pub weather: Option<Weather>,
    pub weather_after_half: Option<Weather>,
    /// Seconds into the flight, hour.
    pub hour_changes: Vec<(f64, u32)>,
    /// Kept for the record: a direct start sends no taps (`record.py`).
    pub camera_nudge_s: Option<f64>,
    pub trace: bool,
}

/// The passes of the track at `path`, in order.
pub fn load(path: &Path) -> Result<Vec<Pass>, String> {
    let passes = read_track(path, Table::new(), &mut Vec::new())?;
    if passes.len() > 64 {
        return Err(format!("{} passes, a run flies 1 to 64", passes.len()));
    }
    Ok(passes)
}

/// What a track asks for that VIrage can do and PengVIn cannot.
pub fn unsupported(passes: &[Pass]) -> Result<(), String> {
    for pass in passes {
        // The report refuses such text; say so before the run rather than after it.
        let names = [Some(&pass.track), pass.part.as_ref()].into_iter().flatten();
        for name in names {
            if name.len() > 160 || !name.chars().all(|c| (c.is_ascii_graphic() && !matches!(c, '/' | '\\' | '~' | '@')) || c == ' ') {
                return Err(format!("{name}: a benchmark report takes plain ASCII names; rename it"));
            }
        }
        if pass.trace {
            return Err(format!(
                "{}: trace = true is not supported (PengVIn writes no movement trace or hang dump); remove it",
                pass.name
            ));
        }
        if let Some(name) = pass.environment_names.first() {
            return Err(format!(
                "[environment] {name}: PengVIn takes no environment variables from a track; remove it and set it yourself"
            ));
        }
    }
    Ok(())
}

/// Whether `path` names a track rather than a PengVIn route file.
pub fn is_track(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml"))
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn path_sha256(samples: &[CameraSample]) -> String {
    // Python writes each number with `repr`, which Rust's `{:?}` matches for coordinates.
    let mut hash = Sha256::new_with_prefix("seconds,x,y,z,pitch_deg,yaw_deg\n");
    for sample in samples {
        hash.update(sample.map(|v| format!("{v:?}")).join(",") + "\n");
    }
    hex(hash)
}

fn table<'a>(value: Option<&'a Value>, keys: &str, label: &str) -> Result<&'a Table, String> {
    let table = value
        .and_then(Value::as_table)
        .ok_or_else(|| format!("{label} must be a table"))?;
    known(table, keys, label)?;
    Ok(table)
}

fn known(table: &Table, keys: &str, label: &str) -> Result<(), String> {
    let extra: Vec<&str> = table
        .keys()
        .map(String::as_str)
        .filter(|key| !keys.split(' ').any(|known| known == *key))
        .collect();
    if extra.is_empty() {
        return Ok(());
    }
    Err(format!("Unknown {label} setting: {}", extra.join(", ")))
}

fn float(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(v) => Some(*v as f64),
        Value::Float(v) => Some(*v),
        _ => None,
    }
}

fn number(value: Option<&Value>, lower: f64, upper: f64, label: &str) -> Result<f64, String> {
    value
        .and_then(float)
        .filter(|v| (lower..=upper).contains(v))
        .ok_or_else(|| format!("{label} must be in [{lower}, {upper}]"))
}

fn integer(value: &Value, lower: u32, upper: u32, label: &str) -> Result<u32, String> {
    value
        .as_integer()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| (lower..=upper).contains(v))
        .ok_or_else(|| format!("{label} must be in [{lower}, {upper}]"))
}

fn point(value: Option<&Value>, label: &str) -> Result<Point, String> {
    value
        .and_then(Value::as_array)
        .filter(|a| a.len() == 3)
        .and_then(|a| Some([float(&a[0])?, float(&a[1])?, float(&a[2])?]))
        .filter(|p| p.iter().all(|v| v.is_finite()) && p.iter().any(|&v| v != 0.0))
        .ok_or_else(|| format!("{label} must contain three finite world coordinates"))
}

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

fn camera_samples(rows: Option<&Value>, label: &str) -> Result<Vec<CameraSample>, String> {
    let rows = rows.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut samples = Vec::<CameraSample>::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        let sample: Option<CameraSample> = row
            .as_array()
            .and_then(|a| a.iter().map(float).collect::<Option<Vec<_>>>())
            .and_then(|v| v.try_into().ok());
        match sample {
            Some(s) if s.iter().all(|v| v.is_finite()) && samples.last().is_none_or(|l| s[0] > l[0]) => {
                samples.push(s);
            }
            _ => return Err(format!("{label}: sample {} is not a later sample of six numbers", n + 1)),
        }
    }
    if !(2..=36000).contains(&samples.len()) {
        return Err(format!("{label}: a path needs 2 to 36000 samples"));
    }
    Ok(samples)
}

fn hour_schedule(value: Option<&Value>, seconds: u32, name: &str) -> Result<Vec<(f64, u32)>, String> {
    let label = format!("{name}.hour_changes");
    let Some(value) = value else { return Ok(Vec::new()) };
    let list = value
        .as_array()
        .filter(|a| a.len() <= 8)
        .ok_or_else(|| format!("{label} must list up to 8 [seconds, hour] pairs"))?;
    let mut changes = Vec::<(f64, u32)>::new();
    for change in list {
        let [at, hour] = change.as_array().map(Vec::as_slice).unwrap_or_default() else {
            return Err(format!("{label} must list [seconds, hour] pairs"));
        };
        let at = number(Some(at), 1.0, f64::from(seconds) - 1.0, &format!("{label} time"))?;
        let hour = integer(hour, 0, 23, &format!("{label} hour"))?;
        if changes.last().is_some_and(|c| at <= c.0) {
            return Err(format!("{label} times must increase"));
        }
        changes.push((at, hour));
    }
    Ok(changes)
}

fn environment(value: Option<&Value>) -> Result<BTreeSet<String>, String> {
    const RESERVED: [&str; 9] = [
        "VICTORY_GAME_DIR",
        "VICTORY_DATA_DIR",
        "VICTORY_LOAD_DLLS",
        "VICTORY_CACHE_DIR",
        "VICTORY_CONTROLS",
        "VICTORY_KEYS",
        "VICTORY_KEYS_FROM",
        "VICTORY_KEYS_FILE",
        "VICTORY_INPUT_REPLAY",
    ];
    let Some(value) = value else { return Ok(BTreeSet::new()) };
    let table = value.as_table().ok_or("environment must be a table of string values")?;
    let mut names = BTreeSet::new();
    let mut environment = BTreeSet::new();
    for (key, value) in table {
        let name = key.to_ascii_uppercase();
        let valid = key.bytes().enumerate().all(|(i, b)| b.is_ascii_alphabetic() || b == b'_' || (i > 0 && b.is_ascii_digit()))
            && !key.is_empty()
            && !RESERVED.contains(&name.as_str())
            && !name.starts_with("BENCHMARK_")
            && names.insert(name);
        match value.as_str().filter(|v| valid && !v.contains('\0')) {
            Some(_) => environment.insert(key.clone()),
            None => return Err(format!("Invalid or reserved environment variable: {key}")),
        };
    }
    Ok(environment)
}

fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

fn read_track(path: &Path, mut over: Table, stack: &mut Vec<PathBuf>) -> Result<Vec<Pass>, String> {
    let shipped = built_in_text(path);
    let path = match shipped {
        Some(_) => path.to_owned(),
        None => path.canonicalize().map_err(|e| format!("File not found: {}: {e}", path.display()))?,
    };
    if stack.contains(&path) {
        let chain: Vec<String> = stack.iter().chain([&path]).map(|p| stem(p)).collect();
        return Err(format!("Track includes itself: {}", chain.join(" -> ")));
    }
    let raw = match shipped {
        Some(text) => text.to_owned(),
        None => std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
    };
    let source: Table = toml::from_str(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
    if source.contains_key("include") {
        stack.push(path.clone());
        let passes = read_composite(&path, &raw, &source, over, stack);
        stack.pop();
        return passes;
    }
    known(&source, "route start_state passes environment path", "track")?;
    let route = table(source.get("route"), "motion start waypoints end step_ms", "route")?;
    // A track made of tracks may fly every route it includes in one mode.
    let motion = over.remove("motion").or_else(|| route.get("motion").cloned());
    let motion = motion.as_ref().map_or(Some("camera"), Value::as_str);
    // Older motions still load: their routes are flown by the camera.
    let legacy = matches!(motion, Some("actor" | "position" | "smooth"));
    if !legacy && motion != Some("camera") {
        return Err("route.motion must be camera".into());
    }

    let samples;
    let (start, end, via, length) = if let Some(recorded) = source.get("path") {
        if ["start", "waypoints", "end"].iter().any(|key| route.contains_key(*key)) {
            return Err("[path] needs motion = camera and no start, waypoints or end".into());
        }
        let recorded = table(Some(recorded), "samples", "path")?;
        let rows = camera_samples(recorded.get("samples"), &format!("{} [path]", stem(&path)))?;
        let at = |s: &CameraSample| [s[1], s[2], s[3]];
        let (start, end) = (at(&rows[0]), at(&rows[rows.len() - 1]));
        let length = rows.windows(2).map(|w| distance(at(&w[0]), at(&w[1]))).sum::<f64>();
        samples = Some(rows);
        (start, end, Vec::new(), length)
    } else {
        samples = None;
        let start = point(route.get("start"), "route.start")?;
        let end = point(route.get("end"), "route.end")?;
        let via = route
            .get("waypoints")
            .map_or(Some(&[][..]), |v| v.as_array().map(Vec::as_slice))
            .filter(|v| v.len() <= 14)
            .ok_or("route.waypoints must contain up to 14 points")?
            .iter()
            .map(|v| point(Some(v), "route waypoint"))
            .collect::<Result<Vec<_>, _>>()?;
        let points: Vec<Point> = [start].into_iter().chain(via.iter().copied()).chain([end]).collect();
        let legs: Vec<f64> = points.windows(2).map(|w| distance(w[0], w[1])).collect();
        if legs.iter().any(|&leg| !(leg > 2.0 && leg < f64::INFINITY)) {
            return Err("Consecutive route points must be more than 2 m apart".into());
        }
        (start, end, via, legs.iter().sum())
    };
    let step_ms = match route.get("step_ms") {
        None => 500,
        Some(Value::Integer(0)) if legacy => 500,
        Some(v) => integer(v, 50, 1000, "route.step_ms")?,
    };

    let empty = Table::new();
    let state = match source.get("start_state") {
        None => &empty,
        some => table(some, "position radius_m", "start_state")?,
    };
    let anchor = state.get("position").map(|p| point(Some(p), "start_state.position")).transpose()?;
    if state.contains_key("radius_m") && anchor.is_none() {
        return Err("start_state.radius_m requires start_state.position".into());
    }
    let anchor_radius = match state.get("radius_m") {
        None => 2.0,
        some => number(some, 0.001, 10000.0, "start_state.radius_m")?,
    };
    let environment = environment(source.get("environment"))?;

    let entries = source
        .get("passes")
        .and_then(Value::as_array)
        .filter(|p| !p.is_empty())
        .ok_or("A track must contain at least one [[passes]] entry")?;
    let fingerprint = hex(Sha256::new_with_prefix(raw.as_bytes()));
    let mut passes = Vec::<Pass>::new();
    for entry in entries {
        let mut entry = table(
            Some(entry),
            "name seconds speed_mps hour hour_after_half weather weather_after_half hour_changes \
             pedestrian_density vehicle_density trace camera_nudge_s",
            "pass",
        )?
        .clone();
        entry.extend(over.clone());
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| {
                !n.is_empty()
                    && !n.starts_with('-')
                    && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && passes.iter().all(|p| p.name != *n)
            })
            .ok_or("Pass names must be distinct lowercase identifiers")?
            .to_owned();
        let hour_of = |key: &str| entry.get(key).map(|v| integer(v, 0, 23, key)).transpose();
        let weather_of = |key: &str| {
            entry
                .get(key)
                .map(|v| match v.as_str() {
                    Some("sunny") => Ok(Weather::Sunny),
                    Some("overcast") => Ok(Weather::Overcast),
                    Some("fog") => Ok(Weather::Fog),
                    _ => Err(format!("{key} must be one of sunny, overcast, fog")),
                })
                .transpose()
        };
        let (hour, hour_after_half) = (hour_of("hour")?.unwrap_or(22), hour_of("hour_after_half")?);
        let (weather, weather_after_half) = (weather_of("weather")?, weather_of("weather_after_half")?);
        let mut requested_speed_mps = None;
        let seconds = if let Some(samples) = &samples {
            if entry.contains_key("seconds") || entry.contains_key("speed_mps") {
                return Err(format!("{name}: a recorded path sets its own duration"));
            }
            let seconds = (samples[samples.len() - 1][0] - samples[0][0]).round_ties_even();
            if !(8.0..=3600.0).contains(&seconds) {
                return Err("[path] duration must be in [8, 3600]".into());
            }
            seconds as u32
        } else if let Some(speed) = entry.get("speed_mps") {
            if entry.contains_key("seconds") {
                return Err(format!("{name}: choose either seconds or speed_mps"));
            }
            let speed = number(Some(speed), length / 3600.0, length / 8.0, &format!("{name}.speed_mps"))?;
            requested_speed_mps = Some(speed);
            (length / speed).round_ties_even() as u32
        } else {
            entry.get("seconds").map_or(Ok(300), |v| integer(v, 8, 3600, "seconds"))?
        };
        let hour_changes = hour_schedule(entry.get("hour_changes"), seconds, &name)?;
        if !hour_changes.is_empty() && hour_after_half.is_some() {
            return Err(format!("{name}: choose either hour_after_half or hour_changes"));
        }
        let camera_nudge_s = entry
            .get("camera_nudge_s")
            .map(|v| number(Some(v), 5.0, 600.0, &format!("{name}.camera_nudge_s")))
            .transpose()?;
        let trace = entry
            .get("trace")
            .map_or(Some(false), Value::as_bool)
            .ok_or("trace must be a boolean")?;
        let density = |key: &str| entry.get(key).map(|v| number(Some(v), 0.0, 1.0, key)).transpose();
        passes.push(Pass {
            track: stem(&path),
            track_sha256: fingerprint.clone(),
            part: None,
            part_sha256: None,
            environment_names: environment.clone(),
            pedestrian_density: density("pedestrian_density")?,
            vehicle_density: density("vehicle_density")?,
            seconds,
            requested_speed_mps,
            anchor,
            anchor_radius,
            start,
            via: via.clone(),
            end,
            path_samples: samples.as_ref().map(Vec::len),
            path_sha256: samples.as_deref().map(path_sha256),
            id: if samples.is_some() { "camera-path-v1" } else { "camera-flyover-v1" }.to_owned(),
            target_speed_mps: length / f64::from(seconds),
            path: samples.clone(),
            step_ms,
            hour,
            hour_after_half,
            weather,
            weather_after_half,
            hour_changes,
            camera_nudge_s,
            trace,
            name,
        });
    }
    Ok(passes)
}

fn read_composite(
    path: &Path,
    raw: &str,
    source: &Table,
    over: Table,
    stack: &mut Vec<PathBuf>,
) -> Result<Vec<Pass>, String> {
    known(source, "include override environment", "track")?;
    let mut own = match source.get("override") {
        None => Table::new(),
        some => table(some, "camera_nudge_s pedestrian_density vehicle_density trace motion", "override")?.clone(),
    };
    // The outermost track has the last word on what it imposes.
    own.extend(over);
    let outer = environment(source.get("environment"))?;
    let includes = source
        .get("include")
        .and_then(Value::as_array)
        .filter(|i| !i.is_empty())
        .ok_or("include must be a list of [[include]] tables")?;
    let mut passes = Vec::<Pass>::new();
    for entry in includes {
        let entry = table(Some(entry), "track passes", "include")?;
        let name = entry
            .get("track")
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty() && !n.contains('\\'))
            .filter(|n| Path::new(n).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)))
            .ok_or("Paths in a track must be relative, with forward slashes and without ..")?;
        let child = path.parent().unwrap_or(Path::new("/")).join(name).with_extension("toml");
        let mut found = read_track(&child, own.clone(), stack)?;
        if let Some(wanted) = entry.get("passes") {
            let wanted = wanted
                .as_array()
                .filter(|w| !w.is_empty())
                .ok_or_else(|| format!("include.passes of {} must be a non-empty list", stem(&child)))?;
            if let Some(unknown) = wanted.iter().find(|w| !found.iter().any(|p| w.as_str() == Some(&p.name))) {
                return Err(format!("{} has no pass {unknown}", stem(&child)));
            }
            found.retain(|p| wanted.iter().any(|w| w.as_str() == Some(&p.name)));
        }
        for pass in &mut found {
            if pass.part.is_none() {
                pass.part = Some(pass.track.clone());
                pass.part_sha256 = Some(pass.track_sha256.clone());
            }
            pass.environment_names.extend(outer.clone());
        }
        passes.append(&mut found);
    }
    let mut seen = BTreeSet::new();
    // One fingerprint for the whole tree: this file and every track it pulls in.
    let mut tree = Sha256::new_with_prefix(raw.as_bytes());
    for pass in &passes {
        let (part, sha) = (pass.part.as_deref().unwrap_or_default(), pass.part_sha256.as_deref().unwrap_or_default());
        if !seen.insert((part, pass.name.as_str())) {
            return Err(format!("Pass {part}/{} is included twice", pass.name));
        }
        tree.update(format!("\n{part}:{sha}"));
    }
    let tree = hex(tree);
    for pass in &mut passes {
        pass.track = stem(path);
        pass.track_sha256.clone_from(&tree);
    }
    Ok(passes)
}
