use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use pengvin_core::config::{Choice, Entry, Shape, Source};
use pengvin_core::diagnostics::FileFault;
use pengvin_gui::locale::en;
use pengvin_gui::slint::{Color, Model, ModelRc, SharedString, VecModel};
use pengvin_gui::{
    ButtonCell, CheckAction, CheckItem, CheckPart, ChoiceStyle, Component, LogItem, Mark, Override, Place, ProfileItem, SettingItem, SettingKind, StepItem,
    StepState,
};

use pengvin_hle::modules::fidelityfx::{DLL, FRAMEGEN_DLL};
use pengvin_game::frame_rate::Interval;
use pengvin_game::resolution::{Fsr4Preset, Upscaler};
use pengvin_gpu::external::dlss::Reconstruction;
use pengvin_gpu::settings::FrameStart;

use crate::graphics_ui;
use crate::install::{self, Installed};
use crate::pengvin_menu::shared;
use crate::revision;
use crate::run::Outcome;
use crate::run::bus::{Bus, Cause, Link};
use crate::run::driver::{self, Driver};
use crate::run::failure::Failure;
use crate::run::nouveau;
use crate::run::plan::{Note, Plan, memory_refused};
use crate::run::preview::{self, Stage};
use crate::settings::needs::{Blocked, Need, Now};
use crate::run::record::{self, Last};
use crate::settings::{self, Resolved, layout};
use crate::setup::{self, State as Kept, Status, Step};

use super::{logs, said};

const PROFILE_COLOURS: [u32; 6] = [0xdc1a43, 0x7d8cff, 0x4cc38a, 0xffb02e, 0xf2413f, 0xb4abae];

pub struct Loaded {
    pub resolved: Resolved,
    pub inherited_monitor: Option<String>,
    pub entries: Vec<Entry>,
    pub graphics: Vec<graphics_ui::Row>,
    /// The keys the open layer sets off the value they would fall back to: those a reset would change.
    pub resettable: BTreeSet<String>,
    pub plan: Result<Vec<Note>, Vec<Failure>>,
    pub driver: Driver,
    pub neural_candidate: bool,
    pub neural_installed: bool,
    pub native_dlss: bool,
    /// What the picked upscaler and frame generation download before the title starts, by key. Read here and not
    /// where the rows are filled: asking the cards wakes one that sleeps, which can take seconds.
    pub installs: [(&'static str, &'static str); 2],
    /// DLSS is picked and can't run here, and whether NVIDIA's file would change that.
    pub no_dlss: Option<bool>,
    /// What the graphics rows wait for.
    pub now: Now,
    pub preview: Option<Stage>,
    /// NVK runs the title while NVIDIA's own kernel driver holds the card.
    pub nvk_on_nvidia: bool,
    nvk_rebar_off: bool,
    /// The firmware folder that a card runs much slower without after the switch, when the system lacks it.
    pub slower_without: Option<String>,
    /// A switch can move the card back to NVIDIA's driver.
    pub way_back: bool,
    /// How the card the title runs on reaches the CPU, when it hangs off a PCIe link.
    pub bus: Option<Bus>,
    pub components: Vec<Status>,
    pub last: Option<Last>,
    /// The settings pick NVIDIA's kernel driver, and Nouveau holds the card.
    pub nvidia_waits: bool,
}

pub struct Snapshot {
    pub profile: Option<String>,
    /// The file asked for; None is the usual one.
    requested: Option<PathBuf>,
    pub loaded: Result<Loaded, Failure>,
    pub repair: Option<(String, String)>,
    pub installed: Option<Installed>,
    pub runs_installed: bool,
    pub wayland_mailbox: bool,
    pub connectors: Vec<pengvin_linux::drm::ConnectorInfo>,
    pub played: crate::playtime::Played,
    pub achievements: Vec<pengvin_win32::achievements::AchievementView>,
}

impl Loaded {
    /// Whether the card runs the driver the NVIDIA preview put it on, so there is one to go back from.
    pub fn preview_driver(&self) -> bool {
        self.driver.mesa(&self.resolved.settings) == Some(pengvin_core::mesa::Driver::Nvk) && !self.nvk_on_nvidia
    }
}

impl Snapshot {
    /// Reads this config file, or the usual one when None.
    pub fn read_from(file: Option<&Path>, profile: Option<String>) -> Self {
        Self::read_for(file, profile, None)
    }

    /// Reads this config file with the launcher's picked card applied, matching what Play and Setup use.
    pub fn read_for(file: Option<&Path>, profile: Option<String>, gpu: Option<(u32, u32)>) -> Self {
        let connectors = pengvin_linux::drm::connected_connectors();
        let flags: Result<Vec<_>, _> = gpu.into_iter().map(crate::run::gpu_flag).collect();
        let loaded = flags
            .and_then(|flags| settings::resolve(file, profile.as_deref(), &flags))
            .map(|resolved| {
            let gpus = driver::gpus();
            let driver = Driver::choose(&resolved.settings, &gpus);
            let bus = Bus::chosen(&gpus, resolved.settings.driver.gpu.map(|card| (card.vendor, card.device)));
            let nvk_on_nvidia = driver.nvk_on_nvidia(&resolved.settings, &gpus);
            let nvk_rebar_off = nvk_on_nvidia
                && driver.selected_gpu(&resolved.settings, &gpus)
                    .and_then(Bus::read)
                    .and_then(|bus| bus.rebar()) == Some(false);
            let values = resolved.values();
            let graphics = graphics_ui::rows(&resolved, &values);
            let resettable = resettable(&resolved, &values, &graphics);
            let inherited_monitor = values.inherited.iter().find(|entry| entry.key == "display.monitor")
                .and_then(|entry| entry.value.as_ref()?.as_str()).map(str::to_owned);
            let mut entries = entries(&resolved, values.current, &connectors);
            let files = driver.dlss_files(&resolved.settings, &gpus);
            let regeneration = driver.supports_ray_regeneration(&resolved.settings, &gpus);
            let reconstruction = (regeneration || driver.family == settings::Family::Nvidia)
                && driver.dlss_refusal(&resolved.settings, &files, pengvin_gpu::vk::ngx::core_available()).is_none();
            let now = Now::of(&resolved.settings, regeneration, reconstruction);
            entries.retain(|entry| now.check(&entry.key) != Err(Blocked::Card));
            if let Some(entry) = entries.iter_mut().find(|entry| entry.key == shared::FRAME_START)
                && let Shape::Choice { options, .. } = &mut entry.shape
            {
                let missing = |start| match start {
                    FrameStart::AntiLag => driver.family != settings::Family::Radv,
                    FrameStart::Reflex => !driver.is_proprietary_nvidia(&resolved.settings),
                    _ => false,
                };
                options.retain(|option| option.value.clone().try_into::<FrameStart>().is_ok_and(|start| !missing(start)));
                // What the title runs then.
                if missing(resolved.settings.display.frame_start) {
                    entry.value = Some(Choice::new(&FrameStart::PresentTimed, "").value);
                }
            }
            // Whoever picked another driver than the card's own gets back here.
            if resolved.settings.driver.vulkan == settings::Vulkan::Auto && !gpus.iter().any(|gpu| gpu.vendor == pengvin_core::gpu::NVIDIA) {
                entries.retain(|entry| entry.key != "driver.vulkan");
            }
            // Auto leads an NVIDIA card to Nouveau, one of the two kernel drivers NVK runs on.
            if let Some(entry) = entries.iter_mut().find(|entry| entry.key == "driver.vulkan")
                && Driver::automatic(&resolved.settings, &gpus).family == settings::Family::Nvidia
                && let Shape::Choice { options, .. } = &mut entry.shape
            {
                entry.help = en("NVK on NVIDIA’s Kernel Driver is an experiment and needs NVIDIA’s open kernel modules 620 or 621.");
                for option in options.iter_mut().filter(|option| option.value.as_str() == Some("auto")) {
                    *option = Choice::new(&settings::Vulkan::Auto, NVK_ON_NOUVEAU);
                }
            }
            let raises = driver.selected_gpu(&resolved.settings, &gpus).is_some_and(crate::card_power::raises);
            entries.retain(|entry| match entry.key.as_str() {
                settings::RAISED_POWER => raises,
                settings::POWER_MODE => raises && resolved.settings.driver.raised_power,
                _ => true,
            });
            let neural = driver.neural_gpu(&resolved.settings, &gpus);
            let preview = preview::stage(&resolved.settings, &driver, &gpus);
            Loaded {
                neural_candidate: neural.is_some(),
                neural_installed: pengvin_gpu::vk::dlssnr::installed(&resolved.settings.paths.dlssnr(), neural.is_some_and(driver::rdna3)),
                native_dlss: files.native,
                installs: [shared::UPSCALER, shared::FRAME_GENERATION].map(|key| (key, installs(key, &resolved.settings, &files))),
                no_dlss: (resolved.settings.display.upscaler == Upscaler::Dlss
                    && driver.dlss_refusal(&resolved.settings, &files, pengvin_gpu::vk::ngx::core_available()).is_some())
                .then(|| driver.dlss_asks(&resolved.settings)),
                now,
                preview,
                nvk_on_nvidia,
                nvk_rebar_off,
                way_back: driver.mesa(&resolved.settings) == Some(pengvin_core::mesa::Driver::Nvk)
                    && !nvk_on_nvidia
                    && nouveau::way_back(&gpus),
                slower_without: (preview == Some(Stage::Switch)).then(|| nouveau::slower_without(&gpus)).flatten(),
                entries,
                resettable,
                inherited_monitor,
                graphics,
                plan: Plan::inspect(&resolved.settings, &resolved.file, &driver, bus.as_ref()).map(|(_, mut notes)| {
                    if !notes.iter().any(|note| matches!(note, Note::Memory)) {
                        notes.extend(memory_refused());
                    }
                    notes
                }),
                bus,
                components: setup::status(&resolved.settings, &Driver::preferred(&resolved.settings, &gpus)),
                last: record::last(&resolved.settings.paths.logs),
                nvidia_waits: resolved.settings.driver.vulkan == settings::Vulkan::Nvk
                    && driver.selected_gpu(&resolved.settings, &gpus).and_then(driver::kernel_driver).as_deref() == Some("nouveau"),
                driver,
                resolved,
            }
        });
        Self {
            repair: loaded.is_err().then(|| {
                let path = file.map_or_else(pengvin_core::paths::config_file, Path::to_path_buf);
                let text = std::fs::read_to_string(path).ok()?;
                let (key, _) = settings::repair_line(&text)?;
                Some((key, text))
            }).flatten(),
            played: crate::playtime::overall(),
            achievements: pengvin_win32::achievements::list_for_profile(profile.as_deref()),
            profile,
            requested: file.map(Path::to_path_buf),
            loaded,
            installed: install::installed(),
            runs_installed: install::runs_installed(),
            wayland_mailbox: pengvin_gpu::vk::swapchain::probe_wayland_mailbox(),
            connectors,
        }
    }

    pub fn file(&self) -> PathBuf {
        match &self.loaded {
            Ok(loaded) => loaded.resolved.file.clone(),
            Err(_) => self.requested.clone().unwrap_or_else(pengvin_core::paths::config_file),
        }
    }

    pub fn own(&self) -> Source {
        self.profile.clone().map_or(Source::File, Source::Profile)
    }

    pub fn profiles(&self) -> Vec<String> {
        let mut names = match &self.loaded {
            Ok(loaded) => loaded.resolved.profiles.clone(),
            Err(_) => self.profile.clone().into_iter().collect(),
        };
        names.sort();
        names
    }

    pub fn entry(&self, key: &str) -> Option<&Entry> {
        self.loaded.as_ref().ok()?.entries.iter().find(|entry| entry.key == key)
    }

    /// Whether the open profile sets `key` itself, rather than inherits it.
    pub fn sets(&self, key: &str) -> bool {
        let own = self.own();
        self.loaded.iter().flat_map(|loaded| loaded.resolved.entries()).any(|entry| entry.key == key && entry.source == own)
    }

    /// The keys that pick the driver, where the open profile can leave it to PengVIn again: a name in `driver.env`
    /// that it inherits can't be taken out of it.
    pub fn driver_picks(&self) -> Option<Vec<String>> {
        let picks = self.loaded.as_ref().ok()?.resolved.settings.driver.picks();
        (!picks.is_empty() && picks.iter().all(|key| key == "driver.vulkan" || self.sets(key))).then_some(picks)
    }

    /// What Auto is called here. None where there is no Vulkan driver to pick.
    pub fn automatic_driver(&self) -> Option<&str> {
        let Shape::Choice { options, .. } = &self.entry("driver.vulkan")?.shape else { return None };
        options.iter().find(|option| option.value.as_str() == Some("auto")).map(|option| &*option.label)
    }

