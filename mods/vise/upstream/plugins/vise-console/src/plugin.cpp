#include "console_engine.hpp"
#include "log_file.hpp"

#include <algorithm>
#include <charconv>
#include <chrono>
#include <memory>
#include <optional>
#include <utility>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#endif
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// PengVIn Linux port: the host's mod/data folders and PengVIn host hooks for memory/capture.
extern "C" bool pengvin_vise_read_code(const void* site, uint8_t* out, size_t len) noexcept;
extern "C" uint64_t pengvin_vise_title_base() noexcept;
extern "C" void pengvin_vise_set_console_capture(int32_t open) noexcept;
extern "C" const char* pengvin_vise_mod_dir() noexcept;
extern "C" const char* pengvin_vise_data_dir() noexcept;
#endif

namespace {
namespace fs = std::filesystem;
using vise::console::Engine;
using vise::console::LogFile;

struct Settings {
    uint32_t toggle = 0xC0;
    bool log = true;
    bool show_log = true;
    size_t lines = 256;
};

bool enabled(const std::string& value)
{
    return value != "0" && value != "false" && value != "off";
}

fs::path pluginDirectory()
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    HMODULE self{};
    static const char marker = 0;
    if (GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                           GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, &marker, &self)) {
        wchar_t path[32768]{};
        const auto n = GetModuleFileNameW(self, path, static_cast<DWORD>(std::size(path)));
        if (n && n < std::size(path))
            return fs::path(path).parent_path();
    }
#else
    // PengVIn Linux port: the console is linked into libvise.so, so the mod folder plays upstream's
    // VISE root and <mod_dir>/plugins its plugins folder (root = parent, as on Windows).
    if (const char* mod = pengvin_vise_mod_dir(); mod && *mod)
        return fs::path(mod) / "plugins";
#endif
    return fs::current_path() / "plugins";
}

Settings settings(const fs::path& file)
{
    Settings config;
    std::ifstream input(file);
    for (std::string line; std::getline(input, line);) {
        line = line.substr(0, line.find_first_of(";#"));
        std::erase_if(line, [](char c) { return c == ' ' || c == '\t' || c == '\r'; });
        const auto pos = line.find('=');
        if (pos == line.npos)
            continue;
        const auto key = line.substr(0, pos), value = line.substr(pos + 1);
        if (key == "log_calls") {
            config.log = enabled(value);
            continue;
        }
        if (key == "show_log") {
            config.show_log = enabled(value);
            continue;
        }
        try {
            size_t end = 0;
            const auto n = std::stoul(value, &end, 0);
            if (!n || end != value.size())
                continue;
            if (key == "toggle_vk" && n <= 255)
                config.toggle = static_cast<uint32_t>(n);
            if (key == "max_output_lines")
                config.lines = n;
        } catch (const std::exception&) {
            // Ignore malformed settings independently.
        }
    }
    return config;
}

