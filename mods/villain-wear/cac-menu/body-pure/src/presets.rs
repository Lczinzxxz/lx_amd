//! Body presets, the pure part: named bodies (the body sliders and the size), one list for every character, applied in
//! one press. A preset is the whole body as it stood, not only the moved sliders, so it looks the same on anyone. It is
//! saved from the Body tab or taken from a character picked in the Character tab. The game side (the file) is
//! `body_presets.rs` in the DLL; applying goes through `shared::ui_apply`.
//!
//! Ported from Modmee 0.41.1 body_presets.inc and copy_modes.inc `cpy_body` (KLVS, Z-ROX), GPL-3.0-or-later: a person's
//! own body controls become the editor's sliders, never their neck and head; a body of the other sex is laid on this one
//! (`laid_on`). The file holds each preset as the body file's own lines (`size`, `c <id> <value>`), so the same clamps
//! and refusals apply on load.

use std::sync::{Mutex, MutexGuard};

use crate::{shared, Group, Overrides, SLIDERS};

pub const MAX_PRESETS: usize = 32;
pub const MAX_NAME: usize = 24;
/// The one list, for every character.
pub const FILE: &str = "villain-wear-bodypresets.txt";
/// The lists of 0.2.3-rc.3 and older, one per character model (`<prefix><model>.txt`).
pub const OLD_PREFIX: &str = "villain-wear-bodypresets-";
/// The files keep four decimals: values this close are the same.
const SAME: f32 = 2e-4;

/// Body controls: (id, value).
pub type Controls = Vec<(u32, f32)>;

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    /// The sex of the body it was taken from, `None` = not known (worn as it is).
    pub female: Option<bool>,
    pub ov: Overrides,
}

pub struct PresetShared {
    pub enabled: bool,
    pub list: Vec<Preset>,
    /// Lucia's and Jason's own body controls: what a body of their sex is measured against (`laid_on`).
    pub leads: [Controls; 2],
    /// The preset last applied or saved (the one Rename and Delete take).
    pub sel: Option<usize>,
    /// Bumped by every change of the list; the DLL writes the file when it differs from `saved_rev`.
    pub rev: u64,
    pub saved_rev: u64,
}

static PRESETS: Mutex<PresetShared> = Mutex::new(PresetShared { enabled: false, list: Vec::new(), leads: [Vec::new(), Vec::new()], sel: None, rev: 0, saved_rev: 0 });

pub fn lock() -> MutexGuard<'static, PresetShared> {
    PRESETS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A name as kept: letters, digits, space, `-` and `_`, trimmed, at most `MAX_NAME` long. `None` when nothing is left.
pub fn clean_name(s: &str) -> Option<String> {
    let t: String = s.trim_start().chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).take(MAX_NAME).collect();
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

fn taken(list: &[Preset], skip: Option<usize>, name: &str) -> bool {
    list.iter().enumerate().any(|(i, p)| Some(i) != skip && p.name.to_lowercase() == name.to_lowercase())
}

/// "Preset 1", "Preset 2"...: the lowest number not taken.
pub fn next_name(list: &[Preset]) -> String {
    (1..).map(|n| format!("Preset {n}")).find(|n| !taken(list, None, n)).unwrap_or_default()
}

/// `name`, or `name 2`, `name 3`... when another preset (not `skip`) has it.
fn free_name(list: &[Preset], skip: Option<usize>, name: &str) -> String {
    if !taken(list, skip, name) {
        return name.to_string();
    }
    (2..)
        .map(|n| {
            let tail = format!(" {n}");
            let head: String = name.chars().take(MAX_NAME - tail.len()).collect();
            format!("{}{tail}", head.trim_end())
        })
        .find(|n| !taken(list, skip, n))
        .unwrap_or_default()
}

fn sex_tag(female: bool) -> &'static str {
    if female { "f" } else { "m" }
}

