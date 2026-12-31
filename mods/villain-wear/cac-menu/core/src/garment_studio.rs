//! Garment Studio page state (`garment_studio = on`): what the page shows and asks, shared between the studio page
//! (cac-ui) and the DLL, which owns the background fit job (`garment_studio_logic`). Nothing here touches the game
//! or the disk: the DLL installs the source list and the job's status, the page reads them and leaves a request.

use crate::catalog::Gender;
use std::sync::{LazyLock, Mutex, MutexGuard};

/// The wardrobe item a garment is based on (the card last chosen in the wardrobe).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub item: u32,
    pub name: String,
    pub category: String,
    pub gender: Gender,
}

/// What the page asks the DLL to make. `kind` is `cac_garment::garment::Kind::key`, `sex` 1 Jason, 2 Lucia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub source: String,
    pub base: Base,
    pub kind: &'static str,
    pub sex: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Idle,
    Running(String),
    Done { name: String, notes: Vec<String> },
    Failed(String),
    /// A garment folder was removed (its label): the title still has it until it restarts.
    Removed(String),
}

/// A garment already made (a folder of `villain-wear-garments/`): `id` is its wardrobe item and `live` whether the
/// title has it this session (a garment made now is only live after the title restarts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub kit: String,
    pub label: String,
    pub id: Option<u32>,
    pub live: bool,
}

#[derive(Default)]
pub struct Shared {
    pub enabled: bool,
    /// File names in `villain-wear-garments/sources/`.
    pub sources: Vec<String>,
    pub status: Status,
    /// Left by the page, taken by the DLL.
    pub request: Option<Request>,
    /// The garments made, installed by the DLL.
    pub made: Vec<Made>,
    /// Left by the page: the folder of a garment to remove, taken by the DLL.
    pub remove: Option<String>,
    /// Left by the page: the wardrobe item of a garment to put on, taken by the wardrobe.
    pub wear: Option<u32>,
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared::default()));

pub fn lock() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the page is on the rail.
pub fn enabled() -> bool {
    lock().enabled
}

/// The kind of garment a wardrobe category is made as (`Kind::key`); None for what the studio cannot make.
pub fn kind_of_category(category: &str) -> Option<&'static str> {
    Some(match category {
        "T-Shirts & Tops" | "Shirts" | "Sweatshirts" | "Hoodies" | "Jackets & Coats" => "top",
        "Dresses & Jumpsuits" | "Bodysuits & Swimsuits" | "Coveralls & Unitards" => "full",
        "Pants" | "Shorts" | "Skirts" | "Bikini Bottoms & Leggings" | "Leggings" => "bottom",
        "Shoes" => "shoes",
        "Hats & Caps" | "Helmets" => "hat",
        "Glasses" => "glasses",
        "Bags" => "bag",
        "Vests & Gilets" => "vest",
        _ => return None,
    })
}

/// Why the Make button does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NoSources,
    NoFile,
    NoItem,
    Unsupported,
    Busy,
}

impl Why {
    pub fn text(self) -> &'static str {
        match self {
            Why::NoSources => "Put a model file in villain-wear-garments/sources/ to start.",
            Why::NoFile => "Pick the model file to make a garment from.",
            Why::NoItem => "Choose an item in the wardrobe first; the new garment is made for the same kind of clothing.",
            Why::Unsupported => "This kind of item cannot be made yet; choose a top, bottom, dress, shoes, hat, glasses, bag or vest.",
            Why::Busy => "A garment is being made; wait for it to finish.",
        }
    }
}

/// The page's own state: which source file is picked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    pub sel: Option<usize>,
    pub scroll: f32,
}

impl Panel {
    /// Keeps the pick valid when the list changed under it.
    pub fn settle(&mut self, s: &Shared) {
        if self.sel.is_some_and(|i| i >= s.sources.len()) {
            self.sel = None;
        }
    }

    pub fn pick(&mut self, s: &Shared, i: usize) {
        if i < s.sources.len() {
            self.sel = if self.sel == Some(i) { None } else { Some(i) };
        }
    }

    pub fn busy(s: &Shared) -> bool {
        s.request.is_some() || matches!(s.status, Status::Running(_))
    }

