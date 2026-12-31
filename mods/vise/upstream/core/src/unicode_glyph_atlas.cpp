#include <vise/unicode_glyph_atlas.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <iterator>
#include <limits>
#include <utility>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::core {
namespace {

struct ShelfPacker {
    uint32_t x = 0u;
    uint32_t y = 0u;
    uint32_t row = 0u;

    bool place(uint32_t w, uint32_t h, uint32_t& at_x, uint32_t& at_y) noexcept
    {
        if (w == 0u || h == 0u || w > kit_atlas_width)
            return false;
        if (x + w > kit_atlas_width) {
            x = 0u;
            y = y + row + 1u;
            row = 0u;
        }
        if (y + h > unicode_glyph_atlas_max_height)
            return false;
        at_x = x;
        at_y = y;
        x += w + 1u;
        row = std::max(row, h);
        return true;
    }
};

#ifdef _WIN32

enum class ScriptFontKind : uint8_t {
    latin_cyrillic,
    hangul,
    kana,
    cjk,
};

ScriptFontKind classify_script(uint32_t cp) noexcept
{
    if ((cp >= 0x1100u && cp <= 0x11FFu) || (cp >= 0x3130u && cp <= 0x318Fu) ||
        (cp >= 0xAC00u && cp <= 0xD7AFu)) {
        return ScriptFontKind::hangul;
    }
    if (cp >= 0x3040u && cp <= 0x30FFu)
        return ScriptFontKind::kana;
    if ((cp >= 0x2E80u && cp <= 0x9FFFu) || (cp >= 0xF900u && cp <= 0xFAFFu) ||
        (cp >= 0xFE30u && cp <= 0xFE4Fu) || (cp >= 0xFF00u && cp <= 0xFFEFu)) {
        return ScriptFontKind::cjk;
    }
    return ScriptFontKind::latin_cyrillic;
}

struct GdiFontSlot {
    HFONT font = nullptr;
    TEXTMETRICW tm{};
};

class GdiUnicodeRasterizer {
public:
    GdiUnicodeRasterizer() noexcept
    {
        hdc_ = ::CreateCompatibleDC(nullptr);
        if (!hdc_)
            return;

        static constexpr const wchar_t* kLatinFaces[] = {L"Segoe UI", L"Arial", L"Tahoma"};
        static constexpr const wchar_t* kCjkFaces[] = {
            L"Microsoft JhengHei UI", L"Microsoft YaHei UI", L"Microsoft YaHei", L"SimHei"};
        static constexpr const wchar_t* kCjkAltFaces[] = {
            L"Microsoft YaHei UI", L"Microsoft YaHei", L"Microsoft JhengHei UI", L"SimHei"};
        static constexpr const wchar_t* kKoreanFaces[] = {
            L"Malgun Gothic", L"Microsoft YaHei UI", L"Segoe UI"};
        static constexpr const wchar_t* kKanaFaces[] = {
            L"Yu Gothic UI", L"Meiryo UI", L"Microsoft YaHei UI"};

        latin_ = load_first(kLatinFaces, std::size(kLatinFaces), DEFAULT_CHARSET);
        cjk_ = load_first(kCjkFaces, std::size(kCjkFaces), DEFAULT_CHARSET);
        cjk_alt_ = load_first(kCjkAltFaces, std::size(kCjkAltFaces), DEFAULT_CHARSET);
        korean_ = load_first(kKoreanFaces, std::size(kKoreanFaces), HANGEUL_CHARSET);
        kana_ = load_first(kKanaFaces, std::size(kKanaFaces), SHIFTJIS_CHARSET);
    }

    ~GdiUnicodeRasterizer() noexcept
    {
        if (hdc_) {
            if (old_font_)
                ::SelectObject(hdc_, old_font_);
            auto free_slot = [](GdiFontSlot& s) {
                if (s.font) {
                    ::DeleteObject(s.font);
                    s.font = nullptr;
                }
            };
            free_slot(latin_);
            free_slot(cjk_);
            free_slot(cjk_alt_);
            free_slot(korean_);
            free_slot(kana_);
            ::DeleteDC(hdc_);
            hdc_ = nullptr;
        }
    }

    GdiUnicodeRasterizer(const GdiUnicodeRasterizer&) = delete;
    GdiUnicodeRasterizer& operator=(const GdiUnicodeRasterizer&) = delete;

    bool ready() const noexcept
    {
        return hdc_ != nullptr &&
               (latin_.font != nullptr || cjk_.font != nullptr || korean_.font != nullptr);
    }

