//! The studio interface: state, input, layout and hit testing. Drawing is in `draw.rs` and `viewport.rs`.
//!
//! One frame: read the backend's view, lay everything out (`Geo`, in design units), find what is under the
//! pointer or the focus, turn input into backend inputs and look edits, ease animations by real time (never by
//! frame count), then draw. The interface never touches the game: it sends `TryOnInput`s and reads a `View`.
//!
//! Try-on: the piece under the pointer (or the focused card) is sent as `Hover`, leaving sends `HoverEnd`;
//! the session debounces and cancels stale requests. A or a click keeps it (`Commit`), B or a right click
//! discards, holding X compares. A click on a card whose preview is still loading waits for it, then commits.

use std::cell::{Ref, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cac_core::camera::{CameraConventions, CameraInput, CameraKeys, ViewPreset};
use cac_core::models::{Kind, Level, Mechanism, ModelCatalog, Protagonist as ModelProtagonist};
use cac_core::presenter::{CharacterBounds, Protagonist, Readout, StagePresenter, StudioArea};
use cac_core::world::CameraMode;
use cac_core::{Appearance, Environment, Gender, Piece, TryOnInput, TryOnStatus};

use crate::backend::{Backend, Controls, HookState, View, WardrobeMode};
use crate::camera_ui::{self, CameraAction, CameraWidget};
use crate::environment::EntryRefusal;
use crate::model_confirm::{self, ConfirmButton};
use crate::model_browser::{AppearanceStateView, BrowserAction, BrowserKey, BrowserLayout, ModelBrowser, ModelBrowserView, PendingOp, Target as BrowserTarget};
use crate::studio_panel::{PanelAction, PanelKey, PanelLayout, StudioPanel, Target};
use crate::target_select::{self as ts, Choice, Confirm, TargetAsk, TargetView};
use crate::world_status::WorldStatusView;
use crate::canvas::{Canvas, Color, Rect};
use crate::gfx::Gfx;
use crate::icons::Icon;
use crate::models::{self, Area, Model};
use crate::text::{Text, Weight};
use crate::theme::*;

mod accessors;
mod actions;
mod camera;
mod frame;
mod helpers;
mod input;
mod layout;
mod looks;
mod model_pick;
mod nav;
mod studio;
mod target_menu;

pub use camera::*;
pub use helpers::*;
pub use model_pick::*;

#[cfg(test)]
mod auto_preview_tests;
#[cfg(test)]
mod dye_hsv_tests;
#[cfg(test)]
mod saved_looks_tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Character,
    Body,
    /// Skin tone swatches and sliders (owner 12-17: its own tab after Body; on the rail while `skin_tone = on`).
    Skin,
    Face,
    /// The eye colour and the eye sliders (owner 12-13: its own tab under Face).
    Eyes,
    Hair,
    /// Dedicated Makeup & Nails tab (combinable Lipstick/Eyeshadow/Eyeliner/Blush/Brows/Lashes/Makeup + Fingernails/Toenails).
    Makeup,
    Clothing,
    Headwear,
    Accessories,
    Tattoos,
    Looks,
    /// Animations on the preview copy (anims_panel; findings/CN-animations-and-wheel.md).
    Animations,
    /// External add-on tab (`cac_core::addon`): shown on the rail only when an add-on is loaded and passes its gate.
    Addon,
    /// Furry and mascot items (owner 12-11): exactly the items of villain-wear-furry.tsv (a group by id, the items keep
    /// their categories); on the rail once the host gave the list (`set_fur`).
    Fur,
    /// Garment Studio (garment_panel; on the rail only while `garment_studio = on`).
    Garment,
    /// Villain-Voice pack switcher (voice_panel; shown on the rail only when VillainVoice is installed).
    Voice,
    /// Options (settings_panel; cac_core::menu_settings, owner 12-11): last on the rail.
    Settings,
}

/// Height kept under the tabs for the controller note (LB / RB).
pub const RAIL_NOTE_H: f32 = 96.0;

pub const TABS: [(Tab, &str, Icon); 18] = [
    (Tab::Character, "Character", Icon::Character),
    (Tab::Body, "Body", Icon::Body),
    (Tab::Skin, "Skin", Icon::Skin),
    (Tab::Face, "Face", Icon::Face),
    (Tab::Eyes, "Eyes", Icon::Eye),
    (Tab::Hair, "Hair", Icon::Hair),
    (Tab::Makeup, "Makeup & Nails", Icon::Makeup),
    (Tab::Clothing, "Clothing", Icon::Clothing),
    (Tab::Headwear, "Headwear", Icon::Hat),
    (Tab::Accessories, "Accessories", Icon::Watch),
    (Tab::Tattoos, "Tattoos", Icon::Tattoo),
    (Tab::Fur, "Fur", Icon::Mask),
    (Tab::Looks, "Saved outfits", Icon::Looks),
    (Tab::Animations, "Animations", Icon::Dance),
    (Tab::Voice, "Voice", Icon::Character),
    (Tab::Addon, "Add-on", Icon::Body),
    (Tab::Garment, "Garment Studio", Icon::Clothing),
    (Tab::Settings, "Settings", Icon::Gear),
];

/// Which names the controller's buttons are shown with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PadStyle {
    #[default]
    Xbox,
    PlayStation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadButton {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    View,
    /// Start (Xbox Menu, PlayStation Options).
    Menu,
    Ls,
    Rs,
    Up,
    Down,
    Left,
    Right,
}

