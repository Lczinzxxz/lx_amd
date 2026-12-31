// PengVIn port of upstream's vicehook_raster.cpp interface.
//
// Upstream paints each bridge frame on the CPU with Direct2D and DirectWrite and shows the
// picture as one layer. Neither exists here, so ViceHookRaster::start() reports "unavailable"
// and the bridge takes upstream's own other path: CompatOverlayState::render through VISE's
// draw API (bridge_hud). Text widths are measured in the font that path draws with, the
// overlay's, from per-glyph advances the HUD pass reads (note_hud_text_metrics).
//
// vicehook_image_info keeps upstream's GIF rules (parse_gif is upstream's, verbatim); what WIC
// tells upstream (frames that decode, a still's size) comes from vise/src/image_decode.rs. vicehook_create_font keeps upstream's registry, keys, ids and
// limits; a file must be an OpenType/TrueType file, and a family must be known to fontconfig.

#include "vicehook_raster.hpp"

#include "vicehook_platform.hpp"

#ifndef _WIN32
#  include <dlfcn.h>
#endif

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwctype>
#include <fstream>
#include <limits>
#include <map>
#include <mutex>
#include <optional>
#include <set>

// vise/src/image_decode.rs.
extern "C" bool pengvin_vise_image_size(const char* path, uint32_t* w, uint32_t* h) noexcept;
extern "C" uint32_t pengvin_vise_gif_frames_that_decode(const uint8_t* bytes, std::size_t len, uint32_t max_frames,
                                                        uint32_t max_side) noexcept;

