#ifndef VISE_LUAU_H
#define VISE_LUAU_H

#include <vise.h>
#include <vise/game_ui.hpp>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_LUAU_MAX_SOURCE_BYTES (256u * 1024u)

/* Optional cooperating host interface. Calls share the plugin's host thread.
 * Queue UTF-8 source after init. The plugin copies it and attempts the latest
 * queued edit on the next host tick. A failed edit preserves the running VM. */
typedef vise_status_t (VISE_CALL *vise_luau_queue_source_fn)(vise_str_view_t source);

#define VISE_LUAU_QUEUE_SOURCE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_queue_source

/* Select one trusted, absolute UTF-8 directory on the host thread before
 * queueing source. Watches regular direct .luau children in filename order.
 * One-folder packages are discovered once as <directory>/../packages/<id>/vise.mod.json;
 * packages/.disabled is skipped and each package contributes exactly one entry. */
typedef vise_status_t (VISE_CALL *vise_luau_watch_directory_fn)(vise_str_view_t directory);

#define VISE_LUAU_WATCH_DIRECTORY \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_watch_directory

/* Optional extended watcher. A host with a nested scripts_dir can identify
 * the trusted VISE root for the shared Mods key without searching ancestors.
 * The original entry point remains available to older hosts. */
typedef vise_status_t (VISE_CALL *vise_luau_watch_directory_with_root_fn)(
    vise_str_view_t directory, vise_str_view_t root);

#define VISE_LUAU_WATCH_DIRECTORY_WITH_ROOT \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_watch_directory_with_root

/* Color targets for vise_luau_ui_bridge_v1::push_color. */
typedef enum vise_luau_ui_color_target {
    VISE_LUAU_UI_COLOR_WINDOW_BG = 0,
    VISE_LUAU_UI_COLOR_TEXT = 1,
    VISE_LUAU_UI_COLOR_BUTTON = 2,
    VISE_LUAU_UI_COLOR_BUTTON_HOVER = 3,
    VISE_LUAU_UI_COLOR_BORDER = 4,
    VISE_LUAU_UI_COLOR_TITLE_BG = 5
} vise_luau_ui_color_target_t;

/* Bitflags for vise_luau_ui_bridge_v1::begin_window. */
enum {
    VISE_LUAU_UI_WINDOW_NONE = 0u,
    VISE_LUAU_UI_WINDOW_NO_TITLE = 1u << 0u,
    VISE_LUAU_UI_WINDOW_NO_RESIZE = 1u << 1u,
    VISE_LUAU_UI_WINDOW_NO_MOVE = 1u << 2u,
    VISE_LUAU_UI_WINDOW_NO_BG = 1u << 3u,
    VISE_LUAU_UI_WINDOW_AUTO_RESIZE = 1u << 4u
};

/*
 * Size-tagged optional C UI bridge supplied by a host overlay renderer.
 * All callbacks must be non-throwing (noexcept) C functions invoked on the
 * host's render thread during vise_luau_dispatch_ui().
 *
 * - Set size = sizeof(vise_luau_ui_bridge_v1).
 * - Negative x/y/w/h values in begin_window request host default positioning/sizing.
 * - end_window is always paired once after every begin_window call (matching
 *   Dear ImGui Begin/End semantics); the script body runs only when begin_window
 *   returns non-zero.
 */
