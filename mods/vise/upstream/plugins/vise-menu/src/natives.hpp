#pragma once

#include <vise.hpp>
#include <vise_game.hpp>

#include <algorithm>
#include <array>
#include <atomic>
#include <cctype>
#include <cstdint>
#include <cstring>
#include <string_view>
#include <thread>
#include <type_traits>

namespace vise_menu::natives {

// Verified VI Xbox Series 1.0.2.1 native hashes (cross-checked against
// game_scarlett_master.exe handlers.tsv + ragetools/vi-natives).
namespace hash {

// Player
inline constexpr uint64_t PLAYER_PED_ID                      = 0x6471F11FF69D8A77ULL; // () -> Ped (0 -> 2)
inline constexpr uint64_t GET_PLAYER_PED                     = 0x2DFE46C8D8A0DAA1ULL; // (i32) -> Ped (1 -> 2)
inline constexpr uint64_t PLAYER_ID                          = 0xBE0F39BFDF49C015ULL; // () -> i32 (0 -> 1)
inline constexpr uint64_t SET_MAX_WANTED_LEVEL               = 0x11DC91E6D75B42D3ULL; // (i32) -> void (1 -> 0, clamped <= 6)
inline constexpr uint64_t GET_MAX_WANTED_LEVEL               = 0x1D4867B52FB3052EULL; // () -> i32 (0 -> 1, 0..6)
inline constexpr uint64_t CLEAR_PLAYER_WANTED_LEVEL          = 0x6D738559B1B46693ULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t GET_PLAYER_WANTED_LEVEL            = 0xF6740262543ACD06ULL; // (Ped) -> i32 (2 -> 1, 0..6)
inline constexpr uint64_t SET_PLAYER_WANTED_LEVEL            = 0x88C97E5E37D82C5FULL; // (Ped, i32) -> void (3 -> 0, immediate, 0..6)
inline constexpr uint64_t SET_POLICE_IGNORE_PLAYER           = 0x3CDC5451252F7504ULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t SET_EVERYONE_IGNORE_PLAYER         = 0x76DA47ADCB9CF589ULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t IS_PLAYER_FREE_AIMING              = 0xB41E31626C906982ULL; // (i32 player) -> bool
// (i32 playerIdx, b) -> void (2 -> 0). NOT damage immunity.
// Impl 0x045109E0 writes CPedPlayerControlComponent (CPedECS_C33+0x1078) byte +0x14C,
// the action-mode latch beside SET_PED_USING_ACTION_MODE's duration dword at +0x148.
// A true write forces the combat/action idle (#336). Real invincibility is SET_ENTITY_INVINCIBLE.
inline constexpr uint64_t SET_PLAYER_INVINCIBLE              = 0x7FB384F8DD8F14DFULL;
inline constexpr uint64_t SET_WANTED_ACTION_IGNORED_FOR_PED  = 0xC6E004E4798B2EC7ULL; // (Ped, b) -> void (3 -> 0)
// Criminal record & heat (LAW::, 1.0.2.1). Layouts from docs/re-shards rage.tools sweep;
// only _GET_NUM_LAW_PURSUERS and _SUPPRESS_WITNESS_REPORTS_FOR_PED match an SDK vise::game::Law wrapper.
inline constexpr uint64_t CLEAR_CRIME_RECORD_FOR_PED         = 0xDE5E897C76041647ULL; // (Ped, b) -> void (3 -> 0, unconfirmed)
inline constexpr uint64_t ABSOLVE_PED_CRIMES                 = 0x86C2F731EA528E4DULL; // (Ped, i32, h) -> void (5 -> 0, unconfirmed)
inline constexpr uint64_t ABSOLVE_PED_FROM_WITNESSES         = 0x18C604751D80CE34ULL; // (Ped, i32, b) -> void (4 -> 0, unconfirmed)
inline constexpr uint64_t ABSOLVE_PED_RECOGNITION            = 0x765EEACC6CBCDD50ULL; // (Ped, u32, h) -> void (5 -> 0, unconfirmed)
inline constexpr uint64_t SET_PED_TIMED_LAW_EXEMPTION        = 0x2353393EF86BDFC2ULL; // (Ped, u32, f32 sec) -> void (4 -> 0, unconfirmed)
inline constexpr uint64_t REVOKE_PED_TIMED_LAW_EXEMPTION     = 0xA3DD97FFE6B3D281ULL; // (Ped, u32) -> void (3 -> 0, unconfirmed)
inline constexpr uint64_t GET_NUM_LAW_PURSUERS               = 0x6CD3654A4EA32D06ULL; // (Ped) -> u32 (2 -> 1, CPed +0x5DD9 u8)
inline constexpr uint64_t SUPPRESS_WITNESS_REPORTS_FOR_PED   = 0x69669A8B7D0EE1EDULL; // (Ped, b) -> void (3 -> 0, vise::game::Law)
inline constexpr uint64_t SET_EXPLOSIVE_AMMO_CHEAT           = 0xFC2FB742A0E6A6F3ULL; // (i32, b) -> void (2 -> 0, persistent bit 0)
inline constexpr uint64_t SET_FORCE_PLAYER_CHEAT_FLAG        = 0x080FFE81EDA3499EULL; // (i32, b) -> void (2 -> 0, persistent bit 1 Fire Ammo)
inline constexpr uint64_t GET_PLAYERS_LAST_VEHICLE           = 0xF4F4E615D069188DULL; // () -> Vehicle (0 -> 2)
// Binary-verified 1.0.2.1 Protagonist Switcher (Path A safe sync) & PersChar
inline constexpr uint64_t GET_PLAYER_CHARACTER_HASH          = 0x6BB683FC651CCE47ULL; // (i32) -> u32 (1 -> 1)
inline constexpr uint64_t GET_PARTNER_PLAYER_CHARACTER_HASH  = 0xD619914E19AA62DDULL; // () -> u32 (0 -> 1)
inline constexpr uint64_t GET_PARTNER_PED                    = 0xDA47D31E9BE29968ULL; // () -> Ped (0 -> 2)
inline constexpr uint64_t CHANGE_PLAYER_TO_PED               = 0x0AB768C90340657CULL; // (i32, Ped, b, b, b) -> b (6 -> 1)
inline constexpr uint64_t GET_PLAYER_CHARACTER_SWAP_ACTIVE   = 0xDDDB538E4C474272ULL; // () -> b (0 -> 1)
inline constexpr uint64_t IS_PROTAGONIST_PED_READY_FOR_SWITCH = 0x317FC19343F91A7BULL; // (Ped) -> b (2 -> 1)
// Jason & Lucia relationship (layouts from docs/re-shards/sweep-ped-entity-player-1.0.2.1.md; unconfirmed in game)
inline constexpr uint64_t GET_RELATIONSHIP_VALUE             = 0x90E741FD01D39097ULL; // () -> f32 (0 -> 1)
inline constexpr uint64_t GET_RELATIONSHIP_TIER              = 0x1042FF45EADB37E1ULL; // () -> u32 (0 -> 1)
inline constexpr uint64_t SET_RELATIONSHIP_VALUE             = 0xE511D254B392363DULL; // (i32, u32) -> void (2 -> 0)
inline constexpr uint64_t SET_RELATIONSHIP_VALUE_LOWER_BOUND = 0x2A5FB5EBF1CD7145ULL; // (i32) -> void (1 -> 0)
inline constexpr uint64_t SET_RELATIONSHIP_VALUE_UPPER_BOUND = 0xB73A05ABFF4ED420ULL; // (i32) -> void (1 -> 0)
inline constexpr uint64_t CLEAR_RELATIONSHIP_VALUE_LOWER_BOUND = 0x415CCE4D7FD22084ULL; // () -> void (0 -> 0)
inline constexpr uint64_t CLEAR_RELATIONSHIP_VALUE_UPPER_BOUND = 0x1801667A89FC9FD1ULL; // () -> void (0 -> 0)
inline constexpr uint64_t LOCK_PROTAGONIST_RELATIONSHIP_LEVEL = 0x792FBBF0DA35D0F9ULL; // () -> void (0 -> 0, no unlock native)
inline constexpr uint64_t IS_PROTAGONIST_RELATIONSHIP_LEVEL_LOCKED = 0x7FDE211BF54D8DD8ULL; // () -> b (0 -> 1)
inline constexpr uint64_t QUERY_PERSCHAR_INDEX_FROM_HASH       = 0xCFF4391AEED220A9ULL; // (u32) -> PersChar (1 -> 2)
inline constexpr uint64_t PERSCHAR_GET_INDEX_FROM_PED          = 0xC2AFEF69CD5E1C47ULL; // (Ped) -> PersChar (2 -> 2)
inline constexpr uint64_t GET_PERSCHAR_PED_INDEX               = 0x9351E011CE38F58EULL; // (PersChar) -> Ped (2 -> 2)
inline constexpr uint64_t IS_PERSISTENT_CHARACTER_ENTITY_READY = 0xCD0642905E055F22ULL; // (u32) -> b (1 -> 1)
inline constexpr uint64_t PERSCHAR_GET_INFO_HASH               = 0xE14D40F7F7B2B95DULL; // (PersChar) -> u32 (2 -> 1)
inline constexpr uint64_t PERSCHAR_GET_CHARACTER_HASH          = PERSCHAR_GET_INFO_HASH; // alias: takes PersChar, NOT Ped!
inline constexpr uint64_t PERSCHAR_CREATE_PERSISTENT_CHARACTER = 0x9A7C26AEB0891C98ULL; // (u32) -> PersChar (1 -> 2)
inline constexpr uint64_t PERSCHAR_IS_PERSISTENT_CHAR_VALID    = 0x6ECCAA0C7FF20C03ULL; // (PersChar) -> b (2 -> 1)
inline constexpr uint64_t PERSCHAR_FORCE_DESPAWN               = 0x093C2D7884DFB077ULL; // (PersChar) -> void (2 -> 0)
inline constexpr uint64_t PERSCHAR_FORCE_SPAWN                 = 0x88668B8DF3523C56ULL; // (PersChar) -> Entity (2 -> 2)
inline constexpr uint64_t PERSCHAR_GET_OUTFIT                  = 0x8213FCAC2369AA2BULL; // (u32 charHash) -> u32 (1 -> 1)
inline constexpr uint64_t PERSCHAR_SET_OUTFIT                  = 0x12E2F421D207632DULL; // (u32 charHash, u32 outfitHash) -> void (2 -> 0)
inline constexpr uint64_t IS_PED_READY_TO_RENDER               = 0x273014C35F437051ULL; // (Ped) -> b (2 -> 1)
// Story Criminal Profile (temperament), keyed by joaat("jason") / joaat("lucia") (docs/re-shards/sweep-ped-entity-player-1.0.2.1.md)
inline constexpr uint64_t GET_STORY_CHAR_TEMPERAMENT_VALUE     = 0xDBC5FD94E329B1B7ULL; // (i32 key) -> f32 (1 -> 1, -100..+10)
inline constexpr uint64_t GET_STORY_CHAR_TEMPERAMENT_LEVEL     = 0x6FD083FFCF8D1155ULL; // (u32 key) -> i32 (1 -> 1, 7/5/4/2 tier)
inline constexpr uint64_t GET_STORY_CHAR_TEMPERAMENT_CONDITION = 0x8E7E5529D775CC9FULL; // (u32 key) -> i32 (1 -> 1, 3 = Irredeemable)
inline constexpr uint64_t SET_STORY_CHAR_TEMPERAMENT_CONDITION = 0xB99BA0E3611EFFBBULL; // (i32 key, i32 condition) -> void (2 -> 0)
inline constexpr uint64_t SET_STORY_CHAR_TEMPERAMENT_VALUE     = 0x4FA3A918D3A62600ULL; // (u32 key, f32) -> void (2 -> 0)
inline constexpr uint64_t ADD_STORY_CHAR_TEMPERAMENT_DELTA     = 0x4049F64BD9922282ULL; // (i32 key, i32 amount, f32 extra) -> void (3 -> 0, docs/ragetools-diff-report.md)

// Entity
inline constexpr uint64_t DOES_ENTITY_EXIST                  = 0xD1F0E9882BD42914ULL; // (Entity) -> b (2 -> 1)
// Handler 0x03C07510 copies the 16-byte guid and calls 0x00437490.
// 0x00437501 is `jmp r8` where r8 = [[resolved+0]+8]. A guid that resolves
// before the script object is built loads r8 = 0xFFFFFFFFFFFFFFFF and faults.
inline constexpr uint64_t DELETE_ENTITY                      = 0x42E65B68B32C7387ULL; // (AlignedHandle*) -> void (1 -> 0, zeroes 16B!)
inline constexpr uint64_t DELETE_ENTITY_DEFERRED             = 0x18DF83E9A16B15F6ULL; // (Entity) -> void (2 -> 0)
inline constexpr uint64_t IS_ENTITY_A_PED                    = 0xD225B15A307E896EULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t IS_ENTITY_A_VEHICLE                = 0xA03313B33C26950BULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t IS_ENTITY_DEAD                     = 0x18AFB44582A4E077ULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t GET_ENTITY_POPULATION_TYPE         = 0x492847A4521D779DULL; // (Entity) -> u32 (2 -> 1, 7 = story mission)
inline constexpr uint64_t SET_ENTITY_AS_MISSION_ENTITY       = 0xF7D1A79123E63D77ULL; // (Entity, b, b) -> void (4 -> 0)
inline constexpr uint64_t GET_ENTITY_COORDS                  = 0x6C660BB25792A0F9ULL; // (Entity, b) -> Vec3 (3 -> 2)
inline constexpr uint64_t SET_ENTITY_COORDS_NO_OFFSET        = 0x53E25C7ADC65CCAEULL; // (Entity, Vec3, b, b, b, f32) -> void (8 -> 0)
inline constexpr uint64_t SET_ENTITY_COORDS_HEADING_NO_OFF   = 0xA3DF0FC3F6E71CA9ULL; // (Entity, Vec3, f32, b, b, f32) -> void (8 -> 0)
inline constexpr uint64_t GET_ENTITY_HEADING                 = 0x91D0AAF83DCF226AULL; // (Entity) -> f32 (2 -> 1)
inline constexpr uint64_t SET_ENTITY_HEADING                 = 0xBA3B9AE430D463F9ULL; // (Entity, f32) -> void (3 -> 0)
inline constexpr uint64_t GET_ENTITY_ROTATION                = 0x3CD34B701F635079ULL; // (Entity, i32) -> Vec3 (3 -> 2)
inline constexpr uint64_t SET_ENTITY_ROTATION                = 0x0121BBE16337CEB2ULL; // (Entity, Vec3, i32, b) -> void (6 -> 0)
inline constexpr uint64_t SET_ENTITY_INVINCIBLE              = 0x3BD903475A3C78C9ULL; // (Entity, b) -> void (3 -> 0)
inline constexpr uint64_t GET_ENTITY_CAN_BE_DAMAGED          = 0x0D0FFA028A20618CULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t SET_ENTITY_PROOFS                  = 0x9076F4470511F663ULL; // (Entity, u32, b) -> void (4 -> 0)
inline constexpr uint64_t SET_ENTITY_HEALTH                  = 0x742054EA53D89812ULL; // (Entity, i32, Entity, b, b) -> void (7 -> 0)
inline constexpr uint64_t GET_ENTITY_HEALTH                  = 0x158C3F087DC97878ULL; // (Entity) -> i32 (2 -> 1)
inline constexpr uint64_t SET_ENTITY_VISIBLE                 = 0x37B27ED0E86B4B03ULL; // (Entity, b) -> void (3 -> 0)
inline constexpr uint64_t SET_ENTITY_VISIBLE_REAL            = 0x7CD027BC15860A21ULL; // (Entity, b, b) -> void (4 -> 0)
inline constexpr uint64_t SET_ENTITY_ALPHA                   = 0xE2618458F20896D4ULL; // (Entity, i32, b) -> void (4 -> 0)
inline constexpr uint64_t RESET_ENTITY_ALPHA                 = 0xB88626548BB4610BULL; // (Entity) -> void (2 -> 0)
inline constexpr uint64_t SET_ENTITY_HAS_GRAVITY             = 0x5EF7C058F31248D7ULL; // (Entity, b) -> void (3 -> 0)
inline constexpr uint64_t SET_ENTITY_DYNAMIC                 = 0x09931CBB0403BB8CULL; // (Entity, b) -> void (3 -> 0)
inline constexpr uint64_t ACTIVATE_PHYSICS                   = 0x0F1DF8CF8EFCEE52ULL; // (Entity) -> void (2 -> 0)
inline constexpr uint64_t GET_ID_OF_THIS_THREAD              = 0x9410969FAAADA3CBULL; // () -> i32 (0 -> 1; calls 0x1411712A0 — exact lock key for FREEZE/COLLISION)
inline constexpr uint64_t SET_ENTITY_COLLISION               = 0xF6BAC47309907DF6ULL; // (Entity, b, b, b) -> void (5 -> 0)
inline constexpr uint64_t SET_ENTITY_COMPLETELY_DISABLE_COL  = 0xB7EC78A51FA7F137ULL; // (Entity, b, b) -> void (4 -> 0)
inline constexpr uint64_t FREEZE_ENTITY_POSITION             = 0x294E68AB82610485ULL; // (Entity, b) -> void (3 -> 0)
// Fresh mid-air creates stay kinematic until this is cleared (docs/re-shards/streaming-physics-ai-1.0.2.1.md).
inline constexpr uint64_t SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION = 0x09FD360B8BF34B0CULL; // (Entity, b) -> void (3 -> 0)
inline constexpr uint64_t SET_ENTITY_LOAD_COLLISION_FLAG     = 0x12B7F8D164611CE5ULL; // (Entity, b) -> void (3 -> 0)
inline constexpr uint64_t GET_ENTITY_SPEED                   = 0x5ACC207E04945AEFULL; // (Entity) -> f32 (2 -> 1)
inline constexpr uint64_t GET_ENTITY_SPEED_VECTOR            = 0x95BE623A0D24F67EULL; // (Entity, b) -> Vec3 (3 -> 2)
inline constexpr uint64_t GET_ENTITY_FORWARD_VECTOR          = 0xA44F6468DBED263FULL; // (Entity) -> Vec3 (2 -> 2)
inline constexpr uint64_t SET_ENTITY_VELOCITY                = 0x91692E90E3664484ULL; // (Entity, Vec3) -> void (4 -> 0, packed 16B velocity)
inline constexpr uint32_t kDoesEntityExistArgCells           = 2u; // 16-byte entity guid
inline constexpr uint32_t kDoesEntityExistRetCells           = 1u;
inline constexpr uint32_t kSetEntityVelocityArgCells         = 4u; // guid (2) + packed Vec3 (2)
inline constexpr uint32_t kSetEntityVelocityRetCells         = 0u;
inline constexpr uint32_t kSetEntityHeadingArgCells          = 3u; // guid (2) + f32 radians
inline constexpr uint32_t kSetEntityHeadingRetCells          = 0u;
inline constexpr uint64_t GET_ENTITY_VELOCITY                = 0x27306B56B7FA2D4EULL; // (Entity, i32) -> Vec3 (3 -> 2)
inline constexpr uint64_t GET_ENTITY_MODEL                   = 0x6DEF2C9A2589560CULL; // (Entity) -> u64 (2 -> 1)
inline constexpr uint64_t DOES_ENTITY_BELONG_TO_THIS_SCRIPT  = 0x341ECCCD9DD4E67FULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t GET_ENTITY_BONE_INDEX_BY_NAME      = 0x3893EDB145357016ULL; // (Entity, u32 boneName) -> i32 (3 -> 1)
inline constexpr uint64_t GET_WORLD_POSITION_OF_ENTITY_BONE  = 0xCB97E35A7D305AF1ULL; // (Entity, i32 bone) -> Vec3 (3 -> 2)
inline constexpr uint64_t GET_OFFSET_FROM_ENTITY_GIVEN_WORLD_COORDS = 0xD3651963B68394E5ULL; // (Entity, Vec3) -> Vec3 (4 -> 2)
inline constexpr uint64_t ATTACH_ENTITY_TO_ENTITY            = 0x54F86920946442C7ULL; // (Entity, Entity, i32 bone, Vec3 pos, Vec3 rotRad, b, b, b, b, i32 rotOrder) -> void (14 -> 0, RADIANS!)
inline constexpr uint64_t DETACH_ENTITY                      = 0x4071352C9B321629ULL; // (Entity, b dynamic, b collision) -> void (4 -> 0)
inline constexpr uint64_t SET_PLAYER_CONTROL                 = 0xD9EE36D7A7D55161ULL; // (i32 playerIndex, b bHasControl, i32 flags) -> void (3 -> 0)

// Ped & Tasks
// NOTE: PED::SET_PED_RESET_FLAG (0xC1E8A365BF3B29F2), PED::GET_PED_RESET_FLAG (0xAF9E59B1B1FBF2A0),
// PED::SET_PED_SUFFERS_CRITICAL_HITS (0xEBD76F2359F190AC), and PED::SET_PED_TO_RAGDOLL (0xAE99FB955581844A)
// are REMOVED in VI 1.0.2.1 — never call them. Use SET_PED_CONFIG_FLAG (ePedScriptConfigFlags 0..1115).
inline constexpr uint64_t GET_PED_MAX_HEALTH                     = 0x17CDB10CB8FF5BE9ULL; // (Ped) -> i32 (2 -> 1)
inline constexpr uint64_t SET_PED_CONFIG_FLAG                    = 0x40BE3B9CE6EC01B3ULL; // (Ped, i32 flagId 0..1115, b) -> void (4 -> 0, ePedScriptConfigFlags)
inline constexpr uint64_t GET_PED_CONFIG_FLAG                    = 0x376D4AEC811ACEE7ULL; // (Ped, i32 flagId 0..1115) -> b (3 -> 1, 3rd V arg removed)
inline constexpr uint64_t SET_PED_CAN_RAGDOLL                    = 0xA95AB1D54ED7C88FULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT = 0x16F545DA2066C11AULL; // (Ped, b) -> void (3 -> 0, inverted CPedECS_C40 flag 194)
inline constexpr uint64_t SET_PED_GRAVITY                    = 0x495269F5600BB849ULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_MOVE_RATE_OVERRIDE         = 0x5AF5C62EF7A407F0ULL; // (Ped, f32) -> void (3 -> 0). Impl 0x144BE35C0 clamps to [0, 1.15] and latches CPed move component +0x1D1C/+0x1D20.
inline constexpr uint64_t CLEAR_PED_MOVE_RATE_OVERRIDE       = 0xA61F8F084BE6748AULL; // (Ped) -> void (2 -> 0). Impl 0x144BEE4A0 clears the +0x1D20 latch (does not write the float).
// Player locomotion scale. NOT SET_RUN_SPRINT_MULTIPLIER (absent in 1.0.2.1).
// Handler 0x1444C3BE0: cell0 f32, cell1 bool. Impl 0x1444ED960 stores the global at RVA 0x6D31440 and the bool at +4.
// Consumer 0x140FDC440 multiplies the on-foot move scale when the float is > 0 and the bool is nonzero, then vminss-clamps the product to 4.0.
// Reset 0x1444F1400 writes -1.0f and bool=1, which the consumer treats as "do not scale".
inline constexpr uint64_t SET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER   = 0x80F03F9F84F9BF26ULL; // (f32, b) -> void (2 -> 0)
inline constexpr uint64_t RESET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER = 0x4670BDA1B8A2937BULL; // () -> void (0 -> 0)
inline constexpr uint64_t RESTORE_PED_STAMINA                = 0x76405DE098A97F2FULL; // (Ped, f32) -> void (3 -> 0)
inline constexpr uint64_t SET_STAMINA_DEPLETION_MULT         = 0x7A276DB410A5C2DDULL; // (Ped, f32) -> void (3 -> 0)
inline constexpr uint64_t SET_STAMINA_RECHARGE_MULT          = 0xC5754B5BCBA36066ULL; // (Ped, f32) -> void (3 -> 0)
inline constexpr uint64_t REFILL_BREATH                      = 0x16CA1E254AE061BDULL; // (b, f32) -> void (2 -> 0)
inline constexpr uint64_t CLEAR_PED_BLOOD_DAMAGE             = 0x5A5BA7E8701DD98AULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t CLEAR_PED_WETNESS                  = 0x255BC181638DF889ULL; // (Ped) -> void (2 -> 0)
// 6-zone body armour API (NOTE: PED::SET_PED_ARMOUR 0x344739AAF8F29535 is a misnamed timer on CPedECS_C3E, NOT armour).
inline constexpr uint64_t GET_PED_MAX_ARMOUR_BODY_PART       = 0x9B2B5774602469A3ULL; // (Ped, i32) -> f32 (3 -> 1)
inline constexpr uint64_t GET_PED_TOTAL_ARMOUR               = 0x6FC6758E4241EB7CULL; // (Ped) -> f32 (2 -> 1)
inline constexpr uint64_t FORCE_SET_PED_ARMOUR_ON_BODY_PART  = 0xD4074D363491668FULL; // (Ped, f32, i32, b) -> void (5 -> 0)
inline constexpr uint64_t SET_PED_ARMOUR_ZONE_HEALTH         = 0xC3357AF4A6E5DEC9ULL; // (Ped, f32, i32) -> void (4 -> 0, dmgMode=true)
inline constexpr uint64_t GET_VEHICLE_PED_IS_USING           = 0xE5D157829F6B52FEULL; // (Ped, b) -> Vehicle (3 -> 2)
inline constexpr uint64_t TASK_WARP_PED_INTO_VEHICLE         = 0xEE3A097B6582F6EBULL; // (Ped, Vehicle, i32) -> void (5 -> 0)
inline constexpr uint64_t GET_PED_IN_VEHICLE_SEAT            = 0x8F49AC9944BF22DDULL; // (Vehicle, i32 -1..14) -> Ped (3 -> 2)
inline constexpr uint64_t SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE = 0xE4B883B7859ACA96ULL; // (Ped, i32) -> void (3 -> 0)
inline constexpr uint64_t REMOVE_PED_ALL_WEAPONS             = 0x85733301156C236FULL; // (Ped, b, b) -> void (4 -> 0)
inline constexpr uint64_t CLEAR_PED_TASKS_IMMEDIATELY        = 0x834CDF67555CB075ULL; // (Ped, b, b) -> void (4 -> 0)
inline constexpr uint64_t TASK_START_SCENARIO_IN_PLACE_HASH  = 0xEDD6EAB0ADB4ABC9ULL; // (Ped, u32 scenHash, i32 ms, b enter, u32 condHash, f32 hdg, b p6) -> void (8 -> 0)
inline constexpr uint64_t IS_PED_RUNNING                     = 0xE890D75D3AD79003ULL; // (Ped) -> b (2 -> 1, 0x044C1430)
inline constexpr uint64_t IS_PED_SPRINTING                   = 0xD3F03E97A81BA832ULL; // (Ped) -> b (2 -> 1, 0x044C14B0)
// Sprint indoors: interior id from the entity, then the move-blend cap. Layouts are the
// published 1.0.2.1 ones (GET_INTERIOR_FROM_ENTITY h->i32, IS_VALID_INTERIOR i32->b,
// SET_PED_MAX_MOVE_BLEND_RATIO h,f32->, _CLEAR_PED_MAX_MOVE_BLEND_RATIO h->).
inline constexpr uint64_t GET_INTERIOR_FROM_ENTITY           = 0xA89B909E4BE89767ULL;
inline constexpr uint64_t IS_VALID_INTERIOR                  = 0xA6086093FE83E4CEULL;
inline constexpr uint64_t SET_PED_MAX_MOVE_BLEND_RATIO       = 0xBD882D146BFE0D2DULL;
inline constexpr uint64_t CLEAR_PED_MAX_MOVE_BLEND_RATIO     = 0x213B0A1D34B279B2ULL;
// PLAYER::_REMOVE_ALL_AMBIENT_BLOCKING_SPHERES: no script cells (`->`).
inline constexpr uint64_t REMOVE_ALL_AMBIENT_BLOCKING_SPHERES = 0xC450180DA3DD9F1FULL;
// TASK::_TASK_VEHICLE_DRIVE_TO_COORD_2: h,v3,f32,i32,i32,f32,f32-> (no skipped cell).
inline constexpr uint64_t TASK_VEHICLE_DRIVE_TO_COORD_2      = 0x04EFA25D0FEF70FEULL;
inline constexpr uint64_t IS_PED_RAGDOLL                     = 0xA7E3A4AAB81B1688ULL; // (Ped) -> b (2 -> 1, 0x04BD1410)
inline constexpr uint64_t IS_PED_FALLING                     = 0x0E3B205C046D5EFDULL; // (Ped) -> b (2 -> 1, 0x04BD0500)
inline constexpr uint64_t IS_PED_USING_ACTION_MODE           = 0x2F7A08BAFF18CB97ULL; // (Ped) -> bool
inline constexpr uint64_t SET_PED_USING_ACTION_MODE          = 0x1F04AC9828A5330AULL; // (Ped, bool, i32 durationMs)
inline constexpr uint64_t IS_PED_SWIMMING                    = 0xED6A4B3D621CD89CULL; // (Ped) -> b (2 -> 1, 0x04BD1AB0)
inline constexpr uint64_t IS_PED_FLEEING                     = 0xC7E07B7D44331FF4ULL; // (Ped) -> b (2 -> 1, 0x04BD05E0)
inline constexpr uint64_t SET_PED_FLEE_ATTRIBUTES            = 0x837128368F5D2EECULL; // (Ped, i32, b) -> void (4 -> 0, 0x04BD8D60)
inline constexpr uint64_t SET_BLOCKING_OF_NON_TEMPORARY_EVENTS = 0x9268240B607556B2ULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t IS_PED_SHOOTING                    = 0x32F80E5ECB9E97D7ULL; // (Ped) -> b (2 -> 1)
// Outgoing damage modifiers (CPedDamageModifier+0xE0, damageType 0..18).
// NEVER use PED::_SET_TOTAL_PED_DAMAGE_MODIFIER (0xF14EF1058EFF53D6) for outgoing damage — it scales INCOMING damage!
inline constexpr uint64_t SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE = 0x382010F8E2E729CBULL; // (Ped, i32 0..18, f32) -> void (4 -> 0, OUTGOING)
inline constexpr uint64_t GET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE = 0xF5F81D30CBD8EC18ULL; // (Ped, i32 0..18) -> f32 (3 -> 1, OUTGOING)
inline constexpr uint64_t CREATE_GRAVITY_WELL                = 0xCF8DF71A16CBEA4CULL; // (i32, Entity, 6x f32, b) -> i32 (10 -> 1)

// Binary-verified 1.0.2.1 Ped Spawning, Bodyguards, Groups, Relationships & Combat
// NOTE: PED::_CREATE_PED_OUTFIT (0xC3A8018F37C83A00) crashes at +0x4BEC3CD if called with scriptResourceId=0.
//       ALWAYS use PED::_CREATE_PED_OUTFIT_VARIANT (0x84FAC91ED5FE7B56, 14 cells) with the calling script
//       program's TLS task-type token via scarlett::submit_ped_create_task / poll_async_entity_task!
// NOTE: PED::DELETE_PED zeroes 16 bytes at *pPedGuid via vmovups — always pass alignas(16) AlignedHandle*.
// NOTE: NEVER use PLAYER::GET_PLAYER_GROUP (0xCF9B81F4F8A39054) — it returns an interaction int32, NOT CPedGroup!
inline constexpr uint64_t CREATE_PED_OUTFIT                  = 0xC3A8018F37C83A00ULL; // Legacy (do not call with resId=0)
inline constexpr uint64_t CREATE_PED_OUTFIT_VARIANT          = 0x84FAC91ED5FE7B56ULL; // (14 cells incl. ped task token) -> u64 async task
inline constexpr uint64_t CREATE_VEHICLE_ASYNC               = 0xE964952958DEF7B3ULL; // (14 cells incl. vehicle task token) -> u64 async task
inline constexpr uint64_t GIVE_ITEM_TO_PED_ASYNC             = 0xF6B90B9A3B4F8493ULL; // (Ped, 6x u64 block, u64 cancel0, u32 vehTaskToken) -> u64 async task
inline constexpr uint64_t DELETE_PED                         = 0x066C9A3A33F10EBFULL; // (AlignedHandle*) -> void (1 -> 0, zeroes 16B!)
inline constexpr uint64_t GET_PED_GROUP_INDEX                = 0x4B18598A0E9D1ECCULL; // (Ped) -> PedGroup (2 -> 2)
inline constexpr uint64_t CREATE_GROUP                       = 0xF011E5C26FC8F141ULL; // () -> PedGroup (0 -> 2)
inline constexpr uint64_t DOES_GROUP_EXIST                   = 0x060BF4418394F3DDULL; // (PedGroup) -> b (2 -> 1)
inline constexpr uint64_t SET_PED_AS_GROUP_LEADER            = 0xAB9A0431D587E69FULL; // (Ped, PedGroup, b forceReplace) -> void (5 -> 0)
inline constexpr uint64_t SET_PED_AS_GROUP_MEMBER            = 0x9A24CE4A60CB7F01ULL; // (Ped, PedGroup) -> void (4 -> 0, up to 19 members)
inline constexpr uint64_t REMOVE_PED_FROM_GROUP              = 0x04EB943D128BFF80ULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t SET_GROUP_FORMATION                = 0x508173E131D0A03CULL; // (PedGroup, i32 0..16) -> void (3 -> 0)
inline constexpr uint64_t SET_GROUP_SEPARATION_RANGE         = 0x73011B1BBEFD387AULL; // (PedGroup, f32 meters) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_CAN_TELEPORT_TO_LEADER     = 0x4C0DB9B8D1D0BDBFULL; // (Ped, PedGroup, b) -> void (5 -> 0)
inline constexpr uint64_t SET_PED_KEEP_TASK                  = 0xF043FD1068E2C789ULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t GET_PED_RELATIONSHIP_GROUP_HASH    = 0x9D26A0FB82422FB7ULL; // (Ped) -> u32 (2 -> 1)
inline constexpr uint64_t SET_PED_RELATIONSHIP_GROUP_HASH    = 0x7D62226D37F58B53ULL; // (Ped, u32) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_RELATIONSHIP_GROUP_DEFAULT = 0xAE786617524C0DF9ULL; // (Ped, u32) -> void (3 -> 0, 0x04BDA570)
inline constexpr uint64_t SET_PED_COMBAT_ATTRIBUTES          = 0xF86A1FE660886B8CULL; // (Ped, i32 attr, b) -> void (4 -> 0)
inline constexpr uint64_t SET_PED_COMBAT_ABILITY             = 0xC94D0257389DD3F2ULL; // (Ped, i32 0..3) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_ACCURACY                   = 0xE2B62149851047A3ULL; // (Ped, i32 0..100) -> void (3 -> 0)
inline constexpr uint64_t BUDDY_ADD_PED                      = 0xCB3636BCC4F7AAC1ULL; // (Ped owner, Ped buddy) -> void (4 -> 0)
inline constexpr uint64_t SET_ENABLE_BUDDY_MODE              = 0xBF113FA5B6CEF325ULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t GET_CLOSEST_PED                    = 0x58807E9B3CC54789ULL; // (Vec3, f32 rad, b, b, AlignedHandle* outPed, b, b, b, b) -> b (10 -> 1)
inline constexpr uint64_t IS_PED_A_PLAYER                    = 0x73934974EDACB3CBULL; // (Ped) -> b (2 -> 1)
inline constexpr uint64_t GET_PED_BONE_COORDS                = 0xBF1794B1E83F8039ULL; // (Ped, i32 boneId, Vec3 offset) -> Vec3 (5 -> 2)
inline constexpr uint64_t GET_PED_NEARBY_PEDS                = 0x8173B594DC070A03ULL; // (Ped, void* outScrArrayPtr, i32 ignoreType) -> void (4 -> 0)
inline constexpr uint64_t GET_PED_NEARBY_VEHICLES            = 0x05DEF27D30079634ULL; // (Ped, void* outScrArrayPtr) -> void (3 -> 0)

// Binary-verified 1.0.2.1 Wardrobe, Outfit Collections, Grooming, Facial Mood & Ped Props
// NOTE: PLAYER::SET_PLAYER_MODEL (0x895CEAF912BFC7FF) is a DEAD write-only ring buffer in 1.0.2.1 — NEVER call it.
// NOTE: PED::KNOCK_OFF_PED_PROP has MANDATORY UNREAD padding at +0x10 (cell 2) — always pass 0!
// NOTE: MISC::_GET_DEFAULT_OUTFIT_COLLECTION_FOR_PERSCHAR MUST receive a non-null u32* outCtx!
inline constexpr uint64_t SET_PRESET_OUTFIT_FOR_PED          = 0x047A20AA90AD25A6ULL; // (Ped, u32 presetHash) -> b (3 -> 1)
inline constexpr uint64_t GET_EQUIPPED_OUTFIT_FOR_PED        = 0xC876053467457493ULL; // (Ped) -> u32 (2 -> 1)
inline constexpr uint64_t REMOVE_OUTFIT_KIT_FROM_PED         = 0xD91AA37E72B91618ULL; // (Ped, u32 itemOrKitHash) -> void (3 -> 0)
inline constexpr uint64_t REQUEST_OUTFIT_COLLECTION          = 0xF3C87E2F9F2FF6B1ULL; // () -> u32 coll (0 -> 1; invalid if (coll & 0xFFFF) == 0xFFFF)
inline constexpr uint64_t COPY_PED_OUTFIT_TO_COLLECTION      = 0xB50C7619AE6B8700ULL; // (Ped, u32 coll) -> b (3 -> 1)
inline constexpr uint64_t COPY_APPEARANCE_OF_PED_TO_COLL     = 0xC4A66B60B1AB2291ULL; // (Ped, u32 coll) -> b (3 -> 1)
inline constexpr uint64_t FORCE_APPLY_OUTFIT_FROM_COLL       = 0x445E49C55E96BD9EULL; // (u32 coll, u64 pairOr0, Ped, u32 flags0) -> b (5 -> 1)
inline constexpr uint64_t FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL= 0xE8D8030504D180D3ULL; // (u32 coll, u64 pair0, Ped, u64 ov1, u64 ov2, u32 flags0) -> b (7 -> 1)
// 0x02772770 returns true (r14b=1 at 0x02773137) without calling 0x027743B0.
// That helper is what sets collection+0x7C and, via 0x02773C10, collection+0x7D.
// GET_APPEARANCE (0x02778AA0) only copies the 12-byte request when BOTH bytes are 1;
// otherwise it returns a global default. RELEASE (0x01AD8A70 -> 0x027724C0) zeroes +0x7C
// and drops the request. Do not FORCE_APPLY + RELEASE on the same tick for a strip.
inline constexpr uint64_t GET_APPEARANCE_OF_OUTFIT_COLLECTION= 0xAFA09F8BEEEE7FB7ULL; // (u32 coll) -> OutfitRequest12 (u64,u32) (1 -> 2)
inline constexpr uint64_t HAS_OUTFIT_REQUEST_LOADED          = 0xFCB8DFE9665755DBULL; // (OutfitRequest12 u64,u32) -> b (2 -> 1)
inline constexpr uint64_t RELEASE_OUTFIT_REQUEST             = 0x73D9CF64D8561193ULL; // (OutfitRequest12 u64,u32) -> void (2 -> 0)
inline constexpr uint64_t APPLY_OUTFIT_REQUEST_TO_PED        = 0x33E80177B03DA5B6ULL; // (Ped, OutfitRequest12 u64,u32, b) -> b (5 -> 1)
// Empty filter structs: each is { u64 ptr, u32 count }. count at +0x8 MUST be 0 or 0x03EB4230 bails.
// flag=0, cancellationToken=0, taskType=0. Synchronous commit calls 0x02773C10 -> 0x027743B0.
inline constexpr uint64_t FILL_OUTFIT_COLLECTION_WITH_FILTER = 0xA490361132B4E30AULL; // (u32 coll, ptr, ptr, b, u64 token, i32 task) -> u64 (6 -> 1)
inline constexpr uint64_t GET_DEFAULT_OUTFIT_COLL_PERSCHAR   = 0x9FB536C1F4096ED3ULL; // (u32 persChar, u32 subKey, u32* outCtxNonNull) -> u32 coll (3 -> 1)
inline constexpr uint64_t RELEASE_OUTFIT_COLLECTION          = 0x8D7FC24751107432ULL; // (u32 coll) -> void (1 -> 0)
inline constexpr uint64_t INSERT_OUTFIT_COLLECTION_ITEM      = 0x702229C7017811F7ULL; // (u32 coll, u64 packedPair[lo32=itemOrKit!=0, hi32=var]) -> b (2 -> 1)
inline constexpr uint64_t REMOVE_OUTFIT_COLLECTION_ITEM      = 0x015459341C6A1F83ULL; // (u32 coll, u32 itemHash) -> b (2 -> 1)
inline constexpr uint64_t REMOVE_OUTFIT_COLL_ITEMS_WITH_TAG  = 0xE046A2B252AF148FULL; // (u32 coll, u32 tagHash) -> b (2 -> 1)
inline constexpr uint64_t SET_OUTFIT_DIRT_LEVEL              = 0x93CA7214A2F6FBF2ULL; // (Ped, f32 [0..1]) -> void (3 -> 0)
inline constexpr uint64_t CLEAR_PED_ENV_DIRT                 = 0x597BAD5A9A7A26AAULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t GET_PED_DIRT_LEVEL                 = 0xE9FD50E9639E69CCULL; // (Ped) -> f32 (2 -> 1)
inline constexpr uint64_t SET_OUTFIT_WETNESS_LEVEL           = 0xF035151831499B64ULL; // (Ped, f32 [0..1]) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_WETNESS_AMOUNT             = 0x8F175D3406300A44ULL; // (Ped, f32 [0..1]) -> void (3 -> 0)
inline constexpr uint64_t GET_PED_WETNESS_AMOUNT             = 0x4C68AA237855126AULL; // (Ped) -> f32 (2 -> 1)
inline constexpr uint64_t SET_PED_HAIR_WETNESS               = 0x10128FD6A87EE4A5ULL; // (Ped, f32 [0..1]) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_SWEAT                      = 0xA69C82E0D84FBFA0ULL; // (Ped, f32) -> void (3 -> 0)
inline constexpr uint64_t CLEAR_PED_SWEAT                    = 0xEBD9415696ACCF5CULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t GET_PED_SWEAT                      = 0x3EBFABE9D5A7677EULL; // (Ped) -> f32 (2 -> 1)
inline constexpr uint64_t SET_PLAYER_FACIAL_MOOD             = 0x59791CA11BEAE9E6ULL; // (Ped, u32 moodHash, u32 prio 0..6) -> void (4 -> 0, scrThread TLS!)
inline constexpr uint64_t CLEAR_PLAYER_FACIAL_MOOD           = 0xCFD4D778F92C407CULL; // (Ped) -> void (2 -> 0, scrThread TLS!)
inline constexpr uint64_t KNOCK_OFF_PED_PROP                 = 0xC99EA0B790287E95ULL; // (Ped, u64 pad0, b hat, b glasses, b helmet) -> void (6 -> 0, +0x10 UNREAD!)
inline constexpr uint64_t RESET_ALL_PED_PROPS_VISIBILITY     = 0xCAFC7CEBDD4BECF4ULL; // (Ped) -> void (2 -> 0)

// Binary-verified 1.0.2.1 Object Spawner (OBJECT::)
// NOTE: CREATE_OBJECT_NO_OFFSET (0xB5D931480F975EE7, 11 cells) has mandatory unread pad at cell 5 (+0x28),
//       requires active scrThread TLS, takes the calling script program's task-type token in cell 10
//       (hash 0x5A67CA801EB43EC7; passing 0 faults inside 0x0192D41A), and returns an async task pointer.
// NOTE: GET_CLOSEST_OBJECT_OF_TYPE (6 cells) has MANDATORY UNREAD padding at +0x20 (cell 4)!
// NOTE: DELETE_OBJECT zeroes 16 bytes via vmovups — always pass alignas(16) AlignedHandle*!
inline constexpr uint64_t CREATE_OBJECT                      = 0x62D7F2A8EC299D67ULL; // (u64 model64, Vec3, b net, b host, u64 pad0, b forceObj, u32 flags, u64 cb0, u32 taskTok) -> u64 (10 -> 1)
inline constexpr uint64_t CREATE_OBJECT_NO_OFFSET            = 0xB5D931480F975EE7ULL; // (u64 model64, Vec3, b net, b host, u64 pad0, b dyn, b forceObj, u32 flags, u64 cb0, u32 taskTok) -> u64 (11 -> 1)
inline constexpr uint64_t DELETE_OBJECT                      = 0x78DD3D9C6CE6EBD9ULL; // (AlignedHandle*) -> void (1 -> 0, zeroes 16B!)
inline constexpr uint64_t PLACE_OBJECT_ON_GROUND_PROPERLY    = 0x11DF055CA757AF15ULL; // (Object, b p1, b p2) -> b (4 -> 1)
inline constexpr uint64_t GET_CLOSEST_OBJECT_OF_TYPE         = 0xB6C9BC961EBC05DDULL; // (Vec3, f32 rad, u64 model64, u64 pad0, b mission) -> Object (6 -> 2)

// Vehicle (binary-verified VI Xbox Series 1.0.2.1 VEHICLE:: ABI)
inline constexpr uint64_t SET_VEHICLE_FIXED                  = 0x562E51A9867EED7DULL; // (Vehicle) -> void (2 -> 0)
inline constexpr uint64_t IS_VEHICLE_TYRE_BURST              = 0x0522993D57192214ULL; // (Vehicle, i32 0..7, b) -> b (4 -> 1)
inline constexpr uint64_t SET_VEHICLE_TYRE_FIXED             = 0xE96DF8FD94B93678ULL; // (Vehicle, i32 0..7) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_DIRT_LEVEL             = 0x116EA2F58A73CB9FULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_TYRES_CAN_BURST        = 0xCAEF901A142F5B16ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_ON_GROUND_PROPERLY     = 0xFE1F80AD8D9CCCDAULL; // (Vehicle, b, i32, b) -> b (5 -> 1)
inline constexpr uint64_t IS_VEHICLE_ON_ALL_WHEELS           = 0xD69AB11FF2A2EE6AULL; // (Vehicle) -> b (2 -> 1)
inline constexpr uint64_t SET_VEHICLE_FORWARD_SPEED          = 0x60ED09180606D50BULL; // (Vehicle, f32, b) -> void (4 -> 0)
inline constexpr uint64_t SET_VEHICLE_ENGINE_ON              = 0x3465D18749B305EBULL; // (Vehicle, b, b, b) -> void (5 -> 0)
// Normalized [0.0f..1.0f] health scale (GlobalECS_G15: damage = 1.0f - health; NEVER pass 1000.0f)
inline constexpr uint64_t SET_VEHICLE_ENGINE_HEALTH          = 0x74B9AB107423A466ULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_ENGINE_HEALTH          = 0xBC4DDF7E6F240053ULL; // (Vehicle) -> f32 [0.0..1.0] (2 -> 1)
inline constexpr uint64_t SET_VEHICLE_BODY_HEALTH            = 0x0D73985FAA33551BULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_BODY_HEALTH            = 0x81CC3E91BDEEC47AULL; // (Vehicle) -> f32 [0.0..1.0] (2 -> 1)
inline constexpr uint64_t SET_VEHICLE_PETROL_TANK_HEALTH     = 0x1C4136B3954D6E71ULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_PETROL_TANK_HEALTH     = 0x92AF6741E1A564CAULL; // (Vehicle) -> f32 [0.0..1.0] (2 -> 1)
// Protection & damage flags (GlobalECS_G15 / G17 / CVehicleECS_C01)
inline constexpr uint64_t SET_VEHICLE_STRONG                 = 0x36077FC254CEAAEAULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED = 0x17EEABE3B407ECE5ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_DEFORMATION_DISABLED   = 0xDD0FC4180A6C4582ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SHIELD_VEHICLE_PROOFS              = 0x05ACF97CB2FF90DCULL; // (Vehicle, b bClearShield) -> void (3 -> 0; inverted: false shields)
// Locks & shifted signatures (NEVER call stubbed SET_VEHICLE_DOORS_LOCKED_FOR_ALL_PLAYERS / FOR_PLAYER)
inline constexpr uint64_t SET_VEHICLE_DOORS_LOCKED           = 0xF8A2AA2669087595ULL; // (Vehicle, i32 0..20) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_DOORS_LOCKED_FOR_PED   = 0x88EA2F09E464074EULL; // (Vehicle, Ped, b) -> void (5 -> 0)
inline constexpr uint64_t SET_VEHICLE_OUT_OF_CONTROL         = 0x6F3C6EA75E7D4D13ULL; // (Vehicle, b, b, Ped) -> void (6 -> 0)
inline constexpr uint64_t EXPLODE_VEHICLE                    = 0x13A896288A231261ULL; // (Vehicle, b unused, b useLastCulprit, Entity) -> void (6 -> 0)
inline constexpr uint64_t SET_VEHICLE_HOTWIRE_A              = 0xE0EF4FFB6A7C23C7ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_HOTWIRE_B              = 0xEF7185CF3B34C7C6ULL; // (Vehicle, b) -> void (3 -> 0)
// Ownership, stolen/wanted flags & alarm state (GlobalECS_G1E / CVehicleECS_C09, binary-verified 1.0.2.1)
inline constexpr uint64_t SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER = 0x12C6863A44A5C057ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_IS_STOLEN                = 0x200DA36593CD037EULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_IS_WANTED                = 0x61DEA2C9752A9062ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_ALARM                    = 0xAF1B44ADE11A2AB3ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_ALARM_TIME               = 0x10F7701F2CDFDC59ULL; // (Vehicle, i32) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_GRAVITY                = 0x588ADBCC60B33179ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t MODIFY_VEHICLE_TOP_SPEED           = 0x8B353295CA526C73ULL; // (Vehicle, f32 pctDelta [-99..100]) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_CHEAT_POWER_INCREASE   = 0xAD41E5E73182066BULL; // (Vehicle, f32 torqueBonusDelta; 0.0f = stock) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_REDUCE_GRIP            = 0x119635536CC86D8EULL; // (Vehicle, b) -> void (3 -> 0; CVehicleECS_C0C+0xFC bit 5)
inline constexpr uint64_t SET_VEHICLE_BRAKE                  = 0xA1F1DEE0AEDBD5CFULL; // (Vehicle, f32 brakeAmount) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_ESTIMATED_MAX_SPEED    = 0x6EAD60F401AD0CBBULL; // (Vehicle) -> f32 m/s (2 -> 1)
inline constexpr uint64_t TRY_GET_VEHICLE_CONTROL_INPUT_VALUE = 0x2FB102F52A8CC950ULL; // (Vehicle, u64 key, f32* out) -> b (4 -> 1)
inline constexpr uint64_t SET_VEHICLE_DOOR_OPEN              = 0x5B98DBEDAAF31C6DULL; // (Vehicle, i32 0..5, b, b) -> void (5 -> 0)
inline constexpr uint64_t SET_VEHICLE_DOORS_SHUT             = 0xA4EE0DA55B00329BULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t GET_NUMBER_OF_VEHICLE_DOORS        = 0x187C68171888220CULL; // (Vehicle) -> i32 (2 -> 1)
inline constexpr uint64_t DOES_VEHICLE_HAVE_DOOR             = 0x668E1BDBC2DA5019ULL; // (Vehicle, i32 0..5) -> b (3 -> 1)
inline constexpr uint64_t IS_VEHICLE_DOOR_DAMAGED            = 0x1CCF9BB8A9653CFAULL; // (Vehicle, i32 0..5) -> b (3 -> 1)
inline constexpr uint64_t IS_VEHICLE_DOOR_BROKEN             = 0xFD52CBFD168644A9ULL; // (Vehicle, i32 0..5) -> b (3 -> 1)
inline constexpr uint64_t GET_VEHICLE_NUM_OF_BROKEN_OFF_PARTS = 0x0C94A506AA60A6C2ULL; // (Vehicle) -> i32 (2 -> 1)
inline constexpr uint64_t GET_VEHICLE_BODY_DAMAGE_LEVEL      = 0xC2A9EC39C422A806ULL; // (Vehicle) -> f32 (2 -> 1)
inline constexpr uint64_t SET_VEHICLE_LIGHTS                 = 0x6AD351829D60F5F1ULL; // (Vehicle, i32 1=Off/2=On; rejects >=3 & ignores 0) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_INDICATOR_LIGHTS       = 0x1561A233A564614AULL; // (Vehicle, b, b) -> void (4 -> 0)
inline constexpr uint64_t SET_VEHICLE_INTERIOR_LIGHT         = 0x0A0EB658A09199B2ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_HANDBRAKE              = 0x3B1668EF6E41AE51ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_BURNOUT                = 0x7DC679BC88D6D0F1ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_MOD_ADD                = 0xF8D9720AB9633C40ULL; // (Vehicle, u32, b) -> void (4 -> 0)
inline constexpr uint64_t SET_VEHICLE_MOD_REMOVE             = 0xBAF45734DD937C4EULL; // (Vehicle, u32) -> void (3 -> 0)
inline constexpr uint64_t IS_MOD_INSTALLED_ON_VEHICLE        = 0x2A3EF9B7C56C783AULL; // (Vehicle, u32) -> b (3 -> 1)
inline constexpr uint64_t GET_CURRENT_MOD_ITEM_IN_SLOT       = 0x5F92584040AFFA8BULL; // (Vehicle, u32) -> u32 (3 -> 1)
// Powertrain Nitrous & Multi-Tank Fuel (CVehicleECS_C12)
inline constexpr uint64_t SET_NITROUS_LEVEL                  = 0xF8608BD96BB7A1E7ULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t HAS_NITROUS                        = 0xCAC43A3DF62352DDULL; // (Vehicle) -> b (2 -> 1)
inline constexpr uint64_t IS_NITROUS_ACTIVE                  = 0x6A3A984C13B3B0E7ULL; // (Vehicle) -> b (2 -> 1)
inline constexpr uint64_t OVERRIDE_NITROUS_CAPACITY          = 0x20040CD6E8318D64ULL; // (Vehicle, f32) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_PETROL_CAPACITY_AND_LEVEL = 0x9D3825FF88C2ACF0ULL; // (Vehicle, f32*, f32*) -> void (4 -> 0)
inline constexpr uint64_t SET_PETROL_LEVEL_FRACTION          = 0x27AF2B2CB362AC7BULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t SET_MIN_PETROL_LEVEL_FRACTION      = 0x6B5AE56CDDA2D72AULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
// Binary-verified 1.0.2.1 Vehicle Siren, Lighting, Dirt, Plate, RPM & Tyres
// NOTE: IS_VEHICLE_EXTRA_TURNED_ON (0xDAE82BAE3137EEBD) is MISNAMED in 1.0.2.1 (queries CVehicleDoor bit 17, NOT extras) — never call it as an extras check.
// NOTE: IS_VEHICLE_WHEEL_DESTROYED (0xD1B461FC37233075) takes (Vehicle, i32* outReason) — NEVER pass an integer wheel index (0 dereferences NULL!).
inline constexpr uint64_t SET_VEHICLE_SIREN                  = 0xBF8DB1700AE93DC1ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_SPECIAL_LIGHTS         = 0x1B9107B9A2DDFF65ULL;
inline constexpr uint64_t IS_VEHICLE_SIREN_ON                = 0x2BD8340A7E0612F6ULL; // (Vehicle) -> b (2 -> 1)
inline constexpr uint64_t IS_VEHICLE_SIREN_AUDIO_ON          = 0xC32047AEEAF9E21BULL; // (Vehicle) -> b (2 -> 1)
inline constexpr uint64_t SET_VEHICLE_HAS_MUTED_SIRENS       = 0xA8F21F3C1960BF50ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_FULLBEAM               = 0x9408EC238C9C66B2ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_ALL_LIGHTS_ON          = 0x330984446DA4D737ULL; // (Vehicle, b) -> void (3 -> 0, HAZARD LIGHTS: toggles left 0xE91D4563 + right 0xF9C8D7FC indicators)
inline constexpr uint64_t GET_LIGHTS_STATE                   = 0x67AB7A0838693A63ULL; // (Vehicle, u32 lightGroupHash) -> b (3 -> 1)
inline constexpr uint64_t GET_LIGHTS_FLAG                    = 0x4D649D5A69C1BD17ULL; // (Vehicle, u32 lightGroupHash) -> b (3 -> 1)
inline constexpr uint64_t SET_LIGHTS_STATE                   = 0x322DBCF7D628E999ULL; // (Vehicle, u32 lightGroupHash, b on, i32 mode 0..2, i32 p4) -> void (6 -> 0)
inline constexpr uint64_t SET_LIGHTS_TO_CONTROL_INPUT_STATE  = 0xE4DD7ADCA161102BULL; // (Vehicle, u32 lightGroupHash, b on, i32 mode 0..2, i32 p4) -> void (6 -> 0, releases override)
inline constexpr uint64_t SHIFT_VEHICLE_INTERIOR_LIGHT_INTENSITY = 0xAB0EAE71BC5183FCULL; // (Vehicle, f32) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_DIRT_LEVEL             = 0x08DEC77710F86AAAULL; // (Vehicle) -> f32 [0.0..1.0] (2 -> 1)
inline constexpr uint64_t SET_INTERIOR_DIRT_LEVEL            = 0x5575CDEB38C8B5A0ULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t GET_INTERIOR_DIRT_LEVEL            = 0x5F025CB9FDEB6D7DULL; // (Vehicle) -> f32 [0.0..1.0] (2 -> 1)
inline constexpr uint64_t RESET_ALL_VEHICLE_DIRT             = 0x64F3F1110638A77EULL; // (Vehicle) -> void (2 -> 0)
inline constexpr uint64_t GET_VEHICLE_ENVEFF_SCALE           = 0xC69FD0AC27EBDCDCULL; // (Vehicle) -> f32 (2 -> 1, MISNAMED in 1.0.2.1: returns CVehicleECS_C12 avg engine RPM = rad/s * 9.549296f, -1.0f invalid)
inline constexpr uint64_t GET_VEHICLE_PLATE_TYPE             = 0x326D86CE4371B078ULL; // (Vehicle) -> i32 (2 -> 1, 0=FRONT_AND_BACK, 2=BACK, 3=NONE)
inline constexpr uint64_t RESET_VEHICLE_NUMBER_PLATE_TEXT    = 0x627BE048D91DF1C7ULL; // (Vehicle) -> void (2 -> 0, core 0x03D45840)
inline constexpr uint64_t SET_VEHICLE_TYRE_BULLETPROOF       = 0x066BB7701A1F08A3ULL; // (Vehicle, i32 0..7, b) -> void (4 -> 0)
// Binary-verified 1.0.2.1 Paints, Cosmetics, Window Tint, Mud, Wheels & Convertible Roofs
inline constexpr uint64_t GET_PURCHASABLE_PAINT_RGB          = 0xCC9674C536710C5CULL; // (u32 modItemHash, i32* r, i32* g, i32* b) -> b (4 -> 1)
inline constexpr uint64_t APPLY_VEHICLE_PRESET_BY_HASH       = 0x6641A3E95C5A9BCFULL; // (Vehicle, u32 presetHash) -> void (3 -> 0)
inline constexpr uint64_t GET_POSSIBLE_PRESETS_FOR_VEHICLE   = 0xC16C62D9131B10A7ULL; // (Vehicle, scrArray** outPresets) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_PRESET_MAKE_ITEM       = 0xB5F440FBEDEBC47EULL; // (u32 presetHash) -> u32 makeItemHash (1 -> 1)
inline constexpr uint64_t SET_VEHICLE_MOD_KIT                = 0x3A33F4F946FA55EEULL; // (Vehicle, i32 kitId) -> void (3 -> 0)
inline constexpr uint64_t GET_VEHICLE_MOD_ITEM_SLOT          = 0xAC7E989CA0303B7AULL; // (u32 modItemHash) -> u32 (1 -> 1)
inline constexpr uint64_t GET_VEHICLE_WINDOW_TINT            = 0x7B4F18B61EF608ECULL; // (Vehicle) -> i32 (2 -> 1; returns 1 if tinted, -1 if untinted)
inline constexpr uint64_t GET_MUD_LEVEL                      = 0x0A701377E82B5CF3ULL; // (Vehicle) -> f32 [0.0..1.0] (2 -> 1)
inline constexpr uint64_t SET_MUD_LEVEL_FOR_VEHICLE          = 0x9B34CD75B2EA1B68ULL; // (Vehicle, f32 [0.0..1.0]) -> void (3 -> 0)
inline constexpr uint64_t SET_INTERIOR_DIRT_COLOUR           = 0xF572D40E6E37C972ULL; // (Vehicle, i32 r, i32 g, i32 b [0..255]) -> void (5 -> 0)
inline constexpr uint64_t GET_VEHICLE_WHEEL_COUNT            = 0x3FFEBA819F9FD60AULL; // (Vehicle) -> i32 (2 -> 1)
inline constexpr uint64_t RESET_VEHICLE_WHEELS               = 0x2D591A002FDD2F1DULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_WHEELS_CAN_BREAK       = 0xFD8A04887C6EC83BULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t DOES_VEHICLE_HAVE_ROOF             = 0x1D786AA96BCE2FAFULL; // (Vehicle) -> b (2 -> 1)
inline constexpr uint64_t IS_VEHICLE_A_CONVERTIBLE           = 0x4393C2F18484220CULL; // (Vehicle, b) -> b (3 -> 1)
inline constexpr uint64_t GET_CONVERTIBLE_ROOF_STATE         = 0xB0FD0B996326BA85ULL; // (Vehicle) -> i32 (2 -> 1, 0=raised..3=raising)
inline constexpr uint64_t LOWER_CONVERTIBLE_ROOF             = 0x2B04D92D74EB602DULL; // (Vehicle, b instantly) -> void (3 -> 0)
inline constexpr uint64_t RAISE_CONVERTIBLE_ROOF             = 0x7B979FB614C5499EULL; // (Vehicle, b instantly) -> void (3 -> 0)
inline constexpr uint64_t SET_VEHICLE_HAS_UNBREAKABLE_LIGHTS = 0xFD75FA0D36FC7AA1ULL; // (Vehicle, b) -> void (3 -> 0)
inline constexpr uint64_t DELETE_VEHICLE                     = 0x73B58F071DF56F62ULL; // (AlignedHandle*) -> void (1 -> 0, zeroes 16B!)
inline constexpr uint64_t GET_CLOSEST_VEHICLE                = 0xC9BAE7E4AD0BA2FCULL; // (Vec3, f32 radius, u64 model, i32 flags) -> Vehicle (5 -> 2)

// Weapons & Fire
inline constexpr uint64_t IS_WEAPON_VALID                    = 0xA30CCB4C6C838EE9ULL; // (u32) -> b (1 -> 1)
inline constexpr uint64_t HAS_PED_GOT_WEAPON                 = 0x770BD74372134FD0ULL; // (Ped, u32, i32, b) -> b (5 -> 1)
inline constexpr uint64_t IS_PED_CARRYING_WEAPON             = 0x2BD74AAD0D65E791ULL; // (Ped, u32) -> b (3 -> 1)
inline constexpr uint64_t GET_CURRENT_PED_WEAPON             = 0x465FE2ABC5781BB4ULL; // (Ped, u32*, i32, b) -> b (5 -> 1)
inline constexpr uint64_t SET_CURRENT_PED_WEAPON             = 0xAB6883F352096D4DULL; // (Ped, u32, b, i32, b, b, i32) -> void (8 -> 0)
inline constexpr uint64_t SET_PED_INFINITE_AMMO_ALL          = 0xB97496400434A90CULL; // (Ped, b) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_INFINITE_AMMO_CLIP         = 0x494358BE0455E1F9ULL; // (Ped, b) -> void (3 -> 0)
// Weapon drop suppression (binary-verified 1.0.2.1):
// - SET_ALLOW_ANY_WEAPON_DROP writes CPedECS_C4B+0x1454 bit 0x20 (default 1 on ctor 0x14433A976);
//   checked by death-drop gate 0x141A4C6C0, item-drop spawner 0x141A4C750, and _CAN_PED_DROP_WEAPON_GUID.
// - SET_PED_DROPS_WEAPONS_WHEN_DEAD is 3-arg (Ped, i32 flagMask, bool enable) on CPedECS_C20+0x3B1
//   (NOT V 2-arg h,b->); bit 1 = block drops when dead (inverted: enable=true suppresses drops).
inline constexpr uint64_t SET_ALLOW_ANY_WEAPON_DROP          = 0x9827464987FCF387ULL; // (Ped, b allow) -> void (3 -> 0)
inline constexpr uint64_t SET_PED_DROPS_WEAPONS_WHEN_DEAD    = 0xE2E62E57B89518D3ULL; // (Ped, i32 mask, b enable) -> void (4 -> 0)
inline constexpr uint64_t REMOVE_ALL_PED_WEAPONS_OF_CATEGORY = 0xB6BD7F776A5B4AECULL; // (Ped, i32 carryClass 1..3) -> void (3 -> 0)
inline constexpr uint64_t REMOVE_PED_WEAPONS_OF_TYPE         = 0xEA2BB98924C11E6CULL; // (Ped, i32 carryClass 1..3, u64 unused0) -> void (4 -> 0)
// Script GUIDs are four packed u32s (01079700 / 010FF7B0), passed by pointer.
inline constexpr uint64_t GET_CURRENT_AMMO_TYPE_FROM_GUID      = 0xA9A929595062E985ULL; // (Ped, Guid*) -> u32 (3 -> 1)
inline constexpr uint64_t GET_AMMO_IN_CLIP_BY_INVENTORY_UID   = 0x767F0AE99870FF7AULL; // (Ped, i32* outRounds, Guid*) -> b (4 -> 1)
inline constexpr uint64_t GET_PED_AMMO_TYPE_FROM_WEAPON      = 0xCD94608B80152C74ULL; // (Ped, u32 weaponHash) -> u32 (3 -> 1)
inline constexpr uint64_t GET_DEFAULT_AMMO_TYPE_FOR_WEAPON   = 0x70CEED7D1368EFE5ULL; // (u32 weaponHash) -> u32
inline constexpr uint64_t GET_PED_AMMO_BY_TYPE               = 0xAA86B93EC62DDFCEULL; // (Ped, u32 ammoHash) -> i32
inline constexpr uint64_t GET_MAX_AMMO_BY_TYPE               = 0x8CB2BC12796D1755ULL; // (Ped, i32* outMax, u32 ammoHash) -> b
inline constexpr uint64_t GET_CURRENT_PED_WEAPON_GUID        = 0xC498B5E24B6DE1D7ULL; // (Ped, Guid* outGuid) -> b
inline constexpr uint64_t GET_MAX_AMMO_IN_CLIP               = 0x15769D055C723003ULL; // (Ped, u32 weaponHash) -> i32
inline constexpr uint64_t GET_MAX_AMMO_IN_CLIP_BY_GUID       = 0x8110F5FB7875F2D7ULL; // (i32 inventory, Guid*) -> i32
inline constexpr uint64_t SET_AMMO_IN_CLIP                   = 0x29A34B68232D56CBULL; // (Ped, Guid*, i32 rounds) -> b
inline constexpr uint64_t GET_MAX_AMMO                       = 0x85DF36CC23E9EDD3ULL; // (Ped, i32* outMax, u32 weaponHash) -> b (4 -> 1)
inline constexpr uint64_t SET_PED_AMMO_BY_TYPE               = 0xEE189281A02E1E0FULL; // (Ped, u32 ammoHash, i32 amount, u32 addReason) -> void (5 -> 0)
inline constexpr uint64_t REFILL_CURRENT_WEAPON_AMMO         = 0x543FAA0BF5D54848ULL; // (Ped) -> b (2 -> 1), reload only
inline constexpr uint64_t ADD_EXPLOSION                      = 0x6256DACF8290A709ULL; // (Vec3, i32, f32, b, b, f32) -> void (7 -> 0)
inline constexpr uint64_t STOP_FIRE_IN_RANGE                 = 0x42BDE8F724C70DB8ULL; // (Vec3, f32) -> void (3 -> 0)
inline constexpr uint64_t WASH_DECALS_FROM_VEHICLE           = 0x4DBA312A4981EA48ULL; // (Vehicle, f32 amount) -> void (3 -> 0)
inline constexpr uint64_t REMOVE_DECALS_FROM_VEHICLE         = 0x28D1EA2EEAD34512ULL; // (Vehicle) -> void (2 -> 0)
inline constexpr uint64_t REMOVE_DECALS_IN_RANGE             = 0xFD6FD4BF7921A605ULL; // (Vec3, f32) -> void (3 -> 0)

// Inventory (binary-verified 1.0.2.1 INVENTORY:: natives including Story Wardrobe tree)
inline constexpr uint64_t INVENTORY_GET_INVENTORY_ID_FROM_PED    = 0x5C09919CEC2DCB5DULL; // (Ped) -> i32 (2 -> 1)
inline constexpr uint64_t INVENTORY_GUID_FROM_ITEM               = 0xE7A37576779202C1ULL; // (i32 inv, const u64* parentGuid, u32 item, u32 slot, u64* outGuid) -> b (5 -> 1)
inline constexpr uint64_t INVENTORY_GET_INVENTORY_ITEM           = 0x3B546F7668FF1710ULL; // (i32 inv, const u64* guid, void* outRec128, b p3=false) -> b (4 -> 1)
inline constexpr uint64_t INVENTORY_GET_ITEM_CHILD               = 0xD4C7C4BB3265B7A0ULL; // (i32 inv, const u64* guid, i32 index, void* outRec128) -> b (4 -> 1)
inline constexpr uint64_t INVENTORY_EQUIP_ITEM_WITH_GUID         = 0x7AD89F2F8CBCEE1DULL; // (i32 inv, const u64* guid, b on, u32 reason) -> i32 (4 -> 1)
inline constexpr uint64_t INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET = 0xF130826A5222E183ULL; // (i32, u32, u32) -> i64 (3 -> 1)
inline constexpr uint64_t SET_LONGARM_CARRY_LIMIT                = 0x8534B36C6846E0EFULL; // (i32 invId, u32 limit [0..50]) -> b (2 -> 1)
inline constexpr uint64_t RESET_LONGARM_CARRY_LIMIT              = 0xE099B0504524EC04ULL; // (i32 invId) -> b (1 -> 1)

// Streaming & Models
inline constexpr uint64_t REQUEST_MODEL                      = 0x9DB903CF05D701C5ULL; // (u64, b p1=false) -> void (2 -> 0)
inline constexpr uint64_t HAS_MODEL_LOADED                   = 0x622A2E49ED7C4747ULL; // (u64) -> b low byte (1 -> 1)
inline constexpr uint64_t SET_MODEL_AS_NO_LONGER_NEEDED      = 0xD742B065B5269106ULL; // (u64) -> void (1 -> 0)
inline constexpr uint64_t IS_MODEL_VALID                     = 0xF848F103C6D37271ULL; // (u64) -> b low byte (1 -> 1)
inline constexpr uint64_t IS_MODEL_A_PED                     = 0x292E82253C0F6216ULL; // (u64) -> b (1 -> 1)
inline constexpr uint64_t IS_MODEL_A_VEHICLE                 = 0xD21824F5CAB09D98ULL; // (u64) -> b (1 -> 1)
inline constexpr uint64_t IS_THIS_MODEL_AN_OBJECT            = 0xF3059961D8B11E46ULL; // (u64) -> b (1 -> 1)
inline constexpr uint64_t GET_MODEL_DIMENSIONS               = 0x2FAB58182347222AULL; // (u64 model64, AlignedVec3* minOut, AlignedVec3* maxOut) -> void (3 -> 0)
inline constexpr uint64_t REQUEST_MODEL_ASYNC                = 0x8D3BF9249A7145EEULL; // (u64, u64 cb0, i32 resId0) -> u64 (3 -> 1)
inline constexpr uint64_t REQUEST_COLLISION_AT_COORD         = 0x9D5FCC36F5C8DF0EULL; // (Vec3) -> void (2 -> 0)
inline constexpr uint64_t REQUEST_ADDITIONAL_COLLISION       = 0xAF2E76B07C5728E9ULL; // (Vec3) -> void (2 -> 0, live alias)
inline constexpr uint64_t HAS_COLLISION_LOADED_AT_POS        = 0xEC63BA54940423B9ULL; // (Vec3) -> b (2 -> 1)
inline constexpr uint64_t LOAD_SCENE_START_SPHERE            = 0x40D0E830AEC0755AULL; // (Vec3, f32, i32) -> b (4 -> 1)
inline constexpr uint64_t LOAD_SCENE_STOP                    = 0x63C1863CA574FEE6ULL; // () -> void (0 -> 0; NEVER NEW_LOAD_SCENE_STOP 0x0027EED4D15D9B32)
inline constexpr uint64_t IS_LOAD_SCENE_ACTIVE               = 0x3888A0D530BA20AFULL; // () -> b (0 -> 1)
inline constexpr uint64_t IS_LOAD_SCENE_LOADED               = 0xA3F8F868F6F608E4ULL; // () -> b (0 -> 1)
inline constexpr uint64_t IS_PLAYER_SWITCH_IN_PROGRESS       = 0xAD6886E212DF34E0ULL; // () -> b (0 -> 1)
inline constexpr uint64_t SET_FOCUS_POS_AND_VEL              = 0x99BABF1DDA091077ULL; // (Vec3, Vec3) -> void (4 -> 0)
inline constexpr uint64_t CLEAR_FOCUS                        = 0x1B6C104179335083ULL; // () -> void (0 -> 0)

// Map, Camera, Clock, Weather, World, HUD, Audio
inline constexpr uint64_t IS_WAYPOINT_ACTIVE                 = 0x3954A11BDFD4E440ULL; // () -> b (0 -> 1)
inline constexpr uint64_t GET_WAYPOINT_COORDS                = 0x3C0878C4D64CF2F8ULL; // () -> Vec3 (0 -> 2)
// Binary-verified VI 1.0.2.1 MAP:: / HUD:: Blips (RDR2-descended JOAAT32 hash architecture).
// NOTE: Blip handles are 4-byte i32 (script resource 0x10), NOT 16-byte entity handles!
//       MAP::REMOVE_BLIP takes i32* and zeroes 4 bytes (dword [rsi] = 0).
//       MAP::SET_BLIP_SPRITE takes a 3rd BOOL argument (+0x10 bUpdateLabelFromSprite).
//       MAP::_BLIP_OVERRIDE_COLOUR replaces V SET_BLIP_COLOUR with (i32, BOOL, u32 colorHash).
inline constexpr uint64_t BLIP_ADD_FOR_COORDS                = 0x09692FFDAAB262ACULL; // (u32 styleHash, Vec3) -> i32 (3 -> 1)
inline constexpr uint64_t BLIP_ADD_FOR_ENTITY                = 0x2591839EDC08B3D0ULL; // (u32 styleHash, Entity, i32 p2, i32 p3, Vec3 offset, b p5) -> i32 (8 -> 1)
inline constexpr uint64_t DOES_BLIP_EXIST                    = 0xBF7F4C4E327D05E8ULL; // (i32 blip) -> b (1 -> 1)
inline constexpr uint64_t REMOVE_BLIP                        = 0xB8555AB50D3C3625ULL; // (i32* blipPtr) -> void (1 -> 0, zeroes 4B!)
inline constexpr uint64_t SET_BLIP_SPRITE                    = 0xF812ADA38B08B2CDULL; // (i32 blip, u32 spriteHash, b updateLabel) -> void (3 -> 0)
inline constexpr uint64_t SET_BLIP_COORDS                    = 0x1DC2B631B0098B0AULL; // (i32 blip, Vec3) -> b (3 -> 1)
inline constexpr uint64_t BLIP_OVERRIDE_COLOUR               = 0xB8122E322D15FD34ULL; // (i32 blip, b enable, u32 colorHash) -> b (3 -> 1)
inline constexpr uint64_t SET_BLIP_SCALE                     = 0x84D05DA82C78BBE9ULL; // (i32 blip, f32 scale) -> b (2 -> 1)
inline constexpr uint64_t GET_BLIP_FROM_ENTITY               = 0x4292902F92D3BE57ULL; // (Entity, i32 indexOrFilter) -> i32 (3 -> 1)
inline constexpr uint64_t GET_GROUND_Z_AND_NORMAL            = 0x9CE61954D5D63565ULL; // (Vec3, f32*, AlignedVec3*) -> b (4 -> 1)
inline constexpr uint64_t GET_GAMEPLAY_CAM_COORD             = 0xF467A691A6ACDFDFULL; // () -> Vec3 (0 -> 2)
inline constexpr uint64_t GET_GAMEPLAY_CAM_ROT               = 0xA7D6A859FDAD2D4AULL; // (i32) -> Vec3 (1 -> 2, RADIANS!)
inline constexpr uint64_t GET_GAMEPLAY_CAM_FOV               = 0x311391AF095691A5ULL; // () -> f32 (0 -> 1, DEGREES)
inline constexpr uint64_t CREATE_CAMERA                      = 0x15B993B9A8320786ULL; // (u32, b) -> i32 (2 -> 1, 4B cam handle)
inline constexpr uint64_t CREATE_CAMERA_WITH_PARAMS          = 0xD81D29F467466460ULL; // (u32, Vec3, Vec3, f32, b, i32) -> i32 (8 -> 1, rot=RADIANS, fov=DEGREES)
inline constexpr uint64_t SET_CAM_ACTIVE                     = 0x9EC7FF3778D6A435ULL; // (i32, b) -> void (2 -> 0)
inline constexpr uint64_t SET_CAM_COORD                      = 0x611B6219061182BEULL; // (i32, Vec3, b) -> void (4 -> 0, +0x18 dirty BOOL)
inline constexpr uint64_t SET_CAM_ROT                        = 0xF52878E69C20597EULL; // (i32, Vec3, i32, b) -> void (5 -> 0, RADIANS, +0x20 dirty BOOL)
inline constexpr uint64_t SET_CAM_FOV                        = 0x77262BD6D89991A6ULL; // (i32, f32) -> void (2 -> 0, DEGREES [1..130])
inline constexpr uint64_t DISABLE_CONTROL_ACTION            = 0xF863094301664992ULL; // (i32, u32, bool) -> void
inline constexpr uint64_t GET_CONTROL_NORMAL                = 0xACD84A9C13C36472ULL; // (i32, u32) -> f32
inline constexpr uint64_t GET_CONTROL_UNBOUND_NORMAL        = 0x13ADF63AA47B2F63ULL; // (i32, u32) -> f32
inline constexpr uint64_t IS_SPECIAL_ABILITY_ENABLED        = 0xA062B76B21937A68ULL; // (Ped, i32) -> bool
inline constexpr uint64_t GET_PLAYER_SPECIAL_ABILITY_METER   = 0xCB46515410D66217ULL; // (Ped, i32) -> f32
inline constexpr uint64_t CHANGE_PED_SPECIAL_ABILITY_METER  = 0x8C63A2329E25363CULL; // (Ped, i32, f32, bool, bool) -> void
inline constexpr uint64_t VISE_ADD_CASH                      = 0x5649534543415331ULL; // (u32, i64) -> i64
inline constexpr uint64_t GET_MOD_ITEMS_IN_VEHICLE_SLOT      = 0xE51D7285C47A12D1ULL; // (Vehicle, u32, scrArray**) -> void
inline constexpr uint64_t SET_CAM_NEAR_CLIP                  = 0x8D59EC9B56DBFD7DULL; // (i32, f32) -> void (2 -> 0)
inline constexpr uint64_t SET_CAM_MOTION_BLUR_STRENGTH       = 0x9BE7E061BA0276ECULL; // (i32, f32) -> void (2 -> 0)
inline constexpr uint64_t RENDER_SCRIPT_CAMS                 = 0x1B6BD1B0CCD7EE98ULL; // (b, b, i32, b, b, i32) -> void (6 -> 0)
inline constexpr uint64_t DESTROY_CAM                        = 0x2802AEBAB1981F49ULL; // (i32, b) -> void (2 -> 0)
inline constexpr uint64_t DOES_CAM_EXIST                     = 0x89B028FBEAC52BA8ULL; // (i32) -> b (1 -> 1)
inline constexpr uint64_t SET_GAMEPLAY_CAM_SHAKE_AMPLITUDE   = 0x3B5BB7C7A8F1CA0AULL; // (f32) -> void (1 -> 0)
inline constexpr uint64_t START_EXPENSIVE_SYNC_LOS_PROBE     = 0x5CE1AA79C886F927ULL; // (Vec3, Vec3, i32, Entity, i32) -> i32 (8 -> 1)
inline constexpr uint64_t GET_SHAPE_TEST_RESULT              = 0xAEF704E212175383ULL; // (i32, i32*, AlignedVec3*, AlignedVec3*, NativeHandle*, b) -> i32 (6 -> 1)
inline constexpr uint64_t GET_CLOCK_HOURS                    = 0x3D4E6E6637D30DF7ULL; // () -> i32 (0 -> 1)
inline constexpr uint64_t GET_CLOCK_MINUTES                  = 0x47DC2440B1E9DDCEULL; // () -> i32 (0 -> 1)
inline constexpr uint64_t SET_CLOCK_TIME                     = 0x04D21127C5AD3A60ULL; // (i32, i32, i32, b) -> void (4 -> 0)
inline constexpr uint64_t PAUSE_CLOCK                        = 0x6D40C881B2E5A6F3ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t IS_CLOCK_PAUSED                    = 0xE140157F368C1995ULL; // () -> b (0 -> 1)
inline constexpr uint64_t GET_MS_PER_GAME_MINUTE             = 0x9AFE13AD1B3472EDULL; // () -> i32 (0 -> 1)
inline constexpr uint64_t SET_MS_PER_GAME_MINUTE             = 0xB7253097FB1124C7ULL; // (i32) -> void (1 -> 0)
inline constexpr uint64_t GET_CURR_WEATHER_STATE             = 0xCBD0EB0DF539864DULL; // (u32*, u32*, f32*) -> void (3 -> 0)
inline constexpr uint64_t SET_CURR_WEATHER_STATE             = 0x5E2192A205C1C357ULL; // (u32, u32, f32, b) -> void (4 -> 0, +0x18 bFreezeWeather)
inline constexpr uint64_t SET_WEATHER_TYPE_FROZEN            = 0x247EEB5028B53208ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t GET_WEATHER_TYPE_FROZEN            = 0x538F38AD956F1774ULL; // () -> b (0 -> 1)
inline constexpr uint64_t FORCE_LIGHTNING_FLASH              = 0xAEF05F7FC9624A4DULL; // () -> void (0 -> 0)
// Binary-verified 1.0.2.1 Surface Wetness Override (misnamed SET_WIND_DIRECTION / _CLEAR_WIND_DIRECTION upstream;
// writes/clears 0x14AB46410 read by CWeather::UpdateWetness).
// NOTE: MISC::SET_RAIN (0xD97CF029E6C203FA) is write-only/orphaned (0 readers in .text) and intentionally omitted.
inline constexpr uint64_t SET_WETNESS_OVERRIDE               = 0xA0A82DD5D52BBF6EULL; // (f32) -> void (1 -> 0, >= 0.0f forces surface wetness)
inline constexpr uint64_t CLEAR_WETNESS_OVERRIDE             = 0xA117AF47CF2C2E11ULL; // () -> void (0 -> 0, writes -0.01f to clear override)
inline constexpr uint64_t SET_WIND_SPEED                     = 0x23FB56602FF3D27DULL; // (f32) -> void (1 -> 0, min floor; < 0.0f clears)
inline constexpr uint64_t SET_TIME_SCALE                     = 0xAF7AB7A9697D509FULL; // (f32) -> void (1 -> 0)
inline constexpr uint64_t GET_FRAME_COUNT                    = 0x030EFF3E882056A7ULL; // () -> u32 (0 -> 1, MISC::GET_FRAME_COUNT)
inline constexpr uint64_t GET_FRAME_TIME                     = 0xEB31C3C7A18DFDD6ULL; // () -> f32 (0 -> 1, seconds of the last rendered frame)
inline constexpr uint64_t SET_GAME_PAUSED                    = 0xD74E21B50513F772ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t CLEAR_AREA                         = 0x15882A4EC477D569ULL; // (Vec3, f32, u64 clearFlagsMask) -> void (4 -> 0)
inline constexpr uint64_t CLEAR_AREA_OF_PEDS                 = 0x13EF4B1E67AE2185ULL; // (Vec3, f32, b, b, i32) -> void (6 -> 0)
inline constexpr uint64_t DISABLE_FAR_ARTIFICIAL_LIGHTS      = 0x953D811632D7B1D0ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t CLEAR_TIMECYCLE_MODIFIER           = 0x29CB6E04F1C0B50DULL; // () -> void (0 -> 0)
inline constexpr uint64_t SET_TIMECYCLE_MODIFIER_STRENGTH    = 0x3AB3C0C80248B363ULL; // (f32) -> void (1 -> 0)
inline constexpr uint64_t SET_TIMECYCLE_MODIFIER_BY_HASH     = 0xDF6B189FEBC2F881ULL; // (u32) -> void (1 -> 0)
inline constexpr uint64_t SET_TRANSITION_OUT_OF_TIMECYCLE    = 0xDF26AA2B44938F80ULL; // (f32) -> void (1 -> 0)
inline constexpr uint64_t SET_NIGHTVISION                    = 0x2F40D851A5AE175EULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t GET_USINGNIGHTVISION               = 0x52ABE06D336CE110ULL; // () -> b (0 -> 1)
inline constexpr uint64_t SET_THERMAL_VISION_ACTIVE          = 0xC9A1158E603136A2ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t PLAY_ANIMPOSTFX_STACKHASH          = 0x4750A74C6472A2B3ULL; // (u32) -> void (1 -> 0)
inline constexpr uint64_t STOP_ANIMPOSTFX_STACKHASH          = 0x0A91EC79125A3413ULL; // (u32) -> void (1 -> 0)
inline constexpr uint64_t IS_ANIMPOSTFX_STACKHASH_PLAYING    = 0x651F95D81107C58AULL; // (u32) -> b (1 -> 1)
inline constexpr uint64_t ANIMPOSTFX_STOP_ALL                = 0xB39B02DE99A9F5F2ULL; // () -> void (0 -> 0)
inline constexpr uint64_t ANIMPOSTFX_SUSPEND_UPDATES         = 0x36A2FD5E51462329ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t SET_HUD_ENABLED                    = 0xE51744387071BD00ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t SET_SHOW_MINIMAP_OVERRIDE          = 0xA1EA197B49682366ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t SET_MINIMAP_HIDE_FOW               = 0x1B95E258670B3C14ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t SKIP_RADIO_FORWARD                 = 0x71D163DA92244226ULL; // () -> void (0 -> 0)
inline constexpr uint64_t CHANGE_ENTITY_RADIO_STATION        = 0xBB4785FF35F169D8ULL; // (Entity, u32, b, b) -> b (5 -> 1)
inline constexpr uint64_t GET_PLAYER_RADIO_STATION_HASH      = 0x0329D4DB2FC4C2D5ULL; // () -> u32 (0 -> 1)
inline constexpr uint64_t GET_NUM_UNLOCKED_RADIO_STATIONS    = 0xAF1FE2180E9DF134ULL; // () -> i32 (0 -> 1)
inline constexpr uint64_t GET_RADIO_STATION_NAME             = 0xFB9357464D7135EAULL; // (i32) -> u32 (1 -> 1)
inline constexpr uint64_t TURN_ENTITY_RADIO_OFF              = 0xE762788D92177600ULL; // (Entity, b) -> b (3 -> 1)

// Population & Traffic (binary-verified 1.0.2.1 POPULATION:: / VEHICLE:: / PED:: natives)
// NOTE: VEHICLE::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME & SET_RANDOM/PARKED are clamped by persistent
// caps 0x0A4A7D1C & 0x0A4A7D24; call SET_VEHICLE_DENSITY_MULTIPLIER_CAP (> 1.0f) for 3x Rush Hour Chaos.
// Legacy CLEAR_AREA_OF_VEHICLES/OBJECTS/COPS/PROJECTILES and PED::SET_PED_POPULATION_BUDGET are REMOVED.
inline constexpr uint64_t SET_VEHICLE_DENSITY_MULT_FRAME     = 0x03D84ECC9F9C8B14ULL; // (f32) -> void (1 -> 0, sets 0x0A4A7D14 & 0x0A4A7D20)
inline constexpr uint64_t SET_RANDOM_VEH_DENSITY_MULT_FRAME  = 0x6F1E15F3E06E2BBBULL; // (f32) -> void (1 -> 0, sets 0x0A4A7D14)
inline constexpr uint64_t SET_PARKED_VEH_DENSITY_MULT_FRAME  = 0xC729E2B501205689ULL; // (f32) -> void (1 -> 0, sets 0x0A4A7D20)
inline constexpr uint64_t SET_VEHICLE_DENSITY_ON_ROADS_FRAME = 0x48E24B3273B0167DULL; // (f32) -> void (1 -> 0, unclamped 0x0A4A7D18)
inline constexpr uint64_t SET_VEHICLE_DENSITY_MULTIPLIER_CAP = 0x5500241FDEFFE663ULL; // (f32) -> void (1 -> 0, PERSISTENT caps 0x0A4A7D1C & 0x0A4A7D24)
inline constexpr uint64_t SET_PED_DENSITY_MULT_FRAME         = 0x20E10293D13ADD21ULL; // (f32) -> void (1 -> 0, unclamped 0x06DD5880)
inline constexpr uint64_t SET_SCENARIO_PED_DENSITY_FRAME     = 0x5E3FC76785AA9EBCULL; // (f32) -> void (1 -> 0, vminss reduction-only [0..1] 0x06DD588C)
inline constexpr uint64_t SET_WANDERING_PED_DENSITY_FRAME    = 0x1DF591DA54F2AAC0ULL; // (f32) -> void (1 -> 0, vminss reduction-only [0..1] 0x06DD5888)
inline constexpr uint64_t DISABLE_AMBIENT_ROAD_POPULATION    = 0x577DA37A39233D5CULL; // (b, b) -> void (2 -> 0)
inline constexpr uint64_t ENABLE_AMBIENT_ROAD_POPULATION     = 0x1ADD715E436F420BULL; // () -> void (0 -> 0)
inline constexpr uint64_t CLEAR_AMBIENT_ROAD_POPULATION      = 0xAA022C2DAAC91D0EULL; // () -> void (0 -> 0)
inline constexpr uint64_t CLEAR_AMBIENT_VEHICLE_POPULATION   = 0xDDC1721536129101ULL; // () -> void (0 -> 0)
inline constexpr uint64_t CLEAR_ALL_PED_POPULATION           = 0x61911F28A157AEF7ULL; // (b, b, b) -> void (3 -> 0)
inline constexpr uint64_t INSTANTLY_FILL_VEHICLE_POPULATION  = 0xCFD94ED0E00FF24BULL; // () -> void (0 -> 0)
inline constexpr uint64_t INSTANTLY_FILL_PED_POPULATION      = 0xF06B837EB8A6338CULL; // () -> void (0 -> 0)
inline constexpr uint64_t SET_RANDOM_BOATS                   = 0xB1C924780BB2BB92ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t SET_RANDOM_TRAINS                  = 0x817D5675EEA93911ULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t SET_CREATE_RANDOM_COPS             = 0xFDB2AC92EFD1974DULL; // (b) -> void (1 -> 0)

// World chaos traffic + law response. Verified 1.0.2.1 hashes (handlers + catalog).
// Incident setters take the id from GET_WANTED_INCIDENT_FOR_PED, never a guessed type index.
// SET_DRIVE_TASK_MAX_CRUISE_SPEED is a no-op and is intentionally absent.
// SET_WANTED_LEVEL_DIFFICULTY_FOR_PED clamps to [0, 1]. The default -1 lives behind RESET.
inline constexpr uint64_t SET_DRIVER_ABILITY                 = 0xFBD03A3C4E6A0057ULL; // (Ped, f32) -> void (3 -> 0)
inline constexpr uint64_t SET_DRIVER_AGGRESSIVENESS          = 0x35EFB1C358CE09F7ULL; // (Ped, f32) -> void (3 -> 0)
inline constexpr uint64_t SET_DRIVE_TASK_CRUISE_SPEED        = 0x82CE26F7A3647B42ULL; // (Ped, f32) -> void (3 -> 0)
inline constexpr uint64_t SET_DRIVE_TASK_DRIVING_STYLE       = 0x827750982531E41CULL; // (Ped, u32) -> void (3 -> 0)
inline constexpr uint64_t GET_WANTED_INCIDENT_FOR_PED        = 0xC6083B9EAAA46238ULL; // (Ped, i32 slot, b incInactive) -> i32 (4 -> 1, -1 none)
inline constexpr uint64_t SET_INCIDENT_DISPATCH_ENABLED      = 0x37C62CA51CFFFBFFULL; // (i32 incident, b) -> void (2 -> 0)
inline constexpr uint64_t SET_USE_DISPATCH_RESPONSE          = 0x83959D5574D7F0BEULL; // (i32 incident, b) -> void (2 -> 0)
inline constexpr uint64_t SET_WANTED_CHASE_ENABLED           = 0x21BDB85D84375015ULL; // (i32 incident, b) -> void (2 -> 0)
inline constexpr uint64_t SET_WANTED_DISPATCH_RESPONSE_FLAG  = 0xDE3A98CC00C0AD3DULL; // (i32 incident, b) -> void (2 -> 0)
inline constexpr uint64_t SET_WANTED_FORCE_MAX_RESPONSE      = 0xD83248EA117A958CULL; // (i32 incident) -> void (1 -> 0)
inline constexpr uint64_t SET_WANTED_LEVEL_DIFFICULTY_FOR_PED = 0x6A7ECA88BD1256CEULL; // (Ped, f32 [0, 1]) -> void (3 -> 0)
inline constexpr uint64_t RESET_WANTED_LEVEL_DIFFICULTY      = 0x7174F351F9D2EB0EULL; // (Ped) -> void (2 -> 0, restores -1)

// Water (13/13 binary-verified WATER:: natives)
inline constexpr uint64_t OVERRIDE_OCEAN_BEAUFORT_SCALE      = 0x077EC09603F21411ULL; // (i32, b) -> void (2 -> 0)
inline constexpr uint64_t GET_WATER_HEIGHT                   = 0xD77EC09603574DC0ULL; // (Vec3, f32*) -> b (3 -> 1)
inline constexpr uint64_t SET_GLOBAL_WATER_HEIGHT_OFFSET     = 0x0E6AB09603F21411ULL; // (f32) -> void (1 -> 0)
inline constexpr uint64_t GET_WATER_HEIGHT_NO_WAVES          = 0x5D9D3FC0230C96F5ULL; // (Vec3, f32*) -> b (3 -> 1)
inline constexpr uint64_t TEST_VERTICAL_PROBE_ALL_WATER      = 0xE1CEBD1DD4CBAE05ULL; // (Vec3, i32, f32*) -> u32 (4 -> 1)
inline constexpr uint64_t SET_CALMED_WAVE_HEIGHT_SCALER      = 0x72311B09CC69CACFULL; // (f32) -> void (1 -> 0)
inline constexpr uint64_t SET_WATER_GRID_CENTRE_COORDS       = 0x0FFFC09603F21411ULL; // (u64) -> void (1 -> 0)
inline constexpr uint64_t SET_WATER_GRID_CENTRE_ENTITY       = 0x0FFFD09603F21411ULL; // (Entity) -> void (2 -> 0)
inline constexpr uint64_t RESET_WATER_GRID_CENTRE            = 0x0FFFB09603F21411ULL; // () -> void (0 -> 0)
inline constexpr uint64_t CLEAR_WATER_EFFECT_AREAS           = 0x0FFFA09603F21411ULL; // () -> void (0 -> 0)
inline constexpr uint64_t ADD_FISHING_HOTSPOT                = 0x0DFE90FD03F21411ULL; // (7x u64) -> u32 (7 -> 1)
inline constexpr uint64_t REMOVE_FISHING_HOTSPOT             = 0x0DFE70EE03F21411ULL; // (i32) -> void (1 -> 0)
inline constexpr uint64_t RESET_FISHING_HOTSPOTS             = 0x0E67C0FE03F21411ULL; // () -> void (0 -> 0)

// Zones & Pathfinding (binary-verified 1.0.2.1 MAP:: / MISC:: / PATH:: natives)
// NOTE: Classic ZONE:: namespace is 100% removed in 1.0.2.1.
// NOTE: GET_CLOSEST_VEHICLE_NODE_WITH_HEADING & GET_NTH_CLOSEST_VEHICLE_NODE_ID_WITH_HEADING
//       output heading in RADIANS, and outPos MUST be alignas(16) AlignedVec3* (vmovaps!).
// NOTE: GET_RANDOM_VEHICLE_NODE takes 8 cells with UNREAD skipped cells at +0x18 (cell 3) and +0x28 (cell 5)!
inline constexpr uint64_t MAP_SET_CURRENT_MAP_ZONE           = 0x439336FF59A81362ULL; // (u32 zoneHash) -> void (1 -> 0)
inline constexpr uint64_t MAP_RESET_MINIMAP_CURRENT_ZONE     = 0xA880E58B7A250B3FULL; // () -> void (0 -> 0, resets to JOAAT32("WORLD") 0x9099ABE4)
inline constexpr uint64_t MAP_SET_PAUSEMAP_ZONE_OVERRIDE     = 0x93987664031AED3FULL; // (b) -> void (1 -> 0)
inline constexpr uint64_t TRY_GET_LOCATION_ZONE_CATEGORY     = 0xCD925ECB4523357FULL; // (u32 zoneHash, u8*) -> b (2 -> 1)
inline constexpr uint64_t TRY_GET_LOCATION_ZONE_FLAGS        = 0x0272DACEE5EA99ADULL; // (u32 zoneHash, u8*) -> b (2 -> 1)
inline constexpr uint64_t PATH_GET_STREET_NAME_AT_COORD      = 0x4B3E1B3FD14BEF8DULL; // (Vec3, u32* streetHash, u32* crossingHash) -> void (4 -> 0)
inline constexpr uint64_t PATH_GET_CLOSEST_VEH_NODE_HEADING  = 0x34DBCCABDC3002B3ULL; // (Vec3, AlignedVec3*, f32* rad, i32 flags) -> b (5 -> 1)
inline constexpr uint64_t PATH_GET_NTH_CLOSEST_NODE_ID_HDG   = 0x58088992BEEB1557ULL; // (Vec3, i32 nth, f32* rad, i32* lanes, i32 flags) -> i32 (6 -> 1)
inline constexpr uint64_t PATH_GET_SAFE_COORD_FOR_PED        = 0x75BE663549E37178ULL; // (Vec3, b onGround, AlignedVec3*, i32 flags) -> b (5 -> 1)
inline constexpr uint64_t PATH_GET_RANDOM_VEHICLE_NODE       = 0xBF48C5826C1F247BULL; // (Vec3, f32 rad, u64 pad0, b avoidDeadEnds, u64 pad0, AlignedVec3*, i32*) -> b (8 -> 1)
inline constexpr uint64_t PATH_IS_POINT_ON_ROAD              = 0x03AC94F6EDA40B54ULL; // (Vec3) -> b (2 -> 1)
inline constexpr uint64_t PATH_IS_VEHICLE_NODE_ID_VALID      = 0x0B0F4C34A7D65FD5ULL; // (i32 nodeId) -> b (1 -> 1)
inline constexpr uint64_t PATH_GET_ROAD_NODE_SPEED_LIMIT     = 0x59394921903842F9ULL; // (i32 nodeId, b inMph) -> f32 (2 -> 1; -1.0f invalid)
inline constexpr uint64_t PATH_GET_APPROX_HEIGHT_FOR_POINT   = 0x12754704D63DB404ULL; // (f32 x, f32 y) -> f32 (2 -> 1, UNPACKED floats!)

// Binary-verified 1.0.2.1 Animation Dicts & Scripted Anim Playback (all dict/clip args are JOAAT32 u32 hashes!)
// NOTE: TASK::TASK_PLAY_ANIM & TASK_PLAY_ANIM_ADVANCED are REMOVED in 1.0.2.1; use PLAY_ENTITY_SCRIPTED_ANIM.
// NOTE: TASK::STOP_ANIM_PLAYBACK skips cell +0x10 (pass 0); ENTITY::IS_ENTITY_PLAYING_ANIM requires taskFlag bit 0 set.
inline constexpr uint64_t REQUEST_ANIM_DICT                  = 0xCDE06B4B579D5D52ULL; // (u32 dictHash) -> void (1 -> 0)
inline constexpr uint64_t HAS_ANIM_DICT_LOADED               = 0xFF64BF35D8009017ULL; // (u32 dictHash) -> b (1 -> 1)
inline constexpr uint64_t REMOVE_ANIM_DICT                   = 0xAC5CC2B9B89CEBAFULL; // (u32 dictHash) -> void (1 -> 0)
inline constexpr uint64_t DOES_ANIM_DICT_EXIST               = 0xF280EAF2AC80BB34ULL; // (u32 dictHash) -> b (1 -> 1)
inline constexpr uint64_t PLAY_ENTITY_SCRIPTED_ANIM          = 0xB818030E885E113AULL; // (Entity, const ScriptedAnimParams*) -> void (3 -> 0)
inline constexpr uint64_t STOP_ANIM_TASK                     = 0x2BF15FF56800C95EULL; // (Ped, u32 dictHash, u32 clipHash, f32 blendOut) -> void (5 -> 0)
inline constexpr uint64_t STOP_ANIM_PLAYBACK                 = 0x2DC73A2E11F7366DULL; // (Ped, u64 pad0_unused, b secondary) -> void (4 -> 0)
inline constexpr uint64_t IS_ENTITY_PLAYING_ANIM             = 0x593B6EB7211B62A3ULL; // (Entity, u32 dictHash, u32 clipHash, i32 taskFlag) -> b (5 -> 1)
inline constexpr uint64_t STOP_ENTITY_ANIM                   = 0x79216EA6879A6E26ULL; // (Entity, u32 dictHash, u32 clipHash, f32 blendOut) -> void (5 -> 0)
inline constexpr uint64_t TASK_START_SCENARIO_AT_POSITION    = 0xCB50C32EB2E09E03ULL; // (Ped, u32 scenHash, Vec3, f32 hdgRad, i32 ms, b sit, b tp, u32 cond, f32 p7, b p8) -> void (12 -> 0)

// Binary-verified 1.0.2.1 Protagonist Core Stats, Boosts & Attributes
inline constexpr uint64_t SET_PED_MAX_HEALTH                      = 0xB0CBE62C0A09C873ULL; // (Ped, i32 maxHealth) -> void (3 -> 0)
inline constexpr uint64_t GET_ENTITY_MAX_HEALTH                   = 0x92E8F3C3EA28A89FULL; // (Entity, b unused) -> i32 (3 -> 1)
inline constexpr uint64_t SET_ENTITY_MAX_HEALTH                   = 0x7A68274AE9918309ULL; // (Entity, i32 maxHealth) -> void (3 -> 0)
inline constexpr uint64_t GET_PED_STAMINA                         = 0x76C5574A88A5E358ULL; // (Ped) -> f32 (2 -> 1)
inline constexpr uint64_t GET_PED_MAX_STAMINA                     = 0x49EC11AA34BD501DULL; // (Ped) -> f32 (2 -> 1)
inline constexpr uint64_t CHANGE_PED_STAMINA                      = 0x3F1794613C2B48ABULL; // (Ped, f32 delta) -> b (3 -> 1)
inline constexpr uint64_t RESET_PED_STAMINA                       = 0x38FC39F2C9AEC500ULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t SET_HEALTH_RECHARGE_MULTIPLIER          = 0x57C5EAAF21E4E6F8ULL; // (Ped, f32 mult) -> void (3 -> 0)
inline constexpr uint64_t SET_MAX_HEALTH_RECHARGE_PERCENT         = 0xDAF07979EB8FCFB3ULL; // (Ped, f32 pct [0..1]) -> void (3 -> 0)
inline constexpr uint64_t RESET_HEALTH_RECHARGE_FOR_PED           = 0x17E214FB5D7EA2ADULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t RESET_BODY_PART_ARMOUR_FOR_PED          = 0x45B71D2E50847A12ULL; // (Ped) -> void (2 -> 0)
inline constexpr uint64_t GET_PED_UNDERWATER_BREATH_REMAINING     = 0x25E96F6F9C85BA19ULL; // (Ped) -> f32 (2 -> 1)
inline constexpr uint64_t PLAYER_SET_INFINITE_BREATH              = 0xF646A4510EBC893FULL; // (i32 playerIdx, b) -> void (2 -> 0)
inline constexpr uint64_t SET_PLAYER_HEALTH_BOOST_ACTIVE          = 0xB47AFE1F79A7F3ABULL; // (Ped, b active, b showFx) -> void (4 -> 0)
inline constexpr uint64_t SET_PLAYER_STAMINA_BOOST_ACTIVE         = 0x5C7300FDB87C96D6ULL; // (Ped, b active, b showFx) -> void (4 -> 0)
inline constexpr uint64_t SET_PLAYER_SPECIAL_ABILITY_BOOST_ACTIVE = 0x21568C7116B0B85BULL; // (Ped, b active, b showFx) -> void (4 -> 0)
inline constexpr uint64_t IS_SPECIAL_ABILITY_ACTIVE               = 0x82569A0F4E9DDC34ULL; // (Ped, i32 slot) -> b (3 -> 1)
inline constexpr uint64_t SET_PLAYER_SPECIAL_ABILITY_METER        = 0x74C5D2DAF356C98EULL; // (Ped, i32 slot, f32 val) -> void (4 -> 0)
inline constexpr uint64_t SPECIAL_ABILITY_ACTIVATE                = 0xD4EA5753445EBFF9ULL; // (Ped, i32 slot) -> void (3 -> 0)
inline constexpr uint64_t SPECIAL_ABILITY_DEACTIVATE              = 0x10FE878A519C8447ULL; // (Ped, i32 slot, b p2) -> void (4 -> 0)
inline constexpr uint64_t GET_ATTRIBUTE_RANK                      = 0xD6FBF21F5B371DC1ULL; // (Ped, i32 attrIdx) -> i32 (3 -> 1)
inline constexpr uint64_t SET_ATTRIBUTE_BASE_RANK                 = 0xA2B82B1AA25ED1FDULL; // (Ped, i32 attrIdx, i32 rank) -> void (4 -> 0)
inline constexpr uint64_t SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT      = 0x89BDC75BE9528797ULL; // (Ped, i32 attrIdx) -> void (3 -> 0)

// Binary-verified 1.0.2.1 Story Character Attributes & Stats (Training Levels & Fitness)
// Attribution (MIT License): ACDevkit/Kerosene (src/training_data.cpp).
inline constexpr uint64_t GET_PLAYER_ID_FROM_PLAYER_CHARACTER_HASH = 0x0CDE8ACB5D22736DULL; // (u32 charHash) -> i32 charId (1 -> 1)
inline constexpr uint64_t GET_CHARACTER_STAT_VALUE                 = 0x5BEA2E0B99571F5AULL; // (i32 charId, i32 attrIdx) -> i32 (2 -> 1)
inline constexpr uint64_t SET_CHARACTER_STAT_VALUE                 = 0xC9441974E6FA0BD7ULL; // (i32 charId, i32 attrIdx, i32 rank) -> void (3 -> 0)
inline constexpr uint64_t STAT_ID_IS_VALID                         = 0xE368BC003B701E68ULL; // (const void* statId) -> b (1 -> 1)
inline constexpr uint64_t STAT_ID_GET_INT                          = 0x37FD10C1898043D5ULL; // (const void* statId, int64_t* out) -> b (2 -> 1)
inline constexpr uint64_t STAT_ID_SET_INT                          = 0x6A19A1115B220A20ULL; // (const void* statId, i32 val) -> void (2 -> 0)

// Binary-verified 1.0.2.1 Physics, Melee, Fire, Camera Shake & Looped Particle FX (Sandbox Toys)
// Attribution (MIT License): ACDevkit/Kerosene (src/sandbox.cpp).
inline constexpr uint64_t APPLY_FORCE_TO_ENTITY                    = 0xCCC0F63B0EA170A2ULL; // (Entity, i32, Vec3, Vec3, i32, 5x b) -> void (13 -> 0)
inline constexpr uint64_t IS_ENTITY_AN_OBJECT                      = 0x5C8A0210F5D85AB9ULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t IS_ENTITY_A_MISSION_ENTITY               = 0xB24B442EEC7E6F09ULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t IS_ENTITY_IN_AIR                         = 0xB68DFF497791C813ULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t IS_ENTITY_TOUCHING_ENTITY                = 0xB3C37BDC65DCFB59ULL; // (Entity, Entity) -> b (4 -> 1)
inline constexpr uint64_t SET_ENTITY_NO_COLLISION_ENTITY           = 0x7DDC3C721FC840F9ULL; // (Entity, Entity, b) -> void (5 -> 0)
inline constexpr uint64_t HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY        = 0xEEBC537984918413ULL; // (Entity, Entity, b, b) -> b (6 -> 1)
inline constexpr uint64_t CLEAR_ENTITY_LAST_DAMAGE_ENTITY          = 0xB23102F044E65382ULL; // (Entity) -> void (2 -> 0)
inline constexpr uint64_t GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS   = 0x4F1ED7B7E7660CD7ULL; // (Entity, Vec3) -> Vec3 (4 -> 2)
inline constexpr uint64_t IS_PED_IN_MELEE_COMBAT                   = 0xE152AEA6B1DF64D3ULL; // (Ped) -> b (2 -> 1)
inline constexpr uint64_t GET_MELEE_TARGET_FOR_PED                 = 0xED6802C6E75C1611ULL; // (Ped) -> Entity (2 -> 2)
inline constexpr uint64_t IS_PED_JUMPING                           = 0xFF5F4068312543A6ULL; // (Ped) -> b (2 -> 1)
inline constexpr uint64_t IS_ENTITY_IN_WATER                       = 0x53BB98DC221A3EDAULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t SET_PED_DESIRED_HEADING                  = 0xD557018F55A58131ULL; // (Ped, f32 radians) -> void (3 -> 0)
inline constexpr uint64_t APPLY_DAMAGE_TO_PED                      = 0x29C0E72B968EA831ULL; // (Ped, i32 dmg, i32 flags, Entity instigator, b, u32 weapon) -> void
inline constexpr uint64_t GET_PLAYER_TARGET_ENTITY                 = 0x6637598F5199C222ULL; // (i32 player, AlignedHandle* out) -> b (2 -> 1)
inline constexpr uint64_t CLEAR_PED_TASKS                          = 0xE9500D321E10C3EDULL; // (Ped, b, b) -> void (4 -> 0, second bool unread)
inline constexpr uint64_t TASK_FLY_TO_COORD                        = 0x6258DFBD29303D2AULL; // (Ped, f32, Vec3, b, b) -> void (7 -> 0)
inline constexpr uint64_t TASK_COMBAT_ANIMAL_CHARGE_PED            = 0x30660C9711C55BEBULL; // (Ped, Ped) -> void (4 -> 0)
inline constexpr uint64_t IS_PED_IN_ANY_VEHICLE                    = 0xE2DA35F466854298ULL; // (Ped, b, b, b) -> b (5 -> 1)
inline constexpr uint64_t IS_SCREEN_FADED_OUT                      = 0x20D007B80AB8D37FULL; // () -> b (0 -> 1)
inline constexpr uint64_t SHAKE_GAMEPLAY_CAM                       = 0xAFADFAD6264CE4B9ULL; // (u32 shakeHash, f32 amp) -> void (2 -> 0)
inline constexpr uint64_t START_SCRIPT_FIRE                        = 0xFBAFC777947C9E81ULL; // (Vec3, f32, u64, f32, i32) -> i32 (6 -> 1)
inline constexpr uint64_t START_ENTITY_FIRE                        = 0x5BB297DD3B238BE7ULL; // (Entity, f32, i32, i32) -> void (5 -> 0)
inline constexpr uint64_t STOP_ENTITY_FIRE                         = 0x3BF3E1677C6F8AE2ULL; // (Entity, b, b) -> void (4 -> 0)
inline constexpr uint64_t IS_ENTITY_ON_FIRE                        = 0x31DA83C1E4283C8EULL; // (Entity) -> b (2 -> 1)
inline constexpr uint64_t HAS_NAMED_PTFX_ASSET_LOADED              = 0x6EC70A299A448D0DULL; // (u32 assetHash) -> b (1 -> 1)
inline constexpr uint64_t REQUEST_NAMED_PTFX_ASSET                 = 0x43F2B1700D4DCAC4ULL; // (u32 assetHash) -> void (1 -> 0)
inline constexpr uint64_t USE_PARTICLE_FX_ASSET                    = 0x3DCB22ED5EF24F80ULL; // (u32 assetHash) -> void (1 -> 0)
inline constexpr uint64_t START_PTFX_LOOPED_AT_COORD               = 0x98DF1D7AC33CD18CULL; // (u32 fx, Vec3 pos, Vec3 rot, f32 scale, 4x b, i32) -> i32 (11 -> 1)
inline constexpr uint64_t START_PTFX_LOOPED_ON_ENTITY              = 0x5841BD5608DDAE5FULL; // (u32 fx, Entity, Vec3 off, Vec3 rot, f32 scale, 4x b, i32) -> i32 (13 -> 1)
inline constexpr uint64_t SET_PARTICLE_FX_LOOPED_OFFSETS           = 0x36B017C42C5B56A0ULL; // (i32 handle, Vec3 pos, Vec3 rot) -> void (5 -> 0)
inline constexpr uint64_t DOES_PARTICLE_FX_LOOPED_EXIST            = 0x9E1770D5622A500AULL; // (i32 handle) -> b (1 -> 1)
inline constexpr uint64_t STOP_PARTICLE_FX_LOOPED                  = 0xF774ECC4DD68F0C5ULL; // (i32 handle, b) -> void (2 -> 0)
inline constexpr uint64_t REMOVE_PARTICLE_FX                       = 0x863676D6BA6A670AULL; // (i32 handle, b) -> void (2 -> 0)
inline constexpr uint64_t DRAW_LIGHT_WITH_RANGE                    = 0xF206D80B2D261FB3ULL; // (Vec3, i32 r, i32 g, i32 b, f32 range, f32 intensity) -> void (7 -> 0)

// Binary-verified 1.0.2.1 Script Engine & Mission Launch / Thread Management
inline constexpr uint64_t SET_MISSION_FLAG                                = 0x37A6A63FE57FA549ULL; // (b) -> void (1 -> 0, RVA 0x03E90DF0)
inline constexpr uint64_t START_NEW_SCRIPT_WITH_NAME_HASH                 = 0x5ACCC56D14E3983CULL; // (u32 scriptHash, u64 managedArgsObj, u32 entryHash) -> u32 (3 -> 1)
inline constexpr uint64_t SET_PROGRAM_GUID_FOR_THREAD                     = 0x2387008DF9672C78ULL; // (i32 tid, NativeHandle guidLoHi, u32 missionId) -> void (4 -> 0)
inline constexpr uint64_t SETUP_SCRIPT_THREAD_PAUSED                      = 0x16D61BD21189FA24ULL; // (i32 tid, b paused) -> void (2 -> 0)
inline constexpr uint64_t DOES_SCRIPT_EXIST                               = 0xA30F4C78C1697E9DULL; // (u32 scriptHash) -> b (1 -> 1)
inline constexpr uint64_t DOES_SCRIPT_WITH_NAME_HASH_EXIST                = 0x609D7D7B5CB1768BULL; // (u32 scriptHash) -> b (1 -> 1)
inline constexpr uint64_t HAS_SCRIPT_WITH_NAME_HASH_LOADED                = 0xBB37C9E0E033A2A5ULL; // (u32 scriptHash) -> b (1 -> 1)
inline constexpr uint64_t REQUEST_SCRIPT_WITH_NAME_HASH_ASYNC             = 0xC1D326E309B1F532ULL; // (u32 scriptHash, u64 cb0, i32 resId0) -> u64 (3 -> 1)
inline constexpr uint64_t SET_SCRIPT_WITH_NAME_HASH_AS_NO_LONGER_NEEDED   = 0x9837C9E1AF8DC5EAULL; // (u32 scriptHash) -> void (1 -> 0)
inline constexpr uint64_t IS_THREAD_ACTIVE                                = 0x27059BE8B91651C9ULL; // (i32 tid, b includeExiting) -> b (2 -> 1)
inline constexpr uint64_t REQUEST_THREAD_EXIT                             = 0xA8529B93821B9BCEULL; // (i32 tid) -> void (1 -> 0)
inline constexpr uint64_t TERMINATE_THREAD                                = 0xBF15E5AD7812AD51ULL; // (i32 tid) -> void (1 -> 0)
inline constexpr uint64_t GET_NAME_OF_SCRIPT_WITH_THIS_ID                 = 0xCA4D7C2F8DB34762ULL; // (i32 tid) -> u32 scriptHash (1 -> 1)
inline constexpr uint64_t SCRIPT_THREAD_ITERATOR_RESET                    = 0x232797B2C6C7D147ULL; // () -> void (0 -> 0)
inline constexpr uint64_t SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID       = 0x817C8283C31C04E9ULL; // () -> i32 (0 -> 1)

} // namespace hash

// Binary-verified VI Xbox Series 1.0.2.1 ePedScriptConfigFlags (0..1115, .data:0x06DD5BB0).
// NEVER pass V ped config flag IDs — flag IDs were renumbered (and some inverted) in 1.0.2.1.
namespace ped_config_flag {
inline constexpr int32_t DISABLE_EXIT_THROUGH_WINDSCREEN       = 6;   // PCF_DisableExitThroughWindscreen (0xC65DF32A): true = seatbelt ON (inverted vs V 32)
inline constexpr int32_t DONT_INFLUENCE_WANTED_LEVEL           = 7;   // PCF_DontInfluenceWantedLevel (0xB2080C90, stops cop/SWAT bodyguards reporting player)
inline constexpr int32_t KEEP_RELATIONSHIP_GROUP_AFTER_CLEANUP = 31;  // PCF_KeepRelationshipGroupAfterCleanUp (bodyguards)
inline constexpr int32_t CAN_ATTACK_FRIENDLY                   = 33;  // PCF_CanAttackFriendly (0x20C49C00, false = never attack player)
inline constexpr int32_t DONT_ENTER_VEHICLES_IN_PLAYERS_GROUP  = 41;  // PCF_DontEnterVehiclesInPlayersGroup (0x65D96BEC, false = ride with player)
inline constexpr int32_t LAW_WILL_ONLY_ATTACK_IF_WANTED        = 50;  // PCF_LawWillOnlyAttackIfPlayerIsWanted (0x886B5D90)
inline constexpr int32_t DISABLE_EXPLOSION_REACTIONS           = 59;  // PCF_DisableExplosionReactions (0x88B9AC1C)
inline constexpr int32_t PREVENT_AUTO_SHUFFLE_TO_DRIVERS_SEAT  = 51;  // PCF_PreventAutoShuffleToDriversSeat (0xB4330555, was 184 in V)
inline constexpr int32_t NO_CRITICAL_HITS                      = 209; // PCF_NoCriticalHits (0xC897B948, replaces removed SET_PED_SUFFERS_CRITICAL_HITS)
inline constexpr int32_t DROWNS_IN_WATER                       = 211; // PCF_DrownsInWater (0xBFDE5149, false = never drown, true = default)
inline constexpr int32_t NEVER_LEAVES_GROUP                    = 222; // PCF_NeverLeavesGroup (0xB0EEFEF6, replaces removed SET_PED_NEVER_LEAVES_GROUP)
inline constexpr int32_t INFINITE_STAMINA                      = 540; // PCF_InfiniteStamina (0xB8BC3E42, single-flag infinite stamina)
} // namespace ped_config_flag

// Binary-verified VI Xbox Series 1.0.2.1 JOAAT32 blip style & HUD color hashes.
namespace blip_const {
inline constexpr uint32_t STYLE_DEBUG_PINK = 0x9A7FB0BFu; // BLIP_STYLE_DEBUG_PINK (BlipMgr::CreateBlip @ 0x03B44BDF)
inline constexpr uint32_t COLOR_WHITE      = 0x41DD2EAFu; // COLOR_WHITE (HudColorMgr::GetColorByHash)
inline constexpr uint32_t COLOR_YELLOW     = 0x96085F9Cu; // COLOR_YELLOW (HudColorMgr::GetColorByHash)
inline constexpr uint32_t COLOR_RED        = 0x333FC632u; // COLOR_RED (.rdata:0x0678800E)
} // namespace blip_const

// Case-insensitive 32-bit Jenkins One-At-A-Time hash (weather, outfit & weaponspec_* keys).
[[nodiscard]] constexpr uint32_t joaat32(std::string_view text) noexcept {
    uint32_t h = 0u;
    for (unsigned char ch : text) {
        if (ch >= 'A' && ch <= 'Z') {
            ch = static_cast<unsigned char>(ch + ('a' - 'A'));
        }
        h += ch;
        h += (h << 10);
        h ^= (h >> 6);
    }
    h += (h << 3);
    h ^= (h >> 11);
    h += (h << 15);
    return h;
}

// Case-insensitive 64-bit MurmurHash3_x64_128 (seed 0, low 64 bits) used by
// VI 1.0.2.1 CModelInfo::GetBaseModelInfoFromHashKey for vehicles/peds/objects.
// The SDK's copy, so the menu folds names like the game does (A-Z to a-z and '\\' to '/').
// Not constexpr, like the menu's old copy: tests compare it in plain ifs, which MSVC would
// flag as constant conditions (C4127).
[[nodiscard]] inline uint64_t model_hash64(std::string_view text) noexcept {
    return vise::game::model_hash64(text);
}

// 16-byte aligned vector buffer required by native out-pointers that store via vmovaps
// (such as GET_SHAPE_TEST_RESULT, GET_GROUND_Z_AND_NORMAL, and PATH::GET_CLOSEST_VEHICLE_NODE_WITH_HEADING).
struct alignas(16) AlignedVec3 {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float w = 0.0f;

