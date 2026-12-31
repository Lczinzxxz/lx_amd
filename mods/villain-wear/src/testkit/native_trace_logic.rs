//! Pure logic of the native call tracer (native_trace.rs, findings/DH-native-trace.md): config, the native table and
//! the set to hook, the handler checks (prologue decode, embedded-hash stub), argument / return formatting, the
//! per-native dedupe and rate limit, and the replay helper (recorded lines back to anim / camera values). No Windows
//! calls: host-tested in dll/probe-pure.
//!
//! Sources (read, not guessed): handler RVAs and hashes from VISE 0.4.0 `profiles/natives.1.0.2.1.json` (MIT,
//! github.com/letilav0/VISE); the handler shape (`cmp dword [rcx+10h], 0; js` to a block holding the hash as a
//! `mov r64, imm64`) from VISE 0.4.0 core_dll.cpp `extract_native_hash_from_stub`; the call context
//! (`args*`, `result*`, `i32 arg_count` at +0x10) from VISE ped_spawn.cpp `GameNativeCallCtx`; signatures from VISE
//! 0.4.0 docs natives-verified-1.0.2.1.md and docs/re-deep, re-shards (cells of 8 bytes; entity and vector = 2 cells);
//! ScriptedAnimParams layout from docs/re-deep/ped-flags-anims-tasks-1.0.2.1.md s5.2. Every prologue and stub of
//! the table was checked against game_scarlett_master.exe 1.0.2.1 on disk (56 of 56, 2026-12-11).

/// One native the tracer knows without the map file: hash, canonical name, handler RVA (build 1.0.2.1), signature
/// (`""` = unknown: generic formatting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub hash: u64,
    pub name: &'static str,
    pub rva: u32,
    pub sig: &'static str,
}

const fn k(hash: u64, name: &'static str, rva: u32, sig: &'static str) -> Known {
    Known { hash, name, rva, sig }
}

/// The default set, from VISE 0.4.0's native map (every entry matching DEFAULT_SET). Signatures where VISE's docs
/// give one. `anim` = pointer to a 0x90-byte ScriptedAnimParams; `str` = pointer that may be a C string.
pub const KNOWN: &[Known] = &[
    k(0x6E60C14FB1196778, "ANIMSCENE::CREATE_ANIM_SCENE", 0x04BF3120, "u32,u64,u32,b,b->u64"),
    k(0x44F20B4EC549384F, "ANIMSCENE::IS_ENTITY_PLAYING_ANIM_SCENE", 0x03C0E450, "h,u32,v3->b"),
    k(0x873F10C9063A3585, "ANIMSCENE::TAKE_OWNERSHIP_OF_ANIM_SCENE", 0x04BF9C50, "i32->u64"),
    k(0xEE566962A01B2640, "ANIMSCENE::_CAN_CREATE_ANIM_SCENE", 0x04BF2660, "u32->b"),
    k(0x9537FF710F2109A1, "ANIMSCENE::_FIND_SCENE_FOR_ENTITY", 0x04BF3A70, "h->u64"),
    k(0x900CAA52D9109732, "ANIMSCENE::_IS_ANIM_SCENE_REGISTERED", 0x04BF52F0, "u32->b"),
    k(0x5729033625EDA6F2, "ANIMSCENE::_IS_CUTSCENE_PLAYING", 0x04BF56C0, ""),
    k(0x5856A33AB305C4EB, "ANIMSCENE::_REGISTER_ANIM_SCENE_BY_NAME", 0x04BF79F0, "u32,str->"),
    k(0x9AA2150E664D5D1C, "ANIMSCENE::_SET_BREAKOUT_ARCHETYPE", 0x04BD5D90, ""),
    k(0x904F5A6D023F2080, "CAMERA::ATTACH_CAM_TO_ENTITY", 0x03CCD8E0, "i32,h,v3,b->"),
    k(0xB3FCDB35203E1B5B, "CAMERA::ATTACH_CAM_TO_PED_BONE", 0x03CCD950, "i32,h,i32,v3,b->"),
    k(0x15B993B9A8320786, "CAMERA::CREATE_CAMERA", 0x03CCFE80, "u32,b->i32"),
    k(0xD81D29F467466460, "CAMERA::CREATE_CAMERA_WITH_PARAMS", 0x03CCFEE0, "u32,v3,v3,f32,b,i32->i32"),
    k(0xE3C5BF3D6B74C6CB, "CAMERA::POINT_CAM_AT_COORD", 0x03CD5500, "i32,v3->"),
    k(0xF8B2C59E03D79819, "CAMERA::POINT_CAM_AT_ENTITY", 0x03CD5560, "i32,h,v3,b->"),
    k(0x631C84D85C0A271F, "CAMERA::POINT_CAM_AT_PED_BONE", 0x03CD55D0, "i32,h,i32,v3,b->"),
    k(0x1B6BD1B0CCD7EE98, "CAMERA::RENDER_SCRIPT_CAMS", 0x03CD5EE0, "b,b,i32,b,b,i32->"),
    k(0x9EC7FF3778D6A435, "CAMERA::SET_CAM_ACTIVE", 0x03CD64A0, "i32,b->"),
    k(0x783E537074EA51D6, "CAMERA::SET_CAM_ACTIVE_WITH_INTERP", 0x03CD6440, "i32,i32,i32,i32,i32->"),
    k(0x611B6219061182BE, "CAMERA::SET_CAM_COORD", 0x03CD6540, "i32,v3,b->"),
    k(0x77262BD6D89991A6, "CAMERA::SET_CAM_FOV", 0x03CD6640, "i32,f32->"),
    k(0x47C2B2F55B844000, "CAMERA::SET_CAM_PARAMS", 0x03CD6730, "i32,v3,v3,f32,i32,i32,i32,i32,b,b->"),
    k(0xF52878E69C20597E, "CAMERA::SET_CAM_ROT", 0x03CD67E0, "i32,v3,i32,b->"),
    k(0x15235934F23A5F99, "CAMERA::_CREATE_CAMERA_DATA_REQUEST", 0x03212B70, "->u64"),
    k(0x4E5018D56E5FBB01, "CAMERA::_CREATE_CUSTOM_CAMERA_REQUEST", 0x03212AD0, "->u64"),
    k(0x78F783259F24AAFF, "CAMERA::_CREATE_GAMEPLAY_HINT", 0x03212BC0, "->u64"),
    k(0x1A708DE222F483A5, "CAMERA::_IS_CAMERA_DATA_DICT_LOADED", 0x03CD3C60, "u32->b"),
    k(0x389BC6BE95B2DDB0, "CAMERA::_LOAD_CAMERA_DATA_DICT", 0x03CD4C30, "u32->"),
    k(0x6C6C9CD486741BC3, "CAMERA::_UNLOAD_CAMERA_DATA_DICT", 0x03CD9B40, "u32->"),
    k(0xF9F5FD94F97BC258, "ENTITY::SET_ENTITY_COORDS", 0x03C13760, "h,v3,b,b,b,b,f32->"),
    k(0x53E25C7ADC65CCAE, "ENTITY::SET_ENTITY_COORDS_NO_OFFSET", 0x03C136D0, "h,v3,b,b,b,f32->"),
    k(0xBA3B9AE430D463F9, "ENTITY::SET_ENTITY_HEADING", 0x03C13B80, "h,f32->"),
    k(0x79216EA6879A6E26, "ENTITY::STOP_ENTITY_ANIM", 0x03C17410, ""),
    k(0x41ED1695DFC41002, "ENTITY::_SET_ENTITY_COORDS_AND_HEADING", 0x03C13640, "h,v3,f32,b,b,f32->"),
    k(0xA3DF0FC3F6E71CA9, "ENTITY::_SET_ENTITY_COORDS_AND_HEADING_NO_OFFSET", 0x03C135B0, ""),
    k(0xDF6B189FEBC2F881, "GRAPHICS::_SET_TIMECYCLE_MODIFIER_BY_HASH", 0x03C16530, "u32->"),
    k(0xD69755B93B2427DE, "ITEMDATABASE::_ITEMDATABASE_GET_ITEM_SHOP_COST", 0x03E8DA70, ""),
    k(0xF84A314BE7F31CCE, "ITEMDATABASE::_ITEMDATABASE_GET_ITEM_SHOP_MODIFIER_INFO", 0x03E8DAE0, ""),
    k(0x007D089A5F4A8CBA, "ITEMDATABASE::_ITEMDATABASE_GET_ITEM_SHOP_OVERRIDES_COUNT", 0x03E8DBA0, ""),
    k(0xF1F90ECDD790EABF, "ITEMDATABASE::_ITEMDATABASE_GET_ITEM_SHOP_OVERRIDE_INFO", 0x03E8DB40, ""),
    k(0x1AA4540B8F029320, "MISC::_ON_SHOP_MENU_TOGGLED", 0x03E8E790, ""),
    k(0x68679A54F36E038F, "MISC::_SET_ALL_SELL_SHOP_HASHES", 0x04462030, ""),
    k(0x4A08B8D89855593D, "MISC::_TELEMETRY_SHOP_ENTRY", 0x044CAFC0, ""),
    k(0xD7E9B1D714DD08B9, "MISC::_TELEMETRY_SHOP_EXIT", 0x044CB020, ""),
    k(0xC6FD3C19A4EC27C8, "MISC::_TELEMETRY_SHOP_ITEM_EQUIPPED", 0x044CB060, ""),
    k(0x7880016D630AF556, "MISC::_TELEMETRY_SHOP_TV_TOGGLED", 0x044CB0C0, ""),
    k(0xEF80ED90D5803629, "MISC::_TELEMETRY_SHOP_WARDROBE_CHANGE", 0x044CB120, ""),
    k(0xF280EAF2AC80BB34, "STREAMING::DOES_ANIM_DICT_EXIST", 0x04468BB0, "u32->b"),
    k(0xFF64BF35D8009017, "STREAMING::HAS_ANIM_DICT_LOADED", 0x04469400, "u32->b"),
    k(0xAC5CC2B9B89CEBAF, "STREAMING::REMOVE_ANIM_DICT", 0x04469C50, "u32->"),
    k(0xCDE06B4B579D5D52, "STREAMING::REQUEST_ANIM_DICT", 0x04469DE0, "u32->"),
    k(0xB818030E885E113A, "TASK::PLAY_ENTITY_SCRIPTED_ANIM", 0x044C15B0, "h,anim->"),
    k(0xF9BD99BB3DCD64FD, "TASK::TASK_ENTER_ANIM_SCENE", 0x044C4C90, "h,u64->u64"),
    k(0xEDF4BCCE7422ED10, "VEHICLE::_GET_SHOP_TYPES_FOR_MOD_ITEM", 0x04A85CC0, ""),
    k(0xE9DBC6AEE3CA9477, "VEHICLE::_GET_SHOP_TYPES_FOR_VEHICLE_ITEM", 0x04A85D10, ""),
    k(0xF8E8A410C61F68B1, "VEHICLE::_GET_SHOP_VEHICLE_PRESETS", 0x04A85D60, ""),
];

