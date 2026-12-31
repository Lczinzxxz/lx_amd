// ViceHook 0.21.0 - 0.29.2 compatibility implementations backed by live VISE services.
// Included from vh_0170.inc to share script-context, GameUI, overlay, and module-ownership helpers.
namespace {

constexpr size_t kMaxLayers = 1024u;
constexpr size_t kMaxLayerCommands = 65536u;
constexpr size_t kMaxInputOwners = 64u;
constexpr size_t kMaxEntityOwners = 4096u;
constexpr size_t kMaxPauseRows = 4u;
constexpr size_t kMaxAlerts = 8u;
constexpr size_t kMaxSettingsSections = 4u;
constexpr size_t kMaxSettingsRows = 16u;
constexpr uint32_t kPhoneOverlayToken = 0x56485053u; // "VHPS"
constexpr uint32_t kVisePhonePagerId = 0x4C415000u;

struct LayerRecord {
    bool alive = false;
    HMODULE owner = nullptr;
    std::vector<vise::compat::CompatOverlayState::DrawCommand> commands;
};

struct LayerRecordingTls {
    int active_layer = 0;
    std::vector<vise::compat::CompatOverlayState::DrawCommand> commands;
};

thread_local LayerRecordingTls g_layer_tls{};

struct InputOwnerRec {
    int id = 0;
    HMODULE module = nullptr;
    std::string name;
    uint32_t block = 0u;
};

struct EntityOwnerRec {
    uint64_t a = 0u;
    uint64_t b = 0u;
    std::string owner;
};

struct RadioStationRec {
    uint32_t vh_hash = 0u;
    uint32_t vise_id = 0u;
    uint32_t game_key = 0u;
    std::vector<std::wstring> tracks;
    size_t track_index = 0u;
    int audio_id = 0;
    HMODULE owner = nullptr;
};

struct PauseRowRec {
    int id = 0;
    std::string label;
    std::string text;
    VhPauseRowFn fn = nullptr;
    void* ctx = nullptr;
    HMODULE owner = nullptr;
    bool pass = false;
    int opened = 0;
    vise_handle_t vise_handle{};
    uint32_t ui_row_id = 0u;
    bool pending_ui_add = false;
    bool open_page_requested = false;
    uint64_t page_handle = 0u;
};

struct AlertRec {
    int id = 0;
    HMODULE owner = nullptr;
    std::string heading;
    std::string body;
    std::vector<std::string> buttons;
    uint64_t handle = 0u;
    bool held = false;
    int unread_press = 0;
    uint64_t order = 0u;
};

struct SettingsSectionRec {
    int id = 0;
    std::string label;
    uint32_t vise_id = 0u;
    bool pending_add = false;
    HMODULE owner = nullptr;
};

struct SettingsRowRec {
    int id = 0;
    int section_id = 0;
    std::string label;
    VhSettingsRowFn fn = nullptr;
    void* ctx = nullptr;
    uint32_t vise_id = 0u;
    bool pending_add = false;
    HMODULE owner = nullptr;
};

struct WheelItemRec {
    uint32_t key = 0u;
    bool preexisting = false;
    HMODULE owner = nullptr;
    uint64_t missing_since_ms = 0u;
    bool was_selected = false;
};

struct PoolCacheEntry {
    bool valid = false;
    int used = 0;
    int capacity = 0;
};

struct HandlingVehicleRec {
    uint64_t a = 0u;
    uint64_t b = 0u;
    HMODULE owner = nullptr;
};

struct Extended030State {
    std::mutex mutex;

    // Overlay layers (1-based indexing into 1024 slots).
    std::array<LayerRecord, kMaxLayers> layers{};

    // Input ownership stack (back() is top).
    std::vector<InputOwnerRec> input_owners;
    int next_input_owner_id = 1;

    // Shared entity ownership tags (persist across plugin reload; cleared on full detach).
    std::vector<EntityOwnerRec> entity_owners;
    uint64_t last_entity_sweep_ms = 0u;

    // Radio stations.
    std::vector<RadioStationRec> radio_stations;
    std::vector<uint32_t> pending_radio_removes;

    // Phone home cache & phone screen overlay.
    bool phone_watching = false;
    std::vector<uint32_t> phone_stock_ids;
    std::vector<uint32_t> phone_stock_flags;
    uint64_t phone_last_fill_gen = 0u;
    int phone_home_gen = 0;
    uint32_t phone_last_focused = 0u;
    int phone_screen_layer = 0;
    HMODULE phone_screen_owner = nullptr;
    bool phone_overlay_claimed = false;

    // Pause rows & deferred page/row closes.
    std::vector<PauseRowRec> pause_rows;
    int next_pause_row_id = 1;
    std::vector<uint64_t> pending_page_closes;
    std::vector<uint32_t> pending_pause_ui_removes;

    // Alert pages.
    std::vector<AlertRec> alerts;
    int next_alert_id = 1;
    uint64_t next_alert_order = 1u;

    // Settings sections & rows.
    std::vector<SettingsSectionRec> settings_sections;
    std::vector<SettingsRowRec> settings_rows;
    int next_settings_section_id = 1;
    int next_settings_row_id = 1;
    std::vector<uint32_t> pending_settings_row_removes;
    std::vector<uint32_t> pending_settings_sec_removes;

    // Added item infos, cloned item prices, weapon wheel items.
    std::unordered_map<uint32_t, HMODULE> added_item_infos;
    std::unordered_map<uint32_t, HMODULE> added_item_prices;
    std::vector<uint32_t> pending_item_info_removes;
    std::vector<uint32_t> pending_item_price_removes;
    std::vector<WheelItemRec> wheel_items;
    std::vector<uint32_t> pending_wheel_removals;

    // Entity pool capacity cache (allows any-thread poolCapacity calls on live game).
    std::array<PoolCacheEntry, 3> pool_cache{};
    uint32_t pool_requests = 0u;
    uint64_t last_pool_refresh_ms = 0u;

    // Tracked vehicle handling overrides (for vehicleHandlingReset(null) and plugin unload).
    std::vector<HandlingVehicleRec> handling_vehicles;
    std::vector<std::pair<uint64_t, uint64_t>> pending_handling_resets;
};

Extended030State& ext030_state()
{
    static Extended030State state;
    return state;
}

uint32_t joaat_lower_ascii(std::string_view text) noexcept
{
    uint32_t h = 0u;
    for (unsigned char c : text) {
        if (c >= 'A' && c <= 'Z')
            c = static_cast<unsigned char>(c + ('a' - 'A'));
        h += c;
        h += h << 10u;
        h ^= h >> 6u;
    }
    h += h << 3u;
    h ^= h >> 11u;
    h += h << 15u;
    return h;
}

bool valid_alert_body(const char* text, size_t max_len) noexcept
{
    if (!text)
        return false;
    const size_t length = strnlen_s(text, max_len + 1u);
    if (length == 0u || length > max_len)
        return false;
    for (size_t i = 0; i < length; ++i) {
        const unsigned char ch = static_cast<unsigned char>(text[i]);
        if (ch == '\n' || ch == '\r')
            continue;
        if (ch < 32u || ch == 127u)
            return false;
        if (ch == 0xC2u && i + 1u < length) {
            const unsigned char next = static_cast<unsigned char>(text[i + 1u]);
            if (next >= 0x80u && next <= 0x9Fu)
                return false;
        }
    }
    return MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text,
                               static_cast<int>(length), nullptr, 0) > 0;
}

bool parse_alert_buttons(const char* buttons, std::vector<std::string>& out)
{
    out.clear();
    if (!buttons || buttons[0] == '\0') {
        out.emplace_back("Back");
        return true;
    }
    std::string_view sv(buttons);
    size_t pos = 0u;
    while (pos <= sv.size()) {
        const size_t nl = sv.find('\n', pos);
        std::string_view part = (nl == std::string_view::npos) ? sv.substr(pos) : sv.substr(pos, nl - pos);
        if (!part.empty() && part.back() == '\r')
            part.remove_suffix(1u);
        if (part.empty() || part.size() > 63u || out.size() >= 4u)
            return false;
        std::string line(part);
        if (!valid_text(line.c_str(), 63u))
            return false;
        out.push_back(std::move(line));
        if (nl == std::string_view::npos)
            break;
        pos = nl + 1u;
    }
    return !out.empty() && out.size() <= 4u;
}

bool invoke_pause_row_cb(VhPauseRowFn fn, int id, void* ctx) noexcept
{
#ifdef _MSC_VER
    __try {
        fn(id, ctx);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif defined(VISE_VH_PENGVIN)
    return vise::compat::vh_platform::guarded_call([&]() noexcept { fn(id, ctx); });
#else
    fn(id, ctx);
    return true;
#endif
}

bool invoke_settings_row_cb(VhSettingsRowFn fn, int id, void* ctx) noexcept
{
#ifdef _MSC_VER
    __try {
        fn(id, ctx);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif defined(VISE_VH_PENGVIN)
    return vise::compat::vh_platform::guarded_call([&]() noexcept { fn(id, ctx); });
#else
    fn(id, ctx);
    return true;
#endif
}

vise_vh_compat_services_v1 snapshot_services() noexcept
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return rt.services;
}

#define VH_SVC_HAS(svc, field) \
    ((svc).size >= offsetof(vise_vh_compat_services_v1, field) + sizeof((svc).field) && (svc).field)

// ---- Layer recording helpers (called by vicehook_dll.cpp & vh_0200.inc) ----

bool layer_recording_active() noexcept
{
    return g_layer_tls.active_layer > 0;
}

void layer_auto_end() noexcept
{
    if (layer_recording_active())
        layerEnd();
}

bool layer_push_cmd(vise::compat::CompatOverlayState::DrawCommand&& cmd) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if (g_layer_tls.commands.size() >= kMaxLayerCommands)
        return true;
    try {
        g_layer_tls.commands.push_back(std::move(cmd));
    } catch (...) {
    }
    return true;
}

bool layer_record_rect(float x, float y, float w, float h, uint32_t rgba) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if ((rgba & 0xFFu) == 0u || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(w) || !std::isfinite(h) || w <= 0.0f || h <= 0.0f) {
        return true;
    }
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = vise::compat::CompatOverlayState::CommandKind::rect;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    cmd.rgba = rgba;
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_text(std::string_view utf8, float x, float y, float size_fraction,
                       uint32_t rgba, int32_t align, int32_t font) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if (utf8.empty() || (rgba & 0xFFu) == 0u || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(size_fraction) || size_fraction <= 0.0f) {
        return true;
    }
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = vise::compat::CompatOverlayState::CommandKind::text;
    cmd.x = x;
    cmd.y = y;
    cmd.size_or_opacity = size_fraction;
    cmd.rgba = rgba;
    cmd.align = (align == VISE_TEXT_ALIGN_CENTER || align == VISE_TEXT_ALIGN_RIGHT)
                    ? align
                    : VISE_TEXT_ALIGN_LEFT;
    cmd.font = (font >= 0 && font <= vise::compat::CompatOverlayState::max_font) || font >= 64
                   ? font
                   : 0;
    try {
        cmd.text.assign(utf8.data(), std::min<size_t>(utf8.size(), 1024u));
    } catch (...) {
        return true;
    }
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_image(uint32_t texture_id, float x, float y, float w, float h,
                        uint32_t rgba, int frame, bool additive) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if (texture_id == 0u || (rgba & 0xFFu) == 0u || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(w) || !std::isfinite(h) || w <= 0.0f) {
        return true;
    }
    if (additive && ((rgba & 0xFFFFFF00u) == 0u || h <= 0.0f))
        return true;
    if (!runtime().overlay.has_texture(texture_id))
        return true;
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = additive ? vise::compat::CompatOverlayState::CommandKind::image_additive
                        : vise::compat::CompatOverlayState::CommandKind::image;
    cmd.texture_id = texture_id;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h > 0.0f ? h : 0.0f;
    cmd.rgba = rgba;
    cmd.image_frame = frame < 0 ? -1 : frame;
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_image_part(uint32_t texture_id, float sx, float sy, float sw, float sh,
                             float x, float y, float w, float h, uint32_t rgba,
                             bool sdf, float spread) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if (texture_id == 0u || (rgba & 0xFFu) == 0u || !std::isfinite(sx) || !std::isfinite(sy) ||
        !std::isfinite(sw) || !std::isfinite(sh) || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(w) || !std::isfinite(h) || sw <= 0.0f || sh <= 0.0f || w <= 0.0f) {
        return true;
    }
    if (sdf && (!std::isfinite(spread) || h <= 0.0f || spread <= 0.0f))
        return true;
    if (!runtime().overlay.has_texture(texture_id))
        return true;
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = sdf ? vise::compat::CompatOverlayState::CommandKind::image_part_sdf
                   : vise::compat::CompatOverlayState::CommandKind::image_part;
    cmd.texture_id = texture_id;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h > 0.0f ? h : 0.0f;
    cmd.src_x = sx;
    cmd.src_y = sy;
    cmd.src_w = sw;
    cmd.src_h = sh;
    cmd.sdf_spread = sdf ? spread : 0.0f;
    cmd.rgba = rgba;
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_polygon(const float* xy, int count, uint32_t rgba) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if (!xy || count < 3 || count > vise::compat::CompatOverlayState::max_polygon_points ||
        (rgba & 0xFFu) == 0u) {
        return true;
    }
    for (int i = 0; i < count * 2; ++i) {
        if (!std::isfinite(xy[i]))
            return true;
    }
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = vise::compat::CompatOverlayState::CommandKind::polygon;
    cmd.rgba = rgba;
    try {
        cmd.points.assign(xy, xy + static_cast<size_t>(count) * 2u);
    } catch (...) {
        return true;
    }
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_line(float x1, float y1, float x2, float y2, float width, uint32_t rgba) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if ((rgba & 0xFFu) == 0u || !std::isfinite(x1) || !std::isfinite(y1) || !std::isfinite(x2) ||
        !std::isfinite(y2) || !std::isfinite(width) || width <= 0.0f) {
        return true;
    }
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = vise::compat::CompatOverlayState::CommandKind::line;
    cmd.w = width;
    cmd.rgba = rgba;
    try {
        cmd.points = {x1, y1, x2, y2};
    } catch (...) {
        return true;
    }
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_mask(const uint8_t* alpha, int w, int h, bool end) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.rgba = 0xFFu;
    if (end) {
        cmd.kind = vise::compat::CompatOverlayState::CommandKind::mask_end;
    } else {
        if (!alpha || w <= 0 || h <= 0 || w > vise::compat::CompatOverlayState::max_mask_dim ||
            h > vise::compat::CompatOverlayState::max_mask_dim) {
            return true;
        }
        cmd.kind = vise::compat::CompatOverlayState::CommandKind::mask_begin;
        cmd.mask_w = static_cast<uint16_t>(w);
        cmd.mask_h = static_cast<uint16_t>(h);
        try {
            cmd.mask.assign(alpha, alpha + static_cast<size_t>(w) * static_cast<size_t>(h));
        } catch (...) {
            return true;
        }
    }
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_gradient(float x, float y, float w, float h, uint32_t from, uint32_t to,
                           int across, float radius, float line) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if (((from & 0xFFu) == 0u && (to & 0xFFu) == 0u) ||
        !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        !std::isfinite(radius) || !std::isfinite(line) || w <= 0.0f || h <= 0.0f) {
        return true;
    }
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = vise::compat::CompatOverlayState::CommandKind::gradient;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    cmd.rgba = from;
    cmd.rgba_secondary = to;
    cmd.gradient_across = across != 0 ? 1 : 0;
    cmd.corner_radius = radius > 0.0f ? radius : 0.0f;
    cmd.stroke_width = line > 0.0f ? line : 0.0f;
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_clip(float x, float y, float w, float h, bool end) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.rgba = 0xFFu;
    if (end) {
        cmd.kind = vise::compat::CompatOverlayState::CommandKind::clip_end;
    } else {
        cmd.kind = vise::compat::CompatOverlayState::CommandKind::clip_begin;
        if (std::isfinite(x) && std::isfinite(y) && std::isfinite(w) && std::isfinite(h)) {
            cmd.x = x;
            cmd.y = y;
            cmd.w = w > 0.0f ? w : 0.0f;
            cmd.h = h > 0.0f ? h : 0.0f;
        }
    }
    return layer_push_cmd(std::move(cmd));
}

