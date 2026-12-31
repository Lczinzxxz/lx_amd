#include "input_pad.hpp"

#include <vise/game_input_pad.hpp>
#include <vise/sony_pad.hpp>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <dlfcn.h>
#endif

namespace vise::luau {

namespace {

struct PadButtonName {
    std::string_view name;
    std::uint32_t mask;
};

constexpr std::array<PadButtonName, 52> kPadButtons{{
    // Face buttons (Xbox, then PlayStation names for the same positions)
    {"A", pad_a},
    {"B", pad_b},
    {"X", pad_x},
    {"Y", pad_y},
    {"CROSS", pad_a},
    {"CIRCLE", pad_b},
    {"SQUARE", pad_x},
    {"TRIANGLE", pad_y},
    // Shoulders and triggers
    {"LB", pad_left_shoulder},
    {"RB", pad_right_shoulder},
    {"L1", pad_left_shoulder},
    {"R1", pad_right_shoulder},
    {"LEFT_SHOULDER", pad_left_shoulder},
    {"RIGHT_SHOULDER", pad_right_shoulder},
    {"LT", pad_left_trigger},
    {"RT", pad_right_trigger},
    {"L2", pad_left_trigger},
    {"R2", pad_right_trigger},
    {"LEFT_TRIGGER", pad_left_trigger},
    {"RIGHT_TRIGGER", pad_right_trigger},
    // Stick clicks
    {"LS", pad_left_stick},
    {"RS", pad_right_stick},
    {"L3", pad_left_stick},
    {"R3", pad_right_stick},
    {"LEFT_STICK", pad_left_stick},
    {"RIGHT_STICK", pad_right_stick},
    // Centre & PlayStation / SDL3 system buttons
    {"START", pad_start},
    {"OPTIONS", pad_start},
    {"MENU", pad_start},
    {"BACK", pad_back},
    {"VIEW", pad_back},
    {"SELECT", pad_back},
    {"SHARE", pad_back},
    {"CREATE", pad_back},
    {"GUIDE", pad_guide},
    {"PS", pad_guide},
    {"HOME", pad_guide},
    {"TOUCHPAD", pad_touchpad},
    {"TOUCH_PAD", pad_touchpad},
    {"TOUCH", pad_touchpad},
    // D-pad
    {"DPAD_UP", pad_dpad_up},
    {"DPAD_DOWN", pad_dpad_down},
    {"DPAD_LEFT", pad_dpad_left},
    {"DPAD_RIGHT", pad_dpad_right},
    {"DPADUP", pad_dpad_up},
    {"DPADDOWN", pad_dpad_down},
    {"DPADLEFT", pad_dpad_left},
    {"DPADRIGHT", pad_dpad_right},
    {"DUP", pad_dpad_up},
    {"DDOWN", pad_dpad_down},
    {"DLEFT", pad_dpad_left},
    {"DRIGHT", pad_dpad_right},
}};

struct PadAxisName {
    std::string_view name;
    std::size_t index;
};

constexpr std::array<PadAxisName, 14> kPadAxes{{
    {"LX", pad_axis_lx},
    {"LY", pad_axis_ly},
    {"RX", pad_axis_rx},
    {"RY", pad_axis_ry},
    {"LT", pad_axis_lt},
    {"RT", pad_axis_rt},
    {"LEFT_X", pad_axis_lx},
    {"LEFT_Y", pad_axis_ly},
    {"RIGHT_X", pad_axis_rx},
    {"RIGHT_Y", pad_axis_ry},
    {"L2", pad_axis_lt},
    {"R2", pad_axis_rt},
    {"LEFT_TRIGGER", pad_axis_lt},
    {"RIGHT_TRIGGER", pad_axis_rt},
}};

constexpr std::size_t max_pad_name_bytes = 16u;

// The dead zones and trigger threshold XInput documents for its own controllers.
constexpr int left_stick_dead_zone = 7849;
constexpr int right_stick_dead_zone = 8689;
constexpr int trigger_threshold = 30;
// Equivalent threshold in SDL3's [0, 32767] trigger range (30 / 255 * 32767 ~= 3855).
constexpr int sdl3_trigger_threshold = 3855;
constexpr int stick_max = 32767;

// Name used by vise-mnk's virtual SDL3 controller bridge.
constexpr std::string_view kViseVirtualPadName = "VISE Virtual Controller";

// Asking empty slots is throttled to avoid unnecessary per-frame scanning overhead.
constexpr auto rescan_interval = std::chrono::milliseconds(500);
// Disconnected ticks with no script calling pad_* before disarming pad polling.
constexpr std::uint32_t pad_idle_release_ticks = 2u;

bool to_upper_name(std::string_view name, std::array<char, max_pad_name_bytes>& buffer,
                   std::string_view& upper) noexcept
{
    if (name.empty() || name.size() > buffer.size())
        return false;
    for (std::size_t i = 0; i < name.size(); ++i) {
        const char ch = name[i];
        buffer[i] = (ch >= 'a' && ch <= 'z') ? static_cast<char>(ch - 'a' + 'A') : ch;
    }
    upper = std::string_view(buffer.data(), name.size());
    return true;
}

bool contains_ascii_icase(std::string_view haystack, std::string_view needle) noexcept
{
    if (needle.empty() || needle.size() > haystack.size())
        return false;
    const auto to_lower = [](char c) noexcept -> char {
        return (c >= 'A' && c <= 'Z') ? static_cast<char>(c - 'A' + 'a') : c;
    };
    const std::size_t last = haystack.size() - needle.size();
    for (std::size_t i = 0u; i <= last; ++i) {
        bool match = true;
        for (std::size_t j = 0u; j < needle.size(); ++j) {
            if (to_lower(haystack[i + j]) != to_lower(needle[j])) {
                match = false;
                break;
            }
        }
        if (match)
            return true;
    }
    return false;
}

void assign_pad_name(PadState& state, std::string_view text) noexcept
{
    const std::size_t len = std::min<std::size_t>(text.size(), pad_name_capacity - 1u);
    for (std::size_t i = 0u; i < len; ++i) {
        state.name[i] = text[i];
    }
    state.name[len] = '\0';
    state.name_len = len;
}

std::string_view default_name_for_type(PadType type) noexcept
{
    switch (type) {
    case PadType::DualSense:
        return "DualSense Controller";
    case PadType::DualShock:
        return "DualShock Controller";
    case PadType::Xbox:
        return "Xbox Controller";
    case PadType::Nintendo:
        return "Nintendo Controller";
    case PadType::Generic:
        return "Gamepad";
    case PadType::None:
        return {};
    }
    return {};
}

std::int16_t negate_stick_axis(std::int16_t v) noexcept
{
    if (v == -32768)
        return 32767;
    return static_cast<std::int16_t>(-v);
}

float normalize_stick(std::int16_t value, int dead_zone) noexcept
{
    const int signed_value = value;
    const int magnitude = signed_value < 0 ? -signed_value : signed_value;
    if (magnitude <= dead_zone)
        return 0.0f;
    const float scaled =
        static_cast<float>(magnitude - dead_zone) / static_cast<float>(stick_max - dead_zone);
    const float clamped = scaled > 1.0f ? 1.0f : scaled;
    return signed_value < 0 ? -clamped : clamped;
}

bool sdl3_api_has_required(const Sdl3GamepadApi& api) noexcept
{
    return api.was_init != nullptr && api.init_subsystem != nullptr &&
           api.get_gamepads != nullptr && api.open_gamepad != nullptr &&
           api.close_gamepad != nullptr && api.get_gamepad_type != nullptr &&
           api.get_gamepad_name != nullptr && api.get_gamepad_vendor != nullptr &&
           api.get_gamepad_product != nullptr && api.get_gamepad_button != nullptr &&
           api.get_gamepad_axis != nullptr && api.sdl_free != nullptr;
}

bool is_playstation_or_nintendo(PadType type) noexcept
{
    return type == PadType::DualSense || type == PadType::DualShock || type == PadType::Nintendo;
}

int sdl3_candidate_priority(PadType type, std::string_view name) noexcept
{
    if (type == PadType::DualSense || type == PadType::DualShock)
        return 3;
    if (type == PadType::Nintendo)
        return 2;
    if (name == kViseVirtualPadName)
        return 0;
    return 1;
}

#ifdef _WIN32
template <typename Fn>
bool resolve_win_proc(HMODULE mod, const char* name, Fn& out) noexcept
{
    static_assert(sizeof(Fn) == sizeof(FARPROC));
    const FARPROC proc = ::GetProcAddress(mod, name);
    if (!proc) {
        out = nullptr;
        return false;
    }
    std::memcpy(&out, &proc, sizeof(Fn));
    return out != nullptr;
}
#else
template <typename Fn>
bool resolve_posix_sym(void* handle, const char* name, Fn& out) noexcept
{
    static_assert(sizeof(Fn) == sizeof(void*));
    void* const sym = ::dlsym(handle, name);
    if (!sym) {
        out = nullptr;
        return false;
    }
    std::memcpy(&out, &sym, sizeof(Fn));
    return out != nullptr;
}
#endif

struct Sdl3Runtime {
    Sdl3GamepadApi api{};
    bool api_ready = false;
    bool using_test_api = false;
    bool load_attempted = false;
    bool owned_sdl_module = false;
    bool owned_sdl_init = false;
#ifdef _WIN32
    HMODULE module = nullptr;
#else
    void* module = nullptr;
#endif
    void* active_gamepad = nullptr;
    bool active_gamepad_owned = false;
    std::uint32_t active_id = 0u;
    PadType active_type = PadType::None;
    std::array<char, pad_name_capacity> active_name{};
    std::size_t active_name_len = 0u;
    bool active_is_virtual = false;
    std::chrono::steady_clock::time_point next_probe{};
    std::chrono::steady_clock::time_point next_scan{};
};

struct PadBackend {
    bool requested = false;
    bool requested_since_poll = false;
    std::uint32_t idle_disconnected_ticks = 0u;
    PadState state{};
    bool last_used_sdl3 = false;
    Sdl3Runtime sdl3{};
#ifdef _WIN32
    using GetStateFn = DWORD(WINAPI*)(DWORD, void*);
    GetStateFn get_state = nullptr;
    DWORD active_slot = 4u;
    std::chrono::steady_clock::time_point next_scan{};
#endif
};

PadBackend g_pad;
bool g_test_pad_on = false; // the host thread only, like g_pad
PadState g_test_pad{};
Sdl3GamepadApi g_sdl3_test_api_storage{};
bool g_has_sdl3_test_api = false;
std::atomic<std::uint64_t> g_pad_game_image_base{0u};

void clear_sdl3_gamepad_handles_only(Sdl3Runtime& rt) noexcept
{
    rt.active_gamepad = nullptr;
    rt.active_gamepad_owned = false;
    rt.active_id = 0u;
    rt.active_type = PadType::None;
    rt.active_name_len = 0u;
    rt.active_name[0] = '\0';
    rt.active_is_virtual = false;
}

bool is_sdl3_module_alive(const Sdl3Runtime& rt) noexcept
{
    if (!rt.api_ready)
        return false;
    if (rt.using_test_api)
        return true;
#ifdef _WIN32
    if (!rt.module)
        return false;
    if (!rt.owned_sdl_module && ::GetModuleHandleW(L"SDL3.dll") != rt.module)
        return false;
#endif
    return true;
}

void close_sdl3_gamepad(Sdl3Runtime& rt) noexcept
{
    if (rt.active_gamepad_owned && rt.active_gamepad != nullptr && is_sdl3_module_alive(rt) &&
        rt.api.was_init != nullptr &&
        (rt.api.was_init(sdl3::kInitGamepad) & sdl3::kInitGamepad) != 0u &&
        rt.api.close_gamepad != nullptr) {
        rt.api.close_gamepad(rt.active_gamepad);
    }
    clear_sdl3_gamepad_handles_only(rt);
}

void release_sdl3_runtime(Sdl3Runtime& rt) noexcept
{
    close_sdl3_gamepad(rt);

    if (rt.owned_sdl_init && is_sdl3_module_alive(rt) && rt.api.quit_subsystem != nullptr) {
        rt.api.quit_subsystem(sdl3::kInitGamepad);
    }
    rt.owned_sdl_init = false;

    if (rt.owned_sdl_module && rt.module != nullptr) {
#ifdef _WIN32
        ::FreeLibrary(rt.module);
#else
        ::dlclose(rt.module);
#endif
    }

    rt = Sdl3Runtime{};
}

bool resolve_sdl3_exports(Sdl3Runtime& rt) noexcept
{
    if (g_has_sdl3_test_api) {
        if (!sdl3_api_has_required(g_sdl3_test_api_storage))
            return false;
        rt.api = g_sdl3_test_api_storage;
        rt.api_ready = true;
        rt.using_test_api = true;
        return true;
    }

    if (rt.api_ready) {
        if (is_sdl3_module_alive(rt))
            return true;
        // Host unloaded SDL3.dll underneath us; drop stale handles without calling into it.
        clear_sdl3_gamepad_handles_only(rt);
        rt.owned_sdl_init = false;
        rt.owned_sdl_module = false;
        rt.module = nullptr;
        rt.api = Sdl3GamepadApi{};
        rt.api_ready = false;
    }

    const auto now = std::chrono::steady_clock::now();
    if (now < rt.next_probe)
        return false;
    rt.next_probe = now + rescan_interval;

    Sdl3GamepadApi resolved{};
#ifdef _WIN32
    const HMODULE mod = ::GetModuleHandleW(L"SDL3.dll");
    if (!mod)
        return false;

    const bool ok =
        resolve_win_proc(mod, "SDL_WasInit", resolved.was_init) &&
        resolve_win_proc(mod, "SDL_GetGamepads", resolved.get_gamepads) &&
        resolve_win_proc(mod, "SDL_GetGamepadFromID", resolved.get_gamepad_from_id) &&
        resolve_win_proc(mod, "SDL_LockJoysticks", resolved.lock_joysticks) &&
        resolve_win_proc(mod, "SDL_UnlockJoysticks", resolved.unlock_joysticks) &&
        resolve_win_proc(mod, "SDL_GetGamepadType", resolved.get_gamepad_type) &&
        resolve_win_proc(mod, "SDL_GetGamepadName", resolved.get_gamepad_name) &&
        resolve_win_proc(mod, "SDL_GetGamepadVendor", resolved.get_gamepad_vendor) &&
        resolve_win_proc(mod, "SDL_GetGamepadProduct", resolved.get_gamepad_product) &&
        resolve_win_proc(mod, "SDL_GetGamepadButton", resolved.get_gamepad_button) &&
        resolve_win_proc(mod, "SDL_GetGamepadAxis", resolved.get_gamepad_axis) &&
        resolve_win_proc(mod, "SDL_free", resolved.sdl_free);
    (void)resolve_win_proc(mod, "SDL_GamepadConnected", resolved.gamepad_connected);
    (void)resolve_win_proc(mod, "SDL_UpdateGamepads", resolved.update_gamepads);
    if (!ok)
        return false;

    rt.module = mod;
    rt.api = resolved;
    rt.api_ready = true;
    rt.using_test_api = false;
    return true;
#else
    // Probe process-global symbols first so we share an already-loaded libSDL3 cleanly.
    void* global_handle = nullptr;
    void* handle = nullptr;
#ifdef RTLD_DEFAULT
    if (::dlsym(RTLD_DEFAULT, "SDL_WasInit") != nullptr) {
        handle = RTLD_DEFAULT;
    }
#else
    global_handle = ::dlopen(nullptr, RTLD_LAZY);
    if (global_handle != nullptr && ::dlsym(global_handle, "SDL_WasInit") != nullptr) {
        handle = global_handle;
    } else if (global_handle != nullptr) {
        ::dlclose(global_handle);
        global_handle = nullptr;
    }
#endif
    void* owned_handle = nullptr;
    if (handle == nullptr) {
        if (rt.load_attempted)
            return false;
        rt.load_attempted = true;
        owned_handle = ::dlopen("libSDL3.so.0", RTLD_LAZY | RTLD_LOCAL);
        if (!owned_handle)
            owned_handle = ::dlopen("libSDL3.so", RTLD_LAZY | RTLD_LOCAL);
        if (!owned_handle)
            return false;
        handle = owned_handle;
    }

    const bool ok =
        resolve_posix_sym(handle, "SDL_WasInit", resolved.was_init) &&
        resolve_posix_sym(handle, "SDL_InitSubSystem", resolved.init_subsystem) &&
        resolve_posix_sym(handle, "SDL_GetGamepads", resolved.get_gamepads) &&
        resolve_posix_sym(handle, "SDL_OpenGamepad", resolved.open_gamepad) &&
        resolve_posix_sym(handle, "SDL_CloseGamepad", resolved.close_gamepad) &&
        resolve_posix_sym(handle, "SDL_GetGamepadType", resolved.get_gamepad_type) &&
        resolve_posix_sym(handle, "SDL_GetGamepadName", resolved.get_gamepad_name) &&
        resolve_posix_sym(handle, "SDL_GetGamepadVendor", resolved.get_gamepad_vendor) &&
        resolve_posix_sym(handle, "SDL_GetGamepadProduct", resolved.get_gamepad_product) &&
        resolve_posix_sym(handle, "SDL_GetGamepadButton", resolved.get_gamepad_button) &&
        resolve_posix_sym(handle, "SDL_GetGamepadAxis", resolved.get_gamepad_axis) &&
        resolve_posix_sym(handle, "SDL_free", resolved.sdl_free);
    (void)resolve_posix_sym(handle, "SDL_QuitSubSystem", resolved.quit_subsystem);
    (void)resolve_posix_sym(handle, "SDL_UpdateGamepads", resolved.update_gamepads);
    (void)resolve_posix_sym(handle, "SDL_GamepadConnected", resolved.gamepad_connected);
    (void)resolve_posix_sym(handle, "SDL_GetGamepadFromID", resolved.get_gamepad_from_id);
    (void)resolve_posix_sym(handle, "SDL_LockJoysticks", resolved.lock_joysticks);
    (void)resolve_posix_sym(handle, "SDL_UnlockJoysticks", resolved.unlock_joysticks);

    if (global_handle != nullptr) {
        ::dlclose(global_handle);
    }

    if (!ok) {
        if (owned_handle != nullptr)
            ::dlclose(owned_handle);
        return false;
    }

    rt.module = owned_handle;
    rt.owned_sdl_module = (owned_handle != nullptr);
    rt.api = resolved;
    rt.api_ready = true;
    rt.using_test_api = false;
    return true;
#endif
}

bool ensure_sdl3_gamepad_subsystem(Sdl3Runtime& rt) noexcept
{
    if (!resolve_sdl3_exports(rt))
        return false;

    const std::uint32_t initialized = rt.api.was_init(sdl3::kInitGamepad);
    if ((initialized & sdl3::kInitGamepad) != 0u) {
        return true;
    }

    // Subsystem was torn down externally; never close handles belonging to a dead subsystem.
    clear_sdl3_gamepad_handles_only(rt);
    rt.owned_sdl_init = false;

#ifdef _WIN32
    if (!rt.using_test_api)
        return false;
#endif
    if (!rt.api.init_subsystem || !rt.api.init_subsystem(sdl3::kInitGamepad))
        return false;

    if ((rt.api.was_init(sdl3::kInitGamepad) & sdl3::kInitGamepad) == 0u)
        return false;

    rt.owned_sdl_init = true;
    return true;
}

struct SdlGamepadHandle {
    void* pad = nullptr;
    bool owned = false;
};

SdlGamepadHandle acquire_sdl3_gamepad(const Sdl3GamepadApi& api, std::uint32_t id) noexcept
{
    if (api.get_gamepad_from_id) {
        if (void* borrowed = api.get_gamepad_from_id(id))
            return {borrowed, false};
    }
    void* opened = api.open_gamepad ? api.open_gamepad(id) : nullptr;
    return {opened, opened != nullptr};
}

void store_active_sdl3_metadata(Sdl3Runtime& rt, std::uint32_t id, SdlGamepadHandle handle, PadType type,
                                std::string_view raw_name) noexcept
{
    rt.active_id = id;
    rt.active_gamepad = handle.pad;
    rt.active_gamepad_owned = handle.owned;
    rt.active_type = type;
    rt.active_is_virtual = (raw_name == kViseVirtualPadName);
    const std::string_view display = raw_name.empty() ? default_name_for_type(type) : raw_name;
    const std::size_t len = std::min<std::size_t>(display.size(), pad_name_capacity - 1u);
    for (std::size_t i = 0u; i < len; ++i) {
        rt.active_name[i] = display[i];
    }
    rt.active_name[len] = '\0';
    rt.active_name_len = len;
}

bool sdl3_id_in_list(const std::uint32_t* ids, int count, std::uint32_t target) noexcept
{
    if (!ids || count <= 0 || target == 0u)
        return false;
    for (int i = 0; i < count; ++i) {
        if (ids[i] == target)
            return true;
    }
    return false;
}

void select_best_sdl3_gamepad(Sdl3Runtime& rt) noexcept
{
    int count = 0;
    std::uint32_t* ids = rt.api.get_gamepads(&count);
    if (!ids || count <= 0) {
        if (ids)
            rt.api.sdl_free(ids);
        return;
    }

    SdlGamepadHandle best{};
    std::uint32_t best_id = 0u;
    PadType best_type = PadType::None;
    std::string_view best_raw_name{};
    int best_prio = -1;

    for (int i = 0; i < count; ++i) {
        const std::uint32_t id = ids[i];
        if (id == 0u)
            continue;
        const auto candidate = acquire_sdl3_gamepad(rt.api, id);
        void* gp = candidate.pad;
        if (!gp)
            continue;
        const char* name_cstr = rt.api.get_gamepad_name(gp);
        const std::string_view raw_name = name_cstr ? std::string_view(name_cstr) : std::string_view{};
        const int sdl_type = rt.api.get_gamepad_type(gp);
        const std::uint16_t vid = rt.api.get_gamepad_vendor(gp);
        const std::uint16_t pid = rt.api.get_gamepad_product(gp);
        const PadType type = classify_sdl3_pad_type(sdl_type, vid, pid, raw_name);
        const int prio = sdl3_candidate_priority(type, raw_name);
        if (prio > best_prio) {
            if (best.owned)
                rt.api.close_gamepad(best.pad);
            best = candidate;
            best_id = id;
            best_type = type;
            best_raw_name = raw_name;
            best_prio = prio;
        } else if (candidate.owned) {
            rt.api.close_gamepad(gp);
        }
    }

    if (best.pad) {
        store_active_sdl3_metadata(rt, best_id, best, best_type, best_raw_name);
    }
    rt.api.sdl_free(ids);
}

bool poll_sdl3(PadState& out_state, bool& out_is_virtual) noexcept
{
    out_state = PadState{};
    out_is_virtual = false;

    Sdl3Runtime& rt = g_pad.sdl3;
    if (!ensure_sdl3_gamepad_subsystem(rt))
        return false;

    // Initialization ownership does not imply that the host pumps gamepad events.
    // SDL_UpdateGamepads is thread-safe and leaves the host's event queue intact.
    if (rt.api.update_gamepads != nullptr) {
        rt.api.update_gamepads();
    }

    // Borrowed handles remain valid while SDL's joystick lock is held.
    struct JoystickLock {
        void (*unlock)();
        ~JoystickLock() { if (unlock) unlock(); }
    } joystick_lock{rt.api.lock_joysticks ? rt.api.unlock_joysticks : nullptr};
    if (joystick_lock.unlock)
        rt.api.lock_joysticks();

    const auto now = std::chrono::steady_clock::now();

    if (rt.active_gamepad != nullptr) {
        bool still_connected = true;
        if (!rt.active_gamepad_owned) {
            rt.active_gamepad = rt.api.get_gamepad_from_id(rt.active_id);
            still_connected = rt.active_gamepad != nullptr;
        }
        if (still_connected && rt.api.gamepad_connected != nullptr) {
            still_connected = rt.api.gamepad_connected(rt.active_gamepad);
        } else if (still_connected) {
            int count = 0;
            std::uint32_t* ids = rt.api.get_gamepads(&count);
            still_connected = sdl3_id_in_list(ids, count, rt.active_id);
            if (ids)
                rt.api.sdl_free(ids);
        }
        if (!still_connected) {
            close_sdl3_gamepad(rt);
            rt.next_scan = {};
        } else if (!is_playstation_or_nintendo(rt.active_type) &&
                   (rt.using_test_api || now >= rt.next_scan)) {
            // If currently on a generic/virtual/Xbox pad, check if a higher-priority
            // PlayStation or Nintendo controller appeared.
            rt.next_scan = now + rescan_interval;
            int count = 0;
            std::uint32_t* ids = rt.api.get_gamepads(&count);
            if (ids && count > 1) {
                for (int i = 0; i < count; ++i) {
                    if (ids[i] == 0u || ids[i] == rt.active_id)
                        continue;
                    const auto candidate = acquire_sdl3_gamepad(rt.api, ids[i]);
                    void* probe = candidate.pad;
                    if (!probe)
                        continue;
                    const char* nm = rt.api.get_gamepad_name(probe);
                    const std::string_view rname = nm ? std::string_view(nm) : std::string_view{};
                    const PadType ptype = classify_sdl3_pad_type(
                        rt.api.get_gamepad_type(probe), rt.api.get_gamepad_vendor(probe),
                        rt.api.get_gamepad_product(probe), rname);
                    if (sdl3_candidate_priority(ptype, rname) >
                        sdl3_candidate_priority(rt.active_type,
                                                std::string_view(rt.active_name.data(),
                                                                 rt.active_name_len))) {
                        close_sdl3_gamepad(rt);
                        store_active_sdl3_metadata(rt, ids[i], candidate, ptype, rname);
                        break;
                    }
                    if (candidate.owned)
                        rt.api.close_gamepad(probe);
                }
            }
            if (ids)
                rt.api.sdl_free(ids);
        }
    }

    if (rt.active_gamepad == nullptr) {
        if (!rt.using_test_api && now < rt.next_scan)
            return false;
        rt.next_scan = now + rescan_interval;
        select_best_sdl3_gamepad(rt);
        if (rt.active_gamepad == nullptr)
            return false;
    }

    void* const gp = rt.active_gamepad;
    std::uint32_t buttons = 0u;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonSouth))
        buttons |= pad_a;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonEast))
        buttons |= pad_b;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonWest))
        buttons |= pad_x;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonNorth))
        buttons |= pad_y;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonBack))
        buttons |= pad_back;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonGuide))
        buttons |= pad_guide;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonStart))
        buttons |= pad_start;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonLeftStick))
        buttons |= pad_left_stick;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonRightStick))
        buttons |= pad_right_stick;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonLeftShoulder))
        buttons |= pad_left_shoulder;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonRightShoulder))
        buttons |= pad_right_shoulder;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonDpadUp))
        buttons |= pad_dpad_up;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonDpadDown))
        buttons |= pad_dpad_down;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonDpadLeft))
        buttons |= pad_dpad_left;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonDpadRight))
        buttons |= pad_dpad_right;
    if (rt.api.get_gamepad_button(gp, sdl3::kButtonTouchpad))
        buttons |= pad_touchpad;

    const std::int16_t lx = rt.api.get_gamepad_axis(gp, sdl3::kAxisLeftX);
    const std::int16_t ly = rt.api.get_gamepad_axis(gp, sdl3::kAxisLeftY);
    const std::int16_t rx = rt.api.get_gamepad_axis(gp, sdl3::kAxisRightX);
    const std::int16_t ry = rt.api.get_gamepad_axis(gp, sdl3::kAxisRightY);
    const std::int16_t lt = rt.api.get_gamepad_axis(gp, sdl3::kAxisLeftTrigger);
    const std::int16_t rt_axis = rt.api.get_gamepad_axis(gp, sdl3::kAxisRightTrigger);

    out_state = make_sdl3_pad_state(
        buttons, lt, rt_axis, lx, ly, rx, ry, rt.active_type,
        std::string_view(rt.active_name.data(), rt.active_name_len));
    out_is_virtual = rt.active_is_virtual;
    return true;
}

