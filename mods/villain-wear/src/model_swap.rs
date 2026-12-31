//! Model change: become another character model where you stand (owner 2026-12-10: "type in 'Raul' and replace Jason
//! with Raul"). Kerosene's method (MIT, findings/CB-model-swap-spec.md, game.cpp + asplayer.cpp) + Modmee 0.31.19
//! safety hardening (GPL-3.0-or-later, bodyswap.inc):
//! - request the model (64-bit key) up to 8 s, then create a ped of it 0.5 m above the player through the async create
//!   (`preview_copy::spawn_begin`, the same pinned-task path the preview copy uses);
//! - show it (async peds arrive invisible), mission entity, capture player combat/health/weapon/faction state, then
//!   CHANGE_PLAYER_PED (0x0AB768C90340657C, fresh = !borrowed) and wait up to 1.5 s for PLAYER_PED_ID to be the new ped;
//! - transfer player combat capabilities (`asplayer.cpp`: brawling style, 16 attribute ranks, `health_sp_player`, max/cur
//!   HP, relationship group/default, interaction personality, clear combat-blocker flags 25/131/197/724, carry weapons +
//!   equip fists); borrowed NPCs have their original stats saved and restored on `let_go()`;
//! - the story character is never deleted: hidden (saving `GET_ENTITY_CAN_BE_DAMAGED`), frozen, no collision, invincible,
//!   and moved 25 m under the player once a second; an earlier swapped-in ped is deleted on its creator script thread (or
//!   queued into `ORPHANS` until that thread ticks);
//! - Switch back is staged (`BackPrep` -> 300 ms `BackWait` -> `BackAwait`) so `SET_ENTITY_COORDS` and
//!   `CHANGE_PLAYER_PED` NEVER execute on the same frame; `ours` is deleted/released BEFORE seating `orig` into a vehicle
//!   (and borrowed NPCs use a 1.5 m offset + `fresh = false`); HP ratio is carried back onto `orig`; if `orig` was dropped,
//!   `PERSCHAR` recovery revives/spawns the original story character (`0x072B3FF4` Jason / `0xD058819F` Lucia);
//! - pre-swap & live safety guards block/auto-revert on save-load, cutscene, fade, switch, arrest, phone (edge-latched),
//!   and death (backoff-latched). SET_PLAYER_MODEL is inert in free roam and is never used.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::Mutex;

use crate::preview_copy::{
    ent_bool, exists, handle_args, now_ms, pin_async_task, player, poll_async_task, spawn_begin,
    ready_to_render, spawn_poll, spawn_poll_late, task_token_for, Polled, Spawn, H,
};
use crate::vise_link::invoke;

mod nat {
    pub const IS_MODEL_A_PED: u64 = 0x292E82253C0F6216;
    pub const REQUEST_MODEL: u64 = 0x9DB903CF05D701C5;
    pub const HAS_MODEL_LOADED: u64 = 0x622A2E49ED7C4747;
    pub const SET_MODEL_AS_NO_LONGER_NEEDED: u64 = 0xD742B065B5269106;
    pub const CHANGE_PLAYER_PED: u64 = 0x0AB768C90340657C;
    pub const GET_PLAYER_INDEX: u64 = 0x26A8372BB81C7A4F;
    pub const VI_GET_PLAYER_CHARACTER_HASH: u64 = 0x6BB683FC651CCE47;
    pub const GET_ENTITY_MODEL: u64 = 0x6DEF2C9A2589560C;
    pub const GET_ENTITY_COORDS: u64 = 0x6C660BB25792A0F9;
    pub const GET_ENTITY_HEADING: u64 = 0x91D0AAF83DCF226A;
    pub const GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS: u64 = 0x4F1ED7B7E7660CD7;
    pub const SET_ENTITY_COORDS: u64 = 0xF9F5FD94F97BC258;
    pub const SET_ENTITY_COORDS_NO_OFFSET: u64 = 0x53E25C7ADC65CCAE;
    pub const SET_ENTITY_HEADING: u64 = 0xBA3B9AE430D463F9;
    pub const SET_ENTITY_VISIBLE: u64 = 0x37B27ED0E86B4B03;
    pub const IS_ENTITY_VISIBLE: u64 = 0x805BFB3500369134;
    pub const RESET_ENTITY_ALPHA: u64 = 0xB88626548BB4610B;
    pub const SET_ENTITY_COLLISION: u64 = 0xF6BAC47309907DF6;
    pub const FREEZE_ENTITY_POSITION: u64 = 0x294E68AB82610485;
    pub const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9;
    pub const GET_ENTITY_CAN_BE_DAMAGED: u64 = 0x0D0FFA028A20618C;
    pub const SET_ENTITY_CAN_BE_DAMAGED: u64 = 0x46F179E0F2F92ADD;
    pub const SET_ENTITY_AS_MISSION_ENTITY: u64 = 0xF7D1A79123E63D77;
    pub const GET_ENTITY_HEALTH: u64 = 0x158C3F087DC97878;
    pub const GET_ENTITY_MAX_HEALTH: u64 = 0x92E8F3C3EA28A89F;
    pub const SET_ENTITY_MAX_HEALTH: u64 = 0x7A68274AE9918309;
    pub const SET_ENTITY_HEALTH: u64 = 0x742054EA53D89812;
    pub const IS_ENTITY_DEAD: u64 = 0x18AFB44582A4E077;
    pub const IS_PED_DEAD_OR_DYING: u64 = 0x7736AFC7CCE82124;
    pub const IS_PED_RAGDOLL: u64 = 0xA7E3A4AAB81B1688;
    pub const IS_PED_HUMAN: u64 = 0x566D8862467FF9E2;
    pub const DELETE_PED: u64 = 0x066C9A3A33F10EBF;
    pub const DELETE_ENTITY: u64 = 0x42E65B68B32C7387;
    pub const GET_VEHICLE_PED_IS_USING: u64 = 0xE5D157829F6B52FE;
    pub const GET_PED_IN_VEHICLE_SEAT: u64 = 0x8F49AC9944BF22DD;
    pub const CLEAR_PED_TASKS: u64 = 0xE950_0D32_1E10_C3ED;
    pub const CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x834CDF67555CB075;
    pub const SET_PED_INTO_VEHICLE: u64 = 0x61E3F9C208A4F29D;
    // Kerosene asplayer.cpp (all verified against profiles/natives.1.0.2.1.json)
    pub const GET_PED_RELATIONSHIP_GROUP_HASH: u64 = 0x9D26A0FB82422FB7;
    pub const GET_PED_RELATIONSHIP_GROUP_DEFAULT_HASH: u64 = 0xE84E1C71BD022F0F;
    pub const SET_PED_RELATIONSHIP_GROUP_HASH: u64 = 0x7D62226D37F58B53;
    pub const SET_PED_RELATIONSHIP_GROUP_DEFAULT_HASH: u64 = 0xAE786617524C0DF9;
    pub const GET_PED_INTERACTION_PERSONALITY: u64 = 0x4507736D2852C381;
    pub const SET_PED_INTERACTION_PERSONALITY: u64 = 0xF8EFA055DB37D109;
    pub const GET_PED_BRAWLING_STYLE: u64 = 0xBBA013AE1394A641;
    pub const SET_PED_BRAWLING_STYLE: u64 = 0xD7732A927457C33B;
    pub const GET_ATTRIBUTE_RANK: u64 = 0xD6FBF21F5B371DC1;
    pub const SET_ATTRIBUTE_BASE_RANK: u64 = 0xA2B82B1AA25ED1FD;
    pub const SET_PED_HEALTH_CONFIG: u64 = 0xFC4BC5C80947D031;
    pub const GET_PED_CONFIG_FLAG: u64 = 0x376D4AEC811ACEE7;
    pub const SET_PED_CONFIG_FLAG: u64 = 0x40BE3B9CE6EC01B3;
    // Weapons (Kerosene weapons.cpp / spawn.cpp)
    pub const IS_WEAPON_VALID: u64 = 0xA30CCB4C6C838EE9;
    pub const IS_PED_CARRYING_WEAPON: u64 = 0x2BD74AAD0D65E791;
    pub const GET_CURRENT_PED_WEAPON: u64 = 0x465FE2ABC5781BB4;
    pub const GET_BEST_PED_WEAPON: u64 = 0x7477751D7B7C1671;
    pub const GET_DEFAULT_UNARMED_WEAPON_HASH: u64 = 0x12D191DEF700EF66;
    pub const SET_CURRENT_PED_WEAPON: u64 = 0xAB6883F352096D4D;
    pub const GIVE_ITEM_TO_PED_ASYNC: u64 = 0xF6B90B9A3B4F8493;
    pub const GET_PED_AMMO_TYPE_FROM_WEAPON: u64 = 0xCD94608B80152C74;
    pub const GET_MAX_AMMO: u64 = 0x85DF36CC23E9EDD3;
    pub const SET_PED_AMMO_BY_TYPE: u64 = 0xEE189281A02E1E0F;
    // PERSCHAR recovery (Kerosene game.cpp + target.rs)
    pub const GET_PERSCHAR_INDEX_FROM_PED_INDEX: u64 = 0xC2AFEF69CD5E1C47;
    pub const PERSCHAR_CHARACTER_HASH: u64 = 0xE14D40F7F7B2B95D;
    pub const GET_PERSISTENT_CHARACTER: u64 = 0xCFF4391AEED220A9;
    pub const GET_PERSCHAR_PED_INDEX: u64 = 0x9351E011CE38F58E;
    pub const IS_PERSISTENT_CHARACTER_VALID: u64 = 0x6ECCAA0C7FF20C03;
    pub const IS_PERSISTENT_CHARACTER_DEAD: u64 = 0x59F8BD2814674C73;
    pub const REVIVE_PERSCHAR: u64 = 0x687EADEAB6573D32;
    pub const FORCE_SPAWN_PERSCHAR: u64 = 0x88668B8DF3523C56;
    pub const FORCE_DESPAWN_PERSCHAR: u64 = 0x093C2D7884DFB077;
    // Safety guards (Modmee bodyswap.inc + Kerosene game.cpp)
    pub const GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A64F38E2B40A7;
    pub const IS_SCREEN_FADED_OUT: u64 = 0x20D007B80AB8D37F;
    pub const IS_SCREEN_FADING_OUT: u64 = 0x184772FFFD0C6410;
    pub const IS_CUTSCENE_PLAYING: u64 = 0x5729033625EDA6F2;
    pub const IS_PLAYER_SWITCH_IN_PROGRESS: u64 = 0xAD6886E212DF34E0;
    pub const CHARACTER_SWAP_ACTIVE: u64 = 0xDDDB538E4C474272;
    pub const IS_PLAYER_BEING_ARRESTED: u64 = 0x9C3A7C8B37E7C516;
    pub const IS_SAVE_IN_PROGRESS: u64 = 0xF5B05E48C919637E;
    pub const IS_AUTOSAVE_QUEUED: u64 = 0x0F62045B14D3B3B1;
    pub const IS_RUNNING_MOBILE_PHONE: u64 = 0x7D0DA88AD501AD08;
    pub const IS_CONTROL_PRESSED: u64 = 0x6A8DA5B50C5DE432;
    /// PLAYER::_IS_PROTAGONIST_PED_READY_FOR_SWITCH (Ped) -> BOOL (natives.1.0.2.1.json, rva 0x04503560; Kerosene game.cpp:658).
    pub const IS_PROTAGONIST_PED_READY_FOR_SWITCH: u64 = 0x317FC19343F91A7B;
}

/// Persistent story character hashes (`joaat("player_jason")`, `joaat("player_lucia")`).
pub const CHAR_JASON: u32 = 0x072B_3FF4;
pub const CHAR_LUCIA: u32 = 0xD058_819F;

const LOAD_MS: u64 = 8_000;
const NO_SCRIPT_MS: u64 = 10_000;
const SWITCH_TIMEOUT_MS: u64 = 10_000;
const CONTROL_MS: u64 = 1_500;
/// Kerosene game.cpp:710-712: 300 ms between the teleport and the switch, then the ready-for-switch poll (cap 2 s).
const BACK_PREP_WAIT_MS: u64 = crate::target_logic::SWITCH_SETTLE_MS;
const BACK_TIMEOUT_MS: u64 = 4_500;
const RECOVER_REVIVE_MS: u64 = 200;
const RECOVER_SPAWN_MS: u64 = 5_000;
const RECOVER_DESPAWN_MS: u64 = 2_000;
const RESHOW_MS: u64 = 2_000;
const FOLLOW_MS: u64 = 1_000;
const DEAD_MS: u64 = 2_500;
const DEAD_BACKOFF_MS: u64 = 10_000;
const ORPHAN_MAX_MS: u64 = 60_000;
const ORPHAN_MAX_TRIES: u32 = 500;
const OWNER_THREAD_STALE_MS: u64 = 3_000;
const MINUS_ONE: u64 = 0xBF80_0000; // -1.0f

// Kerosene asplayer.cpp constants
const PLAYER_HEALTH_CONFIG: u32 = 0xBACA_8EF9; // joaat("health_sp_player")
const BLOCKERS: [u64; 4] = [25, 131, 197, 724];
const ATTR_RANKS: [u64; 16] = [0, 1, 2, 3, 19, 20, 24, 25, 26, 27, 29, 30, 31, 32, 33, 35];
const VEHICLE_TASK_TYPE_HASH: u64 = 0xB160_382E_3F59_FF92; // Kerosene spawn.cpp:25/223
const GIVE_COUNT_1: u64 = 1 | (0xFFFF_FFFFu64 << 32);
const GIVE_REASON_DEFAULT: u64 = 0xE4DF_46D5u64 << 32; // joaat("default")
const WEAPON_UNARMED: u32 = 0x5595_784F;

// Modmee bodyswap.inc:63-66 character-switch inputs (rising edge triggers SwitchBack)
/// How long a character-switch press waits for the menu to open before it counts (see the auto-reverts).
const SWITCH_CONFIRM_MS: u64 = 400;

const SWITCH_INPUTS: [u32; 4] = [
    0xF72F_6DE8, // joaat("input_show_switch_character")
    0x970E_ED9E, // joaat("input_switch_character")
    0x4CB3_BBDF, // joaat("input_switch_character_alt")
    0x972F_8D1E, // joaat("input_character_wheel")
];