bool layer_record_text_styled(std::string_view utf8, float x, float y, float w, float h,
                              int32_t style_id, uint32_t fallback_rgba, float fallback_size,
                              int32_t fallback_align) noexcept
{
    if (g_layer_tls.active_layer <= 0)
        return false;
    if (utf8.empty() || style_id < 0 || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(w) || !std::isfinite(h)) {
        return true;
    }
    vise::compat::CompatOverlayState::DrawCommand cmd{};
    cmd.kind = vise::compat::CompatOverlayState::CommandKind::text_styled;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w > 0.0f ? w : 0.0f;
    cmd.h = h > 0.0f ? h : 0.0f;
    cmd.rgba = fallback_rgba;
    cmd.size_or_opacity = std::isfinite(fallback_size) && fallback_size > 0.0f ? fallback_size : 0.0f;
    cmd.align = (fallback_align == VISE_TEXT_ALIGN_CENTER || fallback_align == VISE_TEXT_ALIGN_RIGHT)
                    ? fallback_align
                    : VISE_TEXT_ALIGN_LEFT;
    cmd.text_style_id = style_id;
    cmd.text_scale = 1.0f;
    try {
        cmd.text.assign(utf8.data(), std::min<size_t>(utf8.size(), 4096u));
    } catch (...) {
        return true;
    }
    return layer_push_cmd(std::move(cmd));
}

// ---- Input ownership helpers (called by vicehook_dll.cpp) ------------------

bool input_owner_blocks_module(HMODULE mod) noexcept
{
    if (!mod)
        return false;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    if (st.input_owners.empty())
        return false;
    if (st.input_owners.back().module == mod)
        return false;
    for (const auto& rec : st.input_owners) {
        if (rec.module == mod)
            return true;
    }
    return false;
}

uint32_t input_owner_top_block() noexcept
{
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    return st.input_owners.empty() ? 0u : st.input_owners.back().block;
}

// ---- Pause row native callback ---------------------------------------------

int32_t VISE_CALL vh_pause_row_on_select(void* user, vise_handle_t /*handle*/) noexcept
{
    const int row_id = static_cast<int>(reinterpret_cast<intptr_t>(user));
    VhPauseRowFn fn = nullptr;
    void* fn_ctx = nullptr;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.pause_rows, [row_id](const PauseRowRec& r) {
            return r.id == row_id;
        });
        if (it == st.pause_rows.end())
            return 1;
        ++it->opened;
        fn = it->fn;
        fn_ctx = it->ctx;
    }
    if (fn && !invoke_pause_row_cb(fn, row_id, fn_ctx))
        log_to_host(VISE_LOG_ERROR, "[ViceHook] pauseRowAdd callback faulted");

    bool pass = false;
    std::string heading;
    std::string body;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.pause_rows, [row_id](const PauseRowRec& r) {
            return r.id == row_id;
        });
        if (it == st.pause_rows.end())
            return 1;
        pass = it->pass;
        if (!pass && it->page_handle == 0u) {
            it->open_page_requested = true;
            heading = it->label;
            body = it->text.empty() ? it->label : it->text;
        }
    }
    if (pass)
        return 0; // Pass through to game's cloned Settings action.

    // If invoked directly on the script thread (e.g., offline harness), open immediately.
    if (!heading.empty() && script_context()) {
        vise_gameui_api_v1 api{};
        if (ui_api(api) && VH_UI_HAS(api, page_show) && api.available) {
            const char* back_btn = "Back";
            uint64_t handle = 0u;
            if (api.page_show(api.ctx, heading.c_str(), body.c_str(), &back_btn, 1u, 0u, 0u, &handle) == VISE_OK &&
                handle != 0u) {
                auto& st = ext030_state();
                std::scoped_lock lock(st.mutex);
                const auto it = std::ranges::find_if(st.pause_rows, [row_id](const PauseRowRec& r) {
                    return r.id == row_id;
                });
                if (it != st.pause_rows.end()) {
                    it->page_handle = handle;
                    it->open_page_requested = false;
                } else if (VH_UI_HAS(api, page_close)) {
                    (void)api.page_close(api.ctx, handle);
                }
            }
        }
    }
    return 1;
}

// ---- Phone home cache refresh (script thread) ------------------------------

void refresh_phone_home_cache(bool force) noexcept
{
    try {
        {
            auto& st = ext030_state();
            std::scoped_lock lock(st.mutex);
            if (!force && !st.phone_watching)
                return;
        }
        vise_gameui_api_v1 api{};
        if (!ui_api(api) || !api.available)
            return;

        std::unordered_map<uint32_t, uint32_t> vise_to_vh;
        {
            auto& rt = runtime();
            std::scoped_lock lock(rt.mutex);
            for (const auto& app : rt.phone_apps) {
                if (app.vise_id != 0u)
                    vise_to_vh[app.vise_id] = app.vh_id;
            }
        }

        bool has_state = false;
        vise_gameui_phone_state_v1 pstate{};
        pstate.size = sizeof(pstate);
        if (VH_UI_HAS(api, phone_screen_state) &&
            api.phone_screen_state(api.ctx, &pstate) == VISE_OK) {
            has_state = true;
        }

        std::unordered_set<uint32_t> custom_ids;
        custom_ids.insert(kVisePhonePagerId);
        for (const auto& pair : vise_to_vh)
            custom_ids.insert(pair.first);

        std::unique_ptr<vise_gameui_phone_home_v1> home;
        bool has_home = false;
        if (VH_UI_HAS(api, phone_home_apps)) {
            home = std::make_unique<vise_gameui_phone_home_v1>();
            if (api.phone_home_apps(api.ctx, home.get()) == VISE_OK) {
                has_home = true;
                const uint32_t n = std::min<uint32_t>(home->count, VISE_GAMEUI_PHONE_HOME_MAX);
                for (uint32_t i = 0; i < n; ++i) {
                    if (home->apps[i].custom != 0u) {
                        if (home->apps[i].id != 0u)
                            custom_ids.insert(home->apps[i].id);
                        if (home->apps[i].tile_id != 0u)
                            custom_ids.insert(home->apps[i].tile_id);
                    }
                }
            }
        }

        std::vector<uint32_t> new_ids;
        std::vector<uint32_t> new_flags;
        bool got_tiles = false;
        uint32_t focused = 0u;

        if (VH_UI_HAS(api, phone_grid_snapshot)) {
            auto grid = std::make_unique<vise_gameui_phone_grid_v1>();
            grid->size = sizeof(*grid);
            if (api.phone_grid_snapshot(api.ctx, grid.get()) == VISE_OK) {
                const uint32_t n = std::min<uint32_t>(grid->count, 64u);
                if (n > 0u) {
                    got_tiles = true;
                    for (uint32_t i = 0; i < n; ++i) {
                        const auto& tile = grid->tiles[i];
                        if (tile.app_id == 0u || custom_ids.contains(tile.app_id))
                            continue;
                        new_ids.push_back(tile.app_id);
                        new_flags.push_back(tile.notification_visible != 0u ? VH_PHONE_TILE_BADGE : 0u);
                    }
                }
                if (grid->focused_index >= 0 && static_cast<uint32_t>(grid->focused_index) < n) {
                    const uint32_t raw = grid->tiles[grid->focused_index].app_id;
                    const auto it = vise_to_vh.find(raw);
                    focused = (it != vise_to_vh.end()) ? it->second : raw;
                }
            }
        }

        if (!got_tiles && has_home && home && home->count > 0u) {
            got_tiles = true;
            const uint32_t n = std::min<uint32_t>(home->count, VISE_GAMEUI_PHONE_HOME_MAX);
            for (uint32_t i = 0; i < n; ++i) {
                const auto& app = home->apps[i];
                if (app.custom != 0u)
                    continue;
                const uint32_t tid = app.tile_id ? app.tile_id : app.id;
                if (tid == 0u || custom_ids.contains(tid))
                    continue;
                new_ids.push_back(tid);
                new_flags.push_back(0u);
            }
        }

        if (focused == 0u && has_state && pstate.focused_tile_id != 0u) {
            const auto it = vise_to_vh.find(pstate.focused_tile_id);
            focused = (it != vise_to_vh.end()) ? it->second : pstate.focused_tile_id;
        }
        if (focused == 0u && VH_UI_HAS(api, phone_selected_app)) {
            vise_gameui_phone_app_v1 sel{};
            if (api.phone_selected_app(api.ctx, &sel) == VISE_OK) {
                const uint32_t raw = sel.tile_id ? sel.tile_id : sel.id;
                const auto it = vise_to_vh.find(raw);
                focused = (it != vise_to_vh.end()) ? it->second : raw;
            }
        }

        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        if (focused != 0u)
            st.phone_last_focused = focused;
        const bool fill_advanced = has_state && pstate.home_fill_generation > st.phone_last_fill_gen;
        if (fill_advanced)
            st.phone_last_fill_gen = pstate.home_fill_generation;
        if (got_tiles) {
            const bool changed = (new_ids != st.phone_stock_ids) ||
                                 (new_flags != st.phone_stock_flags) ||
                                 fill_advanced;
            st.phone_stock_ids = std::move(new_ids);
            st.phone_stock_flags = std::move(new_flags);
            if (changed)
                ++st.phone_home_gen;
        } else if (fill_advanced) {
            ++st.phone_home_gen;
        }
    } catch (...) {
    }
}

void phone_screen_render_tick() noexcept
{
    int layer_id = 0;
    bool was_claimed = false;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        layer_id = st.phone_screen_layer;
        was_claimed = st.phone_overlay_claimed;
    }
    if (layer_id <= 0 && !was_claimed)
        return;

    vise_gameui_api_v1 api{};
    const bool has_ui = ui_api(api) && api.available;
    const bool open = has_ui && phoneScreenOpen() != FALSE;

    if (layer_id <= 0 || !open) {
        if (was_claimed && has_ui && VH_UI_HAS(api, phone_overlay_set))
            (void)api.phone_overlay_set(api.ctx, kPhoneOverlayToken, 0, nullptr);
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.phone_overlay_claimed = false;
        return;
    }

    std::vector<vise::compat::CompatOverlayState::DrawCommand> cmds;
    bool layer_alive = false;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        if (layer_id >= 1 && static_cast<size_t>(layer_id) <= kMaxLayers &&
            st.layers[static_cast<size_t>(layer_id - 1)].alive) {
            layer_alive = true;
            cmds = st.layers[static_cast<size_t>(layer_id - 1)].commands;
        } else {
            st.phone_screen_layer = 0;
            st.phone_screen_owner = nullptr;
        }
    }
    if (!layer_alive) {
        if (was_claimed && has_ui && VH_UI_HAS(api, phone_overlay_set))
            (void)api.phone_overlay_set(api.ctx, kPhoneOverlayToken, 0, nullptr);
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.phone_overlay_claimed = false;
        return;
    }

    if (!was_claimed && VH_UI_HAS(api, phone_overlay_set)) {
        if (api.phone_overlay_set(api.ctx, kPhoneOverlayToken, 1, "ViceHook") == VISE_OK) {
            auto& st = ext030_state();
            std::scoped_lock lock(st.mutex);
            st.phone_overlay_claimed = true;
        }
    }

    float rx = 0.0f, ry = 0.0f, rw = 0.0f, rh = 0.0f;
    if (VH_UI_HAS(api, phone_screen_rect) &&
        api.phone_screen_rect(api.ctx, &rx, &ry, &rw, &rh) == VISE_OK &&
        std::isfinite(rx) && std::isfinite(ry) && std::isfinite(rw) && std::isfinite(rh) &&
        rw > 0.0f && rh > 0.0f) {
        runtime().overlay.append_transformed(cmds, rx, ry, rw, rh);
    }
}

// ---- Ped / wheel helpers ---------------------------------------------------

Ped local_player_ped() noexcept
{
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::PLAYER::PLAYER_PED_ID, {}, call) ||
        call.return_count < 2u) {
        return {};
    }
    return Ped{call.returns[0], call.returns[1]};
}

bool ped_has_weapon_key(Ped ped, uint32_t key) noexcept
{
    if (!ped.valid() || key == 0u)
        return false;
    return invoke_bool(vise::natives::WEAPON::HAS_PED_GOT_WEAPON,
                       {ped.a, ped.b, key, 0u, 0u});
}

uint32_t ped_selected_weapon_key(Ped ped) noexcept
{
    if (!ped.valid())
        return 0u;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::WEAPON::GET_SELECTED_PED_WEAPON,
                         {ped.a, ped.b}, call) ||
        call.return_count == 0u) {
        return 0u;
    }
    return static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
}

void ped_select_weapon_key(Ped ped, uint32_t key) noexcept
{
    if (!ped.valid() || key == 0u ||
        !nativeExists(vise::natives::WEAPON::SET_CURRENT_PED_WEAPON)) {
        return;
    }
    vise_native_ctx_v1 call{};
    (void)invoke_game_ctx(vise::natives::WEAPON::SET_CURRENT_PED_WEAPON,
                          {ped.a, ped.b, key, 1u, 0u, 0u, 0u, 0u}, call);
}

bool remove_weapon_key_from_ped(Ped ped, uint32_t key) noexcept
{
    if (!ped.valid() || key == 0u)
        return false;
    if (!ped_has_weapon_key(ped, key))
        return true;

    int32_t inv_id = 0;
    if (nativeExists(vise::natives::INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED)) {
        vise_native_ctx_v1 inv_call{};
        if (invoke_game_ctx(vise::natives::INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED,
                            {ped.a, ped.b}, inv_call) &&
            inv_call.return_count > 0u) {
            inv_id = static_cast<int32_t>(inv_call.returns[0]);
        }
    }
    if (inv_id > 0 && nativeExists(vise::natives::INVENTORY::_INVENTORY_FIND_GUID_FROM_ITEMID)) {
        vise_native_ctx_v1 find_call{};
        if (invoke_game_ctx(vise::natives::INVENTORY::_INVENTORY_FIND_GUID_FROM_ITEMID,
                            {static_cast<uint64_t>(static_cast<uint32_t>(inv_id)), key}, find_call) &&
            find_call.return_count >= 2u &&
            (find_call.returns[0] != 0u || find_call.returns[1] != 0u)) {
            uint64_t guid[2] = {find_call.returns[0], find_call.returns[1]};
            if (nativeExists(vise::natives::WEAPON::_REMOVE_WEAPON_FROM_PED_BY_GUID)) {
                vise_native_ctx_v1 rem_call{};
                (void)invoke_game_ctx(vise::natives::WEAPON::_REMOVE_WEAPON_FROM_PED_BY_GUID,
                                      {ped.a, ped.b, reinterpret_cast<uint64_t>(guid), 0u}, rem_call);
            }
            if (ped_has_weapon_key(ped, key) &&
                nativeExists(vise::natives::INVENTORY::_REMOVE_INVENTORY_ITEM_BY_GUID)) {
                vise_native_ctx_v1 rem_call{};
                (void)invoke_game_ctx(vise::natives::INVENTORY::_REMOVE_INVENTORY_ITEM_BY_GUID,
                                      {static_cast<uint64_t>(static_cast<uint32_t>(inv_id)),
                                       reinterpret_cast<uint64_t>(guid)},
                                      rem_call);
            }
        }
    }
    return !ped_has_weapon_key(ped, key);
}

bool give_wheel_item_to_ped(Ped ped, uint32_t key, bool on_fiber) noexcept
{
    if (!ped.valid() || key == 0u)
        return false;
    if (nativeExists(0x5649534547495631ull)) {
        (void)invoke_bool(0x5649534547495631ull, {ped.a, ped.b, key, 1u});
        if (ped_has_weapon_key(ped, key))
            return true;
    }
    if (on_fiber && giveWeapon(ped, key)) {
        if (ped_has_weapon_key(ped, key))
            return true;
    }
    return ped_has_weapon_key(ped, key);
}

bool is_supported_radio_ext(const std::filesystem::path& p) noexcept
{
    try {
        std::wstring ext = p.extension().wstring();
        for (wchar_t& ch : ext) {
            if (ch >= L'A' && ch <= L'Z')
                ch = static_cast<wchar_t>(ch + (L'a' - L'A'));
        }
        return ext == L".wav" || ext == L".mp3" || ext == L".flac" ||
               ext == L".wma" || ext == L".m4a" || ext == L".aac";
    } catch (...) {
        return false;
    }
}

// ---- Per-tick & cleanup hooks called from vh_0170.inc ----------------------

