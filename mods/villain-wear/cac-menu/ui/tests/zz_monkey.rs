//! Player-style fuzzing: random clicks, drags, wheel, keys, pad and typing over the whole canvas on the mock game.
//! Fails on any panic and on broken invariants.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const KEYS: [Key; 22] = [
    Key::Up, Key::Down, Key::Left, Key::Right, Key::Accept, Key::Back, Key::Search, Key::TabNext, Key::TabPrev,
    Key::CatPrev, Key::CatNext, Key::VarPrev, Key::VarNext, Key::Undo, Key::Redo, Key::Save, Key::Backspace,
    Key::Reset, Key::Fits, Key::Categories, Key::StudioFocus, Key::ClearKind,
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f32 {
        (self.next() % 10_000) as f32 / 10_000.0
    }
    fn n(&mut self, k: u64) -> u64 {
        self.next() % k
    }
}

fn synthetic_catalog() -> String {
    let mut s = String::new();
    let mut id = 1u32;
    for (cat, n) in [
        ("Hats & Caps", 12),
        ("Jackets & Coats", 10),
        ("Shoes", 8),
        ("Hairstyles", 12),
        ("Tattoos", 8),
    ] {
        for i in 0..n {
            s.push_str(&format!("{id:x}\tU\t{cat}\t{cat} {i:02}\n"));
            id += 1;
        }
    }
    s
}

fn run(seed: u64, frames: u32, w: u32, h: u32) -> Result<(), String> {
    let tx = Text::embedded().map_err(|e| format!("embedded font failed: {e:?}"))?;
    let catalog = Arc::new(Catalog::from_tsv(&synthetic_catalog()).map_err(|e| format!("{e:?}"))?);
    let start: Vec<u32> = catalog.iter_ids().take(4).collect();
    let mut backend = MockBackend::new(catalog, &start, Gender::Female);
    backend.game_mut().slow = seed % 2 == 0;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(w, h);
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut mouse: Option<(f32, f32)> = Some((w as f32 / 2.0, h as f32 / 2.0));
    let mut held = false;
    let mut log: Vec<String> = Vec::new();
    for f in 0..frames {
        let mut i = Input { mouse, dt_ms: [1, 8, 16, 16, 16, 33, 100][r.n(7) as usize], ..Input::default() };
        match r.n(20) {
            0..=5 => {
                mouse = if r.n(30) == 0 { None } else { Some((r.f() * w as f32, r.f() * h as f32)) };
                i.mouse = mouse;
            }
            6..=8 => i.click = true,
            9 => i.right_click = true,
            10 => i.wheel = (r.f() - 0.5) * 8.0,
            11..=13 => {
                i.pad = true;
                i.keys.push(KEYS[r.n(KEYS.len() as u64) as usize]);
            }
            14 => i.typed = ["a", "hat", "zz", " ", "Ö", "#", "dress"][r.n(7) as usize].into(),
            15 => i.compare_held = true,
            16 => held = !held,
            17 => i.middle_click = true,
            18 => i.cam_stick = (r.f() * 2.0 - 1.0, r.f() * 2.0 - 1.0),
            _ => {}
        }
        i.mouse_down = held;
        log.push(format!("{f}: {:?} click={} rc={} wheel={:.1} keys={:?} typed={:?} down={}", i.mouse, i.click, i.right_click, i.wheel, i.keys, i.typed, held));
        if log.len() > 40 {
            log.remove(0);
        }
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.frame(&i, &mut cv)));
        if let Err(e) = res {
            let msg = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            return Err(format!("seed {seed} {w}x{h} frame {f}: panic {msg}\nlast inputs:\n{}", log.join("\n")));
        }
    }
    Ok(())
}

#[test]
fn monkey_never_panics() {
    let seeds: u64 = 2;
    let frames: u32 = 120;
    let sizes = [(1280, 720), (800, 600)];
    let mut fails = Vec::new();
    for s in 0..seeds {
        let (w, h) = sizes[(s as usize) % sizes.len()];
        if let Err(e) = run(s + 1, frames, w, h) {
            fails.push(e);
        }
    }
    assert!(fails.is_empty(), "{} of {seeds} seeds failed:\n{}", fails.len(), fails.join("\n\n"));
}
