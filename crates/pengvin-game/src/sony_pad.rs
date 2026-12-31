//! One Sony pad gets the title's light bar, triggers and controller audio: the one the player uses. A pad that is only
//! connected, whatever its name, its bus and its age, takes nothing from the one in use and inherits nothing from it.

use std::path::Path;
use pengvin_probe::{Condvar, Mutex, MutexGuard};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use pengvin_linux::input::pad::{self, Found, Kind, Plugged, SonyOutput};
use pengvin_linux::input::report::{Output, Trigger};

/// Which pad has the outputs, and what its light bar and triggers show.
pub(crate) struct Sony {
    state: Mutex<State>,
    changed: Condvar,
    /// How often the outputs went to another pad. Changed under the lock, and read without it where nothing may wait.
    handoffs: AtomicUsize,
    /// Whether the player holds the pad that has the outputs. Changed and read as `handoffs`. The high half is how often
    /// the keyboard had taken over when that was found out, plus one, and zero while nobody holds it. The low half counts
    /// the changes.
    hold: AtomicU64,
}

struct State {
    out: Output,
    /// The handoffs when the title asked for the triggers in `out`.
    asked: usize,
    /// The pad that has the outputs. One of another brand has them too, and no use for them.
    holder: Option<Arc<Plugged>>,
    /// The player used the holder. Otherwise it was only the one that could be meant.
    used: bool,
    /// [`Target::sole`] as it was last answered. A pad that joins later does not change it.
    sole: bool,
}

/// What a pad shows now, and the handoffs up to then.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    out: Output,
    handoffs: usize,
}

/// The Sony pad that has the outputs, as a scan found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) pad: Found,
    pub(crate) plugged: Plugged,
    /// No other DualSense could be meant. Voices leave the main output only then.
    pub(crate) sole: bool,
}

pub(crate) static SONY: Sony = Sony {
    state: Mutex::new(State {
        out: Output {
            triggers: [None, None],
            light_bar: None,
            player_indicator: None,
        },
        asked: 0,
        holder: None,
        used: false,
        sole: false,
    }),
    changed: Condvar::new(),
    handoffs: AtomicUsize::new(0),
    hold: AtomicU64::new(0),
};
const RESCAN: Duration = Duration::from_secs(2);

pub(crate) fn show(out: Output) {
    let mut state = SONY.state();
    if out != state.out {
        state.out = out;
        SONY.changed.notify_all();
    }
}

/// Whether a DualSense or DualShock 4 gets the title's effects.
pub fn plugged() -> bool {
    SONY.state().holder.is_some()
}

/// Says which pad the player used last. `None` for one whose hardware nobody can name, such as a remapper's.
pub fn used(pad: Option<Plugged>) {
    let mut state = SONY.state();
    state.used = pad.is_some();
    if let Some(pad) = pad
        && state.holder.as_deref() != Some(&pad)
    {
        SONY.hand_over(&mut state, pad);
    }
}

/// The pad that has the outputs gets trigger effects, voices and haptics only while `in_hand` says that the player holds
/// it, as of the keyboard's `takeovers`. The title does not say when that changes, so the input poll calls this. The pad
/// keeps the outputs, and once it is used again it gets what the title asks for by then.
pub fn follow_input(takeovers: u64, in_hand: impl FnOnce(&Plugged) -> bool) {
    let state = SONY.state();
    let Some(holder) = state.holder.clone() else {
        // A pad that gets the outputs from now on is not held before somebody has looked at it.
        SONY.set_hold(None);
        return;
    };
    // The title, the writer and the audio need the lock, and must not wait for a look at the pads.
    drop(state);
    let held = in_hand(&holder);
    let state = SONY.state();
    // No answer outlives a handoff. Each makes a new `Arc`, even for a pad that has had the outputs before, and the next
    // poll asks about that one.
    if let Some(now) = &state.holder
        && Arc::ptr_eq(now, &holder)
    {
        SONY.set_hold(held.then_some(takeovers));
    }
}

