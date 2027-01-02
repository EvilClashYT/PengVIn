use crate::{
    evidence::{End, Trace},
    model::{Collector, Config, Execution, Experiment, Outcome, Scenario, Settings, VERIFIED},
    study::{Phase, Precompile},
};
use pengvin_core::measurement::{
    Route,
    view::{Scene, View, distance},
};
use std::collections::BTreeMap;

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(u, v)| u * v).sum()
}

fn same_value(want: &str, actual: &str) -> bool {
    want == actual
        || matches!((want.parse::<f64>(), actual.parse::<f64>()), (Ok(a), Ok(b)) if a.is_finite() && a == b)
}

impl Config {
    fn mismatch(&self, applied: &BTreeMap<String, String>) -> Option<String> {
        let mut keys = BTreeMap::from([(
            "display.frame_generation",
            self.fg.as_deref().unwrap_or("off").to_owned(),
        )]);
        for (key, value) in [
            ("graphics.preset", self.preset.map(|p| p.name())),
            ("display.upscaler", self.upscaler.as_deref()),
            ("display.upscaler_quality", self.quality.as_deref()),
            (
                "display.ray_tracing",
                self.rt.map(|on| if on { "on" } else { "off" }),
            ),
            (
                "run.precompile",
                self.precompile.map(|v| match v {
                    Precompile::First => "first",
                    Precompile::All => "all",
                    Precompile::Off => "off",
                }),
            ),
        ] {
            if let Some(value) = value {
                keys.insert(key, value.to_owned());
            }
        }
        if let Some([w, h]) = self.resolution {
            keys.insert("display.output", format!("{w}x{h}"));
        }
        keys.extend(self.set.iter().map(|(k, v)| (k.as_str(), v.to_string())));
        keys.into_iter()
            .find_map(|(key, want)| match applied.get(key) {
                Some(actual) if same_value(&want, actual) => None,
                Some(_) => Some(format!("The applied {key} differed from the request")),
                None => Some(format!("The title did not report {key}")),
            })
    }
}

fn technology(name: &str, actual: &str) -> bool {
    let label = actual.to_ascii_lowercase().replace(' ', "");
    match name {
        "off" => label.is_empty() || label == "off",
        "title" => true,
        "apex_nr" => label.starts_with("apexnr"),
        "lite" | "full" => label.starts_with("dlss") && label.contains(name),
        other => label.starts_with(other),
    }
}

impl Trace {
    pub(crate) fn rush_difference(&self, reference: &Trace, complete: bool) -> Option<String> {
        let start = *self.markers_us.first()?;
        for (second, (view, other)) in self.views.iter().zip(&reference.views).enumerate() {
            let expected = start.saturating_add(second as u64 * 1_000_000);
            let differed = if view.at_us.saturating_add(500_000) < expected {
                Some("the check came too early")
            } else if distance(view.player, other.player) > 8. {
                Some("the player was elsewhere")
            } else if distance(view.camera, other.camera) > 10. {
                Some("the camera was elsewhere")
            } else if (complete || second + 1 < self.views.len())
                && !looks_alike(view.forward, second, &reference.views)
                && !looks_alike(other.forward, second, &self.views)
            {
                Some("the camera looked elsewhere")
            } else if view
                .target
                .zip(other.target)
                .is_none_or(|(a, b)| distance(a, b) > 6.)
            {
                Some("the route was elsewhere")
            } else {
                None
            };
            if let Some(what) = differed {
                return Some(format!(
                    "Gameplay differed between passes at {second} s: {what}"
                ));
            }
        }
        None
    }