/// The law / crime-report set (owner 12-20: how the game's own witnesses call the police, for the fur callout), off
/// unless `native_trace_set` names it (e.g. `only: LAW::*, AUDIO::_QUEUE_LAW_REPORT_*, ...`). Hashes and handler RVAs
/// from VISE's native map (natives.1.0.2.1.json, also data/natives.1.0.2.1.json); signatures from VISE docs re-deep
/// law-peds-world 1.5, re-shards combat-weapons-law / sweep-veh-obj-systems / hud-ui-camera / sweep-ped-entity-player
/// (cells as unpacked by each handler); TASK_START_SCENARIO_IN_PLACE_HASH as Kerosene src/npc.cpp calls it. `mem` =
/// a pointer whose bytes are dumped after the call: the crime record of _MAKE_PED_REPORT_CRIME / REPORT_CRIME (its
/// implementation 0x03E9A600 reads bytes +0x08..+0x9E of it, read in game_scarlett_master.exe), the faction trace of
/// _REPORT_PED_CRIME_WITH_ID, the info _GET_WITNESS_INFO_FOR_PED fills. Every stub's shape and embedded hash was
/// checked against game_scarlett_master.exe 1.0.2.1 on disk (36 of 36, 2026-12-20).
pub const LAW: &[Known] = &[
    k(0x9D19D207FE70CF28, "LAW::_MAKE_PED_REPORT_CRIME", 0x03E8E5D0, "h,mem->b"),
    k(0xF787567009FC7988, "LAW::REPORT_CRIME", 0x03E8F370, "mem->"),
    k(0x034AA91DFBAF133D, "LAW::_REPORT_PED_CRIME_WITH_ID", 0x03C1B330, "h,mem,u64->u64"),
    k(0x4E6568CC610F8304, "LAW::_CREATE_INCIDENT_WITH_PED", 0x03E83800, "h,i32,i32->i32"),
    k(0x075570F6E288FDC5, "LAW::_IMMEDIATELY_REPORT_INCIDENT", 0x03E825E0, "i32->"),
    k(0x5B81B0768A340DF4, "LAW::_CREATE_LAW_DISPATCH_RESPONSE_FOR_COORDS", 0x03E83980, "h,v3,i32,i32,u32,i32,b->i32"),
    k(0x40EE23F48CCDCC65, "LAW::_REQUEST_POLICE_SPAWN_AT_COORDS", 0x03E8F7F0, "v3,v3,u32,h,i32,b->b"),
    k(0xD317566F3DD50699, "LAW::_APPLY_APPEARANCE_HEAT", 0x044BCBF0, "i32,i32,b->"),
    k(0x08C4045CB9167622, "LAW::_CONFIGURE_CLOTHING_HEAT", 0x044BD980, "i32,i32,b->"),
    k(0x2A828C7687AE881B, "LAW::SUPPRESS_CRIME_THIS_FRAME", 0x03E926E0, "h,u32,i32,i32,i32->"),
    k(0x6943D1B100141A55, "LAW::_BLOCK_PED_CRIME_TYPE", 0x03E82D00, "h,u32,b->"),
    k(0xD7790B74961E7E88, "LAW::ARE_WITNESSES_ACTIVE", 0x03E82BD0, "h->b"),
    k(0xC10B2518DEDEC47C, "LAW::_GET_WITNESS_INFO_FOR_PED", 0x03E88B70, "h,mem->"),
    k(0x920EFDFEADD08B9C, "LAW::_GET_ALL_LAW_WITNESSES_OF_PED", 0x03E84950, "h,u64->"),
    k(0x05963394343308C0, "PLAYER::REPORT_POLICE_SPOTTED_PLAYER", 0x03E8F3C0, "h,i32->"),
    k(0x88C97E5E37D82C5F, "PLAYER::SET_PLAYER_WANTED_LEVEL", 0x03E91DB0, "h,i32->"),
    // the incident side (Kerosene research/relationships: the title's scripts poll the first four many times a second, so
    // they also prove the tracer sees script calls; police-response-time (GPL-3.0) drives the incident ones), 12-20
    k(0xEA75345552BFE39C, "LAW::IS_LAW_INCIDENT_ACTIVE", 0x03E8BD00, "h,i32,b->b"),
    k(0x2BEDDB95C60D4E45, "MISC::IS_INCIDENT_VALID", 0x03E8BD90, "i32,b->b"),
    k(0xEBE3619BEB718537, "LAW::_GET_CRIME_DISPATCH_TYPE_FOR_PLAYER", 0x03E84FA0, "h,i32,b->u32"),
    k(0xF6740262543ACD06, "PLAYER::GET_PLAYER_WANTED_LEVEL", 0x03E885A0, "h->i32"),
    k(0xE206F7AA8E825DD7, "LAW::_GET_TIME_SINCE_LAST_SEEN_BY_LAW", 0x03E87F20, ""),
    k(0xC6083B9EAAA46238, "LAW::_GET_WANTED_INCIDENT_FOR_PED", 0x03E88160, "h,u32,b->i32"),
    k(0xC2F0F59F0FE34DE2, "LAW::_SET_WANTED_ALERT_SUPPRESSION_BLOCKED", 0x03E91A00, "i32,b->"),
    k(0xD83248EA117A958C, "LAW::_SET_WANTED_FORCE_MAX_RESPONSE", 0x03E91CD0, "i32->"),
    k(0x7042B9CCAD69C9EC, "PLAYER::SET_DISPATCH_COPS_FOR_PLAYER", 0x03E90440, "i32,b->"),
    k(0xF625BBF071B1E61D, "AUDIO::_QUEUE_LAW_REPORT_WITNESS_AT_COORDS", 0x04BF7950, "h,v3,u32,i32->b"),
    k(0xD9C01B4B8F539DCA, "AUDIO::_QUEUE_LAW_REPORT_INCIDENT_AT_COORDS", 0x04BF76B0, "h,v3,u32,i32->b"),
    k(0xE97A422A2EF46064, "AUDIO::_QUEUE_LAW_REPORT_CRIME", 0x04BF7630, "u32,h->b"),
    k(0x30378601D0006082, "AUDIO::_QUEUE_LAW_REPORT_PED", 0x04BF77B0, "h,b->b"),
    k(0x6BB578E4FC89D874, "AUDIO::_QUEUE_LAW_REPORT_LOCATION", 0x04BF7750, "v3->b"),
    k(0x3020D780C1CFFDD7, "AUDIO::_QUEUE_LAW_REPORT_SUSPECT_VEHICLE", 0x04BF7830, ""),
    k(0x45C3A922203A309E, "AUDIO::_QUEUE_LAW_REPORT_VEHICLE_ON_STREET", 0x04BF78C0, ""),
    k(0x2EFDEBB5CEDC5AA1, "MOBILE::_CREATE_MOBILE_PHONE_FOR_PED", 0x04C12940, ""),
    k(0xC0E4642E65478112, "MOBILE::_SET_MOBILE_PHONE_STATE_FOR_PED", 0x04C16E80, ""),
    k(0x5014CBD0304182E2, "MOBILE::_SET_MOBILE_PHONE_TASK_STATE_FOR_PED", 0x04C18380, ""),
    k(0xEDD6EAB0ADB4ABC9, "TASK::TASK_START_SCENARIO_IN_PLACE_HASH", 0x044C85F0, "h,u32,i32,b,i32,f32,b->"),
];