/// The printed name of a controller button for the pad in use.
pub fn pad_label(style: PadStyle, b: PadButton) -> &'static str {
    match (style, b) {
        (PadStyle::Xbox, PadButton::A) => "A",
        (PadStyle::Xbox, PadButton::B) => "B",
        (PadStyle::Xbox, PadButton::X) => "X",
        (PadStyle::Xbox, PadButton::Y) => "Y",
        (PadStyle::Xbox, PadButton::Lb) => "LB",
        (PadStyle::Xbox, PadButton::Rb) => "RB",
        (PadStyle::Xbox, PadButton::Lt) => "LT",
        (PadStyle::Xbox, PadButton::Rt) => "RT",
        (PadStyle::Xbox, PadButton::View) => "View",
        (PadStyle::Xbox, PadButton::Menu) => "Menu",
        (PadStyle::PlayStation, PadButton::A) => "Cross",
        (PadStyle::PlayStation, PadButton::B) => "Circle",
        (PadStyle::PlayStation, PadButton::X) => "Square",
        (PadStyle::PlayStation, PadButton::Y) => "Triangle",
        (PadStyle::PlayStation, PadButton::Lb) => "L1",
        (PadStyle::PlayStation, PadButton::Rb) => "R1",
        (PadStyle::PlayStation, PadButton::Lt) => "L2",
        (PadStyle::PlayStation, PadButton::Rt) => "R2",
        (PadStyle::PlayStation, PadButton::View) => "Create",
        (PadStyle::PlayStation, PadButton::Menu) => "Options",
        (PadStyle::Xbox, PadButton::Ls) => "LS",
        (PadStyle::Xbox, PadButton::Rs) => "RS",
        (PadStyle::PlayStation, PadButton::Ls) => "L3",
        (PadStyle::PlayStation, PadButton::Rs) => "R3",
        (_, PadButton::Up) => "Up",
        (_, PadButton::Down) => "Down",
        (_, PadButton::Left) => "Left",
        (_, PadButton::Right) => "Right",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Mouse,
    Pad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    /// A / Enter.
    Accept,
    /// B / Esc.
    Back,
    Search,
    TabNext,
    TabPrev,
    CatPrev,
    CatNext,
    VarPrev,
    VarNext,
    Undo,
    Redo,
    Save,
    Backspace,
    Reset,
    /// Toggle "Fits my body" (the filter row's toggle).
    Fits,
    /// Jump to the category chips from anywhere in the grid, and back (Y): no scrolling up to change category.
    Categories,
    /// Moves the keyboard / pad focus between the studio panel (when open), the camera buttons (when live) and
    /// the wardrobe browser. The host maps a key (and a pad button) to it.
    StudioFocus,
    /// Wear the look on the player (held Start, Shift + backslash): opens the confirm card first, never acts at once.
    Wear,
    /// Del: the chosen chip's None card (everything of that kind off; Modmee ui2). Home (`Reset`) is its Default card.
    ClearKind,
}

/// Where keyboard and pad navigation goes while the studio is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    Browser,
    Panel,
    Camera,
}

#[derive(Clone, Debug, Default)]
pub struct Input {
    /// Pointer in canvas pixels; `None` when the pointer is away or not ours.
    pub mouse: Option<(f32, f32)>,
    pub click: bool,
    pub right_click: bool,
    /// Wheel notches, positive = down.
    pub wheel: f32,
    pub keys: Vec<Key>,
    pub typed: String,
    /// X (or C on the keyboard) is held: compare with the look from before.
    pub compare_held: bool,
    pub dt_ms: u32,
    /// True when this frame's input came from a controller or the keyboard.
    pub pad: bool,
    /// The primary button is held (not an edge). Needed for drag-orbit and held zoom buttons.
    pub mouse_down: bool,
    /// The secondary and middle buttons are held (levels, not edges). Not used for the camera yet.
    pub right_down: bool,
    pub middle_down: bool,
    /// Middle click (edge): resets the camera when the pointer is over the stage.
    pub middle_click: bool,
    /// Keyboard camera keys held this frame (the host maps its keys; the arrow keys stay navigation). They only
    /// act while the camera widget has the keyboard / pad focus.
    pub cam_keys: CameraKeys,
    /// Right stick, -1..1 (x right, y up) and trigger zoom -1..1 (positive zooms in). The host applies the dead
    /// zone (`cac_input_pure::shape`); the stick acts whenever the camera is live, the trigger zoom only while
    /// the camera widget has the focus (the triggers also step categories in the browser).
    pub cam_stick: (f32, f32),
    pub cam_trigger: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    Undo,
    Redo,
    Reset,
    Clean,
    Save,
    /// Wear the look on the player (after the confirm card). The menu only asks; the host does it (`take_wear`).
    Wear,
    /// A random hairstyle, hair colour, top, bottom and shoes (`App::random_look`).
    RandomLook,
    /// A random character in its own look (`App::random_character`).
    RandomCharacter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookAct {
    Apply,
    Overwrite,
    Delete,
    New,
    /// The card capture's photo spot = where the player stands now (the host saves it, `take_photo_spot`).
    #[cfg(feature = "testkit")]
    PhotoSpot,
    /// Export the chosen saved look (or the current look) as one shared character file (the host writes it,
    /// `take_export`; cac_core::impex, ported from Modmee).
    Export,
    /// List the shared character files as look cards (the host reads them, `take_import` then `add_shared`).
    Import,
    /// Copy a bug report (version, host, lead, worn items, log tail) to the clipboard (the host does it, `take_bug_report`).
    BugReport,
    /// Move the chosen saved look one place up the list.
    MoveUp,
    /// Move the chosen saved look one place down the list.
    MoveDown,
    /// Spawn the chosen saved look's person, dressed in it (the host does it, `take_spawn`).
    Spawn,
    /// Type a new name for the chosen saved look (Enter keeps it, Esc drops it).
    Rename,
    /// Load the save's own look with nothing of Villain Wear's (pressed twice); Wear puts it on.
    FullReset,
    /// The targeted person wears the chosen saved look (the host does it, `take_dress_target`).
    DressTarget,
    /// Opens the wardrobe slots of the title (the host reads them, `take_wardrobe_read` then `set_wardrobe_slots`).
    Wardrobe,
    /// One wardrobe slot (0-based): pressed twice, it saves the look there (`take_wardrobe_save`).
    WardSlot(usize),
}

/// One slot of the title's wardrobe as the host read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WardSlot {
    Free,
    /// Holds an outfit of this many pieces.
    Used(usize),
    /// In use by the title; never written.
    Locked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Search,
    Chips,
    Toggles,
    Wear,
    Grid,
    /// The variation strip of the focused card (keyboard and pad): Left / Right choose a variation (it is tried on),
    /// Up / Down change row (Up from the first row returns to the grid), A keeps it, B returns to the grid.
    Variants,
    /// The top bar's Undo / Redo / Reset / Save look (keyboard and pad): `zone_idx` indexes `geo.btns` (Save first, the
    /// rightmost); Left / Right move along the bar, Down goes to the search, A presses.
    TopBar,
}

static VERSION: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// The release the host ships (its Cargo version), drawn under the title in the top bar; set once at load.
pub fn set_version(v: &'static str) {
    let _ = VERSION.set(v);
}