#ifdef _WIN32
// Clean-room XInput ABI layouts (no static XInput import).
struct XInputGamepadRaw {
    std::uint16_t wButtons;
    std::uint8_t bLeftTrigger;
    std::uint8_t bRightTrigger;
    std::int16_t sThumbLX;
    std::int16_t sThumbLY;
    std::int16_t sThumbRX;
    std::int16_t sThumbRY;
};
static_assert(sizeof(XInputGamepadRaw) == 12);

struct XInputStateRaw {
    std::uint32_t dwPacketNumber;
    XInputGamepadRaw Gamepad;
};
static_assert(sizeof(XInputStateRaw) == 16);

constexpr DWORD xinput_slot_count = 4u;

PadBackend::GetStateFn find_loaded_xinput() noexcept
{
    static constexpr const wchar_t* module_names[] = {
        L"xinput1_4.dll",
        L"xinput9_1_0.dll",
        L"xinput1_3.dll",
    };
    for (const wchar_t* name : module_names) {
        // Pinned, so the function pointer stays valid for the life of the process.
        HMODULE module = nullptr;
        if (!::GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN, name, &module) || !module)
            continue;
        PadBackend::GetStateFn fn = nullptr;
        if (resolve_win_proc(module, "XInputGetState", fn)) {
            return fn;
        }
    }
    return nullptr;
}

