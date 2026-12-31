//! The UI thread's side of the overlay: turns the studio's input ownership, the player's raw input and the
//! renderer's backbuffer size into published canvases. Nothing here touches Direct3D or the game; the DLL
//! drives it from its own thread and the Present hook consumes what it publishes.
//!
//! While the studio is closed this does nothing at all (no drawing, no publishing): the game runs exactly as
//! if the overlay were not there. While open it keeps the focus heartbeat alive, so a stalled UI hands input
//! back to the game by itself (see `cac_render::focus`).

use std::sync::Arc;

use cac_core::camera::CameraKeys;
use cac_render::cursor::{Pointer, PointerFrame};
use cac_render::{Focus, Owner, Writer};

use crate::app::{App, Input, Key};
use crate::canvas::Canvas;

/// What the input hooks collected since the last tick, already translated for the UI.
#[derive(Clone, Debug, Default)]
pub struct RawFrame {
    pub pointer: PointerFrame,
    pub keys: Vec<Key>,
    pub compare_held: bool,
    /// The keys or pad came from a controller or keyboard (not the pointer).
    pub pad: bool,
    /// Camera keys held this frame (numpad), right stick and trigger zoom, already shaped (dead zone applied, see
    /// `cac_input_pure::shape`). Neutral by default; the app only acts on them while the studio camera is live.
    pub cam_keys: CameraKeys,
    pub cam_stick: (f32, f32),
    pub cam_trigger: f32,
}

pub struct Presenter {
    app: App,
    canvas: Canvas,
    writer: Writer,
    pointer: Pointer,
    focus: Arc<Focus>,
    open: bool,
    /// The animation wheel is shown (menu closed; `open_wheel`).
    wheel: bool,
    /// ... without taking input (`show_wheel_passive`: the page in the game's own wheel; the game keeps its input).
    wheel_passive: bool,
    /// Clean recording: the overlay is not shown while the studio keeps working (see `set_clean`).
    clean: bool,
    size: (u32, u32),
    /// A passive full-screen image is up (`show_image`, the DLL's mask vignette): its key.
    image: Option<u64>,
    /// Canvases published (for tests and the log).
    pub published: u64,
    /// Frames drawn (skipped idle frames are not drawn; for tests and the log).
    pub drawn: u64,
    /// The last drawn frame's phases in µs: (app draw, upload). For the log and the menu profile.
    pub last_phase_us: (u32, u32),
    /// Idle skipping: the last frame's input, whether it changed the picture, the time skipped since then.
    quiet: Quiet,
}

/// While nothing arrives and the last frame changed nothing, frames are skipped (the full software draw costs
/// tens of ms at 1440p, Experiment 4 finding 5); the time skipped is handed to the next frame, so the app's
/// timers (hover try-on, tooltips) keep running, and a frame is drawn at least every `IDLE_FRAME_MS`.
#[derive(Default)]
struct Quiet {
    last: Option<RawFrame>,
    changed: bool,
    skipped_ms: u32,
}

/// The longest gap between drawn frames while idle.
pub const IDLE_FRAME_MS: u32 = 100;
/// The gate while the menu reports nothing animating (`App::animating`): only host-side changes can show up.
pub const STATIC_FRAME_MS: u32 = 250;

fn same_input(a: &RawFrame, b: &RawFrame) -> bool {
    let (p, q) = (&a.pointer, &b.pointer);
    p.pos == q.pos && p.left_down == q.left_down && p.right_down == q.right_down && p.middle_down == q.middle_down
        && a.compare_held == b.compare_held && a.cam_keys == b.cam_keys && a.cam_stick == b.cam_stick && a.cam_trigger == b.cam_trigger
}

/// Whether this frame brings anything new (an event, or a held state or position that differs from the last).
fn input_arrived(raw: &RawFrame, last: Option<&RawFrame>) -> bool {
    let p = &raw.pointer;
    p.click || p.right_click || p.middle_click || p.wheel != 0.0 || !p.typed.is_empty() || !raw.keys.is_empty() || raw.pad
        || raw.cam_stick != (0.0, 0.0) || raw.cam_trigger != 0.0
        || last.is_none_or(|l| !same_input(raw, l))
}

impl Presenter {
    /// `fallback` is the canvas size used until the renderer reports the backbuffer size.
    pub fn new(mut app: App, writer: Writer, focus: Arc<Focus>, fallback: (u32, u32)) -> Presenter {
        app.overlay = true;
        app.prewarm_text(fallback.0, fallback.1);
        let mut canvas = Canvas::new(fallback.0, fallback.1);
        app.prewarm_base(&mut canvas);
        Presenter { app, canvas, writer, pointer: Pointer::new(fallback.0, fallback.1), focus, open: false, wheel: false, wheel_passive: false, clean: false, size: fallback, image: None, published: 0, drawn: 0, last_phase_us: (0, 0), quiet: Quiet::default() }
    }