/// The release set by the host, if any.
pub fn version() -> Option<&'static str> {
    VERSION.get().copied()
}

/// The look controls of the Character and Looks screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ctl {
    ModToggle,
    LookPick(usize),
    /// Compact look stepper used when a model has many outfits (>10), replacing a multi-page number grid.
    LookStepper,
    Wardrobe(WardrobeMode),
    SaveOutfit,
    PutOn,
    ClearOutfit,
    /// Opens the model browser (Character screen).
    Models,
    /// Opens the studio panel (Character screen; only while the host enabled the entry, `set_studio_entry_enabled`).
    Studio,
    /// Who the menu edits (Character screen, owner 12-11): Me / Nearest NPC / Create NPC.
    Target(Choice),
    /// The button under the selector: Edit Jason / Lucia, Keep NPC, Play as NPC, Back to the lead.
    TargetAction(ts::Action),
    /// An option row on the Character screen (index into `menu_settings::DEFS`): Swap places, the leads' fighting
    /// moves, Keep It On, Match Body.
    Option(usize),
    /// The walking style row on the Character screen (only while `walk_style` is on).
    Walk,
    /// Saved-look action buttons (Apply / Update / Delete / New / PhotoSpot / Export / Import) on Tab::Looks.
    LookBtn(LookAct),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Ctl(Ctl),
    /// "+N more" / "Show less" under Wearing now.
    WearMore,
    Strip,
    ClearSearch,
    /// The "x" at the right end of the search box while it holds text: empties the text only.
    SearchX,
    GarmentDyeBtn,
    NewLook,
    None,
    Tab(usize),
    Chip(usize),
    Toggle(usize),
    Search,
    Card(usize),
    /// A variation chip on a card: (result index, variation index).
    CardChip(usize, usize),
    /// The "Zones" colourway picker button on a Fur tab card (result index).
    CardZones(usize),
    Swatch(usize),
    /// A wear style in the open strip's Style row (findings/CS-wear-styles.md): the style's index for the shown item.
    Style(usize),
    /// The "Zones" colour picker button inside the open Variations/Styles strip (gamepad + mouse).
    StripZones,
    /// The category row's scroll buttons: -1 back, +1 on.
    ChipScroll(i8),
    Wear(Piece),
    Btn(Btn),
    Look(usize),
    LookBtn(LookAct),
    Panel,
    /// A camera widget button (only while the studio is active).
    Cam(CameraAction),
    /// Anywhere inside the open studio panel: it wins over the camera widget, the stage drag and everything else.
    StudioPanel,
    /// Anywhere inside the open model browser (it covers the same dock as the studio panel and wins over everything behind).
    ModelBrowser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Active,
    Good,
    Warn,
    Bad,
}

/// What the static base layer depends on: canvas size, scale, overlay mode, and the rail, panel and centre rects.
pub(crate) type BaseKey = (u32, u32, u32, bool, Rect, Rect, Rect);

#[derive(Clone, Debug, Default)]
pub struct Geo {
    pub w: f32,
    pub h: f32,
    pub rail: Rect,
    pub panel: Rect,
    pub centre: Rect,
    pub tabs: Vec<Rect>,
    pub btns: Vec<(Btn, Rect)>,
    pub search: Rect,
    pub garment_dye_btn: Option<Rect>,
    pub chips_clip: Rect,
    pub chips: Vec<(usize, Rect)>,
    pub toggles: Vec<Rect>,
    pub count: Rect,
    pub wear_label: Option<Rect>,
    pub wear: Vec<(Piece, Rect)>,
    pub grid: Rect,
    pub cards: Vec<(usize, Rect)>,
    pub cols: usize,
    pub card_h: f32,
    pub content_h: f32,
    pub strip: Option<Rect>,
    pub swatches: Vec<(usize, Rect)>,
    pub looks: Vec<Rect>,
    pub look_btns: Vec<(LookAct, Rect)>,
    pub chips_total_w: f32,
    /// The category row's scroll buttons (owner 2026-12-10: always shown when the row is wider than the panel).
    pub chip_prev: Option<Rect>,
    pub chip_next: Option<Rect>,
    pub wear_more: Option<(usize, Rect)>,
    pub empty_btns: Vec<Rect>,
    /// The model the strip was laid out for (the strip may change model after layout, before drawing).
    pub strip_model: Option<usize>,
    /// The grid row the open strip sits under, and the height it adds below that row (strip and gap).
    pub strip_row: Option<usize>,
    pub strip_extra: f32,
    /// The strip's section headings: (patterns?, where the heading goes).
    pub strip_heads: Vec<(bool, Rect)>,
    /// The strip's Style row: the item it is for, its heading and one pill per style (style index, rect).
    pub style_item: Option<u32>,
    pub style_head: Option<Rect>,
    pub styles: Vec<(usize, Rect)>,
    /// The "Zones" button inside the open strip (next to Styles/Variations) for gamepad + mouse access.
    pub strip_zones: Option<Rect>,
    /// The variation chips on visible cards: (result index, variation index, chip rect; the chip is the inscribed circle).
    pub card_chips: Vec<(usize, usize, Rect)>,
    /// Variations not shown on a visible card's chip row: (result index, how many, where the "+N" goes).
    pub card_more: Vec<(usize, usize, Rect)>,
    /// Zone colourway picker buttons on visible Fur tab cards: (result index, button rect).
    pub card_zones: Vec<(usize, Rect)>,
    pub ctl: Vec<(Ctl, Rect)>,
}

