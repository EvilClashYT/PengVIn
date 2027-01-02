use std::cell::{Cell, RefCell};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use pengvin_gui::slint::winit_030::{WinitWindowAccessor, winit};
use pengvin_gui::slint::{self, ComponentHandle};
use pengvin_gui::{AskWindow, DriverConfirmWindow, Ink};
use pengvin_hle::settings::TextEntry;

#[derive(clap::Args)]
pub struct Args {
    heading: String,
    description: String,
    default: String,
    max: u32,
}

fn limit(text: &str, max: u32) -> String {
    text.chars().take(max as usize).collect()
}

fn typed(args: &Args) -> Result<Option<String>, pengvin_gui::slint::PlatformError> {
    let ui = AskWindow::new()?;
    super::dress(ui.global::<Ink>(), ui.global::<pengvin_gui::Locale>());
    ui.set_heading(args.heading.as_str().into());
    ui.set_description(args.description.as_str().into());
    ui.set_text(limit(&args.default, args.max).into());
    ui.set_max_length(i32::try_from(args.max).unwrap_or(i32::MAX));
    ui.on_count(|text| i32::try_from(text.chars().count()).unwrap_or(i32::MAX));
    ui.invoke_select_default();
    let answer = Rc::new(RefCell::new(None::<String>));
    let (weak, given) = (ui.as_weak(), answer.clone());
    ui.on_ok(move |text| {
        *given.borrow_mut() = Some(text.to_string());
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });
    let weak = ui.as_weak();
    ui.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });
    ui.run()?;
    Ok(answer.take())
}

pub fn run(args: &Args) -> ExitCode {
    match typed(args) {
        Ok(Some(text)) => {
            let mut out = std::io::stdout().lock();
            match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            }
        }
        Ok(None) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("pengvin: the text entry cannot open: {error}");
            ExitCode::FAILURE
        }
    }
}

/// How long the question waits to get in front before it counts anyway, for a desktop that never says so. It has to stay
/// below `LOGIN_SECONDS` in `run::nouveau`.
const UNSEEN: Duration = Duration::from_secs(60);
/// Enter only goes back when it was meant for this window, not for a password that was being typed when it opened. So it
/// does nothing for this long after the window comes to the front and after every other key.
const QUIET: Duration = Duration::from_secs(5);

/// The question about the driver, with a window on every monitor: a single one can open on a monitor nobody looks at or
/// that has no picture. Only a full-screen window can choose its monitor on Wayland.
struct Question {
    seconds: u64,
    opened: Instant,
    /// Since when it counts. A lock screen or GNOME's overview can hide it, so that is once one window is in front.
    counting: Cell<Option<Instant>>,
    quiet: Cell<Instant>,
    front: Cell<bool>,
    windows: RefCell<Vec<(DriverConfirmWindow, Option<winit::monitor::MonitorHandle>)>>,
}

impl Question {
    fn say(word: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{word}").and_then(|()| out.flush());
    }

    fn answer(keep: bool) {
        Self::say(if keep { "keep" } else { "back" });
        let _ = slint::quit_event_loop();
    }

    fn left(&self) -> u64 {
        self.seconds.saturating_sub(self.counting.get().map_or(0, |since| since.elapsed().as_secs()))
    }

    fn open(self: &Rc<Self>) -> Result<(), slint::PlatformError> {
        let ui = DriverConfirmWindow::new()?;
        // The launcher's own, so the window has its icon on Wayland too. It needs a window to exist first.
        slint::set_xdg_app_id("pengvin")?;
        super::dress(ui.global::<Ink>(), ui.global::<pengvin_gui::Locale>());
        ui.set_seconds(self.left() as i32);
        let question = Rc::downgrade(self);
        ui.on_front(move |front| {
            if let Some(question) = question.upgrade() {
                question.front.set(front);
                question.quiet.set(Instant::now());
            }
        });
        let question = Rc::downgrade(self);
        ui.on_typed(move || {
            if let Some(question) = question.upgrade() {
                question.quiet.set(Instant::now());
            }
        });
        let question = Rc::downgrade(self);
        ui.on_entered(move || {
            if question.upgrade().is_some_and(|question| question.quiet.get().elapsed() >= QUIET) {
                Self::answer(false);
            }
        });
        ui.on_answered(Self::answer);
        // All of them come up again with what is left of the time.
        ui.window().on_close_requested(|| {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        });
        ui.show()?;
        self.windows.borrow_mut().push((ui, None));
        Ok(())
    }

