use crate::model::{Experiment, Passes, Record, median};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Default, clap::ValueEnum, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    #[default]
    Fps,
    Low1,
    P99,
    Vram,
    Ram,
    Startup,
    Preparation,
}
impl Metric {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Fps => "fps",
            Self::Low1 => "low1",
            Self::P99 => "p99",
            Self::Vram => "vram",
            Self::Ram => "ram",
            Self::Startup => "startup",
            Self::Preparation => "preparation",
        }
    }
    fn higher(self) -> bool {
        matches!(self, Self::Fps | Self::Low1)
    }
}

impl Record {
    pub(crate) fn image_match(&self) -> Option<bool> {
        let mut passes = self.execution.traces.iter().filter(|t| !t.diagnostic);
        let first = passes.next()?;
        if first.pictures.is_empty() || first.pictures.iter().any(|p| p.rgb.is_none()) {
            return None;
        }
        let mut same = None;
        for other in passes {
            if other.pictures.len() != first.pictures.len()
                || other.pictures.iter().any(|p| p.rgb.is_none())
            {
                return None;
            }
            if !first
                .pictures
                .iter()
                .zip(&other.pictures)
                .all(|(a, b)| a.source == b.source && a.area == b.area && a.rgb == b.rgb)
            {
                return Some(false);
            }
            same = Some(true);
        }
        same
    }
    pub(crate) fn observation(&self) -> Value {
        let exp = &self.lease.offer.experiment;
        json!({"revision":exp.revision(),"quality_issue":self.execution.quality_issue(exp),"output_mismatch":self.execution.output_mismatch(exp),"metrics":self.execution.metrics(exp,Passes::Study),"image_match":self.image_match(),"at":self.at,"architecture":self.hardware.architecture,"driver":self.hardware.driver,"vram_gib":self.hardware.vram.div_ceil(1<<30),"outcome":self.execution.outcome,"incident":self.execution.incident(),"measured_ms":self.execution.measured_ms(),"active_seconds":self.active_seconds,"crash_variant":self.execution.crash_variant(),"stopped":self.execution.stopped})
    }
}

#[derive(Clone, Copy)]
struct Pair {
    change: f64,
    first: Option<f64>,
    last: Option<f64>,
    drift: Option<f64>,
    cache: &'static str,
}
fn delta(a: f64, b: f64) -> Option<f64> {
    if a <= 0. || b <= 0. {
        return None;
    }
    let p = (b / a - 1.) * 100.;
    p.is_finite().then_some(p)
}
fn paired(row: &Value, metric: Metric, order: &[usize]) -> Option<Pair> {
    let metrics = row["metrics"].as_array()?;
    let find = |v| metrics.iter().find(|m| m["variant"].as_u64() == Some(v));
    let (a, b) = (find(0)?, find(1)?);
    let change = delta(a[metric.key()].as_f64()?, b[metric.key()].as_f64()?)?;
    let mut point = Pair {
        change,
        first: None,
        last: None,
        drift: None,
        cache: match (a["reused"].as_u64(), b["reused"].as_u64()) {
            (Some(0), Some(0)) => "neither_reused",
            (Some(0), Some(_)) => "candidate_only",
            (Some(_), Some(0)) => "baseline_only",
            (Some(_), Some(_)) => "both_reused",
            _ => "unknown",
        },
    };
    let key = match metric {
        Metric::Fps => "fps_values",
        Metric::Startup => "startup_values",
        Metric::Preparation => "preparation_values",
        Metric::Low1 => "low1_values",
        Metric::P99 => "p99_values",
        Metric::Ram => "ram_values",
        Metric::Vram => "vram_values",
    };
    if matches!(order, [1, 0, 0, 1] | [0, 1, 1, 0]) {
        let (Some(a0), Some(b0), Some(a1), Some(b1)) = (
            a[key][0].as_f64(),
            b[key][0].as_f64(),
            a[key][1].as_f64(),
            b[key][1].as_f64(),
        ) else {
            return Some(point);
        };
        let (x, y) = (delta(a0, b0), delta(a1, b1));
        (point.first, point.last) = if order[0] == 1 { (x, y) } else { (y, x) };
        point.drift = delta(a0, a1).zip(delta(b0, b1)).map(|(x, y)| (x + y) / 2.);
    }
    Some(point)
}

