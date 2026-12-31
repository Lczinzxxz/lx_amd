//! Input logic both host front ends share: the Win32 hooks and the PengVIn input bridge read different sources but
//! decide the same things (cancel injection window, hidden-press bookkeeping, wheel-mouse sampling, wheel units).

use crate::{Drain, BTN_LEFT, BTN_RIGHT};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

/// Do-not-disturb's phone cancel: until the deadline the game reads its cancel input as held.
pub struct CancelWindow(AtomicU64);

impl CancelWindow {
    pub const fn new() -> CancelWindow {
        CancelWindow(AtomicU64::new(0))
    }
    /// Holds the cancel for `ms` from `now`.
    pub fn hold(&self, now: u64, ms: u64) {
        self.0.store(now.saturating_add(ms), Relaxed);
    }
    pub fn active(&self, now: u64) -> bool {
        now < self.0.load(Relaxed)
    }
}

/// Mouse buttons (bit 1 left, 2 right, 4 middle, 8 X) whose press was hidden from the game: the release is hidden
/// too, so a click that closes the studio never reaches the title.
pub struct HiddenButtons(AtomicU32);

impl HiddenButtons {
    pub const fn new() -> HiddenButtons {
        HiddenButtons(AtomicU32::new(0))
    }
    pub fn hide(&self, bits: u32) {
        if bits != 0 {
            self.0.fetch_or(bits, AcqRel);
        }
    }
    /// Clears `bits`; true when any of them had a hidden press, so this release is hidden as well.
    pub fn release(&self, bits: u32) -> bool {
        bits != 0 && self.0.fetch_and(!bits, AcqRel) & bits != 0
    }
    /// For a front end that polls the held-button mask (`prev` to `cur`): presses made while `capturing` are hidden,
    /// every release clears its bit. True when this sample carries the release of a hidden press outside capture.
    pub fn track(&self, prev: u32, cur: u32, capturing: bool) -> bool {
        let released = self.release(prev & !cur);
        if capturing {
            self.hide(cur & !prev);
        }
        released && !capturing
    }
}

/// Relative deltas, rising click edges and wheel notches for the animation wheel from an optional host pointer, the
/// polled button mask and wheel, with the sink's raw drain as the fallback for each. A front end without host
/// pointer data passes `None`, `0`, `0` and gets the drain's own values.
pub fn wheel_mouse_sample(
    prev_pos: &mut Option<(f32, f32)>,
    prev_buttons: &mut u8,
    pos: Option<(f32, f32)>,
    cur_buttons: u8,
    host_wheel: i32,
    raw: &Drain,
) -> (i32, i32, bool, bool, i32) {
    let (dx, dy) = if let Some((px, py)) = pos {
        let delta = match *prev_pos {
            Some((ox, oy)) => ((px - ox).round() as i32, (py - oy).round() as i32),
            None => (0, 0),
        };
        *prev_pos = Some((px, py));
        if delta != (0, 0) {
            delta
        } else {
            (raw.dx, raw.dy)
        }
    } else {
        (raw.dx, raw.dy)
    };
    let pressed = cur_buttons & !*prev_buttons;
    *prev_buttons = cur_buttons;
    let lmb = (pressed & 1 != 0) || (raw.down & BTN_LEFT != 0);
    let rmb = (pressed & 2 != 0) || (raw.down & BTN_RIGHT != 0);
    let wheel = if host_wheel != 0 { host_wheel } else { raw.wheel };
    (dx, dy, lmb, rmb, wheel)
}

/// The menu scrolls in notches, down positive. A host wheel is whole notches, up positive.
pub fn menu_wheel_from_notches(notches: i32) -> f32 {
    -(notches as f32)
}

/// A raw wheel delta (120 per notch, a turn away from the user positive) as menu notches (owner 2026-12-10: the
/// list scrolled the wrong way without the sign flip).
pub fn menu_wheel_from_raw(delta: i32) -> f32 {
    -(delta as f32) / 120.0
}

/// How often a hidden native cursor is asked back while the studio is open (Windows).
pub const CURSOR_NUDGE_MS: u64 = 100;

