use std::collections::HashMap;
use std::rc::Rc;

use pengvin_gui::locale::en;
use pengvin_gui::PreviewStage;
use pengvin_linux::drm::{ActiveMode, ConnectorInfo};

use super::reports::Trouble as Report;
use super::view::s;
use super::{Activity, App, Snapshot, post, said};
use crate::run::clock;
use crate::run::{Reporter, Said};
use crate::run::nouveau::{self, Asked};
use crate::run::preview::{self, Stage, Trouble};
use crate::setup::Step;
use crate::setup::firmware::{self, Firmware};
use crate::setup::nouveau::Module;

fn building() {
    post(|app| app.app().set_message(s(en("Building the kernel module. You are logged out when it’s ready."))));
}

const NVIDIA_VENDOR_ID: u16 = 0x10de;
/// Nouveau has no HDMI 2.1 FRL support; HDMI 2.0 TMDS caps at 600 MHz pixel clock.
const NOUVEAU_HDMI_MAX_CLOCK_KHZ: u32 = 600_000;

/// How long Play shows "Logging out…" after a switch starts before it takes the desktop staying as the switch having
/// stopped.
const LEAVE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The fastest DisplayPort mode Nouveau has for a card with this PCI device ID.
fn nouveau_dp_max_clock_khz(device: Option<u16>) -> u32 {
    match device {
        // GTX 16 and RTX 20 to 40: two heads with DSC, 1340 MHz each. That's enough for 4K 240 Hz.
        Some(0x1e00..=0x28ff) => 2_680_000,
        // The bigger RTX 50: what DP 1.4 carries with DSC, 25.92 Gbps less 3% at 8 1/8 bits per pixel, as in
        // nouveau_dp_dsc.c. Small ones may run the newer firmware, which is still without it.
        Some(0x2b00..=0x2cff | 0x2f00..=0x2fff) => 3_090_000,
        // No DSC: DP 1.4 HBR3 (25.92 Gbps) caps at 864 MHz at 10 bpc / HDR (and 1080 MHz at 8 bpc, which 4K 120 Hz at
        // ~1188 MHz also exceeds).
        _ => 864_000,
    }
}

fn mode_exceeds_nouveau(connector: &ConnectorInfo) -> Option<ActiveMode> {
    if connector.vendor_id.is_some_and(|vendor| vendor != NVIDIA_VENDOR_ID) {
        return None;
    }
    let mode = connector.mode?;
    if mode.width == 0 || mode.height == 0 || mode.clock_khz == 0 {
        return None;
    }
    let limit = if connector.name.starts_with("HDMI-") {
        NOUVEAU_HDMI_MAX_CLOCK_KHZ
    } else if connector.name.starts_with("DP-") || connector.name.starts_with("eDP-") {
        // By default, Nouveau leaves DSC off on a laptop's own screen.
        nouveau_dp_max_clock_khz(connector.device_id.filter(|_| connector.name.starts_with("DP-")))
    } else {
        return None;
    };
    (mode.clock_khz > limit).then_some(mode)
}

fn driver_switch_mode_warning(
    connectors: &[ConnectorInfo],
    monitor_names: &HashMap<String, String>,
) -> String {
    let mut over: Vec<(&ConnectorInfo, ActiveMode)> = connectors
        .iter()
        .filter_map(|c| mode_exceeds_nouveau(c).map(|m| (c, m)))
        .collect();
    if over.is_empty() {
        return String::new();
    }
    over.sort_by_key(|(_, mode)| std::cmp::Reverse(mode.clock_khz));
    let (conn, mode) = over[0];
    let display = monitor_names.get(&conn.name).map(String::as_str).unwrap_or(&conn.name);
    let size = format!("{}x{}", mode.width, mode.height);
    let hz = mode.refresh_hz.to_string();
    if over.len() == 1 {
        said(
            en("{display} is set to {size} at {hz} Hz. PengVIn’s driver may lose signal at this refresh rate; lower it in your display settings before switching."),
            &[("display", display), ("size", &size), ("hz", &hz)],
        )
    } else {
        let extra = (over.len() - 1).to_string();
        said(
            en("{display} ({size} at {hz} Hz) and {extra} other display(s) may lose signal on PengVIn’s driver at these refresh rates; lower them in your display settings before switching."),
            &[("display", display), ("size", &size), ("hz", &hz), ("extra", &extra)],
        )
    }
}

