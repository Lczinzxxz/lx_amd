//! The try-on state machine by itself: inputs and completions are fed by hand, commands are read back.
//! No game, no engine: see tryon_host.rs for the same session driven through the engine and a mock game.

use std::sync::Arc;

use cac_core::{
    Appearance, Catalog, Interrupt, Outfit, Piece, Report, ShowOutcome, TryOn, TryOnCommand as C, TryOnInput as I, TryOnStatus as S,
};
use cac_core::tryon::{DEBOUNCE_MS, GRACE_MS, PREFETCH_MAX, QUIET_MS, RESTORE_TRIES};

// hats 1,2,3; shoes 4,5; rings 6 (female only is not needed here)
fn catalog() -> Arc<Catalog> {
    Arc::new(Catalog::from_tsv("1\tU\thats\tA\n2\tU\thats\tB\n3\tU\thats\tC\n4\tU\tshoes\tD\n5\tU\tshoes\tE\n6\tU\trings\tF\n").unwrap())
}

fn look(items: &[u32]) -> Appearance {
    let mut a = Appearance::new();
    a.outfit = Outfit::from_pieces(items.iter().map(|&i| Piece::new(i)));
    a
}

fn session() -> TryOn {
    TryOn::new(catalog(), look(&[1, 4])) // hat A and shoes D are worn
}

fn p(i: u32) -> Piece {
    Piece::new(i)
}

/// The `Show`s of a command list as (gen, item set).
fn shows(cmds: &[C]) -> Vec<(u64, Vec<u32>)> {
    cmds.iter()
        .filter_map(|c| match c {
            C::Show { generation, look } => {
                let mut v: Vec<u32> = look.outfit.pieces().iter().map(|p| p.item).collect();
                v.sort();
                Some((*generation, v))
            }
            _ => None,
        })
        .collect()
}

fn cancels(cmds: &[C]) -> Vec<u64> {
    cmds.iter().filter_map(|c| if let C::Cancel { generation } = c { Some(*generation) } else { None }).collect()
}

/// Hover `piece` at `t` and let the debounce run out; returns the commands of the firing tick.
fn try_on(s: &mut TryOn, piece: u32, t: u64) -> Vec<C> {
    assert!(s.input(I::Hover(p(piece)), t).is_empty());
    s.tick(t + DEBOUNCE_MS)
}

#[test]
fn debounce_boundary() {
    let mut s = session();
    assert!(s.input(I::Hover(p(2)), 1000).is_empty());
    assert_eq!(s.status(), S::Waiting(p(2)));
    assert!(s.tick(1000 + DEBOUNCE_MS - 1).is_empty());
    let c = s.tick(1000 + DEBOUNCE_MS);
    assert_eq!(shows(&c), vec![(1, vec![2, 4])]); // hat B replaces hat A in the shown look
    assert_eq!(s.status(), S::Loading(p(2)));
}

#[test]
fn only_the_newest_hover_is_tried() {
    let mut s = session();
    s.input(I::Hover(p(2)), 0);
    s.input(I::Hover(p(3)), 60);
    s.input(I::Hover(p(5)), 100);
    assert!(s.tick(150).is_empty());
    assert!(s.tick(219).is_empty());
    assert_eq!(shows(&s.tick(220)), vec![(1, vec![1, 5])]); // only shoes E was ever shown
}

#[test]
fn a_repeated_hover_does_not_extend_the_debounce() {
    let mut s = session();
    for t in (0..120).step_by(16) {
        s.input(I::Hover(p(2)), t); // the same card, every frame
    }
    assert_eq!(shows(&s.tick(120)).len(), 1);
}

#[test]
fn hover_end_restores_after_its_own_debounce_and_a_new_hover_cancels_it() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 200);
    assert_eq!(s.status(), S::Previewing(p(2)));
    s.input(I::HoverEnd, 300);
    assert!(s.tick(300 + DEBOUNCE_MS - 1).is_empty()); // still shown
    assert_eq!(s.status(), S::Previewing(p(2)));
    // The pointer moves to another card before the end took effect: no restore, the new one is tried.
    s.input(I::Hover(p(3)), 400);
    let c = s.tick(400 + DEBOUNCE_MS);
    assert_eq!(shows(&c), vec![(2, vec![3, 4])]);
    // And a plain hover end restores.
    s.completed(2, ShowOutcome::Applied, 600);
    s.input(I::HoverEnd, 700);
    let c = s.tick(700 + DEBOUNCE_MS);
    assert_eq!(shows(&c), vec![(3, vec![1, 4])]);
}

