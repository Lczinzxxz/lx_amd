//! The mouse on the title's menus and its map. The input side ([`crate::modules::gameinput`]) shows the
//! pointer and says where it is; the title's own menu and map code, hooked by the program, takes it
//! from here: the row under it is selected, a drag moves the map and the wheel zooms about it.
//!
//! The idea and the map's gestures are from VODKA's `menumouse.rs`, itself from Darner
//! (GPL-3.0-or-later).

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use pengvin_probe::Mutex;

/// A drag starts past this many pixels (squared): less is a click.
const DRAG_FROM: i32 = 16;
/// The pointer must move this far (squared pixels) on a map a pad opened before it takes the map's cursor.
const TAKES_MAP_FROM: i32 = 4;
/// How long a click on the map is held for the title.
const CLICK: Duration = Duration::from_millis(80);

/// A key pressed for a click: held so long, then let go so long before the next.
const KEY_DOWN: Duration = Duration::from_millis(60);
const KEY_UP: Duration = Duration::from_millis(60);
/// A menu that has not looked under the pointer in this time does not.
const CHOOSES: Duration = Duration::from_millis(60);
/// A click on a row lasts this long for the title.
const ROW_CLICK: Duration = Duration::from_millis(50);
/// A click asks for no more presses than this.
const KEYS: u8 = 16;

const LEFT: u8 = 1;
const MIDDLE: u8 = 1 << 2;

/// Set by the program once its hooks are in: without them the mouse moves the menus as before.
static MENU_HOOKED: AtomicBool = AtomicBool::new(false);
static MAP_HOOKED: AtomicBool = AtomicBool::new(false);
/// The pointer is shown over a menu or the map now.
static SHOWN: AtomicBool = AtomicBool::new(false);
static X: AtomicU32 = AtomicU32::new(0x3f00_0000);
static Y: AtomicU32 = AtomicU32::new(0x3f00_0000);
/// The menu has rows, and the pointer is on none of them.
static BESIDE: AtomicBool = AtomicBool::new(false);
/// The row chosen now takes a key, not the button; and whether the button is down on it.
static ROW_KEY: AtomicU8 = AtomicU8::new(0);
static ROW_DOWN: AtomicBool = AtomicBool::new(false);
static MOVED: AtomicU64 = AtomicU64::new(0);
static TAKEN: AtomicU64 = AtomicU64::new(0);
static LEADS_MAP: AtomicBool = AtomicBool::new(false);
static WHEEL: AtomicI32 = AtomicI32::new(0);
static DRAG: Mutex<Option<Drag>> = Mutex::new(None);
/// The pointer is on something a click works by itself (a tab, an option's arrow), not on a row to choose.
static ON_CONTROL: AtomicBool = AtomicBool::new(false);
static ON_LIST: AtomicBool = AtomicBool::new(false);
static PRESS: Mutex<Press> = Mutex::new(Press::NONE);
static MAP: Mutex<Map> = Mutex::new(Map { last: None, from: None, dragging: false, buttons: 0, click: None });

/// A drag since the map last took one: from and to, over the window (0 to 1 each way), and in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub pixels: (i32, i32),
}

pub fn hooked(menu: bool, map: bool) {
    MENU_HOOKED.store(menu, Ordering::Release);
    MAP_HOOKED.store(map, Ordering::Release);
}

pub(crate) fn takes(map: bool) -> bool {
    if map { MAP_HOOKED.load(Ordering::Acquire) } else { MENU_HOOKED.load(Ordering::Acquire) }
}

pub fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

pub fn position() -> [f32; 2] {
    [f32::from_bits(X.load(Ordering::Relaxed)), f32::from_bits(Y.load(Ordering::Relaxed))]
}

/// The pointer's place if it moved since a menu last asked: a pointer left lying selects nothing.
pub fn moved() -> Option<[f32; 2]> {
    let now = MOVED.load(Ordering::Acquire);
    (TAKEN.swap(now, Ordering::AcqRel) != now).then(position)
}

/// What the menu found under the pointer: a click beside its rows must not choose the row selected before.
pub fn beside(rows: bool) {
    BESIDE.store(rows, Ordering::Release);
}

/// The key a click on the row chosen now stands for, where the menu does not take the button (0: it does).
pub fn row_key(key: u8) {
    ROW_KEY.store(key, Ordering::Release);
}