void extended030_tick() noexcept
{
    try {
        auto& st = ext030_state();
        vise_gameui_api_v1 api{};
        bool need_ui = false;
        {
            std::scoped_lock lock(st.mutex);
            need_ui = !st.pending_page_closes.empty() || !st.pending_pause_ui_removes.empty() ||
                      !st.pending_settings_row_removes.empty() || !st.pending_settings_sec_removes.empty() ||
                      !st.pending_radio_removes.empty() || !st.pause_rows.empty() || !st.alerts.empty() ||
                      !st.settings_sections.empty() || !st.settings_rows.empty();
        }
        const bool has_ui = need_ui && ui_api(api) && api.available;
        const uint64_t now_ms = GetTickCount64();

        // 1. Drain deferred page, UI row, radio, and item catalog removals.
        {
            std::vector<uint32_t> info_rem;
            std::vector<uint32_t> price_rem;
            {
                std::scoped_lock lock(st.mutex);
                info_rem.swap(st.pending_item_info_removes);
                price_rem.swap(st.pending_item_price_removes);
            }
            if (!info_rem.empty() || !price_rem.empty()) {
                const vise_vh_compat_services_v1 svc = snapshot_services();
                if (VH_SVC_HAS(svc, item_info_remove)) {
                    for (uint32_t k : info_rem)
                        (void)svc.item_info_remove(svc.ctx, k);
                }
                if (VH_SVC_HAS(svc, item_price_remove)) {
                    for (uint32_t k : price_rem)
                        (void)svc.item_price_remove(svc.ctx, k);
                }
            }
        }
        if (has_ui) {
            std::vector<uint64_t> page_closes;
            std::vector<uint32_t> pause_removes;
            std::vector<uint32_t> set_row_removes;
            std::vector<uint32_t> set_sec_removes;
            std::vector<uint32_t> radio_removes;
            {
                std::scoped_lock lock(st.mutex);
                page_closes.swap(st.pending_page_closes);
                pause_removes.swap(st.pending_pause_ui_removes);
                set_row_removes.swap(st.pending_settings_row_removes);
                set_sec_removes.swap(st.pending_settings_sec_removes);
                radio_removes.swap(st.pending_radio_removes);
            }
            if (VH_UI_HAS(api, page_close)) {
                for (uint64_t h : page_closes)
                    (void)api.page_close(api.ctx, h);
            }
            if (VH_UI_HAS(api, pause_row_remove)) {
                for (uint32_t id : pause_removes)
                    (void)api.pause_row_remove(api.ctx, id);
            }
            if (VH_UI_HAS(api, settings_row_remove)) {
                for (uint32_t id : set_row_removes)
                    (void)api.settings_row_remove(api.ctx, id);
            }
            if (VH_UI_HAS(api, settings_section_remove)) {
                for (uint32_t id : set_sec_removes)
                    (void)api.settings_section_remove(api.ctx, id);
            }
            if (VH_UI_HAS(api, radio_station_remove)) {
                for (uint32_t id : radio_removes)
                    (void)api.radio_station_remove(api.ctx, id);
            }

            // 2. Pause rows: deferred fallback adds, deferred alert page opens, poll open pages.
            struct PausePageAction {
                int id = 0;
                std::string label;
                std::string body;
                uint64_t page_handle = 0u;
                bool do_ui_add = false;
                bool do_open_page = false;
            };
            std::vector<PausePageAction> pause_actions;
            {
                std::scoped_lock lock(st.mutex);
                for (const auto& r : st.pause_rows) {
                    if (r.pending_ui_add || r.open_page_requested || r.page_handle != 0u) {
                        pause_actions.push_back({r.id, r.label, r.text.empty() ? r.label : r.text,
                                                 r.page_handle, r.pending_ui_add, r.open_page_requested});
                    }
                }
            }
            for (const auto& act : pause_actions) {
                if (act.do_ui_add && VH_UI_HAS(api, pause_row_add)) {
                    uint32_t row_id = 0u;
                    if (api.pause_row_add(api.ctx, act.label.c_str(), &row_id) == VISE_OK && row_id != 0u) {
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.pause_rows, [&](const PauseRowRec& r) {
                            return r.id == act.id;
                        });
                        if (it != st.pause_rows.end()) {
                            it->ui_row_id = row_id;
                            it->pending_ui_add = false;
                        } else if (VH_UI_HAS(api, pause_row_remove)) {
                            (void)api.pause_row_remove(api.ctx, row_id);
                        }
                    }
                }
                if (act.do_open_page && act.page_handle == 0u && VH_UI_HAS(api, page_show)) {
                    const char* back_btn = "Back";
                    uint64_t handle = 0u;
                    const vise_status_t res = api.page_show(api.ctx, act.label.c_str(), act.body.c_str(),
                                                            &back_btn, 1u, 0u, 0u, &handle);
                    std::scoped_lock lock(st.mutex);
                    const auto it = std::ranges::find_if(st.pause_rows, [&](const PauseRowRec& r) {
                        return r.id == act.id;
                    });
                    if (it != st.pause_rows.end()) {
                        it->open_page_requested = false;
                        if (res == VISE_OK && handle != 0u)
                            it->page_handle = handle;
                    } else if (res == VISE_OK && handle != 0u && VH_UI_HAS(api, page_close)) {
                        (void)api.page_close(api.ctx, handle);
                    }
                }
                if (act.page_handle != 0u && VH_UI_HAS(api, page_poll)) {
                    int32_t slot = 0;
                    if (api.page_poll(api.ctx, act.page_handle, &slot) == VISE_OK && slot > 0) {
                        if (VH_UI_HAS(api, page_close))
                            (void)api.page_close(api.ctx, act.page_handle);
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.pause_rows, [&](const PauseRowRec& r) {
                            return r.id == act.id;
                        });
                        if (it != st.pause_rows.end() && it->page_handle == act.page_handle)
                            it->page_handle = 0u;
                    }
                }
            }

            // 3. Poll held alert pages so alertState reflects presses immediately.
            if (VH_UI_HAS(api, page_poll)) {
                std::vector<std::pair<int, uint64_t>> held_alerts;
                {
                    std::scoped_lock lock(st.mutex);
                    for (const auto& a : st.alerts) {
                        if (a.held && a.handle != 0u)
                            held_alerts.emplace_back(a.id, a.handle);
                    }
                }
                for (const auto& [aid, handle] : held_alerts) {
                    int32_t slot = 0;
                    if (api.page_poll(api.ctx, handle, &slot) == VISE_OK && slot > 0) {
                        if (VH_UI_HAS(api, page_close))
                            (void)api.page_close(api.ctx, handle);
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.alerts, [aid](const AlertRec& a) {
                            return a.id == aid;
                        });
                        if (it != st.alerts.end() && it->handle == handle) {
                            it->handle = 0u;
                            it->held = false;
                            it->unread_press = slot;
                        }
                    }
                }
            }

            // 4. Settings sections & rows: flush deferred adds from ViceHookOnLoad & poll clicks.
            if (VH_UI_HAS(api, settings_section_add)) {
                std::vector<std::pair<int, std::string>> pending_secs;
                {
                    std::scoped_lock lock(st.mutex);
                    for (const auto& sec : st.settings_sections) {
                        if (sec.pending_add && sec.vise_id == 0u)
                            pending_secs.emplace_back(sec.id, sec.label);
                    }
                }
                for (const auto& [sid, label] : pending_secs) {
                    uint32_t vise_id = 0u;
                    if (api.settings_section_add(api.ctx, label.c_str(), &vise_id) == VISE_OK && vise_id != 0u) {
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.settings_sections, [sid](const SettingsSectionRec& s) {
                            return s.id == sid;
                        });
                        if (it != st.settings_sections.end()) {
                            it->vise_id = vise_id;
                            it->pending_add = false;
                        } else if (VH_UI_HAS(api, settings_section_remove)) {
                            (void)api.settings_section_remove(api.ctx, vise_id);
                        }
                    } else {
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.settings_sections, [sid](const SettingsSectionRec& s) {
                            return s.id == sid;
                        });
                        if (it != st.settings_sections.end())
                            it->pending_add = false;
                    }
                }
            }
            if (VH_UI_HAS(api, settings_row_add)) {
                struct PendingRow {
                    int id;
                    uint32_t vise_sec_id;
                    std::string label;
                };
                std::vector<PendingRow> pending_rows;
                {
                    std::scoped_lock lock(st.mutex);
                    for (const auto& row : st.settings_rows) {
                        if (!row.pending_add || row.vise_id != 0u)
                            continue;
                        const auto sec = std::ranges::find_if(st.settings_sections, [&](const SettingsSectionRec& s) {
                            return s.id == row.section_id;
                        });
                        if (sec != st.settings_sections.end() && sec->vise_id != 0u)
                            pending_rows.push_back({row.id, sec->vise_id, row.label});
                    }
                }
                for (const auto& pr : pending_rows) {
                    uint32_t vise_row_id = 0u;
                    if (api.settings_row_add(api.ctx, pr.vise_sec_id, pr.label.c_str(), &vise_row_id) == VISE_OK &&
                        vise_row_id != 0u) {
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.settings_rows, [&](const SettingsRowRec& r) {
                            return r.id == pr.id;
                        });
                        if (it != st.settings_rows.end()) {
                            it->vise_id = vise_row_id;
                            it->pending_add = false;
                        } else if (VH_UI_HAS(api, settings_row_remove)) {
                            (void)api.settings_row_remove(api.ctx, vise_row_id);
                        }
                    } else {
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.settings_rows, [&](const SettingsRowRec& r) {
                            return r.id == pr.id;
                        });
                        if (it != st.settings_rows.end())
                            it->pending_add = false;
                    }
                }
            }
            if (VH_UI_HAS(api, settings_row_poll)) {
                struct PollRow {
                    int id;
                    uint32_t vise_id;
                    VhSettingsRowFn fn;
                    void* ctx;
                };
                std::vector<PollRow> poll_rows;
                {
                    std::scoped_lock lock(st.mutex);
                    for (const auto& r : st.settings_rows) {
                        if (r.vise_id != 0u && r.fn != nullptr)
                            poll_rows.push_back({r.id, r.vise_id, r.fn, r.ctx});
                    }
                }
                for (const auto& pr : poll_rows) {
                    int32_t val = 0;
                    int32_t changed = 0;
                    if (api.settings_row_poll(api.ctx, pr.vise_id, &val, &changed) == VISE_OK && changed != 0) {
                        if (!invoke_settings_row_cb(pr.fn, pr.id, pr.ctx))
                            log_to_host(VISE_LOG_ERROR, "[ViceHook] settingsRowAdd callback faulted");
                    }
                }
            }
        }

        // 5. Phone home cache refresh.
        refresh_phone_home_cache(false);

        // 6. Radio station playlist playback.
        {
            bool any_radio = false;
            {
                std::scoped_lock lock(st.mutex);
                for (const auto& rs : st.radio_stations) {
                    if (!rs.tracks.empty() || rs.audio_id > 0) {
                        any_radio = true;
                        break;
                    }
                }
            }
            if (any_radio) {
                uint32_t raw_station = 0u;
                if (nativeExists(vise::natives::AUDIO::_GET_PLAYER_RADIO_STATION_HASH)) {
                    vise_native_ctx_v1 call{};
                    if (invoke_game_ctx(vise::natives::AUDIO::_GET_PLAYER_RADIO_STATION_HASH, {}, call) &&
                        call.return_count > 0u) {
                        raw_station = static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
                    }
                }
                const bool radio_on =
                    !nativeExists(vise::natives::AUDIO::_GET_LOCAL_PLAYER_RADIO_IS_ON) ||
                    invoke_bool(vise::natives::AUDIO::_GET_LOCAL_PLAYER_RADIO_IS_ON, {});
                std::scoped_lock lock(st.mutex);
                for (auto& rs : st.radio_stations) {
                    const bool selected = radio_on && raw_station != 0u &&
                                          (raw_station == rs.game_key || raw_station == rs.vh_hash);
                    if (selected && !rs.tracks.empty()) {
                        if (rs.audio_id <= 0 || vise::compat::audio_playing(rs.audio_id) <= 0) {
                            const auto& track = rs.tracks[rs.track_index % rs.tracks.size()];
                            rs.track_index = (rs.track_index + 1u) % rs.tracks.size();
                            rs.audio_id = vise::compat::audio_play(track.c_str(), Vector3{}, 0.0f, 1.0f,
                                                                   false, rs.owner);
                        }
                    } else if (rs.audio_id > 0) {
                        (void)vise::compat::audio_stop(rs.audio_id);
                        rs.audio_id = 0;
                    }
                }
            }
        }

        // 7. Entity ownership 1-second sweep for dead entities.
        {
            std::vector<EntityOwnerRec> candidates;
            {
                std::scoped_lock lock(st.mutex);
                if (!st.entity_owners.empty() && now_ms - st.last_entity_sweep_ms >= 1000u) {
                    st.last_entity_sweep_ms = now_ms;
                    candidates = st.entity_owners;
                }
            }
            if (!candidates.empty() && nativeExists(vise::natives::ENTITY::DOES_ENTITY_EXIST)) {
                std::vector<std::pair<uint64_t, uint64_t>> dead;
                for (const auto& rec : candidates) {
                    if (!invoke_bool(vise::natives::ENTITY::DOES_ENTITY_EXIST, {rec.a, rec.b}))
                        dead.emplace_back(rec.a, rec.b);
                }
                if (!dead.empty()) {
                    std::scoped_lock lock(st.mutex);
                    std::erase_if(st.entity_owners, [&](const EntityOwnerRec& rec) {
                        return std::ranges::any_of(dead, [&](const auto& d) {
                            return d.first == rec.a && d.second == rec.b;
                        });
                    });
                }
            }
        }

        // 8. Weapon wheel pending removals, chosen event, and 3-second re-give.
        {
            std::vector<uint32_t> pending_rem;
            std::vector<WheelItemRec> tracked;
            {
                std::scoped_lock lock(st.mutex);
                pending_rem.swap(st.pending_wheel_removals);
                tracked = st.wheel_items;
            }
            if ((!pending_rem.empty() || !tracked.empty()) &&
                nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) &&
                nativeExists(vise::natives::WEAPON::HAS_PED_GOT_WEAPON)) {
                const Ped ped = local_player_ped();
                if (ped.valid()) {
                    for (uint32_t k : pending_rem)
                        (void)remove_weapon_key_from_ped(ped, k);

                    const uint32_t held = nativeExists(vise::natives::WEAPON::GET_SELECTED_PED_WEAPON)
                                              ? ped_selected_weapon_key(ped)
                                              : 0u;
                    for (const auto& item : tracked) {
                        bool emit_chosen = false;
                        bool regive = false;
                        const bool has_now = ped_has_weapon_key(ped, item.key);
                        {
                            std::scoped_lock lock(st.mutex);
                            const auto it = std::ranges::find_if(st.wheel_items, [&](const WheelItemRec& w) {
                                return w.key == item.key;
                            });
                            if (it != st.wheel_items.end()) {
                                if (held == it->key) {
                                    if (!it->was_selected) {
                                        it->was_selected = true;
                                        emit_chosen = true;
                                    }
                                } else {
                                    it->was_selected = false;
                                }
                                if (has_now) {
                                    it->missing_since_ms = 0u;
                                } else if (!it->preexisting) {
                                    if (it->missing_since_ms == 0u) {
                                        it->missing_since_ms = now_ms;
                                    } else if (now_ms - it->missing_since_ms >= 3000u) {
                                        it->missing_since_ms = 0u;
                                        regive = true;
                                    }
                                }
                            }
                        }
                        if (emit_chosen) {
                            char payload[64]{};
                            std::snprintf(payload, sizeof(payload), "{\"key\":%u}", item.key);
                            eventEmit("wheel_item_chosen", payload);
                        }
                        if (regive) {
                            const uint32_t prev = held;
                            if (give_wheel_item_to_ped(ped, item.key, false) &&
                                prev != 0u && prev != item.key) {
                                ped_select_weapon_key(ped, prev);
                            }
                        }
                    }
                }
            }
        }
        // 9. Drain deferred vehicle handling resets and refresh pool capacity cache.
        {
            std::vector<std::pair<uint64_t, uint64_t>> handling_resets;
            uint32_t refresh_pools = 0u;
            {
                std::scoped_lock lock(st.mutex);
                handling_resets.swap(st.pending_handling_resets);
                // Counting a pool visits every occupied slot. Consume each
                // off-thread request once, even when the world is not ready.
                if (st.pool_requests && now_ms - st.last_pool_refresh_ms >= 100u) {
                    refresh_pools = std::exchange(st.pool_requests, 0u);
                    st.last_pool_refresh_ms = now_ms;
                }
            }
            if (!handling_resets.empty() && nativeExists(vise::core::reset_vehicle_handling_hash)) {
                for (const auto& [va, vb] : handling_resets)
                    (void)invoke_bool(vise::core::reset_vehicle_handling_hash, {va, vb});
            }
            if (refresh_pools && nativeExists(vise::core::pool_get_capacity_hash) &&
                nativeExists(vise::core::pool_get_count_hash)) {
                std::array<PoolCacheEntry, 3> next_cache{};
                for (int k = VH_WORLD_PEDS; k <= VH_WORLD_OBJECTS; ++k) {
                    if (!(refresh_pools & (1u << k)))
                        continue;
                    vise_native_ctx_v1 cap_call{};
                    vise_native_ctx_v1 cnt_call{};
                    if (invoke_game_ctx(vise::core::pool_get_capacity_hash,
                                        {static_cast<uint64_t>(static_cast<uint32_t>(k))}, cap_call) &&
                        cap_call.return_count > 0u &&
                        invoke_game_ctx(vise::core::pool_get_count_hash,
                                        {static_cast<uint64_t>(static_cast<uint32_t>(k))}, cnt_call) &&
                        cnt_call.return_count > 0u) {
                        const int max_val = static_cast<int>(static_cast<int32_t>(cap_call.returns[0]));
                        const int used_val = static_cast<int>(static_cast<int32_t>(cnt_call.returns[0]));
                        if (max_val > 0 && used_val >= 0) {
                            next_cache[static_cast<size_t>(k)] = PoolCacheEntry{true, used_val, max_val};
                        }
                    }
                }
                std::scoped_lock lock(st.mutex);
                for (size_t k = 0; k < next_cache.size(); ++k) {
                    if (next_cache[k].valid)
                        st.pool_cache[k] = next_cache[k];
                }
            }
        }
    } catch (...) {
    }
}

