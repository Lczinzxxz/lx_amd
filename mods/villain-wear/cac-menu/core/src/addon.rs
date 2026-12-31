//! Generic SFW extension tab and runtime hook registry for external `/mods/*.so` add-ons.
//! Ships with zero add-ons registered; external add-ons call [`register`] at load time.

use std::sync::{LazyLock, RwLock};

use crate::catalog::{Catalog, Gender, Item, Sources};

#[derive(Clone, Debug)]
pub struct AddonItem {
    pub id: u32,
    pub gender: Gender,
    pub category: String,
    pub chip: String,
    pub name: String,
    pub variant: String,
}

pub struct AddonTab {
    pub label: String,
    pub categories: Vec<(String, String)>,
    pub items: Vec<AddonItem>,
    pub hidden_strip_ids: Vec<u32>,
    pub unlock_extra_anims: bool,
    pub gate: Box<dyn Fn(u64, &str, &[u32]) -> Result<(), String> + Send + Sync>,
    pub is_preset: Box<dyn Fn(u32) -> bool + Send + Sync>,
    pub is_protected_item: Box<dyn Fn(u32) -> bool + Send + Sync>,
    pub fit_anchor: Box<dyn Fn(u32) -> u32 + Send + Sync>,
    pub preset_look: Box<
        dyn Fn(u32, &[u32], Gender, &mut dyn FnMut(u32) -> Option<String>) -> Option<Vec<u32>>
            + Send
            + Sync,
    >,
    pub tab_strip_cat: Box<dyn Fn(&str) -> bool + Send + Sync>,
    pub preview_strip_cat: Box<dyn Fn(u32, &str) -> bool + Send + Sync>,
    pub category_view: Box<dyn Fn(&str) -> Option<u8> + Send + Sync>,
}

static ADDON: LazyLock<RwLock<Option<AddonTab>>> = LazyLock::new(|| RwLock::new(None));

fn read_addon() -> std::sync::RwLockReadGuard<'static, Option<AddonTab>> {
    ADDON.read().unwrap_or_else(|e| e.into_inner())
}

pub fn register(tab: AddonTab) {
    let mut g = ADDON.write().unwrap_or_else(|e| e.into_inner());
    *g = Some(tab);
}

/// Clears the registered add-on tab and its runtime hooks.
pub fn clear() {
    let mut g = ADDON.write().unwrap_or_else(|e| e.into_inner());
    *g = None;
}

#[cfg(test)]
pub(crate) fn clear_for_test() {
    clear();
}

/// The add-on (NSFWear) is installed and registered its tab.
pub fn is_present() -> bool {
    read_addon().is_some()
}

/// The add-on's content is in play: installed and turned on on the Settings page (off by default, owner 12-25).
pub fn is_loaded() -> bool {
    is_present() && crate::menu_settings::snapshot().0.on(crate::menu_settings::NSFW)
}

pub fn tab_label() -> Option<String> {
    read_addon().as_ref().map(|t| t.label.clone())
}

pub fn categories() -> Vec<(String, String)> {
    read_addon().as_ref().map(|t| t.categories.clone()).unwrap_or_default()
}

pub fn is_addon_category(cat: &str) -> bool {
    read_addon()
        .as_ref()
        .is_some_and(|t| t.categories.iter().any(|(c, _)| c == cat))
}

pub fn chip_for_category(cat: &str) -> Option<String> {
    read_addon().as_ref().and_then(|t| {
        t.categories
            .iter()
            .find(|(c, _)| c == cat)
            .map(|(_, chip)| chip.clone())
    })
}

pub fn is_preset(id: u32) -> bool {
    read_addon().as_ref().is_some_and(|t| (t.is_preset)(id))
}

pub fn is_protected_item(id: u32) -> bool {
    read_addon().as_ref().is_some_and(|t| (t.is_protected_item)(id))
}

pub fn fit_anchor(id: u32) -> u32 {
    read_addon().as_ref().map_or(id, |t| (t.fit_anchor)(id))
}

pub fn gate(model: u64, name: &str, worn: &[u32]) -> Result<(), String> {
    match read_addon().as_ref() {
        Some(t) => (t.gate)(model, name, worn),
        None => Err("No add-on loaded.".to_string()),
    }
}

pub fn preset_look(
    preset_id: u32,
    worn: &[u32],
    body: Gender,
    cat_of: &mut dyn FnMut(u32) -> Option<String>,
) -> Option<Vec<u32>> {
    read_addon()
        .as_ref()
        .and_then(|t| (t.preset_look)(preset_id, worn, body, cat_of))
}

