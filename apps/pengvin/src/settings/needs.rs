//! What a graphics setting waits for before it changes anything. Both menus read it: a row that waits stays in
//! its place greyed out and names what to change, and one the card can't run is left out.

use pengvin_core::config::Choice;
use pengvin_game::graphics_settings::{Graphics, Quality};
use pengvin_game::resolution::Upscaler;
use pengvin_gpu::host_rt::parts::Part;

use super::{Display, FrameGeneration, RayTracing, Settings};

/// The one change that comes first, by the key of the setting to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    On(&'static str),
    Off(&'static str),
    /// A higher quality than Low.
    Higher(&'static str),
    Upscaler(Upscaler),
    /// Any upscaler. The one named is the best this card runs.
    AnyUpscaler(Upscaler),
    /// Built-in TAAU cannot run the feature.
    ExternalUpscaler(Upscaler),
}

impl Need {
    pub fn key(self) -> &'static str {
        match self {
            Self::On(key) | Self::Off(key) | Self::Higher(key) => key,
            Self::Upscaler(_) | Self::AnyUpscaler(_) | Self::ExternalUpscaler(_) => "display.upscaler",
        }
    }

    /// The value of its setting that meets it. None where the player has to pick one of several.
    pub fn value(self) -> Option<toml::Value> {
        match self {
            Self::On(RAY_TRACING) => Some(Choice::new(&RayTracing::On, "").value),
            Self::On(RECONSTRUCTION | FRAME_GENERATION) => None,
            Self::Off(RECONSTRUCTION) => Some("off".into()),
            Self::On(_) => Some(true.into()),
            Self::Off(_) => Some(false.into()),
            Self::Higher(_) => Some("medium".into()),
            Self::Upscaler(upscaler) | Self::AnyUpscaler(upscaler) | Self::ExternalUpscaler(upscaler) => {
                Some(Choice::new(&upscaler, "").value)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    Needs(Need),
    /// Nothing the player can change makes it run on this card.
    Card,
}

/// What the settings and the card offer, as the launcher's file or the pause menu's draft has it.
#[derive(Clone)]
pub struct Now {
    pub display: Display,
    /// Ray-traced sun shadows are set to Low by the player, not by the preset.
    pub low_sun_shadows: bool,
    pub motion_blur: bool,
    /// Global illumination is on Ultra.
    pub ultra_lighting: bool,
    /// DLSS Ray Reconstruction runs.
    pub reconstructs: bool,
    /// The card can run AMD Ray Regeneration, DLSS Ray Reconstruction and FSR 4.
    pub regeneration: bool,
    pub reconstruction: bool,
    pub fsr4: bool,
}

const FRAME_GENERATION: &str = "display.frame_generation";
const RAY_TRACING: &str = "display.ray_tracing";
const REFLECTIONS: &str = "display.ray_traced_reflections";
const REGENERATION: &str = "display.ray_regeneration";
const RECONSTRUCTION: &str = "display.ray_reconstruction";
const FULL_REFLECTIONS: &str = "display.full_reflections";
const SUN_SHADOWS: &str = "graphics.rt_directional_shadows";

fn need(met: bool, need: Need) -> Result<(), Blocked> {
    if met { Ok(()) } else { Err(Blocked::Needs(need)) }
}

impl Now {
    pub fn of(settings: &Settings, regeneration: bool, reconstruction: bool) -> Self {
        Self {
            low_sun_shadows: settings.graphics.rt_directional_shadows == Some(Quality::Low),
            motion_blur: settings.graphics.motion_blur
                .or(Graphics::preset_values(settings.graphics.preset).motion_blur).unwrap_or(true),
            ultra_lighting: settings.picks_ultra_lighting(),
            reconstructs: settings.reconstructs_rays(),
            regeneration,
            reconstruction,
            fsr4: regeneration,
            display: settings.display.clone(),
        }
    }

    /// Whether `key` changes anything now, and what stands in its way when it does not.
    pub fn check(&self, key: &str) -> Result<(), Blocked> {
        let display = &self.display;
        match key {
            "display.upscaler_quality" => need(display.upscaler != Upscaler::Off, Need::AnyUpscaler(self.best_upscaler())),
            "display.dlss_preset" => match display.upscaler {
                Upscaler::Dlss => Ok(()),
                _ if self.reconstruction => need(false, Need::Upscaler(Upscaler::Dlss)),
                _ => Err(Blocked::Card),
            },
            "display.fsr4_model" => match display.upscaler {
                Upscaler::Fsr4 => Ok(()),
                _ if self.fsr4 => need(false, Need::Upscaler(Upscaler::Fsr4)),
                _ => Err(Blocked::Card),
            },
            // While it is on, it can always be switched off.
            FRAME_GENERATION if display.frame_generation != FrameGeneration::Off => Ok(()),
            FRAME_GENERATION => self.upscaled(),
            "display.frame_generation_frames" => {
                self.upscaled()?;
                need(display.frame_generation != FrameGeneration::Off, Need::On(FRAME_GENERATION))
            }
            "graphics.motion_blur_scale" => need(self.motion_blur, Need::On("graphics.motion_blur")),
            REFLECTIONS | "display.ray_traced_lighting" | "display.ray_traced_shadows" => {
                need(display.ray_tracing != RayTracing::Minimal, Need::On(RAY_TRACING))
            }
            RECONSTRUCTION => match display.upscaler {
                Upscaler::Dlss => Ok(()),
                _ if self.reconstruction => need(false, Need::Upscaler(Upscaler::Dlss)),
                _ => Err(Blocked::Card),
            },
            REGENERATION => self.regenerable(),
            "display.regeneration_quality" => {
                self.regenerable()?;
                need(display.ray_regeneration, Need::On(REGENERATION))?;
                self.reflections()?;
                need(display.full_reflections || self.ultra_lighting, Need::On(FULL_REFLECTIONS))
            }
            "display.sharp_sun_shadows" => {
                self.filtered()?;
                need(display.traces_shadows(), self.part("display.ray_traced_shadows"))?;
                need(!self.low_sun_shadows, Need::Higher(SUN_SHADOWS))
            }
            "display.cleaner_uncovered_ground" => {
                let lit = !self.minimal() && display.ray_tracing_parts_off() & Part::Lighting.bit() == 0;
                need(lit, self.part("display.ray_traced_lighting"))?;
                need(!self.reconstructs, Need::Off(RECONSTRUCTION))?;
                need(!self.regenerates(), Need::Off(REGENERATION))
            }
            "display.unrepeated_light_noise" => {
                let lit = !self.minimal() && display.ray_tracing_parts_off() & Part::Lighting.bit() == 0;
                need(lit, self.part("display.ray_traced_lighting"))
            }
            "display.clearer_heat_haze" => need(display.heat_haze, Need::On("display.heat_haze")),
            "display.water_filter" => self.water(),
            "display.stronger_water_reflections" => {
                self.water()?;
                need(display.water_filter, Need::On("display.water_filter"))
            }
            "display.window_glass" | "display.car_paint" => self.glazed(),
            "display.window_glass_strength" | "display.window_glass_distance" => {
                self.glazed()?;
                need(display.window_glass, Need::On("display.window_glass"))
            }
            "display.car_paint_strength" => {
                self.glazed()?;
                need(display.car_paint, Need::On("display.car_paint"))
            }
            FULL_REFLECTIONS => {
                need(!self.reconstructs, Need::Off(RECONSTRUCTION))?;
                self.reflections()
            }
            "display.smooth_reflection_shadows" | "display.planar_car_mirrors" => self.reflections(),
            "display.sharp_reflection_shadows" => {
                self.reflections()?;
                need(self.full_reflections() || !self.reconstructs, Need::Off(RECONSTRUCTION))?;
                need(self.full_reflections(), Need::On(FULL_REFLECTIONS))
            }
            "display.radiance_cache" => {
                need(!display.ray_tracing.disables_gi(display.ray_traced_lighting), self.part("display.ray_traced_lighting"))
            }
            "display.strand_width" => {
                self.check("display.fine_hair")?;
                need(display.fine_hair, Need::On("display.fine_hair"))
            }
            "display.fine_hair" => self.upscaled(),
            "display.smoother_hair" => match display.upscaler {
                Upscaler::Fsr4 => need(!display.fine_hair, Need::Off("display.fine_hair")),
                _ if self.fsr4 => need(false, Need::Upscaler(Upscaler::Fsr4)),
                _ => Err(Blocked::Card),
            },
            _ => Ok(()),
        }
    }

    /// Every change `key` waits for, in order, and whether they are all that stands in its way.
    pub fn steps(&self, key: &str) -> (Vec<Need>, bool) {
        let mut now = self.clone();
        let mut steps = Vec::new();
        loop {
            match now.check(key) {
                Ok(()) => return (steps, true),
                Err(Blocked::Card) => return (steps, false),
                Err(Blocked::Needs(need)) if steps.contains(&need) => return (steps, false),
                Err(Blocked::Needs(need)) => {
                    steps.push(need);
                    now.meet(need);
                }
            }
        }
    }

    /// Makes the change here only, to see what is left to do after it.
    fn meet(&mut self, need: Need) {
        let display = &mut self.display;
        let on = matches!(need, Need::On(_));
        match need {
            Need::Upscaler(upscaler) | Need::AnyUpscaler(upscaler) | Need::ExternalUpscaler(upscaler) => {
                display.upscaler = upscaler;
                self.reconstructs = display.reconstructs();
            }
            Need::Higher(_) => self.low_sun_shadows = false,
            Need::On(key) | Need::Off(key) => match key {
                RAY_TRACING => display.ray_tracing = if on { RayTracing::On } else { RayTracing::Minimal },
                RECONSTRUCTION => self.reconstructs = on,
                REFLECTIONS => display.ray_traced_reflections = on,
                "display.ray_traced_lighting" => display.ray_traced_lighting = on,
                "display.ray_traced_shadows" => display.ray_traced_shadows = on,
                REGENERATION => display.ray_regeneration = on,
                FULL_REFLECTIONS => display.full_reflections = on,
                "display.heat_haze" => display.heat_haze = on,
                "display.water_filter" => display.water_filter = on,
                "display.window_glass" => display.window_glass = on,
                "display.fine_hair" => display.fine_hair = on,
                "display.car_paint" => display.car_paint = on,
                "graphics.motion_blur" => self.motion_blur = on,
                _ => {}
            },
        }
    }

    /// The upscaler with the best picture that this card runs.
    fn best_upscaler(&self) -> Upscaler {
        if self.fsr4 {
            Upscaler::Fsr4
        } else if self.reconstruction {
            Upscaler::Dlss
        } else {
            Upscaler::Fsr3
        }
    }

    /// The ray-traced part `key`: its own switch only works in Custom.
    fn part(&self, key: &'static str) -> Need {
        Need::On(if self.display.ray_tracing == RayTracing::Custom { key } else { RAY_TRACING })
    }

    fn minimal(&self) -> bool {
        self.display.ray_tracing_mode() == RayTracing::Minimal
    }

    fn regenerates(&self) -> bool {
        self.regeneration && self.display.ray_regeneration && !self.reconstructs && !self.minimal()
    }

    fn upscaled(&self) -> Result<(), Blocked> {
        need(self.display.fidelityfx().preset().is_some(), Need::ExternalUpscaler(self.best_upscaler()))
    }

    fn regenerable(&self) -> Result<(), Blocked> {
        if !self.regeneration {
            // One left on from another card can still be turned off.
            return if self.display.ray_regeneration { Ok(()) } else { Err(Blocked::Card) };
        }
        need(!self.reconstructs, Need::Off(RECONSTRUCTION))?;
        need(!self.minimal(), self.part(REFLECTIONS))
    }

    /// Ray Regeneration or Ray Reconstruction cleans up the rays, by the one this card is best at.
    fn filtered(&self) -> Result<(), Blocked> {
        if self.reconstructs {
            return Ok(());
        }
        if self.regeneration {
            self.regenerable()?;
            return need(self.display.ray_regeneration, Need::On(REGENERATION));
        }
        if !self.reconstruction {
            return Err(Blocked::Card);
        }
        need(self.display.upscaler == Upscaler::Dlss, Need::Upscaler(Upscaler::Dlss))?;
        need(false, Need::On(RECONSTRUCTION))
    }

    fn reflections(&self) -> Result<(), Blocked> {
        need(self.display.traces_reflections(), self.part(REFLECTIONS))
    }

    fn glazed(&self) -> Result<(), Blocked> {
        self.filtered()?;
        need(!self.minimal(), self.part(REFLECTIONS))?;
        self.reflections()
    }

    fn full_reflections(&self) -> bool {
        self.display.traces_full_reflections() || self.reconstructs && pengvin_gpu::external::raw::FULL_RAYS.on()
    }

    /// With full-resolution reflections, only Ray Regeneration leaves the water to filter.
    fn water(&self) -> Result<(), Blocked> {
        need(!self.reconstructs, Need::Off(RECONSTRUCTION))?;
        let ultra = self.ultra_lighting && self.display.traces_reflections() && !self.display.title_gi_off();
        if !(self.full_reflections() || ultra) || self.regenerates() {
            return Ok(());
        }
        if self.regeneration {
            return self.filtered();
        }
        if ultra { Err(Blocked::Card) } else { need(false, Need::Off(FULL_REFLECTIONS)) }
    }
}

/// A slider that only tunes the switch above it. It shows once that switch is on.
pub fn tunes(key: &str) -> bool {
    matches!(key, "display.strand_width" | "display.window_glass_strength" | "display.window_glass_distance" | "display.car_paint_strength")
}