    pub fn reset(&self, group: &str) -> Vec<String> {
        let own = self.own();
        self.loaded
            .iter()
            .filter(|_| layout::graphics(group))
            .flat_map(|loaded| loaded.resolved.entries())
            .filter(|entry| entry.source == own && self::group(entry) == group && !hidden(&entry.key))
            .filter(|entry| group != layout::GRAPHICS || section(entry).1 != "Window")
            .map(|entry| entry.key)
            .collect()
    }

    /// The value to write for `need`: for Ray Reconstruction the first preset that the installed files offer.
    pub fn meets(&self, need: Need) -> Option<toml::Value> {
        need.value().or_else(|| match &self.entry(shared::RECONSTRUCTION)?.shape {
            Shape::Choice { options, .. } if need.key() == shared::RECONSTRUCTION => {
                options.iter().map(|option| &option.value).find(|value| value.as_str() != Some("off")).cloned()
            }
            _ => None,
        })
    }

    pub fn groups(&self, diagnostics: bool) -> Vec<&'static str> {
        let mut groups = Vec::new();
        for entry in self.loaded.iter().flat_map(|loaded| &loaded.entries) {
            if (diagnostics || !entry.diagnostic) && !groups.contains(&entry.group) {
                groups.push(entry.group);
            }
        }
        groups.sort_by_key(|name| layout::GROUPS.iter().position(|group| group == name).unwrap_or(layout::GROUPS.len()));
        groups
    }
}

fn resettable(resolved: &Resolved, values: &settings::Values, graphics: &[graphics_ui::Row]) -> BTreeSet<String> {
    let own = resolved.profile.clone().map_or(Source::File, Source::Profile);
    let mut keys: BTreeSet<String> = graphics.iter().filter(|row| row.resettable()).map(|row| row.entry.key.clone()).collect();
    for entry in &values.current {
        if entry.source != own || graphics.iter().any(|row| row.entry.key == entry.key) {
            continue;
        }
        let under = values.inherited.iter().find(|under| under.key == entry.key).and_then(|under| under.value.as_ref());
        let differs = match (entry.value.as_ref(), under) {
            (Some(value), Some(under)) => !graphics_ui::same(value, under),
            (value, under) => value.is_some() || under.is_some(),
        };
        if differs {
            keys.insert(entry.key.clone());
        }
    }
    // A reset of it takes its parts back too.
    if settings::POPULATION_PARTS.iter().any(|part| keys.contains(*part)) {
        keys.insert(shared::POPULATION.to_owned());
    }
    keys
}

/// A setting's group from the layout; a diagnostic one keeps its section's.
pub(super) fn group(entry: &Entry) -> &'static str {
    layout::find(&entry.key).map_or(entry.group, |(row, _)| row.group)
}

/// Whether the launcher never shows the setting, so resetting its page must leave it alone.
fn hidden(key: &str) -> bool {
    layout::find(key).is_some_and(|(row, _)| row.ui == layout::Ui::Hidden)
}

/// Whether an upscaling row belongs to the upscaler picked now.
pub(super) fn suits(key: &str, display: &settings::Display) -> bool {
    match key {
        "display.dlss_preset" | "display.dlss_sharpness" | "display.ray_reconstruction" => display.upscaler == Upscaler::Dlss,
        "display.apex_ray_reconstruction" | "display.apex_sharpness" => display.upscaler == Upscaler::ApexNr,
        "display.fsr4_model" => display.upscaler == Upscaler::Fsr4,
        "display.render_scale" => display.upscaler == Upscaler::Title,
        "display.ray_regeneration" => !display.reconstructs(),
        "display.upscaler_quality" => display.upscaler != Upscaler::Off,
        _ => true,
    }
}

pub(super) fn neural_rendering_issue(supported: bool, installed: bool) -> Option<&'static str> {
    use crate::pengvin_menu::shared::{NeuralIssue, neural_issue};
    neural_issue(supported, installed).map(|issue| match issue {
        NeuralIssue::Gpu => en("Requires an AMD Radeon RX 7000 or RX 9000 card on RADV."),
        NeuralIssue::Model => en("Install DLSSNR-AMD in Graphics Components."),
    })
}

fn entries(resolved: &Resolved, mut entries: Vec<Entry>, connectors: &[pengvin_linux::drm::ConnectorInfo]) -> Vec<Entry> {
    use crate::settings::{FrameGeneration, NeuralLayers, NeuralModel};
    let display = &resolved.settings.display;
    let neural = pengvin_gpu::vk::dlssnr::inspect(&resolved.settings.paths.dlssnr());
    let adjustable = display.neural_rendering && neural.as_ref().is_some_and(|install| install.adjustable);
    let neural_model = neural.as_ref().map(|install| display.neural_model.running(install.models));
    let fsr_gen = display.frame_generation == FrameGeneration::Fsr;
    let mfg = fsr_gen && display.frame_generation_frames.get() >= 3;
    let fsr_motion_on = display.fsr_motion_available()
        && display.fsr_motion != pengvin_gpu::settings::FsrMotion::Off;
    let fsr_paces = display.fsr_paced || fsr_motion_on || mfg || display.hud;
    entries.retain(|entry| match entry.key.as_str() {
        key if hidden(key) => false,
        shared::NEURAL_RENDERING => true,
        shared::NEURAL_MODEL => display.neural_rendering && neural_model.is_some() && NeuralModel::ALL.iter().filter(|model| neural.as_ref().is_some_and(|install| model.installed(install.models))).count() > 1,
        shared::NEURAL_LAYERS => adjustable && neural_model.is_some_and(NeuralModel::optimized),
        shared::NEURAL_STYLE_GRADE => adjustable && display.neural_style != settings::NeuralStyle::Standard,
        shared::NEURAL_GRADE_ACCELERATION => adjustable && display.neural_style != settings::NeuralStyle::Standard && display.neural_style_grade,
        shared::NEURAL_SKIN_LINKED => adjustable && display.neural_automatic_mask,
        shared::NEURAL_SKIN_STRUCTURE => adjustable && display.neural_automatic_mask && !display.neural_skin_linked,
        key if key.starts_with("display.neural_") => adjustable,
        "display.anti_aliasing" => display.upscaler == Upscaler::Off,
        "display.fsr_sharpness" => matches!(display.upscaler, Upscaler::Fsr4 | Upscaler::Fsr3),
        "display.frame_generation_guard" => display.frame_generation != FrameGeneration::Off,
        "display.frame_warp" => display.supports_frame_warp() && resolved.settings.input.keyboard_mouse,
        shared::XEFG_ASYNC => display.frame_generation == FrameGeneration::Xefg && resolved.settings.dev.compute_lanes,
        shared::FRAME_CATCH_UP => display.frame_generation != FrameGeneration::Off && (!fsr_gen || fsr_paces),
        "display.fsr_graphics_present" => fsr_gen && fsr_paces,
        "display.fsr_paced" => fsr_gen && !mfg && !display.hud && !fsr_motion_on,
        "display.fsr_motion" => display.fsr_motion_available(),
        "display.mfg_lean" | "display.mfg_decisive" => mfg,
        "discord.custom_icon" | "discord.custom_small_icon" => {
            resolved.settings.discord.icon == settings::DiscordIcon::Custom
        }
        _ => true,
    });
    let fsr = display.fidelityfx().preset().is_some();
    for entry in &mut entries {
        entry.group = group(entry);
        match entry.key.as_str() {
            "input.key_binds" => {
                entry.help = match &resolved.settings.input.key_binds {
                    rico::settings::KeyBinds::File(path) if settings::binding_file(path).is_err() => en("File missing or invalid."),
                    _ => "",
                };
            }
            // Auto picks it for the cards it runs on.
            "driver.vulkan" if resolved.settings.driver.vulkan != settings::Vulkan::Radv => {
                if let Shape::Choice { options, .. } = &mut entry.shape {
                    options.retain(|option| option.value.as_str() != Some("radv"));
                }
            }
            "display.render_scale" => entry.help = en("Custom scale for built-in TAAU (0.5 to 1.0)."),
            "game" => entry.help = "",
            shared::FRAME_INTERVAL => {
                let mut options = vec![Choice::new(&Interval::Title, pengvin_core::config::TITLE_DEFAULT)];
                // The launcher's caps and the screen's whole-refresh ones, slowest first, and the one typed in.
                let mut rates: Vec<(String, f64)> = shared::RATES.iter().map(|&(label, ms)| (label.to_owned(), ms)).collect();
                for fps in shared::screen_hz(connectors, display.monitor.as_ref().map(|m| m.as_str())).into_iter().flat_map(shared::refresh_caps) {
                    let ms = 1000.0 / f64::from(fps);
                    if !rates.iter().any(|r| shared::same_interval(Interval::Ms(r.1), Interval::Ms(ms))) {
                        rates.push((format!("{fps} FPS"), ms));
                    }
                }
                if let Interval::Ms(own) = display.frame_interval && !rates.iter().any(|r| shared::same_interval(Interval::Ms(r.1), Interval::Ms(own))) {
                    rates.push((format!("{} FPS", shared::fps(own)), own));
                }
                rates.sort_by(|a, b| b.1.total_cmp(&a.1));
                for (label, ms) in rates {
                    let interval = if shared::same_interval(display.frame_interval, Interval::Ms(ms)) {
                        display.frame_interval
                    } else {
                        Interval::Ms(shared::written_ms(ms))
                    };
                    options.push(Choice::new(&interval, label));
                }
                entry.shape = Shape::Choice { options, open: false };
            }
            shared::NEURAL_RENDERING if neural.as_ref().is_some_and(|install| !install.adjustable) => {
                entry.help = en("Update DLSSNR-AMD in Graphics Components to unlock tuning.");
            }
            shared::NEURAL_MODEL if let Some(install) = &neural => {
                if let Shape::Choice { options, .. } = &mut entry.shape {
                    options.retain(|option| option.value.clone().try_into::<NeuralModel>().is_ok_and(|model| model.installed(install.models)));
                }
                entry.value = neural_model.map(|model| Choice::new(&model, "").value);
                if !install.complete {
                    entry.help = en("Update DLSSNR-AMD in Graphics Components to unlock the optimized models.");
                }
            }
            shared::NEURAL_LAYERS if let (Some(install), Some(model)) = (&neural, neural_model) => {
                if let Shape::Choice { options, .. } = &mut entry.shape {
                    options.retain(|option| option.value.clone().try_into::<NeuralLayers>().is_ok_and(|level| level.offered(install.models, model)));
                }
                entry.value = Some(Choice::new(&display.neural_layers.running(install.models, model), "").value);
            }
            shared::NEURAL_INTENSITY | shared::NEURAL_LOCAL_TONE | shared::NEURAL_LOCAL_STRUCTURE
            | shared::NEURAL_SKIN_STRUCTURE | shared::NEURAL_HISTORY_STRENGTH
            | shared::PERF_HUD_ALPHA | shared::PERF_HUD_BACKGROUND | shared::PERF_HUD_SCALE | shared::HUD_SCALE | shared::LIGHT_BAR_BRIGHTNESS
            | shared::HAPTICS_STRENGTH | shared::POPULATION | shared::POPULATION_PEOPLE | shared::POPULATION_TRAFFIC | shared::POPULATION_PARKED
            | shared::MOUSE_SENSITIVITY | shared::AIM_SENSITIVITY => {
                let steps = match entry.key.as_str() {
                    shared::PERF_HUD_ALPHA => Shape::Slider { min: 0.1, max: 1.0, step: 0.05 },
                    shared::PERF_HUD_BACKGROUND => Shape::Slider { min: 0.0, max: 1.0, step: 0.05 },
                    shared::PERF_HUD_SCALE => Shape::Slider { min: 0.5, max: 2.0, step: 0.05 },
                    shared::MOUSE_SENSITIVITY | shared::AIM_SENSITIVITY => Shape::Slider { min: 0.1, max: 3.0, step: 0.1 },
                    _ => entry.shape.clone(),
                };
                let title = &resolved.settings.title;
                if settings::POPULATION_PARTS.contains(&entry.key.as_str()) && entry.value.is_none() {
                    entry.value = Some(Choice::new(&title.population, "").value);
                }
                entry.value = entry.value.as_ref().map(graphics_ui::shortest);
                entry.shape = percent_choices(&steps, entry.value.as_ref());
                if entry.key == shared::POPULATION && title.population_custom() {
                    entry.value = None;
                }
                match entry.key.as_str() {
                    shared::PERF_HUD_ALPHA => entry.help = en("Level default is 90% in Ultra, 100% otherwise."),
                    shared::PERF_HUD_BACKGROUND => entry.help = en("The figures stay as opaque as the overlay."),
                    _ => {}
                }
            }
            shared::LIGHT_BAR_COLOR => {
                entry.help = en("Follow the title or choose a color. Right-click to type a color code.");
                if let (Shape::Choice { options, .. }, Some(value)) = (&mut entry.shape, &entry.value)
                    && !options.iter().any(|option| option.value == *value)
                {
                    options.push(Choice::new(value, plain(value)));
                }
            }
            "display.frame_latency" => {
                let options = [1u32, 2].iter().map(|frames| Choice::new(frames, frames.to_string())).collect();
                entry.shape = Shape::Choice { options, open: false };
            }
            "display.output" => {
                let monitor = display.monitor.as_ref().map(|monitor| monitor.as_str());
                let aspect = crate::pengvin_menu::config::aspect_ratio_value(display.aspect_ratio.row())
                    .or_else(|| {
                        let screen = connectors.iter().filter(|c| monitor.is_none_or(|name| c.name.eq_ignore_ascii_case(name))).find_map(|c| c.mode.as_ref())?;
                        Some(f32::from(screen.width) / f32::from(screen.height))
                    })
                    .unwrap_or(16.0 / 9.0);
                if let Shape::Choice { options, .. } = &mut entry.shape {
                    use pengvin_game::resolution::Output;
                    let mut sizes = shared::sizes(display.aspect_ratio, aspect);
                    if let Some(Output::Size(width, height)) = display.output && !sizes.contains(&(width, height)) {
                        sizes.push((width, height));
                    }
                    sizes.sort_by_key(|&(width, height)| (u64::from(width) * u64::from(height), width));
                    *options = sizes.iter().map(|&(w, h)| Choice::new(&Output::Size(w, h), format!("{w} × {h}"))).collect();
                }
            }
            shared::GAMMA => entry.shape = whole_steps(&entry.shape, None, |step| step.to_string()),
            key if key.starts_with("display.fov_") => {
                let current = entry.value.as_ref().and_then(toml::Value::as_integer);
                entry.shape = whole_steps(&entry.shape, current, |deg| format!("{deg}°"));
            }
            shared::UPSCALER => {
                let selected = display.upscaler;
                entry.value = Some(Choice::new(&selected, "").value);
                entry.help = en("Draws fewer pixels, then rebuilds the full picture.");
                // Also with d4r's files in place: they don't make it run.
                if selected == Upscaler::Dlss && let Some(why) = setup::dlss_refusal(&resolved.settings) {
                    entry.help = why;
                }
            }
            "display.ray_reconstruction" => {
                let files = setup::dlss_files(&resolved.settings);
                if let Shape::Choice { options, .. } = &mut entry.shape {
                    options.retain(|option| {
                        option.value.clone().try_into::<Reconstruction>().is_ok_and(|choice| {
                            choice.active().is_none_or(|preset| {
                                files.supports(preset) && (!files.native || !preset.legacy_ray())
                            })
                        })
                    });
                }
                entry.help = en("After restart, reduces ray tracing noise on GeForce RTX or RDNA 2 and newer.");
            }
            "display.dlss_preset" if display.ray_reconstruction.active().is_some() => entry.title = en("Fallback DLSS Preset").into(),
            // It runs at its named steps only.
            shared::REGENERATION_QUALITY => entry.value = Some(Choice::new(&display.regeneration_quality.named(), "").value),
            shared::UPSCALER_QUALITY => {
                if display.upscaler == Upscaler::Title {
                    entry.shape = Fsr4Preset::choices(display.upscaler);
                    let named = display.upscaler_quality.named();
                    let runs = if named.runs_on(display.upscaler) { named } else { Fsr4Preset::Performance };
                    entry.value = Some(Choice::new(&runs, "").value);
                } else if let (Fsr4Preset::Custom(_), Shape::Choice { options, .. }) = (display.upscaler_quality, &mut entry.shape) {
                    let after = Fsr4Preset::ALL.iter().filter(|preset| preset.scale() > display.upscaler_quality.scale()).count();
                    options.insert(after, Choice::new(&display.upscaler_quality, display.upscaler_quality.label(display.upscaler)));
                }
                entry.help = match display.upscaler {
                    Upscaler::Title if display.render_scale.is_some() => en("Overridden by Render Scale."),
                    Upscaler::Title if !resolved.settings.title.menu => en("Requires the PengVIn page in the pause menu."),
                    _ => en("Lower is faster and blurrier."),
                };
            }
            shared::FRAME_GENERATION => {
                if let Shape::Choice { options, .. } = &mut entry.shape {
                    options.retain(|option| fsr || option.value.as_str() == Some("off"));
                }
                entry.help = en("Smoother motion, slightly more latency.");
            }
            "display.frame_generation_frames" => {
                entry.title = en("Multiplier").into();
                let labels = ["2×","3×","4×","5×","6×"];
                let count = if fsr_gen { 4 } else { labels.len() };
                if fsr_gen {
                    entry.value = Some(i64::from(display.frame_generation_frames.get()).min(count as i64 + 1).into());
                }
                entry.shape = Shape::Choice { open:false, options: labels[..count].iter().enumerate()
                    .map(|(i,label)| Choice::new(&(i+2),*label)).collect() };
                entry.help = en("Shown frames for each rendered one.");
            }
            _ => {}
        }
    }
    entries.retain(|entry| !matches!(entry.key.as_str(), "dev.title_set" | "dev.audio_capture"));
    entries
}