/// Every native the tracer knows without the map file: the default set's table, then the law set.
fn table() -> impl Iterator<Item = &'static Known> {
    KNOWN.iter().chain(LAW)
}

/// What is hooked when `native_trace_set` does not say otherwise. Names (`NS::NAME` or `NAME`), `*` globs, or hex
/// hashes. TASK_PLAY_ANIM / TASK_PLAY_ANIM_ADVANCED are removed in this build (VISE re-deep s5: replaced by
/// PLAY_ENTITY_SCRIPTED_ANIM); they stay listed so the log says so (`native_trace_missing`).
pub const DEFAULT_SET: &[&str] = &[
    "STREAMING::*ANIM_DICT*",
    "TASK::TASK_PLAY_ANIM*",
    "TASK::PLAY_ENTITY_SCRIPTED_ANIM",
    "ENTITY::STOP_ENTITY_ANIM",
    "*ANIM_SCENE*",
    "ANIMSCENE::*",
    "CAMERA::*CAMERA_DATA*",
    "CAMERA::_CREATE_CUSTOM_CAMERA_REQUEST",
    "CAMERA::_CREATE_GAMEPLAY_HINT",
    "CAMERA::CREATE_CAM*",
    "CAMERA::SET_CAM_COORD",
    "CAMERA::SET_CAM_ROT",
    "CAMERA::SET_CAM_FOV",
    "CAMERA::SET_CAM_PARAMS",
    "CAMERA::SET_CAM_ACTIVE*",
    "CAMERA::POINT_CAM_AT*",
    "CAMERA::ATTACH_CAM_TO*",
    "CAMERA::RENDER_SCRIPT_CAMS",
    "ENTITY::SET_ENTITY_HEADING",
    "ENTITY::SET_ENTITY_COORDS",
    "ENTITY::SET_ENTITY_COORDS_NO_OFFSET",
    "ENTITY::_SET_ENTITY_COORDS_AND_HEADING",
    "ENTITY::_SET_ENTITY_COORDS_AND_HEADING_NO_OFFSET",
    "GRAPHICS::_SET_TIMECYCLE_MODIFIER_BY_HASH",
    "*SHOP*",
    "*TATTOO*",
    "*NAIL*",
];

/// At most this many handlers are hooked (a wide glob is cut here, and the cut is logged).
pub const MAX_HOOKS: usize = 128;
pub const DEFAULT_RATE: u32 = 20;
/// The VISE map file, relative to the folder of our DLL (VISE's `bin/profiles`).
pub const MAP_FILE: &str = "profiles/natives.1.0.2.1.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub on: bool,
    /// Final spec list (defaults, plus / minus / replaced by `native_trace_set`).
    pub set: Vec<String>,
    /// Lines per second per native at most.
    pub rate: u32,
}

fn is_on(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true")
}