void extended030_cleanup(HMODULE owner) noexcept
{
    try {
        auto& st = ext030_state();
        const vise_host_api_v1* host = nullptr;
        {
            auto& rt = runtime();
            std::scoped_lock lock(rt.mutex);
            host = rt.host;
        }
        const vise_vh_compat_services_v1 svc = snapshot_services();
        vise_gameui_api_v1 api{};
        const bool has_ui = ui_api(api) && api.available;
        const bool on_script = script_context();

        std::vector<vise_handle_t> pause_handles;
        std::vector<uint32_t> pause_ui_ids;
        std::vector<uint64_t> page_handles;
        std::vector<uint32_t> set_row_ids;
        std::vector<uint32_t> set_sec_ids;
        std::vector<RadioStationRec> radio_drop;
        std::vector<uint32_t> item_infos_drop;
        std::vector<uint32_t> item_prices_drop;
        std::vector<uint32_t> wheel_drop;
        std::vector<std::pair<uint64_t, uint64_t>> handling_drop;
        bool release_phone_overlay = false;

        {
            std::scoped_lock lock(st.mutex);

            // Layers owned by this plugin.
            for (size_t i = 0; i < kMaxLayers; ++i) {
                if (st.layers[i].alive && (!owner || st.layers[i].owner == owner)) {
                    st.layers[i] = {};
                    if (st.phone_screen_layer == static_cast<int>(i + 1u)) {
                        st.phone_screen_layer = 0;
                        st.phone_screen_owner = nullptr;
                        release_phone_overlay = st.phone_overlay_claimed;
                        st.phone_overlay_claimed = false;
                    }
                }
            }
            if (!owner || st.phone_screen_owner == owner) {
                if (st.phone_screen_layer != 0 || st.phone_overlay_claimed) {
                    st.phone_screen_layer = 0;
                    st.phone_screen_owner = nullptr;
                    release_phone_overlay = release_phone_overlay || st.phone_overlay_claimed;
                    st.phone_overlay_claimed = false;
                }
            }

            // Input owners owned by this plugin.
            std::erase_if(st.input_owners, [owner](const InputOwnerRec& r) {
                return !owner || r.module == owner;
            });

            // Entity ownership persists across plugin unload; cleared only on full detach.
            if (!owner) {
                st.entity_owners.clear();
                st.last_entity_sweep_ms = 0u;
                st.phone_watching = false;
                st.phone_stock_ids.clear();
                st.phone_stock_flags.clear();
                st.phone_last_fill_gen = 0u;
                st.phone_home_gen = 0;
                st.phone_last_focused = 0u;
            }

            // Pause rows.
            for (auto it = st.pause_rows.begin(); it != st.pause_rows.end();) {
                if (!owner || it->owner == owner) {
                    if (vise_handle_valid(it->vise_handle))
                        pause_handles.push_back(it->vise_handle);
                    if (it->ui_row_id != 0u)
                        pause_ui_ids.push_back(it->ui_row_id);
                    if (it->page_handle != 0u)
                        page_handles.push_back(it->page_handle);
                    it = st.pause_rows.erase(it);
                } else {
                    ++it;
                }
            }

            // Alerts.
            for (auto it = st.alerts.begin(); it != st.alerts.end();) {
                if (!owner || it->owner == owner) {
                    if (it->held && it->handle != 0u)
                        page_handles.push_back(it->handle);
                    it = st.alerts.erase(it);
                } else {
                    ++it;
                }
            }

            // Settings rows & sections.
            std::unordered_set<int> removed_sec_ids;
            for (auto it = st.settings_sections.begin(); it != st.settings_sections.end();) {
                if (!owner || it->owner == owner) {
                    removed_sec_ids.insert(it->id);
                    if (it->vise_id != 0u)
                        set_sec_ids.push_back(it->vise_id);
                    it = st.settings_sections.erase(it);
                } else {
                    ++it;
                }
            }
            for (auto it = st.settings_rows.begin(); it != st.settings_rows.end();) {
                if (!owner || it->owner == owner || removed_sec_ids.contains(it->section_id)) {
                    if (it->vise_id != 0u)
                        set_row_ids.push_back(it->vise_id);
                    it = st.settings_rows.erase(it);
                } else {
                    ++it;
                }
            }

            // Radio stations.
            for (auto it = st.radio_stations.begin(); it != st.radio_stations.end();) {
                if (!owner || it->owner == owner) {
                    radio_drop.push_back(std::move(*it));
                    it = st.radio_stations.erase(it);
                } else {
                    ++it;
                }
            }

            // Item info & prices.
            for (auto it = st.added_item_infos.begin(); it != st.added_item_infos.end();) {
                if (!owner || it->second == owner) {
                    item_infos_drop.push_back(it->first);
                    it = st.added_item_infos.erase(it);
                } else {
                    ++it;
                }
            }
            for (auto it = st.added_item_prices.begin(); it != st.added_item_prices.end();) {
                if (!owner || it->second == owner) {
                    item_prices_drop.push_back(it->first);
                    it = st.added_item_prices.erase(it);
                } else {
                    ++it;
                }
            }

            // Weapon wheel items.
            for (auto it = st.wheel_items.begin(); it != st.wheel_items.end();) {
                if (!owner || it->owner == owner) {
                    if (!it->preexisting)
                        wheel_drop.push_back(it->key);
                    it = st.wheel_items.erase(it);
                } else {
                    ++it;
                }
            }
            // Vehicle handling overrides owned by this plugin.
            for (auto it = st.handling_vehicles.begin(); it != st.handling_vehicles.end();) {
                if (!owner || it->owner == owner) {
                    const std::pair<uint64_t, uint64_t> key{it->a, it->b};
                    if (std::ranges::find(handling_drop, key) == handling_drop.end())
                        handling_drop.push_back(key);
                    it = st.handling_vehicles.erase(it);
                } else {
                    ++it;
                }
            }

            if (!owner) {
                st.pending_page_closes.clear();
                st.pending_pause_ui_removes.clear();
                st.pending_settings_row_removes.clear();
                st.pending_settings_sec_removes.clear();
                st.pending_radio_removes.clear();
                st.pending_item_info_removes.clear();
                st.pending_item_price_removes.clear();
                st.pending_wheel_removals.clear();
                st.pending_handling_resets.clear();
                st.pool_cache = {};
                st.pool_requests = 0u;
                st.last_pool_refresh_ms = 0u;
            }
        }

        if (release_phone_overlay && has_ui && VH_UI_HAS(api, phone_overlay_set))
            (void)api.phone_overlay_set(api.ctx, kPhoneOverlayToken, 0, nullptr);

        if (host &&
            host->size >= offsetof(vise_host_api_v1, unregister_pause_entry) +
                              sizeof(host->unregister_pause_entry) &&
            host->unregister_pause_entry) {
            for (const auto& h : pause_handles)
                (void)host->unregister_pause_entry(host->ctx, h);
        }

        for (const auto& rs : radio_drop) {
            if (rs.audio_id > 0)
                (void)vise::compat::audio_stop(rs.audio_id);
            if (rs.vise_id != 0u) {
                if (on_script && has_ui && VH_UI_HAS(api, radio_station_remove)) {
                    (void)api.radio_station_remove(api.ctx, rs.vise_id);
                } else if (owner) {
                    std::scoped_lock lock(st.mutex);
                    st.pending_radio_removes.push_back(rs.vise_id);
                }
            }
        }

        if (on_script && has_ui) {
            if (VH_UI_HAS(api, page_close)) {
                for (uint64_t h : page_handles)
                    (void)api.page_close(api.ctx, h);
            }
            if (VH_UI_HAS(api, pause_row_remove)) {
                for (uint32_t id : pause_ui_ids)
                    (void)api.pause_row_remove(api.ctx, id);
            }
            if (VH_UI_HAS(api, settings_row_remove)) {
                for (uint32_t id : set_row_ids)
                    (void)api.settings_row_remove(api.ctx, id);
            }
            if (VH_UI_HAS(api, settings_section_remove)) {
                for (uint32_t id : set_sec_ids)
                    (void)api.settings_section_remove(api.ctx, id);
            }
        } else if (owner) {
            std::scoped_lock lock(st.mutex);
            st.pending_page_closes.insert(st.pending_page_closes.end(),
                                          page_handles.begin(), page_handles.end());
            st.pending_pause_ui_removes.insert(st.pending_pause_ui_removes.end(),
                                               pause_ui_ids.begin(), pause_ui_ids.end());
            st.pending_settings_row_removes.insert(st.pending_settings_row_removes.end(),
                                                   set_row_ids.begin(), set_row_ids.end());
            st.pending_settings_sec_removes.insert(st.pending_settings_sec_removes.end(),
                                                   set_sec_ids.begin(), set_sec_ids.end());
        }

        if (on_script) {
            if (VH_SVC_HAS(svc, item_info_remove)) {
                for (uint32_t k : item_infos_drop)
                    (void)svc.item_info_remove(svc.ctx, k);
            }
            if (VH_SVC_HAS(svc, item_price_remove)) {
                for (uint32_t k : item_prices_drop)
                    (void)svc.item_price_remove(svc.ctx, k);
            }
            if (!wheel_drop.empty() &&
                nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) &&
                nativeExists(vise::natives::WEAPON::HAS_PED_GOT_WEAPON)) {
                const Ped ped = local_player_ped();
                if (ped.valid()) {
                    for (uint32_t k : wheel_drop)
                        (void)remove_weapon_key_from_ped(ped, k);
                }
            }
            if (!handling_drop.empty() && nativeExists(vise::core::reset_vehicle_handling_hash)) {
                for (const auto& [va, vb] : handling_drop)
                    (void)invoke_bool(vise::core::reset_vehicle_handling_hash, {va, vb});
            }
        } else if (owner && (!wheel_drop.empty() || !item_infos_drop.empty() ||
                             !item_prices_drop.empty() || !handling_drop.empty())) {
            std::scoped_lock lock(st.mutex);
            st.pending_item_info_removes.insert(st.pending_item_info_removes.end(),
                                                item_infos_drop.begin(), item_infos_drop.end());
            st.pending_item_price_removes.insert(st.pending_item_price_removes.end(),
                                                 item_prices_drop.begin(), item_prices_drop.end());
            st.pending_wheel_removals.insert(st.pending_wheel_removals.end(),
                                             wheel_drop.begin(), wheel_drop.end());
            st.pending_handling_resets.insert(st.pending_handling_resets.end(),
                                              handling_drop.begin(), handling_drop.end());
        }
    } catch (...) {
    }
}

int extended030_feature(const char* name) noexcept
{
    if (!name || !*name)
        return -1;
    // Pure host services (always available when loaded as ViceHook.dll).
    if (!std::strcmp(name, "layerBegin") || !std::strcmp(name, "layerEnd") ||
        !std::strcmp(name, "layerDraw") || !std::strcmp(name, "layerFree") ||
        !std::strcmp(name, "drawGradient") || !std::strcmp(name, "clipBegin") ||
        !std::strcmp(name, "clipEnd") || !std::strcmp(name, "textStyleCreate") ||
        !std::strcmp(name, "drawTextStyled") ||
        !std::strcmp(name, "inputOwnerPush") || !std::strcmp(name, "inputOwnerPop") ||
        !std::strcmp(name, "inputOwnerIsTop") || !std::strcmp(name, "inputOwnerTop") ||
        !std::strcmp(name, "entityOwnerSet") || !std::strcmp(name, "entityOwnerGet") ||
        !std::strcmp(name, "entitiesOwnedBy")) {
        return 1;
    }
    if (!std::strcmp(name, "worldGetAll")) {
        return nativeExists(vise::core::pool_snapshot_hash) &&
                       nativeExists(vise::core::pool_snapshot_at_hash)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "poolCapacity")) {
        return nativeExists(vise::core::pool_get_capacity_hash) &&
                       nativeExists(vise::core::pool_get_count_hash)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "scriptSpawnCount")) {
        const bool have_owner_check =
            (nativeExists(vise::natives::ENTITY::GET_ENTITY_SCRIPT) &&
             nativeExists(vise::natives::SCRIPT::GET_ID_OF_THIS_THREAD)) ||
            nativeExists(vise::natives::ENTITY::DOES_ENTITY_BELONG_TO_THIS_SCRIPT);
        return nativeExists(vise::core::pool_snapshot_hash) &&
                       nativeExists(vise::core::pool_snapshot_at_hash) && have_owner_check
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "scriptSpawnCounts")) {
        return nativeExists(vise::core::pool_snapshot_hash) &&
                       nativeExists(vise::core::pool_snapshot_at_hash) &&
                       nativeExists(vise::natives::ENTITY::GET_ENTITY_SCRIPT)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "vehicleHandlingGet") || !std::strcmp(name, "vehicleHandlingSet") ||
        !std::strcmp(name, "vehicleHandlingReset")) {
        return nativeExists(vise::core::get_vehicle_handling_f32_hash) &&
                       nativeExists(vise::core::set_vehicle_handling_f32_hash) &&
                       nativeExists(vise::core::reset_vehicle_handling_hash)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pedBoneTransformSet") || !std::strcmp(name, "pedBoneTransformClear")) {
        return anim_pose_api() != nullptr && nativeExists(vise::natives::PED::GET_PED_BONE_INDEX) ? 1 : 0;
    }
    const vise_vh_compat_services_v1 svc = snapshot_services();
    vise_gameui_api_v1 api{};
    const bool has_ui = ui_api(api) && api.available;

    if (!std::strcmp(name, "pauseRowAdd") || !std::strcmp(name, "pauseRowRemove") ||
        !std::strcmp(name, "pauseRowInfo") || !std::strcmp(name, "pauseRowPass")) {
        const vise_host_api_v1* host = nullptr;
        {
            auto& rt = runtime();
            std::scoped_lock lock(rt.mutex);
            host = rt.host;
        }
        int32_t pause_cap = 0;
        const bool host_pause = host &&
                                host->size >= offsetof(vise_host_api_v1, unregister_pause_entry) +
                                                  sizeof(host->unregister_pause_entry) &&
                                host->register_pause_entry && host->query_capability &&
                                host->query_capability(host->ctx, {"pause_menu", 10u}, &pause_cap) == VISE_OK &&
                                pause_cap != 0;
        const bool ui_pause = has_ui && VH_UI_HAS(api, pause_row_add);
        return (host_pause || VH_SVC_HAS(svc, pause_row_state) || ui_pause) ? 1 : 0;
    }
    if (!std::strcmp(name, "alertOpen") || !std::strcmp(name, "alertUpdate") ||
        !std::strcmp(name, "alertPoll") || !std::strcmp(name, "alertState") ||
        !std::strcmp(name, "alertClose")) {
        return has_ui && VH_UI_HAS(api, page_show) && VH_UI_HAS(api, page_poll) &&
                       VH_UI_HAS(api, page_close)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "settingsSectionAdd") || !std::strcmp(name, "settingsSectionRemove") ||
        !std::strcmp(name, "settingsRowAdd") || !std::strcmp(name, "settingsRowRemove")) {
        return has_ui && VH_UI_HAS(api, settings_section_add) && VH_UI_HAS(api, settings_row_add)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "radioStationAdd") || !std::strcmp(name, "radioStationRemove") ||
        !std::strcmp(name, "radioStationIcon")) {
        return has_ui && VH_UI_HAS(api, radio_station_add) && VH_UI_HAS(api, radio_station_remove)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "radioStationTune")) {
        return nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) &&
                       nativeExists(vise::natives::PED::GET_VEHICLE_PED_IS_USING) &&
                       nativeExists(vise::natives::AUDIO::_CHANGE_ENTITY_RADIO_STATION)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "radioStationNow")) {
        return nativeExists(vise::natives::AUDIO::_GET_PLAYER_RADIO_STATION_HASH) ? 1 : 0;
    }
    if (!std::strcmp(name, "phoneScreenShow") || !std::strcmp(name, "phoneScreenOpen")) {
        return has_ui && (VH_UI_HAS(api, phone_screen_state) || VH_UI_HAS(api, phone_is_open)) &&
                       VH_UI_HAS(api, phone_screen_rect)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "phoneHomeApps") || !std::strcmp(name, "phoneFocusedApp") ||
        !std::strcmp(name, "phoneHomeStatus") || !std::strcmp(name, "phoneHomeGeneration")) {
        return has_ui && (VH_UI_HAS(api, phone_grid_snapshot) || VH_UI_HAS(api, phone_home_apps))
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "phoneThreads") || !std::strcmp(name, "phoneMessages") ||
        !std::strcmp(name, "phoneMessageState")) {
        return has_ui && VH_UI_HAS(api, phone_messages) ? 1 : 0;
    }
    if (!std::strcmp(name, "itemInfoAdd") || !std::strcmp(name, "itemInfoRemove") ||
        !std::strcmp(name, "itemInfoHas")) {
        return VH_SVC_HAS(svc, item_info_add) && VH_SVC_HAS(svc, item_info_remove) &&
                       VH_SVC_HAS(svc, item_info_has)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "itemPriceAdd") || !std::strcmp(name, "itemPriceRemove") ||
        !std::strcmp(name, "itemPriceHas")) {
        return VH_SVC_HAS(svc, item_price_add) && VH_SVC_HAS(svc, item_price_remove) &&
                       VH_SVC_HAS(svc, item_price_has)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "wardrobeItems")) {
        return VH_SVC_HAS(svc, wardrobe_items) ? 1 : 0;
    }
    if (!std::strcmp(name, "wheelItemAdd") || !std::strcmp(name, "wheelItemRemove") ||
        !std::strcmp(name, "wheelItemHas")) {
        return nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) &&
                       nativeExists(vise::natives::WEAPON::HAS_PED_GOT_WEAPON)
                   ? 1
                   : 0;
    }
    return -2;
}

} // namespace

