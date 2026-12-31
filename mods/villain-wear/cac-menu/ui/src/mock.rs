//! A mock game with believable delays (cold pieces load for a while, equips and take-offs land a few frames
//! later), a studio over it, and the `Backend` the prototype runs on. Nothing here touches a real game.

use std::collections::HashMap;
use std::sync::Arc;

use cac_core::{Appearance, Catalog, Game, GameError, Gender, Outfit, Piece, SaveGate, SaveWait, Studio, TryOnInput};

use crate::backend::{Backend, CommitInfo, Controls, ControlsApi, FrameWork, HookState, View, WardrobeMode, LOOKS};

/// Simulated frame length.
const TICK_MS: u32 = 16;

pub struct MockGame {
    pub worn: Vec<Piece>,
    pending_on: Vec<(Piece, u64)>,
    ready_at: HashMap<Piece, u64>,
    pub clock: u64,
    pub body: Gender,
    /// Frames a cold piece needs to load: derived from its id so a page of cards loads unevenly, like streaming.
    pub slow: bool,
}

impl MockGame {
    pub fn new(worn: Vec<Piece>, body: Gender) -> MockGame {
        let ready_at = worn.iter().map(|p| (*p, 0)).collect();
        MockGame { worn, pending_on: vec![], ready_at, clock: 0, body, slow: true }
    }

    fn load_frames(&self, p: Piece) -> u64 {
        if !self.slow {
            return 2;
        }
        // 8..70 frames (0.13 s .. 1.1 s), with an occasional cold one near 3 s
        let h = (p.item.wrapping_mul(2654435761) >> 7) % 100;
        if h < 6 {
            180
        } else {
            8 + (h as u64 * 62) / 100
        }
    }
}

impl Game for MockGame {
    fn body(&mut self) -> Result<Gender, GameError> {
        Ok(self.body)
    }
    fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
        let now = self.clock;
        let (landed, rest): (Vec<_>, Vec<_>) = self.pending_on.drain(..).partition(|(_, at)| *at <= now);
        self.pending_on = rest;
        self.worn.extend(landed.into_iter().map(|(p, _)| p));
        Ok(self.worn.clone())
    }
    fn request(&mut self, p: Piece) -> Result<(), GameError> {
        let at = self.clock + self.load_frames(p);
        self.ready_at.entry(p).or_insert(at);
        Ok(())
    }
    fn resident(&mut self, p: Piece) -> Result<bool, GameError> {
        Ok(self.ready_at.get(&p).is_some_and(|&at| at <= self.clock))
    }
    fn equip(&mut self, p: Piece) -> Result<(), GameError> {
        self.pending_on.push((p, self.clock + 4));
        Ok(())
    }
    fn unequip(&mut self, item: u32) -> Result<(), GameError> {
        self.worn.retain(|p| p.item != item);
        Ok(())
    }
}

/// The look controls in memory (the prototype and the tests).
pub struct MockControls {
    pub state: Controls,
    pub fail_put_on: Option<String>,
}

impl MockControls {
    pub fn new() -> MockControls {
        MockControls {
            state: Controls {
                mod_on: true,
                look: 13,
                look_count: LOOKS,
                wardrobe: WardrobeMode::Off,
                saved_pieces: 0,
                commit: Some(CommitInfo { pieces: 41, body_added: 14, left_out: 2, acted: 6, left_alone: 190 }),
                hooks: HookState::Placed,
                frame_work: FrameWork::Off,
            },
            fail_put_on: None,
        }
    }
}

impl Default for MockControls {
    fn default() -> Self {
        MockControls::new()
    }
}