/// `lead <f|m>` with that lead's own controls, then `preset <name>` with its body lines (`sex <f|m>`, `size`, `c`).
pub fn to_text(list: &[Preset], leads: &[Controls; 2]) -> String {
    let body = |ov: &Overrides| crate::to_text(ov, None).lines().filter(|l| !l.starts_with('#')).map(|l| format!("{l}\n")).collect::<String>();
    let mut t = String::from("# Villain Wear body presets (one list for every character); edits are clamped on load\n");
    for (c, female) in leads.iter().zip([true, false]) {
        if !c.is_empty() {
            t.push_str(&format!("lead {}\n{}", sex_tag(female), body(&controls(c))));
        }
    }
    for p in list {
        t.push_str(&format!("preset {}\n", p.name));
        if let Some(f) = p.female {
            t.push_str(&format!("sex {}\n", sex_tag(f)));
        }
        t.push_str(&body(&p.ov));
    }
    t
}

/// What a file held.
#[derive(Debug, Default, PartialEq)]
pub struct Loaded {
    /// At most `MAX_PRESETS`.
    pub list: Vec<Preset>,
    pub leads: [Controls; 2],
    pub refused: usize,
}

/// Reads a file of `to_text`, and the older per-character files (no `lead`, no `sex`).
pub fn from_text(text: &str) -> Loaded {
    enum Of {
        Lead(usize),
        Preset(Option<String>, Option<bool>),
    }
    let sex = |s: &str| match s.trim() {
        "f" => Some(true),
        "m" => Some(false),
        _ => None,
    };
    let mut out = Loaded::default();
    let mut parts: Vec<(Of, String)> = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(name) = l.strip_prefix("preset ") {
            parts.push((Of::Preset(clean_name(name), None), String::new()));
        } else if let Some(f) = l.strip_prefix("lead ").and_then(sex) {
            parts.push((Of::Lead(usize::from(!f)), String::new()));
        } else if let (Some(f), Some((Of::Preset(_, s), _))) = (l.strip_prefix("sex ").and_then(sex), parts.last_mut()) {
            *s = Some(f);
        } else if let Some((_, body)) = parts.last_mut() {
            body.push_str(l);
            body.push('\n');
        } else {
            out.refused += 1;
        }
    }
    for (of, body) in parts {
        let l = crate::from_text(&body);
        out.refused += l.refused;
        match of {
            Of::Lead(i) => out.leads[i] = l.ov.ctl,
            Of::Preset(Some(name), female) if out.list.len() < MAX_PRESETS && !taken(&out.list, None, &name) => out.list.push(Preset { name, female, ov: l.ov }),
            Of::Preset(..) => out.refused += 1,
        }
    }
    out
}

/// The presets of an older per-character file join the one list; a name already there gets a number.
pub fn join(list: &mut Vec<Preset>, more: Vec<Preset>, female: Option<bool>) {
    for p in more {
        if list.len() < MAX_PRESETS {
            let name = free_name(list, None, &p.name);
            list.push(Preset { name, female: p.female.or(female), ov: p.ov });
        }
    }
}

/// Parses `body_presets = on|off` (default on).
pub fn parse_config(text: &str) -> bool {
    let mut on = true;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("body_presets") {
                on = !matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "0" | "no" | "false");
            }
        }
    }
    on
}

/// The offered ones of `c` as choices.
fn controls(c: &[(u32, f32)]) -> Overrides {
    let mut ov = Overrides::new();
    for (id, v) in c {
        ov.set(*id, Some(*v));
    }
    ov
}

/// The body controls that make a neck: another person's body never brings them (the head stays the wearer's).
fn neck(id: u32) -> bool {
    SLIDERS.iter().any(|s| s.group == Group::NeckHead && s.kind.ids().contains(&id))
}

