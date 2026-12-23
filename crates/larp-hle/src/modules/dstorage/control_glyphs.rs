//! Optional replacement of the native controller glyph movie with original art.
//! Request identity from ProjectLeonida/mandy, `docs/prompt_glyphs.md`.

use std::io::Read;
use std::sync::{Once, OnceLock};

use crate::modules::gameinput::prompt_input;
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

fn replacement() -> Option<Vec<u8>> {
    let path = std::env::var_os("LX_DXR_CONTROL_GLYPHS_FILE")?;
    let mut movie = Vec::with_capacity(GLYPH_SIZE);
    let loaded = std::fs::File::open(&path)
        .and_then(|file| file.take(GLYPH_SIZE as u64 + 1).read_to_end(&mut movie));
    if loaded.is_err() || !valid(&movie) {
        tracing::warn!(path = %std::path::Path::new(&path).display(), "native control glyphs could not be loaded");
        return None;
    }
    Some(movie)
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
}