    [[nodiscard]] vise::Vec3 to_vec3() const noexcept { return {x, y, z}; }
};
static_assert(alignof(AlignedVec3) == 16 && sizeof(AlignedVec3) == 16,
              "AlignedVec3 must be 16-byte aligned for native vmovaps out-pointers");

// 16-byte aligned handle buffer required by PED::DELETE_PED / ENTITY::DELETE_ENTITY
// which zero 16 bytes via vmovups xmmword ptr [rsi], xmm0.
struct alignas(16) AlignedHandle {
    uint64_t lo = 0u;
    uint64_t hi = 0u;

    AlignedHandle() = default;
    explicit AlignedHandle(vise::NativeHandle h) noexcept : lo(h.lo), hi(h.hi) {}
    [[nodiscard]] vise::NativeHandle to_handle() const noexcept { return {lo, hi}; }
};
static_assert(alignof(AlignedHandle) == 16 && sizeof(AlignedHandle) == 16,
              "AlignedHandle must be 16-byte aligned for 16B DELETE_PED zeroing");

class Invoker {
public:
    void bind(const vise_host_api_v1* host) noexcept {
        host_ = host;
        end_frame();
    }

    // One script tick's memo of a few pure reads (see memo_read()): the tick
    // asks for the player ped, its vehicle and whether they exist many times
    // over, and the world does not move during a tick. Only between
    // begin_frame() and end_frame(), and only on the thread that began it;
    // every other native through this invoker empties it, since that call may
    // have changed what the reads return. Outside a frame nothing is kept.
    void begin_frame() noexcept {
        memo_on_.store(false, std::memory_order_relaxed);
        memo_used_ = 0u;
        memo_thread_.store(std::this_thread::get_id(), std::memory_order_relaxed);
        memo_on_.store(true, std::memory_order_release);
    }
    void end_frame() noexcept {
        memo_on_.store(false, std::memory_order_release);
    }
    [[nodiscard]] uint32_t memo_hits() const noexcept { return memo_hits_; }

