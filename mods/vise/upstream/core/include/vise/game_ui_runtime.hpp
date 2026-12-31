#ifndef VISE_GAME_UI_RUNTIME_HPP
#define VISE_GAME_UI_RUNTIME_HPP

// Core-side companion to the C ABI in <vise/game_ui.hpp>. Not part of the
// plugin ABI: only the core and its tests include this.

#include <vise/game_files.hpp>
#include <vise/game_ui.hpp>
#include <vise/kit_atlas.hpp>
#include <vise/unicode_glyph_atlas.hpp>
#include <vise/map_rows.hpp>
#include <vise/native_registry.hpp>

#include <array>
#include <atomic>
#include <bitset>
#include <chrono>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

namespace vise::core {

// The game's texture-set store (byte-checked before use, or fakes in tests).
// An index names a set in the store, or says that the key is a single UI
// picture's; a hold is a 64-byte object the game's script-resource code fills
// in and later gives back.
struct GameTextureSetCalls {
    // The key's index, or false when none was found or the look-up failed.
    bool (*find)(void* user, uint64_t key, uint32_t* out_index) = nullptr;
    // 1 loaded, 0 not loaded, < 0 the call failed.
    int32_t (*loaded)(void* user, uint64_t key, uint32_t index) = nullptr;
    // Asks the game to load the set or picture and keep it: fills in `object`.
    // 1 asked, 0 the game has no room for it (nothing is held), < 0 the call
    // failed.
    int32_t (*request)(void* user, uint64_t key, uint32_t index, void* object) = nullptr;
    // Gives the hold made by request back: 1 given back, 0 not tried (the hold
    // stays and may be given back later), < 0 the call faulted (the hold is
    // lost: never tried again).
    int32_t (*release)(void* user, void* object) = nullptr;
    void* user = nullptr;
};

#ifndef VISE_GAME_CALL
#  if defined(__linux__) && defined(__x86_64__)
#    define VISE_GAME_CALL __attribute__((ms_abi))
#  else
#    define VISE_GAME_CALL
#  endif
#endif

// The game functions and data the HUD and prompt paths use, at their
// addresses in the running game (or fakes, in tests).
struct GameUiGame {
    void* native_lock = nullptr;
    void (VISE_GAME_CALL *lock)(void*) = nullptr;
    void (VISE_GAME_CALL *unlock)(void*) = nullptr;
    void* (VISE_GAME_CALL *message_manager)() = nullptr;
    void* (VISE_GAME_CALL *allocate)(uint64_t) = nullptr;
    void (VISE_GAME_CALL *set_string)(void*, const char*) = nullptr;
    uint32_t (VISE_GAME_CALL *post)(void*, uint32_t, void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type0)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type1)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type3)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type4)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type6)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type7)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type8)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type11)(void*) = nullptr;
    void* (VISE_GAME_CALL *ctor_type12)(void*) = nullptr;
    void* (VISE_GAME_CALL *prompt_lookup)(int32_t handle) = nullptr;
    void (VISE_GAME_CALL *prompt_set_text)(void* prompt, uint32_t label_hash, const char* text) = nullptr;

    // Picture insertion (all byte-checked before use).
    void* picture_store = nullptr; // the TxdStore object, image_base + 0x4AB42E88
    void* (VISE_GAME_CALL *create_texture)(
        uint64_t name,
        const void* desc,
        uint32_t a3,
        uint32_t a4,
        const void* source,
        uint32_t flags,
        uint8_t a7,
        void* a8,
        uint64_t a9,
        void* existing) = nullptr;
    void* (VISE_GAME_CALL *make_dictionary)(void* dictionary) = nullptr;
    bool (VISE_GAME_CALL *add_texture)(void* dictionary, uint32_t texture_hash, void* texture) = nullptr;
    void (VISE_GAME_CALL *register_dictionary)(
        void* store_slot,
        uint32_t* out_slot,
        uint64_t key,
        void* dictionary) = nullptr;
    bool (VISE_GAME_CALL *key_exists)(void* store, uint64_t key) = nullptr;
    uint32_t (VISE_GAME_CALL *slot_holders)(void* store, uint32_t slot) = nullptr;
    void (VISE_GAME_CALL *remove_slot)(void* store_slot, uint32_t slot) = nullptr;
    void (VISE_GAME_CALL *release_texture)(void* texture) = nullptr;
    void* (VISE_GAME_CALL *store_picture)(void* renderer, uint32_t flags, uint64_t key, uint32_t hash,
                           const void* rectangle) = nullptr;

    // Whether the title has a text under a hash: DOES_TEXT_LABEL_EXIST's
    // body, under the title's text lock (byte-checked before use).
    bool (VISE_GAME_CALL *text_exists)(uint32_t hash) = nullptr;

    // Alert-based pages (byte-checked before use).
    void* (VISE_GAME_CALL *alert_manager)() = nullptr;
    uint64_t (VISE_GAME_CALL *alert_push)(
        void* manager,
        uint32_t heading_hash,
        const char* body,
        const void* buttons,
        uint8_t priority,
        uint32_t background) = nullptr;
    void (VISE_GAME_CALL *alert_remove)(void* manager, uint64_t handle) = nullptr;
    void (VISE_GAME_CALL *alert_update)(
        void* manager,
        uint64_t handle,
        uint32_t heading_hash,
        const char* body) = nullptr;

    // Pause list rows: the layout-source parser path (byte-checked before use).
    void (VISE_GAME_CALL *pause_parse_array)(void* parser, void* element, void* destination) = nullptr;
    void* (VISE_GAME_CALL *pause_copy_element)(void* element) = nullptr;
    void (VISE_GAME_CALL *pause_insert_after)(void* element, void* previous) = nullptr;
    void (VISE_GAME_CALL *pause_attach)(void* node, void* root, uint8_t first) = nullptr;
    void (VISE_GAME_CALL *pause_send)(void* widget, void* message) = nullptr;
    int (VISE_GAME_CALL *pause_route)(void* router, void* event) = nullptr;
    // The title's source-element attribute lookup (the stack-panel type test).
    void* (VISE_GAME_CALL *pause_find_attribute)(void* element, const char* name) = nullptr;
    // The title's own panel test: returns the widget when it can hold children.
    void* (VISE_GAME_CALL *pause_is_panel)(void* node) = nullptr;
    // Portable hosts can inject visibility; production reads the verified screen table.
    bool (*pause_is_open)() = nullptr;
    // UIAPPS::_CLOSE_ALL_UIAPPS impl (0x44F8570): thread-safe enqueue of CloseAllUiApps.
    uint8_t (VISE_GAME_CALL *pause_close_all)() = nullptr;

    // Settings rows: the native rows builder (byte-checked before use).
    int (VISE_GAME_CALL *settings_section_count)(void* rows, uint32_t* count) = nullptr;
    void* (VISE_GAME_CALL *settings_row_maker)(void* reference) = nullptr;
    void (VISE_GAME_CALL *settings_growth)(void* section, uint32_t capacity) = nullptr;
    void* (VISE_GAME_CALL *settings_section_find)(void* rows, uint32_t* hash) = nullptr;
    void (VISE_GAME_CALL *settings_value_change)(void* page, void* address) = nullptr;
    void (VISE_GAME_CALL *settings_row_refresh)(void* row) = nullptr;
    bool (VISE_GAME_CALL *settings_row_visibility)(void* row) = nullptr;

    // Native Settings Pages (tabs, sections, switches, sliders, lists, actions).
    void (VISE_GAME_CALL *settings_fill_tabs)(void* screen) = nullptr;
    void (VISE_GAME_CALL *settings_fill_rows)(void* rows, const uint32_t* tab) = nullptr;
    void (VISE_GAME_CALL *settings_press_a)(void* screen) = nullptr;
    void (VISE_GAME_CALL *settings_value_changed)(void* value) = nullptr;
    void (VISE_GAME_CALL *settings_restore_all)(void* screen) = nullptr;
    void (VISE_GAME_CALL *settings_restore_one)(void* screen) = nullptr;
    uint32_t (VISE_GAME_CALL *settings_to_text)(void* list, void* to, uint64_t size, uint32_t type, void* rule,
                             const void* from, uint64_t from_size, uint8_t from_type,
                             void* from_rule) = nullptr;
    void (VISE_GAME_CALL *settings_update)(void* screen) = nullptr;
    void (VISE_GAME_CALL *settings_clear_tabs)(void* tabs) = nullptr;
    void* (VISE_GAME_CALL *settings_bind_with)() = nullptr;
    void (VISE_GAME_CALL *settings_bind)(void* current, int index, void* with, void* bind, uint32_t* key) = nullptr;
    void (VISE_GAME_CALL *settings_add_tab)(void* screen, const uint32_t* tab_key, uint32_t token,
                             uint32_t label_hash, uint32_t style) = nullptr;
    void (VISE_GAME_CALL *settings_add_row)(void* group, uint32_t label_hash, uint32_t help_hash,
                             uint32_t flags) = nullptr;
    uint32_t (VISE_GAME_CALL *settings_group_shown)(void* group) = nullptr;
    void (VISE_GAME_CALL *settings_rows_count)(void* rows, uint32_t count) = nullptr;
    void (VISE_GAME_CALL *settings_rows_changed)(void* rows_plus_228, uint32_t shown, uint32_t flags) = nullptr;
    void (VISE_GAME_CALL *settings_row_at)(void* rows, uint32_t focus, uint32_t* out_kind,
                            uint32_t* out_value) = nullptr;
    bool (VISE_GAME_CALL *settings_widget_at)(void* rows, uint32_t focus, void** out_widget, int32_t* out_sec,
                               int32_t* out_row) = nullptr;
    void (VISE_GAME_CALL *settings_tell)(void* flag, uint8_t value, void* where, uint32_t name) = nullptr;
    void (VISE_GAME_CALL *settings_tell_number)(void* number, uint32_t value, void* where, uint32_t name) = nullptr;

    // Radio registry (audRadioAudioEntity, byte-checked before use). The
    // wheel reads this table; the parsed StationList is not the draw source.
    void** radio_manager_global = nullptr;
    void* (VISE_GAME_CALL *radio_station_alloc)(uint64_t size) = nullptr;
    void* (VISE_GAME_CALL *radio_station_ctor)(void* station, const void* descriptor) = nullptr;
    void (VISE_GAME_CALL *radio_station_init)(void* station) = nullptr;

    // Phone script objects (byte-checked before use). Every field address is
    // the object's class pointer plus 8; the hooks supply the home object.
    void* phone_lock_object = nullptr;
    void (VISE_GAME_CALL *phone_lock)(void*) = nullptr;
    void (VISE_GAME_CALL *phone_unlock)(void*) = nullptr;
    void (VISE_GAME_CALL *phone_notify_field)(void*) = nullptr;
    void (VISE_GAME_CALL *phone_notify_cleared)(void*) = nullptr;
    void (VISE_GAME_CALL *phone_notify_appended)(void*) = nullptr;
    void (VISE_GAME_CALL *phone_notify_removed)(void*, uint32_t) = nullptr;
    void (VISE_GAME_CALL *phone_new)(void** out, void* klass) = nullptr;
    void (VISE_GAME_CALL *phone_array_store)(void* array, uint32_t index, void* value) = nullptr;
    void* (VISE_GAME_CALL *phone_new_array)(uint32_t length, uint32_t room, void* klass) = nullptr;
    void* (VISE_GAME_CALL *phone_resolve_ui_handle)(uint32_t handle) = nullptr;
    uint32_t (*phone_vm_thread_id)() = nullptr;
    uint64_t (*phone_vm_heap_id)() = nullptr;
    const void* phone_binding_registry = nullptr;
    const uint64_t* phone_young_base = nullptr;
    const uint64_t* phone_old_base = nullptr;
    const uint64_t* phone_cards = nullptr;
    void (VISE_GAME_CALL *phone_item_source_bind)(
        void* src_plus_8,
        uint32_t global_index,
        uint32_t slot_index,
        uint32_t list_index,
        uint32_t prefab_type) = nullptr;
    void (VISE_GAME_CALL *phone_item_source_reset)(
        void* src_plus_8,
        uint32_t new_count,
        int32_t scroll_mode) = nullptr;
    void* (VISE_GAME_CALL *phone_event_queue)() = nullptr;
    uint8_t (VISE_GAME_CALL *phone_enqueue)(void* queue, uint32_t channel, const void* event) = nullptr;

    // Game texture sets (see GameTextureSetCalls).
    GameTextureSetCalls texture_sets{};

    // Map styles (byte-checked before use). The title keeps the address of its
    // sorted style table here, and the entry count as the u16 after it.
    const uint8_t* const* map_style_table = nullptr;
    void* map_sprite_vtable = nullptr;
    void* map_category_vtable = nullptr;
    void* map_colour_vtable = nullptr;

    // Map sprites (byte-checked before use). Sorted 16-byte entries {key, ptr}
    // at *map_sprite_table, count u16 at map_sprite_table + 1 (0x999A9C8/+8).
    const uint8_t* const* map_sprite_table = nullptr;

    // Pause-map filter rows and nested groups (byte-checked before use).
    const uint64_t* map_type_class_global = nullptr;
    const void* const* map_blip_pool = nullptr;
    void (VISE_GAME_CALL *map_context_cmd)(void* cell) = nullptr;
    const uint32_t* map_ctx_stack_room = nullptr;
    uint32_t* map_ctx_stack_count = nullptr;
    uint32_t* const* map_ctx_stack_keys = nullptr;
    void* map_ctx_pair_lock = nullptr;
    uint32_t* map_ctx_pair_new = nullptr;
    uint32_t* map_ctx_pair_old = nullptr;
    void (VISE_GAME_CALL *map_ctx_lock_enter)(void* lock) = nullptr;
    void (VISE_GAME_CALL *map_ctx_lock_leave)(void* lock) = nullptr;
    void (VISE_GAME_CALL *map_first_filter)() = nullptr;
    void (VISE_GAME_CALL *map_second_filter)() = nullptr;
    const void* map_image_element_vtable = nullptr;
};