// Kerosene weapons_default.inc (288 non-unarmed hashes from data.rpf, filtered once via IS_WEAPON_VALID)
const WEAPON_TABLE: &[u32] = &[
    0x7D031916, 0xD733B1A7, 0x92F5E3A1, 0x3CCE9A46, 0xFF62BC03, 0x88DF12FD, 0x48E84F9C, 0xECD5BD09,
    0x3053EF4E, 0x9CC2B16E, 0x2107ACB4, 0x01A40E9B, 0x6D5E5545, 0x2677C539, 0x3C4658E4, 0xA92F0EF8,
    0xC9112B30, 0x592042F5, 0x3E023216, 0x7B7A2465, 0xD20C3144, 0xD1882243, 0x78F78BAD, 0x534C170A,
    0xA856495A, 0x61C6EF2D, 0x2AC4081F, 0x9C7767FE, 0xCECD88AB, 0xA8E92E55, 0xA13BCF8E, 0xB935906B,
    0xE9203A47, 0xDBF16A2E, 0x886950EC, 0xB6617F6E, 0x5EA6E528, 0x185AE7B8, 0x29E48687, 0x665A20B5,
    0x304358ED, 0x433E022D, 0x9B1C613C, 0x848F20FB, 0x74C2BED3, 0x901E5FDC, 0xE9578D10, 0x318E1251,
    0xA50E7DA7, 0xCD64ED9F, 0xBB05E17E, 0x8D6185FC, 0xA6023444, 0xB4CEB6BD, 0x98E79C22, 0x3BB4EDF6,
    0x573FE73A, 0xF59F9D17, 0xD5B28DE0, 0x92B24A47, 0x0EF7F5B4, 0xF591E1D5, 0x4969611C, 0xB2051B12,
    0x0A1A9ED3, 0x5C8D3FBB, 0xF83634D3, 0xDE4AFAD0, 0x88996B66, 0xC92DC245, 0x23046C43, 0xC911BFE8,
    0x7351511C, 0x820C695B, 0xD39BACD9, 0xCC393D09, 0x3B209582, 0xF8633A63, 0x7115D13A, 0xEC26DA4A,
    0x9BADFC50, 0xB4465A0D, 0xD5CBE3C6, 0x6B44EFE1, 0x2F756162, 0x63701876, 0x79ED8F18, 0x298D4E30,
    0x54BE4720, 0x63900E61, 0x98FD64C0, 0xBB98E9A9, 0xB77A8708, 0x9A4E3D8B, 0xE41ED6A6, 0xF6850EB5,
    0xF6F083A9, 0x2F824957, 0x06A216BD, 0x29EB8AE0, 0x1F1A340C, 0xCCCA787D, 0x82ACE2D4, 0xE2256499,
    0xEBA4BBDE, 0x300AEA9F, 0x322939ED, 0x73C0E6BD, 0x13A8DC79, 0xF238661C, 0xC24E18BF, 0x900714B7,
    0xBC1A27DB, 0xA2FB1CAE, 0x3AA9EF96, 0x2E40179C, 0xDA8C5BF2, 0xB46F4EFE, 0xBA57F42A, 0x362C337E,
    0x7A06F871, 0xA4C51AAE, 0x90617EE6, 0x218CBD7D, 0x1E83BCDB, 0x0208AC5F, 0x1D1EABBB, 0x2B14D923,
    0x6D3C24F6, 0x74FBF8D2, 0x7C9988A1, 0x8A47693C, 0xF2FB85F4, 0x57B99612, 0x29A36C83, 0xFA94B2A7,
    0x57F8C9B6, 0x86F4CC1D, 0xC9B42369, 0x1FEF3CBD, 0xE62BE403, 0xC46868A4, 0xB0942FB7, 0xE685E32F,
    0x796A1F2A, 0xEF095C0C, 0x8FC7EF8A, 0x3058D715, 0x4CAA58EA, 0x3FE3E5E2, 0xBD56DB74, 0x9DCF0EA2,
    0x9A605B86, 0x1CDD313E, 0xACBF3E81, 0xCF339C0D, 0x6B992EEE, 0xD9B59571, 0xC85C8AB8, 0xA4C79BDE,
    0xE1697765, 0x83E01A9B, 0x247975D7, 0x5875B5DC, 0x58A6DAA2, 0xA3A53E1C, 0x857A5CD9, 0x6A3089E9,
    0xC856ABDF, 0x01B42DD9, 0xFE23E55B, 0x62315124, 0x5DD5E66D, 0x331E81BD, 0x55230E04, 0x9232EFAB,
    0xFE4F1686, 0x260E29A8, 0xA1A410AF, 0x731A673B, 0xAFA633BB, 0xED6E6008, 0xAA6E1BAB, 0x91565D94,
    0xEAF37D56, 0x72E7B75C, 0x49C9C264, 0x5CDDCF5F, 0x49B20F3C, 0x6EE185AC, 0xDD26FA33, 0xD17E2826,
    0x34AF1DB6, 0x72D1DA9D, 0xD993F28B, 0x9BFBEA47, 0x5B5C4885, 0x517AB3F0, 0x0CFB4649, 0xBD7738E4,
    0xE8200B5D, 0x2EDAFB4B, 0x2ADA4BA0, 0xDC972F17, 0x7F0243FE, 0xBA5C92A6, 0x25DCBACC, 0x015ED820,
    0xF802B279, 0x2874E26D, 0x0D8D730A, 0xFFE8A461, 0xBCE93FE3, 0x062A5E7F, 0xBCD8E602, 0x7B06C824,
    0xF0322204, 0x9FCAD864, 0x61608186, 0x42A2194A, 0x457BFA09, 0xE1FD32E0, 0xA96D4140, 0x0905EDB5,
    0xA0F6D6A7, 0xD8C4E146, 0x47DA1DB2, 0xD75ABF0B, 0xC79AFBE5, 0x5BCC9B46, 0x4ACFC529, 0xE33BF980,
    0xFB1F3128, 0xF8F8C23C, 0x3A7F4DE1, 0xCF54BB17, 0xF6A49C8C, 0x07CF1F5A, 0x3DB03763, 0xC4E9D4ED,
    0x862CAD44, 0x027DF103, 0x369B15FB, 0xF31CA13A, 0xC5377222, 0x44B3E022, 0xD25BA34B, 0x1EA1A5F8,
    0x3A06D479, 0x9FEF19BC, 0x40A09237, 0x25EAE03C, 0x632318EC, 0xA17B7528, 0x3DEF9F33, 0x3AE85D33,
    0x0E1E5FB9, 0x8B79A666, 0xD61F5F2D, 0x7B806ACE, 0xC64CC482, 0x7DA48F3F, 0xAC7C117B, 0x4BEF5D10,
    0x7074FFEF, 0x24784CF6, 0x8A545EC9, 0xC35C9BF1, 0xF52B6B10, 0xB371B958, 0x9B877501, 0xEDDA1BF8,
    0x243A8090, 0x7537DA1A, 0x2B9F448B, 0xF30B0622, 0x83B39584, 0x48281305, 0x2E304DF6, 0x241C85A2,
    0x77080F3E, 0x5694B416, 0x40C2BFB8, 0x4F9E6ACE, 0x535741A4, 0x6531E559, 0xE39FFE2C, 0x817F229B,
];

/// Config `model_swap = on` (default off).
pub static ENABLED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Become(u64),
    /// Play as a person already in the world (`owner`: the script program that touches it; `ours`: the menu made it).
    BecomePed { ped: H, owner: usize, ours: bool },
    SwitchBack,
}

/// One request from the overlay (the latest wins while idle).
static ASK: Mutex<Option<Ask>> = Mutex::new(None);
/// Answers for the overlay: (was a switch back, succeeded, plain sentence).
static DONE: Mutex<Vec<(bool, bool, String)>> = Mutex::new(Vec::new());

pub fn ask(a: Ask) {
    // one change in flight at a time (owner 12-11): a model is not loaded while another still is; no queue
    if !crate::target_logic::swap_ask_allowed(BUSY.load(Relaxed) || ASK.lock().map_or(false, |q| q.is_some())) {
        note("busy", "refused: the previous model is still loading");
        answer(matches!(a, Ask::SwitchBack), false, "Still loading the previous model; wait for it to finish.");
        return;
    }
    if let Ok(mut q) = ASK.lock() {
        *q = Some(a);
    }
}

pub fn take_answers() -> Vec<(bool, bool, String)> {
    DONE.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
}

/// True while a change is in flight or the preview copy has to stay away (it waits for this to go false).
pub static BUSY: AtomicBool = AtomicBool::new(false);

pub fn busy() -> bool {
    BUSY.load(Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoverStage {
    ReviveWait,
    SpawnWait,
    DespawnWait,
    RespawnWait,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum St {
    Idle,
    /// Waiting for the preview copy to go away, then for the model.
    Loading { key: u64, since: u64 },
    Spawning { key: u64, sp: Spawn },
    /// `borrowed`: a person of the world (or one the menu made): control moves with fresh = FALSE, never deleted.
    Switch { key: u64, np: H, borrowed: bool, since: u64 },
    Await { np: H, since: u64, borrowed: bool },
    /// Staged SwitchBack phase 1: unhide, clear tasks, teleport (or recover via PERSCHAR if dropped).
    BackPrep { since: u64, kill: bool },
    /// Staged SwitchBack phase 2: wait 300 ms after teleport before calling CHANGE_PLAYER_PED.
    BackWait { since: u64, ready_at: u64, kill: bool },
    /// Staged SwitchBack phase 3: wait for control to land on `orig`, delete/release `ours`, then seat in vehicle.
    BackAwait { since: u64, kill: bool },
    /// Non-blocking PERSCHAR recovery when `s.original` was dropped by the game.
    Recover { since: u64, pc: H, char_hash: u32, stage: RecoverStage, stage_since: u64, kill: bool },
}

/// Ped stats captured for Kerosene `asplayer` transfer / borrowed-NPC restore.
#[derive(Clone, Copy, Default)]
struct OwnStats {
    group: u32,
    home: u32,
    personality: u32,
    brawl: u32,
    max_health: i32,
    ranks: [i32; 16],
    blocked: [bool; 4],
}

#[derive(Clone, Default)]
struct CombatSnap {
    valid: bool,
    own: OwnStats,
    health: i32,
    weapons: Vec<u32>,
}

struct OrphanPed {
    h: H,
    owner: usize,
    thread: usize,
    since: u64,
    tries: u32,
    /// When the ped was seen ready to render (or the 2 s cap passed), 0 = not yet (`target_logic::delete_gate`).
    ready_at: u64,
}

struct OrphanSpawn {
    sp: Spawn,
    thread: usize,
    since: u64,
}

struct PendingWeapon {
    ped: H,
    weapon: u32,
    sp: Spawn,
    since: u64,
}

struct Swap {
    st: St,
    /// The switch back running for a cutscene or phone: the played person is kept, hidden, to be played again after it.
    cut_park: bool,
    /// True when the pending `cut_park` switch-back was triggered by the phone guard (uses shorter resume settle).
    phone_park: bool,
    /// The person played before a cutscene or phone, hidden and frozen until it ends (0,0 none), and when it was last waited on.
    parked: H,
    parked_at: u64,
    parked_borrowed: bool,
    parked_for_phone: bool,
    /// The script program every touch comes from (0 before the first spawn).
    owner: usize,
    /// The exact script thread handle (`vise_link::current_thread()`) that created our ped / hid orig.
    owner_thread: usize,
    /// Last `now_ms()` we saw `owner_thread` run.
    owner_thread_seen: u64,
    /// The story character, hidden while another ped is played.
    original: H,
    /// The original lead's gender (`Some(Female)` Lucia, `Some(Male)` Jason) before swapping away.
    original_lead: Option<cac_core::Gender>,
    /// The original story character's `PersChar` hash (`CHAR_JASON` / `CHAR_LUCIA`).
    original_char: u32,
    /// `GET_ENTITY_CAN_BE_DAMAGED(orig)` saved before `hide(orig, true)`.
    orig_can_damage: Option<bool>,
    /// The ped of ours being played (0,0 when the story character is played).
    ours: H,
    /// Where the played ped stood when the change began: (pos cells, heading bits, vehicle, seat).
    at: ([u64; 2], u32, H, i64),
    show_until: u64,
    next_follow: u64,
    dead_since: u64,
    dead_backoff_until: u64,
    phone_acted: bool,
    switch_btn_was: bool,
    switch_at: u64,
    /// The played ped `ours` is borrowed (never deleted).
    borrowed: bool,
    /// Health captured from `ours` at SwitchBack start so HP ratio carries back to `orig`.
    back_hp: i32,
    back_max_hp: i32,
    /// Pending `asplayer` snapshot captured before `take_control` on forward swap.
    pending_combat: Option<CombatSnap>,
    /// The lead's fighting style, checked once more when the played person has settled (0 = checked, or none).
    brawl: u32,
    /// Saved original stats of borrowed NPCs so `let_go()` restores them cleanly.
    borrowed_own: Vec<(H, OwnStats)>,
    /// Per-lead remembered EntitySwap model keys (`[0]` Lucia, `[1]` Jason; 0 = none), so civilian/secondary NPC
    /// swaps survive switching to the other protagonist and back (user report 2026-12-23).
    lead_models: [u64; 2],
    /// When a character-switch input auto-reverted this lead, wait until control leaves that lead before re-applying.
    reapply_wait_leave: Option<usize>,
    /// Settle timestamp (ms) before re-applying a remembered lead model after returning to that protagonist.
    reapply_since: u64,
    /// ms when the current change was asked (swap_asked -> swap_done timing).
    t0: u64,
}

impl Swap {
    const fn empty() -> Self {
        Self {
            st: St::Idle,
            cut_park: false,
            phone_park: false,
            parked: (0, 0),
            parked_at: 0,
            parked_borrowed: false,
            parked_for_phone: false,
            owner: 0,
            owner_thread: 0,
            owner_thread_seen: 0,
            original: (0, 0),
            original_lead: None,
            original_char: 0,
            orig_can_damage: None,
            ours: (0, 0),
            at: ([0; 2], 0, (0, 0), -2),
            show_until: 0,
            next_follow: 0,
            dead_since: 0,
            dead_backoff_until: 0,
            phone_acted: false,
            switch_btn_was: true,
            switch_at: 0,
            borrowed: false,
            back_hp: 0,
            back_max_hp: 0,
            pending_combat: None,
            brawl: 0,
            borrowed_own: Vec::new(),
            lead_models: [0, 0],
            reapply_wait_leave: None,
            reapply_since: 0,
            t0: 0,
        }
    }
}

static STATE: Mutex<Swap> = Mutex::new(Swap::empty());
static ORPHANS: Mutex<Vec<OrphanPed>> = Mutex::new(Vec::new());
static ORPHAN_SPAWNS: Mutex<Vec<OrphanSpawn>> = Mutex::new(Vec::new());
static PENDING_WEAPONS: Mutex<Vec<PendingWeapon>> = Mutex::new(Vec::new());
static VALID_WEAPONS: Mutex<Option<Vec<u32>>> = Mutex::new(None);

/// Another ped than the story character is played (readable from any thread).
static PLAYING: AtomicBool = AtomicBool::new(false);
static ORIGINAL: Mutex<H> = Mutex::new((0, 0));
/// 0 = None, 1 = Female (Lucia), 2 = Male (Jason).
static ORIGINAL_LEAD: AtomicU8 = AtomicU8::new(0);
static ORIGINAL_CHAR: AtomicU32 = AtomicU32::new(0);
/// Published script owner program & thread for `vise_link` pinning without taking `STATE`.
static OWNER_PROG: AtomicUsize = AtomicUsize::new(0);
static OWNER_THREAD: AtomicUsize = AtomicUsize::new(0);

/// Another ped than the story character is played now (an NPC or a model).
pub fn playing_other() -> bool {
    PLAYING.load(Relaxed)
}

/// The story lead we swapped away from (`Some(Female)` Lucia, `Some(Male)` Jason), or `None` when not swapped.
pub fn original_lead() -> Option<cac_core::Gender> {
    match ORIGINAL_LEAD.load(Relaxed) {
        1 => Some(cac_core::Gender::Female),
        2 => Some(cac_core::Gender::Male),
        _ => None,
    }
}

/// The script program `model_swap` needs to tick in (0 when idle and no swap/orphans active).
pub(crate) fn owner_program() -> usize {
    if BUSY.load(Relaxed) || PLAYING.load(Relaxed) {
        OWNER_PROG.load(Relaxed)
    } else {
        0
    }
}

/// The exact script thread `model_swap` prefers to tick in (0 if any thread of `owner_program`).
pub(crate) fn owner_thread() -> usize {
    if BUSY.load(Relaxed) || PLAYING.load(Relaxed) {
        OWNER_THREAD.load(Relaxed)
    } else {
        0
    }
}

/// The story character hidden while another ped is played.
pub(crate) fn original() -> Option<H> {
    ORIGINAL.try_lock().ok().map(|o| *o).filter(|h| (h.0 | h.1) != 0)
}

/// The played ped is not a player rig (Jason / Lucia): the player wardrobe does not take (run 38, Raul).
static FOREIGN: AtomicBool = AtomicBool::new(false);

/// The edited model can't wear player clothing: the menu's stand-in while it is open (a character tried on, a
/// person), else the played model.
pub fn foreign_catalog() -> bool {
    match crate::preview_copy::TARGET_MODEL.load(std::sync::atomic::Ordering::Acquire) {
        0 => FOREIGN.load(Relaxed),
        m => !takes_player_catalog(m),
    }
}

/// Only the two leads' rigs (player_story000_00 / _01) wear the player catalog; every story or ambient model has its
/// own look book (findings/AF-model-capability-map.md; Raul 0x520920fdf951443 logged missing_ids on every item).
pub fn takes_player_catalog(model: u64) -> bool {
    crate::target_logic::male_of_model(model).is_some()
}

fn encode_lead(lead: Option<cac_core::Gender>) -> u8 {
    match lead {
        Some(cac_core::Gender::Female) => 1,
        Some(cac_core::Gender::Male) => 2,
        _ => 0,
    }
}

// ------------------------------------------------------------------------------------------ the story character, kept

/// Kerosene game.cpp saveOriginal / loadOriginal (util.cpp:430 gameSessionId): the hidden story character's handle and
/// model are kept in a file beside the DLL with the game run they belong to, so a reload of this mod while another ped is
/// played still finds the character to switch back to. A handle from another run of the game could name anyone now, and
/// one the game reused for another ped is told by its model: both are dropped, never used.
const ORIGINAL_FILE: &str = "villain-wear-original.txt";

#[derive(Clone, Debug, PartialEq)]
struct SavedOriginal {
    session: String,
    model: u64,
    h: H,
    borrowed: bool,
}

fn encode_original(o: &SavedOriginal) -> String {
    format!("session={}\nmodel={:016x}\nhandle={:016x}:{:016x}\nborrowed={}\n", o.session, o.model, o.h.0, o.h.1, u8::from(o.borrowed))
}

fn decode_original(text: &str) -> Option<SavedOriginal> {
    let (mut session, mut model, mut h, mut borrowed) = (None, None, None, false);
    for line in text.lines() {
        let (k, v) = line.split_once('=')?;
        match k.trim() {
            "session" => session = Some(v.trim().to_string()).filter(|v| !v.is_empty()),
            "model" => model = u64::from_str_radix(v.trim(), 16).ok(),
            "handle" => {
                let (a, b) = v.trim().split_once(':')?;
                h = Some((u64::from_str_radix(a, 16).ok()?, u64::from_str_radix(b, 16).ok()?));
            }
            "borrowed" => borrowed = v.trim() == "1",
            _ => {}
        }
    }
    Some(SavedOriginal { session: session?, model: model?, h: h.filter(|h| (h.0 | h.1) != 0)?, borrowed })
}

/// A kept reference is used only from the same run of the game, for a ped that still exists with the model it had, and
/// that is not the played ped (then nothing was swapped).
fn original_usable(o: &SavedOriginal, session: &str, exists_now: bool, model_now: u64, played: Option<H>) -> bool {
    !session.is_empty() && o.session == session && exists_now && model_now == o.model && played != Some(o.h)
}

/// This run of the game: its process id and start time (Kerosene util.cpp:430: the start time and the id). Empty when the
/// start time cannot be read: nothing is then kept or trusted.
fn game_session_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let pid = std::process::id();
        crate::os::started().map_or_else(String::new, |t| format!("{t}-{pid}"))
    })
}

