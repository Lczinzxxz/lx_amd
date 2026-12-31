//! Menu frame-time profile on the real catalogs, the mock game and (when given) a real card-picture folder, through the
//! whole present path (app draw, publish guard, upload into the renderer's slot), at the backbuffer size. Not shipped.
//! usage: cargo run --release --example menu_profile -- [WxH] [capture_dir]
//! Prints, per scenario, the drawn frames' time distribution in ms (p50 p90 p99 max) for the whole tick and for its two
//! phases (draw, publish), and how many ticks drew.
use std::sync::Arc;
use std::time::Instant;

use cac_core::{BaseTable, Catalog, Gender};
use cac_render::channel;
use cac_render::cursor::PointerFrame;
use cac_render::Focus;
use cac_ui::app::{App, Key};
use cac_ui::mock::MockBackend;
use cac_ui::presenter::{Presenter, RawFrame};
use cac_ui::text::Text;

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

struct Run {
    tick: Vec<f64>,
    draw: Vec<f64>,
    publish: Vec<f64>,
    ticks: usize,
}

fn line(name: &str, r: &mut Run) {
    let fmt = |v: &mut Vec<f64>| format!("{:.2} {:.2} {:.2} {:.2}", pct(v, 0.5), pct(v, 0.9), pct(v, 0.99), pct(v, 1.0));
    println!("{name}\tdrawn {}/{}\ttick {}\tdraw {}\tpublish {}", r.tick.len(), r.ticks, fmt(&mut r.tick), fmt(&mut r.draw), fmt(&mut r.publish));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (w, h) = args.first().and_then(|s| s.split_once('x')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).unwrap_or((2560u32, 1440u32));
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data");
    let rd = |n: &str| std::fs::read_to_string(format!("{root}/{n}")).unwrap();
    let mut cat = Catalog::from_tsv(&rd("catalog-kerosene.tsv")).unwrap();
    cat.merge(Catalog::from_tsv(&rd("catalog-menyoo.tsv")).unwrap());
    cat.set_bases(BaseTable::from_tsv(&rd("catalog-basemesh.tsv")).unwrap());
    let cat = Arc::new(cat);
    if let Some(dir) = args.get(1) {
        let t = Instant::now();
        let (c, l) = cac_ui::capture_cache::CaptureCache::load_dir(std::path::Path::new(dir)).expect("capture folder");
        println!("captures\t{} pictures, {} bad lines, load {:.1} ms", c.len(), l.bad, t.elapsed().as_secs_f64() * 1000.0);
        cac_ui::capture_cache::install(Some(Arc::new(c)));
    }
    let tx = Text::load_system().expect("system fonts");
    let mut backend = MockBackend::new(cat.clone(), &[], Gender::Female);
    backend.game_mut().slow = false;
    let app = App::new(Box::new(backend), tx, Gender::Female);
    let (writer, mut reader) = channel();
    let focus = Arc::new(Focus::new());
    reader.report_target(w, h);
    let mut p = Presenter::new(app, writer, focus, (w, h));
    let mut now = 0u64;
    assert!(p.open(now));
    // the renderer takes every published frame, as the game's present hook does
    let mut tick = |p: &mut Presenter, raw: &RawFrame, run: &mut Run| {
        now += 8;
        let t = Instant::now();
        let drew = p.tick(now, 8, raw);
        let el = t.elapsed().as_secs_f64() * 1000.0;
        let _ = reader.acquire();
        run.ticks += 1;
        if drew || p.last_phase_us.0 > 0 {
            run.tick.push(el);
            run.draw.push(f64::from(p.last_phase_us.0) / 1000.0);
            run.publish.push(f64::from(p.last_phase_us.1) / 1000.0);
            p.last_phase_us = (0, 0);
        }
    };
    let new = || Run { tick: Vec::new(), draw: Vec::new(), publish: Vec::new(), ticks: 0 };
    let raw = |pos: Option<(f32, f32)>, keys: Vec<Key>| RawFrame { pointer: PointerFrame { pos, ..PointerFrame::default() }, keys, ..RawFrame::default() };

    let mut r = new();
    let t = Instant::now();
    tick(&mut p, &raw(None, vec![]), &mut r);
    println!("open_first_frame_ms\t{:.1}", t.elapsed().as_secs_f64() * 1000.0);
    for _ in 0..30 {
        tick(&mut p, &raw(None, vec![]), &mut new());
    }
    p.app_mut().choose_all_chip();
    tick(&mut p, &raw(None, vec![]), &mut new());
    println!("cards_on_all\t{}", p.app().result_count());

    let mut r = new();
    for _ in 0..300 {
        tick(&mut p, &raw(None, vec![]), &mut r);
    }
    line("idle", &mut r);

    // the pointer moving over the grid (a new place every tick)
    let base = p.app().card_pos(0).unwrap_or((400.0, 300.0));
    let mut r = new();
    for k in 0..300 {
        let x = base.0 + (k % 60) as f32 * 6.0;
        tick(&mut p, &raw(Some((x, base.1 + (k / 60) as f32 * 40.0)), vec![]), &mut r);
    }
    line("pointer_move", &mut r);

    let mut r = new();
    for _ in 0..120 {
        tick(&mut p, &raw(None, vec![Key::Down]), &mut r);
    }
    line("nav_down", &mut r);

    let mut r = new();
    for _ in 0..24 {
        tick(&mut p, &raw(None, vec![Key::CatNext]), &mut r);
        for _ in 0..3 {
            tick(&mut p, &raw(None, vec![]), &mut new());
        }
    }
    line("category_switch", &mut r);

    let mut r = new();
    for _ in 0..16 {
        tick(&mut p, &raw(None, vec![Key::TabNext]), &mut r);
        for _ in 0..3 {
            tick(&mut p, &raw(None, vec![]), &mut new());
        }
    }
    line("tab_switch", &mut r);

    // the fit table answering slice by slice after an open: the same refused set handed over again and again
    let refused: Vec<u32> = cat.iter_ids().step_by(7).collect();
    let mut r = new();
    for _ in 0..30 {
        p.app_mut().set_refused(refused.iter().copied());
        tick(&mut p, &raw(None, vec![]), &mut r);
    }
    line("set_refused_same", &mut r);
    let t = Instant::now();
    for _ in 0..30 {
        p.app_mut().set_refused(refused.iter().copied());
    }
    println!("set_refused_call_ms\t{:.3}", t.elapsed().as_secs_f64() * 1000.0 / 30.0);
}
