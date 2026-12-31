#pragma once

#include <vise/code_locator.hpp>

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

struct PeIdentity {
    uint16_t machine = 0;
    uint32_t image_size = 0;
    uint32_t coff_timestamp = 0;
    std::string sha256;
};

struct ScriptTickHook {
    uint32_t rva = 0;
    std::vector<uint8_t> prologue;
    uint32_t patch_len = 0;
};

// A game function, called on the script thread, that returns the running
// script's resource container, or null when that script has none. Natives
// such as ITEMSETS::CREATE_ITEMSET dereference that container, so when the
// profile names this function the live tick waits for a script that has one.
// The prologue bytes are checked before the function is ever called.
// Instead of rva and prologue, `locate` can give code patterns (see
// vise/code_locator.hpp) with a step named "function"; VISE then finds the
// function in the running game and the pattern stands in for the prologue.
struct ScriptContextProbe {
    uint32_t rva = 0;
    std::vector<uint8_t> prologue;
    std::vector<LocatorStep> locate;
};

// The step of hooks.script_context.locate that gives the function.
inline constexpr std::string_view script_context_locate_step = "function";

// Bytes the game's code must hold at `rva` before VISE relies on it.
struct CodeCheck {
    uint32_t rva = 0;
    std::vector<uint8_t> bytes;
};

// What VISE::_SHOW_HINT needs to show the game's own hint box (HUD message
// type 7: the box that explains something new, with a title and a body).
// VISE builds the message the way the game's _PLAY_HUD_MESSAGE_07 handler
// does, with its own text in place of a script's localized labels, and posts
// it under the lock that handler holds. `native_lock`, `vtable` and `vtable2`
// are data; the rest are functions. `code_checks` pin the game code that uses
// these addresses: VISE offers the native only when every check matches.
// Instead of addresses and code checks, `locate` can give code patterns (see
// vise/code_locator.hpp) with a step named after each address field; VISE then
// finds the addresses in the running game, and the patterns stand in for the
// code checks.
struct HudHintHook {
    uint32_t native_lock = 0;
    uint32_t lock = 0;
    uint32_t unlock = 0;
    uint32_t message_manager = 0;
    uint32_t allocate = 0;
    uint32_t base_init = 0;
    uint32_t part_init = 0;
    uint32_t set_string = 0;
    uint32_t post = 0;
    uint32_t vtable = 0;
    uint32_t vtable2 = 0;
    std::vector<CodeCheck> code_checks;
    std::vector<LocatorStep> locate;
};

// What VISE::_SET_INTERACTION_PROMPT_TEXT needs to give a game interaction a
// prompt with a mod's own words: the lock the game's
// PLAYER::_SET_PLAYER_ACTION_PROMPT_LABEL_TEXT handler holds (`native_lock`,
// data; `lock`, `unlock`) and the game function that handler ends in
// (`set_text`: interaction id and a C string). Given only as code patterns:
// `locate` (see vise/code_locator.hpp) needs a step named after each field,
// and VISE fills the fields in from the running game.
struct InteractionTextHook {
    uint32_t native_lock = 0;
    uint32_t lock = 0;
    uint32_t unlock = 0;
    uint32_t set_text = 0;
    std::vector<LocatorStep> locate;
};

// What VISE::_SET_TEXT_LABEL and VISE::_CLEAR_TEXT_LABEL need to change the
// words of a game text label: the lock the game holds while it looks a label
// up (`text_lock`, data; `lock`, `unlock`), the lookup that returns a label's
// text entry (`find_entry`), and the plain text entry's "get words" method
// (`get_words`), which tells that entry type apart from others. Given only as
// code patterns: `locate` (see vise/code_locator.hpp) needs a step named after
// each field, and VISE fills the fields in from the running game.
struct TextLabelsHook {
    uint32_t text_lock = 0;
    uint32_t lock = 0;
    uint32_t unlock = 0;
    uint32_t find_entry = 0;
    uint32_t get_words = 0;
    std::vector<LocatorStep> locate;
};