/// Which pad is meant while nobody has used one: the only DualSense, or without any the only DualShock 4. Of several, a
/// wired one gets what it always did, voices excepted (`false`). Between those on the radio nothing is guessed.
fn meant(pads: &[(Plugged, Found)]) -> Option<(usize, bool)> {
    let dualsense = pads.iter().any(|(_, pad)| pad.kind.is_dualsense());
    let alike: Vec<usize> = (0..pads.len())
        .filter(|&at| pads[at].1.kind.is_dualsense() == dualsense)
        .collect();
    match alike[..] {
        [only] => Some((only, true)),
        _ => alike
            .into_iter()
            .find(|&at| pads[at].1.is_usb())
            .map(|at| (at, false)),
    }
}

impl Sony {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn handoffs(&self) -> usize {
        self.handoffs.load(Ordering::Acquire)
    }

    /// Goes up whenever the player takes the pad that has the outputs in hand or lets go of it.
    pub(crate) fn holds(&self) -> usize {
        self.hold.load(Ordering::Acquire) as u32 as usize
    }

    /// Whether the player holds the pad that has the outputs. A key ends that at once, and only the input poll can find
    /// it anew: that the title goes by a pad again is not enough, as a script or a menu can press one. Before the first
    /// poll it counts as held only without keyboard support.
    pub(crate) fn in_hand(&self) -> bool {
        let hold = self.hold.load(Ordering::Acquire);
        let (_, takeovers) = rico::keyboard_events::pad_ownership();
        hold >> 32 == takeovers + 1
    }

    /// Called under the lock. If the player was found to hold the pad, `found` is the keyboard's takeovers up to then.
    fn set_hold(&self, found: Option<u64>) {
        let hold = self.hold.load(Ordering::Relaxed);
        let held = found.map_or(0, |takeovers| takeovers + 1);
        if hold >> 32 != held {
            let changes = (hold as u32).wrapping_add(1);
            self.hold
                .store(held << 32 | u64::from(changes), Ordering::Release);
            self.changed.notify_all();
        }
    }

    fn hand_over(&self, state: &mut State, to: Plugged) {
        state.holder = Some(Arc::new(to));
        // First, so that nobody who sees the handoff takes the hold on the pad before for one on this.
        self.set_hold(None);
        self.handoffs.fetch_add(1, Ordering::Release);
        self.changed.notify_all();
    }

    /// The pad that has the outputs, if it is among those that a scan finds, and the handoffs up to then.
    pub(crate) fn target(&self) -> (Option<Target>, usize) {
        loop {
            let handoffs = self.handoffs();
            let mut pads: Vec<_> = pad::scan(Path::new("/dev"), Path::new("/sys"))
                .into_iter()
                .filter(|pad| pad.kind.is_dualsense() || pad.kind == Kind::DualShock4)
                .map(|pad| (Plugged::at(&pad.event), pad))
                .collect();
            // A remapper's copy can have the IDs of the pad behind it. That pad is still the only one.
            if pads.iter().any(|(_, pad)| !pad.is_virtual()) {
                pads.retain(|(_, pad)| !pad.is_virtual());
            }
            let mut state = self.state();
            // One that was taken up meanwhile may not have been there for this scan.
            if self.handoffs() == handoffs {
                let target = self.choose(&mut state, pads);
                return (target, self.handoffs());
            }
        }
    }

    fn choose(&self, state: &mut State, mut pads: Vec<(Plugged, Found)>) -> Option<Target> {
        let meant = meant(&pads);
        let held = pads
            .iter()
            .position(|(plugged, _)| state.holder.as_deref() == Some(plugged));
        let (at, sole) = match held {
            // Whoever joined since does not make it any less the one.
            Some(at) => (at, state.used || state.sole || meant == Some((at, true))),
            // It left or is of another brand. The others lie as idle as before.
            None if state.used => return None,
            None => meant?,
        };
        let (plugged, pad) = pads.swap_remove(at);
        state.sole = sole;
        if state.holder.is_none() {
            state.holder = Some(Arc::new(plugged.clone()));
        } else if held.is_none() {
            self.hand_over(state, plugged.clone());
        }
        Some(Target { pad, plugged, sole })
    }

