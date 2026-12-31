use super::*;
use cac_core::Gender::{Female, Male};

#[test]
fn partner_copy_is_edited_in_its_own_body_not_the_played_one() {
    // 12-14 partner diagnostic: Jason's copy while playing Lucia (no person target, lead = male)
    assert_eq!(edited_body_code(None, Some(Male)), 1);
    assert_eq!(edited_body_code(None, Some(Female)), 2);
}

#[test]
fn no_target_follows_the_played_body_and_a_person_wins() {
    assert_eq!(edited_body_code(None, None), 0);
    assert_eq!(edited_body_code(Some(Some(Female)), Some(Male)), 2);
    assert_eq!(edited_body_code(Some(Some(Male)), None), 1);
    assert_eq!(edited_body_code(Some(None), None), 3);
}

#[test]
fn a_whole_look_with_no_black_prone_piece_is_not_dressed_again_after_it_settles() {
    struct Answers(Vec<Vec<u32>>);
    impl DressLink for Answers {
        fn ready(&mut self, _: usize) -> Result<(), String> {
            Ok(())
        }
        fn post(&mut self, _: u32, _: usize, look: &[u32]) {
            self.0.push(look.to_vec());
        }
        fn poll(&mut self, _: u32) -> DressAnswer {
            DressAnswer::Applied { asked: 2, refused: 0 }
        }
        fn category(&mut self, _: u8, _: u32) -> Option<u32> {
            None
        }
    }
    struct NoGame;
    impl Game for NoGame {
        fn body(&mut self) -> Result<cac_core::Gender, GameError> {
            Err(GameError::Fault("unused"))
        }
        fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
            Ok(Vec::new())
        }
        fn request(&mut self, _: Piece) -> Result<(), GameError> {
            Ok(())
        }
        fn resident(&mut self, _: Piece) -> Result<bool, GameError> {
            Ok(true)
        }
        fn equip(&mut self, _: Piece) -> Result<(), GameError> {
            Ok(())
        }
        fn unequip(&mut self, _: u32) -> Result<(), GameError> {
            Ok(())
        }
    }
    let _g = TEST_COPY_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_copy_slots(Vec::new());
    // a combine test (same lock) leaves the material re-dress flag set; it would add a fourth dress here
    MAT_OVERRIDE_DIRTY.store(false, std::sync::atomic::Ordering::Relaxed);
    let mut t = Takeover::new(vec![0x2001], 5, 5);
    let base = vec![0x1001, 0x1002];
    let mut dress = Answers(Vec::new());
    let mut lines = Vec::new();
    let mut log = |ev: &str, kv: &[(&str, String)]| lines.push(format!("{ev} {kv:?}"));
    let mut fit = |_: u8, _: u32| -> FitAnswer { Ok(Some(true)) };
    let mut game = NoGame;
    // within one preview's turn (cycle 5 s): the base and the preview, each once (owner 12-20: a second whole dress
    // flashed the bare body; only new black-prone pieces get a re-apply, each alone: refresh_tests)
    for ms in (0..4_500).step_by(100) {
        let worn = dress.0.last().cloned().unwrap_or_else(|| base.clone());
        let s = StandIn { ped: 0x1000, ent: 1, mtype: 0, worn: Some(worn), base: Some(base.clone()) };
        t.step(ms, 0x2000, Some(&s), &mut fit, &mut game, &mut dress, &mut log);
    }
    let redone = lines.iter().filter(|l| l.starts_with("takeover_recolour")).count();
    assert_eq!(redone, 0, "{lines:?}");
    assert_eq!(dress.0.len(), 2, "the base and the preview: {:?} {lines:#?}", dress.0);
}

#[test]
fn a_cleared_pick_is_a_newer_pick_of_nothing() {
    let cur = (7u64 << 32) | 0x1234;
    let c = cleared_pick(cur);
    assert_eq!(unpack_pick(c), Some((8, 0)), "newer sequence, item 0: the takeover ignores it");
    assert_eq!(unpack_pick(cleared_pick(u64::from(u32::MAX) << 32)), Some((1, 0)), "sequence 0 means no pick, never produced");
    assert_eq!(unpack_pick(cleared_pick(0)), Some((1, 0)));
}