// ---- Cached overlay layers (0.21.0) ----------------------------------------

VH_API int layerBegin(int layer)
{
    if (g_layer_tls.active_layer > 0 || layer < 0 || static_cast<size_t>(layer) > kMaxLayers)
        return -1;
    const HMODULE owner = caller_owner(_ReturnAddress());
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    if (layer == 0) {
        for (size_t i = 0; i < kMaxLayers; ++i) {
            if (!st.layers[i].alive) {
                st.layers[i].alive = true;
                st.layers[i].owner = owner;
                st.layers[i].commands.clear();
                g_layer_tls.active_layer = static_cast<int>(i + 1u);
                g_layer_tls.commands.clear();
                return g_layer_tls.active_layer;
            }
        }
        return -1;
    }
    auto& slot = st.layers[static_cast<size_t>(layer - 1)];
    if (!slot.alive)
        return -1;
    g_layer_tls.active_layer = layer;
    g_layer_tls.commands.clear();
    return layer;
}

VH_API void layerEnd(void)
{
    const int layer = g_layer_tls.active_layer;
    if (layer <= 0)
        return;
    g_layer_tls.active_layer = 0;
    std::vector<vise::compat::CompatOverlayState::DrawCommand> recorded;
    recorded.swap(g_layer_tls.commands);
    if (static_cast<size_t>(layer) > kMaxLayers)
        return;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    auto& slot = st.layers[static_cast<size_t>(layer - 1)];
    if (slot.alive)
        slot.commands.swap(recorded);
}

VH_API void layerDraw(int layer, float dx, float dy)
{
    if (layer <= 0 || static_cast<size_t>(layer) > kMaxLayers ||
        !std::isfinite(dx) || !std::isfinite(dy)) {
        return;
    }
    if (g_layer_tls.active_layer == layer)
        return; // Prevent self-recursion while re-recording.
    std::vector<vise::compat::CompatOverlayState::DrawCommand> cmds;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto& slot = st.layers[static_cast<size_t>(layer - 1)];
        if (!slot.alive || slot.commands.empty())
            return;
        try {
            cmds = slot.commands;
        } catch (...) {
            return;
        }
    }
    if (g_layer_tls.active_layer > 0) {
        for (auto& cmd : cmds) {
            if (g_layer_tls.commands.size() >= kMaxLayerCommands)
                break;
            switch (cmd.kind) {
            case vise::compat::CompatOverlayState::CommandKind::rect:
            case vise::compat::CompatOverlayState::CommandKind::text:
            case vise::compat::CompatOverlayState::CommandKind::image:
            case vise::compat::CompatOverlayState::CommandKind::image_additive:
            case vise::compat::CompatOverlayState::CommandKind::image_part:
            case vise::compat::CompatOverlayState::CommandKind::image_part_sdf:
            case vise::compat::CompatOverlayState::CommandKind::gradient:
            case vise::compat::CompatOverlayState::CommandKind::clip_begin:
            case vise::compat::CompatOverlayState::CommandKind::text_styled:
                cmd.x += dx;
                cmd.y += dy;
                break;
            case vise::compat::CompatOverlayState::CommandKind::polygon:
            case vise::compat::CompatOverlayState::CommandKind::line:
                for (size_t i = 0; i + 1u < cmd.points.size(); i += 2u) {
                    cmd.points[i] += dx;
                    cmd.points[i + 1u] += dy;
                }
                break;
            case vise::compat::CompatOverlayState::CommandKind::mask_begin:
            case vise::compat::CompatOverlayState::CommandKind::mask_end:
            case vise::compat::CompatOverlayState::CommandKind::clip_end:
                break;
            }
            try {
                g_layer_tls.commands.push_back(std::move(cmd));
            } catch (...) {
                break;
            }
        }
        return;
    }
    runtime().overlay.append_transformed(cmds, dx, dy, 1.0f, 1.0f);
}

VH_API void layerFree(int layer)
{
    if (layer <= 0 || static_cast<size_t>(layer) > kMaxLayers)
        return;
    if (g_layer_tls.active_layer == layer) {
        g_layer_tls.active_layer = 0;
        g_layer_tls.commands.clear();
    }
    bool release_overlay = false;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.layers[static_cast<size_t>(layer - 1)] = {};
        if (st.phone_screen_layer == layer) {
            st.phone_screen_layer = 0;
            st.phone_screen_owner = nullptr;
            release_overlay = st.phone_overlay_claimed;
            st.phone_overlay_claimed = false;
        }
    }
    vh_parity_on_layer_freed(layer);
    if (release_overlay) {
        vise_gameui_api_v1 api{};
        if (ui_api(api) && VH_UI_HAS(api, phone_overlay_set))
            (void)api.phone_overlay_set(api.ctx, kPhoneOverlayToken, 0, nullptr);
    }
}

// ---- Input ownership stack (0.21.0) ----------------------------------------

VH_API int inputOwnerPush(HMODULE module, const char* name, uint32_t block)
{
    if (!valid_text(name, 100u))
        return 0;
    try {
        int id = 0;
        {
            auto& st = ext030_state();
            std::scoped_lock lock(st.mutex);
            if (st.input_owners.size() >= kMaxInputOwners || st.next_input_owner_id == INT_MAX)
                return 0;
            id = st.next_input_owner_id++;
            st.input_owners.push_back(InputOwnerRec{id, module, std::string(name), block});
        }
        if (block != 0u)
            blockGameInput(block);
        return id;
    } catch (...) {
        return 0;
    }
}

VH_API BOOL inputOwnerPop(int id)
{
    if (id <= 0)
        return FALSE;
    uint32_t next_block = 0u;
    bool found = false;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.input_owners, [id](const InputOwnerRec& r) {
            return r.id == id;
        });
        if (it == st.input_owners.end())
            return FALSE;
        st.input_owners.erase(it);
        found = true;
        if (!st.input_owners.empty())
            next_block = st.input_owners.back().block;
    }
    if (found && next_block != 0u)
        blockGameInput(next_block);
    return found ? TRUE : FALSE;
}

VH_API BOOL inputOwnerIsTop(int id)
{
    if (id <= 0)
        return FALSE;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    return !st.input_owners.empty() && st.input_owners.back().id == id ? TRUE : FALSE;
}

VH_API int inputOwnerTop(char* name, int cap)
{
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    if (st.input_owners.empty()) {
        copy_utf8({}, name, cap);
        return 0;
    }
    const auto& top = st.input_owners.back();
    copy_utf8(top.name, name, cap);
    return top.id;
}

// ---- Shared entity ownership (0.21.0) --------------------------------------

VH_API BOOL entityOwnerSet(Entity entity, const char* owner)
{
    if (!script_context() || !entity.valid())
        return FALSE;
    if (!owner || owner[0] == '\0') {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.entity_owners, [&](const EntityOwnerRec& r) {
            return r.a == entity.a && r.b == entity.b;
        });
        if (it == st.entity_owners.end())
            return FALSE;
        st.entity_owners.erase(it);
        return TRUE;
    }
    if (!valid_text(owner, 64u))
        return FALSE;
    if (nativeExists(vise::natives::ENTITY::DOES_ENTITY_EXIST) &&
        !invoke_bool(vise::natives::ENTITY::DOES_ENTITY_EXIST, {entity.a, entity.b})) {
        return FALSE;
    }
    try {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.entity_owners, [&](const EntityOwnerRec& r) {
            return r.a == entity.a && r.b == entity.b;
        });
        if (it != st.entity_owners.end()) {
            it->owner = owner;
            return TRUE;
        }
        if (st.entity_owners.size() >= kMaxEntityOwners)
            return FALSE;
        st.entity_owners.push_back(EntityOwnerRec{entity.a, entity.b, std::string(owner)});
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

VH_API int entityOwnerGet(Entity entity, char* out, int cap)
{
    copy_utf8({}, out, cap);
    if (!script_context() || !entity.valid())
        return 0;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    const auto it = std::ranges::find_if(st.entity_owners, [&](const EntityOwnerRec& r) {
        return r.a == entity.a && r.b == entity.b;
    });
    if (it == st.entity_owners.end())
        return 0;
    return copy_utf8(it->owner, out, cap);
}

VH_API int entitiesOwnedBy(const char* owner, Entity* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return 0;
    const bool all = (!owner || owner[0] == '\0');
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    int total = 0;
    for (const auto& rec : st.entity_owners) {
        if (!all && rec.owner != owner)
            continue;
        if (out && total < cap)
            out[total] = Entity{rec.a, rec.b};
        ++total;
    }
    return total;
}

// ---- Radio stations (0.24.0) -----------------------------------------------

VH_API uint32_t radioStationAdd(const char* id, const char* name, const wchar_t* folder)
{
    if (!script_context() || !valid_text(id, 127u) || !valid_text(name, 127u))
        return 0u;
    const uint32_t station_hash = joaat_lower_ascii(id);
    if (station_hash == 0u)
        return 0u;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, radio_station_add) || !api.available)
        return 0u;

    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        if (std::ranges::any_of(st.radio_stations, [station_hash](const RadioStationRec& r) {
                return r.vh_hash == station_hash;
            })) {
            return 0u;
        }
    }

    std::vector<std::wstring> tracks;
    if (folder && folder[0] != L'\0') {
        try {
            std::error_code ec;
            const std::filesystem::path dir(folder);
            if (std::filesystem::is_directory(dir, ec) && !ec) {
                for (const auto& entry : std::filesystem::directory_iterator(dir, ec)) {
                    if (ec)
                        break;
                    std::error_code file_ec;
                    if (!entry.is_regular_file(file_ec) || file_ec)
                        continue;
                    if (is_supported_radio_ext(entry.path()))
                        tracks.push_back(entry.path().wstring());
                }
                std::sort(tracks.begin(), tracks.end(), [](const std::wstring& a, const std::wstring& b) {
                    return CompareStringOrdinal(a.c_str(), -1, b.c_str(), -1, TRUE) == CSTR_LESS_THAN;
                });
            }
        } catch (...) {
        }
    }

    uint32_t vise_id = 0u;
    if (api.radio_station_add(api.ctx, name, 0u, &vise_id) != VISE_OK || vise_id == 0u)
        return 0u;

    const vise_vh_compat_services_v1 svc = snapshot_services();
    uint32_t game_key = 0u;
    if (VH_SVC_HAS(svc, radio_station_key))
        game_key = svc.radio_station_key(svc.ctx, vise_id);
    if (game_key == 0u)
        game_key = station_hash;

    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.radio_stations.push_back(RadioStationRec{
            station_hash, vise_id, game_key, std::move(tracks), 0u, 0, owner});
        return station_hash;
    } catch (...) {
        if (VH_UI_HAS(api, radio_station_remove))
            (void)api.radio_station_remove(api.ctx, vise_id);
        return 0u;
    }
}

VH_API BOOL radioStationRemove(uint32_t station)
{
    if (!script_context() || station == 0u)
        return FALSE;
    uint32_t vise_id = 0u;
    int audio_id = 0;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.radio_stations, [station](const RadioStationRec& r) {
            return r.vh_hash == station;
        });
        if (it == st.radio_stations.end())
            return FALSE;
        vise_id = it->vise_id;
        audio_id = it->audio_id;
        st.radio_stations.erase(it);
    }
    if (audio_id > 0)
        (void)vise::compat::audio_stop(audio_id);
    vise_gameui_api_v1 api{};
    if (ui_api(api) && VH_UI_HAS(api, radio_station_remove) && vise_id != 0u)
        (void)api.radio_station_remove(api.ctx, vise_id);
    return TRUE;
}

VH_API BOOL radioStationIcon(uint32_t station, uint64_t icon)
{
    if (!script_context() || station == 0u)
        return FALSE;
    uint32_t vise_id = 0u;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.radio_stations, [station](const RadioStationRec& r) {
            return r.vh_hash == station;
        });
        if (it == st.radio_stations.end())
            return FALSE;
        vise_id = it->vise_id;
    }
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, radio_tile_set) || !api.available)
        return FALSE;
    return api.radio_tile_set(api.ctx, vise_id, icon) == VISE_OK ? TRUE : FALSE;
}

VH_API BOOL radioStationTune(uint32_t station)
{
    if (!script_context())
        return FALSE;
    if (!nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) ||
        !nativeExists(vise::natives::PED::GET_VEHICLE_PED_IS_USING)) {
        return FALSE;
    }
    const Ped ped = local_player_ped();
    if (!ped.valid())
        return FALSE;
    vise_native_ctx_v1 veh_call{};
    if (!invoke_game_ctx(vise::natives::PED::GET_VEHICLE_PED_IS_USING,
                         {ped.a, ped.b, 0u}, veh_call) ||
        veh_call.return_count < 2u) {
        return FALSE;
    }
    const Vehicle veh{veh_call.returns[0], veh_call.returns[1]};
    if (!veh.valid())
        return FALSE;

    if (station == 0u) {
        if (!nativeExists(vise::natives::AUDIO::_REMOVE_ENTITY_RADIO_OVERRIDE))
            return FALSE;
        return invoke_bool(vise::natives::AUDIO::_REMOVE_ENTITY_RADIO_OVERRIDE,
                           {veh.a, veh.b})
                   ? TRUE
                   : FALSE;
    }
    if (!nativeExists(vise::natives::AUDIO::_CHANGE_ENTITY_RADIO_STATION))
        return FALSE;
    uint32_t target = station;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.radio_stations, [station](const RadioStationRec& r) {
            return r.vh_hash == station;
        });
        if (it != st.radio_stations.end() && it->game_key != 0u)
            target = it->game_key;
    }
    return invoke_bool(vise::natives::AUDIO::_CHANGE_ENTITY_RADIO_STATION,
                       {veh.a, veh.b, target, 1u, 1u})
               ? TRUE
               : FALSE;
}

