//! A complete character look in memory: which model, what is worn, and the continuous settings
//! (height, body sliders). Colours that the game only offers as items (hair colour, makeup, skin
//! tone) are pieces of the outfit. Face sliders and any further parameter find their place here
//! once their game routines are proven; until then nothing is stored for them.

use crate::catalog::{Catalog, Gender};
use crate::outfit::Outfit;

/// Most body sliders one look may hold.
pub const MAX_SLIDERS: usize = 256;
/// Most face sculpt sliders one look may hold.
pub const MAX_FACE_SLIDERS: usize = 64;
/// Most hair colour lines one look may hold.
pub const MAX_HAIR_COL: usize = 16;
/// Most material overrides one look may hold.
pub const MAX_MAT_OVERRIDES: usize = 512;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Appearance {
    /// Ped model name, `None` = leave the player's model alone.
    pub model: Option<String>,
    /// Height in centimetres, `None` = the model's own.
    pub height_cm: Option<f32>,
    /// Whole-body size scale, `None` = the model's own.
    pub body_size: Option<f32>,
    /// Body slider `(game morph id, value)`, in the order they were set.
    sliders: Vec<(u32, f32)>,
    /// Face sculpt sliders `(key, value)`.
    pub face_sliders: Vec<(String, f32)>,
    /// Custom eye colour RGB, `None` = the model's own.
    pub eye_rgb: Option<[u8; 3]>,
    /// Custom hair colour specification lines (payload after `haircol `).
    pub hair_col: Vec<String>,
    /// Per-item zone colourways `(item, colourway)`.
    pub colourways: Vec<(u32, crate::colourway::Colourway)>,
    /// Per-part full-RGB material overrides `(item, part, rgb)`.
    pub mat_overrides: Vec<(u32, u8, [u8; 3])>,
    pub outfit: Outfit,
}

/// A reason a stored look may not apply cleanly.
#[derive(Debug, PartialEq, Eq)]
pub enum Issue {
    /// Piece not in the catalog (may still be valid: the catalog is not the limit of the game).
    UnknownItem(u32),
    /// Piece made for the other body.
    WrongGender(u32),
}

impl Appearance {
    pub fn new() -> Appearance {
        Appearance::default()
    }

    pub fn sliders(&self) -> &[(u32, f32)] {
        &self.sliders
    }

    pub fn slider(&self, id: u32) -> Option<f32> {
        self.sliders.iter().find(|(i, _)| *i == id).map(|(_, v)| *v)
    }

    /// Sets a slider; false (nothing changed) for NaN or infinity, or when `MAX_SLIDERS` are set already.
    pub fn set_slider(&mut self, id: u32, value: f32) -> bool {
        if !value.is_finite() {
            return false;
        }
        if let Some(s) = self.sliders.iter_mut().find(|(i, _)| *i == id) {
            s.1 = value;
            return true;
        }
        if self.sliders.len() >= MAX_SLIDERS {
            return false;
        }
        self.sliders.push((id, value));
        true
    }

    /// Back to the model's default for this slider.
    pub fn clear_slider(&mut self, id: u32) -> bool {
        let before = self.sliders.len();
        self.sliders.retain(|(i, _)| *i != id);
        self.sliders.len() != before
    }

    /// Sets the height; false for a value that is not a finite positive number.
    pub fn set_height(&mut self, cm: f32) -> bool {
        if !(cm.is_finite() && cm > 0.0) {
            return false;
        }
        self.height_cm = Some(cm);
        true
    }

    /// Sets whole-body size; false for a value that is not a finite positive number.
    pub fn set_body_size(&mut self, size: f32) -> bool {
        if !(size.is_finite() && size > 0.0) {
            return false;
        }
        self.body_size = Some(size);
        true
    }

    /// This look without the catalogued pieces made for the other body (uncatalogued pieces stay). A host calls
    /// it for the committed look after the body changed, so that verifying the character can ever succeed.
    pub fn wearable(&self, catalog: &Catalog, body: Gender) -> Appearance {
        let mut out = self.clone();
        out.outfit = Outfit::from_pieces(self.outfit.pieces().iter().copied().filter(|p| catalog.get(p.item).is_none_or(|i| i.gender.fits(body))));
        out
    }

    /// Pieces that may not fit `body`. Pieces of an unknown item are reported but not dropped.
    pub fn check(&self, catalog: &Catalog, body: Gender) -> Vec<Issue> {
        let mut out = Vec::new();
        for p in self.outfit.pieces() {
            match catalog.get(p.item) {
                None => out.push(Issue::UnknownItem(p.item)),
                Some(i) if !i.gender.fits(body) => out.push(Issue::WrongGender(p.item)),
                Some(_) => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outfit::Piece;

    #[test]
    fn sliders_set_replace_clear_and_reject_non_finite() {
        let mut a = Appearance::new();
        assert!(a.set_slider(7, 0.5));
        assert!(a.set_slider(9, -1.0));
        assert!(a.set_slider(7, 0.75));
        assert_eq!(a.sliders(), &[(7, 0.75), (9, -1.0)]);
        assert!(!a.set_slider(7, f32::NAN));
        assert!(!a.set_slider(7, f32::INFINITY));
        assert_eq!(a.slider(7), Some(0.75));
        assert!(a.clear_slider(7));
        assert!(!a.clear_slider(7));
        assert_eq!(a.slider(7), None);
    }

    #[test]
    fn height_must_be_positive_and_finite() {
        let mut a = Appearance::new();
        assert!(!a.set_height(0.0));
        assert!(!a.set_height(-3.0));
        assert!(!a.set_height(f32::NAN));
        assert_eq!(a.height_cm, None);
        assert!(a.set_height(171.5));
        assert_eq!(a.height_cm, Some(171.5));
    }

    #[test]
    fn check_reports_unknown_and_wrong_gender_pieces() {
        let c = Catalog::from_tsv("1\tF\tx\ta\n2\tM\tx\tb\n3\tU\tx\tc\n").unwrap();
        let mut a = Appearance::new();
        a.outfit = Outfit::from_pieces([1, 2, 3, 0x99].map(Piece::new));
        assert_eq!(a.check(&c, Gender::Female), vec![Issue::WrongGender(2), Issue::UnknownItem(0x99)]);
        assert_eq!(a.check(&c, Gender::Male), vec![Issue::WrongGender(1), Issue::UnknownItem(0x99)]);
    }
}