#[test]
fn commit_keeps_the_previewed_piece_without_another_game_request() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    let c = s.input(I::Commit, 200);
    assert!(c.is_empty(), "{c:?}");
    assert!(s.committed().outfit.contains_item(2) && !s.committed().outfit.contains_item(1));
    assert_eq!(s.status(), S::Idle);
    assert!(s.safe_to_save());
}

#[test]
fn commit_while_the_piece_is_still_loading_waits_for_it() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    assert!(s.input(I::Commit, 130).is_empty()); // the same request keeps going
    assert!(!s.committed().outfit.contains_item(2)); // not committed yet
    assert_eq!(s.status(), S::Loading(p(2)));
    // A hover during the wait is held back until the commit resolves.
    s.input(I::Hover(p(5)), 140);
    assert!(s.tick(1000).is_empty());
    let c = s.completed(g, ShowOutcome::Applied, 1100);
    assert!(c.is_empty());
    assert!(s.committed().outfit.contains_item(2));
    assert_eq!(shows(&s.tick(1100)).len(), 1); // now the held hover (shoes E) fires, its debounce long over
}

#[test]
fn a_commit_that_fails_is_not_kept() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Commit, 130);
    let c = s.completed(g, ShowOutcome::Failed, 500);
    assert!(!s.committed().outfit.contains_item(2));
    assert_eq!(shows(&c), vec![(2, vec![1, 4])]); // the committed look is put back (a diff against what is worn)
    assert_eq!(s.status(), S::Failed(p(2))); // the card says it failed while the restore runs
    s.completed(2, ShowOutcome::Applied, 600);
    assert!(s.safe_to_save() == false && s.preview_piece() == Some(p(2))); // the failed card stays marked until the hover leaves
}

#[test]
fn a_commits_only_what_is_displayed_never_a_hover_still_in_its_debounce() {
    // No preview: A does nothing and drops the pending hover.
    let mut s = session();
    s.input(I::Hover(p(5)), 0);
    assert!(s.input(I::Commit, 10).is_empty());
    assert!(s.tick(10 + DEBOUNCE_MS + 50).is_empty(), "the hover was cancelled");
    assert!(!s.committed().outfit.contains_item(5) && s.safe_to_save());
    // A preview is displayed and the pointer has moved to another card: A commits the displayed one only.
    let g = shows(&try_on(&mut s, 2, 1000))[0].0;
    s.completed(g, ShowOutcome::Applied, 1200);
    s.input(I::Hover(p(5)), 1300);
    assert!(s.input(I::Commit, 1310).is_empty());
    assert!(s.committed().outfit.contains_item(2) && !s.committed().outfit.contains_item(5));
    assert!(s.tick(1310 + DEBOUNCE_MS + 50).is_empty(), "the newer pending hover was cancelled too");
}

#[test]
fn an_uncatalogued_piece_is_never_previewed() {
    let mut s = session();
    assert!(s.input(I::Hover(p(0x777)), 0).is_empty());
    assert!(s.tick(DEBOUNCE_MS + 10).is_empty());
    assert_eq!(s.status(), S::Idle);
    assert_eq!(s.preview_piece(), None);
    // Moving the pointer from a shown preview onto an uncatalogued card ends the preview (like leaving).
    let g = shows(&try_on(&mut s, 2, 1000))[0].0;
    s.completed(g, ShowOutcome::Applied, 1200);
    s.input(I::Hover(p(0x777)), 1300);
    let c = s.tick(1300 + DEBOUNCE_MS);
    assert_eq!(shows(&c), vec![(2, vec![1, 4])]);
    // The committed look keeps body/base pieces the catalog does not know.
    let mut committed = look(&[1, 4]);
    committed.outfit.put_on(&catalog(), Piece::new(0x999));
    let s = TryOn::new(catalog(), committed.clone());
    assert!(s.committed().outfit.contains_item(0x999));
}

fn uncertain_session() -> (TryOn, u64) {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    let c = s.completed(g, ShowOutcome::Uncertain, 200);
    assert!(shows(&c).is_empty(), "no immediate show: the first audit waits for the quiet time");
    assert_eq!(cancels(&c), vec![g], "the timed-out request is cancelled if it still can be");
    (s, 200)
}