typedef struct vise_luau_ui_bridge_v1 {
    uint32_t size;
    void *ctx;

    int (VISE_CALL *begin_window)(
        void *ctx,
        const char *title,
        float x,
        float y,
        float w,
        float h,
        uint32_t flags);
    void (VISE_CALL *end_window)(void *ctx);

    void (VISE_CALL *text)(void *ctx, const char *text);
    int (VISE_CALL *button)(void *ctx, const char *label);
    int (VISE_CALL *checkbox)(void *ctx, const char *label, int *in_out_checked);
    int (VISE_CALL *slider_float)(
        void *ctx,
        const char *label,
        float *in_out_val,
        float min_v,
        float max_v);
    int (VISE_CALL *slider_int)(
        void *ctx,
        const char *label,
        int *in_out_val,
        int min_v,
        int max_v);
    void (VISE_CALL *separator)(void *ctx);
    void (VISE_CALL *same_line)(void *ctx);

    void (VISE_CALL *push_color)(
        void *ctx,
        uint32_t target,
        float r,
        float g,
        float b,
        float a);
    void (VISE_CALL *pop_color)(void *ctx, int count);

    void (VISE_CALL *draw_rect)(
        void *ctx,
        float x,
        float y,
        float w,
        float h,
        float r,
        float g,
        float b,
        float a,
        float rounding);
    void (VISE_CALL *draw_text)(
        void *ctx,
        float x,
        float y,
        const char *text,
        float r,
        float g,
        float b,
        float a);
    void (VISE_CALL *draw_line)(
        void *ctx,
        float x1,
        float y1,
        float x2,
        float y2,
        float r,
        float g,
        float b,
        float a,
        float thickness);
    int (VISE_CALL *draw_image)(
        void *ctx,
        const char *path,
        float x,
        float y,
        float w,
        float h,
        float r,
        float g,
        float b,
        float a);

    /* Appended. Hosts older than custom fonts omit these; check
     * size >= offsetof(field) + sizeof(field) before calling. */
    uint32_t (VISE_CALL *load_font)(void *ctx, const char *path, float size_px);
    int (VISE_CALL *push_font)(void *ctx, uint32_t font_id);
    void (VISE_CALL *pop_font)(void *ctx);
    void (VISE_CALL *measure_text)(
        void *ctx,
        const char *text,
        uint32_t font_id,
        float *out_w,
        float *out_h);
    void (VISE_CALL *draw_text_ex)(
        void *ctx,
        float x,
        float y,
        const char *text,
        float r,
        float g,
        float b,
        float a,
        uint32_t font_id);

    /* Appended for live streaming RGBA8 canvases and clipped phone/HUD layout.
     * Check size >= offsetof(field) + sizeof(field) before calling. */
    uint32_t (VISE_CALL *create_canvas)(void *ctx, uint32_t width, uint32_t height);
    int (VISE_CALL *update_canvas)(
        void *ctx,
        uint32_t canvas_id,
        const uint8_t *rgba,
        size_t byte_len,
        uint32_t stride_bytes);
    int (VISE_CALL *draw_canvas)(
        void *ctx,
        uint32_t canvas_id,
        float x,
        float y,
        float w,
        float h,
        float r,
        float g,
        float b,
        float a);
    void (VISE_CALL *destroy_canvas)(void *ctx, uint32_t canvas_id);
    void (VISE_CALL *get_viewport_size)(void *ctx, float *out_w, float *out_h);
    void (VISE_CALL *push_clip_rect)(void *ctx, float x, float y, float w, float h);
    void (VISE_CALL *pop_clip_rect)(void *ctx);
    void (VISE_CALL *draw_rect_outline)(
        void *ctx,
        float x,
        float y,
        float w,
        float h,
        float r,
        float g,
        float b,
        float a,
        float rounding,
        float thickness);

    /* One UV rectangle of the static game atlas. The host uploads that picture
     * once. Check size >= offsetof(field) + sizeof(field) before calling. */
    int (VISE_CALL *draw_game_atlas)(
        void *ctx,
        float x,
        float y,
        float w,
        float h,
        float u0,
        float v0,
        float u1,
        float v1,
        float r,
        float g,
        float b,
        float a);

    /* Appended from vise_draw_api_v1 (ABI 1.8 text, ABI 1.10 gradient).
     * Check size >= offsetof(field) + sizeof(field) before calling. Older hosts
     * leave these null. direction is VISE_GRADIENT_HORIZONTAL (0) or
     * VISE_GRADIENT_VERTICAL (1). weight is VISE_TEXT_WEIGHT_*. align is
     * VISE_TEXT_ALIGN_*. */
    void (VISE_CALL *draw_rect_gradient)(
        void *ctx,
        float x,
        float y,
        float w,
        float h,
        float r0,
        float g0,
        float b0,
        float a0,
        float r1,
        float g1,
        float b1,
        float a1,
        int32_t direction);
    void (VISE_CALL *draw_text_px)(
        void *ctx,
        float x,
        float y,
        const char *text,
        float size_px,
        int32_t weight,
        float r,
        float g,
        float b,
        float a,
        int32_t align);
    void (VISE_CALL *measure_text_px)(
        void *ctx,
        const char *text,
        float size_px,
        int32_t weight,
        float *out_w,
        float *out_h);
} vise_luau_ui_bridge_v1;

/* Bind or clear the optional host UI bridge. Passing NULL clears the bridge.
 * Thread-safe with respect to host ticks and UI dispatch. */
typedef vise_status_t (VISE_CALL *vise_luau_set_ui_bridge_fn)(
    const vise_luau_ui_bridge_v1 *bridge);