pub struct App {
    pub(crate) backend: Box<dyn Backend>,
    pub(crate) tx: Option<Text>,
    pub(crate) models: Vec<Model>,
    /// Item imagery baked by `tools/thumbs/bake.py` (local, never shipped); `None` = glyphs and procedural chips.
    pub(crate) thumbs: Option<Arc<crate::thumbs::Atlas>>,
    pub tab: Tab,
    pub(crate) category: Option<String>,
    pub(crate) search: String,
    pub(crate) search_focus: bool,
    /// The rail's highlighted tab (keyboard and pad, owner 12-17): Tab / LB / RB move it, Enter / A opens it.
    pub(crate) rail_pick: Option<Tab>,
    pub(crate) fits_body: bool,
    cross_body_hair: bool,
    /// Items the game itself refuses for the loaded body (its fit lookup, from the DLL): hidden by "Fits my body".
    refused: std::collections::HashSet<u32>,
    pub(crate) in_look: bool,
    pub(crate) show_unnamed: bool,
    /// The camera buttons under the character are drawn and hit (`CAMERA_WIDGET_SHOWN` by default: off).
    pub camera_widget_shown: bool,
    host_worn: Option<HashSet<u32>>,
    /// Live worn `(item, pack)` pairs from the host (set via `set_host_worn_pairs`).
    host_pairs: Option<Vec<Piece>>,
    /// `equipped_items` result, built on first use after any change to its inputs (host_worn, the view's committed
    /// look, wear_pending): every write to those calls `drop_equipped_cache`.
    equipped_cache: RefCell<Option<Arc<HashSet<u32>>>>,
    /// Outfit cards whose look is the host's current base (shown as worn; never a piece).
    host_outfits: HashSet<u32>,
    /// A model other than a player rig is played (a story or ambient character swapped in): it takes none of the player
    /// catalog's clothing (run 38, Raul: jacket, hair and colour came back missing after every apply), only its own looks.
    foreign_model: bool,
    /// The own outfits a Random character tried on its new character, latest last (`random_own_outfit`).
    random_outfit_tried: Vec<u32>,
    /// See `set_random_pool`.
    random_pool: Vec<u64>,
    /// A Random character press that came while a character change ran: it goes again once that change ends (owner
    /// 12-17: the press was dropped and had to be made twice).
    random_queued: bool,
    /// Random character changed the model and no Wear kept it since: closing without Wear switches back
    /// (`take_model_revert`).
    model_tried: bool,
    model_revert: bool,
    /// Random look: worn pieces still to be dyed their palette colour once the preview copy wears them, and until when.
    random_dyes: (Vec<(u32, [u8; 3])>, u64),
    /// The top bar button pressed last and when (`now`): drawn pressed in, then lit for a second (owner 12-17).
    pub(crate) btn_flash: Option<(Btn, u64)>,
    /// Wear was used since the menu opened (Reset then also puts the player's starting outfit back).
    pub wore_this_session: bool,
    /// Items the host chose to hide (`set_hidden_items`: the shipped unwearable list, merged styles): their cards are hidden
    /// unless unnamed items are shown too (owner 12-10 run 11: "a lot of broken masks").
    hidden: std::collections::HashSet<u32>,
    /// Pieces Random leaves out (`set_random_skip`).
    random_skip: std::collections::HashSet<u32>,
    pub(crate) results: Vec<usize>,
    pub(crate) cats: Vec<(String, usize)>,
    dirty: bool,
    pub(crate) scroll: f32,
    scroll_target: f32,
    /// The grid's scrollbar is being dragged: where in the thumb it was taken (canvas units from its top).
    sb_drag: Option<f32>,
    pub(crate) chip_scroll: f32,
    /// The tab was just opened and has not been given its first chip yet (applied by `rebuild` once the chips exist).
    default_chip: bool,
    /// What the page screens last scrolled to follow: (focused control, selected look, tab).
    page_follow: (Option<Ctl>, usize, Tab),
    pub(crate) focus: usize,
    /// True once the user has moved pad focus in the current grid (prevents auto-previewing Card 0 on Wear open / tab switch).
    pad_grid_armed: bool,
    pub(crate) device: Device,
    /// R3 on a selected colour wheel: the sticks turn the camera instead of the wheel.
    pub(crate) wheel_cam: bool,
    pub(crate) pad_style: PadStyle,
    pub(crate) toggle_key: Option<String>,
    pub(crate) toggle_pad: Vec<PadButton>,
    pub(crate) hit: Hit,
    pub(crate) strip_for: Option<usize>,
    variant_sel: HashMap<usize, usize>,
    /// Cards with hidden variations taken out (`prune_hidden_variations`): their whole models, by index, to put back.
    pruned: HashMap<usize, models::Model>,
    /// The wear style chosen per card (model index -> variant), for every variation that offers it
    /// (findings/CS-wear-styles.md). Cleared with the chosen variations.
    style_sel: HashMap<usize, u32>,
    /// The pad's focus in the strip's Style row (a style index), None = on the variations.
    pub(crate) style_focus: Option<usize>,
    /// The pad's focus is on the strip's "Zones" button.
    pub(crate) zones_focus: bool,
    /// Where the pointer was when the strip opened, closed or switched: until it moves, what lies under it is not tried
    /// on (the cards under a still pointer may have moved). Canvas pixels.
    hover_hold: Option<(f32, f32)>,
    /// The pointer position of the previous update: a real move (not a still pointer) hands input to the mouse.
    last_pointer: Option<(f32, f32)>,
    /// How far above its top the grid may rest (0 or less): a strip closing above a card at the top of the grid is
    /// absorbed here so the card stays put; the next wheel scroll or list change glides it back to 0.
    scroll_floor: f32,
    /// The Body screen's sliders (`body_shape = on`; shown only while `body_panel::enabled()`).
    pub(crate) body_sliders: crate::body_panel::BodyPanel,
    /// The Skin tab's swatches and sliders (`skin_tone = on`; shown only while `body_panel::skin_enabled()`).
    pub(crate) skin_sliders: crate::body_panel::BodyPanel,
    /// `capture_cache::state_key` the grid was last decided with (clothing without a capture is hidden).
    capture_seen: (usize, u64, u64),
    /// The Face screen's sliders (`face_sculpt = on`; shown only while `face_panel::enabled()`).
    pub(crate) face_sliders: crate::face_panel::FacePanel,
    /// The Eyes screen: eye colour and the Eyes section's sliders.
    pub(crate) eye_sliders: crate::face_panel::FacePanel,
    /// The Hair tab's "Any colour" chip: colour wheel (`hair_colour = on`; findings/DY-hair-colour.md).
    pub(crate) hair_colour: crate::hair_colour_panel::HairColourPanel,
    pub(crate) garment_dye: crate::garment_dye_panel::GarmentDyePanel,
    garment_dye_open: bool,
    last_clothing_item: Option<u32>,
    pub(crate) grillz_color: crate::grillz_color_panel::GrillzColorPanel,
    /// External add-on customizer panel (spectrum wheel + preset swatches + 3 sliders).
    pub(crate) addon_panel: crate::addon_panel::AddonPanel,
    /// The Fur tab's per-card zone colourway picker panel (findings/DX-colour-zones-live.md).
    pub(crate) fur_colour: crate::fur_colour_panel::FurColourPanel,
    /// The Animations screen (plays on the preview copy).
    pub(crate) anims: crate::anims_panel::AnimsPanel,
    /// The Garment Studio page (`garment_studio = on`).
    pub(crate) garment: crate::garment_panel::GarmentPanel,
    /// The Settings tab (settings_panel).
    pub(crate) settings: crate::settings_panel::SettingsPanel,
    /// The Voice tab (voice_panel; shown when VillainVoice is present).
    pub(crate) voice: crate::voice_panel::VoicePanel,
    /// The scroll the last drawn frame was laid out with (a glide moves `scroll` after layout, before the next input).
    scroll_drawn: f32,
    /// A card to keep where it is on screen across the next layout: (result index, its top before, design units).
    anchor: Option<(usize, f32)>,
    sent: Option<Piece>,
    pending_click: Option<(Piece, u64)>,
    pending_clean: bool,
    /// Pieces just kept and not yet confirmed by the host: (item, deadline ms). Cards show them worn at once.
    wear_pending: Vec<(u32, u64)>,
    /// Pieces the game would not wear: (item, note until ms). The card says so for a moment.
    wear_failed: Vec<(u32, u64)>,
    /// The last Random card pick and when waiting for it ends: the next Random waits until the preview copy draws it,
    /// the host refuses it, or the time is up (owner 12-17: fast Random clicks left pieces undrawn or combined).
    random_wait: Option<(u32, u64)>,
    /// A Random card press made while the last pick was still going on: run as soon as it is done (never dropped).
    random_card_queued: Option<String>,
    /// What the host's preview copy draws now (`set_copy_drawn`).
    copy_drawn: HashSet<u32>,
    /// The last keep names the character label ("WEARING <name>" for a moment): (name, until ms).
    wearing_name: Option<(String, u64)>,
    /// Something was kept and nothing took it off since: the character label reads WEARING when not previewing.
    wearing: bool,
    /// Wearing now shows every chip (owner 12-12: "+N more" turned on the per-tab "In this look" filter instead).
    pub(crate) wear_all: bool,
    /// Items the game now carries a twin of for each body (add_items, owner 12-12: Beachy Waves on Jason): [male,
    /// female]. An item fits a body it has a twin for.
    cross_fit: [HashSet<u32>; 2],
    /// Fur items with no female version yet (host): a female body is not fitted by them (owner 12-19).
    fur_no_female: HashSet<u32>,
    /// Wear was answered and nothing changed since: the top pill reads Worn.
    worn_mark: bool,
    undo: Vec<Appearance>,
    redo: Vec<Appearance>,
    last_committed: Appearance,
    /// The committed look the result list was last built against: any change (a keep, take-off, undo, redo, reset,
    /// or the game's own) rebuilds the list (the "In this look" filter and the worn markers follow it).
    rebuilt_for: Appearance,
    /// The search text the variation preselection last ran for: a variation is preselected only when the search
    /// changes, never over a choice made since.
    preselected_for: String,
    start: Appearance,
    pub(crate) baseline: Option<Appearance>,
    saved_host_baseline: Option<Vec<Piece>>,
    pub saved: Vec<(String, Appearance)>,
    /// Leads whose saved looks changed since the host last wrote them (an import can touch both).
    saved_dirty: Vec<Gender>,
    /// Leads whose looks file could not be written.
    saved_unwritten: Vec<Gender>,
    applied_look: Option<Appearance>,
    /// The look the loaded save gave the played character (the host reads it at each load): Full reset loads it.
    save_look: Option<Vec<Piece>>,
    /// The host's load count of `save_look` last taken as Reset's look.
    save_read: u32,
    /// Full reset's look is the draft: the next Wear also stops what Villain Wear puts back at each load (`take_full_reset`).
    full_reset: bool,
    pub(crate) look_name: String,
    pub(crate) look_sel: usize,
    pub(crate) note: Option<(String, Tone, u64)>,
    pub(crate) now: u64,
    anim: HashMap<u64, f32>,
    pub(crate) body: Gender,
    pub closed: bool,
    pub(crate) geo: Geo,
    /// The geometry before `geo`: its buffers are reused by the next layout.
    geo_spare: Geo,
    /// Set while a frame draws something that moves with the clock (a spinner, a dashed outline, the caret).
    pub(crate) clock_drawn: std::cell::Cell<bool>,
    /// The category chip labels, kept while the categories stay the same.
    chip_labels: RefCell<(Vec<(String, usize)>, Vec<String>)>,
    /// The worn pieces before the tab filter: (committed pieces, host_worn, result), rebuilt when either input changes.
    worn_base: RefCell<(Vec<Piece>, Option<HashSet<u32>>, Vec<Piece>)>,
    pub(crate) view: View,
    pub scale: f32,
    last_page: Vec<Piece>,
    pub(crate) tooltip: Option<(String, f32, f32)>,
    peeking: bool,
    pub(crate) zone: Zone,
    pub(crate) zone_idx: usize,
    reveal_chip: bool,
    pub(crate) confirm_delete: Option<usize>,
    pub ui_scale: f32,
    /// `ui_scale = auto` (the DLL's default): the scale follows the backbuffer (theme::auto_ui_scale), `ui_scale` unused.
    pub ui_scale_auto: bool,
    pub(crate) controls: Controls,
    pub(crate) ctl_focus: Option<Ctl>,
    confirm_clear_until: u64,
    /// Drawing over the game: the centre stays transparent, no stand-in figure, and our own pointer is drawn.
    pub overlay: bool,
    /// The system cursor is shown over the game (owner 2026-12-10): no pointer of our own is drawn.
    pub system_cursor: bool,
    look_actions: Vec<Btn>,
    /// Pieces the player chose to keep (A, click, Enter on a fitting piece not yet worn), for the host to put on its
    /// preview character whatever the try-on backend made of the click (owner 2026-12-10: nothing kept in game).
    kept: Vec<(u32, Option<u32>)>,
    /// None / Default changes for the host's copy, each one base change (pieces off, pieces on): `take_kind_changes`.
    kind_changes: Vec<(Vec<u32>, Vec<(u32, u32)>)>,
    /// The Fur tab's items (`set_fur`).
    fur: HashSet<u32>,
    /// Fur items the game did not show on the edited body (host `set_unshown_items`): marked, never hidden.
    unshown: HashSet<u32>,
    /// Items the game does not load by default (villain-wear-unavailable.tsv, `set_unavailable`): their cards are hidden
    /// unless `show_unavailable`, and never previewed.
    unavailable: HashSet<u32>,
    /// Pack-only items whose owner pack the host is loading / could not load (`set_pack_state`, findings/DW).
    pack_loading: HashSet<u32>,
    pack_failed: HashSet<u32>,
    /// The "Show unavailable" toggle (shown on a tab only while it holds such a card).
    pub(crate) show_unavailable: bool,
    /// Recolourable parts per item (`set_item_parts`, the colour panel of the Fur tab).
    item_parts: HashMap<u32, Vec<(String, [u8; 4])>>,
    /// The game's tint palettes for the Fur tab's zone colours (`set_fur_palettes`).
    fur_palettes: cac_core::fur_palette::PaletteTable,
    /// Per-lead zone colourways of Fur cards (findings/DX-colour-zones-live.md): the book, the lead the picker edits
    /// (None: an NPC target, no colourway), and whether the host has to take the book again.
    colourways: cac_core::colourway::ColourwayBook,
    colourway_lead: Option<cac_core::colourway::Lead>,
    colourways_dirty: bool,
    /// The book as last seen changing and when (`now`): the host gets it only once it has stayed the same for
    /// `COLOURWAY_SETTLE_MS`, so dragging the wheel re-dresses the suit once instead of on every step.
    colourways_seen: (cac_core::colourway::ColourwayBook, u64),
    /// Per-part full-RGB material overrides (`c69879c5` Fox, `f253ef95` Cat) synced to `dll/src/mat_override.rs`.
    mat_overrides: cac_core::mat_override::MatOverrideBook,
    mat_overrides_dirty: bool,
    /// The game's default outfit of the edited lead (Default cards), when the host knows it; else their own start.
    default_outfit: Option<Vec<Piece>>,
    /// Pieces the player took off (click / A on a worn piece), for the host's character.
    removed: Vec<u32>,
    /// The worn chip hovered (its piece previewed off on the copy) and whether that changed since the host read it.
    wear_hover: (Option<u32>, bool),
    /// The piece a mouse rests on and since when (`HOVER_DWELL_MS`), and the dwell in use (0 = none: tests, pad).
    hover_dwell: Option<(Piece, u64)>,
    hover_dwell_ms: u64,
    /// General names the host gives worn pieces no catalog names ("Mandy's top"; `set_worn_labels`).
    worn_labels: std::collections::HashMap<u32, (String, String)>,
    pub(crate) mouse_px: Option<(f32, f32)>,
    // ---- camera (see the `impl App` block at the end of this file)
    pub(crate) presenter: StagePresenter,
    studio_active: bool,
    /// The host's section camera is framing the preview (`set_section_cam`): the camera widget is live and drives it
    /// (`take_section_cam_input`) in place of the presenter.
    section_cam: bool,
    /// Section camera input waiting for the host.
    section_out: SectionCamInput,
    /// The view button last chosen for the section camera (lit in the widget); none after Reset or a new screen.
    section_view: Option<ViewPreset>,
    /// Milliseconds not yet consumed by a fixed camera step.
    cam_acc: f32,
    /// Drag and wheel deltas waiting for the next fixed step.
    cam_pending: CameraInput,
    /// A held zoom/orbit button and the time before which it stays held (so a click is a visible pulse).
    cam_press: Option<(CameraAction, u64)>,
    drag_from: Option<(f32, f32)>,
    prev_down: bool,
    /// (feet category, makeup category) the camera was last framed for.
    cam_frame_key: (bool, bool),
    // ---- studio panel (see the studio panel block at the end of this file)
    panel: RefCell<StudioPanel>,
    panel_layout: RefCell<Option<PanelLayout>>,
    /// The static base layer (clear, stage backdrop, panel and rail with their shadows) as drawn last, and what it was drawn for.
    pub(crate) base: RefCell<Option<(BaseKey, Vec<u8>)>>,
    world: WorldStatusView,
    panel_open: bool,
    focus_target: FocusTarget,
    panel_actions: Vec<PanelAction>,
    reported_env: Environment,
    camera_applied: bool,
    cam_focus: Option<CameraAction>,
    cam_key_hint: Option<String>,
    // ---- model browser (see the model browser block at the end of this file)
    mbrowser: RefCell<ModelBrowser>,
    mb_layout: RefCell<Option<BrowserLayout>>,
    mb_open: bool,
    mb_actions: Vec<BrowserAction>,
    mb_confirm: Option<ModelConfirm>,
    /// The Wear confirm card, while shown: its focused button (`Apply` = Wear, `Keep` = Cancel).
    pub(crate) wear_confirm: Option<ConfirmButton>,
    /// The last Wear asked for had outfit changes (`unworn`) to put on.
    wear_outfit: bool,
    /// A confirmed Wear the host has not taken yet.
    wear_asked: bool,
    /// The Wear card was opened by a close request (owner 12-12: ask Wear / Just exit on leaving with unworn changes).
    wear_on_close: bool,
    /// The close request was answered: the host closes once it has taken any Wear ([`App::take_close`]).
    close_ready: bool,
    /// The look changed since the menu opened or since the last Wear (what a close asks about).
    unworn: bool,
    #[cfg(feature = "testkit")]
    photo_spot_asked: bool,
    /// Export asked (name, look): `take_export`.
    export_asked: Option<(String, Appearance)>,
    /// Import asked: `take_import`.
    import_asked: bool,
    /// Copy bug report asked: `take_bug_report`.
    bug_report_asked: bool,
    /// Spawn asked (the saved look): `take_spawn`.
    spawn_asked: Option<Appearance>,
    /// Dress the targeted person in the chosen saved look asked: `take_dress_target`.
    dress_asked: Option<Appearance>,
    /// The new name being typed for the chosen saved look (Rename); None when not renaming.
    pub(crate) rename: Option<String>,
    /// The wardrobe slot picker is open (Looks tab).
    pub(crate) ward_open: bool,
    /// The slots as the host read them; Err: why they cannot be used now.
    pub(crate) ward_slots: Option<Result<Vec<WardSlot>, String>>,
    /// The slot pressed once, waiting for the second press.
    pub(crate) ward_confirm: Option<usize>,
    /// The host should read the slots (`take_wardrobe_read`).
    ward_read_asked: bool,
    /// Save asked: (slot, look name, look), `take_wardrobe_save`.
    ward_save_asked: Option<(usize, String, Appearance)>,
    mb_state: AppearanceStateView,
    /// Who is played, AS THE HOST READ IT (never guessed; `Unknown` until the host says).
    read_protagonist: ModelProtagonist,
    /// External add-on toggle, edited character's model key (None = unknown, tab stays hidden), body, and name.
    addon_on: bool,
    addon_model: Option<u64>,
    addon_body: Option<Gender>,
    /// The body of the model the lead plays when it is not the lead's own (Random character / model swap): "Fits my
    /// body" goes by it. None while the lead plays itself.
    played_body: Option<Gender>,
    addon_name: String,
    /// The host enabled the Character screen's entry to the studio panel.
    studio_entry: bool,
    /// The Outfits chip's state as the host last gave it (None: the host lists no outfits, the chip is not shown).
    outfits: Option<cac_core::outfits::View>,
    // ---- who the menu edits (owner 12-11; see the target block at the end of this file)
    target_view: TargetView,
    /// The choice last asked (lit in the selector until the host says otherwise).
    target_asked: Choice,
    target_asks: Vec<TargetAsk>,
    /// The Create NPC / Play as NPC confirm card, while shown, with its focused button (`Apply` = yes).
    target_confirm: Option<(Confirm, ConfirmButton)>,
    /// Each lead's own menu state (undo, redo, saved looks), kept while the other is edited.
    lead_book: Vec<(Gender, LeadState)>,
}