VH_API uint32_t radioStationNow(void)
{
    if (!script_context() || !nativeExists(vise::natives::AUDIO::_GET_PLAYER_RADIO_STATION_HASH))
        return 0u;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::AUDIO::_GET_PLAYER_RADIO_STATION_HASH, {}, call) ||
        call.return_count == 0u) {
        return 0u;
    }
    const uint32_t raw = static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
    if (raw == 0u)
        return 0u;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    for (const auto& rs : st.radio_stations) {
        if (rs.game_key == raw || rs.vh_hash == raw)
            return rs.vh_hash;
    }
    return raw;
}

// ---- Phone home, screen overlay & messages (0.24.0 - 0.29.2) ---------------

VH_API BOOL phoneScreenOpen(void)
{
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available)
        return FALSE;
    if (VH_UI_HAS(api, phone_screen_state)) {
        vise_gameui_phone_state_v1 state{};
        state.size = sizeof(state);
        if (api.phone_screen_state(api.ctx, &state) == VISE_OK)
            return state.home_active != 0u ? TRUE : FALSE;
    }
    if (VH_UI_HAS(api, phone_is_open)) {
        int32_t open = 0;
        if (api.phone_is_open(api.ctx, &open) == VISE_OK)
            return open != 0 ? TRUE : FALSE;
    }
    return FALSE;
}

namespace {
BOOL phone_screen_show(int layer, HMODULE owner, int expected_layer = 0)
{
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, phone_screen_rect) ||
        (!VH_UI_HAS(api, phone_screen_state) && !VH_UI_HAS(api, phone_is_open))) {
        return FALSE;
    }
    if (layer == 0) {
        bool release = false;
        {
            auto& st = ext030_state();
            std::scoped_lock lock(st.mutex);
            // Since 0.33.0: 0 leaves another plugin's layer on and still returns TRUE.
            if ((!expected_layer || st.phone_screen_layer == expected_layer) &&
                (!owner || !st.phone_screen_owner || st.phone_screen_owner == owner)) {
                st.phone_screen_layer = 0;
                st.phone_screen_owner = nullptr;
                release = st.phone_overlay_claimed;
                st.phone_overlay_claimed = false;
            }
        }
        if (release && VH_UI_HAS(api, phone_overlay_set))
            (void)api.phone_overlay_set(api.ctx, kPhoneOverlayToken, 0, nullptr);
        return TRUE;
    }
    if (layer < 0 || static_cast<size_t>(layer) > kMaxLayers)
        return FALSE;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    if (!st.layers[static_cast<size_t>(layer - 1)].alive)
        return FALSE;
    st.phone_screen_layer = layer;
    st.phone_screen_owner = owner;
    return TRUE;
}
} // namespace

VH_API BOOL phoneScreenShow(int layer)
{
    HMODULE owner = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        owner = current_script_module(rt, _ReturnAddress());
        // A host call also has a return-address module. Only a registered
        // script or a plugin callback is restricted to clearing its own layer.
        if (layer == 0 && !g_in_plugin_callback &&
            std::ranges::none_of(rt.scripts, [owner](const auto& script) {
                return !script->unregister_requested && script->module == owner;
            })) {
            owner = nullptr;
        }
    }
    return phone_screen_show(layer, owner);
}

namespace {

bool ensure_phone_watching() noexcept
{
    auto& st = ext030_state();
    bool already = false;
    {
        std::scoped_lock lock(st.mutex);
        already = st.phone_watching;
    }
    if (already) {
        if (script_context())
            refresh_phone_home_cache(false);
        return true;
    }
    if (!script_context())
        return false;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available ||
        (!VH_UI_HAS(api, phone_grid_snapshot) && !VH_UI_HAS(api, phone_home_apps))) {
        return false;
    }
    {
        std::scoped_lock lock(st.mutex);
        st.phone_watching = true;
    }
    refresh_phone_home_cache(true);
    return true;
}

} // namespace

VH_API int phoneHomeApps(uint32_t* out, int cap)
{
    if (cap < 0 || (cap > 0 && !out))
        return -1;
    if (!ensure_phone_watching())
        return -1;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    const int total = static_cast<int>(st.phone_stock_ids.size());
    const int copy_n = std::min(total, cap);
    for (int i = 0; i < copy_n; ++i)
        out[i] = st.phone_stock_ids[static_cast<size_t>(i)];
    return total;
}

VH_API int phoneHomeStatus(uint32_t* ids, uint32_t* flags, int cap)
{
    if (cap < 0 || (cap > 0 && (!ids || !flags)))
        return -1;
    if (!ensure_phone_watching())
        return -1;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    const int total = static_cast<int>(st.phone_stock_ids.size());
    const int copy_n = std::min(total, cap);
    for (int i = 0; i < copy_n; ++i) {
        ids[i] = st.phone_stock_ids[static_cast<size_t>(i)];
        flags[i] = (static_cast<size_t>(i) < st.phone_stock_flags.size())
                       ? st.phone_stock_flags[static_cast<size_t>(i)]
                       : 0u;
    }
    return total;
}

VH_API int phoneHomeGeneration(void)
{
    if (!ensure_phone_watching())
        return -1;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    return st.phone_home_gen;
}

VH_API uint32_t phoneFocusedApp(void)
{
    if (!ensure_phone_watching())
        return 0u;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    return st.phone_last_focused;
}

namespace {

bool fetch_phone_messages(std::vector<vise_gameui_phone_message_v1>& rows)
{
    rows.clear();
    if (!script_context())
        return false;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, phone_messages))
        return false;
    uint32_t count = 0u;
    const vise_status_t st1 = api.phone_messages(api.ctx, nullptr, 0u, &count);
    if (st1 != VISE_OK && st1 != VISE_ERR_OUT_OF_MEMORY)
        return false;
    if (count == 0u)
        return true;
    try {
        rows.resize(count);
    } catch (...) {
        return false;
    }
    uint32_t written = 0u;
    const vise_status_t st2 = api.phone_messages(api.ctx, rows.data(), count, &written);
    if (st2 != VISE_OK)
        return false;
    rows.resize(std::min(written, count));
    return true;
}

} // namespace

VH_API int phoneThreads(VhPhoneThread* out, int cap)
{
    if (cap < 0 || (cap > 0 && !out))
        return -1;
    std::vector<vise_gameui_phone_message_v1> rows;
    if (!fetch_phone_messages(rows))
        return -1;
    try {
        struct Agg {
            uint32_t thread = 0u;
            int messages = 0;
            uint32_t newest = 0u;
            uint32_t max_slot = 0u;
            bool has_slot = false;
            int unread = 0;
        };
        std::unordered_map<uint32_t, Agg> by_thread;
        for (const auto& row : rows) {
            if (row.thread_hash == 0u || row.message_hash == 0u)
                continue;
            auto& agg = by_thread[row.thread_hash];
            agg.thread = row.thread_hash;
            ++agg.messages;
            if (!agg.has_slot || row.slot >= agg.max_slot) {
                agg.has_slot = true;
                agg.max_slot = row.slot;
                agg.newest = row.message_hash;
            }
            if ((row.state & 0xFF000u) == 0x1000u)
                ++agg.unread;
        }
        std::vector<Agg> sorted;
        sorted.reserve(by_thread.size());
        for (auto& pair : by_thread)
            sorted.push_back(pair.second);
        std::sort(sorted.begin(), sorted.end(), [](const Agg& a, const Agg& b) {
            return a.max_slot != b.max_slot ? a.max_slot > b.max_slot : a.thread < b.thread;
        });
        const int total = static_cast<int>(sorted.size());
        const int copy_n = std::min(total, cap);
        for (int i = 0; i < copy_n; ++i) {
            out[i] = VhPhoneThread{sorted[static_cast<size_t>(i)].thread,
                                   sorted[static_cast<size_t>(i)].messages,
                                   sorted[static_cast<size_t>(i)].newest,
                                   sorted[static_cast<size_t>(i)].unread};
        }
        return total;
    } catch (...) {
        return -1;
    }
}

VH_API int phoneMessages(uint32_t thread, uint32_t* out, int cap)
{
    if (thread == 0u || cap < 0 || (cap > 0 && !out))
        return -1;
    std::vector<vise_gameui_phone_message_v1> rows;
    if (!fetch_phone_messages(rows))
        return -1;
    try {
        std::vector<vise_gameui_phone_message_v1> matching;
        for (const auto& row : rows) {
            if (row.thread_hash == thread && row.message_hash != 0u)
                matching.push_back(row);
        }
        if (matching.empty())
            return -1;
        std::sort(matching.begin(), matching.end(),
                  [](const vise_gameui_phone_message_v1& a, const vise_gameui_phone_message_v1& b) {
                      return a.slot < b.slot;
                  });
        const int total = static_cast<int>(matching.size());
        const int copy_n = std::min(total, cap);
        for (int i = 0; i < copy_n; ++i)
            out[i] = matching[static_cast<size_t>(i)].message_hash;
        return total;
    } catch (...) {
        return -1;
    }
}

VH_API int phoneMessageState(uint32_t message)
{
    if (message == 0u)
        return -1;
    std::vector<vise_gameui_phone_message_v1> rows;
    if (!fetch_phone_messages(rows))
        return -1;
    for (const auto& row : rows) {
        if (row.message_hash == message)
            return static_cast<int>(row.state);
    }
    return -1;
}

// ---- Pause menu rows (0.28.1 / 0.29.2) -------------------------------------

VH_API int pauseRowAdd(const char* label, const char* text, VhPauseRowFn fn, void* ctx)
{
    if (!valid_text(label, 127u))
        return 0;
    if (text && !valid_text(text, 511u, true))
        return 0;

    const vise_host_api_v1* host = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        host = rt.host;
    }
    const HMODULE owner = caller_owner(_ReturnAddress());

    try {
        auto& st = ext030_state();
        int new_id = 0;
        {
            std::scoped_lock lock(st.mutex);
            if (st.pause_rows.size() >= kMaxPauseRows || st.next_pause_row_id == INT_MAX)
                return 0;
            new_id = st.next_pause_row_id++;
            PauseRowRec rec{};
            rec.id = new_id;
            rec.label = label;
            rec.text = text ? text : "";
            rec.fn = fn;
            rec.ctx = ctx;
            rec.owner = owner;
            st.pause_rows.push_back(std::move(rec));
        }

        bool registered = false;
        vise_handle_t handle{};
        if (host &&
            host->size >= offsetof(vise_host_api_v1, register_pause_entry) +
                              sizeof(host->register_pause_entry) &&
            host->register_pause_entry) {
            vise_pause_entry_desc_v1 desc{};
            desc.size = VISE_PAUSE_ENTRY_DESC_V15_SIZE;
            desc.flags = VISE_PAUSE_ENTRY_FLAG_TOP_LEVEL;
            desc.label = {label, std::strlen(label)};
            desc.on_select = &vh_pause_row_on_select;
            desc.user = reinterpret_cast<void*>(static_cast<intptr_t>(new_id));
            if (host->register_pause_entry(host->ctx, &desc, &handle) == VISE_OK &&
                vise_handle_valid(handle)) {
                registered = true;
                std::scoped_lock lock(st.mutex);
                const auto it = std::ranges::find_if(st.pause_rows, [new_id](const PauseRowRec& r) {
                    return r.id == new_id;
                });
                if (it != st.pause_rows.end())
                    it->vise_handle = handle;
            }
        }

        if (!registered) {
            vise_gameui_api_v1 api{};
            if (ui_api(api) && VH_UI_HAS(api, pause_row_add) && api.available) {
                if (script_context()) {
                    uint32_t ui_id = 0u;
                    if (api.pause_row_add(api.ctx, label, &ui_id) == VISE_OK && ui_id != 0u) {
                        registered = true;
                        std::scoped_lock lock(st.mutex);
                        const auto it = std::ranges::find_if(st.pause_rows, [new_id](const PauseRowRec& r) {
                            return r.id == new_id;
                        });
                        if (it != st.pause_rows.end())
                            it->ui_row_id = ui_id;
                    }
                } else {
                    registered = true;
                    std::scoped_lock lock(st.mutex);
                    const auto it = std::ranges::find_if(st.pause_rows, [new_id](const PauseRowRec& r) {
                        return r.id == new_id;
                    });
                    if (it != st.pause_rows.end())
                        it->pending_ui_add = true;
                }
            }
        }

        if (!registered) {
            std::scoped_lock lock(st.mutex);
            std::erase_if(st.pause_rows, [new_id](const PauseRowRec& r) { return r.id == new_id; });
            return 0;
        }
        return new_id;
    } catch (...) {
        return 0;
    }
}

VH_API BOOL pauseRowRemove(int id)
{
    if (id <= 0)
        return FALSE;
    vise_handle_t handle{};
    uint32_t ui_id = 0u;
    uint64_t page_handle = 0u;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.pause_rows, [id](const PauseRowRec& r) {
            return r.id == id;
        });
        if (it == st.pause_rows.end())
            return FALSE;
        handle = it->vise_handle;
        ui_id = it->ui_row_id;
        page_handle = it->page_handle;
        st.pause_rows.erase(it);
    }

    const vise_host_api_v1* host = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        host = rt.host;
    }
    if (vise_handle_valid(handle) && host &&
        host->size >= offsetof(vise_host_api_v1, unregister_pause_entry) +
                          sizeof(host->unregister_pause_entry) &&
        host->unregister_pause_entry) {
        (void)host->unregister_pause_entry(host->ctx, handle);
    }
    if (page_handle != 0u || ui_id != 0u) {
        if (script_context()) {
            vise_gameui_api_v1 api{};
            if (ui_api(api)) {
                if (page_handle != 0u && VH_UI_HAS(api, page_close))
                    (void)api.page_close(api.ctx, page_handle);
                if (ui_id != 0u && VH_UI_HAS(api, pause_row_remove))
                    (void)api.pause_row_remove(api.ctx, ui_id);
            }
        } else {
            auto& st = ext030_state();
            std::scoped_lock lock(st.mutex);
            if (page_handle != 0u)
                st.pending_page_closes.push_back(page_handle);
            if (ui_id != 0u)
                st.pending_pause_ui_removes.push_back(ui_id);
        }
    }
    return TRUE;
}

VH_API BOOL pauseRowInfo(int id, VhPauseRowInfo* out)
{
    if (!out || id <= 0)
        return FALSE;
    *out = {};
    uint64_t query_handle = 0u;
    bool registered = false;
    int opened = 0;
    bool page_open = false;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.pause_rows, [id](const PauseRowRec& r) {
            return r.id == id;
        });
        if (it == st.pause_rows.end())
            return FALSE;
        const uint64_t packed_handle =
            (static_cast<uint64_t>(it->vise_handle.generation) << 32u) |
            static_cast<uint64_t>(it->vise_handle.id);
        query_handle = vise_handle_valid(it->vise_handle) ? packed_handle : it->ui_row_id;
        registered = query_handle != 0u;
        opened = it->opened;
        page_open = (it->page_handle != 0u || it->open_page_requested);
    }
    const vise_vh_compat_services_v1 svc = snapshot_services();
    int ready = registered ? 1 : 0;
    int in_list = registered ? 1 : 0;
    int focused = 0;
    if (VH_SVC_HAS(svc, pause_row_state)) {
        ready = 0;
        in_list = 0;
        focused = 0;
        (void)svc.pause_row_state(svc.ctx, query_handle, &ready, &in_list, &focused);
    }
    out->ready = ready;
    out->inList = in_list;
    out->focused = focused;
    out->opened = opened;
    out->pageOpen = page_open ? 1 : 0;
    return TRUE;
}

VH_API BOOL pauseRowPass(int id, BOOL pass)
{
    if (id <= 0)
        return FALSE;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    const auto it = std::ranges::find_if(st.pause_rows, [id](const PauseRowRec& r) {
        return r.id == id;
    });
    if (it == st.pause_rows.end())
        return FALSE;
    it->pass = (pass != FALSE);
    return TRUE;
}

// ---- Alert pages (0.29.2) --------------------------------------------------