struct GameUiMapFilterNode {
    uint32_t row = 0u;
    uint32_t filter = 0u;
    const uint32_t* sprites = nullptr;
    uint16_t sprite_count = 0u;
    uint16_t sprite_room = 0u;
    uint32_t padding = 0u;
    const GameUiMapFilterNode* nodes = nullptr;
    uint16_t node_count = 0u;
    uint16_t node_room = 0u;
    uint32_t padding_end = 0u;
};
static_assert(sizeof(GameUiMapFilterNode) == 0x28u, "map filter node is 0x28 bytes");

struct GameUiRuntime;

// One style of ours as handed to the title: the record the style search
// answers and the components it lists, each laid out as the title's own
// factories make them. Immutable once published.
struct GameUiMapStyle {
    struct Component {
        const void* vtable;
        uint32_t key;
        uint32_t padding;
    };
    struct Colour {
        const void* vtable;
        uint8_t mask;
        uint8_t padding[7];
        uint32_t colour;
        uint8_t raw; // 1: `colour` is RGB as it is, not a named colour
        uint8_t tail[3];
    };
    struct Record {
        uint32_t parent;
        uint32_t group; // 0: applying the style leaves the blip's other styles on
        uint32_t unknown;
        uint32_t count;
        const void* const* components;
        uint64_t condition;
    };

    Record record{};
    std::array<const void*, 4> components{};
    Component sprite{};
    Component category_comp{};
    std::array<Colour, 2> colours{};
    uint32_t sprite_key = 0u;
    uint32_t category_key = 0u;
    uint32_t asked = 0u;
    uint32_t flags = 0u;
    uint32_t sprite_color = 0u;
    uint32_t frame_color = 0u;
    float scale = 1.0f;
};
static_assert(sizeof(GameUiMapStyle::Component) == 0x10u, "the sprite factory makes 16 bytes");
static_assert(sizeof(GameUiMapStyle::Colour) == 0x18u, "the colour factory makes 24 bytes");

// One 0x70-byte blip sprite record, 16-byte aligned as the title's constructor
// writes it. Copied from a stock model record with dictionary, texture, plate
// and second-record key patched in. Immutable once published.
struct alignas(16) GameUiMapSpriteRecord {
    std::array<uint8_t, 0x70> bytes{};
};
static_assert(sizeof(GameUiMapSpriteRecord) == 0x70u, "sprite records are 0x70 bytes");

struct GameUiMapSprite {
    GameUiMapSpriteRecord primary{};
    GameUiMapSpriteRecord second{};
    GameUiMapSpriteRecord list_primary{};
    bool has_list = false;
    bool uses_stock_frame = false;
    uint32_t model_sprite = 0u;
    uint32_t slot_index = 0u;
    float scale = 1.0f;
    uint64_t fingerprint = 0u;
};

// Install the table's function pointers into runtime.api and return it.
const vise_gameui_api_v1* make_game_ui_api(GameUiRuntime& runtime);

vise_status_t game_ui_map_variant(GameUiRuntime& runtime, const vise_gameui_map_sprite_v1* sprite,
                                  uint32_t* key, const void** record) noexcept;

// Serves `text` for `hash` on the title's LocalizedText path (same rules as
// the gameui API's text_override: the hash may be a new one or replace title
// words). Used by the weapon registry for new weaponspec label keys.
vise_status_t game_ui_text_override(GameUiRuntime& runtime, uint32_t hash, const char* text) noexcept;

// Native 3D Phone Messages app (UiTextMessengerApp, 0xFACE6FBE, class 0xCBA665B2).
// Injects/updates/removes custom conversation rows directly in _conversationsDataList
// without mutating game saves, and polls user click events on those rows.
vise_status_t game_ui_phone_messenger_upsert(GameUiRuntime& runtime, uint32_t contact_id,
                                             const char* sender, const char* preview, bool unread,
                                             uint64_t picture_key, bool outgoing = false) noexcept;
vise_status_t game_ui_phone_messenger_set_replies(GameUiRuntime& runtime, uint32_t contact_id,
                                                  const char* const* replies,
                                                  uint32_t count) noexcept;
vise_status_t game_ui_phone_messenger_remove(GameUiRuntime& runtime, uint32_t contact_id) noexcept;
bool game_ui_phone_messenger_poll_open(GameUiRuntime& runtime, uint32_t contact_id) noexcept;
int32_t game_ui_phone_messenger_poll_reply(GameUiRuntime& runtime, uint32_t contact_id) noexcept;

// Waits for work the game UI started on its own threads (the kit atlas
// drawing). Call it once the scripts have stopped, before the runtime goes.
void game_ui_shutdown(GameUiRuntime& runtime) noexcept;

// Drain queued row pictures and answer shutdown requests on the game thread.
void game_ui_game_thread_tick(GameUiRuntime& runtime) noexcept;
enum class PhoneNotificationKind : uint8_t {
    app = 0,
    sms = 1,
    call = 2,
};

inline constexpr uint32_t phone_notification_sound = 0x175D347Au;
inline constexpr uint32_t phone_ring_sound = 0xE078DA14u;
inline constexpr uint32_t phone_hangup_sound = 0xC45824E7u;
// Returns NOT_FOUND only when the provider is unbound (card fallback).
vise_status_t game_ui_phone_notify(GameUiRuntime& runtime, const char* title, const char* body,
                                   uint64_t picture, uint32_t duration_ms,
                                   PhoneNotificationKind kind, uint32_t& id, uint32_t contact_id = 0u) noexcept;
inline vise_status_t game_ui_phone_notify(GameUiRuntime& runtime, const char* title, const char* body,
                                          uint64_t picture, uint32_t duration_ms, bool call_badge,
                                          uint32_t& id) noexcept
{
    return game_ui_phone_notify(
        runtime, title, body, picture, duration_ms,
        call_badge ? PhoneNotificationKind::call : PhoneNotificationKind::app, id);
}
bool game_ui_phone_sound(GameUiRuntime& runtime, uint32_t cue) noexcept;
vise_status_t phone_sound_native(void* user, NativeCallContext& ctx) noexcept;

// Ask the next game-thread tick to release phone tasks, sounds, texture sets and row pictures.
// Returns false on timeout or a failed picture release.
bool game_ui_release_on_game_thread(GameUiRuntime& runtime, std::chrono::milliseconds wait) noexcept;

// Build the runtime against the running game. `build` is the matched
// profile's build string; only 1.0.2.1 has an address table. `natives` must
// already hold the game's verified script commands (prompt commands).
// Reads only; never calls the game. `out_hud_verified` / `out_hud_missing`
// count the HUD symbol table's checks so the caller can log them.
bool init_game_ui(
    GameUiRuntime& runtime,
    uint64_t image_base,
    uint32_t image_size,
    std::string_view build,
    std::string_view scripts_dir,
    std::string_view packages_dir,
    NativeRegistry* natives,
    bool (*thread_ready)() noexcept,
    bool (*script_ready)() noexcept,
    void (*log)(void* user, const char* text) noexcept,
    void* log_user,
    uint32_t& out_hud_verified,
    uint32_t& out_hud_missing,
    vise_log_level_t min_log_level = VISE_LOG_INFO,
    uint32_t coff_timestamp = 0u) noexcept;

// Reserved synthetic id for the automatic multipage switcher tile.
inline constexpr uint32_t phone_pager_app_id = 0x4C415000u;
// Our phone apps' ids count up from here.
inline constexpr uint32_t phone_first_app_id = 0x4C415001u;
// Maximum simultaneously registered custom phone home apps across all pages.
inline constexpr std::size_t phone_max_apps = 32u;

