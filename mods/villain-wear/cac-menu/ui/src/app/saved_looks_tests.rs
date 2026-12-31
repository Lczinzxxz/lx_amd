use super::*;
use cac_core::colourway::{Colourway, ColourwayBook, Lead};
use cac_core::mat_override::MatOverrideBook;
use cac_core::{Catalog, Outfit};

struct UnsafeSaveBackend {
    inner: crate::mock::MockBackend,
    force_unsafe: bool,
}

impl Backend for UnsafeSaveBackend {
    fn catalog(&self) -> &Arc<Catalog> {
        self.inner.catalog()
    }
    fn send(&mut self, input: TryOnInput) {
        self.inner.send(input);
    }
    fn advance(&mut self, dt_ms: u32) {
        self.inner.advance(dt_ms);
    }
    fn view(&self) -> View {
        let mut v = self.inner.view();
        if self.force_unsafe {
            v.safe_to_save = false;
        }
        v
    }
    fn set_committed(&mut self, look: Appearance) {
        self.inner.set_committed(look);
    }
    fn try_save(&mut self) -> Result<Appearance, cac_core::SaveWait> {
        if self.force_unsafe {
            Err(cac_core::SaveWait::NotReady)
        } else {
            self.inner.try_save()
        }
    }
    fn controls(&self) -> Controls {
        self.inner.controls()
    }
    fn controls_mut(&mut self) -> &mut dyn crate::backend::ControlsApi {
        self.inner.controls_mut()
    }
}

fn make_app(force_unsafe: bool) -> App {
    let tsv = "\
11110001\tF\tJackets & Coats\tLeather Jacket\tBlack\tkerosene
11110002\tF\tJackets & Coats\tDenim Jacket\tBlue\tkerosene
22220001\tU\tHats\tCap\tRed\tkerosene
";
    let cat = Arc::new(Catalog::from_tsv(tsv).expect("tsv"));
    let b = UnsafeSaveBackend { inner: crate::mock::MockBackend::new(cat, &[], Gender::Female), force_unsafe };
    let mut app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app
}

#[test]
fn hosted_save_captures_host_pairs_extended_fields_and_marks_dirty() {
    let mut app = make_app(true);
    // Mock backend has safe_to_save = false, so without host_worn can_save is false.
    assert!(!app.can_save());

    let pairs = vec![
        Piece { item: 0x1111_0001, pack: 0x44e2_1c90 },
        Piece { item: 0x2222_0001, pack: 0x1234_5678 },
        Piece { item: 0x6df7_e091, pack: 0x44e2_1c90 },
    ];
    app.set_host_worn_pairs(Some(pairs.clone()));
    assert!(app.can_save(), "hosted mode with non-empty host_worn is saveable even when mock safe_to_save=false");
    assert!(app.can_reset(), "Btn::Reset remains enabled when host_worn.is_some()");

    // Populate live body/face/eye/hair/colourway/mat state.
    let _body_guard = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut b = cac_body_pure::shared::lock();
        b.enabled = true;
        b.ready = true;
        b.ov.size = Some(1.06);
        b.ov.ctl = vec![(0x5a50_2ae2, 0.35)];
    }
    {
        let mut f = cac_body_pure::face::lock();
        f.enabled = true;
        f.values = cac_body_pure::face::Values::default();
        f.values.0[0] = 0.05; // head_w
    }
    {
        let mut e = cac_body_pure::eyes::lock();
        e.enabled = true;
        e.rgb = Some([0x2e, 0x6c, 0xc8]);
    }
    {
        let mut hc = cac_body_pure::haircol::lock();
        hc.enabled = true;
        hc.edit_lead = Some(1);
        hc.leads[1].kept[0].on = true;
        hc.leads[1].kept[0].h = 210;
        hc.trial = None;
    }
    let mut cw_book = ColourwayBook::new();
    let cw = Colourway { palette: 0x1a5e_6fbf, rows: [0x39, 0x06, 0x00] };
    cw_book.set(Lead::Lucia, 0x6df7_e091, Some(cw));
    // a rabbit mask coloured once but not worn: not part of this look (owner 12-19)
    cw_book.set(Lead::Lucia, 0x5255_520e, Some(cw));
    app.set_colourways(cw_book);
    let mut mat_book = MatOverrideBook::default();
    mat_book.set(0xc698_79c5, 0, Some([0xaa, 0xbb, 0xcc]));
    app.set_mat_overrides(mat_book);

    app.update(&Input { keys: vec![Key::Save], dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);

    // Reset global cac_body_pure mutexes immediately so no other test sees them.
    {
        let mut b = cac_body_pure::shared::lock();
        b.enabled = false;
        b.ready = false;
        b.ov = cac_body_pure::Overrides::new();
    }
    {
        let mut f = cac_body_pure::face::lock();
        f.enabled = false;
        f.values = cac_body_pure::face::Values::default();
    }
    {
        let mut e = cac_body_pure::eyes::lock();
        e.enabled = false;
        e.rgb = None;
    }
    {
        let mut hc = cac_body_pure::haircol::lock();
        hc.enabled = false;
        hc.edit_lead = None;
        hc.leads = Default::default();
        hc.trial = None;
    }

    assert_eq!(app.saved.len(), 1);
    let (name, saved_look) = &app.saved[0];
    assert_eq!(name, "Look 01");
    assert_eq!(saved_look.outfit.pieces(), pairs.as_slice());
    assert_eq!(saved_look.body_size, Some(1.06));
    assert_eq!(saved_look.sliders(), &[(0x5a50_2ae2, 0.35)]);
    assert_eq!(saved_look.face_sliders, vec![("head_w".to_string(), 0.05)]);
    assert_eq!(saved_look.eye_rgb, Some([0x2e, 0x6c, 0xc8]));
    assert_eq!(saved_look.hair_col.len(), 1);
    assert_eq!(saved_look.colourways, vec![(0x6df7_e091, cw)]);
    assert_eq!(saved_look.mat_overrides, vec![(0xc698_79c5, 0, [0xaa, 0xbb, 0xcc])]);

    // Current badge and Saved chip match right after save; Reset stays enabled.
    assert!(app.is_current_look(saved_look));
    assert_eq!(app.look_chip().0, "Saved");
    assert!(app.can_reset());

    // Changing worn pairs clears Current badge and flips chip to Changed.
    app.set_host_worn_pairs(Some(vec![Piece::new(0x1111_0002)]));
    assert!(!app.is_current_look(&app.saved[0].1));
    assert_eq!(app.look_chip().0, "Changed");

    let (lead, dirty_looks) = app.take_saved_dirty().expect("saved_dirty set on save");
    assert_eq!(lead, Gender::Female);
    assert_eq!(dirty_looks.len(), 1);
    assert!(app.take_saved_dirty().is_none(), "take_saved_dirty drains once");

    // a look counts as saved only once its file is written
    app.saved_written(Gender::Female, false);
    assert_eq!(app.look_chip().0, "Not saved");
    app.saved_written(Gender::Female, true);
    assert_eq!(app.look_chip().0, "Changed");
}