#[test]
fn takeover_apply_look_replaces_base_sets_whole_next_and_is_undoable() {
    let _g = TEST_COPY_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_copy_slots(Vec::new());
    let mut t = Takeover::new(Vec::new(), 5, 5);
    t.target = Some((0x1000, 1));
    t.baseline = vec![0xA001, 0x1001];
    t.start = t.baseline.clone();
    t.displaced = vec![(0x1001, vec![0x0999], Vec::new())];
    t.set_catalog(Box::new(|i| match i {
        0x1001 | 0x2001 => Some("Shirts".into()),
        0x2002 => Some("Pants".into()),
        _ => None, // 0xA001 = uncatalogued head/anatomy
    }));
    let mut noop = |_: &str, _: &[(&str, String)]| {};
    // Clear any stray entries before pushing.
    if let Ok(mut q) = APPLIED_LOOKS.lock() {
        q.clear();
    }
    push_apply_look(
        vec![0xB0D1_0001, 0xB0D1_0002, 0x2001, 0x2002],
        vec![(0xB0D1_0001, 0x9999), (0x2001, 0x5555_0001)],
        Vec::new(),
    );
    // Drain the queued TakeoverCmd::ApplyLook from TAKEOVER_CMDS so other tests stay clean.
    let _ = TAKEOVER_CMDS.try_lock().map(|mut q| q.clear());

    t.command(TakeoverCmd::ApplyLook, None, &mut noop);
    // Mock BASE_PIECES stripped, new clothing applied, essential head 0xA001 preserved.
    assert!(!t.baseline().contains(&0xB0D1_0001));
    assert!(!t.baseline().contains(&0xB0D1_0002));
    assert!(t.baseline().contains(&0x2001));
    assert!(t.baseline().contains(&0x2002));
    assert!(t.baseline().contains(&0xA001));
    assert!(!t.baseline().contains(&0x1001));
    assert_eq!(t.base_vars(), &[(0x2001, 0x5555_0001)]);
    assert_eq!(t.whole_next, Some("saved_look"));
    assert!(t.displaced.is_empty());

    // Undo restores previous baseline, base_vars, and displaced snapshot in one step.
    t.command(TakeoverCmd::Undo, None, &mut noop);
    assert_eq!(t.baseline(), &[0xA001, 0x1001]);
    assert!(t.base_vars().is_empty());
    assert_eq!(t.displaced, vec![(0x1001, vec![0x0999], Vec::new())]);

    // Redo re-applies the saved look and clears displaced again.
    t.command(TakeoverCmd::Redo, None, &mut noop);
    assert!(t.baseline().contains(&0x2001));
    assert!(t.baseline().contains(&0x2002));
    assert!(t.baseline().contains(&0xA001));
    assert_eq!(t.base_vars(), &[(0x2001, 0x5555_0001)]);
    assert!(t.displaced.is_empty());
}

#[test]
fn fix_fur_default_vars_handles_class_a_and_class_c_no_default_items() {
    let mut pairs = [
        (0x017e_2aa8, DEFAULT_PACK),
        (0x3167_a59a, DEFAULT_PACK),
        (0x0504_0263, DEFAULT_PACK),
        (0x1234_5678, DEFAULT_PACK),
    ];
    let changed = fix_fur_default_vars(&mut pairs, &|i| match i {
        0x017e_2aa8 => Some(0xa03c_dd16),
        _ => None,
    });
    assert_eq!(changed, vec![0x017e_2aa8, 0x3167_a59a, 0x0504_0263]);
    assert_eq!(
        pairs,
        [
            (0x017e_2aa8, 0xa03c_dd16),
            (0x3167_a59a, 0x85c1_961a),
            (0x0504_0263, 0x788c_69c1),
            (0x1234_5678, DEFAULT_PACK),
        ]
    );
}

#[test]
fn pack_fur_shoes_go_out_on_their_own_variation_though_the_style_table_lacks_them() {
    // Fox feet 07e75ff4 and Apex feet 8c896b7a load with their packs, after styles.tsv is built: the table knows neither
    let mut pairs = [(0x07e7_5ff4, DEFAULT_PACK), (0x8c89_6b7a, DEFAULT_PACK), (0x8c89_6b7a, 0x3d26_f8c9)];
    let changed = fix_fur_default_vars(&mut pairs, &|_| None);
    assert_eq!(changed, vec![0x07e7_5ff4, 0x8c89_6b7a]);
    assert_eq!(pairs, [(0x07e7_5ff4, 0x1e2f_0834), (0x8c89_6b7a, 0x1e2f_0834), (0x8c89_6b7a, 0x3d26_f8c9)], "a chosen variation stays");
}