namespace vise::compat {
namespace {

constexpr uint32_t kMaxTextureDim = 8192u;
constexpr uint64_t kGifFrameBudget = 64ull * 1024ull * 1024ull;
constexpr uint64_t kGifFileReadCap = 64ull * 1024ull * 1024ull;
constexpr int kMaxCustomFonts = 64;

// --- fonts ---

struct CustomFont {
    int id = 0;
    std::wstring key;
};

struct FontRegistry {
    std::mutex mu;
    std::vector<CustomFont> fonts;
    int next_id = 64;
};

FontRegistry& font_registry()
{
    static FontRegistry reg;
    return reg;
}

std::string narrow(const std::wstring& text)
{
#ifdef _WIN32
    if (text.empty())
        return {};
    const int need = ::WideCharToMultiByte(CP_UTF8, 0, text.data(), static_cast<int>(text.size()),
                                           nullptr, 0, nullptr, nullptr);
    if (need <= 0)
        return {};
    std::string out(static_cast<std::size_t>(need), '\0');
    ::WideCharToMultiByte(CP_UTF8, 0, text.data(), static_cast<int>(text.size()),
                          out.data(), need, nullptr, nullptr);
    return out;
#else
    std::string out;
    for (const wchar_t wc : text) {
        const auto cp = static_cast<uint32_t>(wc);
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

// UTF-8 to code points; false on a malformed sequence (MultiByteToWideChar's refusal).
bool decode_utf8(std::string_view text, std::vector<uint32_t>& out)
{
    out.clear();
    if (!vh_platform::utf8_valid(text.data(), text.size()))
        return false;
    const auto* s = reinterpret_cast<const unsigned char*>(text.data());
    for (std::size_t i = 0; i < text.size();) {
        const unsigned char c = s[i];
        std::size_t extra = c < 0x80u ? 0u : (c & 0xE0u) == 0xC0u ? 1u : (c & 0xF0u) == 0xE0u ? 2u : 3u;
        uint32_t cp = extra == 0u ? c : extra == 1u ? (c & 0x1Fu) : extra == 2u ? (c & 0x0Fu) : (c & 0x07u);
        for (std::size_t k = 1; k <= extra; ++k)
            cp = (cp << 6) | (s[i + k] & 0x3Fu);
        out.push_back(cp);
        i += extra + 1u;
    }
    return true;
}

std::wstring widen(const std::string& utf8)
{
#ifdef _WIN32
    if (utf8.empty())
        return {};
    const int need = ::MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, utf8.data(),
                                           static_cast<int>(utf8.size()), nullptr, 0);
    if (need <= 0)
        return {};
    std::wstring out(static_cast<std::size_t>(need), L'\0');
    if (::MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, utf8.data(),
                              static_cast<int>(utf8.size()), out.data(), need) != need)
        return {};
    return out;
#else
    std::vector<uint32_t> cps;
    if (!decode_utf8(utf8, cps))
        return {};
    std::wstring out;
    for (const uint32_t cp : cps)
        out.push_back(static_cast<wchar_t>(cp));
    return out;
#endif
}

// DirectWrite's IDWriteFontFile::Analyze, as far as "is this a font file and how many faces".
bool font_file_supported(const std::wstring& path)
{
    std::ifstream in(narrow(path), std::ios::binary);
    unsigned char head[12]{};
    if (!in.read(reinterpret_cast<char*>(head), sizeof(head)))
        return false;
    const auto be32 = [](const unsigned char* p) {
        return (static_cast<uint32_t>(p[0]) << 24) | (static_cast<uint32_t>(p[1]) << 16) |
               (static_cast<uint32_t>(p[2]) << 8) | static_cast<uint32_t>(p[3]);
    };
    const uint32_t tag = be32(head);
    if (tag == 0x00010000u || tag == 0x4F54544Fu /* OTTO */ || tag == 0x74727565u /* true */)
        return true;
    if (tag == 0x74746366u /* ttcf */) {
        const uint32_t faces = be32(head + 8);
        return faces > 0u && faces <= 32u;
    }
    return false;
}

// DirectWrite's system collection FindFamilyName, asked of fontconfig on Linux.
bool family_installed(const std::string& family)
{
#ifdef _WIN32
    return !family.empty();
#else
    struct Fc {
        void* (*config)() = nullptr;
        void* (*pattern_create)() = nullptr;
        int (*pattern_add_string)(void*, const char*, const unsigned char*) = nullptr;
        void (*pattern_destroy)(void*) = nullptr;
        void* (*objectset_create)() = nullptr;
        int (*objectset_add)(void*, const char*) = nullptr;
        void (*objectset_destroy)(void*) = nullptr;
        void* (*font_list)(void*, void*, void*) = nullptr;
        void (*fontset_destroy)(void*) = nullptr;
        bool ok = false;
    };
    static const Fc fc = [] {
        Fc f;
        void* lib = ::dlopen("libfontconfig.so.1", RTLD_NOW | RTLD_LOCAL);
        if (!lib)
            return f;
        const auto sym = [lib](auto& slot, const char* name) {
            slot = reinterpret_cast<std::remove_reference_t<decltype(slot)>>(::dlsym(lib, name));
            return slot != nullptr;
        };
        f.ok = sym(f.config, "FcInitLoadConfigAndFonts") && sym(f.pattern_create, "FcPatternCreate") &&
               sym(f.pattern_add_string, "FcPatternAddString") && sym(f.pattern_destroy, "FcPatternDestroy") &&
               sym(f.objectset_create, "FcObjectSetCreate") && sym(f.objectset_add, "FcObjectSetAdd") &&
               sym(f.objectset_destroy, "FcObjectSetDestroy") && sym(f.font_list, "FcFontList") &&
               sym(f.fontset_destroy, "FcFontSetDestroy");
        return f;
    }();
    if (!fc.ok)
        return false;
    static void* config = fc.config();
    if (!config)
        return false;
    void* pattern = fc.pattern_create();
    void* objects = fc.objectset_create();
    bool found = false;
    if (pattern && objects &&
        fc.pattern_add_string(pattern, "family", reinterpret_cast<const unsigned char*>(family.c_str())) &&
        fc.objectset_add(objects, "family")) {
        // FcFontSet: int nfont; int sfont; FcPattern** fonts.
        if (void* set = fc.font_list(config, pattern, objects)) {
            found = *static_cast<const int*>(set) > 0;
            fc.fontset_destroy(set);
        }
    }
    if (objects)
        fc.objectset_destroy(objects);
    if (pattern)
        fc.pattern_destroy(pattern);
    return found;
#endif
}

// --- text widths in the overlay's font ---

struct GlyphWidths {
    std::mutex mu;
    std::map<uint32_t, float> advance; // at font_scale 1, in pixels
    std::set<uint32_t> wanted;
};

GlyphWidths& glyph_widths()
{
    static GlyphWidths g;
    return g;
}

std::size_t encode_utf8(uint32_t cp, char (&out)[4]) noexcept
{
    if (cp < 0x80u) {
        out[0] = static_cast<char>(cp);
        return 1u;
    }
    if (cp < 0x800u) {
        out[0] = static_cast<char>(0xC0u | (cp >> 6));
        out[1] = static_cast<char>(0x80u | (cp & 0x3Fu));
        return 2u;
    }
    if (cp < 0x10000u) {
        out[0] = static_cast<char>(0xE0u | (cp >> 12));
        out[1] = static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu));
        out[2] = static_cast<char>(0x80u | (cp & 0x3Fu));
        return 3u;
    }
    out[0] = static_cast<char>(0xF0u | (cp >> 18));
    out[1] = static_cast<char>(0x80u | ((cp >> 12) & 0x3Fu));
    out[2] = static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu));
    out[3] = static_cast<char>(0x80u | (cp & 0x3Fu));
    return 4u;
}