/// Whether the pointer is on something a click works by itself: that click is not the title's.
pub fn on_control(on: bool) {
    ON_CONTROL.store(on, Ordering::Release);
}

/// The left button went down on such a thing since the last call.
pub fn take_click() -> bool {
    std::mem::take(&mut lock(&PRESS).clicked)
}

/// The left button is still down since it went down on such a thing.
pub fn held() -> bool {
    let press = lock(&PRESS);
    press.held && press.on_control
}

/// Presses the key `key` `times` times for a click: the title's menus take it as from the keyboard.
pub fn press(key: u8, times: u8) {
    let mut press = lock(&PRESS);
    (press.key, press.left, press.since) = (key, times.min(KEYS), None);
}

/// The title has seen the key pressed: it goes up now.
pub fn let_go() {
    lock(&PRESS).left = 0;
}

/// Holds the key `key` down for as long as the left button is, for a click on that key's picture.
pub fn hold(key: u8) {
    let mut press = lock(&PRESS);
    (press.hold, press.since) = (Some(key), None);
}

/// Whether presses are still under way.
pub fn pressing() -> bool {
    lock(&PRESS).left != 0
}

/// The key held now for a click.
pub(crate) fn key_down(now: Instant) -> Option<u8> {
    lock(&PRESS).key_down(now)
}

struct Press {
    held: bool,
    /// Where the button went down: until it is up again the title does not see it.
    on_control: bool,
    clicked: bool,
    /// The button went down on a row then: the title gets it once the row under the pointer is chosen.
    row: Option<Instant>,
    /// Until then the title has the button at least, however short the click was.
    until: Option<Instant>,
    key: u8,
    left: u8,
    since: Option<Instant>,
    /// Held while the button is.
    hold: Option<u8>,
}

impl Press {
    const NONE: Self =
        Self { held: false, on_control: false, clicked: false, row: None, until: None, key: 0, left: 0, since: None, hold: None };

    /// The buttons left for the title. The wheel or a key may have moved its choice off the row under the pointer:
    /// `choose` has the menu look there again, and `chosen` says it did.
    fn step(&mut self, buttons: u8, on_control: bool, now: Instant, choose: impl FnOnce(), chosen: impl Fn() -> bool) -> u8 {
        let down = buttons & LEFT != 0;
        if down && !self.held {
            self.on_control = on_control;
            self.clicked |= on_control;
            if !on_control {
                self.row = Some(now);
                choose();
            }
        }
        self.held = down;
        if self.row.is_some_and(|since| chosen() || now.duration_since(since) >= CHOOSES) {
            (self.row, self.until) = (None, Some(now + ROW_CLICK));
        }
        let left = self.row.is_none() && !self.on_control && down || self.until.is_some_and(|until| now < until);
        buttons & !LEFT | if left { LEFT } else { 0 }
    }

    fn key_down(&mut self, now: Instant) -> Option<u8> {
        if let Some(key) = self.hold {
            let gone = now.duration_since(*self.since.get_or_insert(now));
            if self.held || gone < KEY_DOWN {
                return Some(key);
            }
            (self.hold, self.since) = (None, None);
        }
        if self.left == 0 {
            return None;
        }
        let gone = now.duration_since(*self.since.get_or_insert(now));
        if gone >= KEY_DOWN + KEY_UP {
            self.left -= 1;
            self.since = Some(now);
            return (self.left != 0).then_some(self.key);
        }
        (gone < KEY_DOWN).then_some(self.key)
    }
}

/// Whether the map's cursor follows the pointer.
pub fn leads_map() -> bool {
    shown() && !on_list() && LEADS_MAP.load(Ordering::Acquire)
}

pub fn take_drag() -> Option<Drag> {
    lock(&DRAG).take()
}

/// Wheel steps on the map since the last call; up is in.
pub fn take_wheel() -> i32 {
    if on_list() { 0 } else { WHEEL.swap(0, Ordering::AcqRel) }
}

/// Wheel steps over the map's list since the last call.
pub fn take_list_wheel() -> i32 {
    WHEEL.swap(0, Ordering::AcqRel)
}

/// Whether the pointer is on a row of the map's list: the map is then left as the list has it.
pub fn on_map_list(on: bool) {
    ON_LIST.store(on, Ordering::Release);
}

pub fn on_list() -> bool {
    ON_LIST.load(Ordering::Acquire)
}