#[test]
fn swapped_character_outfit_look_renders_whole_without_look0_bleed_or_hair_strip() {
    use std::sync::atomic::Ordering::Relaxed;
    let prev_over = OVER_APPEARANCE.swap(true, Relaxed);
    let prev_own = OWN_MODEL_LOOKS.swap(false, Relaxed);
    let prev_swap = crate::outfits_logic::swap();
    crate::outfits_logic::set_swap(Some(crate::outfits_logic::SwapOf {
        lead: 0,
        key: 0xdead_beef,
        name: "Mandy",
    }));

    // Base = Look 0 (uncatalogued body/prop, uncatalogued slot:xxx accessory, Look 0 hair, Look 0 top)
    // Outfit = Look N (its own body, hair, top)
    let base = [0x1001, 0x1002, 0x2001, 0x3001];
    let look_n = [0x1099, 0x2002, 0x3002];
    let mut cat = |i: u32| -> Option<String> {
        match i {
            0x1002 => Some("slot:abcd1234".into()),
            0x2001 | 0x2002 => Some("Hairstyles".into()),
            0x3001 | 0x3002 => Some("T-Shirts & Tops".into()),
            _ => None,
        }
    };
    let c = outfit_look(&base, &look_n, &mut cat);

    crate::outfits_logic::set_swap(prev_swap);
    OVER_APPEARANCE.store(prev_over, Relaxed);
    OWN_MODEL_LOOKS.store(prev_own, Relaxed);

    assert_eq!(c.look, vec![0x1099, 0x2002, 0x3002], "Look N renders whole with its hair and zero Look 0 bleed-through");
    assert_eq!(c.replaced, vec![0x1001, 0x1002, 0x2001, 0x3001]);
}

#[test]
fn rebase_clears_stale_book_even_when_target_is_none() {
    let mut t = Takeover::new(vec![], 0, 0);
    t.book.push((
        0x6b13_b6b4_3f95_9856,
        LookState {
            baseline: vec![0x1111, 0x2222],
            start: vec![0x1111, 0x2222],
            undo: vec![],
            redo: vec![],
            base_vars: vec![],
            displaced: vec![],
        },
    ));
    assert!(t.target.is_none());
    let mut logged = false;
    t.command(TakeoverCmd::Rebase, None, &mut |ev, _| {
        if ev == "takeover_rebase_asked" {
            logged = true;
        }
    });
    assert!(logged);
    assert!(t.book.is_empty(), "stale book page dropped so incoming copy never restores previous character");
    assert!(t.rebase_wait.is_some());
}

fn rebase_rig() -> (Takeover, StandIn) {
    let mut t = Takeover::new(vec![0x1], 0, 0);
    t.pending_fn = || true;
    t.installed_fn = || true;
    let s = StandIn { ped: 0x1000, ent: 7, mtype: 0, worn: Some(vec![1, 2]), base: Some(vec![1, 2]), };
    (t, s)
}

fn rebase_step(t: &mut Takeover, s: &StandIn, now: u64) -> Vec<String> {
    struct NoGame;
    impl Game for NoGame {
        fn body(&mut self) -> Result<cac_core::Gender, GameError> {
            Err(GameError::Fault("unused"))
        }
        fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
            Ok(Vec::new())
        }
        fn request(&mut self, _: Piece) -> Result<(), GameError> {
            Ok(())
        }
        fn resident(&mut self, _: Piece) -> Result<bool, GameError> {
            Ok(true)
        }
        fn equip(&mut self, _: Piece) -> Result<(), GameError> {
            Ok(())
        }
        fn unequip(&mut self, _: u32) -> Result<(), GameError> {
            Ok(())
        }
    }
    let mut lines = Vec::new();
    let mut log = |ev: &str, _: &[(&str, String)]| lines.push(ev.to_string());
    let mut fit = |_: u8, _: u32| -> FitAnswer { Ok(Some(true)) };
    t.step(now, 0x2000, Some(s), &mut fit, &mut NoGame, &mut NoDress, &mut log);
    lines
}

#[test]
fn rebase_waits_for_pswap_then_completes_once_dressed() {
    let (mut t, s) = rebase_rig();
    t.command(TakeoverCmd::Rebase, None, &mut |_, _| {});
    for ms in [0, 500, 1000] {
        let l = rebase_step(&mut t, &s, ms);
        assert!(l.is_empty(), "no rebase, no repair while pending: {l:?}");
        assert!(t.rebase_wait.is_some() && t.target.is_none());
    }
    t.pending_fn = || false;
    let l = rebase_step(&mut t, &s, 1100);
    assert!(l.contains(&"takeover_rebase".to_string()), "{l:?}");
    assert!(t.rebase_wait.is_none());
}