VH_API int alertOpen(const char* heading, const char* body, const char* buttons)
{
    if (!script_context() || !valid_text(heading, 127u) || !valid_alert_body(body, 4095u))
        return 0;
    std::vector<std::string> parsed_btns;
    try {
        if (!parse_alert_buttons(buttons, parsed_btns))
            return 0;
    } catch (...) {
        return 0;
    }
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, page_show) ||
        !VH_UI_HAS(api, page_poll) || !VH_UI_HAS(api, page_close)) {
        return 0;
    }

    auto& st = ext030_state();
    {
        std::scoped_lock lock(st.mutex);
        if (st.alerts.size() >= kMaxAlerts) {
            // Recycle oldest page that a press closed and alertPoll has already read.
            auto victim = st.alerts.end();
            for (auto it = st.alerts.begin(); it != st.alerts.end(); ++it) {
                if (!it->held && it->unread_press == 0) {
                    if (victim == st.alerts.end() || it->order < victim->order)
                        victim = it;
                }
            }
            if (victim == st.alerts.end())
                return 0;
            st.alerts.erase(victim);
        }
    }

    const char* btn_ptrs[4]{};
    for (size_t i = 0; i < parsed_btns.size(); ++i)
        btn_ptrs[i] = parsed_btns[i].c_str();

    uint64_t handle = 0u;
    if (api.page_show(api.ctx, heading, body, btn_ptrs,
                      static_cast<uint32_t>(parsed_btns.size()), 0u, 0u, &handle) != VISE_OK ||
        handle == 0u) {
        return 0;
    }

    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        std::scoped_lock lock(st.mutex);
        if (st.next_alert_id == INT_MAX) {
            (void)api.page_close(api.ctx, handle);
            return 0;
        }
        const int id = st.next_alert_id++;
        st.alerts.push_back(AlertRec{
            id, owner, std::string(heading), std::string(body), std::move(parsed_btns),
            handle, true, 0, st.next_alert_order++});
        return id;
    } catch (...) {
        (void)api.page_close(api.ctx, handle);
        return 0;
    }
}

VH_API BOOL alertUpdate(int id, const char* heading, const char* body, const char* buttons)
{
    if (!script_context() || id <= 0 || !valid_alert_body(body, 4095u))
        return FALSE;
    if (heading && !valid_text(heading, 127u))
        return FALSE;
    std::vector<std::string> new_btns;
    if (buttons) {
        try {
            if (!parse_alert_buttons(buttons, new_btns))
                return FALSE;
        } catch (...) {
            return FALSE;
        }
    }
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, page_show))
        return FALSE;

    auto& st = ext030_state();
    std::string eff_heading;
    std::vector<std::string> eff_btns;
    uint64_t cur_handle = 0u;
    bool cur_held = false;
    {
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.alerts, [id](const AlertRec& a) { return a.id == id; });
        if (it == st.alerts.end())
            return FALSE;
        eff_heading = heading ? std::string(heading) : it->heading;
        eff_btns = buttons ? new_btns : it->buttons;
        cur_handle = it->handle;
        cur_held = it->held;
    }

    const char* btn_ptrs[4]{};
    for (size_t i = 0; i < eff_btns.size(); ++i)
        btn_ptrs[i] = eff_btns[i].c_str();

    uint64_t updated_handle = cur_handle;
    bool ok = false;
    if (cur_held && cur_handle != 0u) {
        if (buttons && VH_UI_HAS(api, page_update_buttons)) {
            ok = api.page_update_buttons(api.ctx, cur_handle, eff_heading.c_str(), body,
                                         btn_ptrs, static_cast<uint32_t>(eff_btns.size())) == VISE_OK;
        } else if (!buttons && VH_UI_HAS(api, page_update)) {
            ok = api.page_update(api.ctx, cur_handle, eff_heading.c_str(), body) == VISE_OK;
        } else {
            if (VH_UI_HAS(api, page_close))
                (void)api.page_close(api.ctx, cur_handle);
            updated_handle = 0u;
            ok = api.page_show(api.ctx, eff_heading.c_str(), body, btn_ptrs,
                               static_cast<uint32_t>(eff_btns.size()), 0u, 0u, &updated_handle) == VISE_OK &&
                 updated_handle != 0u;
        }
    } else {
        updated_handle = 0u;
        ok = api.page_show(api.ctx, eff_heading.c_str(), body, btn_ptrs,
                           static_cast<uint32_t>(eff_btns.size()), 0u, 0u, &updated_handle) == VISE_OK &&
             updated_handle != 0u;
    }
    if (!ok)
        return FALSE;

    try {
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.alerts, [id](const AlertRec& a) { return a.id == id; });
        if (it == st.alerts.end())
            return FALSE;
        it->heading = std::move(eff_heading);
        it->body = body;
        it->buttons = std::move(eff_btns);
        it->handle = updated_handle;
        it->held = true;
        it->unread_press = 0;
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

namespace {

void poll_single_alert(int id) noexcept
{
    if (!script_context())
        return;
    uint64_t handle = 0u;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.alerts, [id](const AlertRec& a) { return a.id == id; });
        if (it == st.alerts.end() || !it->held || it->handle == 0u)
            return;
        handle = it->handle;
    }
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, page_poll))
        return;
    int32_t slot = 0;
    if (api.page_poll(api.ctx, handle, &slot) == VISE_OK && slot > 0) {
        if (VH_UI_HAS(api, page_close))
            (void)api.page_close(api.ctx, handle);
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.alerts, [id](const AlertRec& a) { return a.id == id; });
        if (it != st.alerts.end() && it->handle == handle) {
            it->handle = 0u;
            it->held = false;
            it->unread_press = slot;
        }
    }
}

} // namespace

VH_API int alertPoll(int id)
{
    if (id <= 0)
        return -1;
    poll_single_alert(id);
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    const auto it = std::ranges::find_if(st.alerts, [id](const AlertRec& a) { return a.id == id; });
    if (it == st.alerts.end())
        return -1;
    const int press = it->unread_press;
    it->unread_press = 0;
    return press;
}

VH_API int alertState(int id)
{
    if (id <= 0)
        return -1;
    poll_single_alert(id);
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    const auto it = std::ranges::find_if(st.alerts, [id](const AlertRec& a) { return a.id == id; });
    if (it == st.alerts.end())
        return -1;
    return (it->held ? 1 : 0) | (it->unread_press != 0 ? 2 : 0);
}

VH_API BOOL alertClose(int id)
{
    if (id <= 0)
        return FALSE;
    uint64_t handle = 0u;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.alerts, [id](const AlertRec& a) { return a.id == id; });
        if (it == st.alerts.end())
            return FALSE;
        if (it->held && it->handle != 0u)
            handle = it->handle;
        st.alerts.erase(it);
    }
    if (handle != 0u) {
        if (script_context()) {
            vise_gameui_api_v1 api{};
            if (ui_api(api) && VH_UI_HAS(api, page_close))
                (void)api.page_close(api.ctx, handle);
        } else {
            auto& st = ext030_state();
            std::scoped_lock lock(st.mutex);
            st.pending_page_closes.push_back(handle);
        }
    }
    return TRUE;
}

// ---- Settings sections & rows (0.29.2) -------------------------------------

VH_API int settingsSectionAdd(const char* label)
{
    if (!valid_text(label, 63u))
        return 0;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, settings_section_add))
        return 0;

    auto& st = ext030_state();
    {
        std::scoped_lock lock(st.mutex);
        if (st.settings_sections.size() >= kMaxSettingsSections ||
            st.next_settings_section_id == INT_MAX) {
            return 0;
        }
    }

    uint32_t vise_id = 0u;
    bool pending = false;
    if (script_context()) {
        if (api.settings_section_add(api.ctx, label, &vise_id) != VISE_OK || vise_id == 0u)
            return 0;
    } else {
        pending = true;
    }

    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        std::scoped_lock lock(st.mutex);
        if (st.settings_sections.size() >= kMaxSettingsSections ||
            st.next_settings_section_id == INT_MAX) {
            if (vise_id != 0u && VH_UI_HAS(api, settings_section_remove))
                (void)api.settings_section_remove(api.ctx, vise_id);
            return 0;
        }
        const int id = st.next_settings_section_id++;
        st.settings_sections.push_back(SettingsSectionRec{id, std::string(label), vise_id, pending, owner});
        return id;
    } catch (...) {
        if (vise_id != 0u && VH_UI_HAS(api, settings_section_remove))
            (void)api.settings_section_remove(api.ctx, vise_id);
        return 0;
    }
}

VH_API BOOL settingsSectionRemove(int id)
{
    if (id <= 0)
        return FALSE;
    uint32_t vise_sec_id = 0u;
    std::vector<uint32_t> vise_row_ids;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto sec = std::ranges::find_if(st.settings_sections, [id](const SettingsSectionRec& s) {
            return s.id == id;
        });
        if (sec == st.settings_sections.end())
            return FALSE;
        vise_sec_id = sec->vise_id;
        st.settings_sections.erase(sec);
        for (auto it = st.settings_rows.begin(); it != st.settings_rows.end();) {
            if (it->section_id == id) {
                if (it->vise_id != 0u)
                    vise_row_ids.push_back(it->vise_id);
                it = st.settings_rows.erase(it);
            } else {
                ++it;
            }
        }
    }
    if (script_context()) {
        vise_gameui_api_v1 api{};
        if (ui_api(api)) {
            if (VH_UI_HAS(api, settings_row_remove)) {
                for (uint32_t rid : vise_row_ids)
                    (void)api.settings_row_remove(api.ctx, rid);
            }
            if (vise_sec_id != 0u && VH_UI_HAS(api, settings_section_remove))
                (void)api.settings_section_remove(api.ctx, vise_sec_id);
        }
    } else {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.pending_settings_row_removes.insert(st.pending_settings_row_removes.end(),
                                               vise_row_ids.begin(), vise_row_ids.end());
        if (vise_sec_id != 0u)
            st.pending_settings_sec_removes.push_back(vise_sec_id);
    }
    return TRUE;
}

VH_API int settingsRowAdd(int section, const char* label, VhSettingsRowFn fn, void* ctx)
{
    if (section <= 0 || !valid_text(label, 63u))
        return 0;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, settings_row_add))
        return 0;

    auto& st = ext030_state();
    uint32_t vise_sec_id = 0u;
    bool sec_pending = false;
    {
        std::scoped_lock lock(st.mutex);
        if (st.settings_rows.size() >= kMaxSettingsRows || st.next_settings_row_id == INT_MAX)
            return 0;
        const auto sec = std::ranges::find_if(st.settings_sections, [section](const SettingsSectionRec& s) {
            return s.id == section;
        });
        if (sec == st.settings_sections.end())
            return 0;
        vise_sec_id = sec->vise_id;
        sec_pending = sec->pending_add;
    }

    uint32_t vise_row_id = 0u;
    bool row_pending = false;
    if (script_context() && vise_sec_id != 0u) {
        if (api.settings_row_add(api.ctx, vise_sec_id, label, &vise_row_id) != VISE_OK || vise_row_id == 0u)
            return 0;
    } else if (vise_sec_id != 0u || sec_pending) {
        row_pending = true;
    } else {
        return 0;
    }

    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        std::scoped_lock lock(st.mutex);
        if (st.settings_rows.size() >= kMaxSettingsRows || st.next_settings_row_id == INT_MAX) {
            if (vise_row_id != 0u && VH_UI_HAS(api, settings_row_remove))
                (void)api.settings_row_remove(api.ctx, vise_row_id);
            return 0;
        }
        const int id = st.next_settings_row_id++;
        st.settings_rows.push_back(SettingsRowRec{
            id, section, std::string(label), fn, ctx, vise_row_id, row_pending, owner});
        return id;
    } catch (...) {
        if (vise_row_id != 0u && VH_UI_HAS(api, settings_row_remove))
            (void)api.settings_row_remove(api.ctx, vise_row_id);
        return 0;
    }
}

VH_API BOOL settingsRowRemove(int id)
{
    if (id <= 0)
        return FALSE;
    uint32_t vise_row_id = 0u;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.settings_rows, [id](const SettingsRowRec& r) {
            return r.id == id;
        });
        if (it == st.settings_rows.end())
            return FALSE;
        vise_row_id = it->vise_id;
        st.settings_rows.erase(it);
    }
    if (vise_row_id != 0u) {
        if (script_context()) {
            vise_gameui_api_v1 api{};
            if (ui_api(api) && VH_UI_HAS(api, settings_row_remove))
                (void)api.settings_row_remove(api.ctx, vise_row_id);
        } else {
            auto& st = ext030_state();
            std::scoped_lock lock(st.mutex);
            st.pending_settings_row_removes.push_back(vise_row_id);
        }
    }
    return TRUE;
}

// ---- Item info, prices, wardrobe & weapon wheel (0.29.2) -------------------

VH_API BOOL itemInfoAdd(uint32_t newKey, uint32_t cloneKey)
{
    if (!script_context() || newKey == 0u || cloneKey == 0u)
        return FALSE;
    const vise_vh_compat_services_v1 svc = snapshot_services();
    if (!VH_SVC_HAS(svc, item_info_add))
        return FALSE;
    if (svc.item_info_add(svc.ctx, newKey, cloneKey) == 0)
        return FALSE;
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.added_item_infos[newKey] = owner;
    } catch (...) {
    }
    return TRUE;
}

VH_API BOOL itemInfoRemove(uint32_t key)
{
    if (!script_context() || key == 0u)
        return FALSE;
    const vise_vh_compat_services_v1 svc = snapshot_services();
    if (!VH_SVC_HAS(svc, item_info_remove))
        return FALSE;
    if (svc.item_info_remove(svc.ctx, key) == 0)
        return FALSE;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    st.added_item_infos.erase(key);
    return TRUE;
}

VH_API BOOL itemInfoHas(uint32_t key)
{
    if (!script_context() || key == 0u)
        return FALSE;
    const vise_vh_compat_services_v1 svc = snapshot_services();
    if (!VH_SVC_HAS(svc, item_info_has))
        return FALSE;
    return svc.item_info_has(svc.ctx, key) == 1 ? TRUE : FALSE;
}

VH_API BOOL itemPriceAdd(uint32_t item, uint32_t like)
{
    if (!script_context() || item == 0u || like == 0u)
        return FALSE;
    const vise_vh_compat_services_v1 svc = snapshot_services();
    if (!VH_SVC_HAS(svc, item_price_add))
        return FALSE;
    if (svc.item_price_add(svc.ctx, item, like) == 0)
        return FALSE;
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.added_item_prices[item] = owner;
    } catch (...) {
    }
    return TRUE;
}

VH_API BOOL itemPriceRemove(uint32_t item)
{
    if (!script_context() || item == 0u)
        return FALSE;
    const vise_vh_compat_services_v1 svc = snapshot_services();
    if (!VH_SVC_HAS(svc, item_price_remove))
        return FALSE;
    if (svc.item_price_remove(svc.ctx, item) == 0)
        return FALSE;
    auto& st = ext030_state();
    std::scoped_lock lock(st.mutex);
    st.added_item_prices.erase(item);
    return TRUE;
}

VH_API BOOL itemPriceHas(uint32_t item)
{
    if (!script_context() || item == 0u)
        return FALSE;
    const vise_vh_compat_services_v1 svc = snapshot_services();
    if (!VH_SVC_HAS(svc, item_price_has))
        return FALSE;
    return svc.item_price_has(svc.ctx, item) == 1 ? TRUE : FALSE;
}

VH_API int wardrobeItems(Ped ped, uint32_t* out, int cap)
{
    if (!script_context() || !ped.valid() || cap < 0 || (cap > 0 && !out))
        return -1;
    const vise_vh_compat_services_v1 svc = snapshot_services();
    if (!VH_SVC_HAS(svc, wardrobe_items))
        return -1;
    if (nativeExists(vise::natives::PLAYER::PLAYER_PED_ID)) {
        const Ped player = local_player_ped();
        if (!player.valid() || player.a != ped.a || player.b != ped.b)
            return -1;
    }
    return svc.wardrobe_items(svc.ctx, out, cap);
}

VH_API BOOL wheelItemAdd(uint32_t key)
{
    if (key == 0u)
        return FALSE;
    bool on_fiber = false;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        on_fiber = on_script_fiber(rt);
    }
    if (!on_fiber || !nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) ||
        !nativeExists(vise::natives::WEAPON::HAS_PED_GOT_WEAPON)) {
        return FALSE;
    }
    const Ped ped = local_player_ped();
    if (!ped.valid())
        return FALSE;

    const bool preexisting = ped_has_weapon_key(ped, key);
    if (!preexisting) {
        const uint32_t prev = nativeExists(vise::natives::WEAPON::GET_SELECTED_PED_WEAPON)
                                  ? ped_selected_weapon_key(ped)
                                  : 0u;
        if (!give_wheel_item_to_ped(ped, key, true))
            return FALSE;
        if (prev != 0u && prev != key)
            ped_select_weapon_key(ped, prev);
    }

    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.wheel_items, [key](const WheelItemRec& w) {
            return w.key == key;
        });
        if (it == st.wheel_items.end()) {
            st.wheel_items.push_back(WheelItemRec{key, preexisting, owner, 0u, false});
        } else {
            it->missing_since_ms = 0u;
        }
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