    /// The request the page would make now, or why it cannot. `body`: the character on screen (for an item both
    /// bodies wear).
    pub fn request(&self, s: &Shared, base: Option<&Base>, body: Gender) -> Result<Request, Why> {
        if s.sources.is_empty() {
            return Err(Why::NoSources);
        }
        if Self::busy(s) {
            return Err(Why::Busy);
        }
        let file = self.sel.and_then(|i| s.sources.get(i)).ok_or(Why::NoFile)?;
        let base = base.ok_or(Why::NoItem)?;
        let kind = kind_of_category(&base.category).ok_or(Why::Unsupported)?;
        let who = if base.gender == Gender::Any { body } else { base.gender };
        Ok(Request { source: file.clone(), base: base.clone(), kind, sex: if who == Gender::Female { 2 } else { 1 } })
    }

    /// Make pressed: leaves the request for the DLL.
    pub fn start(&mut self, s: &mut Shared, base: Option<&Base>, body: Gender) -> Result<(), Why> {
        let r = self.request(s, base, body)?;
        s.status = Status::Running("starting".into());
        s.request = Some(r);
        Ok(())
    }

    /// Wear pressed on garment `i` of the list: leaves the item for the wardrobe. Only a garment the title has.
    pub fn wear(&self, s: &mut Shared, i: usize) -> bool {
        match s.made.get(i) {
            Some(Made { id: Some(id), live: true, .. }) => {
                s.wear = Some(*id);
                true
            }
            _ => false,
        }
    }

    /// Remove pressed on garment `i`: leaves its folder name for the DLL, which deletes it.
    pub fn remove(&self, s: &mut Shared, i: usize) -> bool {
        match s.made.get(i) {
            Some(m) if s.remove.is_none() && !Self::busy(s) => {
                s.remove = Some(m.kit.clone());
                true
            }
            _ => false,
        }
    }

