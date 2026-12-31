#include "vise_menu_cjk_glyphs.hpp"

#include "vise_menu_platform.hpp"

#include <algorithm>
#include <cmath>
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

#ifndef _WIN32
#  include <fcntl.h>
#  include <sys/mman.h>
#  include <sys/stat.h>
#  include <unistd.h>
#endif

// ImGui's own stb_truetype (1.91.6), private to this file as imgui_draw.cpp keeps its copy.
#define STBTT_STATIC
#define STB_TRUETYPE_IMPLEMENTATION
#include <imstb_truetype.h>

namespace vise_menu {
namespace {

// Noto Sans CJK and Source Han Sans where distributions install them, Simplified Chinese first as
// Microsoft YaHei is. The variable Noto Sans CJK (CFF2 outlines) is left out: stb_truetype reads
// TrueType and CFF only, and fails cleanly on it.
constexpr const char* kSystemCjkFonts[] = {
#ifdef _WIN32
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\simhei.ttf",
    "C:\\Windows\\Fonts\\meiryo.ttc",
#else
    "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc", // Fedora
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",              // Debian, Ubuntu
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",                   // Arch, SteamOS
    "/usr/share/fonts/truetype/NotoSansCJK-Regular.ttc",                   // openSUSE
    "/usr/share/fonts/adobe-source-han-sans-cn/SourceHanSansCN-Regular.otf",
    "/usr/share/fonts/adobe-source-han-sans/SourceHanSansCN-Regular.otf",
    "/usr/share/fonts/adobe-source-han-sans/SourceHanSans.ttc",
    "/usr/share/fonts/opentype/source-han-sans/SourceHanSans-Regular.ttc",
#endif
};

// Where distributions install a face with Hangul, for the Korean locale when the face above has none (the
// subset VISE ships and the China-only Source Han Sans hold no Hangul). Upstream asks GDI for Malgun Gothic.
constexpr const char* kSystemKoreanFonts[] = {
#ifdef _WIN32
    "C:\\Windows\\Fonts\\malgun.ttf",
    "C:\\Windows\\Fonts\\gulim.ttc",
#else
    "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc", // Fedora
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",              // Debian, Ubuntu
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",                   // Arch, SteamOS
    "/usr/share/fonts/truetype/NotoSansCJK-Regular.ttc",                   // openSUSE
    "/usr/share/fonts/adobe-source-han-sans-kr/SourceHanSansKR-Regular.otf",
    "/usr/share/fonts/adobe-source-han-sans/SourceHanSansKR-Regular.otf",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",     // Debian, Ubuntu
    "/usr/share/fonts/naver-nanum-gothic-fonts/NanumGothic.ttf", // Fedora
    "/usr/share/fonts/nanum/NanumGothic.ttf",
    "/usr/share/fonts/TTF/NanumGothic.ttf",
    "/usr/share/fonts/truetype/unfonts-core/UnDotum.ttf",
    "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
#endif
};

constexpr bool is_hangul(std::uint32_t cp) noexcept { return cp >= 0xAC00u && cp <= 0xD7A3u; }

// The face a collection holds for Simplified Chinese, by family name.
constexpr const char* kCjkFamilies[] = {
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "Source Han Sans CN",
};

} // namespace

// One font file, mapped, and the face of it the atlas draws from.
struct CjkGlyphAtlas::Face {
#ifdef _WIN32
    std::vector<unsigned char> owned;
    std::size_t map_len = 0u;
#else
    void* map = MAP_FAILED;
    std::size_t map_len = 0u;
#endif
    stbtt_fontinfo info{};
    float scale = 0.0f;
    int ascent_px = 0; // GDI's tmAscent: usWinAscent at the em size

    ~Face()
    {
#ifndef _WIN32
        if (map != MAP_FAILED)
            munmap(map, map_len);
#endif
    }

