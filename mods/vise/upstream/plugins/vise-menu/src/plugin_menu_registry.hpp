#pragma once

#include "menu_settings.hpp"

#include <vise.h>

#include <algorithm>
#include <atomic>
#include <bit>
#include <cctype>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <functional>
#include <mutex>
#include <new>
#include <shared_mutex>
#include <sstream>
#include <string>
#include <string_view>
#include <system_error>
#include <unordered_map>
#include <utility>
#include <vector>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_MENU_EXT_ABI_MAJOR 1
#define VISE_MENU_EXT_ABI_MINOR 3

typedef uint64_t vise_menu_ext_handle_t;

typedef void (VISE_CALL *vise_menu_action_fn)(void* user);
typedef void (VISE_CALL *vise_menu_toggle_fn)(void* user, int32_t enabled);
/* Number and list rows. A list passes the chosen option's index. */
typedef void (VISE_CALL *vise_menu_int_fn)(void* user, int32_t value);
typedef void (VISE_CALL *vise_menu_float_fn)(void* user, float value);

/*
 * Append-only C11 extension vtable exported by vise-menu.asi via
 * `vise_menu_get_ext_v1()`. Allows third-party C++ .asi plugins to mount
 * custom submenus, actions, toggles, numbers, lists and headings inside vise-menu without touching
 * sdk/include/vise.h or building their own D3D11 overlay.
 */
typedef struct vise_menu_ext_v1 {
    uint32_t size;
    uint16_t abi_major;
    uint16_t abi_minor;

    vise_status_t (VISE_CALL *register_submenu)(
        const char* page_id,
        const char* title,
        const char* description,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *unregister_submenu)(
        vise_menu_ext_handle_t handle);

    vise_status_t (VISE_CALL *register_action)(
        const char* page_id,
        const char* label,
        const char* description,
        vise_menu_action_fn fn,
        void* user,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *register_toggle)(
        const char* page_id,
        const char* label,
        const char* description,
        int32_t initial_value,
        vise_menu_toggle_fn fn,
        void* user,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *unregister_item)(
        vise_menu_ext_handle_t handle);

    vise_status_t (VISE_CALL *set_toggle_state)(
        vise_menu_ext_handle_t handle,
        int32_t enabled);

    /* --- Appended in menu extension ABI 1.1 --- */

    /* 1 while the vise-menu overlay is open (it takes the keyboard and pad
     * then), 0 while it is closed or not running. Safe to call from any
     * thread. Check ext->size covers this field before calling it on a
     * vise-menu that may be older. */
    int32_t (VISE_CALL *is_menu_open)(void);

    /* --- Appended in menu extension ABI 1.2 ---
     * Check ext->size covers a field before calling it on an older vise-menu.
     * unregister_item removes these rows too. Setting a value from code does
     * not call fn. */

    vise_status_t (VISE_CALL *register_int)(
        const char* page_id,
        const char* label,
        const char* description,
        int32_t initial_value,
        int32_t min_value,
        int32_t max_value,
        int32_t step,
        vise_menu_int_fn fn,
        void* user,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *register_float)(
        const char* page_id,
        const char* label,
        const char* description,
        float initial_value,
        float min_value,
        float max_value,
        float step,
        vise_menu_float_fn fn,
        void* user,
        vise_menu_ext_handle_t* out_handle);

    /* 1 to 64 options, copied during the call. */
    vise_status_t (VISE_CALL *register_list)(
        const char* page_id,
        const char* label,
        const char* description,
        const char* const* options,
        uint32_t option_count,
        int32_t initial_index,
        vise_menu_int_fn fn,
        void* user,
        vise_menu_ext_handle_t* out_handle);

    /* A heading between rows. It cannot be selected. */
    vise_status_t (VISE_CALL *register_header)(
        const char* page_id,
        const char* label,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *set_int)(vise_menu_ext_handle_t handle, int32_t value);
    vise_status_t (VISE_CALL *set_float)(vise_menu_ext_handle_t handle, float value);
    vise_status_t (VISE_CALL *set_list_index)(vise_menu_ext_handle_t handle, int32_t index);

    /* A read-only row: the label on the left, `text` on the right. It does
       nothing when selected. Change the text with set_info_text. */
    vise_status_t (VISE_CALL *register_info)(
        const char* page_id,
        const char* label,
        const char* text,
        vise_menu_ext_handle_t* out_handle);

    /* Only for an info row. Does not call back. */
    vise_status_t (VISE_CALL *set_info_text)(vise_menu_ext_handle_t handle, const char* text);

    /* For any row a plugin registered, headings included. A label cannot be empty. */
    vise_status_t (VISE_CALL *set_label)(vise_menu_ext_handle_t handle, const char* label);
    vise_status_t (VISE_CALL *set_description)(vise_menu_ext_handle_t handle, const char* description);

    /* visible 0 hides the row and any other value shows it. A hidden row keeps
       its value and handle and still counts towards the item limit. */
    vise_status_t (VISE_CALL *set_visible)(vise_menu_ext_handle_t handle, int32_t visible);

    /* --- Appended in menu extension ABI 1.3 ---
     * Check ext->size covers a field before calling it on an older vise-menu. */

    /* Queues a stable row id (e.g. "self/god_mode") to run on the overlay/menu
     * tick through the exact same path as a key binding. Safe to call from any
     * thread. Returns VISE_OK when accepted, VISE_ERR_INVALID_ARG on an invalid
     * row_id, VISE_ERR_OUT_OF_MEMORY if the queue is full, or
     * VISE_ERR_UNAVAILABLE when the menu runtime is not active. */
    vise_status_t (VISE_CALL *run_row)(const char* row_id);

    /* Reads the current boolean state of a Toggle row by stable row_id without
     * duplicating trainer internals. Writes 0 or 1 to *out_enabled. Returns
     * VISE_OK on success, VISE_ERR_INVALID_ARG on bad arguments,
     * VISE_ERR_NOT_FOUND if no toggle row with that id exists, or
     * VISE_ERR_UNAVAILABLE when the menu runtime is not active. */
    vise_status_t (VISE_CALL *get_row_toggle_state)(
        const char* row_id,
        int32_t* out_enabled);
} vise_menu_ext_v1;

static inline int vise_menu_ext_compatible(const vise_menu_ext_v1* ext)
{
    if (!ext || ext->size < sizeof(vise_menu_ext_v1))
        return 0;
    if (ext->abi_major != VISE_MENU_EXT_ABI_MAJOR)
        return 0;
    return 1;
}

#ifdef __cplusplus
}
#endif

