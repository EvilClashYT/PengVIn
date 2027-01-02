//! Where each setting shows, in the launcher and in the pause menu: its group, its section, whether the pause menu
//! offers it, and whether a change applies at once or at the next launch. Both UIs read this table and nothing else
//! places a setting, so a key sits in the same group and section in both.

use pengvin_core::config::en;

use crate::graphics_ui;

/// Where a setting can be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ui {
    /// The launcher and the pause menu.
    Both,
    /// The launcher only: a path, a text or a setting read before the title starts.
    Launcher,
    /// Neither: set in config.toml by hand, or by another page of the launcher.
    Hidden,
}

/// When a change reaches the title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applies {
    Live,
    NextLaunch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub key: &'static str,
    pub group: &'static str,
    pub section: &'static str,
    pub ui: Ui,
    pub applies: Applies,
    /// How many settings it sits under. Each only does something with the one a level up, nearest above it, and the
    /// launcher shows it once that one is opened.
    pub depth: u8,
}

/// The groups, in the order the launcher lists them. The pause menu has a tab for each that it can change.
///
/// A setting sits with the ones it depends on, whether the title brought it or PengVIn added it.
pub const GROUPS: &[&str] = &["General", GRAPHICS, "Performance", "Quality of Life", CUSTOM_GRAPHICS, "Camera & HUD", "Controls", "PengVIn"];

/// The window, the preset, upscaling, ray tracing and detail.
pub const GRAPHICS: &str = "Graphics";

/// The title's own graphics settings, one section for each of `graphics_ui::GROUPS` past the preset's.
pub const CUSTOM_GRAPHICS: &str = en("Custom Graphics");

/// The groups that hold graphics settings.
pub fn graphics(group: &str) -> bool {
    matches!(group, GRAPHICS | "Performance" | "Quality of Life" | "Camera & HUD" | CUSTOM_GRAPHICS)
}

use Applies::{Live, NextLaunch};
use Ui::{Both, Hidden, Launcher};

macro_rules! rows {
    (@) => { 0 };
    (@ $depth:literal) => { $depth };
    ($($group:literal { $($section:literal: [$($key:literal $ui:ident $applies:ident $($depth:literal)?),+ $(,)?]),+ $(,)? })+) => {
        const TABLE: &[Row] = &[$($($(Row { key: $key, group: $group, section: $section, ui: $ui, applies: $applies, depth: rows!(@ $($depth)?) }),+),+),+];
    };
}