pub fn frame_interval(raw: &str) -> Result<toml::Value, &'static str> {
    let error = en("Enter a frame rate from 1 to 1,000 FPS, or 0 for uncapped.");
    let rate = raw.parse::<f64>().map_err(|_not_a_number| error)?;
    if rate == 0.0 {
        return Ok(toml::Value::Float(0.0));
    }
    if !(1.0..=1000.0).contains(&rate) {
        return Err(error);
    }
    Ok(toml::Value::Float(1000.0 / rate))
}

pub fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

pub fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

pub fn strings(items: impl IntoIterator<Item = impl AsRef<str>>) -> ModelRc<SharedString> {
    model(items.into_iter().map(s).collect())
}

pub fn imported_saves(done: &pengvin_hle::modules::ImportedSaves) -> Result<String, String> {
    let saves = |n: usize| if n == 1 { super::said(en("1 save"), &[]) } else { super::said(en("{count} saves"), &[("count", &n.to_string())]) };
    let backup = done.kept.as_deref().map(|kept| super::said(en(" Backup: {folder}"), &[("folder", &short(kept))])).unwrap_or_default();
    match (done.imported, done.unchanged, done.failed) {
        (0, 0, 0) => Err(en("No saves in that folder.").to_owned()),
        (0, _, 0) => Ok(en("These saves are already here.").to_owned()),
        (0, _, failed) => Err(super::said(en("Couldn’t import {saves}."), &[("saves", &saves(failed))])),
        (imported, _, 0) => Ok(super::said(en("Imported {saves}."), &[("saves", &saves(imported))]) + &backup),
        (imported, _, failed) => Err(super::said(
            en("Imported {saves}. Couldn’t import {count}."),
            &[("saves", &saves(imported)), ("count", &failed.to_string())],
        ) + &backup),
    }
}

pub fn short(path: &Path) -> String {
    match path.strip_prefix(pengvin_core::paths::home()) {
        Ok(rest) if !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// A check's text with every path in it made short: the home folder as `~` and the middle of a long path left
/// out, so the sentence wraps between words instead of inside a path.
pub fn readable(text: &str, home: &Path) -> String {
    text.split(' ').map(|word| readable_word(word, home)).collect::<Vec<_>>().join(" ")
}

fn readable_word(word: &str, home: &Path) -> String {
    let end = word.trim_end_matches([':', ',', ';', '.', ')']).len();
    let (path, tail) = word.split_at(end);
    if !path.starts_with('/') {
        return word.to_owned();
    }
    let path = match Path::new(path).strip_prefix(home) {
        Ok(rest) if home != Path::new("/") && !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.to_owned(),
    };
    let parts: Vec<&str> = path.split('/').collect();
    if path.chars().count() <= 32 || parts.len() <= 4 {
        return format!("{path}{tail}");
    }
    // Its first part (`~` or the root's empty name) and its last two.
    format!("{}/…/{}{tail}", parts[0], parts[parts.len() - 2..].join("/"))
}

pub(super) fn plain(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The first choice of a list whose setting can be unset, and what unset means there.
pub fn unset_choice(key: &str) -> Option<&'static str> {
    match key {
        shared::PERF_HUD_ALPHA => Some(en("Level default")),
        shared::GAMMA => Some(pengvin_core::config::TITLE_DEFAULT),
        shared::OUTPUT => Some(shared::match_monitor()),
        _ if key.starts_with("display.fov_") => Some(pengvin_core::config::TITLE_DEFAULT),
        _ => None,
    }
}

fn label(entry: &Entry) -> String {
    let Some(value) = &entry.value else {
        return match entry.key.as_str() {
            shared::POPULATION => en("Custom"),
            key => unset_choice(key).unwrap_or(en("Unset")),
        }
        .to_owned();
    };
    if entry.key.starts_with("graphics.") {
        return graphics_ui::label(entry, value);
    }
    if let Shape::Choice { options, .. } = &entry.shape
        && let Some(option) = options.iter().find(|option| option.value == *value)
    {
        return option.label.to_string();
    }
    if entry.key == shared::FRAME_INTERVAL && let Some(ms) = value.as_float() {
        return format!("{} FPS", shared::fps(ms));
    }
    match value {
        toml::Value::Boolean(true) => en("On").into(),
        toml::Value::Boolean(false) => en("Off").into(),
        _ => plain(value),
    }
}

pub(super) fn disk_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1 << 20 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else if bytes < 1 << 30 {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    } else {
        format!("{:.1} GiB", bytes as f64 / 1073741824.)
    }
}

pub(super) fn bytes(count: u64) -> String {
    match count {
        0 => "empty".to_owned(),
        1..1024 => format!("{count} B"),
        1024..1_048_576 => format!("{} KB", count / 1024),
        _ => format!("{:.1} MB", count as f64 / 1_048_576.0),
    }
}

/// Time played as Steam words it, "12.4 hours" or "35 minutes": in English with the number apart for its `{count}`.
pub fn played(seconds: u64) -> (&'static str, String) {
    match seconds {
        0..60 => (en("None yet"), String::new()),
        60..120 => (en("1 minute"), String::new()),
        120..3600 => (en("{count} minutes"), (seconds / 60).to_string()),
        _ => (en("{count} hours"), format!("{:.1}", seconds as f64 / 3600.0)),
    }
}

pub(super) fn local_day(at: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&at, &mut tm) };
    (at + tm.tm_gmtoff).div_euclid(86_400)
}

/// "Today", "Yesterday", or the date `date` writes; `last` and `now` are Unix times, compared as local days.
pub fn played_last(last: i64, now: i64, date: impl Fn(i64) -> String) -> String {
    if last == 0 {
        return en("Never").to_owned();
    }
    match local_day(now) - local_day(last) {
        0 => en("Today").to_owned(),
        1 => en("Yesterday").to_owned(),
        _ => date(last),
    }
}

pub(super) fn ago(when: SystemTime) -> String {
    let seconds = when.elapsed().map(|passed| passed.as_secs()).unwrap_or(0);
    match seconds {
        0..=89 => said(en("just now"), &[]),
        90..=5399 => said(en("{count} minutes ago"), &[("count", &((seconds + 30) / 60).to_string())]),
        5400..=129_599 => said(en("{count} hours ago"), &[("count", &((seconds + 1800) / 3600).to_string())]),
        _ => said(en("{count} days ago"), &[("count", &((seconds + 43_200) / 86_400).to_string())]),
    }
}

pub fn profiles(snapshot: &Snapshot) -> Vec<ProfileItem> {
    let colour = |index: usize| {
        let rgb = PROFILE_COLOURS[index % PROFILE_COLOURS.len()];
        Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
    };
    let explicit = |name: Option<&str>| {
        let counts = snapshot.loaded.as_ref().ok().map(|loaded| &loaded.resolved.explicit);
        counts.and_then(|counts| counts.get(&name.map(str::to_owned))).map_or(0, |count| *count as i32)
    };
    let default = ProfileItem {
        name: s("default"),
        colour: colour(0),
        active: snapshot.profile.is_none(),
        overrides: explicit(None),
    };
    let named = snapshot.profiles().into_iter().enumerate().map(|(index, name)| ProfileItem {
        colour: colour(index + 1),
        active: snapshot.profile.as_deref() == Some(&name),
        overrides: explicit(Some(&name)),
        name: s(name),
    });
    std::iter::once(default).chain(named).collect()
}