/// What was last written ("" = the file was cleared), so `mark` writes only a change.
static PERSISTED: Mutex<Option<String>> = Mutex::new(None);

/// Writes (or clears) the kept story character from the state `mark` publishes. Atomic (`write_beside_atomic`).
fn persist_original(s: &Swap) {
    let session = game_session_id();
    let text = if s.ours != (0, 0) && s.original != (0, 0) && !session.is_empty() {
        encode_original(&SavedOriginal { session: session.to_string(), model: model_of(s.original), h: s.original, borrowed: s.borrowed })
    } else {
        String::new()
    };
    let Ok(mut last) = PERSISTED.lock() else { return };
    if last.as_deref().unwrap_or("") == text && last.is_some() {
        return;
    }
    if crate::write_beside_atomic(ORIGINAL_FILE, &text) {
        *last = Some(text);
    }
}

/// Once per load of this mod (a reload inside the same game run keeps the hidden story character and the played ped):
/// takes the kept story character back when it is still valid; a stale file is cleared.
fn adopt_saved_original(s: &mut Swap, cur: Option<usize>, cur_thread: usize, now: u64) {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Relaxed) || s.st != St::Idle || s.ours != (0, 0) || s.original != (0, 0) {
        return;
    }
    let (Some(prog), Some(me)) = (cur, player()) else { return };
    DONE.store(true, Relaxed);
    let Some(Ok(text)) = crate::read_beside(ORIGINAL_FILE, 4096) else { return };
    if text.trim().is_empty() {
        return;
    }
    let usable = decode_original(&text).filter(|o| {
        let there = exists(o.h);
        original_usable(o, game_session_id(), there, if there { model_of(o.h) } else { 0 }, Some(me))
    });
    let Some(o) = usable else {
        note("original_dropped", "the kept story character is from another run of the game or is gone");
        if crate::write_beside_atomic(ORIGINAL_FILE, "") {
            if let Ok(mut l) = PERSISTED.lock() {
                *l = Some(String::new());
            }
        }
        return;
    };
    let (lead, ch) = lead_of_char_or_model(char_of(o.h), o.model);
    s.original = o.h;
    s.original_lead = lead;
    s.original_char = ch;
    s.ours = me;
    s.borrowed = o.borrowed;
    s.at = snapshot(me).unwrap_or(s.at);
    s.owner = prog;
    s.owner_thread = cur_thread;
    s.owner_thread_seen = now;
    mark(s);
    note_with("original_adopted", || format!("story character {:#x}:{:#x}, played {:#x}:{:#x}", o.h.0, o.h.1, me.0, me.1));
}

fn mark(s: &Swap) {
    persist_original(s);
    let other = s.ours != (0, 0);
    // another person was picked: the title's clothes of now are no change to their look
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ours = s.ours.0.rotate_left(32) ^ s.ours.1;
    if LAST.swap(ours, Relaxed) != ours && other {
        if let Some(lead) = s.original_lead {
            let index = usize::from(lead == cac_core::Gender::Male);
            crate::pswap::wears::forget_title_hair(index);
            crate::pswap::wears::look_picked(Some(index));
        }
    }
    FOREIGN.store(other && !takes_player_catalog(model_of(s.ours)), Relaxed);
    PLAYING.store(other, Relaxed);
    crate::probe_logic::OWN_MODEL_LOOKS.store(other, Relaxed);
    ORIGINAL_LEAD.store(if other { encode_lead(s.original_lead) } else { 0 }, Relaxed);
    ORIGINAL_CHAR.store(if other { s.original_char } else { 0 }, Relaxed);
    OWNER_PROG.store(s.owner, Relaxed);
    OWNER_THREAD.store(s.owner_thread, Relaxed);
    if let Ok(mut o) = ORIGINAL.try_lock() {
        *o = if other { s.original } else { (0, 0) };
    }
}

/// Save-load teardown (called from `vise_link::on_interpret` when `SIG_LOAD == 1`): releases any loading model
/// reference and resets all swap state so a save-load never deadlocks `BUSY`/`FOREIGN` or touches stale handles.
pub fn on_save_load() {
    crate::lead_inventory::end();
    if let Ok(mut q) = ASK.lock() {
        *q = None;
    }
    if let Ok(mut o) = ORPHANS.lock() {
        o.clear();
    }
    if let Ok(mut sp) = ORPHAN_SPAWNS.lock() {
        sp.clear();
    }
    if let Ok(mut w) = PENDING_WEAPONS.lock() {
        w.clear();
    }
    if let Ok(mut s) = STATE.lock() {
        let release_key = match s.st {
            St::Loading { key, .. } | St::Spawning { key, .. } | St::Switch { key, .. } if key != 0 => key,
            _ => 0,
        };
        if release_key != 0 {
            let _ = invoke(nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[release_key]);
        }
        *s = Swap::empty();
    }
    // a loaded save is a new world: handles kept from before it name nothing
    if crate::write_beside_atomic(ORIGINAL_FILE, "") {
        if let Ok(mut l) = PERSISTED.lock() {
            *l = Some(String::new());
        }
    }
    BUSY.store(false, Release);
    PLAYING.store(false, Release);
    FOREIGN.store(false, Release);
    crate::probe_logic::OWN_MODEL_LOOKS.store(false, Release);
    ORIGINAL_LEAD.store(0, Release);
    ORIGINAL_CHAR.store(0, Release);
    OWNER_PROG.store(0, Release);
    OWNER_THREAD.store(0, Release);
    if let Ok(mut o) = ORIGINAL.lock() {
        *o = (0, 0);
    }
}

fn note(what: &str, detail: &str) {
    crate::probe_live::emit_ext(&format!("swap_{what}"), &[("detail", detail.to_string())]);
}

fn note_with(what: &str, detail: impl FnOnce() -> String) {
    crate::probe_live::emit_lazy("swap_", what, detail);
}

fn answer(back: bool, ok: bool, msg: &str) {
    note(if ok { "done" } else { "failed" }, msg);
    if let Ok(mut d) = DONE.lock() {
        d.push((back, ok, msg.to_string()));
    }
}

fn b(r: Option<[u64; crate::vise_link::MAX_RETURNS]>) -> bool {
    r.is_some_and(|r| r[0] & 0xFF != 0)
}

fn model_of(h: H) -> u64 {
    invoke(nat::GET_ENTITY_MODEL, &handle_args(h)).map_or(0, |r| r[0])
}

fn char_of(h: H) -> u32 {
    invoke(nat::GET_PERSCHAR_INDEX_FROM_PED_INDEX, &handle_args(h))
        .filter(|r| (r[0] | r[1]) != 0)
        .and_then(|pc| invoke(nat::PERSCHAR_CHARACTER_HASH, &[pc[0], pc[1]]))
        .map_or(0, |r| r[0] as u32)
}

fn lead_of_char_or_model(ch: u32, model: u64) -> (Option<cac_core::Gender>, u32) {
    if ch == CHAR_LUCIA {
        return (Some(cac_core::Gender::Female), CHAR_LUCIA);
    }
    if ch == CHAR_JASON {
        return (Some(cac_core::Gender::Male), CHAR_JASON);
    }
    match crate::target_logic::male_of_model(model) {
        Some(false) => (Some(cac_core::Gender::Female), CHAR_LUCIA),
        Some(true) => (Some(cac_core::Gender::Male), CHAR_JASON),
        None => {
            let pchar = invoke(nat::VI_GET_PLAYER_CHARACTER_HASH, &[0]).map_or(0, |r| r[0] as u32);
            match pchar {
                CHAR_LUCIA => (Some(cac_core::Gender::Female), CHAR_LUCIA),
                CHAR_JASON => (Some(cac_core::Gender::Male), CHAR_JASON),
                _ => (None, ch),
            }
        }
    }
}

/// Kerosene failsafe.cpp:748 `beforeChange`: the played lead's look is kept as a restore point before the first change.
/// Only while a story lead is played (a swap from a swapped-in ped has nothing of the lead's to keep); the lead comes from
/// the ped itself, never from the menu's edited body.
fn restore_point_before_change(s: &Swap, me: H) {
    if s.ours != (0, 0) {
        return;
    }
    if let (Some(lead), _) = lead_of_char_or_model(char_of(me), model_of(me)) {
        crate::restore_points::snapshot(lead);
    }
}

fn snapshot(h: H) -> Option<([u64; 2], u32, H, i64)> {
    let pos = invoke(nat::GET_ENTITY_COORDS, &[h.0, h.1, 0])?;
    let heading = invoke(nat::GET_ENTITY_HEADING, &handle_args(h)).map_or(0, |r| r[0] as u32);
    let veh = invoke(nat::GET_VEHICLE_PED_IS_USING, &[h.0, h.1, 0]).map_or((0, 0), |r| (r[0], r[1]));
    let mut seat = -2i64;
    if exists(veh) {
        for s in -1i64..=15 {
            let r = invoke(nat::GET_PED_IN_VEHICLE_SEAT, &[veh.0, veh.1, s as i32 as u32 as u64]);
            if r.is_some_and(|r| (r[0], r[1]) == h) {
                seat = s;
                break;
            }
        }
    }
    Some(([pos[0], pos[1]], heading, veh, seat))
}

fn offset_beside(h: H, fallback: [u64; 2]) -> [u64; 2] {
    let off = crate::target_logic::cells_of([1.5, 0.0, 0.0]);
    invoke(nat::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS, &[h.0, h.1, off[0], off[1]])
        .map(|r| [r[0], r[1]])
        .unwrap_or(fallback)
}

fn clear_tasks_now(p: H) {
    if exists(p) {
        let _ = invoke(nat::CLEAR_PED_TASKS_IMMEDIATELY, &[p.0, p.1, 0, 0]);
    }
}

/// Hide `p` (saving `GET_ENTITY_CAN_BE_DAMAGED` on first hide) or restore it fully (including `SET_ENTITY_CAN_BE_DAMAGED`,
/// `RESET_ENTITY_ALPHA`, and `CLEAR_PED_TASKS_IMMEDIATELY`, per Modmee `bodyswap.inc:200-234`).
fn hide_orig(s: &mut Swap, p: H, on: bool, restore_collision: bool) {
    if !exists(p) {
        return;
    }
    if on {
        if s.orig_can_damage.is_none() {
            s.orig_can_damage = Some(b(invoke(nat::GET_ENTITY_CAN_BE_DAMAGED, &handle_args(p))));
        }
        ent_bool(nat::SET_ENTITY_VISIBLE, p, false);
        let _ = invoke(nat::SET_ENTITY_COLLISION, &[p.0, p.1, 0, 0, 0]);
        ent_bool(nat::FREEZE_ENTITY_POSITION, p, true);
        ent_bool(nat::SET_ENTITY_INVINCIBLE, p, true);
    } else {
        let can_dmg = s.orig_can_damage.take().unwrap_or(true);
        ent_bool(nat::SET_ENTITY_VISIBLE, p, true);
        let _ = invoke(nat::RESET_ENTITY_ALPHA, &handle_args(p));
        if restore_collision {
            let _ = invoke(nat::SET_ENTITY_COLLISION, &[p.0, p.1, 1, 1, 0]);
        }
        ent_bool(nat::FREEZE_ENTITY_POSITION, p, false);
        ent_bool(nat::SET_ENTITY_INVINCIBLE, p, false);
        ent_bool(nat::SET_ENTITY_CAN_BE_DAMAGED, p, can_dmg);
        clear_tasks_now(p);
    }
}

fn unhide_plain(p: H) {
    if !exists(p) {
        return;
    }
    ent_bool(nat::SET_ENTITY_VISIBLE, p, true);
    let _ = invoke(nat::RESET_ENTITY_ALPHA, &handle_args(p));
    let _ = invoke(nat::SET_ENTITY_COLLISION, &[p.0, p.1, 1, 1, 0]);
    ent_bool(nat::FREEZE_ENTITY_POSITION, p, false);
    ent_bool(nat::SET_ENTITY_INVINCIBLE, p, false);
    ent_bool(nat::SET_ENTITY_CAN_BE_DAMAGED, p, true);
}