// --- GIF (upstream's parse_gif, verbatim) ---

struct GifSrc {
    int x = 0;
    int y = 0;
    int w = 0;
    int h = 0;
    int delay_ms = 100;
    int disposal = 0;
};

struct GifParsed {
    bool ok = false;
    int width = 0;
    int height = 0;
    int plays = 1;
    bool can_animate = false;
    std::vector<GifSrc> frames;
};

struct ImageInfo {
    int width = 0;
    int height = 0;
    int frames = 1;
    int duration_ms = 0;
    bool animated = false;
};

bool canvas_fits(int w, int h)
{
    if (w <= 0 || h <= 0 || w > static_cast<int>(kMaxTextureDim) || h > static_cast<int>(kMaxTextureDim))
        return false;
    const uint64_t bytes = static_cast<uint64_t>(w) * static_cast<uint64_t>(h) * 4ull;
    return bytes > 0 && bytes <= kGifFrameBudget;
}

bool read_subblocks(const uint8_t* data, std::size_t n, std::size_t& i, std::vector<uint8_t>* out)
{
    int guard = 0;
    while (i < n && guard++ < 8192) {
        const uint8_t len = data[i++];
        if (len == 0)
            return true;
        if (i + len > n)
            return false;
        if (out && out->size() < 1024u * 1024u)
            out->insert(out->end(), data + i, data + i + len);
        i += len;
    }
    return false;
}

int read_u16(const uint8_t* p)
{
    return static_cast<int>(p[0] | (static_cast<unsigned>(p[1]) << 8u));
}