#[test]
fn rebase_completes_after_timeout_while_still_pending() {
    let (mut t, s) = rebase_rig();
    t.command(TakeoverCmd::Rebase, None, &mut |_, _| {});
    assert!(rebase_step(&mut t, &s, 10_000).is_empty());
    assert!(rebase_step(&mut t, &s, 10_000 + REBASE_TIMEOUT_MS - 1).is_empty());
    let l = rebase_step(&mut t, &s, 10_000 + REBASE_TIMEOUT_MS);
    assert!(l.contains(&"takeover_rebase".to_string()), "{l:?}");
}

#[test]
fn rebase_is_immediate_with_nothing_to_dress() {
    let (mut t, s) = rebase_rig();
    t.pending_fn = || false;
    t.command(TakeoverCmd::Rebase, None, &mut |_, _| {});
    let l = rebase_step(&mut t, &s, 0);
    assert!(l.contains(&"takeover_rebase".to_string()), "{l:?}");
}

#[test]
fn rebase_is_immediate_without_pswap() {
    let (mut t, s) = rebase_rig();
    t.installed_fn = || false;
    t.command(TakeoverCmd::Rebase, None, &mut |_, _| {});
    let l = rebase_step(&mut t, &s, 0);
    assert!(l.contains(&"takeover_rebase".to_string()), "{l:?}");
}

#[test]
fn takeover_combine_replaces_only_exact_slot_and_layers_across_slots() {
    let _g = TEST_COPY_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    const TOP_SLOT: u32 = 0x3f50_f104; // T-Shirts & Tops (in UPPER_COVER)
    const BRA_SLOT: u32 = 0xa997_270c; // Bras & Bikini Tops (also in UPPER_COVER)
    const TOP: u32 = 0xaa0b_c8d2;
    const BRA_1: u32 = 0x11a1_bdcf;
    const BRA_2: u32 = 0x5d27_d506;
    const TAT_1: u32 = 0x7777_0001;
    const TAT_2: u32 = 0x7777_0002;

    set_copy_slots(vec![(TOP, TOP_SLOT), (BRA_1, BRA_SLOT), (BRA_2, BRA_SLOT)]);

    let mut t = Takeover::new(Vec::new(), 5, 5);
    t.target = Some((0x1000, 1));
    t.baseline = vec![TOP, TAT_1];
    t.start = t.baseline.clone();
    t.set_catalog(Box::new(|i| match i {
        TOP => Some("T-Shirts & Tops".into()),
        BRA_1 | BRA_2 => Some("Bras & Bikini Tops".into()),
        TAT_1 | TAT_2 => Some("Torso Tattoos".into()),
        _ => None,
    }));
    let mut noop = |_: &str, _: &[(&str, String)]| {};

    // Combining a different-slot item in UPPER_COVER (bra onto top) keeps both.
    t.keep(BRA_1, true, &[], &mut noop);
    assert_eq!(t.baseline(), &[TOP, TAT_1, BRA_1]);
    assert!(t.displaced.is_empty());

    // Combining a same-slot item (new bra onto top + old bra) replaces ONLY the old bra, keeping the top.
    t.keep(BRA_2, true, &[], &mut noop);
    assert_eq!(t.baseline(), &[TOP, TAT_1, BRA_2]);
    assert_eq!(t.displaced.last().map(|d| (d.0, d.1.clone())), Some((BRA_2, vec![BRA_1])));

    // Combining an unknown-slot tattoo onto an existing tattoo keeps both (never strips tattoos).
    t.keep(TAT_2, true, &[], &mut noop);
    assert_eq!(t.baseline(), &[TOP, TAT_1, BRA_2, TAT_2]);

    // Nor one in the same place.
    const TAT_3: u32 = 0x7777_0003;
    set_copy_slots(vec![(TAT_1, 0x16af_092e), (TAT_3, 0x16af_092e)]);
    t.set_catalog(Box::new(|i| matches!(i, TAT_1 | TAT_2 | TAT_3).then(|| "Torso Tattoos".into())));
    t.keep(TAT_3, true, &[], &mut noop);
    assert!(t.baseline().contains(&TAT_1) && t.baseline().contains(&TAT_3));

    set_copy_slots(Vec::new());
}

#[test]
fn a_tattoo_tried_takes_off_only_the_tattoos_it_covers() {
    let mut cat = |i: u32| Some(if i < 10 { "Torso Tattoos" } else { "T-Shirts & Tops" }.to_string());
    let covers = |new: u32, worn: u32| (new, worn) == (3, 1) || worn > 9;
    let c = super::compose::compose_look_with(&[1, 2, 11], Some(3), false, &mut cat, &covers);
    assert_eq!((c.look, c.replaced), (vec![2, 3, 11], vec![1]));
}