VH_API BOOL wheelItemRemove(uint32_t key)
{
    if (!script_context() || key == 0u)
        return FALSE;
    bool on_fiber = false;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        on_fiber = on_script_fiber(rt);
    }
    bool preexisting = false;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.wheel_items, [key](const WheelItemRec& w) {
            return w.key == key;
        });
        if (it == st.wheel_items.end())
            return FALSE;
        preexisting = it->preexisting;
        st.wheel_items.erase(it);
    }
    if (preexisting)
        return TRUE;
    if (!nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) ||
        !nativeExists(vise::natives::WEAPON::HAS_PED_GOT_WEAPON)) {
        return FALSE;
    }
    const Ped ped = local_player_ped();
    if (!ped.valid())
        return FALSE;
    if (remove_weapon_key_from_ped(ped, key))
        return TRUE;
    if (!on_fiber) {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        st.pending_wheel_removals.push_back(key);
    }
    return FALSE;
}

VH_API BOOL wheelItemHas(uint32_t key)
{
    if (!script_context() || key == 0u ||
        !nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) ||
        !nativeExists(vise::natives::WEAPON::HAS_PED_GOT_WEAPON)) {
        return FALSE;
    }
    const Ped ped = local_player_ped();
    return ped.valid() && ped_has_weapon_key(ped, key) ? TRUE : FALSE;
}

// ---- Styled text, gradients & clip rectangles (0.21.0 / 0.24.0) ------------

VH_API int textStyleCreate(const VhTextStyle* style)
{
    if (!style || style->size < 8u)
        return -1;
    VhTextStyle copy{};
    const size_t copy_bytes = std::min<size_t>(style->size, sizeof(VhTextStyle));
    std::memcpy(&copy, style, copy_bytes);
    vise::compat::ViceHookTextStyle norm{};
    norm.font = copy.font;
    norm.text_size = copy.textSize;
    norm.rgba = copy.rgba;
    norm.rgba_bottom = copy.rgbaBottom;
    norm.outline = copy.outline;
    norm.outline_rgba = copy.outlineRgba;
    norm.shadow_x = copy.shadowX;
    norm.shadow_y = copy.shadowY;
    norm.shadow_blur = copy.shadowBlur;
    norm.shadow_rgba = copy.shadowRgba;
    norm.tracking = copy.tracking;
    norm.no_kerning = copy.noKerning;
    norm.align = copy.align;
    norm.fit = copy.fit;
    norm.line_spacing = copy.lineSpacing;
    return vise::compat::vicehook_create_text_style(norm);
}

VH_API void drawTextStyled(const char* utf8, float x, float y, float w, float h, int style)
{
    if (!utf8 || utf8[0] == '\0' || style < 0)
        return;
    vise::compat::ViceHookTextStyle desc{};
    if (!vise::compat::vicehook_get_text_style(style, desc))
        return;
    const uint32_t fallback_rgba = (desc.rgba & 0xFFu) != 0u ? desc.rgba : desc.rgba_bottom;
    if (layer_record_text_styled(utf8, x, y, w, h, static_cast<int32_t>(style),
                                 fallback_rgba, desc.text_size, static_cast<int32_t>(desc.align))) {
        return;
    }
    runtime().overlay.add_text_styled(utf8, x, y, w, h, static_cast<int32_t>(style),
                                      fallback_rgba, desc.text_size, static_cast<int32_t>(desc.align));
}

VH_API void drawGradient(float x, float y, float w, float h, uint32_t from, uint32_t to,
                         int across, float radius, float line)
{
    if (layer_record_gradient(x, y, w, h, from, to, across, radius, line))
        return;
    runtime().overlay.add_gradient(x, y, w, h, from, to, across, radius, line);
}

VH_API void clipBegin(float x, float y, float w, float h)
{
    if (layer_record_clip(x, y, w, h, false))
        return;
    runtime().overlay.begin_clip(x, y, w, h);
}

VH_API void clipEnd(void)
{
    if (layer_record_clip(0.0f, 0.0f, 0.0f, 0.0f, true))
        return;
    runtime().overlay.end_clip();
}

// ---- Entity pool capacity & per-script spawn counts (0.21.0 / 0.22.0) ------

VH_API BOOL poolCapacity(int kind, int* used, int* max)
{
    if (used) *used = 0;
    if (max) *max = 0;
    if (kind < VH_WORLD_PEDS || kind > VH_WORLD_OBJECTS)
        return FALSE;
    if (!nativeExists(vise::core::pool_get_capacity_hash) ||
        !nativeExists(vise::core::pool_get_count_hash)) {
        return FALSE;
    }

    auto& st = ext030_state();
    const bool on_script = script_context();
    if (!on_script) {
        std::scoped_lock lock(st.mutex);
        st.pool_requests |= 1u << kind;
        const auto& cached = st.pool_cache[static_cast<size_t>(kind)];
        if (cached.valid && cached.capacity > 0) {
            if (used) *used = cached.used;
            if (max) *max = cached.capacity;
            return TRUE;
        }
        return FALSE;
    }

    vise_native_ctx_v1 cap_call{};
    vise_native_ctx_v1 cnt_call{};
    if (!invoke_game_ctx(vise::core::pool_get_capacity_hash,
                         {static_cast<uint64_t>(static_cast<uint32_t>(kind))}, cap_call) ||
        cap_call.return_count == 0u ||
        !invoke_game_ctx(vise::core::pool_get_count_hash,
                         {static_cast<uint64_t>(static_cast<uint32_t>(kind))}, cnt_call) ||
        cnt_call.return_count == 0u) {
        return FALSE;
    }
    const int max_val = static_cast<int>(static_cast<int32_t>(cap_call.returns[0]));
    const int used_val = static_cast<int>(static_cast<int32_t>(cnt_call.returns[0]));
    if (max_val <= 0 || used_val < 0)
        return FALSE;

    {
        std::scoped_lock lock(st.mutex);
        st.pool_cache[static_cast<size_t>(kind)] = PoolCacheEntry{true, used_val, max_val};
        st.pool_requests &= ~(1u << kind);
    }
    if (used) *used = used_val;
    if (max) *max = max_val;
    return TRUE;
}

namespace {

int script_spawn_limit_for_kind(int kind) noexcept
{
    switch (kind) {
    case VH_WORLD_PEDS:
        return 120;
    case VH_WORLD_VEHICLES:
        return 98;
    case VH_WORLD_OBJECTS:
        return 0;
    default:
        return 0;
    }
}

uint32_t query_entity_script_thread(Entity e) noexcept
{
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::ENTITY::GET_ENTITY_SCRIPT, {e.a, e.b}, call) ||
        call.return_count == 0u) {
        return 0u;
    }
    return static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
}

uint32_t query_current_script_thread() noexcept
{
    if (!nativeExists(vise::natives::SCRIPT::GET_ID_OF_THIS_THREAD))
        return 0u;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::SCRIPT::GET_ID_OF_THIS_THREAD, {}, call) ||
        call.return_count == 0u) {
        return 0u;
    }
    return static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
}

uint32_t query_script_name_hash_by_thread(uint32_t thread_id, uint32_t my_thread) noexcept
{
    if (thread_id == 0u)
        return 0u;
    if (nativeExists(vise::natives::SCRIPT::GET_NAME_OF_SCRIPT_WITH_THIS_ID)) {
        vise_native_ctx_v1 call{};
        if (invoke_game_ctx(vise::natives::SCRIPT::GET_NAME_OF_SCRIPT_WITH_THIS_ID,
                            {static_cast<uint64_t>(thread_id)}, call) &&
            call.return_count > 0u) {
            const uint32_t hash = static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
            if (hash != 0u)
                return hash;
        }
    }
    if (my_thread != 0u && thread_id == my_thread &&
        nativeExists(vise::natives::SCRIPT::GET_HASH_OF_THIS_SCRIPT_NAME)) {
        vise_native_ctx_v1 call{};
        if (invoke_game_ctx(vise::natives::SCRIPT::GET_HASH_OF_THIS_SCRIPT_NAME, {}, call) &&
            call.return_count > 0u) {
            return static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
        }
    }
    return 0u;
}

} // namespace

VH_API BOOL scriptSpawnCount(int kind, int* count, int* limit)
{
    if (count) *count = 0;
    if (limit) *limit = 0;
    if (!script_context() || kind < VH_WORLD_PEDS || kind > VH_WORLD_OBJECTS)
        return FALSE;
    if (!nativeExists(vise::core::pool_snapshot_hash) ||
        !nativeExists(vise::core::pool_snapshot_at_hash)) {
        return FALSE;
    }

    const bool has_get_script = nativeExists(vise::natives::ENTITY::GET_ENTITY_SCRIPT);
    const bool has_belongs = nativeExists(vise::natives::ENTITY::DOES_ENTITY_BELONG_TO_THIS_SCRIPT);
    const uint32_t my_tid = has_get_script ? query_current_script_thread() : 0u;
    const bool use_tid = has_get_script && my_tid != 0u;
    if (!use_tid && !has_belongs)
        return FALSE;

    vise_native_ctx_v1 snap{};
    if (!invoke_game_ctx(vise::core::pool_snapshot_hash,
                         {static_cast<uint64_t>(static_cast<uint32_t>(kind))}, snap) ||
        snap.return_count == 0u) {
        return FALSE;
    }
    const int total = static_cast<int>(static_cast<int32_t>(snap.returns[0]));
    if (total < 0)
        return FALSE;

    int owned = 0;
    for (int i = 0; i < total; ++i) {
        vise_native_ctx_v1 item{};
        if (!invoke_game_ctx(vise::core::pool_snapshot_at_hash,
                             {static_cast<uint64_t>(static_cast<uint32_t>(kind)),
                              static_cast<uint64_t>(static_cast<uint32_t>(i))}, item) ||
            item.return_count < 2u) {
            continue;
        }
        const Entity ent{item.returns[0], item.returns[1]};
        if (!ent.valid())
            continue;
        if (use_tid) {
            if (query_entity_script_thread(ent) == my_tid)
                ++owned;
        } else if (invoke_bool(vise::natives::ENTITY::DOES_ENTITY_BELONG_TO_THIS_SCRIPT,
                               {ent.a, ent.b})) {
            ++owned;
        }
    }
    if (count) *count = owned;
    if (limit) *limit = script_spawn_limit_for_kind(kind);
    return TRUE;
}

VH_API int scriptSpawnCounts(VhScriptSpawns* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return -1;
    if (!nativeExists(vise::core::pool_snapshot_hash) ||
        !nativeExists(vise::core::pool_snapshot_at_hash) ||
        !nativeExists(vise::natives::ENTITY::GET_ENTITY_SCRIPT)) {
        return -1;
    }

    try {
        struct Counts {
            int vehicles = 0;
            int peds = 0;
            int objects = 0;
        };
        std::unordered_map<uint32_t, Counts> by_thread;

        for (int kind = VH_WORLD_PEDS; kind <= VH_WORLD_OBJECTS; ++kind) {
            vise_native_ctx_v1 snap{};
            if (!invoke_game_ctx(vise::core::pool_snapshot_hash,
                                 {static_cast<uint64_t>(static_cast<uint32_t>(kind))}, snap) ||
                snap.return_count == 0u) {
                return -1;
            }
            const int total = static_cast<int>(static_cast<int32_t>(snap.returns[0]));
            if (total < 0)
                return -1;
            for (int i = 0; i < total; ++i) {
                vise_native_ctx_v1 item{};
                if (!invoke_game_ctx(vise::core::pool_snapshot_at_hash,
                                     {static_cast<uint64_t>(static_cast<uint32_t>(kind)),
                                      static_cast<uint64_t>(static_cast<uint32_t>(i))}, item) ||
                    item.return_count < 2u) {
                    continue;
                }
                const Entity ent{item.returns[0], item.returns[1]};
                if (!ent.valid())
                    continue;
                const uint32_t tid = query_entity_script_thread(ent);
                if (tid == 0u)
                    continue;
                auto& entry = by_thread[tid];
                if (kind == VH_WORLD_PEDS)
                    ++entry.peds;
                else if (kind == VH_WORLD_VEHICLES)
                    ++entry.vehicles;
                else if (kind == VH_WORLD_OBJECTS)
                    ++entry.objects;
            }
        }

        const uint32_t my_tid = query_current_script_thread();
        std::vector<VhScriptSpawns> rows;
        rows.reserve(by_thread.size());
        for (const auto& [tid, c] : by_thread) {
            rows.push_back(VhScriptSpawns{
                tid,
                query_script_name_hash_by_thread(tid, my_tid),
                c.vehicles,
                c.peds,
                c.objects,
            });
        }
        std::ranges::sort(rows, [](const VhScriptSpawns& a, const VhScriptSpawns& b) {
            return a.thread < b.thread;
        });

        const int total_rows = static_cast<int>(rows.size());
        const int write_n = std::min(total_rows, cap);
        for (int i = 0; i < write_n; ++i)
            out[i] = rows[static_cast<size_t>(i)];
        return total_rows;
    } catch (...) {
        return -1;
    }
}

// ---- Per-vehicle handling overrides (0.22.0 - 0.30.0) ----------------------

namespace {

constexpr uint32_t kViseHandlingTopSpeedHash = 0xF4AD9F47u; // joaat("fInitialDriveMaxFlatVel")

uint32_t map_vh_handling_field(uint32_t field) noexcept
{
    if (field == VH_HANDLING_TOP_SPEED)
        return kViseHandlingTopSpeedHash;
    return field;
}

} // namespace

VH_API BOOL vehicleHandlingGet(Vehicle vehicle, uint32_t field, float* out)
{
    if (!out)
        return FALSE;
    *out = 0.0f;
    if (!script_context() || !vehicle.valid() || field == 0u ||
        !nativeExists(vise::core::get_vehicle_handling_f32_hash)) {
        return FALSE;
    }
    const uint32_t mapped = map_vh_handling_field(field);
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::core::get_vehicle_handling_f32_hash,
                         {vehicle.a, vehicle.b, static_cast<uint64_t>(mapped)}, call) ||
        call.return_count < 2u || call.returns[0] == 0u) {
        return FALSE;
    }
    const float value = bits_to_f32(static_cast<uint32_t>(call.returns[1] & 0xFFFFFFFFu));
    if (!std::isfinite(value))
        return FALSE;
    *out = value;
    return TRUE;
}

VH_API BOOL vehicleHandlingSet(Vehicle vehicle, uint32_t field, float value)
{
    if (!script_context() || !vehicle.valid() || field == 0u || !std::isfinite(value) ||
        !nativeExists(vise::core::set_vehicle_handling_f32_hash)) {
        return FALSE;
    }
    const uint32_t mapped = map_vh_handling_field(field);
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::core::set_vehicle_handling_f32_hash,
                         {vehicle.a, vehicle.b, static_cast<uint64_t>(mapped),
                          static_cast<uint64_t>(f32_to_bits(value))}, call) ||
        call.return_count == 0u || call.returns[0] == 0u) {
        return FALSE;
    }
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        const bool exists = std::ranges::any_of(st.handling_vehicles, [&](const HandlingVehicleRec& r) {
            return r.a == vehicle.a && r.b == vehicle.b && r.owner == owner;
        });
        if (!exists && st.handling_vehicles.size() < 512u)
            st.handling_vehicles.push_back(HandlingVehicleRec{vehicle.a, vehicle.b, owner});
    } catch (...) {
    }
    return TRUE;
}

VH_API void vehicleHandlingReset(Vehicle vehicle)
{
    if (!script_context() || !nativeExists(vise::core::reset_vehicle_handling_hash))
        return;
    if (vehicle.valid()) {
        (void)invoke_bool(vise::core::reset_vehicle_handling_hash, {vehicle.a, vehicle.b});
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        std::erase_if(st.handling_vehicles, [&](const HandlingVehicleRec& r) {
            return r.a == vehicle.a && r.b == vehicle.b;
        });
        return;
    }
    std::vector<std::pair<uint64_t, uint64_t>> all;
    {
        auto& st = ext030_state();
        std::scoped_lock lock(st.mutex);
        for (const auto& r : st.handling_vehicles) {
            const std::pair<uint64_t, uint64_t> key{r.a, r.b};
            if (std::ranges::find(all, key) == all.end())
                all.push_back(key);
        }
        st.handling_vehicles.clear();
    }
    for (const auto& [va, vb] : all)
        (void)invoke_bool(vise::core::reset_vehicle_handling_hash, {va, vb});
}