fn interval(sorted: &[f64], alpha: f64) -> Option<[f64; 2]> {
    let n = sorted.len();
    if n == 0 || n > 500 {
        return None;
    }
    let mut mass = 0.5f64.powi(n as i32);
    let mut tail = 0.;
    let mut bounds = None;
    for i in 0..n.div_ceil(2) {
        tail += mass;
        if tail > alpha / 2. {
            break;
        }
        bounds = Some([sorted[i], sorted[n - 1 - i]]);
        mass *= (n - i) as f64 / (i + 1) as f64;
    }
    bounds
}

#[derive(Serialize)]
pub struct Estimate {
    pub pcs: usize,
    pub change_pct: Option<f64>,
    pub ci95_pct: Option<[f64; 2]>,
    pub candidate_first_pct: Option<f64>,
    pub candidate_last_pct: Option<f64>,
    pub repeat_drift_pct: Option<f64>,
    pub order_sensitive: bool,
    pub verdict: &'static str,
    pub next_pcs: usize,
    pub evaluated_at: Option<usize>,
}

fn estimate(points: &[Pair], metric: Metric, margin: f64, cap: usize) -> Estimate {
    let n = points.len();
    let mut values = points.iter().map(|p| p.change).collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    let center = median(values.iter().copied());
    let first = median(points.iter().filter_map(|p| p.first));
    let last = median(points.iter().filter_map(|p| p.last));
    let drift = median(points.iter().filter_map(|p| p.drift));
    let sensitive = first.zip(last).is_some_and(|(a, b)| {
        (a - b).abs() > margin
            && (a.signum() != b.signum() || (a.abs() <= margin) != (b.abs() <= margin))
    });
    let mut looks = vec![cap];
    let mut i = 8;
    while i < cap {
        looks.push(i);
        i *= 2;
    }
    looks.sort_unstable();
    let classify = |values: &[f64]| {
        let Some([low, high]) = interval(values, 0.05 / looks.len() as f64) else {
            return "inconclusive";
        };
        let (low, high) = if metric.higher() {
            (low, high)
        } else {
            (-high, -low)
        };
        if low > margin {
            "improvement"
        } else if high < -margin {
            "regression"
        } else if low >= -margin && high <= margin {
            "equivalent"
        } else {
            "inconclusive"
        }
    };
    let look = looks.iter().copied().rev().find(|&x| x <= n);
    let verdict = if sensitive {
        "order_sensitive"
    } else if let Some(look) = look {
        let mut prefix = points[..look].iter().map(|p| p.change).collect::<Vec<_>>();
        prefix.sort_by(f64::total_cmp);
        let result = classify(&prefix);
        if result == classify(&values) {
            result
        } else {
            "inconclusive"
        }
    } else {
        "inconclusive"
    };
    let next_pcs = if matches!(verdict, "order_sensitive" | "inconclusive") {
        looks.into_iter().find(|v| *v > n).unwrap_or(n) - n
    } else {
        0
    };
    Estimate {
        pcs: n,
        change_pct: center,
        ci95_pct: interval(&values, 0.05),
        candidate_first_pct: first,
        candidate_last_pct: last,
        repeat_drift_pct: drift,
        order_sensitive: sensitive,
        verdict,
        next_pcs,
        evaluated_at: look,
    }
}

pub fn paired_summary(pairs: &[(f64, f64)]) -> Option<(f64, Option<[f64; 2]>)> {
    let mut values: Vec<_> = pairs.iter().filter_map(|&(a, b)| delta(a, b)).collect();
    values.sort_by(f64::total_cmp);
    Some((median(values.iter().copied())?, interval(&values, 0.05)))
}