rows! {
    "General" {
        "Title": [
            "game" Launcher NextLaunch,
        ],
        "Paths": [
            "paths.saves" Launcher NextLaunch,
            "paths.cache" Launcher NextLaunch,
            "paths.logs" Launcher NextLaunch,
            "paths.deps" Launcher NextLaunch,
        ],
        "Sound": [
            "audio.mute" Both Live,
            "audio.speakers" Both NextLaunch,
        ],
        "Captures": [
            "run.performance_history" Launcher NextLaunch,
        ],
    }
    "Graphics" {
        "Window": [
            "display.fullscreen" Both Live,
            "display.aspect_ratio" Both Live,
            "display.output" Both Live,
            "display.monitor" Launcher NextLaunch,
            "display.window_system" Both NextLaunch,
            "display.gamma" Both Live,
        ],
        "HDR": [
            "display.hdr" Both NextLaunch,
            "display.hdr_peak" Both NextLaunch 1,
            "display.hdr_ui_white" Both NextLaunch 1,
        ],
        "Preset": [
            "graphics.preset" Both NextLaunch,
        ],
        "Upscaling": [
            "display.upscaler" Both Live,
            "display.upscaler_quality" Both Live 1,
            "display.dlss_preset" Both Live 1,
            "display.ray_reconstruction" Both NextLaunch 1,
            "display.dlss_sharpness" Both Live 1,
            "display.apex_ray_reconstruction" Both Live 1,
            "display.apex_sharpness" Both Live 1,
            "display.fsr4_model" Both Live 1,
            "display.fsr_sharpness" Both Live 1,
            "display.ray_regeneration" Both Live 1,
            "display.render_scale" Both NextLaunch 1,
            "display.anti_aliasing" Both Live 1,
        ],
        "Frame Generation": [
            "display.frame_generation" Both Live,
            "display.frame_generation_frames" Both Live 1,
            "display.frame_generation_guard" Both NextLaunch 1,
            "display.xefg_async" Both Live 1,
            "display.frame_catch_up" Both Live 1,
            "display.fsr_paced" Both NextLaunch 1,
            "display.fsr_motion" Both NextLaunch 1,
            "display.fsr_graphics_present" Both NextLaunch 1,
            "display.mfg_lean" Both NextLaunch 1,
            "display.mfg_decisive" Both NextLaunch 1,
            "display.refresh_slots" Both Live,
        ],
        "VSync and Latency": [
            "display.vsync" Both Live,
            "display.frame_start" Both Live,
            "display.frame_warp" Both NextLaunch,
            "display.frame_latency" Both NextLaunch,
        ],
        "Frame Rate Limits": [
            "display.frame_interval" Both Live,
            "display.menu_frame_rate" Both Live,
        ],
        "Ray Tracing": [
            "display.ray_tracing" Both Live,
            "display.ray_traced_reflections" Both Live 1,
            "display.full_reflections" Both Live 2,
            "display.regeneration_quality" Both Live 2,
            "display.smooth_reflection_shadows" Both NextLaunch 2,
            "display.sharp_reflection_shadows" Both NextLaunch 2,
            "display.ray_traced_lighting" Both Live 1,
            "display.radiance_cache" Both NextLaunch 2,
            "display.cleaner_uncovered_ground" Both NextLaunch 2,
            "display.unrepeated_light_noise" Both NextLaunch 2,
            "display.ray_traced_shadows" Both Live 1,
            "display.sharp_sun_shadows" Both NextLaunch 2,
        ],
        "Detail": [
            "display.texture_detail" Both Live,
            "graphics.lod_scale" Both Live,
            "graphics.grass_lod" Both Live,
            "display.tree_lod_distance" Both Live,
            "title.object_detail" Launcher NextLaunch,
            "display.small_objects" Both Live,
            "display.fine_hair" Both NextLaunch,
            "display.strand_width" Both NextLaunch 1,
        ],
        "Effects": [
            "graphics.motion_blur" Both Live,
            "graphics.motion_blur_scale" Both Live 1,
            "display.depth_of_field" Both Live,
            "display.vignette" Both Live,
            "display.heat_haze" Both Live,
            "display.clearer_heat_haze" Both NextLaunch 1,
        ],
        "Neural Rendering": [
            "display.neural_rendering" Both Live,
            "display.neural_model" Both NextLaunch 1,
            "display.neural_layers" Both NextLaunch 1,
            "display.neural_style" Both Live 1,
            "display.neural_style_grade" Both Live 2,
            "display.neural_grade_acceleration" Both Live 3,
            "display.neural_intensity" Both Live 1,
            "display.neural_local_tone" Both Live 1,
            "display.neural_local_structure" Both Live 1,
            "display.neural_automatic_mask" Both Live 1,
            "display.neural_skin_linked" Both Live 2,
            "display.neural_skin_structure" Both Live 2,
            "display.neural_seed_fixed" Both Live 1,
            "display.neural_pre_history" Both Live 1,
            "display.neural_history_f16" Both Live 1,
            "display.neural_history_strength" Both Live 1,
        ],
    }
    "Performance" {
        "Hardware": [
            "title.console" Launcher NextLaunch,
            "title.affinity" Launcher NextLaunch,
            "driver.raised_power" Launcher NextLaunch,
            "driver.power_mode" Launcher NextLaunch,
            "driver.vulkan" Launcher NextLaunch,
            "driver.gpu" Hidden NextLaunch,
            "driver.env" Hidden NextLaunch,
            "dev.compute_lanes" Launcher NextLaunch,
            "dev.unified_nvidia" Hidden NextLaunch,
            "dev.rt_cores" Hidden NextLaunch,
            "dev.recoded_shaders" Hidden NextLaunch,
        ],
        "Engine": [
            "title.fast_simulation" Both NextLaunch,
            "title.population" Both Live,
            "title.population_people" Both Live 1,
            "title.population_traffic" Both Live 1,
            "title.population_parked" Both Live 1,
            "display.fast_shaders" Both NextLaunch,
        ],
        "Shaders": [
            "run.precompile" Launcher NextLaunch,
            "run.precompile_cpu" Launcher NextLaunch,
            "run.shader_cache" Launcher NextLaunch,
            "run.keep_invalid_cache" Launcher NextLaunch,
            "run.warm_objects" Both NextLaunch,
            "run.rdna1_spread_slots" Hidden NextLaunch,
            "run.adaptive_stock" Hidden NextLaunch,
            "run.rdna1_parallel_regions" Hidden NextLaunch,
            "run.rdna1_box_unroll" Hidden NextLaunch,
            "run.rdna1_box_keys" Hidden NextLaunch,
            "run.rdna1_reuse_batches" Hidden NextLaunch,
            "run.rdna1_stream_pushes" Hidden NextLaunch,
            "run.rdna1_compact_streams" Hidden NextLaunch,
        ],
        "Memory": [
            "run.keep_free" Launcher NextLaunch,
            "run.compile_keep_free" Launcher NextLaunch,
            "run.swap_max" Launcher NextLaunch,
        ],
    }
    "Quality of Life" {
        "Behavior": [
            "title.add_ons" Both NextLaunch,
            "title.mods" Hidden NextLaunch,
            "input.drive_with_stick" Both NextLaunch,
            "title.skip_bink" Both NextLaunch,
            "title.skip_press_play" Both NextLaunch,
        ],
        "Phone": [
            "title.phone_extras" Both NextLaunch,
            "input.rotate_phone_key" Launcher NextLaunch 1,
            "input.style" Hidden NextLaunch,
            "input.phone_walk" Both Live,
        ],
        "Weather and Picture": [
            "title.free_roam_rain" Both NextLaunch,
            "display.clearer_rain" Both NextLaunch,
            "display.detailed_clouds" Both NextLaunch,
            "display.fog_smoothing" Both Live,
            "display.softer_highlights" Both NextLaunch,
            "display.smooth_power_cables" Both NextLaunch,
            "display.colour_filter" Both Live,
            "display.clean_detail_changes" Both NextLaunch,
            "display.smoother_hair" Both NextLaunch,
        ],
        "Glass, Paint and Water": [
            "display.window_glass" Both Live,
            "display.window_glass_strength" Both Live 1,
            "display.window_glass_distance" Both Live 1,
            "display.car_paint" Both Live,
            "display.car_paint_strength" Both Live 1,
            "display.planar_car_mirrors" Both NextLaunch,
            "display.water_filter" Both Live,
            "display.stronger_water_reflections" Both Live 1,
        ],
    }
    "Camera & HUD" {
        "Camera": [
            "title.first_person" Both NextLaunch,
            "display.fov_third_person_foot" Both Live,
            "display.fov_third_person_vehicle" Both Live,
            "display.fov_first_person_foot" Both Live,
            "display.fov_first_person_vehicle" Both Live,
            "display.cutscenes" Both Live,
        ],
        "HUD": [
            "display.hud_scale" Both NextLaunch,
            "display.hud_placement" Both Live,
            "display.minimap_zoom" Both Live,
            "display.phone_navigation" Both Live,
            "title.achievement_popups" Both Live,
        ],
        "Performance Overlay": [
            "display.perf_hud" Both Live,
            "display.perf_hud_corner" Both Live 1,
            "display.perf_hud_scale" Both Live 1,
            "display.perf_hud_alpha" Both Live 1,
            "display.perf_hud_background" Both Live 1,
        ],
        "MangoHud": [
            "display.hud" Both NextLaunch,
            "display.hud_config" Launcher NextLaunch 1,
        ],
    }
    "Controls" {
        "Keyboard": [
            "input.keyboard_mouse" Both NextLaunch,
            "input.keyboard_to_title" Hidden NextLaunch,
            "input.key_binds" Launcher NextLaunch,
            "input.mark_key" Launcher NextLaunch,
        ],
        "Mouse": [
            "input.mouse_sensitivity" Both Live,
            "input.mouse_aim_sensitivity" Both Live,
            "input.mouse_invert_y" Both Live,
            "input.mouse_tune" Launcher NextLaunch,
            "input.mouse_capture" Hidden NextLaunch,
        ],
        "Controller": [
            "input.adaptive_triggers" Both Live,
            "input.trigger_strength" Both Live 1,
            "input.throttle_notch" Both Live 1,
            "input.rumble_strength" Both Live,
            "audio.controller_haptics" Both Live,
            "input.haptics_strength" Both Live 1,
            "audio.quiet_haptics" Both Live 1,
            "audio.mix_rumble" Both Live 1,
            "audio.haptics_gain_db" Both Live 1,
            "audio.controller_speaker" Both Live,
            "audio.speaker_gain_db" Both Live 1,
            "audio.police_radio" Both Live 1,
            "audio.police_scanner" Both Live 1,
            "input.light_bar_color" Both Live,
            "input.light_bar_level" Both Live,
            "input.light_bar_brightness" Both Live 1,
            "input.controller_icons" Both Live,
            "input.background_gamepad" Both Live,
            "input.nintendo_by_label" Both Live,
        ],
        "Controller Buttons": [
            "input.buttons.a" Both Live,
            "input.buttons.b" Both Live,
            "input.buttons.x" Both Live,
            "input.buttons.y" Both Live,
            "input.buttons.lb" Both Live,
            "input.buttons.rb" Both Live,
            "input.buttons.lt" Both Live,
            "input.buttons.rt" Both Live,
            "input.buttons.ls" Both Live,
            "input.buttons.rs" Both Live,
            "input.buttons.view" Both Live,
            "input.buttons.menu" Both Live,
            "input.buttons.up" Both Live,
            "input.buttons.down" Both Live,
            "input.buttons.left" Both Live,
            "input.buttons.right" Both Live,
        ],
    }
    "PengVIn" {
        "Startup and Menu": [
            "title.menu" Launcher NextLaunch,
            "title.splash" Both NextLaunch,
        ],
        "Discord": [
            "discord.status" Launcher NextLaunch,
            "discord.mission" Launcher NextLaunch 1,
            "discord.location" Launcher NextLaunch 1,
            "discord.elapsed" Launcher NextLaunch 1,
            "discord.icon" Launcher NextLaunch 1,
            "discord.custom_icon" Launcher NextLaunch 2,
            "discord.custom_small_icon" Launcher NextLaunch 2,
        ],
    }
}