/// The Settings group that shows a key, and whether it is a diagnostic one.
pub fn group_of<'a>(entries: &'a [Entry], key: &str) -> Option<(&'a str, bool)> {
    entries.iter().find(|entry| entry.key == key).map(|entry| (entry.group, entry.diagnostic))
}

/// What Auto is called on an NVIDIA card.
pub const NVK_ON_NOUVEAU: &str = en("NVK on Nouveau");

pub const RADV_MISSING: &str = en("Install Patched RADV in Graphics Components.");

pub fn driver_refusal(loaded: &Loaded) -> Option<&'static str> {
    missing_driver(&loaded.resolved.settings, &loaded.driver)
}

pub(super) fn missing_driver(settings: &settings::Settings, driver: &Driver) -> Option<&'static str> {
    if matches!(settings.driver.vulkan, settings::Vulkan::Manifest { .. }) || driver.icd.as_ref()?.is_file() {
        return None;
    }
    Some(match driver.mesa(settings)? {
        pengvin_core::mesa::Driver::Radv => RADV_MISSING,
        pengvin_core::mesa::Driver::Nvk => en("Install Patched NVK in Graphics Components."),
        pengvin_core::mesa::Driver::Anv => en("Install Patched ANV in Graphics Components."),
    })
}

pub fn rebuild_refusal(loaded: &Loaded, kind: &str, message: &str) -> Option<String> {
    let text = match kind {
        "fetch" => en("Couldn’t download {driver}"),
        "build" => en("Couldn’t build {driver}"),
        _ => return None,
    };
    if !message.starts_with("mesa: ") {
        return None;
    }
    let driver = loaded.driver.mesa(&loaded.resolved.settings)?;
    Some(said(text, &[("driver", driver.title())]))
}

pub fn checks(snapshot: &Snapshot) -> Vec<CheckItem> {
    let check = |title: &str, detail: String, mark: Mark, action: CheckAction| CheckItem {
        title: s(title),
        detail: s(detail),
        detail_value: SharedString::default(),
        mark,
        action,
        parts: ModelRc::default(),
        command: SharedString::default(),
    };
    let home = pengvin_core::paths::home();
    let loaded = match &snapshot.loaded {
        Ok(loaded) => loaded,
        Err(failure) => {
            let Some((key, _)) = &snapshot.repair else {
                return vec![check("config.toml", readable(failure.message(), &home), Mark::Problem, CheckAction::Settings)];
            };
            let mut item = check("config.toml", en("Invalid setting: {key}").to_owned(), Mark::Problem, CheckAction::Settings);
            item.detail_value = s(key);
            return vec![item];
        }
    };
    let settings = &loaded.resolved.settings;
    let unpick = match snapshot.driver_picks() {
        Some(_) if snapshot.automatic_driver() == Some(NVK_ON_NOUVEAU) => CheckAction::NvkOnNouveau,
        Some(_) => CheckAction::AutomaticDriver,
        None => CheckAction::None,
    };
    let problems: &[Failure] = loaded.plan.as_ref().err().map_or(&[], Vec::as_slice);
    let mut checks: Vec<CheckItem> = problems.iter().map(|problem| {
        if matches!(problem, Failure::Driver(_)) && let Some(version) = loaded.driver.outdated(settings) {
            let mut item = check(settings::title("driver.vulkan"), en("NVIDIA {version} is too old. Install 615 or newer.").to_owned(), Mark::Problem, unpick);
            item.detail_value = s(version);
            return item;
        }
        if matches!(problem, Failure::Driver(_)) && let Some(version) = loaded.driver.unfit_modules(settings) {
            let mut item = check(settings::title("driver.vulkan"), en("Needs NVIDIA’s open kernel modules 620 or 621, not {version}.").to_owned(), Mark::Problem, unpick);
            item.detail_value = s(version);
            return item;
        }
        if matches!(problem, Failure::Driver(_)) && let Some(why) = loaded.driver.unfit_card(settings) {
            return check(settings::title("driver.vulkan"), why.to_owned(), Mark::Problem, unpick);
        }
        if matches!(problem, Failure::Driver(_)) && loaded.driver.lacks_manifest(settings) {
            let why = en("NVIDIA’s driver has no Vulkan file on this PC. Reinstall the driver.");
            return check(settings::title("driver.vulkan"), why.to_owned(), Mark::Problem, CheckAction::None);
        }
        let (title, detail, action) = match problem {
            Failure::Game(_) => {
                let detail = match &settings.game {
                    None => en("Requires game_scarlett_master.exe and shaders.rpf.").to_owned(),
                    Some(path) if !path.is_dir() => short(path),
                    Some(_) => readable(problem.message(), &home),
                };
                (settings::title("game"), detail, CheckAction::ChooseGame)
            }
            Failure::Config(message) if let Some(why) = message.strip_prefix("input.key_binds: ") => {
                (settings::title("input.key_binds"), why.to_owned(), CheckAction::Bindings)
            }
            Failure::Driver(_) if loaded.driver.mesa(settings) == Some(pengvin_core::mesa::Driver::Nvk) => {
                (settings::title("driver.vulkan"), en("Patched NVK not installed.").to_owned(), CheckAction::Setup)
            }
            Failure::Driver(_) if loaded.driver.mesa(settings) == Some(pengvin_core::mesa::Driver::Anv) => {
                (settings::title("driver.vulkan"), en("Patched ANV not installed.").to_owned(), CheckAction::Setup)
            }
            Failure::Driver(_) if loaded.driver.icd.as_deref() == Some(settings.paths.radv_icd().as_path()) => {
                (settings::title("driver.vulkan"), en("Patched RADV not installed.").to_owned(), CheckAction::Setup)
            }
            Failure::Driver(_) => (settings::title("driver.vulkan"), readable(problem.message(), &home), CheckAction::None),
            _ => ("PengVIn", readable(problem.message(), &home), CheckAction::None),
        };
        check(title, detail, Mark::Problem, action)
    }).collect();
    // Not from the plan's notes: with d4r's files in place there is nothing to install, and it still can't run.
    let no_dlss = loaded.no_dlss.filter(|_| loaded.plan.is_ok());
    if let Some(asks) = no_dlss {
        let (detail, action) = if asks {
            (en("Needs a file from NVIDIA. The title starts with FSR."), CheckAction::Setup)
        } else {
            (en("Can't run here. The title starts with FSR."), CheckAction::None)
        };
        checks.push(check(Step::Dlss.title(), detail.to_owned(), Mark::Note, action));
    }
    for note in loaded.plan.iter().flatten() {
        let (title, detail, action) = match note {
            Note::Graphics(Step::Mesa, _) if loaded.driver.mesa(settings) == Some(pengvin_core::mesa::Driver::Nvk) => {
                (settings::title("driver.vulkan"), en("Patched NVK rebuilds before launch."), CheckAction::Setup)
            }
            Note::Graphics(Step::Mesa, _) if loaded.driver.mesa(settings) == Some(pengvin_core::mesa::Driver::Anv) => {
                (settings::title("driver.vulkan"), en("Patched ANV rebuilds before launch."), CheckAction::Setup)
            }
            Note::Graphics(Step::Mesa, _) => (settings::title("driver.vulkan"), en("Patched RADV rebuilds before launch."), CheckAction::Setup),
            Note::Graphics(Step::Dlss, _) if no_dlss.is_some() => continue,
            Note::Graphics(step, _) => (step.title(), en("Installs before launch."), CheckAction::Setup),
            Note::Hud => ("MangoHud", en("Overlay not installed."), CheckAction::None),
            Note::HudCrashed => ("MangoHud", en("It closed the title last time."), CheckAction::Mangohud),
            Note::Memory => (en("Memory limit unavailable"), en("Requires systemd-run."), CheckAction::None),
            Note::MemoryRefused(_) => (en("Memory limit unavailable"), en("Refused by systemd, see the log."), CheckAction::None),
            Note::Settings(message) => (en("Settings"), message.as_str(), CheckAction::None),
            Note::PageTables(_) => (
                "amdgpu.vm_update_mode",
                en("Makes the title stutter. Remove it from the kernel command line."),
                CheckAction::None,
            ),
            // The last row, below the card's.
            Note::SlowClock(..) => continue,
            Note::Module(_) => (Step::Nouveau.title(), en("From another PengVIn version."), CheckAction::Setup),
            // Home shows resizable BAR in the card's row, read from the same bus as this note.
            Note::Rebar(_) => continue,
            Note::Files(..) => continue,
            Note::DamagedFiles(files, _) => match files.as_slice() {
                [only] => {
                    let name = only.rsplit('/').next().unwrap_or(only);
                    checks.push(check(
                        name,
                        en("Damaged or incomplete. Restore it from the original files.").to_owned(),
                        Mark::Note,
                        CheckAction::None,
                    ));
                    continue;
                }
                many => {
                    let mut item = check(
                        en("Title files"),
                        en("{count} files are damaged or incomplete. Restore them from the original files.").to_owned(),
                        Mark::Note,
                        CheckAction::None,
                    );
                    item.detail_value = s(many.len().to_string());
                    checks.push(item);
                    continue;
                }
            },
            Note::Bink(_) => ("Bink2Scarlett.dll", en("Not the original file. The title may not start."), CheckAction::None),
            Note::Runtime(dll, Some(version), _) => {
                let detail = en(
                    "Version {version}, not the title’s own. Restore it from the original files.",
                );
                let mut item = check(*dll, detail.to_owned(), Mark::Note, CheckAction::None);
                item.detail_value = s(version);
                checks.push(item);
                continue;
            }
            Note::Runtime(dll, None, _) => (
                *dll,
                en("Not the original file. The title may not start."),
                CheckAction::None,
            ),
            Note::Controller(pad) => {
                let mut item = check(&pad.name, en("{problem}. Run this, then reconnect the controller.").to_owned(), Mark::Note, CheckAction::None);
                item.detail_value = s(&pad.off);
                item.command = s(pad.command());
                checks.push(item);
                continue;
            }
            Note::DualSenseHid => (en("Controller access"), note.message(), CheckAction::None),
            Note::DualSenseEncoder => ("Opus", note.message(), CheckAction::None),
            Note::DualSenseOpus => {
                use setup::tool::OpusInstall;
                let (detail, command) = match setup::tool::opus() {
                    OpusInstall::Host(command) => {
                        (en("Install Opus for DualSense Bluetooth audio and haptics."), command.to_owned())
                    }
                    OpusInstall::Container(command) => match install::distrobox_command(command) {
                        Some(command) => (en("Run this on the host for DualSense Bluetooth audio and haptics."), command),
                        None => (en("Run this inside PengVIn's container for DualSense Bluetooth audio and haptics."), command.to_owned()),
                    },
                    OpusInstall::Image => {
                        (en("Run PengVIn in a Distrobox with libopus.so.0 for DualSense Bluetooth audio and haptics."), String::new())
                    }
                    OpusInstall::Unknown => {
                        (en("Install libopus.so.0 where PengVIn runs for DualSense Bluetooth audio and haptics."), String::new())
                    }
                };
                let mut item = check("Opus", detail.to_owned(), Mark::Note, CheckAction::None);
                item.command = s(command);
                checks.push(item);
                continue;
            }
            Note::GpuDump(rule) => {
                let mut item = check(
                    en("GPU crash dump"),
                    en("Blocked by the system. Run this to save the next one.").to_owned(),
                    Mark::Note,
                    CheckAction::None,
                );
                item.command = s(crate::run::plan::rule_command(rule));
                checks.push(item);
                continue;
            }
        };
        checks.push(check(title, detail.to_owned(), Mark::Note, action));
    }
    if !problems.iter().any(|problem| matches!(problem, Failure::Game(_)))
        && let Some(game) = &settings.game
    {
        let lacking = loaded.plan.iter().flatten().find_map(|note| match note {
            Note::Files(lacking, _) => Some(*lacking),
            _ => None,
        });
        checks.push(match lacking {
            Some(1) => check(settings::title("game"), en("1 file missing.").to_owned(), Mark::Note, CheckAction::None),
            Some(lacking) => {
                let mut item = check(settings::title("game"), en("{count} files missing.").to_owned(), Mark::Note, CheckAction::None);
                item.detail_value = s(lacking.to_string());
                item
            }
            None => check(settings::title("game"), short(game), Mark::Ok, CheckAction::None),
        });
    }
    let driver_runs = !problems.iter().any(|problem| matches!(problem, Failure::Driver(_)));
    // NVIDIA's kernel driver keeps a part of the CPU's window for every title page on the card, and the title stops
    // when the window is full.
    if driver_runs && loaded.nvk_rebar_off && !settings.driver.overrides_icd() {
        let detail = en("The title may not start with this driver while Resizable BAR is off.");
        checks.push(check(settings::title("driver.vulkan"), detail.to_owned(), Mark::Note, unpick));
    } else if driver_runs
        && !loaded.plan.iter().flatten().any(|note| matches!(note, Note::Graphics(Step::Mesa, _)))
    {
        let picks = settings.driver.picks();
        checks.push(match picks.first().filter(|_| loaded.preview == Some(Stage::Picked)) {
            Some(key) => {
                let mut item = check(settings::title("driver.vulkan"), en("{setting} keeps you on NVIDIA’s own driver.").to_owned(), Mark::Note, unpick);
                item.detail_value = s(key);
                item
            }
            None => {
                let (driver, mark) = match loaded.nvk_on_nvidia {
                    true => (en("Experiment: NVK on NVIDIA’s kernel driver. Slower than on Nouveau so far."), Mark::Note),
                    false if loaded.nvidia_waits => (en("Nouveau is running."), Mark::Note),
                    false => match loaded.preview.and_then(still_to_go) {
                        Some(left) => (left, Mark::Note),
                        None => driver(loaded.driver.family),
                    },
                };
                let action = if loaded.preview_driver() { CheckAction::NvidiaDriver } else { CheckAction::None };
                check(settings::title("driver.vulkan"), driver.to_owned(), mark, action)
            }
        });
    }
    checks.extend(loaded.bus.as_ref().map(card));
    checks.extend(loaded.plan.iter().flatten().find_map(|note| {
        let Note::SlowClock(source, _) = note else { return None };
        let detail = en("Linux is using a slow clock ({clock}), which lowers the frame rate.").to_owned();
        let mut item = check(en("System Clock"), detail, Mark::Note, CheckAction::None);
        item.detail_value = s(source);
        Some(item)
    }));
    checks
}