/// Rate limit for asking the game window's thread to show the native cursor again (Windows: a posted
/// `WM_SETCURSOR`). Owner 12-19: the native Windows cursor must show while Villain Wear is open; something in the
/// launchers or the title hides it again after the studio opens, and the title's raw input never sends the window a
/// `WM_SETCURSOR` of its own, so the once-per-open fix in that handler never ran.
pub struct CursorNudge {
    last: AtomicU64,
    posted: AtomicU32,
}

impl CursorNudge {
    pub const fn new() -> Self {
        Self { last: AtomicU64::new(u64::MAX), posted: AtomicU32::new(0) }
    }

    /// Whether to ask now: the cursor is hidden and no ask went out in the last [`CURSOR_NUDGE_MS`].
    pub fn due(&self, now: u64, showing: bool) -> bool {
        if showing {
            return false;
        }
        let last = self.last.load(Relaxed);
        if last != u64::MAX && now.saturating_sub(last) < CURSOR_NUDGE_MS {
            return false;
        }
        self.last.store(now, Relaxed);
        self.posted.fetch_add(1, Relaxed);
        true
    }

    /// Asks made since the last [`CursorNudge::reset`].
    pub fn posted(&self) -> u32 {
        self.posted.load(Relaxed)
    }

    /// A new studio opening starts with no ask made.
    pub fn reset(&self) {
        self.last.store(u64::MAX, Relaxed);
        self.posted.store(0, Relaxed);
    }
}