    bool fill_metrics(UnicodeFontMetrics& out) noexcept
    {
        const GdiFontSlot* ref = latin_.font ? &latin_ : (cjk_.font ? &cjk_ : &korean_);
        if (!ref || !ref->font)
            return false;
        out.size = unicode_glyph_ref_px;
        out.ascent = std::max<int32_t>(1, static_cast<int32_t>(ref->tm.tmAscent));
        out.descent = std::max<int32_t>(1, static_cast<int32_t>(ref->tm.tmDescent));
        out.line = std::max<int32_t>(out.ascent + out.descent, unicode_glyph_ref_px);
        out.pad = unicode_glyph_pad;
        out.cap = std::max<int32_t>(1, (out.ascent * 3) / 4);
        out.cap_top = std::max<int32_t>(0, out.ascent - out.cap + out.pad);
        return true;
    }

    bool rasterize(uint32_t cp, int32_t ref_px, int32_t pad,
                   RasterizedUnicodeGlyph& out) noexcept
    {
        if (!hdc_ || cp == 0u || cp > 0xFFFFu)
            return false;

        std::array<const GdiFontSlot*, 5> chain{};
        switch (classify_script(cp)) {
        case ScriptFontKind::hangul:
            chain = {&korean_, &cjk_alt_, &cjk_, &latin_, nullptr};
            break;
        case ScriptFontKind::kana:
            chain = {&kana_, &cjk_alt_, &cjk_, &latin_, nullptr};
            break;
        case ScriptFontKind::cjk:
            chain = {&cjk_, &cjk_alt_, &kana_, &korean_, &latin_};
            break;
        case ScriptFontKind::latin_cyrillic:
        default:
            chain = {&latin_, &cjk_alt_, &cjk_, &korean_, nullptr};
            break;
        }

        const GdiFontSlot* chosen = nullptr;
        const wchar_t wc = static_cast<wchar_t>(cp);
        for (const GdiFontSlot* candidate : chain) {
            if (!candidate || !candidate->font)
                continue;
            ::SelectObject(hdc_, candidate->font);
            WORD gi = 0xFFFFu;
            if (::GetGlyphIndicesW(hdc_, &wc, 1, &gi, GGI_MARK_NONEXISTING_GLYPHS) == 1u &&
                gi != 0xFFFFu) {
                chosen = candidate;
                break;
            }
        }
        if (!chosen)
            return false;

        ::SelectObject(hdc_, chosen->font);
        MAT2 mat{};
        mat.eM11.value = 1;
        mat.eM22.value = 1;
        GLYPHMETRICS gm{};
        const DWORD needed =
            ::GetGlyphOutlineW(hdc_, static_cast<UINT>(cp), GGO_GRAY8_BITMAP, &gm, 0u, nullptr, &mat);
        if (needed == GDI_ERROR)
            return false;

        UnicodeFontMetrics ref_metrics{};
        (void)fill_metrics(ref_metrics);
        const int32_t cell_h = ref_metrics.line + 2 * pad;
        const int32_t bw = static_cast<int32_t>(gm.gmBlackBoxX);
        const int32_t bh = static_cast<int32_t>(gm.gmBlackBoxY);
        const int32_t adv = gm.gmCellIncX > 0 ? static_cast<int32_t>(gm.gmCellIncX) : ref_px;
        const int32_t w = std::max<int32_t>(1, bw + 2 * pad);
        const int32_t h = std::max<int32_t>(1, cell_h);

        out = {};
        out.code = cp;
        out.w = w;
        out.h = h;
        out.xoff = static_cast<int32_t>(gm.gmptGlyphOrigin.x) - pad;
        out.advance = adv;
        out.alpha.assign(static_cast<std::size_t>(w) * static_cast<std::size_t>(h), 0u);

        if (needed == 0u || bw <= 0 || bh <= 0)
            return true;

        std::vector<uint8_t> buf(needed, 0u);
        if (::GetGlyphOutlineW(hdc_, static_cast<UINT>(cp), GGO_GRAY8_BITMAP, &gm, needed,
                               buf.data(), &mat) == GDI_ERROR) {
            return false;
        }

        const int32_t pitch = (bw + 3) & ~3;
        const int32_t baseline_y = pad + ref_metrics.ascent;
        const int32_t dst_y0 = baseline_y - static_cast<int32_t>(gm.gmptGlyphOrigin.y);
        for (int32_t row = 0; row < bh; ++row) {
            const int32_t dy = dst_y0 + row;
            if (dy < 0 || dy >= h)
                continue;
            for (int32_t col = 0; col < bw; ++col) {
                const int32_t dx = pad + col;
                if (dx < 0 || dx >= w)
                    continue;
                const uint32_t gray =
                    std::min<uint32_t>(64u, buf[static_cast<std::size_t>(row * pitch + col)]);
                const uint8_t alpha = static_cast<uint8_t>((gray * 255u + 32u) / 64u);
                out.alpha[static_cast<std::size_t>(dy) * static_cast<std::size_t>(w) +
                          static_cast<std::size_t>(dx)] = alpha;
            }
        }
        return true;
    }

private:
    GdiFontSlot load_first(const wchar_t* const* names, std::size_t count, DWORD charset) noexcept
    {
        for (std::size_t i = 0u; i < count; ++i) {
            HFONT f = ::CreateFontW(-unicode_glyph_ref_px, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
                                    charset, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS,
                                    ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_DONTCARE, names[i]);
            if (!f)
                continue;
            HGDIOBJ prev = ::SelectObject(hdc_, f);
            if (!old_font_)
                old_font_ = prev;
            wchar_t actual[64]{};
            const int got = ::GetTextFaceW(hdc_, static_cast<int>(std::size(actual)), actual);
            TEXTMETRICW tm{};
            if (got > 0 && ::GetTextMetricsW(hdc_, &tm) &&
                _wcsicmp(actual, names[i]) == 0) {
                return {f, tm};
            }
            ::SelectObject(hdc_, prev);
            ::DeleteObject(f);
        }
        // Fallback: accept GDI's best substituted font for the first name.
        if (count > 0u) {
            HFONT f = ::CreateFontW(-unicode_glyph_ref_px, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
                                    charset, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS,
                                    ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_DONTCARE, names[0]);
            if (f) {
                HGDIOBJ prev = ::SelectObject(hdc_, f);
                if (!old_font_)
                    old_font_ = prev;
                TEXTMETRICW tm{};
                if (::GetTextMetricsW(hdc_, &tm))
                    return {f, tm};
                ::SelectObject(hdc_, prev);
                ::DeleteObject(f);
            }
        }
        return {};
    }

