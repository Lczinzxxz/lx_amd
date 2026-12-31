//! The same view with several values of a setting, for the settings that change the picture.

use pengvin_core::config::en;

/// The source belongs to the individual picture. Even values of one setting can come from different cards.
pub struct Picture {
    pub value: &'static str,
    pub source: &'static str,
    jpeg: &'static [u8],
}

const NVIDIA: &str = en("Captured on RTX 50 series (NVK), 2560x1440");
const AMD: &str = en("Captured on Radeon RX 9070 XT (RADV), 2560x1440");

macro_rules! pictures {
    ($($key:literal: $($n:literal $value:literal $source:ident),+;)+) => {
        &[$(($key, &[$(Picture {
            value: en($value),
            source: $source,
            jpeg: include_bytes!(concat!("pictures/", $key, ".", $n, ".jpg")),
        }),+])),+]
    };
}

const PICTURES: &[(&str, &[Picture])] = pictures! {
    "display.ray_tracing": 1 "Minimal" NVIDIA, 2 "On" NVIDIA;
    "display.ray_traced_reflections": 1 "Off" NVIDIA, 2 "On" NVIDIA;
    "display.ray_traced_lighting": 1 "Off" NVIDIA, 2 "On" NVIDIA;
    "display.texture_detail": 1 "100%" NVIDIA, 2 "25%" NVIDIA;
    "display.tree_lod_distance": 1 "1" NVIDIA, 2 "10" NVIDIA;
    "display.vignette": 1 "Off" AMD, 2 "On" AMD;
    "display.anti_aliasing": 1 "Off" NVIDIA, 2 "TAA 2" NVIDIA;
    "display.upscaler": 1 "Off (Native)" NVIDIA, 2 "Built-in TAAU" NVIDIA, 3 "AMD FSR 3.1" NVIDIA, 4 "Intel XeSS" NVIDIA, 5 "DLSS" NVIDIA, 6 "AMD FSR 4" AMD;
    "display.upscaler_quality": 1 "Ultra Performance (33%)" NVIDIA, 2 "Performance (50%)" NVIDIA, 3 "Balanced (59%)" NVIDIA, 4 "Quality (67%)" NVIDIA, 5 "Native AA (100%)" NVIDIA;
    "display.dlss_preset": 1 "J" NVIDIA, 2 "K" NVIDIA, 3 "L" NVIDIA, 4 "M" NVIDIA;
    "display.ray_regeneration": 1 "Off" AMD, 2 "On" AMD;
};

/// The settings between whose values nobody could see a difference in still pictures of their best places.
const UNCHANGED: &[&str] = &["graphics.lod_scale"];

/// Whether a setting seems to change nothing that shows.
pub fn unchanged(key: &str) -> bool {
    UNCHANGED.contains(&key)
}

fn of(key: &str) -> &'static [Picture] {
    PICTURES.iter().find(|(name, _)| *name == key).map_or(&[], |(_, pictures)| pictures)
}

pub fn has(key: &str) -> bool {
    !of(key).is_empty()
}

pub fn decoded(picture: &Picture) -> image::DynamicImage {
    image::load_from_memory_with_format(picture.jpeg, image::ImageFormat::Jpeg).unwrap_or_default()
}

/// The picture of `value`, or of the nearest number that has one.
pub fn at(key: &str, value: &str) -> Option<&'static Picture> {
    let number = |text: &str| match text.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok().map(|percent| percent / 100.0),
        None => text.parse().ok(),
    };
    // The launcher and the pause menu mark a value that is the preset's or that no console uses.
    let value = value.strip_suffix(super::INHERITED_MARK).unwrap_or(value);
    let value = value.strip_suffix(" (experimental)").unwrap_or(value);
    // The pause menu writes the maker before DLSS, and "Preset" before the letter of one.
    let value = ["NVIDIA ", "Preset "].iter().find_map(|word| value.strip_prefix(word)).unwrap_or(value);
    let pictures = of(key);
    pictures.iter().find(|picture| picture.value == value).or_else(|| {
        let wanted = number(value)?;
        let apart = |picture: &&Picture| number(picture.value).map_or(f64::INFINITY, |at| (at - wanted).abs());
        pictures.iter().filter(|picture| number(picture.value).is_some()).min_by(|a, b| apart(a).total_cmp(&apart(b)))
    })
}