#[test]
fn a_timeout_makes_the_actual_appearance_uncertain_and_blocks_everything_until_verified() {
    let (mut s, t) = uncertain_session();
    assert_eq!(s.status(), S::Verifying);
    assert!(!s.safe_to_save());
    assert_eq!(s.preview_piece(), None, "the preview is dropped");
    // New previews, commits and peeks are refused.
    for i in [I::Hover(p(3)), I::Commit, I::PeekDown, I::PeekUp, I::HoverEnd] {
        assert!(s.input(i, t + 10).is_empty());
    }
    assert!(s.tick(t + 10 + DEBOUNCE_MS).is_empty());
    // The first audit waits GRACE_MS (a late equip may still land), then asks for the committed look.
    assert!(s.tick(t + GRACE_MS - 1).is_empty());
    let c = s.tick(t + GRACE_MS);
    let (g1, items) = shows(&c)[0].clone();
    assert_eq!(items, vec![1, 4]);
    // The audit changed something (a late piece was taken off): that is not yet verification.
    let t1 = t + GRACE_MS + 50;
    assert!(s.completed(g1, ShowOutcome::Applied, t1).is_empty());
    assert!(!s.safe_to_save());
    assert!(s.tick(t1 + QUIET_MS - 1).is_empty());
    let g2 = shows(&s.tick(t1 + QUIET_MS))[0].0;
    // Nothing to do: the first clean audit still is not enough ...
    let t2 = t1 + QUIET_MS + 50;
    assert!(s.completed(g2, ShowOutcome::Clean, t2).is_empty());
    assert!(!s.safe_to_save() && s.status() == S::Verifying);
    let g3 = shows(&s.tick(t2 + QUIET_MS))[0].0;
    // ... the second in a row verifies.
    let t3 = t2 + QUIET_MS + 50;
    s.completed(g3, ShowOutcome::Clean, t3);
    assert!(s.safe_to_save());
    assert_eq!(s.status(), S::Idle);
    assert!(s.input(I::Hover(p(3)), t3 + 10).is_empty());
    assert_eq!(shows(&s.tick(t3 + 10 + DEBOUNCE_MS)).len(), 1, "previews work again");
}

#[test]
fn a_dirty_audit_in_the_middle_restarts_the_clean_count() {
    let (mut s, t) = uncertain_session();
    let t = t + GRACE_MS;
    let g1 = shows(&s.tick(t))[0].0;
    s.completed(g1, ShowOutcome::Clean, t + 100);
    let g2 = shows(&s.tick(t + 100 + QUIET_MS))[0].0;
    s.completed(g2, ShowOutcome::Applied, t + 1600); // something had drifted
    assert!(!s.safe_to_save());
    let g3 = shows(&s.tick(t + 1600 + QUIET_MS))[0].0;
    s.completed(g3, ShowOutcome::Clean, t + 2400);
    assert!(!s.safe_to_save(), "one clean audit since the dirty one is not enough");
    let g4 = shows(&s.tick(t + 2400 + QUIET_MS))[0].0;
    s.completed(g4, ShowOutcome::Clean, t + 3200);
    assert!(s.safe_to_save());
}

#[test]
fn audits_that_never_get_clean_end_in_recovery_with_saving_disabled_and_b_retries() {
    let (mut s, mut t) = uncertain_session();
    let mut ran = 0;
    for _ in 0..50 {
        t += QUIET_MS;
        if let Some((g, _)) = shows(&s.tick(t)).first() {
            ran += 1;
            s.completed(*g, ShowOutcome::Failed, t + 10);
        }
    }
    assert_eq!(ran, cac_core::tryon::AUDIT_LIMIT as usize);
    assert_eq!(s.status(), S::Unverified);
    assert!(!s.safe_to_save());
    // An explicit B (or closing the menu) starts the audits over.
    let c = s.input(I::Discard, t + 100);
    assert_eq!(shows(&c).len(), 1);
}

#[test]
fn a_late_completion_of_a_dropped_request_makes_the_session_uncertain_but_a_duplicate_does_not() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Interrupt(Interrupt::Loading), 50); // the request is dropped
    s.input(I::Resume, 100);
    assert_eq!(s.status(), S::Restoring);
    let c = s.completed(g, ShowOutcome::Applied, 150); // the dropped request finishes after all
    assert_eq!(s.status(), S::Verifying, "{c:?}");
    assert!(!s.safe_to_save());
    // A completion that was never issued, or an already finished one repeated, is not news.
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    assert!(s.completed(g, ShowOutcome::Applied, 110).is_empty());
    assert!(s.completed(g, ShowOutcome::Failed, 120).is_empty());
    assert!(s.completed(777, ShowOutcome::Applied, 130).is_empty());
    assert_eq!(s.status(), S::Previewing(p(2)));
}

#[test]
fn the_watchdog_treats_an_unanswered_request_as_uncertain_not_failed() {
    let mut s = session();
    shows(&try_on(&mut s, 2, 0));
    s.tick(DEBOUNCE_MS + cac_core::tryon::FLIGHT_TIMEOUT_MS + 1);
    assert_eq!(s.status(), S::Verifying);
    assert!(!s.safe_to_save());
}