/// The choices that put `p` on a body of sex `to` whose own controls are `own`. A body of the other sex was read on the
/// other rig: each control is this body's own plus how far the donor stands from the lead of their sex (`kind`), for the
/// controls this body has. A lead never read: the values as they are.
fn laid_on(p: &Preset, to: Option<bool>, own: &[(u32, f32)], leads: &[Controls; 2]) -> Overrides {
    let (Some(from), Some(to)) = (p.female, to) else { return p.ov.clone() };
    if from == to {
        return p.ov.clone();
    }
    let find = |c: &[(u32, f32)], id: u32| c.iter().find(|(i, _)| *i == id).map(|(_, v)| *v);
    let kind = &leads[usize::from(!from)];
    let mut ov = Overrides { size: p.ov.size, ctl: Vec::new() };
    for (id, v) in &p.ov.ctl {
        if let Some(mine) = find(own, *id) {
            ov.set(*id, Some(find(kind, *id).map_or(*v, |k| mine + (v - k))));
        }
    }
    ov
}

/// UI: keeps the body as it stands now as a new preset and selects it. False when no body stands or there is no room.
pub fn ui_save() -> bool {
    let (female, ov) = {
        let s = shared::lock();
        if !(s.enabled && s.ready) {
            return false;
        }
        let mut ov = controls(&s.base);
        for (id, v) in &s.ov.ctl {
            ov.set(*id, Some(*v));
        }
        ov.size = s.ov.size.or(s.own_size);
        (s.female, ov)
    };
    let mut g = lock();
    if !g.enabled || ov.is_empty() || g.list.len() >= MAX_PRESETS {
        return false;
    }
    let name = next_name(&g.list);
    g.push(Preset { name, female, ov });
    true
}

/// What came of `ui_add_body`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    New,
    /// This body is in the list already.
    Already,
    Full,
    /// The character has not stood in the menu yet: their body is not known.
    NotRead,
}

/// UI: the own body of character `model` becomes a preset with their name.
pub fn ui_add_body(model: u64, name: &str) -> Added {
    let Some(b) = shared::body_of(model) else { return Added::NotRead };
    let mut ov = controls(&b.base);
    ov.ctl.retain(|(id, _)| !neck(*id));
    ov.size = b.size;
    let name = clean_name(name).unwrap_or_else(|| "Character".into());
    let same = |p: &Preset| {
        p.female == b.female && p.ov.ctl.len() == ov.ctl.len() && p.ov.ctl.iter().zip(&ov.ctl).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() <= SAME) && p.name.to_lowercase().starts_with(&name.to_lowercase())
    };
    let mut g = lock();
    if !g.enabled {
        return Added::NotRead;
    }
    if g.list.iter().any(same) {
        return Added::Already;
    }
    if g.list.len() >= MAX_PRESETS {
        return Added::Full;
    }
    let name = free_name(&g.list, None, &name);
    g.push(Preset { name, female: b.female, ov });
    Added::New
}

/// UI: preset `i` is selected and put on the character in the menu.
pub fn ui_apply(i: usize) -> bool {
    let (p, leads) = {
        let mut g = lock();
        let Some(p) = g.list.get(i).cloned() else { return false };
        g.sel = Some(i);
        (p, g.leads.clone())
    };
    let ov = {
        let s = shared::lock();
        laid_on(&p, s.female, &s.base, &leads)
    };
    shared::ui_apply(&ov)
}

/// UI: the selected preset takes a new name (a number is added when another has it). Nothing usable typed: it keeps its own.
pub fn ui_rename(name: &str) -> bool {
    let mut g = lock();
    let (Some(i), Some(name)) = (g.sel.filter(|i| *i < g.list.len()), clean_name(name)) else { return false };
    let name = free_name(&g.list, Some(i), &name);
    if g.list[i].name != name {
        g.list[i].name = name;
        g.rev += 1;
    }
    true
}