#[test]
fn takeover_apply_look_preserves_current_model_anatomy_and_applies_look_outfit_hair_eyes() {
    let _g = TEST_COPY_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    const HEAD_SLOT: u32 = 0x378A_D10C;
    const BODY_SLOT: u32 = 0x3817_131D;
    const EYE_SLOT: u32 = 0xEA24_B45E;

    const CUR_HEAD: u32 = 0xC001;
    const CUR_BODY: u32 = 0xC002;
    const CUR_EYES: u32 = 0xC003;
    const CUR_SHIRT: u32 = 0xC010;

    const OTHER_HEAD: u32 = 0xD001;
    const OTHER_BODY: u32 = 0xD002;
    const OTHER_UNCAT_ANAT: u32 = 0xD009;
    const LOOK_SHIRT: u32 = 0xD010;
    const LOOK_TATTOO: u32 = 0xD011;
    const LOOK_HAIR: u32 = 0xD012;
    const LOOK_EYES: u32 = 0xD013;

    set_copy_slots(vec![
        (CUR_HEAD, HEAD_SLOT),
        (CUR_BODY, BODY_SLOT),
        (CUR_EYES, EYE_SLOT),
        (OTHER_HEAD, HEAD_SLOT),
        (OTHER_BODY, BODY_SLOT),
        (LOOK_EYES, EYE_SLOT),
    ]);

    assert!(is_model_anatomy_piece(CUR_HEAD));
    assert!(is_model_anatomy_piece(CUR_BODY));
    assert!(!is_model_anatomy_piece(CUR_EYES));
    assert!(!is_model_anatomy_piece(LOOK_SHIRT));

    let mut t = Takeover::new(Vec::new(), 5, 5);
    t.target = Some((0x1000, 1));
    t.baseline = vec![CUR_HEAD, CUR_BODY, CUR_EYES, CUR_SHIRT];
    t.start = t.baseline.clone();
    t.set_catalog(Box::new(|i| match i {
        CUR_SHIRT | LOOK_SHIRT => Some("Shirts".into()),
        LOOK_TATTOO => Some("Tattoos".into()),
        LOOK_HAIR => Some("Hairstyles".into()),
        _ => None,
    }));
    let mut noop = |_: &str, _: &[(&str, String)]| {};

    if let Ok(mut q) = APPLIED_LOOKS.lock() {
        q.clear();
    }
    push_apply_look(
        vec![OTHER_HEAD, OTHER_BODY, OTHER_UNCAT_ANAT, LOOK_SHIRT, LOOK_TATTOO, LOOK_HAIR, LOOK_EYES],
        vec![(OTHER_HEAD, 0x1111), (LOOK_SHIRT, 0x2222)],
        Vec::new(),
    );
    let _ = TAKEOVER_CMDS.try_lock().map(|mut q| q.clear());
    t.command(TakeoverCmd::ApplyLook, None, &mut noop);

    // Current model anatomy preserved; other character's head/body/uncatalogued anatomy stripped.
    assert!(t.baseline().contains(&CUR_HEAD));
    assert!(t.baseline().contains(&CUR_BODY));
    assert!(!t.baseline().contains(&OTHER_HEAD));
    assert!(!t.baseline().contains(&OTHER_BODY));
    assert!(!t.baseline().contains(&OTHER_UNCAT_ANAT));
    // Look's clothing, tattoo, hair, and eyes applied; previous shirt and eyes replaced.
    assert!(t.baseline().contains(&LOOK_SHIRT));
    assert!(t.baseline().contains(&LOOK_TATTOO));
    assert!(t.baseline().contains(&LOOK_HAIR));
    assert!(t.baseline().contains(&LOOK_EYES));
    assert!(!t.baseline().contains(&CUR_SHIRT));
    assert!(!t.baseline().contains(&CUR_EYES));
    assert_eq!(t.base_vars(), &[(LOOK_SHIRT, 0x2222)]);

    // Applying a look with NO eye piece preserves the current character's eyes.
    t.baseline = vec![CUR_HEAD, CUR_BODY, CUR_EYES, CUR_SHIRT];
    push_apply_look(vec![OTHER_HEAD, LOOK_SHIRT], Vec::new(), Vec::new());
    let _ = TAKEOVER_CMDS.try_lock().map(|mut q| q.clear());
    t.command(TakeoverCmd::ApplyLook, None, &mut noop);
    assert!(t.baseline().contains(&CUR_HEAD));
    assert!(t.baseline().contains(&CUR_BODY));
    assert!(t.baseline().contains(&CUR_EYES));
    assert!(t.baseline().contains(&LOOK_SHIRT));
    assert!(!t.baseline().contains(&OTHER_HEAD));

    // A look saved on this same model (STASxSK 12-19: a tourist in his pink-shirt variation): its head and body are
    // the model's own pieces, so they go on and the copy's other variation comes off; another model's head still never.
    t.baseline = vec![CUR_HEAD, CUR_BODY, CUR_EYES, CUR_SHIRT];
    let own = vec![CUR_HEAD, CUR_BODY, OTHER_HEAD, OTHER_BODY, LOOK_SHIRT];
    push_apply_look(vec![OTHER_HEAD, OTHER_BODY, OTHER_UNCAT_ANAT, LOOK_SHIRT], Vec::new(), own);
    let _ = TAKEOVER_CMDS.try_lock().map(|mut q| q.clear());
    t.command(TakeoverCmd::ApplyLook, None, &mut noop);
    assert!(t.baseline().contains(&OTHER_HEAD));
    assert!(t.baseline().contains(&OTHER_BODY));
    assert!(t.baseline().contains(&LOOK_SHIRT));
    assert!(!t.baseline().contains(&OTHER_UNCAT_ANAT), "not the model's own: stripped");
    assert!(!t.baseline().contains(&CUR_HEAD), "the copy's own head of its other variation comes off");
    assert!(!t.baseline().contains(&CUR_BODY));
    assert!(t.baseline().contains(&CUR_EYES), "a look with no eyes keeps the copy's");

    // Hakuna 12-24: Mandy's whole saved outfit on Lucia (`saved_looks::own_for` names only the look's pieces): her head
    // came with Lucia's body. The body worn now comes off whole.
    t.baseline = vec![CUR_HEAD, CUR_BODY, CUR_EYES, CUR_SHIRT];
    push_apply_look(vec![OTHER_HEAD, OTHER_BODY, LOOK_SHIRT], Vec::new(), vec![OTHER_HEAD, OTHER_BODY, LOOK_SHIRT]);
    let _ = TAKEOVER_CMDS.try_lock().map(|mut q| q.clear());
    t.command(TakeoverCmd::ApplyLook, None, &mut noop);
    assert!(t.baseline().contains(&OTHER_HEAD) && t.baseline().contains(&OTHER_BODY));
    assert!(!t.baseline().contains(&CUR_HEAD) && !t.baseline().contains(&CUR_BODY), "no body of two people");

    set_copy_slots(Vec::new());
}