struct GameUiRuntime {
    GameUiGame game{};
    NativeRegistry* natives = nullptr;
    std::string scripts_dir;
    // ReVISE: the scripts folder beside the vise_core.dll that plugins find; pictures may be there as in scripts_dir.
    std::string companion_scripts_dir;
    // Runner `packages/` root. Picture paths may name
    // `<packages_dir>/<package id>/assets/...` in addition to scripts_dir.
    std::string packages_dir;
    uint64_t image_base = 0u;
    bool (*thread_ready)() noexcept = nullptr;
    bool (*script_ready)() noexcept = nullptr;
    void (*log)(void* user, const char* text) noexcept = nullptr;
    void* log_user = nullptr;
    std::atomic<vise_log_level_t> min_log_level{VISE_LOG_INFO};
    bool hud_ready = false;
    bool prompt_ready = false;
    std::atomic<bool> picture_ready{false}; // false: no verified texture-from-pixels path
    std::atomic<bool> picture_disabled{false}; // a picture store lock/insert/release faulted
    bool picture_override_symbols_ok = false;
    std::atomic<bool> picture_override{false}; // asset override + picture gate installed
    bool page_symbols_ok = false;
    bool page_tick_symbol_ok = false;
    std::atomic<bool> text_ready{false}; // text lookup hook + text_exists
    std::atomic<bool> page_ready{false}; // symbols + text hook
    struct PendingPageOp {
        enum class Kind : uint8_t { close = 0, update = 1, update_buttons = 2 };
        Kind kind = Kind::close;
        uint64_t handle = 0u;
        uint32_t heading_hash = 0u; // 0 keeps the page's current heading
        std::string body;
        uint32_t button_labels[5]{};
    };
    std::mutex page_ops_mutex;
    std::vector<PendingPageOp> pending_page_ops;
    std::atomic<bool> has_pending_page_ops{false};
    bool radio_symbols_ok = false;
    std::atomic<bool> radio_ready{false};
    std::atomic<bool> radio_disabled{false};
    bool pause_symbols_ok = false;
    std::atomic<bool> pause_ready{false};    // symbols + the four pause detours
    std::atomic<bool> pause_close_ready{false};
    std::atomic<bool> pause_close_disabled{false};
    bool settings_symbols_ok = false;
    std::atomic<bool> settings_ready{false}; // symbols + the two Settings detours
    bool settings_pages_symbols_ok = false;
    std::atomic<bool> settings_pages_ready{false}; // symbols + the eight Settings Page detours
    std::atomic<bool> settings_pages_disabled{false};
    std::atomic<bool> hud_disabled{false};
    std::atomic<bool> prompt_disabled{false};
    std::atomic<bool> prompt_stack_ready{false};
    const void* prompt_manager_slot = nullptr; // guarded by prompt_stack_mutex
    struct ObservedPromptEntry {
        uint32_t hash = 0u;
        uint64_t seen_ms = 0u;
        uint64_t seq = 0u;
    };
    std::mutex prompt_stack_mutex;
    std::array<ObservedPromptEntry, 16> prompt_stack_entries{};
    uint64_t prompt_stack_seq = 0u;
    uint64_t prompt_stack_overflow_ms = 0u;

    struct PauseRowEntry {
        bool active = false;
        bool plugin_owned = false;       // native ASI pause entry (ABI 1.5)
        bool custom_page_active = false; // plugin's own settings page is active
        uint32_t id = 0u;
        uint32_t label = 0u;  // text-hook heading hash
        uint32_t button = 0u; // text-hook button label hash
        uint32_t icon_index = 5u; // stock source child (Settings by default)
        uint32_t texture_icon = 0u; // 0 = template icon, 7 = stock Quit icon texture
        std::string body;
        void* widget = nullptr;      // the row widget found at attach
        void* last_widget = nullptr; // surviving widget pointer before temporary hide
        uint64_t page = 0u;          // open alert page, 0 when closed
    };
    struct PauseBuild {
        struct Row {
            uint32_t id = 0u;
            uint32_t label = 0u;
            uint32_t icon_index = 5u;
            uint32_t texture_icon = 0u;
        };
        std::array<Row, 4> rows{};
        std::size_t count = 0u;
        bool valid = false;
    };
    PauseBuild pause_build{}; // guarded by pause_mutex; stable through parse/attach
    struct SettingsRowEntry {
        bool active = false;
        uint32_t id = 0u;
        uint32_t section = 0u;
        uint32_t label = 0u; // text-hook label hash
        std::string text;
        uint8_t value = 0u;    // last committed switch value
        bool changed = false;  // set by the value-change detour
    };
    std::mutex pause_mutex; // guards pause rows, source visits, focus and callbacks
    std::array<PauseRowEntry, 4> pause_rows{};
    std::atomic<uint32_t> pause_active_rows{0u};
    std::array<void*, 8> pause_sources{};
    std::atomic<std::size_t> pause_source_next{0u};
    // Lists shaped like the pause list but not in a stack panel item, logged up to four.
    std::atomic<uint32_t> pause_look_alike_reports{0u};
    int32_t pause_focused = -1;
    bool pause_open = false;
    bool pause_focus_live = false;
    // Row whose FocusGained is waiting for this router's top-level counts. -1 = none.
    // An Accept never arms this; only a focus delivery does.
    int32_t pause_focus_arm = -1;
    void* pause_router = nullptr; // original router delivering focus, never an Accept guess
    void* pause_last_router = nullptr; // survives Pause->Settings->Pause without rebuilding menu
    std::array<uint32_t, 3> pause_router_counts{};
    // Focus came inside the router's dispatch: restamp its counts when it returns.
    bool pause_router_stamp_pending = false;
    int32_t (*pause_on_select)(void* user, uint32_t row_id) noexcept = nullptr;
    int32_t (*pause_on_command)(void* user, uint32_t row_id, uint32_t kind,
                                uint64_t event_rva, void* router, void* event) noexcept = nullptr;
    void (*pause_on_rebuilt)(void* user) noexcept = nullptr;
    void* pause_callback_user = nullptr;
    std::atomic<uint32_t> pause_cb_inflight{0u};
    std::mutex settings_mutex; // guards the section and rows
    std::array<SettingsRowEntry, 8> settings_rows{};
    std::array<uint8_t, 8> settings_values{}; // stable bytes the rows reference
    uint32_t settings_section_id = 0u;
    bool settings_section_active = false;
    std::string settings_section_name;
    uint32_t next_settings_id = 0x4C415300u; // outside the text hash range
    uint32_t next_pause_id = 0x4C415200u;

    // Native Settings Pages (multi-mod custom tabs, sections, switches, sliders, lists, actions).
    static constexpr std::size_t max_settings_pages = 16u;
    static constexpr std::size_t max_settings_tabs = 64u;
    static constexpr std::size_t max_settings_sections = 128u;
    static constexpr std::size_t max_settings_page_rows = 512u;

    struct SettingsPageEntry {
        bool active = false;
        uint32_t id = 0u;
        uint32_t title_hash = 0u;
        std::string title;
    };
    struct SettingsTabEntry {
        bool active = false;
        uint32_t id = 0u;
        uint32_t page_id = 0u;
        uint32_t tab_key = 0u; // unique 0x4C415500u + slot
        uint32_t label_hash = 0u;
        std::string label;
    };
    struct SettingsSectionEntry {
        bool active = false;
        uint32_t id = 0u;
        uint32_t tab_id = 0u;
        uint32_t label_hash = 0u;
        std::string label;
    };
    struct SettingsPageRowEntry {
        bool active = false;
        uint32_t id = 0u;
        uint32_t section_id = 0u;
        uint32_t page_id = 0u;
        uint32_t kind = VISE_SETTINGS_ROW_BOOL;
        uint32_t label_hash = 0u;
        uint32_t help_hash = 0u;
        uint32_t dynamic_help_hash = 0u; // dedicated per-row slot for live help updates
        int32_t int_min = 0;
        int32_t int_max = 1;
        int32_t int_step = 1;
        int32_t int_default = 0;
        float float_min = 0.0f;
        float float_max = 1.0f;
        float float_step = 0.1f;
        float float_default = 0.0f;
        int32_t list_base = 0;
        std::vector<uint32_t> option_hashes;
        bool changed = false;
        int32_t action_count = 0;
        // Cached widget pointer from the active tab for in-place shadow invalidation
        // before the title's native screen[0x1B8C] redraw; cleared on fill_rows/close.
        void* live_widget = nullptr;
        bool live_dirty = false;
        uint32_t live_vt_kind = 0u; // 0=switch, 1=int, 2=float, 3=list, 4=action
    };
    std::mutex settings_pages_mutex;
    std::array<SettingsPageEntry, max_settings_pages> settings_pages{};
    std::array<SettingsTabEntry, max_settings_tabs> settings_tabs{};
    std::array<SettingsSectionEntry, max_settings_sections> settings_sections{};
    std::array<SettingsPageRowEntry, max_settings_page_rows> settings_page_rows{};
    // Stable backing addresses referenced directly by the game's Settings row widgets (+0x50).
    std::array<int32_t, max_settings_page_rows> settings_page_int_values{};
    std::array<float, max_settings_page_rows> settings_page_float_values{};
    uint32_t settings_page_pending_id = 0u;
    uint64_t settings_page_pending_ms = 0u;
    uint32_t settings_page_active_id = 0u;
    void* settings_page_active_screen = nullptr;
    uint64_t settings_page_active_last_ms = 0u;
    bool settings_page_rendered = false;
    std::atomic<bool> settings_page_redraw{false};
    std::atomic<bool> settings_page_refresh_widgets{false};
    std::atomic<bool> settings_page_route_passthrough{false};
    uint32_t settings_page_pending_tab_page_id = 0u;
    int32_t settings_page_pending_tab_index = -1;
    std::array<uint32_t, max_settings_page_rows> settings_page_shown_slots{};
    uint32_t settings_page_shown_count = 0u;
    uint32_t settings_page_next_list_base = 6200000u;
    uint32_t settings_page_next_text_hash = 0x4C416000u;
    std::vector<std::pair<uint32_t, std::string>> settings_page_texts;
    uint32_t next_settings_page_id = 1u;
    uint32_t next_settings_tab_id = 1u;
    uint32_t next_settings_section_id = 1u;
    uint32_t next_settings_page_row_id = 1u;
    void (*settings_page_on_change)(void* user, uint32_t page_id, uint32_t row_id) noexcept = nullptr;
    void* settings_page_on_change_user = nullptr;
    std::atomic<uint32_t> settings_page_cb_in_flight{0u};