impl ControlsApi for MockControls {
    fn read(&self) -> Controls {
        self.state.clone()
    }
    fn set_mod_on(&mut self, on: bool) {
        self.state.mod_on = on;
    }
    fn set_look(&mut self, look: usize) -> bool {
        let cap = self.state.look_count.max(1);
        self.state.look = look.min(cap - 1);
        false
    }
    fn set_wardrobe(&mut self, mode: WardrobeMode) {
        self.state.wardrobe = mode;
    }
    fn save_outfit(&mut self) -> Result<usize, String> {
        self.state.saved_pieces = self.state.commit.as_ref().map_or(0, |c| c.pieces);
        if self.state.saved_pieces == 0 {
            return Err("Nothing to save yet: change something in the game's wardrobe first".into());
        }
        Ok(self.state.saved_pieces)
    }
    fn clear_outfit(&mut self) {
        self.state.saved_pieces = 0;
    }
    fn put_on_now(&mut self) -> Result<(), String> {
        if let Some(e) = &self.fail_put_on {
            return Err(e.clone());
        }
        if self.state.frame_work != FrameWork::On {
            return Err("Not available yet: it needs the in-game thread test".into());
        }
        if self.state.saved_pieces == 0 {
            return Err("No outfit is saved".into());
        }
        Ok(())
    }
}

pub struct MockBackend {
    controls: Box<dyn ControlsApi>,
    catalog: Arc<Catalog>,
    studio: Studio,
    game: MockGame,
    now_ms: u64,
    acc_ms: u32,
}

/// Item ids that stand for body and base pieces: worn, never in the catalog, never removable.
pub const BASE_PIECES: [u32; 3] = [0xB0D1_0001, 0xB0D1_0002, 0xB0D1_0003];

impl MockBackend {
    /// `start` are catalog items the character wears at the start, in addition to the base pieces.
    pub fn new(catalog: Arc<Catalog>, start: &[u32], body: Gender) -> MockBackend {
        Self::new_with_controls(catalog, start, body, Box::new(MockControls::new()))
    }

    /// Like [`MockBackend::new`], supplying `controls` directly so release builds never construct or link `MockControls`.
    pub fn new_with_controls(catalog: Arc<Catalog>, start: &[u32], body: Gender, controls: Box<dyn ControlsApi>) -> MockBackend {
        let mut pieces: Vec<Piece> = BASE_PIECES.iter().map(|&i| Piece::new(i)).collect();
        pieces.extend(start.iter().map(|&i| Piece::new(i)));
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces(pieces.iter().copied());
        MockBackend {
            controls,
            studio: Studio::new(catalog.clone(), look),
            game: MockGame::new(pieces, body),
            catalog,
            now_ms: 0,
            acc_ms: 0,
        }
    }

    /// Replaces the look controls (the DLL passes its own).
    pub fn with_controls(mut self, controls: Box<dyn ControlsApi>) -> MockBackend {
        self.controls = controls;
        self
    }

    pub fn game_mut(&mut self) -> &mut MockGame {
        &mut self.game
    }
}

impl Backend for MockBackend {
    fn catalog(&self) -> &Arc<Catalog> {
        &self.catalog
    }

    fn view(&self) -> View {
        let mut actual = self.game.worn.clone();
        actual.extend(self.game.pending_on.iter().filter(|(_, at)| *at <= self.game.clock).map(|(p, _)| *p));
        View {
            status: self.studio.status(),
            preview: self.studio.preview_piece(),
            committed: self.studio.committed().clone(),
            actual,
            safe_to_save: self.studio.session().safe_to_save(),
        }
    }

    fn send(&mut self, input: TryOnInput) {
        self.studio.input(input, self.now_ms);
    }

    fn set_committed(&mut self, look: Appearance) {
        self.studio.set_committed(look, self.now_ms);
    }

    fn try_save(&mut self) -> Result<Appearance, SaveWait> {
        match self.studio.request_save(&mut self.game, self.now_ms) {
            SaveGate::Go(token) => {
                let look = self.studio.committed().clone();
                self.studio.end_save(token);
                Ok(look)
            }
            SaveGate::Wait(w) => Err(w),
        }
    }

    fn controls(&self) -> Controls {
        self.controls.read()
    }

    fn controls_mut(&mut self) -> &mut dyn ControlsApi {
        &mut *self.controls
    }

    fn advance(&mut self, dt_ms: u32) {
        self.acc_ms += dt_ms.min(250);
        while self.acc_ms >= TICK_MS {
            self.acc_ms -= TICK_MS;
            self.now_ms += TICK_MS as u64;
            self.game.clock += 1;
            self.studio.frame(&mut self.game, self.now_ms);
        }
    }
}