fn lock<T>(what: &'static Mutex<T>) -> pengvin_probe::MutexGuard<'static, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

struct Map {
    last: Option<(i32, i32)>,
    from: Option<(i32, i32)>,
    dragging: bool,
    buttons: u8,
    click: Option<(u8, Instant)>,
}

impl Map {
    const NONE: Self = Self { last: None, from: None, dragging: false, buttons: 0, click: None };

    /// One look at the pointer on the map: the buttons the title gets (a click when a button comes up
    /// with no drag, never the press that starts one) and the pixels dragged since the last look.
    fn step(&mut self, at: (i32, i32), buttons: u8, now: Instant) -> (u8, Option<(i32, i32)>) {
        let ours = LEFT | MIDDLE;
        let pressed = buttons & !self.buttons & ours;
        let released = self.buttons & !buttons & ours;
        let mut dragged = None;
        if pressed != 0 && self.from.is_none() {
            self.from = Some(at);
            self.dragging = false;
        }
        if let Some(from) = self.from {
            let far = (at.0 - from.0, at.1 - from.1);
            if !self.dragging && far.0 * far.0 + far.1 * far.1 >= DRAG_FROM {
                self.dragging = true;
            }
            if self.dragging && far != (0, 0) {
                dragged = Some(far);
                self.from = Some(at);
            }
        }
        if released != 0 && buttons & ours == 0 {
            if self.from.take().is_some() && !self.dragging {
                self.click = Some((released, now));
            }
            self.dragging = false;
        }
        self.buttons = buttons;
        if self.click.is_some_and(|(_, since)| now.duration_since(since) >= CLICK) {
            self.click = None;
        }
        let click = self.click.map_or(0, |(button, _)| button);
        (buttons & !ours | click, dragged)
    }
}

/// The pointer over a `size` window, on the map or a menu: called at each look of the input side while
/// the pointer is shown. Answers the buttons and the wheel left for the title's bindings.
pub(crate) fn look(map: bool, at: (i32, i32), size: (i32, i32), buttons: u8, wheel: i32, now: Instant) -> (u8, i32) {
    let place = |at: (i32, i32)| {
        [(at.0 as f32 / size.0.max(1) as f32).clamp(0.0, 1.0), (at.1 as f32 / size.1.max(1) as f32).clamp(0.0, 1.0)]
    };
    let [x, y] = place(at);
    if !SHOWN.swap(true, Ordering::AcqRel) {
        // Where it lies when the menu opens selects nothing: the title's own choice stays.
        X.store(x.to_bits(), Ordering::Relaxed);
        Y.store(y.to_bits(), Ordering::Relaxed);
        BESIDE.store(false, Ordering::Release);
    }
    if position() != [x, y] {
        X.store(x.to_bits(), Ordering::Relaxed);
        Y.store(y.to_bits(), Ordering::Relaxed);
        MOVED.fetch_add(1, Ordering::AcqRel);
    }
    // On the map a click acts where the pointer is.
    let look_again = || {
        if !map {
            MOVED.fetch_add(1, Ordering::AcqRel);
        }
    };
    let looked = || map || MOVED.load(Ordering::Acquire) == TAKEN.load(Ordering::Acquire);
    let buttons = lock(&PRESS).step(buttons, ON_CONTROL.load(Ordering::Acquire), now, look_again, looked);
    let mut state = lock(&MAP);
    if !map {
        *state = Map::NONE;
        LEADS_MAP.store(false, Ordering::Release);
        let mut buttons = if BESIDE.load(Ordering::Acquire) { buttons & !LEFT } else { buttons };
        let key = ROW_KEY.load(Ordering::Acquire);
        let down = key != 0 && buttons & LEFT != 0;
        if down {
            buttons &= !LEFT;
        }
        if down && !ROW_DOWN.swap(down, Ordering::AcqRel) {
            hold(key);
        } else if !down {
            ROW_DOWN.store(false, Ordering::Release);
        }
        return (buttons, wheel);
    }
    let last = *state.last.get_or_insert(at);
    let far = (at.0 - last.0, at.1 - last.1);
    if far.0 * far.0 + far.1 * far.1 >= TAKES_MAP_FROM || buttons != 0 || wheel != 0 {
        state.last = Some(at);
        LEADS_MAP.store(true, Ordering::Release);
    }
    let (left, dragged) = state.step(at, buttons, now);
    if let Some((dx, dy)) = dragged {
        let from = place((at.0 - dx, at.1 - dy));
        let mut drag = lock(&DRAG);
        match drag.as_mut() {
            Some(drag) => {
                drag.to = [x, y];
                drag.pixels = (drag.pixels.0 + dx, drag.pixels.1 + dy);
            }
            None => *drag = Some(Drag { from, to: [x, y], pixels: (dx, dy) }),
        }
    }
    WHEEL.fetch_add(wheel, Ordering::AcqRel);
    (left, 0)
}

/// The pointer is no longer shown over a menu: play goes on, a pad took over, or the focus is lost.
pub(crate) fn gone() {
    if SHOWN.swap(false, Ordering::AcqRel) {
        *lock(&MAP) = Map::NONE;
        *lock(&DRAG) = None;
        *lock(&PRESS) = Press::NONE;
        ON_CONTROL.store(false, Ordering::Release);
        ON_LIST.store(false, Ordering::Release);
        WHEEL.store(0, Ordering::Release);
        LEADS_MAP.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_goes_through_at_the_release_and_a_drag_never_clicks() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut map = Map::NONE;
        assert_eq!(map.step((10, 10), LEFT, at(0)), (0, None), "the press alone does nothing");
        assert_eq!(map.step((11, 10), LEFT, at(8)), (0, None));
        assert_eq!(map.step((11, 10), 0, at(16)), (LEFT, None));
        assert_eq!(map.step((11, 10), 0, at(60)), (LEFT, None));
        assert_eq!(map.step((11, 10), 0, at(120)), (0, None));

        assert_eq!(map.step((10, 10), LEFT, at(200)), (0, None));
        assert_eq!(map.step((30, 10), LEFT, at(208)), (0, Some((20, 0))), "the whole way since the press");
        assert_eq!(map.step((31, 14), LEFT, at(216)), (0, Some((1, 4))));
        assert_eq!(map.step((31, 14), 0, at(224)), (0, None));
        assert_eq!(map.step((31, 14), 1 << 1, at(300)), (1 << 1, None), "the right button is the title's");
    }

    #[test]
    fn a_click_on_a_control_is_not_the_titles_and_its_keys_come_one_by_one() {
        let mut press = Press::NONE;
        let start = Instant::now();
        let mut step = |press: &mut Press, buttons, on_control| press.step(buttons, on_control, start, || (), || true);
        assert_eq!(step(&mut press, LEFT, true), 0);
        assert!(std::mem::take(&mut press.clicked));
        assert_eq!(step(&mut press, LEFT, false), 0, "moved off with the button held");
        assert!(!press.clicked);
        assert_eq!(step(&mut press, 0, false), 0);
        assert_eq!(step(&mut press, LEFT, false), LEFT);
        assert_eq!(step(&mut press, LEFT, true), LEFT, "the button went down on a row");
        assert!(!press.clicked);

        (press.key, press.left) = (0x27, 2);
        let seen: Vec<bool> = (0..32).map(|i| press.key_down(start + Duration::from_millis(8 * i)).is_some()).collect();
        assert!(seen[0] && !seen[10] && seen[16] && !seen[26] && !seen[31]);
        assert_eq!(seen.windows(2).filter(|w| !w[0] && w[1]).count() + 1, 2);
        assert_eq!(press.left, 0);
    }

    #[test]
    fn a_click_on_a_row_waits_until_the_row_is_chosen_and_is_never_too_short() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let chosen = std::cell::Cell::new(true);
        let mut press = Press::NONE;
        let mut step = |buttons, ms| press.step(buttons, false, at(ms), || chosen.set(false), || chosen.get());
        assert_eq!(step(LEFT, 0), 0, "the highlight may be on another row");
        assert_eq!(step(0, 8), 0, "let go before the menu looked");
        chosen.set(true);
        assert_eq!(step(0, 16), LEFT);
        assert_eq!(step(0, 60), LEFT);
        assert_eq!(step(0, 70), 0);

        assert_eq!(step(LEFT, 100), 0);
        assert_eq!(step(LEFT, 170), LEFT, "a menu that does not look");
        assert_eq!(step(LEFT, 400), LEFT, "held as long as it is held");
        assert_eq!(step(0, 408), 0);
    }
}