    // Reads the tick makes every frame between the memo's reads. Reading
    // changes nothing, so they leave the memo as it is (they are not kept).
    [[nodiscard]] static constexpr bool keeps_memo(uint64_t native_hash) noexcept {
        return native_hash == hash::GET_ENTITY_COORDS || native_hash == hash::GET_ENTITY_HEADING ||
               native_hash == hash::GET_ENTITY_SPEED || native_hash == hash::GET_ENTITY_SPEED_VECTOR ||
               native_hash == hash::TRY_GET_VEHICLE_CONTROL_INPUT_VALUE ||
               native_hash == hash::GET_VEHICLE_ENVEFF_SCALE ||
               native_hash == hash::IS_PED_SHOOTING || native_hash == hash::GET_ENTITY_MODEL ||
               native_hash == hash::GET_FRAME_TIME || native_hash == hash::GET_FRAME_COUNT;
    }

    [[nodiscard]] static constexpr bool memo_read(uint64_t native_hash) noexcept {
        return native_hash == hash::GET_PLAYER_PED || native_hash == hash::PLAYER_PED_ID ||
               native_hash == hash::DOES_ENTITY_EXIST || native_hash == hash::GET_VEHICLE_PED_IS_USING;
    }

    [[nodiscard]] bool ready() const noexcept {
        return host_ != nullptr && vise::Host(host_).has_natives();
    }