PadState read_slot(const XInputStateRaw& raw) noexcept
{
    const auto& pad = raw.Gamepad;
    return make_pad_state(pad.wButtons, pad.bLeftTrigger, pad.bRightTrigger, pad.sThumbLX,
                          pad.sThumbLY, pad.sThumbRX, pad.sThumbRY);
}

bool poll_xinput(PadState& out_state, DWORD& out_slot) noexcept
{
    out_state = PadState{};
    out_slot = xinput_slot_count;

    XInputStateRaw raw{};
    if (g_pad.get_state && g_pad.active_slot < xinput_slot_count &&
        g_pad.get_state(g_pad.active_slot, &raw) == ERROR_SUCCESS) {
        out_state = read_slot(raw);
        out_slot = g_pad.active_slot;
        return true;
    }
    g_pad.active_slot = xinput_slot_count;

    const auto now = std::chrono::steady_clock::now();
    if (now < g_pad.next_scan)
        return false;
    g_pad.next_scan = now + rescan_interval;

    if (!g_pad.get_state)
        g_pad.get_state = find_loaded_xinput();
    if (!g_pad.get_state)
        return false;
    for (DWORD slot = 0u; slot < xinput_slot_count; ++slot) {
        raw = XInputStateRaw{};
        if (g_pad.get_state(slot, &raw) == ERROR_SUCCESS) {
            g_pad.active_slot = slot;
            out_state = read_slot(raw);
            out_slot = slot;
            return true;
        }
    }
    return false;
}
#endif