    fn camera_issue(&self, s: &Settings, reference: &Trace) -> Option<String> {
        let kind = match s.scenario.route()? {
            Route::Visual => Scene::Capture,
            Route::Tour => Scene::Visit,
            Route::Spin | Route::Stability => Scene::Spin,
            Route::Aim => Scene::Aim,
            Route::Downtown => Scene::Downtown,
            Route::Flight => Scene::Flight,
            Route::RushHour => Scene::RushHour,
        };
        let Some((start, end)) = self.measured().filter(|(a, b)| b > a) else {
            return Some("The route has no measured segment".into());
        };
        if self.views.is_empty()
            || self.views.iter().any(|v| {
                v.scene != kind
                    || !v.valid()
                    || !(start..=end.saturating_add(1_000_000)).contains(&v.at_us)
            })
        {
            return Some("The gameplay camera was not verified".into());
        }
        if kind == Scene::RushHour {
            use pengvin_core::measurement::rush_hour::{DURATION, lasted};
            let seconds = DURATION as usize;
            if self.markers_us.as_slice() != [start, end]
                || !lasted(std::time::Duration::from_micros(end - start))
                || self.views.len() != seconds
                || reference.views.len() != seconds
            {
                return Some("The gameplay route is incomplete".into());
            }
            if let Some(reason) = self.rush_difference(reference, true) {
                return Some(reason);
            }
        }
        if matches!(kind, Scene::Capture | Scene::Visit) {
            let points = if kind == Scene::Capture {
                &s.shots
            } else {
                &s.points
            };
            if self.views.len() != points.len() || self.views.len() != reference.views.len() {
                return Some("A camera position is missing".into());
            }
            let mut target = None;
            for ((v, other), point) in self.views.iter().zip(&reference.views).zip(points) {
                target = point.position.or(target);
                if target.is_some_and(|p| distance(p, v.player) > 8.) {
                    return Some("The player did not reach the requested location".into());
                }
                if kind == Scene::Capture
                    && (distance(v.camera, other.camera) > 0.5
                        || distance(v.forward, other.forward) > 0.035)
                {
                    return Some("The camera moved between passes".into());
                }
            }
            if kind == Scene::Visit
                && (self.visits.len() != points.len()
                    || self.visits.iter().zip(points).any(|(v, p)| {
                        v.end_us.is_none_or(|end| {
                            end.saturating_sub(v.start_us) + 10_000 < u64::from(p.wait_ms) * 1000
                        })
                    }))
            {
                return Some("A route stop ended early".into());
            }
        } else {
            if self.views.len() < 10 {
                return Some(format!("Only {} of 10 required camera checks arrived", self.views.len()));
            }
            let mut previous = start;
            let margin = (end - start) / 5;
            for at in self.views.iter().map(|view| view.at_us).chain([end]) {
                if at.saturating_sub(previous) > margin {
                    return Some(format!(
                        "No camera checks from {:.1} s to {:.1} s of the route",
                        previous.saturating_sub(start) as f64 / 1e6,
                        at.saturating_sub(start) as f64 / 1e6,
                    ));
                }
                previous = at;
            }
            let first = &self.views[0];
            if !self.views.iter().any(|v| {
                distance(first.camera, v.camera) > 2. || distance(first.forward, v.forward) > 0.25
            }) {
                return Some("The camera stayed still during the route".into());
            }
        }
        None
    }
}

/// Whether a camera at `second` looks where the reference does, or is on its way there: in a quick turn, one PC is caught a
/// little earlier in it than another. Asked in both directions, so it does not matter which run is the reference.
fn looks_alike(forward: [f32; 3], second: usize, reference: &[View]) -> bool {
    const APART: f32 = 35.;
    const DETOUR: f32 = 10.;
    let angle = |a, b| dot(a, b).clamp(-1., 1.).acos().to_degrees();
    if angle(forward, reference[second].forward) <= APART {
        return true;
    }
    let (Some(before), Some(after)) = (second.checked_sub(1).and_then(|i| reference.get(i)), reference.get(second + 1)) else {
        return false;
    };
    let detour = angle(before.forward, forward) + angle(forward, after.forward) - angle(before.forward, after.forward);
    detour <= DETOUR
}