namespace vise_menu {

inline constexpr std::size_t kMaxExtSubmenus = 64u;
inline constexpr std::size_t kMaxExtItems = 512u;
inline constexpr std::size_t kMaxExtListOptions = 64u;
inline constexpr std::size_t kMaxExtInfoText = 120u;
inline constexpr std::uintmax_t kMaxCustomMenuJsonBytes = 256u * 1024u;
inline constexpr std::wstring_view kCustomMenuFileName = L"custom_menu.json";
inline constexpr std::wstring_view kCustomMenuCmdFileName = L"custom_menu_cmd.json";

enum class ExtSource : uint8_t {
    NativePlugin = 0,
    LuauJson = 1,
};

enum class ExtItemKind : uint8_t {
    Action = 0,
    Toggle = 1,
    Int = 2,
    Float = 3,
    List = 4,
    Header = 5,
    Info = 6,
};

struct ExtSubmenuSnapshot {
    vise_menu_ext_handle_t handle = 0u;
    std::string page_id;
    std::string title;
    std::string description;
    ExtSource source = ExtSource::NativePlugin;
    std::size_t item_count = 0u;
};

// Decimals a float row shows so that its step is visible, from 0 up to 6.
inline int float_step_decimals(float step) noexcept {
    int decimals = 0;
    for (float scaled = step; decimals < 6; scaled *= 10.0f) {
        const float whole = std::round(scaled);
        if (whole >= 1.0f && std::fabs(scaled - whole) <= 0.001f * whole) {
            break;
        }
        ++decimals;
    }
    return decimals;
}

inline const char* float_step_format(int decimals) noexcept {
    static constexpr const char* formats[] = {"%.0f", "%.1f", "%.2f", "%.3f", "%.4f", "%.5f", "%.6f"};
    return formats[decimals < 0 ? 0 : (decimals > 6 ? 6 : decimals)];
}

struct ExtItemSnapshot {
    vise_menu_ext_handle_t handle = 0u;
    std::string page_id;
    std::string command_id;
    ExtItemKind kind = ExtItemKind::Action;
    std::string label;
    std::string description;
    bool toggle_state = false;
    ExtSource source = ExtSource::NativePlugin;
    int32_t int_value = 0; // also the chosen index of a list
    int32_t int_min = 0;
    int32_t int_max = 0;
    int32_t int_step = 1;
    float float_value = 0.0f;
    float float_min = 0.0f;
    float float_max = 0.0f;
    float float_step = 0.0f;
    std::vector<std::string> options;
    std::string info_text;
};

namespace plugin_menu_detail {

[[nodiscard]] inline std::string sanitize_ext_id(std::string_view raw) {
    std::string out;
    out.reserve(std::min<std::size_t>(raw.size(), 64u));
    for (char c : raw) {
        const auto uc = static_cast<unsigned char>(c);
        if (std::isalnum(uc) || c == '_' || c == '-' || c == '.') {
            out.push_back(c);
            if (out.size() >= 64u) {
                break;
            }
        }
    }
    return out;
}

[[nodiscard]] inline std::string sanitize_ext_text(std::string_view raw, std::size_t max_len) {
    std::string out;
    out.reserve(std::min<std::size_t>(raw.size(), max_len));
    for (char c : raw) {
        const auto uc = static_cast<unsigned char>(c);
        if (uc < 0x20u || uc == 0x7Fu) {
            continue;
        }
        out.push_back(c);
        if (out.size() >= max_len) {
            break;
        }
    }
    while (!out.empty() && std::isspace(static_cast<unsigned char>(out.front()))) {
        out.erase(out.begin());
    }
    while (!out.empty() && std::isspace(static_cast<unsigned char>(out.back()))) {
        out.pop_back();
    }
    return out;
}

[[nodiscard]] inline std::filesystem::path default_vise_appdata_dir() {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    wchar_t* local_app_data = nullptr;
    std::size_t len = 0u;
    if (_wdupenv_s(&local_app_data, &len, L"LOCALAPPDATA") == 0 && local_app_data != nullptr) {
        std::filesystem::path dir = std::filesystem::path(local_app_data) / L"VISE";
        std::free(local_app_data);
        return dir;
    }
    std::error_code ec;
    return std::filesystem::temp_directory_path(ec) / L"VISE";
#else
    // PengVIn: VISE's data folder is the %LOCALAPPDATA%\VISE equivalent (custom_menu bridge files).
    return vise_menu::platform::data_dir();
#endif
}

// Advances `pos` past a JSON string literal starting at `text[pos] == '"'`,
// respecting `\\` and `\"` escapes. Returns false if unterminated or invalid.
[[nodiscard]] inline bool skip_json_string(std::string_view text, std::size_t& pos) noexcept {
    if (pos >= text.size() || text[pos] != '"') {
        return false;
    }
    ++pos;
    while (pos < text.size()) {
        const char c = text[pos++];
        if (c == '\\') {
            if (pos >= text.size()) {
                return false;
            }
            ++pos;
        } else if (c == '"') {
            return true;
        }
    }
    return false;
}

// Iterates top-level elements of a JSON array slice `[...]`, invoking `fn(obj_slice)`
// for each top-level `{...}` object element while skipping strings (with escapes),
// nested arrays, and primitive elements cleanly. Returns false on malformed syntax.
template <typename Fn>
[[nodiscard]] inline bool for_each_json_array_object(std::string_view arr,
                                                     std::size_t max_objects,
                                                     Fn&& fn) {
    if (arr.size() < 2u || arr.front() != '[' || arr.back() != ']') {
        return false;
    }
    std::size_t pos = 1u;
    const std::size_t arr_end = arr.size() - 1u;
    std::size_t emitted = 0u;

    auto skip_ws = [&]() noexcept {
        while (pos < arr_end && std::isspace(static_cast<unsigned char>(arr[pos]))) {
            ++pos;
        }
    };

    skip_ws();
    while (pos < arr_end && emitted < max_objects) {
        const char c = arr[pos];
        if (c == '{') {
            const std::size_t close = menu_settings_detail::find_matching_delim(arr, pos, '{', '}');
            if (close == std::string_view::npos || close >= arr_end) {
                return false;
            }
            const std::string_view obj = arr.substr(pos, close - pos + 1u);
            pos = close + 1u;
            if (fn(obj)) {
                ++emitted;
            }
        } else if (c == '[') {
            const std::size_t close = menu_settings_detail::find_matching_delim(arr, pos, '[', ']');
            if (close == std::string_view::npos || close >= arr_end) {
                return false;
            }
            pos = close + 1u;
        } else if (c == '"') {
            if (!skip_json_string(arr, pos) || pos > arr_end) {
                return false;
            }
        } else if (c == ',' || c == '}' || c == ']') {
            return false;
        } else {
            while (pos < arr_end && arr[pos] != ',' &&
                   !std::isspace(static_cast<unsigned char>(arr[pos]))) {
                if (arr[pos] == '{' || arr[pos] == '}' || arr[pos] == '[' || arr[pos] == ']' ||
                    arr[pos] == '"') {
                    return false;
                }
                ++pos;
            }
        }

        skip_ws();
        if (pos < arr_end) {
            if (arr[pos] != ',') {
                return false;
            }
            ++pos;
            skip_ws();
            if (pos >= arr_end) {
                return false;
            }
        }
    }
    return true;
}

} // namespace plugin_menu_detail

// Thread-safe, append-only registry for third-party C++ .asi plugins and
// JSON-bridged .luau scripts to mount custom submenus, actions, and toggles
// inside vise-menu.
class PluginMenuRegistry {
public:
    PluginMenuRegistry() {
        const auto dir = plugin_menu_detail::default_vise_appdata_dir();
        menu_json_path_ = dir / kCustomMenuFileName;
        cmd_json_path_ = dir / kCustomMenuCmdFileName;
    }

    PluginMenuRegistry(const PluginMenuRegistry&) = delete;
    PluginMenuRegistry& operator=(const PluginMenuRegistry&) = delete;

    void set_json_bridge_paths(std::filesystem::path menu_json_path,
                               std::filesystem::path cmd_json_path) {
        std::lock_guard<std::mutex> lk(mutex_);
        menu_json_path_ = std::move(menu_json_path);
        cmd_json_path_ = std::move(cmd_json_path);
        last_json_mtime_ = {};
        last_json_size_ = 0u;
        has_json_fingerprint_ = false;
    }

    [[nodiscard]] std::filesystem::path custom_menu_json_path() const {
        std::lock_guard<std::mutex> lk(mutex_);
        return menu_json_path_;
    }

    [[nodiscard]] std::filesystem::path custom_menu_cmd_path() const {
        std::lock_guard<std::mutex> lk(mutex_);
        return cmd_json_path_;
    }

    vise_status_t register_submenu(std::string_view page_id,
                                   std::string_view title,
                                   std::string_view description,
                                   vise_menu_ext_handle_t* out_handle,
                                   ExtSource source = ExtSource::NativePlugin) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;

        const std::string clean_id = plugin_menu_detail::sanitize_ext_id(page_id);
        const std::string clean_title = plugin_menu_detail::sanitize_ext_text(title, 80u);
        const std::string clean_desc = plugin_menu_detail::sanitize_ext_text(description, 240u);
        if (clean_id.empty() || clean_title.empty()) {
            return VISE_ERR_INVALID_ARG;
        }

        std::lock_guard<std::mutex> lk(mutex_);
        auto existing = std::find_if(submenus_.begin(), submenus_.end(),
            [&](const SubmenuEntry& sub) { return sub.page_id == clean_id; });
        if (existing == submenus_.end() && submenus_.size() >= kMaxExtSubmenus) {
            return VISE_ERR_OUT_OF_MEMORY;
        }