bool poll_game_input(PadState& out_state) noexcept
{
    const auto base = g_pad_game_image_base.load(std::memory_order_relaxed);
    if (base == 0u)
        return false;
    vise::core::GameInputPadState raw{};
    // Non-blocking snapshot read; GameInputRuntime's lazy worker owns polling & 500 ms backoff.
    // Adopts vise_core's game_input_fallback. auto skips native_input.dll.
    if (!vise::core::read_game_input_pad(base, raw) || !raw.connected)
        return false;
    out_state = make_game_input_pad_state(raw.buttons, raw.left_trigger, raw.right_trigger,
                                          raw.left_x, raw.left_y, raw.right_x, raw.right_y);
    return true;
}

} // namespace

PadState make_game_input_pad_state(std::uint32_t buttons, float left_trigger,
                                   float right_trigger, float left_x, float left_y,
                                   float right_x, float right_y) noexcept
{
    const auto clamp_trigger = [](float value) noexcept -> float {
        if (!std::isfinite(value))
            return 0.0f;
        return std::clamp(value, 0.0f, 1.0f);
    };
    const auto normalize_game_input_stick = [](float value, int dead_zone) noexcept -> float {
        if (!std::isfinite(value))
            return 0.0f;
        const float clamped = std::clamp(value, -1.0f, 1.0f);
        const auto raw = static_cast<std::int16_t>(clamped * static_cast<float>(stick_max));
        return normalize_stick(raw, dead_zone);
    };
    PadState state{};
    state.connected = true;
    // GameInputGamepadButtons bits (gameinput.h).
    if (buttons & 0x0001u)
        state.buttons |= pad_start;
    if (buttons & 0x0002u)
        state.buttons |= pad_back;
    if (buttons & 0x0004u)
        state.buttons |= pad_a;
    if (buttons & 0x0008u)
        state.buttons |= pad_b;
    if (buttons & 0x0010u)
        state.buttons |= pad_x;
    if (buttons & 0x0020u)
        state.buttons |= pad_y;
    if (buttons & 0x0040u)
        state.buttons |= pad_dpad_up;
    if (buttons & 0x0080u)
        state.buttons |= pad_dpad_down;
    if (buttons & 0x0100u)
        state.buttons |= pad_dpad_left;
    if (buttons & 0x0200u)
        state.buttons |= pad_dpad_right;
    if (buttons & 0x0400u)
        state.buttons |= pad_left_shoulder;
    if (buttons & 0x0800u)
        state.buttons |= pad_right_shoulder;
    if (buttons & 0x1000u)
        state.buttons |= pad_left_stick;
    if (buttons & 0x2000u)
        state.buttons |= pad_right_stick;
    constexpr float trigger_edge = static_cast<float>(trigger_threshold) / 255.0f;
    state.axes[pad_axis_lx] = normalize_game_input_stick(left_x, left_stick_dead_zone);
    state.axes[pad_axis_ly] = normalize_game_input_stick(left_y, left_stick_dead_zone);
    state.axes[pad_axis_rx] = normalize_game_input_stick(right_x, right_stick_dead_zone);
    state.axes[pad_axis_ry] = normalize_game_input_stick(right_y, right_stick_dead_zone);
    state.axes[pad_axis_lt] = clamp_trigger(left_trigger);
    state.axes[pad_axis_rt] = clamp_trigger(right_trigger);
    if (state.axes[pad_axis_lt] > trigger_edge)
        state.buttons |= pad_left_trigger;
    if (state.axes[pad_axis_rt] > trigger_edge)
        state.buttons |= pad_right_trigger;
    state.type = PadType::Generic;
    state.backend = PadBackendKind::GameInput;
    assign_pad_name(state, "GameInput Controller");
    return state;
}