    // Phone: the home object found by its _REGISTER_OBJECT name, the picture
    // key to keep writing into home+0x50, and our tracked grid apps.
    struct PhoneApp {
        uint32_t id = 0u;
        uint32_t name_hash = 0u;
        uint32_t label_hash = 0u;
        uint64_t icon_key = 0u;
        uint64_t order = 0u;
        uint32_t pending_launches = 0u;
        // A clone carries this stock app's id, so the phone opens that app
        // from our tile; 0 = the tile carries `id`.
        uint32_t clone_of = 0u;
        uint32_t landed_clone_of = 0u;
        uint32_t landed_label_hash = 0u;
        uint8_t dot = 0u;
        bool locked = false;
        bool active = false;
        bool added = false;
    };
    struct PhonePagination {
        uint32_t stock_count = 0u;      // stock tiles present at the start of fill
        uint32_t grid_room = 0u;        // live grid storage room captured at fill
        uint32_t allocated_slots = 0u;  // custom tile wrappers allocated in this grid
        uint32_t visible_slots = 0u;    // currently visible custom tiles in list.count
        uint32_t page_index = 0u;       // 0-based active page index
        uint32_t page_count = 1u;       // total pages (>= 1)
        uint32_t page_size = 0u;        // apps per page on this grid
        uint32_t pager_label_hash = 0u; // active pager tile label hash (0 if unpaged)
        uint64_t pager_icon_key = 0u;   // stock icon key reused for the pager tile
        bool paged = false;             // pager or one-slot cycling
        bool cycling = false;
        bool grid_filled = false;       // true once flush_phone_apps filled this home
        // Full pages, no pager tile: the first page is the stock apps and
        // first_page_apps of ours after them; each later page shows up to
        // page_size of ours from grid slot 0, over the stock tiles, whose
        // fields stock_saved keeps for the way back to the first page.
        uint32_t first_page_apps = 0u;
        uint32_t stock_overwritten = 0u; // stock slots [0, n) carry tiles of ours
        struct SavedTile {
            uint32_t id = 0u;
            uint32_t label = 0u;
            uint64_t icon = 0u;
            uint8_t dot = 0u;
            uint8_t enabled = 0u;
            uint8_t pulse = 0u;
            uint8_t written_dot = 0u; // the dot the tile of ours there was given
            bool written = false;     // the stock item shows a tile of ours
        };
        // Indexed by the stock tile's slot in the fill's order.
        std::array<SavedTile, VISE_GAMEUI_PHONE_HOME_MAX> stock_saved{};
        // While a later page is up, the slot in the fill's order of the
        // wrapper each storage slot holds: an unavailable stock app's faded
        // look stays with its wrapper, so a later page shows a parked unfaded
        // wrapper in its place, and the first page puts the fill's order back.
        // Slots, not addresses: the game's collector moves objects and
        // updates the storage's references to them, not copies kept here.
        std::array<uint32_t, VISE_GAMEUI_PHONE_HOME_MAX> fill_slot_at{};
        bool order_saved = false;
    };
    struct PhoneFocus {
        uint32_t id = 0u;
        uint32_t slot = VISE_GAMEUI_PHONE_HOME_MAX;
        uint32_t tile_id = 0u; // the id the focused tile carries
        uint32_t label_hash = 0u;
        bool clone = false;
        bool locked = false;
        std::array<uint32_t, 2> shown_labels{};
        std::array<uint32_t, 2> previous_labels{};
        uint8_t previous_visible = 0u;
        uint8_t previous_open = 0u;
    };
    // The same Accept can be peeked twice before the queue drains.
    // Guarded by phone_mutex. The record is compared only, never dereferenced.
    struct PhoneAccept {
        void* record = nullptr;
        uint32_t app_id = 0u;
        uint32_t index = 0u;
    };
    PhoneAccept phone_accept{};
    // Accepts that mods take from the phone's script (phone_select_watch):
    // a Select event on the phone channel whose parameter is a watched hash is
    // cleared before the script reads it and counted for phone_select_poll.
    // Guarded by phone_mutex; select_watch_count mirrors the number of watches
    // so the event detour skips the lock when none is set.
    struct PhoneSelectWatch {
        uint32_t hash = 0u;
        uint32_t holders = 0u;
        uint32_t count = 0u;
    };
    static constexpr std::size_t phone_select_watch_max = 16u;
    std::array<PhoneSelectWatch, phone_select_watch_max> phone_select_watches{};
    std::atomic<uint32_t> phone_select_watch_count{0u};
    // The script's event record and parameter last taken, so a record that is
    // presented again before the queue moves on is not counted twice.
    void* phone_select_taken_record = nullptr;
    uint32_t phone_select_taken_hash = 0u;
    // Unwatched events (type << 32 | parameter) already named in the log
    // (16 per session).
    std::array<uint64_t, 16> phone_select_seen{};
    std::size_t phone_select_seen_count = 0u;
    struct PhoneMessageSource {
        uint64_t tables = 0u;
        uint64_t heap_base = 0u;
        uint64_t array_type = 0u;
        std::size_t (*readable)(uint64_t, std::size_t) noexcept = nullptr;
    } phone_messages{};
    bool phone_symbols_ok = false;
    bool phone_event_symbols_ok = false;
    bool phone_flow_symbols_ok = false;
    std::atomic<bool> phone_ready{false};
    std::atomic<bool> phone_events_ready{false};
    std::atomic<bool> phone_disabled{false};
    std::atomic<uint64_t> phone_home{0u};
    // Monotonic session counter bumped on real home register/unregister (not on
    // GC relocations of an already-open UiHomeScreen), plus whether the live
    // home has been observed in the game's UI binding registry.
    std::atomic<uint64_t> phone_home_session{0u};
    std::atomic<bool> phone_home_bound_seen{false};
    // Offset from the registered object's fields (+8), selected by a validated clear.
    // Locked once live grid items (0x5E564F80) are observed at that offset so nearby
    // wrapper lists (such as _homeScreenReminderList at +0x30) never hijack it.
    // The script class layout survives home recreation; reset when hooks/runtime reset.
    std::atomic<uint64_t> phone_grid_offset{0x28u};
    std::atomic<bool> phone_grid_offset_locked{false};
    std::atomic<uint64_t> phone_save_epoch{0u};
    std::atomic<uint64_t> phone_contacts_obj{0u};
    std::atomic<uint64_t> phone_messenger_obj{0u};
    std::atomic<uint32_t> phone_messenger_focused_conv{0u};
    // The last of the game's own conversations its script was told is focused.
    // Only touched where the script peeks its events.
    uint32_t phone_messenger_stock_index = 0u;
    uint32_t phone_messenger_stock_conv = 0u;
    // A redraw of the Messages list that could not go on: the rows the list has,
    // then its count and changes when it stopped. No rows: nothing is pending.
    uint32_t phone_messenger_redraw_rows = 0u;
    uint32_t phone_messenger_redraw_count = 0u;
    uint32_t phone_messenger_redraw_changes = 0u;
    std::atomic<uint32_t> phone_messenger_active_conv{0u};
    std::atomic<uint32_t> phone_messenger_focused_reply{0u};
    std::atomic<uint64_t> phone_social_obj{0u};
    std::atomic<uint64_t> phone_call_screen{0u}; // UiCallScreen object + 8 (VM field base)
    std::atomic<uint64_t> phone_wallpaper{0u};
    std::atomic<bool> phone_fill_active{false};
    struct PhoneLifecycle {
        uint64_t home_fill_generation = 0u;
        uint64_t home_clear_generation = 0u;
        uint64_t home_change_generation = 0u;
        uint32_t focused_app_id = 0u;
        uint32_t focused_app_kind = VISE_GAMEUI_PHONE_FOCUS_NONE;
        uint32_t focused_tile_id = 0u;
        int32_t focused_slot = -1;
        bool overlay_active = false;
        uint32_t overlay_token = 0u;
        std::array<char, 64> overlay_label{};
        // phone_nav_hold_serial when the claim up was made: its release ends
        // only a hold that a launch made before it.
        uint64_t overlay_hold_serial = 0u;
    };
    std::mutex phone_lifecycle_mutex; // leaf lock; never touch game memory while held
    PhoneLifecycle phone_lifecycle{};
    std::atomic<uint32_t> phone_call_live_state{VISE_GAMEUI_PHONE_CALL_IDLE};
    std::atomic<uint32_t> phone_call_live_id{0u};
    std::atomic<uint32_t> phone_call_live_applied{0u};
    std::atomic<uint32_t> phone_call_live_on_call{0u};
    // Game thread only. VM registration callbacks never invoke MOBILE natives.
    struct PhoneHandset {
        uint32_t call_id = 0u;
        std::array<uint64_t, 2> ped{};
        uint64_t requested_ms = 0u;
        bool seen = false;
        bool at_ear = false;
    };
    PhoneHandset phone_handset{};

    // The queue retains no movable VM references. The game thread owns the HUD handle.
    struct PhoneNotification {
        uint32_t uid = 0;
        uint32_t header = 0;
        uint32_t body = 0;
        uint32_t call_id = 0;
        uint64_t picture = 0;
        uint64_t expires = 0;
        PhoneNotificationKind kind = PhoneNotificationKind::app;
        bool published = false;
        uint32_t contact_id = 0u;
    };
    std::array<PhoneNotification, 33> phone_notifications{}; // phone_mutex, last slot for ringing
    uint32_t next_notification = 0x56500000u; // disjoint from Messenger reply focus IDs
    std::atomic<bool> phone_notifications_live{false};
    uint32_t phone_notification_prompt = 0;

    struct PhoneSound {
        int32_t bank = -1;
        int32_t sound = -1;
        uint32_t ringing_call = 0u;
        uint64_t started_ms = 0u;
    };
    PhoneSound phone_chime{};
    PhoneSound phone_ringtone{};
    std::atomic<bool> phone_resources_live{false};
    struct PhoneReminder {
        uint32_t source, title, action;
        int kind;
    };
    struct ReminderCard {
        std::array<PhoneReminder, 32> items{};
        uint32_t count = 0;
    };