#[test]
fn set_edited_lead_never_leaves_blank_look_name_and_set_saved_looks_routes_cleanly() {
    let mut app = make_app(false);
    let mut a1 = Appearance::new();
    a1.outfit = Outfit::from_pieces([Piece::new(0x1111_0001)]);
    let mut a2 = Appearance::new();
    a2.outfit = Outfit::from_pieces([Piece::new(0x2222_0001)]);

    // Populate inactive lead (Male) and active lead (Female) via set_saved_looks.
    app.set_saved_looks(Gender::Male, vec![("Look 01".into(), a2.clone())]);
    app.set_saved_looks(Gender::Female, vec![("Look 01".into(), a1.clone())]);
    assert!(app.take_saved_dirty().is_none(), "set_saved_looks must not mark dirty");

    // Switch to Male (has Look 01 preloaded) -> look_name must be non-empty ("Look 02").
    app.set_edited_lead(Gender::Male);
    assert_eq!(app.look_name, "Look 02");
    assert_eq!(app.saved.len(), 1);

    // Switch to a fresh lead with no saved looks -> look_name still non-empty ("Look 01").
    app.set_edited_lead(Gender::Any);
    assert_eq!(app.look_name, "Look 01");
    assert!(app.saved.is_empty());

    // Switch back to Female -> preserves Female's look_name and saved list.
    app.set_edited_lead(Gender::Female);
    assert!(!app.look_name.is_empty());
    assert_eq!(app.saved.len(), 1);
}