    template <typename T>
    static void push_arg(vise::NativeCall& call, const T& value) noexcept {
        using V = std::decay_t<T>;
        if constexpr (std::is_same_v<V, vise::NativeHandle>) {
            call.push_handle(value);
        } else if constexpr (std::is_same_v<V, vise::Vec3>) {
            call.push_vec3(value);
        } else if constexpr (std::is_same_v<V, bool>) {
            call.push_bool(value);
        } else if constexpr (std::is_same_v<V, float>) {
            call.push_f32(value);
        } else if constexpr (std::is_same_v<V, int32_t>) {
            call.push_i32(value);
        } else if constexpr (std::is_same_v<V, uint32_t>) {
            call.push_u32(value);
        } else if constexpr (std::is_same_v<V, uint64_t>) {
            call.push_u64(value);
        } else if constexpr (std::is_pointer_v<V>) {
            call.push_u64(static_cast<uint64_t>(reinterpret_cast<uintptr_t>(value)));
        } else {
            static_assert(!sizeof(V), "Unsupported native argument type");
        }
    }

    template <typename Ret, typename... Args>
    Ret call(uint64_t native_hash, const Args&... args) const noexcept {
        if (!ready()) {
            if constexpr (!std::is_void_v<Ret>) {
                return Ret{};
            } else {
                return;
            }
        }
        vise::NativeCall nc{};
        (push_arg(nc, args), ...);
        if (!invoke_memo(native_hash, nc)) {
            if constexpr (!std::is_void_v<Ret>) {
                return Ret{};
            } else {
                return;
            }
        }
        if constexpr (std::is_void_v<Ret>) {
            return;
        } else if constexpr (std::is_same_v<Ret, bool>) {
            return nc.return_bool();
        } else if constexpr (std::is_same_v<Ret, int32_t>) {
            return nc.return_i32();
        } else if constexpr (std::is_same_v<Ret, uint32_t>) {
            return static_cast<uint32_t>(nc.return_u64());
        } else if constexpr (std::is_same_v<Ret, int64_t>) {
            return static_cast<int64_t>(nc.return_u64());
        } else if constexpr (std::is_same_v<Ret, uint64_t>) {
            return nc.return_u64();
        } else if constexpr (std::is_same_v<Ret, float>) {
            return nc.return_f32();
        } else if constexpr (std::is_same_v<Ret, vise::NativeHandle>) {
            return nc.return_handle();
        } else if constexpr (std::is_same_v<Ret, vise::Vec3>) {
            return nc.return_vec3();
        } else {
            static_assert(!sizeof(Ret), "Unsupported native return type");
        }
    }

