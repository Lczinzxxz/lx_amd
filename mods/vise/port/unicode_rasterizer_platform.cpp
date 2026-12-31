#include "unicode_rasterizer_platform.hpp"

#include "pengvin_host.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

#ifndef _WIN32
#  include <fcntl.h>
#  include <sys/mman.h>
#  include <sys/stat.h>
#  include <unistd.h>
#endif

#define STBTT_STATIC
#define STB_TRUETYPE_IMPLEMENTATION
#include <imstb_truetype.h>

namespace vise::port {
namespace {

enum class ScriptKind : uint8_t {
    latin_cyrillic,
    hangul,
    kana,
    cjk,
};

ScriptKind classify_script(uint32_t cp) noexcept
{
    if ((cp >= 0x1100u && cp <= 0x11FFu) || (cp >= 0x3130u && cp <= 0x318Fu) ||
        (cp >= 0xAC00u && cp <= 0xD7AFu)) {
        return ScriptKind::hangul;
    }
    if (cp >= 0x3040u && cp <= 0x30FFu)
        return ScriptKind::kana;
    if ((cp >= 0x2E80u && cp <= 0x9FFFu) || (cp >= 0xF900u && cp <= 0xFAFFu) ||
        (cp >= 0xFE30u && cp <= 0xFE4Fu) || (cp >= 0xFF00u && cp <= 0xFFEFu)) {
        return ScriptKind::cjk;
    }
    return ScriptKind::latin_cyrillic;
}

constexpr const char* kSystemLatinFonts[] = {
#ifdef _WIN32
    "C:\\Windows\\Fonts\\arial.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
#else
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/liberation-sans-fonts/LiberationSans-Regular.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
#endif
};

constexpr const char* kSystemCjkFonts[] = {
#ifdef _WIN32
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\simhei.ttf",
    "C:\\Windows\\Fonts\\meiryo.ttc",
#else
    "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/adobe-source-han-sans-cn/SourceHanSansCN-Regular.otf",
    "/usr/share/fonts/adobe-source-han-sans/SourceHanSansCN-Regular.otf",
    "/usr/share/fonts/adobe-source-han-sans/SourceHanSans.ttc",
    "/usr/share/fonts/opentype/source-han-sans/SourceHanSans-Regular.ttc",
#endif
};

constexpr const char* kSystemKoreanFonts[] = {
#ifdef _WIN32
    "C:\\Windows\\Fonts\\malgun.ttf",
    "C:\\Windows\\Fonts\\gulim.ttc",
#else
    "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/adobe-source-han-sans-kr/SourceHanSansKR-Regular.otf",
    "/usr/share/fonts/adobe-source-han-sans/SourceHanSansKR-Regular.otf",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/usr/share/fonts/naver-nanum-gothic-fonts/NanumGothic.ttf",
    "/usr/share/fonts/nanum/NanumGothic.ttf",
    "/usr/share/fonts/TTF/NanumGothic.ttf",
    "/usr/share/fonts/truetype/unfonts-core/UnDotum.ttf",
    "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
#endif
};

constexpr const char* kCjkFamilies[] = {
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "Source Han Sans CN",
};

constexpr const char* kKoreanFamilies[] = {
    "Noto Sans CJK KR",
    "Source Han Sans KR",
    "Source Han Sans K",
};

constexpr const char* kKanaFamilies[] = {
    "Noto Sans CJK JP",
    "Source Han Sans JP",
};

struct MappedFace {
#ifdef _WIN32
    std::vector<unsigned char> owned;
    std::size_t map_len = 0u;
#else
    void* map = MAP_FAILED;
    std::size_t map_len = 0u;
#endif
    stbtt_fontinfo info{};
    int32_t ascent = 0;
    int32_t descent = 0;

    ~MappedFace()
    {
#ifndef _WIN32
        if (map != MAP_FAILED)
            ::munmap(map, map_len);
#endif
    }

