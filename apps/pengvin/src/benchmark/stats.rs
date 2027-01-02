//! Frame statistics over the measured flight, as the contract defines them.

use std::collections::BTreeMap;

use pengvin_core::bench_stats::{self, FrameSample, Summary};
use serde::Serialize;

use super::{
    EventKind, Evidence, GpuTimingStatus, MonotonicNs, PresentId, PresentOutcome, PresentTiming,
    PresentWork, Segment, ShownStatistics, Statistics,
};

/// The longest intervals a report names beside the summary.
const WORST_FRAMES: usize = 10;

pub(crate) use bench_stats::SegmentWindow as Window;

fn boundaries(evidence: &Evidence) -> impl Iterator<Item = bench_stats::SegmentBoundary> {
    evidence.events.iter().filter_map(|event| {
        let (segment, started) = match event.kind {
            EventKind::SegmentStarted { segment } => (segment, true),
            EventKind::SegmentEnded { segment } => (segment, false),
            _ => return None,
        };
        Some(bench_stats::SegmentBoundary { segment, started, at_ns: event.at_ns.0 })
    })
}

pub(crate) fn measured_window(evidence: &Evidence) -> Option<Window> {
    segment_window(evidence, Segment::Measured)
}

fn segment_window(evidence: &Evidence, wanted: Segment) -> Option<Window> {
    bench_stats::segment_window(boundaries(evidence), wanted)
}

/// Intervals between adjacent accepted presents with adjacent IDs, both timestamps in `window`.
pub(crate) fn intervals(evidence: &Evidence, window: Window) -> Vec<u64> {
    frames(evidence, window)
        .map(|(frame, _)| frame.interval_ns)
        .collect()
}

/// The frame intervals of `window`. In a VIrage track's measured window only those within one
/// finished pass count: not the loading between passes, and none spanning two.
fn frames(
    evidence: &Evidence,
    window: Window,
) -> impl Iterator<Item = (Frame, FrameSample)> {
    let passes = counted_passes(evidence, window);
    window_frames(evidence, window).filter(move |(frame, _)| {
        passes.as_ref().is_none_or(|passes| {
            let (start, end) = (frame.at_ns.0.saturating_sub(frame.interval_ns), frame.at_ns.0);
            passes.iter().any(|&(from, to)| start >= from && end < to)
        })
    })
}

/// The finished passes a track's measured window is made of; `None` for every other window.
fn counted_passes(evidence: &Evidence, window: Window) -> Option<Vec<(u64, u64)>> {
    let marks = pass_marks(evidence);
    (window.segment == Segment::Measured && !marks.is_empty()).then(|| {
        marks.values().filter_map(|m| Some((m[0]?, m[4]?))).collect()
    })
}

/// When each pass of a track reached its five marks.
fn pass_marks(evidence: &Evidence) -> BTreeMap<u32, [Option<u64>; 5]> {
    let mut passes = BTreeMap::<u32, [Option<u64>; 5]>::new();
    for event in &evidence.events {
        if let EventKind::Scenario { scenario } = event.kind
            && let Some(mark) = scenario.kind.mark()
        {
            passes.entry(scenario.pass).or_default()[mark] = Some(event.at_ns.0);
        }
    }
    passes
}

const PHASES: [&str; 4] = ["flight", "quarter", "half", "three_quarters"];