    std::mutex phone_mutex; // guards the fields below
    ReminderCard phone_reminders{};
    struct PhoneCallState {
        uint32_t id = 0u;
        uint32_t state = VISE_GAMEUI_PHONE_CALL_IDLE;
        uint32_t caller_label_hash = 0u;
        uint32_t status_label_hash = 0u;
        uint64_t icon_key = 0u;
        uint64_t background_key = 0u;
        uint8_t is_on_call = 0u;
        bool applied = false;
        bool saved_caller_valid = false;
        bool saved_status_valid = false;
        bool saved_icon_valid = false;
        bool saved_background_valid = false;
        bool saved_on_call_valid = false;
        uint32_t saved_caller_label = 0u;
        uint32_t saved_status_label = 0u;
        uint64_t saved_icon_key = 0u;
        uint64_t saved_background_key = 0u;
        uint8_t saved_on_call = 0u;
    };
    static constexpr uint32_t first_phone_call_id = 0x4C414301u;
    PhoneCallState phone_call{};
    uint32_t next_phone_call_id = first_phone_call_id;
    std::array<PhoneApp, phone_max_apps> phone_apps{};
    PhonePagination phone_pages{};
    PhoneFocus phone_focus{};
    // Page turns from the keyboard or a controller: Down on the grid's bottom
    // row, Up on its top row. Game thread only, except the phone_nav_paused* hold below
    // (set by a launch, from a tile or open_app; cleared by the next focus, a release,
    // or the tick that meets another home).
    struct PhoneNav {
        int32_t last_slot = -1;
        bool down_held = false;
        bool up_held = false;
        uint8_t pad_source = 0u;   // 0 keyboard/none, 1 XInput, 2 GameInput (changes cancel a turn)
        uint64_t quiet_until = 0u; // steady clock ms: no turn before this
        uint64_t home = 0u;
        uint64_t home_session = 0u;
        int8_t armed = 0;          // +1 Down, -1 Up: pressed where the page turns
        int32_t armed_slot = -1;   // the focus at that press; the turn comes after the key up
        uint32_t release_ticks = 0u; // ticks since the armed key came up
        uint32_t focus_wait = 0u;  // ticks left for the view's focus after a turn
        uint32_t column_serial = 0u; // the last key turn's serial (phone_column_turn)
        int32_t column_target = -1;  // the slot that turn aims at, while it waits
    };
    PhoneNav phone_nav{};
    // Held to set the hold below, and from a check of whose hold it is to the
    // clear that follows (an app's own release, a claim's release, the tick that
    // meets a new home), so a release on the UI thread cannot clear a hold that a
    // launch on the script thread made after the check. A plain clear and a read
    // need no lock. Innermost: it may be taken under phone_mutex, never under
    // phone_lifecycle_mutex (a leaf), and nothing is taken under it.
    std::mutex phone_nav_hold_mutex;
    std::atomic<bool> phone_nav_paused{false};
    // Counts the launches that made the hold, so a claim's release can tell a
    // hold made before the claim (it ends) from one made while it was up.
    std::atomic<uint64_t> phone_nav_hold_serial{0u};
    // The home a launch made that hold on. The tick that meets a new home ends only
    // a hold made on another home: a script can open an app before that tick.
    std::atomic<uint64_t> phone_nav_paused_home{0u};
    // The app that launch opened. A release under its id ends the hold even with
    // nothing claimed (an app that shows no screen of its own); a release under
    // another token, with nothing claimed, leaves it.
    std::atomic<uint32_t> phone_nav_paused_app{0u};
    // Steady-clock timestamp (ms) when the current launch hold was set, so an
    // unaccepted/dropped launch whose app never polls or claims an overlay
    // auto-expires and never freezes home-screen paging permanently.
    std::atomic<uint64_t> phone_nav_paused_since_ms{0u};
    // True once the launched app has accepted its launch (via phone_app_poll,
    // or for stock/clone launches handled directly by the game); accepted holds
    // stay active until focus changes or overlay_set(id, false).
    std::atomic<bool> phone_nav_paused_accepted{false};
    // True only when phone_nav_paused was cleared by the unaccepted-launch
    // timeout (rather than focus change, explicit release, or a new home), so
    // a late phone_app_poll on the same home can restore the hold.
    std::atomic<bool> phone_nav_paused_timed_out{false};
    // Set by flush_phone_apps when a grid fill finishes with no focused tile,
    // consumed by phone_nav_tick on the game thread to arm focus_wait.
    std::atomic<bool> phone_nav_arm_focus{false};
    // A key turn keeps the column through the view's focus reset after the
    // refill (the focus pick detour, on a UI thread). phone_column_turn: the
    // slot the turn came from (bits 0-7), Down (bit 8), the new page's tile
    // count (bits 16-23) and the turn's serial (bits 32-63); 0 while no turn
    // waits. A turn waits until phone_column_until (steady clock, ms).
    // phone_column_landed: the slot the reset was turned to (bits 0-7) and
    // that turn's serial (bits 32-63).
    std::atomic<uint64_t> phone_column_turn{0u};
    std::atomic<uint64_t> phone_column_until{0u};
    std::atomic<uint64_t> phone_column_landed{0u};
    uint32_t next_phone_app_id = phone_first_app_id;
    uint64_t next_phone_app_order = 1u;
    struct PhoneContact {
        struct CallableEvent {
            uint32_t kind = 0u;
            int32_t choice = -1;
            uint32_t call_id = 0u;
        };
        uint32_t id = 0u;
        uint32_t label_hash = 0u;
        uint32_t rendered_label_hash = 0u;
        uint64_t picture_key = 0u;
        uint32_t pending_calls = 0u;
        bool active = false;
        bool callable = false;
        bool arm_call = true;
        uint32_t choice_count = 0u;
        uint32_t armed_call_id = 0u;
        uint32_t callable_event_head = 0u;
        uint32_t callable_event_count = 0u;
        char name[256]{};
        char subtitle[256]{};
        char choices[VISE_GAMEUI_PHONE_CONTACT_MAX_CHOICES][64]{};
        CallableEvent callable_events[4]{};
    };
    bool phone_contact_symbols_ok = false;
    bool phone_item_source_symbols_ok = false;
    std::atomic<bool> phone_contacts_ready{false};
    std::atomic<bool> phone_item_source_ready{false};
    std::atomic<uint64_t> phone_contacts_item_source_base{0u};
    std::atomic<uint32_t> phone_contacts_stock_count{0u};
    std::atomic<uint32_t> phone_contacts_total_count{0u};
    std::atomic<uint32_t> phone_contacts_row_prefab{0u};
    std::array<PhoneContact, 8> phone_contacts{};
    uint32_t phone_callable_selected = 0u;
    static constexpr uint32_t first_phone_contact_id = 0x56430001u;
    static constexpr uint32_t phone_contact_id_count = 0xFFFFu;
    uint32_t next_phone_contact_id = first_phone_contact_id;
    std::bitset<phone_contact_id_count> published_phone_contacts;

    struct PhoneMessengerChatMessage {
        uint32_t label_hash = 0u;
        bool outgoing = false;
    };
    static constexpr std::size_t phone_messenger_max_msgs = 16u;
    static constexpr std::size_t phone_messenger_max_replies = 8u;
    static constexpr uint32_t first_phone_messenger_reply_id = 0x564E0001u;
    struct PhoneMessengerThread {
        uint32_t conv_id = 0u;           // 0x564D0001 + slot (_objectId in list_item_conversation)
        uint32_t contact_id = 0u;        // caller contact hash / native contact id
        uint32_t header_label_hash = 0u; // TextHook hash for sender name
        uint32_t body_label_hash = 0u;   // TextHook hash for latest message preview
        uint32_t rendered_header = 0u;
        uint32_t rendered_body = 0u;
        uint64_t picture_key = 0u;
        uint64_t rendered_picture = 0u;
        uint8_t unread = 0u;
        uint8_t rendered_unread = 0u;
        bool active = false;
        bool pending_open = false;
        std::array<PhoneMessengerChatMessage, phone_messenger_max_msgs> msgs{};
        uint32_t msg_count = 0u;
        std::array<uint32_t, phone_messenger_max_replies> reply_label_hash{};
        uint32_t reply_count = 0u;
        uint32_t chat_generation = 0u;
        uint32_t rendered_chat_generation = 0u;
        int32_t pending_reply = -1;
        uint64_t text_order = 0u;        // rank of the last text among all conversations
        uint64_t listed_order = 0u;      // text_order its row was last placed for
    };
    static constexpr uint32_t first_phone_messenger_id = 0x564D0001u;
    static constexpr std::size_t phone_messenger_max_threads = 16u;
    std::array<PhoneMessengerThread, phone_messenger_max_threads> phone_messenger_threads{};
    uint64_t phone_messenger_text_count = 0u; // phone_mutex
    std::bitset<phone_messenger_max_threads> published_phone_messenger;
    // A launcher and its streamed Messenger child can start on different ticks,
    // and Home can register (retiring HUD notices) right before launcher start.
    struct PhoneSmsOpen {
        enum class Kick : uint8_t { none, focus, launch, accept, done };
        uint32_t conv_id = 0u;
        uint64_t deadline = 0u;
        bool entered = false;
        bool pending_launcher = false;
        Kick kick = Kick::none;
        bool queued = false;
        bool inbox_focused = false;
        uint32_t token_id = 0u;
    };
    PhoneSmsOpen phone_sms_open{}; // phone_mutex

    // Blips keep style hashes and component addresses. Names and records
    // keep their storage for the life of the process.
    struct MapStyleSlot {
        std::string name;
        uint32_t holds = 0u;
    };
    bool map_symbols_ok = false;
    std::atomic<bool> map_ready{false};
    std::atomic<bool> map_disabled{false};
    std::mutex map_mutex; // guards map_styles, map_made and map_made_count
    std::array<MapStyleSlot, 64> map_styles{};
    std::array<std::atomic<const GameUiMapStyle*>, 64> map_records{};
    std::array<GameUiMapStyle, 256> map_made{};
    std::size_t map_made_count = 0u;

    // Custom map blip sprites and sizing (process-lifetime pool like map_styles).
    struct MapSpriteSlot {
        std::string name;
        uint32_t holds = 0u;
    };
    bool map_sprites_symbols_ok = false;
    bool map_list_sprites_symbols_ok = false;
    bool map_sizing_symbols_ok = false;
    std::atomic<bool> map_sprites_ready{false};
    std::atomic<bool> map_list_sprites_ready{false};
    std::atomic<bool> map_sizing_ready{false};
    std::atomic<bool> map_sprites_disabled{false};
    std::mutex map_sprites_mutex; // guards map_sprites, map_sprites_made and count
    std::array<MapSpriteSlot, 64> map_sprites{};
    struct PendingMapSpriteRelease {
        void* texture = nullptr;
        void* dictionary = nullptr;
        uint32_t slot = 0u;
    };
    std::array<std::atomic<const GameUiMapSprite*>, 64> map_sprite_active{};
    // map_sprite_swap: (stock hash << 32) | our sprite hash, 0 = free. Written under
    // map_sprites_mutex, read lock-free by the sprite lookup hook.
    std::array<std::atomic<uint64_t>, 32> map_sprite_swaps{};
    std::array<GameUiMapSprite, 256> map_sprites_made{};
    // Optional, immutable display variants. Allocated once on first use and
    // published separately so the standard name/revision API is unaffected.
    static constexpr std::size_t map_variant_capacity = 2048u;
    std::unique_ptr<GameUiMapSprite[]> map_variants;
    std::atomic<std::size_t> map_variants_published{0u};
    std::size_t map_sprites_made_count = 0u;
    std::atomic<std::size_t> map_sprites_made_published{0u};
    std::array<PendingMapSpriteRelease, 256> map_sprite_pending_releases{};
    std::size_t map_sprite_pending_release_count = 0u;
    uint32_t map_sprite_texture_seq = 0u;

    // Pause-map filter rows and nested groups. Filter nodes and empty set tokens
    // live in immutable process-lifetime storage in game_ui.cpp.
    struct MapRowSlot {
        std::string name;
        std::string label;
        uint32_t label_hash = 0u;
        uint32_t parent = 0u;
        uint32_t holds = 0u;
        uint64_t picture_key = 0u;
        uint64_t picture_checksum = 0u;
        uint32_t picture_rev = 0u;
        bool picture_glyph = false;
        uint64_t order = 0u;
    };
    struct MapRowOpeningHold {
        uint32_t hash = 0u;
        uint32_t label_hash = 0u;
        uint64_t picture_key = 0u;
        bool picture_glyph = false;
    };
    bool map_rows_symbols_ok = false;
    bool map_rows_peek_only = false;
    bool map_row_colours_symbols_ok = false;
    std::atomic<bool> map_rows_ready{false};
    std::atomic<bool> map_rows_disabled{false};
    std::atomic<bool> map_row_colours_ready{false};
    std::atomic<bool> map_rows_due_pending{false};
    std::atomic<bool> map_row_has_pending_releases{false};
    std::atomic<bool> map_row_picture_release_failed{false};
    std::atomic<uint64_t> map_rows_source{0u};
    std::atomic<uint32_t> map_rows_script_thread{0u};
    std::atomic<uint64_t> map_rows_script_heap{0u};
    std::atomic<uint64_t> map_rows_entry_class{0u};
    std::atomic<uint64_t> map_rows_group_class{0u};
    std::atomic<uint64_t> map_rows_heading_class{0u};
    std::mutex map_rows_mutex; // guards map_rows, map_rows_next_order, keep_colours, pending_pictures
    std::array<MapRowSlot, 64> map_rows{};
    std::array<std::atomic<bool>, 64> map_row_active{};
    std::array<std::atomic<bool>, 64> map_row_assigned{};
    std::array<std::atomic<uint32_t>, 64> map_row_parent{};
    uint64_t map_rows_next_order = 1u;
    std::array<uint64_t, 2u * kMapRowMaxTopLevel> map_row_keep_colours{};
    std::atomic<uint32_t> map_row_keep_colour_count{0u};
    std::vector<uint64_t> pending_map_row_picture_releases;
    std::vector<MapRowOpeningHold> map_rows_opening_holds;
    std::mutex map_rows_session_mutex; // guards list_state, shown, listed snapshots
    std::atomic<uint64_t> map_rows_session_gen{0u};
    MapRowListState map_rows_list_state{};
    bool map_rows_closing = false;
    bool map_rows_processing = false;
    std::optional<MapStripShown> map_rows_shown;
    std::vector<uint32_t> map_rows_listed;
    std::vector<uint32_t> map_rows_listed_groups;
    std::atomic<bool> map_rows_in_show{false};