    /// The line under the button: the job's progress, result or error, else why Make does nothing.
    pub fn line(&self, s: &Shared, base: Option<&Base>, body: Gender) -> (String, bool) {
        match &s.status {
            Status::Running(step) => (format!("Making the garment: {step}."), false),
            Status::Done { name, notes } => {
                let more = match notes.as_slice() {
                    [] => String::new(),
                    [n] => format!(" Note: {n}."),
                    [n, rest @ ..] => format!(" Note: {n}. {} more.", rest.len()),
                };
                (format!("Made {name}. It can be worn after the title restarts.{more}"), false)
            }
            Status::Failed(e) => (format!("Could not make it: {e}"), true),
            Status::Removed(l) => (format!("Removed {l}. It is gone after the title restarts."), false),
            Status::Idle => match self.request(s, base, body) {
                Ok(_) => ("Ready.".into(), false),
                Err(w) => (w.text().into(), false),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(cat: &str, g: Gender) -> Base {
        Base { item: 0x4336a5cf, name: "Casual Tank Top #75".into(), category: cat.into(), gender: g }
    }
    fn shared(n: usize) -> Shared {
        Shared { enabled: true, sources: (0..n).map(|i| format!("f{i}.glb")).collect(), ..Default::default() }
    }

    #[test]
    fn every_wardrobe_clothing_category_maps_and_others_do_not() {
        assert_eq!(kind_of_category("T-Shirts & Tops"), Some("top"));
        assert_eq!(kind_of_category("Dresses & Jumpsuits"), Some("full"));
        assert_eq!(kind_of_category("Skirts"), Some("bottom"));
        assert_eq!(kind_of_category("Shoes"), Some("shoes"));
        assert_eq!(kind_of_category("Tattoos"), None);
        assert_eq!(kind_of_category("Hairstyles"), None);
    }

    #[test]
    fn make_needs_a_file_and_an_item_and_says_which() {
        let mut p = Panel::default();
        let mut s = shared(0);
        let b = base("T-Shirts & Tops", Gender::Male);
        assert_eq!(p.request(&s, Some(&b), Gender::Male), Err(Why::NoSources));
        s = shared(2);
        assert_eq!(p.request(&s, Some(&b), Gender::Male), Err(Why::NoFile));
        p.pick(&s, 1);
        assert_eq!(p.request(&s, None, Gender::Male), Err(Why::NoItem));
        assert_eq!(p.request(&s, Some(&base("Tattoos", Gender::Any)), Gender::Male), Err(Why::Unsupported));
        let r = p.request(&s, Some(&b), Gender::Male).unwrap();
        assert_eq!((r.source.as_str(), r.kind, r.sex), ("f1.glb", "top", 1));
    }

    #[test]
    fn the_body_comes_from_the_item_or_the_character_for_both_body_items() {
        let mut p = Panel::default();
        let s = shared(1);
        p.pick(&s, 0);
        assert_eq!(p.request(&s, Some(&base("Shoes", Gender::Female)), Gender::Male).unwrap().sex, 2);
        assert_eq!(p.request(&s, Some(&base("Shoes", Gender::Any)), Gender::Female).unwrap().sex, 2);
        assert_eq!(p.request(&s, Some(&base("Shoes", Gender::Any)), Gender::Male).unwrap().sex, 1);
    }

    #[test]
    fn start_leaves_one_request_and_refuses_a_second_until_done() {
        let mut p = Panel::default();
        let mut s = shared(1);
        p.pick(&s, 0);
        let b = base("Hats & Caps", Gender::Any);
        assert!(p.start(&mut s, Some(&b), Gender::Male).is_ok());
        assert!(matches!(s.status, Status::Running(_)) && s.request.is_some());
        assert_eq!(p.start(&mut s, Some(&b), Gender::Male), Err(Why::Busy));
        s.request = None; // the DLL took it; still running
        assert_eq!(p.request(&s, Some(&b), Gender::Male), Err(Why::Busy));
        s.status = Status::Failed("no mesh".into());
        assert!(p.line(&s, Some(&b), Gender::Male).1, "an error is shown as one");
        s.status = Status::Idle;
        assert!(p.start(&mut s, Some(&b), Gender::Male).is_ok(), "a finished or failed job can be followed by another");
    }

    #[test]
    fn a_pick_toggles_and_falls_back_when_the_list_shrinks() {
        let mut p = Panel::default();
        let s = shared(3);
        p.pick(&s, 2);
        assert_eq!(p.sel, Some(2));
        p.pick(&s, 2);
        assert_eq!(p.sel, None);
        p.pick(&s, 9);
        assert_eq!(p.sel, None);
        p.pick(&s, 2);
        p.settle(&shared(2));
        assert_eq!(p.sel, None);
    }

    #[test]
    fn the_line_reports_progress_result_and_error() {
        let p = Panel::default();
        let mut s = shared(1);
        s.status = Status::Running("fitting to the body".into());
        assert!(p.line(&s, None, Gender::Male).0.contains("fitting to the body"));
        s.status = Status::Done { name: "gabc".into(), notes: vec![] };
        assert!(p.line(&s, None, Gender::Male).0.contains("gabc"));
        s.status = Status::Done { name: "gabc".into(), notes: vec!["a".into(), "b".into(), "c".into()] };
        assert!(p.line(&s, None, Gender::Male).0.ends_with("Note: a. 2 more."));
        s.status = Status::Failed("the title's own files are missing".into());
        let (t, bad) = p.line(&s, None, Gender::Male);
        assert!(bad && t.contains("missing"));
    }

    #[test]
    fn wear_needs_a_live_garment_and_remove_a_free_studio() {
        let p = Panel::default();
        let mut s = shared(0);
        s.made = vec![
            Made { kit: "gaaa".into(), label: "A".into(), id: Some(0xFFFB_5001), live: true },
            Made { kit: "gbbb".into(), label: "B".into(), id: Some(0xFFFB_5002), live: false },
        ];
        assert!(p.wear(&mut s, 0) && s.wear == Some(0xFFFB_5001));
        s.wear = None;
        assert!(!p.wear(&mut s, 1) && !p.wear(&mut s, 2) && s.wear.is_none(), "a garment made this session is not in the title yet");
        assert!(p.remove(&mut s, 1) && s.remove.as_deref() == Some("gbbb"));
        assert!(!p.remove(&mut s, 0), "one removal at a time");
        s.remove = None;
        s.status = Status::Running("fitting".into());
        assert!(!p.remove(&mut s, 0), "not while a garment is being made");
    }
}