    /// Puts a window on each monitor. One can still be waking up when the question opens, so this looks again and again.
    fn cover(self: &Rc<Self>) {
        let Some(monitors) = self.windows.borrow().first().and_then(|(ui, _)| {
            ui.window().with_winit_window(|window| window.available_monitors().collect::<Vec<_>>())
        }) else {
            return;
        };
        if monitors.is_empty() {
            return;
        }
        // The window of a monitor that is gone goes to the next new one.
        for (_, on) in self.windows.borrow_mut().iter_mut() {
            on.take_if(|on| !monitors.contains(on));
        }
        for monitor in monitors {
            if self.windows.borrow().iter().any(|(_, on)| on.as_ref() == Some(&monitor)) {
                continue;
            }
            let spare = self.windows.borrow().iter().any(|(_, on)| on.is_none());
            if !spare && let Err(error) = self.open() {
                eprintln!("pengvin: the driver question cannot open on every monitor: {error}");
                return;
            }
            if let Some((ui, on)) = self.windows.borrow_mut().iter_mut().find(|(_, on)| on.is_none()) {
                let full = winit::window::Fullscreen::Borderless(Some(monitor.clone()));
                if ui.window().with_winit_window(|window| window.set_fullscreen(Some(full))).is_some() {
                    *on = Some(monitor.clone());
                }
            }
        }
    }

    fn tick(self: &Rc<Self>) {
        let hidden = self.counting.get().is_none() && !self.front.get() && self.opened.elapsed() < UNSEEN;
        // On X11 a window takes the focus when it goes full-screen, also behind a lock screen.
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty());
        if wayland || !hidden {
            self.cover();
        }
        if hidden {
            return;
        }
        if self.counting.get().is_none() {
            self.counting.set(Some(Instant::now()));
            Self::say("shown");
        }
        let left = self.left();
        for (ui, _) in self.windows.borrow().iter() {
            ui.set_seconds(left as i32);
        }
        if left == 0 {
            Self::answer(false);
        }
    }
}

/// Asks whether the driver the PC was just switched to stays (`run::nouveau`), and prints `shown` once it counts down,
/// then `keep` or `back`. A window closed without an answer prints nothing more and comes up again.
pub fn driver(seconds: u32) -> ExitCode {
    let ask = || {
        let question = Rc::new(Question {
            seconds: seconds.max(1).into(),
            opened: Instant::now(),
            counting: Cell::new(None),
            quiet: Cell::new(Instant::now()),
            front: Cell::new(false),
            windows: RefCell::default(),
        });
        question.open()?;
        let timer = slint::Timer::default();
        let ticking = Rc::clone(&question);
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || ticking.tick());
        slint::run_event_loop_until_quit()
    };
    match ask() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pengvin: the driver question cannot open: {error}");
            ExitCode::FAILURE
        }
    }
}

pub fn from_the_title(asked: &TextEntry) -> Option<String> {
    let max = asked.max.to_string();
    open_dialog(&["ask", &asked.heading, &asked.description, &asked.default, &max], "")
}

/// Runs this program's dialog `args` (a hidden command and its arguments) beside the title, with `input` on its
/// input, and returns what it printed, or `None` when it was dismissed or could not open.
pub fn open_dialog(args: &[&str], input: &str) -> Option<String> {
    let shown = ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if !shown {
        tracing::warn!("text entry: no display server, answered as dismissed");
        return None;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            tracing::warn!(%error, "text entry: this program's own file is not known, answered as dismissed");
            return None;
        }
    };
    let mut dialog = Command::new(exe);
    dialog
        .args(args)
        .env("SLINT_BACKEND", "winit-software")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let title = std::process::id() as libc::pid_t;
    unsafe {
        dialog.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != title {
                libc::_exit(1);
            }
            Ok(())
        });
    }
    let ran = dialog.spawn().and_then(|mut child| {
        // The dialog reads all of its input before it opens, and prints only once it closes. One that ends
        // before reading it all still has its exit waited for.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = std::io::Write::write_all(&mut stdin, input.as_bytes());
        }
        child.wait_with_output()
    });
    match ran {
        Ok(output) if output.status.success() => Some(String::from_utf8_lossy(&output.stdout).into_owned()),
        Ok(output) => {
            tracing::info!(status = %output.status, "text entry: the dialog was dismissed");
            None
        }
        Err(error) => {
            tracing::warn!(%error, "text entry: the dialog could not start, answered as dismissed");
            None
        }
    }
}
