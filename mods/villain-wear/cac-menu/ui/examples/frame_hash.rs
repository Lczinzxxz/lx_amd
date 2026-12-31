use std::sync::Arc;
use cac_core::{BaseTable, Catalog, Gender};
use cac_ui::app::{App, Input, Key};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

fn main() {
    let (w, h) = (1280u32, 720u32);
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data");
    let rd = |n: &str| std::fs::read_to_string(format!("{root}/{n}")).unwrap();
    let mut cat = Catalog::from_tsv(&rd("catalog-kerosene.tsv")).unwrap();
    cat.merge(Catalog::from_tsv(&rd("catalog-menyoo.tsv")).unwrap());
    cat.set_bases(BaseTable::from_tsv(&rd("catalog-basemesh.tsv")).unwrap());
    let cat = Arc::new(cat);
    let tx = Text::load_system().unwrap();
    let mut backend = MockBackend::new(cat.clone(), &[], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(w, h);
    app.prewarm_text(w, h);
    app.prewarm_base(&mut cv);
    let mut digest: u64 = 0xcbf29ce484222325;
    let mut n = 0;
    let mut step = |app: &mut App, cv: &mut Canvas, mouse: Option<(f32, f32)>, keys: Vec<Key>, wheel: f32, click: bool| {
        let input = Input { mouse, keys, wheel, click, dt_ms: 8, ..Input::default() };
        app.frame(&input, cv);
        let mut hh: u64 = 0xcbf29ce484222325;
        for b in &cv.px { hh = (hh ^ *b as u64).wrapping_mul(0x100000001b3); }
        println!("{n} {hh:016x}");
        digest = (digest ^ hh).wrapping_mul(0x100000001b3);
        n += 1;
    };
    for _ in 0..40 { step(&mut app, &mut cv, None, vec![], 0.0, false); }
    app.choose_all_chip();
    for _ in 0..20 { step(&mut app, &mut cv, None, vec![], 0.0, false); }
    let base = app.card_pos(0).unwrap_or((400.0, 300.0));
    for k in 0..60 { step(&mut app, &mut cv, Some((base.0 + (k % 30) as f32 * 6.0, base.1 + (k / 30) as f32 * 40.0)), vec![], 0.0, false); }
    for _ in 0..10 { step(&mut app, &mut cv, Some(base), vec![], 3.0, false); }
    for _ in 0..30 { step(&mut app, &mut cv, Some(base), vec![], 0.0, false); }
    step(&mut app, &mut cv, Some(base), vec![], 0.0, true);
    for _ in 0..20 { step(&mut app, &mut cv, Some(base), vec![], 0.0, false); }
    for _ in 0..12 { step(&mut app, &mut cv, None, vec![Key::Down], 0.0, false); for _ in 0..3 { step(&mut app, &mut cv, None, vec![], 0.0, false); } }
    for _ in 0..8 { step(&mut app, &mut cv, None, vec![Key::CatNext], 0.0, false); for _ in 0..3 { step(&mut app, &mut cv, None, vec![], 0.0, false); } }
    for _ in 0..16 { step(&mut app, &mut cv, None, vec![Key::TabNext], 0.0, false); for _ in 0..30 { step(&mut app, &mut cv, None, vec![], 0.0, false); } }
    println!("DIGEST {digest:016x}");
}