/// `native_trace = on|off` (default off); `native_trace_set = A, B` adds to the default set, `= only: A, B` replaces
/// it, an item `-A` takes A out (by exact spec text or by any name it would match); `native_trace_rate = 1..1000`
/// (default 20). Last line wins for `native_trace` and the rate; `native_trace_set` lines apply in order.
pub fn parse_config(text: &str) -> (Config, Vec<String>) {
    let mut cfg = Config { on: false, set: DEFAULT_SET.iter().map(|s| s.to_string()).collect(), rate: DEFAULT_RATE };
    let mut warns = Vec::new();
    for line in text.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("");
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim().to_ascii_lowercase().as_str() {
            "native_trace" => cfg.on = is_on(v),
            "native_trace_rate" => match v.trim().parse::<u32>() {
                Ok(n) if (1..=1000).contains(&n) => cfg.rate = n,
                _ => warns.push(format!("native_trace_rate = {} not 1..1000; kept {}", v.trim(), cfg.rate)),
            },
            "native_trace_set" => {
                let mut v = v.trim();
                if let Some(rest) = v.strip_prefix("only:").or_else(|| v.strip_prefix("ONLY:")) {
                    cfg.set.clear();
                    v = rest;
                }
                for item in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(gone) = item.strip_prefix('-') {
                        let gone = gone.trim();
                        let before = cfg.set.len();
                        cfg.set.retain(|s| !s.eq_ignore_ascii_case(gone));
                        if cfg.set.len() == before {
                            // not a spec of its own: kept as a removal, applied by `select`
                            cfg.set.push(format!("-{gone}"));
                        }
                    } else if !cfg.set.iter().any(|s| s.eq_ignore_ascii_case(item)) {
                        cfg.set.push(item.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    (cfg, warns)
}

/// One native of the VISE map (or of [`KNOWN`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapEntry {
    pub hash: u64,
    pub name: String,
    pub rva: u32,
}

fn hex_u64(s: &str) -> Option<u64> {
    let s = s.trim();
    let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    u64::from_str_radix(h, 16).ok()
}

/// The string value of `"key": "value"` inside `obj` (VISE's map has only flat string fields).
fn field<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let at = obj.find(&format!("\"{key}\""))?;
    let rest = &obj[at + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(&rest[..rest.find('"')?])
}

/// Entries of a VISE `vise.native_map.v1` file that have hash, name and rva. Anything else is skipped.
pub fn parse_map(text: &str) -> Vec<MapEntry> {
    let Some(start) = text.find("\"natives\"") else { return Vec::new() };
    let mut out = Vec::new();
    for chunk in text[start..].split('{').skip(1) {
        let obj = chunk.split('}').next().unwrap_or("");
        let (Some(h), Some(n), Some(r)) = (field(obj, "hash"), field(obj, "name"), field(obj, "rva")) else { continue };
        let (Some(hash), Some(rva)) = (hex_u64(h), hex_u64(r)) else { continue };
        if hash == 0 || n.is_empty() || rva == 0 || rva > u64::from(u32::MAX) {
            continue;
        }
        out.push(MapEntry { hash, name: n.to_string(), rva: rva as u32 });
    }
    out
}

/// `*` glob, ASCII case-insensitive.
pub fn glob(pat: &str, s: &str) -> bool {
    let (p, s) = (pat.to_ascii_uppercase(), s.to_ascii_uppercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == s;
    }
    let mut rest = s.as_str();
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(part) else { return false };
            rest = r;
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            let Some(at) = rest.find(part) else { return false };
            rest = &rest[at + part.len()..];
        }
    }
    true
}

/// Whether one spec item (name with or without namespace, glob, or hex hash) names this native.
pub fn spec_matches(spec: &str, name: &str, hash: u64) -> bool {
    let spec = spec.trim();
    if let Some(h) = hex_u64(spec) {
        return h == hash;
    }
    let short = name.rsplit("::").next().unwrap_or(name);
    if spec.contains("::") {
        glob(spec, name)
    } else {
        glob(spec, short)
    }
}

/// The natives to hook, in table order (KNOWN and LAW first, then the map's others), at most [`MAX_HOOKS`]; and the spec
/// items that named nothing (exact names absent from this build, e.g. TASK_PLAY_ANIM). `cut` = how many matched past
/// the cap.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub chosen: Vec<MapEntry>,
    pub unmatched: Vec<String>,
    pub cut: usize,
}

pub fn select(spec: &[String], map: &[MapEntry]) -> Selection {
    let mut all: Vec<MapEntry> = table().map(|k| MapEntry { hash: k.hash, name: k.name.to_string(), rva: k.rva }).collect();
    for m in map {
        if !all.iter().any(|a| a.hash == m.hash) {
            all.push(m.clone());
        }
    }
    let (minus, plus): (Vec<&String>, Vec<&String>) = spec.iter().partition(|s| s.starts_with('-'));
    let mut sel = Selection::default();
    for s in &plus {
        if !all.iter().any(|e| spec_matches(s, &e.name, e.hash)) {
            sel.unmatched.push(s.to_string());
        }
    }
    for e in all {
        let wanted = plus.iter().any(|s| spec_matches(s, &e.name, e.hash));
        let removed = minus.iter().any(|s| spec_matches(&s[1..], &e.name, e.hash));
        if wanted && !removed {
            if sel.chosen.len() < MAX_HOOKS {
                sel.chosen.push(e);
            } else {
                sel.cut += 1;
            }
        }
    }
    sel
}

/// Signature of a native (from [`KNOWN`] or [`LAW`]): for `""` nothing.
pub fn sig_of(hash: u64) -> &'static str {
    table().find(|k| k.hash == hash).map(|k| k.sig).unwrap_or("")
}

// ------------------------------------------------------------------ formatting

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    H,
    V3,
    F32,
    I32,
    U32,
    U64,
    B,
    Str,
    Anim,
    /// A pointer to bytes dumped after the call ([`MEM_BYTES`] of them, [`fmt_mem`]).
    Mem,
}

impl Ty {
    pub fn cells(self) -> usize {
        match self {
            Ty::H | Ty::V3 => 2,
            _ => 1,
        }
    }
    fn parse(s: &str) -> Option<Ty> {
        Some(match s.trim() {
            "h" => Ty::H,
            "v3" => Ty::V3,
            "f32" => Ty::F32,
            "i32" => Ty::I32,
            "u32" => Ty::U32,
            "u64" => Ty::U64,
            "b" => Ty::B,
            "str" => Ty::Str,
            "anim" => Ty::Anim,
            "mem" => Ty::Mem,
            _ => return None,
        })
    }
}

/// `"h,v3,f32->u64"` into argument types and return type (`None` = void). `None` for `""` or a bad signature.
pub fn parse_sig(sig: &str) -> Option<(Vec<Ty>, Option<Ty>)> {
    let (a, r) = sig.split_once("->")?;
    let args = if a.trim().is_empty() { Vec::new() } else { a.split(',').map(Ty::parse).collect::<Option<Vec<_>>>()? };
    let ret = if r.trim().is_empty() { None } else { Some(Ty::parse(r)?) };
    Some((args, ret))
}

/// A float as short text: up to 4 decimals, trailing zeros cut (`1.5`, `-0.25`, `100`), `nan` / `inf`.
pub fn fmt_f32(v: f32) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// Whether 32 bits look like a float a script would pass (finite, 0.001 <= |v| <= 100000). Hashes and small ints do
/// not (they decode to huge or denormal values).
pub fn plausible_f32(bits: u32) -> bool {
    let v = f32::from_bits(bits);
    v.is_finite() && (1e-3..=1e5).contains(&v.abs())
}

fn lo(c: u64) -> u32 {
    c as u32
}
fn hi(c: u64) -> u32 {
    (c >> 32) as u32
}
fn f(c: u32) -> String {
    fmt_f32(f32::from_bits(c))
}

/// Whether a cell may be a pointer worth reading as a string (canonical user address).
pub fn pointer_like(c: u64) -> bool {
    (0x1_0000..0x7FFF_FFFF_0000).contains(&c)
}