#[test]
fn sfw_cover_barriers_protect_bare_looks_without_clashing_with_fursuits() {
    const TOP: u32 = 0x1111_0001;
    const PANTS: u32 = 0x1111_0002;
    const DRESS: u32 = 0x1111_0003;
    const JACKET: u32 = 0x1111_0004;
    const MALE_FURSUIT: u32 = 0x4084_05aa; // Fox suit body (retargeted by mesh_patch; must not clash with PARLOR_BRA)
    let mut cat = |i: u32| -> Option<String> {
        match i {
            TOP => Some("T-Shirts & Tops".into()),
            PANTS => Some("Pants".into()),
            DRESS => Some("Dresses & Jumpsuits".into()),
            JACKET => Some("Jackets & Coats".into()),
            MALE_FURSUIT => Some("Animal Suits".into()),
            _ => None,
        }
    };

    // Fursuits on Lucia include low-hash main-table fallback bra/briefs (strictly below every fursuit hash)
    // and never PARLOR_BRIEF_F (0x662d9bf7, which would out-hash and drop lower-hash fursuits like 0x1a63cd8e/0x408405aa).
    const CAT_SUIT: u32 = 0x1a63_cd8e;
    assert!(CAT_SUIT > FUR_FALLBACK_BRA_F && CAT_SUIT > FUR_FALLBACK_BRIEF_F);
    assert!(MALE_FURSUIT > FUR_FALLBACK_BRA_F && MALE_FURSUIT > FUR_FALLBACK_BRIEF_F);
    let mut fur = compose_look(&[TOP, PANTS], Some(MALE_FURSUIT), true, &mut cat);
    cover_bare(&mut fur, Some("Animal Suits"), Some(cac_core::Gender::Female), &mut cat);
    assert!(fur.look.contains(&MALE_FURSUIT));
    assert!(fur.look.contains(&FUR_FALLBACK_BRA_F), "low-hash fallback bra keeps Lucia covered if fursuit drops");
    assert!(fur.look.contains(&FUR_FALLBACK_BRIEF_F), "low-hash fallback briefs keep Lucia covered if fursuit drops");
    assert!(!fur.look.contains(&PARLOR_BRIEF_F), "PARLOR_BRIEF_F must not out-hash Animal Suits");

    // Committed Animal Suit in base (no strip/replace) also keeps the low-hash fallback bra/briefs.
    let mut committed_fur = compose_look(&[MALE_FURSUIT], None, true, &mut cat);
    cover_bare(&mut committed_fur, None, Some(cac_core::Gender::Female), &mut cat);
    assert!(committed_fur.look.contains(&FUR_FALLBACK_BRA_F));
    assert!(committed_fur.look.contains(&FUR_FALLBACK_BRIEF_F));
    assert!(!committed_fur.look.contains(&PARLOR_BRIEF_F));

    // Her own fitted copy (a female fur item) takes no fallback: a real bra under it pokes through the chest.
    const FITTED_SUIT: u32 = 0xFFFB_401D;
    let mut cat2 = |i: u32| if i == FITTED_SUIT { Some("Animal Suits".to_string()) } else { cat(i) };
    let mut fitted = compose_look(&[FITTED_SUIT], None, true, &mut cat2);
    cover_bare(&mut fitted, None, Some(cac_core::Gender::Female), &mut cat2);
    assert!(!fitted.look.contains(&FUR_FALLBACK_BRA_F) && !fitted.look.contains(&FUR_FALLBACK_BRIEF_F), "{:x?}", fitted.look);

    // Replacing a dress with a top covers lower; replacing with pants covers upper.
    let mut top_over_dress = compose_look(&[DRESS], Some(TOP), true, &mut cat);
    cover_bare(&mut top_over_dress, Some("T-Shirts & Tops"), Some(cac_core::Gender::Female), &mut cat);
    assert!(top_over_dress.look.contains(&PARLOR_BRIEF_F), "top replacing dress must cover lower");
    assert!(!top_over_dress.look.contains(&PARLOR_BRA), "top covers upper");

    let mut pants_over_dress = compose_look(&[DRESS], Some(PANTS), true, &mut cat);
    cover_bare(&mut pants_over_dress, Some("Pants"), Some(cac_core::Gender::Female), &mut cat);
    assert!(pants_over_dress.look.contains(&PARLOR_BRA), "pants replacing dress must cover upper on Lucia");
    assert!(!pants_over_dress.look.contains(&PARLOR_BRIEF_F), "pants cover lower");

    // Wearing only an open jacket + pants without a shirt still covers Lucia's chest.
    let mut jacket_only = vec![JACKET, PANTS];
    cover_bare_pieces(&mut jacket_only, Some(cac_core::Gender::Female), &mut cat);
    assert!(jacket_only.contains(&PARLOR_BRA), "open jacket alone must not count as upper cover on Lucia");
}