fn shown(stage: Option<Stage>) -> PreviewStage {
    match stage {
        None => PreviewStage::None,
        Some(Stage::Card) => PreviewStage::Card,
        Some(Stage::Kernel) => PreviewStage::Kernel,
        Some(Stage::Firmware) => PreviewStage::Firmware,
        Some(Stage::Setup) => PreviewStage::Setup,
        Some(Stage::Update) => PreviewStage::Update,
        Some(Stage::Switch) => PreviewStage::Driver,
        Some(Stage::Keep) => PreviewStage::Keep,
        Some(Stage::Picked) => PreviewStage::Picked,
        Some(Stage::Ready) => PreviewStage::Ready,
    }
}

impl App {
    fn preview_stage(&self) -> Option<Stage> {
        self.state.borrow().snapshot.as_ref()?.loaded.as_ref().ok()?.preview
    }

    pub(super) fn show_preview(&self, snapshot: &Snapshot) {
        let app = self.app();
        let stage = snapshot.loaded.as_ref().ok().and_then(|loaded| loaded.preview);
        app.set_preview(shown(stage));
        app.set_preview_driver(snapshot.loaded.as_ref().is_ok_and(|loaded| loaded.preview_driver()));
        app.set_way_back(snapshot.loaded.as_ref().is_ok_and(|loaded| loaded.way_back));
        let trouble = stage.and_then(|_| preview::trouble()).map(|trouble| match trouble {
            Trouble::Card => en("The graphics card stopped in your last session."),
            Trouble::Computer => en("Your PC stopped during your last session."),
        });
        app.set_preview_trouble(s(trouble.unwrap_or_default()));
        let slower = snapshot.loaded.as_ref().ok().and_then(|loaded| loaded.slower_without.as_deref());
        app.set_driver_switch_slower(s(slower.unwrap_or_default()));
        let undone = nouveau::undone(stage == Some(Stage::Switch)).map(|(text, programs)| match programs.as_str() {
            "" => text.to_owned(),
            programs => said(text, &[("programs", programs)]),
        });
        app.set_preview_undone(s(undone.unwrap_or_default()));
        let warning = driver_switch_mode_warning(&snapshot.connectors, &self.state.borrow().monitor_names);
        app.set_driver_switch_mode_warning(s(warning));
    }

    pub(super) fn refresh_driver_switch_mode_warning(&self) {
        let state = self.state.borrow();
        let warning = state
            .snapshot
            .as_ref()
            .map(|snapshot| driver_switch_mode_warning(&snapshot.connectors, &state.monitor_names))
            .unwrap_or_default();
        drop(state);
        self.app().set_driver_switch_mode_warning(s(warning));
    }

    /// Once what the player asked to set up is built, the next step comes up by itself.
    pub(super) fn go_on_with_preview(&self) {
        let stage = self.preview_stage();
        if std::mem::take(&mut self.state.borrow_mut().previewing) && stage == Some(Stage::Switch) {
            let app = self.app();
            app.set_setup_open(false);
            app.set_driver_switch_back(false);
            app.set_driver_switch_open(true);
        }
    }

    /// What the driver just picked in the settings still needs comes up. Each step asks before it changes anything.
    pub(super) fn go_on_with_driver(&self) {
        if !std::mem::take(&mut self.state.borrow_mut().driver_picked) {
            return;
        }
        let back = self.state.borrow().snapshot.as_ref().and_then(|snapshot| snapshot.loaded.as_ref().ok()).is_some_and(|loaded| loaded.nvidia_waits);
        let app = self.app();
        match self.preview_stage() {
            _ if back => {
                app.set_driver_switch_back(true);
                app.set_driver_switch_open(true);
            }
            Some(stage @ (Stage::Firmware | Stage::Switch)) if self.preview_accepted() => self.preview(stage),
            Some(Stage::Firmware | Stage::Setup | Stage::Update | Stage::Switch) => app.set_preview_open(true),
            _ => return,
        }
        app.set_checks_open(false);
    }

    fn preview_accepted(&self) -> bool {
        self.state.borrow().preferences.nvidia_preview() && preview::trouble().is_none()
    }

    fn play(&self) {
        match self.preview_stage() {
            None => self.start(Activity::Playing),
            Some(Stage::Card | Stage::Kernel) => {}
            Some(Stage::Keep) => self.ask_driver(false, nouveau::keep),
            Some(stage) if self.preview_accepted() => self.preview(stage),
            Some(_) => self.app().set_preview_open(true),
        }
    }