/// One lead's menu state while the other lead is edited (`App::set_edited_lead`).
#[derive(Clone, Default)]
struct LeadState {
    undo: Vec<Appearance>,
    redo: Vec<Appearance>,
    committed: Option<Appearance>,
    saved: Vec<(String, Appearance)>,
    look_sel: usize,
    look_name: String,
    baseline: Option<Appearance>,
    saved_host_baseline: Option<Vec<Piece>>,
    wore_this_session: bool,
}

/// The height of the card's plate at four cards per row: the garment's picture area across the top of the card (design
/// units, inset `CARD_PLATE_INSET`). Wider or narrower cards keep its shape (`card_h`).
pub const CARD_PLATE_H: f32 = 140.0;
pub const CARD_PLATE_INSET: f32 = 8.0;
/// How far the text and chips sit below where they were before the plate (the plate replaced a 58-unit glyph row).
/// Rows of "Wearing now" chips before the rest folds into "+N" (owner 12-12: every worn piece listed, was 2).
const WEAR_ROWS: usize = 4;
/// How long the colourway book must stay unchanged before the host re-dresses with it (ms).
const COLOURWAY_SETTLE_MS: u64 = 400;
/// Rows when "+N more" is open.
const WEAR_ROWS_ALL: usize = 12;
const CARD_SHIFT: f32 = CARD_PLATE_H + 2.0 * CARD_PLATE_INSET - 58.0;
/// Width of a top bar button shrunk to its icon on a narrow screen (its tooltip names it).
pub(crate) const ICON_BTN_W: f32 = 56.0;
/// Clothing card height at four cards per row (design units) and its variation chip row (UI-SPEC 4).
pub const CARD_H: f32 = 196.0 + CARD_SHIFT;
pub const CARD_CHIP_D: f32 = 24.0;
/// The band under the grid that holds the note about generated garment previews (only when the atlas has renders).
pub const RENDER_NOTE_H: f32 = 24.0;
/// The card picture (a baked item thumbnail) at four cards per row: a square centred in the plate (`thumb_d`).
pub const THUMB_D: f32 = CARD_PLATE_H - 16.0;
/// Category art (a grey game icon for the whole category), centred on the plate's medallion.
pub const CAT_ART_D: f32 = 48.0;
/// The plate's medallion: a disc in the shown variation's colour or pattern.
pub const CARD_MEDALLION_R: f32 = 40.0;
pub const CARD_CHIP_STEP: f32 = 30.0;
pub const CARD_CHIP_X: f32 = 16.0;
pub const CARD_CHIP_Y: f32 = 150.0 + CARD_SHIFT;
/// Where a card's lines of text start (design units from the card's top, plus `card_drop`): name, summary, variation name.
pub const CARD_NAME_Y: f32 = 58.0 + CARD_SHIFT;
pub const CARD_META_Y: f32 = 112.0 + CARD_SHIFT;
pub const CARD_LABEL_Y: f32 = 170.0 + CARD_SHIFT;