impl Default for CursorNudge {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether the OS cursor moves freely while the studio is open, or something holds it (a clip, a launcher that puts it
/// back every frame). A free cursor travels on for as long as the mouse moves one way; a held one never gets further
/// than about one frame's movement. How many pixels a mouse count is worth does not matter: that is the player's mouse
/// speed, often well under one.
#[derive(Clone, Copy, Debug, Default)]
pub struct CursorEvidence {
    /// Signed sums: mouse counts, and the cursor's own movement in pixels.
    counts: (i32, i32),
    travel: (i32, i32),
    /// Unsigned sums of the same.
    counts_abs: i32,
    moved_abs: i32,
    /// The largest mouse movement of one frame, and the frames with any.
    peak: i32,
    frames: i32,
    last: Option<(i32, i32)>,
    decayed_ms: u64,
}

impl CursorEvidence {
    /// One frame: the mouse counts since the last one, and the cursor's place in a client area of `size`. `Some(free)`
    /// when the evidence decides, `None` when it says nothing new.
    pub fn step(&mut self, now: u64, counts: (i32, i32), at: (i32, i32), size: (i32, i32)) -> Option<bool> {
        let (dx, dy) = self.last.map_or((0, 0), |l| (at.0 - l.0, at.1 - l.1));
        self.last = Some(at);
        // at the edge a free cursor stops as well
        if at.0 <= 1 || at.1 <= 1 || at.0 >= size.0 - 2 || at.1 >= size.1 - 2 {
            *self = CursorEvidence { last: self.last, decayed_ms: now, ..Default::default() };
            return None;
        }
        // fades a few times a second, so a change while the studio is open shows
        if now.saturating_sub(self.decayed_ms) >= 250 {
            self.decayed_ms = now;
            for v in [&mut self.counts.0, &mut self.counts.1, &mut self.travel.0, &mut self.travel.1, &mut self.counts_abs, &mut self.moved_abs, &mut self.peak, &mut self.frames] {
                *v /= 2;
            }
        }
        let size_of = |v: (i32, i32)| v.0.saturating_abs().saturating_add(v.1.saturating_abs());
        let add = |a: &mut (i32, i32), b: (i32, i32)| *a = (a.0.saturating_add(b.0), a.1.saturating_add(b.1));
        add(&mut self.counts, counts);
        add(&mut self.travel, (dx, dy));
        self.counts_abs = self.counts_abs.saturating_add(size_of(counts));
        self.moved_abs = self.moved_abs.saturating_add(size_of((dx, dy)));
        self.peak = self.peak.max(size_of(counts));
        self.frames += i32::from(counts != (0, 0));
        let travel = size_of(self.travel);
        if travel >= 24 && travel > self.peak.saturating_mul(2) {
            return Some(true);
        }
        let still = self.moved_abs <= 2 && self.counts_abs >= 128 && self.frames >= 4;
        let put_back = travel <= self.peak && self.frames >= 4 && size_of(self.counts) >= self.peak.saturating_mul(8).max(16);
        (still || put_back).then_some(false)
    }
}

/// How long the native cursor must stay hidden before the studio draws its own pointer, and stay shown before that
/// pointer goes away again (so a cursor the nudge brings back for a frame or two never makes the two flicker).
pub const OWN_POINTER_AFTER_MS: u64 = 250;

/// Fallback when the native cursor stays hidden while the studio is open (Windows; tester staxx on 0.2.2-beta.1: the
/// [`CursorNudge`] did not bring it back): the studio draws its own pointer until the native one shows again. Kept
/// across openings: a launcher that hid the cursor once usually hides it again.
pub struct OwnPointer {
    drawn: AtomicBool,
    since: AtomicU64,
    engaged: AtomicU32,
}

impl OwnPointer {
    pub const fn new() -> Self {
        Self { drawn: AtomicBool::new(false), since: AtomicU64::new(u64::MAX), engaged: AtomicU32::new(0) }
    }

    /// Whether to draw our pointer this frame, given whether the native cursor shows.
    pub fn update(&self, now: u64, showing: bool) -> bool {
        let drawn = self.drawn.load(Relaxed);
        if drawn != showing {
            // already in the state the native cursor asks for
            self.since.store(u64::MAX, Relaxed);
            return drawn;
        }
        let since = self.since.load(Relaxed);
        if since == u64::MAX {
            self.since.store(now, Relaxed);
            return drawn;
        }
        if now.saturating_sub(since) < OWN_POINTER_AFTER_MS {
            return drawn;
        }
        self.since.store(u64::MAX, Relaxed);
        self.drawn.store(!drawn, Relaxed);
        if !drawn {
            self.engaged.fetch_add(1, Relaxed);
        }
        !drawn
    }

    /// The title's window came back to the front: a change timed before it left starts over.
    pub fn resume(&self) {
        self.since.store(u64::MAX, Relaxed);
    }

    /// Whether our pointer is drawn now (the native cursor stays hidden).
    pub fn drawn(&self) -> bool {
        self.drawn.load(Relaxed)
    }

    /// Times our pointer took over from a hidden native cursor.
    pub fn engaged(&self) -> u32 {
        self.engaged.load(Relaxed)
    }
}

/// Whether the studio draws its own pointer: something holds the native cursor (`free` is false), or it stays hidden
/// (`hidden`, from [`OwnPointer::update`]). A free cursor that nobody can see is not a pointer (staxx 12-23: no pointer
/// at all until alt-tab).
pub fn pointer_drawn(free: bool, hidden: bool) -> bool {
    !free || hidden
}

impl Default for OwnPointer {
    fn default() -> Self {
        Self::new()
    }
}

/// Raises a Win32 thread's cursor display count to >= 0 through `show` (`ShowCursor`: returns the new count) and
/// returns the increments left applied, to take back when the studio closes. A count already above 0 is left as it was.
pub fn raise_cursor_count(mut show: impl FnMut(bool) -> i32) -> i32 {
    let mut bumps = 0;
    for _ in 0..32 {
        let c = show(true);
        if c > 0 && bumps == 0 {
            show(false); // it was showing already: take the probe back
            break;
        }
        bumps += 1;
        if c >= 0 {
            break;
        }
    }
    bumps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_window_holds_until_deadline() {
        let c = CancelWindow::new();
        assert!(!c.active(0));
        c.hold(100, 50);
        assert!(c.active(100) && c.active(149) && !c.active(150));
        c.hold(u64::MAX - 1, 10);
        assert!(c.active(u64::MAX - 2));
    }

    #[test]
    fn hidden_release_follows_hidden_press_once() {
        let h = HiddenButtons::new();
        assert!(!h.release(1));
        h.hide(1 | 4);
        assert!(!h.release(2));
        assert!(h.release(1));
        assert!(!h.release(1));
        assert!(h.release(4));
        h.hide(0);
        assert!(!h.release(0));
    }

    #[test]
    fn wheel_mouse_tracks_relative_deltas_click_edges_and_wheel() {
        let mut pos = None;
        let mut btn = 0u8;
        let empty = Drain::default();
        assert_eq!(wheel_mouse_sample(&mut pos, &mut btn, Some((500.0, 400.0)), 0, 0, &empty), (0, 0, false, false, 0));
        assert_eq!(wheel_mouse_sample(&mut pos, &mut btn, Some((580.0, 340.0)), 1, 1, &empty), (80, -60, true, false, 1));
        assert_eq!(wheel_mouse_sample(&mut pos, &mut btn, Some((580.0, 340.0)), 3, -1, &empty), (0, 0, false, true, -1));
        assert_eq!(wheel_mouse_sample(&mut pos, &mut btn, Some((580.0, 340.0)), 0, 0, &empty), (0, 0, false, false, 0));
    }

    #[test]
    fn wheel_mouse_falls_back_to_raw_sink_when_no_pointer() {
        let mut pos = None;
        let mut btn = 0u8;
        let raw = Drain { dx: 12, dy: -34, down: BTN_LEFT, wheel: 120, ..Drain::default() };
        assert_eq!(wheel_mouse_sample(&mut pos, &mut btn, None, 0, 0, &raw), (12, -34, true, false, 120));
    }

    #[test]
    fn wheel_mouse_without_host_data_is_the_drain() {
        let mut pos = None;
        let mut btn = 0u8;
        let raw = Drain { dx: 3, dy: 4, down: BTN_RIGHT, wheel: -240, ..Drain::default() };
        assert_eq!(wheel_mouse_sample(&mut pos, &mut btn, None, 0, 0, &raw), (3, 4, false, true, -240));
    }

    #[test]
    fn menu_wheel_signs_agree_between_notches_and_raw() {
        assert_eq!(menu_wheel_from_notches(1), -1.0);
        assert_eq!(menu_wheel_from_raw(120), -1.0);
        assert_eq!(menu_wheel_from_raw(-240), 2.0);
    }

    #[test]
    fn a_release_while_capturing_leaves_no_stale_hidden_bit() {
        let h = HiddenButtons::new();
        assert!(!h.track(0, 1, true), "press while open");
        assert!(!h.track(1, 0, true), "released while still open");
        assert!(!h.track(0, 1, false), "an ordinary press after close");
        assert!(!h.track(1, 0, false), "its release reaches the title");
    }

    #[test]
    fn the_release_of_a_press_that_closed_the_studio_is_hidden_once() {
        let h = HiddenButtons::new();
        assert!(!h.track(0, 2, true));
        assert!(h.track(2, 0, false), "released after close: hidden");
        assert!(!h.track(0, 2, false));
        assert!(!h.track(2, 0, false));
    }

    #[test]
    fn cursor_nudge_asks_only_while_hidden_and_at_most_every_100_ms() {
        let n = CursorNudge::new();
        assert!(!n.due(0, true), "a showing cursor needs nothing");
        assert!(n.due(0, false), "the first hidden frame asks at once, even at time 0");
        assert!(!n.due(50, false));
        assert!(!n.due(99, false));
        assert!(n.due(100, false));
        assert_eq!(n.posted(), 2);
        n.reset();
        assert_eq!(n.posted(), 0);
        assert!(n.due(101, false), "a new opening asks at once");
    }

    #[test]
    fn own_pointer_draws_only_after_the_native_cursor_stays_hidden_and_stops_once_it_stays_shown() {
        let p = OwnPointer::new();
        assert!(!p.update(0, true), "a showing cursor needs nothing");
        assert!(!p.update(10, false), "hidden for a moment: not yet");
        assert!(!p.update(259, false));
        assert!(p.update(260, false), "hidden 250 ms: ours is drawn");
        assert_eq!(p.engaged(), 1);
        assert!(p.update(300, true), "shown for a frame: ours stays");
        assert!(p.update(400, false), "hidden again: the shown run starts over");
        assert!(p.update(500, true));
        assert!(p.update(749, true));
        assert!(!p.update(750, true), "shown 250 ms: ours goes away");
        assert!(!p.update(800, false), "a new hidden run starts from zero");
        assert!(p.update(1050, false));
        assert_eq!(p.engaged(), 2);
    }

    #[test]
    fn a_hidden_run_from_before_the_window_left_does_not_count_after_it_returns() {
        let p = OwnPointer::new();
        assert!(!p.update(0, false), "hidden just as the player leaves");
        p.resume();
        assert!(!p.update(60_000, false), "hidden in the first frame back: not yet");
        assert!(p.update(60_250, false));
    }

    #[test]
    fn a_free_but_hidden_cursor_still_gets_a_drawn_pointer() {
        let p = OwnPointer::new();
        assert!(!pointer_drawn(true, p.update(0, false)));
        assert!(pointer_drawn(true, p.update(250, false)), "hidden 250 ms: ours is drawn although the cursor is free");
        assert!(pointer_drawn(true, p.update(300, true)));
        assert!(!pointer_drawn(true, p.update(550, true)), "the native one is back: only that one");
        assert!(pointer_drawn(false, false), "a held cursor always gets ours");
    }

    #[test]
    fn raise_cursor_count_reaches_zero_and_reports_its_bumps() {
        for start in [-5i32, -1, 0, 3] {
            let mut count = start;
            let bumps = raise_cursor_count(|on| {
                count += if on { 1 } else { -1 };
                count
            });
            assert!(count >= 0, "start {start}: still hidden at {count}");
            assert_eq!(count, start.max(0), "start {start}: a hidden count stops at 0, a shown one is left alone");
            assert_eq!(count - bumps, start, "start {start}: the bumps undo exactly what was added");
        }
    }
}

#[cfg(test)]
mod cursor_evidence_tests {
    use super::CursorEvidence;

    const SIZE: (i32, i32) = (2560, 1440);
    const MID: (i32, i32) = (1280, 720);

    /// Moves the mouse `counts` a frame, turning round every 40 frames; `place(frame, x)` is where the cursor is when it
    /// would be `x` pixels from the middle. The last verdict, starting from `free`.
    fn run(free: bool, counts: i32, per_count: f64, place: impl Fn(i32, f64) -> (i32, i32)) -> bool {
        let (mut e, mut x, mut free) = (CursorEvidence::default(), 0.0, free);
        for f in 0..240 {
            let c = if (f / 40) % 2 == 0 { counts } else { -counts };
            x += f64::from(c) * per_count;
            free = e.step(f as u64 * 16, (c, 0), place(f, x), SIZE).unwrap_or(free);
        }
        free
    }

    #[test]
    fn a_free_cursor_is_free_at_any_mouse_speed() {
        for per_count in [2.0, 1.0, 0.5, 0.35, 0.25, 0.15] {
            let free = |_, x: f64| (MID.0 + x as i32, MID.1);
            assert!(run(true, 20, per_count, free), "{per_count} stays free");
            assert!(run(false, 20, per_count, free), "{per_count} becomes free");
        }
    }

    #[test]
    fn a_cursor_still_pinned_when_the_menu_opens_becomes_free() {
        assert!(run(true, 60, 0.35, |f, x| if f < 6 { MID } else { (MID.0 + x as i32, MID.1) }));
    }

    #[test]
    fn a_held_cursor_is_held() {
        assert!(!run(true, 20, 1.0, |_, _| MID), "clipped to a point");
        assert!(!run(true, 20, 1.0, |f, _| (MID.0 + if f % 2 == 0 { 20 } else { 0 }, MID.1)), "put back every other frame");
    }

    #[test]
    fn pushing_against_the_edge_keeps_it_free() {
        assert!(run(true, 40, 1.0, |_, _| (SIZE.0 - 1, 700)));
    }

    #[test]
    fn a_mouse_at_rest_says_nothing() {
        let mut e = CursorEvidence::default();
        assert!((0..100).all(|f| e.step(f * 16, (0, 0), MID, SIZE).is_none()));
    }
}