GifParsed parse_gif(const std::vector<uint8_t>& file)
{
    GifParsed parsed;
    if (file.size() < 13 ||
        (std::memcmp(file.data(), "GIF87a", 6) != 0 && std::memcmp(file.data(), "GIF89a", 6) != 0)) {
        return parsed;
    }
    const uint8_t* data = file.data();
    const std::size_t n = file.size();
    std::size_t i = 6;
    parsed.width = read_u16(data + i);
    parsed.height = read_u16(data + i + 2);
    const uint8_t packed = data[i + 4];
    i += 7;
    if (parsed.width <= 0 || parsed.height <= 0 || parsed.width > 65535 || parsed.height > 65535)
        return parsed;
    parsed.ok = true;
    if ((packed & 0x80u) != 0) {
        const unsigned gct = 3u * (1u << ((packed & 7u) + 1u));
        if (i + gct > n)
            return parsed;
        i += gct;
    }
    int delay_ms = 100;
    int disposal = 0;
    int blocks = 0;
    while (i < n && blocks++ < 8192 && parsed.frames.size() < 4096u) {
        const uint8_t block = data[i++];
        if (block == 0x3B)
            break;
        if (block == 0x21) {
            if (i >= n)
                break;
            const uint8_t label = data[i++];
            std::vector<uint8_t> payload;
            if (!read_subblocks(data, n, i, &payload))
                break;
            if (label == 0xF9 && payload.size() >= 4u) {
                disposal = (payload[0] >> 2) & 7;
                const int centiseconds = payload[1] | (payload[2] << 8);
                const int ms = centiseconds * 10;
                delay_ms = ms < 20 ? 100 : ms;
            } else if (label == 0xFF && payload.size() >= 14u &&
                       std::memcmp(payload.data(), "NETSCAPE2.0", 11) == 0 && payload[11] == 1) {
                const int loop = payload[12] | (payload[13] << 8);
                parsed.plays = loop == 0 ? -1 : loop + 1;
            }
            continue;
        }
        if (block != 0x2C)
            break;
        if (i + 9 > n)
            break;
        GifSrc frame;
        frame.x = read_u16(data + i);
        frame.y = read_u16(data + i + 2);
        frame.w = read_u16(data + i + 4);
        frame.h = read_u16(data + i + 6);
        const uint8_t image_packed = data[i + 8];
        i += 9;
        if ((image_packed & 0x80u) != 0) {
            const unsigned lct = 3u * (1u << ((image_packed & 7u) + 1u));
            if (i + lct > n)
                break;
            i += lct;
        }
        if (i >= n)
            break;
        ++i;
        if (!read_subblocks(data, n, i, nullptr))
            break;
        frame.delay_ms = delay_ms;
        frame.disposal = disposal;
        if (frame.w > 0 && frame.h > 0)
            parsed.frames.push_back(frame);
        delay_ms = 100;
        disposal = 0;
    }
    parsed.can_animate = parsed.frames.size() >= 2 && canvas_fits(parsed.width, parsed.height);
    return parsed;
}

bool read_capped(const std::string& path, std::vector<uint8_t>& file, bool& too_big)
{
    file.clear();
    too_big = false;
    std::ifstream in(path, std::ios::binary);
    if (!in)
        return false;
    in.seekg(0, std::ios::end);
    const std::streamoff end = in.tellg();
    if (end < 0)
        return false;
    const auto size = static_cast<uint64_t>(end);
    if (size > kGifFileReadCap) {
        too_big = true;
        return true;
    }
    if (size == 0)
        return true;
    try {
        file.resize(static_cast<std::size_t>(size));
    } catch (...) {
        return false;
    }
    in.seekg(0);
    in.read(reinterpret_cast<char*>(file.data()), static_cast<std::streamsize>(file.size()));
    if (!in) {
        file.clear();
        return false;
    }
    return true;
}

// Upstream's compose_gif, counting what it would keep: frames that decode, within the
// 64 MiB canvas budget; animated when there are two or more and their delays add up.
bool gif_animation(const std::vector<uint8_t>& file, const GifParsed& parsed, ImageInfo& out)
{
    if (!parsed.can_animate || file.size() > static_cast<std::size_t>(std::numeric_limits<int>::max()))
        return false;
    // WIC's frame count, cut at the first frame wic_frame_bgra fails on (compose_gif's break).
    const auto decodable = pengvin_vise_gif_frames_that_decode(
        file.data(), file.size(), static_cast<uint32_t>(std::min<std::size_t>(parsed.frames.size(), 0xFFFFFFFFu)),
        kMaxTextureDim);
    const int layers = static_cast<int>(decodable);
    const uint64_t canvas_bytes = static_cast<uint64_t>(parsed.width) * static_cast<uint64_t>(parsed.height) * 4ull;
    int count = std::min(static_cast<int>(parsed.frames.size()), layers);
    count = std::min<int>(count, static_cast<int>(kGifFrameBudget / canvas_bytes));
    if (count < 2)
        return false;
    int duration = 0;
    for (int i = 0; i < count; ++i) {
        const int delay = std::max(0, parsed.frames[static_cast<std::size_t>(i)].delay_ms);
        if (duration > std::numeric_limits<int>::max() - delay) {
            duration = std::numeric_limits<int>::max();
            break;
        }
        duration += delay;
    }
    if (duration <= 0)
        return false;
    out.width = parsed.width;
    out.height = parsed.height;
    out.frames = count;
    out.duration_ms = duration;
    out.animated = true;
    return true;
}