#[test]
fn saving_waits_for_verification_and_resume_audits_at_once() {
    let (mut s, t) = uncertain_session();
    s.input(I::Interrupt(Interrupt::Saving), t + 10);
    assert!(!s.safe_to_save() && s.status() == S::Saving);
    let g1 = shows(&s.tick(t + GRACE_MS))[0].0; // audits run while a save waits
    s.completed(g1, ShowOutcome::Clean, t + GRACE_MS + 100);
    let g2 = shows(&s.tick(t + GRACE_MS + 100 + QUIET_MS))[0].0;
    s.completed(g2, ShowOutcome::Clean, t + GRACE_MS + 1600);
    assert!(s.safe_to_save());
    // And a loading screen in the middle: Resume starts the audit without the quiet wait.
    let (mut s, t) = uncertain_session();
    s.input(I::Interrupt(Interrupt::Loading), t + 10);
    assert!(s.tick(t + GRACE_MS * 3).is_empty());
    let c = s.input(I::Resume, t + GRACE_MS * 4);
    assert_eq!(shows(&c).len(), 1);
}

#[test]
fn engine_reports_map_to_uncertain_and_clean() {
    use cac_core::{Failure, Subject, Why};
    let mut r = Report::default();
    r.unchanged = true;
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Clean);
    for why in [Why::NotWorn, Why::StillWorn] {
        let mut r = Report::default();
        r.failed.push(Failure { subject: Subject::Item(2), why });
        assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Uncertain);
    }
    // A model/NotReady failure still counts as Failed (BUG-6), also when the plan "changed nothing".
    let mut r = Report::default();
    r.unchanged = false;
    r.failed.push(Failure { subject: Subject::Model, why: Why::Game(cac_core::GameError::NotReady) });
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Failed);
}

#[test]
fn discard_restores_the_committed_look_and_stops_what_is_loading() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    let c = s.input(I::Discard, 150);
    assert_eq!(cancels(&c), vec![g]);
    assert_eq!(shows(&c), vec![(g + 1, vec![1, 4])]);
    assert_eq!(s.preview_piece(), None);
    // The cancelled request ends: nothing changes; the restore ends.
    assert!(s.completed(g, ShowOutcome::Cancelled, 160).is_empty());
    s.completed(g + 1, ShowOutcome::Applied, 170);
    assert!(s.safe_to_save());
}

#[test]
fn peek_shows_the_look_from_before_and_releasing_brings_the_preview_back() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    let c = s.input(I::PeekDown, 200);
    assert_eq!(shows(&c), vec![(2, vec![1, 4])]);
    assert_eq!(s.status(), S::Peeking);
    s.completed(2, ShowOutcome::Applied, 220);
    let c = s.input(I::PeekUp, 300);
    assert_eq!(shows(&c), vec![(3, vec![2, 4])]);
    s.completed(3, ShowOutcome::Applied, 320);
    assert_eq!(s.status(), S::Previewing(p(2)));
    // The committed look never changed during the peek.
    assert!(s.committed().outfit.contains_item(1));
}

#[test]
fn peek_without_a_preview_does_nothing_and_peek_then_discard_is_clean() {
    let mut s = session();
    assert!(s.input(I::PeekDown, 0).is_empty());
    assert!(s.input(I::PeekUp, 10).is_empty());
    let g = shows(&try_on(&mut s, 2, 100))[0].0;
    s.completed(g, ShowOutcome::Applied, 300);
    s.input(I::PeekDown, 400);
    let c = s.input(I::Discard, 410); // B while X is held
    s.completed(g + 1, ShowOutcome::Applied, 420);
    assert!(shows(&c).len() <= 1);
    assert!(s.input(I::PeekUp, 430).is_empty());
    assert!(s.safe_to_save());
}

#[test]
fn input_combinations_never_corrupt_the_committed_look() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    s.input(I::Commit, 200);
    let after_commit = s.committed().clone();
    s.input(I::Discard, 200); // B on the same frame as A: nothing left to discard
    s.input(I::Commit, 200); // a second A: nothing to commit
    s.input(I::PeekDown, 200);
    s.input(I::PeekUp, 200);
    assert_eq!(s.committed(), &after_commit);
    assert!(s.committed().outfit.contains_item(2));
}

#[test]
fn menu_closed_restores_and_is_idempotent() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    let c = s.input(I::Interrupt(Interrupt::MenuClosed), 200);
    assert_eq!(shows(&c), vec![(2, vec![1, 4])]);
    for _ in 0..3 {
        assert!(s.input(I::Interrupt(Interrupt::MenuClosed), 210).is_empty()); // the restore is already on its way
    }
    s.completed(2, ShowOutcome::Applied, 300);
    assert!(s.input(I::Interrupt(Interrupt::MenuClosed), 310).is_empty());
    assert!(s.safe_to_save());
}