/// A C string at the start of `bytes`: 2..=64 printable ASCII bytes then NUL. Characters the log line cannot hold
/// (space, `=`, `;`, `,`, quote) become `_`.
pub fn c_string(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0)?;
    if !(2..=64).contains(&end) || !bytes[..end].iter().all(|b| (0x21..0x7F).contains(b) || *b == b' ') {
        return None;
    }
    Some(bytes[..end].iter().map(|&b| if matches!(b, b' ' | b'=' | b';' | b',' | b'"') { '_' } else { b as char }).collect())
}

/// One cell without a type: `0` / hex, with `~x` (float) or `~x,y` (two packed floats) when the bits look like
/// floats, or `s:text` when `string` found a C string there.
pub fn fmt_generic(c: u64, string: &dyn Fn(u64) -> Option<String>) -> String {
    if c == 0 {
        return "0".into();
    }
    if pointer_like(c) && !plausible_f32(lo(c)) {
        if let Some(s) = string(c) {
            return format!("s:{s}");
        }
    }
    let mut out = format!("0x{c:x}");
    match (plausible_f32(lo(c)), hi(c)) {
        (true, 0) => out += &format!("~{}", f(lo(c))),
        (true, h) if plausible_f32(h) || h == 0x8000_0000 => out += &format!("~{},{}", f(lo(c)), f(h)),
        _ => {}
    }
    out
}

/// One typed value from `cells` (which hold at least `t.cells()`).
pub fn fmt_typed(t: Ty, cells: &[u64], string: &dyn Fn(u64) -> Option<String>) -> String {
    let c = cells[0];
    match t {
        Ty::H => format!("h:0x{:x}:0x{:x}", c, cells[1]),
        Ty::V3 => format!("({},{},{})", f(lo(c)), f(hi(c)), f(lo(cells[1]))),
        Ty::F32 => f(lo(c)),
        Ty::I32 => (lo(c) as i32).to_string(),
        Ty::U32 => format!("0x{:08x}", lo(c)),
        Ty::U64 => format!("0x{c:x}"),
        Ty::B => u8::from(lo(c) != 0).to_string(),
        Ty::Str => match (c != 0).then(|| string(c)).flatten() {
            Some(s) => format!("s:{s}"),
            None => format!("0x{c:x}"),
        },
        Ty::Anim | Ty::Mem => format!("p:0x{c:x}"),
    }
}

/// How many bytes a `mem` argument dumps (the crime record's last field read is +0x9E).
pub const MEM_BYTES: usize = 0x100;

/// A `mem` argument's dump as one log value: its argument index, `:`, the bytes in hex with trailing zero bytes cut
/// (`/n` = how many bytes were read).
pub fn fmt_mem(arg: usize, b: &[u8]) -> String {
    let end = b.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    let hex: String = b[..end].iter().map(|x| format!("{x:02x}")).collect();
    format!("{arg}:{hex}/{}", b.len())
}

/// The arguments as one log value, `;` between arguments. With a signature its types; cells past it (or all cells
/// without one) generic. Too few cells for the signature: what is there, then `?`.
pub fn fmt_args(sig: Option<&[Ty]>, cells: &[u64], string: &dyn Fn(u64) -> Option<String>) -> String {
    let mut parts = Vec::new();
    let mut i = 0;
    if let Some(sig) = sig {
        for &t in sig {
            if i + t.cells() > cells.len() {
                parts.push("?".to_string());
                i = cells.len();
                break;
            }
            parts.push(fmt_typed(t, &cells[i..], string));
            i += t.cells();
        }
    }
    for &c in &cells[i.min(cells.len())..] {
        parts.push(fmt_generic(c, string));
    }
    if parts.is_empty() { "-".into() } else { parts.join(";") }
}

/// The return value: by its type (`None` with a known signature = void, nothing to log), else generic of cell 0.
pub fn fmt_ret(sig: Option<&(Vec<Ty>, Option<Ty>)>, ret: &[u64; 4], string: &dyn Fn(u64) -> Option<String>) -> Option<String> {
    match sig {
        Some((_, None)) => None,
        Some((_, Some(t))) => Some(fmt_typed(*t, ret, string)),
        None => Some(fmt_generic(ret[0], string)),
    }
}

/// ScriptedAnimParams (0x90 bytes, VISE re-deep s5.2) as one log value.
pub fn fmt_anim_params(b: &[u8]) -> Option<String> {
    if b.len() < 0x90 {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let fl = |o: usize| fmt_f32(f32::from_bits(u32_at(o)));
    Some(format!(
        "dict:0x{:08x},clip:0x{:08x},blend_in:{},blend_out:{},rate:{},dur:{},phase:{},weight:{},flags:0x{:x},flags2:0x{:x},ik:0x{:x},pos:({}/{}/{}),rot:({}/{}/{}),filter:0x{:x},flag:{}",
        u32_at(0x08), u32_at(0x0C), fl(0x10), fl(0x14), fl(0x18), u32_at(0x1C) as i32, fl(0x20), fl(0x24),
        u64_at(0x38), u64_at(0x40), u64_at(0x48), fl(0x58), fl(0x5C), fl(0x60), fl(0x68), fl(0x6C), fl(0x70), u64_at(0x7C), b[0x88]
    ))
}

// ------------------------------------------------------------------ filter, dedupe, rate

/// Whether the caller's return address lies in the game's image (a game script's call through the script VM). Calls
/// from VISE (its native trampoline, plugins, our DLL through VISE) return into vise_core.dll: not traced.
pub fn from_game(ret: usize, base: usize, size: usize) -> bool {
    base != 0 && ret >= base && ret < base.saturating_add(size)
}

/// FNV-1a over the call's arguments, return cells and script thread (dedupe key).
pub fn call_key(cells: &[u64], ret: &[u64; 4], tid: u32) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |v: u64| {
        for b in v.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    eat(cells.len() as u64);
    cells.iter().for_each(|&c| eat(c));
    ret.iter().for_each(|&c| eat(c));
    eat(u64::from(tid));
    h
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Log it; `rep` identical calls and `dropped` rate-limited calls came since the last line of this native.
    Emit { rep: u32, dropped: u32 },
    /// The same call as the last one logged for this native.
    Repeat,
    /// Over the rate for this second.
    Drop,
}

/// Per-native dedupe and rate limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gate {
    last: Option<u64>,
    rep: u32,
    dropped: u32,
    win_start: u64,
    in_win: u32,
}

impl Gate {
    pub const fn new() -> Gate {
        Gate { last: None, rep: 0, dropped: 0, win_start: 0, in_win: 0 }
    }

    pub fn check(&mut self, key: u64, now_ms: u64, per_s: u32) -> Verdict {
        if self.last == Some(key) {
            self.rep = self.rep.saturating_add(1);
            return Verdict::Repeat;
        }
        if now_ms.saturating_sub(self.win_start) >= 1000 || now_ms < self.win_start {
            self.win_start = now_ms;
            self.in_win = 0;
        }
        if self.in_win >= per_s {
            self.dropped = self.dropped.saturating_add(1);
            return Verdict::Drop;
        }
        self.in_win += 1;
        self.last = Some(key);
        let v = Verdict::Emit { rep: self.rep, dropped: self.dropped };
        self.rep = 0;
        self.dropped = 0;
        v
    }

    /// Counts not yet reported (for the off / summary line).
    pub fn pending(&self) -> (u32, u32) {
        (self.rep, self.dropped)
    }
}

// ------------------------------------------------------------------ replay helper (not wired)