    HDC hdc_ = nullptr;
    HGDIOBJ old_font_ = nullptr;
    GdiFontSlot latin_{};
    GdiFontSlot cjk_{};
    GdiFontSlot cjk_alt_{};
    GdiFontSlot korean_{};
    GdiFontSlot kana_{};
};

#endif // _WIN32

} // namespace

bool kit_is_base_latin_code(uint32_t code) noexcept
{
    if (code >= 32u && code <= 126u)
        return true;
    for (const uint32_t extra : kit_extra_codes) {
        if (code == extra)
            return true;
    }
    return false;
}

bool collect_extra_unicode_codes(std::string_view text,
                                 std::vector<uint32_t>& sorted_codes,
                                 std::size_t max_codes)
{
    bool added = false;
    std::size_t index = 0u;
    uint32_t cp = 0u;
    while (kit_utf8_next(text, index, cp)) {
        if (cp < 0x20u || (cp >= 0x7Fu && cp <= 0x9Fu) || cp > 0xFFFFu)
            continue;
        if (kit_is_base_latin_code(cp))
            continue;
        const auto it = std::lower_bound(sorted_codes.begin(), sorted_codes.end(), cp);
        if (it != sorted_codes.end() && *it == cp)
            continue;
        if (sorted_codes.size() >= max_codes)
            continue;
        sorted_codes.insert(it, cp);
        added = true;
    }
    return added;
}