    fn preview(&self, stage: Stage) {
        match stage {
            Stage::Firmware => self.app().set_firmware_open(true),
            Stage::Setup | Stage::Update => {
                self.state.borrow_mut().previewing = true;
                self.start(Activity::SettingUp(Step::Nouveau));
            }
            Stage::Switch => {
                self.app().set_driver_switch_back(false);
                self.app().set_driver_switch_open(true);
            }
            _ => self.start(Activity::Playing),
        }
    }

    fn accept_preview(&self) {
        preview::settled();
        self.app().set_preview_trouble(s(""));
        let saved = self.state.borrow_mut().preferences.accept_nvidia_preview();
        self.preference_saved(saved);
        if let Some(stage) = self.preview_stage() {
            self.preview(stage);
        }
    }

    fn firmware(&self) -> Option<Firmware> {
        let state = self.state.borrow();
        let loaded = state.snapshot.as_ref()?.loaded.as_ref().ok()?;
        Some(Firmware::of(&loaded.resolved.settings))
    }

    fn accept_firmware(&self) {
        let Some(firmware) = self.firmware() else { return };
        match firmware.license().accept() {
            Ok(()) => self.preview(Stage::Setup),
            Err(error) => self.app().set_message(s(said(en("Couldn’t save the choice: {error}"), &[("error", &error.to_string())]))),
        }
    }

    fn switch_driver(&self, preview: bool) {
        let module = preview.then(|| {
            let state = self.state.borrow();
            let loaded = state.snapshot.as_ref()?.loaded.as_ref().ok()?;
            Some(Module::of(&loaded.resolved.settings))
        });
        let firmware = self.firmware();
        let reporter = Reporter::to(|event| {
            if let Said::Installing { stage, .. } = event {
                post(move |app| app.app().set_message(s(said(&stage, &[]))));
            }
        });
        match module {
            Some(None) => {}
            Some(module) => self.ask_driver(true, move || nouveau::ask(module.as_ref(), firmware.as_ref(), &reporter, building)),
            None => self.ask_driver(true, move || nouveau::ask(None, firmware.as_ref(), &reporter, || {})),
        }
    }

    /// `leaving`: once done, the desktop ends a moment later.
    fn ask_driver(&self, leaving: bool, ask: impl FnOnce() -> Asked + Send + 'static) {
        if self.app().get_driver_asking() {
            return;
        }
        self.app().set_driver_asking(true);
        self.app().set_install_command(s(""));
        std::thread::spawn(move || {
            let before = nouveau::undone_at();
            let asked = ask();
            // The script only started: it can still give up with nothing changed, and then the desktop stays.
            let leaving = leaving && matches!(asked, Asked::Done);
            if leaving {
                post(|app| app.app().set_driver_leaving(true));
                // The script clears the file as it starts and writes it again as it gives up.
                let said_why = || nouveau::undone_at().is_some_and(|at| Some(at) != before);
                let given_up = std::time::Instant::now() + LEAVE_WAIT;
                while std::time::Instant::now() < given_up && !said_why() {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
            post(move |app| {
                app.app().set_driver_leaving(false);
                app.app().set_driver_asking(false);
                let failed = match asked {
                    Asked::Failed(why) => Some((said(&why, &[]), why)),
                    Asked::Console(text, command) => {
                        let values = [("command", command.as_str())];
                        Some((said(text, &values), pengvin_gui::locale::fill(text, "command", &command)))
                    }
                    Asked::Install(command) => {
                        app.offer_install(en("The switch needs a driver for your desktop: install this in a terminal, then switch again."), command);
                        None
                    }
                    Asked::Done | Asked::Dismissed => None,
                };
                if let Some((shown, why)) = failed {
                    let log = format!("{}\n{why}\n{}", nouveau::machine(), nouveau::build_log(&why));
                    app.desk.borrow_mut().failed(Report::switch(clock::now() as u64, &log));
                    app.app().set_message(s(said(en("Could not switch the driver: {why}"), &[("why", &shown)])));
                }
                app.refresh();
            });
        });
    }

    pub(super) fn offer_install(&self, text: &str, command: &str) {
        self.app().set_install_text(s(text));
        self.app().set_install_command(s(command));
    }

    pub(super) fn wire_preview(self: &Rc<Self>) {
        let app = self.app();
        let me = self.clone();
        app.on_play(move || me.play());
        let me = self.clone();
        app.on_accept_preview(move || me.accept_preview());
        let me = self.clone();
        app.on_switch_driver(move |preview| me.switch_driver(preview));
        let me = self.clone();
        app.on_accept_firmware(move || me.accept_firmware());
        app.on_open_nvidia_license(|| super::open(firmware::LICENSE));
    }
}