    struct NoticeEntry {
        uint32_t id = 0u;
        uint32_t type = 0u;
        uint32_t prompt_count = 0u;
        std::array<uint32_t, 4> prompts{};
        uint64_t order = 0u; // when it was posted; the lowest is the oldest
    };
    struct PromptEntry {
        uint32_t id = 0u;
    };
    struct GroupEntry {
        uint32_t id = 0u;
        uint32_t prompt_count = 0u;
        std::array<uint32_t, 4> prompts{};
    };
    struct PictureEntry {
        uint64_t key = 0u;
        uint32_t texture_hash = 0u;
        uint32_t slot = 0u;
        uint32_t width = 0u;
        uint32_t height = 0u;
        void* dictionary = nullptr;
        void* texture = nullptr;
        std::string path;
        std::string name;
        bool internal = false; // VISE's own (the kit atlas): scripts can't release it
    };
    struct PictureAlias {
        uint64_t asset_key = 0u;
        uint64_t picture_key = 0u;
    };
    // Game archives (RPF): read a file out of one the game has open
    // (byte- and vtable-checked before use; see game_files.hpp). Not in `game`:
    // the archive watch (game_ui_archive_watch_start) reads these from game
    // threads while init_game_ui resets `game`, so once it runs they are never
    // written again.
    GameArchiveCalls archives{};
    std::atomic<bool> archive_watch_on{false};
    bool archives_ready = false;            // the archive calls are byte-checked
    std::atomic<bool> archives_faulted{false}; // a game archive call faulted: off for the session
    // While on, the live table walk counts archives of another class than the
    // one VISE reads (by vtable, relative to the image), for the log.
    bool archive_census_on = false;
    std::vector<std::pair<uint64_t, uint32_t>> archive_others;

    // Archives as the game opens them (game_ui_archive_opened, from a detour
    // on the game's archive factory). The game opens its font archive only at
    // start-up and closes it again, so the font file is read right then.
    std::mutex opened_mutex;
    std::vector<uint8_t> opened_fontlib;
    std::vector<uint8_t> opened_icons; // input_icons.gfx: its archive closes too
    uint32_t opened_font_tries = 0u;
    uint32_t opened_icon_tries = 0u;
    std::string opened_reason;       // why the last read of an opened archive failed
    std::string opened_first_reason; // and the first
    // Reads that failed as the archive opened, tried again while the game's
    // table holds the archive (game_ui_archive_poll).
    struct PendingRead {
        void* archive = nullptr;
        bool font = true; // the font file, else the button file
        uint32_t tries = 0u;
        std::chrono::steady_clock::time_point since{};
    };
    std::vector<PendingRead> opened_pending;
    // Live only: a short-lived thread runs game_ui_archive_poll while reads
    // are pending; game_ui_shutdown stops it.
    bool opened_poller_on = false;
    std::mutex opened_poller_mutex;
    std::thread opened_poller;
    bool opened_poller_running = false; // under opened_poller_mutex
    std::atomic<bool> opened_poller_stop{false};
    uint32_t opened_count = 0u;
    std::vector<std::string> opened_names; // with scaleform or font in them

    // The UI kit's game atlas (game_atlas): the files read on the game thread,
    // drawn on a worker, added as a picture by a later call. Once a session.
    struct GameAtlas {
        enum class Stage : uint8_t { idle, drawing, ready, failed };
        std::mutex mutex;
        Stage stage = Stage::idle;
        vise_status_t status = VISE_OK; // a failure, answered on every later call
        std::string reason;
        std::thread worker;
        std::atomic<bool> drawn{false}; // the worker is done; the fields below are the caller's again
        bool draw_ok = false;
        std::string draw_reason;
        std::vector<uint8_t> fontlib;
        std::vector<uint8_t> icons;
        KitAtlas atlas; // its pixels are freed once they are a picture
        std::chrono::steady_clock::time_point started{};
        // A missing archive is asked for again later (the game may open it
        // then): when it last failed, and how many tries failed.
        std::chrono::steady_clock::time_point failed_at{};
        uint32_t tries = 0u;
        bool said_font_at_start = false;
        uint32_t overlay_stores = 0u; // times the overlay was given this atlas
        // What game_atlas hands out, pointing into `atlas`.
        vise_gameui_atlas view{};
        std::vector<vise_gameui_atlas_font> view_fonts;
        std::vector<vise_gameui_glyph> view_glyphs;
        std::vector<vise_gameui_atlas_rect> view_shapes;
        std::vector<vise_gameui_atlas_rect> view_icons;

        GameAtlas() = default;
        GameAtlas(const GameAtlas&) = delete;
        GameAtlas& operator=(const GameAtlas&) = delete;
        ~GameAtlas()
        {
            if (worker.joinable())
                worker.join();
        }
    };
    GameAtlas game_atlas;

    // On-demand supplemental Unicode glyph atlas for ui_kit (#439): collects
    // non-Latin characters requested via need_text() across scripts and packs
    // them into a versioned internal picture.
    struct GlyphAtlas {
        enum class Stage : uint8_t { idle, drawing, ready, failed };
        std::mutex mutex;
        Stage stage = Stage::idle;
        vise_status_t status = VISE_OK;
        std::string reason;
        std::thread worker;
        std::atomic<bool> drawn{false};
        bool draw_ok = false;
        std::string draw_reason;
        std::vector<uint32_t> requested_codes;
        std::vector<uint32_t> build_codes;
        uint32_t wanted_revision = 0u;
        uint32_t building_revision = 0u;
        uint32_t built_revision = 0u;
        uint64_t published_key = 0u;
        std::string published_name;
        KitAtlas atlas;
        vise_gameui_atlas view{};
        std::vector<vise_gameui_atlas_font> view_fonts;
        std::vector<vise_gameui_glyph> view_glyphs;
        std::vector<vise_gameui_atlas_rect> view_shapes;
        std::vector<vise_gameui_atlas_rect> view_icons;

        GlyphAtlas() = default;
        GlyphAtlas(const GlyphAtlas&) = delete;
        GlyphAtlas& operator=(const GlyphAtlas&) = delete;
        ~GlyphAtlas()
        {
            if (worker.joinable())
                worker.join();
        }
    };
    GlyphAtlas glyph_atlas;
    const UnicodeGlyphRasterizer* glyph_rasterizer_override = nullptr; // optional test hook
    bool atlas_draw_inline = false; // tests: draw on the calling thread

    // Optional one-shot copy for the overlay. Null means there is no overlay,
    // and the atlas is still published as a game picture. False asks the caller
    // to keep the pixels and try again.
    using OverlayGameAtlasStore = bool (*)(const uint8_t* rgba, uint32_t width,
                                           uint32_t height) noexcept;
    OverlayGameAtlasStore overlay_game_atlas_store = nullptr;

    // Game texture sets and single UI pictures VISE holds for scripts
    // (texture_set_request).
    struct HeldTextureSet {
        uint64_t key = 0u; // 0: free
        uint32_t index = 0u;
        uint32_t unused = 0u; // keeps `object` on 16 bytes without padding
        alignas(16) unsigned char object[64]{};
    };
    static constexpr std::size_t max_texture_sets = 32u;
    bool texture_sets_ready = false;               // the set calls are byte-checked
    bool ui_pictures_ready = false;                // and those for single UI pictures
    std::atomic<bool> texture_sets_faulted{false}; // a set call faulted: off for the session
    std::atomic<bool> texture_sets_closing{false}; // VISE is unloading: no new holds
    // Shutdown asks the game thread to give the holds back (game_ui_release_on_game_thread);
    // game_ui_game_thread_tick answers once it has.
    std::atomic<uint32_t> texture_set_release_asked{0u};
    std::atomic<uint32_t> texture_set_release_done{0u};
    std::atomic<bool> texture_set_release_failed{false}; // a hold was lost to a fault
    std::mutex texture_set_mutex;                  // guards `texture_sets`
    std::array<HeldTextureSet, max_texture_sets> texture_sets{};
    std::mutex picture_mutex; // guards `pictures` and `aliases`
    std::mutex picture_write_mutex; // serializes store changes across script and map calls
    // picture_load and picture_rgba share these, for all scripts and plugins.
    static constexpr std::size_t max_pictures = 256u;
    std::array<PictureEntry, max_pictures> pictures{};
    // Ownership transfers are serialized with the game-thread drain.
    std::mutex picture_retirement_mutex;
    struct RetiredPicture {
        void* texture = nullptr;
        void* dictionary = nullptr;
        uint32_t frames_remaining = 30u;
    };
    static constexpr uint32_t picture_retirement_frames = 30u;
    std::vector<RetiredPicture> retired_pictures;
    uint32_t picture_retirement_frame = 0u;
    bool picture_retirement_frame_seen = false;
    std::chrono::steady_clock::time_point picture_retirement_tick{};

    std::array<PictureAlias, 16> aliases{};
    std::mutex track_mutex;
    std::array<NoticeEntry, 32> notices{};
    uint64_t next_notice_order = 1u;
    std::array<PromptEntry, 32> prompts{};
    std::array<GroupEntry, 16> groups{};
    uint32_t next_group_id = 0x40000001u;

    struct RadioStation {
        uint32_t id = 0u;
        uint32_t station_name = 0u;
        uint32_t display_name = 0u;
        uint64_t icon_key = 0u;
        uint32_t icon_hash = 0u;
    };
    std::mutex radio_mutex; // guards the fields below
    std::array<RadioStation, 16> radio_stations{};
    uint32_t next_radio_id = 1u;
    std::vector<uint8_t> radio_title_entries; // cached 0x18-byte title entries
    uint32_t radio_title_count = 0u;
    void* radio_object = nullptr;
    bool radio_registry_ok = false; // audRadioAudioEntity symbols verified
    uint32_t radio_published = 0u;  // registry slots replaced by our stations

    std::atomic<uint32_t> phone_screen_x_bits{0x3F466666u}; // 0.775f
    std::atomic<uint32_t> phone_screen_y_bits{0x3EE3D70Au}; // 0.445f
    std::atomic<uint32_t> phone_screen_w_bits{0x3E333333u}; // 0.175f
    std::atomic<uint32_t> phone_screen_h_bits{0x3EF851ECu}; // 0.485f

    std::array<char, 1024> status_text{};
    // Preformatted statuses for fault-disabled map surfaces; status() answers them lock-free.
    std::array<char, 1024> status_text_map_off{};
    std::array<char, 1024> status_text_sprites_off{};
    std::array<char, 1024> status_text_map_both_off{};
    std::array<char, 1024> status_text_rows_off{};
    std::array<char, 1024> status_text_rows_sprites_off{};
    uint32_t status_hud_verified = 0u;
    uint32_t status_hud_missing = 0u;
    uint32_t status_prompt_verified = 0u;
    uint32_t status_picture_verified = 0u;
    uint32_t status_page_verified = 0u;
    uint32_t status_radio_verified = 0u;
    uint32_t status_phone_verified = 0u;
    uint32_t status_pause_verified = 0u;
    uint32_t status_settings_verified = 0u;
    uint32_t status_settings_pages_verified = 0u;
    uint32_t status_map_verified = 0u;
    uint32_t status_map_sprites_verified = 0u;
    uint32_t status_map_rows_verified = 0u;
    vise_gameui_api_v1 api{};