fn teleport_only(p: H, pos: [u64; 2], heading: u32) {
    let _ = invoke(nat::SET_ENTITY_COORDS, &[p.0, p.1, pos[0], drop_one_metre(pos[1]), 0, 0, 0, 0, MINUS_ONE]);
    let _ = invoke(nat::SET_ENTITY_HEADING, &[p.0, p.1, u64::from(heading)]);
}

fn place(p: H, at: ([u64; 2], u32, H, i64)) {
    let (pos, heading, veh, seat) = at;
    if seat >= -1 && exists(veh) {
        let _ = invoke(nat::SET_PED_INTO_VEHICLE, &[p.0, p.1, veh.0, veh.1, seat as i32 as u32 as u64]);
    } else {
        teleport_only(p, pos, heading);
    }
}

/// CHANGE_PLAYER_PED (0x0AB768C90340657C); `fresh` TRUE for a ped we made, FALSE for one already in the world.
/// The game says the ped may take the player (Kerosene game.cpp:658, 690, 1068). False when it cannot be asked: the 2 s
/// cap in `target_logic::switch_gate` then lets the switch go anyway, as Kerosene does (VISE does).
fn ready_for_switch(p: H) -> bool {
    b(invoke(nat::IS_PROTAGONIST_PED_READY_FOR_SWITCH, &handle_args(p)))
}

fn take_control(p: H, fresh: bool) {
    let idx = invoke(nat::GET_PLAYER_INDEX, &[]).map_or(0, |r| r[0] & 0xFFFF_FFFF);
    let _ = crate::guard::guarded(|| invoke(nat::CHANGE_PLAYER_PED, &[idx, p.0, p.1, fresh as u64, 0, 0]));
}

// ------------------------------------------------------------------------------------------ asplayer (Kerosene)

fn read_own_stats(p: H) -> OwnStats {
    let mut o = OwnStats::default();
    o.group = invoke(nat::GET_PED_RELATIONSHIP_GROUP_HASH, &handle_args(p)).map_or(0, |r| r[0] as u32);
    o.home = invoke(nat::GET_PED_RELATIONSHIP_GROUP_DEFAULT_HASH, &handle_args(p)).map_or(0, |r| r[0] as u32);
    o.personality = invoke(nat::GET_PED_INTERACTION_PERSONALITY, &handle_args(p)).map_or(0, |r| r[0] as u32);
    o.brawl = invoke(nat::GET_PED_BRAWLING_STYLE, &handle_args(p)).map_or(0, |r| r[0] as u32);
    o.max_health = invoke(nat::GET_ENTITY_MAX_HEALTH, &[p.0, p.1, 0]).map_or(0, |r| r[0] as u32 as i32);
    for (i, &attr) in ATTR_RANKS.iter().enumerate() {
        o.ranks[i] = invoke(nat::GET_ATTRIBUTE_RANK, &[p.0, p.1, attr]).map_or(0, |r| r[0] as u32 as i32);
    }
    for (i, &flag) in BLOCKERS.iter().enumerate() {
        o.blocked[i] = b(invoke(nat::GET_PED_CONFIG_FLAG, &[p.0, p.1, flag]));
    }
    o
}

fn current_weapon_of(p: H) -> u32 {
    #[repr(align(16))]
    struct Out([u64; 2]);
    let mut out = Out([0, 0]);
    let ok = b(invoke(nat::GET_CURRENT_PED_WEAPON, &[p.0, p.1, std::ptr::addr_of_mut!(out.0) as u64, 0, 0]));
    if ok { out.0[0] as u32 } else { 0 }
}

fn carried_weapons(p: H) -> Vec<u32> {
    let mut out = Vec::new();
    let mut push = |w: u32| {
        if w != 0 && w != WEAPON_UNARMED && !out.contains(&w) {
            out.push(w);
        }
    };
    push(current_weapon_of(p));
    if let Some(r) = invoke(nat::GET_BEST_PED_WEAPON, &[p.0, p.1, 0, 1]) {
        push(r[0] as u32);
    }
    let valid: Vec<u32> = {
        let mut g = VALID_WEAPONS.lock().unwrap_or_else(|e| e.into_inner());
        g.get_or_insert_with(|| {
            WEAPON_TABLE
                .iter()
                .copied()
                .filter(|&w| b(invoke(nat::IS_WEAPON_VALID, &[u64::from(w)])))
                .collect()
        })
        .clone()
    };
    for w in valid {
        if b(invoke(nat::IS_PED_CARRYING_WEAPON, &[p.0, p.1, u64::from(w)])) {
            push(w);
        }
    }
    out
}

fn capture_combat(you: H) -> CombatSnap {
    if !exists(you) {
        return CombatSnap::default();
    }
    let own = read_own_stats(you);
    let health = invoke(nat::GET_ENTITY_HEALTH, &handle_args(you)).map_or(0, |r| r[0] as u32 as i32);
    let weapons = carried_weapons(you);
    CombatSnap { valid: true, own, health, weapons }
}

fn keep_borrowed_own(s: &mut Swap, p: H) {
    if !exists(p) || s.borrowed_own.iter().any(|(h, _)| *h == p) {
        return;
    }
    let own = read_own_stats(p);
    if s.borrowed_own.len() >= 16 {
        s.borrowed_own.remove(0);
    }
    s.borrowed_own.push((p, own));
}

fn fill_ammo(p: H, w: u32) {
    let ammo = invoke(nat::GET_PED_AMMO_TYPE_FROM_WEAPON, &[p.0, p.1, u64::from(w)]).map_or(0, |r| r[0] as u32);
    if ammo == 0 {
        return;
    }
    #[repr(align(16))]
    struct Mx([u64; 2]);
    let mut mx = Mx([0, 0]);
    let _ = invoke(nat::GET_MAX_AMMO, &[p.0, p.1, std::ptr::addr_of_mut!(mx.0) as u64, u64::from(w)]);
    let cap = (mx.0[0] as u32 as i32).max(1);
    let cap = if cap <= 1 { 9999 } else { cap };
    let _ = invoke(nat::SET_PED_AMMO_BY_TYPE, &[p.0, p.1, u64::from(ammo), cap as u32 as u64, 0]);
}

fn equip_fists(p: H) {
    let fists = invoke(nat::GET_DEFAULT_UNARMED_WEAPON_HASH, &handle_args(p))
        .map(|r| r[0] as u32)
        .filter(|&h| h != 0)
        .unwrap_or(WEAPON_UNARMED);
    let _ = invoke(nat::SET_CURRENT_PED_WEAPON, &[p.0, p.1, u64::from(fists), 1, 0, 0, 0, 0]);
}

fn start_weapon_give(p: H, w: u32, now: u64) {
    if b(invoke(nat::IS_PED_CARRYING_WEAPON, &[p.0, p.1, u64::from(w)])) {
        fill_ammo(p, w);
        return;
    }
    let Some((prog, _)) = crate::preview_copy::current() else { return };
    let token = task_token_for(prog, VEHICLE_TASK_TYPE_HASH);
    if token == 0 {
        return;
    }
    let args = [p.0, p.1, 0, 0, u64::from(w), GIVE_COUNT_1, GIVE_REASON_DEFAULT, 0, 0, u64::from(token)];
    let Some(r) = invoke(nat::GIVE_ITEM_TO_PED_ASYNC, &args) else { return };
    let task = r[0] as usize;
    if let Some(sp) = pin_async_task(task) {
        if let Ok(mut q) = PENDING_WEAPONS.lock() {
            if q.len() < 32 {
                q.push(PendingWeapon { ped: p, weapon: w, sp, since: now });
            }
        }
    }
}

fn poll_pending_weapons(now: u64) {
    let Ok(mut q) = PENDING_WEAPONS.lock() else { return };
    let mut i = 0;
    while i < q.len() {
        if let Some(ok) = poll_async_task(&q[i].sp) {
            let item = q.swap_remove(i);
            if ok && exists(item.ped) {
                fill_ammo(item.ped, item.weapon);
                if player() == Some(item.ped) {
                    equip_fists(item.ped);
                }
            }
            continue;
        }
        // Leave running task pinned if it never reports status >= 5 (Kerosene spawn.cpp:154), drop tracking after 15 s
        if now.saturating_sub(q[i].since) > 15_000 {
            q.swap_remove(i);
            continue;
        }
        i += 1;
    }
}

/// `lead_inventory`: the person already has the lead's own weapons and items, none are given.
fn apply_combat(s: &mut Swap, np: H, snap: &CombatSnap, borrowed: bool, lead_inventory: bool, now: u64) {
    if !snap.valid || !exists(np) || player() != Some(np) {
        return;
    }
    let before = if borrowed {
        s.borrowed_own
            .iter()
            .find(|(h, _)| *h == np)
            .map(|(_, o)| *o)
            .unwrap_or_else(|| {
                let o = read_own_stats(np);
                s.borrowed_own.push((np, o));
                o
            })
    } else {
        read_own_stats(np)
    };
    let animal = !b(invoke(nat::IS_PED_HUMAN, &handle_args(np)));
    if snap.own.group != 0 {
        let _ = invoke(nat::SET_PED_RELATIONSHIP_GROUP_HASH, &[np.0, np.1, u64::from(snap.own.group)]);
    }
    if snap.own.home != 0 {
        let _ = invoke(nat::SET_PED_RELATIONSHIP_GROUP_DEFAULT_HASH, &[np.0, np.1, u64::from(snap.own.home)]);
    }
    if snap.own.personality != 0 {
        let _ = invoke(nat::SET_PED_INTERACTION_PERSONALITY, &[np.0, np.1, u64::from(snap.own.personality)]);
    }
    if snap.own.brawl != 0 && !animal {
        let _ = invoke(nat::SET_PED_BRAWLING_STYLE, &[np.0, np.1, u64::from(snap.own.brawl)]);
    }
    for (i, &attr) in ATTR_RANKS.iter().enumerate() {
        let want = snap.own.ranks[i];
        if want > 0 && want != before.ranks[i] {
            let _ = invoke(nat::SET_ATTRIBUTE_BASE_RANK, &[np.0, np.1, attr, want as u32 as u64]);
        }
    }
    if !animal {
        let _ = invoke(nat::SET_PED_HEALTH_CONFIG, &[np.0, np.1, u64::from(PLAYER_HEALTH_CONFIG)]);
    }
    for (i, &flag) in BLOCKERS.iter().enumerate() {
        if before.blocked[i] {
            let _ = invoke(nat::SET_PED_CONFIG_FLAG, &[np.0, np.1, flag, 0]);
        }
    }
    let mut max_h = before.max_health;
    if snap.own.max_health > max_h {
        let _ = invoke(nat::SET_ENTITY_MAX_HEALTH, &[np.0, np.1, snap.own.max_health as u32 as u64]);
        max_h = snap.own.max_health;
    }
    if snap.health > 0 && max_h > 0 {
        let cur_h = invoke(nat::GET_ENTITY_HEALTH, &handle_args(np)).map_or(0, |r| r[0] as u32 as i32);
        let want_h = snap.health.max(cur_h).min(max_h);
        let _ = invoke(nat::SET_ENTITY_HEALTH, &[np.0, np.1, want_h as u32 as u64, 0, 0, 0, 0]);
    }
    if !animal {
        if !lead_inventory {
            for &w in &snap.weapons {
                start_weapon_give(np, w, now);
            }
        }
        equip_fists(np);
    }
    let brawl_now = invoke(nat::GET_PED_BRAWLING_STYLE, &handle_args(np)).map_or(0, |r| r[0] as u32);
    s.brawl = if animal { 0 } else { snap.own.brawl };
    note(
        "asplayer",
        &format!(
            "ped={:#x}:{:#x} borrowed={borrowed} animal={animal} brawl={:#x} (now {brawl_now:#x}) max_hp={} weapons={} (carries {} now) lead_inventory={lead_inventory}",
            np.0, np.1, snap.own.brawl, max_h, snap.weapons.len(), carried_weapons(np).len()
        ),
    );
}

/// A borrowed ped control left: restore its saved stats (`asplayer::release`), then back to the world. Never deleted.
fn let_go(s: &mut Swap, p: H) {
    let saved = s.borrowed_own.iter().position(|(h, _)| *h == p).map(|i| s.borrowed_own.remove(i).1);
    if !exists(p) || player() == Some(p) {
        return;
    }
    crate::lead_inventory::let_go(p);
    if let Some(o) = saved {
        if o.group != 0 {
            let _ = invoke(nat::SET_PED_RELATIONSHIP_GROUP_HASH, &[p.0, p.1, u64::from(o.group)]);
        }
        if o.home != 0 {
            let _ = invoke(nat::SET_PED_RELATIONSHIP_GROUP_DEFAULT_HASH, &[p.0, p.1, u64::from(o.home)]);
        }
        if o.personality != 0 {
            let _ = invoke(nat::SET_PED_INTERACTION_PERSONALITY, &[p.0, p.1, u64::from(o.personality)]);
        }
        if o.brawl != 0 {
            let _ = invoke(nat::SET_PED_BRAWLING_STYLE, &[p.0, p.1, u64::from(o.brawl)]);
        }
        for (i, &attr) in ATTR_RANKS.iter().enumerate() {
            if o.ranks[i] > 0 {
                let _ = invoke(nat::SET_ATTRIBUTE_BASE_RANK, &[p.0, p.1, attr, o.ranks[i] as u32 as u64]);
            }
        }
        for (i, &flag) in BLOCKERS.iter().enumerate() {
            if o.blocked[i] {
                let _ = invoke(nat::SET_PED_CONFIG_FLAG, &[p.0, p.1, flag, 1]);
            }
        }
        if o.max_health > 0 {
            let cur_max = invoke(nat::GET_ENTITY_MAX_HEALTH, &[p.0, p.1, 0]).map_or(0, |r| r[0] as u32 as i32);
            if cur_max != o.max_health {
                let _ = invoke(nat::SET_ENTITY_MAX_HEALTH, &[p.0, p.1, o.max_health as u32 as u64]);
            }
            let cur_h = invoke(nat::GET_ENTITY_HEALTH, &handle_args(p)).map_or(0, |r| r[0] as u32 as i32);
            if cur_h > o.max_health {
                let _ = invoke(nat::SET_ENTITY_HEALTH, &[p.0, p.1, o.max_health as u32 as u64, 0, 0, 0, 0]);
            }
        }
    }
    unhide_plain(p);
    note_with("borrowed_released", || format!("{:#x}:{:#x} stays in the world", p.0, p.1));
}

// ------------------------------------------------------------------------------------------ delete & orphan queue

/// Never the played ped (Kerosene deleteEntity refuses that too). Returns true if the entity is gone.
fn delete_now(p: H) -> bool {
    if !exists(p) {
        return true;
    }
    if player() == Some(p) {
        return false;
    }
    let _ = invoke(nat::SET_ENTITY_AS_MISSION_ENTITY, &[p.0, p.1, 1, 1]);
    #[repr(align(16))]
    struct A([u64; 2]);
    let mut a = A([p.0, p.1]);
    let _ = invoke(nat::DELETE_PED, &[std::ptr::addr_of_mut!(a.0) as u64]);
    if exists(p) {
        let mut a = A([p.0, p.1]);
        let _ = invoke(nat::DELETE_ENTITY, &[std::ptr::addr_of_mut!(a.0) as u64]);
    }
    !exists(p)
}