    /// The handoffs so far, if `pad` has the outputs after them.
    pub(crate) fn held_by(&self, pad: &Plugged) -> Option<usize> {
        let state = self.state();
        (state.holder.as_deref() == Some(pad)).then(|| self.handoffs())
    }

    /// The title asks for trigger effects now, so they are for the pad that has the outputs now. True if those it asked
    /// for before were for another pad: they end here, and the same effect asked for again is a new one.
    pub(crate) fn first_effects(&self) -> bool {
        let mut state = self.state();
        let handoffs = self.handoffs();
        if state.asked == handoffs {
            return false;
        }
        state.asked = handoffs;
        state.out.triggers = freed(state.out.triggers);
        true
    }

    /// The light bar is the title's whoever plays. A trigger effect stays with the pad it was asked for on, and rests while
    /// nobody holds that pad.
    fn shown(&self, state: &State) -> Shown {
        let handoffs = self.handoffs();
        let mut out = state.out;
        if !self.in_hand() || state.asked != handoffs {
            out.triggers = freed(out.triggers);
        }
        Shown { out, handoffs }
    }

    /// Waits for a handoff after `handoffs`. False if there is none for as long as `patience`.
    pub(crate) fn wait_for_handoff(&self, handoffs: usize, patience: Duration) -> bool {
        let (_state, waited) = self
            .changed
            .wait_timeout_while(self.state(), patience, |_| self.handoffs() == handoffs)
            .unwrap_or_else(|e| e.into_inner());
        !waited.timed_out()
    }
}

fn freed(triggers: [Option<Trigger>; 2]) -> [Option<Trigger>; 2] {
    triggers.map(|effect| effect.map(|_| Trigger::Off))
}

pub(crate) fn start() -> bool {
    if !rico::enabled() {
        // Nobody has to use a pad first, and the title can ask for effects before the first poll.
        let _state = SONY.state();
        SONY.set_hold(Some(0));
    }
    let worker = pengvin_linux::thread::spawn(
        pengvin_linux::thread::Class::Io,
        "pengvin-sony-pad",
        0,
        run,
    );
    if let Err(error) = worker {
        tracing::warn!(%error, "Sony pad: output thread failed to start");
        return false;
    }
    true
}

fn run() {
    let mut device: Option<SonyOutput> = None;
    let mut found = None;
    // The handoffs up to which `found` is right.
    let mut handoffs = 0;
    let mut next_scan = Instant::now();
    loop {
        let now = Instant::now();
        let mut shown = SONY.shown(&SONY.state());
        while shown.handoffs != handoffs || now >= next_scan {
            next_scan = now + RESCAN;
            let (target, up_to) = SONY.target();
            let selected = target.map(|target| (target.pad, target.plugged));
            let changed = selected != found;
            if changed {
                // Frees the triggers of a pad that is still there.
                device = None;
            }
            if device.is_none()
                && let Some((pad, plugged)) = selected.as_ref()
            {
                match SonyOutput::open(pad) {
                    // Its names can have gone to another pad since the scan.
                    Ok(open) if plugged.still() => {
                        tracing::info!(name = %pad.name, path = %pad.event.display(), "Sony pad: output reports enabled");
                        device = Some(open);
                    }
                    other if changed => {
                        // First what the player can do about it.
                        let reason =
                            pad::access_problem(pad).or_else(|| other.err().map(|e| e.to_string()));
                        tracing::warn!(name = %pad.name, ?reason, "Sony pad: output reports unavailable");
                    }
                    _ => {}
                }
            }
            found = selected;
            handoffs = up_to;
            shown = SONY.shown(&SONY.state());
        }

        if shown.out != Output::default()
            && let Some(pad) = device.as_mut()
            && let Err(error) = pad.set_outputs(&shown.out)
        {
            tracing::warn!(%error, "Sony pad: output write failed");
            device = None;
        }

        // Release the lock during the wait, and never hold it across device I/O.
        let _wait = SONY
            .changed
            .wait_timeout_while(
                SONY.state(),
                next_scan.saturating_duration_since(Instant::now()),
                |state| SONY.shown(state) == shown,
            )
            .unwrap_or_else(|e| e.into_inner());
    }
}