std::string_view pad_type_name(PadType type) noexcept
{
    switch (type) {
    case PadType::DualSense:
        return "dualsense";
    case PadType::DualShock:
        return "dualshock";
    case PadType::Xbox:
        return "xbox";
    case PadType::Nintendo:
        return "nintendo";
    case PadType::Generic:
        return "generic";
    case PadType::None:
        return "none";
    }
    return "none";
}

std::string_view pad_backend_name(PadBackendKind backend) noexcept
{
    switch (backend) {
    case PadBackendKind::Sdl3:
        return "sdl3";
    case PadBackendKind::XInput:
        return "xinput";
    case PadBackendKind::Evdev:
        return "evdev";
    case PadBackendKind::GameInput:
        return "gameinput";
    case PadBackendKind::Hid:
        return "hid";
    case PadBackendKind::None:
        return "none";
    }
    return "none";
}

std::uint32_t resolve_pad_button(std::string_view name) noexcept
{
    std::array<char, max_pad_name_bytes> buffer{};
    std::string_view upper;
    if (!to_upper_name(name, buffer, upper))
        return 0u;
    for (const auto& entry : kPadButtons) {
        if (entry.name == upper)
            return entry.mask;
    }
    return 0u;
}

int resolve_pad_axis(std::string_view name) noexcept
{
    std::array<char, max_pad_name_bytes> buffer{};
    std::string_view upper;
    if (!to_upper_name(name, buffer, upper))
        return -1;
    for (const auto& entry : kPadAxes) {
        if (entry.name == upper)
            return static_cast<int>(entry.index);
    }
    return -1;
}