#[test]
fn loading_and_model_change_suspend_without_game_calls_until_resume() {
    for kind in [Interrupt::Loading, Interrupt::ModelChanged] {
        let mut s = session();
        let g = shows(&try_on(&mut s, 2, 0))[0].0;
        let c = s.input(I::Interrupt(kind), 50);
        assert_eq!(cancels(&c), vec![g]);
        assert!(shows(&c).is_empty());
        assert_eq!(s.status(), S::Suspended);
        assert!(s.input(I::Hover(p(3)), 60).is_empty() && s.tick(1000).is_empty());
        assert!(s.input(I::Interrupt(kind), 70).is_empty()); // twice: nothing more to cancel
        assert!(s.completed(g, ShowOutcome::Applied, 80).is_empty()); // a late completion of the dropped request
        let c = s.input(I::Resume, 2000);
        assert_eq!(shows(&c).len(), 1); // the committed look is put back by diff
        assert_eq!(shows(&c)[0].1, vec![1, 4]);
    }
}

#[test]
fn saving_waits_for_the_restore_and_blocks_new_previews() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    let c = s.input(I::Interrupt(Interrupt::Saving), 200);
    assert_eq!(shows(&c), vec![(2, vec![1, 4])]);
    assert!(!s.safe_to_save());
    assert_eq!(s.status(), S::Saving);
    assert!(s.input(I::Hover(p(3)), 210).is_empty() && s.tick(1000).is_empty());
    s.completed(2, ShowOutcome::Applied, 300);
    assert!(s.safe_to_save());
    s.input(I::SaveDone, 400);
    assert_eq!(s.status(), S::Idle);
    assert!(s.input(I::Hover(p(3)), 410).is_empty());
    assert_eq!(shows(&s.tick(410 + DEBOUNCE_MS)).len(), 1);
}

#[test]
fn a_failed_restore_keeps_saving_unsafe() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    s.input(I::Interrupt(Interrupt::Saving), 200);
    let mut generation = 2;
    for _ in 0..RESTORE_TRIES {
        let c = s.completed(generation, ShowOutcome::Failed, 300);
        if let Some((g, _)) = shows(&c).first() {
            generation = *g;
        }
    }
    assert!(!s.safe_to_save());
    assert_eq!(s.status(), S::Saving); // the save has not been let go; the restore gave up
    s.input(I::SaveDone, 900);
    assert_eq!(s.status(), S::RestoreFailed);
}

#[test]
fn fault_cancels_asks_a_best_effort_restore_and_stays_off() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    let c = s.input(I::Interrupt(Interrupt::Fault), 50);
    assert_eq!(cancels(&c), vec![g]);
    assert_eq!(shows(&c).len(), 1);
    assert_eq!(s.status(), S::Faulted);
    assert!(!s.safe_to_save());
    assert!(s.input(I::Interrupt(Interrupt::Fault), 60).is_empty());
    assert!(s.input(I::Hover(p(3)), 70).is_empty() && s.tick(1000).is_empty());
    assert!(s.completed(g, ShowOutcome::Applied, 80).is_empty());
    // A faulted outcome reported for a running request has the same effect.
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    let c = s.completed(g, ShowOutcome::Faulted, 50);
    assert_eq!(shows(&c).len(), 1, "a reported fault asks the same best-effort restore as Interrupt::Fault");
    assert_eq!(s.status(), S::Faulted);
    assert!(s.completed(g, ShowOutcome::Faulted, 60).is_empty());
}

#[test]
fn cancellation_while_loading_then_a_newer_hover_ignores_the_stale_completion() {
    let mut s = session();
    let g1 = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Hover(p(3)), 50);
    let c = s.tick(50 + DEBOUNCE_MS);
    assert_eq!(cancels(&c), vec![g1]);
    let g2 = shows(&c)[0].0;
    assert_eq!(shows(&c)[0].1, vec![3, 4]);
    // The cancelled request ends as Cancelled, twice (duplicate), plus a completion nobody asked for.
    assert!(s.completed(g1, ShowOutcome::Cancelled, 300).is_empty());
    assert!(s.completed(g1, ShowOutcome::Cancelled, 300).is_empty());
    assert!(s.completed(999, ShowOutcome::Applied, 300).is_empty());
    assert_eq!(s.status(), S::Loading(p(3)));
    s.completed(g2, ShowOutcome::Applied, 400);
    assert_eq!(s.status(), S::Previewing(p(3)));
}