fn queue_orphan(h: H, owner: usize, thread: usize, now: u64, tries: u32) {
    if (h.0 | h.1) == 0 || !exists(h) {
        return;
    }
    // Hide, freeze, disable collision while waiting for creator thread
    ent_bool(nat::SET_ENTITY_VISIBLE, h, false);
    let _ = invoke(nat::SET_ENTITY_COLLISION, &[h.0, h.1, 0, 0, 0]);
    ent_bool(nat::FREEZE_ENTITY_POSITION, h, true);
    if let Ok(mut q) = ORPHANS.lock() {
        if !q.iter().any(|o| o.h == h) && q.len() < 32 {
            q.push(OrphanPed { h, owner, thread, since: now, tries, ready_at: 0 });
        }
    }
}

/// Delete `p` if running on its creator script thread; otherwise hide it and queue for creator-thread deletion.
fn delete_or_orphan(s: &Swap, p: H, cur_prog: Option<usize>, cur_thread: usize, now: u64) {
    if (p.0 | p.1) == 0 || !exists(p) || player() == Some(p) {
        return;
    }
    let in_creator = (s.owner == 0 || cur_prog == Some(s.owner))
        && (s.owner_thread == 0 || cur_thread == s.owner_thread);
    // Kerosene wearlook.cpp:444-448 / game.cpp:1264-1279: a ped is deleted only once the game has built it (ready to
    // render, polled up to 2 s) and 100 ms after; a ped deleted mid-build can take the game down. A ped that is ready
    // already (the played one, built long ago) goes at once: the 100 ms grace only covers a build still landing, and
    // the seat of a vehicle has to be free before the story character is seated back. One not ready is queued and
    // `drain_orphans` deletes it through `delete_gate` (no blocking wait).
    if in_creator && ready_to_render(p) && delete_now(p) {
        return;
    }
    queue_orphan(p, s.owner, s.owner_thread, now, u32::from(in_creator));
    note(
        "orphan_queued",
        &format!("ped={:#x}:{:#x} owner={:#x} thread={:#x} cur_thread={:#x}", p.0, p.1, s.owner, s.owner_thread, cur_thread),
    );
}

fn drain_orphans(cur_prog: Option<usize>, cur_thread: usize, now: u64) {
    // 1. Poll timed-out spawn tasks so late-arriving ghost peds get unpinned and deleted.
    if let Ok(mut sp_q) = ORPHAN_SPAWNS.lock() {
        let mut i = 0;
        while i < sp_q.len() {
            if let Some(res) = spawn_poll_late(&sp_q[i].sp) {
                let item = sp_q.swap_remove(i);
                if let Ok(h) = res {
                    // a late ped is brand new: always through the ready gate in the queue, never deleted on sight
                    queue_orphan(h, item.sp.owner, item.thread, now, 0);
                    note_with("orphan_spawn_cleaned", || format!("ped={:#x}:{:#x}", h.0, h.1));
                }
                continue;
            }
            if now.saturating_sub(sp_q[i].since) > ORPHAN_MAX_MS {
                sp_q.swap_remove(i);
                continue;
            }
            i += 1;
        }
    }
    // 2. Retry deleting orphaned peds whenever their creator script thread ticks.
    if let Ok(mut q) = ORPHANS.lock() {
        let mut i = 0;
        while i < q.len() {
            let h = q[i].h;
            if !exists(h) {
                q.swap_remove(i);
                continue;
            }
            if player() == Some(h) {
                i += 1;
                continue;
            }
            let in_creator = (q[i].owner == 0 || cur_prog == Some(q[i].owner))
                && (q[i].thread == 0 || cur_thread == q[i].thread);
            if in_creator {
                let (since, mut ready_at) = (q[i].since, q[i].ready_at);
                let go = crate::target_logic::delete_gate(since, &mut ready_at, ready_to_render(h), now);
                q[i].ready_at = ready_at;
                if !go {
                    i += 1;
                    continue;
                }
                if delete_now(h) {
                    note_with("orphan_deleted", || format!("ped={:#x}:{:#x} tries={}", h.0, h.1, q[i].tries + 1));
                    q.swap_remove(i);
                    continue;
                }
                q[i].tries = q[i].tries.saturating_add(1);
            }
            if now.saturating_sub(q[i].since) > ORPHAN_MAX_MS || q[i].tries >= ORPHAN_MAX_TRIES {
                note_with("orphan_dropped", || format!("ped={:#x}:{:#x} tries={}", h.0, h.1, q[i].tries));
                q.swap_remove(i);
                continue;
            }
            i += 1;
        }
    }
}

// ------------------------------------------------------------------------------------------ pure helpers & guards

/// Scales `body_hp / body_max` onto `orig_max` (Modmee `bodyswap.inc:1053`), clamped to `[1, orig_max]`.
pub(crate) fn hp_ratio_restore(body_hp: i32, body_max: i32, orig_max: i32) -> Option<i32> {
    if body_hp <= 0 || body_max <= 0 || orig_max <= 0 {
        return None;
    }
    let scaled = ((f64::from(body_hp) * f64::from(orig_max)) / f64::from(body_max)).round() as i64;
    Some(scaled.clamp(1, i64::from(orig_max)) as i32)
}

/// Phone Guard edge latch: returns true only on the rising edge when the phone opens, preventing infinite re-triggers
/// if `SwitchBack` fails while the phone remains up.
pub(crate) fn phone_guard_step(acted: &mut bool, phone_up: bool) -> bool {
    if phone_up {
        if !*acted {
            *acted = true;
            return true;
        }
        false
    } else {
        *acted = false;
        false
    }
}

/// Death Guard backoff latch: triggers once after being dead for `DEAD_MS`, then backs off for `DEAD_BACKOFF_MS` so
/// a failed `SwitchBack` while dead never infinite-loops.
pub(crate) fn death_guard_step(dead_since: &mut u64, backoff_until: &mut u64, dead: bool, now: u64) -> bool {
    if !dead {
        *dead_since = 0;
        *backoff_until = 0;
        return false;
    }
    if now < *backoff_until {
        return false;
    }
    if *dead_since == 0 {
        *dead_since = now;
        return false;
    }
    if now.saturating_sub(*dead_since) > DEAD_MS {
        *dead_since = 0;
        *backoff_until = now.saturating_add(DEAD_BACKOFF_MS);
        return true;
    }
    false
}

/// Character-switch button rising edge detector (Modmee `bodyswap.inc:282-290`).
pub(crate) fn switch_edge_step(was: &mut bool, now_pressed: bool) -> bool {
    let edge = now_pressed && !*was;
    *was = now_pressed;
    edge
}

/// A switch press that counts while playing another person: a rising edge with the menu shut. The menu counts as a held
/// button, so the key or combo that closes it (still down when the game's controls come back; Adder 12-19 log: closed
/// with it, 0.4 s later `auto_revert character switch input pressed` gave the lead back and the person walked off)
/// has to be let go and pressed again.
pub(crate) fn switch_press_counts(was: &mut bool, pressed: bool, menu: bool) -> bool {
    switch_edge_step(was, pressed || menu) && !menu
}

/// Timeout checks that must run BEFORE `!in_owner` script-thread gates (fixes P0-1 & P2-2).
pub(crate) fn loading_timed_out(since: u64, now: u64) -> bool {
    now.saturating_sub(since) >= LOAD_MS + NO_SCRIPT_MS
}

pub(crate) fn switch_timed_out(since: u64, now: u64) -> bool {
    now.saturating_sub(since) > SWITCH_TIMEOUT_MS
}

pub(crate) fn await_timed_out(since: u64, now: u64) -> bool {
    now.saturating_sub(since) > CONTROL_MS
}

pub(crate) fn back_timed_out(since: u64, now: u64) -> bool {
    now.saturating_sub(since) > BACK_TIMEOUT_MS
}

pub(crate) fn back_prep_ready(ready_at: u64, now: u64) -> bool {
    now >= ready_at
}

/// Why a forward swap (or live swap) is blocked right now.
fn swap_blocked(me: H, forward: bool) -> Option<&'static str> {
    let base = crate::preview_copy::base();
    if crate::vise_link::save_loading(base) {
        return Some("save_loading");
    }
    if b(invoke(nat::GET_IS_LOADING_SCREEN_ACTIVE, &[])) {
        return Some("loading_screen");
    }
    if b(invoke(nat::IS_SCREEN_FADED_OUT, &[])) || b(invoke(nat::IS_SCREEN_FADING_OUT, &[])) {
        return Some("screen_faded");
    }
    if b(invoke(nat::IS_CUTSCENE_PLAYING, &[])) {
        return Some("cutscene");
    }
    if b(invoke(nat::IS_PLAYER_SWITCH_IN_PROGRESS, &[])) || b(invoke(nat::CHARACTER_SWAP_ACTIVE, &[])) {
        return Some("player_switch");
    }
    let idx = invoke(nat::GET_PLAYER_INDEX, &[]).map_or(0, |r| r[0] & 0xFFFF_FFFF);
    if b(invoke(nat::IS_PLAYER_BEING_ARRESTED, &[idx, 1])) {
        return Some("arrest");
    }
    if forward {
        if b(invoke(nat::IS_SAVE_IN_PROGRESS, &[])) || b(invoke(nat::IS_AUTOSAVE_QUEUED, &[])) {
            return Some("save_in_progress");
        }
        if b(invoke(nat::IS_PED_DEAD_OR_DYING, &[me.0, me.1, 1])) || b(invoke(nat::IS_ENTITY_DEAD, &handle_args(me))) {
            return Some("dead");
        }
        if b(invoke(nat::IS_PED_RAGDOLL, &handle_args(me))) {
            return Some("ragdoll");
        }
        if b(invoke(nat::IS_RUNNING_MOBILE_PHONE, &[me.0, me.1, 0])) {
            return Some("phone");
        }
    }
    None
}

/// SET_ENTITY_COORDS puts a ped 1 m above the given z (preview_copy park reuse and parlor_place subtract 1.0 too): the
/// z cell of a GET_ENTITY_COORDS result, 1 m lower, so the ped lands exactly where the played one stood (run 38: +1 m pop).
fn drop_one_metre(z_cell: u64) -> u64 {
    let z = f32::from_bits(z_cell as u32) - 1.0;
    (z_cell & !0xFFFF_FFFF) | u64::from(z.to_bits())
}

fn add_half_metre(pos: [u64; 2]) -> [u64; 2] {
    let z = f32::from_bits(pos[1] as u32) + 0.5;
    [pos[0], (pos[1] & !0xFFFF_FFFF) | u64::from(z.to_bits())]
}

// ------------------------------------------------------------------------------------------ PERSCHAR recovery

fn perschar_candidates(s: &Swap) -> Vec<u32> {
    let mut out = Vec::new();
    let mut add = |h: u32| {
        if h != 0 && !out.contains(&h) {
            out.push(h);
        }
    };
    add(s.original_char);
    match s.original_lead {
        Some(cac_core::Gender::Female) => add(CHAR_LUCIA),
        Some(cac_core::Gender::Male) => add(CHAR_JASON),
        _ => {}
    }
    let pchar = invoke(nat::VI_GET_PLAYER_CHARACTER_HASH, &[0]).map_or(0, |r| r[0] as u32);
    if pchar == CHAR_JASON || pchar == CHAR_LUCIA {
        add(pchar);
    }
    add(CHAR_JASON);
    add(CHAR_LUCIA);
    out
}

fn perschar_ped_if_alive(pc: H, ours: H) -> Option<H> {
    let p = invoke(nat::GET_PERSCHAR_PED_INDEX, &[pc.0, pc.1]).map(|r| (r[0], r[1]))?;
    (exists(p) && p != ours && !b(invoke(nat::IS_ENTITY_DEAD, &handle_args(p)))).then_some(p)
}

/// Tries to find an immediately live story ped from `PERSCHAR`, or starts non-blocking `St::Recover` (revive/spawn).
fn start_perschar_recovery(s: &mut Swap, now: u64, kill: bool) -> Result<Option<H>, &'static str> {
    for hash in perschar_candidates(s) {
        let Some(pc) = invoke(nat::GET_PERSISTENT_CHARACTER, &[u64::from(hash)])
            .map(|r| (r[0], r[1]))
            .filter(|h| (h.0 | h.1) != 0)
        else {
            continue;
        };
        if !b(invoke(nat::IS_PERSISTENT_CHARACTER_VALID, &[pc.0, pc.1])) {
            continue;
        }
        if let Some(p) = perschar_ped_if_alive(pc, s.ours) {
            s.original = p;
            s.original_char = hash;
            note_with("perschar_recovered", || format!("char={hash:#x} ped={:#x}:{:#x} immediate=true", p.0, p.1));
            return Ok(Some(p));
        }
        if b(invoke(nat::IS_PERSISTENT_CHARACTER_DEAD, &[pc.0, pc.1])) {
            let _ = invoke(nat::REVIVE_PERSCHAR, &[pc.0, pc.1]);
            s.st = St::Recover { since: now, pc, char_hash: hash, stage: RecoverStage::ReviveWait, stage_since: now, kill };
            note_with("perschar_revive", || format!("char={hash:#x}"));
            return Ok(None);
        }
        let _ = invoke(nat::FORCE_SPAWN_PERSCHAR, &[pc.0, pc.1]);
        s.st = St::Recover { since: now, pc, char_hash: hash, stage: RecoverStage::SpawnWait, stage_since: now, kill };
        note_with("perschar_spawn", || format!("char={hash:#x}"));
        return Ok(None);
    }
    Err("Your story character is gone (the game dropped it and PERSCHAR recovery found no valid character).")
}

const CUTSCENE_SETTLE_MS: u64 = 1_500;
const PHONE_SETTLE_MS: u64 = 250;

fn park_settle_ms(for_phone: bool) -> u64 {
    if for_phone { PHONE_SETTLE_MS } else { CUTSCENE_SETTLE_MS }
}

/// The person played before a cutscene or phone, played again once it is over and settled. True: asked.
fn resume_after_cutscene(s: &mut Swap, now: u64) -> bool {
    let p = s.parked;
    if !exists(p) {
        s.parked = (0, 0);
        s.parked_for_phone = false;
        note("parked_gone", "the person kept while parked is gone");
        return false;
    }
    if b(invoke(nat::IS_CUTSCENE_PLAYING, &[])) || b(invoke(nat::IS_SCREEN_FADING_OUT, &[])) || b(invoke(nat::IS_SCREEN_FADED_OUT, &[])) {
        s.parked_at = now;
        return false;
    }
    let Some(me) = player() else { return false };
    if swap_blocked(me, true).is_some() {
        s.parked_at = now;
        return false;
    }
    if now.saturating_sub(s.parked_at) < park_settle_ms(s.parked_for_phone) {
        return false;
    }
    let Some(at) = snapshot(me) else { return false };
    let for_phone = std::mem::take(&mut s.parked_for_phone);
    s.parked = (0, 0);
    let _ = invoke(nat::SET_ENTITY_COLLISION, &[p.0, p.1, 1, 1, 0]);
    ent_bool(nat::FREEZE_ENTITY_POSITION, p, false);
    s.at = at;
    s.t0 = now;
    s.pending_combat = Some(capture_combat(me));
    BUSY.store(true, Relaxed);
    s.st = St::Switch { key: 0, np: p, borrowed: s.parked_borrowed, since: now };
    note_with(if for_phone { "resumed_after_phone" } else { "resumed_after_cutscene" }, || format!("ped={:#x}:{:#x}", p.0, p.1));
    true
}