/// UI: removes the selected preset.
pub fn ui_delete() -> bool {
    let mut g = lock();
    let Some(i) = g.sel.filter(|i| *i < g.list.len()) else { return false };
    g.list.remove(i);
    g.sel = None;
    g.rev += 1;
    true
}

/// DLL: a lead's own controls as read from the title, kept with the presets. A read that differs replaces the last one.
pub fn keep_lead(female: bool, own: &[(u32, f32)]) {
    let own = controls(own).ctl;
    let mut g = lock();
    let was = &mut g.leads[usize::from(!female)];
    let same = was.len() == own.len() && was.iter().zip(&own).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() <= SAME);
    if !own.is_empty() && !same {
        *was = own;
        g.rev += 1;
    }
}

impl PresetShared {
    fn push(&mut self, p: Preset) {
        self.list.push(p);
        self.sel = Some(self.list.len() - 1);
        self.rev += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::Body;

    /// Two controls of the chest, one of the neck.
    fn ids() -> (u32, u32, u32) {
        let of = |g: Group| SLIDERS.iter().find(|s| s.group == g).map(|s| s.kind.ids()).unwrap();
        (of(Group::Chest)[0], of(Group::Legs)[0], of(Group::NeckHead)[0])
    }

    fn preset(name: &str, female: Option<bool>, c: &[(u32, f32)]) -> Preset {
        Preset { name: name.into(), female, ov: controls(c) }
    }

    fn near(a: Option<f32>, b: f32) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-4)
    }

    #[test]
    fn names_are_cleaned_numbered_and_never_twice() {
        assert_eq!(clean_name("  My Look-2_x! "), Some("My Look-2_x".to_string()));
        assert_eq!(clean_name("!!!"), None);
        assert_eq!(clean_name(&"a".repeat(60)).unwrap().len(), MAX_NAME);
        let l = [preset("Preset 1", None, &[]), preset("preset 3", None, &[]), preset(&"b".repeat(MAX_NAME), None, &[])];
        assert_eq!(next_name(&[]), "Preset 1");
        assert_eq!(next_name(&l), "Preset 2");
        assert_eq!(free_name(&l, None, "PRESET 1"), "PRESET 1 2");
        assert_eq!(free_name(&l, Some(0), "PRESET 1"), "PRESET 1", "its own name is free");
        assert_eq!(free_name(&l, None, &"b".repeat(MAX_NAME)).chars().count(), MAX_NAME);
    }

    #[test]
    fn file_round_trip() {
        let (a, b, _) = ids();
        let mut slim = preset("Slim", Some(true), &[(a, 0.5)]);
        slim.ov.size = Some(0.9);
        let list = vec![slim, preset("Mandy", None, &[(a, -0.25), (b, 0.125)])];
        let leads = [controls(&[(a, 0.1)]).ctl, Vec::new()];
        let back = from_text(&to_text(&list, &leads));
        assert_eq!(back, Loaded { list, leads, refused: 0 });
    }

    #[test]
    fn older_per_character_files_join_the_one_list() {
        let (a, _, _) = ids();
        let old = format!("# old\npreset Preset 1\nsize 1.1\nc {a:08x} 0.5000\n");
        let mut list = Vec::new();
        for female in [Some(true), Some(false)] {
            let l = from_text(&old);
            assert_eq!((l.list.len(), l.refused), (1, 0));
            join(&mut list, l.list, female);
        }
        let got: Vec<_> = list.iter().map(|p| (p.name.as_str(), p.female, p.ov.size)).collect();
        assert_eq!(got, [("Preset 1", Some(true), Some(1.1)), ("Preset 1 2", Some(false), Some(1.1))]);
    }

    #[test]
    fn bad_lines_duplicates_and_the_cap_are_refused() {
        let l = from_text("stray\npreset A\nc zzzz 1\npreset a\npreset !!!\npreset B\nsize 1.1\n");
        assert_eq!(l.list.len(), 2, "A and B stay");
        assert_eq!(l.list[1].ov.size, Some(1.1));
        assert_eq!(l.refused, 4, "stray line, bad control, duplicate, empty name");
        let many: String = (0..MAX_PRESETS + 3).map(|i| format!("preset P{i}\nsize 1.0\n")).collect();
        assert_eq!(from_text(&many).list.len(), MAX_PRESETS);
    }

    #[test]
    fn config_default_on() {
        assert!(parse_config(""));
        assert!(!parse_config("body_presets = off"));
    }

    #[test]
    fn a_body_of_the_other_sex_is_laid_on_this_one() {
        let (a, b, _) = ids();
        let man = preset("Man", Some(false), &[(a, 0.7), (b, 0.3)]);
        let leads = [Vec::new(), vec![(a, 0.5)]];
        let on = laid_on(&man, Some(true), &[(a, 0.9)], &leads);
        assert!(near(on.get(a), 1.1), "her own plus how far he is from Jason: {on:?}");
        assert_eq!(on.get(b), None, "a control she does not have");
        assert!(near(laid_on(&man, Some(true), &[(a, 0.9)], &Default::default()).get(a), 0.7), "Jason never read: as it is");
        assert_eq!(laid_on(&man, Some(false), &[], &leads), man.ov, "a man's body on a man");
        assert_eq!(laid_on(&man, None, &[], &leads), man.ov);
    }

    #[test]
    fn a_characters_body_goes_on_another_and_presets_are_named_and_deleted() {
        let _one = shared::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (a, b, n) = ids();
        *lock() = PresetShared { enabled: true, list: Vec::new(), leads: Default::default(), sel: None, rev: 0, saved_rev: 0 };
        assert!(!ui_save(), "no body stands");
        assert_eq!(ui_add_body(7, "Mandy"), Added::NotRead);
        {
            let mut s = shared::lock();
            (s.enabled, s.ready, s.female, s.own_size) = (true, true, Some(true), Some(1.0));
            s.base = vec![(a, 0.2), (b, 0.0), (n, 0.1)];
            s.bodies.push(Body { model: 7, female: Some(true), base: vec![(a, 0.8), (b, 0.0), (n, 0.6)], size: Some(1.0) });
        }
        assert_eq!(ui_add_body(7, "Mandy"), Added::New);
        assert_eq!(ui_add_body(7, "Mandy"), Added::Already);
        assert!(ui_apply(0));
        assert_eq!(shared::lock().ov, controls(&[(a, 0.8)]), "only what differs from her own body is a choice; the neck stays hers");
        // the whole body is kept, so it goes on someone else the same
        assert!(ui_save());
        assert_eq!(lock().list[1].ov.ctl.len(), 3);
        {
            let mut s = shared::lock();
            s.ov = Overrides::new();
            s.base = vec![(a, 0.8), (b, 0.4), (n, 0.1)];
        }
        assert!(ui_apply(1));
        assert_eq!(shared::lock().ov, controls(&[(b, 0.0)]));
        assert!(ui_rename("mandy"));
        assert_eq!(lock().list[1].name, "mandy 2", "taken");
        assert!(!ui_rename("!"), "nothing usable typed: the name stays");
        let rev = lock().rev;
        keep_lead(true, &[(a, 0.2)]);
        keep_lead(true, &[(a, 0.2)]);
        let (now, own) = {
            let g = lock();
            (g.rev, g.leads[0].len())
        };
        assert_eq!((now, own), (rev + 1, 1), "the same read twice is one change");
        assert!(ui_delete());
        assert!(!ui_delete(), "nothing selected");
        assert_eq!(lock().list.len(), 1);
        assert!(!ui_apply(5));
        lock().enabled = false;
        let mut s = shared::lock();
        (s.enabled, s.ready, s.female, s.own_size, s.ov) = (false, false, None, None, Overrides::new());
        s.base.clear();
        s.bodies.clear();
    }
}