    // Last good software-raster uploads. The pixel buffer is reused so a
    // 512x1024 frame does not allocate every tick.
    struct RasterFrameSlot {
        std::string name;
        uint32_t width = 0u;
        uint32_t height = 0u;
        uint64_t hash = 0u;
        uint64_t key = 0u;
        bool good = false;
    };
    std::vector<RasterFrameSlot> raster_frames;
    std::vector<uint8_t> raster_pixels;
    std::vector<uint8_t> raster_game_alpha;
    std::vector<uint8_t> raster_unicode_alpha;

    GameUiRuntime() = default;
    ~GameUiRuntime() noexcept;
};

// The script command hashes the prompt path and notice_cancel use. They are
// checked against the registry (whose handlers are verified by their own
// embedded id) before any call.
inline constexpr uint64_t gameui_clear_message_request_hash = 0x028F05B3DB4CB0FAull;
inline constexpr uint64_t gameui_prompt_register_begin_hash = 0xA5AE6BE6FB06821Bull;
inline constexpr uint64_t gameui_prompt_set_control_action_hash = 0x6B5F7DA74ACAD48Bull;
inline constexpr uint64_t gameui_prompt_set_type_hash = 0x6406DC4E0B5A3BAFull;
inline constexpr uint64_t gameui_prompt_set_standard_mode_hash = 0x66888BE43399A986ull;
inline constexpr uint64_t gameui_prompt_end_registration_hash = 0x5DD527460855D969ull;
inline constexpr uint64_t gameui_prompt_is_valid_hash = 0x22EA7656CB8B9604ull;
inline constexpr uint64_t gameui_prompt_is_just_pressed_hash = 0xE2C0533AD878339Eull;
inline constexpr uint64_t gameui_prompt_delete_hash = 0xB2EC30A6FF121772ull;
inline constexpr uint32_t gameui_prompt_control_action = 0x5181713Du; // INPUT_CONTEXT_A
inline constexpr std::array<uint32_t, 4> gameui_group_control_actions = {
    0x5181713Du, // INPUT_CONTEXT_A
    0xE3BF959Bu, // INPUT_CONTEXT_X
    0xD51B784Fu, // INPUT_CONTEXT_Y
    0x3B24C470u, // INPUT_CONTEXT_B
};

// The title's 64-bit texture-dictionary key for a picture name: the low half
// of MurmurHash3 x64-128 (seed 0, lowercased). Exposed for the test host's
// known-key check.
uint64_t game_ui_picture_key(std::string_view name) noexcept;
// Binds the live texture-set calls to runtime.image_base, whose code the
// caller has checked. Exposed for the test host, which runs them against an
// image of its own.
void game_ui_bind_texture_sets(GameUiRuntime& runtime) noexcept;
inline constexpr uint32_t picture_rgba_max_side = 4096u;
// picture_load (WIC) refuses a side above this, and the asset override uses
// the same limit. The old 512 cap was added after a wrapped 1280x720 crashed
// larp-image; it also dropped every portrait wallpaper, which the phone then
// drew as a missing grey texture.
inline constexpr uint32_t picture_override_max_side = 2048u;
constexpr bool valid_picture_rgba(uint32_t width, uint32_t height, std::size_t byte_len) noexcept
{
    return width > 0u && height > 0u && width <= picture_rgba_max_side &&
           height <= picture_rgba_max_side &&
           byte_len == static_cast<std::size_t>(width) * height * 4u;
}

// Page text hook. Every label is a hash; our range starts at 0x4C415250 and
// holds at most 256 strings. game_ui_text_add returns the hash (0 when the
// string is empty, too long, has a control byte, or the map is full).
// game_ui_text_lookup_entry returns the synthetic text entry for one of our
// hashes, or null. The hook detour and the button-event detour read/write only
// these bounded maps; install their trampolines before enabling pages.
uint32_t game_ui_text_add(std::string_view text) noexcept;
// Serve one fixed hash (the Settings section title 0x4D214AAC) from the same
// synthetic-entry path. Other hashes are refused so title texts are never
// intercepted.
uint32_t game_ui_text_add_fixed(uint32_t hash, std::string_view text) noexcept;
void* game_ui_text_lookup_entry(uint32_t hash) noexcept;
bool game_ui_text_is_ours(uint32_t hash) noexcept;
void game_ui_text_reset() noexcept;
std::atomic<void*>& game_ui_text_original() noexcept;
std::atomic<void*>& game_ui_button_original() noexcept;
std::atomic<void*>& game_ui_alert_tick_original() noexcept;
// Asked on every LocalizedText lookup: the hash whose set text stands in for
// `hash` right now, or 0 for none. Any thread. Null turns it off.
using GameUiTextRedirect = uint32_t (*)(uint32_t hash) noexcept;
void game_ui_text_set_redirect(GameUiTextRedirect redirect) noexcept;
void game_ui_text_hook_install(void* original) noexcept;
void game_ui_button_hook_install(void* original) noexcept;
void game_ui_set_override_ready(GameUiRuntime& runtime, bool ready) noexcept;
void game_ui_set_text_ready(GameUiRuntime& runtime, bool ready) noexcept;
void game_ui_set_pages_ready(GameUiRuntime& runtime, bool text_hook_active) noexcept;
void game_ui_drain_pending_page_ops(GameUiRuntime& runtime, bool check_alert_mutex = false) noexcept;
void game_ui_radio_hook_install(void* original) noexcept;
// The full name the game finds a file of an archive by: the archive's folder
// (its path up to its file name; descriptor +0x38 path, +0x0E name offset,
// +0x47 short-name flag; archive +0x78 folder length, which must agree once
// set) and the
// file's name. False (out unchanged) for a name with a device (':'), an
// archive without such a path, or too little room. Reads game memory: live
// callers run it under the fault guard.
bool game_archive_full_name(const void* archive, const char* entry, char* out,
                            std::size_t out_size) noexcept;
// An archive the game has just opened: its name is kept when it has scaleform
// or font in it, and the font file is read from the font archive.
void game_ui_archive_opened(GameUiRuntime& runtime, void* archive, bool readable = true) noexcept;
// Where the detours of the game's two archive factories (descriptor vtable
// 0x062FD890 slots 1 and 2) find the originals: handed to InlineHook::install,
// which fills it before the patch goes in.
std::atomic<void*>* game_ui_archive_original(bool plain) noexcept;
// Tries the reads that failed as their archives opened again, while the
// game's table still holds the archive; an archive that closed is let go.
// True while any are left.
bool game_ui_archive_poll(GameUiRuntime& runtime) noexcept;
// As soon as the game image is found (before init_game_ui): the archive calls
// on, so the factory detours can read from what the game opens while it
// starts. False when the archive code does not match.
bool game_ui_archive_watch_start(GameUiRuntime& runtime, uint64_t image_base,
                                 uint32_t image_size) noexcept;
void game_ui_set_radio_ready(GameUiRuntime& runtime, bool hook_installed) noexcept;
void game_ui_set_pause_ready(GameUiRuntime& runtime, bool ready) noexcept;
void game_ui_set_settings_ready(GameUiRuntime& runtime, bool ready) noexcept;
void game_ui_set_settings_pages_ready(GameUiRuntime& runtime, bool ready) noexcept;
void game_ui_set_settings_page_change_callback(
    GameUiRuntime& runtime,
    void (*on_change)(void* user, uint32_t page_id, uint32_t row_id) noexcept,
    void* user) noexcept;
vise_status_t game_ui_pause_plugin_row_add(
    GameUiRuntime& runtime, std::string_view label, uint32_t* out_id) noexcept;
vise_status_t game_ui_pause_plugin_row_add_ex(
    GameUiRuntime& runtime, std::string_view label, uint32_t icon_kind,
    uint32_t icon_index, uint64_t icon_key, uint32_t* out_id) noexcept;
// Whether the title shows its pause menu now, asked of the title itself.
bool game_ui_pause_menu_open(GameUiRuntime& runtime) noexcept;
vise_status_t game_ui_pause_plugin_row_remove(
    GameUiRuntime& runtime, uint32_t id) noexcept;
vise_status_t game_ui_pause_plugin_set_page_active(
    GameUiRuntime& runtime, uint32_t id, bool active, bool restore_focus) noexcept;
void game_ui_set_pause_callbacks(
    GameUiRuntime& runtime,
    int32_t (*on_select)(void* user, uint32_t row_id) noexcept,
    int32_t (*on_command)(void* user, uint32_t row_id, uint32_t kind,
                          uint64_t event_rva, void* router, void* event) noexcept,
    void (*on_rebuilt)(void* user) noexcept,
    void* user) noexcept;
struct GameUiPauseTrampolines {
    std::atomic<void*> parse{nullptr};
    std::atomic<void*> attach{nullptr};
    std::atomic<void*> send{nullptr};
    std::atomic<void*> route{nullptr};
};
GameUiPauseTrampolines& game_ui_pause_trampolines() noexcept;
std::atomic<void*>& game_ui_settings_count_original() noexcept;
std::atomic<void*>& game_ui_settings_change_original() noexcept;
void game_ui_settings_hook_install(void* count_original, void* change_original) noexcept;
struct GameUiSettingsPagesTrampolines {
    std::atomic<void*> fill_tabs{nullptr};
    std::atomic<void*> fill_rows{nullptr};
    std::atomic<void*> press_a{nullptr};
    std::atomic<void*> value_changed{nullptr};
    std::atomic<void*> restore_all{nullptr};
    std::atomic<void*> restore_one{nullptr};
    std::atomic<void*> to_text{nullptr};
    std::atomic<void*> update{nullptr};
};
GameUiSettingsPagesTrampolines& game_ui_settings_pages_trampolines() noexcept;
uint32_t game_ui_settings_page_word_text(GameUiRuntime& runtime, int32_t value) noexcept;
struct GameUiPhoneTrampolines {
    std::atomic<void*> register_object{}, unregister_object{}, field{}, cleared{}, text{};
};
GameUiPhoneTrampolines& game_ui_phone_trampolines() noexcept;
void game_ui_phone_hook_install(
    void* register_original,
    void* unregister_original,
    void* field_original,
    void* cleared_original,
    void* text_original) noexcept;
void game_ui_clear_phone_reminders(GameUiRuntime& runtime) noexcept;
int game_ui_phone_reminders(GameUiRuntime& runtime, GameUiRuntime::PhoneReminder* out, int cap) noexcept;
bool game_ui_pause_row_state(GameUiRuntime& runtime, uint32_t row_id,
                             bool& out_ready, bool& out_in_list, bool& out_focused) noexcept;