fn begin_back(s: &mut Swap, now: u64, kill: bool) {
    BUSY.store(true, Relaxed);
    s.st = St::BackPrep { since: now, kill };
}

fn notify_after_switch_back(restored_lead: Option<cac_core::Gender>, orig: H) {
    let model = if exists(orig) { model_of(orig) } else { 0 };
    if let Some(lead) = restored_lead {
        let lead_idx = usize::from(lead == cac_core::Gender::Male);
        if crate::PROTAG_SWAP_LOADED.load(Relaxed) {
            crate::pswap::wears::redress(lead_idx);
        }
    }
    crate::appearance::nudge();
    if model != 0 {
        crate::eye_colour::on_player_model_changed(model);
        crate::addon_host::panels_on_player_model_changed(model);
    }
}

fn finish_back(s: &mut Swap, cur_prog: Option<usize>, cur_thread: usize, now: u64, kill: bool) {
    let orig = s.original;
    let ours = s.ours;
    let was_borrowed = s.borrowed;
    let veh = s.at.2;
    let seat = s.at.3;
    let back_hp = s.back_hp;
    let back_max_hp = s.back_max_hp;
    let restored_lead = s.original_lead;

    // 1. Clear tasks on orig first so it is immediately under player control.
    clear_tasks_now(orig);

    // 2. Delete or release `ours` BEFORE seating `orig` into any vehicle (vacates the seat); for a cutscene it is kept
    // hidden, frozen and without collision, and played again once the cutscene is over
    let park = std::mem::take(&mut s.cut_park) && exists(ours);
    let for_phone = std::mem::take(&mut s.phone_park);
    if park {
        ent_bool(nat::SET_ENTITY_VISIBLE, ours, false);
        let _ = invoke(nat::SET_ENTITY_COLLISION, &[ours.0, ours.1, 0, 0, 0]);
        ent_bool(nat::FREEZE_ENTITY_POSITION, ours, true);
        s.parked = ours;
        s.parked_at = now;
        s.parked_borrowed = was_borrowed;
        s.parked_for_phone = for_phone;
        note_with(if for_phone { "parked_for_phone" } else { "parked_for_cutscene" }, || format!("ped={:#x}:{:#x}", ours.0, ours.1));
    } else if ours != (0, 0) {
        if was_borrowed {
            let_go(s, ours);
        } else {
            delete_or_orphan(s, ours, cur_prog, cur_thread, now);
        }
    }

    // 3. Restore visibility, collision, can_be_damaged, alpha on orig.
    hide_orig(s, orig, false, true);

    // 4. Seat into vehicle only when !was_borrowed and seat >= -1 and vehicle still exists.
    if !was_borrowed && seat >= -1 && exists(veh) {
        let _ = invoke(nat::SET_PED_INTO_VEHICLE, &[orig.0, orig.1, veh.0, veh.1, seat as i32 as u32 as u64]);
    }

    // 5. Carry health back onto orig (Modmee HP ratio or death transfer).
    if exists(orig) {
        if kill {
            let _ = invoke(nat::SET_ENTITY_HEALTH, &[orig.0, orig.1, 0, 0, 0, 0, 0]);
        } else {
            let orig_max = invoke(nat::GET_ENTITY_MAX_HEALTH, &[orig.0, orig.1, 0]).map_or(0, |r| r[0] as u32 as i32);
            if let Some(hp) = hp_ratio_restore(back_hp, back_max_hp, orig_max) {
                let _ = invoke(nat::SET_ENTITY_HEALTH, &[orig.0, orig.1, hp as u32 as u64, 0, 0, 0, 0]);
            }
        }
    }

    s.at = ([0; 2], 0, (0, 0), -2);
    s.ours = (0, 0);
    s.original = (0, 0);
    s.original_lead = None;
    s.original_char = 0;
    s.orig_can_damage = None;
    s.borrowed = false;
    s.back_hp = 0;
    s.back_max_hp = 0;
    s.phone_acted = false;
    s.dead_since = 0;
    s.dead_backoff_until = 0;
    s.switch_at = 0;
    s.pending_combat = None;
    mark(s);
    s.st = St::Idle;
    BUSY.store(false, Relaxed);
    notify_after_switch_back(restored_lead, orig);
    answer(true, true, "Back to your own character.");
}

// ------------------------------------------------------------------------------------------ tick & state machine

/// On the game's script thread, through VISE, every script tick (before the preview copy's tick).
/// A character of the other body worn by a model change (lucia?, model key), kept for the next save-load: Protagonist
/// Swap then builds the lead as that person on their own body, so the choice outlives the load (owner 12-16). The
/// model change itself is not kept by a load.
const NEXT_BODY_FILE: &str = "villain-wear-next-body.txt";

/// Sets (or with None clears) the character kept for the next save-load.
pub fn next_body(pick: Option<(bool, u64)>) {
    let text = pick.map_or(String::new(), |(lucia, key)| format!("{} {key:#018x}\n", if lucia { "lucia" } else { "jason" }));
    if crate::write_beside_atomic(NEXT_BODY_FILE, &text) {
        note("next_body", &text.trim().replace(' ', "_"));
    }
}

/// The save-load began: the kept character goes to Protagonist Swap, once.
pub(crate) fn next_body_at_load() {
    let Some(Ok(text)) = crate::read_beside(NEXT_BODY_FILE, 256) else { return };
    let mut it = text.split_whitespace();
    let (Some(lead @ ("lucia" | "jason")), Some(key)) = (it.next(), it.next().and_then(|k| u64::from_str_radix(k.trim_start_matches("0x"), 16).ok())) else {
        return;
    };
    match crate::protag_swap_body_theirs(lead, key) {
        Ok(()) => {
            note_with("next_body_applied", || format!("{lead}_{key:#x}"));
            let _ = crate::write_beside_atomic(NEXT_BODY_FILE, "");
        }
        Err(e) => {
            note("next_body_failed", &crate::probe_logic::clean(&e));
            // Third token counts failed loads; after MAX tries the kept pick is dropped instead of replaying forever.
            const MAX_TRIES: u32 = 3;
            let tries = it.next().and_then(|t| t.parse::<u32>().ok()).unwrap_or(0) + 1;
            if tries >= MAX_TRIES {
                let _ = crate::write_beside_atomic(NEXT_BODY_FILE, "");
                note_with("next_body_cleared", || format!("{lead}_{key:#x}_after_{tries}_failures"));
            } else {
                let _ = crate::write_beside_atomic(NEXT_BODY_FILE, &format!("{lead} {key:#018x} {tries}\n"));
            }
        }
    }
}

pub fn tick() {
    if !ENABLED.load(Relaxed) {
        return;
    }
    static LOADING: AtomicBool = AtomicBool::new(false);
    if crate::vise_link::save_loading(crate::preview_copy::base()) {
        if !LOADING.swap(true, Relaxed) {
            if let Ok(mut s) = STATE.try_lock() {
                s.lead_models = [0, 0];
                s.reapply_wait_leave = None;
                s.reapply_since = 0;
            }
            next_body_at_load();
        }
        return;
    }
    LOADING.store(false, Relaxed);
    let now = now_ms();
    let cur_prog = crate::preview_copy::current().map(|(p, _)| p);
    let cur_thread = crate::vise_link::current_thread();
    drain_orphans(cur_prog, cur_thread, now);
    poll_pending_weapons(now);

    let Ok(mut s) = STATE.try_lock() else { return };
    if s.owner_thread != 0 && cur_thread == s.owner_thread {
        s.owner_thread_seen = now;
    }
    // no timers between immediate steps: a state that finishes its work hands over in the same tick
    // (BackPrep -> BackWait deliberately waits 300 ms so teleport and CHANGE_PLAYER_PED never share a frame).
    adopt_saved_original(&mut s, cur_prog, cur_thread, now);
    for _ in 0..4 {
        let before = s.st;
        step(&mut s, cur_prog, cur_thread, now);
        if s.st == before {
            break;
        }
    }
    // nobody of ours is played: every way there (back, a cutscene, a mission, another mod) passes here
    if s.st == St::Idle && s.ours == (0, 0) {
        crate::lead_inventory::end();
    }
}

fn in_owner_thread(s: &Swap, cur_prog: Option<usize>, cur_thread: usize, now: u64) -> bool {
    if s.owner == 0 {
        return true;
    }
    if cur_prog != Some(s.owner) {
        return false;
    }
    if s.owner_thread == 0 || cur_thread == s.owner_thread {
        return true;
    }
    // Fallback if the exact creator thread stopped running for > 3 s
    now.saturating_sub(s.owner_thread_seen) > OWNER_THREAD_STALE_MS
}

/// Lets go of the script of an earlier swap once nobody of it is left (played or parked): it kept Wear from taking a
/// person tried on in any other script (9070xt 12-23). False while one is.
fn release_idle_owner(s: &mut Swap) -> bool {
    if s.ours != (0, 0) || s.parked != (0, 0) {
        return false;
    }
    s.owner = 0;
    s.owner_thread = 0;
    true
}