// What VISE::_ADD_TEXT_MESSAGE needs to add a message to a phone thread: the
// engine's text message tables (`tables`, data: a pointer to them), the script
// heap (`array_type`, the type every script array starts with; `heap_base`,
// `young_base` and `card_table`, data: pointers the game's write barrier
// reads; `heaps`, data: the heap objects), and the script runtime's functions
// that make a heap the current one and give it back (`enter_heap`,
// `leave_heap`), that take and give back the current heap's lock (`lock_heap`,
// `unlock_heap`) and that make a new array or object (`new_array`,
// `new_object`). Given only as code
// patterns: `locate` (see vise/code_locator.hpp) needs a step named after each
// field, and VISE fills the fields in from the running game.
struct TextMessagesHook {
    uint32_t tables = 0;
    uint32_t array_type = 0;
    uint32_t heap_base = 0;
    uint32_t young_base = 0;
    uint32_t card_table = 0;
    uint32_t heaps = 0;
    uint32_t enter_heap = 0;
    uint32_t leave_heap = 0;
    uint32_t new_array = 0;
    uint32_t new_object = 0;
    uint32_t lock_heap = 0;
    uint32_t unlock_heap = 0;
    std::vector<LocatorStep> locate;
};

// What VISE::_LOAD_OUTFIT_COLLECTION needs to load the look of an outfit
// collection: the game function a collection's load ends in (`request`:
// collection, owner, two callback delegates; returns whether the load was
// taken). Given only as code patterns: `locate` (see vise/code_locator.hpp)
// needs a step named `request`, and VISE fills the field in from the running
// game.
struct OutfitCollectionsHook {
    uint32_t request = 0;
    std::vector<LocatorStep> locate;
};

// What VISE::_REQUEST_MODEL_OUTFIT needs to load one of a ped model's
// outfits: the game function that gives a model's list of outfits
// (`outfits`), the one that makes the id of one of them (`outfit_id`), and the
// one that asks for an outfit by its id (`request`: out, id, owner, context,
// two callback delegates). Given only as code patterns: `locate` (see
// vise/code_locator.hpp) needs steps of those three names, and VISE fills the
// fields in from the running game.
struct ModelOutfitsHook {
    uint32_t outfits = 0;
    uint32_t outfit_id = 0;
    uint32_t request = 0;
    std::vector<LocatorStep> locate;
};

// What VISE::_GET_OUTFIT_COLLECTION_ITEM needs to read an outfit collection's
// items: the lock the game holds while it uses a collection record (`lock`,
// data), the functions that take and drop that lock (`enter`, `leave`), and
// the one that gives the record of a collection handle (`record`). Given only
// as code patterns: `locate` (see vise/code_locator.hpp) needs steps of those
// four names, and VISE fills the fields in from the running game.
struct OutfitItemsHook {
    uint32_t lock = 0;
    uint32_t enter = 0;
    uint32_t leave = 0;
    uint32_t record = 0;
    std::vector<LocatorStep> locate;
};

// What VISE::_CREATE_VEHICLE needs to put a vehicle in the world: the game
// function its create queue takes requests through (`submit`: request,
// callbacks, status; returns the request id). Given only as code patterns:
// `locate` (see vise/code_locator.hpp) needs a step named `submit`, and VISE
// fills the field in from the running game.
struct VehicleCreateHook {
    uint32_t submit = 0;
    std::vector<LocatorStep> locate;
};

// The byte whose bit 0 asks the game's watchdog thread to stop (see
// vise/game_watchdog.hpp). Given only as code patterns: `locate` (see
// vise/code_locator.hpp) needs a step named "quit_flag", and VISE fills
// `quit_flag` in from the running game. Located only when vise.ini sets
// stop_game_watchdog.
struct GameWatchdogHook {
    uint32_t quit_flag = 0;
    std::vector<LocatorStep> locate;
};

struct ObjectiveTextHook {
    uint32_t native_lock = 0;
    uint32_t lock = 0;
    uint32_t unlock = 0;
    uint32_t manager = 0;
    uint32_t set_text = 0;
    uint32_t print = 0;
    uint32_t clear = 0;
    std::vector<LocatorStep> locate;
};