/// A card's plate (design units) for the card rect `r`.
pub fn card_plate(r: Rect) -> Rect {
    Rect::new(r.x + CARD_PLATE_INSET, r.y + CARD_PLATE_INSET, r.w - 2.0 * CARD_PLATE_INSET, (CARD_PLATE_H + card_drop(r)).max(0.0))
}

/// How much taller (or shorter) the plate of the card `r` is than at four cards per row: its text and chips sit that much
/// lower.
pub(crate) fn card_drop(r: Rect) -> f32 {
    r.h - CARD_H
}

/// The side of the picture square in a card's plate.
pub fn thumb_d(plate: Rect) -> f32 {
    plate.h - (CARD_PLATE_H - THUMB_D)
}

/// How many clothing cards go side by side in a grid `iw` units wide when the player asked for `wanted` of them. A narrow
/// panel holds one fewer than asked, never fewer than three.
pub(crate) fn cards_per_row(iw: f32, gap: f32, wanted: usize) -> usize {
    let min_w = if wanted > 4 { MIN_CARD_W_DENSE } else { MIN_CARD_W };
    if iw >= wanted as f32 * min_w + (wanted as f32 - 1.0) * gap { wanted } else { (wanted - 1).max(3) }
}

/// The height of a clothing card `w` units wide in a grid `iw` wide: the plate keeps the shape it has at four per row, the
/// text below it keeps its size.
pub(crate) fn card_h(iw: f32, gap: f32, w: f32, wanted: usize) -> f32 {
    let four = (iw - 3.0 * gap) / 4.0;
    if wanted == 4 { CARD_H } else { CARD_H + CARD_PLATE_H * (w / four - 1.0) }
}
const CARD_CHIP_MORE_W: f32 = 44.0;
/// The browser's search box height and a category chip's text inset (compact UI, owner 12-11: 56 and 18 before).
pub const SEARCH_H: f32 = 48.0;
/// The narrowest a clothing card gets before the grid keeps one column fewer.
pub const MIN_CARD_W: f32 = 196.0;
/// The same at five cards per row, which the player asks for.
const MIN_CARD_W_DENSE: f32 = 150.0;
/// Maximum saved look slots per character model (Lucia / Jason).
pub const MAX_LOOKS_PER_LEAD: usize = 16;
/// Most saved looks the Looks screen lists (scrolled with `page_scrollbar`).
pub const LOOKS_SHOWN: usize = MAX_LOOKS_PER_LEAD;
pub const CHIP_PAD_X: f32 = 15.0;
/// The browser's toggles, in order; the fourth is laid out only on a tab holding an unavailable card.
pub const TOGGLE_LABELS: [&str; 4] = ["Fits my body", "In this look", "Show unnamed", "Show unavailable"];
/// The variation strip: colour swatch pitch (56-unit swatches), pattern tile pitch (104-unit tiles: patterns read at a
/// larger size), the heading above each section and the header row.
pub const SWATCH_STEP: f32 = 62.0;
pub const PATTERN_STEP: f32 = 120.0;
/// The header: the count and the shown variation's name (owner 2026-12-10: no item id / catalog line under it).
const STRIP_HEAD_H: f32 = 50.0;
const STRIP_SECTION_H: f32 = 28.0;