    static std::unique_ptr<Face> open(const std::filesystem::path& path, bool want_cjk_face)
    {
        auto face = std::make_unique<Face>();
#ifdef _WIN32
        std::ifstream in(path, std::ios::binary | std::ios::ate);
        if (!in)
            return nullptr;
        const std::streamoff sz = in.tellg();
        if (sz <= 12)
            return nullptr;
        face->owned.resize(static_cast<std::size_t>(sz));
        in.seekg(0);
        if (!in.read(reinterpret_cast<char*>(face->owned.data()), sz))
            return nullptr;
        face->map_len = face->owned.size();
        auto* data = face->owned.data();
#else
        const int fd = ::open(path.c_str(), O_RDONLY | O_CLOEXEC);
        if (fd < 0)
            return nullptr;
        struct stat st{};
        if (fstat(fd, &st) == 0 && st.st_size > 12) {
            face->map_len = static_cast<std::size_t>(st.st_size);
            face->map = mmap(nullptr, face->map_len, PROT_READ, MAP_PRIVATE, fd, 0);
        }
        ::close(fd);
        if (face->map == MAP_FAILED)
            return nullptr;
        auto* data = static_cast<unsigned char*>(face->map);
#endif
        int offset = -1;
        if (want_cjk_face && stbtt_GetNumberOfFonts(data) > 1) {
            for (const char* family : kCjkFamilies) {
                offset = stbtt_FindMatchingFont(data, family, STBTT_MACSTYLE_NONE);
                if (offset >= 0)
                    break;
            }
        }
        if (offset < 0)
            offset = stbtt_GetFontOffsetForIndex(data, 0);
        if (offset < 0 || !stbtt_InitFont(&face->info, data, offset))
            return nullptr;
        // CreateFontW with a negative height asks for that em size.
        face->scale = stbtt_ScaleForMappingEmToPixels(&face->info, kRefFontPx);
        int ascent = 0;
        if (const stbtt_uint32 os2 = stbtt__find_table(data, static_cast<stbtt_uint32>(offset), "OS/2");
            os2 != 0u && static_cast<std::size_t>(os2) + 76u <= face->map_len) {
            ascent = ttUSHORT(data + os2 + 74);
        } else {
            stbtt_GetFontVMetrics(&face->info, &ascent, nullptr, nullptr);
        }
        face->ascent_px = static_cast<int>(std::lround(static_cast<float>(ascent) * face->scale));
        return face;
    }