#[test]
fn an_old_request_that_finishes_after_a_newer_one_never_becomes_the_believed_look() {
    let mut s = session();
    let g1 = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Hover(p(3)), 50);
    let g2 = shows(&s.tick(50 + DEBOUNCE_MS))[0].0;
    // Out of order: the newer finishes first, then the older one lands on top of it.
    assert!(s.completed(g2, ShowOutcome::Applied, 300).is_empty());
    assert_eq!(s.status(), S::Previewing(p(3)));
    let c = s.completed(g1, ShowOutcome::Applied, 310);
    // What is worn is no longer known, so the wanted look is shown again by a fresh request.
    assert_eq!(shows(&c), vec![(g2 + 1, vec![3, 4])]);
    assert_eq!(s.status(), S::Loading(p(3)));
    s.completed(g2 + 1, ShowOutcome::Applied, 400);
    assert_eq!(s.status(), S::Previewing(p(3)));
}

#[test]
fn an_old_request_that_finishes_before_the_newer_one_is_harmless() {
    let mut s = session();
    let g1 = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Hover(p(3)), 50);
    let g2 = shows(&s.tick(50 + DEBOUNCE_MS))[0].0;
    assert!(s.completed(g1, ShowOutcome::Applied, 300).is_empty()); // not believed: the newer one is still coming
    assert_eq!(s.status(), S::Loading(p(3)));
    assert!(s.completed(g2, ShowOutcome::Applied, 400).is_empty());
    assert_eq!(s.status(), S::Previewing(p(3)));
}

#[test]
fn a_failed_preview_puts_the_committed_look_back_and_is_not_retried_until_the_hover_leaves() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    let c = s.completed(g, ShowOutcome::Failed, 500);
    assert_eq!(s.status(), S::Failed(p(2)));
    assert_eq!(shows(&c), vec![(g + 1, vec![1, 4])]);
    s.completed(g + 1, ShowOutcome::Applied, 600);
    // Still hovering the same card: no retry.
    assert!(s.input(I::Hover(p(2)), 700).is_empty() && s.tick(2000).is_empty());
    // After the hover has left, trying again is allowed.
    s.input(I::HoverEnd, 3000);
    s.tick(3000 + DEBOUNCE_MS);
    assert_eq!(s.preview_piece(), None);
    s.input(I::Hover(p(2)), 4000);
    assert_eq!(shows(&s.tick(4000 + DEBOUNCE_MS)).len(), 1);
}

#[test]
fn a_restore_that_keeps_failing_gives_up_after_the_limit() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    let c = s.input(I::Discard, 200);
    let mut generation = shows(&c)[0].0;
    let mut tries = 1;
    loop {
        let c = s.completed(generation, ShowOutcome::Failed, 300);
        match shows(&c).first() {
            Some((g, _)) => {
                generation = *g;
                tries += 1;
            }
            None => break,
        }
        assert!(tries <= RESTORE_TRIES + 1, "must stop");
    }
    assert_eq!(tries, RESTORE_TRIES);
    assert_eq!(s.status(), S::RestoreFailed);
    assert!(!s.safe_to_save());
    // A new committed look (or a resume) starts fresh.
    let c = s.set_committed(look(&[1, 5]));
    assert_eq!(shows(&c).len(), 1);
}

#[test]
fn refused_submissions_count_as_failures() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    let c = s.refused(g, 10);
    assert_eq!(s.status(), S::Failed(p(2)));
    assert!(shows(&c).is_empty(), "the game was never touched: nothing to restore");
    assert!(s.safe_to_save() == false && s.preview_piece() == Some(p(2)));
    s.input(I::HoverEnd, 20);
    s.tick(20 + DEBOUNCE_MS);
    assert!(s.safe_to_save(), "an untouched character is safe to save once the preview is gone");
}

#[test]
fn prefetch_is_deduplicated_limited_and_forgotten_on_loading() {
    let mut s = session();
    let page: Vec<Piece> = (1..=6).map(p).collect();
    let c = s.input(I::Page(page.clone()), 0);
    assert_eq!(c, vec![C::Prefetch(page.clone())]);
    assert!(s.input(I::Page(page.clone()), 10).is_empty()); // the same page every frame costs nothing
    let big: Vec<Piece> = (100..140).map(p).collect();
    let c = s.input(I::Page(big.clone()), 20);
    assert_eq!(c, vec![C::Prefetch(big[..PREFETCH_MAX].to_vec())]);
    let c = s.input(I::Page(big.clone()), 30); // the next slice
    assert_eq!(c, vec![C::Prefetch(big[PREFETCH_MAX..2 * PREFETCH_MAX].to_vec())]);
    s.input(I::Interrupt(Interrupt::Loading), 40);
    s.input(I::Resume, 50);
    assert_eq!(s.input(I::Page(page.clone()), 60), vec![C::Prefetch(page)]); // loading screens drop what was loaded
}