/// Colour swatches and pattern tiles per row of a strip `w` wide.
fn strip_cols(w: f32) -> (usize, usize) {
    let inner = w - 40.0;
    ((((inner + 6.0) / SWATCH_STEP).floor() as usize).max(1), (((inner + 8.0) / PATTERN_STEP).floor() as usize).max(1))
}

/// The strip for `m`, `w` wide: the header, a Colours section and a Patterns section (each only when it has
/// variations; the section headings only when both are there, owner 2026-12-10).
fn strip_height(solids: usize, pats: usize, w: f32) -> f32 {
    let (cc, pc) = strip_cols(w);
    let heads = if solids > 0 && pats > 0 { STRIP_SECTION_H } else { 0.0 };
    let mut h = STRIP_HEAD_H;
    if solids > 0 {
        h += heads + solids.div_ceil(cc) as f32 * SWATCH_STEP;
    }
    if pats > 0 {
        h += heads + pats.div_ceil(pc) as f32 * PATTERN_STEP;
    }
    h + 14.0
}

/// The strip's Style row (findings/CS-wear-styles.md): pill height, row pitch, gap between pills, text padding.
pub const STYLE_PILL_H: f32 = 40.0;
const STYLE_ROW_STEP: f32 = 48.0;
const STYLE_PILL_GAP: f32 = 8.0;
const STYLE_PILL_PAD: f32 = 32.0;