#[test]
fn apply_queues_applied_look_and_marks_unworn_and_delete_and_add_shared_mark_dirty() {
    let mut app = make_app(false);
    let mut a1 = Appearance::new();
    a1.outfit = Outfit::from_pieces([Piece::new(0x1111_0001)]);
    let mut a2 = Appearance::new();
    a2.outfit = Outfit::from_pieces([Piece::new(0x2222_0001)]);
    app.set_saved_looks(Gender::Female, vec![("Club".into(), a1.clone())]);
    app.set_tab(Tab::Looks);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);

    let pos = app.look_btn_pos(LookAct::Apply).expect("Apply button laid out");
    app.update(&Input { mouse: Some(pos), dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.update(&Input { mouse: Some(pos), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);

    assert_eq!(app.take_applied_look(), Some(a1.clone()));
    assert!(app.take_applied_look().is_none());
    assert!(app.unworn, "Apply marks unworn so close asks Wear / Just exit");
    assert!(app.wearing, "Apply sets wearing");
    assert!(!app.worn_mark);
    assert_eq!(app.look_name, "Club");
    assert_eq!(app.baseline, Some(a1.clone()));
    assert_eq!(app.saved_host_baseline, Some(a1.outfit.pieces().to_vec()));

    // add_shared marks saved_dirty
    assert_eq!(app.add_shared(vec![("Beach".into(), a2, None)]), 1);
    assert_eq!(app.take_saved_dirty().map(|(g, v)| (g, v.len())), Some((Gender::Female, 2)));

    // Delete twice marks saved_dirty
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    let del = app.look_btn_pos(LookAct::Delete).expect("Delete button laid out");
    app.update(&Input { mouse: Some(del), dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.update(&Input { mouse: Some(del), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    assert!(app.take_saved_dirty().is_none(), "first Delete press only asks confirmation");
    app.update(&Input { mouse: Some(del), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    assert_eq!(app.take_saved_dirty().map(|(g, v)| (g, v.len())), Some((Gender::Female, 1)));
}

#[test]
fn empty_looks_tab_has_no_ghost_buttons_and_hosted_export_uses_live_host_pairs() {
    let mut app = make_app(true);
    let pairs = vec![Piece { item: 0x1111_0001, pack: 0x44e2_1c90 }];
    app.set_host_worn_pairs(Some(pairs.clone()));
    app.set_tab(Tab::Looks);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);

    assert!(app.look_btn_pos(LookAct::Apply).is_none(), "no ghost Apply hitbox when empty");
    assert!(app.look_btn_pos(LookAct::Overwrite).is_none(), "no ghost Overwrite hitbox when empty");
    assert!(app.look_btn_pos(LookAct::Delete).is_none(), "no ghost Delete hitbox when empty");
    assert!(app.look_btn_pos(LookAct::New).is_some(), "Save new look button is shown when empty");
    #[cfg(feature = "testkit")]
    assert!(app.look_btn_pos(LookAct::PhotoSpot).is_some());
    assert!(app.look_btn_pos(LookAct::Import).is_some());
    let exp = app.look_btn_pos(LookAct::Export).expect("Export button laid out");
    let rep = app.look_btn_pos(LookAct::BugReport).expect("Bug report button laid out");
    assert!(rep.0 > exp.0, "Bug report sits right of Export");
    app.update(&Input { mouse: Some(rep), dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.update(&Input { mouse: Some(rep), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    assert!(app.take_bug_report(), "a click asks the host for the report");
    assert!(!app.take_bug_report(), "once per press");

    app.update(&Input { mouse: Some(exp), dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.update(&Input { mouse: Some(exp), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    let (name, look) = app.take_export().expect("hosted export queued");
    assert_eq!(name, "Look 01");
    assert_eq!(look.outfit.pieces(), pairs.as_slice(), "hosted export captures live host_pairs");
}

#[test]
fn sixteen_looks_per_character_independent_with_overwrite_and_startup_no_clobber() {
    let mut app = make_app(true);
    let mut a1 = Appearance::new();
    a1.outfit = Outfit::from_pieces([Piece::new(0x1111_0001)]);
    // Simulate startup load of Look 01 for Lucia: next Save look must create Look 02, never clobber Look 01.
    app.set_saved_looks(Gender::Female, vec![("Look 01".into(), a1)]);
    assert_eq!(app.look_name, "Look 02");

    // Fill Lucia up to 16 distinct looks via Key::Save.
    for i in 2..=MAX_LOOKS_PER_LEAD {
        app.set_host_worn_pairs(Some(vec![Piece::new(0x1111_0000 + i as u32)]));
        app.update(&Input { keys: vec![Key::Save], dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    }
    assert_eq!(app.saved.len(), MAX_LOOKS_PER_LEAD);
    assert_eq!(app.saved.last().unwrap().0, "Look 16");

    // 17th look on Lucia is refused without clobbering.
    app.set_host_worn_pairs(Some(vec![Piece::new(0x1111_0099)]));
    app.update(&Input { keys: vec![Key::Save], dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    assert_eq!(app.saved.len(), MAX_LOOKS_PER_LEAD);

    // Overwrite selected slot (Look 16) updates it in place (scroll to reach action bar below 16 looks).
    app.set_tab(Tab::Looks);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    let p = app.geo().panel;
    let mid = (p.x + p.w * 0.5, p.y + p.h * 0.5);
    for _ in 0..8 {
        app.update(&Input { mouse: Some(mid), wheel: 40.0, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    }
    for _ in 0..30 {
        app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    }
    let ov = app.look_btn_pos(LookAct::Overwrite).expect("Overwrite button laid out");
    app.update(&Input { mouse: Some(ov), dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.update(&Input { mouse: Some(ov), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    assert_eq!(app.saved[15].1.outfit.pieces(), &[Piece::new(0x1111_0099)]);

    // Switch to Jason: Jason starts at 0 and gets his own independent 16 slots.
    app.set_edited_lead(Gender::Male);
    assert!(app.saved.is_empty());
    for i in 1..=MAX_LOOKS_PER_LEAD {
        app.set_host_worn_pairs(Some(vec![Piece::new(0x2222_0000 + i as u32)]));
        app.update(&Input { keys: vec![Key::Save], dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    }
    assert_eq!(app.saved.len(), MAX_LOOKS_PER_LEAD);
    app.set_host_worn_pairs(Some(vec![Piece::new(0x2222_0099)]));
    app.update(&Input { keys: vec![Key::Save], dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    assert_eq!(app.saved.len(), MAX_LOOKS_PER_LEAD);

    // Switch back to Lucia: all 16 Lucia looks intact.
    app.set_edited_lead(Gender::Female);
    assert_eq!(app.saved.len(), MAX_LOOKS_PER_LEAD);
    assert_eq!(app.saved[0].0, "Look 01");
    assert_eq!(app.saved[15].1.outfit.pieces(), &[Piece::new(0x1111_0099)]);
}

#[test]
fn more_than_five_saved_looks_are_selectable_and_scrollable() {
    let mut app = make_app(false);
    let looks: Vec<(String, Appearance)> = (1..=8)
        .map(|i| {
            let mut a = Appearance::new();
            a.outfit = Outfit::from_pieces([Piece::new(0x1111_0000 + i)]);
            (format!("Look {i:02}"), a)
        })
        .collect();
    app.set_saved_looks(Gender::Female, looks);
    app.set_tab(Tab::Looks);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);

    assert_eq!(app.geo().looks.len(), 8, "all 8 saved looks laid out without 5-look cap");
    assert!(app.geo().content_h > app.geo().grid.h, "Looks tab scrolls when >5 looks exceed panel height");

    // Navigate down past 5 to look index 7 (Look 08).
    for _ in 0..10 {
        app.update(&Input { keys: vec![Key::Down], pad: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    }
    assert_eq!(app.look_selected(), 7, "8th look (index 7) selectable via keyboard");
    assert!(app.scroll_target > 0.0, "page scrolled to follow 8th look");
}

#[test]
fn hold_click_combinable_hit_only_matches_item_cards_and_commits_without_toggling_strip() {
    let tsv = "\
33330001\tF\tJackets & Coats\tSolo Coat\tBlack\tkerosene
44440001\tF\tJackets & Coats\tBiker Jacket\tRed\tkerosene
44440002\tF\tJackets & Coats\tBiker Jacket\tBlue\tkerosene
";
    let cat = Arc::new(Catalog::from_tsv(tsv).expect("catalog"));
    let backend = crate::mock::MockBackend::new(cat, &[], Gender::Female);
    let mut app = App::new(Box::new(backend), Text::embedded().expect("embedded font"), Gender::Female);
    app.set_tab(Tab::Clothing);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);

    // Non-card controls (e.g. a rail tab and the empty stage) are never combinable -> zero delay.
    let tab_r = app.geo().tabs[0];
    let tab_mid = ((tab_r.x + tab_r.w * 0.5) * app.scale, (tab_r.y + tab_r.h * 0.5) * app.scale);
    assert_eq!(app.combinable_hit_at(Some(tab_mid)), None, "tabs must stay instant");
    let centre = app.geo().centre;
    let stage_mid = ((centre.x + centre.w * 0.5) * app.scale, (centre.y + centre.h * 0.5) * app.scale);
    assert_eq!(app.combinable_hit_at(Some(stage_mid)), None, "stage drag must stay instant");

    // Find the laid-out Jacket card (multi-variant) and verify combinable_hit_at + combine_hit.
    let (card_i, card_r) = app.geo().cards.iter().copied().find(|&(i, _)| {
        app.results.get(i).is_some_and(|&m| app.models[m].items.contains(&0x4444_0001))
    }).expect("jacket card laid out");
    // Aim near the top plate of the card (above the bottom variation chips).
    let card_pos = ((card_r.x + card_r.w * 0.5) * app.scale, (card_r.y + 40.0) * app.scale);
    let hit = app.combinable_hit_at(Some(card_pos));
    assert_eq!(hit, Some(Hit::Card(card_i)));

    // Holding left-click combines the displayed variation without toggling the variation strip.
    assert!(app.combine_hit(Hit::Card(card_i)));
    assert!(app.strip_for.is_none(), "hold-combine must not toggle the variation strip");
    let kept = app.take_kept_styled();
    assert_eq!(kept.len(), 1);
    assert!(kept[0].0 == 0x4444_0001 || kept[0].0 == 0x4444_0002);

    // While a confirm modal is open, combinable_hit_at returns None so modal buttons stay instant.
    app.wear_confirm = Some(ConfirmButton::Apply);
    assert_eq!(app.combinable_hit_at(Some(card_pos)), None);
}

#[test]
fn shared_characters_go_into_the_book_of_the_lead_they_were_made_for() {
    let mut app = make_app(false);
    let look = |id: u32| {
        let mut a = Appearance::new();
        a.outfit = Outfit::from_pieces([Piece::new(id)]);
        a
    };
    app.set_saved_looks(Gender::Female, vec![("Club".into(), look(0x1111_0001))]);
    app.set_saved_looks(Gender::Male, vec![("Street".into(), look(0x2222_0001))]);
    let open = app.body;
    let other = if open == Gender::Male { Gender::Female } else { Gender::Male };
    let added = app.add_shared(vec![
        ("For the other".into(), look(0x3333_0001), Some(other)),
        ("For the open one".into(), look(0x4444_0001), Some(open)),
        ("Not said".into(), look(0x5555_0001), None),
        ("For the other".into(), look(0x3333_0001), Some(other)),
    ]);
    assert_eq!(added, 3, "the repeat is not added twice");
    let mut wrote = Vec::new();
    while let Some((g, v)) = app.take_saved_dirty() {
        wrote.push((g, v.into_iter().map(|(n, _)| n).collect::<Vec<_>>()));
    }
    wrote.sort_by_key(|(g, _)| *g == open);
    let base = |g: Gender| if g == Gender::Female { "Club" } else { "Street" };
    assert_eq!(
        wrote,
        vec![
            (other, vec![base(other).to_string(), "Shared: For the other".into()]),
            (open, vec![base(open).to_string(), "Shared: For the open one".into(), "Shared: Not said".into()]),
        ],
        "each lead's book is written once, with only its own characters"
    );
}

#[test]
fn remeshed_male_hair_fits_lucia_only_while_the_hair_pack_is_loaded() {
    let tsv = "e944084e\tM\tHairstyles\tShort Buzzcut Hairstyle #02\t\tmenyoo\n33330001\tM\tShirts\tTee\tRed\tkerosene\n";
    let cat = Arc::new(Catalog::from_tsv(tsv).expect("tsv"));
    let b = UnsafeSaveBackend { inner: crate::mock::MockBackend::new(cat, &[], Gender::Female), force_unsafe: false };
    let mut app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    let model = |app: &App, item: u32| app.models.iter().position(|m| m.items.contains(&item)).expect("listed");
    let (hair, tee) = (model(&app, 0xe944_084e), model(&app, 0x3333_0001));
    assert!(!app.fits(hair), "no hair pack: a male hair does not fit Lucia");
    app.body = Gender::Male;
    app.set_refused([0xe944_084e, 0x3333_0001]);
    assert!(app.fits(hair), "the game's early no never hides a hairstyle of this body");
    assert!(!app.fits(tee), "other pieces still follow the game's answer");
    app.body = Gender::Female;
    app.set_cross_body_hair(true);
    assert!(app.fits(hair), "the hair pack retargets it to Lucia");
    assert!(!app.fits(tee), "clothing is not covered by the hair pack");
}

#[test]
fn fits_follow_twins_and_female_fur_by_the_body_worn() {
    // 71 male top with a female twin, 72 female top with a male twin, 73 fur with a female version, 74 fur without
    let tsv = "71\tM\tShirts\tGents Top\t\tkerosene\n72\tF\tShirts\tLadies Top\t\tkerosene\n73\tM\tMasks\tFox Mask\t\tkerosene\n74\tM\tMasks\tWolf Mask\t\tkerosene\n";
    let cat = Arc::new(Catalog::from_tsv(tsv).expect("tsv"));
    let b = UnsafeSaveBackend { inner: crate::mock::MockBackend::new(cat, &[], Gender::Female), force_unsafe: false };
    let mut app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.set_fur(vec![0x73, 0x74]);
    app.set_fur_no_female(&[0x74]);
    let model = |app: &App, item: u32| app.models.iter().position(|m| m.items.contains(&item)).expect("listed");
    let [gents, ladies, fox, wolf] = [0x71, 0x72, 0x73, 0x74].map(|i| model(&app, i));
    let fits = |app: &App| [gents, ladies, fox, wolf].map(|m| app.fits(m));
    assert_eq!(fits(&app), [false, true, true, false], "Lucia: her top and the fur with a female version");
    app.set_cross_fit(&[0x72], &[0x71]);
    assert_eq!(fits(&app), [true, true, true, false], "a female twin fits the male top to Lucia");
    app.set_cross_fit(&[0x72], &[]);
    assert_eq!(fits(&app), [false, true, true, false], "a twin for the other body does not");
    app.set_cross_fit(&[0x72], &[0x71]);
    app.set_played_body(Some(Gender::Male));
    assert_eq!(fits(&app), [true, true, true, true], "Lucia playing a man fits as a man: the female top through its male twin, both furs");
    app.set_cross_fit(&[], &[0x71]);
    assert_eq!(fits(&app), [true, false, true, true], "the female top without a male twin does not fit him");
}

#[test]
fn the_search_x_empties_the_search_and_shows_only_while_it_has_text() {
    let mut app = make_app(false);
    assert!(app.search_x_rect().is_none());
    app.search = "jack".into();
    let r = app.search_x_rect().expect("x shown with text");
    app.hit = Hit::SearchX;
    app.click();
    assert!(app.search.is_empty());
    assert!(app.search_focus, "the box keeps the cursor");
    assert!(app.search_x_rect().is_none());
    let _ = r;
}

fn press(app: &mut App, act: LookAct) {
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    let pos = app.look_btn_pos(act).unwrap_or_else(|| panic!("{act:?} laid out"));
    app.update(&Input { mouse: Some(pos), dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.update(&Input { mouse: Some(pos), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
}

/// `press` for a button further down the page: scrolls it into view first.
fn press_scrolled(app: &mut App, act: LookAct) {
    app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    let pos = look_btn_in_view(app, act);
    app.update(&Input { mouse: Some(pos), dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    app.update(&Input { mouse: Some(pos), click: true, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
}

fn named(item: u32, model: Option<&str>) -> Appearance {
    let mut a = Appearance::new();
    a.outfit = Outfit::from_pieces([Piece::new(item)]);
    a.model = model.map(str::to_string);
    a
}

#[test]
fn a_saved_look_moves_up_and_down_and_the_new_order_is_written() {
    let mut app = make_app(false);
    app.set_saved_looks(Gender::Female, vec![("A".into(), named(0x1111_0001, None)), ("B".into(), named(0x1111_0002, None)), ("C".into(), named(0x2222_0001, None))]);
    app.set_tab(Tab::Looks);
    press(&mut app, LookAct::MoveDown);
    assert_eq!(app.look_sel, 1, "the selection follows the look");
    let (g, v) = app.take_saved_dirty().expect("the order is written");
    assert_eq!((g, v.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>()), (Gender::Female, vec!["B", "A", "C"]));
    press(&mut app, LookAct::MoveUp);
    press(&mut app, LookAct::MoveUp);
    assert_eq!(app.look_sel, 0, "the top look cannot go higher");
    let (_, v) = app.take_saved_dirty().expect("written once more");
    assert_eq!(v.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["A", "B", "C"]);
}

#[test]
fn spawn_asks_for_a_look_with_a_person_only_and_apply_never_carries_the_model() {
    let mut app = make_app(false);
    app.set_saved_looks(Gender::Female, vec![("Club".into(), named(0x1111_0001, None)), ("NPC: Bo".into(), named(0x1111_0002, Some("0x6b13b6b43f959856")))]);
    app.set_tab(Tab::Looks);
    press(&mut app, LookAct::Spawn);
    assert!(app.take_spawn().is_none(), "a look without a person has nothing to spawn");
    app.look_sel = 1;
    press(&mut app, LookAct::Spawn);
    assert_eq!(app.take_spawn().and_then(|l| l.model), Some("0x6b13b6b43f959856".to_string()));
    assert!(app.take_spawn().is_none());
    press(&mut app, LookAct::Apply);
    assert_eq!(app.take_applied_look().map(|l| l.model), Some(None), "wearing the look leaves the lead's model alone");
}

#[test]
fn rename_types_a_name_enter_keeps_it_escape_drops_it_and_a_taken_name_gets_a_number() {
    let mut app = make_app(false);
    app.set_saved_looks(Gender::Female, vec![("A".into(), named(0x1111_0001, None)), ("B".into(), named(0x1111_0002, None))]);
    app.set_tab(Tab::Looks);
    let step = |app: &mut App, typed: &str, keys: Vec<Key>| app.update(&Input { dt_ms: 16, typed: typed.into(), keys, ..Input::default() }, 1920.0, 1080.0, 1.0);
    press_scrolled(&mut app, LookAct::Rename);
    assert_eq!(app.rename.as_deref(), Some("A"), "starts from the current name");
    assert!(app.search_focused(), "a name being typed holds the overlay hotkeys back");
    for _ in 0..3 {
        step(&mut app, "", vec![Key::Backspace]);
    }
    step(&mut app, "Club night", vec![]);
    step(&mut app, "", vec![Key::Back]);
    assert!(app.rename.is_none() && app.take_saved_dirty().is_none(), "Esc drops the name");
    press_scrolled(&mut app, LookAct::Rename);
    step(&mut app, "", vec![Key::Backspace]);
    step(&mut app, "B", vec![Key::Accept]);
    let (_, v) = app.take_saved_dirty().expect("the new name is written");
    assert_eq!(v.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["B 2", "B"], "a taken name gets a number");
    press_scrolled(&mut app, LookAct::Rename);
    step(&mut app, "", vec![Key::Backspace, Key::Backspace, Key::Backspace]);
    step(&mut app, "", vec![Key::Accept]);
    assert!(app.take_saved_dirty().is_none(), "an empty name changes nothing");
    assert_eq!(app.saved[0].0, "B 2");
}

#[test]
fn dress_target_asks_with_the_chosen_look_once() {
    let mut app = make_app(false);
    app.set_saved_looks(Gender::Female, vec![("A".into(), named(0x1111_0001, None)), ("B".into(), named(0x1111_0002, None))]);
    app.set_tab(Tab::Looks);
    app.look_sel = 1;
    press_scrolled(&mut app, LookAct::DressTarget);
    let look = app.take_dress_target().expect("asked");
    assert_eq!(look.outfit.pieces()[0].item, 0x1111_0002);
    assert!(app.take_dress_target().is_none());
}

/// Scrolls the Looks page down until the button is inside the view (and returns its place).
fn look_btn_in_view(app: &mut App, a: LookAct) -> (f32, f32) {
    for _ in 0..40 {
        let p = app.look_btn_pos(a).expect("button laid out");
        if p.1 < 1000.0 {
            return p;
        }
        app.update(&Input { mouse: Some((900.0, 600.0)), wheel: 3.0, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    }
    app.look_btn_pos(a).unwrap()
}

fn ward_slot_in_view(app: &mut App, i: usize) -> (f32, f32) {
    look_btn_in_view(app, LookAct::WardSlot(i))
}

#[test]
fn wardrobe_slot_needs_two_presses_and_a_used_slot_is_never_asked_for() {
    let mut app = make_app(false);
    let mut a1 = Appearance::new();
    a1.outfit = Outfit::from_pieces([Piece::new(0x1111_0001)]);
    app.set_saved_looks(Gender::Female, vec![("Club".into(), a1.clone())]);
    app.set_tab(Tab::Looks);
    let step = |app: &mut App, p: Option<(f32, f32)>, click: bool| app.update(&Input { mouse: p, click, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    step(&mut app, None, false);
    assert!(app.look_btn_pos(LookAct::WardSlot(0)).is_none(), "no slot buttons before To wardrobe");
    let open = look_btn_in_view(&mut app, LookAct::Wardrobe);
    step(&mut app, Some(open), false);
    step(&mut app, Some(open), true);
    assert!(app.take_wardrobe_read(), "opening the picker asks the host to read the slots");
    assert!(!app.take_wardrobe_read());
    let mut slots = vec![WardSlot::Free; 10];
    slots[1] = WardSlot::Used(4);
    slots[2] = WardSlot::Locked;
    app.set_wardrobe_slots(Ok(slots));
    step(&mut app, None, false);
    for used in [1usize, 2] {
        let p = ward_slot_in_view(&mut app, used);
        step(&mut app, Some(p), false);
        step(&mut app, Some(p), true);
        step(&mut app, Some(p), true);
        assert!(app.take_wardrobe_save().is_none(), "slot {used} is not free");
    }
    let p = ward_slot_in_view(&mut app, 3);
    step(&mut app, Some(p), false);
    step(&mut app, Some(p), true);
    assert!(app.take_wardrobe_save().is_none(), "one press only asks");
    step(&mut app, Some(p), true);
    let (slot, name, look) = app.take_wardrobe_save().expect("second press saves");
    assert_eq!((slot, name.as_str(), look), (3, "Club", a1));
    assert!(app.take_wardrobe_save().is_none());
}

#[test]
fn wardrobe_slots_not_read_cannot_be_pressed() {
    let mut app = make_app(false);
    app.set_tab(Tab::Looks);
    let step = |app: &mut App, p: Option<(f32, f32)>, click: bool| app.update(&Input { mouse: p, click, dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    step(&mut app, None, false);
    let open = look_btn_in_view(&mut app, LookAct::Wardrobe);
    step(&mut app, Some(open), false);
    step(&mut app, Some(open), true);
    app.set_wardrobe_slots(Err("Play as this character to save to the wardrobe.".into()));
    step(&mut app, None, false);
    let p = ward_slot_in_view(&mut app, 0);
    step(&mut app, Some(p), false);
    step(&mut app, Some(p), true);
    step(&mut app, Some(p), true);
    assert!(app.take_wardrobe_save().is_none());
}

#[test]
fn full_reset_loads_the_save_look_and_only_wear_takes_it() {
    let mut app = make_app(false);
    let mut a1 = Appearance::new();
    a1.outfit = Outfit::from_pieces([Piece::new(0x1111_0001)]);
    a1.eye_rgb = Some([1, 2, 3]);
    app.set_saved_looks(Gender::Female, vec![("Club".into(), a1.clone())]);
    app.set_tab(Tab::Looks);

    // no look read yet: nothing to load
    press_scrolled(&mut app, LookAct::FullReset);
    assert!(app.take_applied_look().is_none());
    assert!(!app.full_reset_pending());

    let own = vec![Piece::new(0x3333_0001), Piece { item: 0x3333_0002, pack: 7 }];
    app.set_save_look(Some(own.clone()), 1);
    press_scrolled(&mut app, LookAct::FullReset);
    let look = app.take_applied_look().expect("the save's look goes on the preview");
    assert_eq!(look.outfit.pieces(), own.as_slice());
    assert_eq!(look.eye_rgb, None, "nothing of a saved look's edits");
    assert!(app.unworn && app.wearing, "the close asks Wear");
    assert!(app.full_reset_pending());

    // not worn, menu stays: still the next Wear's
    app.answer_wear(ConfirmButton::Keep);
    assert!(app.full_reset_pending());
    app.do_wear();
    app.answer_wear(ConfirmButton::Apply);
    assert!(app.take_wear());
    assert!(app.take_full_reset(), "the Wear puts Full reset's look on");
    assert!(!app.take_full_reset());

    // a saved look applied after it: its Wear is not a Full reset
    press_scrolled(&mut app, LookAct::FullReset);
    assert!(app.full_reset_pending());
    press(&mut app, LookAct::Apply);
    assert!(!app.full_reset_pending());

    // not worn as the menu closes: dropped
    press_scrolled(&mut app, LookAct::FullReset);
    app.wear_on_close = true;
    app.answer_wear(ConfirmButton::Keep);
    assert!(!app.full_reset_pending());

    // another load's look replaces a pending one
    press_scrolled(&mut app, LookAct::FullReset);
    app.set_save_look(Some(vec![Piece::new(0x4444_0001)]), 2);
    assert!(!app.full_reset_pending());
}

#[test]
fn reset_after_a_load_goes_back_to_that_saves_look_not_the_last_wear() {
    let mut app = make_app(false);
    let frame = |app: &mut App| app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
    // a Wear in the save played first: Reset's look until a load
    app.set_look(named(0x1111_0001, None), true);
    frame(&mut app);
    app.do_wear();
    app.answer_wear(ConfirmButton::Apply);
    let story = vec![Piece::new(0x5555_0001), Piece { item: 0x5555_0002, pack: 7 }];
    app.set_save_look(Some(story.clone()), 1);
    app.set_look(named(0x1111_0003, None), true);
    frame(&mut app);
    app.do_reset();
    frame(&mut app);
    assert_eq!(app.view.committed.outfit.pieces(), story.as_slice(), "the loaded save's own look");
    // a Wear after the load is where Reset goes; the same load's read, seen again, does not move it
    app.set_look(named(0x1111_0004, None), true);
    frame(&mut app);
    app.do_wear();
    app.answer_wear(ConfirmButton::Apply);
    app.set_save_look(Some(story.clone()), 1);
    app.set_look(named(0x1111_0005, None), true);
    frame(&mut app);
    app.do_reset();
    frame(&mut app);
    assert_eq!(app.view.committed.outfit.pieces(), named(0x1111_0004, None).outfit.pieces());
}

#[test]
fn full_reset_sits_above_to_wardrobe_with_and_without_saved_looks() {
    for saved in [false, true] {
        let mut app = make_app(false);
        if saved {
            app.set_saved_looks(Gender::Female, vec![("Club".into(), named(0x1111_0001, None))]);
        }
        app.set_tab(Tab::Looks);
        app.update(&Input { dt_ms: 16, ..Input::default() }, 1920.0, 1080.0, 1.0);
        let r = app.geo.look_btns.iter().find(|(a, _)| *a == LookAct::FullReset).map(|(_, r)| *r).expect("Full reset laid out");
        let w = app.geo.look_btns.iter().find(|(a, _)| *a == LookAct::Wardrobe).map(|(_, r)| *r).expect("To wardrobe laid out");
        assert!(r.bottom() <= w.y, "saved={saved}: Full reset above To wardrobe");
        for (a, o) in &app.geo.look_btns {
            if *a != LookAct::FullReset {
                assert!(r.bottom() <= o.y || o.bottom() <= r.y || r.right() <= o.x || o.right() <= r.x, "saved={saved}: Full reset overlaps {a:?}");
            }
        }
    }
}