fn step(s: &mut Swap, cur: Option<usize>, cur_thread: usize, now: u64) {
    let in_owner = in_owner_thread(s, cur, cur_thread, now);
    match s.st {
        St::Idle => {
            if in_owner && s.owner != 0 {
                follow(s, cur, cur_thread, now);
                if s.st != St::Idle {
                    return;
                }
                if s.parked != (0, 0) && resume_after_cutscene(s, now) {
                    return;
                }
            }
            let Some(a) = ASK.lock().ok().and_then(|mut q| q.take()) else {
                if in_owner && s.ours == (0, 0) && s.parked == (0, 0) && s.lead_models != [0, 0] {
                    resume_lead_model(s, now);
                }
                return;
            };
            let Some(me) = player() else {
                answer(matches!(a, Ask::SwitchBack), false, "No player character right now.");
                return;
            };
            match a {
                Ask::BecomePed { ped, owner, ours } => {
                    // the menu let go of the person it made, without collision: refused, it fell through the ground
                    let take_away = || {
                        if ours {
                            queue_orphan(ped, owner, 0, now, 0);
                        }
                    };
                    if let Some(why) = swap_blocked(me, true) {
                        take_away();
                        answer(false, false, &format!("Cannot change character right now ({}).", why.replace('_', " ")));
                        return;
                    }
                    if player() == Some(ped) || !exists(ped) {
                        answer(false, false, "That person is not there any more.");
                        return;
                    }
                    restore_point_before_change(s, me);
                    // a ped the menu made is touched only from the script that made it (preview_copy notes)
                    if ours && s.owner != 0 && owner != 0 && s.owner != owner {
                        if !release_idle_owner(s) {
                            // someone is still played from the other script: that script makes the same person itself,
                            // and the one tried on goes in the script that made it
                            let key = model_of(ped);
                            take_away();
                            note_with("asked_again", || format!("model={key:#x} made in {owner:#x}, the swap runs in {:#x}", s.owner));
                            ask(Ask::Become(key));
                            return;
                        }
                        note_with("owner_moved", || format!("to {owner:#x}"));
                    }
                    if s.owner == 0 {
                        s.owner = if owner != 0 { owner } else { cur.unwrap_or(0) };
                        // this tick may run in another script than the one that made the person
                        s.owner_thread = if cur == Some(s.owner) { cur_thread } else { 0 };
                        s.owner_thread_seen = now;
                    }
                    let Some(mut at) = snapshot(me) else {
                        take_away();
                        answer(false, false, "Your position is unknown right now.");
                        return;
                    };
                    if s.borrowed {
                        at.0 = offset_beside(me, at.0);
                        at.2 = (0, 0);
                        at.3 = -2;
                    }
                    s.at = at;
                    s.t0 = now;
                    keep_borrowed_own(s, ped);
                    s.pending_combat = Some(capture_combat(me));
                    BUSY.store(true, Relaxed);
                    OWNER_PROG.store(s.owner, Relaxed);
                    OWNER_THREAD.store(s.owner_thread, Relaxed);
                    s.st = St::Switch { key: 0, np: ped, borrowed: true, since: now };
                    note_with("asked_ped", || format!("ped={:#x}:{:#x} ours={ours} program={:#x}", ped.0, ped.1, s.owner));
                }
                Ask::SwitchBack => {
                    next_body(None); // back to the lead (or another character chosen): nothing kept for the next load
                    if let Some(idx) = lead_index(s.original_lead).or_else(|| lead_index(lead_of_char_or_model(char_of(me), model_of(me)).0)) {
                        s.lead_models[idx] = 0;
                    }
                    s.reapply_wait_leave = None;
                    s.reapply_since = 0;
                    if s.ours == (0, 0) {
                        answer(true, false, "Already your own character.");
                        return;
                    }
                    if let Some(why) = swap_blocked(me, false) {
                        answer(true, false, &format!("Cannot switch back right now ({}).", why.replace('_', " ")));
                        return;
                    }
                    begin_back(s, now, false);
                }
                Ask::Become(key) => {
                    if model_of(me) == key {
                        answer(false, true, "Already this model.");
                        return;
                    }
                    if s.ours != (0, 0) && exists(s.original) && model_of(s.original) == key {
                        if let Some(idx) = lead_index(s.original_lead) {
                            s.lead_models[idx] = 0;
                        }
                        s.reapply_wait_leave = None;
                        s.reapply_since = 0;
                        if let Some(why) = swap_blocked(me, false) {
                            answer(true, false, &format!("Cannot switch back right now ({}).", why.replace('_', " ")));
                            return;
                        }
                        begin_back(s, now, false);
                        return;
                    }
                    if let Some(why) = swap_blocked(me, true) {
                        answer(false, false, &format!("Cannot change character right now ({}).", why.replace('_', " ")));
                        return;
                    }
                    if !b(invoke(nat::IS_MODEL_A_PED, &[key])) {
                        answer(false, false, "Not a character model in this game build.");
                        return;
                    }
                    restore_point_before_change(s, me);
                    let _ = invoke(nat::REQUEST_MODEL, &[key, 0]);
                    BUSY.store(true, Relaxed);
                    s.t0 = now;
                    s.st = St::Loading { key, since: now };
                    note_with("asked", || format!("model={key:#x} preloaded={}", b(invoke(nat::HAS_MODEL_LOADED, &[key]))));
                }
            }
        }
        St::Loading { key, since } => {
            // Check timeout FIRST before !in_owner and before player()/snapshot() early returns (P0-1, P2-2).
            if loading_timed_out(since, now) {
                fail(s, key, "No game script could make the character here; try again elsewhere.");
                return;
            }
            let loaded = b(invoke(nat::HAS_MODEL_LOADED, &[key]));
            if !loaded && now.saturating_sub(since) < LOAD_MS {
                let _ = invoke(nat::REQUEST_MODEL, &[key, 0]);
                return;
            }
            if !in_owner {
                return;
            }
            let Some(me) = player() else { return };
            let Some(mut at) = snapshot(me) else { return };
            if s.borrowed {
                at.0 = offset_beside(me, at.0);
                at.2 = (0, 0);
                at.3 = -2;
            }
            match spawn_begin(key, add_half_metre(at.0), at.1) {
                Ok(None) => {}
                Ok(Some(sp)) => {
                    if s.owner == 0 {
                        s.owner = sp.owner;
                        s.owner_thread = cur_thread;
                        s.owner_thread_seen = now;
                        OWNER_PROG.store(s.owner, Relaxed);
                        OWNER_THREAD.store(s.owner_thread, Relaxed);
                    }
                    s.at = at;
                    s.st = St::Spawning { key, sp };
                    note_with("spawning", || format!("loaded={loaded} program={:#x} thread={:#x}", sp.owner, cur_thread));
                }
                Err(e) => fail(s, key, &format!("The game refused to make the character ({e}).")),
            }
        }
        St::Spawning { key, sp } => match spawn_poll(&sp, now) {
            Polled::Wait => {}
            Polled::Done(np) => {
                if let Some(me) = player() {
                    s.pending_combat = Some(capture_combat(me));
                }
                s.st = St::Switch { key, np, borrowed: false, since: now };
            }
            Polled::Failed(e) => {
                // If timed out, track the pinned spawn task so any late-arriving ped is cleaned up (P2-2).
                if e.contains("15 s") {
                    if let Ok(mut q) = ORPHAN_SPAWNS.lock() {
                        if q.len() < 8 {
                            q.push(OrphanSpawn { sp, thread: cur_thread, since: now });
                        }
                    }
                }
                fail(s, key, &format!("The game did not make the character ({e})."));
            }
        },
        St::Switch { key, np, borrowed, since } => {
            // Check timeout BEFORE !in_owner (P0-1).
            if switch_timed_out(since, now) {
                if !borrowed {
                    delete_or_orphan(s, np, cur, cur_thread, now);
                }
                fail(s, key, "The script thread was unavailable for the character switch.");
                return;
            }
            if !in_owner {
                return;
            }
            if key != 0 {
                let _ = invoke(nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[key]);
            }
            if !exists(np) {
                return fail(s, 0, "The new character vanished before the switch.");
            }
            // Kerosene game.cpp:612-616, 710-712: control never moves in the frame the ped was made (or put in place):
            // 300 ms, then the game's ready-to-render and ready-for-switch answers, at most 2 s more.
            let settled = since + crate::target_logic::SWITCH_SETTLE_MS;
            if now < settled {
                return;
            }
            let ready = ready_to_render(np) && ready_for_switch(np);
            if !crate::target_logic::switch_gate(settled, now, ready) {
                return;
            }
            ent_bool(nat::SET_ENTITY_VISIBLE, np, true);
            if !borrowed {
                let _ = invoke(nat::SET_ENTITY_AS_MISSION_ENTITY, &[np.0, np.1, 1, 1]);
            }
            if s.ours == (0, 0) {
                let orig = player().unwrap_or((0, 0));
                s.original = orig;
                let (lead, ch) = lead_of_char_or_model(char_of(orig), model_of(orig));
                s.original_lead = lead;
                s.original_char = ch;
            }
            if s.pending_combat.is_none() {
                if let Some(me) = player().filter(|m| *m != np) {
                    s.pending_combat = Some(capture_combat(me));
                }
            }
            // Clear tasks on current ped if not in a vehicle (run 38 crouched cover fix).
            if let Some(me) = player().filter(|m| *m != np) {
                if !exists(invoke(nat::GET_VEHICLE_PED_IS_USING, &[me.0, me.1, 0]).map_or((0, 0), |r| (r[0], r[1]))) {
                    let _ = invoke(nat::CLEAR_PED_TASKS, &[me.0, me.1, 0]);
                }
            }
            if b(invoke(nat::IS_PED_HUMAN, &handle_args(np))) {
                crate::lead_inventory::lend(np, s.original);
            } else {
                crate::lead_inventory::end();
            }
            take_control(np, !borrowed);
            s.st = St::Await { np, since: now, borrowed };
        }
        St::Await { np, since, borrowed } => {
            // Check timeout BEFORE !in_owner (P0-1).
            if await_timed_out(since, now) {
                if !borrowed {
                    delete_or_orphan(s, np, cur, cur_thread, now);
                }
                if s.ours == (0, 0) {
                    s.original = (0, 0);
                    s.original_lead = None;
                    s.original_char = 0;
                }
                s.pending_combat = None;
                fail(s, 0, "The game did not hand control to the new character.");
                return;
            }
            if !in_owner {
                return;
            }
            if player() != Some(np) {
                return;
            }
            let old = s.ours;
            let was_borrowed = s.borrowed;
            let lead_inventory = crate::lead_inventory::settled(np, s.original);
            if old != (0, 0) {
                if was_borrowed {
                    let_go(s, old);
                } else {
                    delete_or_orphan(s, old, cur, cur_thread, now);
                }
            }
            let orig = s.original;
            hide_orig(s, orig, true, false);
            if was_borrowed {
                teleport_only(np, s.at.0, s.at.1);
            } else {
                place(np, s.at);
            }
            ent_bool(nat::SET_ENTITY_VISIBLE, np, true);
            if let Some(snap) = s.pending_combat.take() {
                apply_combat(s, np, &snap, borrowed, lead_inventory, now);
            } else if !borrowed {
                let max = invoke(nat::GET_ENTITY_MAX_HEALTH, &[np.0, np.1, 0]).map_or(0, |r| r[0] & 0xFFFF_FFFF);
                if max > 0 {
                    let _ = invoke(nat::SET_ENTITY_HEALTH, &[np.0, np.1, max, 0, 0, 0, 0]);
                }
            }
            s.ours = np;
            s.borrowed = borrowed;
            mark(s);
            s.show_until = now + RESHOW_MS;
            s.next_follow = now + FOLLOW_MS;
            s.dead_since = 0;
            s.dead_backoff_until = 0;
            s.phone_acted = false;
            s.switch_btn_was = true;
            s.switch_at = 0;
            s.st = St::Idle;
            BUSY.store(false, Relaxed);
            let np_model = model_of(np);
            if let Some(idx) = lead_index(s.original_lead) {
                if np_model != 0 {
                    s.lead_models[idx] = np_model;
                    s.reapply_wait_leave = None;
                    s.reapply_since = 0;
                }
            }
            crate::eye_colour::on_player_model_changed(np_model);
            crate::addon_host::panels_on_player_model_changed(np_model);
            note_with("timing", || format!("asked_to_done_ms={}", now.saturating_sub(s.t0)));
            answer(
                false,
                true,
                if borrowed {
                    "You are playing as this NPC. Switch back from the Character screen."
                } else {
                    "Changed."
                },
            );
        }
        St::BackPrep { since, kill } => {
            if back_timed_out(since, now) {
                abort_back(s, "The script thread was unavailable to switch back.");
                return;
            }
            if !in_owner {
                return;
            }
            let orig = s.original;
            let ours = s.ours;
            if exists(orig) && player() == Some(orig) {
                finish_back(s, cur, cur_thread, now, kill);
                return;
            }
            if !exists(orig) || b(invoke(nat::IS_ENTITY_DEAD, &handle_args(orig))) {
                match start_perschar_recovery(s, now, kill) {
                    Ok(Some(_)) => {} // s.original updated; continue below
                    Ok(None) => return, // entered St::Recover
                    Err(msg) => {
                        // Never stay permanently wedged if both orig and ours are gone!
                        if !exists(ours) {
                            s.ours = (0, 0);
                            s.original = (0, 0);
                            s.original_lead = None;
                            s.original_char = 0;
                            s.borrowed = false;
                            mark(s);
                        }
                        s.at = ([0; 2], 0, (0, 0), -2);
                        s.st = St::Idle;
                        BUSY.store(false, Relaxed);
                        answer(true, false, msg);
                        return;
                    }
                }
            }
            let orig = s.original;
            if exists(ours) {
                s.back_hp = invoke(nat::GET_ENTITY_HEALTH, &handle_args(ours)).map_or(0, |r| r[0] as u32 as i32);
                s.back_max_hp = invoke(nat::GET_ENTITY_MAX_HEALTH, &[ours.0, ours.1, 0]).map_or(0, |r| r[0] as u32 as i32);
            }
            let mut at = snapshot(ours).or_else(|| player().and_then(snapshot)).unwrap_or(s.at);
            if s.borrowed {
                // 1.5 m offset from borrowed NPC to prevent capsule overlap; never pull orig into NPC's vehicle seat.
                let anchor = if exists(ours) { ours } else { player().unwrap_or(ours) };
                at.0 = offset_beside(anchor, at.0);
                at.2 = (0, 0);
                at.3 = -2;
            }
            let into_veh = !s.borrowed && at.3 >= -1 && exists(at.2);
            // Unhide and clear tasks; keep collision off if we are about to seat into a vehicle after deleting `ours`.
            hide_orig(s, orig, false, !into_veh);
            // Teleport ONLY in BackPrep — CHANGE_PLAYER_PED runs 300 ms later in BackWait (P0-6).
            teleport_only(orig, at.0, at.1);
            s.at = at;
            s.st = St::BackWait { since, ready_at: now + BACK_PREP_WAIT_MS, kill };
        }
        St::BackWait { since, ready_at, kill } => {
            if back_timed_out(since, now) {
                abort_back(s, "The game did not hand control back.");
                return;
            }
            if !back_prep_ready(ready_at, now) {
                return;
            }
            if !in_owner {
                return;
            }
            let orig = s.original;
            if !exists(orig) {
                s.st = St::BackPrep { since, kill };
                return;
            }
            if player() == Some(orig) {
                finish_back(s, cur, cur_thread, now, kill);
                return;
            }
            // Kerosene game.cpp:710-712: after the 300 ms the game's ready-for-switch answer is polled, at most 2 s.
            if !crate::target_logic::switch_gate(ready_at, now, ready_for_switch(orig)) {
                return;
            }
            // fresh = !s.borrowed (P0-6: FALSE when returning from a borrowed NPC, TRUE from created ped)
            take_control(orig, !s.borrowed);
            s.st = St::BackAwait { since: now, kill };
        }
        St::BackAwait { since, kill } => {
            if now.saturating_sub(since) > CONTROL_MS + 500 {
                abort_back(s, "The game did not hand control back.");
                return;
            }
            if !in_owner {
                return;
            }
            let orig = s.original;
            if player() == Some(orig) {
                finish_back(s, cur, cur_thread, now, kill);
                return;
            }
            if !exists(orig) {
                s.st = St::BackPrep { since: now, kill };
            }
        }
        St::Recover { since, pc, char_hash, stage, stage_since, kill } => {
            if !in_owner {
                if now.saturating_sub(since) > RECOVER_SPAWN_MS * 2 + RECOVER_DESPAWN_MS {
                    abort_back(s, "Could not recover your story character (script thread unavailable).");
                }
                return;
            }
            if let Some(p) = perschar_ped_if_alive(pc, s.ours) {
                s.original = p;
                s.original_char = char_hash;
                note_with("perschar_recovered", || format!("char={char_hash:#x} ped={:#x}:{:#x} stage={stage:?}", p.0, p.1));
                s.st = St::BackPrep { since: now, kill };
                return;
            }
            match stage {
                RecoverStage::ReviveWait => {
                    if now.saturating_sub(stage_since) >= RECOVER_REVIVE_MS {
                        let _ = invoke(nat::FORCE_SPAWN_PERSCHAR, &[pc.0, pc.1]);
                        s.st = St::Recover { since, pc, char_hash, stage: RecoverStage::SpawnWait, stage_since: now, kill };
                    }
                }
                RecoverStage::SpawnWait => {
                    if now.saturating_sub(stage_since) >= RECOVER_SPAWN_MS {
                        let _ = invoke(nat::FORCE_DESPAWN_PERSCHAR, &[pc.0, pc.1]);
                        s.st = St::Recover { since, pc, char_hash, stage: RecoverStage::DespawnWait, stage_since: now, kill };
                    }
                }
                RecoverStage::DespawnWait => {
                    let cur_p = invoke(nat::GET_PERSCHAR_PED_INDEX, &[pc.0, pc.1]).map_or((0, 0), |r| (r[0], r[1]));
                    if !exists(cur_p) || now.saturating_sub(stage_since) >= RECOVER_DESPAWN_MS {
                        let _ = invoke(nat::FORCE_SPAWN_PERSCHAR, &[pc.0, pc.1]);
                        s.st = St::Recover { since, pc, char_hash, stage: RecoverStage::RespawnWait, stage_since: now, kill };
                    }
                }
                RecoverStage::RespawnWait => {
                    if now.saturating_sub(stage_since) >= RECOVER_SPAWN_MS {
                        if !exists(s.ours) {
                            s.ours = (0, 0);
                            s.original = (0, 0);
                            s.original_lead = None;
                            s.original_char = 0;
                            s.borrowed = false;
                            mark(s);
                        }
                        s.at = ([0; 2], 0, (0, 0), -2);
                        s.st = St::Idle;
                        BUSY.store(false, Relaxed);
                        answer(true, false, "The game would not bring your story character back right now.");
                    }
                }
            }
        }
    }
}

fn abort_back(s: &mut Swap, msg: &str) {
    let orig = s.original;
    if exists(orig) && player() != Some(orig) {
        hide_orig(s, orig, true, false);
    }
    s.cut_park = false;
    s.phone_park = false;
    s.switch_at = 0;
    s.at = ([0; 2], 0, (0, 0), -2);
    s.st = St::Idle;
    BUSY.store(false, Relaxed);
    answer(true, false, msg);
}

fn fail(s: &mut Swap, key: u64, msg: &str) {
    if key != 0 {
        let _ = invoke(nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[key]);
        for m in &mut s.lead_models {
            if *m == key {
                *m = 0;
            }
        }
    }
    s.reapply_since = 0;
    s.st = St::Idle;
    BUSY.store(false, Relaxed);
    answer(false, false, msg);
}

fn lead_index(g: Option<cac_core::Gender>) -> Option<usize> {
    match g {
        Some(cac_core::Gender::Female) => Some(0),
        Some(cac_core::Gender::Male) => Some(1),
        _ => None,
    }
}

/// Pure state step for re-applying a per-lead remembered EntitySwap model after returning to that protagonist.
/// Returns `Some(key)` once `cur_lead` has a remembered model, has left any `wait_leave` lead, is not blocked,
/// and has settled for `LEAD_REAPPLY_SETTLE_MS`.
const LEAD_REAPPLY_SETTLE_MS: u64 = 1_500;

pub(crate) fn lead_reapply_step(
    lead_models: &[u64; 2],
    wait_leave: &mut Option<usize>,
    since: &mut u64,
    cur_lead: Option<usize>,
    blocked: bool,
    now: u64,
) -> Option<u64> {
    let Some(idx) = cur_lead else {
        *since = 0;
        return None;
    };
    if *wait_leave == Some(idx) {
        *since = 0;
        return None;
    }
    if wait_leave.is_some() {
        *wait_leave = None;
    }
    let key = lead_models[idx];
    if key == 0 || blocked {
        *since = 0;
        return None;
    }
    if *since == 0 {
        *since = now.max(1);
        return None;
    }
    if now.saturating_sub(*since) >= LEAD_REAPPLY_SETTLE_MS {
        *since = 0;
        return Some(key);
    }
    None
}

