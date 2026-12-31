// PengVIn port: vicehook_platform.hpp's answers, and the PengVIn side of upstream's
// vicehook_keys.cpp (runner import patches) and vicehook_pad.cpp (XInput and SDL polling).

#include "vicehook_platform.hpp"

#include "pengvin_host.hpp"
#include "vicehook_keys.hpp"
#include "vicehook_pad.hpp"

#include <vicehook/dispatch.h>
#include <vise/fiber_scheduler.hpp>

#ifdef _WIN32
#  include <windows.h>
#else
#  include <dlfcn.h>
#  include <fcntl.h>
#  include <sys/stat.h>
#  include <sys/syscall.h>
#  include <unistd.h>
#endif

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <ctime>
#include <cwctype>
#include <fstream>
#include <string>
#include <system_error>
#include <vector>

namespace vise::compat::vh_platform {
namespace {

const pengvin_host_api_t* host() noexcept
{
    return pengvin_vise_host();
}

// Wide string to UTF-8 (UTF-16 on Windows, UTF-32 on Linux).
std::string narrow(const wchar_t* text)
{
    std::string out;
    if (!text)
        return out;
#ifdef _WIN32
    const int need = ::WideCharToMultiByte(CP_UTF8, 0, text, -1, nullptr, 0, nullptr, nullptr);
    if (need <= 1)
        return out;
    out.resize(static_cast<std::size_t>(need - 1));
    ::WideCharToMultiByte(CP_UTF8, 0, text, -1, out.data(), need, nullptr, nullptr);
    return out;
#else
    for (; *text; ++text) {
        const auto cp = static_cast<uint32_t>(*text);
        if (cp < 0x80u) {
            out.push_back(static_cast<char>(cp));
        } else if (cp < 0x800u) {
            out.push_back(static_cast<char>(0xC0u | (cp >> 6)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp < 0x10000u) {
            out.push_back(static_cast<char>(0xE0u | (cp >> 12)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp < 0x110000u) {
            out.push_back(static_cast<char>(0xF0u | (cp >> 18)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 12) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        }
    }
    return out;
#endif
}

std::string trim(std::string_view text)
{
    const auto first = text.find_first_not_of(" \t\r\n");
    if (first == std::string_view::npos)
        return {};
    const auto last = text.find_last_not_of(" \t\r\n");
    return std::string(text.substr(first, last - first + 1));
}

bool same_name(std::string_view a, std::string_view b) noexcept
{
    return a.size() == b.size() && std::equal(a.begin(), a.end(), b.begin(), [](char x, char y) {
               const auto lower = [](char c) { return c >= 'A' && c <= 'Z' ? static_cast<char>(c - 'A' + 'a') : c; };
               return lower(x) == lower(y);
           });
}

std::vector<std::string> read_lines(const std::filesystem::path& file)
{
    std::vector<std::string> lines;
    std::ifstream in(file, std::ios::binary);
    std::string line;
    while (std::getline(in, line)) {
        if (!line.empty() && line.back() == '\r')
            line.pop_back();
        lines.push_back(std::move(line));
    }
    if (!lines.empty() && lines.front().starts_with("\xEF\xBB\xBF"))
        lines.front().erase(0, 3);
    return lines;
}

// "[name]" -> name; empty when the line is no section header.
std::string section_of(const std::string& line)
{
    const std::string t = trim(line);
    if (t.size() < 2u || t.front() != '[')
        return {};
    const auto close = t.find(']');
    return close == std::string::npos ? std::string{} : trim(std::string_view(t).substr(1, close - 1));
}

// RtlUnicodeStringToInteger with base 0, as GetPrivateProfileIntW reads a value.
UINT profile_int(std::string_view text) noexcept
{
    std::size_t i = 0;
    while (i < text.size() && (text[i] == ' ' || text[i] == '\t'))
        ++i;
    bool negative = false;
    if (i < text.size() && (text[i] == '+' || text[i] == '-')) {
        negative = text[i] == '-';
        ++i;
    }
    unsigned base = 10u;
    if (i + 1 < text.size() && text[i] == '0') {
        const char p = text[i + 1];
        if (p == 'x' || p == 'X') {
            base = 16u;
            i += 2;
        } else if (p == 'o' || p == 'O') {
            base = 8u;
            i += 2;
        } else if (p == 'b' || p == 'B') {
            base = 2u;
            i += 2;
        }
    }
    uint32_t value = 0u;
    for (; i < text.size(); ++i) {
        const char c = text[i];
        unsigned digit = 0u;
        if (c >= '0' && c <= '9')
            digit = static_cast<unsigned>(c - '0');
        else if (c >= 'a' && c <= 'f')
            digit = static_cast<unsigned>(c - 'a' + 10);
        else if (c >= 'A' && c <= 'F')
            digit = static_cast<unsigned>(c - 'A' + 10);
        else
            break;
        if (digit >= base)
            break;
        value = value * base + digit;
    }
    return negative ? static_cast<UINT>(0u - value) : static_cast<UINT>(value);
}

std::atomic<bool> g_token_held{false};
int g_token_marker = 0;

} // namespace

void* current_fiber() noexcept
{
    return const_cast<void*>(vise::core::FiberScheduler::running_fiber());
}

bool key_down(int vk) noexcept
{
    const auto* h = host();
    return h && h->input.is_key_down && vk > 0 && vk < 256 && h->input.is_key_down(static_cast<uint8_t>(vk));
}

HMODULE module_from_address(const void* address) noexcept
{
#ifdef _WIN32
    HMODULE mod = nullptr;
    if (!address ||
        !::GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                              reinterpret_cast<LPCWSTR>(address), &mod))
        return nullptr;
    return mod;
#else
    Dl_info info{};
    if (!address || dladdr(address, &info) == 0)
        return nullptr;
    return info.dli_fbase;
#endif
}

std::filesystem::path module_path(HMODULE module)
{
#ifdef _WIN32
    if (!module)
        return {};
    std::wstring buf(512u, L'\0');
    for (;;) {
        const DWORD n = ::GetModuleFileNameW(module, buf.data(), static_cast<DWORD>(buf.size()));
        if (n == 0u)
            return {};
        if (n < buf.size() - 1u) {
            buf.resize(n);
            return std::filesystem::path(buf);
        }
        if (buf.size() >= 32768u)
            return {};
        buf.resize(buf.size() * 2u);
    }
#else
    Dl_info info{};
    if (!module || dladdr(module, &info) == 0 || !info.dli_fname || info.dli_fbase != module)
        return {};
    std::error_code ec;
    const std::filesystem::path path(info.dli_fname);
    const auto absolute = std::filesystem::absolute(path, ec);
    return ec ? path : absolute;
#endif
}

UINT ini_get_int(const std::filesystem::path& file, const wchar_t* section, const wchar_t* key, int fallback)
{
    try {
        const std::string want_section = narrow(section);
        const std::string want_key = narrow(key);
        bool in_section = false;
        for (const std::string& line : read_lines(file)) {
            if (const std::string name = section_of(line); !name.empty()) {
                in_section = same_name(name, want_section);
                continue;
            }
            if (!in_section)
                continue;
            const auto eq = line.find('=');
            if (eq == std::string::npos || !same_name(trim(std::string_view(line).substr(0, eq)), want_key))
                continue;
            return profile_int(trim(std::string_view(line).substr(eq + 1)));
        }
    } catch (...) {
    }
    return static_cast<UINT>(fallback);
}

bool ini_set(const std::filesystem::path& file, const wchar_t* section, const wchar_t* key, const wchar_t* value)
{
    try {
        const std::string want_section = narrow(section);
        const std::string want_key = narrow(key);
        if (want_section.empty() || want_key.empty())
            return false;
        const std::string entry = want_key + "=" + narrow(value);
        std::vector<std::string> lines = read_lines(file);
        bool in_section = false;
        bool written = false;
        std::size_t section_end = lines.size();
        bool found_section = false;
        for (std::size_t i = 0; i < lines.size() && !written; ++i) {
            if (const std::string name = section_of(lines[i]); !name.empty()) {
                if (in_section) {
                    section_end = i;
                    break;
                }
                in_section = same_name(name, want_section);
                found_section = found_section || in_section;
                continue;
            }
            if (!in_section)
                continue;
            const auto eq = lines[i].find('=');
            if (eq != std::string::npos && same_name(trim(std::string_view(lines[i]).substr(0, eq)), want_key)) {
                lines[i] = entry;
                written = true;
            }
        }
        if (!written) {
            if (found_section) {
                // After the section's last non-blank line.
                std::size_t at = section_end;
                while (at > 0 && trim(lines[at - 1]).empty())
                    --at;
                lines.insert(lines.begin() + static_cast<std::ptrdiff_t>(at), entry);
            } else {
                lines.push_back("[" + want_section + "]");
                lines.push_back(entry);
            }
        }
        std::error_code ec;
        if (file.has_parent_path())
            std::filesystem::create_directories(file.parent_path(), ec);
        std::filesystem::path temp = file;
        temp += ".tmp";
        {
            std::ofstream out(temp, std::ios::binary | std::ios::trunc);
            for (const std::string& line : lines)
                out << line << "\r\n";
            if (!out)
                return false;
        }
        std::filesystem::rename(temp, file, ec);
        return !ec;
    } catch (...) {
        return false;
    }
}

bool game_in_view() noexcept
{
    if (const auto* h = PENGVIN_VISE_HOST_WITH(keyboard); h && h->keyboard.window_state) {
        const uint32_t state = h->keyboard.window_state(h->keyboard.ctx);
        if ((state & PENGVIN_WINDOW_FOCUSED) != 0u)
            return true;
        // Not in front: in view while shown and nothing is known to cover it.
        return (state & PENGVIN_WINDOW_VISIBLE) != 0u &&
               !((state & PENGVIN_WINDOW_OCCLUSION_KNOWN) != 0u && (state & PENGVIN_WINDOW_OCCLUDED) != 0u);
    }
    const auto* h = host();
    return h && h->input.window_focused && h->input.window_focused();
}

bool window_client_size(float& w, float& h) noexcept
{
    const auto* hst = host();
    if (!hst || !hst->memory_ext.output_size)
        return false;
    uint32_t ow = 0u, oh = 0u;
    hst->memory_ext.output_size(hst->memory_ext.ctx, &ow, &oh);
    if (ow < 1u || oh < 1u)
        return false;
    w = static_cast<float>(ow);
    h = static_cast<float>(oh);
    return true;
}

namespace {
bool window_focused() noexcept
{
    if (const auto* h = PENGVIN_VISE_HOST_WITH(keyboard); h && h->keyboard.window_state)
        return (h->keyboard.window_state(h->keyboard.ctx) & PENGVIN_WINDOW_FOCUSED) != 0u;
    const auto* h = host();
    return h && h->input.window_focused && h->input.window_focused();
}
} // namespace

bool pointer_in_window(float& x, float& y, bool& inside) noexcept
{
    x = 0.0f;
    y = 0.0f;
    inside = false;
    if (!window_focused())
        return false;
    if (const auto* h = PENGVIN_VISE_HOST_WITH(input_more); h && h->input_more.pointer_view) {
        pengvin_pointer_view_t view{};
        view.size = sizeof(view);
        if (!h->input_more.pointer_view(h->input_more.ctx, &view) || !std::isfinite(view.x) || !std::isfinite(view.y))
            return false;
        x = view.x;
        y = view.y;
        inside = (view.flags & PENGVIN_POINTER_IN_WINDOW) != 0u;
        return true;
    }
    // Older hosts: the pointer in output pixels.
    const auto* h = host();
    float px = 0.0f, py = 0.0f, w = 0.0f, hh = 0.0f;
    if (!h || !h->input.pointer_pos || !h->input.pointer_pos(&px, &py) || !window_client_size(w, hh))
        return false;
    x = px / w;
    y = py / hh;
    inside = px >= 0.0f && py >= 0.0f && px < w && py < hh;
    return true;
}

bool mouse_buttons(uint32_t& out) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(input_more);
    if (!h || !h->input_more.mouse_buttons)
        return false;
    out = h->input_more.mouse_buttons(h->input_more.ctx);
    return true;
}

uint8_t scan_code(uint32_t vk) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(keyboard);
    if (!h || !h->keyboard.scan_code || vk == 0u || vk > 0xFFu)
        return 0u;
    return static_cast<uint8_t>(h->keyboard.scan_code(h->keyboard.ctx, static_cast<uint8_t>(vk)) & 0xFFu);
}

std::size_t key_text(uint32_t vk, char* out, std::size_t cap) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(keyboard);
    if (!h || !h->keyboard.key_text || vk == 0u || vk > 0xFFu)
        return 0u;
    uint8_t modifiers = 0u;
    if (key_down(VK_SHIFT) || key_down(VK_LSHIFT) || key_down(VK_RSHIFT))
        modifiers |= PENGVIN_MOD_SHIFT;
    if (key_down(VK_CONTROL) || key_down(VK_LCONTROL) || key_down(VK_RCONTROL))
        modifiers |= PENGVIN_MOD_CTRL;
    if (key_down(VK_MENU) || key_down(VK_LMENU) || key_down(VK_RMENU))
        modifiers |= PENGVIN_MOD_ALT;
    return h->keyboard.key_text(h->keyboard.ctx, static_cast<uint8_t>(vk), modifiers,
                                reinterpret_cast<uint8_t*>(out), cap);
}

bool utf8_valid(const char* text, std::size_t length) noexcept
{
    const auto* s = reinterpret_cast<const unsigned char*>(text);
    std::size_t i = 0;
    while (i < length) {
        const unsigned char c = s[i];
        if (c < 0x80u) {
            ++i;
            continue;
        }
        std::size_t extra = 0;
        uint32_t cp = 0;
        uint32_t min = 0;
        if ((c & 0xE0u) == 0xC0u) {
            extra = 1;
            cp = c & 0x1Fu;
            min = 0x80u;
        } else if ((c & 0xF0u) == 0xE0u) {
            extra = 2;
            cp = c & 0x0Fu;
            min = 0x800u;
        } else if ((c & 0xF8u) == 0xF0u) {
            extra = 3;
            cp = c & 0x07u;
            min = 0x10000u;
        } else {
            return false;
        }
        if (extra >= length - i)
            return false;
        for (std::size_t k = 1; k <= extra; ++k) {
            if ((s[i + k] & 0xC0u) != 0x80u)
                return false;
            cp = (cp << 6) | (s[i + k] & 0x3Fu);
        }
        // Overlong forms, surrogates and code points past U+10FFFF are refused, as Windows does.
        if (cp < min || cp > 0x10FFFFu || (cp >= 0xD800u && cp <= 0xDFFFu))
            return false;
        i += extra + 1;
    }
    return true;
}

bool read_memory(const void* address, void* out, std::size_t size) noexcept
{
    const auto* h = host();
    return h && h->memory.read && address && out &&
           h->memory.read(reinterpret_cast<uintptr_t>(address), static_cast<uint8_t*>(out), size);
}

bool query_region(uintptr_t address, Region& out) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(regions);
    if (!h || !h->regions.query)
        return false;
    pengvin_memory_region_t region{};
    region.size = sizeof(region);
    if (!h->regions.query(h->regions.ctx, address, &region))
        return false;
    out.base = region.base;
    out.size = region.region_size;
    out.state = region.state;
    out.protect = region.protect;
    return true;
}

bool guarded(void (*fn)(void* user), void* user) noexcept
{
    return !vise::core::invoke_guarded(fn, user).faulted;
}

HANDLE acquire_process_token() noexcept
{
    if (g_token_held.exchange(true, std::memory_order_acq_rel))
        return nullptr;
    return &g_token_marker;
}

void release_process_token(HANDLE token) noexcept
{
    if (token == &g_token_marker)
        g_token_held.store(false, std::memory_order_release);
}

#ifndef _WIN32
namespace {
constexpr uint64_t kUnixToWinEpoch100ns = 116444736000000000ull;

struct FileHandle {
    int fd = -1;
};

std::string wide_to_utf8_str(const wchar_t* s, int len)
{
    if (!s)
        return {};
    std::size_t n = len < 0 ? std::wcslen(s) : static_cast<std::size_t>(len);
    std::string out;
    out.reserve(n);
    for (std::size_t i = 0; i < n; ++i) {
        const auto cp = static_cast<uint32_t>(s[i]);
        if (cp < 0x80u) {
            out.push_back(static_cast<char>(cp));
        } else if (cp < 0x800u) {
            out.push_back(static_cast<char>(0xC0u | (cp >> 6)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp < 0x10000u) {
            out.push_back(static_cast<char>(0xE0u | (cp >> 12)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp <= 0x10FFFFu) {
            out.push_back(static_cast<char>(0xF0u | (cp >> 18)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 12) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        }
    }
    return out;
}

bool decode_utf8_to_wide(const char* src, std::size_t len, bool strict, std::wstring& out)
{
    out.clear();
    const auto* s = reinterpret_cast<const unsigned char*>(src);
    std::size_t i = 0;
    while (i < len) {
        const unsigned char c = s[i];
        if (c < 0x80u) {
            out.push_back(static_cast<wchar_t>(c));
            ++i;
            continue;
        }
        std::size_t extra = 0;
        uint32_t cp = 0;
        uint32_t min = 0;
        if ((c & 0xE0u) == 0xC0u) {
            extra = 1; cp = c & 0x1Fu; min = 0x80u;
        } else if ((c & 0xF0u) == 0xE0u) {
            extra = 2; cp = c & 0x0Fu; min = 0x800u;
        } else if ((c & 0xF8u) == 0xF0u) {
            extra = 3; cp = c & 0x07u; min = 0x10000u;
        } else {
            if (strict)
                return false;
            out.push_back(static_cast<wchar_t>(0xFFFDu));
            ++i;
            continue;
        }
        if (extra >= len - i) {
            if (strict)
                return false;
            out.push_back(static_cast<wchar_t>(0xFFFDu));
            break;
        }
        bool ok = true;
        for (std::size_t k = 1; k <= extra; ++k) {
            if ((s[i + k] & 0xC0u) != 0x80u) {
                ok = false;
                break;
            }
            cp = (cp << 6) | (s[i + k] & 0x3Fu);
        }
        if (!ok || cp < min || cp > 0x10FFFFu || (cp >= 0xD800u && cp <= 0xDFFFu)) {
            if (strict)
                return false;
            out.push_back(static_cast<wchar_t>(0xFFFDu));
            ++i;
            continue;
        }
        out.push_back(static_cast<wchar_t>(cp));
        i += extra + 1;
    }
    return true;
}

FILETIME timespec_to_filetime(const struct timespec& ts) noexcept
{
    const uint64_t ticks =
        static_cast<uint64_t>(ts.tv_sec) * 10000000ull +
        static_cast<uint64_t>(ts.tv_nsec / 100) + kUnixToWinEpoch100ns;
    FILETIME ft{};
    ft.dwLowDateTime = static_cast<DWORD>(ticks & 0xFFFFFFFFull);
    ft.dwHighDateTime = static_cast<DWORD>(ticks >> 32u);
    return ft;
}

void tm_to_systemtime(const struct tm& t, WORD ms, SYSTEMTIME& out) noexcept
{
    out.wYear = static_cast<WORD>(t.tm_year + 1900);
    out.wMonth = static_cast<WORD>(t.tm_mon + 1);
    out.wDayOfWeek = static_cast<WORD>(t.tm_wday);
    out.wDay = static_cast<WORD>(t.tm_mday);
    out.wHour = static_cast<WORD>(t.tm_hour);
    out.wMinute = static_cast<WORD>(t.tm_min);
    out.wSecond = static_cast<WORD>(t.tm_sec);
    out.wMilliseconds = ms;
}
} // namespace

DWORD current_process_id() noexcept
{
    return static_cast<DWORD>(::getpid());
}

DWORD current_thread_id() noexcept
{
    return static_cast<DWORD>(::syscall(SYS_gettid));
}

int compare_string_ordinal(const wchar_t* a, int alen, const wchar_t* b, int blen, BOOL ignore_case) noexcept
{
    if (!a || !b)
        return 0;
    const std::size_t na = alen < 0 ? std::wcslen(a) : static_cast<std::size_t>(alen);
    const std::size_t nb = blen < 0 ? std::wcslen(b) : static_cast<std::size_t>(blen);
    const std::size_t n = std::min(na, nb);
    for (std::size_t i = 0; i < n; ++i) {
        wint_t ca = static_cast<wint_t>(a[i]);
        wint_t cb = static_cast<wint_t>(b[i]);
        if (ignore_case) {
            ca = std::towupper(ca);
            cb = std::towupper(cb);
        }
        if (ca < cb)
            return CSTR_LESS_THAN;
        if (ca > cb)
            return CSTR_GREATER_THAN;
    }
    if (na < nb)
        return CSTR_LESS_THAN;
    if (na > nb)
        return CSTR_GREATER_THAN;
    return CSTR_EQUAL;
}

DWORD get_env_wide(const wchar_t* name, wchar_t* out, DWORD cap) noexcept
{
    if (!name || !*name)
        return 0u;
    try {
        const std::string key = narrow(name);
        const char* val = std::getenv(key.c_str());
        if (!val)
            return 0u;
        std::wstring w;
        if (!decode_utf8_to_wide(val, std::strlen(val), false, w))
            return 0u;
        if (!out || cap == 0u || w.size() + 1u > cap)
            return static_cast<DWORD>(w.size() + 1u);
        std::memcpy(out, w.data(), w.size() * sizeof(wchar_t));
        out[w.size()] = L'\0';
        return static_cast<DWORD>(w.size());
    } catch (...) {
        return 0u;
    }
}

DWORD ini_get_string(const std::filesystem::path& file, const wchar_t* section, const wchar_t* key,
                     const wchar_t* fallback, wchar_t* out, DWORD cap) noexcept
{
    if (!out || cap == 0u)
        return 0u;
    out[0] = L'\0';
    auto write_result = [&](std::wstring_view w) -> DWORD {
        const std::size_t n = std::min<std::size_t>(w.size(), static_cast<std::size_t>(cap) - 1u);
        if (n > 0u)
            std::memcpy(out, w.data(), n * sizeof(wchar_t));
        out[n] = L'\0';
        return static_cast<DWORD>(n);
    };
    try {
        if (!file.empty() && section && key) {
            std::ifstream in(file);
            if (in) {
                const std::string want_sec = narrow(section);
                const std::string want_key = narrow(key);
                std::string cur_sec;
                std::string line;
                while (std::getline(in, line)) {
                    if (!line.empty() && line.back() == '\r')
                        line.pop_back();
                    const std::string trimmed = trim(line);
                    if (trimmed.empty() || trimmed.front() == ';' || trimmed.front() == '#')
                        continue;
                    if (trimmed.front() == '[') {
                        const auto close = trimmed.find(']');
                        if (close != std::string::npos)
                            cur_sec = trim(std::string_view(trimmed).substr(1u, close - 1u));
                        continue;
                    }
                    if (!same_name(cur_sec, want_sec))
                        continue;
                    const auto eq = trimmed.find('=');
                    if (eq == std::string::npos)
                        continue;
                    if (same_name(trim(std::string_view(trimmed).substr(0u, eq)), want_key)) {
                        const std::string val = trim(std::string_view(trimmed).substr(eq + 1u));
                        std::wstring w;
                        if (decode_utf8_to_wide(val.data(), val.size(), false, w))
                            return write_result(w);
                    }
                }
            }
        }
        return fallback ? write_result(fallback) : 0u;
    } catch (...) {
        return 0u;
    }
}

int utf8_to_wide(DWORD flags, const char* src, int src_len, wchar_t* dst, int dst_len) noexcept
{
    if (!src || src_len == 0)
        return 0;
    try {
        const bool include_nul = (src_len < 0);
        const std::size_t n = include_nul ? std::strlen(src) : static_cast<std::size_t>(src_len);
        std::wstring w;
        if (!decode_utf8_to_wide(src, n, (flags & MB_ERR_INVALID_CHARS) != 0u, w))
            return 0;
        const std::size_t total = w.size() + (include_nul ? 1u : 0u);
        if (dst_len == 0)
            return static_cast<int>(total);
        if (!dst || static_cast<std::size_t>(dst_len) < total)
            return 0;
        std::memcpy(dst, w.data(), w.size() * sizeof(wchar_t));
        if (include_nul)
            dst[w.size()] = L'\0';
        return static_cast<int>(total);
    } catch (...) {
        return 0;
    }
}

int wide_to_utf8(const wchar_t* src, int src_len, char* dst, int dst_len) noexcept
{
    if (!src || src_len == 0)
        return 0;
    try {
        const bool include_nul = (src_len < 0);
        const std::string s = wide_to_utf8_str(src, src_len);
        const std::size_t total = s.size() + (include_nul ? 1u : 0u);
        if (dst_len == 0)
            return static_cast<int>(total);
        if (!dst || static_cast<std::size_t>(dst_len) < total)
            return 0;
        std::memcpy(dst, s.data(), s.size());
        if (include_nul)
            dst[s.size()] = '\0';
        return static_cast<int>(total);
    } catch (...) {
        return 0;
    }
}

void get_local_time(SYSTEMTIME* out) noexcept
{
    if (!out)
        return;
    *out = {};
    struct timespec ts{};
    ::clock_gettime(CLOCK_REALTIME, &ts);
    struct tm lt{};
    ::localtime_r(&ts.tv_sec, &lt);
    tm_to_systemtime(lt, static_cast<WORD>(ts.tv_nsec / 1000000), *out);
}

BOOL filetime_to_local_filetime(const FILETIME* in, FILETIME* out) noexcept
{
    if (!in || !out)
        return FALSE;
    const uint64_t ticks = (static_cast<uint64_t>(in->dwHighDateTime) << 32u) | in->dwLowDateTime;
    if (ticks < kUnixToWinEpoch100ns) {
        *out = *in;
        return TRUE;
    }
    const time_t sec = static_cast<time_t>((ticks - kUnixToWinEpoch100ns) / 10000000ull);
    struct tm lt{};
    if (!::localtime_r(&sec, &lt))
        return FALSE;
    const int64_t offset_ticks = static_cast<int64_t>(lt.tm_gmtoff) * 10000000ll;
    const uint64_t local_ticks = static_cast<uint64_t>(static_cast<int64_t>(ticks) + offset_ticks);
    out->dwLowDateTime = static_cast<DWORD>(local_ticks & 0xFFFFFFFFull);
    out->dwHighDateTime = static_cast<DWORD>(local_ticks >> 32u);
    return TRUE;
}

BOOL filetime_to_systemtime(const FILETIME* in, SYSTEMTIME* out) noexcept
{
    if (!in || !out)
        return FALSE;
    *out = {};
    const uint64_t ticks = (static_cast<uint64_t>(in->dwHighDateTime) << 32u) | in->dwLowDateTime;
    if (ticks < kUnixToWinEpoch100ns)
        return FALSE;
    const uint64_t unix_100ns = ticks - kUnixToWinEpoch100ns;
    const time_t sec = static_cast<time_t>(unix_100ns / 10000000ull);
    const WORD ms = static_cast<WORD>((unix_100ns % 10000000ull) / 10000ull);
    struct tm gt{};
    if (!::gmtime_r(&sec, &gt))
        return FALSE;
    tm_to_systemtime(gt, ms, *out);
    return TRUE;
}

BOOL get_file_attributes_ex(const char* path, WIN32_FILE_ATTRIBUTE_DATA* out) noexcept
{
    if (!path || !out)
        return FALSE;
    *out = {};
    struct stat st{};
    if (::stat(path, &st) != 0)
        return FALSE;
    out->dwFileAttributes = S_ISDIR(st.st_mode) ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
    out->ftLastWriteTime = timespec_to_filetime(st.st_mtim);
    out->ftLastAccessTime = timespec_to_filetime(st.st_atim);
    out->ftCreationTime = timespec_to_filetime(st.st_ctim);
    const uint64_t sz = st.st_size > 0 ? static_cast<uint64_t>(st.st_size) : 0u;
    out->nFileSizeLow = static_cast<DWORD>(sz & 0xFFFFFFFFull);
    out->nFileSizeHigh = static_cast<DWORD>(sz >> 32u);
    return TRUE;
}

BOOL get_file_attributes_ex(const wchar_t* path, WIN32_FILE_ATTRIBUTE_DATA* out) noexcept
{
    if (!path)
        return FALSE;
    try {
        const std::string p = narrow(path);
        return get_file_attributes_ex(p.c_str(), out);
    } catch (...) {
        return FALSE;
    }
}

HANDLE open_file(const char* path, DWORD access, DWORD creation) noexcept
{
    if (!path || !*path)
        return INVALID_HANDLE_VALUE;
    int flags = 0;
    if ((access & FILE_APPEND_DATA) != 0u) {
        flags = O_WRONLY | O_APPEND;
    } else if ((access & GENERIC_WRITE) != 0u && (access & GENERIC_READ) != 0u) {
        flags = O_RDWR;
    } else if ((access & GENERIC_WRITE) != 0u) {
        flags = O_WRONLY;
    } else {
        flags = O_RDONLY;
    }
    if (creation == CREATE_ALWAYS)
        flags |= O_CREAT | O_TRUNC;
    else if (creation == OPEN_ALWAYS)
        flags |= O_CREAT;
    const int fd = ::open(path, flags | O_CLOEXEC, 0644);
    if (fd < 0)
        return INVALID_HANDLE_VALUE;
    auto* fh = new (std::nothrow) FileHandle{fd};
    if (!fh) {
        ::close(fd);
        return INVALID_HANDLE_VALUE;
    }
    return fh;
}

HANDLE open_file(const wchar_t* path, DWORD access, DWORD creation) noexcept
{
    if (!path)
        return INVALID_HANDLE_VALUE;
    try {
        const std::string p = narrow(path);
        return open_file(p.c_str(), access, creation);
    } catch (...) {
        return INVALID_HANDLE_VALUE;
    }
}

BOOL read_file(HANDLE h, void* buf, DWORD bytes, DWORD* read_out) noexcept
{
    if (read_out)
        *read_out = 0u;
    if (!h || h == INVALID_HANDLE_VALUE || h == &g_token_marker || !buf)
        return FALSE;
    const auto* fh = static_cast<const FileHandle*>(h);
    const ssize_t n = ::read(fh->fd, buf, bytes);
    if (n < 0)
        return FALSE;
    if (read_out)
        *read_out = static_cast<DWORD>(n);
    return TRUE;
}

BOOL write_file(HANDLE h, const void* buf, DWORD bytes, DWORD* written_out) noexcept
{
    if (written_out)
        *written_out = 0u;
    if (!h || h == INVALID_HANDLE_VALUE || h == &g_token_marker || (!buf && bytes > 0u))
        return FALSE;
    const auto* fh = static_cast<const FileHandle*>(h);
    const ssize_t n = ::write(fh->fd, buf, bytes);
    if (n < 0)
        return FALSE;
    if (written_out)
        *written_out = static_cast<DWORD>(n);
    return TRUE;
}

BOOL flush_file(HANDLE h) noexcept
{
    if (!h || h == INVALID_HANDLE_VALUE || h == &g_token_marker)
        return FALSE;
    const auto* fh = static_cast<const FileHandle*>(h);
    return ::fsync(fh->fd) == 0 ? TRUE : FALSE;
}

BOOL close_handle(HANDLE h) noexcept
{
    if (!h || h == INVALID_HANDLE_VALUE)
        return FALSE;
    if (h == &g_token_marker) {
        release_process_token(h);
        return TRUE;
    }
    auto* fh = static_cast<FileHandle*>(h);
    const int rc = ::close(fh->fd);
    delete fh;
    return rc == 0 ? TRUE : FALSE;
}

BOOL delete_file(const char* path) noexcept
{
    return path && ::unlink(path) == 0 ? TRUE : FALSE;
}

BOOL delete_file(const wchar_t* path) noexcept
{
    if (!path)
        return FALSE;
    try {
        const std::string p = narrow(path);
        return delete_file(p.c_str());
    } catch (...) {
        return FALSE;
    }
}

BOOL move_file_ex(const std::filesystem::path& from, const std::filesystem::path& to, DWORD /*flags*/) noexcept
{
    try {
        const std::string a = from.string();
        const std::string b = to.string();
        return !a.empty() && !b.empty() && ::rename(a.c_str(), b.c_str()) == 0 ? TRUE : FALSE;
    } catch (...) {
        return FALSE;
    }
}

DWORD get_module_file_name(HMODULE mod, wchar_t* out, DWORD cap) noexcept
{
    if (!out || cap == 0u)
        return 0u;
    try {
        const std::filesystem::path p = module_path(mod);
        if (p.empty())
            return 0u;
        const std::wstring w = p.wstring();
        if (w.size() >= cap)
            return 0u;
        std::memcpy(out, w.data(), w.size() * sizeof(wchar_t));
        out[w.size()] = L'\0';
        return static_cast<DWORD>(w.size());
    } catch (...) {
        return 0u;
    }
}
#endif // !_WIN32

bool has_exported_symbol(const char* name) noexcept
{
    if (!name || !*name)
        return false;
#define VISE_VH_CHECK_NAME(ret, sym, params, args) \
    if (std::strcmp(name, #sym) == 0)              \
        return true;
    VISE_VH_DISPATCH_V1(VISE_VH_CHECK_NAME)
#undef VISE_VH_CHECK_NAME
    return false;
}

} // namespace vise::compat::vh_platform

// --- vicehook_keys.hpp ---
// Windows patches the runner's GetAsyncKeyState/GetKeyState/GetKeyboardState/raw-input imports
// to ask the bridge which keys to hide. PengVIn keeps keys from the title per frame instead
// (input.block_title, input_ext.block_key), from the same two questions: the port's glue asks
// vicehook_port_title_blocks every frame while the block is installed.
namespace vise::compat {
namespace {
std::atomic<bool> g_keyboard_block{false};
} // namespace

bool install_game_keyboard_block(VhGameKeyHideFn hide, VhGameKeyboardBlankFn blank) noexcept
{
    if (!hide || !blank)
        return false;
    g_keyboard_block.store(true, std::memory_order_release);
    return true;
}

bool refresh_game_keyboard_block() noexcept
{
    return g_keyboard_block.load(std::memory_order_acquire);
}

void uninstall_game_keyboard_block() noexcept
{
    g_keyboard_block.store(false, std::memory_order_release);
}

// --- vicehook_pad.hpp ---
// Windows merges every XInput and SDL3 pad. PengVIn's input.pad_state is that merge for its slots.
namespace {
std::atomic<int> g_pad_kind{0};

SHORT stick(float v) noexcept
{
    if (!std::isfinite(v))
        return 0;
    return static_cast<SHORT>(std::lround(std::clamp(v, -1.0f, 1.0f) * 32767.0f));
}

BYTE trigger(float v) noexcept
{
    if (!std::isfinite(v))
        return 0;
    return static_cast<BYTE>(std::lround(std::clamp(v, 0.0f, 1.0f) * 255.0f));
}

uint16_t xinput_buttons(uint32_t b) noexcept
{
    struct Map { uint32_t pengvin; uint16_t xinput; };
    static constexpr Map kMap[] = {
        {PENGVIN_PAD_DPAD_UP, 0x0001u},        {PENGVIN_PAD_DPAD_DOWN, 0x0002u},
        {PENGVIN_PAD_DPAD_LEFT, 0x0004u},      {PENGVIN_PAD_DPAD_RIGHT, 0x0008u},
        {PENGVIN_PAD_MENU, 0x0010u},           {PENGVIN_PAD_VIEW, 0x0020u},
        {PENGVIN_PAD_LEFT_THUMB, 0x0040u},     {PENGVIN_PAD_RIGHT_THUMB, 0x0080u},
        {PENGVIN_PAD_LEFT_SHOULDER, 0x0100u},  {PENGVIN_PAD_RIGHT_SHOULDER, 0x0200u},
        {PENGVIN_PAD_A, 0x1000u},              {PENGVIN_PAD_B, 0x2000u},
        {PENGVIN_PAD_X, 0x4000u},              {PENGVIN_PAD_Y, 0x8000u},
    };
    uint16_t out = 0u;
    for (const auto& m : kMap)
        if (b & m.pengvin)
            out = static_cast<uint16_t>(out | m.xinput);
    return out;
}

bool pad_in_use(const VhPad& pad) noexcept
{
    return pad.buttons != 0 || pad.leftTrigger != 0 || pad.rightTrigger != 0 ||
           pad.thumbLX != 0 || pad.thumbLY != 0 || pad.thumbRX != 0 || pad.thumbRY != 0;
}

void merge_pad(VhPad& combined, const VhPad& pad) noexcept
{
    const auto strongest = [](SHORT a, SHORT b) {
        return std::abs(static_cast<int>(a)) >= std::abs(static_cast<int>(b)) ? a : b;
    };
    combined.buttons |= pad.buttons;
    combined.leftTrigger = std::max(combined.leftTrigger, pad.leftTrigger);
    combined.rightTrigger = std::max(combined.rightTrigger, pad.rightTrigger);
    combined.thumbLX = strongest(combined.thumbLX, pad.thumbLX);
    combined.thumbLY = strongest(combined.thumbLY, pad.thumbLY);
    combined.thumbRX = strongest(combined.thumbRX, pad.thumbRX);
    combined.thumbRY = strongest(combined.thumbRY, pad.thumbRY);
}
} // namespace

bool read_vicehook_pad(VhPad& pad) noexcept
{
    pad = {};
    const auto* h = pengvin_vise_host();
    if (!h || !h->input.pad_state)
        return false;
    // An Xbox pad stands for XInput; any other pad for SDL, PlayStation pads as SDL types 4..6.
    bool xinput = false, xinput_active = false, sdl = false, sdl_active = false;
    int sdl_type = 0;
    for (uint32_t slot = 0; slot < 4u; ++slot) {
        pengvin_pad_t raw{};
        if (!h->input.pad_state(slot, &raw))
            continue;
        VhPad one{};
        one.buttons = xinput_buttons(raw.buttons);
        one.leftTrigger = trigger(raw.left_trigger);
        one.rightTrigger = trigger(raw.right_trigger);
        one.thumbLX = stick(raw.left_x);
        one.thumbLY = stick(raw.left_y);
        one.thumbRX = stick(raw.right_x);
        one.thumbRY = stick(raw.right_y);
        const bool active = pad_in_use(one);
        const pengvin_pad_vendor_t vendor = h->input.pad_vendor ? h->input.pad_vendor(slot) : PENGVIN_PAD_VENDOR_GENERIC;
        if (vendor == PENGVIN_PAD_VENDOR_XBOX) {
            xinput = true;
            xinput_active = xinput_active || active;
        } else {
            const int type = vendor == PENGVIN_PAD_VENDOR_PLAYSTATION ? 5 : 0;
            if (active) {
                sdl_active = true;
                sdl_type = type;
            } else if (!sdl_active) {
                sdl_type = type;
            }
            sdl = true;
        }
        merge_pad(pad, one);
    }
    const int next = vh_pad_kind_observe(g_pad_kind.load(std::memory_order_relaxed), xinput, xinput_active, sdl,
                                         sdl_active, sdl_type);
    g_pad_kind.store(next, std::memory_order_relaxed);
    // Do NOT strip suppressed pad buttons here: upstream suppresses buttons only on the title's
    // XInput path while plugins continue reading the real controller. On PengVIn, title-side
    // navigation blocking goes through input.block_title(PENGVIN_BLOCK_PAD_NAV).
    return xinput || sdl;
}

int vicehook_pad_kind() noexcept
{
    return g_pad_kind.load(std::memory_order_relaxed);
}

void live_vicehook_keys(std::array<bool, 256>& down) noexcept
{
    for (int vk = 1; vk <= 254; ++vk)
        down[static_cast<size_t>(vk)] = (GetAsyncKeyState(vk) & 0x8000) != 0;
}

void stop_vicehook_pad() noexcept
{
    g_pad_kind.store(0, std::memory_order_relaxed);
}

void block_vicehook_pad_navigation(bool) noexcept
{
    // Upstream masks A, B and the d-pad in VISE's XInput layer. Here the frame's
    // input.block_title(PENGVIN_BLOCK_PAD_NAV) does it, from vicehook_port_title_blocks.
}

void set_vicehook_pad_suppress_mask(uint16_t) noexcept
{
    // Title-side pad nav blocking on PengVIn goes through input.block_title(PENGVIN_BLOCK_PAD_NAV).
}

} // namespace vise::compat
