//! Optional replacement of the native controller glyph movie with original art.
//! Request identity from ProjectLeonida/mandy, `docs/prompt_glyphs.md`.
//!
//! One combined movie lives at `LX_DXR_CONTROL_GLYPHS_FILE` and is patched at
//! runtime by [`live::initial_movie`] to serve a given family. Three per-family
//! overrides are also honoured when a launcher prefers to ship separate pre-
//! patched files:
//!
//! - `LX_DXR_CONTROL_GLYPHS_XBOX_FILE`
//! - `LX_DXR_CONTROL_GLYPHS_PLAYSTATION_FILE`
//! - `LX_DXR_CONTROL_GLYPHS_KEYBOARD_FILE`
//!
//! `LX_DXR_CONTROL_GLYPHS_DIR` (or, by default, the executable's own folder)
//! is scanned for `lx-controles-xbox.gfx`, `lx-controles-playstation.gfx` and
//! `lx-controles-keyboard.gfx` when neither the combined nor the per-family
//! envs are set, so a launcher can drop three files next to `lx_dxr.exe` and
//! have them picked up without any env configuration.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};

use crate::modules::gameinput::prompt_input::{self, Family};
mod live;

const GLYPH_OFFSET: u64 = 0x117d_7000;
const GLYPH_SIZE: usize = 28_148;
const EXPORT: &[u8] = b"platform_xbsx.input_icons.Main_Button_";

pub(super) fn is_archive(path: &str) -> bool {
    path.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("data.rpf"))
}

pub(super) fn is_request(offset: u64, size: usize) -> bool {
    offset == GLYPH_OFFSET && size == GLYPH_SIZE
}

fn valid(movie: &[u8]) -> bool {
    movie.len() == GLYPH_SIZE
        && movie.starts_with(b"GFX*")
        && movie[4..8] == (GLYPH_SIZE as u32).to_le_bytes()
        && movie.windows(EXPORT.len()).any(|bytes| bytes == EXPORT)
}

fn read_movie(path: &Path) -> Option<Vec<u8>> {
    let mut movie = Vec::with_capacity(GLYPH_SIZE);
    let loaded = std::fs::File::open(path)
        .and_then(|file| file.take(GLYPH_SIZE as u64 + 1).read_to_end(&mut movie));
    if loaded.is_err() || !valid(&movie) {
        tracing::warn!(path = %path.display(), "native control glyphs could not be loaded");
        return None;
    }
    Some(movie)
}

fn per_family_env(family: Family) -> &'static str {
    match family {
        Family::Xbox => "LX_DXR_CONTROL_GLYPHS_XBOX_FILE",
        Family::PlayStation => "LX_DXR_CONTROL_GLYPHS_PLAYSTATION_FILE",
        Family::Keyboard => "LX_DXR_CONTROL_GLYPHS_KEYBOARD_FILE",
    }
}

fn family_file_name(family: Family) -> &'static str {
    match family {
        Family::Xbox => "lx-controles-xbox.gfx",
        Family::PlayStation => "lx-controles-playstation.gfx",
        Family::Keyboard => "lx-controles-keyboard.gfx",
    }
}

fn discovery_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("LX_DXR_CONTROL_GLYPHS_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(parent) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        dirs.push(parent);
    }
    dirs
}

fn replacement_for(family: Family) -> Option<Vec<u8>> {
    if let Some(path) = std::env::var_os(per_family_env(family)) {
        return read_movie(Path::new(&path));
    }
    for dir in discovery_dirs() {
        let path = dir.join(family_file_name(family));
        if path.is_file() {
            return read_movie(&path);
        }
    }
    None
}

fn replacement() -> Option<Vec<u8>> {
    if let Some(path) = std::env::var_os("LX_DXR_CONTROL_GLYPHS_FILE") {
        return read_movie(Path::new(&path));
    }
    // When the combined movie is absent but a per-family drop exists next
    // to the exe, serve the current family's file. The live-switch loop in
    // `redraw` keeps using the same movie when the family is unchanged.
    for family in [Family::Xbox, Family::PlayStation, Family::Keyboard] {
        if let Some(movie) = replacement_for(family) {
            return Some(movie);
        }
    }
    None
}

pub(super) fn redraw(original: &[u8]) -> Option<Vec<u8>> {
    static MOVIE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static REPORTED: Once = Once::new();
    if !valid(original) {
        return None;
    }
    let movie = MOVIE.get_or_init(replacement).as_ref()?;
    if prompt_input::enabled() {
        let family = prompt_input::active();
        let Some(movie) = live::initial_movie(movie, family) else {
            REPORTED.call_once(|| tracing::warn!("automatic control glyph library has no unique device slot"));
            return None;
        };
        REPORTED.call_once(|| {
            tracing::info!(?family, "native automatic control glyphs delivered");
            live::start(family);
        });
        Some(movie)
    } else {
        REPORTED.call_once(|| tracing::info!("native control glyphs delivered"));
        Some(movie.clone())
    }
}

pub(super) fn replace(destination: &mut [u8]) {
    if let Some(movie) = redraw(destination) {
        destination.copy_from_slice(&movie);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_checks_the_archive_request_and_movie_identity() {
        assert!(is_archive(r"G:\assets\DATA.RPF"));
        assert!(!is_archive(r"G:\data.rpf\other.rpf"));
        assert!(is_request(GLYPH_OFFSET, GLYPH_SIZE));
        assert!(!is_request(GLYPH_OFFSET + 1, GLYPH_SIZE));

        let mut movie = vec![0; GLYPH_SIZE];
        movie[..4].copy_from_slice(b"GFX*");
        movie[4..8].copy_from_slice(&(GLYPH_SIZE as u32).to_le_bytes());
        assert!(!valid(&movie));
        movie[100..100 + EXPORT.len()].copy_from_slice(EXPORT);
        assert!(valid(&movie));
        assert!(!valid(&movie[..movie.len() - 1]));
    }

    #[test]
    fn per_family_file_names_round_trip() {
        for family in [Family::Xbox, Family::PlayStation, Family::Keyboard] {
            let name = family_file_name(family);
            assert!(name.starts_with("lx-controles-"));
            assert!(name.ends_with(".gfx"));
            let env = per_family_env(family);
            assert!(env.starts_with("LX_DXR_CONTROL_GLYPHS_"));
            assert!(env.ends_with("_FILE"));
        }
    }

    #[test]
    fn read_movie_rejects_a_short_file() {
        let tmp = std::env::temp_dir().join("larp_control_glyphs_short");
        std::fs::write(&tmp, b"not-a-movie").unwrap();
        assert!(read_movie(&tmp).is_none());
        let _ = std::fs::remove_file(&tmp);
    }
}
