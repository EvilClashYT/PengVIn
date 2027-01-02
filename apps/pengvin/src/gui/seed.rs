mod history;

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pengvin_dist::swarm::{Discovery, SeedProgress};
use pengvin_gui::locale::en;
use pengvin_gui::slint::{Timer, TimerMode};
use pengvin_gui::{SeedActivity, SeedItem};

use super::view::{self, disk_size, model, s};
use super::{Activity, App, install, post, said};
use history::History;

const LIMITS: &[u32] = &[64, 128, 256, 512, 1024, 2048, 5120, 10240, 0];

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct Seeder {
    child: Child,
    reader: JoinHandle<()>,
    latest: Arc<Mutex<Option<SeedProgress>>>,
    limit: u32,
    started: Instant,
}

impl Seeder {
    fn start(limit: u32, history: Arc<Mutex<History>>) -> io::Result<Self> {
        let launcher = std::process::id();
        let mut command = Command::new(std::env::current_exe()?);
        unsafe {
            command.pre_exec(move || {
                pengvin_dist::swarm::die_with_parent(Some(launcher));
                Ok(())
            });
        }
        let mut child = command
            .args([
                "dist",
                "seed",
                "--progress",
                "--watch-pid",
                &launcher.to_string(),
                "--max-upload-kib",
                &limit.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stream = child.stdout.take().unwrap();
        let latest = Arc::default();
        let output = Arc::clone(&latest);
        let reader = std::thread::spawn(move || history::read(stream, history, output));
        Ok(Self {
            child,
            reader,
            latest,
            limit,
            started: Instant::now(),
        })
    }

    fn set_limit(&mut self, limit: u32) -> io::Result<()> {
        if self.limit != limit {
            self.child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(&limit.to_be_bytes())?;
            self.limit = limit;
        }
        Ok(())
    }

    fn stop(mut self, wait: bool) {
        if matches!(self.child.try_wait(), Ok(None)) {
            unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        }
        let reap = move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while matches!(self.child.try_wait(), Ok(None)) {
                if Instant::now() >= deadline {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
                std::thread::park_timeout(Duration::from_millis(50));
            }
            let _ = self.reader.join();
        };
        if wait {
            reap();
        } else {
            std::thread::spawn(reap);
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    process: Option<Seeder>,
    history: Option<Arc<Mutex<History>>>,
    timer: Timer,
    samples: VecDeque<(Instant, u64)>,
    resume_at: u64,
    playing: bool,
    failed: bool,
}

impl Panel {
    fn stop(&mut self, wait: bool) {
        if let Some(process) = self.process.take() {
            process.stop(wait);
        }
        self.failed = false;
    }

    fn sample_live(&mut self) {
        let rate = self
            .process
            .as_ref()
            .and_then(|p| {
                p.latest
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|v| v.bytes_per_second)
            })
            .unwrap_or_default();
        let at = Instant::now();
        while self
            .samples
            .front()
            .is_some_and(|(t, _)| at.duration_since(*t).as_secs() >= 300)
        {
            self.samples.pop_front();
        }
        if self
            .samples
            .back()
            .is_some_and(|(t, _)| at.duration_since(*t) < Duration::from_millis(500))
        {
            self.samples.pop_back();
        }
        self.samples.push_back((at, rate));
    }

    fn chart(&self) -> (String, String) {
        let peak = self
            .samples
            .iter()
            .map(|(_, v)| *v)
            .max()
            .unwrap_or_default();
        let mut line = String::from("M0 100");
        if peak > 0 {
            let now = Instant::now();
            let mut last = 0;
            for &(time, value) in &self.samples {
                if value == last {
                    continue;
                }
                let x = 1000. * (1. - now.duration_since(time).as_secs_f64() / 300.).max(0.);
                let y = 100. - 96. * value as f64 / peak as f64;
                let _ = write!(line, " H{x:.1} V{y:.1}");
                last = value;
            }
        }
        line.push_str(" H1000");
        (line, format!("{}/s", disk_size(peak)))
    }

    fn activity(&self) -> SeedActivity {
        let at = now();
        let left = self.resume_at.saturating_sub(at);
        let history = self.history.as_ref().unwrap().lock().unwrap().clone();
        let (today, week) = history.totals(at);
        let mut result = SeedActivity {
            today: s(disk_size(today)),
            week: s(disk_size(week)),
            total: s(disk_size(history.total)),
            last: s(if history.last == 0 {
                said(en("Never"), &[])
            } else {
                view::ago(UNIX_EPOCH + Duration::from_secs(history.last.min(at)))
            }),
            timed: left > 0,
            ..Default::default()
        };
        if left > 0 {
            result.status = s(said(
                en("Paused for {minutes} min"),
                &[("minutes", &left.div_ceil(60).to_string())],
            ));
        } else if self.playing {
            result.status = s(en("Paused while you play"));
        } else if let Some(process) = &self.process {
            let elapsed = process.started.elapsed().as_secs();
            result.uptime = s(format!(
                "{:02}:{:02}:{:02}",
                elapsed / 3600,
                elapsed / 60 % 60,
                elapsed % 60
            ));
            let latest = process.latest.lock().unwrap();
            if let Some(progress) = latest.as_ref() {
                populate(&mut result, progress);
            } else {
                result.status = s(en("Checking files"));
            }
        } else if self.failed {
            result.status = s(en("Couldn’t share files"));
            result.warning = true;
        }
        let (line, peak) = self.chart();
        result.line = s(line);
        result.peak = s(peak);
        result
    }
}

/// What the launcher remembers the sharing details by when they are closed.
const SHARING: &str = "card:sharing";

impl App {
    pub(super) fn wire_seed(self: &Rc<Self>) {
        let app = self.app();
        let me = self.clone();
        app.on_set_seed_releases(move |enabled| {
            let saved = me.state.borrow_mut().preferences.set_seed_releases(enabled);
            me.preference_saved(saved);
        });
        let me = self.clone();
        app.on_set_seed_limit(move |index| {
            if let Some(&limit) = LIMITS.get(index as usize) {
                let saved = me.state.borrow_mut().preferences.set_seed_limit_kib(limit);
                me.preference_saved(saved);
            }
        });
        let me = self.clone();
        app.on_pause_seed(move |minutes| {
            let until = if minutes > 0 {
                now() + minutes as u64 * 60
            } else {
                0
            };
            let saved = me.state.borrow_mut().preferences.set_seed_resume_at(until);
            me.preference_saved(saved);
        });
        let me = self.clone();
        app.on_pause_seed_playing(move |enabled| {
            let saved = me
                .state
                .borrow_mut()
                .preferences
                .set_seed_pause_playing(enabled);
            me.preference_saved(saved);
        });
        app.set_sharing_open(!self.state.borrow().preferences.closed().contains(SHARING));
        let me = self.clone();
        app.on_open_sharing(move |open| {
            me.set_open(SHARING, open);
            me.app().set_sharing_open(!me.state.borrow().preferences.closed().contains(SHARING));
        });
        let me = self.clone();
        app.on_retry_seed(move || {
            me.seeder.borrow_mut().stop(false);
            me.sync_seeder();
        });
    }

    pub(super) fn stop_seeder(&self, wait: bool) {
        let mut panel = self.seeder.borrow_mut();
        panel.timer.stop();
        panel.stop(wait);
    }

    pub(super) fn sync_seeder(&self) {
        let state = self.state.borrow();
        let prefs = &state.preferences;
        let mut panel = self.seeder.borrow_mut();
        let enabled = prefs.seed_releases()
            && !state.closing
            && prefs.update_source().host == install::Host::BitTorrent
            && install::installed().is_some();
        if !enabled {
            panel.timer.stop();
            panel.stop(false);
            panel.samples.clear();
            self.app().set_seed_activity(Default::default());
            return;
        }
        let index = LIMITS
            .iter()
            .position(|&n| n == prefs.seed_limit_kib())
            .unwrap_or(3);
        let limit = LIMITS[index];
        self.app().set_seed_limit(index as i32);
        self.app()
            .set_seed_pause_playing(prefs.seed_pause_playing());
        panel.playing = prefs.seed_pause_playing()
            && matches!(
                state.activity,
                Activity::Playing | Activity::Benchmarking(_) | Activity::ModBenchmarking
            );
        panel.resume_at = prefs.seed_resume_at();
        if panel.resume_at <= now() {
            panel.resume_at = 0;
        }
        let history = panel
            .history
            .get_or_insert_with(|| Arc::new(Mutex::new(History::load().unwrap_or_default())))
            .clone();
        if !panel.timer.running() {
            panel
                .timer
                .start(TimerMode::Repeated, Duration::from_secs(1), || {
                    post(App::poll_seed)
                });
        }
        if panel.playing
            || panel.resume_at != 0
            || state.activity == Activity::Updating
            || !pengvin_dist::paths::latest_record_path().is_file()
        {
            panel.stop(false);
        } else {
            if let Some(process) = &mut panel.process
                && (!matches!(process.child.try_wait(), Ok(None))
                    || process.set_limit(limit).is_err())
            {
                panel.stop(false);
            }
            if panel.process.is_none() {
                match Seeder::start(limit, history) {
                    Ok(process) => {
                        panel.process = Some(process);
                        panel.failed = false;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not start BitTorrent release seeder");
                        panel.failed = true;
                    }
                }
            }
        }
        panel.sample_live();
        self.app().set_seed_activity(panel.activity());
    }

    pub(super) fn poll_seed(&self) {
        let mut panel = self.seeder.borrow_mut();
        if !panel.timer.running() {
            return;
        }
        if panel.resume_at != 0 && panel.resume_at <= now() {
            drop(panel);
            return self.sync_seeder();
        }
        if let Some(process) = &mut panel.process {
            let exit = process.child.try_wait();
            if !matches!(exit, Ok(None)) {
                panel.stop(false);
                panel.failed = !matches!(exit, Ok(Some(status)) if status.success());
            }
        }
        panel.sample_live();
        if self.app().get_page() == pengvin_gui::Page::Updates {
            self.app().set_seed_activity(panel.activity());
        }
    }
}

fn populate(result: &mut SeedActivity, progress: &SeedProgress) {
    result.uploading = progress.bytes_per_second > 0;
    let failed = progress.files.is_empty() && !progress.checking;
    result.warning =
        failed || progress.discovery == Discovery::Retrying && progress.connections == 0;
    result.status = s(if failed {
        en("Couldn’t share files")
    } else if result.uploading {
        en("Uploading")
    } else if progress.files.is_empty() {
        en("Checking files")
    } else if progress.connections > 0 {
        en("Ready to share")
    } else if progress.discovery == Discovery::Retrying {
        en("Trying to reach peers…")
    } else {
        en("Waiting for peers")
    });
    result.network = s(match progress.discovery {
        Discovery::Announced => en("Files announced to the network"),
        Discovery::Connecting => en("Connecting to the network…"),
        Discovery::Retrying => en("Couldn’t announce files. Retrying automatically."),
    });
    result.release = s(progress.release.to_string());
    result.files = model(
        progress
            .files
            .iter()
            .map(|file| SeedItem {
                name: s(&file.name),
                size: s(disk_size(file.size)),
                connections: file.connections as i32,
                uploaded: s(disk_size(file.uploaded_bytes)),
            })
            .collect(),
    );
    result.connections = progress.connections as i32;
    result.speed = s(format!("{}/s", disk_size(progress.bytes_per_second)));
    result.uploaded = s(disk_size(progress.uploaded_bytes));
}