#[test]
fn set_committed_drops_the_preview_and_follows_the_new_look() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    let c = s.set_committed(look(&[1, 5]));
    assert_eq!(shows(&c), vec![(2, vec![1, 5])]);
    assert_eq!(s.preview_piece(), None);
}

#[test]
fn outcomes_from_engine_reports() {
    use cac_core::{Failure, Subject, Why};
    let ok = Report::default();
    assert_eq!(ShowOutcome::from_report(&ok), ShowOutcome::Applied);
    let mut r = Report::default();
    r.failed.push(Failure { subject: Subject::Slider(1), why: Why::Ignored });
    r.failed.push(Failure { subject: Subject::Height, why: Why::Ignored });
    r.failed.push(Failure { subject: Subject::Model, why: Why::Ignored });
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Applied); // sliders and model are not piece failures
    r.failed.push(Failure { subject: Subject::Item(2), why: Why::NotLoaded });
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Failed);
    r.cancelled = true;
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Cancelled);
    r.aborted = true;
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Faulted);
}

#[test]
fn a_stuck_restore_is_retried_by_b_or_closing_the_menu() {
    for retry in [I::Discard, I::Interrupt(Interrupt::MenuClosed)] {
        let mut s = session();
        let g = shows(&try_on(&mut s, 2, 0))[0].0;
        s.completed(g, ShowOutcome::Applied, 100);
        let c = s.input(I::Discard, 200);
        let mut generation = shows(&c)[0].0;
        while let Some((g, _)) = shows(&s.completed(generation, ShowOutcome::Failed, 300)).first().cloned() {
            generation = g;
        }
        assert_eq!(s.status(), S::RestoreFailed);
        assert_eq!(shows(&s.input(retry.clone(), 400)).len(), 1, "{retry:?}");
    }
}

#[test]
fn a_request_the_host_never_answers_times_out_instead_of_blocking_forever() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Interrupt(Interrupt::Saving), 500);
    assert!(!s.safe_to_save());
    let c = s.tick(500 + cac_core::tryon::FLIGHT_TIMEOUT_MS + 1);
    assert!(!shows(&c).is_empty() || s.status() == S::Saving, "{c:?}");
    // The unanswered original and the restore are both failed in the end; the session does not hang.
    for _ in 0..8 {
        s.tick(500 + 2 * cac_core::tryon::FLIGHT_TIMEOUT_MS * (1 + s.preview_piece().is_some() as u64));
    }
    let _ = g;
    assert!(matches!(s.status(), S::Saving | S::RestoreFailed));
}

fn verify_fully(s: &mut TryOn, mut t: u64) -> u64 {
    // Two clean audits in a row, QUIET_MS apart; returns the time after.
    for i in 0..2 {
        t += if i == 0 { GRACE_MS } else { QUIET_MS };
        let g = shows(&s.tick(t))[0].0;
        t += 10;
        s.completed(g, ShowOutcome::Clean, t);
    }
    t
}

#[test]
fn a_request_given_up_on_that_lands_after_verification_makes_the_session_uncertain_again() {
    let mut s = session();
    let g1 = shows(&try_on(&mut s, 2, 0))[0].0;
    // The watchdog gives up on it (the host never answered).
    let t = DEBOUNCE_MS + cac_core::tryon::FLIGHT_TIMEOUT_MS + 1;
    let c = s.tick(t);
    assert_eq!(cancels(&c), vec![g1], "the abandoned request is cancelled if it still can be");
    let t = verify_fully(&mut s, t);
    assert!(s.safe_to_save());
    // Its real completion arrives now: the piece may be on the character. News, not a duplicate.
    s.completed(g1, ShowOutcome::Applied, t + 5);
    assert!(!s.safe_to_save());
    assert_eq!(s.status(), S::Verifying);
}

#[test]
fn a_loading_screen_resets_the_clean_count_and_the_audit_limit() {
    let (mut s, t) = uncertain_session();
    let g = shows(&s.tick(t + GRACE_MS))[0].0;
    s.completed(g, ShowOutcome::Clean, t + GRACE_MS + 10); // streak 1
    s.input(I::Interrupt(Interrupt::Loading), t + GRACE_MS + 1000);
    let c = s.input(I::Resume, t + GRACE_MS + 1100);
    let g = shows(&c)[0].0;
    s.completed(g, ShowOutcome::Clean, t + GRACE_MS + 1110);
    assert!(!s.safe_to_save(), "one clean audit before the loading screen and one after is not verification");
    let g = shows(&s.tick(t + GRACE_MS + 1110 + QUIET_MS))[0].0;
    s.completed(g, ShowOutcome::Clean, t + GRACE_MS + 1110 + QUIET_MS + 10);
    assert!(s.safe_to_save());
}

