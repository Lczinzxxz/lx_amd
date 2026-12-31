//! Audit of `villain-wear-render.txt`: every key the code reads (`KNOWN_KEYS`), a typo finder over them
//! (`unknown_keys`, logged at start), and tests that the shipped release defaults (`../release-render.txt`, copied
//! by tools/release-pengvin.sh) carry no dev / diagnostic behaviour and that a missing, empty or garbled file
//! falls back to the code defaults. Villain Wear never writes this file (it is the owner's hand-edited config, and
//! `install-data.sh` keeps an existing one), so there is no save path that could drop comments or unknown lines.
//! Std only. Keep `KNOWN_KEYS` in step with the readers when a key is added.

/// Every key of villain-wear-render.txt that some reader in this crate (or cac-core / cac-body-pure) looks up, and
/// `auto_hide`, which does nothing any more but is still in the files of players who installed an older version.
pub const KNOWN_KEYS: &[&str] = &[
    "add_items", "anim_unfreeze", "anim_wheel", "anim_wheel_key", "anim_wheel_mode", "anim_wheel_pad", "anims_file",
    "appearance", "auto_hide", "body_presets", "body_shape", "card_capture", "card_capture_all_variations",
    "card_capture_dir", "card_capture_facing_turn_deg", "card_capture_fast", "card_capture_idle_s",
    "card_capture_ignore_input", "card_capture_only", "card_capture_order", "card_capture_prefetch",
    "card_capture_retake", "card_capture_retake_since", "card_capture_salon", "card_capture_session",
    "card_capture_settle_ms", "card_capture_skip", "card_capture_slow_time_scale", "card_capture_stream_check",
    "card_capture_target", "cards_per_row", "character_hooks", "clean_key", "compare_key", "dress_gate", "experimental_sliders", "eye_tint_scope",
    "face_sculpt", "focus_key", "frame_hook", "frame_work", "fur_capture", "fur_copies", "furry_aggro",
    "furry_aggro_radius_m", "furry_aggro_source", "furry_aggro_task", "furry_hostility", "furry_hostility_anger", "furry_hostility_armed",
    "furry_hostility_npc", "furry_hostility_npc_radius_m", "furry_hostility_police",
    "furry_hostility_police_radius_m", "furry_hostility_star", "furry_hostility_unverified", "garment_studio",
    "gate_feed", "grillz_fix", "grillz_tint", "hair_colour", "hair_hit", "hold_exposure", "hold_save_key", "jiggle", "keep_it_on", "keep_wear_look", "key_binds",
    "look_swap", "mask_vignette", "mask_vignette_mesh", "mask_vignette_strength", "match_body", "menu_block_calls",
    "menu_block_notifications", "menu_calm", "menu_do_not_disturb", "merge_styles", "mesh_patch",
    "mesh_patch_clamp_mm", "mesh_patch_header", "mesh_patch_strands", "minimap_zoom", "mode", "model_swap",
    "nails_pose", "native_trace", "native_trace_rate", "native_trace_set", "noon", "noon_hour", "npc_items", "nsfw",
    "overlay_before_fg", "pack_hold", "parlor_model", "perf_log", "phone_diag", "photo_fade", "photo_heading",
    "photo_spot", "photo_stream_ms", "photo_weather", "preview_copy", "preview_copy_keep", "preview_dress",
    "preview_dress_single", "probe", "probe_capture", "probe_capture_dir", "probe_e0", "probe_e0_items",
    "probe_force_save", "probe_hat", "probe_hat_alt_item", "probe_hat_alt_model", "probe_hat_hold", "probe_hat_item",
    "probe_hat_lod", "probe_hat_model", "probe_hat_pack", "probe_hat_request_flag", "probe_log", "probe_scene", "probe_takeover",
    "protag_swap", "random_accessories", "random_bottoms", "random_covering", "random_hair", "random_shoes", "random_tops", "recolor_file",
    "recolor_fur", "recolor_fur_hold_ms", "recolor_fur_index", "recolor_fur_items", "recolor_fur_zones",
    "recolor_item", "recolor_layer", "recolor_rgba", "recolor_test", "restore_key", "save_key", "script_host",
    "script_host_skip", "section_cam", "section_cam_key", "shop_cam_log", "show_fur_tab", "skin_tone",
    "story_body_repair", "story_jason_moves", "story_lucia_moves", "story_swap_places", "strand_zones",
    "studio_adapter", "studio_key", "studio_lights", "studio_pad", "studio_portrait", "studio_ui", "takeover_cycle_s",
    "takeover_items", "test_suite", "test_suite_delay_s", "texture_override", "tint_test", "tint_test_value",
    "tint_test_view", "truekeys_compat", "walk_style", "world_freeze", "world_freeze_time_scale",
];