PadType classify_sdl3_pad_type(int sdl_gamepad_type, std::uint16_t vendor_id,
                               std::uint16_t product_id, std::string_view name) noexcept
{
    switch (sdl_gamepad_type) {
    case sdl3::kTypePs5:
        return PadType::DualSense;
    case sdl3::kTypePs3:
    case sdl3::kTypePs4:
        return PadType::DualShock;
    case sdl3::kTypeXbox360:
    case sdl3::kTypeXboxOne:
        return PadType::Xbox;
    case sdl3::kTypeNintendoSwitchPro:
    case sdl3::kTypeNintendoSwitchJoyconLeft:
    case sdl3::kTypeNintendoSwitchJoyconRight:
    case sdl3::kTypeNintendoSwitchJoyconPair:
    case sdl3::kTypeGameCube:
        return PadType::Nintendo;
    default:
        break;
    }

    if (vendor_id == sdl3::kVendorSony) {
        if (product_id == sdl3::kProductDualSense || product_id == sdl3::kProductDualSenseEdge)
            return PadType::DualSense;
        if (product_id == sdl3::kProductDualShock4V1 ||
            product_id == sdl3::kProductDualShock4V2 ||
            product_id == sdl3::kProductDualShock4Dongle ||
            product_id == sdl3::kProductDualShock3)
            return PadType::DualShock;
        if (contains_ascii_icase(name, "dualsense") || contains_ascii_icase(name, "ps5"))
            return PadType::DualSense;
        return PadType::DualShock;
    }
    if (vendor_id == sdl3::kVendorMicrosoft)
        return PadType::Xbox;
    if (vendor_id == sdl3::kVendorNintendo)
        return PadType::Nintendo;

    if (!name.empty()) {
        if (contains_ascii_icase(name, "dualsense") || contains_ascii_icase(name, "ps5"))
            return PadType::DualSense;
        if (contains_ascii_icase(name, "dualshock") || contains_ascii_icase(name, "ps4") ||
            contains_ascii_icase(name, "ps3") || contains_ascii_icase(name, "playstation"))
            return PadType::DualShock;
        if (contains_ascii_icase(name, "xbox"))
            return PadType::Xbox;
        if (contains_ascii_icase(name, "nintendo") || contains_ascii_icase(name, "switch") ||
            contains_ascii_icase(name, "joy-con"))
            return PadType::Nintendo;
    }

    return PadType::Generic;
}