#ifdef _WIN32
bool guardedCopy(void* dest, const void* src, size_t count)
{
#ifdef _MSC_VER
    __try {
        std::memcpy(dest, src, count);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    SIZE_T copied = 0;
    return ReadProcessMemory(GetCurrentProcess(), src, dest, count, &copied) && copied == count;
#endif
}

bool readMemory(uint64_t address, std::span<uint8_t> bytes)
{
    while (!bytes.empty()) {
        MEMORY_BASIC_INFORMATION region{};
        auto src = reinterpret_cast<const void*>(address);
        if (!VirtualQuery(src, &region, sizeof(region)) || region.State != MEM_COMMIT ||
            (region.Protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0)
            return false;
        constexpr DWORD readable = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                   PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
        if (!(region.Protect & readable))
            return false;
        const size_t offset = static_cast<size_t>(address - reinterpret_cast<uintptr_t>(region.BaseAddress));
        if (offset >= region.RegionSize)
            return false;
        const size_t n = std::min(bytes.size(), region.RegionSize - offset);
        if (!guardedCopy(bytes.data(), src, n))
            return false;
        bytes = bytes.subspan(n);
        address += n;
    }
    return true;
}

uint64_t moduleBase(const std::string& name)
{
    return reinterpret_cast<uintptr_t>(GetModuleHandleA(name == "module" ? nullptr : name.c_str()));
}

char translate(uint32_t vk, bool shift)
{
    if (vk >= 'A' && vk <= 'Z')
        return static_cast<char>(vk + (shift ? 0 : 32));
    if (vk >= '0' && vk <= '9')
        return shift ? ")!@#$%^&*("[vk - '0'] : static_cast<char>(vk);
    if (vk >= VK_NUMPAD0 && vk <= VK_NUMPAD9)
        return static_cast<char>('0' + vk - VK_NUMPAD0);
    if (vk == VK_SPACE)
        return ' ';
    if (vk >= VK_OEM_1 && vk <= VK_OEM_3)
        return (shift ? ":+<_>?~" : ";=,-./`")[vk - VK_OEM_1];
    if (vk >= VK_OEM_4 && vk <= VK_OEM_7)
        return (shift ? "{|}\"" : "[\\]'")[vk - VK_OEM_4];
    return 0;
}
#else
// PengVIn Linux port: read memory via PengVIn host memory API, resolve title base, and translate VK codes.
bool readMemory(uint64_t address, std::span<uint8_t> bytes)
{
    if (address == 0u || bytes.empty())
        return false;
    return pengvin_vise_read_code(reinterpret_cast<const void*>(static_cast<uintptr_t>(address)),
                                  bytes.data(), bytes.size());
}

uint64_t moduleBase(const std::string& name)
{
    if (name.empty() || name == "module")
        return pengvin_vise_title_base();
    // Other names are Windows modules of the title process; PengVIn exposes only the title image.
    return 0u;
}

char translate(uint32_t vk, bool shift)
{
    if (vk >= 'A' && vk <= 'Z')
        return static_cast<char>(vk + (shift ? 0 : 32));
    if (vk >= '0' && vk <= '9')
        return shift ? ")!@#$%^&*("[vk - '0'] : static_cast<char>(vk);
    if (vk >= 0x60u && vk <= 0x69u) // VK_NUMPAD0..VK_NUMPAD9
        return static_cast<char>('0' + vk - 0x60u);
    if (vk == 0x20u) // VK_SPACE
        return ' ';
    if (vk >= 0xBAu && vk <= 0xC0u) // VK_OEM_1..VK_OEM_3
        return (shift ? ":+<_>?~" : ";=,-./`")[vk - 0xBAu];
    if (vk >= 0xDBu && vk <= 0xDEu) // VK_OEM_4..VK_OEM_7
        return (shift ? "{|}\"" : "[\\]'")[vk - 0xDBu];
    return 0;
}
#endif

struct State {
    vise::Host host;
    vise_handle_t tick{}, hud{}, key{};
    Settings config;
    Engine engine;
    std::mutex editor;
    bool open = false;
    std::string input;
    vise::console::Completion completion;
    uint64_t log_sequence = 0;
    bool host_log = false;
    std::optional<LogFile> log_file;
    double log_poll = 0;

    State(vise::Host api, Settings prefs)
        : host(api), config(prefs), engine([api](uint64_t hash, vise::NativeCall& args) {
              return api.invoke_native(hash, args);
          }, readMemory, moduleBase, prefs.lines)
    {
        engine.show_log(prefs.show_log);
    }

    static void VISE_CALL onLogLine(void* user, uint64_t, vise_log_level_t level,
                                    vise_str_view_t message)
    {
        static_cast<Engine*>(user)->log(level, std::string_view(message.data, message.len));
    }

    // Script thread only. Lines are read while hidden so "log on" starts from now.
    void pollLog(double dt)
    {
        if (host_log) {
            (void)host.read_log(log_sequence, onLogLine, &engine, &log_sequence);
        } else if (log_file && (log_poll += dt) >= 0.25) {
            log_poll = 0;
            log_file->poll([this](vise_log_level_t level, std::string_view text) {
                engine.log(level, text);
            });
        }
    }

    void edit(std::string text)
    {
        input = std::move(text);
        completion.update(engine.catalog, input);
    }

    void setOpen(bool next)
    {
        if (open == next)
            return;
        open = next;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        using SetCaptureFn = void (VISE_CALL *)(int);
        if (HMODULE core = ::GetModuleHandleW(L"vise_core.dll")) {
            if (auto fn = reinterpret_cast<SetCaptureFn>(::GetProcAddress(core, "vise_core_set_input_capture")))
                fn(open ? 1 : 0);
        }
#else
        // PengVIn Linux port: capture keyboard input while the console is open.
        pengvin_vise_set_console_capture(open ? 1 : 0);
#endif
    }

    void unregister()
    {
        {
            std::lock_guard lock(editor);
            setOpen(false);
        }
        if (key.id)
            host.unregister_key(key);
        if (hud.id)
            host.unregister_hud(hud);
        if (tick.id)
            host.unregister_tick(tick);
    }
};

std::mutex lifecycle;
std::shared_ptr<State> active;

std::shared_ptr<State> current()
{
    std::lock_guard lock(lifecycle);
    return active;
}

void disableGameControlsWhileOpen(const vise::Host& host)
{
    static constexpr uint64_t kDisableControlAction = 0xF863094301664992ULL;
    static constexpr std::string_view kControls[] = {
        "INPUT_MOVE_LR", "INPUT_MOVE_UD", "INPUT_MOVE_UP_ONLY", "INPUT_MOVE_DOWN_ONLY",
        "INPUT_MOVE_LEFT_ONLY", "INPUT_MOVE_RIGHT_ONLY", "INPUT_SPRINT", "INPUT_JUMP",
        "INPUT_DUCK", "INPUT_ENTER", "INPUT_VEH_EXIT", "INPUT_VEH_ACCELERATE",
        "INPUT_VEH_BRAKE", "INPUT_VEH_MOVE_LR", "INPUT_VEH_MOVE_UD", "INPUT_VEH_HANDBRAKE",
        "INPUT_VEH_HORN", "INPUT_VEH_ATTACK", "INPUT_VEH_AIM", "INPUT_ATTACK", "INPUT_AIM",
        "INPUT_RELOAD", "INPUT_COVER", "INPUT_MELEE_ATTACK_LIGHT", "INPUT_MELEE_ATTACK_HEAVY",
        "INPUT_PHONE", "INPUT_CELLPHONE_CANCEL", "INPUT_OPEN_WHEEL_MENU", "INPUT_CHARACTER_WHEEL",
        "INPUT_SELECT_WEAPON", "INPUT_NEXT_CAMERA", "INPUT_LOOK_BEHIND", "INPUT_CONTEXT",
        "INPUT_CONTEXT_Y", "INPUT_HUD_SPECIAL", "INPUT_SPECIAL_ABILITY",
        "INPUT_FRONTEND_PAUSE", "INPUT_FRONTEND_PAUSE_ALTERNATE", "INPUT_FRONTEND_UP",
        "INPUT_FRONTEND_DOWN", "INPUT_FRONTEND_LEFT", "INPUT_FRONTEND_RIGHT",
        "INPUT_FRONTEND_ACCEPT", "INPUT_FRONTEND_CANCEL", "INPUT_FRONTEND_X", "INPUT_FRONTEND_Y",
        "INPUT_GAME_MENU_UP", "INPUT_GAME_MENU_DOWN", "INPUT_GAME_MENU_LEFT", "INPUT_GAME_MENU_RIGHT",
        "INPUT_GAME_MENU_ACCEPT", "INPUT_GAME_MENU_CANCEL", "INPUT_GAME_MENU_OPTION",
        "INPUT_GAME_MENU_TAB_LEFT", "INPUT_GAME_MENU_TAB_RIGHT",
    };
    static const auto kHashes = [] {
        std::vector<uint32_t> out;
        out.reserve(std::size(kControls));
        for (const auto name : kControls) {
            uint32_t h = 0u;
            for (const char ch : name) {
                const auto c = static_cast<unsigned char>(ch >= 'A' && ch <= 'Z' ? (ch + 32) : ch);
                h += c;
                h += (h << 10);
                h ^= (h >> 6);
            }
            h += (h << 3);
            h ^= (h >> 11);
            h += (h << 15);
            out.push_back(h);
        }
        return out;
    }();
    for (const int32_t group : {0, 2}) {
        for (const uint32_t hash : kHashes) {
            vise::NativeCall args{};
            (void)args.push_i32(group);
            (void)args.push_u32(hash);
            (void)args.push_bool(true);
            (void)host.invoke_native(kDisableControlAction, args);
        }
    }
}

void VISE_CALL onTick(void*, double dt) try
{
    if (auto state = current()) {
        state->pollLog(dt);
        bool is_open = false;
        {
            std::lock_guard lock(state->editor);
            is_open = state->open;
        }
        if (is_open)
            disableGameControlsWhileOpen(state->host);
        state->engine.drain();
    }
} catch (...) {}

void VISE_CALL onKey(void*, uint32_t vk, int32_t down, uint32_t mods) try
{
    auto s = current();
    if (!down || !s)
        return;
    std::lock_guard lock(s->editor);
    if (vk == s->config.toggle) {
        if (!(mods & VISE_KEY_MOD_REPEAT))
            s->setOpen(!s->open);
        return;
    }
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    if (!s->open || (mods & (VISE_KEY_MOD_CTRL | VISE_KEY_MOD_ALT)))
        return;
    switch (vk) {
    case VK_ESCAPE: s->setOpen(false); break;
    case VK_RETURN:
        s->engine.submit(s->input);
        s->edit({});
        break;
    case VK_BACK:
        if (!s->input.empty())
            s->edit(s->input.substr(0, s->input.size() - 1));
        break;
    case VK_UP:
    case VK_DOWN: s->edit(s->engine.navigate(vk == VK_UP ? -1 : 1, s->input)); break;
    case VK_PRIOR:
    case VK_NEXT: s->engine.scroll(vk == VK_PRIOR ? 6 : -6); break;
    case VK_TAB: s->completion.cycle(s->input); break;
    default:
        if (const char c = translate(vk, (mods & VISE_KEY_MOD_SHIFT) != 0); c && s->input.size() < 1024)
            s->edit(s->input + c);
    }
#else
    // PengVIn Linux port: handle console typing using standard VK codes.
    if (!s->open || (mods & (VISE_KEY_MOD_CTRL | VISE_KEY_MOD_ALT)))
        return;
    switch (vk) {
    case 0x1Bu: s->setOpen(false); break; // VK_ESCAPE
    case 0x0Du: // VK_RETURN
        s->engine.submit(s->input);
        s->edit({});
        break;
    case 0x08u: // VK_BACK
        if (!s->input.empty())
            s->edit(s->input.substr(0, s->input.size() - 1));
        break;
    case 0x26u: // VK_UP
    case 0x28u: // VK_DOWN
        s->edit(s->engine.navigate(vk == 0x26u ? -1 : 1, s->input));
        break;
    case 0x21u: // VK_PRIOR
    case 0x22u: // VK_NEXT
        s->engine.scroll(vk == 0x21u ? 6 : -6);
        break;
    case 0x09u: // VK_TAB
        s->completion.cycle(s->input);
        break;
    default:
        if (const char c = translate(vk, (mods & VISE_KEY_MOD_SHIFT) != 0); c && s->input.size() < 1024)
            s->edit(s->input + c);
    }
#endif
} catch (...) {}

void VISE_CALL onHud(void*, const vise_draw_api_v1* d) try
{
    auto s = current();
    if (!s || !d || d->size < sizeof(*d) || !d->draw_rect || !d->draw_text)
        return;
    std::string input;
    std::vector<std::string> suggestions;
    {
        std::lock_guard lock(s->editor);
        if (!s->open)
            return;
        input = s->input;
        const auto& matches = s->completion.matches;
        for (size_t i = 0; i < std::min<size_t>(4, matches.size()); ++i)
            suggestions.push_back(matches[(s->completion.next + i) % matches.size()]);
    }
    const float w = d->viewport_width, h = d->viewport_height * 0.42f;
    if (w < 180 || h < 90)
        return;
    struct Color { float r, g, b; };
    constexpr Color mint{0.29f, 0.93f, 0.8f}, white{0.91f, 0.94f, 1.0f};
    constexpr Color gray{0.63f, 0.71f, 0.84f}, red{1, 0.44f, 0.53f};
    constexpr Color amber{1, 0.78f, 0.38f}, blue{0.55f, 0.75f, 1}, dim{0.47f, 0.53f, 0.63f};
    auto color = [&](std::string_view line) {
        if (line.starts_with("[ERROR] ") || line.starts_with('!'))
            return red;
        if (line.starts_with("[WARN] "))
            return amber;
        if (line.starts_with("[INFO] "))
            return blue;
        if (line.starts_with("[DEBUG] ") || line.starts_with("[TRACE] "))
            return dim;
        return line.starts_with('>') ? gray : line.starts_with('=') ? mint : white;
    };
    auto text = [d](float x, float y, std::string_view str, Color c, int align = VISE_TEXT_ALIGN_LEFT) {
        d->draw_text(d->ctx, x, y, vise::view(str), 1.0f, c.r, c.g, c.b, 1, align);
    };
    auto width = [d](std::string_view str) {
        float x = static_cast<float>(str.size()) * 8, y = 0;
        if (d->measure_text)
            d->measure_text(d->ctx, vise::view(str), 1, &x, &y);
        return x;
    };
    d->draw_rect(d->ctx, 0, 0, w, h, .035f, .046f, .08f, .92f, 0);
    d->draw_rect(d->ctx, 0, 0, w, 32, .09f, .12f, .18f, .98f, 0);
    text(16, 8, "VISE  /  NATIVE CONSOLE", mint);
    text(w - 16, 8, std::to_string(s->engine.catalog.size()) + " natives", gray, VISE_TEXT_ALIGN_RIGHT);
    float y = h - 56;
    auto lines = s->engine.visible(static_cast<size_t>((h - 70) / 19));
    if (lines.empty())
        text(16, y, "Type help for commands    /    Tab completes names    /    Esc closes", gray);
    for (auto it = lines.rbegin(); it != lines.rend(); ++it, y -= 19)
        text(16, y, *it, color(*it));
    d->draw_rect(d->ctx, 0, h - 32, w, 32, .07f, .09f, .14f, 1, 0);
    d->draw_rect(d->ctx, 0, h - 2, w, 2, mint.r, mint.g, mint.b, 1, 0);
    text(16, h - 25, ">", mint);
    std::string_view tail(input);
    while (!tail.empty() && width(tail) > w - 52)
        tail.remove_prefix(std::min<size_t>(8, tail.size()));
    text(34, h - 25, tail, white);
    using namespace std::chrono;
    if (duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count() % 1000 < 550)
        d->draw_rect(d->ctx, 36 + width(tail), h - 24, 2, 15, mint.r, mint.g, mint.b, 1, 0);
    if (!suggestions.empty()) {
        const float left = std::max(8.f, w - 480);
        y = h - 40 - 20 * static_cast<float>(suggestions.size());
        d->draw_rect(d->ctx, left, y - 5, w - left - 8, h - 32 - y, .10f, .14f, .21f, 1, 5);
        for (const auto& match : suggestions) {
            text(left + 10, y, match, &match == &suggestions.front() ? mint : white);
            y += 20;
        }
    }
} catch (...) {}
} // namespace

VISE_PLUGIN_ENTRY(const vise_host_api_v1* host, vise_plugin_info_v1* info) try
{
    if (!host || host->size < offsetof(vise_host_api_v1, register_pause_entry) ||
        host->abi_major != 1 || host->abi_minor < 4)
        return VISE_ERR_ABI_MISMATCH;
    if (!host->unregister_tick || !host->unregister_key || !host->unregister_hud)
        return VISE_ERR_NOT_SUPPORTED;
    if (auto status = vise::fill_info(info, "vise-console", "1.0.0", "VISE"); status != VISE_OK)
        return status;
    info->abi_minor = 4;
    const auto dir = pluginDirectory();
    const vise::Host api(host);
    auto s = std::make_shared<State>(api, settings(dir / "vise-console.ini"));
    const auto root = dir.parent_path();
    if (!s->engine.catalog.load(root / "profiles" / "1.0.2.1.json"))
        api.log(VISE_LOG_WARN, "vise-console: missing native map, raw hashes available");
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const auto log_dir = root;
#else
    // PengVIn Linux port: writable files go to the mod's data folder, not its install folder.
    const char* data = pengvin_vise_data_dir();
    const auto log_dir = data && *data ? fs::path(data) : fs::path();
#endif
    if (s->config.log && (log_dir.empty() || !s->engine.open_log(log_dir / "vise_console.log")))
        api.log(VISE_LOG_WARN, "vise-console: cannot open vise_console.log");
    s->host_log = api.has_capability("log_read");
    if (!s->host_log)
        s->log_file.emplace(root / "vise.log");
    {
        std::lock_guard lock(lifecycle);
        if (active)
            return VISE_ERR_ALREADY_REGISTERED;
        active = s;
    }
    auto status = api.register_tick(onTick, nullptr, &s->tick);
    if (status == VISE_OK)
        status = api.register_hud(onHud, nullptr, &s->hud);
    if (status == VISE_OK)
        status = api.register_key(onKey, nullptr, &s->key);
    if (status != VISE_OK) {
        {
            std::lock_guard lock(lifecycle);
            active.reset();
        }
        s->unregister();
        return status;
    }
    api.log(VISE_LOG_INFO, "vise-console ready");
    return VISE_OK;
} catch (...) {
    return VISE_ERR_INTERNAL;
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1* host)
{
    std::shared_ptr<State> s;
    {
        std::lock_guard lock(lifecycle);
        if (!active || active->host.get() != host)
            return;
        s = std::move(active);
    }
    s->unregister();
}