    bool call_raw(uint64_t native_hash, vise::NativeCall& nc) const noexcept {
        if (!ready()) {
            return false;
        }
        return invoke_memo(native_hash, nc);
    }

private:
    static constexpr uint32_t kMemoSlots = 16u;
    static constexpr uint32_t kMemoMaxCells = 4u;

    struct MemoEntry {
        uint64_t hash = 0u;
        uint32_t arg_count = 0u;
        uint32_t return_count = 0u;
        std::array<uint64_t, kMemoMaxCells> args{};
        std::array<uint64_t, VISE_NATIVE_MAX_RETURNS> returns{};
    };

    bool invoke_memo(uint64_t native_hash, vise::NativeCall& nc) const noexcept {
        // Another thread (or no frame) never reads or touches the memo.
        if (!memo_on_.load(std::memory_order_acquire) ||
            memo_thread_.load(std::memory_order_relaxed) != std::this_thread::get_id()) {
            return vise::Host(host_).invoke_native(native_hash, nc) == VISE_OK;
        }
        auto& ctx = nc.ctx;
        if (memo_read(native_hash) && ctx.arg_count <= kMemoMaxCells) {
            for (uint32_t i = 0u; i < memo_used_; ++i) {
                const MemoEntry& e = memo_[i];
                if (e.hash == native_hash && e.arg_count == ctx.arg_count &&
                    std::equal(e.args.begin(), e.args.begin() + e.arg_count, ctx.args)) {
                    ctx.return_count = e.return_count;
                    std::copy(e.returns.begin(), e.returns.end(), ctx.returns);
                    ++memo_hits_;
                    return true;
                }
            }
            if (vise::Host(host_).invoke_native(native_hash, nc) != VISE_OK)
                return false;
            if (memo_used_ < kMemoSlots && ctx.return_count <= VISE_NATIVE_MAX_RETURNS) {
                MemoEntry& e = memo_[memo_used_++];
                e.hash = native_hash;
                e.arg_count = ctx.arg_count;
                e.return_count = ctx.return_count;
                std::copy(ctx.args, ctx.args + ctx.arg_count, e.args.begin());
                std::copy(ctx.returns, ctx.returns + VISE_NATIVE_MAX_RETURNS, e.returns.begin());
            }
            return true;
        }
        // Anything else may change the world the memo describes.
        if (!keeps_memo(native_hash))
            memo_used_ = 0u;
        return vise::Host(host_).invoke_native(native_hash, nc) == VISE_OK;
    }