#[derive(Serialize)]
pub struct Report {
    pub metric: Metric,
    pub margin_pct: f64,
    pub overall: Estimate,
    pub groups: BTreeMap<String, BTreeMap<String, Estimate>>,
    pub failed: usize,
    pub gpu_faults: usize,
    pub excluded: usize,
    pub measured_seconds: u64,
    pub active_seconds: Option<u64>,
    pub images_equal: Option<bool>,
    pub next: &'static str,
}

pub fn analyze(exp: &Experiment, rows: &[Value], metric: Metric, margin: f64) -> Result<Report> {
    ensure!(
        margin.is_finite() && margin > 0. && margin < 100.,
        "Use a percentage between 0 and 100"
    );
    ensure!(
        exp.plan.variants.len() == 2,
        "Select an experiment with two variants"
    );
    let revision = exp.revision();
    let cap = exp.sample.machines as usize;
    let mut used = BTreeSet::new();
    let mut points = Vec::new();
    let mut cohorts = BTreeMap::<String, BTreeMap<String, Vec<Pair>>>::new();
    let (mut failed, mut faults, mut excluded, mut measured) = (0, 0, 0, 0u64);
    let mut images = None;
    let mut active_seconds = Some(0u64);
    for row in rows {
        if row["revision"] != revision {
            excluded += 1;
            continue;
        }
        active_seconds = active_seconds
            .zip(row["active_seconds"].as_u64().filter(|&s| s <= 345600))
            .and_then(|(total, elapsed)| total.checked_add(elapsed));
        measured = measured.saturating_add(row["measured_ms"].as_u64().unwrap_or_default());
        if row["outcome"] == "failed" {
            failed += 1;
            faults += usize::from(
                row["incident"]["gpu"] == true || row["stopped"]["end"] == "device_lost",
            );
            continue;
        }
        if row["outcome"] != "completed"
            || row["supplemental"] == true
            || !row["quality_issue"].is_null()
            || !row["output_mismatch"].is_null() && row["output_mismatch"] != false
        {
            excluded += 1;
            continue;
        }
        let Some(machine) = row["participant"].as_str().filter(|s| !s.is_empty()) else {
            excluded += 1;
            continue;
        };
        if used.contains(machine) {
            excluded += 1;
            continue;
        }
        if let Some(equal) = row["image_match"].as_bool() {
            images = Some(images.unwrap_or(true) && equal);
        }
        let Some(p) = paired(row, metric, &exp.plan.order) else {
            excluded += 1;
            continue;
        };
        used.insert(machine);
        points.push(p);
        cohorts
            .entry("shader_cache".into())
            .or_default()
            .entry(p.cache.into())
            .or_default()
            .push(p);
        for key in ["architecture", "driver", "vram_gib"] {
            let value = match &row[key] {
                Value::String(s) if !s.is_empty() => s.chars().take(100).collect(),
                Value::Number(v) => v.to_string(),
                _ => continue,
            };
            cohorts
                .entry(key.into())
                .or_default()
                .entry(value)
                .or_default()
                .push(p);
        }
    }
    let groups = cohorts
        .into_iter()
        .map(|(k, g)| {
            (
                k,
                g.into_iter()
                    .map(|(name, pts)| (name, estimate(&pts, metric, margin, pts.len())))
                    .collect(),
            )
        })
        .collect::<BTreeMap<String, BTreeMap<String, Estimate>>>();
    let overall = estimate(&points, metric, margin, cap);
    let next = if faults > 0 {
        "review_gpu_fault"
    } else if images == Some(false) {
        "review_images"
    } else if overall.next_pcs == 0
        && groups
            .values()
            .flat_map(|g| g.values())
            .any(|g| g.verdict == "regression")
    {
        "isolate_hardware"
    } else if overall.next_pcs > 0 {
        "collect"
    } else if overall.order_sensitive {
        "reverse_order"
    } else if overall.verdict == "inconclusive" {
        "review_uncertainty"
    } else {
        "stop"
    };
    Ok(Report {
        metric,
        margin_pct: margin,
        overall,
        groups,
        failed,
        gpu_faults: faults,
        excluded,
        measured_seconds: measured / 1000,
        active_seconds,
        images_equal: images,
        next,
    })
}
