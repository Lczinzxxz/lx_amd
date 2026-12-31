//! The boot screen's Saves picker: a playthrough, then one of its story saves to start the title from. It is drawn
//! over the title's own picture, and has the keyboard and the pads for as long as it is open.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

const ENTER: u8 = 0x0d;
const ESC: u8 = 0x1b;
const PAGE_UP: u8 = 0x21;
const PAGE_DOWN: u8 = 0x22;
const LEFT: u8 = 0x25;
const UP: u8 = 0x26;
const RIGHT: u8 = 0x27;
const DOWN: u8 = 0x28;
/// The rows Page Up and Page Down move by.
const PAGE: usize = 5;
/// How long a pad's direction is held before it repeats, and how often it does.
const REPEAT_AFTER: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(90);

pub struct Save {
    pub playthrough: usize,
    /// What the pick answers with.
    pub key: String,
    pub title: String,
    pub detail: String,
}

/// The panel's own text, in the language the player reads.
pub struct Labels {
    pub heading: String,
    pub caption: String,
    pub playthrough: String,
    /// In place of the saves of a playthrough that has none.
    pub empty: String,
    /// What the keyboard's keys do, and a pad's buttons.
    pub keys: String,
    pub buttons: String,
}

pub struct Listing {
    pub labels: Arc<Labels>,
    pub playthroughs: Vec<String>,
    /// The playthrough it opens on.
    pub active: usize,
    pub saves: Vec<Save>,
}

/// The pads' buttons and left sticks together, as the picker reads them.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Pad {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub previous: bool,
    pub next: bool,
    pub accept: bool,
    pub cancel: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Up,
    Down,
    Left,
    Right,
}

struct Picker {
    listing: Listing,
    playthrough: usize,
    selected: usize,
    /// The first row in view while the mouse picks: the list stays still under it.
    first: Option<usize>,
    /// The last input came from a pad: the hints show its buttons, else the keyboard's keys.
    by_pad: bool,
    answer: mpsc::Sender<Option<(usize, String)>>,
}

#[derive(Default)]
struct Pads {
    was: Pad,
    /// The direction held, when it began and when it last moved the highlight.
    held: Option<(Step, Instant, Instant)>,
    /// A pad's buttons were down as the picker opened or closed: none counts until all are let go.
    settling: bool,
}

static OPEN: AtomicBool = AtomicBool::new(false);
/// The pads are the picker's: gameplay's input asks without taking a lock.
static HAS_PADS: AtomicBool = AtomicBool::new(false);
/// The mouse is the picker's: as with the pads, until its buttons are let go.
static HAS_MOUSE: AtomicBool = AtomicBool::new(false);
static MOUSE: Mutex<Mouse> = Mutex::new(Mouse { held: 0, at: None });
static PLACES: Mutex<Places> = Mutex::new(Places { rows: [0.0; 4], row: 0.0, first: 0, shown: 0, turns: [[0.0; 4]; 2] });
static PICKER: Mutex<Option<Picker>> = Mutex::new(None);
static PADS: Mutex<Option<Pads>> = Mutex::new(None);

struct Mouse {
    /// The buttons down at the last look: one down as the picker opened is no click.
    held: u8,
    at: Option<[f32; 2]>,
}

/// Where the picker was drawn, over the window (0 to 1 each way): left, top, right and bottom.
#[derive(Clone, Copy, Default)]
pub struct Places {
    /// The list, the height of one of its rows, and the first of the rows in view.
    pub rows: [f32; 4],
    pub row: f32,
    pub first: usize,
    pub shown: usize,
    /// The arrows to the playthrough before and after.
    pub turns: [[f32; 4]; 2],
}

fn inside([left, top, right, bottom]: [f32; 4], [x, y]: [f32; 2]) -> bool {
    (left..right).contains(&x) && (top..bottom).contains(&y)
}

fn mouse_state() -> MutexGuard<'static, Mouse> {
    MOUSE.lock().unwrap_or_else(|e| e.into_inner())
}

fn places() -> MutexGuard<'static, Places> {
    PLACES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The drawing says where it put what the mouse can click.
pub fn drawn(at: Places) {
    *places() = at;
}

fn picker() -> MutexGuard<'static, Option<Picker>> {
    PICKER.lock().unwrap_or_else(|e| e.into_inner())
}

fn pads() -> MutexGuard<'static, Option<Pads>> {
    PADS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Shows the picker and waits for its answer: the playthrough's index and the save's key, or `None` when it was
