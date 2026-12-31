#ifndef VISE_GAME_UI_HPP
#define VISE_GAME_UI_HPP

/*
 * VISE native Game UI bridge, C ABI v1.
 *
 * One versioned table that reaches the title's own UI surfaces from native
 * code: HUD notices, world prompts and interaction groups, our own pages,
 * the phone, pause/Settings rows and the radio. The table always has an entry
 * for every surface; a surface that is not implemented yet (or whose game
 * code did not verify for this build) answers VISE_ERR_NOT_SUPPORTED.
 *
 * Rules that hold for every call:
 *  - Call only on the game's script thread (the thread VISE ticks on, inside
 *    a script). Calls from the render/UI thread are refused with
 *    VISE_ERR_UNAVAILABLE, never queued or run late.
 *  - Text is NUL-terminated UTF-8, at most 255 bytes, no control characters.
 *  - A fault in the game's code turns the affected surface off until the game
 *    restarts; the call returns an error and the game is never taken down.
 *
 * Build 1.0.2.1 is the only build whose addresses are in the table. HUD notices,
 * prompts, pages, pictures, pause rows, Settings rows, map blip styles and sprites are
 * the implemented surfaces; see docs/game-ui-native-bridge.md for the phases
 * and for which parts are verified by byte checks only.
 */

#include <stddef.h>
#include <stdint.h>

#include <vise.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_GAMEUI_API_VERSION 1u

/* Notice kinds, in the order the handbook names them. They map to the
 * title's HUD message types: tip 4, toast 11, banner 0, big 1, card 12,
 * choice 7. `choice` is not implemented in this phase. */
typedef enum vise_gameui_notice_kind {
    VISE_GAMEUI_NOTICE_TIP = 0,
    VISE_GAMEUI_NOTICE_TOAST = 1,
    VISE_GAMEUI_NOTICE_BANNER = 2,
    VISE_GAMEUI_NOTICE_BIG = 3,
    VISE_GAMEUI_NOTICE_CARD = 4,
    VISE_GAMEUI_NOTICE_CHOICE = 5
} vise_gameui_notice_kind_t;

/* The UI kit's game atlas (game_atlas): the game's own font glyphs and button
 * icons, drawn from its files at run time into one picture. Rectangles are in
 * atlas pixels. */
typedef struct vise_gameui_glyph {
    uint32_t code;
    uint16_t x, y, w, h;
    int16_t xoff, advance;
} vise_gameui_glyph;

typedef struct vise_gameui_atlas_font {
    const char* face; /* plain, bold, condensed, heavy */
    uint32_t size;    /* the pixel size the glyphs were drawn at */
    int32_t line, ascent, descent, pad, cap_top, cap;
    uint32_t glyph_count;
    const vise_gameui_glyph* glyphs;
} vise_gameui_atlas_font;

typedef struct vise_gameui_atlas_rect {
    const char* name;
    uint16_t x, y, w, h;
} vise_gameui_atlas_rect;

typedef struct vise_gameui_atlas {
    uint64_t key;          /* the picture key to draw it with */
    uint32_t texture_hash; /* joaat of its name, vise_ui_kit_game_atlas */
    uint32_t width, height;
    uint32_t font_count;
    const vise_gameui_atlas_font* fonts;
    uint32_t shape_count; /* the kit's own drawn shapes: white, circle, ... */
    const vise_gameui_atlas_rect* shapes;
    uint32_t icon_count; /* lock, arrow_right, arrow_left, tick, btn_a, ... */
    const vise_gameui_atlas_rect* icons;
} vise_gameui_atlas;

/* Native phone call screen (UiCallScreen, 0xDD4396C6, class 0x15D17818). */
typedef enum vise_gameui_phone_call_state {
    VISE_GAMEUI_PHONE_CALL_IDLE = 0,
    VISE_GAMEUI_PHONE_CALL_RINGING = 1,
    VISE_GAMEUI_PHONE_CALL_CONNECTED = 2,
    VISE_GAMEUI_PHONE_CALL_ENDED = 3
} vise_gameui_phone_call_state_t;

typedef struct vise_gameui_phone_call_info {
    uint32_t size;              /* sizeof(vise_gameui_phone_call_info) */
    uint32_t state;             /* vise_gameui_phone_call_state_t */
    uint32_t active_id;         /* nonzero while a VISE call override is active */
    uint32_t screen_registered; /* 1 while the title's UiCallScreen object is live */
    uint32_t applied;           /* 1 when VISE's fields are applied to UiCallScreen */
    uint32_t is_on_call;        /* 1 = connected/hang-up icon, 0 = ringing/phone icon */
    uint32_t can_launch;        /* 1 when programmatic launch from closed phone is verified (0 in 1.0.2.1) */
    uint32_t reserved;
} vise_gameui_phone_call_info_t;

/* Read-only grid for the currently registered home page. Copies only. */
typedef struct vise_gameui_phone_tile_v1 {
    uint32_t app_id;        /* raw tile id, may repeat for clones */
    uint32_t label_hash;
    uint64_t icon_key;
    uint32_t enabled;
    uint32_t notification_visible;
} vise_gameui_phone_tile_v1;

typedef struct vise_gameui_phone_grid_v1 {
    uint32_t size;          /* caller sets sizeof(vise_gameui_phone_grid_v1) */
    uint32_t count;
    uint32_t list_changes;  /* list mutation count, not a global revision */
    int32_t focused_index;  /* zero-based, -1 if unresolved or inputs disabled */
    uint32_t inputs_enabled;
    uint32_t reserved;
    vise_gameui_phone_tile_v1 tiles[64];
} vise_gameui_phone_grid_v1;

/* Active phone screen focus / owner kind reported by phone_screen_state(). */
typedef enum vise_gameui_phone_focus_kind {
    VISE_GAMEUI_PHONE_FOCUS_NONE = 0,
    VISE_GAMEUI_PHONE_FOCUS_VISE_APP = 1,
    VISE_GAMEUI_PHONE_FOCUS_NATIVE_OVERLAY = 2,
    VISE_GAMEUI_PHONE_FOCUS_STOCK_APP = 3
} vise_gameui_phone_focus_kind_t;

/* Thread-safe snapshot of phone home lifecycle, grid rebuild generations,
 * home focus state, and native/Luau overlay occupancy. Safe on script and
 * render/UI threads. Caller sets size = sizeof(vise_gameui_phone_state_v1). */
typedef struct vise_gameui_phone_state_v1 {
    uint32_t size;                   /* caller sets sizeof(vise_gameui_phone_state_v1) */
    uint32_t home_active;            /* 1 while the phone home object is registered/alive */
    uint32_t home_fill_active;       /* 1 while the title's home-grid fill window is open */
    uint32_t native_overlay_busy;    /* 1 while an overlay holds the phone home screen */
    uint32_t focused_app_id;         /* active VISE app id, stock tile id, overlay token, or 0 */
    uint32_t focused_app_kind;       /* vise_gameui_phone_focus_kind_t */
    uint32_t focused_tile_id;        /* raw focused tile id on the home grid, or 0 */
    int32_t focused_slot;            /* zero-based focused home slot, or -1 when none */
    uint64_t home_fill_generation;   /* monotonic count of completed home-grid fills */
    uint64_t home_clear_generation;  /* monotonic count of home-grid clears */
    uint64_t home_change_generation; /* monotonic count of lifecycle, focus, and overlay transitions */
    uint32_t overlay_token;          /* active token passed to phone_overlay_set(), or 0 */
    uint32_t reserved;
    char overlay_label[64];          /* optional UTF-8 label of the active overlay, NUL-terminated */
} vise_gameui_phone_state_v1;