impl Execution {
    pub fn pass_issue(&self, exp: &Experiment, pass: usize) -> Option<String> {
        let m = self.measurements.get(pass)?;
        let s = &exp.settings;
        let config = exp.config(m.variant);
        if let Some(([w, h], [a, b])) = self.pass_mismatch(exp, pass) {
            return Some(format!("Requested {w}x{h} but recorded {a}x{b}"));
        }
        let first = self.traces.first()?;
        let base = &self.measurements[0];
        let reference = exp.config(base.variant);
        if m.settings.output.contains(&0)
            || (config.resolution == reference.resolution
                && m.settings.output != base.settings.output)
        {
            return Some("The display resolution was missing or changed between passes".into());
        }
        if m.settings.gpu != base.settings.gpu
            || m.settings.cpu != base.settings.cpu
            || m.settings.title != base.settings.title
            || m.settings.route != base.settings.route
            || (s.mesa.is_none() && m.settings.driver != base.settings.driver)
        {
            return Some("The device, driver or route changed between passes".into());
        }
        for t in self.pass_traces(s, pass) {
            if t.end == End::IncompleteEvidence && t.route_completed {
                return Some(self.failure_message().unwrap_or("The route finished with incomplete data").into());
            }
            if t.end != End::Completed || (s.native() && !t.route_completed) {
                return Some("The route did not finish".into());
            }
            if !t.output_changes.is_empty()
                || t.observed
                    .as_ref()
                    .is_some_and(|o| s.native() && o.output != m.settings.output)
            {
                return Some("The resolution changed during the route".into());
            }
            if !t.diagnostic && s.configuration {
                if let Some(reason) = config.mismatch(&t.readings.configuration) {
                    return Some(reason);
                }
                if config == reference {
                    let expected = &first.readings.configuration;
                    let actual = &t.readings.configuration;
                    if let Some((key, _)) = expected.iter().find(|(k, v)| actual.get(*k).is_some_and(|now| now != *v)) {
                        return Some(format!("The applied {key} changed between identical setups"));
                    }
                }
            }
            if s.native() {
                if t.markers_us.first().copied() != t.start_us
                    || t.measured().is_none_or(|(a, b)| b <= a)
                {
                    return Some("The measured route is missing its start or end".into());
                }
                if !t.diagnostic && s.collect.contains(&Collector::Frames) {
                    if t.lost != 0 {
                        return Some(format!("The route finished with {} missing frame samples", t.lost));
                    }
                    if m.intervals_ns.is_empty() {
                        return Some("The route finished without frame times".into());
                    }
                    let expected = t.frames_us.len().saturating_sub(1) + t.sampled_us.len();
                    if expected != m.intervals_ns.len() {
                        return Some(format!("The route finished with {} frame times for {expected} intervals", m.intervals_ns.len()));
                    }
                }
                if !t.diagnostic
                    && let Some((index, draw)) = s.draw_metric()
                    && draw.value(&t.readings, index, t.measured()).is_none_or(|ms| ms <= 0.)
                {
                    let path = match config.parameters.get("pixel.native") {
                        Some(1) => "native ",
                        Some(0) => "translated ",
                        _ => "",
                    };
                    return Some(format!("No GPU timings for the selected {path}pixel shader"));
                }
                if !t.diagnostic && s.timed() && t.coverage().is_none_or(|bins| bins == 0) {
                    return Some("No GPU samples were recorded for the selected shaders".into());
                }
                if let Some(o) = &t.observed {
                    if config
                        .upscaler
                        .as_deref()
                        .is_some_and(|name| !technology(name, &o.upscaler))
                    {
                        return Some("The requested upscaler was not active".into());
                    }
                    if !technology(config.fg.as_deref().unwrap_or("off"), &o.fg) {
                        return Some("Frame generation differed from the request".into());
                    }
                } else {
                    return Some("The title did not report its display settings".into());
                }
                if (exp.min_protocol >= VERIFIED
                    || s.scenario == Scenario::Visual
                    || !t.views.is_empty())
                    && let Some(reason) = t.camera_issue(s, first)
                {
                    return Some(reason);
                }
            }
            let phase = if t.diagnostic { Phase::Diagnostic } else { Phase::Run };
            if t.readings.rows.is_empty()
                && !t.readings.full.iter().any(|r| r.samples > 0)
                && let Some(metric) = s.names(phase).next()
            {
                return Some(format!("No samples for {} or any other requested metric", metric.name));
            }
            if !t.diagnostic
                && s.scenario == Scenario::Visual
                && (t.pictures.is_empty()
                    || t.pictures.len() != s.shots.len()
                    || t.pictures
                        .iter()
                        .any(|p| p.rgb.is_none() || p.source != m.settings.output))
            {
                return Some("A capture was missing or had the wrong resolution".into());
            }
        }
        None
    }

    pub fn quality_issue(&self, exp: &Experiment) -> Option<String> {
        (self.outcome == Outcome::Completed).then(|| self.issue(exp)).flatten()
    }

    pub fn issue(&self, exp: &Experiment) -> Option<String> {
        if self.preparations.iter().any(|p| p.failed > 0 || !p.ready) {
            return Some("Shader preparation was incomplete".into());
        }
        if !exp.settings.launches_title() && exp.settings.configuration {
            for p in &self.preparations {
                if let Some(reason) = exp.config(p.variant).mismatch(&p.readings.configuration) {
                    return Some(reason);
                }
            }
        }
        if let Some(reason) = (0..self.measurements.len()).find_map(|pass| self.pass_issue(exp, pass)) {
            return Some(reason);
        }
        if matches!(exp.settings.scenario, Scenario::Spin | Scenario::Aiming | Scenario::Stability) {
            let passes = self.traces.iter().filter(|trace| !trace.diagnostic).collect::<Vec<_>>();
            for (index, trace) in passes.iter().enumerate() {
                for (prior, other) in passes[..index].iter().enumerate() {
                    if trace.views.len() != other.views.len() {
                        return Some("Camera checks differed between passes".into());
                    }
                    for (point, (a, b)) in trace.views.iter().zip(&other.views).enumerate() {
                        if trace.end_us.is_some_and(|end| a.at_us > end)
                            || other.end_us.is_some_and(|end| b.at_us > end)
                        {
                            continue;
                        }
                        if dot(a.forward, b.forward) < 0. {
                            return Some(format!(
                                "Camera directions differed by more than 90° at point {} in passes {} and {}",
                                point + 1, prior + 1, index + 1
                            ));
                        }
                    }
                }
            }
        }
        None
    }
}