/// The `key = value` lines (comments stripped, `#` starts one) whose key no reader knows: typos or keys of an older
/// build. Each is (1-based line number, key as written). Case-insensitive like the readers.
pub fn unknown_keys(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let Some((k, _)) = line.split_once('=') else { continue };
        let k = k.trim();
        if !k.is_empty() && !KNOWN_KEYS.iter().any(|n| n.eq_ignore_ascii_case(k)) {
            out.push((i + 1, k.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    /// The in-mod test suite's and the recolour test's keys are real keys (a testkit build reads them); the start-up
    /// audit warned that they were typos in every scripted run (overnight run 12-19).
    #[test]
    fn testkit_keys_are_known() {
        let text = "test_suite = on\ntest_suite_delay_s = 45\nrecolor_file = 1:2:3\nrecolor_layer = L0\nrecolor_rgba = ff00ff00\n";
        assert_eq!(unknown_keys(text), Vec::<(usize, String)>::new());
    }
    use super::*;
    #[cfg(feature = "testkit")]
    use crate::{card_capture_logic as cc, photo_spot_logic as ps};
    use crate::{probe_logic::ProbeConfig, world_freeze_logic as wf};

    const RELEASE: &str = include_str!("../release-render.txt");

    /// Every Settings-page option is also read from the render file (`menu_settings::Values::load`): none may be
    /// reported as a typo.
    #[test]
    fn menu_setting_keys_are_known() {
        let text: String = cac_core::menu_settings::DEFS.iter().map(|d| format!("{} = on\n", d.key)).collect();
        assert_eq!(unknown_keys(&text), Vec::<(usize, String)>::new());
    }

    #[test]
    fn known_keys_sorted_unique() {
        let mut v: Vec<&str> = KNOWN_KEYS.to_vec();
        v.sort_unstable();
        v.dedup();
        assert_eq!(v.len(), KNOWN_KEYS.len(), "duplicate key");
        assert_eq!(v, KNOWN_KEYS, "keep the list sorted");
    }

    #[test]
    fn hotkey_keys_are_known() {
        let t = "studio_key = F3\nstudio_pad = RB+Left\ncompare_key = C\nsection_cam_key = numpad*\nfocus_key = V\nsave_key = backslash\nrestore_key = End\nhold_save_key = Insert\nclean_key = F9\nkey_binds = F6:undo\n";
        assert_eq!(unknown_keys(t), Vec::<(usize, String)>::new());
    }

    #[test]
    fn release_file_has_only_known_keys_each_once() {
        assert!(unknown_keys(RELEASE).is_empty(), "{:?}", unknown_keys(RELEASE));
        let mut seen = std::collections::HashSet::new();
        for line in RELEASE.lines() {
            if let Some((k, _)) = line.split('#').next().unwrap_or("").split_once('=') {
                assert!(seen.insert(k.trim().to_ascii_lowercase()), "key {} twice", k.trim());
            }
        }
    }

    #[test]
    fn unknown_keys_finds_typos_and_ignores_comments() {
        let t = "# card_captur = on\nCard_Capture = off\ncard_captur = on # typo\nnoon=off\nno equals here\nprotag_swap = off\nlegacy_swap = off\n";
        assert_eq!(unknown_keys(t), vec![(3, "card_captur".to_string()), (7, "legacy_swap".to_string())]);
    }

    #[test]
    fn release_defaults_ship_no_dev_behaviour() {
        let (p, w) = ProbeConfig::parse(RELEASE);
        assert!(w.is_empty(), "{w:?}");
        assert!(!p.capture && !p.noon && !p.e0 && !p.hat && !p.force_save, "probe/diag switches");
        assert!(p.scene && p.takeover && p.preview_copy && p.model_swap && p.section_cam);
        #[cfg(feature = "testkit")]
        {
            let (c, w) = cc::Config::parse(RELEASE);
            assert!(w.is_empty(), "{w:?}");
            assert!(!c.on && !c.fast, "card capture off");
            assert!(cc::parse_skip(RELEASE).is_empty());
            let (s, w) = ps::Config::parse(RELEASE);
            assert!(w.is_empty(), "{w:?}");
            assert!(!s.session, "photo session off");
        }
        let (f, w) = wf::Config::parse(RELEASE);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(f.mode, wf::Mode::Capture, "freeze only while capturing");
        assert!(!f.hold_exposure);
        assert_eq!(f.time_scale, 1.0);
        for k in ["character_hooks", "frame_work", "studio_ui", "studio_adapter", "probe", "gate_feed", "fur_capture", "native_trace", "shop_cam_log", "recolor_test", "tint_test", "recolor_fur", "card_capture_only", "card_capture_target", "card_capture_retake"] {
            assert!(!crate::wears_logic::parse_flag(RELEASE, k), "{k} must not be on in the release");
        }
        for k in ["jiggle", "dress_gate", "npc_items", "garment_studio"] {
            assert!(crate::wears_logic::parse_flag(RELEASE, k), "{k} is on in the release");
        }
        assert_eq!(crate::wears_logic::parse_value(RELEASE, "tint_test"), None);
        assert_eq!(crate::appearance_logic::parse_config(RELEASE).0, crate::appearance_logic::Config::default(), "no forced look");
        assert_eq!(crate::wears_logic::parse_value(RELEASE, "mode").as_deref(), Some("canvas"));
        assert!(crate::story_body_logic::repair_enabled(RELEASE), "story body repair is on in the release");
        assert!(crate::story_body_logic::repair_enabled(""), "and by default");
    }

    fn all_defaults(text: &str) {
        let (p, _) = ProbeConfig::parse(text);
        let d = ProbeConfig::default();
        assert_eq!(p, d, "probe config for {text:?}");
        assert!(!p.capture && !p.noon && !p.model_swap && !p.scene && !p.takeover);
        #[cfg(feature = "testkit")]
        assert!(!cc::Config::parse(text).0.on);
        assert_eq!(wf::Config::parse(text).0.mode, wf::Mode::Off);
        #[cfg(feature = "testkit")]
        assert!(!ps::Config::parse(text).0.session);
        assert!(!crate::wears_logic::parse_flag(text, "frame_hook"));
        assert!(!crate::wears_logic::parse_flag(text, "character_hooks"));
        assert!(!matches!(crate::wears_logic::parse_value(text, "mode").as_deref(), Some("observe" | "rect" | "canvas")), "overlay stays off");
        assert!(unknown_keys(text).len() <= text.lines().count());
    }

    #[test]
    fn missing_empty_or_garbled_config_falls_back_to_defaults() {
        // missing file reads as empty text (lib.rs: unwrap_or_default); a non-UTF-8 file fails read_to_string the same way
        for t in ["", "\n\n", "# only comments\n   # more", "=", "= on", "mode", "mode =", "card_capture = ??? on", "\u{0}\u{1}\u{2}=\u{ff}", "a = b = c", &"x".repeat(100_000), &"card_capture =\n".repeat(5000)] {
            all_defaults(t);
        }
    }

    #[test]
    fn bad_values_keep_defaults_and_warn() {
        let t = "card_capture = maybe\nworld_freeze = sometimes\nworld_freeze_time_scale = fast\ncard_capture_idle_s = -4\nphoto_spot = nowhere\ntakeover_items = zz,1\nprobe_hat_hold = 0\n";
        #[cfg(feature = "testkit")]
        {
            let (c, w) = cc::Config::parse(t);
            assert!(!c.on && !w.is_empty());
            let (s, w) = ps::Config::parse(t);
            assert!(!w.is_empty());
            assert_eq!(s.spot, ps::Config::default().spot);
        }
        let (f, w) = wf::Config::parse(t);
        assert!(!w.is_empty());
        assert!(f.time_scale.is_finite() && f.time_scale >= wf::MIN_SCALE);
        let (p, w) = ProbeConfig::parse(t);
        assert!(!w.is_empty());
        assert_eq!(p.takeover_items, ProbeConfig::default().takeover_items);
    }

    #[test]
    #[cfg(feature = "testkit")]
    fn last_line_wins_and_case_and_comments() {
        let t = "Card_Capture = on\ncard_capture = off # no\n";
        assert!(!cc::Config::parse(t).0.on);
        assert!(cc::Config::parse("CARD_CAPTURE=ON").0.on);
        assert!(!cc::Config::parse("# card_capture = on").0.on);
    }
}
