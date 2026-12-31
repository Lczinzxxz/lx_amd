//! The game, as the engine sees it (`cac_core::Game`). The runtime's adapter is `LiveGame::UNWIRED`: every call answers
//! `Unsupported`, so the job queue, engine and hook run end to end without touching the character. Only the self-test
//! probes (`probe_live`, `probe_hat = on`, default off) build a WIRED one, which calls these routines (RVAs from
//! findings/A-wardrobe.md, prologues checked in `probe_logic::PROLOGUES`, never run before the probes):
//!
//! - `request`/`resident`: BuildItemKey 0x01A67930 -> RequestMetaPedAsset 0x007A0E80 (needs two
//!   non-null 32-byte delegate blocks and a 16-aligned pos[4]) -> IsResident 0x019E4DD0.
//! - `equip`: DirectEquipItem 0x019E4E60, mode 1 (additive).
//! - `unequip`: RemoveMetaPedItem 0x019E50C0 (takes the ped's entity id, ped+0x9c).
//! - `worn`: the MetaPed component list (0x00FE83B0 -> +0x160 count, +0x168 blocks of 3, 0x28 each), read from memory.
//! - `set_body_slider`: 0x27AB8D0, rebind 0x27AB9E0, write again. `set_height`: 0x3E95DF0. (not wired)
//!
//! Every call into the game goes through `guard::guarded`, and a `Fault` becomes `GameError::Fault` (details in
//! `last_fault`).

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use cac_core::{Gender, Game, GameError, Piece};

use crate::probe_logic::{self as pl, Mem};
use crate::wears::probe_calls;
use crate::{guard, mem};

/// What a wired adapter acts on. `ped`/`ent`/`mtype` are refreshed by the probe before every step.
#[derive(Clone, Copy, Debug)]
pub struct Wire {
    pub base: usize,
    pub ped: usize,
    pub ent: u32,
    pub mtype: u8,
    /// RequestAsset's third argument.
    pub request_flag: u32,
    /// key[10] LOD mask.
    pub lod: u8,
    /// request/resident/equip/unequip are allowed (probe_hat). Without it only `body` and `worn` (reads) answer.
    pub writes: bool,
}

pub struct LiveGame {
    wire: Option<Wire>,
    /// The last key built by `request` (for the probe log).
    pub last_key: Option<[u8; 12]>,
}

/// The last fault caught in a wired call: (code, instruction address, touched address).
static FAULT_CODE: AtomicU32 = AtomicU32::new(0);
static FAULT_AT: AtomicUsize = AtomicUsize::new(0);
static FAULT_DATA: AtomicUsize = AtomicUsize::new(0);

pub fn last_fault() -> (u32, usize, usize) {
    (FAULT_CODE.load(Relaxed), FAULT_AT.load(Relaxed), FAULT_DATA.load(Relaxed))
}

/// The DLL's reader: ReadProcessMemory on its own process (an unreadable address is a failed read, never a fault).
pub struct ProcMem;

impl Mem for ProcMem {
    fn bytes(&self, address: usize, out: &mut [u8]) -> bool {
        mem::bytes(address, out)
    }
}

fn call<R>(what: &'static str, f: impl FnOnce() -> R) -> Result<R, GameError> {
    guard::guarded(f).map_err(|fault| {
        FAULT_CODE.store(fault.code, Relaxed);
        FAULT_AT.store(fault.address, Relaxed);
        FAULT_DATA.store(fault.data, Relaxed);
        GameError::Fault(what)
    })
}

impl LiveGame {
    /// The runtime's adapter: answers `Unsupported` to everything (unchanged behaviour).
    pub const UNWIRED: LiveGame = LiveGame { wire: None, last_key: None };

    pub fn wired(w: Wire) -> LiveGame {
        LiveGame { wire: Some(w), last_key: None }
    }

    pub fn retarget(&mut self, ped: usize, ent: u32, mtype: u8) {
        if let Some(w) = self.wire.as_mut() {
            w.ped = ped;
            w.ent = ent;
            w.mtype = mtype;
        }
    }