// What VISE::_SET_TIMECYCLE_VAR_OVERRIDE, VISE::_CLEAR_TIMECYCLE_VAR_OVERRIDE
// and VISE::_GET_TIMECYCLE_VAR need to hold a timecycle variable at a mod's
// value: the game function that applies the timecycle modifiers each frame
// (`update`, hooked with a vise::core::NearHook), the frame's array of
// variables (`frame`, data), and the game's table of variable names (`names`,
// data: a pointer to the table; `name_count`, data: its 16-bit entry count).
// Given only as code patterns: `locate` (see vise/code_locator.hpp) needs a
// step named after each field, and VISE fills the fields in from the running
// game. `update_move_len` (5 to 16) is how many bytes at the start of `update`
// move to the hook's trampoline: whole instructions with no RIP-relative
// operand, which the "update" step's pattern must start with as literal bytes.
// `update_prologue` is filled in with those bytes when the fields are.
struct TimecycleVarsHook {
    uint32_t update = 0;
    uint32_t frame = 0;
    uint32_t names = 0;
    uint32_t name_count = 0;
    uint32_t update_move_len = 0;
    std::vector<uint8_t> update_prologue;
    std::vector<LocatorStep> locate;
};

// A native handler to watch: VISE hooks it (vise::core::NearHook) and writes
// each call's arguments, and the memory they point to, to vise.log. For
// reverse engineering only; the call itself is not changed. `prologue` pins the
// handler's first bytes (8 to 64 of them, and at least move_len); the first
// `move_len` (5 to 16) must be whole instructions with no RIP-relative operand.
// `name` is 1 to 128 bytes.
struct NativeWatchHook {
    std::string name;
    uint32_t rva = 0;
    std::vector<uint8_t> prologue;
    uint32_t move_len = 0;
};

struct Profile {
    std::string schema;
    std::string build;
    std::string executable;
    std::string sha256;
    uint32_t pe_image_size = 0;
    uint32_t coff_timestamp = 0;
    bool identity_verified = false;
    bool integration_verified = false;
    std::optional<std::string> adapter;
    std::vector<std::string> approved_runner_builds;
    std::vector<std::string> capabilities;
    std::string notes;
    std::vector<LocatorStep> ped_spawn;
    std::optional<ScriptTickHook> script_tick;
    std::optional<ScriptContextProbe> script_context;
    std::optional<HudHintHook> hud_hint;
    std::optional<InteractionTextHook> interaction_text;
    std::optional<TextLabelsHook> text_labels;
    std::optional<TextMessagesHook> text_messages;
    std::optional<OutfitCollectionsHook> outfit_collections;
    std::optional<ModelOutfitsHook> model_outfits;
    std::optional<OutfitItemsHook> outfit_items;
    std::optional<VehicleCreateHook> vehicle_create;
    std::optional<TimecycleVarsHook> timecycle_vars;
    std::optional<GameWatchdogHook> game_watchdog;
    std::optional<ObjectiveTextHook> objective_text;
    std::vector<NativeWatchHook> native_watch;
};

enum class ProfileError {
    none,
    io_error,
    json_syntax,
    invalid_schema,
    missing_field,
    invalid_field,
    unknown_field,
};

struct ProfileParseResult {
    ProfileError error = ProfileError::none;
    Profile profile{};
    std::string message;
};

ProfileParseResult parse_profile_json(std::string_view json_text);
ProfileParseResult load_profile_file(const std::filesystem::path& path);

bool is_profile_schema_filename(const std::filesystem::path& path);
bool is_native_map_filename(const std::filesystem::path& path);
bool is_json_schema_document(std::string_view json_text) noexcept;

struct LoadedProfileEntry {
    std::filesystem::path path;
    Profile profile{};
};

struct ProfileLoadFailure {
    std::filesystem::path path;
    ProfileError error = ProfileError::none;
    std::string message;
};

struct ProfileDirectoryLoadResult {
    bool directory_available = false;
    std::vector<LoadedProfileEntry> profiles;
    std::vector<std::filesystem::path> native_map_paths;
    std::vector<std::filesystem::path> skipped_schema_paths;
    std::vector<ProfileLoadFailure> failures;
};

ProfileDirectoryLoadResult load_profiles_from_directory(const std::filesystem::path& profiles_dir);

std::optional<PeIdentity> inspect_pe_header(std::span<const std::byte> image_bytes) noexcept;

enum class ProfileMatchStatus {
    matched,
    image_size_mismatch,
    timestamp_mismatch,
    sha256_mismatch,
};

struct ProfileMatchResult {
    ProfileMatchStatus status = ProfileMatchStatus::matched;
    bool integration_verified = false;
    std::string message;
};

ProfileMatchResult match_profile(const Profile& profile, const PeIdentity& identity);

} // namespace vise::core