    pub fn app(&self) -> &App {
        &self.app
    }

    pub fn app_mut(&mut self) -> &mut App {
        &mut self.app
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The player pressed the open key. Refused (false) after a fault. A wheel on screen closes first.
    pub fn open(&mut self, now_ms: u64) -> bool {
        self.close_wheel();
        if self.open || !self.focus.open(now_ms) {
            return self.open;
        }
        self.open = true;
        self.image = None; // the menu draws over it
        self.quiet = Quiet::default(); // the first frame after opening is always drawn
        self.pointer.activate();
        self.writer.set_visible(!self.clean);
        true
    }

    /// The player closed the studio (or it lost input): hide the overlay, give input back, drop any trial.
    pub fn close(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.focus.close();
        self.pointer.deactivate();
        self.writer.set_visible(false);
        self.clean = false;
        self.app.on_close();
    }

    /// Clean recording: hides the overlay (and with it the studio's pointer) for a recording; the studio keeps
    /// drawing and taking input, so keys and the pad still work. Ends when the studio closes.
    pub fn set_clean(&mut self, on: bool) {
        if !self.open || self.clean == on {
            return;
        }
        self.clean = on;
        self.writer.set_visible(!on);
        self.wake();
    }

    pub fn is_clean(&self) -> bool {
        self.clean
    }

    pub fn wheel_open(&self) -> bool {
        self.wheel
    }

    /// The animation wheel takes input and shows (only while the studio menu is closed). Refused after a fault.
    pub fn open_wheel(&mut self, now_ms: u64) -> bool {
        if self.open {
            return false;
        }
        if self.wheel {
            if !self.wheel_passive {
                return true;
            }
            // a passive page becomes the wheel that takes input
            self.close_wheel();
        }
        if !self.focus.open(now_ms) {
            return false;
        }
        self.wheel = true;
        self.image = None;
        self.writer.set_visible(true);
        true
    }

    /// The wheel shows WITHOUT taking input (the Animations page in the game's own wheel: the game must keep seeing
    /// LB, the DLL's input hooks hide only what our page uses). Refused while the studio menu is open.
    pub fn show_wheel_passive(&mut self) -> bool {
        if self.open {
            return false;
        }
        if !self.wheel {
            self.wheel = true;
            self.wheel_passive = true;
            self.image = None;
            self.writer.set_visible(true);
        }
        true
    }

    /// The wheel goes: input back to the game, the overlay hidden. The studio's own state is untouched.
    pub fn close_wheel(&mut self) {
        if !self.wheel {
            return;
        }
        self.wheel = false;
        if !std::mem::take(&mut self.wheel_passive) {
            self.focus.close();
        }
        self.writer.set_visible(false);
    }

    /// Once per UI tick while the wheel shows: keeps the focus heartbeat. false (and the wheel closed) when input was
    /// taken back (watchdog, window not in front, a fault).
    pub fn wheel_alive(&mut self, now_ms: u64) -> bool {
        if !self.wheel {
            return false;
        }
        if self.wheel_passive {
            return true;
        }
        if self.focus.owner(now_ms) != Owner::Studio {
            self.close_wheel();
            return false;
        }
        self.focus.heartbeat(now_ms);
        true
    }

    /// Draws and publishes the wheel (call when `v` changed). Returns true when a canvas was published.
    pub fn draw_wheel(&mut self, v: &crate::anim_wheel::WheelView) -> bool {
        if !self.wheel {
            return false;
        }
        let want = self.writer.target_size().filter(|&(w, h)| w > 0 && h > 0).unwrap_or(self.size);
        if want != self.size {
            self.size = want;
            self.canvas = Canvas::new(want.0, want.1);
            self.pointer.resize(want.0, want.1);
        }
        self.canvas.clear(crate::canvas::Color::rgba(0, 0));
        let canvas = &mut self.canvas;
        self.app.paint_overlay(canvas, |g, w, h| crate::anim_wheel::draw(g, v, w, h));
        self.drawn += 1;
        // the next studio frame must draw in full (the canvas now holds the wheel)
        self.quiet = Quiet::default();
        match self.writer.submit(self.size.0, self.size.1, &self.canvas.px) {
            Ok(p) => {
                self.published += p as u64;
                p
            }
            Err(_) => {
                self.close_wheel();
                false
            }
        }
    }

    /// The backbuffer size the renderer reported (None until it did).
    pub fn target_size(&self) -> Option<(u32, u32)> {
        self.writer.target_size().filter(|&(w, h)| w > 0 && h > 0)
    }

    /// A passive full-screen image (the DLL's mask vignette) while neither the menu nor the wheel shows: published
    /// once (a full upload), then the renderer keeps blending it; no input is taken. `key` names the image: the same
    /// key again publishes nothing. false when refused (menu or wheel up, wrong size, shut down).
    pub fn show_image(&mut self, key: u64, w: u32, h: u32, straight_rgba: &[u8]) -> bool {
        if self.open || self.wheel || self.target_size() != Some((w, h)) {
            return false;
        }
        if self.image == Some(key) {
            return true;
        }
        self.writer.set_visible(true);
        if self.writer.submit(w, h, straight_rgba).is_err() {
            self.writer.set_visible(false);
            return false;
        }
        self.published += 1;
        self.image = Some(key);
        // the next studio frame must draw in full (the canvas texture now holds the image)
        self.quiet = Quiet::default();
        true
    }

    /// The passive image goes (nothing else is touched while the menu or the wheel shows).
    pub fn hide_image(&mut self) {
        if self.image.take().is_some() && !self.open && !self.wheel {
            self.writer.set_visible(false);
        }
    }

    pub fn image_shown(&self) -> bool {
        self.image.is_some()
    }

    /// Raw pointer events from the input hooks go here.
    pub fn pointer_mut(&mut self) -> &mut Pointer {
        &mut self.pointer
    }

    /// Wakes the idle-skip logic so the very next `tick()` draws immediately (e.g. after `request_close()` opens a
    /// confirm card via a host toggle key that does not enter `RawFrame`).
    pub fn wake(&mut self) {
        self.quiet.changed = true;
        self.quiet.skipped_ms = 0;
        self.quiet.last = None;
    }

    /// One UI frame. Returns true when a canvas was published.
    pub fn tick(&mut self, now_ms: u64, dt_ms: u32, raw: &RawFrame) -> bool {
        if !self.open {
            return false;
        }
        // input may have been taken back (watchdog, window not in front): the studio closes itself
        if self.focus.owner(now_ms) != Owner::Studio {
            self.close();
            return false;
        }
        // the renderer went away: a frame identical to the last one is never submitted, so check here, not only on submit
        if self.writer.is_closed() {
            self.close();
            return false;
        }
        self.focus.heartbeat(now_ms);
        // idle: nothing new and the last frame changed nothing; skip, keeping the time for the next frame
        let arrived = input_arrived(raw, self.quiet.last.as_ref());
        let waited = self.quiet.skipped_ms.saturating_add(dt_ms);
        let gate = if self.app.animating() { IDLE_FRAME_MS } else { STATIC_FRAME_MS };
        if !arrived && !self.quiet.changed && waited < gate {
            self.quiet.skipped_ms = waited;
            return false;
        }
        let dt_ms = waited.min(250);
        self.quiet.skipped_ms = 0;
        self.quiet.last = Some(raw.clone());
        // the canvas is exactly the backbuffer
        let want = self.writer.target_size().filter(|&(w, h)| w > 0 && h > 0).unwrap_or(self.size);
        if want != self.size {
            self.size = want;
            self.canvas = Canvas::new(want.0, want.1);
            self.pointer.resize(want.0, want.1);
        }
        let input = Input {
            mouse: raw.pointer.pos,
            click: raw.pointer.click,
            right_click: raw.pointer.right_click,
            wheel: raw.pointer.wheel,
            keys: raw.keys.clone(),
            typed: raw.pointer.typed.clone(),
            compare_held: raw.compare_held,
            dt_ms,
            pad: raw.pad,
            middle_click: raw.pointer.middle_click,
            mouse_down: raw.pointer.left_down,
            right_down: raw.pointer.right_down,
            middle_down: raw.pointer.middle_down,
            cam_keys: raw.cam_keys,
            cam_stick: raw.cam_stick,
            cam_trigger: raw.cam_trigger,
            ..Input::default()
        };
        let t0 = std::time::Instant::now();
        self.app.frame(&input, &mut self.canvas);
        self.drawn += 1;
        let t1 = std::time::Instant::now();
        // a canvas identical to the last one submitted gives no dirty tile, so nothing is uploaded (an own checksum here
        // was a second whole-canvas pass for the same answer; an open, a resize or the wheel asks the writer for a full
        // upload itself through `set_visible`)
        let r = match self.writer.submit(self.size.0, self.size.1, &self.canvas.px) {
            Ok(published) => {
                self.published += published as u64;
                self.quiet.changed = published;
                published
            }
            Err(_) => {
                // the renderer shut down: stop owning input
                self.close();
                false
            }
        };
        self.last_phase_us = (us(t1 - t0), us(t1.elapsed()));
        r
    }

    /// Shutdown: hide, give input back for good.
    pub fn shutdown(&mut self) {
        self.close();
        self.focus.kill();
        self.writer.close();
    }
}

fn us(d: std::time::Duration) -> u32 {
    d.as_micros().min(u128::from(u32::MAX)) as u32
}