uint32_t game_ui_radio_station_key(GameUiRuntime& runtime, uint32_t station_id) noexcept;
void game_ui_set_phone_ready(GameUiRuntime& runtime, bool hooks_installed) noexcept;
// Where the phone's page keys are read (tests). With neither source set: the
// keyboard's arrow keys (GetAsyncKeyState) and an XInput controller's D-pad
// and left stick, while the game window is in front. Either source set takes
// the place of both devices.
using GameUiPhoneKeyFn = bool (*)(int virtual_key) noexcept;
// A controller: XInput's button bits and the left stick (up is positive).
struct GameUiPhonePad {
    uint16_t buttons;
    int16_t stick_x;
    int16_t stick_y;
};
using GameUiPhonePadFn = bool (*)(GameUiPhonePad& pad) noexcept;
void game_ui_set_phone_key_source(GameUiPhoneKeyFn fn) noexcept;
void game_ui_set_phone_pad_source(GameUiPhonePadFn fn) noexcept;
// Page turns keep the column: Down lands on the new page's top row and Up on
// the column's lowest tile (the bottom row, or the row above a short one), in
// the column the turn came from (on the page's last tile when the page has
// fewer tiles than that).
uint32_t game_ui_phone_column_slot(uint32_t from, bool down, uint32_t count) noexcept;
// What the view's focus pick (0x14232F000) fills in. On the phone grid's
// panel the position is the child index and both second values are -1.
struct GameUiFocusPick {
    void* widget;       // the tile
    int32_t index;      // its child index in the panel
    int32_t index_b;
    int32_t position;   // where the arrow keys move on from
    int32_t position_b;
};
static_assert(sizeof(GameUiFocusPick) == 24u);
std::atomic<void*>& game_ui_phone_focus_pick_original() noexcept;
// The return address of the view reset's pick call and the vtable of the
// phone grid's panel class, for the focus pick detour.
void game_ui_phone_focus_pick_install(const void* reset_return, const void* grid_panel_vtable) noexcept;
// The detour's work on the reset's pick (tests call it directly): after a
// key turn, a pick of the phone grid's first tile becomes the tile in the
// turn's column. True when the pick was changed.
bool game_ui_phone_column_pick(GameUiRuntime& runtime, GameUiFocusPick& pick) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_focus_pick(
    uint32_t skip, uint32_t option, void* out, void* panel, uint32_t mode, uint8_t flag) noexcept;
void game_ui_set_phone_contacts_ready(GameUiRuntime& runtime, bool hooks_installed) noexcept;
void game_ui_set_phone_item_source_ready(GameUiRuntime& runtime, bool hook_installed) noexcept;
void game_ui_set_phone_events_ready(GameUiRuntime& runtime, bool hooks_installed) noexcept;
std::atomic<void*>& game_ui_phone_event_original() noexcept;
inline constexpr uint32_t phone_flow_start_rva = 0x0402F120u;
std::atomic<void*>& game_ui_phone_flow_original() noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_phone_flow_start(void* flow, uint32_t entry) noexcept;
// PengVIn: unpublishes the phone flow runtime and waits for in-flight staged call-site hooks to drain.
bool game_ui_phone_flow_stop() noexcept;
std::atomic<void*>& game_ui_phone_item_source_original() noexcept;
// The style test's call target: the call hook publishes the title's set
// lookup here before its patch goes live.
std::atomic<void*>& game_ui_map_style_test_original() noexcept;
std::atomic<void*>& game_ui_map_sprite_lookup_original() noexcept;
std::atomic<void*>& game_ui_map_sprite_setter_original() noexcept;
void game_ui_map_set_return_addrs(uintptr_t list_ret, uintptr_t setter_ret) noexcept;
// Publishes the runtime to the map detours when the hooks are in. A core
// restart keeps the names and records; the holds were the old scripts'.
void game_ui_set_map_ready(GameUiRuntime& runtime, bool hooks_installed) noexcept;
void game_ui_set_map_sprites_ready(
    GameUiRuntime& runtime,
    bool sprite_hook_installed,
    bool list_hook_installed,
    bool sizing_hook_installed) noexcept;
// Unpublishes the runtime, so the detours pass every call to the title's own
// code, and waits up to 500 ms for detour calls still reading it. False if one
// is still in.
bool game_ui_map_stop() noexcept;
bool game_ui_map_sprites_stop() noexcept;
void game_ui_page_events_reset() noexcept;

// Detours for the pause list and the Settings rows. Installed by the core only
// after the address table and the data vtables byte-match for the build.
extern "C" void VISE_GAME_CALL game_ui_pause_parse_array(
    void* parser, void* element, void* destination) noexcept;
extern "C" void VISE_GAME_CALL game_ui_pause_attach(
    void* node, void* root, uint8_t first) noexcept;
extern "C" void VISE_GAME_CALL game_ui_pause_send(void* widget, void* message) noexcept;
extern "C" int VISE_GAME_CALL game_ui_pause_route(void* router, void* event) noexcept;
extern "C" int VISE_GAME_CALL game_ui_settings_section_count(
    void* rows, uint32_t* count) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_value_change(
    void* page, void* address) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_fill_tabs(void* screen) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_fill_rows(void* rows, const uint32_t* tab) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_press_a(void* screen) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_value_changed(void* value) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_restore_all(void* screen) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_restore_one(void* screen) noexcept;
extern "C" uint32_t VISE_GAME_CALL game_ui_settings_to_text(
    void* list, void* to, uint64_t size, uint32_t type, void* rule,
    const void* from, uint64_t from_size, uint8_t from_type, void* from_rule) noexcept;
extern "C" void VISE_GAME_CALL game_ui_settings_update(void* screen) noexcept;

struct GameUiPictureTrampolines {
    std::atomic<void*> asset{nullptr};
    std::atomic<void*> ready{nullptr};
    std::atomic<void*> size{nullptr};
};
GameUiPictureTrampolines& game_ui_picture_trampolines() noexcept;

extern "C" void* VISE_GAME_CALL game_ui_asset_override(
    void* context,
    void* data,
    uint64_t asset_key,
    void* place) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_picture_ready(const void* reference) noexcept;
extern "C" void VISE_GAME_CALL game_ui_picture_size(float* out_size, uint64_t key) noexcept;
extern "C" void VISE_GAME_CALL game_ui_radio_parser(void* parser, void* storage_field) noexcept;
extern "C" void** VISE_GAME_CALL game_ui_archive_create(void* source, void** out, uint64_t a3, void* a4,
                                                   void* a5, uint64_t a6, uint64_t a7) noexcept;
extern "C" void** VISE_GAME_CALL game_ui_archive_create_plain(void* source, void** out, void* a3,
                                                         void* a4) noexcept;
extern "C" void* VISE_GAME_CALL game_ui_text_lookup(
    void* table,
    uint32_t hash,
    uint8_t exact,
    void* table_found) noexcept;
extern "C" void VISE_GAME_CALL game_ui_button_event(void* manager, void* payload) noexcept;
extern "C" void VISE_GAME_CALL game_ui_alert_tick(void* manager) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_register_object(void* cell, void* context) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_unregister_object(void* cell, void* context) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_field_changed(void* cell, void* context) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_array_cleared(void* cell, void* context) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_text_created(void* cell, void* context) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_peek_message(void* cell, void* context) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_phone_event_peek(uint32_t channel, void* event) noexcept;
extern "C" void VISE_GAME_CALL game_ui_phone_item_source_request(
    void* base, uint32_t start, uint32_t end) noexcept;

// Notifies the UI that a script field changed, under the UI lock, the way the
// phone's writes do; false while the phone hooks are not ready.
bool game_ui_notify_field(uint64_t field) noexcept;

// Map styles: the title's style search, replaced whole, and the map's style
// set test, at its call of the set lookup.
extern "C" const void* VISE_GAME_CALL game_ui_map_style_search(
    const void* table, uint16_t count, uint32_t key) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_map_style_shown(const void* set, uint32_t key) noexcept;

// Custom map blip sprites and sizing: sprite lookup replaced whole (choosing
// the pin's head-only record for the verified list caller) and sprite setter
// hooked at its aligned entry (scaling only the verified blip caller).
extern "C" const void* VISE_GAME_CALL game_ui_map_sprite_lookup(uint32_t key) noexcept;
extern "C" uint64_t VISE_GAME_CALL game_ui_map_set_sprite(
    void* icon, uint32_t key, uint64_t a3, uint64_t a4) noexcept;
const void* game_ui_map_sprite_lookup_from(uint32_t key, uintptr_t caller_ret) noexcept;
uint64_t game_ui_map_set_sprite_from(
    void* icon, uint32_t key, uint64_t a3, uint64_t a4, uintptr_t caller_ret) noexcept;

// Pause-map filter rows and nested groups.
struct GameUiMapRowTrampolines {
    std::atomic<void*> cat_setter{nullptr};
    std::atomic<void*> cat_test_0{nullptr};
    std::atomic<void*> cat_test_1{nullptr};
    std::atomic<void*> first_search_0{nullptr};
    std::atomic<void*> first_search_1{nullptr};
    std::atomic<void*> first_search_2{nullptr};
    std::atomic<void*> second_search{nullptr};
    std::atomic<void*> record_search{nullptr};
    std::atomic<void*> push{nullptr};
    std::atomic<void*> row_colour{nullptr};
    std::atomic<void*> register_type{nullptr};
    std::atomic<void*> event_deliver{nullptr};
    std::atomic<void*> invoke{nullptr};
};
GameUiMapRowTrampolines& game_ui_map_row_trampolines() noexcept;
void game_ui_set_map_rows_ready(
    GameUiRuntime& runtime, bool hooks_installed, bool colour_hook_installed) noexcept;
bool game_ui_restore_map_strip(GameUiRuntime& runtime, std::chrono::milliseconds wait) noexcept;
bool game_ui_map_rows_stop() noexcept;
void game_ui_map_rows_tick() noexcept;

extern "C" void VISE_GAME_CALL game_ui_map_cat_set(void* blip, uint32_t hash) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_map_cat_shown_0(const void* set, uint32_t hash) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_map_cat_shown_1(const void* set, uint32_t hash) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_map_row_search_shown_0(
    const void* table, uint16_t count, uint32_t group, uint32_t key, const void** out) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_map_row_search_shown_1(
    const void* table, uint16_t count, uint32_t group, uint32_t key, const void** out) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_map_row_search_shown_2(
    const void* table, uint16_t count, uint32_t group, uint32_t key, const void** out) noexcept;
extern "C" uint8_t VISE_GAME_CALL game_ui_map_row_search_highlight(
    const void* table, uint16_t count, uint32_t group, uint32_t key, const void** out) noexcept;
extern "C" const void* VISE_GAME_CALL game_ui_map_row_record_search(
    const void* records, uint16_t count, uint32_t key) noexcept;
extern "C" void VISE_GAME_CALL game_ui_map_row_push(const uint32_t* key) noexcept;
extern "C" void VISE_GAME_CALL game_ui_map_row_colour(const void* element, uint32_t* out_colour) noexcept;
extern "C" void VISE_GAME_CALL game_ui_map_row_register_type(void* cell, void* context) noexcept;
extern "C" void VISE_GAME_CALL game_ui_map_row_event_deliver(
    const uint32_t* listener, const uint32_t* event) noexcept;
extern "C" void VISE_GAME_CALL game_ui_map_row_invoke(void* call) noexcept;

void game_ui_set_prompt_stack_ready(GameUiRuntime& runtime, bool ready) noexcept;
bool game_ui_any_settings_page_active(GameUiRuntime& runtime) noexcept;
bool game_ui_any_settings_page_pending_or_active(GameUiRuntime& runtime) noexcept;
// Caller holds prompt_stack_mutex across a complete sample.
void game_ui_record_observed_prompt(
    GameUiRuntime& runtime, uint32_t hash, uint64_t now_ms) noexcept;
vise_status_t game_ui_prompt_stack_snapshot_at(
    GameUiRuntime& runtime,
    uint32_t window_ms,
    uint64_t now_ms,
    vise_gameui_prompt_stack_v1* out_stack) noexcept;

} // namespace vise::core

#endif /* VISE_GAME_UI_RUNTIME_HPP */