        const vise_menu_ext_handle_t handle = next_handle_++;
        SubmenuEntry entry{};
        entry.handle = handle;
        entry.page_id = clean_id;
        entry.title = clean_title;
        entry.description = clean_desc.empty()
            ? ("Custom submenu registered by " + std::string(source == ExtSource::LuauJson ? ".luau script." : "C++ plugin."))
            : clean_desc;
        entry.source = source;
        if (existing == submenus_.end()) {
            submenus_.push_back(std::move(entry));
        } else {
            erase_page_items(clean_id);
            *existing = std::move(entry);
        }
        *out_handle = handle;
        return VISE_OK;
    }

    vise_status_t unregister_submenu(vise_menu_ext_handle_t handle) {
        if (handle == 0u) {
            return VISE_ERR_INVALID_ARG;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        auto it = std::find_if(submenus_.begin(), submenus_.end(),
                               [&](const SubmenuEntry& s) { return s.handle == handle; });
        if (it == submenus_.end()) {
            return VISE_ERR_NOT_FOUND;
        }
        erase_page_items(it->page_id);
        submenus_.erase(it);
        return VISE_OK;
    }

    vise_status_t register_action(std::string_view page_id,
                                  std::string_view label,
                                  std::string_view description,
                                  std::function<void()> callback,
                                  vise_menu_ext_handle_t* out_handle,
                                  ExtSource source = ExtSource::NativePlugin,
                                  std::string_view command_id = {}) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;

        const std::string clean_page = plugin_menu_detail::sanitize_ext_id(page_id);
        if (!page_id.empty() && clean_page.empty()) {
            return VISE_ERR_INVALID_ARG;
        }
        const std::string clean_label = plugin_menu_detail::sanitize_ext_text(label, 80u);
        const std::string clean_desc = plugin_menu_detail::sanitize_ext_text(description, 240u);
        const std::string clean_cmd = plugin_menu_detail::sanitize_ext_id(command_id);
        if (clean_label.empty()) {
            return VISE_ERR_INVALID_ARG;
        }
        if (source == ExtSource::NativePlugin && !callback) {
            return VISE_ERR_INVALID_ARG;
        }

        std::lock_guard<std::mutex> lk(mutex_);
        if (items_.size() >= kMaxExtItems) {
            return VISE_ERR_OUT_OF_MEMORY;
        }
        if (!clean_page.empty()) {
            const bool page_exists = std::any_of(
                submenus_.begin(), submenus_.end(),
                [&](const SubmenuEntry& s) { return s.page_id == clean_page; });
            if (!page_exists) {
                return VISE_ERR_NOT_FOUND;
            }
        }

        const vise_menu_ext_handle_t handle = next_handle_++;
        ItemEntry item{};
        item.handle = handle;
        item.page_id = clean_page;
        item.command_id = clean_cmd.empty() ? clean_label : clean_cmd;
        item.kind = ExtItemKind::Action;
        item.label = clean_label;
        item.description = clean_desc;
        item.source = source;
        item.on_action = std::move(callback);
        items_.push_back(std::move(item));
        *out_handle = handle;
        return VISE_OK;
    }

    vise_status_t register_toggle(std::string_view page_id,
                                  std::string_view label,
                                  std::string_view description,
                                  bool initial_value,
                                  std::function<void(bool)> callback,
                                  vise_menu_ext_handle_t* out_handle,
                                  ExtSource source = ExtSource::NativePlugin,
                                  std::string_view command_id = {}) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;

        const std::string clean_page = plugin_menu_detail::sanitize_ext_id(page_id);
        if (!page_id.empty() && clean_page.empty()) {
            return VISE_ERR_INVALID_ARG;
        }
        const std::string clean_label = plugin_menu_detail::sanitize_ext_text(label, 80u);
        const std::string clean_desc = plugin_menu_detail::sanitize_ext_text(description, 240u);
        const std::string clean_cmd = plugin_menu_detail::sanitize_ext_id(command_id);
        if (clean_label.empty()) {
            return VISE_ERR_INVALID_ARG;
        }
        if (source == ExtSource::NativePlugin && !callback) {
            return VISE_ERR_INVALID_ARG;
        }

        std::lock_guard<std::mutex> lk(mutex_);
        if (items_.size() >= kMaxExtItems) {
            return VISE_ERR_OUT_OF_MEMORY;
        }
        if (!clean_page.empty()) {
            const bool page_exists = std::any_of(
                submenus_.begin(), submenus_.end(),
                [&](const SubmenuEntry& s) { return s.page_id == clean_page; });
            if (!page_exists) {
                return VISE_ERR_NOT_FOUND;
            }
        }

