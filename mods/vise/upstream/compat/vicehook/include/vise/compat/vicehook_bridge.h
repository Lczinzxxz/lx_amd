#ifndef VISE_COMPAT_VICEHOOK_BRIDGE_H
#define VISE_COMPAT_VICEHOOK_BRIDGE_H

/*
 * VISE host-side C ABI for binding ViceHook.dll to an active VISE Core session.
 */

#include <stddef.h>
#include <stdint.h>
#include <vise.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef int (VISE_CALL *vise_compat_native_exists_fn)(void* ctx, uint64_t hash);

typedef struct vise_vh_compat_stats_v1 {
    uint32_t size;
    uint32_t host_attached;
    uint32_t active_scripts;
    uint32_t pending_scripts;
    uint32_t keyboard_handlers;
    uint32_t input_block_flags;
    uint32_t overlay_commands;
    uint32_t active_notifications;
    uint32_t loaded_textures;
} vise_vh_compat_stats_v1;

typedef vise_status_t (VISE_CALL *vise_compat_vicehook_init_fn)(
    const vise_host_api_v1* host,
    vise_plugin_info_v1* info);

typedef void (VISE_CALL *vise_compat_vicehook_shutdown_fn)(
    const vise_host_api_v1* host);

typedef void (VISE_CALL *vise_compat_vicehook_set_native_exists_fn)(
    vise_compat_native_exists_fn fn,
    void* ctx);

typedef int (VISE_CALL *vise_compat_vicehook_get_stats_fn)(
    vise_vh_compat_stats_v1* out_stats);

/* Host calls this after a game-script native returns. `ret` is the first result cell. */
typedef void (VISE_CALL *vise_vh_native_post_fn)(
    void* post_ctx,
    uint64_t native_id,
    const uint64_t* args,
    uint32_t argc,
    uint64_t ret);

struct VhPhoneReminder;

/* The title can relocate a pinned object. Resolve the opaque lease before
 * each call. Only release may run outside the script thread. */
typedef struct vise_vh_scene_v1 {
    uintptr_t lease;
    uintptr_t program;
    uintptr_t methods;
    uint32_t method_count;
} vise_vh_scene_v1;