#define VISE_LUAU_SET_UI_BRIDGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_set_ui_bridge

/* Bind or clear the native Game UI table (vise/game_ui.hpp). The core passes
 * its table after it verified the game's code; NULL clears it. Until a table
 * is bound, available() returns false. Hosts may provide a partial callback
 * table. Missing operations return false, "not_supported" for the base API.
 * Optional extensions retain their documented unavailable return values. */
typedef vise_status_t (VISE_CALL *vise_luau_set_gameui_bridge_fn)(
    const vise_gameui_api_v1 *bridge);

#define VISE_LUAU_SET_GAMEUI_BRIDGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL \
        vise_luau_set_gameui_bridge

/* Bind or clear the spawn interception table (vise/spawn_intercept.hpp).
 * Passing NULL clears the bridge and detaches script spawn filters. */
struct vise_spawn_intercept_api_v1;
typedef vise_status_t (VISE_CALL *vise_luau_set_spawn_bridge_fn)(
    const struct vise_spawn_intercept_api_v1 *bridge);

#define VISE_LUAU_SET_SPAWN_BRIDGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL \
        vise_luau_set_spawn_bridge

/* Bind or clear the skeletal pose FK override table (vise.anim_pose.v1).
 * Passing NULL clears the bridge and releases script pose overrides. */
typedef vise_status_t (VISE_CALL *vise_luau_set_anim_pose_bridge_fn)(
    const vise_anim_pose_api_v1 *bridge);

#define VISE_LUAU_SET_ANIM_POSE_BRIDGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL \
        vise_luau_set_anim_pose_bridge

/* Bind or clear the gun-shop catalog table (vise.shop). Passing NULL clears
 * the bridge and releases script shop registrations. The struct lives in
 * vise/shop_catalog.hpp; this header stays C-compatible. */
struct vise_shop_catalog_api_v1;
typedef vise_status_t (VISE_CALL *vise_luau_set_shop_bridge_fn)(
    const struct vise_shop_catalog_api_v1 *bridge);

#define VISE_LUAU_SET_SHOP_BRIDGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL \
        vise_luau_set_shop_bridge

/* Bind or clear the weapon-wheel item catalog (vise.item). Passing NULL clears
 * the bridge. Rows already published stay until the host restores the catalogs.
 * The struct lives in vise/item_catalog.hpp; this header stays C-compatible. */
struct vise_item_catalog_api_v1;
typedef vise_status_t (VISE_CALL *vise_luau_set_item_catalog_bridge_fn)(
    const struct vise_item_catalog_api_v1 *bridge);

#define VISE_LUAU_SET_ITEM_CATALOG_BRIDGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL \
        vise_luau_set_item_catalog_bridge

/* Bind or clear the standalone weapon registration table (vise.weapon.register).
 * Passing NULL clears the bridge. The struct lives in vise/weapon_register.hpp;
 * this header stays C-compatible. */
struct vise_weapon_api_v1;
typedef vise_status_t (VISE_CALL *vise_luau_set_weapon_bridge_fn)(
    const struct vise_weapon_api_v1 *bridge);

#define VISE_LUAU_SET_WEAPON_BRIDGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL \
        vise_luau_set_weapon_bridge

/* Invoke registered vise.ui.on_menu (when overlay_open != 0) and vise.ui.on_hud
 * (every frame) callbacks across all loaded scripts on the render thread.
 * Thread-safe with respect to script ticks; vise.native.call remains unavailable
 * inside UI callbacks. */
typedef vise_status_t (VISE_CALL *vise_luau_dispatch_ui_fn)(int overlay_open);

#define VISE_LUAU_DISPATCH_UI \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_dispatch_ui

/* Synchronous offline native tests only. Returns the extent of a str or buf
 * cell in the current call. The pointer expires when the native returns.
 * Only buf and sbuf cells allow writes. Scalars have no associated span. */
typedef struct vise_luau_test_span {
    void* data;
    size_t size;
    int writable;
} vise_luau_test_span;

typedef int (VISE_CALL *vise_luau_test_arg_fn)(uint64_t hash, uint32_t slot, vise_luau_test_span* out);

#define VISE_LUAU_TEST_ARG \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT int VISE_CALL vise_luau_test_arg