/// The Vulkan driver row.
fn driver(family: settings::Family) -> (&'static str, Mark) {
    match family {
        settings::Family::Radv => ("RADV", Mark::Ok),
        settings::Family::Nvidia => ("NVK", Mark::Ok),
        settings::Family::Intel => (en("Intel preview: expect crashes, broken graphics and low frame rates."), Mark::Note),
    }
}

/// The card's row: resizable BAR and PCIe lanes. Either one short makes it a warning that opens to the fix.
fn card(bus: &Bus) -> CheckItem {
    let bar = bus.rebar().map(|on| if on { en("Resizable BAR on") } else { en("Resizable BAR off") });
    let narrowed = |text: &str, lanes: u32, max: u32| said(text, &[("lanes", &lanes.to_string()), ("max", &max.to_string())]);
    let lanes = match (bus.narrowed, bus.lanes) {
        (Some((lanes, max)), _) if intended(bus) => Some(narrowed(en("PCIe x{lanes} of x{max}, split with the second card"), lanes, max)),
        (Some((lanes, max)), _) => Some(narrowed(en("PCIe x{lanes} of x{max}"), lanes, max)),
        (None, lanes) => lanes.map(|lanes| format!("PCIe x{lanes}")),
    };
    let mut short = Vec::new();
    if bus.rebar() == Some(false) {
        let detail = if bus.runs_out() {
            en("The title will run out of GPU memory. In the BIOS, turn on Above 4G Decoding and Re-Size BAR, and turn off CSM.")
        } else if !bus.bar_grows() && bus.turing {
            widen_fix(bus)
        } else if !bus.bar_grows() {
            en("Only a VBIOS update can turn it on, so the title runs slower.")
        } else {
            en("The title runs slower without it. In the BIOS, turn on Above 4G Decoding and Re-Size BAR, and turn off CSM.")
        };
        short.push(CheckPart { title: s(en("Resizable BAR off")), detail: s(detail), detail_value: SharedString::default(), mark: Mark::Note });
    }
    if short_of_lanes(bus).is_some() && let Some(lanes) = &lanes {
        let lanes_short = card_lanes(bus);
        let detail = if lanes_short.cause.is_empty() { en("Use the top slot, and check the BIOS for lanes shared with M.2 drives or a second card.") } else { lanes_short.cause };
        short.push(CheckPart { title: s(lanes), detail: s(detail), detail_value: s(lanes_short.cause_value), mark: Mark::Note });
    }
    CheckItem {
        title: s(settings::title("driver.gpu")),
        detail: s(bar.map(|bar| said(bar, &[])).into_iter().chain(lanes).collect::<Vec<_>>().join(" · ")),
        detail_value: SharedString::default(),
        mark: if short.is_empty() { Mark::Ok } else { Mark::Note },
        action: if bus.narrowed.is_some() && bus.link.is_some() { CheckAction::Lanes } else { CheckAction::None },
        parts: model(short),
        command: SharedString::default(),
    }
}

pub fn checks_mark(checks: &[CheckItem], ready: bool) -> Mark {
    if !ready || checks.iter().any(|check| check.mark == Mark::Problem) {
        Mark::Problem
    } else if checks.iter().any(|check| check.mark == Mark::Note) {
        Mark::Note
    } else {
        Mark::Ok
    }
}

/// What an NVIDIA card still needs, in the words of Home's `PreviewNote`.
fn still_to_go(stage: Stage) -> Option<&'static str> {
    Some(match stage {
        Stage::Card => en("Needs a GTX 16, RTX 20, RTX 30, RTX 40 or RTX 50 card."),
        Stage::Kernel => en("Needs Linux 7.2, 7.3 or 7.4."),
        Stage::Firmware => en("Your card needs newer firmware."),
        Stage::Setup => en("Not set up yet."),
        Stage::Update => en("Needs a driver update."),
        Stage::Switch => en("NVIDIA’s own driver is running."),
        Stage::Keep => en("Keep this driver, or your PC restarts with NVIDIA’s."),
        Stage::Picked | Stage::Ready => return None,
    })
}

pub fn headline(snapshot: &Snapshot) -> &'static str {
    let Ok(loaded) = &snapshot.loaded else {
        return en("Configuration error");
    };
    match &loaded.plan {
        // Ready and Picked can start the title, as Home's Play says: only a stage still to go keeps it from playing.
        Ok(_) if !matches!(loaded.preview, None | Some(Stage::Ready | Stage::Picked)) => match loaded.preview {
            Some(Stage::Firmware | Stage::Setup) => en("NVIDIA card not set up yet"),
            Some(Stage::Switch) => en("NVIDIA’s own driver is running"),
            _ => en("Not ready"),
        },
        // The title runs far too slowly on a card short of resizable BAR or PCIe lanes, so neither is ready.
        Ok(_) => match &loaded.bus {
            Some(bus) if bus.rebar() == Some(false) => en("Resizable BAR off"),
            Some(bus) if short_of_lanes(bus).is_some() => en("PCIe lanes reduced"),
            _ => en("Ready to play"),
        },
        Err(problems) if problems.iter().any(|problem| matches!(problem, Failure::Game(_))) => {
            if loaded.resolved.settings.game.as_ref().is_some_and(|path| path.is_dir()) {
                en("Title files missing")
            } else {
                en("Title folder not found")
            }
        }
        Err(problems) if problems.iter().any(|problem| matches!(problem, Failure::Driver(_))) => {
            if loaded.driver.outdated(&loaded.resolved.settings).is_some() { en("NVIDIA driver too old") } else { en("Vulkan driver not found") }
        }
        Err(_) => en("Not ready"),
    }
}

/// Whether a narrowed link is the one meant: the processor's lanes split between two graphics cards.
fn intended(bus: &Bus) -> bool {
    bus.link.as_ref().is_some_and(|link| matches!(link.cause, Cause::SecondCard(_)))
}

/// The lanes of a narrowed link worth a warning: not a meant one, nor one that still carries enough. Some cards
/// with only eight lanes list sixteen.
fn short_of_lanes(bus: &Bus) -> Option<(u32, u32)> {
    bus.narrowed.filter(|_| !intended(bus) && !bus.link.as_ref().is_some_and(Link::plenty))
}

/// What PengVIn found about the card's lanes, for the notice's details.
#[derive(Default)]
pub struct Lanes {
    /// The link in one line.
    pub link: String,
    /// Why it is narrow, in English, and the value of its placeholder when it has one.
    pub cause: &'static str,
    pub cause_value: String,
    /// Whether it still carries enough.
    pub plenty: bool,
}

pub fn card_lanes(bus: &Bus) -> Lanes {
    let Some(link) = &bus.link else { return Lanes::default() };
    let rated = link.rated_speed().map(|gts| format!(" · PCIe {}.0 ({gts} GT/s)", Link::generation(gts))).unwrap_or_default();
    let bandwidth = link.bandwidth().map(|gbps| format!(" · {}", said(en("{rate} GB/s each way"), &[("rate", &format!("{gbps:.1}"))]))).unwrap_or_default();
    let lanes = said(en("x{lanes} of x{max}"), &[("lanes", &link.lanes.to_string()), ("max", &link.card_lanes.to_string())]);
    let shown = format!("{lanes}{rated}{bandwidth}");
    let cause = match &link.cause {
        Cause::None => "",
        Cause::SecondCard(_) => en("The slot's lanes are split with your second graphics card. That is expected with two cards in the top slots."),
        Cause::Drive(_) => en("The slot's lanes are split with an M.2 drive. Your motherboard's manual lists which M.2 slot shares lanes with the graphics slot; move the drive to another one, or change the M.2 lane setting in the BIOS."),
        Cause::Device(_) => en("The slot's lanes are split with a card in another slot. Move that card to a slot wired to the chipset, or move the graphics card to the top slot."),
        Cause::Slot if link.slot_lanes.is_some() => en("The slot gives the card only x{lanes}. Use the top slot, or check the BIOS for a PCIe split (bifurcation) setting or an M.2 option that takes lanes from the slot."),
        Cause::Slot => en("The slot gives the card fewer lanes. Use the top slot, or check the BIOS for a PCIe split (bifurcation) setting."),
        Cause::Trained => en("The slot and the card can both use more lanes, but the link came up narrower. Reseat the card, check any riser cable, and clean the slot's contacts."),
    };
    let cause_value = match (&link.cause, link.slot_lanes) {
        (Cause::Slot, Some(slot)) => slot.to_string(),
        _ => String::new(),
    };
    Lanes { link: shown, cause, cause_value, plenty: link.plenty() }
}

/// The notice at the bottom of every page when the card is short: what is wrong, in English with the lanes in its
/// `{lanes}` and `{max}`, and the fix. Empty when nothing is.
#[derive(Default)]
pub struct CardNotice {
    pub warning: &'static str,
    pub lanes: String,
    pub max: String,
    pub fix: &'static str,
    /// It says the card is short of lanes, so its Details can explain them.
    pub short: bool,
}

impl CardNotice {
    /// The warning as one English sentence, which a dismissal remembers.
    pub fn said(&self) -> String {
        pengvin_gui::locale::fill(&pengvin_gui::locale::fill(self.warning, "lanes", &self.lanes), "max", &self.max)
    }
}

pub fn card_warning(snapshot: &Snapshot) -> CardNotice {
    let Some(bus) = snapshot.loaded.as_ref().ok().and_then(|loaded| loaded.bus.as_ref()) else {
        return CardNotice::default();
    };
    card_notice(bus)
}

/// On Nouveau the switch has already tried, and its log says why the window stayed small.
fn widen_fix(bus: &Bus) -> &'static str {
    if bus.nouveau {
        en("Switching to Nouveau couldn't widen its window: the switch's log says why.")
    } else {
        en("In the BIOS, turn on Above 4G Decoding and turn off CSM, then switch to Nouveau.")
    }
}

fn card_notice(bus: &Bus) -> CardNotice {
    let narrowed = short_of_lanes(bus);
    let cause = bus.link.as_ref().map(|link| &link.cause);
    let fix = || match cause {
        Some(Cause::Drive(_)) => en("Its lanes are split with an M.2 drive."),
        Some(Cause::Device(_)) => en("Its lanes are split with a card in another slot."),
        Some(Cause::Trained) => en("Reseat the card, and check any riser cable."),
        _ => en("Use the top slot, and check the BIOS for lanes shared with M.2 drives."),
    };
    // Both fixes in one message, so a translation keeps them together.
    let both = || match cause {
        Some(Cause::Drive(_)) => en("Turn on Above 4G Decoding and Re-Size BAR in the BIOS. Its lanes are split with an M.2 drive."),
        Some(Cause::Device(_)) => en("Turn on Above 4G Decoding and Re-Size BAR in the BIOS. Its lanes are split with a card in another slot."),
        Some(Cause::Trained) => en("Turn on Above 4G Decoding and Re-Size BAR in the BIOS. Reseat the card, and check any riser cable."),
        _ => en("Turn on Above 4G Decoding and Re-Size BAR in the BIOS. Use the top slot, and check the BIOS for lanes shared with M.2 drives."),
    };
    let notice = |warning, fix| CardNotice { warning, fix, ..CardNotice::default() };
    let short = |warning, (lanes, max): (u32, u32)| CardNotice { warning, lanes: lanes.to_string(), max: max.to_string(), fix: fix(), short: true };
    match (bus.rebar() == Some(false), narrowed) {
        (true, None) if !bus.bar_grows() => {
            notice(en("This card has no Resizable BAR: the title may run poorly"), if bus.turing { widen_fix(bus) } else { "" })
        }
        (true, Some(lanes)) if !bus.bar_grows() => short(en("This card has no Resizable BAR and runs on PCIe x{lanes} of x{max}: the title may run poorly"), lanes),
        (true, Some(_)) => CardNotice { short: true, ..notice(en("Resizable BAR is off and the card is short of PCIe lanes: the title may run poorly"), both()) },
        (true, None) => notice(en("Resizable BAR is off: the title may run poorly"), en("Turn on Above 4G Decoding and Re-Size BAR in the BIOS.")),
        (false, Some(lanes)) => short(en("The card runs on PCIe x{lanes} of x{max}: the title may run poorly"), lanes),
        (false, None) => CardNotice::default(),
    }
}