typedef struct vise_vh_compat_services_v1 {
    uint32_t size;
    uint32_t live_game;
    void* ctx;
    vise_str_view_t layer;
    vise_str_view_t log_path;
    vise_str_view_t patterns;
    int (VISE_CALL *native_count)(void* ctx);
    void (VISE_CALL *wake_reload_worker)(void* ctx);
    /* Optional platform services. Called on the script thread. */
    int (VISE_CALL *mission_flag)(void* ctx);
    int (VISE_CALL *script_entry)(void* ctx, uint32_t script, uint32_t* entry, uint32_t* argc);
    int (VISE_CALL *vehicle_parts)(void* ctx, uint64_t a, uint64_t b, uint32_t* out, int cap);
    uint32_t (VISE_CALL *hold_saves)(void* ctx, uint32_t ms);
    void (VISE_CALL *drop_saves)(void* ctx, uint32_t bits);
    int (VISE_CALL *autosave_running)(void* ctx);
    /* Optional GPU image draw callback (called on the HUD render thread). */
    int (VISE_CALL *draw_image)(void* ctx, vise_str_view_t utf8_path,
                                float x, float y, float w, float h,
                                float r, float g, float b, float a);
    /* Optional full-viewport overlay picture. With both set, the bridge paints the
     * ViceHook overlay itself, the way ViceHook does (Direct2D/DirectWrite on the CPU),
     * and hands each new picture to layer_update (straight-alpha RGBA8, any thread;
     * the host copies it). layer_draw draws the last picture, in pixels, on the HUD
     * render thread. Both return nonzero on success. */
    int (VISE_CALL *layer_update)(void* ctx, const uint8_t* rgba,
                                  uint32_t width, uint32_t height, uint32_t stride_bytes);
    int (VISE_CALL *layer_draw)(void* ctx, float x, float y, float w, float h);
    /* Optional v0.10.1 service hooks. Callers with older struct sizes omit them;
     * when null, the bridge falls back to vise_core.dll exports where available. */
    int (VISE_CALL *get_gameui_api)(void* ctx, void* out_api, uint32_t api_size);
    int (VISE_CALL *set_flow_running)(void* ctx, int run);
    /* Legacy registration. Nonzero means the host accepted the id. It does not
     * by itself deliver post-calls. A null function is a refusal. */
    int (VISE_CALL *native_watch)(void* ctx, uint64_t id, int add);
    /* Optional. Present when `size` covers this field. The bridge passes `post`;
     * the host calls it after a game-script native returns:
     *   post(post_ctx, native_id, args, argc, ret)
     * `ret` is the first result cell. Returns nonzero only when those calls will
     * actually be delivered. A null function is a refusal, same as a short struct. */
    int (VISE_CALL *native_watch_tap)(void* ctx, uint64_t id, int add,
                                      vise_vh_native_post_fn post, void* post_ctx);
    /* Optional mapped title handoff; added after the original v1 fields. */
    void (VISE_CALL *set_game_image)(void* ctx, const void* base, uint64_t size);
    /* Optional pose FK override bridge (vise_anim_pose_api_v1 from <vise.h>).
     * Appended for binary compatibility; callers with older sizes omit it. */
    const vise_anim_pose_api_v1* (VISE_CALL *get_anim_pose_api)(void* ctx);
    int (VISE_CALL *phone_reminders)(void* ctx, struct VhPhoneReminder* out, int cap);
    int (VISE_CALL *scene_pin)(void* ctx, uintptr_t object, vise_vh_scene_v1* out);
    uintptr_t (VISE_CALL *scene_target)(void* ctx, uintptr_t lease);
    void (VISE_CALL *scene_release)(void* ctx, uintptr_t lease);
    /* Optional v0.29.2 compat hooks appended for binary compatibility. */
    int (VISE_CALL *pause_row_state)(void* ctx, uint64_t handle,
                                     int* out_ready, int* out_in_list, int* out_focused);
    uint32_t (VISE_CALL *radio_station_key)(void* ctx, uint32_t station_id);
    int (VISE_CALL *item_info_add)(void* ctx, uint32_t new_key, uint32_t clone_key);
    int (VISE_CALL *item_info_remove)(void* ctx, uint32_t key);
    int (VISE_CALL *item_info_has)(void* ctx, uint32_t key);
    int (VISE_CALL *item_price_add)(void* ctx, uint32_t item, uint32_t like);
    int (VISE_CALL *item_price_remove)(void* ctx, uint32_t item);
    int (VISE_CALL *item_price_has)(void* ctx, uint32_t item);
    int (VISE_CALL *wardrobe_items)(void* ctx, uint32_t* out, int cap);
    /* Optional v0.34.0 frame capture provider (BGRA8 top-down pixels for captureScreen).
     * When out_bgra is NULL, fills out_width/out_height with required dimensions.
     * Returns nonzero on success. */
    int (VISE_CALL *capture_frame)(void* ctx, uint32_t* out_width, uint32_t* out_height,
                                   uint8_t* out_bgra, uint32_t bgra_capacity);
} vise_vh_compat_services_v1;

typedef void (VISE_CALL *vise_vh_on_load_fn)(void);

typedef struct vise_vh_compat_control_v1 {
    uint32_t size;
    int (VISE_CALL *take_reload)(void);
    void (VISE_CALL *finish_reload)(void);
    void (VISE_CALL *clear_plugins)(void);
    void (VISE_CALL *record_plugin)(vise_str_view_t filename, uint32_t error);
    void (VISE_CALL *on_load)(vise_vh_on_load_fn callback);
    int (VISE_CALL *key_blocked)(uint32_t vk);
    void (VISE_CALL *before_unload)(void* module);
} vise_vh_compat_control_v1;

/* Configure before plugin loading. A null services pointer unbinds the table.
 * The bridge copies the views and the table. The host owns the context until unbound. */
typedef int (VISE_CALL *vise_compat_vicehook_configure_fn)(
    const vise_vh_compat_services_v1* services, vise_vh_compat_control_v1* control);

#ifdef __cplusplus
}
#endif

#endif /* VISE_COMPAT_VICEHOOK_BRIDGE_H */