    static std::unique_ptr<MappedFace> open(const std::filesystem::path& path,
                                            const char* const* preferred_families,
                                            std::size_t family_count)
    {
        auto face = std::make_unique<MappedFace>();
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
        if (::fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 12) {
            face->map_len = static_cast<std::size_t>(st.st_size);
            face->map = ::mmap(nullptr, face->map_len, PROT_READ, MAP_PRIVATE, fd, 0);
        }
        ::close(fd);
        if (face->map == MAP_FAILED)
            return nullptr;
        auto* data = static_cast<unsigned char*>(face->map);
#endif
        int offset = -1;
        if (preferred_families && family_count > 0u && stbtt_GetNumberOfFonts(data) > 1) {
            for (std::size_t i = 0u; i < family_count; ++i) {
                offset = stbtt_FindMatchingFont(data, preferred_families[i], STBTT_MACSTYLE_NONE);
                if (offset >= 0)
                    break;
            }
        }
        if (offset < 0)
            offset = stbtt_GetFontOffsetForIndex(data, 0);
        if (offset < 0 || !stbtt_InitFont(&face->info, data, offset))
            return nullptr;
        int raw_ascent = 0, raw_descent = 0, raw_gap = 0;
        stbtt_GetFontVMetrics(&face->info, &raw_ascent, &raw_descent, &raw_gap);
        face->ascent = raw_ascent;
        face->descent = -raw_descent;
        return face;
    }

    int glyph(uint32_t cp) const noexcept { return stbtt_FindGlyphIndex(&info, static_cast<int>(cp)); }
};

class LinuxUnicodeRasterizer {
public:
    void ensure_loaded() noexcept
    {
        if (loaded_)
            return;
        loaded_ = true;
        try {
            std::filesystem::path bundled;
            if (const auto* host = pengvin_vise_host(); host && host->mod_dir.data && host->mod_dir.len) {
                bundled = std::filesystem::path(
                    std::string(reinterpret_cast<const char*>(host->mod_dir.data), host->mod_dir.len)) /
                    "menu" / "fonts";
            }
            if (!bundled.empty())
                latin_ = MappedFace::open(bundled / "LiberationSans-Regular.ttf", nullptr, 0u);
            if (!latin_) {
                for (const char* p : kSystemLatinFonts) {
                    latin_ = MappedFace::open(p, nullptr, 0u);
                    if (latin_)
                        break;
                }
            }
            for (const char* p : kSystemCjkFonts) {
                cjk_ = MappedFace::open(p, kCjkFamilies, std::size(kCjkFamilies));
                if (cjk_) {
                    kana_ = MappedFace::open(p, kKanaFamilies, std::size(kKanaFamilies));
                    break;
                }
            }
            if (!cjk_ && !bundled.empty())
                cjk_ = MappedFace::open(bundled / "NotoSansCJKsc-Regular-subset.otf", kCjkFamilies, std::size(kCjkFamilies));
            for (const char* p : kSystemKoreanFonts) {
                auto face = MappedFace::open(p, kKoreanFamilies, std::size(kKoreanFamilies));
                if (face && face->glyph(0xD55Cu) != 0) {
                    korean_ = std::move(face);
                    break;
                }
            }
        } catch (...) {
        }
    }

    bool ready() noexcept
    {
        ensure_loaded();
        return latin_ != nullptr || cjk_ != nullptr || korean_ != nullptr;
    }

    bool fill_metrics(vise::core::UnicodeFontMetrics& out) noexcept
    {
        ensure_loaded();
        const MappedFace* ref = latin_ ? latin_.get() : (cjk_ ? cjk_.get() : korean_.get());
        if (!ref)
            return false;
        const float scale = stbtt_ScaleForMappingEmToPixels(&ref->info, static_cast<float>(vise::core::unicode_glyph_ref_px));
        out.size = vise::core::unicode_glyph_ref_px;
        out.ascent = std::max<int32_t>(1, static_cast<int32_t>(std::lround(static_cast<float>(ref->ascent) * scale)));
        out.descent = std::max<int32_t>(1, static_cast<int32_t>(std::lround(static_cast<float>(ref->descent) * scale)));
        out.line = std::max<int32_t>(out.ascent + out.descent, vise::core::unicode_glyph_ref_px);
        out.pad = vise::core::unicode_glyph_pad;
        out.cap = std::max<int32_t>(1, (out.ascent * 3) / 4);
        out.cap_top = std::max<int32_t>(0, out.ascent - out.cap + out.pad);
        return true;
    }