#[test]
fn an_exhausted_verification_is_restarted_by_resume_and_by_a_save_request() {
    for restart in [I::Resume, I::Interrupt(Interrupt::Saving)] {
        let (mut s, mut t) = uncertain_session();
        for _ in 0..40 {
            t += QUIET_MS;
            if let Some((g, _)) = shows(&s.tick(t)).first() {
                s.completed(*g, ShowOutcome::Failed, t + 5);
            }
        }
        assert_eq!(s.status(), S::Unverified);
        if matches!(restart, I::Resume) {
            s.input(I::Interrupt(Interrupt::Loading), t + 10);
        }
        let c = s.input(restart.clone(), t + 20);
        let c2 = s.tick(t + 20 + QUIET_MS);
        assert!(shows(&c).len() + shows(&c2).len() >= 1, "{restart:?}: no audit after the restart");
    }
}

#[test]
fn pressing_b_fast_does_not_keep_resetting_the_verification() {
    let (mut s, mut t) = uncertain_session();
    let mut verified = false;
    for _ in 0..40 {
        t += 300;
        let mut cmds = s.input(I::Discard, t); // B every 300 ms, faster than the quiet time
        cmds.extend(s.tick(t));
        for c in cmds {
            if let C::Show { generation, .. } = c {
                s.completed(generation, ShowOutcome::Clean, t + 5);
            }
        }
        if s.safe_to_save() {
            verified = true;
            break;
        }
    }
    assert!(verified, "B spam livelocked verification");
}

#[test]
fn huge_times_do_not_overflow() {
    let (mut s, _) = uncertain_session();
    let big = u64::MAX - 10;
    s.completed(1, ShowOutcome::Failed, big);
    s.input(I::Hover(p(3)), big);
    s.tick(big);
    s.tick(u64::MAX);
    s.completed(99, ShowOutcome::Applied, u64::MAX);
}

#[test]
fn a_pending_commit_that_is_dropped_is_reported_once() {
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Commit, 130); // waits for the piece
    assert!(!s.take_commit_lost());
    s.completed(g, ShowOutcome::Uncertain, 200);
    assert!(s.take_commit_lost(), "the UI is told the choice was not kept");
    assert!(!s.take_commit_lost());
    assert!(!s.committed().outfit.contains_item(2));
}

#[test]
fn an_audit_issued_before_the_uncertainty_does_not_count() {
    let mut s = session();
    let g1 = shows(&try_on(&mut s, 2, 0))[0].0;
    s.input(I::Discard, 150); // restore request g2 (to the committed look) while g1 is still going
    let g2 = g1 + 1;
    // g1 comes back uncertain; g2 was issued before that and reports Clean: it must not count as an audit.
    s.completed(g1, ShowOutcome::Uncertain, 200);
    s.completed(g2, ShowOutcome::Clean, 210);
    assert!(!s.safe_to_save());
    let t = verify_fully(&mut s, 210);
    assert!(t > 210 && s.safe_to_save());
}

#[test]
fn observed_catches_a_character_that_differs_from_the_committed_look_before_a_save() {
    let mut s = session();
    // Matching (body pieces the catalog does not know are ignored): nothing happens.
    let (ok, c) = s.observed(&[p(1), p(4), p(0x999)]);
    assert!(ok && c.is_empty());
    // A piece landed late: the belief was wrong, the session goes uncertain and the save must wait.
    let (ok, _) = s.observed(&[p(1), p(2), p(4), p(0x999)]);
    assert!(!ok && s.status() == S::Verifying);
    // A missing piece is a difference too.
    let mut s = session();
    let (ok, _) = s.observed(&[p(4)]);
    assert!(!ok);
    // While a preview is shown the check is the host's business (it asks only before a save, after the restore).
    let mut s = session();
    let g = shows(&try_on(&mut s, 2, 0))[0].0;
    s.completed(g, ShowOutcome::Applied, 100);
    let (_, c) = s.observed(&[p(2), p(4)]);
    assert!(c.is_empty() && s.preview_piece() == Some(p(2)));
}

#[test]
fn executor_outcomes_map_to_what_the_session_must_hear() {
    use cac_core::{Outcome as Job};
    let done: Job<Report> = Job::Done(Report::default());
    assert_eq!(ShowOutcome::from_job(&done), ShowOutcome::Applied);
    assert_eq!(ShowOutcome::from_job(&Job::TimedOut), ShowOutcome::Uncertain);
    assert_eq!(ShowOutcome::from_job(&Job::Cancelled), ShowOutcome::Uncertain); // cancel_all: it may have been running
    let mut r = Report::default();
    r.cancelled = true;
    assert_eq!(ShowOutcome::from_job(&Job::Done(r)), ShowOutcome::Cancelled); // only the engine says Cancelled
}
