//! What a Quality of Life setting waits for before it changes anything. Both menus read it: a row that waits stays in
//! its place greyed out and names what to change, and one the card can't run is left out.

use pengvin_game::graphics_settings::Quality;
use pengvin_game::resolution::Upscaler;
use pengvin_gpu::host_rt::parts::Part;

use super::{Display, RayTracing, Settings};

/// The one change that comes first, by the key of the setting to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    On(&'static str),
    Off(&'static str),
    /// A higher quality than Low.
    Higher(&'static str),
    Upscaler(Upscaler),
}

impl Need {
    pub fn key(self) -> &'static str {
        match self {
            Self::On(key) | Self::Off(key) | Self::Higher(key) => key,
            Self::Upscaler(_) => "display.upscaler",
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
pub struct Now {
    pub display: Display,
    /// Ray-traced sun shadows are set to Low by the player, not by the preset.
    pub low_sun_shadows: bool,
    /// Global illumination is on Ultra.
    pub ultra_lighting: bool,
    /// DLSS Ray Reconstruction runs.
    pub reconstructs: bool,
    /// The card can run AMD Ray Regeneration, DLSS Ray Reconstruction and FSR 4.
    pub regeneration: bool,
    pub reconstruction: bool,
    pub fsr4: bool,
}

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
            "display.smoother_hair" => match display.upscaler {
                Upscaler::Fsr4 => Ok(()),
                _ if self.fsr4 => need(false, Need::Upscaler(Upscaler::Fsr4)),
                _ => Err(Blocked::Card),
            },
            _ => Ok(()),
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
    matches!(key, "display.window_glass_strength" | "display.window_glass_distance" | "display.car_paint_strength")
}