/// A pass's flight, and its quarters reached: `(begin, end)`, the unfinished one open.
fn pass_windows(marks: [Option<u64>; 5]) -> Option<((u64, u64), Vec<(&'static str, u64, u64)>)> {
    let begin = marks[0]?;
    let phases = (0..4)
        .filter_map(|i| Some((PHASES[i], marks[i]?, marks[i + 1].unwrap_or(u64::MAX))))
        .collect();
    Some(((begin, marks[4].unwrap_or(u64::MAX)), phases))
}

/// A row of VIrage's `frames.csv`: a present call inside a flight.
pub(super) struct FrameRow {
    pub elapsed_ns: u64,
    pub at_ns: u64,
    pub interval_ns: Option<u64>,
    pub pass: u32,
    pub phase: &'static str,
}

/// `calls` are the present calls' times, sorted.
pub(super) fn frame_rows(evidence: &Evidence, calls: &[u64]) -> Vec<FrameRow> {
    let windows: Vec<_> = pass_marks(evidence)
        .into_iter()
        .filter_map(|(pass, marks)| Some((pass, pass_windows(marks)?.1)))
        .collect();
    let origin = windows.first().and_then(|w| w.1.first()).map_or(0, |phase| phase.1);
    let mut previous = None;
    calls
        .iter()
        .filter_map(|&at_ns| {
            let found = windows.iter().find_map(|(pass, phases)| {
                phases.iter().find(|p| p.1 <= at_ns && at_ns < p.2).map(|p| (*pass, p.0))
            });
            let Some((pass, phase)) = found else {
                previous = None;
                return None;
            };
            let interval_ns = previous
                .filter(|&(last, of)| of == pass && at_ns > last)
                .map(|(last, _)| at_ns - last);
            previous = Some((at_ns, pass));
            Some(FrameRow { elapsed_ns: at_ns - origin, at_ns, interval_ns, pass, phase })
        })
        .collect()
}

/// A track's run as VIrage's `run.json` states it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct TrackStatistics {
    pub status: PassStatus,
    pub failure: Option<TrackFailure>,
    pub frame_source: &'static str,
    /// Intervals between entries of the host's present call, every call counted: VIrage's series.
    pub virage: Option<Series>,
    /// Intervals between accepted presents, when the call returned: PengVIn's own series.
    pub pengvin_host_accept: Series,
}