#[test]
fn fitted_catalog_fursuit_in_live_fur_skips_fallback_underwear() {
    use crate::add_items_logic::{LiveFur, FUR_FIRST, LIVE_FUR};
    const SUIT_CAT_ID: u32 = 0x1a63_cd8f; // unique test catalog ID so parallel tests on 0x4084_05aa stay isolated
    const SUIT_CHILD: u32 = FUR_FIRST + 0x200;
    LIVE_FUR.write().unwrap().push(LiveFur { item: SUIT_CAT_ID, id: SUIT_CHILD });

    let mut cat = |i: u32| -> Option<String> {
        match i {
            SUIT_CAT_ID => Some("Animal Suits".into()),
            FUR_FALLBACK_BRA_F => Some("Bras & Bikini Tops".into()),
            FUR_FALLBACK_BRIEF_F => Some("Underwear".into()),
            _ => None,
        }
    };
    let mut c = compose_look(&[SUIT_CAT_ID], None, true, &mut cat);
    cover_bare(&mut c, Some("Animal Suits"), Some(cac_core::Gender::Female), &mut cat);
    assert!(!c.look.contains(&FUR_FALLBACK_BRA_F), "catalog fursuit with live female copy must not add fallback bra");
    assert!(!c.look.contains(&FUR_FALLBACK_BRIEF_F), "catalog fursuit with live female copy must not add fallback briefs");

    let mut t = Takeover::new(Vec::new(), 1000, 1000);
    t.set_catalog(Box::new(|i| match i {
        SUIT_CAT_ID => Some("Animal Suits".into()),
        FUR_FALLBACK_BRA_F => Some("Bras & Bikini Tops".into()),
        FUR_FALLBACK_BRIEF_F => Some("Underwear".into()),
        _ => None,
    }));
    let mut look = vec![SUIT_CAT_ID, FUR_FALLBACK_BRA_F, FUR_FALLBACK_BRIEF_F];
    t.strip_under_suit(&mut look);
    assert_eq!(look, vec![SUIT_CAT_ID], "strip_under_suit drops fallback bra/briefs under a fitted catalog suit");

    LIVE_FUR.write().unwrap().retain(|f| f.item != SUIT_CAT_ID);
}