bool build_unicode_glyph_atlas(std::span<const uint32_t> codes,
                               KitAtlas& out,
                               std::string& reason,
                               const UnicodeGlyphRasterizer* custom_rasterizer)
{
    out = {};
    reason.clear();
    if (codes.empty()) {
        reason = "no extra Unicode codepoints requested";
        return false;
    }

    // Deduplicate and sort requested codepoints.
    std::vector<uint32_t> unique_codes;
    unique_codes.reserve(codes.size());
    for (const uint32_t cp : codes) {
        if (cp < 0x20u || (cp >= 0x7Fu && cp <= 0x9Fu) || cp > 0xFFFFu)
            continue;
        unique_codes.push_back(cp);
    }
    std::sort(unique_codes.begin(), unique_codes.end());
    unique_codes.erase(std::unique(unique_codes.begin(), unique_codes.end()), unique_codes.end());
    if (unique_codes.empty()) {
        reason = "no printable Unicode codepoints requested";
        return false;
    }

    UnicodeFontMetrics metrics{};
#ifdef _WIN32
    GdiUnicodeRasterizer gdi;
#endif
    if (custom_rasterizer) {
        if (!custom_rasterizer->rasterize) {
            reason = "custom Unicode rasterizer has no rasterize callback";
            return false;
        }
        if (custom_rasterizer->metrics && !custom_rasterizer->metrics(custom_rasterizer->user, metrics)) {
            reason = "custom Unicode rasterizer failed to provide metrics";
            return false;
        }
    } else {
#ifdef _WIN32
        if (!gdi.ready() || !gdi.fill_metrics(metrics)) {
            reason = "Windows system fonts unavailable for Unicode glyph atlas";
            return false;
        }
#else
        reason = "system font rasterizer unavailable on this platform";
        return false;
#endif
    }

    KitAtlas atlas{};
    atlas.width = kit_atlas_width;
    std::vector<uint8_t> px(
        static_cast<std::size_t>(kit_atlas_width) * unicode_glyph_atlas_max_height * 4u, 0u);
    ShelfPacker packer{};

    KitFont font{};
    font.face = "plain";
    font.size = static_cast<uint32_t>(std::max<int32_t>(1, metrics.size));
    font.line = metrics.line;
    font.ascent = metrics.ascent;
    font.descent = metrics.descent;
    font.pad = metrics.pad;
    font.cap_top = metrics.cap_top;
    font.cap = metrics.cap;

    for (const uint32_t cp : unique_codes) {
        RasterizedUnicodeGlyph glyph{};
        bool ok = false;
        if (custom_rasterizer) {
            ok = custom_rasterizer->rasterize(custom_rasterizer->user, cp, metrics.size,
                                              metrics.pad, glyph);
        } else {
#ifdef _WIN32
            ok = gdi.rasterize(cp, metrics.size, metrics.pad, glyph);
#endif
        }
        if (!ok)
            continue;
        if (glyph.w < 1 || glyph.h < 1 ||
            glyph.alpha.size() !=
                static_cast<std::size_t>(glyph.w) * static_cast<std::size_t>(glyph.h) ||
            glyph.xoff < std::numeric_limits<int16_t>::min() ||
            glyph.xoff > std::numeric_limits<int16_t>::max() ||
            glyph.advance < std::numeric_limits<int16_t>::min() ||
            glyph.advance > std::numeric_limits<int16_t>::max()) {
            continue;
        }

        uint32_t gx = 0u;
        uint32_t gy = 0u;
        const auto gw = static_cast<uint32_t>(glyph.w);
        const auto gh = static_cast<uint32_t>(glyph.h);
        if (!packer.place(gw, gh, gx, gy))
            break; // Atlas full: publish everything that fit cleanly.

        for (uint32_t y = 0u; y < gh; ++y) {
            for (uint32_t x = 0u; x < gw; ++x) {
                const uint8_t alpha = glyph.alpha[static_cast<std::size_t>(y) * gw + x];
                const std::size_t dst =
                    (static_cast<std::size_t>(gy + y) * kit_atlas_width + (gx + x)) * 4u;
                px[dst + 0u] = 255u;
                px[dst + 1u] = 255u;
                px[dst + 2u] = 255u;
                px[dst + 3u] = alpha;
            }
        }
        font.glyphs.push_back(KitGlyph{cp, static_cast<uint16_t>(gx), static_cast<uint16_t>(gy),
                                       static_cast<uint16_t>(gw), static_cast<uint16_t>(gh),
                                       static_cast<int16_t>(glyph.xoff),
                                       static_cast<int16_t>(glyph.advance)});
    }

    if (font.glyphs.empty()) {
        reason = "no requested Unicode glyphs could be rasterized";
        return false;
    }

    const uint32_t used = std::max<uint32_t>(1u, packer.y + packer.row);
    uint32_t height = 64u;
    while (height < used && height < unicode_glyph_atlas_max_height)
        height *= 2u;
    px.resize(static_cast<std::size_t>(kit_atlas_width) * height * 4u);
    px.shrink_to_fit();

    atlas.height = height;
    atlas.rgba = std::move(px);
    atlas.fonts.push_back(std::move(font));
    out = std::move(atlas);
    return true;
}

} // namespace vise::core