pub(crate) const FRAME_SOURCE: &str =
    "vkQueuePresentKHR entry; VIrage stamps DXGI Present entry, and this path has no DXGI";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PassStatus {
    Complete,
    Contaminated,
    Failed,
    Cancelled,
    NotRun,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct TrackFailure {
    pub code: String,
    pub event: Option<&'static str>,
    pub pass: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Series {
    pub passes: Vec<TrackPass>,
    /// The intervals of all passes together.
    pub summary: Option<IntervalSummary>,
    /// Each pass counting the same, once every pass is finished.
    pub fps_mean_of_passes: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct TrackPass {
    pub index: u32,
    pub status: PassStatus,
    pub summary: Option<IntervalSummary>,
    /// The four quarters of the flight.
    pub phases: Vec<Phase>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Phase {
    pub name: &'static str,
    pub summary: Option<IntervalSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct IntervalSummary {
    pub samples: u64,
    pub fps_mean: f64,
    pub frametime_p50_ms: f64,
    pub frametime_p95_ms: f64,
    pub frametime_p99_ms: f64,
}

impl IntervalSummary {
    fn new(mut intervals: Vec<u64>) -> Option<Self> {
        if intervals.is_empty() {
            return None;
        }
        intervals.sort_unstable();
        let ms = |ns: u64| ns as f64 / 1e6;
        let samples = intervals.len() as u64;
        Some(Self {
            samples,
            fps_mean: samples as f64 * 1e9 / intervals.iter().sum::<u64>() as f64,
            frametime_p50_ms: ms(nearest_rank(&intervals, 50)),
            frametime_p95_ms: ms(nearest_rank(&intervals, 95)),
            frametime_p99_ms: ms(nearest_rank(&intervals, 99)),
        })
    }
}

impl Series {
    fn new(
        marks: &BTreeMap<u32, [Option<u64>; 5]>,
        statuses: &[PassStatus],
        intervals: impl Fn(u64, u64) -> Vec<u64>,
    ) -> Self {
        let mut all = Vec::new();
        let passes: Vec<TrackPass> = (1..)
            .zip(statuses)
            .map(|(index, &status)| {
                let windows = marks.get(&index).copied().and_then(pass_windows);
                let (flight, phases) = windows.map_or((Vec::new(), Vec::new()), |((from, to), phases)| {
                    let phases = phases.iter().map(|&(name, from, to)| Phase {
                        name,
                        summary: IntervalSummary::new(intervals(from, to)),
                    });
                    (intervals(from, to), phases.collect())
                });
                all.extend_from_slice(&flight);
                TrackPass { index, status, summary: IntervalSummary::new(flight), phases }
            })
            .collect();
        let fps_mean_of_passes = passes
            .iter()
            .map(|pass| {
                let finished = matches!(pass.status, PassStatus::Complete | PassStatus::Contaminated);
                pass.summary.as_ref().filter(|_| finished).map(|s| s.fps_mean)
            })
            .sum::<Option<f64>>()
            .map(|total| total / passes.len().max(1) as f64);
        Self { passes, summary: IntervalSummary::new(all), fps_mean_of_passes }
    }
}

pub(crate) fn track(evidence: &Evidence) -> Option<TrackStatistics> {
    let run = evidence.track.as_ref()?;
    let marks = pass_marks(evidence);
    let mut error = None;
    let mut started = std::collections::BTreeSet::new();
    let mut calls = Vec::new();
    for event in &evidence.events {
        match event.kind {
            EventKind::Scenario { scenario } => {
                started.insert(scenario.pass);
                if let Some(why) = scenario.error {
                    error = Some((why, scenario.pass));
                }
            }
            EventKind::Present { timing, .. } => calls.extend(timing.host_present_call_ns),
            _ => {}
        }
    }
    calls.sort_unstable();
    let failure = match (error, &run.host_failure) {
        (Some((why, pass)), _) => Some(TrackFailure {
            code: why.failure_code().to_owned(),
            event: Some(why.name()),
            pass: (pass > 0).then_some(pass),
        }),
        (None, Some(code)) => Some(TrackFailure { code: code.clone(), event: None, pass: None }),
        (None, None) => None,
    };
    let cancelled = failure.as_ref().is_some_and(|f| f.code == "cancelled");
    let statuses: Vec<PassStatus> = (1..)
        .take(run.passes.len())
        .map(|index| match marks.get(&index) {
            Some(m) if m.iter().all(Option::is_some) => {
                let (from, to) = (m[0].unwrap_or_default(), m[4].unwrap_or_default());
                let disturbed = run.load.iter().any(|s| s.overloaded && (from..to).contains(&s.at_ns));
                if disturbed { PassStatus::Contaminated } else { PassStatus::Complete }
            }
            _ if !started.contains(&index) => PassStatus::NotRun,
            _ if cancelled => PassStatus::Cancelled,
            _ => PassStatus::Failed,
        })
        .collect();
    let virage = (!calls.is_empty()).then(|| {
        Series::new(&marks, &statuses, |from, to| {
            let inside = &calls[calls.partition_point(|&at| at < from)..calls.partition_point(|&at| at < to)];
            inside.windows(2).map(|w| w[1] - w[0]).filter(|&ns| ns > 0).collect()
        })
    });
    let pengvin_host_accept = Series::new(&marks, &statuses, |start_ns, end_ns| {
        let window = Window { segment: Segment::Measured, start_ns, end_ns };
        window_frames(evidence, window).map(|(frame, _)| frame.interval_ns).collect()
    });
    let finished = statuses.iter().all(|s| matches!(s, PassStatus::Complete | PassStatus::Contaminated));
    // VIrage: a finished run without an interval in every quarter has no frame data.
    let no_data = virage.as_ref().is_none_or(|series| {
        series.passes.iter().any(|p| p.phases.len() < 4 || p.phases.iter().any(|p| p.summary.is_none()))
    });
    let failure = failure.or_else(|| {
        let code = if !finished { "internal" } else if no_data { "frame_data" } else { return None };
        Some(TrackFailure { code: code.to_owned(), event: None, pass: None })
    });
    let status = match &failure {
        Some(f) if f.code == "cancelled" => PassStatus::Cancelled,
        Some(_) => PassStatus::Failed,
        None if statuses.contains(&PassStatus::Contaminated) => PassStatus::Contaminated,
        None => PassStatus::Complete,
    };
    Some(TrackStatistics { status, failure, frame_source: FRAME_SOURCE, virage, pengvin_host_accept })
}

impl TrackStatistics {
    /// `record.py`'s exit code for this outcome.
    pub(crate) fn exit_code(&self) -> u8 {
        match self.status {
            PassStatus::Complete => return 0,
            PassStatus::Contaminated => return 3,
            PassStatus::Cancelled => return 4,
            PassStatus::Failed | PassStatus::NotRun => {}
        }
        match self.failure.as_ref().map_or("internal", |f| f.code.as_str()) {
            "scenario_error" => 10,
            "startup_timeout" => 11,
            "scenario_timeout" => 12,
            "game_exited" => 13,
            "frames_stalled" => 14,
            "host_busy" => 16,
            "scenario_mismatch" => 17,
            "frame_data" => 18,
            "tooling" => 19,
            "hook_not_loaded" => 20,
            _ => 1,
        }
    }
}

fn window_frames(
    evidence: &Evidence,
    window: Window,
) -> impl Iterator<Item = (Frame, FrameSample)> {
    let presents = evidence.events.iter().filter_map(|event| {
        let EventKind::Present {
            present_id,
            outcome,
            work,
            timing,
        } = event.kind
        else {
            return None;
        };
        Some((
            bench_stats::Present {
                id: present_id.0,
                at_ns: event.at_ns.0,
                accepted: outcome == PresentOutcome::Accepted,
            },
            (work, timing),
        ))
    });
    bench_stats::frame_intervals(presents, window).map(|(interval, (work, timing))| {
        let frame = Frame {
            present_id: PresentId(interval.present_id),
            at_ns: MonotonicNs(interval.at_ns),
            interval_ns: interval.frame_ns,
            work,
        };
        (frame, interval.sample(timing, work))
    })
}

pub(crate) fn measured(evidence: &Evidence) -> Option<Statistics> {
    let window = measured_window(evidence)?;
    segment_summary(evidence, window).statistics
}

/// One segment's frame times, for reports and diagnosis beyond the published summary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct SegmentSummary {
    pub segment: Segment,
    pub statistics: Option<Statistics>,
    pub stutter_count: Option<u64>,
    pub present_attempts: u64,
    pub work_samples: u64,
    pub observed_work: Option<PresentWork>,
    pub worst_frames: Vec<Frame>,
    pub timing: Timing,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Timing {
    sim_to_present_ns: Durations,
    cpu_busy_ns: Durations,
    gpu_busy_ns: Durations,
    gpu_span_ns: Durations,
    gfx_busy_ns: Durations,
    composition_gpu_span_ns: Durations,
    gpu_incomplete_windows: u64,
    gpu_missing_queries: u64,
    gpu_no_common_domain: u64,
    title_queries_lost: u64,
    composition_queries_lost: u64,
}

impl Timing {
    fn record(&mut self, timing: PresentTiming) {
        self.sim_to_present_ns.record(timing.sim_to_present_ns);
        self.cpu_busy_ns.record(timing.cpu_busy_ns);
        self.gpu_busy_ns.record(timing.gpu_busy_ns);
        self.gpu_span_ns.record(timing.gpu_span_ns);
        self.gfx_busy_ns.record(timing.gfx_busy_ns);
        self.composition_gpu_span_ns.record(timing.composition_gpu_span_ns);
        self.title_queries_lost = self.title_queries_lost.saturating_add(timing.title_queries_lost);
        match timing.gpu_status {
            GpuTimingStatus::Measured => {}
            GpuTimingStatus::IncompleteWindow => self.gpu_incomplete_windows += 1,
            GpuTimingStatus::MissingQuery => self.gpu_missing_queries += 1,
            GpuTimingStatus::NoCommonDomain => self.gpu_no_common_domain += 1,
        }
        self.composition_queries_lost += u64::from(timing.composition_query_lost);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Durations {
    count: u64,
    min: u64,
    sum: u128,
    max: u64,
}

impl Durations {
    fn record(&mut self, value: Option<u64>) {
        if let Some(value) = value {
            self.min = if self.count == 0 { value } else { self.min.min(value) };
            self.max = self.max.max(value);
            self.count += 1;
            self.sum += u128::from(value);
        }
    }
}

impl Serialize for Durations {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Shown {
            count: u64,
            min: u64,
            avg: f64,
            max: u64,
        }
        (self.count > 0)
            .then(|| Shown {
                count: self.count,
                min: self.min,
                avg: self.sum as f64 / self.count as f64,
                max: self.max,
            })
            .serialize(serializer)
    }
}

pub(super) fn nearest_rank(sorted: &[u64], percent: usize) -> u64 {
    sorted[(sorted.len() * percent).div_ceil(100).saturating_sub(1)]
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Frame {
    pub present_id: PresentId,
    pub at_ns: MonotonicNs,
    pub interval_ns: u64,
    pub work: Option<PresentWork>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Diagnosis {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rush_hour: Option<pengvin_core::measurement::rush_hour::Breakdown>,
    pub segments: Vec<SegmentSummary>,
    pub reported_lost_events: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<TrackStatistics>,
}

pub(crate) fn diagnose(evidence: &Evidence) -> Diagnosis {
    Diagnosis {
        track: track(evidence),
        rush_hour: rush_hour(evidence),
        segments: per_segment(evidence),
        reported_lost_events: evidence
            .events
            .iter()
            .rev()
            .find_map(|event| match event.kind {
                EventKind::Flush { lost_events, .. } => Some(lost_events),
                _ => None,
            }),
    }
}

fn rush_hour(evidence: &Evidence) -> Option<pengvin_core::measurement::rush_hour::Breakdown> {
    if evidence.route_hash.as_ref()?.0
        != pengvin_runtime::script_hook::builtin_benchmark_route_hash()
    {
        return None;
    }
    let window = measured_window(evidence)?;
    let samples = frames(evidence, window).map(|(_, sample)| sample).collect::<Vec<_>>();
    Some(pengvin_core::measurement::rush_hour::breakdown(&samples, window, peaks(evidence, window).vram))
}

fn per_segment(evidence: &Evidence) -> Vec<SegmentSummary> {
    Segment::ALL.into_iter()
        .filter_map(|segment| segment_window(evidence, segment))
        .map(|window| segment_summary(evidence, window))
        .collect()
}

fn segment_summary(evidence: &Evidence, window: Window) -> SegmentSummary {
    let segment = window.segment;
    let (mut frames, samples): (Vec<_>, Vec<_>) = frames(evidence, window).unzip();
    frames.sort_unstable_by_key(|frame| {
        (frame.interval_ns, std::cmp::Reverse(frame.present_id.0))
    });
    let peaks = peaks(evidence, window);
    let stats = bench_stats::segment_stats(&samples, segment);
    let stutter_count = stats.as_ref().map(|stats| stats.hitches.len() as u64);
    let statistics = stats.map(|stats| statistics(stats.summary, peaks));
    let mut present_attempts = 0;
    let mut work_samples = 0;
    let mut observed_work = PresentWork {
        draws: 0,
        urgent_compiles: 0,
        urgent_links: 0,
        hold_ns: 0,
    };
    let mut timing = Timing::default();
    let passes = counted_passes(evidence, window);
    let counted = |at: u64| passes.as_ref().is_none_or(|p| p.iter().any(|&(from, to)| from <= at && at < to));
    for event in &evidence.events {
        if let EventKind::Present {
            outcome,
            work,
            timing: sample,
            ..
        } = event.kind
            && window.contains(event.at_ns.0)
            && counted(event.at_ns.0)
        {
            present_attempts += 1;
            if outcome == PresentOutcome::Accepted {
                timing.record(sample);
            }
            if let Some(work) = work {
                work_samples += 1;
                observed_work.draws = observed_work.draws.saturating_add(work.draws);
                observed_work.urgent_compiles = observed_work
                    .urgent_compiles
                    .saturating_add(work.urgent_compiles);
                observed_work.urgent_links =
                    observed_work.urgent_links.saturating_add(work.urgent_links);
                observed_work.hold_ns = observed_work.hold_ns.saturating_add(work.hold_ns);
            }
        }
    }
    SegmentSummary {
        segment,
        statistics,
        stutter_count,
        present_attempts,
        work_samples,
        observed_work: (work_samples > 0).then_some(observed_work),
        worst_frames: frames
            .into_iter()
            .rev()
            .take(WORST_FRAMES)
            .collect(),
        timing,
    }
}

#[derive(Default)]
struct Peaks {
    ram: Option<u64>,
    vram: Option<u64>,
    vram_estimated: bool,
}

fn peaks(evidence: &Evidence, window: Window) -> Peaks {
    let mut peaks = Peaks::default();
    let passes = counted_passes(evidence, window);
    for event in &evidence.events {
        if let EventKind::Resources {
            ram_bytes,
            vram_bytes,
            vram_estimated,
            ..
        } = event.kind
            && window.contains(event.at_ns.0)
            && passes.as_ref().is_none_or(|p| p.iter().any(|&(from, to)| from <= event.at_ns.0 && event.at_ns.0 < to))
        {
            peaks.ram = peaks.ram.max(ram_bytes);
            peaks.vram = peaks.vram.max(vram_bytes);
            peaks.vram_estimated |= vram_estimated;
        }
    }
    peaks
}

fn statistics(summary: Summary, peaks: Peaks) -> Statistics {
    Statistics {
        interval_count: summary.interval_count,
        mean_fps: summary.mean_fps,
        low_1_percent_fps: summary.low_1_percent_fps,
        low_0_1_percent_fps: summary.low_0_1_percent_fps,
        median_frame_ms: summary.median_frame_ms,
        p99_frame_ms: summary.p99_frame_ms,
        p999_frame_ms: summary.p999_frame_ms,
        max_frame_ms: summary.max_frame_ms,
        sampled_peak_ram_bytes: peaks.ram,
        sampled_peak_vram_bytes: peaks.vram,
        sampled_peak_vram_estimated: peaks.vram_estimated,
    }
}

/// Summarizes presented/paced frame timestamps (real + generated) captured during `--allow-fg`.
pub(crate) fn summarize_shown(evidence: &Evidence) -> Option<ShownStatistics> {
    let mut timestamps: Vec<u64> = Vec::new();
    let mut generated_frames: Option<u64> = Some(0);
    for event in &evidence.events {
        if let EventKind::ShownRun {
            timestamps_ns,
            generated_count,
        } = &event.kind
        {
            timestamps.extend_from_slice(timestamps_ns);
            generated_frames = match (generated_frames, generated_count) {
                (Some(total), Some(count)) => Some(total.saturating_add(*count)),
                _ => None,
            };
        }
    }
    if timestamps.len() < 2 {
        return None;
    }
    timestamps.sort_unstable();
    let intervals: Vec<u64> = timestamps
        .windows(2)
        .filter_map(|w| w[1].checked_sub(w[0]).filter(|&dt| dt > 0))
        .collect();
    if intervals.is_empty() {
        return None;
    }
    let (pacing_jitter_ms, pacing_p95_delta_ms) = if intervals.len() >= 2 {
        let mut deltas: Vec<u64> = intervals
            .windows(2)
            .map(|w| w[1].abs_diff(w[0]))
            .collect();
        let sum: u128 = deltas.iter().map(|&d| u128::from(d)).sum();
        let mean_ms = (sum as f64 / deltas.len() as f64) / 1_000_000.0;
        deltas.sort_unstable();
        (mean_ms, nearest_rank(&deltas, 95) as f64 / 1_000_000.0)
    } else {
        (0.0, 0.0)
    };
    let summary = bench_stats::summarize_intervals(intervals)?;
    Some(ShownStatistics {
        interval_count: summary.interval_count,
        mean_fps: summary.mean_fps,
        low_1_percent_fps: summary.low_1_percent_fps,
        low_0_1_percent_fps: summary.low_0_1_percent_fps,
        median_frame_ms: summary.median_frame_ms,
        p99_frame_ms: summary.p99_frame_ms,
        p999_frame_ms: summary.p999_frame_ms,
        max_frame_ms: summary.max_frame_ms,
        generated_frames,
        pacing_jitter_ms,
        pacing_p95_delta_ms,
    })
}