#[test]
fn full_head_fur_masks_strip_lashes_and_brows_alongside_non_hat_hair() {
    struct NoDress;
    impl DressLink for NoDress {
        fn ready(&mut self, _ped: usize) -> Result<(), String> { Ok(()) }
        fn post(&mut self, _seq: u32, _ped: usize, _items: &[u32]) {}
        fn poll(&mut self, _seq: u32) -> DressAnswer { DressAnswer::Applied { asked: 0, refused: 0 } }
        fn category(&mut self, _mtype: u8, _item: u32) -> Option<u32> { None }
    }
    const FOX_MASK: u32 = 0xc698_79c5;
    const CAT_MASK: u32 = 0xf253_ef95;
    const HAIR_NO_HAT: u32 = 0x4f8b_73eb;
    const HAIR_WITH_HAT: u32 = 0x935c_3e48;
    const CAT_LASH: u32 = 0x2222_0001;
    const CAT_BROW: u32 = 0x2222_0002;
    const CAT_EYEBROW: u32 = 0x2222_0003;
    const SHIRT: u32 = 0x2222_0004;

    let mut t = Takeover::new(Vec::new(), 1000, 1000);
    t.set_hat_hair(Box::new(|i| i == HAIR_WITH_HAT));
    t.set_catalog(Box::new(|i| match i {
        HAIR_NO_HAT | HAIR_WITH_HAT => Some("Hairstyles".into()),
        CAT_LASH => Some("Lashes".into()),
        CAT_BROW => Some("Brows".into()),
        CAT_EYEBROW => Some("Eyebrows".into()),
        SHIRT => Some("T-Shirts & Tops".into()),
        _ => None,
    }));
    let mut dress = NoDress;

    for mask in [FOX_MASK, CAT_MASK] {
        let mut look = vec![
            mask,
            HAIR_NO_HAT,
            HAIR_WITH_HAT,
            BASE_LASH_KITS[0],
            BASE_BROW_KITS[0],
            CAT_LASH,
            CAT_BROW,
            CAT_EYEBROW,
            SHIRT,
        ];
        t.strip_mask_hair(&mut look, 1, &mut dress);
        assert!(look.contains(&mask));
        assert!(look.contains(&HAIR_WITH_HAT), "hair with HAT_HAIR_VAR stays tucked");
        assert!(look.contains(&SHIRT));
        assert!(!look.contains(&HAIR_NO_HAT), "non-hat hair stripped under {mask:08x}");
        assert!(!look.contains(&BASE_LASH_KITS[0]), "base lashes stripped under {mask:08x}");
        assert!(!look.contains(&BASE_BROW_KITS[0]), "base brows stripped under {mask:08x}");
        assert!(!look.contains(&CAT_LASH), "catalog lashes stripped under {mask:08x}");
        assert!(!look.contains(&CAT_BROW), "catalog brows stripped under {mask:08x}");
        assert!(!look.contains(&CAT_EYEBROW), "catalog eyebrows stripped under {mask:08x}");
    }
}

/// 12-24: the lamp of Jason's scuba outfit, which no catalog lists, stayed on through every other outfit. It goes whether
/// its category or only its slot is known; the head, hair and a tattoo stay.
#[test]
fn another_outfit_takes_off_the_unlisted_lamp_of_the_last_one() {
    let (head, hair, lamp, other_lamp, badge_slot_unknown, suit, shirt) = (1u32, 2, 3, 4, 5, 6, 7);
    let mut cat = |i: u32| -> Option<String> {
        match i {
            1 => Some("slot:378ad10c".into()),
            2 => Some("slot:864b03ae".into()),
            3 => Some("slot:a478703e".into()),
            4 => worn_slot_category(0x6d70_04fe).map(str::to_string),
            6 => Some("Coveralls & Unitards".into()),
            7 => Some("Shirts".into()),
            _ => None,
        }
    };
    let base = [head, hair, lamp, other_lamp, badge_slot_unknown, suit];
    let c = outfit_look_over(&base, &[shirt], &mut cat, false, false);
    assert_eq!(c.look, vec![head, hair, badge_slot_unknown, shirt]);
    assert_eq!(c.replaced, vec![lamp, other_lamp, suit]);
    // a single pick changes only itself
    let c = compose_look(&base, Some(shirt), false, &mut cat);
    assert!(c.look.contains(&lamp) && c.look.contains(&other_lamp));
}