/// A setting's row, and its place: the index of its section among every section, then its index in that section. The
/// title's own graphics settings are in Custom Graphics, unless the table places them.
pub fn find(key: &str) -> Option<(Row, (usize, usize))> {
    let placed = sections().enumerate().find_map(|(section, rows)| {
        let at = rows.iter().position(|row| row.key == key)?;
        Some((rows[at], (section, at)))
    });
    placed.or_else(|| {
        let last = sections().count();
        graphics_ui::GROUPS.iter().enumerate().skip(1).find_map(|(group, graphics)| {
            let at = graphics.keys.iter().position(|own| *own == key)?;
            let row = Row { key: graphics.keys[at], group: CUSTOM_GRAPHICS, section: graphics.title, ui: Both, applies: NextLaunch, depth: 0 };
            Some((row, (last + group, at)))
        })
    })
}

/// The settings set in under `key`, at every level.
pub fn nested(key: &str) -> &'static [Row] {
    let Some(at) = TABLE.iter().position(|row| row.key == key) else { return &[] };
    let rows = &TABLE[at + 1..];
    &rows[..rows.iter().position(|row| row.depth <= TABLE[at].depth).unwrap_or(rows.len())]
}

/// Whether the section `key` is in has a row of its own in the launcher, which opens and closes it: long lists that few
/// players change.
pub fn closes(key: &str) -> bool {
    find(key).is_some_and(|(row, _)| row.group == CUSTOM_GRAPHICS || matches!(row.section, "Paths" | "Controller Buttons"))
}

pub fn sections() -> impl Iterator<Item = &'static [Row]> {
    TABLE.chunk_by(|a, b| (a.group, a.section) == (b.group, b.section))
}