    const vise_host_api_v1* host_ = nullptr;
    std::atomic<bool> memo_on_{false};
    std::atomic<std::thread::id> memo_thread_{};
    mutable uint32_t memo_used_ = 0u;
    mutable uint32_t memo_hits_ = 0u;
    mutable std::array<MemoEntry, kMemoSlots> memo_{};
};

// ---------------------------------------------------------------------------
// Binary-verified 1.0.2.1 cell-aligned wrapper helpers
// ---------------------------------------------------------------------------

[[nodiscard]] constexpr bool is_valid_outfit_collection(uint32_t coll) noexcept {
    return (coll & 0xFFFFu) != 0xFFFFu;
}

[[nodiscard]] constexpr uint64_t pack_outfit_item_pair(uint32_t item_or_kit_hash,
                                                       uint32_t variant_hash = 0u) noexcept {
    return (static_cast<uint64_t>(variant_hash) << 32u) | static_cast<uint64_t>(item_or_kit_hash);
}

// OBJECT::CREATE_OBJECT (10 cells, mandatory UNREAD padding at +0x28, scriptResId = 0).
[[nodiscard]] inline uint64_t create_object_async(const Invoker& inv,
                                                  uint64_t model_hash64,
                                                  vise::Vec3 pos,
                                                  bool force_object = false,
                                                  uint32_t flags = 0u) noexcept {
    return inv.call<uint64_t>(
        hash::CREATE_OBJECT,
        model_hash64,
        pos,
        false,                  // +0x18 bNet
        false,                  // +0x20 bHost
        uint64_t{0},            // +0x28 MANDATORY UNREAD padding cell 5
        force_object,           // +0x30 bForceObj
        flags,                  // +0x38 u32 flags
        uint64_t{0},            // +0x40 cbHandle
        static_cast<int32_t>(0) // +0x48 scriptResourceId = 0 (NEVER -1!)
    );
}

// OBJECT::CREATE_OBJECT_NO_OFFSET (11 cells, mandatory UNREAD padding at +0x28, scriptResId = 0).
[[nodiscard]] inline uint64_t create_object_no_offset_async(const Invoker& inv,
                                                            uint64_t model_hash64,
                                                            vise::Vec3 pos,
                                                            bool dynamic = false,
                                                            bool force_object = false,
                                                            uint32_t flags = 0u) noexcept {
    return inv.call<uint64_t>(
        hash::CREATE_OBJECT_NO_OFFSET,
        model_hash64,
        pos,
        false,                  // +0x18 bNet
        false,                  // +0x20 bHost
        uint64_t{0},            // +0x28 MANDATORY UNREAD padding cell 5
        dynamic,                // +0x30 bDynamic
        force_object,           // +0x38 bForceObj
        flags,                  // +0x40 u32 flags
        uint64_t{0},            // +0x48 cbHandle
        static_cast<int32_t>(0) // +0x50 scriptResourceId = 0 (NEVER -1!)
    );
}

// OBJECT::GET_CLOSEST_OBJECT_OF_TYPE (6 cells, mandatory UNREAD padding at +0x20).
[[nodiscard]] inline vise::NativeHandle get_closest_object_of_type(const Invoker& inv,
                                                                   vise::Vec3 pos,
                                                                   float radius,
                                                                   uint64_t model_hash64,
                                                                   bool is_mission = false) noexcept {
    return inv.call<vise::NativeHandle>(
        hash::GET_CLOSEST_OBJECT_OF_TYPE,
        pos,
        radius,
        model_hash64,
        uint64_t{0}, // +0x20 MANDATORY UNREAD padding cell 4
        is_mission);
}

// OBJECT::DELETE_OBJECT (1 cell, zeroes 16 bytes via vmovups — always pass alignas(16) AlignedHandle*).
inline void delete_object_safe(const Invoker& inv, vise::NativeHandle object_handle) noexcept {
    if (!object_handle.valid()) {
        return;
    }
    AlignedHandle aligned(object_handle);
    inv.call<void>(hash::DELETE_OBJECT, &aligned);
}

// PED::DELETE_PED (1 cell, zeroes 16 bytes via vmovups — always pass alignas(16) AlignedHandle*).
inline void delete_ped_safe(const Invoker& inv, vise::NativeHandle ped_handle) noexcept {
    if (!ped_handle.valid()) {
        return;
    }
    AlignedHandle aligned(ped_handle);
    inv.call<void>(hash::DELETE_PED, &aligned);
}

// VEHICLE::DELETE_VEHICLE (1 cell, zeroes 16 bytes via vmovups — always pass alignas(16) AlignedHandle*).
inline void delete_vehicle_safe(const Invoker& inv, vise::NativeHandle vehicle_handle) noexcept {
    if (!vehicle_handle.valid()) {
        return;
    }
    AlignedHandle aligned(vehicle_handle);
    inv.call<void>(hash::DELETE_VEHICLE, &aligned);
}

// ENTITY::DELETE_ENTITY (1 cell, zeroes 16 bytes via vmovups — always pass alignas(16) AlignedHandle*).
inline void delete_entity_safe(const Invoker& inv, vise::NativeHandle entity_handle) noexcept {
    if (!entity_handle.valid()) {
        return;
    }
    AlignedHandle aligned(entity_handle);
    inv.call<void>(hash::DELETE_ENTITY, &aligned);
}

// ENTITY::ATTACH_ENTITY_TO_ENTITY (14 cells, 0 padding, rot_offset_rad in RADIANS!).
inline void attach_entity_to_entity_rad(const Invoker& inv,
                                        vise::NativeHandle entity1,
                                        vise::NativeHandle entity2,
                                        int32_t bone_index,
                                        vise::Vec3 pos_offset,
                                        vise::Vec3 rot_offset_rad,
                                        bool soft_pinning = false,
                                        bool collision = false,
                                        bool is_ped = false,
                                        int32_t rot_order = 2) noexcept {
    inv.call<void>(
        hash::ATTACH_ENTITY_TO_ENTITY,
        entity1,
        entity2,
        bone_index,
        pos_offset,
        rot_offset_rad,
        false,        // +0x48 bP5
        soft_pinning, // +0x50 bSoftPin
        collision,    // +0x58 bCollision
        is_ped,       // +0x60 bIsPed
        rot_order);   // +0x68 rotOrder
}

// PED::KNOCK_OFF_PED_PROP (6 cells, mandatory UNREAD padding at +0x10).
inline void knock_off_ped_prop_safe(const Invoker& inv,
                                    vise::NativeHandle ped,
                                    bool hat,
                                    bool glasses,
                                    bool helmet) noexcept {
    inv.call<void>(
        hash::KNOCK_OFF_PED_PROP,
        ped,
        uint64_t{0}, // +0x10 MANDATORY UNREAD padding cell 2
        hat,
        glasses,
        helmet);
}

// MISC::_GET_DEFAULT_OUTFIT_COLLECTION_FOR_PERSCHAR (3 cells, non-null u32* required!).
[[nodiscard]] inline uint32_t get_default_outfit_collection_for_perschar(const Invoker& inv,
                                                                         uint32_t perschar_hash,
                                                                         uint32_t sub_key = 0u,
                                                                         uint32_t* out_ctx = nullptr) noexcept {
    uint32_t local_ctx = 0u;
    uint32_t* ctx_ptr = (out_ctx != nullptr) ? out_ctx : &local_ctx;
    return inv.call<uint32_t>(hash::GET_DEFAULT_OUTFIT_COLL_PERSCHAR, perschar_hash, sub_key, ctx_ptr);
}

// MAP::BLIP_ADD_FOR_COORDS (3 cells: u32 styleHash, packed 16B Vec3 -> 4B i32 blipHandle).
[[nodiscard]] inline int32_t add_blip_for_coords(const Invoker& inv,
                                                 vise::Vec3 pos,
                                                 uint32_t style_hash = blip_const::STYLE_DEBUG_PINK) noexcept {
    if (!inv.ready()) {
        return 0;
    }
    return inv.call<int32_t>(hash::BLIP_ADD_FOR_COORDS, style_hash, pos);
}

// MAP::BLIP_ADD_FOR_ENTITY (8 cells: u32 styleHash, 16B Entity, i32 p2, i32 p3, 16B Vec3 offset, BOOL p5 -> 4B i32).
[[nodiscard]] inline int32_t add_blip_for_entity(const Invoker& inv,
                                                 vise::NativeHandle entity,
                                                 uint32_t style_hash = blip_const::STYLE_DEBUG_PINK) noexcept {
    if (!inv.ready() || !entity.valid()) {
        return 0;
    }
    return inv.call<int32_t>(
        hash::BLIP_ADD_FOR_ENTITY,
        style_hash,
        entity,
        static_cast<int32_t>(0),
        static_cast<int32_t>(0),
        vise::Vec3{0.0f, 0.0f, 0.0f},
        false);
}

// MAP::REMOVE_BLIP (1 cell: i32* blipHandlePtr; reads 4B dword, unregisters resType 0x10, zeroes 4B dword).
inline void remove_blip_safe(const Invoker& inv, int32_t& blip_handle) noexcept {
    if (blip_handle == 0) {
        return;
    }
    if (inv.ready() && inv.call<bool>(hash::DOES_BLIP_EXIST, blip_handle)) {
        inv.call<void>(hash::REMOVE_BLIP, &blip_handle);
    }
    blip_handle = 0;
}

} // namespace vise_menu::natives