/// A value recovered from `ev=native_trace` lines, ready for our own code. NOT WIRED: findings/DH-native-trace.md s5
/// says where each would go (anim_play's TSV list, section_cam's framing).
#[derive(Clone, Debug, PartialEq)]
pub enum Recorded {
    /// PLAY_ENTITY_SCRIPTED_ANIM params: one row of the animations TSV (`villain-wear-anims.tsv`).
    Anim { dict: u32, clip: u32, flags: u64, pos: [f32; 3], rot: [f32; 3] },
    /// REQUEST_ANIM_DICT: a dictionary the shop loads.
    Dict(u32),
    /// SET_CAM_COORD / SET_CAM_ROT / SET_CAM_FOV / CREATE_CAMERA_WITH_PARAMS / SET_CAM_PARAMS: a script camera value.
    Cam { cam: i32, pos: Option<[f32; 3]>, rot: Option<[f32; 3]>, fov: Option<f32> },
    /// ENTITY setters: where and how the shop stands the ped.
    Place { pos: Option<[f32; 3]>, heading: Option<f32> },
    /// _LOAD_CAMERA_DATA_DICT / _SET_TIMECYCLE_MODIFIER_BY_HASH / CREATE_ANIM_SCENE: an asset hash.
    Asset { what: &'static str, hash: u32 },
}

fn kv<'a>(kvs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    kvs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn parse_v3(s: &str, sep: char) -> Option<[f32; 3]> {
    let s = s.strip_prefix('(')?.strip_suffix(')')?;
    let v: Vec<f32> = s.split(sep).map(|x| x.parse::<f32>().ok()).collect::<Option<_>>()?;
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

fn parse_u32(s: &str) -> Option<u32> {
    u32::from_str_radix(s.strip_prefix("0x")?, 16).ok()
}

/// One parsed `ev=native_trace` line (as `probe_logic::parse_line` gives it) into a [`Recorded`], when the native is
/// one the replay knows.
pub fn replay_of(kvs: &[(String, String)]) -> Option<Recorded> {
    if kv(kvs, "ev")? != "native_trace" {
        return None;
    }
    let n = kv(kvs, "n")?;
    let a: Vec<&str> = kv(kvs, "a").unwrap_or("-").split(';').collect();
    let num = |i: usize| a.get(i).and_then(|s| s.parse::<f32>().ok());
    let v3 = |i: usize| a.get(i).and_then(|s| parse_v3(s, ','));
    let cam = || a.first().and_then(|s| s.parse::<i32>().ok());
    match n {
        "PLAY_ENTITY_SCRIPTED_ANIM" => {
            let p = kv(kvs, "anim")?;
            let field = |name: &str| p.split(',').find_map(|f| f.strip_prefix(name).and_then(|r| r.strip_prefix(':')));
            Some(Recorded::Anim {
                dict: parse_u32(field("dict")?)?,
                clip: parse_u32(field("clip")?)?,
                flags: u64::from_str_radix(field("flags")?.strip_prefix("0x")?, 16).ok()?,
                pos: parse_v3(field("pos")?, '/')?,
                rot: parse_v3(field("rot")?, '/')?,
            })
        }
        "REQUEST_ANIM_DICT" => Some(Recorded::Dict(parse_u32(a.first()?)?)),
        "SET_CAM_COORD" => Some(Recorded::Cam { cam: cam()?, pos: Some(v3(1)?), rot: None, fov: None }),
        "SET_CAM_ROT" => Some(Recorded::Cam { cam: cam()?, pos: None, rot: Some(v3(1)?), fov: None }),
        "SET_CAM_FOV" => Some(Recorded::Cam { cam: cam()?, pos: None, rot: None, fov: Some(num(1)?) }),
        "SET_CAM_PARAMS" => Some(Recorded::Cam { cam: cam()?, pos: Some(v3(1)?), rot: Some(v3(2)?), fov: Some(num(3)?) }),
        "CREATE_CAMERA_WITH_PARAMS" => {
            let r = kv(kvs, "r").and_then(|s| s.parse::<i32>().ok())?;
            Some(Recorded::Cam { cam: r, pos: Some(v3(1)?), rot: Some(v3(2)?), fov: Some(num(3)?) })
        }
        "SET_ENTITY_HEADING" => Some(Recorded::Place { pos: None, heading: Some(num(1)?) }),
        "SET_ENTITY_COORDS" | "SET_ENTITY_COORDS_NO_OFFSET" => Some(Recorded::Place { pos: Some(v3(1)?), heading: None }),
        "_SET_ENTITY_COORDS_AND_HEADING" => Some(Recorded::Place { pos: Some(v3(1)?), heading: Some(num(2)?) }),
        "_LOAD_CAMERA_DATA_DICT" => Some(Recorded::Asset { what: "camera_dict", hash: parse_u32(a.first()?)? }),
        "_SET_TIMECYCLE_MODIFIER_BY_HASH" => Some(Recorded::Asset { what: "timecycle", hash: parse_u32(a.first()?)? }),
        "CREATE_ANIM_SCENE" => Some(Recorded::Asset { what: "anim_scene", hash: parse_u32(a.first()?)? }),
        _ => None,
    }
}

/// A recorded animation as one row of the animations TSV (category, name, dict_hash, clip_hash, looped, upper_body,
/// group; cac_core::anims::parse_tsv). Looped = eAnimFlags bit 0 (anims::FLAG_LOOP).
pub fn tsv_row(category: &str, name: &str, dict: u32, clip: u32, flags: u64) -> String {
    format!("{category}\t{name}\t0x{dict:08x}\t0x{clip:08x}\t{}\t0\t", if flags & 1 != 0 { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_str(_: u64) -> Option<String> {
        None
    }

    #[test]
    fn config_defaults_and_keys() {
        let (c, w) = parse_config("");
        assert!(w.is_empty() && !c.on && c.rate == DEFAULT_RATE);
        assert_eq!(c.set.len(), DEFAULT_SET.len());
        let (c, w) = parse_config("native_trace = ON # yes\nnative_trace_rate = 5\nnative_trace_set = SET_CAM_FOV, -*SHOP*, -*NAIL*\n");
        assert!(w.is_empty() && c.on && c.rate == 5);
        assert!(!c.set.iter().any(|s| s == "*SHOP*" || s == "*NAIL*"));
        assert!(c.set.iter().any(|s| s == "CAMERA::SET_CAM_FOV"), "the default item stays");
        assert!(c.set.iter().any(|s| s == "SET_CAM_FOV"), "added");
        let (c, w) = parse_config("native_trace_set = only: REQUEST_ANIM_DICT, 0xBA3B9AE430D463F9\nnative_trace_rate = 0\n");
        assert_eq!(c.set, vec!["REQUEST_ANIM_DICT".to_string(), "0xBA3B9AE430D463F9".to_string()]);
        assert_eq!((w.len(), c.rate), (1, DEFAULT_RATE));
        // a removal that is not a spec of its own applies to matches
        let (c, _) = parse_config("native_trace_set = -SET_ENTITY_COORDS_NO_OFFSET\n");
        let s = select(&c.set, &[]);
        assert!(!s.chosen.iter().any(|e| e.name == "ENTITY::SET_ENTITY_COORDS_NO_OFFSET"));
        assert!(s.chosen.iter().any(|e| e.name == "ENTITY::SET_ENTITY_COORDS"));
    }

    #[test]
    fn table_is_sane_and_default_selects_all_of_it() {
        let all: Vec<&Known> = table().collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| b.hash != a.hash && b.name != a.name), "{}", a.name);
            assert!(a.sig.is_empty() || parse_sig(a.sig).is_some(), "{}: {}", a.name, a.sig);
            assert!(a.name.contains("::"));
        }
        let (c, _) = parse_config("");
        let s = select(&c.set, &[]);
        assert_eq!(s.chosen.len(), KNOWN.len());
        assert_eq!(s.unmatched, vec!["TASK::TASK_PLAY_ANIM*".to_string(), "*TATTOO*".to_string(), "*NAIL*".to_string()], "removed in 1.0.2.1; no TATTOO / NAIL native names in the 0.4.0 map");
        assert_eq!(s.cut, 0);
    }

