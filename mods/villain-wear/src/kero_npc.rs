//! Copy Nearest NPC, Dress Like Me and Saved NPCs (menu: Character screen). Rules: `kero_npc_logic.rs`.
//!
//! The menu (UI thread) asks here; the script tick does the work through the existing paths and answers through
//! `target::tell` (the menu's notices):
//! - Copy Nearest NPC: the nearest person's pairs are read the way the player's are (`player_wear::capture`), made
//!   into a look for the lead (Lucia keeps her body parts), and worn on the lead through `saved_looks::
//!   queue_apply_when_ready` with `wear_on_player` (player_wear: the cross-body fit, the wardrobe, the preview).
//! - Dress Like Me: the target goes to Nearest NPC (the person is dressed directly and keeps the look), then the
//!   lead's pairs go to the preview copy, which is that person.
//! - Saved NPCs: the look (the last copied one, else the nearest person's) is handed to the menu as a saved look.
//! - Match Body (setting): a copied look goes on the lead of its body; Keep It On (setting) is read by appearance.rs.
//!
//! THIRD-PARTY: Kerosene 0.14.0-alpha (MIT, Copyright 2026 ACDevkit and the Kerosene contributors): peds.cpp and
//! wearlook.cpp are the model for the three features and the two settings.

use crate::kero_npc_logic::{self as kl, Ask, Step};
use crate::preview_copy::{player, H};
use crate::target::{self, Kind};
use cac_core::Gender;
use std::sync::Mutex;

/// A look the menu keeps as a saved look: the person's name and pairs, and the body it was made for.
pub struct Saved {
    pub model: u64,
    pub name: String,
    pub pairs: Vec<(u32, u32)>,
    pub lead: Option<Gender>,
}

struct Copied {
    model: u64,
    name: String,
    pairs: Vec<(u32, u32)>,
    female: Option<bool>,
}

struct Active {
    ask: Ask,
    since: u64,
    items: Vec<u32>,
    vars: Vec<(u32, u32)>,
    own: Vec<u32>,
    lead: Gender,
    want: Kind,
    /// When the person was first there to dress: the 2 s ready-to-render wait counts from it (0 = not yet).
    render_since: u64,
}

static ASKED: Mutex<Option<Ask>> = Mutex::new(None);
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
static LAST: Mutex<Option<Copied>> = Mutex::new(None);
static SAVED: Mutex<Vec<Saved>> = Mutex::new(Vec::new());
/// The lead's pairs Dress Like Me waits to put on the person.
/// A saved look's person waiting to be spawned: (model key, pieces).
static SPAWN: Mutex<Option<(u64, Vec<(u32, u32)>)>> = Mutex::new(None);
static DRESS_LOOK: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());
static DRESS_PAIRS: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

/// Save-load teardown: clears pending NPC requests and in-flight dress/spawn jobs.
pub fn on_save_load() {
    if let Ok(mut g) = ASKED.lock() {
        *g = None;
    }
    if let Ok(mut g) = ACTIVE.lock() {
        *g = None;
    }
    if let Ok(mut g) = SPAWN.lock() {
        *g = None;
    }
    if let Ok(mut g) = DRESS_LOOK.lock() {
        g.clear();
    }
    if let Ok(mut g) = DRESS_PAIRS.lock() {
        g.clear();
    }
}

/// UI thread.
pub fn ask(a: Ask) {
    if let Ok(mut g) = ASKED.lock() {
        *g = Some(a);
    }
}

/// UI thread: the looks to add to the saved looks.
pub fn take_saved() -> Vec<Saved> {
    SAVED.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default()
}

fn say(s: &str, good: bool) {
    target::tell(s, good);
}

fn items_of(pairs: &[(u32, u32)]) -> Vec<u32> {
    pairs.iter().map(|p| p.0).collect()
}

/// The nearest person who may be dressed: (ped, model, name, body).
fn nearest(me: H) -> Result<(H, u64, String, Option<bool>), String> {
    let ex = crate::target_logic::Exclude { player: me, partner: crate::preview_copy::partner_handle(), copy: None, original: crate::model_swap::original() };
    let (h, model) = target::nearest(me, &ex, &[])?;
    let name = crate::overlay::person_name(model).unwrap_or_else(|| format!("{model:#x}"));
    let female = match crate::overlay::body_of_key(model) {
        Some(Gender::Female) => Some(true),
        Some(Gender::Male) => Some(false),
        _ => None,
    };
    Ok((h, model, name, female))
}

fn match_body() -> bool {
    cac_core::menu_settings::snapshot().0.on(cac_core::menu_settings::MATCH_BODY)
}