/* map_style_add flags: which optional fields the style sets. */
#define VISE_GAMEUI_MAP_STYLE_SPRITE_COLOR 0x1u
#define VISE_GAMEUI_MAP_STYLE_FRAME_COLOR 0x2u
#define VISE_GAMEUI_MAP_STYLE_SCALE 0x4u
#define VISE_GAMEUI_MAP_STYLE_CATEGORY 0x8u

/* A blip style of the caller's: what the title draws a blip from. The style
 * applies its parent first, then its own sprite, category and colours. */
typedef struct vise_gameui_map_style_v1 {
    uint32_t size;         /* sizeof(vise_gameui_map_style_v1); 32-byte v1 callers accepted without _SCALE or _CATEGORY */
    uint32_t flags;        /* VISE_GAMEUI_MAP_STYLE_SPRITE_COLOR, _FRAME_COLOR, _SCALE, _CATEGORY */
    const char* name;      /* the same name gets the same style hash back */
    uint32_t parent_style; /* a style of the title's; 0 is BLIP_STYLE_SAFEHOUSE */
    uint32_t sprite;       /* a stock or custom sprite hash; 0 keeps the parent's */
    uint32_t sprite_color; /* 0xRRGGBB for the sprite, with _SPRITE_COLOR */
    uint32_t frame_color;  /* 0xRRGGBB for the plate behind it, with _FRAME_COLOR */
    float scale;           /* 0.5..2.0 icon multiplier on map and radar, with _SCALE */
    uint32_t category;     /* custom map row/group hash from map_row_add, with _CATEGORY */
} vise_gameui_map_style_v1;

/* map_sprite_add shapes / frames. */
#define VISE_GAMEUI_MAP_SPRITE_FRAME_NONE 0u
#define VISE_GAMEUI_MAP_SPRITE_FRAME_SAFEHOUSE 1u
#define VISE_GAMEUI_MAP_SPRITE_FRAME_BANK 2u
#define VISE_GAMEUI_MAP_SPRITE_SHAPE_CIRCLE 3u
#define VISE_GAMEUI_MAP_SPRITE_SHAPE_ROUNDED 4u
#define VISE_GAMEUI_MAP_SPRITE_SHAPE_DIAMOND 5u
#define VISE_GAMEUI_MAP_SPRITE_SHAPE_HEXAGON 6u
#define VISE_GAMEUI_MAP_SPRITE_SHAPE_SHIELD 7u
#define VISE_GAMEUI_MAP_SPRITE_SHAPE_PIN 8u
#define VISE_GAMEUI_MAP_SPRITE_SHAPE_SILHOUETTE 9u

/* map_sprite_add picture fit modes (for custom shapes). */
#define VISE_GAMEUI_MAP_SPRITE_FIT_INSIDE 0u
#define VISE_GAMEUI_MAP_SPRITE_FIT_CONTAIN 1u
#define VISE_GAMEUI_MAP_SPRITE_FIT_COVER 2u

/* map_sprite_add flags. */
#define VISE_GAMEUI_MAP_SPRITE_RIM 0x1u       /* use rim_width (0..32) instead of default 8 */
#define VISE_GAMEUI_MAP_SPRITE_RIM_COLOR 0x2u /* use rim_color (0xRRGGBB) instead of 0xFFFFFF */
#define VISE_GAMEUI_MAP_SPRITE_GROUND 0x4u    /* use ground_color (0xRRGGBB) instead of top-left pixel */
#define VISE_GAMEUI_MAP_SPRITE_RESTORE 0x8u   /* re-activate prior revision by restore_revision */

/* A custom map blip sprite baked from an image file or RGBA pixels into a
 * stock frame opening, bare square, built-in shape, or custom silhouette. */
typedef struct vise_gameui_map_sprite_v1 {
    uint32_t size;             /* sizeof(vise_gameui_map_sprite_v1) */
    uint32_t flags;            /* VISE_GAMEUI_MAP_SPRITE_* */
    const char* name;          /* 1..255 UTF-8 bytes, no control chars */
    const char* image_path;    /* path inside scripts dir (NULL when rgba is supplied) */
    const uint8_t* rgba;       /* optional tight RGBA8888 pixels (NULL when image_path is set) */
    uint32_t width;            /* 1..2048 when rgba != NULL */
    uint32_t height;           /* 1..2048 when rgba != NULL */
    uint32_t shape;            /* VISE_GAMEUI_MAP_SPRITE_FRAME_* or _SHAPE_* */
    uint32_t fit;              /* VISE_GAMEUI_MAP_SPRITE_FIT_* */
    uint32_t rim_width;        /* 0..32 when _RIM set; default 8 */
    uint32_t rim_color;        /* 0xRRGGBB when _RIM_COLOR set; default 0xFFFFFF */
    uint32_t ground_color;     /* 0xRRGGBB when _GROUND set */
    const char* mask_path;     /* silhouette image inside scripts dir (_SHAPE_SILHOUETTE) */
    const uint8_t* mask_rgba;  /* optional RGBA8888 silhouette (_SHAPE_SILHOUETTE) */
    uint32_t mask_width;       /* 1..2048 when mask_rgba != NULL */
    uint32_t mask_height;      /* 1..2048 when mask_rgba != NULL */
    uint32_t restore_revision; /* 1-based revision from out_revision when _RESTORE is set */
    uint32_t reserved;
    uint32_t* out_revision;    /* optional; receives the active 1-based revision on VISE_OK */
} vise_gameui_map_sprite_v1;

/* map_row_add flags. */
#define VISE_GAMEUI_MAP_ROW_GLYPH 0x1u /* alpha-only tintable glyph instead of full-colour image */

/* A custom pause-map filter row (parent == 0, at most 7 active top-level rows)
 * or a nested group inside a custom filter row (parent == active top-level row
 * hash, 1 level deep, at most 64 named slots total). */
typedef struct vise_gameui_map_row_v1 {
    uint32_t size;          /* sizeof(vise_gameui_map_row_v1) */
    uint32_t flags;         /* VISE_GAMEUI_MAP_ROW_GLYPH */
    const char* name;       /* 1..255 UTF-8 bytes; same name gets same hash */
    const char* label;      /* 1..255 UTF-8 bytes; display label */
    uint32_t parent;        /* 0 for top-level filter row; else active top-level row hash */
    uint32_t reserved;
    const char* image_path; /* optional top-level-only image inside scripts dir (NULL if nested, none, or rgba set) */
    const uint8_t* rgba;    /* optional top-level-only tight RGBA8888 pixels (NULL if nested, none, or image_path set) */
    uint32_t width;         /* 1..2048 when rgba != NULL (top-level rows only) */
    uint32_t height;        /* 1..2048 when rgba != NULL (top-level rows only) */
} vise_gameui_map_row_v1;

