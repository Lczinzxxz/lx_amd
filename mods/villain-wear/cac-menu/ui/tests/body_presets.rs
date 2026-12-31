//! A character's body slider presets: added in the Character tab, put on, saved, named and deleted in the Body tab. One
//! test (the shared body state is process-global).

use std::sync::Arc;

use cac_body_pure::presets as ps;
use cac_body_pure::shared::{self, Body};
use cac_core::models::ModelCatalog;
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::model_browser::Target;
use cac_ui::text::Text;

const MANDY: u64 = 0x95460bfdb3907738;
const MODELS: &str = "# key\tmodel\tlabel\tcategory\tkind\tsources\n0x95460bfdb3907738\tcs_mandy\tMandy\tped\tnpc\tkerosene\n";

struct Rig {
    app: App,
    cv: Canvas,
}

impl Rig {
    fn step(&mut self, f: impl FnOnce(&mut Input)) {
        let mut i = Input { dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn click(&mut self, p: (f32, f32)) {
        self.step(|i| (i.mouse, i.click) = (Some(p), true));
        self.step(|_| {});
    }
    fn keys(&mut self, keys: &[Key]) {
        for k in keys {
            self.step(|i| (i.keys, i.pad) = (vec![*k], true));
        }
    }
    fn names(&self) -> Vec<String> {
        ps::lock().list.iter().map(|p| p.name.clone()).collect()
    }
}

#[test]
fn a_characters_presets_go_from_the_character_tab_to_another_body() {
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n").unwrap());
    let mut app = App::new(Box::new(MockBackend::new(catalog, &[], Gender::Female)), Text::embedded().expect("font"), Gender::Female);
    app.set_model_catalog(&ModelCatalog::from_tsv(MODELS).unwrap());
    let mut r = Rig { app, cv: Canvas::new(1920, 1080) };
    let id = cac_body_pure::SLIDERS[0].kind.ids()[0];
    r.app.set_model_browser_open(true);
    r.step(|_| {});
    assert_eq!(r.app.model_browser_target_pos(Target::AddBody), None, "body presets off: no button");
    ps::lock().enabled = true;
    r.step(|_| {});
    assert_eq!(r.app.model_browser_target_pos(Target::AddBody), None, "body sliders off: no button");
    {
        let mut s = shared::lock();
        (s.enabled, s.ready, s.female, s.own_size) = (true, true, Some(true), Some(1.0));
        s.base = vec![(id, 0.1)];
    }
    r.step(|_| {});
    let row = r.app.model_browser().visible().iter().position(|e| e.key == MANDY).unwrap();
    let at = r.app.model_browser_row_pos(row).unwrap();
    r.click(at);
    let add = r.app.model_browser_target_pos(Target::AddBody).expect("the button");
    r.click(add);
    assert!(r.names().is_empty(), "Mandy has not stood in the menu yet");
    shared::lock().bodies.push(Body { model: MANDY, female: Some(true), base: vec![(id, 0.6)], size: Some(1.0) });
    r.click(add);
    r.click(add);
    assert_eq!(r.names(), ["Mandy"], "once");
    assert!(r.app.take_browser_actions().iter().all(|a| matches!(a, cac_ui::model_browser::BrowserAction::Select(_))), "nothing else is asked of the host");
    r.app.set_model_browser_open(false);

    let tab = r.app.tab_pos(Tab::Body);
    r.click(tab);
    // Reset all, the chips, the buttons
    ps::lock().sel = None;
    r.keys(&[Key::Down, Key::Right]);
    assert_eq!(shared::lock().ov.get(id), Some(0.6), "Mandy's body is on Lucia");
    // Save this body: the name is typed at once, letters are not commands
    r.keys(&[Key::Down, Key::Accept]);
    assert_eq!(r.names(), ["Mandy", "Preset 1"]);
    assert!(r.app.search_focused(), "the hotkeys are held back");
    r.step(|i| (i.typed, i.keys) = ("Beach r".into(), vec![Key::Reset]));
    r.keys(&[Key::Backspace, Key::Accept]);
    assert_eq!(r.names(), ["Mandy", "Beach"]);
    assert!(!r.app.search_focused());
    // Rename, dropped with Esc
    r.keys(&[Key::Right, Key::Accept]);
    r.step(|i| i.typed = "x".into());
    r.keys(&[Key::Back]);
    assert_eq!(r.names(), ["Mandy", "Beach"]);
    // Delete asks once
    r.keys(&[Key::Right, Key::Accept]);
    assert_eq!(r.names().len(), 2);
    r.keys(&[Key::Accept]);
    assert_eq!(r.names(), ["Mandy"]);
    r.keys(&[Key::Accept, Key::Accept]);
    assert_eq!(r.names(), ["Mandy"], "nothing is selected any more");
}