/* For offline test hosts (vise-mod-test): holds a keyboard key down (down != 0) or lets it
 * go, by the names vise.input takes ("F9", "E", "SHIFT"; case does not matter). The first
 * call switches vise.input to test keys for the rest of the process: the real keyboard is no
 * longer read. An empty name lets every key go. Returns VISE_ERR_INVALID_ARG for a name
 * vise.input does not know. Never call it from a game host. */
typedef vise_status_t (VISE_CALL *vise_luau_set_test_key_fn)(vise_str_view_t name, int down);

#define VISE_LUAU_SET_TEST_KEY \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_set_test_key

/* For offline test hosts, like vise_luau_set_test_key for a controller: a button name ("A",
 * "CROSS", "DPAD_UP", "R2") is held while value != 0; an axis name ("LX", "LY", "RX", "RY" in
 * -1..1, "LT", "RT" in 0..1) is set to value. The first call switches the pad to a test pad
 * for the rest of the process (real controllers are no longer read); it counts as connected once
 * a button or axis is set. An empty name unplugs it and lets everything go. Returns
 * VISE_ERR_INVALID_ARG for an unknown name or a value out of range. */
typedef vise_status_t (VISE_CALL *vise_luau_set_test_pad_fn)(vise_str_view_t name, float value);

#define VISE_LUAU_SET_TEST_PAD \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_set_test_pad

/* Offline test-host hook: flush any pending background vise.storage writes to disk
 * before a test inspects the persisted JSON file. */
typedef vise_status_t (VISE_CALL *vise_luau_flush_storage_fn)(void);

#define VISE_LUAU_FLUSH_STORAGE \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_flush_storage

/* DevBridge: evaluate a Luau expression or statement chunk on the script tick thread
 * with standard execution/memory budgets and print(...) capture.
 * timeout_ms == 0 defaults to 2000 ms; non-zero values are clamped to 50..10000 ms.
 * Writes UTF-8 JSON to out_json. If out_cap is too small, writes the buffer size to retry
 * with to *out_len and returns VISE_ERR_OUT_OF_MEMORY. That size includes the trailing NUL
 * and a little room, since the retry runs the code again and its timing can be longer. */
typedef vise_status_t (VISE_CALL *vise_luau_dev_eval_fn)(
    const char *code,
    size_t code_len,
    uint32_t timeout_ms,
    char *out_json,
    size_t out_cap,
    size_t *out_len);

#define VISE_LUAU_DEV_EVAL \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_dev_eval

/* DevBridge: snapshot active and watched scripts as UTF-8 JSON.
 * If out_cap is too small, writes required bytes (+1 for NUL) to *out_len and returns
 * VISE_ERR_OUT_OF_MEMORY. */
typedef vise_status_t (VISE_CALL *vise_luau_dev_list_scripts_fn)(
    char *out_json,
    size_t out_cap,
    size_t *out_len);

#define VISE_LUAU_DEV_LIST_SCRIPTS \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL \
        vise_luau_dev_list_scripts

/* DevBridge: trigger an immediate rescan and reload of watched scripts (executing on the
 * script tick thread) and write a UTF-8 JSON summary to out_json.
 * If out_cap is too small, writes required bytes (+1 for NUL) to *out_len and returns
 * VISE_ERR_OUT_OF_MEMORY. */
typedef vise_status_t (VISE_CALL *vise_luau_dev_reload_fn)(
    char *out_json,
    size_t out_cap,
    size_t *out_len);

#define VISE_LUAU_DEV_RELOAD \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_dev_reload

/* DevBridge: lock-free watchdog snapshot of the Luau script tick thread and eval queue.
 * eval_active: an eval job is currently executing inside the script tick.
 * eval_stalled: the active job has exceeded its own timeout.
 * script_tick_stalled: no script tick has run for more than 5 seconds.
 * Fills all fields; out->size may be zero or at least sizeof(vise_luau_dev_status_v1_t). */
typedef struct vise_luau_dev_status_v1 {
    uint32_t size;
    uint32_t eval_active;
    uint32_t eval_queued;
    uint32_t eval_stalled;
    uint32_t script_tick_stalled;
    uint64_t eval_elapsed_ms;
    uint64_t script_tick_age_ms;
} vise_luau_dev_status_v1_t;

typedef vise_status_t (VISE_CALL *vise_luau_dev_status_fn)(vise_luau_dev_status_v1_t *out);

#define VISE_LUAU_DEV_STATUS \
    VISE_PLUGIN_ENTRY_LINKAGE VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_luau_dev_status

#ifdef __cplusplus
}
#endif

#endif