    bool rasterize(uint32_t cp, int32_t ref_px, int32_t pad,
                   vise::core::RasterizedUnicodeGlyph& out) noexcept
    {
        if (cp == 0u || cp > 0xFFFFu || ref_px <= 0 || pad < 0)
            return false;
        ensure_loaded();
        std::array<const MappedFace*, 4> chain{};
        switch (classify_script(cp)) {
        case ScriptKind::hangul:
            chain = {korean_.get(), cjk_.get(), latin_.get(), nullptr};
            break;
        case ScriptKind::kana:
            chain = {kana_.get(), cjk_.get(), latin_.get(), nullptr};
            break;
        case ScriptKind::cjk:
            chain = {cjk_.get(), kana_.get(), korean_.get(), latin_.get()};
            break;
        case ScriptKind::latin_cyrillic:
        default:
            chain = {latin_.get(), cjk_.get(), korean_.get(), nullptr};
            break;
        }

        const MappedFace* chosen = nullptr;
        int glyph_index = 0;
        for (const MappedFace* cand : chain) {
            if (!cand)
                continue;
            const int g = cand->glyph(cp);
            if (g != 0) {
                chosen = cand;
                glyph_index = g;
                break;
            }
        }
        if (!chosen || glyph_index == 0)
            return false;

        vise::core::UnicodeFontMetrics ref_metrics{};
        if (!fill_metrics(ref_metrics))
            return false;

        const float scale = stbtt_ScaleForMappingEmToPixels(&chosen->info, static_cast<float>(ref_px));
        int adv_raw = 0, lsb_raw = 0;
        stbtt_GetGlyphHMetrics(&chosen->info, glyph_index, &adv_raw, &lsb_raw);
        const int32_t adv = adv_raw > 0 ? static_cast<int32_t>(std::lround(static_cast<float>(adv_raw) * scale)) : ref_px;

        int ix0 = 0, iy0 = 0, ix1 = 0, iy1 = 0;
        stbtt_GetGlyphBitmapBox(&chosen->info, glyph_index, scale, scale, &ix0, &iy0, &ix1, &iy1);
        const int32_t bw = ix1 > ix0 ? (ix1 - ix0) : 0;
        const int32_t bh = iy1 > iy0 ? (iy1 - iy0) : 0;
        const int32_t cell_h = ref_metrics.line + 2 * pad;
        const int32_t w = std::max<int32_t>(1, bw + 2 * pad);
        const int32_t h = std::max<int32_t>(1, cell_h);

        try {
            out = {};
            out.code = cp;
            out.w = w;
            out.h = h;
            out.xoff = ix0 - pad;
            out.advance = adv;
            out.alpha.assign(static_cast<std::size_t>(w) * static_cast<std::size_t>(h), 0u);
            if (bw <= 0 || bh <= 0)
                return true;

            std::vector<uint8_t> bmp(static_cast<std::size_t>(bw) * static_cast<std::size_t>(bh), 0u);
            stbtt_MakeGlyphBitmap(&chosen->info, bmp.data(), bw, bh, bw, scale, scale, glyph_index);

            const int32_t baseline_y = pad + ref_metrics.ascent;
            const int32_t dst_y0 = baseline_y + iy0;
            for (int32_t row = 0; row < bh; ++row) {
                const int32_t dy = dst_y0 + row;
                if (dy < 0 || dy >= h)
                    continue;
                for (int32_t col = 0; col < bw; ++col) {
                    const int32_t dx = pad + col;
                    if (dx < 0 || dx >= w)
                        continue;
                    out.alpha[static_cast<std::size_t>(dy) * static_cast<std::size_t>(w) +
                              static_cast<std::size_t>(dx)] =
                        bmp[static_cast<std::size_t>(row) * static_cast<std::size_t>(bw) +
                            static_cast<std::size_t>(col)];
                }
            }
            return true;
        } catch (...) {
            return false;
        }
    }

    std::mutex mutex;

private:
    bool loaded_ = false;
    std::unique_ptr<MappedFace> latin_;
    std::unique_ptr<MappedFace> cjk_;
    std::unique_ptr<MappedFace> kana_;
    std::unique_ptr<MappedFace> korean_;
};

LinuxUnicodeRasterizer& instance() noexcept
{
    static auto* r = new LinuxUnicodeRasterizer();
    return *r;
}

bool metrics_cb(void* user, vise::core::UnicodeFontMetrics& out)
{
    auto* r = static_cast<LinuxUnicodeRasterizer*>(user);
    std::lock_guard lock(r->mutex);
    return r->fill_metrics(out);
}

bool rasterize_cb(void* user, uint32_t code, int32_t ref_px, int32_t pad,
                  vise::core::RasterizedUnicodeGlyph& out)
{
    auto* r = static_cast<LinuxUnicodeRasterizer*>(user);
    std::lock_guard lock(r->mutex);
    return r->rasterize(code, ref_px, pad, out);
}

} // namespace

const vise::core::UnicodeGlyphRasterizer* unicode_glyph_rasterizer() noexcept
{
    static const vise::core::UnicodeGlyphRasterizer table{
        &instance(),
        &metrics_cb,
        &rasterize_cb,
    };
    return &table;
}

} // namespace vise::port