/* Phone home snapshots use zero-based slots. A clone's id is its registration
 * handle and tile_id is the stock id carried by the tile. */
#define VISE_GAMEUI_PHONE_HOME_MAX 64u
#define VISE_GAMEUI_PHONE_OVERFLOW_NONE 0u
#define VISE_GAMEUI_PHONE_OVERFLOW_PAGER 1u
#define VISE_GAMEUI_PHONE_OVERFLOW_CYCLE 2u

typedef struct vise_gameui_phone_app_v1 {
    uint32_t id;
    uint32_t tile_id;
    uint32_t label_hash;
    uint32_t slot;
    uint32_t custom;
    uint32_t locked;
    char display_name[256]; /* empty if unknown */
} vise_gameui_phone_app_v1;

typedef struct vise_gameui_phone_home_v1 {
    uint32_t free_slots; /* before inserting custom apps */
    uint32_t page_index;
    uint32_t page_count;
    uint32_t overflow_mode;
    uint32_t count;
    vise_gameui_phone_app_v1 apps[VISE_GAMEUI_PHONE_HOME_MAX];
} vise_gameui_phone_home_v1;

typedef struct vise_gameui_phone_message_v1 {
    uint32_t slot;
    uint32_t message_hash;
    uint32_t thread_hash;
    uint32_t state; /* raw saved state */
} vise_gameui_phone_message_v1;

/* Callable Contacts rows. choice text is 1..63 bytes. NULL opts arms a call
 * with no subtitle, icon, or choices. */
#define VISE_GAMEUI_PHONE_CONTACT_MAX_CHOICES 8u

typedef enum vise_gameui_phone_contact_event_kind {
    VISE_GAMEUI_PHONE_CONTACT_EVENT_NONE = 0,
    VISE_GAMEUI_PHONE_CONTACT_EVENT_SELECT = 1,
    VISE_GAMEUI_PHONE_CONTACT_EVENT_CALL = 2,
    VISE_GAMEUI_PHONE_CONTACT_EVENT_CHOICE = 3
} vise_gameui_phone_contact_event_kind_t;

typedef struct vise_gameui_phone_contact_opts_v1 {
    uint32_t size;             /* sizeof(vise_gameui_phone_contact_opts_v1) */
    const char* subtitle;      /* NULL or empty is fine */
    uint64_t icon_key;         /* 0 keeps the stock portrait */
    const char* const* choices;
    uint32_t choice_count;     /* 0..VISE_GAMEUI_PHONE_CONTACT_MAX_CHOICES */
    int32_t arm_call;          /* 0 skips UiCallScreen; any other value arms ringing */
} vise_gameui_phone_contact_opts_v1;

typedef struct vise_gameui_phone_contact_event_v1 {
    uint32_t size;             /* caller may pass 0 or sizeof */
    uint32_t kind;             /* vise_gameui_phone_contact_event_kind_t */
    uint32_t contact_id;
    int32_t choice;            /* -1, or a 0-based choice index */
    uint32_t call_id;          /* armed UiCallScreen id, or 0 */
} vise_gameui_phone_contact_event_v1;

/* Read-only snapshot of prompt hashes recently observed on the title's
 * prompt manager (see prompt_stack_snapshot). */
typedef struct vise_gameui_prompt_stack_v1 {
    uint32_t size;        /* Must be sizeof(vise_gameui_prompt_stack_v1) */
    uint32_t count;       /* Unique hashes valid in hashes[0..count) (0..16) */
    uint32_t truncated;   /* Non-zero if more than 16 unique hashes were seen */
    uint32_t reserved;
    uint32_t hashes[16];
} vise_gameui_prompt_stack_v1;

/* Row kinds for native Settings Pages (settings_page_row_add). */
enum {
    VISE_SETTINGS_ROW_BOOL = 0,
    VISE_SETTINGS_ROW_INT = 1,
    VISE_SETTINGS_ROW_FLOAT = 2,
    VISE_SETTINGS_ROW_LIST = 3,
    VISE_SETTINGS_ROW_ACTION = 4,
};

/* Descriptor for a single row inside a native Settings Page section. */
typedef struct vise_gameui_settings_row_desc_v1 {
    uint32_t size;              /* Must be sizeof(vise_gameui_settings_row_desc_v1) */
    uint32_t kind;              /* VISE_SETTINGS_ROW_* */
    const char* label;          /* Required UTF-8 label (1..255 bytes) */
    const char* help;           /* Optional UTF-8 description shown at the bottom */
    int32_t int_value;          /* Initial value (BOOL: 0/1, INT: value, LIST: 0..option_count-1) */
    int32_t int_min;            /* INT: minimum value */
    int32_t int_max;            /* INT: maximum value */
    int32_t int_step;           /* INT: step (>= 1; <= 0 defaults to 1) */
    int32_t int_default;        /* Default value for Restore Default / Restore All */
    float float_value;          /* FLOAT: initial value */
    float float_min;            /* FLOAT: minimum value */
    float float_max;            /* FLOAT: maximum value */
    float float_step;           /* FLOAT: step (> 0; <= 0 defaults to 0.1f) */
    float float_default;        /* FLOAT: default value for Restore Default / Restore All */
    const char* const* options; /* LIST: array of option labels (option_count entries) */
    uint32_t option_count;      /* LIST: number of options (1..128) */
    uint32_t flags;             /* Reserved, must be 0 */
} vise_gameui_settings_row_desc_v1;

/* One borrowed RGBA8 image the software raster may sample. `id` matches an
 * image command. Pixels stay valid only for the call. */
typedef struct vise_gameui_raster_image_v1 {
    uint16_t id;
    uint32_t width;
    uint32_t height;
    const uint8_t* rgba;
} vise_gameui_raster_image_v1;

/* Script-sprite counters. Calls that bypass NativeRegistry are not counted. */
typedef struct vise_gameui_sprite_budget_v1 {
    uint32_t size;     /* sizeof(vise_gameui_sprite_budget_v1) */
    uint32_t frame;    /* MISC::GET_FRAME_COUNT, 0 if unknown */
    uint32_t current;  /* script sprites invoked this frame */
    uint32_t peak;     /* max current since process start */
    uint32_t cap;      /* 400 */
    uint32_t warn_at;  /* 360 */
    uint32_t other;    /* the two non-script sprite hashes this frame */
} vise_gameui_sprite_budget_v1;

