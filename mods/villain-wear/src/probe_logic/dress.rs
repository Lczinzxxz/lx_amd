// ------------------------------------------------------------------ whole-outfit dressing (findings/CL)

/// Most (item, variant) pairs one outfit collection holds: COMMIT 0x27743B0 refuses more than 0xFF (findings/BU 4.4).
pub const COLL_MAX_ITEMS: usize = 255;
/// A posted look with no answer from the copy's script in this long: the script thread is not dressing it (fallback).
pub const COLL_ANSWER_MS: u64 = 20_000;
/// Failed applies of the base look before the stand-in is dressed piece by piece instead.
pub const COLL_BASE_FAILS: u8 = 2;
/// The worn list is compared with an applied look this long after the apply (the game's dress job runs later).
pub const COLL_CHECK_MS: u64 = 1_000;
/// Extra readbacks, `COLL_CHECK_MS` apart, before a hairstyle missing from the worn list counts as not shown.
pub const HAIR_WAITS: u8 = 3;
/// How long a look stands still before it is dressed whole once more for its colour (`recolour`).
pub(super) const RECOLOUR_MS: u64 = 1_500;
/// Refreshes closer than this share one re-dress of the changed pieces (`refresh_wanted`, `Post::Refresh`).
pub(super) const REFRESH_SETTLE_MS: u64 = 600;

/// The script thread's answer to a posted look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DressAnswer {
    /// Not answered yet (being built, loading, or the copy's script has not run since).
    Pending,
    /// The collection went on the copy in one APPLY: `asked` pairs, `refused` of them turned away by INSERT.
    Applied { asked: u32, refused: u32 },
    /// This look did not go on (not loaded in time, APPLY returned false, every pair refused); the next one may.
    Failed(String),
    /// Whole-outfit dressing cannot work here (VISE absent, a collection native refused, a routine not this build's).
    Unavailable(String),
}

/// The takeover's way to the script thread (`coll_dress.rs` in the DLL, a mock in the tests).
pub trait DressLink {
    /// Ok: this stand-in can be dressed whole-outfit (it is the preview copy and the natives are there).
    fn ready(&mut self, ped: usize) -> Result<(), String>;
    /// Asks for `look` (item ids; the script thread adds the variants) on `ped`; replaces an unanswered older post.
    fn post(&mut self, seq: u32, ped: usize, look: &[u32]);
    /// As `post`, with variants for some of the look's items (outfits of the Outfits category); a link that cannot
    /// carry them posts the items only (each then takes the player's variant or the default).
    fn post_vars(&mut self, seq: u32, ped: usize, look: &[u32], _vars: &[(u32, u32)]) {
        self.post(seq, ped, look)
    }
    fn poll(&mut self, seq: u32) -> DressAnswer;
    /// The copy's script is running now (it answers posts). A link that cannot tell says yes.
    fn alive(&mut self) -> bool {
        true
    }
    /// Builds and loads `look` ahead without applying it; a later `post` of the same look uses it. A link that cannot
    /// does nothing (the default).
    fn prefetch(&mut self, _ped: usize, _look: &[u32], _vars: &[(u32, u32)]) {}
    /// For a change dressed piece by piece: the game's outfit request for only the (item, variant) pairs going on, so
    /// they go on with their colour layers loaded (a single equip waits only for the piece's own asset,
    /// findings/DK-black-materials.md). A token for `pieces_loaded` (0: cannot; the pieces go on without it).
    fn load_pieces(&mut self, _ped: usize, _pairs: &[(u32, u32)]) -> u32 {
        0
    }
    /// Whether `load_pieces`'s token has loaded. None: it will not.
    fn pieces_loaded(&mut self, _token: u32) -> Option<bool> {
        None
    }
    /// The token's pieces are on (or the change ended): its request is let go.
    fn release_pieces(&mut self, _token: u32) {}
    /// The item's category (its slot): the worn list's def+0x54, else the item record's +0x54. None = not known.
    fn category(&mut self, mtype: u8, item: u32) -> Option<u32>;
    /// The (item, variant) pairs the copy's script would dress `look` with (the player's variants, fur defaults, live
    /// twins and colourways), for single equips (`single_plan`). None: not known (the change goes whole-outfit).
    fn dress_pairs(&mut self, _look: &[u32], _vars: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        None
    }
}

/// No whole-outfit dressing (the wardrobe's own copy, the tests of the piece-by-piece path).
pub struct NoDress;

impl DressLink for NoDress {
    fn ready(&mut self, _: usize) -> Result<(), String> {
        Err("off".into())
    }
    fn post(&mut self, _: u32, _: usize, _: &[u32]) {}
    fn poll(&mut self, _: u32) -> DressAnswer {
        DressAnswer::Unavailable("off".into())
    }
    fn category(&mut self, _: u8, _: u32) -> Option<u32> {
        None
    }
}