std::optional<ImageInfo> decode_image_info(const std::string& path)
{
    if (path.empty())
        return std::nullopt;
    std::vector<uint8_t> file;
    bool too_big = false;
    (void)read_capped(path, file, too_big);
    const bool is_gif = !too_big && file.size() >= 6 &&
                        (std::memcmp(file.data(), "GIF87a", 6) == 0 || std::memcmp(file.data(), "GIF89a", 6) == 0);
    GifParsed parsed;
    if (is_gif)
        parsed = parse_gif(file);
    ImageInfo info;
    if (parsed.can_animate && gif_animation(file, parsed, info))
        return info;
    if (parsed.ok) {
        info.width = parsed.width;
        info.height = parsed.height;
        return info;
    }
    uint32_t w = 0, h = 0;
    if (!pengvin_vise_image_size(path.c_str(), &w, &h) || w == 0 || h == 0 || w > 65535u || h > 65535u)
        return std::nullopt;
    info.width = static_cast<int>(w);
    info.height = static_cast<int>(h);
    return info;
}

struct InfoCache {
    std::mutex mu;
    std::map<std::string, std::optional<ImageInfo>> map;
};

InfoCache& info_cache()
{
    static InfoCache cache;
    return cache;
}

} // namespace

int vicehook_create_font(const wchar_t* file_path, const char* family_utf8, int weight, bool italic) noexcept
{
    if (weight < 0 || weight > 999)
        return -1;
    try {
        const bool from_file = file_path != nullptr && file_path[0] != L'\0';
        std::wstring key;
        std::wstring family;
        int stored_weight = weight;
        if (from_file) {
            std::wstring path(file_path);
            if (path.empty() || path.size() > 32768u)
                return -1;
            if (!font_file_supported(path))
                return -1;
            std::transform(path.begin(), path.end(), path.begin(),
                           [](wchar_t c) { return static_cast<wchar_t>(std::towlower(static_cast<wint_t>(c))); });
            key = L"f:";
            key += path;
        } else if (family_utf8 != nullptr && family_utf8[0] != '\0') {
            family = widen(std::string(family_utf8));
            if (family.empty() || family.size() > 512u)
                return -1;
            if (stored_weight == 0)
                stored_weight = 400;
            std::wstring folded = family;
            std::transform(folded.begin(), folded.end(), folded.begin(),
                           [](wchar_t c) { return static_cast<wchar_t>(std::towlower(static_cast<wint_t>(c))); });
            key = L"n:";
            key += folded;
        } else {
            return -1;
        }
        key += L"|";
        key += std::to_wstring(stored_weight);
        key += italic ? L"|1" : L"|0";

        auto& reg = font_registry();
        std::lock_guard lock(reg.mu);
        for (const CustomFont& existing : reg.fonts) {
            if (existing.key == key)
                return existing.id;
        }
        if (static_cast<int>(reg.fonts.size()) >= kMaxCustomFonts)
            return -1;
        if (!from_file && !family_installed(narrow(family)))
            return -1;
        CustomFont created;
        created.id = reg.next_id;
        created.key = std::move(key);
        reg.fonts.push_back(std::move(created));
        ++reg.next_id;
        return reg.fonts.back().id;
    } catch (...) {
        return -1;
    }
}