/// Home's caption: the profile, the graphics preset and the output size Play will use.
pub fn caption(snapshot: &Snapshot) -> String {
    if snapshot.loaded.is_err() {
        return String::new();
    }
    let profile = format!("Profile {}", snapshot.profile.as_deref().unwrap_or("default"));
    let graphics = snapshot.entry("graphics.preset").map(label);
    let output = snapshot.entry(shared::OUTPUT).and_then(|entry| entry.value.as_ref().map(|_| label(entry)));
    std::iter::once(profile).chain(graphics).chain(output).collect::<Vec<_>>().join(" · ")
}

/// Home's last run, in English with the values of its placeholders apart.
pub struct LastRun {
    /// When it started, in the title's `{time}`.
    pub started: String,
    /// How it ended, and the value of its placeholder when it has one.
    pub outcome: String,
    pub outcome_value: String,
    /// The profile it ran on; empty for the default one.
    pub profile: String,
    pub bad: bool,
}

pub fn last(last: &Last) -> LastRun {
    let mut outcome_value = String::new();
    let outcome = match last.outcome {
        _ if last.cause == Some(record::Cause::SystemMemory) => en("Ended before the computer ran out of memory").to_owned(),
        _ if let Some(record::Cause::TitleFile { file, fault }) = &last.cause => match fault {
            FileFault::Missing => super::said(en("{file} is missing"), &[("file", file)]),
            FileFault::Damaged => super::said(en("{file} is damaged"), &[("file", file)]),
            FileFault::Unreadable => super::said(en("Disk error reading {file}"), &[("file", file)]),
        },
        _ if let Some(record::Cause::MapLimit { .. }) = &last.cause => en("vm.max_map_count is too low").to_owned(),
        Outcome::Exited => en("Exited normally").to_owned(),
        Outcome::DeviceLost => match &last.cause {
            Some(record::Cause::GpuMemoryRebarOff) => en("GPU out of memory: Resizable BAR off").to_owned(),
            Some(record::Cause::GpuMemory) => en("GPU out of memory").to_owned(),
            Some(record::Cause::NeedsRestart) => en("GPU device lost: restart the computer").to_owned(),
            _ => en("GPU device lost").to_owned(),
        },
        Outcome::Killed if pengvin_experiments::crashed(last.exit_code) => en("Crashed").to_owned(),
        Outcome::Killed if last.exit_code == 128 + libc::SIGABRT => en("Ended itself after an error").to_owned(),
        Outcome::Killed => en("Stopped").to_owned(),
        Outcome::Interrupted => en("Interrupted").to_owned(),
        Outcome::Failed => match &last.cause {
            Some(cause @ record::Cause::Display(_)) => cause.said(),
            _ => {
                outcome_value = last.exit_code.to_string();
                en("Failed (exit {code})").to_owned()
            }
        },
    };
    LastRun {
        started: last.started.replace('T', " ").chars().take(16).collect(),
        outcome,
        outcome_value,
        profile: last.profile.clone().unwrap_or_default(),
        bad: last.outcome != Outcome::Exited,
    }
}

/// The folders a run uses. A folder that is not there yet has no path to open.
pub fn places(snapshot: &Snapshot) -> Vec<Place> {
    let place = |label: &str, icon: &str, path: &Path| Place {
        label: s(label),
        icon: s(icon),
        shown: s(short(path)),
        path: s(if path.is_dir() { path.to_string_lossy() } else { "".into() }),
    };
    let mut places = Vec::new();
    if let Ok(loaded) = &snapshot.loaded {
        let settings = &loaded.resolved.settings;
        if let Some(game) = &settings.game {
            places.push(place(en("Title"), "folder", game));
        }
        places.push(place(en("Saves"), "save", &settings.paths.saves));
        places.push(place(en("Logs"), "file", &settings.paths.logs));
        places.push(place(en("Shader cache"), "layers", &settings.paths.cache));
    }
    places
}

pub fn overrides(snapshot: &Snapshot) -> Vec<Override> {
    let own = snapshot.own();
    snapshot
        .loaded
        .iter()
        .flat_map(|loaded| &loaded.entries)
        .filter(|entry| entry.source == own)
        .map(|entry| Override {
            key: s(&entry.key),
            title: s(&entry.title),
            value: s(label(entry)),
        })
        .collect()
}

/// What a row that waits for other settings says under its title.
pub fn needs(steps: &[Need]) -> String {
    let mut lines = Vec::new();
    let mut wanted = Vec::new();
    for step in steps {
        let title = said(settings::title(step.key()), &[]);
        match *step {
            Need::Off(_) => lines.push(said(en("Not with {setting}"), &[("setting", &title)])),
            Need::Higher(_) => lines.push(said(en("Needs higher {setting}"), &[("setting", &title)])),
            Need::On(_) => wanted.push(title),
            Need::Upscaler(upscaler) => wanted.push(upscaler_name(upscaler).to_owned()),
            Need::AnyUpscaler(_) => wanted.push(said(en("an upscaler"), &[])),
            Need::ExternalUpscaler(_) => wanted.push(said(en("an external upscaler"), &[])),
        }
    }
    if !wanted.is_empty() {
        lines.insert(0, said(en("Needs {setting}"), &[("setting", &wanted.join(", "))]));
    }
    lines.join(" · ")
}

/// The button that makes the changes `steps` asks for.
pub fn fix(steps: &[Need]) -> String {
    match steps {
        [Need::Upscaler(upscaler) | Need::AnyUpscaler(upscaler) | Need::ExternalUpscaler(upscaler)] => {
            said(en("Use {upscaler}"), &[("upscaler", upscaler_name(*upscaler))])
        }
        [Need::Off(_)] => said(en("Turn it off"), &[]),
        [Need::Higher(_)] => said(en("Raise it"), &[]),
        _ => said(en("Turn on"), &[]),
    }
}

/// What the pick downloads before the title starts, said in the field that shows the pick.
fn installs(key: &str, settings: &settings::Settings, dlss: &pengvin_gpu::external::dlss::Files) -> &'static str {
    use crate::settings::FrameGeneration;
    let display = &settings.display;
    let missing = |step: Step| !step.installed(settings);
    let fsr = settings.paths.fsr4();
    match key {
        shared::UPSCALER => match display.upscaler {
            Upscaler::Dlss if missing(Step::Dlss) && dlss.native_only() => en("Installs before launch"),
            Upscaler::Dlss if missing(Step::Dlss) => en("Can download over 1 GB"),
            Upscaler::Xess if !settings.verified_xess() => en("Installs before launch"),
            Upscaler::ApexNr if missing(Step::ApexNr) => en("From Apex Compute"),
            Upscaler::Fsr4 | Upscaler::Fsr3 if !fsr.join(DLL).is_file() => en("Installs before launch"),
            _ => "",
        },
        shared::FRAME_GENERATION => match display.frame_generation {
            FrameGeneration::ApexNr if missing(Step::ApexNr) => en("From Apex Compute"),
            FrameGeneration::Fsr if !fsr.join(FRAMEGEN_DLL).is_file() => en("Installs before launch"),
            FrameGeneration::Fsr if display.frame_generation_frames.get() >= 3 && missing(Step::FsrMfg) => en("Installs before launch"),
            FrameGeneration::Xefg if missing(Step::Xefg) => en("Installs before launch"),
            FrameGeneration::Lite | FrameGeneration::Full if missing(Step::Dlssg) => en("Installs before launch"),
            _ => "",
        },
        _ => "",
    }
}

/// The place of `value` among the choices of a row, or -1.
pub fn place_of(entry: &Entry, value: &toml::Value) -> i32 {
    let Shape::Choice { options, .. } = &entry.shape else { return -1 };
    let unset = usize::from(unset_choice(&entry.key).is_some());
    options.iter().position(|option| option.value == *value).map_or(-1, |index| (index + unset) as i32)
}

/// As the Upscaler row names it.
fn upscaler_name(upscaler: Upscaler) -> &'static str {
    match upscaler {
        Upscaler::Dlss => "DLSS",
        other => crate::pengvin_menu::gpu_caps::name(other),
    }
}

/// Whether the title traces the part `key` as `display` has it, or None for any other setting.
pub fn traced(key: &str, display: &settings::Display) -> Option<bool> {
    match key {
        "display.ray_traced_reflections" => Some(display.traces_reflections()),
        "display.ray_traced_lighting" => Some(!display.title_gi_off()),
        "display.ray_traced_shadows" => Some(display.traces_shadows()),
        _ => None,
    }
}

/// The section a key shows under on the Settings page, and that section's place in its group.
/// A diagnostic setting, which the layout leaves out, shows in one section named after its group.
pub fn section(entry: &Entry) -> ((usize, usize), &'static str) {
    match layout::find(&entry.key) {
        Some((row, place)) => (place, row.section),
        None => ((0, 0), entry.group),
    }
}

/// Whether a row answers a search: every word of the query is in its title, its key or its help line, in any case.
/// An empty query matches every row.
pub fn matches(entry: &Entry, query: &str) -> bool {
    let under = if entry.key == "game" { "Add to Steam" } else { "" };
    let text = format!("{}\n{}\n{}\n{under}", entry.title, entry.key, entry.help).to_lowercase();
    says(&text, query)
}

/// Whether every word of a query is in a text, which is lower case.
pub fn says(text: &str, query: &str) -> bool {
    query.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

/// Whether a query is a search at all: spaces alone are none.
pub fn searching(query: &str) -> bool {
    !query.trim().is_empty()
}

/// The rows the Settings page lists, in its order, each with the section it shows under. With no search, the open
/// group's rows; with one, the matching rows of every group in `groups`, each section named with its group so rows
/// from two groups do not read as one section.
pub fn rows<'a>(entries: impl IntoIterator<Item = &'a Entry>, groups: &[&str], group: &str, query: &str) -> Vec<(&'a Entry, String)> {
    let searching = searching(query);
    let mut rows: Vec<&Entry> = entries
        .into_iter()
        .filter(|entry| match searching {
            true => groups.contains(&entry.group) && matches(entry, query),
            false => entry.group == group,
        })
        .collect();
    rows.sort_by_key(|entry| (groups.iter().position(|shown| *shown == entry.group), section(entry).0));
    rows.into_iter()
        .map(|entry| {
            let name = section(entry).1;
            let title = if searching && name != entry.group { format!("{} · {}", said(entry.group, &[]), said(name, &[])) } else { name.to_owned() };
            (entry, title)
        })
        .collect()
}

fn whole_steps(steps: &Shape, current: Option<i64>, label: impl Fn(u32) -> String) -> Shape {
    let Shape::Slider { min, max, step } = *steps else { return steps.clone() };
    let [min, max, step] = [min, max, step].map(|end| end as u32);
    let options = (min..=max)
        .filter(|at| (at - min) % step == 0 || current == Some(i64::from(*at)))
        .map(|at| Choice::new(&at, label(at)))
        .collect();
    Shape::Choice { options, open: false }
}