/// The Style row's pills for `labels` in a strip `w` wide: rects relative to the row's top left (inside the strip's
/// 20-unit margins), wrapped to as many rows as needed, and the row's height.
fn style_pills(tx: &Text, labels: &[String], w: f32) -> (Vec<Rect>, f32) {
    let inner = (w - 40.0).max(60.0);
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let mut out = Vec::with_capacity(labels.len());
    for l in labels {
        let pw = (tx.measure(l, Weight::Semibold, T_CAPTION) + STYLE_PILL_PAD).clamp(72.0, inner);
        if x > 0.0 && x + pw > inner {
            x = 0.0;
            y += STYLE_ROW_STEP;
        }
        out.push(Rect::new(x, y, pw, STYLE_PILL_H));
        x += pw + STYLE_PILL_GAP;
    }
    let h = if out.is_empty() { 0.0 } else { y + STYLE_ROW_STEP };
    (out, h)
}

/// The camera advances in steps of exactly this many milliseconds, whatever the frame rate.
pub const CAM_STEP_MS: f32 = 16.0;
/// The camera buttons under the character (owner 12-10, run 11: "camera controls seem to do nothing, just remove them
/// from screen"): not drawn and not hit. Stick, triggers, drag on the stage and the wheel still move the camera.
pub const CAMERA_WIDGET_SHOWN: bool = false; // the default of `App::camera_widget_shown` (tests turn it on)

/// How far the pointer must move (canvas pixels) before what lies under it is tried on again after the grid moved
/// under it (a strip opened, closed or switched, or the wheel scrolled).
const HOVER_HOLD_PX: f32 = 4.0;
const CAM_MAX_STEPS: u32 = 16;
const CAM_PRESS_MIN_MS: u64 = 120;
/// A mouse hover rests this long on a piece before its preview starts (owner 12-13).
pub const HOVER_DWELL_MS: u64 = 300;

#[derive(Clone, Debug)]
pub(crate) struct CharLayout {
    pub banner: Option<Rect>,
    pub mod_row: Rect,
    pub look_label: f32,
    pub looks: Vec<Rect>,
    /// Compact `-  N / M  +` look stepper when `look_count > 10` (empty `looks` grid).
    pub look_stepper: Option<Rect>,
    pub ward_label: f32,
    pub ward: Vec<Rect>,
    pub ward_desc: Rect,
    /// Only laid out when the backend reports `controls.commit`.
    pub commit: Option<Rect>,
    /// Header baseline of the option rows, and the rows (option index, place); empty when none is shown.
    pub options_label: f32,
    pub options: Vec<(usize, Rect)>,
    /// The walking style row, when the feature is on.
    pub walk: Option<Rect>,
    pub models: Rect,
    /// Present only while the host enabled the studio entry.
    pub studio: Option<Rect>,
    /// Who the menu edits: the label's baseline, the three choices, the two action slots and the status line.
    pub target_label: f32,
    pub target: Vec<Rect>,
    pub target_actions: [Rect; crate::target_select::ACTION_SLOTS],
    pub target_note: Rect,
    /// Height of everything below the page view's top edge, scroll not included (the page scrolls by `content_h - view.h`).
    pub content_h: f32,
}

/// The narrowest a Models / Wardrobe Studio button may be before the two stack instead of sharing a row.
const ENTRY_MIN_W: f32 = 300.0;
/// Rows on the locked Body and Face screens.
pub(crate) const LOCKED_ROWS: usize = 8;

pub fn sx(h: f32) -> f32 {
    h / DESIGN_H
}
