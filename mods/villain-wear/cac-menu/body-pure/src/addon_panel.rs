//! Generic runtime-registered customizer panel store for external add-ons:
//! spectrum colour wheel + up to 10 preset swatches + 3 sliders + optional opt-in gate button.

use std::sync::{LazyLock, Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelValues {
    pub rgb: [u8; 3],
    pub s0: u8,
    pub s1: u8,
    pub s2: u8,
}

#[derive(Clone, Debug)]
pub struct PanelSpec {
    pub id: u32,
    pub chip: String,
    pub title_active: String,
    pub title_prompt: String,
    pub swatch_header: String,
    pub presets: Vec<(String, [u8; 3])>,
    pub slider_labels: [String; 3],
    pub defaults: PanelValues,
    pub opt_in_label: Option<String>,
    pub cam_view: u8,
    pub cam_dist: f32,
    pub cam_dz: f32,
}

#[derive(Clone, Debug)]
pub struct PanelState {
    pub spec: PanelSpec,
    pub enabled: bool,
    pub visible: bool,
    pub opt_in_gated: bool,
    pub character: Option<String>,
    pub value: Option<PanelValues>,
    pub hover: Option<PanelValues>,
    pub rev: u64,
    pub loaded_rev: u64,
}

static PANELS: LazyLock<Mutex<Vec<PanelState>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub fn lock() -> MutexGuard<'static, Vec<PanelState>> {
    PANELS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Registers (or replaces by `spec.id`) an external customizer panel and returns its index.
pub fn register_panel(spec: PanelSpec) -> usize {
    let mut g = lock();
    if let Some(idx) = g.iter().position(|p| p.spec.id == spec.id) {
        g[idx].spec = spec;
        return idx;
    }
    let idx = g.len();
    g.push(PanelState {
        spec,
        enabled: false,
        visible: false,
        opt_in_gated: false,
        character: None,
        value: None,
        hover: None,
        rev: 0,
        loaded_rev: 0,
    });
    idx
}

pub fn ui_set(idx: usize, value: Option<PanelValues>) -> bool {
    let mut g = lock();
    let Some(st) = g.get_mut(idx) else {
        return false;
    };
    if !st.enabled || st.character.is_none() || st.value == value {
        return false;
    }
    st.value = value;
    st.rev += 1;
    true
}

pub fn ui_hover(idx: usize, value: Option<PanelValues>) {
    let mut g = lock();
    let Some(st) = g.get_mut(idx) else {
        return;
    };
    let value = value.filter(|_| st.enabled && st.character.is_some());
    if st.hover != value {
        st.hover = value;
    }
}

pub fn shown(st: &PanelState) -> Option<PanelValues> {
    st.hover.or(st.value)
}

pub fn any_dirty() -> bool {
    lock().iter().any(|st| st.rev != st.loaded_rev)
}

pub fn find_by_chip(chip: &str) -> Option<usize> {
    lock().iter().position(|st| st.spec.chip == chip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_spec(id: u32, chip: &str) -> PanelSpec {
        PanelSpec {
            id,
            chip: chip.into(),
            title_active: "Custom Tint".into(),
            title_prompt: "Pick a swatch, colour wheel, or slider".into(),
            swatch_header: "Preset Tone".into(),
            presets: vec![("Warm".into(), [200, 120, 100]), ("Cool".into(), [100, 120, 200])],
            slider_labels: ["Scale".into(), "Intensity".into(), "Depth".into()],
            defaults: PanelValues { rgb: [180, 110, 100], s0: 45, s1: 65, s2: 40 },
            opt_in_label: Some("Enable Custom Paint".into()),
            cam_view: 0,
            cam_dist: 1.0,
            cam_dz: 0.0,
        }
    }

    #[test]
    fn addon_panel_gates_updates_hover_and_dirty() {
        let idx = register_panel(sample_spec(9001, "Custom Tint"));
        assert_eq!(find_by_chip("Custom Tint"), Some(idx));
        assert_eq!(find_by_chip("Missing"), None);

        {
            let mut g = lock();
            g[idx].enabled = true;
            g[idx].visible = true;
            g[idx].character = None;
            g[idx].value = None;
            g[idx].hover = None;
            g[idx].rev = 0;
            g[idx].loaded_rev = 0;
        }

        let def = lock()[idx].spec.defaults;
        assert!(!ui_set(idx, Some(def)), "blocked when character is None");
        ui_hover(idx, Some(def));
        assert_eq!(lock()[idx].hover, None);

        lock()[idx].character = Some("Lucia".into());
        assert!(ui_set(idx, Some(def)));
        assert!(!ui_set(idx, Some(def)), "unchanged value does not bump rev");
        assert!(any_dirty());

        let preview = PanelValues { rgb: [100, 120, 200], ..def };
        ui_hover(idx, Some(preview));
        assert_eq!(shown(&lock()[idx]), Some(preview));
        ui_hover(idx, None);
        assert_eq!(shown(&lock()[idx]), Some(def));

        assert!(ui_set(idx, None));
        assert_eq!(lock()[idx].rev, 2);
        lock()[idx].loaded_rev = 2;
    }
}