/// When idle as a story protagonist whose remembered civilian/EntitySwap model is set, re-applies that model
/// once the protagonist switch settles.
fn resume_lead_model(s: &mut Swap, now: u64) {
    let Some(me) = player() else {
        s.reapply_since = 0;
        return;
    };
    let cur_lead = lead_index(lead_of_char_or_model(char_of(me), model_of(me)).0);
    if let Some(idx) = cur_lead {
        // If Protagonist Swap is active for this lead in the meantime, pswap wins.
        if crate::PROTAG_SWAP_LOADED.load(Relaxed)
            && !crate::pswap::settings::restore()
            && crate::pswap::settings::character(idx).key != 0
        {
            s.lead_models[idx] = 0;
            s.reapply_since = 0;
            return;
        }
    }
    let blocked = crate::preview_copy::WANT.load(Relaxed) || swap_blocked(me, true).is_some();
    let Some(key) = lead_reapply_step(&s.lead_models, &mut s.reapply_wait_leave, &mut s.reapply_since, cur_lead, blocked, now) else {
        return;
    };
    if model_of(me) == key {
        return;
    }
    if !b(invoke(nat::IS_MODEL_A_PED, &[key])) {
        if let Some(idx) = cur_lead {
            s.lead_models[idx] = 0;
        }
        return;
    }
    let _ = invoke(nat::REQUEST_MODEL, &[key, 0]);
    BUSY.store(true, Relaxed);
    s.t0 = now;
    s.st = St::Loading { key, since: now };
    note_with("reapply_lead", || format!("lead={cur_lead:?} model={key:#x}"));
}

/// While another ped is played: re-show it for 2 s, keep the story character hidden 25 m below, auto-revert on
/// cutscene/fade/arrest/character-switch/phone/death, and release cleanly if the game took control back.
fn follow(s: &mut Swap, cur: Option<usize>, cur_thread: usize, now: u64) {
    if s.ours == (0, 0) {
        return;
    }
    let me = player();
    if me == Some(s.original) {
        let orig = s.original;
        let ours = s.ours;
        let restored_lead = s.original_lead;
        hide_orig(s, orig, false, true);
        if s.borrowed {
            let_go(s, ours);
        } else {
            delete_or_orphan(s, ours, cur, cur_thread, now);
        }
        s.ours = (0, 0);
        s.original = (0, 0);
        s.original_lead = None;
        s.original_char = 0;
        s.orig_can_damage = None;
        s.borrowed = false;
        mark(s);
        notify_after_switch_back(restored_lead, orig);
        note("released", "the game gave control back to the story character");
        return;
    }
    let Some(me) = me else { return };
    if me != s.ours {
        // External ped replacement (save-load, mission, another mod): unhide orig, release/delete ours, never wedge!
        let orig = s.original;
        let ours = s.ours;
        if exists(orig) {
            hide_orig(s, orig, false, true);
        }
        if s.borrowed {
            let_go(s, ours);
        } else {
            delete_or_orphan(s, ours, cur, cur_thread, now);
        }
        s.ours = (0, 0);
        s.original = (0, 0);
        s.original_lead = None;
        s.original_char = 0;
        s.orig_can_damage = None;
        s.borrowed = false;
        s.phone_acted = false;
        s.dead_since = 0;
        s.dead_backoff_until = 0;
        mark(s);
        let me_model = model_of(me);
        crate::eye_colour::on_player_model_changed(me_model);
        crate::addon_host::panels_on_player_model_changed(me_model);
        note("released", "control moved to another ped externally; cleared swap state");
        return;
    }
    if now < s.show_until && !b(invoke(nat::IS_ENTITY_VISIBLE, &handle_args(me))) {
        ent_bool(nat::SET_ENTITY_VISIBLE, me, true);
    }
    if s.brawl != 0 && now >= s.show_until {
        let want = std::mem::take(&mut s.brawl);
        let has = invoke(nat::GET_PED_BRAWLING_STYLE, &handle_args(me)).map_or(0, |r| r[0] as u32);
        if has != want {
            let _ = invoke(nat::SET_PED_BRAWLING_STYLE, &[me.0, me.1, u64::from(want)]);
            let now_has = invoke(nat::GET_PED_BRAWLING_STYLE, &handle_args(me)).map_or(0, |r| r[0] as u32);
            note("brawl_again", &format!("the title had put {has:#x} back, the lead's {want:#x} set again (now {now_has:#x})"));
        }
    }
    // Live safety auto-reverts (cutscene, fade-out, arrest, character-switch button edge)
    if b(invoke(nat::IS_CUTSCENE_PLAYING, &[])) {
        // the cutscene needs the story character; the person played is kept and played again after it (owner 12-16)
        s.cut_park = true;
        s.phone_park = false;
        begin_back(s, now, false);
        note("auto_revert", "cutscene started");
        return;
    }
    if b(invoke(nat::IS_SCREEN_FADING_OUT, &[])) {
        // a mission's fade usually leads into a cutscene: the person played is kept for after it as well
        s.cut_park = true;
        s.phone_park = false;
        begin_back(s, now, false);
        note("auto_revert", "screen fading out");
        return;
    }
    let idx = invoke(nat::GET_PLAYER_INDEX, &[]).map_or(0, |r| r[0] & 0xFFFF_FFFF);
    if b(invoke(nat::IS_PLAYER_BEING_ARRESTED, &[idx, 1])) {
        begin_back(s, now, false);
        note("auto_revert", "player being arrested");
        return;
    }
    let switch_pressed = SWITCH_INPUTS.iter().any(|&act| b(invoke(nat::IS_CONTROL_PRESSED, &[0, u64::from(act)])));
    // the menu's open combo (LB+Down) presses the switch input too (owner 12-16: reopening Wear gave back the own
    // character): a press counts only if the menu stays shut for SWITCH_CONFIRM_MS after it
    let menu = crate::preview_copy::WANT.load(Relaxed);
    if switch_press_counts(&mut s.switch_btn_was, switch_pressed, menu) {
        s.switch_at = now.max(1);
    }
    if s.switch_at != 0 && menu {
        s.switch_at = 0;
    } else if s.switch_at != 0 && now.saturating_sub(s.switch_at) >= SWITCH_CONFIRM_MS {
        s.switch_at = 0;
        s.reapply_wait_leave = lead_index(s.original_lead);
        s.reapply_since = 0;
        begin_back(s, now, false);
        note("auto_revert", "character switch input pressed");
        return;
    }
    // Kerosene #41 phone-contacts crash guard with rising-edge latch (P1-4): park the swapped ped while the phone is
    // up and resume automatically once the phone lowers (same parked path as cutscenes/fades).
    let phone_up = b(invoke(nat::IS_RUNNING_MOBILE_PHONE, &[me.0, me.1, 0]));
    if phone_guard_step(&mut s.phone_acted, phone_up) {
        s.cut_park = true;
        s.phone_park = true;
        begin_back(s, now, false);
        note("phone_guard", "parking swapped character while phone is up (Kerosene #41 crash guard)");
        return;
    }
    // Death guard with backoff latch (P1-4)
    let dead = b(invoke(nat::IS_ENTITY_DEAD, &handle_args(me))) || b(invoke(nat::IS_PED_DEAD_OR_DYING, &[me.0, me.1, 1]));
    if death_guard_step(&mut s.dead_since, &mut s.dead_backoff_until, dead, now) {
        begin_back(s, now, true);
        note("dead", "switching back so the death flow does not lock");
        return;
    }
    if now >= s.next_follow && exists(s.original) {
        s.next_follow = now + FOLLOW_MS;
        if let Some(p) = invoke(nat::GET_ENTITY_COORDS, &[me.0, me.1, 0]) {
            let z = f32::from_bits(p[1] as u32) - 25.0;
            let cell = (p[1] & !0xFFFF_FFFF) | u64::from(z.to_bits());
            let o = s.original;
            let _ = invoke(nat::SET_ENTITY_COORDS_NO_OFFSET, &[o.0, o.1, p[0], cell, 1, 1, 0, MINUS_ONE]);
        }
        if b(invoke(nat::IS_ENTITY_VISIBLE, &handle_args(s.original))) {
            let orig = s.original;
            hide_orig(s, orig, true, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_swap_lets_another_script_wear_the_person_tried_on() {
        let mut s = Swap::empty();
        (s.owner, s.owner_thread) = (0x10, 0x20);
        s.ours = (1, 2);
        assert!(!release_idle_owner(&mut s) && s.owner == 0x10, "the played person stays with its script");
        s.ours = (0, 0);
        s.parked = (1, 2);
        assert!(!release_idle_owner(&mut s) && s.owner == 0x10, "a parked one too");
        s.parked = (0, 0);
        assert!(release_idle_owner(&mut s));
        assert!(in_owner_thread(&s, Some(0x30), 0x40, 0), "any script may take it now");
    }

    #[test]
    fn phone_guard_fires_once_per_open_and_resets_on_close() {
        let mut acted = false;
        assert!(!phone_guard_step(&mut acted, false));
        assert!(phone_guard_step(&mut acted, true), "first tick phone is up triggers");
        assert!(!phone_guard_step(&mut acted, true), "staying up does not infinite-loop");
        assert!(!phone_guard_step(&mut acted, true));
        assert!(!phone_guard_step(&mut acted, false), "lowering phone resets latch");
        assert!(phone_guard_step(&mut acted, true), "next open triggers again");
        assert_eq!(park_settle_ms(true), PHONE_SETTLE_MS);
        assert_eq!(park_settle_ms(false), CUTSCENE_SETTLE_MS);
        assert!(PHONE_SETTLE_MS < CUTSCENE_SETTLE_MS);
    }

    #[test]
    fn death_guard_waits_dead_ms_then_backs_off() {
        let (mut since, mut backoff) = (0, 0);
        assert!(!death_guard_step(&mut since, &mut backoff, true, 1_000));
        assert_eq!(since, 1_000);
        assert!(!death_guard_step(&mut since, &mut backoff, true, 3_500));
        assert!(death_guard_step(&mut since, &mut backoff, true, 3_501), "triggers after DEAD_MS");
        assert_eq!(since, 0);
        assert_eq!(backoff, 3_501 + DEAD_BACKOFF_MS);
        // Does not re-trigger during backoff window even if still dead
        assert!(!death_guard_step(&mut since, &mut backoff, true, 4_000));
        assert!(!death_guard_step(&mut since, &mut backoff, true, 13_500));
        // After backoff expires, starts counting again
        assert!(!death_guard_step(&mut since, &mut backoff, true, 13_501));
        assert_eq!(since, 13_501);
        // Coming back alive clears both
        assert!(!death_guard_step(&mut since, &mut backoff, false, 14_000));
        assert_eq!((since, backoff), (0, 0));
    }

    #[test]
    fn switch_edge_triggers_only_on_rising_edge() {
        let mut was = true; // initial value prevents immediate trigger if held
        assert!(!switch_edge_step(&mut was, true));
        assert!(!switch_edge_step(&mut was, false));
        assert!(switch_edge_step(&mut was, true));
        assert!(!switch_edge_step(&mut was, true));
    }

    #[test]
    fn switch_held_through_menu_close_needs_a_new_press() {
        let mut was = false;
        assert!(!switch_press_counts(&mut was, false, true)); // menu open, controls off
        assert!(!switch_press_counts(&mut was, true, false)); // closed, the close combo still down
        assert!(!switch_press_counts(&mut was, false, false)); // let go
        assert!(switch_press_counts(&mut was, true, false)); // a real press
        let mut was = false;
        assert!(!switch_press_counts(&mut was, true, true)); // pressed in the menu: never counts
    }

    #[test]
    fn kept_story_character_round_trips_and_is_trusted_only_in_the_same_run() {
        let o = SavedOriginal { session: "00AB-123".into(), model: 0x1234_5678_9abc_def0, h: (0xdead_beef, 0x2), borrowed: true };
        assert_eq!(decode_original(&encode_original(&o)), Some(o.clone()));
        assert_eq!(decode_original(""), None);
        assert_eq!(decode_original("session=x\nmodel=zz\nhandle=1:2\n"), None);
        assert_eq!(decode_original("session=x\nmodel=1\nhandle=0:0\n"), None);
        let me = Some((9, 9));
        assert!(original_usable(&o, "00AB-123", true, o.model, me));
        assert!(!original_usable(&o, "00AB-124", true, o.model, me)); // another run of the game
        assert!(!original_usable(&o, "", true, o.model, me)); // session unknown
        assert!(!original_usable(&o, "00AB-123", false, 0, me)); // gone
        assert!(!original_usable(&o, "00AB-123", true, o.model + 1, me)); // the handle names another ped now
        assert!(!original_usable(&o, "00AB-123", true, o.model, Some(o.h))); // it is the played ped: nothing swapped
    }

    #[test]
    fn hp_ratio_scales_and_clamps() {
        assert_eq!(hp_ratio_restore(50, 100, 200), Some(100));
        assert_eq!(hp_ratio_restore(1, 1000, 100), Some(1));
        assert_eq!(hp_ratio_restore(250, 100, 170), Some(170));
        assert_eq!(hp_ratio_restore(0, 100, 170), None);
        assert_eq!(hp_ratio_restore(50, 0, 170), None);
    }

    #[test]
    fn staged_back_wait_and_timeouts_enforce_300ms_gap_and_bounds() {
        assert_eq!(BACK_PREP_WAIT_MS, 300);
        assert!(BACK_PREP_WAIT_MS + crate::target_logic::READY_CAP_MS < BACK_TIMEOUT_MS);
        assert!(crate::target_logic::SWITCH_SETTLE_MS + crate::target_logic::READY_CAP_MS < SWITCH_TIMEOUT_MS);
        assert!(!back_prep_ready(1_300, 1_000));
        assert!(!back_prep_ready(1_300, 1_299));
        assert!(back_prep_ready(1_300, 1_300));

        assert!(!loading_timed_out(1_000, 1_000 + LOAD_MS + NO_SCRIPT_MS - 1));
        assert!(loading_timed_out(1_000, 1_000 + LOAD_MS + NO_SCRIPT_MS));

        assert!(!switch_timed_out(1_000, 1_000 + SWITCH_TIMEOUT_MS));
        assert!(switch_timed_out(1_000, 1_000 + SWITCH_TIMEOUT_MS + 1));

        assert!(!await_timed_out(1_000, 1_000 + CONTROL_MS));
        assert!(await_timed_out(1_000, 1_000 + CONTROL_MS + 1));

        assert!(!back_timed_out(1_000, 1_000 + BACK_TIMEOUT_MS));
        assert!(back_timed_out(1_000, 1_000 + BACK_TIMEOUT_MS + 1));
    }

    #[test]
    fn lead_reapply_waits_for_switch_away_and_settle() {
        let models = [0, 0xCAFE_BABE];
        let mut wait_leave = Some(1);
        let mut since = 0;
        // Still on Jason (1) right after auto-revert: must NOT re-apply yet
        assert_eq!(lead_reapply_step(&models, &mut wait_leave, &mut since, Some(1), false, 1_000), None);
        assert_eq!(wait_leave, Some(1));
        assert_eq!(since, 0);
        // Switched to Lucia (0): clears wait_leave; Lucia has no remembered model
        assert_eq!(lead_reapply_step(&models, &mut wait_leave, &mut since, Some(0), false, 2_000), None);
        assert_eq!(wait_leave, None);
        // Switched back to Jason (1) while still blocked: resets settle
        assert_eq!(lead_reapply_step(&models, &mut wait_leave, &mut since, Some(1), true, 3_000), None);
        assert_eq!(since, 0);
        // Unblocked: starts settle timer
        assert_eq!(lead_reapply_step(&models, &mut wait_leave, &mut since, Some(1), false, 4_000), None);
        assert_eq!(since, 4_000);
        assert_eq!(lead_reapply_step(&models, &mut wait_leave, &mut since, Some(1), false, 4_000 + LEAD_REAPPLY_SETTLE_MS - 1), None);
        // Settle elapsed: triggers re-apply
        assert_eq!(lead_reapply_step(&models, &mut wait_leave, &mut since, Some(1), false, 4_000 + LEAD_REAPPLY_SETTLE_MS), Some(0xCAFE_BABE));
        assert_eq!(since, 0);
    }
}