    int glyph(std::uint32_t cp) const noexcept { return stbtt_FindGlyphIndex(&info, static_cast<int>(cp)); }
};

CjkGlyphAtlas::CjkGlyphAtlas() : rgba(static_cast<std::size_t>(kAtlasSize) * kAtlasSize * 4u, 0u)
{
    try {
        for (const char* path : kSystemCjkFonts) {
            font_ = Face::open(path, true);
            if (font_)
                break;
        }
        const auto fonts = platform::mod_dir() / "menu" / "fonts";
        if (!font_ && !fonts.empty())
            font_ = Face::open(fonts / "NotoSansCJKsc-Regular-subset.otf", true);
        // Liberation Sans has Arial's metrics, the Windows overlay's second Latin face.
        if (!fonts.empty())
            latin_font_ = Face::open(fonts / "LiberationSans-Regular.ttf", false);
    } catch (...) {
    }
}

CjkGlyphAtlas::~CjkGlyphAtlas() = default;

void CjkGlyphAtlas::touch(std::uint32_t x, std::uint32_t y, std::uint32_t w, std::uint32_t h) noexcept
{
    dirty_x0_ = std::min(dirty_x0_, x);
    dirty_y0_ = std::min(dirty_y0_, y);
    dirty_x1_ = std::max(dirty_x1_, x + w);
    dirty_y1_ = std::max(dirty_y1_, y + h);
    dirty = true;
}

bool CjkGlyphAtlas::dirty_rect(std::uint32_t& x, std::uint32_t& y, std::uint32_t& w, std::uint32_t& h) const noexcept
{
    if (!dirty || dirty_x1_ <= dirty_x0_ || dirty_y1_ <= dirty_y0_)
        return false;
    x = dirty_x0_;
    y = dirty_y0_;
    w = dirty_x1_ - dirty_x0_;
    h = dirty_y1_ - dirty_y0_;
    return true;
}

void CjkGlyphAtlas::mark_uploaded() noexcept
{
    dirty = false;
    dirty_x0_ = dirty_y0_ = kAtlasSize;
    dirty_x1_ = dirty_y1_ = 0u;
}

const CjkGlyphAtlas::Face* CjkGlyphAtlas::korean_face()
{
    if (!korean_searched_) {
        korean_searched_ = true;
        for (const char* path : kSystemKoreanFonts) {
            auto face = Face::open(path, true);
            if (face && face->glyph(0xD55Cu) != 0) { // U+D55C HAN
                korean_font_ = std::move(face);
                break;
            }
        }
    }
    return korean_font_.get();
}

bool CjkGlyphAtlas::lookup_or_rasterize(std::uint32_t cp, FallbackGlyphMetrics& out) noexcept
{
    try {
        if (const auto it = cache_.find(cp); it != cache_.end()) {
            out = it->second;
            return out.valid;
        }
        if ((!font_ && !latin_font_) || cp == 0u || cp > 0xFFFFu)
            return false;

        // Liberation Sans for Latin-Extended & Cyrillic (< 0x2E80), the CJK face for the rest.
        const bool prefer_latin = (cp < 0x2E80u) && latin_font_;
        const Face* face = prefer_latin ? latin_font_.get() : (font_ ? font_.get() : latin_font_.get());
        int glyph = face->glyph(cp);
        if (glyph == 0) {
            // Not in that face: the other one, as GDI's fallback font; else the face's own
            // missing-glyph box, as GDI draws.
            const Face* other = (face == latin_font_.get()) ? font_.get() : latin_font_.get();
            if (other && other != face) {
                if (const int g = other->glyph(cp); g != 0) {
                    face = other;
                    glyph = g;
                }
            }
        }

        if (glyph == 0 && is_hangul(cp)) {
            if (const Face* korean = korean_face()) {
                if (const int g = korean->glyph(cp); g != 0) {
                    face = korean;
                    glyph = g;
                }
            }
        }

        FallbackGlyphMetrics m{};
        m.valid = true;
        int advance = 0;
        stbtt_GetGlyphHMetrics(&face->info, glyph, &advance, nullptr);
        m.advance_x = static_cast<float>(std::lround(static_cast<float>(advance) * face->scale));
        if (m.advance_x <= 0.0f)
            m.advance_x = kRefFontPx * 0.9f;

        int ix0 = 0, iy0 = 0, ix1 = 0, iy1 = 0;
        stbtt_GetGlyphBitmapBox(&face->info, glyph, face->scale, face->scale, &ix0, &iy0, &ix1, &iy1);
        const std::uint32_t bw = ix1 > ix0 ? static_cast<std::uint32_t>(ix1 - ix0) : 0u;
        const std::uint32_t bh = iy1 > iy0 ? static_cast<std::uint32_t>(iy1 - iy0) : 0u;
        if (bw > 0u && bh > 0u && bw < kAtlasSize - 2u && bh < kAtlasSize - 2u) {
            std::vector<std::uint8_t> buf(static_cast<std::size_t>(bw) * bh, 0u);
            stbtt_MakeGlyphBitmap(&face->info, buf.data(), static_cast<int>(bw), static_cast<int>(bh),
                                  static_cast<int>(bw), face->scale, face->scale, glyph);
            if (pen_x_ + bw + 2u >= kAtlasSize) {
                pen_x_ = 1u;
                pen_y_ += shelf_h_ + 2u;
                shelf_h_ = 0u;
            }
            if (pen_y_ + bh + 2u < kAtlasSize) {
                for (std::uint32_t row = 0u; row < bh; ++row) {
                    for (std::uint32_t col = 0u; col < bw; ++col) {
                        const std::size_t dst =
                            (static_cast<std::size_t>(pen_y_ + row) * kAtlasSize + (pen_x_ + col)) * 4u;
                        rgba[dst + 0u] = 255u;
                        rgba[dst + 1u] = 255u;
                        rgba[dst + 2u] = 255u;
                        rgba[dst + 3u] = buf[static_cast<std::size_t>(row) * bw + col];
                    }
                }
                const float inv = 1.0f / static_cast<float>(kAtlasSize);
                m.u0 = static_cast<float>(pen_x_) * inv;
                m.v0 = static_cast<float>(pen_y_) * inv;
                m.u1 = static_cast<float>(pen_x_ + bw) * inv;
                m.v1 = static_cast<float>(pen_y_ + bh) * inv;
                // GDI's glyph origin is (ix0, -iy0): left of the box, top above the baseline.
                m.x0 = static_cast<float>(ix0);
                m.y0 = static_cast<float>(face->ascent_px + iy0);
                m.x1 = m.x0 + static_cast<float>(bw);
                m.y1 = m.y0 + static_cast<float>(bh);

                touch(pen_x_, pen_y_, bw, bh);
                pen_x_ += bw + 2u;
                shelf_h_ = std::max(shelf_h_, bh);
            }
        }

        cache_[cp] = m;
        out = m;
        return m.valid;
    } catch (...) {
        return false;
    }
}

bool CjkGlyphAtlas::lookup_thunk(void* ctx, std::uint32_t cp, FallbackGlyphMetrics& out) noexcept
{
    if (!ctx)
        return false;
    return static_cast<CjkGlyphAtlas*>(ctx)->lookup_or_rasterize(cp, out);
}

} // namespace vise_menu