pub fn tick() {
    let now = crate::preview_copy::now_ms();
    if ACTIVE.lock().is_ok_and(|a| a.is_some()) {
        step_active(now);
        return;
    }
    let Some(a) = ASKED.lock().ok().and_then(|mut g| g.take()) else { return };
    let Some(me) = player() else {
        say("No player character right now.", false);
        return;
    };
    if let Some(why) = crate::player_wear::blocked(me) {
        say(&format!("Not now ({}). Nothing changed.", why.replace('_', " ")), false);
        return;
    }
    let started = match a {
        Ask::CopyNearest => begin_copy(me, now),
        Ask::DressLikeMe => begin_dress(me, now),
        Ask::SaveNearest => save_nearest(me),
        Ask::SpawnSaved => begin_spawn(now),
        Ask::DressTarget => begin_dress_target(now),
    };
    if let Err(e) = started {
        target::emit("kero_npc_failed", &[("ask", format!("{a:?}")), ("why", crate::probe_logic::clean(&e))]);
        say(&format!("{e} Nothing changed."), false);
    }
}

/// A piece that is a person's own body: the tables' answer (stays authoritative), else what the title's appearance
/// copy showed (`body_split`).
fn is_body_piece(item: u32) -> bool {
    crate::probe_logic::is_model_anatomy_piece(item) || crate::appearance_logic::JASON_BODY.contains(&item) || crate::body_split::is_body(item)
}

fn begin_copy(me: H, now: u64) -> Result<(), String> {
    let (h, model, name, female) = nearest(me)?;
    let pairs = crate::player_wear::capture(h)?;
    if pairs.is_empty() {
        return Err("That person's outfit could not be read.".into());
    }
    crate::body_split::observe(h, &pairs);
    let played = crate::add_items::player_body().unwrap_or(Gender::Any);
    let lead = kl::lead_for(played, female, match_body());
    let (target_kind, own_worn) = if lead != played && played != Gender::Any {
        match target::resolve_partner(me) {
            Ok(p) => (Kind::Partner, crate::player_wear::capture(p.ped).map(|c| items_of(&c)).unwrap_or_default()),
            Err(_) => (Kind::Me, items_of(&crate::player_wear::capture(me)?)),
        }
    } else {
        (Kind::Me, items_of(&crate::player_wear::capture(me)?))
    };
    let lead = if target_kind == Kind::Partner { lead } else { played };
    let target_model = if target_kind == Kind::Partner {
        match lead {
            Gender::Male => cac_core::JASON_KEY,
            Gender::Female => cac_core::LUCIA_KEY,
            Gender::Any => crate::coll_dress::PLAYER_MODEL.load(std::sync::atomic::Ordering::Relaxed),
        }
    } else {
        crate::coll_dress::PLAYER_MODEL.load(std::sync::atomic::Ordering::Relaxed)
    };
    let own = crate::outfits_logic::own_pieces(target_model);
    // Drop male facial hair when copying an NPC onto a female lead so Lucia never inherits a beard.
    let copy_pairs: Vec<(u32, u32)> = if lead == Gender::Female {
        pairs
            .iter()
            .copied()
            .filter(|&(item, _)| {
                !crate::catalog()
                    .and_then(|c| c.get(item))
                    .is_some_and(|it| it.category == "Facial Hair" && it.gender == Gender::Male)
            })
            .collect()
    } else {
        pairs.clone()
    };
    let (items, vars) = kl::copy_look(&copy_pairs, lead, &own, &own_worn, &is_body_piece);
    target::emit("kero_npc_copy", &[("model", crate::probe_logic::hex64(model)), ("pieces", items.len().to_string()), ("lead", format!("{lead:?}"))]);
    if let Ok(mut l) = LAST.lock() {
        *l = Some(Copied { model, name, pairs, female });
    }
    target::ask(target_kind);
    if let Ok(mut a) = ACTIVE.lock() {
        *a = Some(Active { ask: Ask::CopyNearest, since: now, items, vars, own, lead, want: target_kind, render_since: 0 });
    }
    Ok(())
}

fn begin_dress(me: H, now: u64) -> Result<(), String> {
    let pairs = crate::player_wear::capture(me)?;
    if pairs.is_empty() {
        return Err("Your outfit could not be read.".into());
    }
    crate::body_split::observe(me, &pairs);
    target::ask(Kind::Nearest);
    // the person's body parts are read once they stand as the target (step_active)
    if let Ok(mut d) = DRESS_PAIRS.lock() {
        *d = pairs;
    }
    if let Ok(mut a) = ACTIVE.lock() {
        *a = Some(Active { ask: Ask::DressLikeMe, since: now, items: Vec::new(), vars: Vec::new(), own: Vec::new(), lead: Gender::Any, want: Kind::Nearest, render_since: 0 });
    }
    Ok(())
}

/// Spawn Them (Kerosene's Saved NPCs): a person of the saved model is made in front of the lead, stays after the menu
/// closes, and is dressed in the saved pieces once it stands (step_active).
pub fn spawn_saved(model: u64, pairs: Vec<(u32, u32)>) {
    if let Ok(mut s) = SPAWN.lock() {
        *s = Some((model, pairs));
    }
    ask(Ask::SpawnSaved);
}

/// Dress target: the saved look goes on the person the menu has as its target (the one it stands on now).
pub fn dress_target(pairs: Vec<(u32, u32)>) {
    if let Ok(mut d) = DRESS_LOOK.lock() {
        *d = pairs;
    }
    ask(Ask::DressTarget);
}