pub fn tab_strip_cat(cat: &str) -> bool {
    read_addon().as_ref().is_some_and(|t| (t.tab_strip_cat)(cat))
}

pub fn preview_strip_cat(item: u32, cat: &str) -> bool {
    read_addon()
        .as_ref()
        .is_some_and(|t| (t.preview_strip_cat)(item, cat))
}

pub fn hidden_strip_ids() -> Vec<u32> {
    read_addon()
        .as_ref()
        .map(|t| t.hidden_strip_ids.clone())
        .unwrap_or_default()
}

pub fn category_view(cat: &str) -> Option<u8> {
    read_addon().as_ref().and_then(|t| (t.category_view)(cat))
}

pub fn unlock_extra_anims() -> bool {
    is_loaded() && read_addon().as_ref().is_some_and(|t| t.unlock_extra_anims)
}

pub fn add_to_catalog(cat: &mut Catalog) {
    let items: Vec<AddonItem> = match read_addon().as_ref() {
        Some(t) => t.items.clone(),
        None => return,
    };
    for x in items {
        let variant = if x.variant.is_empty() { None } else { Some(x.variant) };
        cat.add(Item {
            id: x.id,
            gender: x.gender,
            category: x.category.clone(),
            name: x.name,
            variant,
            sources: Sources::NONE,
        });
        cat.set_category(x.id, &x.category);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addon_registry_round_trip() {
        use crate::menu_settings as ms;
        let _s = ms::SHARED_TEST.lock().unwrap_or_else(|e| e.into_inner());
        clear_for_test();
        assert!(!is_loaded());
        assert_eq!(tab_label(), None);
        assert!(!is_addon_category("Ext Props"));
        assert_eq!(fit_anchor(0x1234), 0x1234);
        assert!(gate(1, "test", &[]).is_err());

        register(AddonTab {
            label: "Extras".into(),
            categories: vec![("Ext Props".into(), "Props".into())],
            items: vec![AddonItem {
                id: 0x00aa_bb01,
                gender: Gender::Any,
                category: "Ext Props".into(),
                chip: "Props".into(),
                name: "Test Prop".into(),
                variant: "Style A".into(),
            }],
            hidden_strip_ids: vec![0x9999],
            unlock_extra_anims: true,
            gate: Box::new(|model, _name, _worn| {
                if model == 0 {
                    Err("Unknown model".into())
                } else {
                    Ok(())
                }
            }),
            is_preset: Box::new(|id| id == 0xfffe_0001),
            is_protected_item: Box::new(|id| id == 0x00aa_bb01),
            fit_anchor: Box::new(|id| if id == 0x00aa_bb02 { 0x00aa_bb01 } else { id }),
            preset_look: Box::new(|id, worn, _body, _cat| {
                (id == 0xfffe_0001).then(|| worn.to_vec())
            }),
            tab_strip_cat: Box::new(|cat| cat == "Jackets"),
            preview_strip_cat: Box::new(|_item, cat| cat == "Shirts"),
            category_view: Box::new(|cat| (cat == "Ext Props").then_some(2)),
        });

        assert!(is_present() && !is_loaded(), "NSFW content is off by default");
        ms::ui_set(ms::NSFW, 1.0);
        assert!(is_loaded());
        assert_eq!(tab_label().as_deref(), Some("Extras"));
        assert!(is_addon_category("Ext Props"));
        assert_eq!(chip_for_category("Ext Props").as_deref(), Some("Props"));
        assert!(is_preset(0xfffe_0001) && !is_preset(0x00aa_bb01));
        assert!(is_protected_item(0x00aa_bb01));
        assert_eq!(fit_anchor(0x00aa_bb02), 0x00aa_bb01);
        assert!(gate(42, "hero", &[]).is_ok());
        assert!(gate(0, "", &[]).is_err());
        assert_eq!(preset_look(0xfffe_0001, &[1, 2], Gender::Female, &mut |_| None), Some(vec![1, 2]));
        assert!(tab_strip_cat("Jackets") && !tab_strip_cat("Shoes"));
        assert!(preview_strip_cat(1, "Shirts") && !preview_strip_cat(1, "Shoes"));
        assert_eq!(hidden_strip_ids(), vec![0x9999]);
        assert_eq!(category_view("Ext Props"), Some(2));
        assert!(unlock_extra_anims());
        ms::install(ms::Values::default());

        let mut cat = Catalog::new();
        add_to_catalog(&mut cat);
        let item = cat.get(0x00aa_bb01).expect("item added");
        assert_eq!(item.category, "Ext Props");
        assert_eq!(item.name, "Test Prop");
        assert_eq!(item.variant.as_deref(), Some("Style A"));

        clear_for_test();
    }
}