PadState make_pad_state(std::uint16_t buttons, std::uint8_t left_trigger,
                        std::uint8_t right_trigger, std::int16_t lx, std::int16_t ly,
                        std::int16_t rx, std::int16_t ry) noexcept
{
    PadState state{};
    state.connected = true;
    state.buttons = buttons;
    if (left_trigger > trigger_threshold)
        state.buttons |= pad_left_trigger;
    if (right_trigger > trigger_threshold)
        state.buttons |= pad_right_trigger;
    state.axes[pad_axis_lx] = normalize_stick(lx, left_stick_dead_zone);
    state.axes[pad_axis_ly] = normalize_stick(ly, left_stick_dead_zone);
    state.axes[pad_axis_rx] = normalize_stick(rx, right_stick_dead_zone);
    state.axes[pad_axis_ry] = normalize_stick(ry, right_stick_dead_zone);
    state.axes[pad_axis_lt] = static_cast<float>(left_trigger) / 255.0f;
    state.axes[pad_axis_rt] = static_cast<float>(right_trigger) / 255.0f;
    state.type = PadType::Xbox;
    state.backend = PadBackendKind::XInput;
    assign_pad_name(state, "XInput Controller");
    return state;
}

PadState make_sony_pad_state(const vise::core::SonyPadState& raw) noexcept
{
    if (!raw.connected)
        return PadState{};
    PadState state = make_pad_state(static_cast<std::uint16_t>(raw.buttons), raw.left_trigger,
                                    raw.right_trigger, raw.left_x, raw.left_y, raw.right_x,
                                    raw.right_y);
    if ((raw.buttons & vise::core::sony_pad_guide) != 0u)
        state.buttons |= pad_guide;
    if ((raw.buttons & vise::core::sony_pad_touchpad) != 0u)
        state.buttons |= pad_touchpad;
    state.type = raw.model == vise::core::SonyPadModel::dualsense ? PadType::DualSense
                                                                  : PadType::DualShock;
    state.backend = PadBackendKind::Hid;
    assign_pad_name(state, default_name_for_type(state.type));
    return state;
}

PadState make_sdl3_pad_state(std::uint32_t buttons, std::int16_t left_trigger,
                             std::int16_t right_trigger, std::int16_t lx, std::int16_t ly,
                             std::int16_t rx, std::int16_t ry, PadType type,
                             std::string_view name) noexcept
{
    PadState state{};
    state.connected = true;
    state.buttons = buttons;
    const int lt_clamped = left_trigger > 0 ? static_cast<int>(left_trigger) : 0;
    const int rt_clamped = right_trigger > 0 ? static_cast<int>(right_trigger) : 0;
    if (lt_clamped > sdl3_trigger_threshold)
        state.buttons |= pad_left_trigger;
    if (rt_clamped > sdl3_trigger_threshold)
        state.buttons |= pad_right_trigger;
    state.axes[pad_axis_lx] = normalize_stick(lx, left_stick_dead_zone);
    state.axes[pad_axis_ly] = normalize_stick(negate_stick_axis(ly), left_stick_dead_zone);
    state.axes[pad_axis_rx] = normalize_stick(rx, right_stick_dead_zone);
    state.axes[pad_axis_ry] = normalize_stick(negate_stick_axis(ry), right_stick_dead_zone);
    state.axes[pad_axis_lt] =
        std::min<float>(static_cast<float>(lt_clamped) / static_cast<float>(stick_max), 1.0f);
    state.axes[pad_axis_rt] =
        std::min<float>(static_cast<float>(rt_clamped) / static_cast<float>(stick_max), 1.0f);
    state.type = (type == PadType::None) ? PadType::Generic : type;
    state.backend = PadBackendKind::Sdl3;
    assign_pad_name(state, name.empty() ? default_name_for_type(state.type) : name);
    return state;
}

void set_sdl3_test_api(const Sdl3GamepadApi* api) noexcept
{
    shutdown_pad_backend();
    if (api != nullptr) {
        g_sdl3_test_api_storage = *api;
        g_has_sdl3_test_api = true;
    } else {
        g_sdl3_test_api_storage = Sdl3GamepadApi{};
        g_has_sdl3_test_api = false;
    }
}

