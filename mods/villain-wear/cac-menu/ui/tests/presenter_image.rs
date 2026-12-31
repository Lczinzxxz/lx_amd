//! The passive full-screen image (the DLL's mask vignette, owner 12-11): shown only while the menu and the wheel are
//! closed, published once, never takes input, and gives way to the menu. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_render::{channel, Focus, Owner, Reader};
use cac_ui::app::App;
use cac_ui::mock::MockBackend;
use cac_ui::presenter::{Presenter, RawFrame};
use cac_ui::text::Text;

fn rig() -> Option<(Presenter, Reader, Arc<Focus>)> {
    let tx = Text::load_system().ok()?;
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tShoes\tBoot\n").unwrap());
    let mut backend = MockBackend::new(catalog, &[], Gender::Female);
    backend.game_mut().slow = false;
    let (w, r) = channel();
    let focus = Arc::new(Focus::new());
    let app = App::new(Box::new(backend), tx, Gender::Female);
    Some((Presenter::new(app, w, focus.clone(), (960, 540)), r, focus))
}

fn image(w: u32, h: u32, a: u8) -> Vec<u8> {
    (0..w * h).flat_map(|_| [0u8, 0, 0, a]).collect()
}

#[test]
fn image_shows_once_without_input_and_gives_way_to_the_menu() {
    let Some((mut p, mut r, focus)) = rig() else { return };
    let img = image(320, 180, 128);
    assert!(!p.show_image(1, 320, 180, &img), "no size reported yet: refused");
    r.report_target(320, 180);
    assert!(!p.show_image(1, 640, 360, &image(640, 360, 1)), "wrong size: refused");
    assert!(p.show_image(1, 320, 180, &img));
    assert!(r.visible() && p.image_shown());
    assert_eq!(focus.owner(10), Owner::Game, "no input taken");
    let f = r.acquire().expect("published");
    assert!(f.dirty.is_full());
    assert_eq!(f.pixels[3], 128);
    // the same key publishes nothing new
    assert!(p.show_image(1, 320, 180, &img));
    assert!(r.acquire().is_none());
    // the menu takes the canvas; the image is gone until shown again after the menu closes
    assert!(p.open(100));
    assert!(!p.image_shown());
    assert!(!p.show_image(1, 320, 180, &img), "never over the menu");
    p.tick(116, 16, &RawFrame::default());
    p.close();
    assert!(!r.visible());
    assert!(p.show_image(1, 320, 180, &img));
    assert!(r.visible());
    p.hide_image();
    assert!(!r.visible() && !p.image_shown());
    // the wheel wins too
    assert!(p.show_image(2, 320, 180, &img));
    assert!(p.open_wheel(200));
    assert!(!p.image_shown() && !p.show_image(2, 320, 180, &img));
    p.close_wheel();
    assert!(!r.visible());
}