/// dismissed or one is open already.
pub fn ask(listing: Listing) -> Option<(usize, String)> {
    let (answer, answered) = mpsc::channel();
    {
        let mut open = picker();
        if open.is_some() {
            return None;
        }
        let playthrough = listing.active.min(listing.playthroughs.len().saturating_sub(1));
        *open = Some(Picker { listing, playthrough, selected: 0, first: None, by_pad: false, answer });
        *pads() = Some(Pads { settling: true, ..Pads::default() });
        *mouse_state() = Mouse { held: u8::MAX, at: None };
        *places() = Places::default();
        HAS_MOUSE.store(true, Ordering::Release);
        HAS_PADS.store(true, Ordering::Release);
        OPEN.store(true, Ordering::Release);
    }
    answered.recv().ok().flatten()
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// Closes the picker unanswered: the screen it is over went away.
pub fn dismiss() {
    if is_open() {
        close(&mut picker(), None);
    }
}

impl Picker {
    fn rows(&self) -> impl Iterator<Item = &Save> {
        self.listing.saves.iter().filter(|save| save.playthrough == self.playthrough)
    }

    fn step(&mut self, step: Step, by: usize) {
        self.first = None;
        let rows = self.rows().count();
        match step {
            Step::Up => self.selected = self.selected.saturating_sub(by),
            Step::Down => self.selected = (self.selected + by).min(rows.saturating_sub(1)),
            Step::Left if self.playthrough > 0 => {
                self.playthrough -= 1;
                self.selected = 0;
            }
            Step::Right if self.playthrough + 1 < self.listing.playthroughs.len() => {
                self.playthrough += 1;
                self.selected = 0;
            }
            Step::Left | Step::Right => {}
        }
    }

    fn picked(&self) -> Option<(usize, String)> {
        self.rows().nth(self.selected).map(|save| (self.playthrough, save.key.clone()))
    }

}

fn close(open: &mut Option<Picker>, answer: Option<(usize, String)>) {
    let Some(picker) = open.take() else { return };
    OPEN.store(false, Ordering::Release);
    if let Some(pads) = pads().as_mut() {
        pads.settling = true;
    }
    let _ = picker.answer.send(answer);
}

/// A fresh press of `vk` while the picker is open. True when it closed the picker: the keys still held are not the
/// title's.
pub fn press(vk: u8) -> bool {
    let mut open = picker();
    let Some(picker) = open.as_mut() else { return false };
    picker.by_pad = false;
    match vk {
        UP => picker.step(Step::Up, 1),
        DOWN => picker.step(Step::Down, 1),
        PAGE_UP => picker.step(Step::Up, PAGE),
        PAGE_DOWN => picker.step(Step::Down, PAGE),
        LEFT => picker.step(Step::Left, 1),
        RIGHT => picker.step(Step::Right, 1),
        ENTER => {
            if let Some(answer) = picker.picked() {
                close(&mut open, Some(answer));
                return true;
            }
        }
        ESC => {
            close(&mut open, None);
            return true;
        }
        _ => {}
    }
    false
}

/// Whether the mouse is the picker's and not the title's: while it is open, and after it until its buttons are let go.
pub fn has_mouse() -> bool {
    HAS_MOUSE.load(Ordering::Acquire)
}

/// The mouse at `at` over the window (0 to 1 each way), with its buttons (left 1, right 2) and the wheel's steps
/// since the last look (up is more than 0), while the picker has it.
pub fn mouse(at: [f32; 2], buttons: u8, wheel: i32) {
    const LEFT_BUTTON: u8 = 1;
    const RIGHT_BUTTON: u8 = 2;
    let (pressed, moved) = {
        let mut mouse = mouse_state();
        let before = mouse.at.replace(at);
        (buttons & !std::mem::replace(&mut mouse.held, buttons), before.is_some_and(|before| before != at))
    };
    let mut open = picker();
    let Some(picker) = open.as_mut() else {
        if buttons == 0 {
            HAS_MOUSE.store(false, Ordering::Release);
        }
        return;
    };
    if pressed == 0 && !moved && wheel == 0 {
        return;
    }
    picker.by_pad = false;
    let places = *places();
    let rows = picker.rows().count();
    let mut first = places.first.min(rows.saturating_sub(places.shown));
    if wheel != 0 {
        let steps = wheel.unsigned_abs() as usize;
        first = if wheel > 0 { first.saturating_sub(steps) } else { (first + steps).min(rows.saturating_sub(places.shown)) };
        picker.first = Some(first);
        picker.selected = picker.selected.clamp(first, (first + places.shown).min(rows).saturating_sub(1).max(first));
    }
    let row = (places.row > 0.0 && inside(places.rows, at))
        .then(|| first + ((at[1] - places.rows[1]) / places.row) as usize)
        .filter(|&row| row < rows.min(first + places.shown));
    if let Some(row) = row {
        (picker.selected, picker.first) = (row, Some(first));
    }
    if pressed & RIGHT_BUTTON != 0 {
        close(&mut open, None);
    } else if pressed & LEFT_BUTTON != 0 {
        if inside(places.turns[0], at) {
            picker.step(Step::Left, 1);
        } else if inside(places.turns[1], at) {
            picker.step(Step::Right, 1);
        } else if row.is_some() && let Some(answer) = picker.picked() {
            close(&mut open, Some(answer));
        }
    }
}

/// Whether the pads are the picker's and not the title's: while it is open, and after it until every button that
/// was down is let go.
pub fn has_pads() -> bool {
    HAS_PADS.load(Ordering::Acquire)
}

/// The pads as they are at `now`, while the picker has them.
pub fn pad(now: Instant, pad: Pad) {
    let mut state = pads();
    let Some(pads) = state.as_mut() else { return };
    let was = std::mem::replace(&mut pads.was, pad);
    if pads.settling {
        pads.settling = pad != Pad::default();
        pads.held = None;
        if !pads.settling && !is_open() {
            *state = None;
            HAS_PADS.store(false, Ordering::Release);
        }
        return;
    }
    let held = [(pad.up, Step::Up), (pad.down, Step::Down), (pad.left, Step::Left), (pad.right, Step::Right)]
        .into_iter()
        .find_map(|(down, step)| down.then_some(step));
    let moved = match (held, pads.held) {
        (Some(step), Some((before, since, last))) if step == before => {
            let due = now.duration_since(since) >= REPEAT_AFTER && now.duration_since(last) >= REPEAT_EVERY;
            if due {
                pads.held = Some((step, since, now));
            }
            // Only the highlight repeats: a playthrough is turned to one press at a time.
            due && matches!(step, Step::Up | Step::Down)
        }
        (Some(step), _) => {
            pads.held = Some((step, now, now));
            true
        }
        (None, _) => {
            pads.held = None;
            false
        }
    };
    let pressed = |now: bool, before: bool| now && !before;
    let turn = match (pressed(pad.previous, was.previous), pressed(pad.next, was.next)) {
        (true, false) => Some(Step::Left),
        (false, true) => Some(Step::Right),
        _ => None,
    };
    let (accept, cancel) = (pressed(pad.accept, was.accept), pressed(pad.cancel, was.cancel));
    let step = held.filter(|_| moved).or(turn);
    if step.is_none() && !accept && !cancel {
        return;
    }
    drop(state);
    let mut open = picker();
    let Some(picker) = open.as_mut() else { return };
    picker.by_pad = true;
    if let Some(step) = step {
        picker.step(step, 1);
    }
    if cancel {
        close(&mut open, None);
    } else if accept && let Some(answer) = picker.picked() {
        close(&mut open, Some(answer));
    }
}

/// What the picker shows.
pub struct View {
    pub labels: Arc<Labels>,
    pub playthrough: String,
    /// Whether there is a playthrough before and after the one shown.
    pub turns: [bool; 2],
    /// Every save of the playthrough shown: its title and its detail.
    pub rows: Vec<(String, String)>,
    pub selected: usize,
    /// The first row in view, where the mouse has set it.
    pub first: Option<usize>,
    pub by_pad: bool,
}

pub fn view() -> Option<View> {
    if !is_open() {
        return None;
    }
    let open = picker();
    let picker = open.as_ref()?;
    Some(View {
        labels: picker.listing.labels.clone(),
        playthrough: picker.listing.playthroughs.get(picker.playthrough).cloned().unwrap_or_default(),
        turns: [picker.playthrough > 0, picker.playthrough + 1 < picker.listing.playthroughs.len()],
        rows: picker.rows().map(|save| (save.title.clone(), save.detail.clone())).collect(),
        selected: picker.selected,
        first: picker.first,
        by_pad: picker.by_pad,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mouse_picks_the_row_under_it_and_its_wheel_moves_the_list() {
        let labels = Labels {
            heading: String::new(),
            caption: String::new(),
            playthrough: String::new(),
            empty: String::new(),
            keys: String::new(),
            buttons: String::new(),
        };
        let saves = (0..12).map(|n| Save {
            playthrough: usize::from(n >= 10),
            key: n.to_string(),
            title: String::new(),
            detail: String::new(),
        });
        let listing = Listing {
            labels: Arc::new(labels),
            playthroughs: vec!["a".into(), "b".into()],
            active: 0,
            saves: saves.collect(),
        };
        let asked = std::thread::spawn(move || ask(listing));
        while !is_open() {
            std::thread::yield_now();
        }
        let turns = [[0.0, 0.0, 0.1, 0.1], [0.9, 0.0, 1.0, 0.1]];
        let draw = |first| drawn(Places { rows: [0.2, 0.2, 0.8, 0.9], row: 0.1, first, shown: 7, turns });
        draw(0);
        mouse([0.5, 0.45], 1, 0);
        assert!(is_open(), "a button down as it opened is no click");
        mouse([0.5, 0.35], 0, 0);
        assert_eq!(view().unwrap().selected, 1);
        mouse([0.5, 0.35], 0, -2);
        let now = view().unwrap();
        assert_eq!((now.first, now.selected), (Some(2), 3), "the row under the pointer");
        draw(2);
        mouse([0.5, 0.35], 0, -9);
        assert_eq!(view().unwrap().first, Some(3), "no further than the last row");
        mouse([0.95, 0.05], 1, 0);
        assert_eq!(view().unwrap().playthrough, "b");
        mouse([0.95, 0.05], 0, 0);
        draw(0);
        mouse([0.5, 0.55], 1, 0);
        assert!(is_open(), "no save there");
        mouse([0.5, 0.35], 0, 0);
        mouse([0.5, 0.35], 1, 0);
        assert_eq!(asked.join().unwrap(), Some((1, "11".to_owned())));
        assert!(has_mouse(), "the button is still down");
        mouse([0.5, 0.35], 0, 0);
        assert!(!has_mouse());
    }
}
