use super::*;
use std::sync::{Arc, Mutex};
use cac_core::Catalog;

struct SpyBackend {
    inner: crate::mock::MockBackend,
    hovers: Arc<Mutex<Vec<Piece>>>,
}

impl Backend for SpyBackend {
    fn catalog(&self) -> &Arc<Catalog> {
        self.inner.catalog()
    }
    fn send(&mut self, input: TryOnInput) {
        if let TryOnInput::Hover(p) = input {
            self.hovers.lock().unwrap().push(p);
        }
        self.inner.send(input);
    }
    fn advance(&mut self, dt_ms: u32) {
        self.inner.advance(dt_ms);
    }
    fn view(&self) -> View {
        self.inner.view()
    }
    fn set_committed(&mut self, look: Appearance) {
        self.inner.set_committed(look);
    }
    fn try_save(&mut self) -> Result<Appearance, cac_core::SaveWait> {
        self.inner.try_save()
    }
    fn controls(&self) -> Controls {
        self.inner.controls()
    }
    fn controls_mut(&mut self) -> &mut dyn crate::backend::ControlsApi {
        self.inner.controls_mut()
    }
}

#[test]
fn no_card0_auto_preview_on_open_reopen_or_tab_switch() {
    // tab switches leave the eye and face pages, which clear their shared hover state
    let _body_guard = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tsv = "\
11110001\tF\tJackets & Coats\tLeather Jacket\tBlack\tkerosene
11110002\tF\tJackets & Coats\tDenim Jacket\tBlue\tkerosene
22220001\tF\tHats\tLucia Hat\tRed\tkerosene
33330001\tF\tEyewear\tShades\tBlack\tkerosene
";
    let cat = Arc::new(Catalog::from_tsv(tsv).expect("tsv"));
    let hovers = Arc::new(Mutex::new(Vec::new()));
    let spy = SpyBackend { inner: crate::mock::MockBackend::new(cat, &[], Gender::Female), hovers: hovers.clone() };
    let mut app = App::new(Box::new(spy), Text::embedded().expect("font"), Gender::Female);
    let (w, h, scale) = (1920.0, 1080.0, 1.0);

    // Frame 1: open with no mouse yet -> must NOT clear hover_hold or emit Hover.
    app.update(&Input { dt_ms: 16, ..Input::default() }, w, h, scale);
    assert!(hovers.lock().unwrap().is_empty(), "no hover on initial open with mouse=None");

    // Frame 2: pointer appears resting over Card 0 -> hover_hold anchors here, still no Hover.
    let card0 = app.geo.cards.first().expect("card 0 laid out").1;
    let c0 = (card0.x + card0.w / 2.0, card0.y + card0.h / 2.0);
    app.update(&Input { mouse: Some(c0), dt_ms: 16, ..Input::default() }, w, h, scale);
    app.update(&Input { mouse: Some(c0), dt_ms: 200, ..Input::default() }, w, h, scale);
    assert!(hovers.lock().unwrap().is_empty(), "no hover while pointer rests on Card 0 after open");

    // Switch tabs via pad (Clothing -> Headwear -> Accessories -> Clothing): still no Hover.
    app.update(&Input { keys: vec![Key::TabNext, Key::Accept], pad: true, dt_ms: 16, ..Input::default() }, w, h, scale);
    app.update(&Input { dt_ms: 200, ..Input::default() }, w, h, scale);
    app.update(&Input { keys: vec![Key::TabNext, Key::Accept], pad: true, dt_ms: 16, ..Input::default() }, w, h, scale);
    app.update(&Input { dt_ms: 200, ..Input::default() }, w, h, scale);
    app.update(&Input { keys: vec![Key::TabPrev, Key::Accept], pad: true, dt_ms: 16, ..Input::default() }, w, h, scale);
    app.update(&Input { keys: vec![Key::TabPrev, Key::Accept], pad: true, dt_ms: 16, ..Input::default() }, w, h, scale);
    app.update(&Input { dt_ms: 200, ..Input::default() }, w, h, scale);
    assert!(hovers.lock().unwrap().is_empty(), "no hover on tab switch");

    // Intentional pad move onto a real garment card in Clothing arms preview.
    app.update(&Input { keys: vec![Key::Right], pad: true, dt_ms: 16, ..Input::default() }, w, h, scale);
    assert!(!hovers.lock().unwrap().is_empty(), "intentional pad move onto garment card should preview");

    // Close and reopen: pad_grid_armed and hover_hold reset, so reopening emits no Hover.
    hovers.lock().unwrap().clear();
    app.on_close();
    app.update(&Input { dt_ms: 16, ..Input::default() }, w, h, scale);
    app.update(&Input { mouse: Some(c0), dt_ms: 200, ..Input::default() }, w, h, scale);
    assert!(hovers.lock().unwrap().is_empty(), "no hover after close and reopen");
}