fn begin_dress_target(now: u64) -> Result<(), String> {
    let pairs = DRESS_LOOK.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
    if pairs.is_empty() {
        return Err("That look has no outfit.".into());
    }
    let want = kl::dress_target_of(target::status().kind).ok_or("Pick a person as the target first.")?;
    if let Ok(mut d) = DRESS_PAIRS.lock() {
        *d = pairs;
    }
    if let Ok(mut a) = ACTIVE.lock() {
        *a = Some(Active { ask: Ask::DressTarget, since: now, items: Vec::new(), vars: Vec::new(), own: Vec::new(), lead: Gender::Any, want, render_since: 0 });
    }
    Ok(())
}

fn begin_spawn(now: u64) -> Result<(), String> {
    let (model, pairs) = SPAWN.lock().ok().and_then(|mut s| s.take()).ok_or("Nothing to spawn.")?;
    if pairs.is_empty() {
        return Err("That look has no outfit.".into());
    }
    let want = Kind::Create(model);
    target::ask(want);
    target::ask_keep();
    if let Ok(mut d) = DRESS_PAIRS.lock() {
        *d = pairs;
    }
    if let Ok(mut a) = ACTIVE.lock() {
        *a = Some(Active { ask: Ask::SpawnSaved, since: now, items: Vec::new(), vars: Vec::new(), own: Vec::new(), lead: Gender::Any, want, render_since: 0 });
    }
    Ok(())
}

fn save_nearest(me: H) -> Result<(), String> {
    let kept = LAST.lock().ok().and_then(|l| l.as_ref().map(|c| (c.model, c.name.clone(), c.pairs.clone(), c.female)));
    let (model, name, pairs, female) = match kept {
        Some(k) => k,
        None => {
            let (h, model, name, female) = nearest(me)?;
            (model, name, crate::player_wear::capture(h)?, female)
        }
    };
    if pairs.is_empty() {
        return Err("That person's outfit could not be read.".into());
    }
    let lead = female.map(|f| if f { Gender::Female } else { Gender::Male });
    say(&format!("Saved {name}'s look."), true);
    if let Ok(mut s) = SAVED.lock() {
        s.push(Saved { model, name, pairs, lead });
    }
    Ok(())
}

fn step_active(now: u64) {
    let Ok(mut g) = ACTIVE.lock() else { return };
    let Some(a) = g.as_mut() else { return };
    let st = target::status();
    let ready = st.kind == Some(a.want) && (!a.want.is_npc() || st.npc_model != 0);
    let mut step = kl::step(ready, a.since, now);
    if step == Step::Go {
        // Kerosene wearlook.cpp:423-433: a new person is dressed and read only once the game has built it (ready to
        // render, at most 2 s); a person already in the world answers ready at once.
        if let Some(npc) = crate::preview_copy::target() {
            if a.render_since == 0 {
                a.render_since = now.max(1);
            }
            if !crate::target_logic::render_gate(crate::preview_copy::ready_to_render(npc), a.render_since, now) {
                step = Step::Wait;
            }
        }
    }
    if step == Step::Wait {
        return;
    }
    let mut a = g.take().unwrap();
    drop(g);
    match a.ask {
        Ask::CopyNearest => {
            if step == Step::GiveUp && a.want == Kind::Partner {
                // the other lead is not there: the played lead wears it, through the cross-body fit
                target::ask(Kind::Me);
                say("The other lead is not here: the played lead wears the look.", false);
            }
            let note = format!("{} wears the person's outfit.", if a.lead == Gender::Male { "Jason" } else { "Lucia" });
            crate::saved_looks::queue_apply_when_ready(a.lead, None, std::mem::take(&mut a.items), std::mem::take(&mut a.vars), std::mem::take(&mut a.own), true, "copy_nearest_npc", false);
            say(&note, true);
        }
        Ask::DressLikeMe | Ask::SpawnSaved | Ask::DressTarget => {
            let spawned = a.ask == Ask::SpawnSaved;
            let Some(npc) = crate::preview_copy::target().filter(|_| step == Step::Go) else {
                say(if spawned { "The saved person could not be made. Nothing changed." } else { "Nobody stood near enough to dress. Nothing changed." }, false);
                return;
            };
            let pairs = DRESS_PAIRS.lock().map(|d| d.clone()).unwrap_or_default();
            let npc_pairs = crate::player_wear::capture(npc).unwrap_or_default();
            crate::body_split::observe(npc, &npc_pairs);
            let npc_worn = items_of(&npc_pairs);
            let (items, vars, own) = kl::dress_look(&pairs, &npc_worn, &is_body_piece);
            target::emit("kero_npc_dress", &[("pieces", items.len().to_string())]);
            crate::saved_looks::queue_apply_when_ready(Gender::Any, None, items, vars, own, false, if spawned { "spawn_saved_npc" } else if a.ask == Ask::DressTarget { "dress_target" } else { "dress_like_me" }, false);
            say(if spawned { "The saved person stands here and stays." } else if a.ask == Ask::DressTarget { "The person wears the saved look and keeps it when the menu closes." } else { "The person wears your outfit and keeps it when the menu closes." }, true);
        }
        Ask::SaveNearest => {}
    }
}