void set_pad_game_image_base(std::uint64_t image_base) noexcept
{
    g_pad_game_image_base.store(image_base, std::memory_order_relaxed);
}

void request_pad_polling() noexcept
{
    g_pad.requested_since_poll = true;
    g_pad.idle_disconnected_ticks = 0u;
    if (g_pad.requested)
        return;
    g_pad.requested = true;
    poll_pad_backend();
}

namespace {
HostPadFn g_host_pad_fn = nullptr;
} // namespace

void set_host_pad_fn(HostPadFn fn) noexcept
{
    g_host_pad_fn = fn;
}

bool pad_polling_requested() noexcept
{
    return g_pad.requested;
}

void poll_pad_backend() noexcept
{
    if (!g_pad.requested)
        return;
    if (g_test_pad_on) {
        g_pad.state = g_test_pad;
        return;
    }
    if (g_host_pad_fn != nullptr) {
        PadState host_state{};
        if (g_host_pad_fn(host_state)) {
            g_pad.state = host_state;
            return;
        }
    }

    const bool asked_recently = g_pad.requested_since_poll;
    g_pad.requested_since_poll = false;
    if (asked_recently) {
        g_pad.idle_disconnected_ticks = 0u;
    } else if (!g_pad.state.connected) {
        ++g_pad.idle_disconnected_ticks;
        if (g_pad.idle_disconnected_ticks >= pad_idle_release_ticks) {
            g_pad.requested = false;
            g_pad.idle_disconnected_ticks = 0u;
            return;
        }
    }

    PadState sdl_state{};
    bool sdl_is_virtual = false;
    const bool sdl_connected = poll_sdl3(sdl_state, sdl_is_virtual);

    if (sdl_connected && is_playstation_or_nintendo(sdl_state.type)) {
        g_pad.state = sdl_state;
        g_pad.last_used_sdl3 = true;
        return;
    }

#ifdef _WIN32
    if (!sdl_connected && g_pad.last_used_sdl3) {
        // SDL3 pad just disconnected: allow immediate XInput/GameInput fallback without rescan delay.
        g_pad.next_scan = {};
    }
    PadState xinput_state{};
    DWORD xinput_slot = xinput_slot_count;
    const bool xinput_connected = poll_xinput(xinput_state, xinput_slot);

    if (sdl_connected && !sdl_is_virtual && (!xinput_connected || xinput_slot != 0u)) {
        g_pad.state = sdl_state;
        g_pad.last_used_sdl3 = true;
        return;
    }
    if (xinput_connected) {
        g_pad.state = xinput_state;
        g_pad.last_used_sdl3 = false;
        return;
    }
#endif

    if (sdl_connected) {
        g_pad.state = sdl_state;
        g_pad.last_used_sdl3 = true;
        return;
    }

    PadState game_input_state{};
    if (poll_game_input(game_input_state)) {
        g_pad.state = game_input_state;
        g_pad.last_used_sdl3 = false;
        return;
    }

    vise::core::SonyPadState sony_state{};
    if (vise::core::read_sony_pad(sony_state)) {
        g_pad.state = make_sony_pad_state(sony_state);
        g_pad.last_used_sdl3 = false;
        return;
    }

    g_pad.state = PadState{};
    g_pad.last_used_sdl3 = false;
}

const PadState& current_pad_state() noexcept
{
    return g_pad.state;
}

std::string_view current_pad_type() noexcept
{
    return pad_type_name(g_pad.state.connected ? g_pad.state.type : PadType::None);
}

std::string_view current_pad_name() noexcept
{
    return g_pad.state.connected ? g_pad.state.name_view() : std::string_view{};
}

std::string_view current_pad_backend() noexcept
{
    return pad_backend_name(g_pad.state.connected ? g_pad.state.backend : PadBackendKind::None);
}

void reset_test_pad() noexcept
{
    g_test_pad = PadState{};
    g_test_pad_on = true;
    g_pad.state = g_test_pad;
}

bool set_test_pad(std::string_view name, float value) noexcept
{
    if (!std::isfinite(value))
        return false;
    PadState next = g_test_pad_on ? g_test_pad : PadState{};
    const auto trigger_bit = [](int axis) noexcept {
        return axis == static_cast<int>(pad_axis_lt) ? pad_left_trigger : pad_right_trigger;
    };
    // A trigger counts as pressed past the same point as an XInput trigger.
    constexpr float trigger_down = static_cast<float>(trigger_threshold) / 255.0f;
    if (const int axis = resolve_pad_axis(name); axis >= 0) {
        const bool trigger = axis == static_cast<int>(pad_axis_lt) || axis == static_cast<int>(pad_axis_rt);
        if (value < (trigger ? 0.0f : -1.0f) || value > 1.0f)
            return false;
        next.axes[static_cast<std::size_t>(axis)] = value;
        if (trigger) {
            if (value > trigger_down)
                next.buttons |= trigger_bit(axis);
            else
                next.buttons &= ~trigger_bit(axis);
        }
    } else {
        const std::uint32_t mask = resolve_pad_button(name);
        if (mask == 0u)
            return false;
        const bool down = value != 0.0f;
        next.buttons = down ? (next.buttons | mask) : (next.buttons & ~mask);
        // A trigger held by its button name (L2, R2) is all the way down.
        if (mask == pad_left_trigger)
            next.axes[pad_axis_lt] = down ? 1.0f : 0.0f;
        if (mask == pad_right_trigger)
            next.axes[pad_axis_rt] = down ? 1.0f : 0.0f;
    }
    if (!next.connected) {
        next.connected = true;
        next.type = PadType::Generic;
        assign_pad_name(next, "VISE test pad");
    }
    g_test_pad = next;
    g_test_pad_on = true;
    g_pad.state = g_test_pad;
    return true;
}

void shutdown_pad_backend() noexcept
{
    release_sdl3_runtime(g_pad.sdl3);
    vise::core::release_game_input_runtime();
    vise::core::release_sony_pad();
    g_pad = PadBackend{};
}

} // namespace vise::luau