/// A list of percentages on the steps of `steps`, written as the fraction the config holds. A value
/// outside those steps stays in the list so a file that had one keeps showing what it has.
fn percent_choices(steps: &Shape, current: Option<&toml::Value>) -> Shape {
    let Shape::Slider { min, max, step } = *steps else { return steps.clone() };
    let [first, last, step] = [min, max, step].map(|end| (end * 100.0).round() as u32);
    let mut options: Vec<Choice> = (first..=last)
        .step_by(step as usize)
        .map(|percent| Choice::new(&(f64::from(percent) / 100.0), format!("{percent}%")))
        .collect();
    if let Some(value) = current.and_then(toml::Value::as_float)
        && !options.iter().any(|option| option.value.as_float().is_some_and(|at| (at as f32) == (value as f32)))
    {
        let percent = value * 100.0 + 0.0;
        let rounded = percent.round();
        let whole = format!("{rounded:.0}%");
        let label = if (percent - rounded).abs() < 1e-5 && !options.iter().any(|option| option.label == whole) {
            whole
        } else {
            format!("{percent:.1}%")
        };
        options.push(Choice::new(&value, label));
        options.sort_by(|a, b| a.value.as_float().unwrap_or_default().total_cmp(&b.value.as_float().unwrap_or_default()));
    }
    Shape::Choice { options, open: false }
}

pub fn impact(key: &str) -> pengvin_gui::GraphicsImpact {
    graphics_ui::impact::lookup(key)
        .map(|impact| pengvin_gui::GraphicsImpact {
            visual: s(impact.visual),
            performance: s(impact.performance),
        })
        .unwrap_or_default()
}

type Pixels = pengvin_gui::slint::SharedPixelBuffer<pengvin_gui::slint::Rgb8Pixel>;

/// The decoded pictures of the setting the pointer was on last, by their value.
static DECODED: Mutex<(String, Vec<(&str, Pixels)>)> = Mutex::new((String::new(), Vec::new()));

fn pixels(key: &str, picture: &graphics_ui::pictures::Picture) -> Pixels {
    let kept = |decoded: &(String, Vec<(&str, Pixels)>)| {
        decoded.1.iter().find(|(value, _)| decoded.0 == key && *value == picture.value).map(|(_, pixels)| pixels.clone())
    };
    if let Some(pixels) = kept(&DECODED.lock().unwrap_or_else(PoisonError::into_inner)) {
        return pixels;
    }
    let rgb = graphics_ui::pictures::decoded(picture).into_rgb8();
    let pixels = Pixels::clone_from_slice(rgb.as_raw(), rgb.width(), rgb.height());
    let mut decoded = DECODED.lock().unwrap_or_else(PoisonError::into_inner);
    if decoded.0 == key && kept(&decoded).is_none() {
        decoded.1.push((picture.value, pixels.clone()));
    }
    pixels
}

/// Decodes a setting's pictures away from the window's thread, so moving along its values doesn't wait for them.
pub fn prepare_pictures(key: &str) {
    {
        let mut decoded = DECODED.lock().unwrap_or_else(PoisonError::into_inner);
        if decoded.0 == key {
            return;
        }
        *decoded = (key.to_owned(), Vec::new());
    }
    let key = key.to_owned();
    std::thread::spawn(move || {
        for picture in graphics_ui::pictures::of(&key) {
            pixels(&key, picture);
        }
    });
}

/// The picture of a setting at `value`, which is written as the launcher shows it.
pub fn picture(key: &str, value: &str) -> pengvin_gui::GraphicsPicture {
    let Some(picture) = graphics_ui::pictures::at(key, value) else { return Default::default() };
    pengvin_gui::GraphicsPicture {
        value: s(picture.value),
        source: s(picture.source),
        picture: pengvin_gui::slint::Image::from_rgb8(pixels(key, picture)),
    }
}

/// What the steps of a slider read as: fractions as percentages, anything else as its number.
fn step_labels(min: f64, max: f64, step: f64) -> Vec<String> {
    let count = ((max - min) / step).round() as u32;
    (0..=count)
        .map(|index| min + f64::from(index) * step)
        .map(|at| match step {
            _ if step < 1.0 && max <= 2.0 => format!("{:.0}%", at * 100.0),
            _ if step < 0.1 => format!("{at:.2}"),
            _ if step < 1.0 => format!("{at:.1}"),
            _ => format!("{at:.0}"),
        })
        .collect()
}

/// The most buttons under one setting, and the most lines of them.
const BUTTONS: usize = 12;
const BUTTON_LINES: usize = 4;

/// The width of the buttons under a setting, in logical pixels.
const BUTTONS_WIDTH: usize = 340;

/// How much narrower each setting they sit under leaves them.
const INDENT: usize = 24;

/// The buttons for labels of these many characters, in as few lines as leave every label its room, or None when that
/// takes too many. Lines of the same count share their width evenly, so the buttons stand under one another; otherwise
/// each button is as wide as its label needs and all of a line grow by the same to fill it.
fn button_cells(lengths: &[usize], room: usize) -> Option<Vec<ButtonCell>> {
    let needs: Vec<usize> = lengths.iter().map(|length| length * 7 + 18).collect();
    let place = |line: usize, x: f32, width: f32| ButtonCell { line: line as i32, x, width };
    if needs.len() > BUTTONS {
        return None;
    }
    for lines in 1..=BUTTON_LINES.min(needs.len()) {
        let per_line = needs.len() / lines;
        if needs.len().is_multiple_of(lines) && needs.iter().all(|need| need * per_line <= room) {
            let share = 1.0 / per_line as f32;
            return Some((0..needs.len()).map(|at| place(at / per_line, (at % per_line) as f32 * share, share)).collect());
        }
        // The narrowest width at which the labels, taken in their order, need no more lines than these.
        let count = |width: usize| {
            let mut used = 0;
            1 + needs.iter().filter(|need| {
                let full = used + **need > width;
                used = if full { **need } else { used + **need };
                full
            }).count()
        };
        let widest = needs.iter().copied().max().unwrap_or(0);
        let Some(width) = (widest..=room).find(|width| count(*width) <= lines) else { continue };
        let mut split: Vec<Vec<usize>> = vec![Vec::new()];
        for &need in &needs {
            if split.last().is_some_and(|line| !line.is_empty() && line.iter().sum::<usize>() + need > width) {
                split.push(Vec::new());
            }
            split.last_mut().expect("a line").push(need);
        }
        let mut cells = Vec::with_capacity(needs.len());
        for (at, line) in split.iter().enumerate() {
            let spare = (room - line.iter().sum::<usize>()) as f32 / line.len() as f32;
            let mut x = 0.0;
            for &need in line {
                let width = (need as f32 + spare) / room as f32;
                cells.push(place(at, x, width));
                x += width;
            }
        }
        return Some(cells);
    }
    None
}

/// How a choice is shown: ordered values on a slider, the others as buttons with these places, and what is too much for
/// those as a list. An `open` choice also takes a typed value, which its last button asks for.
fn choice_style(key: &str, labels: &[&str], open: bool) -> (ChoiceStyle, Vec<ButtonCell>) {
    let first = |label: &str| label.split(" (").next().unwrap_or_default().trim_end_matches(graphics_ui::INHERITED_MARK).to_owned();
    let number = |label: &&str| first(label).trim_end_matches(['%', '°', '×']).parse::<f64>().is_ok();
    if labels.len() < 2 {
        return (ChoiceStyle::List, Vec::new());
    }
    if key == shared::OUTPUT {
        return (ChoiceStyle::Rising, Vec::new());
    }
    if !open {
        if matches!(key, shared::UPSCALER_QUALITY | "display.texture_detail" | "display.small_objects") {
            return (ChoiceStyle::Falling, Vec::new());
        }
        if key == shared::FRAME_INTERVAL {
            return (ChoiceStyle::Rising, Vec::new());
        }
        // The first can be "Title Default".
        if labels.len() > 3 && (labels[1..].iter().all(number) || first(labels[0]) == said("Low", &[])) {
            return (ChoiceStyle::Rising, Vec::new());
        }
    }
    let lengths: Vec<usize> = labels.iter().map(|label| said(label, &[]).chars().count()).collect();
    let row = layout::find(key).map(|(row, _)| row);
    let room = BUTTONS_WIDTH - INDENT * row.map_or(0, |row| usize::from(row.depth));
    // What no picture can show has no need for every choice in sight, only for little room.
    let unseen = row.is_some_and(|row| {
        matches!(row.group, "General" | "Performance" | "PengVIn") || matches!(row.section, "Behavior" | "VSync and Latency")
    }) || matches!(key, "display.monitor" | shared::ASPECT_RATIO);
    let unseen = unseen && !graphics_ui::pictures::has(key);
    button_cells(&lengths, room)
        .filter(|cells| !unseen || cells.iter().all(|cell| cell.line == 0))
        .map_or((ChoiceStyle::List, Vec::new()), |cells| (ChoiceStyle::Buttons, cells))
}

/// Shows the choices of `item` as they stand now. A typed value stands on the button that asks for one.
pub fn restyle(item: &mut SettingItem) {
    let mut labels: Vec<SharedString> = item.choices.iter().collect();
    let typed = item.open && item.chosen < 0 && !item.text.is_empty();
    if typed && let Some(last) = labels.last_mut() {
        *last = item.shown.clone();
    }
    let (style, cells) = choice_style(&item.key, &labels.iter().map(SharedString::as_str).collect::<Vec<_>>(), item.open);
    if typed && style == ChoiceStyle::Buttons {
        item.chosen = labels.len() as i32 - 1;
        item.choices = model(labels);
    }
    (item.style, item.cells) = (style, model(cells));
}

/// The numbers that a slider's setting takes between its notches, as they are typed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    low: f64,
    high: f64,
    /// How much larger the typed number is than the one the config holds.
    scale: f64,
    unit: &'static str,
    whole: bool,
}

impl Range {
    fn percent(low: f64, high: f64) -> Self {
        Self { low: low * 100.0, high: high * 100.0, scale: 100.0, unit: "%", whole: false }
    }

    fn plain(number: f64) -> String {
        ((number * 100.0).round() / 100.0).to_string()
    }

    fn shown(&self, value: f64) -> String {
        match self.unit {
            // The config holds how long a frame lasts.
            "FPS" => shared::fps(value),
            _ => Self::plain(value * self.scale),
        }
    }

    fn said(&self) -> String {
        if self.unit == "FPS" {
            return said(en("1 to 1000, or 0 for no limit"), &[]);
        }
        said(en("{low} to {high}"), &[("low", &Self::plain(self.low)), ("high", &Self::plain(self.high))])
    }

    /// The value for a typed number, or None when it is none or outside the range.
    pub fn read(&self, raw: &str) -> Option<toml::Value> {
        let raw = raw.trim().trim_end_matches(self.unit).trim().replace(',', ".");
        if self.unit == "FPS" {
            return frame_interval(&raw).ok();
        }
        let number = raw.parse::<f64>().ok().filter(|number| (self.low - 1e-6..=self.high + 1e-6).contains(number))?;
        if self.whole {
            return Some(toml::Value::Integer(number.round() as i64));
        }
        Some(toml::Value::Float((number / self.scale * 1e4).round() / 1e4))
    }
}

/// None for a setting that takes only its choices.
pub fn range(key: &str) -> Option<Range> {
    static SLIDERS: std::sync::OnceLock<Vec<Entry>> = std::sync::OnceLock::new();
    match key {
        shared::FRAME_INTERVAL => return Some(Range { low: 0.0, high: 1000.0, scale: 1.0, unit: "FPS", whole: false }),
        shared::PERF_HUD_ALPHA => return Some(Range::percent(0.1, 1.0)),
        shared::PERF_HUD_BACKGROUND => return Some(Range::percent(0.0, 1.0)),
        shared::PERF_HUD_SCALE => return Some(Range::percent(0.5, 2.0)),
        shared::MOUSE_SENSITIVITY | shared::AIM_SENSITIVITY => return Some(Range::percent(0.05, 10.0)),
        shared::UPSCALER_QUALITY => return Some(Range { low: 33.0, high: 100.0, scale: 1.0, unit: "%", whole: true }),
        _ => {}
    }
    if let Some((low, high)) = graphics_ui::counts(key) {
        return Some(Range { low, high, scale: 1.0, unit: "", whole: true });
    }
    if let Some((low, high)) = graphics_ui::ends(key) {
        return Some(match graphics_ui::PERCENT.contains(&key) {
            true => Range::percent(low, high),
            false => Range { low, high, scale: 1.0, unit: "", whole: false },
        });
    }
    let entry = SLIDERS.get_or_init(settings::defaults).iter().find(|entry| entry.key == key)?;
    let Shape::Slider { min, max, step } = entry.shape else { return None };
    if step < 1.0 && max <= 2.0 {
        return Some(Range::percent(min, max));
    }
    if key.starts_with("display.fov_") {
        return Some(Range { low: min, high: max, scale: 1.0, unit: "°", whole: true });
    }
    if step >= 1.0 && !entry.value.as_ref().is_some_and(toml::Value::is_float) {
        return Some(Range { low: min, high: max, scale: 1.0, unit: "", whole: true });
    }
    Some(Range { low: min, high: max, scale: 1.0, unit: if key == "display.window_glass_distance" { "m" } else { "" }, whole: false })
}