bool vicehook_image_info(const std::string& utf8_path, int& width, int& height, int& frames,
                         int& duration_ms) noexcept
{
    width = 0;
    height = 0;
    frames = 0;
    duration_ms = 0;
    try {
        std::optional<ImageInfo> info;
        auto& cache = info_cache();
        {
            std::lock_guard lock(cache.mu);
            if (const auto it = cache.map.find(utf8_path); it != cache.map.end())
                info = it->second;
            else
                info = cache.map.emplace(utf8_path, decode_image_info(utf8_path)).first->second;
        }
        if (!info || info->width <= 0 || info->height <= 0 || info->frames <= 0)
            return false;
        width = info->width;
        height = info->height;
        frames = info->frames;
        duration_ms = info->animated ? info->duration_ms : 0;
        return true;
    } catch (...) {
        return false;
    }
}

// --- ViceHookRaster: no CPU picture here; the bridge draws through VISE's draw API ---

namespace {
struct TextStyleStore {
    std::mutex mu;
    std::vector<ViceHookTextStyle> styles;
};
TextStyleStore& text_style_store()
{
    static TextStyleStore s;
    return s;
}
} // namespace

int vicehook_create_text_style(const ViceHookTextStyle& style) noexcept
{
    if (!std::isfinite(style.text_size) || !std::isfinite(style.outline) ||
        !std::isfinite(style.shadow_x) || !std::isfinite(style.shadow_y) ||
        !std::isfinite(style.shadow_blur) || !std::isfinite(style.tracking) ||
        !std::isfinite(style.line_spacing)) {
        return -1;
    }
    try {
        auto& store = text_style_store();
        std::lock_guard lock(store.mu);
        for (std::size_t i = 0; i < store.styles.size(); ++i) {
            if (store.styles[i] == style)
                return static_cast<int>(i);
        }
        if (store.styles.size() >= 256u)
            return -1;
        const int id = static_cast<int>(store.styles.size());
        store.styles.push_back(style);
        return id;
    } catch (...) {
        return -1;
    }
}

bool vicehook_get_text_style(int id, ViceHookTextStyle& out) noexcept
{
    if (id < 0)
        return false;
    try {
        auto& store = text_style_store();
        std::lock_guard lock(store.mu);
        const auto idx = static_cast<std::size_t>(id);
        if (idx >= store.styles.size())
            return false;
        out = store.styles[idx];
        return true;
    } catch (...) {
        return false;
    }
}

bool vicehook_write_png_bgra(const std::wstring&, uint32_t, uint32_t, const uint8_t*) noexcept
{
    return false;
}

struct ViceHookRaster::Impl {};

ViceHookRaster::~ViceHookRaster()
{
    stop();
}

bool ViceHookRaster::start(SinkFn, void*, ForegroundFn)
{
    return false;
}

void ViceHookRaster::stop() noexcept
{
    running_.store(false, std::memory_order_release);
}

void ViceHookRaster::set_viewport(uint32_t width, uint32_t height) noexcept
{
    std::lock_guard lock(mutex_);
    width_ = width;
    height_ = height;
}

void ViceHookRaster::submit(std::vector<Command>) noexcept {}

bool ViceHookRaster::showing() const noexcept
{
    return false;
}

void ViceHookRaster::preload(std::vector<std::string>) noexcept {}

void ViceHookRaster::release(std::string utf8_path) noexcept
{
    try {
        auto& cache = info_cache();
        std::lock_guard lock(cache.mu);
        cache.map.erase(utf8_path);
    } catch (...) {
    }
}

void ViceHookRaster::thread_main(ForegroundFn) noexcept {}

bool ViceHookRaster::copy_latest_rgba(std::vector<uint8_t>& out_rgba, uint32_t& out_width,
                                      uint32_t& out_height) const noexcept
{
    out_rgba.clear();
    out_width = 0u;
    out_height = 0u;
    return false;
}

bool ViceHookRaster::paint_once(const std::vector<Command>&, uint32_t, uint32_t, std::vector<uint8_t>& out_rgba)
{
    out_rgba.clear();
    return false;
}