    fn writable(&self) -> Result<Wire, GameError> {
        match self.wire {
            Some(w) if w.writes => Ok(w),
            _ => Err(GameError::Unsupported),
        }
    }

    /// The ped is still the one the probe saw: readable, same entity id, a draw proxy (APPLY refuses a ped without).
    fn ped_ready(w: &Wire) -> Result<(), GameError> {
        if pl::plausible(w.ped as u64).is_none() {
            return Err(GameError::NotReady);
        }
        let ent = mem::u32(w.ped + pl::PED_ENT).ok_or(GameError::NotReady)?;
        let draw = mem::u64(w.ped + pl::PED_DRAW).ok_or(GameError::NotReady)?;
        if ent != w.ent || draw == 0 {
            return Err(GameError::NotReady);
        }
        Ok(())
    }

    /// The 12-byte item key: BuildItemKey(key, item, metaped type, pack), then key[10] = LOD mask. A zeroed key is the
    /// game's refusal (invalid gender/variation).
    pub fn key(&self, piece: Piece) -> Result<[u8; 12], GameError> {
        let w = self.writable()?;
        let mut key = [0u8; 12];
        call("BuildItemKey faulted", || probe_calls::build_key(w.base, &mut key, piece.item, u32::from(w.mtype), piece.pack))?;
        if key[..4] == [0, 0, 0, 0] {
            return Err(GameError::Refused("BuildItemKey refused the item (zeroed key)"));
        }
        key[10] = w.lod;
        Ok(key)
    }
}

impl Game for LiveGame {
    fn body(&mut self) -> Result<Gender, GameError> {
        match self.wire {
            Some(w) => Ok(if w.mtype == 0 { Gender::Male } else { Gender::Female }),
            None => Err(GameError::Unsupported),
        }
    }

    /// The live component list. The pack of a worn slot is not located (BR s4), so it is reported as 0 (unknown).
    fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
        let Some(w) = self.wire else { return Err(GameError::Unsupported) };
        let meta = pl::component(&ProcMem, w.base, w.ent, pl::COL_METAPED).map_err(|_| GameError::NotReady)?.ok_or(GameError::NotReady)?;
        let (slots, _) = pl::read_worn(&ProcMem, meta).map_err(|_| GameError::NotReady)?;
        Ok(slots.iter().map(|s| Piece { item: s.item, pack: 0 }).collect())
    }

    fn request(&mut self, piece: Piece) -> Result<(), GameError> {
        let w = self.writable()?;
        Self::ped_ready(&w)?;
        let key = self.key(piece)?;
        self.last_key = Some(key);
        call("RequestAsset faulted", || probe_calls::request(w.base, &key, w.request_flag))
    }

    fn resident(&mut self, piece: Piece) -> Result<bool, GameError> {
        let w = self.writable()?;
        let key = self.key(piece)?;
        call("IsResident faulted", || probe_calls::resident(w.base, &key)).map(|r| r != 0)
    }

    fn equip(&mut self, piece: Piece) -> Result<(), GameError> {
        let w = self.writable()?;
        Self::ped_ready(&w)?;
        // a piece can push another out of its slot: an experimental small size goes back to the floor first
        crate::size_guard::before_dress(w.ped).map_err(GameError::Refused)?;
        let key = self.key(piece)?;
        // mode 1 = additive (stack); the list argument is null as in Kerosene and Menyoo
        match call("DirectEquipItem faulted", || probe_calls::equip(w.base, w.ped, &key, 1))? {
            0 => Err(GameError::Refused("DirectEquipItem returned 0")),
            _ => Ok(()),
        }
    }

    fn unequip(&mut self, item: u32) -> Result<(), GameError> {
        let w = self.writable()?;
        Self::ped_ready(&w)?;
        crate::size_guard::before_dress(w.ped).map_err(GameError::Refused)?;
        call("RemoveMetaPedItem faulted", || probe_calls::remove(w.base, w.ent, item, 0))
    }
}