    #[test]
    fn law_set_is_off_by_default_and_selected_by_name() {
        let (c, _) = parse_config("native_trace = on\nnative_trace_set = only: LAW::*, MISC::IS_INCIDENT_VALID, PLAYER::REPORT_POLICE_SPOTTED_PLAYER, PLAYER::SET_PLAYER_WANTED_LEVEL, PLAYER::GET_PLAYER_WANTED_LEVEL, PLAYER::SET_DISPATCH_COPS_FOR_PLAYER, AUDIO::_QUEUE_LAW_REPORT_*, MOBILE::*PHONE*, TASK::TASK_START_SCENARIO_IN_PLACE_HASH\n");
        let s = select(&c.set, &[]);
        assert_eq!(s.chosen.len(), LAW.len());
        assert!(s.unmatched.is_empty() && s.cut == 0, "{s:?}");
        assert_eq!(sig_of(0x9D19D207FE70CF28), "h,mem->b");
        let (args, ret) = parse_sig(sig_of(0x9D19D207FE70CF28)).unwrap();
        assert_eq!((args.as_slice(), ret), ([Ty::H, Ty::Mem].as_slice(), Some(Ty::B)));
        assert_eq!(fmt_args(Some(&args), &[0x10, 0x20, 0x2_6000_0000], &no_str), "h:0x10:0x20;p:0x260000000");
        let mut b = [0u8; MEM_BYTES];
        b[1] = 0xab;
        b[0x9e] = 1;
        let m = fmt_mem(1, &b);
        assert!(m.starts_with("1:00ab00") && m.ends_with("01/256") && m.len() == 2 + 0x9f * 2 + 4, "{m}");
        assert_eq!(fmt_mem(0, &[0; 4]), "0:/4");
    }

    #[test]
    fn select_by_name_glob_hash_and_map() {
        let map = vec![
            MapEntry { hash: 0x15BCF836160842C5, name: "ENTITY::_SET_ENTITY_COORDS_AND_HEADING_NO_OFFSET_DEFERRED".into(), rva: 0x03CD7190 },
            MapEntry { hash: 0xBA3B9AE430D463F9, name: "ENTITY::SET_ENTITY_HEADING".into(), rva: 0x1 },
        ];
        let s = select(&["SET_ENTITY_HEADING".into(), "*_DEFERRED".into(), "NOPE".into()], &map);
        assert_eq!(s.chosen.len(), 2);
        assert_eq!(s.chosen[0].rva, 0x03C13B80, "KNOWN wins over a map entry of the same hash");
        assert_eq!(s.unmatched, vec!["NOPE".to_string()]);
        assert!(spec_matches("0xcde06b4b579d5d52", "STREAMING::REQUEST_ANIM_DICT", 0xCDE06B4B579D5D52));
        assert!(spec_matches("streaming::*dict*", "STREAMING::REQUEST_ANIM_DICT", 0));
        assert!(!spec_matches("CAMERA::*DICT*", "STREAMING::REQUEST_ANIM_DICT", 0));
        assert!(glob("*SHOP*", "_ON_SHOP_MENU_TOGGLED") && glob("A*", "A") && !glob("*X", "XA") && glob("*", ""));
        let many: Vec<MapEntry> = (0..300u64).map(|i| MapEntry { hash: 0x1000 + i, name: format!("X::N{i}"), rva: 1 }).collect();
        let s = select(&["X::*".into()], &many);
        assert_eq!((s.chosen.len(), s.cut), (MAX_HOOKS, 300 - MAX_HOOKS));
    }