float ViceHookRaster::measure_text_height(std::string_view utf8, float size, float /*viewport_w*/,
                                          float viewport_h, int /*font*/) noexcept
{
    if (utf8.empty() || !std::isfinite(size) || size <= 0.0f || size > 1.0e6f ||
        !std::isfinite(viewport_h) || viewport_h < 1.0f) {
        return 0.0f;
    }
    int lines = 1;
    for (const char ch : utf8) {
        if (ch == '\n')
            ++lines;
    }
    const float font_scale = std::max(0.25f, (size * viewport_h) / 16.0f);
    const float line_h = 16.0f * font_scale * 1.25f;
    const float total = line_h * static_cast<float>(lines) / viewport_h;
    return std::isfinite(total) && total > 0.0f ? total : 0.0f;
}

float ViceHookRaster::measure_text_width(std::string_view utf8, float size, float viewport_w, float viewport_h,
                                         int /*font*/) noexcept
{
    if (utf8.empty() || !std::isfinite(size) || size <= 0.0f || size > 1.0e6f || !std::isfinite(viewport_w) ||
        !std::isfinite(viewport_h) || viewport_w < 1.0f || viewport_h < 1.0f) {
        return 0.0f;
    }
    try {
        std::vector<uint32_t> cps;
        if (!decode_utf8(utf8, cps) || cps.empty())
            return 0.0f;
        auto& g = glyph_widths();
        std::lock_guard lock(g.mu);
        float px = 0.0f;
        bool complete = true;
        for (const uint32_t cp : cps) {
            const auto it = g.advance.find(cp);
            if (it != g.advance.end()) {
                px += it->second;
                continue;
            }
            complete = false;
            if (g.wanted.size() < 1024u && g.advance.size() < 8192u)
                g.wanted.insert(cp);
        }
        if (!complete)
            return 0.0f; // known after the next overlay frame, as a font not loaded yet measures 0
        // CompatOverlayState::render draws text at font_scale max(0.25, size * vh / 16).
        const float font_scale = std::max(0.25f, (size * viewport_h) / 16.0f);
        const float width = px * font_scale / viewport_w;
        return std::isfinite(width) && width > 0.0f ? width : 0.0f;
    } catch (...) {
        return 0.0f;
    }
}

namespace vh_platform {

void note_hud_text_metrics(const vise_draw_api_v1* draw) noexcept
{
    if (!draw || !draw->measure_text)
        return;
    try {
        auto& g = glyph_widths();
        std::vector<uint32_t> todo;
        {
            std::lock_guard lock(g.mu);
            if (g.advance.empty())
                for (uint32_t cp = 0x20u; cp < 0x7Fu; ++cp)
                    g.wanted.insert(cp);
            if (g.wanted.empty())
                return;
            todo.assign(g.wanted.begin(), g.wanted.end());
            g.wanted.clear();
        }
        std::vector<std::pair<uint32_t, float>> measured;
        measured.reserve(todo.size());
        for (const uint32_t cp : todo) {
            char bytes[4]{};
            const std::size_t n = encode_utf8(cp, bytes);
            // Two copies, so a space or other blank glyph measures its advance too.
            char pair[8]{};
            std::memcpy(pair, bytes, n);
            std::memcpy(pair + n, bytes, n);
            float w1 = 0.0f, w2 = 0.0f, h = 0.0f;
            draw->measure_text(draw->ctx, vise_str_view_t{pair, n}, 1.0f, &w1, &h);
            draw->measure_text(draw->ctx, vise_str_view_t{pair, 2u * n}, 1.0f, &w2, &h);
            const float advance = w2 - w1;
            measured.emplace_back(cp, std::isfinite(advance) && advance > 0.0f ? advance : 0.0f);
        }
        std::lock_guard lock(g.mu);
        for (const auto& [cp, advance] : measured)
            g.advance[cp] = advance;
    } catch (...) {
    }
}

} // namespace vh_platform

} // namespace vise::compat
