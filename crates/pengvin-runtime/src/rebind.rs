//! Reading one key for the pause menu's Keyboard tab. From the moment a row is chosen until the
//! new key is let go again, the title sees no key, no mouse button and no wheel, so the key picked
//! does nothing in the menu. Works with no mods loaded.

use std::sync::atomic::{AtomicU8, Ordering};

use pengvin_probe::Mutex;

/// What the player chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// A virtual key; the mouse's buttons are 0x7c..=0x80 and its wheel 0x81 (up) and 0x82 (down),
    /// as the key bindings name them.
    Key(u8),
    Cancelled,
}

const ESC: u8 = 0x1b;
const WHEEL_UP: u8 = 0x81;
const WHEEL_DOWN: u8 = 0x82;
const FIRST_BUTTON: u8 = 0x7c;

const IDLE: u8 = 0;
/// Waiting for a key.
const ASKING: u8 = 1;
/// The choice is made; what is held goes to nobody until it is let go.
const LETTING_GO: u8 = 2;

static STATE: AtomicU8 = AtomicU8::new(IDLE);
static INNER: Mutex<Inner> = Mutex::new(Inner { keys: Held::All, buttons: Held::All, pads: Held::All, pick: None });

/// What was down when the question was asked (the press that asked it) and does not answer it.
enum Held {
    /// Not looked at yet: everything down at the first look.
    All,
    Some(Vec<u8>),
}

impl Held {
    /// The first of `down` that is a new press. Those let go since count again.
    fn new_press(&mut self, down: &[u8]) -> Option<u8> {
        match self {
            Self::All => {
                *self = Self::Some(down.to_vec());
                None
            }
            Self::Some(held) => {
                held.retain(|key| down.contains(key));
                down.iter().copied().find(|key| !held.contains(key))
            }
        }
    }

    fn free(&self) -> bool {
        matches!(self, Self::Some(held) if held.is_empty())
    }
}

struct Inner {
    keys: Held,
    buttons: Held,
    pads: Held,
    pick: Option<Pick>,
}

impl Inner {
    fn chose(&mut self, pick: Pick) {
        if self.pick.is_none() && STATE.load(Ordering::Acquire) == ASKING {
            self.pick = Some(pick);
            STATE.store(LETTING_GO, Ordering::Release);
        }
    }

    /// Whether everything is let go, so the title may see the keys again.
    fn settle(&self) {
        if STATE.load(Ordering::Acquire) == LETTING_GO && self.keys.free() && self.buttons.free() && self.pads.free() {
            STATE.store(IDLE, Ordering::Release);
        }
    }
}

fn inner() -> pengvin_probe::MutexGuard<'static, Inner> {
    INNER.lock().unwrap_or_else(|e| e.into_inner())
}

/// Asks for a key.
pub fn begin() {
    let mut inner = inner();
    *inner = Inner { keys: Held::All, buttons: Held::All, pads: Held::All, pick: None };
    STATE.store(ASKING, Ordering::Release);
}

/// Stops asking (the page closed).
pub fn cancel() {
    if STATE.load(Ordering::Acquire) == ASKING {
        inner().pick = None;
        STATE.store(LETTING_GO, Ordering::Release);
    }
}

/// Whether input is kept from the title now.
pub fn holds() -> bool {
    STATE.load(Ordering::Acquire) != IDLE
}

/// The answer, once.
pub fn take() -> Option<Pick> {
    if STATE.load(Ordering::Acquire) == IDLE && inner().pick.is_none() {
        return None;
    }
    inner().pick.take()
}

/// The keyboard's keys down now, before the title sees them; taken from it while asking.
pub fn keys(down: &mut Vec<u8>) {
    if !holds() {
        return;
    }
    // The sided keys only: a Shift press also sets the key without a side. The mouse's own codes
    // (1..=6) come through `mouse`.
    let real: Vec<u8> = down.iter().copied().filter(|&vk| vk >= 0x08 && !(0x10..=0x12).contains(&vk)).collect();
    let mut inner = inner();
    if let Some(vk) = inner.keys.new_press(&real) {
        inner.chose(if vk == ESC { Pick::Cancelled } else { Pick::Key(vk) });
        inner.keys = Held::Some(real);
    }
    inner.settle();
    down.clear();
}

/// The mouse's buttons down now (bits: left, right, middle, back, forward) and wheel steps. Whether
/// they are kept from the title.
pub fn mouse(buttons: u8, wheel: i32) -> bool {
    if !holds() {
        return false;
    }
    let down: Vec<u8> = (0..5).filter(|bit| buttons & (1 << bit) != 0).map(|bit| FIRST_BUTTON + bit).collect();
    let mut inner = inner();
    if let Some(vk) = inner.buttons.new_press(&down) {
        inner.chose(Pick::Key(vk));
        inner.buttons = Held::Some(down);
    } else if wheel != 0 {
        inner.chose(Pick::Key(if wheel > 0 { WHEEL_UP } else { WHEEL_DOWN }));
    }
    inner.settle();
    true
}

/// Whether any controller has a button down now: a new press stops the question.
pub fn pads(pressed: bool) -> bool {
    if !holds() {
        return false;
    }
    let mut inner = inner();
    let down: &[u8] = if pressed { &[1] } else { &[] };
    if inner.pads.new_press(down).is_some() {
        inner.chose(Pick::Cancelled);
        inner.pads = Held::Some(down.to_vec());
    }
    inner.settle();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_press_that_asked_does_not_answer_and_nothing_leaks_until_let_go() {
        let look = |down: &[u8]| {
            let mut keys = down.to_vec();
            keys_and_rest(&mut keys, 0, 0);
            keys
        };
        fn keys_and_rest(down: &mut Vec<u8>, buttons: u8, wheel: i32) {
            keys(down);
            mouse(buttons, wheel);
            pads(false);
        }
        assert_eq!(look(&[0x0d]), [0x0d], "not asked: the title sees its keys");
        begin();
        assert!(look(&[0x0d]).is_empty());
        assert_eq!(take(), None, "Enter was down when it was asked");
        assert!(look(&[]).is_empty());
        assert!(look(&[0x10, 0xa0]).is_empty());
        assert_eq!(take(), Some(Pick::Key(0xa0)), "left Shift, not the key without a side");
        assert!(look(&[0x10, 0xa0]).is_empty(), "still held: not the title's");
        assert!(look(&[]).is_empty());
        assert_eq!(look(&[0x41]), [0x41], "let go: the title's again");

        begin();
        look(&[]);
        look(&[ESC]);
        assert_eq!(take(), Some(Pick::Cancelled));
        look(&[]);
        assert!(!holds());

        begin();
        keys_and_rest(&mut Vec::new(), 1, 0);
        assert_eq!(take(), None, "the click that asked");
        keys_and_rest(&mut Vec::new(), 0, 0);
        keys_and_rest(&mut Vec::new(), 0, -1);
        assert_eq!(take(), Some(Pick::Key(WHEEL_DOWN)));
        look(&[]);
        assert!(!holds());
    }
}