    #[test]
    fn map_parse() {
        let t = r#"{ "schema": "vise.native_map.v1", "natives": [
            { "hash": "0x5192505EB68D5FDD", "name": "AICOVERPOINT::TASK_ENTER_COVER", "rva": "0x04BF9EF0" },
            {"hash":"0x1","name":"X::NO_RVA"},
            {"hash":"zz","name":"X::BAD","rva":"0x10"} ] }"#;
        assert_eq!(parse_map(t), vec![MapEntry { hash: 0x5192505EB68D5FDD, name: "AICOVERPOINT::TASK_ENTER_COVER".into(), rva: 0x04BF9EF0 }]);
        assert!(parse_map("{}").is_empty());
    }

    // first bytes of 1.0.2.1 handlers, read from game_scarlett_master.exe (2026-12-11)
    #[test]
    fn floats_and_generic_cells() {
        assert_eq!(fmt_f32(1.5), "1.5");
        assert_eq!(fmt_f32(-0.25), "-0.25");
        assert_eq!(fmt_f32(100.0), "100");
        assert_eq!(fmt_f32(-0.0), "0");
        assert_eq!(fmt_f32(f32::NAN), "nan");
        assert!(plausible_f32(1.0f32.to_bits()) && !plausible_f32(5) && !plausible_f32(0x6E60C14F));
        assert_eq!(fmt_generic(0, &no_str), "0");
        assert_eq!(fmt_generic(7, &no_str), "0x7");
        assert_eq!(fmt_generic(0x3fc0_0000, &no_str), "0x3fc00000~1.5");
        let packed = u64::from(1.5f32.to_bits()) | u64::from((-2.0f32).to_bits()) << 32;
        assert_eq!(fmt_generic(packed, &no_str), format!("0x{packed:x}~1.5,-2"));
        let s = |p: u64| (p == 0x2000_0000).then(|| "scene_name".to_string());
        assert_eq!(fmt_generic(0x2000_0000, &s), "s:scene_name");
        assert_eq!(fmt_generic(0x6E60C14F, &no_str), "0x6e60c14f", "a hash is hex, not a float");
    }

    #[test]
    fn c_strings() {
        assert_eq!(c_string(b"shop menu=1\0xx"), Some("shop_menu_1".into()));
        assert_eq!(c_string(b"a\0"), None, "too short");
        assert_eq!(c_string(&[0x41, 0x80, 0x42, 0]), None, "not ASCII");
        assert_eq!(c_string(b"no end"), None);
    }

    #[test]
    fn typed_args_and_returns() {
        let (args, ret) = parse_sig("i32,v3,b->").unwrap();
        assert_eq!(ret, None);
        let v = u64::from(1.0f32.to_bits()) | u64::from(2.5f32.to_bits()) << 32;
        let cells = [3u64, v, u64::from((-4.0f32).to_bits()), 1];
        assert_eq!(fmt_args(Some(&args), &cells, &no_str), "3;(1,2.5,-4);1");
        // extra cells past the signature stay generic; missing ones show `?`
        assert_eq!(fmt_args(Some(&args), &[3, v, 0, 1, 9], &no_str), "3;(1,2.5,0);1;0x9");
        assert_eq!(fmt_args(Some(&args), &[3, v], &no_str), "3;?");
        assert_eq!(fmt_args(None, &[], &no_str), "-");
        let h = parse_sig("h,f32->").unwrap();
        assert_eq!(fmt_args(Some(&h.0), &[0x10, 0x20, 0x43340000], &no_str), "h:0x10:0x20;180");
        let s = parse_sig("u32,b->i32").unwrap();
        assert_eq!(fmt_args(Some(&s.0), &[0xDEADBEEF_6E60C14F, 0x1_0000_0000], &no_str), "0x6e60c14f;0", "u32 and bool use the low 32 bits");
        assert_eq!(fmt_ret(Some(&s), &[0xFFFF_FFFF, 0, 0, 0], &no_str), Some("-1".into()));
        assert_eq!(fmt_ret(Some(&(vec![], None)), &[1, 0, 0, 0], &no_str), None);
        assert_eq!(fmt_ret(None, &[0x3f80_0000, 0, 0, 0], &no_str), Some("0x3f800000~1".into()));
        assert_eq!(parse_sig(""), None);
        assert_eq!(parse_sig("x->"), None);
        assert_eq!(parse_sig("->u64"), Some((vec![], Some(Ty::U64))));
    }

    fn anim_bytes() -> [u8; 0x90] {
        let mut b = [0u8; 0x90];
        let put = |b: &mut [u8; 0x90], o: usize, v: &[u8]| b[o..o + v.len()].copy_from_slice(v);
        put(&mut b, 0x08, &0x1122_3344u32.to_le_bytes());
        put(&mut b, 0x0C, &0x5566_7788u32.to_le_bytes());
        put(&mut b, 0x10, &8.0f32.to_le_bytes());
        put(&mut b, 0x14, &(-8.0f32).to_le_bytes());
        put(&mut b, 0x18, &1.0f32.to_le_bytes());
        put(&mut b, 0x1C, &(-1i32).to_le_bytes());
        put(&mut b, 0x24, &1.0f32.to_le_bytes());
        put(&mut b, 0x38, &1u64.to_le_bytes());
        put(&mut b, 0x58, &1.0f32.to_le_bytes());
        put(&mut b, 0x5C, &2.0f32.to_le_bytes());
        put(&mut b, 0x60, &3.0f32.to_le_bytes());
        put(&mut b, 0x70, &1.5f32.to_le_bytes());
        b[0x88] = 1;
        b
    }

    #[test]
    fn anim_params() {
        let s = fmt_anim_params(&anim_bytes()).unwrap();
        assert_eq!(
            s,
            "dict:0x11223344,clip:0x55667788,blend_in:8,blend_out:-8,rate:1,dur:-1,phase:0,weight:1,flags:0x1,flags2:0x0,ik:0x0,pos:(1/2/3),rot:(0/0/1.5),filter:0x0,flag:1"
        );
        assert!(!s.contains(' ') && !s.contains('=') && !s.contains(';'));
        assert_eq!(fmt_anim_params(&[0u8; 0x10]), None);
    }

    #[test]
    fn caller_filter() {
        assert!(from_game(0x1_4000_1000, 0x1_4000_0000, 0x1000_0000));
        assert!(!from_game(0x7ffa_0000_0000, 0x1_4000_0000, 0x1000_0000), "vise_core.dll");
        assert!(!from_game(0x1_5000_0000, 0x1_4000_0000, 0x1000_0000), "just past the image");
        assert!(!from_game(5, 0, 0));
    }

    #[test]
    fn dedupe_and_rate() {
        let r = [0u64; 4];
        let (a, b) = (call_key(&[1, 2], &r, 7), call_key(&[1, 3], &r, 7));
        assert_ne!(a, b);
        assert_ne!(a, call_key(&[1, 2], &r, 8), "another script thread is another call");
        assert_ne!(call_key(&[1], &r, 0), call_key(&[1, 0], &r, 0));
        let mut g = Gate::new();
        assert_eq!(g.check(a, 0, 3), Verdict::Emit { rep: 0, dropped: 0 });
        assert_eq!(g.check(a, 1, 3), Verdict::Repeat);
        assert_eq!(g.check(a, 2, 3), Verdict::Repeat);
        assert_eq!(g.check(b, 3, 3), Verdict::Emit { rep: 2, dropped: 0 });
        assert_eq!(g.check(a, 4, 3), Verdict::Emit { rep: 0, dropped: 0 });
        assert_eq!(g.check(b, 5, 3), Verdict::Drop, "fourth different call in the same second");
        assert_eq!(g.check(a, 6, 3), Verdict::Repeat, "same as the last logged one");
        assert_eq!(g.pending(), (1, 1));
        assert_eq!(g.check(b, 1000, 3), Verdict::Emit { rep: 1, dropped: 1 }, "new second");
        // a clock that went back opens a new window instead of blocking
        assert_eq!(g.check(a, 10, 3), Verdict::Emit { rep: 0, dropped: 0 });
    }

    fn kvs(line: &str) -> Vec<(String, String)> {
        line.split(' ').filter_map(|t| t.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn replay_from_lines() {
        let s = fmt_anim_params(&anim_bytes()).unwrap();
        let line = format!("ev=native_trace n=PLAY_ENTITY_SCRIPTED_ANIM tid=5 argc=3 a=h:0x1:0x2;p:0x1234 anim={s} caller=0x1");
        assert_eq!(
            replay_of(&kvs(&line)),
            Some(Recorded::Anim { dict: 0x1122_3344, clip: 0x5566_7788, flags: 1, pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 1.5] })
        );
        assert_eq!(replay_of(&kvs("ev=native_trace n=REQUEST_ANIM_DICT a=0x6e60c14f")), Some(Recorded::Dict(0x6e60c14f)));
        assert_eq!(
            replay_of(&kvs("ev=native_trace n=SET_CAM_COORD a=3;(1,2.5,-4);0")),
            Some(Recorded::Cam { cam: 3, pos: Some([1.0, 2.5, -4.0]), rot: None, fov: None })
        );
        assert_eq!(replay_of(&kvs("ev=native_trace n=SET_CAM_FOV a=3;35")), Some(Recorded::Cam { cam: 3, pos: None, rot: None, fov: Some(35.0) }));
        assert_eq!(
            replay_of(&kvs("ev=native_trace n=CREATE_CAMERA_WITH_PARAMS a=0x0a0b0c0d;(1,2,3);(0,0,3.1416);40;1;2 r=12")),
            Some(Recorded::Cam { cam: 12, pos: Some([1.0, 2.0, 3.0]), rot: Some([0.0, 0.0, 3.1416]), fov: Some(40.0) })
        );
        assert_eq!(replay_of(&kvs("ev=native_trace n=SET_ENTITY_HEADING a=h:0x1:0x2;180")), Some(Recorded::Place { pos: None, heading: Some(180.0) }));
        assert_eq!(replay_of(&kvs("ev=native_trace n=_LOAD_CAMERA_DATA_DICT a=0x389bc6be")), Some(Recorded::Asset { what: "camera_dict", hash: 0x389bc6be }));
        assert_eq!(replay_of(&kvs("ev=shop_cam n=SET_CAM_FOV a=3;35")), None);
        assert_eq!(replay_of(&kvs("ev=native_trace n=SET_CAM_FOV a=?")), None);
        assert_eq!(tsv_row("Shops", "nail salon idle", 0x1122_3344, 0x5566_7788, 1), "Shops\tnail salon idle\t0x11223344\t0x55667788\t1\t0\t");
    }
}