/// Whether the value is one of the listed ones, so the field for a typed one starts empty.
fn chosen_name(entry: &Entry) -> bool {
    entry.value.as_ref().is_some_and(|value| place_of(entry, value) >= 0)
}

pub fn setting(entry: &Entry, section: &str, own: &Source) -> SettingItem {
    let text = if entry.key == shared::FRAME_INTERVAL {
        entry.value.as_ref().and_then(toml::Value::as_float).map(shared::fps).unwrap_or_default()
    } else if entry.key == shared::ASPECT_RATIO && chosen_name(entry) {
        String::new()
    } else {
        entry.value.as_ref().map(plain).unwrap_or_default()
    };
    let size = matches!(entry.key.as_str(), "run.shader_cache" | "run.keep_free" | "run.compile_keep_free" | "run.swap_max")
        .then(|| entry.value.clone()?.try_into::<settings::Memory>().ok())
        .flatten();
    let number = entry.value.as_ref().and_then(|value| value.as_float().or_else(|| value.as_integer().map(|n| n as f64)));
    let number = size.map(|size| size.mib() as f64).or(number);
    let quality = (entry.key == shared::UPSCALER_QUALITY).then(|| entry.value.clone()?.try_into::<Fsr4Preset>().ok()).flatten();
    let number = quality.map(|quality| f64::from(quality.percent())).or(number);
    let range = range(&entry.key);
    let mut between = -1.0;
    let mut style = (ChoiceStyle::List, Vec::new());
    let (kind, choices, chosen, open) = match &entry.shape {
        Shape::Switch => (SettingKind::Toggle, Vec::new(), -1, false),
        Shape::Text if size.is_some() => (SettingKind::Size, Vec::new(), -1, false),
        Shape::Text => (SettingKind::Text, Vec::new(), -1, false),
        Shape::Path => (SettingKind::Path, Vec::new(), -1, false),
        Shape::Slider { min, step, .. } => {
            style = (ChoiceStyle::Rising, Vec::new());
            let place = number.map(|number| (number - min) / step);
            let index = place.filter(|index| (index - index.round()).abs() < 1e-3);
            if let (Some(place), None) = (place, index) {
                between = place.max(0.0) as f32;
            }
            (SettingKind::Slider, Vec::new(), index.map_or(-1, |index| index.round() as i32), false)
        }
        Shape::Choice { options, open } => {
            let unset = unset_choice(&entry.key);
            let chosen = match &entry.value {
                None if unset.is_some() => Some(0),
                Some(value) => options
                    .iter()
                    .position(|option| option.value == *value)
                    .map(|index| index + usize::from(unset.is_some())),
                None => None,
            };
            let labels: Vec<&str> = unset.into_iter().chain(options.iter().map(|option| option.label.as_ref())).collect();
            style = choice_style(&entry.key, &labels, *open);
            (SettingKind::Choice, labels, chosen.map_or(-1, |index| index as i32), *open)
        }
    };
    let steps = match entry.shape {
        Shape::Slider { min, max, step } => Some(step_labels(min, max, step)),
        _ => None,
    };
    let (low, high, step) = match entry.shape {
        Shape::Slider { min, max, step } => (min, max, step),
        _ => (0.0, 0.0, 0.0),
    };
    let typed_size = (entry.key == shared::OUTPUT).then(|| entry.value.as_ref().map(plain).unwrap_or_default());
    let typed_color = (entry.key == shared::LIGHT_BAR_COLOR).then(|| entry.value.as_ref().map(plain).filter(|text| text.starts_with('#')).unwrap_or_default());
    SettingItem {
        key: s(&entry.key),
        section: s(section),
        section_note: s(""),
        title: s(&entry.title),
        help: s(entry.help),
        problem: s(""),
        kind,
        style: style.0,
        cells: model(style.1),
        inherited: -1,
        on: entry.value == Some(toml::Value::Boolean(true)),
        number: number.unwrap_or(low) as f32,
        low: low as f32,
        high: high as f32,
        step: step as f32,
        text: s(text),
        placeholder: s(match entry.key.as_str() {
            shared::FRAME_INTERVAL => "0",
            shared::OUTPUT => "2560x1440",
            shared::ASPECT_RATIO => "24:10",
            "discord.custom_icon" | "discord.custom_small_icon" => "https://...",
            _ => en("Unset"),
        }),
        choices: steps.map_or_else(|| strings(choices), strings),
        chosen,
        shown: s(label(entry)),
        open,
        here: entry.source == *own,
        // Until the snapshot says otherwise: a set key offers a reset.
        resettable: entry.source == *own,
        unavailable: false,
        needs: s(""),
        fix: s(""),
        depth: 0,
        folds: 0,
        holds: s(""),
        unfolded: false,
        warn: false,
        note: s(""),
        suggested: -1,
        between,
        range: s(match (&typed_size, &typed_color) {
            (Some(_), _) => said(en("Width x height, e.g. 2560x1440"), &[]),
            (_, Some(_)) => said(en("Color code, e.g. #ff8800"), &[]),
            _ => range.as_ref().map(Range::said).unwrap_or_default(),
        }),
        exact: s(typed_size.or(typed_color).unwrap_or_else(|| range.as_ref().zip(number).map(|(range, number)| range.shown(number)).unwrap_or_default())),
        unit: s(range.map(|range| range.unit).unwrap_or_default()),
        led_by: s(if settings::POPULATION_PARTS.contains(&entry.key.as_str()) { shared::POPULATION } else { "" }),
    }
}

/// What a graphics row shows beyond its shape: where an unset value comes from, when it applies and what is wrong with it.
pub fn graphics(item: &mut SettingItem, row: &graphics_ui::Row) {
    let entry = &row.entry;
    if graphics_ui::next_launch(&entry.key) {
        item.section_note = s(graphics_ui::NEXT_LAUNCH);
    }
    // The note joins the help in Rust, so both are said here: `Locale.t` would not find the pair.
    let say: graphics_ui::Say = &super::said;
    let note = row.source_note_in(say);
    if !note.is_empty() {
        item.help = s(format!("{}\n{note}", say(&entry.help, &[])));
    }
    // The value says itself that it is experimental.
    item.problem = s(row.problem().filter(|problem| *problem != graphics_ui::EXPERIMENTAL).unwrap_or_default());
    if entry.shape == Shape::Text && graphics_ui::offered(entry).is_empty() {
        // An unset number stays empty, so its placeholder names the value it takes.
        let own = entry.value.as_ref().filter(|_| row.here);
        item.text = s(own.map(|value| graphics_ui::label(entry, value)).unwrap_or_default());
        item.placeholder = s(row.unset_label_in(say));
        return;
    }
    let (picks, chosen) = row.options_in(say);
    item.kind = SettingKind::Choice;
    item.chosen = chosen as i32;
    item.shown = s(&picks[chosen].label);
    item.choices = strings(picks.iter().map(|pick| &pick.label));
    let inherited = row.inherited();
    let same = picks.iter().position(|pick| pick.value.as_ref() == Some(&inherited)).filter(|_| picks[0].value.is_none());
    // The preset's value then shows at its own place, rather than once more ahead of the others.
    let labels: Vec<&str> = picks.iter().skip(usize::from(same.is_some())).map(|pick| pick.label.as_ref()).collect();
    let (style, cells) = choice_style(&entry.key, &labels, false);
    (item.style, item.cells) = (style, model(cells));
    item.inherited = same.filter(|_| item.style != ChoiceStyle::List).map_or(-1, |index| index as i32);
}

pub fn settings_place(snapshot: &Snapshot) -> String {
    let file = short(&snapshot.file());
    match &snapshot.profile {
        Some(profile) => format!("{file} [profile.{profile}]"),
        None => file,
    }
}

pub fn component(step: Step) -> Component {
    match step {
        Step::Mesa => Component::Mesa,
        Step::Nouveau => Component::Nouveau,
        Step::Fsr4 => Component::Fsr4,
        Step::FsrMfg => Component::FsrMfg,
        Step::RayRegeneration => Component::RayRegeneration,
        Step::Dlssnr => Component::Dlssnr,
        Step::Dlss => Component::Dlss,
        Step::Dlssg => Component::Dlssg,
        Step::Xess => Component::Xess,
        Step::Xefg => Component::Xefg,
        Step::ApexNr => Component::ApexNr,
    }
}

pub fn step(status: &Status) -> StepItem {
    let (state, meta) = match (status.step, &status.state) {
        (Step::Dlssnr, Kept::Current) => (StepState::Done, en("Adjust it in Graphics settings.").to_owned()),
        (_, Kept::Current) => (StepState::Done, short(&status.place)),
        (_, Kept::Stale) => (StepState::Needed, en("Update required").to_owned()),
        (Step::Mesa, Kept::Missing) => (StepState::Needed, en("Required for this profile").to_owned()),
        (Step::Mesa, Kept::Unused) => (StepState::Skipped, en("Not used by this profile").to_owned()),
        (Step::Dlss, Kept::Missing) if status.removable => (StepState::Needed, en("Needs setup for these settings").to_owned()),
        (_, Kept::Missing) => (StepState::Needed, en("Installs before launch").to_owned()),
        (_, Kept::Unused) => (StepState::Optional, en("Optional").to_owned()),
    };
    StepItem {
        component: component(status.step),
        title: s(status.title),
        state,
        meta: s(meta),
        install_command: SharedString::default(),
        progress: 0.0,
        rate: SharedString::default(),
        size: SharedString::default(),
        removable: status.removable,
        remove_failed: false,
    }
}

/// A running step's text as `fetched` writes it, `Downloading Mesa · 45% · 23.40 MiB · 390.00 KiB/s`: the words
/// for under its title, and its size and speed. The percent comes from the step's progress.
pub fn step_job(job: &str) -> (String, String, String) {
    let mut parts = job.split(" · ");
    let words = parts.next().unwrap_or_default().to_owned();
    let rest: Vec<&str> = parts.filter(|part| !part.ends_with('%')).collect();
    let rate = rest.iter().find(|part| part.ends_with("/s")).copied().unwrap_or_default().to_owned();
    let size = rest.iter().find(|part| !part.ends_with("/s")).copied().unwrap_or_default().to_owned();
    (words, size, rate)
}

pub fn setup_failure(step: &mut StepItem, failure: &Failure) {
    step.state = StepState::Failed;
    step.meta = match failure {
        Failure::Packages(missing) => {
            step.install_command = missing
                .command
                .as_deref()
                .map_or_else(SharedString::default, |command| if missing.outside { s(command) } else { s(install::from_host(command)) });
            let packages = said(en("Missing: {packages}"), &[("packages", &missing.names)]);
            match &missing.note {
                Some(note) => s(format!("{packages}\n{}", said(note, &[]))),
                None => s(packages),
            }
        }
        Failure::Requirement(_) if step.component == Component::Mesa => {
            s(en("Couldn’t create the Python virtual environment. See the installation log."))
        }
        Failure::Requirement(reason) => s(reason),
        Failure::Refused(refusal) => {
            let values: Vec<_> = refusal.values.iter().map(|(name, value)| (*name, said(value, &[]))).collect();
            let values: Vec<_> = values.iter().map(|(name, value)| (*name, value.as_str())).collect();
            s(said(refusal.text, &values))
        }
        Failure::Fetch(_) => s(en("Download failed")),
        Failure::Build(_) => s(en("Build failed")),
        Failure::Locked(_) => s(en("Installation already in progress")),
        _ => s(en("Installation failed")),
    };
}

pub fn remove_failure(step: &mut StepItem, failure: &Failure) {
    step.state = StepState::Failed;
    step.remove_failed = true;
    step.meta = match failure {
        Failure::Locked(_) => s(en("Close the title or wait for setup to finish.")),
        _ => s(en("Removal failed")),
    };
}

/// The build this launcher runs, for the `{build}` of "Running build {build}".
pub fn running() -> String {
    format!("{} ({})", revision::SHORT, revision::DATE)
}

pub fn log_item(file: &logs::File) -> LogItem {
    let name = file.path.file_name().unwrap_or_default().to_string_lossy();
    // "20261230-151042-62512" and ".kernel.log"; a name without a type has no tail.
    let (stem, tail) = name.find('.').filter(|&at| at > 0).map_or((&name[..], ""), |at| name.split_at(at));
    LogItem {
        stem: s(stem),
        tail: s(tail),
        name: s(&name),
        path: s(file.path.to_string_lossy()),
        when: s(format!("{} · {}", ago(file.modified), bytes(file.size))),
        live: false,
        large: file.size > logs::COPIED,
    }
}

pub fn live_item() -> LogItem {
    LogItem {
        name: s(en("Live output")),
        path: s(""),
        when: s(en("running")),
        live: true,
        large: false,
        stem: s(""),
        tail: s(""),
    }
}