typedef struct vise_gameui_api_v1 {
    /* sizeof(vise_gameui_api_v1) and VISE_GAMEUI_API_VERSION. */
    uint32_t size;
    uint32_t version;

    /* 1 when at least one surface verified for the running build. */
    uint32_t available;
    uint32_t reserved;

    /* Opaque owner, passed back as the first argument of every call. */
    void* ctx;

    /* Human-readable per-surface status; valid for the life of the table. */
    vise_status_t (VISE_CALL* status)(void* ctx, const char** out_text);

    /* Show a notice of one of the friendly kinds. `title` may be ""; `body`
     * may be "" where the kind has no body. `picture_key` is a 64-bit asset
     * key already loaded in the title's picture store (0 = no picture); only
     * banner and card use it. `seconds` <= 0 takes the kind's default (tip
     * 7.5, toast 5, banner 4, big 4, card 5, choice 8); the maximum is 60.
     * `answers` (1..4, `choice` only) become prompt-manager prompts; poll
     * them with hud_poll(). On success writes the title's message id, which
     * notice_cancel() accepts. */
    vise_status_t (VISE_CALL* notice_show)(
        void* ctx,
        int32_t kind,
        const char* title,
        const char* body,
        uint64_t picture_key,
        float seconds,
        const char* const* answers,
        uint32_t answer_count,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* notice_cancel)(void* ctx, uint32_t id);

    /* Raw HUD message path. `type` is one of the title's types 0, 1, 3, 4,
     * 6, 7, 8, 11 or 12; 2 is refused by the title's own filter, and types
     * 5, 9, 10, 13 have no record/maker. Type 7 takes up to four answers as
     * prompt-manager prompts. hud_poll() reports a type 7 answer press. */
    vise_status_t (VISE_CALL* hud_show)(
        void* ctx,
        int32_t type,
        const char* title,
        const char* body,
        uint64_t picture_key,
        float seconds,
        const char* const* answers,
        uint32_t answer_count,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* hud_poll)(void* ctx, uint32_t id, int32_t* out_answer);

    /* A prompt from the title's prompt manager (button + label near the
     * player). `desc` is the label; the button is the title's context A.
     * prompt_pressed() is a one-frame edge: call it once per tick. */
    vise_status_t (VISE_CALL* prompt_show)(void* ctx, const char* desc, uint32_t* out_id);
    vise_status_t (VISE_CALL* prompt_pressed)(void* ctx, uint32_t id, int32_t* out_pressed);
    vise_status_t (VISE_CALL* prompt_hide)(void* ctx, uint32_t id);

    /* Interaction groups: one prompt-manager prompt per choice, the observed
     * behavior of the handbook's group path (the title drew no menu). Each
     * label is "heading choice" when a heading is given. group_poll returns
     * the pressed choice (1..count) and hides the group; group_close hides
     * it without a choice. */
    vise_status_t (VISE_CALL* group_show)(
        void* ctx,
        const char* heading,
        const char* const* choices,
        uint32_t choice_count,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* group_poll)(
        void* ctx,
        uint32_t id,
        int32_t* out_choice);
    vise_status_t (VISE_CALL* group_close)(void* ctx, uint32_t id);

    /* An alert-based page: heading and body are literal UTF-8, buttons are
     * 0..5 labels (A, B, X, Y, fifth; `buttons` may be NULL when
     * `button_count == 0` for a buttonless status or backdrop alert).
     * `priority` is 0..255 and `background` 0..6 (0 = no art). Returns the
     * title's alert handle. page_poll() returns 1..5 for an A/B/X/Y/fifth
     * press, or 0 when none, and is safe to call from any thread (including
     * render/UI threads without title TLS). */
    vise_status_t (VISE_CALL* page_show)(
        void* ctx,
        const char* heading,
        const char* body,
        const char* const* buttons,
        uint32_t button_count,
        uint32_t priority,
        uint32_t background,
        uint64_t* out_handle);
    vise_status_t (VISE_CALL* page_close)(void* ctx, uint64_t handle);
    vise_status_t (VISE_CALL* page_update)(
        void* ctx,
        uint64_t handle,
        const char* heading,
        const char* body);
    vise_status_t (VISE_CALL* page_poll)(void* ctx, uint64_t handle, int32_t* out_slot);

    /* Home-grid apps require a nonzero icon key. app_add allocates a synthetic
     * id and inserts the tile during the title's grid fill (up to 32 custom
     * apps; the custom apps that don't fit in the home grid's free slots go on
     * more home pages, turned with Down on the grid's bottom row and Up on
     * its top row).
     * When the home is closed, it returns VISE_ERR_UNAVAILABLE with the queued
     * id in out_id. wallpaper_set keeps the key and re-applies it at each phone
     * open. A call before the home object exists still returns VISE_OK once the
     * key is stored. A loaded picture larger than 2048 px on either side is
     * VISE_ERR_INVALID_ARG. */
    vise_status_t (VISE_CALL* phone_app_add)(
        void* ctx,
        const char* name,
        const char* label,
        uint64_t icon_key,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* phone_app_remove)(void* ctx, uint32_t id);
    vise_status_t (VISE_CALL* phone_reminder_add)(
        void* ctx,
        const char* title,
        const char* body,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* phone_message_send)(
        void* ctx,
        const char* thread,
        const char* body,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* phone_feed_post)(
        void* ctx,
        const char* title,
        const char* body,
        uint64_t picture_key,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* phone_wallpaper_set)(void* ctx, uint64_t picture_key);
    vise_status_t (VISE_CALL* phone_picture_set)(void* ctx, uint64_t picture_key);

    /* Pause-menu row and Settings section/row. A pause row opens one alert
     * page (heading = its label, body = its label, one Back button) when A is
     * pressed on it while the pause list is up; B/Back closes it and removing
     * the row closes an open page. A Settings row is a bool switch lent from
     * the Display tab's own bool rows; its state starts at `value` (0/1) and
     * `settings_row_poll` reports changes. `kind` must be 0 (bool switch). */
    vise_status_t (VISE_CALL* pause_row_add)(void* ctx, const char* label, uint32_t* out_id);
    vise_status_t (VISE_CALL* pause_row_remove)(void* ctx, uint32_t id);
    vise_status_t (VISE_CALL* settings_section_add)(
        void* ctx,
        const char* name,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* settings_section_remove)(void* ctx, uint32_t id);
    vise_status_t (VISE_CALL* settings_row_add)(
        void* ctx,
        uint32_t section_id,
        const char* label,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* settings_row_remove)(void* ctx, uint32_t id);
    /* Extended Settings row call for the Lua `kind?, value?` options. */
    vise_status_t (VISE_CALL* settings_row_add_ex)(
        void* ctx,
        uint32_t section_id,
        const char* label,
        int32_t kind,
        int32_t value,
        uint32_t* out_id);
    /* Current switch value and a one-shot changed flag (0/1). */
    vise_status_t (VISE_CALL* settings_row_poll)(
        void* ctx,
        uint32_t id,
        int32_t* out_value,
        int32_t* out_changed);

    /* Radio: a station in the title's station list and the wheel tile's
     * picture. Not implemented in this phase. */
    vise_status_t (VISE_CALL* radio_station_add)(
        void* ctx,
        const char* label,
        uint64_t picture_key,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* radio_station_remove)(void* ctx, uint32_t id);
    vise_status_t (VISE_CALL* radio_tile_set)(
        void* ctx,
        uint32_t station_id,
        uint64_t picture_key);

    /* Pictures. picture_load() decodes a PNG/JPEG/BMP/GIF from inside the
     * scripts folder, inserts it into the title's TxdStore, and returns the
     * 64-bit dictionary key to pass as `picture_key` to a card. The key is
     * the low half of MurmurHash3 x64-128 of `name` (default: the file stem).
     * picture_release() removes only a picture this table inserted, when the
     * store's holder counts allow it.
     *
     * Paths outside the scripts folder, non-image extensions, oversized files,
     * duplicate keys and too many cached pictures are rejected. Loading needs
     * a Windows host with WIC; elsewhere it answers NOT_SUPPORTED. */
    vise_status_t (VISE_CALL* picture_load)(
        void* ctx,
        const char* path,
        const char* name,
        uint64_t* out_key);
    vise_status_t (VISE_CALL* picture_release)(void* ctx, uint64_t key);
    /* Answer an existing title asset id with one of our pictures. Useful for
     * replacing a stock phone icon or radio tile; the picture must be loaded
     * and the alias is removed with its picture. Picture key 0 removes the
     * alias of `asset_key` (NOT_FOUND when there is none). */
    vise_status_t (VISE_CALL* picture_bind)(
        void* ctx,
        uint64_t asset_key,
        uint64_t picture_key);
    /* The UI kit's game atlas, built once a session from the game's own
     * gfxfontlib_efigs.gfx and input_icons.gfx (nothing is stored on disk).
     * Call it from the game thread until it hands back the atlas:
     *   VISE_OK, *out_atlas NULL, reason "building": the first calls read the
     *     files and draw the atlas on a worker thread, a later one adds it as
     *     a picture;
     *   VISE_OK, *out_atlas set: ready; the same pointer for the session;
     *   VISE_ERR_NOT_FOUND and a reason: a game archive it reads is not open
     *     (the game opens some only when it needs them). Not final at first:
     *     a call 10 seconds or more after a failed try tries again, up to 60
     *     tries (about ten minutes); keep calling now and then until then;
     *   any other error and a reason: it cannot be built this session (the
     *     same answer every time). UNAVAILABLE off the game thread is not final.
     * The atlas picture belongs to VISE: picture_release refuses it. */
    vise_status_t (VISE_CALL* game_atlas)(
        void* ctx,
        const vise_gameui_atlas** out_atlas,
        const char** out_reason);

    /* Game texture sets (the game's own picture dictionaries, or one single
     * picture of its UI texture packs), on the game thread. set_key is the
     * set's or the picture's 64-bit name hash. texture_set_request asks
     * the game to load the set and holds it until texture_set_release;
     * *out_loaded is 1 once its pictures can be drawn, 0 while loading. A set
     * the game has loaded already is reported loaded and not held (release
     * then answers NOT_FOUND). At most 32 holds; VISE gives every hold back
     * when it unloads. NOT_FOUND: no set by that key; INVALID_ARG: a zero
     * key, or one of VISE's own pictures; OUT_OF_MEMORY: no hold is free, or
     * the game has no room for another single picture (nothing is held);
     * NOT_SUPPORTED: the loader did not match this build (also for a key that
     * is no dictionary when only the single pictures' part did not);
     * UNAVAILABLE: off the game thread, or VISE is unloading; INTERNAL: a game
     * call failed, texture sets are off until the game restarts. */
    vise_status_t (VISE_CALL* texture_set_request)(void* ctx, uint64_t set_key, int32_t* out_loaded);
    vise_status_t (VISE_CALL* texture_set_release)(void* ctx, uint64_t set_key);

    /* Appended phone state & screen-rect queries (safe from both script and
     * render/UI threads). Callers with older tables must check
     * size >= offsetof(field) + sizeof(field). */
    vise_status_t (VISE_CALL* phone_is_open)(void* ctx, int32_t* out_open);
    vise_status_t (VISE_CALL* phone_screen_rect)(
        void* ctx,
        float* out_x,
        float* out_y,
        float* out_w,
        float* out_h);
    vise_status_t (VISE_CALL* phone_set_screen_rect)(
        void* ctx,
        float x,
        float y,
        float w,
        float h);

    /* Contacts. Pass id = 0 to register, or an existing id to update.
     * subtitle may be NULL. The phone's main list renders the name and portrait.
     * A zero picture_key uses a stock portrait. Accepting a custom row queues
     * its callback directly. Poll consumes one event and writes id, or 0 when
     * there is no event. Changes are applied by the phone script. */
    vise_status_t (VISE_CALL* phone_contact_add)(
        void* ctx,
        uint32_t id,
        const char* name,
        const char* subtitle,
        uint64_t picture_key,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* phone_contact_remove)(void* ctx, uint32_t id);
    vise_status_t (VISE_CALL* phone_contact_poll)(void* ctx, uint32_t id, uint32_t* out_called_id);

    // Consume one home-grid launch. Returns zero when no launch is pending.
    vise_status_t (VISE_CALL* phone_app_poll)(void* ctx, uint32_t id, uint32_t* out_opened_id);
    /* The flag SET_MISSION_FLAG sets (1.0.2.1 has no getter native): 1 while
     * a mission holds it. NOT_SUPPORTED when the setter's bytes differ. */
    vise_status_t (VISE_CALL* mission_flag_get)(void* ctx, int32_t* out_on);
    /* Like phone_app_add, but the tile carries the stock app `stock_id`'s id,
     * so the phone opens that app from it (one clone per stock app; 0 makes
     * an ordinary tile). While the clone has the focus the pill names it with
     * `label`; its launches open the stock app and are also reported to
     * phone_app_poll. A clone lands when the stock app is in the grid.
     * Changes take effect at the next landing. */
    vise_status_t (VISE_CALL* phone_app_add_clone)(
        void* ctx,
        const char* name,
        const char* label,
        uint64_t icon_key,
        uint32_t stock_id,
        uint32_t* out_id);
    /* Locked (nonzero): while the app has the focus the pill shows the game's
     * lock line ("not available"), as for a stock app the game locks. Taken
     * at the next focus. Launches are still reported; refusing them is the
     * caller's. */
    vise_status_t (VISE_CALL* phone_app_lock)(void* ctx, uint32_t id, int32_t locked);
    /* Script data in the title's story saves, one blob per name (1..64
     * printable ASCII characters, at most 16 names, 4096 bytes each).
     * save_data_get copies the name's current payload, and from then on the
     * name is read at every load. The generation starts at 0 and goes up each
     * time the title loads a story save, whose blobs then become the payloads
     * (present 0: the save had none of that name; -1: the name was not read
     * at this load, first asked for after it began or its read failed, so
     * the payload says nothing). save_data_set replaces the
     * name's payload for the next save, only while `generation` is current,
     * the name was read at its load or asked for before any, and no story
     * save is being read (else NOT_FOUND). INVALID_ARG: a bad name; OUT_OF_MEMORY: too many names, or
     * `capacity` too small; UNAVAILABLE when the game save API could not be
     * wrapped. */
    vise_status_t (VISE_CALL* save_data_get)(
        void* ctx,
        const char* name,
        uint64_t* out_generation,
        char* buffer,
        uint32_t capacity,
        uint32_t* out_size,
        int32_t* out_present);
    vise_status_t (VISE_CALL* save_data_set)(
        void* ctx,
        const char* name,
        uint64_t generation,
        const char* data,
        uint32_t size);
    /* Live words on an open stock screen: watch a label hash (found in the
     * field the script writes it to while the screen builds), then show
     * another label hash in that field; showing the watched hash restores it.
     * UNAVAILABLE while the field is not known or no longer holds ours, or off
     * the game's script thread. Each watch call counts as one holder; the
     * watch ends when every holder turned it off. Off always lets go of the
     * caller's hold; when the last one goes, UNAVAILABLE (off the script
     * thread) or INTERNAL only say that rows forced for the label
     * (phone_label_rows) were not put back: the script writes its own values
     * when it builds the screen again. */
    vise_status_t (VISE_CALL* phone_label_watch)(void* ctx, uint32_t hash, int32_t on);
    vise_status_t (VISE_CALL* phone_label_show)(void* ctx, uint32_t hash, uint32_t shown);
    /* Rows a stock screen shows only in some saves (the Settings screen's
     * plug-in section and first row): while on, the two bool fields 8 and 7
     * bytes before the watched label (phone_label_watch) read 1 and are
     * notified; off puts the script's values back. One label at a time: on
     * for another one puts the first one's back. Ending the watch puts them
     * back too. NOT_FOUND for a label not watched, NOT_SUPPORTED when the
     * bytes are no bools (a repeat request keeps the rows already forced),
     * INTERNAL when a write or notify failed, UNAVAILABLE off the game's
     * script thread. on = 2: the first row only, the section's field reads 0
     * (its header hidden); a repeat request may switch between 1 and 2. */
    vise_status_t (VISE_CALL* phone_label_rows)(void* ctx, uint32_t hash, int32_t on);
    /* Replace the buttons (0..5; `buttons` may be NULL when `button_count == 0`
     * to clear all buttons) while retaining the caller's page handle. */
    vise_status_t (VISE_CALL* page_update_buttons)(
        void* ctx, uint64_t handle, const char* heading, const char* body,
        const char* const* buttons, uint32_t button_count);

    /* Free-text keys served by the title's text lookup hook.
     * text_key() takes UTF-8 text (1..255 bytes, no control characters) and
     * writes its 32-bit hash to out_hash; equal text shares one key and adds
     * a reference. text_key_release() drops one reference; with none left
     * the title no longer finds the key. A key keeps its words for the
     * session, so at most 1024 different texts get one, from a pool apart
     * from the bridge's own words (a hash the title has a text under is
     * skipped); past that text_key() returns VISE_ERR_OUT_OF_MEMORY and text
     * that already has a key still gets it. */
    vise_status_t (VISE_CALL* text_key)(void* ctx, const char* text, uint32_t* out_hash);
    vise_status_t (VISE_CALL* text_key_release)(void* ctx, uint32_t hash);

    /* Native phone call screen (UiCallScreen, 0xDD4396C6, class 0x15D17818).
     * call_show() validates caller/status UTF-8 text (caller 1..255 bytes;
     * status may be NULL/""), allocates text-hook hashes, arms the call state
     * machine (initial_state must be RINGING or CONNECTED), and applies all
     * fields immediately when UiCallScreen is registered. When UiCallScreen is
     * not currently registered, call_show() arms the override for the next
     * UiCallScreen registration, writes the assigned id to *out_id, and
     * returns VISE_ERR_UNAVAILABLE (programmatic launch from a closed phone is
     * unverified in 1.0.2.1). call_update() updates an active call's fields or
     * state (NULL/"" keeps text, 0 keeps picture key, -1 keeps state).
     * call_end() restores the script's original fields when UiCallScreen is
     * live and clears the active call (id == 0 ends any active call).
     * call_state() fills a lock-free snapshot (safe on script and UI threads). */
    vise_status_t (VISE_CALL* phone_call_show)(
        void* ctx,
        const char* caller_name,
        const char* status_text,
        uint64_t icon_key,
        uint64_t background_key,
        int32_t initial_state,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* phone_call_update)(
        void* ctx,
        uint32_t id,
        const char* caller_name,
        const char* status_text,
        uint64_t icon_key,
        uint64_t background_key,
        int32_t state);
    vise_status_t (VISE_CALL* phone_call_end)(void* ctx, uint32_t id);
    vise_status_t (VISE_CALL* phone_call_state)(
        void* ctx,
        vise_gameui_phone_call_info_t* out_info);

    /* Map blip styles. map_style_add writes the style hash to pass as a
     * blip's style (MAP::BLIP_ADD_FOR_COORDS, MAP::BLIP_ADD_FOR_ENTITY); the
     * title's filters treat the blip as its parent unless it has a custom
     * category and no explicit parent. All callers share names. The same
     * name gets the same hash and replaces the style's
     * fields. Each add holds the style and each map_style_remove releases one
     * hold; with none left the hash places no blips and drops out of the
     * filters, so remove a style's blips first. A blip keeps the look it was
     * given by address, so a name keeps its hash and a look its record for
     * the life of the process: at most 64 names and 256 different looks.
     * Past either limit map_style_add returns VISE_ERR_OUT_OF_MEMORY
     * and the style stays as it was. */
    vise_status_t (VISE_CALL* map_style_add)(
        void* ctx,
        const vise_gameui_map_style_v1* style,
        uint32_t* out_style);
    vise_status_t (VISE_CALL* map_style_remove)(void* ctx, uint32_t style);

    /* Custom map blip sprites and shapes. map_sprite_add bakes an image (file
     * or RGBA buffer) into a 128x128 TxdStore texture with optional shape,
     * rim, fit, or stock frame opening and writes its sprite hash to
     * out_sprite (pass it as vise_gameui_map_style_v1::sprite). Refcounted per
     * name like map_style_add, with process-lifetime storage (up to 64 names
     * and 256 immutable sprite versions). */
    vise_status_t (VISE_CALL* map_sprite_add)(
        void* ctx,
        const vise_gameui_map_sprite_v1* sprite,
        uint32_t* out_sprite);
    vise_status_t (VISE_CALL* map_sprite_remove)(void* ctx, uint32_t sprite);

    /* Pause-map filter rows and nested groups. map_row_add creates or updates
     * a custom filter row (parent == 0, at most 7 active; only top-level rows
     * may set image_path/rgba or VISE_GAMEUI_MAP_ROW_GLYPH) or nested group
     * (parent == active top-level row hash) and writes its category hash to
     * out_id (pass it as vise_gameui_map_style_v1::category with
     * VISE_GAMEUI_MAP_STYLE_CATEGORY). Refcounted per name like map_style_add;
     * changes to the top-level filter list take effect on the next map open.
     * Callers must remove active child groups before releasing a parent's last
     * hold; otherwise map_row_remove returns VISE_ERR_INVALID_ARG without
     * decrementing the parent's hold. */
    vise_status_t (VISE_CALL* map_row_add)(
        void* ctx,
        const vise_gameui_map_row_v1* row,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* map_row_remove)(void* ctx, uint32_t id);

    /* Script thread only. Check size before using these appended entries.
     * selected_app returns NOT_FOUND without a current focus event.
     * open_app accepts exactly one of id or registration name. Only regular
     * custom apps have a verified direct launch path. */
    vise_status_t (VISE_CALL* phone_home_apps)(void* ctx, vise_gameui_phone_home_v1* out);
    vise_status_t (VISE_CALL* phone_selected_app)(void* ctx, vise_gameui_phone_app_v1* out);
    vise_status_t (VISE_CALL* phone_open_app)(void* ctx, uint32_t id, const char* name);
    /* All occupied save slots, across phones. NULL with capacity 0 queries
     * the count. A short buffer returns OUT_OF_MEMORY and the required count. */
    vise_status_t (VISE_CALL* phone_messages)(
        void* ctx, vise_gameui_phone_message_v1* rows, uint32_t capacity, uint32_t* count);

    /* Script thread only. Check size before use. Inserts or replaces the
     * picture with this name. Pixels are tight RGBA8, 1..4096 per axis. The
     * caller owns the bytes and can reuse them when this call returns. */
    vise_status_t (VISE_CALL* picture_rgba)(
        void* ctx, const char* name, uint32_t width, uint32_t height,
        const uint8_t* pixels, size_t byte_len, uint64_t* out_key);

    /* Script thread only. Non-consuming. Check table size before use.
     * UNAVAILABLE during rebuild, off thread, or without a stable home.
     * On any failure ignore out_grid. No game pointers are returned. */
    vise_status_t (VISE_CALL* phone_grid_snapshot)(
        void* ctx, vise_gameui_phone_grid_v1* out_grid);

    /* Script thread only; check size before using. map_sprite_swap makes the
     * title's own sprite hash `stock` answer with `sprite` (a hash from
     * map_sprite_add): every place the title looks that sprite up (map blips,
     * the map's filter list, ~BLIP_<name>~ text icons) draws ours until
     * map_sprite_swap(stock, 0) puts the title's back. One swap per stock hash,
     * the last call wins; at most 32. Removing a sprite's last hold drops its
     * swaps. INVALID_ARG: stock is 0 or one of VISE's own sprite hashes.
     * NOT_FOUND: sprite is not held, or (sprite 0) stock has no swap.
     * OUT_OF_MEMORY: 32 swaps are in use. */
    vise_status_t (VISE_CALL* map_sprite_swap)(void* ctx, uint32_t stock, uint32_t sprite);

    /* Check size before use. text_set() serves UTF-8 text (1..255 bytes, no
     * control characters) under a hash the caller chooses, or replaces the
     * words it serves. The first set of a hash claims a slot for the session
     * on the script thread (UNAVAILABLE elsewhere); later sets work on any
     * thread and keep the words before intact until the set after, for title
     * threads still reading them. At most 4096 hashes per session
     * (OUT_OF_MEMORY past that). INVALID_ARG: hash 0, a hash the title has a
     * text under, or one of VISE's own. text_clear() stops serving a hash;
     * a later text_set() serves it again in the same slot. */
    vise_status_t (VISE_CALL* text_set)(void* ctx, uint32_t hash, const char* text);
    vise_status_t (VISE_CALL* text_clear)(void* ctx, uint32_t hash);

    /* Phone home lifecycle snapshot and overlay occupancy coordination.
     * Check table size before use. Both calls are safe from both the game's
     * script thread and the render/UI thread.
     *
     * phone_screen_state() fills a consistent snapshot of whether the home
     * screen is registered (home_active), monotonic grid clear/fill/transition
     * counters, current focus kind/id, and whether a native/Luau overlay is
     * drawing over the phone home screen. Caller must set
     * out_state->size = sizeof(vise_gameui_phone_state_v1).
     *
     * phone_overlay_set() lets a native DLL or Luau phone app claim (active != 0)
     * or release (active == 0) overlay ownership of the phone home screen with a
     * non-zero caller token and optional UTF-8 label (0..63 bytes, no control
     * chars). Claiming while the phone home is closed returns
     * VISE_ERR_UNAVAILABLE. Releasing with a non-zero token that does not match
     * the active overlay returns VISE_ERR_NOT_FOUND; token 0 releases any active
     * overlay, and releasing while already idle returns VISE_OK; after a launch,
     * such a release under the id of the app that launch opened lets the home's
     * pages turn again (an app that shows no screen of its own says it is done
     * this way). Active overlay
     * state is automatically cleared (and home_change_generation incremented) on
     * phone unregister/close, new home registration, home-grid clear/fill, and
     * core restart. */
    vise_status_t (VISE_CALL* phone_screen_state)(
        void* ctx, vise_gameui_phone_state_v1* out_state);
    vise_status_t (VISE_CALL* phone_overlay_set)(
        void* ctx, uint32_t token, int32_t active, const char* label);

    /* Callable rows in the phone Contacts app (main list and All Contacts).
     * Check size before use. id 0 registers; a nonzero id updates that row.
     * Selection and Call on one of these rows are consumed before the stock
     * Contacts controller reads its own id array. contact_poll writes one
     * event (kind NONE when the queue is empty). contact_choose queues a
     * 0-based choice and does not touch the controller. contact_clear drops
     * every callable row in the process (host/tests). A script's own clear
     * removes only the ids it registered. */
    vise_status_t (VISE_CALL* phone_contact_callable_add)(
        void* ctx,
        uint32_t id,
        const char* name,
        const vise_gameui_phone_contact_opts_v1* opts,
        uint32_t* out_id);
    vise_status_t (VISE_CALL* phone_contact_callable_remove)(void* ctx, uint32_t id);
    vise_status_t (VISE_CALL* phone_contact_callable_clear)(void* ctx);
    vise_status_t (VISE_CALL* phone_contact_callable_poll)(
        void* ctx,
        uint32_t id,
        vise_gameui_phone_contact_event_v1* out_event);
    vise_status_t (VISE_CALL* phone_contact_callable_choose)(
        void* ctx, uint32_t id, int32_t index);
    /* Prompt on a caller-selected action. Appended for binary compatibility. */
    vise_status_t (VISE_CALL* prompt_show_for)(
        void* ctx, const char* text, uint32_t control_action, uint32_t* out_id);
    vise_status_t (VISE_CALL* prompt_shown)(void* ctx, uint32_t id, int32_t* out_shown);
    uint64_t (VISE_CALL* picture_key)(void* ctx, const char* name);
    /* Resolve a picture backed by a decoded source file in this pipeline.
     * NOT_SUPPORTED for pictures without an accessible CPU source. */
    vise_status_t (VISE_CALL* picture_source)(void* ctx, uint64_t key, char* out, uint32_t cap);

    /* Check size before use. text_override() is text_set() for a hash the
     * title has a text under as well: the caller's words are served in place
     * of the title's until text_clear(), which puts the title's back. A
     * screen reads its words when it builds, so set them before it opens.
     * Same limits and slots as text_set(); INVALID_ARG for hash 0 or one of
     * VISE's own. */
    vise_status_t (VISE_CALL* text_override)(void* ctx, uint32_t hash, const char* text);

    /* Check size before use. phone_select_watch(hash, on) takes the phone's
     * Select (accept) events whose parameter is hash, on the phone channel
     * 0xC44A10D7, from the phone's script: a stock screen's row that sends
     * that parameter (Settings sends joaat of its row name, for example
     * "WALLPAPER") then does nothing in the game, and each press is counted.
     * Watches are held: each on needs one off (NOT_FOUND when not held). At
     * most 16 hashes (OUT_OF_MEMORY). phone_select_poll(hash, out_count) gives
     * the presses since the last poll and resets them (NOT_FOUND when the
     * hash is not watched). NOT_SUPPORTED when the phone's event reader was
     * not found in this build. Take a row only while a screen of yours is up:
     * a watch is game-wide. */
    vise_status_t (VISE_CALL* phone_select_watch)(void* ctx, uint32_t hash, int32_t on);
    vise_status_t (VISE_CALL* phone_select_poll)(void* ctx, uint32_t hash, uint32_t* out_count);

    /* Check size before use. prompt_stack_snapshot() fills a read-only snapshot
     * of unique prompt hashes observed on the title's prompt manager within the
     * last `window_ms` milliseconds (window_ms 0 defaults to 250 ms; clamped to
     * 5000 ms). Plugins drawing custom rows alongside the camera-menu column can
     * inspect this instead of installing competing hooks on register_prompt.
     * Returns VISE_ERR_NOT_SUPPORTED when prompt-stack observation is unavailable
     * on the active build, or VISE_ERR_INVALID_ARG for null/undersized output. */
    vise_status_t (VISE_CALL* prompt_stack_snapshot)(
        void* ctx, uint32_t window_ms, vise_gameui_prompt_stack_v1* out_stack);

    /* Check size before use. Drops the blobs held for the loaded playthrough
     * and advances the generation, without writing a save. *out_generation
     * receives the generation now current. UNAVAILABLE when the game save API
     * could not be wrapped. A pause-menu New Game does not read a save, so
     * nothing else clears that state. */
    vise_status_t (VISE_CALL* save_data_reset)(void* ctx, uint64_t* out_generation);

    /* Check size before use. Set (1) or clear (0) the notification dot for
     * a phone_app_add id. Visible tiles update immediately. Other tiles
     * use the saved value on their next fill or page turn. */
    vise_status_t (VISE_CALL* phone_app_dot)(void* ctx, uint32_t id, int32_t on);

    /* Check size before use. Closes the native Pause Menu cleanly without
     * synthesizing keyboard or gamepad input (thread-safe: enqueues the title's
     * close-UI-apps command onto the UI thread). Safe to call from any thread
     * while the Pause Menu is open. Returns VISE_OK when the close request was
     * accepted, VISE_ERR_UNAVAILABLE when the Pause Menu is not open or the UI
     * app manager is not active, or VISE_ERR_NOT_SUPPORTED when the close
     * symbol could not be verified on this build. */
    vise_status_t (VISE_CALL* pause_close)(void* ctx);

    /* Check size before use. Supplemental Unicode/CJK glyph atlas for ui_kit
     * (#439). need_text() collects non-Latin UTF-8 characters across scripts;
     * glyph_atlas() builds and publishes them on demand into a 2048x<=1024
     * picture (returning VISE_OK + *out_atlas NULL + reason "empty" when no
     * extra characters were requested, or "building" while rasterizing). */
    vise_status_t (VISE_CALL* need_text)(void* ctx, const char* utf8, size_t len);
    vise_status_t (VISE_CALL* glyph_atlas)(
        void* ctx,
        const vise_gameui_atlas** out_atlas,
        const char** out_reason);

    /* Check size before use. Native Settings Pages: multiple plugins and scripts
     * can each register a dedicated page rendered inside the title's own
     * Settings screen (native tabs, section headers, switches, int/float
     * sliders, choice lists, action rows, descriptions, and Restore Default /
     * Restore All) without installing competing hooks. Stock Settings stays
     * untouched when opened normally. */
    vise_status_t (VISE_CALL* settings_page_create)(
        void* ctx,
        const char* title,
        uint32_t* out_page_id);
    vise_status_t (VISE_CALL* settings_page_destroy)(
        void* ctx,
        uint32_t page_id);
    vise_status_t (VISE_CALL* settings_page_tab_add)(
        void* ctx,
        uint32_t page_id,
        const char* label,
        uint32_t* out_tab_id);
    vise_status_t (VISE_CALL* settings_page_section_add)(
        void* ctx,
        uint32_t tab_id,
        const char* label,
        uint32_t* out_section_id);
    vise_status_t (VISE_CALL* settings_page_row_add)(
        void* ctx,
        uint32_t section_id,
        const vise_gameui_settings_row_desc_v1* desc,
        uint32_t* out_row_id);
    vise_status_t (VISE_CALL* settings_page_row_set_int)(
        void* ctx,
        uint32_t row_id,
        int32_t value);
    vise_status_t (VISE_CALL* settings_page_row_set_float)(
        void* ctx,
        uint32_t row_id,
        float value);
    vise_status_t (VISE_CALL* settings_page_row_set_range)(
        void* ctx,
        uint32_t row_id,
        int32_t int_min,
        int32_t int_max,
        int32_t int_step,
        float float_min,
        float float_max,
        float float_step);
    vise_status_t (VISE_CALL* settings_page_row_poll)(
        void* ctx,
        uint32_t row_id,
        int32_t* out_int_value,
        float* out_float_value,
        int32_t* out_changed);
    vise_status_t (VISE_CALL* settings_page_open)(
        void* ctx,
        uint32_t page_id);
    vise_status_t (VISE_CALL* settings_page_is_open)(
        void* ctx,
        uint32_t page_id,
        int32_t* out_open);
    /* Updates a row's help/description text live (supports native inline
     * button icon tokens such as ~INPUT_FRONTEND_ACCEPT~). Reuses one text slot per row. */
    vise_status_t (VISE_CALL* settings_page_row_set_help)(
        void* ctx,
        uint32_t row_id,
        const char* help);
    /* Writes the row_id currently focused on an active settings page (or 0
     * if the page is not open or focus is outside the shown rows). */
    vise_status_t (VISE_CALL* settings_page_get_focused_row)(
        void* ctx,
        uint32_t page_id,
        uint32_t* out_row_id);
    /* Switches the active tab of an open settings page to tab_id on the next
     * UI update tick. */
    vise_status_t (VISE_CALL* settings_page_select_tab)(
        void* ctx,
        uint32_t page_id,
        uint32_t tab_id);

    /* Software raster of a command buffer into one picture_rgba slot.
     * Same name, width, height and content hash skips the upload and returns
     * the previous key with *out_skipped = 1. A bad command list or a frame
     * that runs past the time budget keeps the previous good key
     * (*out_skipped = 2) instead of uploading black. Width is at most 512 and
     * height at most 1024. Script thread only. */
    vise_status_t (VISE_CALL* raster_frame)(
        void* ctx,
        const char* name,
        uint32_t width,
        uint32_t height,
        const uint8_t* commands,
        size_t command_bytes,
        const vise_gameui_raster_image_v1* images,
        uint32_t image_count,
        uint64_t* out_key,
        int32_t* out_skipped);

    /* Copies the process-wide script-sprite counters. `ctx` is unused.
     * Counts only calls that pass through NativeRegistry::invoke. */
    vise_status_t (VISE_CALL* sprite_budget)(
        void* ctx,
        vise_gameui_sprite_budget_v1* out);
} vise_gameui_api_v1;

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* VISE_GAME_UI_HPP */