        const vise_menu_ext_handle_t handle = next_handle_++;
        ItemEntry item{};
        item.handle = handle;
        item.page_id = clean_page;
        item.command_id = clean_cmd.empty() ? clean_label : clean_cmd;
        item.kind = ExtItemKind::Toggle;
        item.label = clean_label;
        item.description = clean_desc;
        item.toggle_state = initial_value;
        item.source = source;
        item.on_toggle = std::move(callback);
        items_.push_back(std::move(item));
        *out_handle = handle;
        return VISE_OK;
    }

    vise_status_t register_int(std::string_view page_id,
                               std::string_view label,
                               std::string_view description,
                               int32_t initial_value,
                               int32_t min_value,
                               int32_t max_value,
                               int32_t step,
                               std::function<void(int32_t)> callback,
                               vise_menu_ext_handle_t* out_handle) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;
        if (!callback || min_value > max_value || step <= 0) {
            return VISE_ERR_INVALID_ARG;
        }
        ItemEntry item{};
        item.kind = ExtItemKind::Int;
        item.int_value = std::clamp(initial_value, min_value, max_value);
        item.int_min = min_value;
        item.int_max = max_value;
        item.int_step = step;
        item.on_int = std::move(callback);
        return add_item(std::move(item), page_id, label, description, out_handle);
    }

    vise_status_t register_float(std::string_view page_id,
                                 std::string_view label,
                                 std::string_view description,
                                 float initial_value,
                                 float min_value,
                                 float max_value,
                                 float step,
                                 std::function<void(float)> callback,
                                 vise_menu_ext_handle_t* out_handle) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;
        if (!callback || !std::isfinite(initial_value) || !std::isfinite(min_value) ||
            !std::isfinite(max_value) || !std::isfinite(step) || min_value > max_value || step <= 0.0f) {
            return VISE_ERR_INVALID_ARG;
        }
        ItemEntry item{};
        item.kind = ExtItemKind::Float;
        item.float_value = std::clamp(initial_value, min_value, max_value);
        item.float_min = min_value;
        item.float_max = max_value;
        item.float_step = step;
        item.on_float = std::move(callback);
        return add_item(std::move(item), page_id, label, description, out_handle);
    }

    vise_status_t register_list(std::string_view page_id,
                                std::string_view label,
                                std::string_view description,
                                const std::vector<std::string_view>& options,
                                int32_t initial_index,
                                std::function<void(int32_t)> callback,
                                vise_menu_ext_handle_t* out_handle) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;
        if (!callback || options.empty() || options.size() > kMaxExtListOptions) {
            return VISE_ERR_INVALID_ARG;
        }
        ItemEntry item{};
        item.kind = ExtItemKind::List;
        for (const auto& option : options) {
            std::string clean = plugin_menu_detail::sanitize_ext_text(option, 80u);
            if (clean.empty()) {
                return VISE_ERR_INVALID_ARG;
            }
            item.options.push_back(std::move(clean));
        }
        item.int_max = static_cast<int32_t>(item.options.size()) - 1;
        item.int_value = std::clamp(initial_index, int32_t{0}, item.int_max);
        item.on_int = std::move(callback);
        return add_item(std::move(item), page_id, label, description, out_handle);
    }

    vise_status_t register_header(std::string_view page_id,
                                  std::string_view label,
                                  vise_menu_ext_handle_t* out_handle) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;
        ItemEntry item{};
        item.kind = ExtItemKind::Header;
        return add_item(std::move(item), page_id, label, "", out_handle);
    }

    // The setters clamp to the row's range and do not call the callback.
    vise_status_t set_int(vise_menu_ext_handle_t handle, int32_t value) {
        std::lock_guard<std::mutex> lk(mutex_);
        ItemEntry* item = find_item_locked(handle, ExtItemKind::Int);
        if (!item) {
            return handle == 0u ? VISE_ERR_INVALID_ARG : VISE_ERR_NOT_FOUND;
        }
        item->int_value = std::clamp(value, item->int_min, item->int_max);
        return VISE_OK;
    }

    vise_status_t set_float(vise_menu_ext_handle_t handle, float value) {
        if (!std::isfinite(value)) {
            return VISE_ERR_INVALID_ARG;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        ItemEntry* item = find_item_locked(handle, ExtItemKind::Float);
        if (!item) {
            return handle == 0u ? VISE_ERR_INVALID_ARG : VISE_ERR_NOT_FOUND;
        }
        item->float_value = std::clamp(value, item->float_min, item->float_max);
        return VISE_OK;
    }

    vise_status_t set_list_index(vise_menu_ext_handle_t handle, int32_t index) {
        std::lock_guard<std::mutex> lk(mutex_);
        ItemEntry* item = find_item_locked(handle, ExtItemKind::List);
        if (!item) {
            return handle == 0u ? VISE_ERR_INVALID_ARG : VISE_ERR_NOT_FOUND;
        }
        item->int_value = std::clamp(index, int32_t{0}, item->int_max);
        return VISE_OK;
    }

    vise_status_t register_info(std::string_view page_id,
                                std::string_view label,
                                std::string_view text,
                                vise_menu_ext_handle_t* out_handle) {
        if (!out_handle) {
            return VISE_ERR_INVALID_ARG;
        }
        *out_handle = 0u;
        ItemEntry item{};
        item.kind = ExtItemKind::Info;
        item.info_text = plugin_menu_detail::sanitize_ext_text(text, kMaxExtInfoText);
        return add_item(std::move(item), page_id, label, "", out_handle);
    }

    vise_status_t set_info_text(vise_menu_ext_handle_t handle, std::string_view text) {
        std::string clean = plugin_menu_detail::sanitize_ext_text(text, kMaxExtInfoText);
        std::lock_guard<std::mutex> lk(mutex_);
        ItemEntry* item = find_item_locked(handle, ExtItemKind::Info);
        if (!item) {
            return handle == 0u ? VISE_ERR_INVALID_ARG : VISE_ERR_NOT_FOUND;
        }
        item->info_text = std::move(clean);
        return VISE_OK;
    }

    // These three only touch rows a native plugin registered.
    vise_status_t set_label(vise_menu_ext_handle_t handle, std::string_view label) {
        std::string clean = plugin_menu_detail::sanitize_ext_text(label, 80u);
        if (handle == 0u || clean.empty()) {
            return VISE_ERR_INVALID_ARG;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        ItemEntry* item = find_native_item_locked(handle);
        if (!item) {
            return VISE_ERR_NOT_FOUND;
        }
        item->label = std::move(clean);
        return VISE_OK;
    }

    vise_status_t set_description(vise_menu_ext_handle_t handle, std::string_view description) {
        std::string clean = plugin_menu_detail::sanitize_ext_text(description, 240u);
        if (handle == 0u) {
            return VISE_ERR_INVALID_ARG;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        ItemEntry* item = find_native_item_locked(handle);
        if (!item) {
            return VISE_ERR_NOT_FOUND;
        }
        item->description = std::move(clean);
        return VISE_OK;
    }

    vise_status_t set_visible(vise_menu_ext_handle_t handle, bool visible) {
        if (handle == 0u) {
            return VISE_ERR_INVALID_ARG;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        ItemEntry* item = find_native_item_locked(handle);
        if (!item) {
            return VISE_ERR_NOT_FOUND;
        }
        item->visible = visible;
        return VISE_OK;
    }

    // Call a row's callback outside the lock with a value the menu has already
    // stored through a setter, so a queued call never puts an older value back.
    bool notify_int(vise_menu_ext_handle_t handle, int32_t value) {
        std::function<void(int32_t)> cb;
        {
            std::lock_guard<std::mutex> lk(mutex_);
            ItemEntry* item = find_item_locked(handle, ExtItemKind::Int);
            if (!item) {
                item = find_item_locked(handle, ExtItemKind::List);
            }
            if (!item) {
                return false;
            }
            cb = item->on_int;
        }
        if (cb) {
            try {
                cb(value);
            } catch (...) {
            }
        }
        return true;
    }

    bool notify_float(vise_menu_ext_handle_t handle, float value) {
        std::function<void(float)> cb;
        {
            std::lock_guard<std::mutex> lk(mutex_);
            ItemEntry* item = find_item_locked(handle, ExtItemKind::Float);
            if (!item) {
                return false;
            }
            cb = item->on_float;
        }
        if (cb) {
            try {
                cb(value);
            } catch (...) {
            }
        }
        return true;
    }

    vise_status_t unregister_item(vise_menu_ext_handle_t handle) {
        if (handle == 0u) {
            return VISE_ERR_INVALID_ARG;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        auto it = std::find_if(items_.begin(), items_.end(),
                               [&](const ItemEntry& i) { return i.handle == handle; });
        if (it == items_.end()) {
            return VISE_ERR_NOT_FOUND;
        }
        items_.erase(it);
        return VISE_OK;
    }

    vise_status_t set_toggle_state(vise_menu_ext_handle_t handle, bool enabled) {
        if (handle == 0u) {
            return VISE_ERR_INVALID_ARG;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        auto it = std::find_if(items_.begin(), items_.end(),
                               [&](const ItemEntry& i) { return i.handle == handle; });
        if (it == items_.end() || it->kind != ExtItemKind::Toggle) {
            return VISE_ERR_NOT_FOUND;
        }
        it->toggle_state = enabled;
        return VISE_OK;
    }

    // Invokes an action item outside the registry lock so callbacks can safely
    // re-enter the registry without deadlocking.
    bool invoke_action(vise_menu_ext_handle_t handle) {
        std::function<void()> cb;
        {
            std::lock_guard<std::mutex> lk(mutex_);
            auto it = std::find_if(items_.begin(), items_.end(),
                                   [&](const ItemEntry& i) { return i.handle == handle; });
            if (it == items_.end() || it->kind != ExtItemKind::Action) {
                return false;
            }
            // Serialize publication with sequence allocation. The mailbox has
            // one destination and one temporary file shared by both commands.
            if (it->source == ExtSource::LuauJson) {
                return !cmd_json_path_.empty() &&
                       write_luau_command(cmd_json_path_, ++cmd_seq_, it->page_id,
                                          it->command_id, "action", false);
            }
            cb = it->on_action;
        }
        if (cb) {
            try {
                cb();
            } catch (...) {
            }
        }
        return true;
    }

    // Updates toggle state under lock and invokes the callback outside the lock.
    bool invoke_toggle(vise_menu_ext_handle_t handle, bool enabled) {
        std::function<void(bool)> cb;
        {
            std::lock_guard<std::mutex> lk(mutex_);
            auto it = std::find_if(items_.begin(), items_.end(),
                                   [&](const ItemEntry& i) { return i.handle == handle; });
            if (it == items_.end() || it->kind != ExtItemKind::Toggle) {
                return false;
            }
            if (it->source == ExtSource::LuauJson &&
                (cmd_json_path_.empty() ||
                 !write_luau_command(cmd_json_path_, ++cmd_seq_, it->page_id,
                                     it->command_id, "toggle", enabled))) {
                return false;
            }
            it->toggle_state = enabled;
            cb = it->on_toggle;
        }
        if (cb) {
            try {
                cb(enabled);
            } catch (...) {
            }
        }
        return true;
    }

    [[nodiscard]] std::vector<ExtSubmenuSnapshot> snapshot_submenus() const {
        std::lock_guard<std::mutex> lk(mutex_);
        std::vector<ExtSubmenuSnapshot> out;
        out.reserve(submenus_.size());
        for (const auto& sub : submenus_) {
            std::size_t cnt = 0u;
            for (const auto& item : items_) {
                if (item.page_id == sub.page_id) {
                    ++cnt;
                }
            }
            out.push_back(ExtSubmenuSnapshot{
                sub.handle,
                sub.page_id,
                sub.title,
                sub.description,
                sub.source,
                cnt,
            });
        }
        return out;
    }

    [[nodiscard]] std::optional<ExtSubmenuSnapshot> find_submenu(std::string_view page_id) const {
        std::lock_guard<std::mutex> lk(mutex_);
        for (const auto& sub : submenus_) {
            if (sub.page_id == page_id) {
                std::size_t cnt = 0u;
                for (const auto& item : items_) {
                    if (item.page_id == sub.page_id) {
                        ++cnt;
                    }
                }
                return ExtSubmenuSnapshot{
                    sub.handle,
                    sub.page_id,
                    sub.title,
                    sub.description,
                    sub.source,
                    cnt,
                };
            }
        }
        return std::nullopt;
    }

    [[nodiscard]] std::vector<ExtItemSnapshot> snapshot_items(std::string_view page_id) const {
        std::lock_guard<std::mutex> lk(mutex_);
        std::vector<ExtItemSnapshot> out;
        for (const auto& item : items_) {
            // A hidden row is left out, so the menu simply stops showing it.
            if (item.page_id == page_id && item.visible) {
                ExtItemSnapshot snap{};
                snap.handle = item.handle;
                snap.page_id = item.page_id;
                snap.command_id = item.command_id;
                snap.kind = item.kind;
                snap.label = item.label;
                snap.description = item.description;
                snap.toggle_state = item.toggle_state;
                snap.source = item.source;
                snap.int_value = item.int_value;
                snap.int_min = item.int_min;
                snap.int_max = item.int_max;
                snap.int_step = item.int_step;
                snap.float_value = item.float_value;
                snap.float_min = item.float_min;
                snap.float_max = item.float_max;
                snap.float_step = item.float_step;
                snap.options = item.options;
                snap.info_text = item.info_text;
                out.push_back(std::move(snap));
            }
        }
        return out;
    }

    [[nodiscard]] std::size_t submenu_count() const {
        std::lock_guard<std::mutex> lk(mutex_);
        return submenus_.size();
    }

    [[nodiscard]] std::size_t item_count() const {
        std::lock_guard<std::mutex> lk(mutex_);
        return items_.size();
    }

    [[nodiscard]] bool has_any_entries() const {
        std::lock_guard<std::mutex> lk(mutex_);
        return !submenus_.empty() || !items_.empty();
    }

    // The overlay thread publishes the menu's open state here every frame;
    // vise_menu_ext_v1::is_menu_open reads it from any thread.
    void set_menu_open(bool open) noexcept {
        menu_open_.store(open, std::memory_order_release);
    }

    [[nodiscard]] bool menu_open() const noexcept {
        return menu_open_.load(std::memory_order_acquire);
    }

    using RunRowHook = std::function<vise_status_t(std::string_view row_id)>;
    using GetRowToggleStateHook = std::function<vise_status_t(std::string_view row_id, bool& out_enabled)>;

    void set_row_control_hooks(RunRowHook run_hook, GetRowToggleStateHook toggle_hook) {
        std::unique_lock<std::shared_mutex> lk(row_control_mutex_);
        run_row_hook_ = std::move(run_hook);
        get_row_toggle_state_hook_ = std::move(toggle_hook);
    }

    void clear_row_control_hooks() {
        std::unique_lock<std::shared_mutex> lk(row_control_mutex_);
        run_row_hook_ = {};
        get_row_toggle_state_hook_ = {};
    }

    [[nodiscard]] vise_status_t run_row(std::string_view row_id) const {
        if (!is_valid_row_id(row_id)) {
            return VISE_ERR_INVALID_ARG;
        }
        // Hold shared_lock across invocation so clear_row_control_hooks() during
        // plugin shutdown strictly waits for every in-flight call to complete.
        std::shared_lock<std::shared_mutex> lk(row_control_mutex_);
        if (!run_row_hook_) {
            return VISE_ERR_UNAVAILABLE;
        }
        return run_row_hook_(row_id);
    }

    [[nodiscard]] vise_status_t get_row_toggle_state(std::string_view row_id, bool& out_enabled) const {
        if (!is_valid_row_id(row_id)) {
            return VISE_ERR_INVALID_ARG;
        }
        std::shared_lock<std::shared_mutex> lk(row_control_mutex_);
        if (!get_row_toggle_state_hook_) {
            return VISE_ERR_UNAVAILABLE;
        }
        return get_row_toggle_state_hook_(row_id, out_enabled);
    }

    void clear() {
        {
            std::lock_guard<std::mutex> lk(mutex_);
            submenus_.clear();
            items_.clear();
            has_json_fingerprint_ = false;
            last_json_mtime_ = {};
            last_json_size_ = 0u;
        }
        clear_row_control_hooks();
    }

    // Polls `%LOCALAPPDATA%\VISE\custom_menu.json` (or configured test path) and
    // refreshes LuauJson submenus/items without disturbing NativePlugin entries.
    bool sync_json_bridge(bool force = false) {
        std::filesystem::path menu_path;
        std::filesystem::file_time_type prev_mtime{};
        std::uintmax_t prev_size = 0u;
        bool had_fp = false;
        {
            std::lock_guard<std::mutex> lk(mutex_);
            menu_path = menu_json_path_;
            prev_mtime = last_json_mtime_;
            prev_size = last_json_size_;
            had_fp = has_json_fingerprint_;
        }

        if (!menu_settings_detail::is_safe_settings_path(menu_path)) {
            return false;
        }

        std::error_code ec;
        const auto st = std::filesystem::symlink_status(menu_path, ec);
        if (st.type() == std::filesystem::file_type::not_found) {
            if (had_fp || force) {
                std::lock_guard<std::mutex> lk(mutex_);
                remove_luau_entries_locked();
                has_json_fingerprint_ = false;
                last_json_mtime_ = {};
                last_json_size_ = 0u;
            }
            return false;
        }
        if (ec || std::filesystem::is_symlink(st) || !std::filesystem::is_regular_file(st)) {
            return false;
        }

        const auto fsize = std::filesystem::file_size(menu_path, ec);
        if (ec || fsize == 0u || fsize > kMaxCustomMenuJsonBytes) {
            return false;
        }
        const auto mtime = std::filesystem::last_write_time(menu_path, ec);
        if (ec) {
            return false;
        }
        if (!force && had_fp && mtime == prev_mtime && fsize == prev_size) {
            return false;
        }

        const auto open_st = std::filesystem::symlink_status(menu_path, ec);
        if (ec || std::filesystem::is_symlink(open_st) || !std::filesystem::is_regular_file(open_st)) {
            return false;
        }

        std::ifstream ifs(menu_path, std::ios::binary);
        if (!ifs) {
            return false;
        }
        constexpr std::size_t kMaxReadBytes = static_cast<std::size_t>(kMaxCustomMenuJsonBytes);
        std::string raw;
        raw.reserve(std::min<std::size_t>(static_cast<std::size_t>(fsize), kMaxReadBytes));
        char chunk[4096];
        while (ifs) {
            const std::size_t remaining = (kMaxReadBytes + 1u) - raw.size();
            const std::size_t to_read = std::min<std::size_t>(sizeof(chunk), remaining);
            ifs.read(chunk, static_cast<std::streamsize>(to_read));
            const std::streamsize got = ifs.gcount();
            if (got > 0) {
                raw.append(chunk, static_cast<std::size_t>(got));
                if (raw.size() > kMaxReadBytes) {
                    return false;
                }
            }
            if (ifs.bad() || (!ifs.eof() && ifs.fail())) {
                return false;
            }
        }
        if (raw.empty()) {
            return false;
        }

        std::vector<ParsedJsonMenu> parsed_menus;
        if (!parse_custom_menu_json(raw, parsed_menus)) {
            return false;
        }

        std::lock_guard<std::mutex> lk(mutex_);
        // Preserve existing toggle states for matching (page_id, command_id) keys.
        std::unordered_map<std::string, bool> prev_toggles;
        for (const auto& item : items_) {
            if (item.source == ExtSource::LuauJson && item.kind == ExtItemKind::Toggle) {
                prev_toggles[item.page_id + "|" + item.command_id] = item.toggle_state;
            }
        }

        remove_luau_entries_locked();

        for (const auto& pm : parsed_menus) {
            if (submenus_.size() >= kMaxExtSubmenus) {
                break;
            }
            const bool id_collision = std::any_of(
                submenus_.begin(), submenus_.end(),
                [&](const SubmenuEntry& s) { return s.page_id == pm.id; });
            if (id_collision) {
                continue;
            }

            SubmenuEntry sub{};
            sub.handle = next_handle_++;
            sub.page_id = pm.id;
            sub.title = pm.title;
            sub.description = pm.description.empty()
                ? "Custom submenu loaded from custom_menu.json (.luau bridge)."
                : pm.description;
            sub.source = ExtSource::LuauJson;
            submenus_.push_back(std::move(sub));

            for (const auto& pi : pm.items) {
                if (items_.size() >= kMaxExtItems) {
                    break;
                }
                ItemEntry item{};
                item.handle = next_handle_++;
                item.page_id = pm.id;
                item.command_id = pi.id;
                item.kind = pi.kind;
                item.label = pi.label;
                item.description = pi.description;
                item.source = ExtSource::LuauJson;
                if (pi.kind == ExtItemKind::Toggle) {
                    const auto prev_it = prev_toggles.find(pm.id + "|" + pi.id);
                    item.toggle_state = (prev_it != prev_toggles.end()) ? prev_it->second : pi.initial_value;
                }
                items_.push_back(std::move(item));
            }
        }

        last_json_mtime_ = mtime;
        last_json_size_ = fsize;
        has_json_fingerprint_ = true;
        return true;
    }

    struct ParsedJsonItem {
        std::string id;
        std::string label;
        std::string description;
        ExtItemKind kind = ExtItemKind::Action;
        bool initial_value = false;
    };

    struct ParsedJsonMenu {
        std::string id;
        std::string title;
        std::string description;
        std::vector<ParsedJsonItem> items;
    };

    [[nodiscard]] static bool parse_custom_menu_json(std::string_view raw,
                                                     std::vector<ParsedJsonMenu>& out_menus) {
        out_menus.clear();
        std::size_t start = 0u;
        while (start < raw.size() && std::isspace(static_cast<unsigned char>(raw[start]))) {
            ++start;
        }
        std::size_t end = raw.size();
        while (end > start && std::isspace(static_cast<unsigned char>(raw[end - 1u]))) {
            --end;
        }
        if (end <= start || raw[start] != '{' || raw[end - 1u] != '}') {
            return false;
        }
        const std::string_view root = raw.substr(start, end - start);
        if (menu_settings_detail::find_matching_delim(root, 0u, '{', '}') != root.size() - 1u) {
            return false;
        }

        std::string_view menus_arr;
        if (!menu_settings_detail::find_json_array(root, "menus", menus_arr)) {
            return false;
        }

        bool items_syntax_ok = true;
        const bool menus_ok = plugin_menu_detail::for_each_json_array_object(
            menus_arr,
            kMaxExtSubmenus,
            [&](std::string_view mobj) -> bool {
                std::string raw_id;
                std::string raw_title;
                std::string raw_desc;
                if (!menu_settings_detail::find_json_string(mobj, "id", raw_id) ||
                    !menu_settings_detail::find_json_string(mobj, "title", raw_title)) {
                    return false;
                }
                (void)menu_settings_detail::find_json_string(mobj, "description", raw_desc);

                ParsedJsonMenu menu{};
                menu.id = plugin_menu_detail::sanitize_ext_id(raw_id);
                menu.title = plugin_menu_detail::sanitize_ext_text(raw_title, 80u);
                menu.description = plugin_menu_detail::sanitize_ext_text(raw_desc, 240u);
                if (menu.id.empty() || menu.title.empty()) {
                    return false;
                }

                std::string_view items_arr;
                if (menu_settings_detail::find_json_array(mobj, "items", items_arr)) {
                    const bool ok = plugin_menu_detail::for_each_json_array_object(
                        items_arr,
                        kMaxExtItems,
                        [&](std::string_view iobj) -> bool {
                            std::string item_label;
                            if (!menu_settings_detail::find_json_string(iobj, "label", item_label)) {
                                return false;
                            }
                            std::string item_id;
                            std::string item_desc;
                            std::string item_type;
                            (void)menu_settings_detail::find_json_string(iobj, "id", item_id);
                            (void)menu_settings_detail::find_json_string(iobj, "description", item_desc);
                            (void)menu_settings_detail::find_json_string(iobj, "type", item_type);

                            ParsedJsonItem item{};
                            item.label = plugin_menu_detail::sanitize_ext_text(item_label, 80u);
                            if (item.label.empty()) {
                                return false;
                            }
                            item.id = plugin_menu_detail::sanitize_ext_id(item_id);
                            if (item.id.empty()) {
                                item.id = plugin_menu_detail::sanitize_ext_id(item.label);
                            }
                            item.description = plugin_menu_detail::sanitize_ext_text(item_desc, 240u);
                            if (item_type == "toggle") {
                                item.kind = ExtItemKind::Toggle;
                                bool bval = false;
                                if (menu_settings_detail::find_json_bool(iobj, "value", bval)) {
                                    item.initial_value = bval;
                                }
                            } else {
                                item.kind = ExtItemKind::Action;
                            }
                            menu.items.push_back(std::move(item));
                            return true;
                        });
                    if (!ok) {
                        items_syntax_ok = false;
                        return false;
                    }
                }

                out_menus.push_back(std::move(menu));
                return true;
            });
        if (!menus_ok || !items_syntax_ok) {
            out_menus.clear();
            return false;
        }
        return true;
    }

private:
    struct SubmenuEntry {
        vise_menu_ext_handle_t handle = 0u;
        std::string page_id;
        std::string title;
        std::string description;
        ExtSource source = ExtSource::NativePlugin;
    };

    struct ItemEntry {
        vise_menu_ext_handle_t handle = 0u;
        std::string page_id;
        std::string command_id;
        ExtItemKind kind = ExtItemKind::Action;
        std::string label;
        std::string description;
        bool toggle_state = false;
        ExtSource source = ExtSource::NativePlugin;
        std::function<void()> on_action;
        std::function<void(bool)> on_toggle;
        int32_t int_value = 0;
        int32_t int_min = 0;
        int32_t int_max = 0;
        int32_t int_step = 1;
        float float_value = 0.0f;
        float float_min = 0.0f;
        float float_max = 0.0f;
        float float_step = 0.0f;
        std::vector<std::string> options;
        std::string info_text;
        bool visible = true;
        std::function<void(int32_t)> on_int;
        std::function<void(float)> on_float;
    };

    // The checks every native row shares: text, the item limit and the page.
    vise_status_t add_item(ItemEntry item,
                           std::string_view page_id,
                           std::string_view label,
                           std::string_view description,
                           vise_menu_ext_handle_t* out_handle) {
        item.page_id = plugin_menu_detail::sanitize_ext_id(page_id);
        item.label = plugin_menu_detail::sanitize_ext_text(label, 80u);
        item.description = plugin_menu_detail::sanitize_ext_text(description, 240u);
        item.command_id = item.label;
        // An id that sanitizes to nothing must not fall through to the root page.
        if (item.label.empty() || (!page_id.empty() && item.page_id.empty())) {
            return VISE_ERR_INVALID_ARG;
        }

        std::lock_guard<std::mutex> lk(mutex_);
        if (items_.size() >= kMaxExtItems) {
            return VISE_ERR_OUT_OF_MEMORY;
        }
        if (!item.page_id.empty()) {
            const bool page_exists = std::any_of(
                submenus_.begin(), submenus_.end(),
                [&](const SubmenuEntry& s) { return s.page_id == item.page_id; });
            if (!page_exists) {
                return VISE_ERR_NOT_FOUND;
            }
        }
        item.handle = next_handle_++;
        *out_handle = item.handle;
        items_.push_back(std::move(item));
        return VISE_OK;
    }

    [[nodiscard]] ItemEntry* find_item_locked(vise_menu_ext_handle_t handle, ExtItemKind kind) {
        for (auto& item : items_) {
            if (item.handle == handle) {
                return item.kind == kind ? &item : nullptr;
            }
        }
        return nullptr;
    }

    [[nodiscard]] ItemEntry* find_native_item_locked(vise_menu_ext_handle_t handle) {
        for (auto& item : items_) {
            if (item.handle == handle) {
                return item.source == ExtSource::NativePlugin ? &item : nullptr;
            }
        }
        return nullptr;
    }

    void remove_luau_entries_locked() {
        submenus_.erase(
            std::remove_if(submenus_.begin(), submenus_.end(),
                           [](const SubmenuEntry& s) { return s.source == ExtSource::LuauJson; }),
            submenus_.end());
        items_.erase(
            std::remove_if(items_.begin(), items_.end(),
                           [](const ItemEntry& i) { return i.source == ExtSource::LuauJson; }),
            items_.end());
    }

    bool write_luau_command(const std::filesystem::path& cmd_path,
                                   uint64_t seq,
                                   std::string_view menu_id,
                                   std::string_view item_id,
                                   std::string_view type_str,
                                   bool value) {
        std::ostringstream os;
        os << "{\n"
           << "  \"session\": \"" << cmd_session_ << "\",\n"
           << "  \"seq\": " << seq << ",\n"
           << "  \"menu_id\": \"" << menu_settings_detail::escape_json(menu_id) << "\",\n"
           << "  \"item_id\": \"" << menu_settings_detail::escape_json(item_id) << "\",\n"
           << "  \"type\": \"" << menu_settings_detail::escape_json(type_str) << "\",\n"
           << "  \"value\": " << (value ? "true" : "false") << "\n"
           << "}\n";
        return menu_settings_detail::atomic_write_text_file(cmd_path, os.str());
    }

    void erase_page_items(std::string_view page_id) {
        std::erase_if(items_, [&](const ItemEntry& item) { return item.page_id == page_id; });
    }

    mutable std::mutex mutex_;
    mutable std::shared_mutex row_control_mutex_;
    std::atomic<bool> menu_open_{false};
    RunRowHook run_row_hook_{};
    GetRowToggleStateHook get_row_toggle_state_hook_{};
    vise_menu_ext_handle_t next_handle_ = 1u;
    std::vector<SubmenuEntry> submenus_;
    std::vector<ItemEntry> items_;

    std::filesystem::path menu_json_path_;
    std::filesystem::path cmd_json_path_;
    std::filesystem::file_time_type last_json_mtime_{};
    std::uintmax_t last_json_size_ = 0u;
    bool has_json_fingerprint_ = false;
    // A reloaded registry starts at sequence one. Keep its session opaque
    // to Luau so timestamp precision never depends on floating point.
    const std::string cmd_session_ = std::to_string(
        std::chrono::system_clock::now().time_since_epoch().count());
    uint64_t cmd_seq_ = 0u;
};

[[nodiscard]] inline PluginMenuRegistry& global_plugin_menu_registry() noexcept {
    static PluginMenuRegistry instance;
    return instance;
}

namespace plugin_menu_abi_trampolines {

inline vise_status_t VISE_CALL ext_register_submenu(const char* page_id,
                                                    const char* title,
                                                    const char* description,
                                                    vise_menu_ext_handle_t* out_handle) {
    if (!page_id || !title || !out_handle) {
        return VISE_ERR_INVALID_ARG;
    }
    try {
        return global_plugin_menu_registry().register_submenu(
            page_id, title, description ? description : "", out_handle, ExtSource::NativePlugin);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

inline vise_status_t VISE_CALL ext_unregister_submenu(vise_menu_ext_handle_t handle) {
    try {
        return global_plugin_menu_registry().unregister_submenu(handle);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

inline vise_status_t VISE_CALL ext_register_action(const char* page_id,
                                                   const char* label,
                                                   const char* description,
                                                   vise_menu_action_fn fn,
                                                   void* user,
                                                   vise_menu_ext_handle_t* out_handle) {
    if (!label || !fn || !out_handle) {
        return VISE_ERR_INVALID_ARG;
    }
    try {
        return global_plugin_menu_registry().register_action(
            page_id ? page_id : "",
            label,
            description ? description : "",
            [fn, user]() { fn(user); },
            out_handle,
            ExtSource::NativePlugin);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

inline vise_status_t VISE_CALL ext_register_toggle(const char* page_id,
                                                   const char* label,
                                                   const char* description,
                                                   int32_t initial_value,
                                                   vise_menu_toggle_fn fn,
                                                   void* user,
                                                   vise_menu_ext_handle_t* out_handle) {
    if (!label || !fn || !out_handle) {
        return VISE_ERR_INVALID_ARG;
    }
    try {
        return global_plugin_menu_registry().register_toggle(
            page_id ? page_id : "",
            label,
            description ? description : "",
            initial_value != 0,
            [fn, user](bool enabled) { fn(user, enabled ? 1 : 0); },
            out_handle,
            ExtSource::NativePlugin);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

inline vise_status_t VISE_CALL ext_unregister_item(vise_menu_ext_handle_t handle) {
    try {
        return global_plugin_menu_registry().unregister_item(handle);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

inline vise_status_t VISE_CALL ext_set_toggle_state(vise_menu_ext_handle_t handle,
                                                   int32_t enabled) {
    try {
        return global_plugin_menu_registry().set_toggle_state(handle, enabled != 0);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

inline int32_t VISE_CALL ext_is_menu_open(void) {
    return global_plugin_menu_registry().menu_open() ? 1 : 0;
}

template <typename F>
inline vise_status_t guarded(F&& call) noexcept {
    try {
        return call();
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

inline vise_status_t VISE_CALL ext_register_int(const char* page_id,
                                                const char* label,
                                                const char* description,
                                                int32_t initial_value,
                                                int32_t min_value,
                                                int32_t max_value,
                                                int32_t step,
                                                vise_menu_int_fn fn,
                                                void* user,
                                                vise_menu_ext_handle_t* out_handle) {
    if (!label || !fn || !out_handle) {
        return VISE_ERR_INVALID_ARG;
    }
    return guarded([&] {
        return global_plugin_menu_registry().register_int(
            page_id ? page_id : "", label, description ? description : "",
            initial_value, min_value, max_value, step,
            [fn, user](int32_t value) { fn(user, value); }, out_handle);
    });
}

inline vise_status_t VISE_CALL ext_register_float(const char* page_id,
                                                  const char* label,
                                                  const char* description,
                                                  float initial_value,
                                                  float min_value,
                                                  float max_value,
                                                  float step,
                                                  vise_menu_float_fn fn,
                                                  void* user,
                                                  vise_menu_ext_handle_t* out_handle) {
    if (!label || !fn || !out_handle) {
        return VISE_ERR_INVALID_ARG;
    }
    return guarded([&] {
        return global_plugin_menu_registry().register_float(
            page_id ? page_id : "", label, description ? description : "",
            initial_value, min_value, max_value, step,
            [fn, user](float value) { fn(user, value); }, out_handle);
    });
}

inline vise_status_t VISE_CALL ext_register_list(const char* page_id,
                                                 const char* label,
                                                 const char* description,
                                                 const char* const* options,
                                                 uint32_t option_count,
                                                 int32_t initial_index,
                                                 vise_menu_int_fn fn,
                                                 void* user,
                                                 vise_menu_ext_handle_t* out_handle) {
    if (!label || !fn || !out_handle || !options || option_count == 0u ||
        option_count > kMaxExtListOptions) {
        return VISE_ERR_INVALID_ARG;
    }
    return guarded([&] {
        std::vector<std::string_view> views;
        views.reserve(option_count);
        for (uint32_t i = 0u; i < option_count; ++i) {
            if (!options[i]) {
                return VISE_ERR_INVALID_ARG;
            }
            views.emplace_back(options[i]);
        }
        return global_plugin_menu_registry().register_list(
            page_id ? page_id : "", label, description ? description : "", views, initial_index,
            [fn, user](int32_t index) { fn(user, index); }, out_handle);
    });
}

inline vise_status_t VISE_CALL ext_register_header(const char* page_id,
                                                   const char* label,
                                                   vise_menu_ext_handle_t* out_handle) {
    if (!label || !out_handle) {
        return VISE_ERR_INVALID_ARG;
    }
    return guarded([&] {
        return global_plugin_menu_registry().register_header(page_id ? page_id : "", label, out_handle);
    });
}

inline vise_status_t VISE_CALL ext_set_int(vise_menu_ext_handle_t handle, int32_t value) {
    return guarded([&] { return global_plugin_menu_registry().set_int(handle, value); });
}

inline vise_status_t VISE_CALL ext_set_float(vise_menu_ext_handle_t handle, float value) {
    return guarded([&] { return global_plugin_menu_registry().set_float(handle, value); });
}

inline vise_status_t VISE_CALL ext_set_list_index(vise_menu_ext_handle_t handle, int32_t index) {
    return guarded([&] { return global_plugin_menu_registry().set_list_index(handle, index); });
}

inline vise_status_t VISE_CALL ext_register_info(const char* page_id,
                                                 const char* label,
                                                 const char* text,
                                                 vise_menu_ext_handle_t* out_handle) {
    if (!label || !out_handle) {
        return VISE_ERR_INVALID_ARG;
    }
    return guarded([&] {
        return global_plugin_menu_registry().register_info(
            page_id ? page_id : "", label, text ? text : "", out_handle);
    });
}

inline vise_status_t VISE_CALL ext_set_info_text(vise_menu_ext_handle_t handle, const char* text) {
    return guarded([&] { return global_plugin_menu_registry().set_info_text(handle, text ? text : ""); });
}

inline vise_status_t VISE_CALL ext_set_label(vise_menu_ext_handle_t handle, const char* label) {
    if (!label) {
        return VISE_ERR_INVALID_ARG;
    }
    return guarded([&] { return global_plugin_menu_registry().set_label(handle, label); });
}

inline vise_status_t VISE_CALL ext_set_description(vise_menu_ext_handle_t handle, const char* description) {
    return guarded([&] {
        return global_plugin_menu_registry().set_description(handle, description ? description : "");
    });
}

inline vise_status_t VISE_CALL ext_set_visible(vise_menu_ext_handle_t handle, int32_t visible) {
    return guarded([&] { return global_plugin_menu_registry().set_visible(handle, visible != 0); });
}

inline vise_status_t VISE_CALL ext_run_row(const char* row_id) {
    if (!row_id || row_id[0] == '\0') {
        return VISE_ERR_INVALID_ARG;
    }
    return guarded([&] { return global_plugin_menu_registry().run_row(std::string_view(row_id)); });
}

inline vise_status_t VISE_CALL ext_get_row_toggle_state(const char* row_id, int32_t* out_enabled) {
    if (!row_id || row_id[0] == '\0' || !out_enabled) {
        return VISE_ERR_INVALID_ARG;
    }
    *out_enabled = 0;
    return guarded([&] {
        bool enabled = false;
        const vise_status_t st =
            global_plugin_menu_registry().get_row_toggle_state(std::string_view(row_id), enabled);
        if (st == VISE_OK) {
            *out_enabled = enabled ? 1 : 0;
        }
        return st;
    });
}

} // namespace plugin_menu_abi_trampolines

[[nodiscard]] inline const vise_menu_ext_v1* global_plugin_menu_ext_v1() noexcept {
    static const vise_menu_ext_v1 kTable = {
        sizeof(vise_menu_ext_v1),
        VISE_MENU_EXT_ABI_MAJOR,
        VISE_MENU_EXT_ABI_MINOR,
        &plugin_menu_abi_trampolines::ext_register_submenu,
        &plugin_menu_abi_trampolines::ext_unregister_submenu,
        &plugin_menu_abi_trampolines::ext_register_action,
        &plugin_menu_abi_trampolines::ext_register_toggle,
        &plugin_menu_abi_trampolines::ext_unregister_item,
        &plugin_menu_abi_trampolines::ext_set_toggle_state,
        &plugin_menu_abi_trampolines::ext_is_menu_open,
        &plugin_menu_abi_trampolines::ext_register_int,
        &plugin_menu_abi_trampolines::ext_register_float,
        &plugin_menu_abi_trampolines::ext_register_list,
        &plugin_menu_abi_trampolines::ext_register_header,
        &plugin_menu_abi_trampolines::ext_set_int,
        &plugin_menu_abi_trampolines::ext_set_float,
        &plugin_menu_abi_trampolines::ext_set_list_index,
        &plugin_menu_abi_trampolines::ext_register_info,
        &plugin_menu_abi_trampolines::ext_set_info_text,
        &plugin_menu_abi_trampolines::ext_set_label,
        &plugin_menu_abi_trampolines::ext_set_description,
        &plugin_menu_abi_trampolines::ext_set_visible,
        &plugin_menu_abi_trampolines::ext_run_row,
        &plugin_menu_abi_trampolines::ext_get_row_toggle_state,
    };
    return &kTable;
}

// Lock-free bridge publishing foreground state and requested virtual-key states
// from the overlay thread so Trainer::on_script_tick() never invokes User32
// (GetForegroundWindow / GetAsyncKeyState) on the game script thread.
// When no overlay publisher is active (e.g. headless unit tests), callers fall
// back to direct queries.
class OverlayInputState {
public:
    void set_interest_mask(std::uint64_t w0, std::uint64_t w1,
                           std::uint64_t w2, std::uint64_t w3) noexcept {
        interest_[0].store(w0, std::memory_order_relaxed);
        interest_[1].store(w1, std::memory_order_relaxed);
        interest_[2].store(w2, std::memory_order_relaxed);
        interest_[3].store(w3, std::memory_order_relaxed);
    }

    static void add_vk_to_mask(std::uint64_t (&mask)[4], int vk) noexcept {
        if (vk > 0 && vk < 256) {
            const auto u = static_cast<unsigned>(vk);
            mask[u >> 6u] |= (std::uint64_t{1} << (u & 63u));
        }
    }

    template <typename KeyDownFn>
    void publish_from_overlay(bool foreground, KeyDownFn&& key_down_fn) noexcept {
        foreground_.store(foreground, std::memory_order_release);
        if (!foreground) {
            for (int i = 0; i < 4; ++i) {
                keys_down_[i].store(0u, std::memory_order_relaxed);
            }
        } else {
            for (int word = 0; word < 4; ++word) {
                std::uint64_t wanted = interest_[word].load(std::memory_order_relaxed);
                std::uint64_t down = 0u;
                while (wanted != 0u) {
                    const unsigned bit = static_cast<unsigned>(std::countr_zero(wanted));
                    const int vk = (word << 6) | static_cast<int>(bit);
                    if (key_down_fn(vk)) {
                        down |= (std::uint64_t{1} << bit);
                    }
                    wanted &= (wanted - 1u);
                }
                keys_down_[word].store(down, std::memory_order_relaxed);
            }
        }
        publisher_active_.store(true, std::memory_order_release);
    }

    void clear_publisher() noexcept {
        publisher_active_.store(false, std::memory_order_release);
        foreground_.store(false, std::memory_order_release);
        for (int i = 0; i < 4; ++i) {
            keys_down_[i].store(0u, std::memory_order_relaxed);
        }
    }

    [[nodiscard]] bool publisher_active() const noexcept {
        return publisher_active_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool foreground() const noexcept {
        return foreground_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool key_down(int vk) const noexcept {
        if (vk <= 0 || vk >= 256) {
            return false;
        }
        const auto u = static_cast<unsigned>(vk);
        return ((keys_down_[u >> 6u].load(std::memory_order_relaxed) >> (u & 63u)) & 1u) != 0u;
    }

    // Signals the D3D11 overlay loop that immediate hud_provider_() polling
    // is needed (pending toasts/settings, active row bindings, or control pipe),
    // allowing idle closed-menu frames to throttle hud_provider_() deep copies.
    void set_fast_hud_poll(bool needed) noexcept {
        fast_hud_poll_.store(needed, std::memory_order_release);
    }

    [[nodiscard]] bool fast_hud_poll() const noexcept {
        return fast_hud_poll_.load(std::memory_order_acquire);
    }

private:
    std::atomic<bool> publisher_active_{false};
    std::atomic<bool> foreground_{false};
    std::atomic<bool> fast_hud_poll_{false};
    std::atomic<std::uint64_t> interest_[4]{};
    std::atomic<std::uint64_t> keys_down_[4]{};
};

[[nodiscard]] inline OverlayInputState& global_overlay_input_state() noexcept {
    static OverlayInputState instance;
    return instance;
}

} // namespace vise_menu
