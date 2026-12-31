#include "vicehook_raster.hpp"

#include "vicehook_window.hpp"
#include <d2d1.h>
#include <dwrite.h>
#include <dwrite_3.h>
#include <wincodec.h>
#include <wrl/client.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iterator>
#include <limits>
#include <map>
#include <mutex>
#include <utility>

namespace vise::compat {

using Microsoft::WRL::ComPtr;
using Kind = CompatOverlayState::CommandKind;

namespace {

// ViceHook's drawTextFont fonts (Windows system fonts; DirectWrite falls back if one is missing).
struct FontStyle {
    const wchar_t* family;
    DWRITE_FONT_WEIGHT weight;
    DWRITE_FONT_STRETCH stretch;
};
constexpr FontStyle kFonts[] = {
    {L"Segoe UI", DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STRETCH_NORMAL},              // 0 default
    {L"Impact", DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL},                   // 1 heavy display
    {L"Bahnschrift", DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STRETCH_CONDENSED},             // 2 bold condensed
    {L"Bahnschrift", DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STRETCH_SEMI_CONDENSED},   // 3 text condensed
    {L"Bahnschrift", DWRITE_FONT_WEIGHT_LIGHT, DWRITE_FONT_STRETCH_NORMAL},               // 4 light
    {L"Georgia", DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL},                  // 5 serif
};
static_assert(std::size(kFonts) == CompatOverlayState::max_font + 1);

constexpr uint32_t kMaxPictureDim = 16384u;
constexpr UINT kMaxTextureDim = 8192u;

std::wstring widen(const std::string& utf8)
{
    if (utf8.empty())
        return {};
    const int n = MultiByteToWideChar(CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), nullptr, 0);
    if (n <= 0)
        return {};
    std::wstring out(static_cast<std::size_t>(n), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), out.data(), n);
    return out;
}

D2D1_COLOR_F colour(uint32_t rgba)
{
    return D2D1::ColorF(static_cast<float>((rgba >> 24u) & 0xFFu) / 255.0f,
                        static_cast<float>((rgba >> 16u) & 0xFFu) / 255.0f,
                        static_cast<float>((rgba >> 8u) & 0xFFu) / 255.0f,
                        static_cast<float>(rgba & 0xFFu) / 255.0f);
}

using Pixels = CompatOverlayState::Pixels;

void fill_bbox(Pixels& p)
{
    p.x0 = p.w;
    p.y0 = p.h;
    p.x1 = -1;
    p.y1 = -1;
    for (int y = 0; y < p.h; ++y) {
        for (int x = 0; x < p.w; ++x) {
            if (p.px[static_cast<std::size_t>(y) * static_cast<std::size_t>(p.w) + static_cast<std::size_t>(x)] &
                0x00FCFCFCu) {
                p.x0 = std::min(p.x0, x);
                p.x1 = std::max(p.x1, x);
                p.y0 = std::min(p.y0, y);
                p.y1 = std::max(p.y1, y);
            }
        }
    }
}

std::shared_ptr<Pixels> decode(IWICImagingFactory* wic, const std::string& utf8_path)
{
    if (!wic || utf8_path.empty())
        return nullptr;
    const std::wstring path = widen(utf8_path);
    ComPtr<IWICBitmapDecoder> decoder;
    ComPtr<IWICBitmapFrameDecode> frame;
    ComPtr<IWICFormatConverter> converter;
    UINT w = 0;
    UINT h = 0;
    if (FAILED(wic->CreateDecoderFromFilename(path.c_str(), nullptr, GENERIC_READ,
                                              WICDecodeMetadataCacheOnDemand, &decoder)) ||
        FAILED(decoder->GetFrame(0, &frame)) || FAILED(wic->CreateFormatConverter(&converter)) ||
        FAILED(converter->Initialize(frame.Get(), GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone,
                                     nullptr, 0.0, WICBitmapPaletteTypeMedianCut)) ||
        FAILED(converter->GetSize(&w, &h)) || !w || !h || w > kMaxTextureDim || h > kMaxTextureDim) {
        return nullptr;
    }
    auto p = std::make_shared<Pixels>();
    p->w = static_cast<int>(w);
    p->h = static_cast<int>(h);
    try {
        p->px.resize(static_cast<std::size_t>(w) * h);
    } catch (...) {
        return nullptr;
    }
    if (FAILED(converter->CopyPixels(nullptr, w * 4u, w * h * 4u, reinterpret_cast<BYTE*>(p->px.data()))))
        return nullptr;
    fill_bbox(*p);
    return p;
}

// Adds a picture, stretched over (fx, fy, fw, fh) of the W x H premultiplied BGRA target
// with bilinear sampling, its colour multiplied by tint's rgb and by its low byte / 128.
// Light on light: what is under it shows through, brighter.
void add_image(uint8_t* dst_bytes, uint32_t stride, int W, int H, const Pixels& p,
               float fx, float fy, float fw, float fh, uint32_t tint)
{
    const float k = static_cast<float>(tint & 0xFFu) / 128.0f;
    const int mr = static_cast<int>(static_cast<float>((tint >> 24u) & 0xFFu) * k + 0.5f);
    const int mg = static_cast<int>(static_cast<float>((tint >> 16u) & 0xFFu) * k + 0.5f);
    const int mb = static_cast<int>(static_cast<float>((tint >> 8u) & 0xFFu) * k + 0.5f);
    if ((!mr && !mg && !mb) || p.x1 < p.x0)
        return;
    const float X0 = fx * static_cast<float>(W);
    const float Y0 = fy * static_cast<float>(H);
    const float DW = fw * static_cast<float>(W);
    const float DH = fh * static_cast<float>(H);
    // Bound the float-to-integer conversions even for extreme plugin coordinates.
    if (DW < 1.0f || DH < 1.0f || DW > 1.0e8f || DH > 1.0e8f ||
        !(X0 < static_cast<float>(W) && Y0 < static_cast<float>(H) && X0 + DW > 0 && Y0 + DH > 0))
        return;
    const float pw = static_cast<float>(p.w);
    const float ph = static_cast<float>(p.h);
    // The bilinear sampling margin must stay inside the destination rectangle.
    const float left = static_cast<float>(std::max(0, p.x0 - 1));
    const float right_edge = static_cast<float>(std::min(p.w, p.x1 + 2));
    const float top_edge = static_cast<float>(std::max(0, p.y0 - 1));
    const float bottom = static_cast<float>(std::min(p.h, p.y1 + 2));
    const int dx0 = std::max(0, static_cast<int>(std::floor(X0 + left * DW / pw)));
    const int dx1 = std::min(W, static_cast<int>(std::ceil(X0 + right_edge * DW / pw)));
    const int dy0 = std::max(0, static_cast<int>(std::floor(Y0 + top_edge * DH / ph)));
    const int dy1 = std::min(H, static_cast<int>(std::ceil(Y0 + bottom * DH / ph)));
    if (dx0 >= dx1 || dy0 >= dy1)
        return;
    std::vector<int> ci(static_cast<std::size_t>(dx1 - dx0));
    std::vector<int> cf(static_cast<std::size_t>(dx1 - dx0));
    for (int x = dx0; x < dx1; ++x) {
        const float u = (static_cast<float>(x) + 0.5f - X0) / DW * pw - 0.5f;
        int i = static_cast<int>(std::floor(u));
        int f = static_cast<int>((u - static_cast<float>(i)) * 256.0f);
        if (i < 0) {
            i = 0;
            f = 0;
        }
        if (i > p.w - 2) {
            i = std::max(0, p.w - 2);
            f = 256;
        }
        ci[static_cast<std::size_t>(x - dx0)] = i;
        cf[static_cast<std::size_t>(x - dx0)] = f;
    }
    const int scale[3] = {mb, mg, mr};
    auto rows = [&](int ya, int yb) {
        for (int y = ya; y < yb; ++y) {
            const float v = (static_cast<float>(y) + 0.5f - Y0) / DH * ph - 0.5f;
            int j = static_cast<int>(std::floor(v));
            int g = static_cast<int>((v - static_cast<float>(j)) * 256.0f);
            if (j < 0) {
                j = 0;
                g = 0;
            }
            if (j > p.h - 2) {
                j = std::max(0, p.h - 2);
                g = 256;
            }
            const uint32_t* r0 = &p.px[static_cast<std::size_t>(j) * static_cast<std::size_t>(p.w)];
            const uint32_t* r1 = p.h == 1 ? r0 : r0 + p.w;
            auto* d = reinterpret_cast<uint32_t*>(dst_bytes + static_cast<std::size_t>(y) * stride);
            for (int x = dx0; x < dx1; ++x) {
                const int i = ci[static_cast<std::size_t>(x - dx0)];
                const int f = cf[static_cast<std::size_t>(x - dx0)];
                const uint32_t a = r0[i];
                const int right = p.w == 1 ? i : i + 1;
                const uint32_t b = r0[right];
                const uint32_t c = r1[i];
                const uint32_t e = r1[right];
                if (!((a | b | c | e) & 0x00FFFFFFu))
                    continue;
                const uint32_t o = d[x];
                int out[3];
                int top = 0;
                for (int ch = 0; ch < 3; ++ch) {
                    const int s = ch * 8;
                    const int t0 = static_cast<int>((a >> s) & 255u) * (256 - f) + static_cast<int>((b >> s) & 255u) * f;
                    const int t1 = static_cast<int>((c >> s) & 255u) * (256 - f) + static_cast<int>((e >> s) & 255u) * f;
                    const int val = ((t0 * (256 - g) + t1 * g) >> 16) * scale[ch] / 255;
                    out[ch] = std::min(255, static_cast<int>((o >> s) & 255u) + val);
                    top = std::max(top, out[ch]);
                }
                const int al = std::max(static_cast<int>(o >> 24u), top);
                d[x] = static_cast<uint32_t>(out[0]) | static_cast<uint32_t>(out[1]) << 8u |
                       static_cast<uint32_t>(out[2]) << 16u | static_cast<uint32_t>(al) << 24u;
            }
        }
    };
    const int n = std::clamp(static_cast<int>(std::thread::hardware_concurrency()) - 1, 1, 8);
    const int span = dy1 - dy0;
    if (n == 1 || span < 64) {
        rows(dy0, dy1);
        return;
    }
    std::vector<std::thread> pool;
    try {
        for (int t = 1; t < n; ++t)
            pool.emplace_back(rows, dy0 + span * t / n, dy0 + span * (t + 1) / n);
    } catch (...) {
        for (auto& th : pool)
            th.join();
        rows(dy0, dy0 + span / n);
        rows(dy0 + span * (static_cast<int>(pool.size()) + 1) / n, dy1);
        return;
    }
    rows(dy0, dy0 + span / n);
    for (auto& th : pool)
        th.join();
}

constexpr uint64_t kGifFrameBudget = 64ull * 1024ull * 1024ull;
constexpr uint64_t kGifFileReadCap = 64ull * 1024ull * 1024ull;
constexpr int kMaxCustomFonts = 64;
constexpr std::size_t kMaxTextStyles = 256u;

struct TextStyleRegistry {
    std::mutex mu;
    std::vector<ViceHookTextStyle> styles;
};

TextStyleRegistry& text_style_registry()
{
    static TextStyleRegistry registry;
    return registry;
}

float normalize_zero(float v) noexcept
{
    return v == 0.0f ? 0.0f : v;
}

// Fast separable 3-pass box blur on premultiplied BGRA8 (approximates Gaussian).
void blur_pbgra_3pass(std::vector<uint32_t>& px, int w, int h, int radius)
{
    if (radius <= 0 || w <= 0 || h <= 0 || px.size() < static_cast<std::size_t>(w) * static_cast<std::size_t>(h))
        return;
    std::vector<uint32_t> tmp(px.size(), 0u);
    const int diam = 2 * radius + 1;
    const uint32_t half = static_cast<uint32_t>(diam / 2);
    for (int pass = 0; pass < 3; ++pass) {
        // Horizontal pass: px -> tmp
        for (int y = 0; y < h; ++y) {
            const uint32_t* src = px.data() + static_cast<std::size_t>(y) * static_cast<std::size_t>(w);
            uint32_t* dst = tmp.data() + static_cast<std::size_t>(y) * static_cast<std::size_t>(w);
            uint32_t s0 = 0u, s1 = 0u, s2 = 0u, s3 = 0u;
            for (int k = -radius; k <= radius; ++k) {
                if (k >= 0 && k < w) {
                    const uint32_t c = src[k];
                    s0 += c & 0xFFu;
                    s1 += (c >> 8u) & 0xFFu;
                    s2 += (c >> 16u) & 0xFFu;
                    s3 += (c >> 24u) & 0xFFu;
                }
            }
            for (int x = 0; x < w; ++x) {
                dst[x] = ((s0 + half) / static_cast<uint32_t>(diam)) |
                         (((s1 + half) / static_cast<uint32_t>(diam)) << 8u) |
                         (((s2 + half) / static_cast<uint32_t>(diam)) << 16u) |
                         (((s3 + half) / static_cast<uint32_t>(diam)) << 24u);
                const int out_x = x - radius;
                if (out_x >= 0 && out_x < w) {
                    const uint32_t c = src[out_x];
                    s0 -= c & 0xFFu;
                    s1 -= (c >> 8u) & 0xFFu;
                    s2 -= (c >> 16u) & 0xFFu;
                    s3 -= (c >> 24u) & 0xFFu;
                }
                const int in_x = x + radius + 1;
                if (in_x >= 0 && in_x < w) {
                    const uint32_t c = src[in_x];
                    s0 += c & 0xFFu;
                    s1 += (c >> 8u) & 0xFFu;
                    s2 += (c >> 16u) & 0xFFu;
                    s3 += (c >> 24u) & 0xFFu;
                }
            }
        }
        // Vertical pass: tmp -> px
        for (int x = 0; x < w; ++x) {
            uint32_t s0 = 0u, s1 = 0u, s2 = 0u, s3 = 0u;
            for (int k = -radius; k <= radius; ++k) {
                if (k >= 0 && k < h) {
                    const uint32_t c = tmp[static_cast<std::size_t>(k) * static_cast<std::size_t>(w) +
                                           static_cast<std::size_t>(x)];
                    s0 += c & 0xFFu;
                    s1 += (c >> 8u) & 0xFFu;
                    s2 += (c >> 16u) & 0xFFu;
                    s3 += (c >> 24u) & 0xFFu;
                }
            }
            for (int y = 0; y < h; ++y) {
                px[static_cast<std::size_t>(y) * static_cast<std::size_t>(w) + static_cast<std::size_t>(x)] =
                    ((s0 + half) / static_cast<uint32_t>(diam)) |
                    (((s1 + half) / static_cast<uint32_t>(diam)) << 8u) |
                    (((s2 + half) / static_cast<uint32_t>(diam)) << 16u) |
                    (((s3 + half) / static_cast<uint32_t>(diam)) << 24u);
                const int out_y = y - radius;
                if (out_y >= 0 && out_y < h) {
                    const uint32_t c = tmp[static_cast<std::size_t>(out_y) * static_cast<std::size_t>(w) +
                                           static_cast<std::size_t>(x)];
                    s0 -= c & 0xFFu;
                    s1 -= (c >> 8u) & 0xFFu;
                    s2 -= (c >> 16u) & 0xFFu;
                    s3 -= (c >> 24u) & 0xFFu;
                }
                const int in_y = y + radius + 1;
                if (in_y >= 0 && in_y < h) {
                    const uint32_t c = tmp[static_cast<std::size_t>(in_y) * static_cast<std::size_t>(w) +
                                           static_cast<std::size_t>(x)];
                    s0 += c & 0xFFu;
                    s1 += (c >> 8u) & 0xFFu;
                    s2 += (c >> 16u) & 0xFFu;
                    s3 += (c >> 24u) & 0xFFu;
                }
            }
        }
    }
}

class GlyphOutlineCollector final : public IDWriteTextRenderer {
public:
    explicit GlyphOutlineCollector(ID2D1Factory* factory) noexcept : d2d_(factory) {}

    STDMETHOD(QueryInterface)(REFIID riid, void** ppv) noexcept override
    {
        if (!ppv)
            return E_POINTER;
        if (riid == __uuidof(IUnknown) || riid == __uuidof(IDWritePixelSnapping) ||
            riid == __uuidof(IDWriteTextRenderer)) {
            *ppv = static_cast<IDWriteTextRenderer*>(this);
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHOD_(ULONG, AddRef)() noexcept override { return 1u; }
    STDMETHOD_(ULONG, Release)() noexcept override { return 1u; }

    STDMETHOD(IsPixelSnappingDisabled)(void*, BOOL* is_disabled) noexcept override
    {
        if (!is_disabled)
            return E_POINTER;
        *is_disabled = TRUE;
        return S_OK;
    }
    STDMETHOD(GetCurrentTransform)(void*, DWRITE_MATRIX* transform) noexcept override
    {
        if (!transform)
            return E_POINTER;
        *transform = {1.0f, 0.0f, 0.0f, 1.0f, 0.0f, 0.0f};
        return S_OK;
    }
    STDMETHOD(GetPixelsPerDip)(void*, FLOAT* pixels_per_dip) noexcept override
    {
        if (!pixels_per_dip)
            return E_POINTER;
        *pixels_per_dip = 1.0f;
        return S_OK;
    }

    STDMETHOD(DrawGlyphRun)(void*,
                            FLOAT baseline_x,
                            FLOAT baseline_y,
                            DWRITE_MEASURING_MODE,
                            DWRITE_GLYPH_RUN const* glyph_run,
                            DWRITE_GLYPH_RUN_DESCRIPTION const*,
                            IUnknown*) noexcept override
    {
        if (!d2d_ || !glyph_run || !glyph_run->fontFace || glyph_run->glyphCount == 0u)
            return S_OK;
        ComPtr<ID2D1PathGeometry> path;
        ComPtr<ID2D1GeometrySink> sink;
        if (FAILED(d2d_->CreatePathGeometry(&path)) || FAILED(path->Open(&sink)))
            return S_OK;
        const HRESULT hr = glyph_run->fontFace->GetGlyphRunOutline(
            glyph_run->fontEmSize,
            glyph_run->glyphIndices,
            glyph_run->glyphAdvances,
            glyph_run->glyphOffsets,
            glyph_run->glyphCount,
            glyph_run->isSideways,
            (glyph_run->bidiLevel & 1u) != 0u,
            sink.Get());
        if (FAILED(sink->Close()) || FAILED(hr))
            return S_OK;
        ComPtr<ID2D1TransformedGeometry> moved;
        if (SUCCEEDED(d2d_->CreateTransformedGeometry(
                path.Get(), D2D1::Matrix3x2F::Translation(baseline_x, baseline_y), &moved)) &&
            moved) {
            try {
                geometries_.push_back(moved);
            } catch (...) {
                return E_OUTOFMEMORY;
            }
        }
        return S_OK;
    }

    STDMETHOD(DrawUnderline)(void*, FLOAT, FLOAT, DWRITE_UNDERLINE const*, IUnknown*) noexcept override
    {
        return S_OK;
    }
    STDMETHOD(DrawStrikethrough)(void*, FLOAT, FLOAT, DWRITE_STRIKETHROUGH const*, IUnknown*) noexcept override
    {
        return S_OK;
    }
    STDMETHOD(DrawInlineObject)(void*, FLOAT, FLOAT, IDWriteInlineObject*, BOOL, BOOL, IUnknown*) noexcept override
    {
        return S_OK;
    }

    ComPtr<ID2D1GeometryGroup> build_group() const noexcept
    {
        if (!d2d_ || geometries_.empty())
            return nullptr;
        std::vector<ID2D1Geometry*> raw;
        try {
            raw.reserve(geometries_.size());
            for (const auto& g : geometries_)
                raw.push_back(g.Get());
        } catch (...) {
            return nullptr;
        }
        ComPtr<ID2D1GeometryGroup> group;
        if (FAILED(d2d_->CreateGeometryGroup(D2D1_FILL_MODE_WINDING, raw.data(),
                                             static_cast<UINT32>(raw.size()), &group))) {
            return nullptr;
        }
        return group;
    }

private:
    ID2D1Factory* d2d_ = nullptr;
    std::vector<ComPtr<ID2D1Geometry>> geometries_;
};

struct ComInit {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    ComInit() = default;
    ~ComInit()
    {
        if (hr == S_OK || hr == S_FALSE)
            CoUninitialize();
    }
    ComInit(const ComInit&) = delete;
    ComInit& operator=(const ComInit&) = delete;
};

ComPtr<IDWriteFactory> shared_dwrite()
{
    static ComPtr<IDWriteFactory> factory;
    static std::once_flag once;
    std::call_once(once, [] {
        ComPtr<IDWriteFactory> created;
        if (SUCCEEDED(DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, __uuidof(IDWriteFactory),
                                          reinterpret_cast<IUnknown**>(created.GetAddressOf())))) {
            factory = created;
        }
    });
    return factory;
}

struct CustomFont {
    int id = 0;
    std::wstring key;
    std::wstring family;
    ComPtr<IDWriteFontCollection> collection;
    DWRITE_FONT_WEIGHT weight = DWRITE_FONT_WEIGHT_NORMAL;
    DWRITE_FONT_STYLE style = DWRITE_FONT_STYLE_NORMAL;
    DWRITE_FONT_STRETCH stretch = DWRITE_FONT_STRETCH_NORMAL;
};

struct FontRegistry {
    std::mutex mu;
    std::vector<CustomFont> fonts;
    int next_id = 64;
};

FontRegistry& font_registry()
{
    static FontRegistry registry;
    return registry;
}

struct ResolvedFont {
    std::wstring family;
    ComPtr<IDWriteFontCollection> collection;
    DWRITE_FONT_WEIGHT weight = DWRITE_FONT_WEIGHT_NORMAL;
    DWRITE_FONT_STYLE style = DWRITE_FONT_STYLE_NORMAL;
    DWRITE_FONT_STRETCH stretch = DWRITE_FONT_STRETCH_NORMAL;
    int cache_id = 0;
};

std::wstring family_name(IDWriteFontFace3* face)
{
    ComPtr<IDWriteLocalizedStrings> names;
    if (!face || FAILED(face->GetFamilyNames(&names)) || !names)
        return {};
    UINT32 index = 0;
    BOOL exists = FALSE;
    if (FAILED(names->FindLocaleName(L"en-us", &index, &exists)) || exists == FALSE)
        index = 0;
    UINT32 length = 0;
    if (FAILED(names->GetStringLength(index, &length)) || length == 0 || length > 512u)
        return {};
    std::wstring out(length, L'\0');
    if (FAILED(names->GetString(index, out.data(), length + 1u)))
        return {};
    return out;
}

bool style_matches(DWRITE_FONT_STYLE style, bool italic)
{
    if (italic)
        return style == DWRITE_FONT_STYLE_ITALIC || style == DWRITE_FONT_STYLE_OBLIQUE;
    return style == DWRITE_FONT_STYLE_NORMAL;
}

bool load_file_font(IDWriteFactory* dw, const wchar_t* file_path, int weight, bool italic, CustomFont& out)
{
    ComPtr<IDWriteFactory3> dw3;
    if (!dw ||
        FAILED(dw->QueryInterface(__uuidof(IDWriteFactory3), reinterpret_cast<void**>(dw3.ReleaseAndGetAddressOf()))) ||
        !dw3 || !file_path) {
        return false;
    }
    ComPtr<IDWriteFontFile> file;
    BOOL supported = FALSE;
    DWRITE_FONT_FILE_TYPE file_type = DWRITE_FONT_FILE_TYPE_UNKNOWN;
    DWRITE_FONT_FACE_TYPE face_type = DWRITE_FONT_FACE_TYPE_UNKNOWN;
    UINT32 face_count = 0;
    if (FAILED(dw3->CreateFontFileReference(file_path, nullptr, &file)) || !file ||
        FAILED(file->Analyze(&supported, &file_type, &face_type, &face_count)) || supported == FALSE ||
        face_count == 0 || face_count > 32u) {
        return false;
    }
    ComPtr<IDWriteFontSetBuilder> builder;
    if (FAILED(dw3->CreateFontSetBuilder(&builder)) || !builder)
        return false;

    struct FaceRec {
        DWRITE_FONT_WEIGHT weight;
        DWRITE_FONT_STYLE style;
        DWRITE_FONT_STRETCH stretch;
        std::wstring family;
    };
    std::vector<FaceRec> faces;
    for (UINT32 index = 0; index < face_count; ++index) {
        ComPtr<IDWriteFontFaceReference> ref;
        ComPtr<IDWriteFontFace3> face;
        if (FAILED(dw3->CreateFontFaceReference(file.Get(), index, DWRITE_FONT_SIMULATIONS_NONE, &ref)) || !ref ||
            FAILED(ref->CreateFontFace(&face)) || !face) {
            continue;
        }
        FaceRec rec;
        rec.weight = face->GetWeight();
        rec.style = face->GetStyle();
        rec.stretch = face->GetStretch();
        rec.family = family_name(face.Get());
        if (rec.family.empty() || FAILED(builder->AddFontFaceReference(ref.Get())))
            continue;
        faces.push_back(std::move(rec));
    }
    if (faces.empty())
        return false;
    const FaceRec* best = nullptr;
    int best_dist = 0;
    bool best_style = false;
    for (const FaceRec& face : faces) {
        const bool ok = style_matches(face.style, italic);
        const int dist = weight == 0 ? 0 : std::abs(static_cast<int>(face.weight) - weight);
        if (!best || (ok && !best_style) || (ok == best_style && weight != 0 && dist < best_dist)) {
            best = &face;
            best_dist = dist;
            best_style = ok;
        }
    }
    if (!best)
        return false;
    ComPtr<IDWriteFontSet> set;
    ComPtr<IDWriteFontCollection1> collection;
    if (FAILED(builder->CreateFontSet(&set)) || !set ||
        FAILED(dw3->CreateFontCollectionFromFontSet(set.Get(), &collection)) || !collection) {
        return false;
    }
    out.family = best->family;
    out.collection = collection;
    out.weight = weight == 0 ? best->weight : static_cast<DWRITE_FONT_WEIGHT>(weight);
    out.style = italic ? DWRITE_FONT_STYLE_ITALIC : DWRITE_FONT_STYLE_NORMAL;
    out.stretch = best->stretch;
    return true;
}

bool load_family_font(IDWriteFactory* dw, const std::wstring& family, int weight, bool italic, CustomFont& out)
{
    if (!dw || family.empty())
        return false;
    const int use_weight = weight == 0 ? 400 : weight;
    ComPtr<IDWriteFontCollection> system;
    UINT32 index = 0;
    BOOL exists = FALSE;
    if (FAILED(dw->GetSystemFontCollection(&system, FALSE)) || !system ||
        FAILED(system->FindFamilyName(family.c_str(), &index, &exists)) || exists == FALSE) {
        return false;
    }
    out.family = family;
    out.collection.Reset();
    out.weight = static_cast<DWRITE_FONT_WEIGHT>(use_weight);
    out.style = italic ? DWRITE_FONT_STYLE_ITALIC : DWRITE_FONT_STYLE_NORMAL;
    out.stretch = DWRITE_FONT_STRETCH_NORMAL;
    return true;
}

ResolvedFont resolve_font(int font)
{
    ResolvedFont out;
    if (font >= 64) {
        auto& reg = font_registry();
        std::lock_guard lock(reg.mu);
        for (const CustomFont& custom : reg.fonts) {
            if (custom.id != font || custom.family.empty())
                continue;
            out.family = custom.family;
            out.collection = custom.collection;
            out.weight = custom.weight;
            out.style = custom.style;
            out.stretch = custom.stretch;
            out.cache_id = font;
            return out;
        }
    }
    const int idx = font >= 0 && font <= CompatOverlayState::max_font ? font : 0;
    out.family = kFonts[static_cast<std::size_t>(idx)].family;
    out.weight = kFonts[static_cast<std::size_t>(idx)].weight;
    out.style = DWRITE_FONT_STYLE_NORMAL;
    out.stretch = kFonts[static_cast<std::size_t>(idx)].stretch;
    out.cache_id = idx;
    return out;
}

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

struct GifAnim {
    int width = 0;
    int height = 0;
    int frames = 1;
    int duration_ms = 0;
    int plays = 1;
    bool animated = false;
    std::vector<std::shared_ptr<Pixels>> canvases;
    std::vector<int> delays;
};

struct GifCache {
    std::mutex mu;
    std::map<std::string, std::shared_ptr<const GifAnim>> map;
};

GifCache& gif_cache()
{
    static GifCache cache;
    return cache;
}

struct GifHit {
    std::shared_ptr<const GifAnim> anim;
    bool found = false;
};

GifHit gif_find(const std::string& path)
{
    GifHit hit;
    if (path.empty())
        return hit;
    auto& cache = gif_cache();
    std::lock_guard lock(cache.mu);
    const auto it = cache.map.find(path);
    if (it == cache.map.end())
        return hit;
    hit.found = true;
    hit.anim = it->second;
    return hit;
}

void gif_erase(const std::string& path)
{
    if (path.empty())
        return;
    auto& cache = gif_cache();
    std::lock_guard lock(cache.mu);
    cache.map.erase(path);
}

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

bool wic_frame_bgra(IWICImagingFactory* wic, IWICBitmapDecoder* decoder, UINT index, std::vector<uint32_t>& px,
                    UINT& w, UINT& h)
{
    px.clear();
    w = 0;
    h = 0;
    ComPtr<IWICBitmapFrameDecode> frame;
    ComPtr<IWICFormatConverter> converter;
    if (!wic || !decoder || FAILED(decoder->GetFrame(index, &frame)) || FAILED(wic->CreateFormatConverter(&converter)) ||
        FAILED(converter->Initialize(frame.Get(), GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, nullptr, 0.0,
                                     WICBitmapPaletteTypeMedianCut)) ||
        FAILED(converter->GetSize(&w, &h)) || w == 0 || h == 0 || w > kMaxTextureDim || h > kMaxTextureDim) {
        return false;
    }
    const uint64_t bytes = static_cast<uint64_t>(w) * static_cast<uint64_t>(h) * 4ull;
    if (bytes == 0 || bytes > kGifFrameBudget)
        return false;
    try {
        px.resize(static_cast<std::size_t>(w) * static_cast<std::size_t>(h));
    } catch (...) {
        return false;
    }
    const UINT stride = w * 4u;
    const UINT size = stride * h;
    return SUCCEEDED(converter->CopyPixels(nullptr, stride, size, reinterpret_cast<BYTE*>(px.data())));
}

bool wic_still_size(IWICImagingFactory* wic, const std::wstring& path, int& w, int& h)
{
    w = 0;
    h = 0;
    ComPtr<IWICBitmapDecoder> decoder;
    ComPtr<IWICBitmapFrameDecode> frame;
    UINT uw = 0;
    UINT uh = 0;
    if (!wic ||
        FAILED(wic->CreateDecoderFromFilename(path.c_str(), nullptr, GENERIC_READ, WICDecodeMetadataCacheOnDemand,
                                              &decoder)) ||
        FAILED(decoder->GetFrame(0, &frame)) || FAILED(frame->GetSize(&uw, &uh)) || uw == 0 || uh == 0 || uw > 65535u ||
        uh > 65535u) {
        return false;
    }
    w = static_cast<int>(uw);
    h = static_cast<int>(uh);
    return true;
}

void clear_rect(std::vector<uint32_t>& canvas, int sw, int sh, int x, int y, int w, int h)
{
    if (w <= 0 || h <= 0 || sw <= 0 || sh <= 0)
        return;
    const int x0 = std::max(0, x);
    const int y0 = std::max(0, y);
    const int x1 = std::min(sw, x + w);
    const int y1 = std::min(sh, y + h);
    for (int row = y0; row < y1; ++row) {
        uint32_t* dst = canvas.data() + static_cast<std::size_t>(row) * static_cast<std::size_t>(sw);
        for (int col = x0; col < x1; ++col)
            dst[col] = 0u;
    }
}

void blit_opaque(std::vector<uint32_t>& canvas, int sw, int sh, int dx, int dy, const std::vector<uint32_t>& src,
                 int fw, int fh)
{
    if (fw <= 0 || fh <= 0 || sw <= 0 || sh <= 0)
        return;
    const std::size_t need = static_cast<std::size_t>(fw) * static_cast<std::size_t>(fh);
    if (src.size() < need)
        return;
    for (int row = 0; row < fh; ++row) {
        const int cy = dy + row;
        if (cy < 0 || cy >= sh)
            continue;
        const uint32_t* srow = src.data() + static_cast<std::size_t>(row) * static_cast<std::size_t>(fw);
        uint32_t* drow = canvas.data() + static_cast<std::size_t>(cy) * static_cast<std::size_t>(sw);
        for (int col = 0; col < fw; ++col) {
            const int cx = dx + col;
            if (cx < 0 || cx >= sw)
                continue;
            const uint32_t pixel = srow[col];
            if ((pixel >> 24u) == 0u)
                continue;
            drow[cx] = pixel;
        }
    }
}

std::shared_ptr<GifAnim> make_still(int w, int h)
{
    if (w <= 0 || h <= 0 || w > 65535 || h > 65535)
        return nullptr;
    auto anim = std::make_shared<GifAnim>();
    anim->width = w;
    anim->height = h;
    anim->frames = 1;
    anim->duration_ms = 0;
    anim->plays = 1;
    anim->animated = false;
    return anim;
}

std::shared_ptr<GifAnim> compose_gif(IWICImagingFactory* wic, const std::wstring& path, const GifParsed& parsed)
{
    if (!wic || !parsed.can_animate)
        return nullptr;
    ComPtr<IWICBitmapDecoder> decoder;
    UINT wic_count = 0;
    if (FAILED(wic->CreateDecoderFromFilename(path.c_str(), nullptr, GENERIC_READ, WICDecodeMetadataCacheOnDemand,
                                              &decoder)) ||
        !decoder || FAILED(decoder->GetFrameCount(&wic_count)) || wic_count < 2u) {
        return nullptr;
    }
    const int count = std::min(static_cast<int>(parsed.frames.size()), static_cast<int>(wic_count));
    if (count < 2)
        return nullptr;
    const uint64_t canvas_bytes =
        static_cast<uint64_t>(parsed.width) * static_cast<uint64_t>(parsed.height) * 4ull;
    std::vector<uint32_t> canvas(static_cast<std::size_t>(parsed.width) * static_cast<std::size_t>(parsed.height), 0u);
    std::vector<uint32_t> backup;
    auto anim = std::make_shared<GifAnim>();
    uint64_t used = 0;
    int prev_disposal = 0;
    int prev_x = 0;
    int prev_y = 0;
    int prev_w = 0;
    int prev_h = 0;
    for (int i = 0; i < count; ++i) {
        if (used + canvas_bytes > kGifFrameBudget)
            break;
        if (prev_disposal == 2)
            clear_rect(canvas, parsed.width, parsed.height, prev_x, prev_y, prev_w, prev_h);
        else if (prev_disposal == 3 && !backup.empty())
            canvas = backup;
        const GifSrc& src = parsed.frames[static_cast<std::size_t>(i)];
        if (src.disposal == 3)
            backup = canvas;
        std::vector<uint32_t> frame_px;
        UINT fw = 0;
        UINT fh = 0;
        if (!wic_frame_bgra(wic, decoder.Get(), static_cast<UINT>(i), frame_px, fw, fh))
            break;
        blit_opaque(canvas, parsed.width, parsed.height, src.x, src.y, frame_px, static_cast<int>(fw),
                    static_cast<int>(fh));
        auto pic = std::make_shared<Pixels>();
        pic->w = parsed.width;
        pic->h = parsed.height;
        pic->px = canvas;
        fill_bbox(*pic);
        anim->canvases.push_back(std::move(pic));
        anim->delays.push_back(src.delay_ms);
        used += canvas_bytes;
        prev_disposal = src.disposal;
        prev_x = src.x;
        prev_y = src.y;
        prev_w = src.w;
        prev_h = src.h;
    }
    if (anim->canvases.size() < 2)
        return nullptr;
    anim->width = parsed.width;
    anim->height = parsed.height;
    anim->frames = static_cast<int>(anim->canvases.size());
    int duration = 0;
    for (int delay : anim->delays) {
        if (delay < 0)
            delay = 0;
        if (duration > std::numeric_limits<int>::max() - delay) {
            duration = std::numeric_limits<int>::max();
            break;
        }
        duration += delay;
    }
    anim->duration_ms = duration;
    anim->animated = duration > 0;
    anim->plays = parsed.plays;
    if (!anim->animated || anim->frames < 2)
        return nullptr;
    return anim;
}

bool read_capped(const std::wstring& path, std::vector<uint8_t>& file, bool& too_big)
{
    file.clear();
    too_big = false;
    std::ifstream in(path.c_str(), std::ios::binary);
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

std::shared_ptr<const GifAnim> decode_image_info(const std::string& utf8)
{
    const std::wstring path = widen(utf8);
    if (path.empty())
        return nullptr;
    std::vector<uint8_t> file;
    bool too_big = false;
    (void)read_capped(path, file, too_big);
    const bool is_gif = !too_big && file.size() >= 6 &&
                        (std::memcmp(file.data(), "GIF87a", 6) == 0 || std::memcmp(file.data(), "GIF89a", 6) == 0);
    GifParsed parsed;
    if (is_gif)
        parsed = parse_gif(file);

    ComInit com;
    ComPtr<IWICImagingFactory> wic;
    if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&wic))) || !wic) {
        if (parsed.ok)
            return make_still(parsed.width, parsed.height);
        return nullptr;
    }
    if (parsed.can_animate) {
        if (std::shared_ptr<GifAnim> anim = compose_gif(wic.Get(), path, parsed))
            return anim;
    }
    int w = 0;
    int h = 0;
    if (parsed.ok) {
        w = parsed.width;
        h = parsed.height;
    } else if (!wic_still_size(wic.Get(), path, w, h)) {
        return nullptr;
    }
    return make_still(w, h);
}

std::shared_ptr<const GifAnim> gif_load(const std::string& path)
{
    if (path.empty())
        return nullptr;
    {
        const GifHit hit = gif_find(path);
        if (hit.found)
            return hit.anim;
    }
    std::shared_ptr<const GifAnim> built;
    try {
        built = decode_image_info(path);
    } catch (...) {
        built.reset();
    }
    auto& cache = gif_cache();
    std::lock_guard lock(cache.mu);
    const auto [it, inserted] = cache.map.emplace(path, built);
    if (!inserted)
        return it->second;
    return built;
}

int gif_index_at(const GifAnim& anim, std::chrono::steady_clock::time_point started,
                 std::chrono::steady_clock::time_point now, int& wait_ms)
{
    wait_ms = -1;
    const int count = static_cast<int>(anim.canvases.size());
    if (count <= 1 || anim.duration_ms <= 0)
        return 0;
    const auto elapsed_count = std::chrono::duration_cast<std::chrono::milliseconds>(now - started).count();
    const int64_t elapsed = elapsed_count > 0 ? elapsed_count : 0;
    if (anim.plays >= 0) {
        const int64_t total = static_cast<int64_t>(anim.duration_ms) * static_cast<int64_t>(anim.plays);
        if (elapsed >= total)
            return count - 1;
    }
    const int into = static_cast<int>(elapsed % static_cast<int64_t>(anim.duration_ms));
    int acc = 0;
    for (int i = 0; i < count; ++i) {
        int delay = 100;
        if (i < static_cast<int>(anim.delays.size()))
            delay = anim.delays[static_cast<std::size_t>(i)];
        if (delay < 1)
            delay = 1;
        if (into < acc + delay) {
            const int remain = acc + delay - into;
            wait_ms = std::min(60000, std::max(1, remain));
            return i;
        }
        acc += delay;
    }
    return count - 1;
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
    ViceHookTextStyle norm = style;
    norm.text_size = normalize_zero(norm.text_size);
    norm.outline = normalize_zero(norm.outline);
    norm.shadow_x = normalize_zero(norm.shadow_x);
    norm.shadow_y = normalize_zero(norm.shadow_y);
    norm.shadow_blur = normalize_zero(norm.shadow_blur);
    norm.tracking = normalize_zero(norm.tracking);
    norm.line_spacing = normalize_zero(norm.line_spacing);
    try {
        auto& reg = text_style_registry();
        std::lock_guard lock(reg.mu);
        for (std::size_t i = 0; i < reg.styles.size(); ++i) {
            if (reg.styles[i] == norm)
                return static_cast<int>(i);
        }
        if (reg.styles.size() >= kMaxTextStyles)
            return -1;
        reg.styles.push_back(norm);
        return static_cast<int>(reg.styles.size() - 1u);
    } catch (...) {
        return -1;
    }
}

bool vicehook_get_text_style(int id, ViceHookTextStyle& out) noexcept
{
    if (id < 0)
        return false;
    auto& reg = text_style_registry();
    std::lock_guard lock(reg.mu);
    const auto idx = static_cast<std::size_t>(id);
    if (idx >= reg.styles.size())
        return false;
    out = reg.styles[idx];
    return true;
}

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
            CharLowerBuffW(path.data(), static_cast<DWORD>(path.size()));
            key = L"f:";
            key += path;
        } else if (family_utf8 != nullptr && family_utf8[0] != '\0') {
            family = widen(std::string(family_utf8));
            if (family.empty() || family.size() > 512u)
                return -1;
            if (stored_weight == 0)
                stored_weight = 400;
            std::wstring folded = family;
            CharLowerBuffW(folded.data(), static_cast<DWORD>(folded.size()));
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
        ComPtr<IDWriteFactory> dw = shared_dwrite();
        CustomFont created;
        const bool loaded = from_file ? load_file_font(dw.Get(), file_path, weight, italic, created)
                                      : load_family_font(dw.Get(), family, stored_weight, italic, created);
        if (!loaded || created.family.empty())
            return -1;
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
        const std::shared_ptr<const GifAnim> anim = gif_load(utf8_path);
        if (!anim || anim->width <= 0 || anim->height <= 0 || anim->frames <= 0)
            return false;
        width = anim->width;
        height = anim->height;
        frames = anim->frames;
        duration_ms = anim->animated ? anim->duration_ms : 0;
        return true;
    } catch (...) {
        return false;
    }
}

struct ViceHookRaster::Impl {
    struct Texture {
        std::shared_ptr<Pixels> cpu;
        ComPtr<ID2D1Bitmap> bitmap;
        int bitmap_frame = -2;
        bool failed = false;
        bool additive = false; // drawn by drawImageAdd: keep the pixels
    };

    struct GifPlay {
        bool started = false;
        std::chrono::steady_clock::time_point started_at{};
        int shown = 0;
    };

    struct SdfKey {
        std::string path;
        uint32_t sx = 0u, sy = 0u, sw = 0u, sh = 0u;
        uint32_t dw = 0u, dh = 0u;
        uint32_t rgba = 0u;
        uint32_t spread = 0u;
        auto operator<=>(const SdfKey&) const = default;
    };

    struct StyledTextKey {
        std::string text;
        int32_t style_id = -1;
        uint32_t box_w = 0u;
        uint32_t box_h = 0u;
        uint32_t scale = 0u;
        auto operator<=>(const StyledTextKey&) const = default;
    };

    struct StyledTextEntry {
        ComPtr<ID2D1Bitmap> bitmap;
        float offset_x = 0.0f;
        float offset_y = 0.0f;
        float width_px = 0.0f;
        float height_px = 0.0f;
    };

    static uint32_t float_bits(float v) noexcept
    {
        uint32_t bits = 0u;
        std::memcpy(&bits, &v, sizeof(bits));
        return bits;
    }

    ComPtr<ID2D1Factory> d2d;
    ComPtr<IDWriteFactory> dw;
    ComPtr<IWICImagingFactory> wic;
    ComPtr<IWICBitmap> picture;
    ComPtr<ID2D1RenderTarget> rt;
    ComPtr<ID2D1SolidColorBrush> brush;
    ComPtr<ID2D1StrokeStyle> round_stroke;
    uint32_t width = 0u;
    uint32_t height = 0u;
    std::map<std::string, Texture> textures;
    std::map<std::weak_ptr<const Pixels>, ComPtr<ID2D1Bitmap>, std::owner_less<>> memory_bitmaps;
    std::map<std::string, GifPlay> plays;
    std::map<SdfKey, ComPtr<ID2D1Bitmap>> sdf_cache;
    std::map<StyledTextKey, StyledTextEntry> styled_text_cache;
    std::map<std::pair<int32_t, float>, ComPtr<IDWriteTextFormat>> formats;
    std::vector<uint8_t> rgba;
    int anim_wait_ = -1;

    bool init() noexcept
    {
        if (FAILED(D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, d2d.ReleaseAndGetAddressOf())))
            return false;
        const D2D1_STROKE_STYLE_PROPERTIES stroke_props = D2D1::StrokeStyleProperties(
            D2D1_CAP_STYLE_ROUND, D2D1_CAP_STYLE_ROUND, D2D1_CAP_STYLE_ROUND,
            D2D1_LINE_JOIN_ROUND, 1.0f, D2D1_DASH_STYLE_SOLID, 0.0f);
        (void)d2d->CreateStrokeStyle(stroke_props, nullptr, 0u, round_stroke.ReleaseAndGetAddressOf());
        dw = shared_dwrite();
        if (!dw)
            return false;
        // Without WIC there are no images and no picture to paint into.
        return SUCCEEDED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                          IID_PPV_ARGS(wic.ReleaseAndGetAddressOf())));
    }

    bool resize(uint32_t w, uint32_t h) noexcept
    {
        if (rt && w == width && h == height)
            return true;
        rt.Reset();
        brush.Reset();
        picture.Reset();
        for (auto& [path, tex] : textures) {
            // Bitmaps belong to the old target: keep the pixels so they can be made again.
            if (tex.bitmap && !tex.cpu)
                tex.failed = false;
            tex.bitmap.Reset();
            tex.bitmap_frame = -2;
        }
        memory_bitmaps.clear();
        sdf_cache.clear();
        styled_text_cache.clear();
        width = height = 0u;
        if (FAILED(wic->CreateBitmap(w, h, GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad, &picture)))
            return false;
        // Software, 96 dpi: one unit is one pixel, rasterised on the CPU like ViceHook's own overlay.
        const auto props = D2D1::RenderTargetProperties(
            D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED), 96.0f, 96.0f);
        if (FAILED(d2d->CreateWicBitmapRenderTarget(picture.Get(), props, &rt)))
            return false;
        rt->SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        if (FAILED(rt->CreateSolidColorBrush(D2D1::ColorF(1.0f, 1.0f, 1.0f, 1.0f), &brush))) {
            rt.Reset();
            return false;
        }
        width = w;
        height = h;
        return true;
    }

    Texture& texture_entry(const std::string& path) { return textures[path]; }

    void note_wait(int wait)
    {
        if (wait > 0 && (anim_wait_ < 0 || wait < anim_wait_))
            anim_wait_ = wait;
    }

    // -1: not an animated GIF (use the still decoder). >= 0: canvas index.
    int take_frame(const Command& cmd, std::chrono::steady_clock::time_point now)
    {
        if (cmd.text.empty())
            return -1;
        const std::shared_ptr<const GifAnim> anim = gif_load(cmd.text);
        if (!anim || !anim->animated || anim->canvases.empty())
            return -1;
        const int count = static_cast<int>(anim->canvases.size());
        if (count <= 0)
            return -1;
        if (cmd.image_frame >= 0)
            return static_cast<int>(static_cast<unsigned>(cmd.image_frame) % static_cast<unsigned>(count));
        GifPlay& play = plays[cmd.text];
        if (!play.started) {
            play.started = true;
            play.started_at = now;
        }
        int wait = -1;
        const int index = gif_index_at(*anim, play.started_at, now, wait);
        play.shown = index;
        note_wait(wait);
        return index;
    }

    bool animation_moved(const std::vector<Command>& commands, std::chrono::steady_clock::time_point now,
                         int& wait_ms) const
    {
        wait_ms = -1;
        bool moved = false;
        for (const Command& cmd : commands) {
            if ((cmd.kind != Kind::image && cmd.kind != Kind::image_additive) || cmd.text.empty() ||
                cmd.image_frame >= 0) {
                continue;
            }
            const GifHit hit = gif_find(cmd.text);
            if (!hit.found) {
                moved = true;
                continue;
            }
            if (!hit.anim || !hit.anim->animated || hit.anim->canvases.empty())
                continue;
            const auto play = plays.find(cmd.text);
            if (play == plays.end() || !play->second.started) {
                moved = true;
                continue;
            }
            int wait = -1;
            const int index = gif_index_at(*hit.anim, play->second.started_at, now, wait);
            if (index != play->second.shown)
                moved = true;
            if (wait > 0 && (wait_ms < 0 || wait < wait_ms))
                wait_ms = wait;
        }
        return moved;
    }

    ID2D1Bitmap* bitmap(const Command& cmd, int frame_index)
    {
        if (cmd.pixels) {
            auto& bmp = memory_bitmaps[cmd.pixels];
            if (!bmp) {
                const auto& source = *cmd.pixels;
                const auto size = D2D1::SizeU(static_cast<UINT32>(source.w), static_cast<UINT32>(source.h));
                const auto props = D2D1::BitmapProperties(
                    D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED));
                rt->CreateBitmap(size, source.px.data(), size.width * 4u, props, &bmp);
            }
            return bmp.Get();
        }
        const auto& path = cmd.text;
        if (path.empty())
            return nullptr;
        Texture& t = texture_entry(path);
        if (frame_index >= 0) {
            const GifHit hit = gif_find(path);
            if (hit.anim && hit.anim->animated && !hit.anim->canvases.empty()) {
                const int count = static_cast<int>(hit.anim->canvases.size());
                int index = frame_index;
                if (count > 0 && index >= count)
                    index %= count;
                if (t.bitmap && t.bitmap_frame == index)
                    return t.bitmap.Get();
                t.bitmap.Reset();
                const std::shared_ptr<Pixels>& cpu = hit.anim->canvases[static_cast<std::size_t>(index)];
                if (cpu && !cpu->px.empty()) {
                    rt->CreateBitmap(D2D1::SizeU(static_cast<UINT32>(cpu->w), static_cast<UINT32>(cpu->h)),
                                     cpu->px.data(), static_cast<UINT32>(cpu->w) * 4u,
                                     D2D1::BitmapProperties(D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM,
                                                                              D2D1_ALPHA_MODE_PREMULTIPLIED)),
                                     &t.bitmap);
                }
                t.bitmap_frame = t.bitmap ? index : -2;
                t.failed = false;
                return t.bitmap.Get();
            }
        }
        if (t.bitmap || t.failed)
            return t.bitmap.Get();
        auto cpu = t.cpu ? t.cpu : decode(wic.Get(), path);
        if (cpu) {
            rt->CreateBitmap(D2D1::SizeU(static_cast<UINT32>(cpu->w), static_cast<UINT32>(cpu->h)), cpu->px.data(),
                             static_cast<UINT32>(cpu->w) * 4u,
                             D2D1::BitmapProperties(D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM,
                                                                      D2D1_ALPHA_MODE_PREMULTIPLIED)),
                             &t.bitmap);
        }
        t.failed = !t.bitmap;
        t.bitmap_frame = t.bitmap ? -1 : -2;
        if (t.additive)
            t.cpu = std::move(cpu);
        else
            t.cpu.reset(); // the bitmap holds its own copy
        return t.bitmap.Get();
    }

    const Pixels* pixels(const Command& cmd, int frame_index)
    {
        if (cmd.pixels)
            return cmd.pixels.get();
        const auto& path = cmd.text;
        if (path.empty())
            return nullptr;
        if (frame_index >= 0) {
            const GifHit hit = gif_find(path);
            if (hit.anim && hit.anim->animated && !hit.anim->canvases.empty()) {
                const int count = static_cast<int>(hit.anim->canvases.size());
                const int index = count > 0 ? frame_index % count : 0;
                return hit.anim->canvases[static_cast<std::size_t>(index)].get();
            }
        }
        Texture& t = texture_entry(path);
        t.additive = true;
        if (!t.cpu && !t.failed) {
            t.cpu = decode(wic.Get(), path);
            t.failed = !t.cpu;
        }
        return t.cpu.get();
    }

    void preload(const std::string& path)
    {
        const std::shared_ptr<const GifAnim> anim = gif_load(path);
        if (anim && anim->animated)
            return;
        Texture& t = texture_entry(path);
        if (!t.cpu && !t.bitmap && !t.failed) {
            t.cpu = decode(wic.Get(), path);
            t.failed = !t.cpu;
        }
    }

    void release(const std::string& path)
    {
        textures.erase(path);
        plays.erase(path);
        gif_erase(path);
        for (auto it = sdf_cache.begin(); it != sdf_cache.end();) {
            if (it->first.path == path)
                it = sdf_cache.erase(it);
            else
                ++it;
        }
    }

    ComPtr<ID2D1Bitmap> sdf_bitmap(const Command& cmd, uint32_t out_w, uint32_t out_h)
    {
        if ((!cmd.pixels && cmd.text.empty()) || out_w == 0u || out_h == 0u || out_w > 4096u || out_h > 4096u)
            return nullptr;
        const SdfKey key{cmd.text,
                         float_bits(cmd.src_x), float_bits(cmd.src_y),
                         float_bits(cmd.src_w), float_bits(cmd.src_h),
                         out_w, out_h, cmd.rgba, float_bits(cmd.sdf_spread)};
        if (!cmd.pixels) {
            if (const auto it = sdf_cache.find(key); it != sdf_cache.end())
                return it->second;
        }
        const Pixels* p = pixels(cmd, -1);
        if (!p || p->w <= 0 || p->h <= 0 || p->px.empty())
            return nullptr;
        const float r_ch = static_cast<float>((cmd.rgba >> 24u) & 0xFFu);
        const float g_ch = static_cast<float>((cmd.rgba >> 16u) & 0xFFu);
        const float b_ch = static_cast<float>((cmd.rgba >> 8u) & 0xFFu);
        const float a_ch = static_cast<float>(cmd.rgba & 0xFFu) / 255.0f;
        const float scale = std::min(static_cast<float>(out_w) / cmd.src_w, static_cast<float>(out_h) / cmd.src_h);
        const float slope = std::max(0.5f, 2.0f * cmd.sdf_spread * scale);
        std::vector<uint32_t> out(static_cast<std::size_t>(out_w) * out_h, 0u);
        const auto sample_dist = [&](int ix, int iy) noexcept -> float {
            const int cx = std::clamp(ix, 0, p->w - 1);
            const int cy = std::clamp(iy, 0, p->h - 1);
            const uint32_t px = p->px[static_cast<std::size_t>(cy) * static_cast<std::size_t>(p->w) +
                                      static_cast<std::size_t>(cx)];
            // In PBGRA, both white+alpha SDFs and opaque grayscale SDFs carry the field in the R byte.
            return static_cast<float>((px >> 16u) & 0xFFu) / 255.0f;
        };
        for (uint32_t oy = 0u; oy < out_h; ++oy) {
            const float v = cmd.src_y + (static_cast<float>(oy) + 0.5f) * cmd.src_h / static_cast<float>(out_h) - 0.5f;
            const int j0 = static_cast<int>(std::floor(v));
            const float fy = v - static_cast<float>(j0);
            uint32_t* dst = out.data() + static_cast<std::size_t>(oy) * out_w;
            for (uint32_t ox = 0u; ox < out_w; ++ox) {
                const float u = cmd.src_x + (static_cast<float>(ox) + 0.5f) * cmd.src_w / static_cast<float>(out_w) - 0.5f;
                const int i0 = static_cast<int>(std::floor(u));
                const float fx = u - static_cast<float>(i0);
                const float d00 = sample_dist(i0, j0);
                const float d10 = sample_dist(i0 + 1, j0);
                const float d01 = sample_dist(i0, j0 + 1);
                const float d11 = sample_dist(i0 + 1, j0 + 1);
                const float d0 = d00 + (d10 - d00) * fx;
                const float d1 = d01 + (d11 - d01) * fx;
                const float d = d0 + (d1 - d0) * fy;
                const float t = std::clamp((d - 0.5f) * slope + 0.5f, 0.0f, 1.0f);
                const float cov = t * t * (3.0f - 2.0f * t);
                const float fa = cov * a_ch;
                const uint32_t pa = static_cast<uint32_t>(std::lround(fa * 255.0f)) & 0xFFu;
                const uint32_t pr = static_cast<uint32_t>(std::lround(r_ch * fa)) & 0xFFu;
                const uint32_t pg = static_cast<uint32_t>(std::lround(g_ch * fa)) & 0xFFu;
                const uint32_t pb = static_cast<uint32_t>(std::lround(b_ch * fa)) & 0xFFu;
                dst[ox] = (pa << 24u) | (pr << 16u) | (pg << 8u) | pb;
            }
        }
        ComPtr<ID2D1Bitmap> bmp;
        const auto bp = D2D1::BitmapProperties(
            D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED));
        if (FAILED(rt->CreateBitmap(D2D1::SizeU(out_w, out_h), out.data(), out_w * 4u, bp, &bmp)) || !bmp)
            return nullptr;
        if (!cmd.pixels) {
            if (sdf_cache.size() >= 256u)
                sdf_cache.clear();
            sdf_cache.emplace(key, bmp);
        }
        return bmp;
    }

    IDWriteTextFormat* format(int32_t font, float px)
    {
        const ResolvedFont face = resolve_font(font);
        auto& slot = formats[{face.cache_id, px}];
        if (slot)
            return slot.Get();
        if (FAILED(dw->CreateTextFormat(face.family.c_str(), face.collection.Get(), face.weight, face.style,
                                        face.stretch, px, L"en-us", &slot))) {
            return nullptr;
        }
        slot->SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        if (formats.size() > 512u) {
            // Plenty for any menu; animated sizes would otherwise grow the cache without end.
            // A missing custom id is cached as font 0, so a later registration of that id is not poisoned.
            ComPtr<IDWriteTextFormat> keep = slot;
            formats.clear();
            formats[{face.cache_id, px}] = keep;
            return keep.Get();
        }
        return slot.Get();
    }

    bool add_light(const Command& cmd, std::chrono::steady_clock::time_point now)
    {
        const Pixels* p = pixels(cmd, take_frame(cmd, now));
        if (!p)
            return true;
        // What is drawn so far lands in the picture, the light goes on top, then drawing goes on.
        if (FAILED(rt->EndDraw()))
            return false;
        {
            const WICRect all{0, 0, static_cast<INT>(width), static_cast<INT>(height)};
            ComPtr<IWICBitmapLock> lock;
            UINT stride = 0;
            UINT size = 0;
            BYTE* bits = nullptr;
            if (SUCCEEDED(picture->Lock(&all, WICBitmapLockWrite, &lock)) && SUCCEEDED(lock->GetStride(&stride)) &&
                SUCCEEDED(lock->GetDataPointer(&size, &bits)) && bits) {
                add_image(bits, stride, static_cast<int>(width), static_cast<int>(height), *p, cmd.x, cmd.y, cmd.w,
                          cmd.h, cmd.rgba);
            }
        }
        rt->BeginDraw();
        return true;
    }

    bool build_styled_text(const Command& cmd, const ViceHookTextStyle& style, StyledTextEntry& out)
    {
        out = {};
        const float w = static_cast<float>(width);
        const float h = static_cast<float>(height);
        const float scale = (std::isfinite(cmd.text_scale) && cmd.text_scale > 0.0f) ? cmd.text_scale : 1.0f;
        const float base_px = style.text_size * h * scale;
        if (!std::isfinite(base_px) || base_px <= 0.0f)
            return false;
        const bool has_fill = ((style.rgba & 0xFFu) != 0u) || ((style.rgba_bottom & 0xFFu) != 0u);
        const float outline_px = (style.outline > 0.0f && (style.outline_rgba & 0xFFu) != 0u)
                                     ? std::clamp(style.outline * h * scale, 0.0f, 16.0f)
                                     : 0.0f;
        const bool has_shadow = (style.shadow_rgba & 0xFFu) != 0u;
        if (!has_fill && outline_px <= 0.0f && !has_shadow)
            return false;

        const std::wstring wide = widen(cmd.text);
        if (wide.empty())
            return false;

        const bool has_box_w = cmd.w > 0.0f;
        const bool has_box_h = cmd.h > 0.0f;
        const float no_box_w = std::max(w * 4.0f, 16384.0f);
        const float box_w_px = has_box_w ? cmd.w * w : no_box_w;
        const float box_h_px = has_box_h ? cmd.h * h : std::max(h * 4.0f, 16384.0f);
        const DWRITE_TEXT_ALIGNMENT dw_align =
            style.align == 1 ? DWRITE_TEXT_ALIGNMENT_CENTER
            : style.align == 2 ? DWRITE_TEXT_ALIGNMENT_TRAILING
                               : DWRITE_TEXT_ALIGNMENT_LEADING;
        const DWRITE_WORD_WRAPPING dw_wrap =
            (has_box_w && (style.fit == 1 || style.fit == 2)) ? DWRITE_WORD_WRAPPING_WRAP
                                                              : DWRITE_WORD_WRAPPING_NO_WRAP;
        const ResolvedFont face = resolve_font(style.font);

        const auto make_layout = [&](float px) -> ComPtr<IDWriteTextLayout> {
            const float use_px = std::max(6.0f, px);
            ComPtr<IDWriteTextFormat> fmt;
            if (FAILED(dw->CreateTextFormat(face.family.c_str(), face.collection.Get(), face.weight, face.style,
                                            face.stretch, use_px, L"en-us", &fmt)) ||
                !fmt) {
                return nullptr;
            }
            (void)fmt->SetTextAlignment(dw_align);
            (void)fmt->SetWordWrapping(dw_wrap);
            ComPtr<IDWriteTextLayout> layout;
            if (FAILED(dw->CreateTextLayout(wide.c_str(), static_cast<UINT32>(wide.size()), fmt.Get(),
                                            box_w_px, box_h_px, &layout)) ||
                !layout) {
                return nullptr;
            }
            ComPtr<IDWriteTextLayout1> layout1;
            if (SUCCEEDED(layout.As(&layout1)) && layout1) {
                const DWRITE_TEXT_RANGE all{0u, static_cast<UINT32>(wide.size())};
                if (style.tracking != 0.0f)
                    (void)layout1->SetCharacterSpacing(0.0f, style.tracking * use_px, 0.0f, all);
                if (style.no_kerning != 0)
                    (void)layout1->SetPairKerning(FALSE, all);
            }
            if (style.line_spacing > 0.0f && std::fabs(style.line_spacing - 1.0f) > 1.0e-4f) {
                ComPtr<IDWriteTextLayout3> layout3;
                if (SUCCEEDED(layout.As(&layout3)) && layout3) {
                    DWRITE_LINE_SPACING ls{};
                    ls.method = DWRITE_LINE_SPACING_METHOD_PROPORTIONAL;
                    ls.height = style.line_spacing;
                    ls.baseline = style.line_spacing;
                    ls.leadingBefore = 0.0f;
                    ls.fontLineGapUsage = DWRITE_FONT_LINE_GAP_USAGE_DEFAULT;
                    (void)layout3->SetLineSpacing(&ls);
                }
            }
            return layout;
        };

        float chosen_px = std::max(6.0f, base_px);
        ComPtr<IDWriteTextLayout> layout = make_layout(chosen_px);
        if (!layout)
            return false;

        if (style.fit == 2 && has_box_w && has_box_h && chosen_px > 6.0f) {
            DWRITE_TEXT_METRICS m{};
            if (SUCCEEDED(layout->GetMetrics(&m)) && (m.height > box_h_px || m.width > box_w_px)) {
                float lo = 6.0f;
                float hi = chosen_px;
                ComPtr<IDWriteTextLayout> best = make_layout(lo);
                for (int iter = 0; iter < 8; ++iter) {
                    const float mid = 0.5f * (lo + hi);
                    ComPtr<IDWriteTextLayout> probe = make_layout(mid);
                    DWRITE_TEXT_METRICS pm{};
                    if (probe && SUCCEEDED(probe->GetMetrics(&pm)) &&
                        pm.height <= box_h_px && pm.width <= box_w_px) {
                        lo = mid;
                        best = probe;
                    } else {
                        hi = mid;
                    }
                }
                if (best)
                    layout = best;
            }
        }

        GlyphOutlineCollector collector(d2d.Get());
        if (FAILED(layout->Draw(nullptr, &collector, 0.0f, 0.0f)))
            return false;
        const ComPtr<ID2D1GeometryGroup> group = collector.build_group();
        if (!group)
            return true; // Whitespace-only text: cache empty bitmap cleanly.

        D2D1_RECT_F ink{};
        if (FAILED(group->GetBounds(D2D1::IdentityMatrix(), &ink)) ||
            ink.right <= ink.left || ink.bottom <= ink.top) {
            return true;
        }

        const float shadow_dx = has_shadow ? style.shadow_x * h * scale : 0.0f;
        const float shadow_dy = has_shadow ? style.shadow_y * h * scale : 0.0f;
        const float shadow_blur_px = has_shadow ? std::clamp(style.shadow_blur * h * scale, 0.0f, 32.0f) : 0.0f;
        const int blur_radius = shadow_blur_px >= 0.5f
                                    ? std::clamp(static_cast<int>(std::lround(shadow_blur_px * 0.5f)), 1, 16)
                                    : 0;
        const float blur_pad = blur_radius > 0 ? static_cast<float>(blur_radius * 3 + 2) : 0.0f;
        const float stroke_pad = outline_px + 2.0f;

        float min_x = ink.left - stroke_pad;
        float min_y = ink.top - stroke_pad;
        float max_x = ink.right + stroke_pad;
        float max_y = ink.bottom + stroke_pad;
        if (has_shadow) {
            min_x = std::min(min_x, ink.left - stroke_pad + shadow_dx - blur_pad);
            min_y = std::min(min_y, ink.top - stroke_pad + shadow_dy - blur_pad);
            max_x = std::max(max_x, ink.right + stroke_pad + shadow_dx + blur_pad);
            max_y = std::max(max_y, ink.bottom + stroke_pad + shadow_dy + blur_pad);
        }

        const float pad_x = std::floor(min_x);
        const float pad_y = std::floor(min_y);
        const int bmp_w = static_cast<int>(std::ceil(max_x - pad_x));
        const int bmp_h = static_cast<int>(std::ceil(max_y - pad_y));
        if (bmp_w <= 0 || bmp_h <= 0 || bmp_w > 4096 || bmp_h > 4096)
            return false;

        ComPtr<IWICBitmap> off_pic;
        ComPtr<ID2D1RenderTarget> off_rt;
        const auto rt_props = D2D1::RenderTargetProperties(
            D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED), 96.0f, 96.0f);
        if (FAILED(wic->CreateBitmap(static_cast<UINT>(bmp_w), static_cast<UINT>(bmp_h),
                                     GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad, &off_pic)) ||
            FAILED(d2d->CreateWicBitmapRenderTarget(off_pic.Get(), rt_props, &off_rt))) {
            return false;
        }
        off_rt->SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        ComPtr<ID2D1Bitmap> shadow_bmp;
        float shadow_off_x = 0.0f;
        float shadow_off_y = 0.0f;
        if (has_shadow) {
            const float s_pad_x = std::floor(ink.left - stroke_pad - blur_pad);
            const float s_pad_y = std::floor(ink.top - stroke_pad - blur_pad);
            const int sw = static_cast<int>(std::ceil(ink.right + stroke_pad + blur_pad - s_pad_x));
            const int sh = static_cast<int>(std::ceil(ink.bottom + stroke_pad + blur_pad - s_pad_y));
            if (sw > 0 && sh > 0 && sw <= 4096 && sh <= 4096) {
                ComPtr<IWICBitmap> sh_pic;
                ComPtr<ID2D1RenderTarget> sh_rt;
                ComPtr<ID2D1SolidColorBrush> sh_brush;
                if (SUCCEEDED(wic->CreateBitmap(static_cast<UINT>(sw), static_cast<UINT>(sh),
                                                GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad, &sh_pic)) &&
                    SUCCEEDED(d2d->CreateWicBitmapRenderTarget(sh_pic.Get(), rt_props, &sh_rt)) &&
                    SUCCEEDED(sh_rt->CreateSolidColorBrush(colour(style.shadow_rgba), &sh_brush))) {
                    sh_rt->SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    sh_rt->BeginDraw();
                    sh_rt->Clear(D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.0f));
                    sh_rt->SetTransform(D2D1::Matrix3x2F::Translation(-s_pad_x, -s_pad_y));
                    if (outline_px > 0.0f)
                        sh_rt->DrawGeometry(group.Get(), sh_brush.Get(), outline_px * 2.0f, round_stroke.Get());
                    sh_rt->FillGeometry(group.Get(), sh_brush.Get());
                    if (SUCCEEDED(sh_rt->EndDraw())) {
                        if (blur_radius > 0) {
                            const WICRect all{0, 0, sw, sh};
                            ComPtr<IWICBitmapLock> lock;
                            UINT stride = 0u, sz = 0u;
                            BYTE* bits = nullptr;
                            if (SUCCEEDED(sh_pic->Lock(&all, WICBitmapLockRead | WICBitmapLockWrite, &lock)) &&
                                SUCCEEDED(lock->GetStride(&stride)) &&
                                SUCCEEDED(lock->GetDataPointer(&sz, &bits)) && bits) {
                                std::vector<uint32_t> buf(static_cast<std::size_t>(sw) * static_cast<std::size_t>(sh));
                                for (int row = 0; row < sh; ++row) {
                                    std::memcpy(buf.data() + static_cast<std::size_t>(row) * static_cast<std::size_t>(sw),
                                                bits + static_cast<std::size_t>(row) * stride,
                                                static_cast<std::size_t>(sw) * 4u);
                                }
                                blur_pbgra_3pass(buf, sw, sh, blur_radius);
                                for (int row = 0; row < sh; ++row) {
                                    std::memcpy(bits + static_cast<std::size_t>(row) * stride,
                                                buf.data() + static_cast<std::size_t>(row) * static_cast<std::size_t>(sw),
                                                static_cast<std::size_t>(sw) * 4u);
                                }
                            }
                        }
                        if (SUCCEEDED(off_rt->CreateBitmapFromWicBitmap(sh_pic.Get(), nullptr, &shadow_bmp))) {
                            shadow_off_x = (s_pad_x + shadow_dx) - pad_x;
                            shadow_off_y = (s_pad_y + shadow_dy) - pad_y;
                        }
                    }
                }
            }
        }

        off_rt->BeginDraw();
        off_rt->Clear(D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.0f));
        if (shadow_bmp) {
            const D2D1_SIZE_F ssz = shadow_bmp->GetSize();
            off_rt->DrawBitmap(shadow_bmp.Get(),
                               D2D1::RectF(shadow_off_x, shadow_off_y,
                                           shadow_off_x + ssz.width, shadow_off_y + ssz.height),
                               1.0f, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
        }
        off_rt->SetTransform(D2D1::Matrix3x2F::Translation(-pad_x, -pad_y));
        if (outline_px > 0.0f) {
            ComPtr<ID2D1SolidColorBrush> out_brush;
            if (SUCCEEDED(off_rt->CreateSolidColorBrush(colour(style.outline_rgba), &out_brush)))
                off_rt->DrawGeometry(group.Get(), out_brush.Get(), outline_px * 2.0f, round_stroke.Get());
        }
        if (has_fill) {
            if (style.rgba_bottom != 0u) {
                const D2D1_GRADIENT_STOP stops[2] = {
                    {0.0f, colour(style.rgba)},
                    {1.0f, colour(style.rgba_bottom)},
                };
                ComPtr<ID2D1GradientStopCollection> stop_col;
                ComPtr<ID2D1LinearGradientBrush> grad_brush;
                if (SUCCEEDED(off_rt->CreateGradientStopCollection(
                        stops, 2u, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP, &stop_col)) &&
                    SUCCEEDED(off_rt->CreateLinearGradientBrush(
                        D2D1::LinearGradientBrushProperties(D2D1::Point2F(0.0f, ink.top),
                                                            D2D1::Point2F(0.0f, ink.bottom)),
                        stop_col.Get(), &grad_brush))) {
                    off_rt->FillGeometry(group.Get(), grad_brush.Get());
                }
            } else {
                ComPtr<ID2D1SolidColorBrush> fill_brush;
                if (SUCCEEDED(off_rt->CreateSolidColorBrush(colour(style.rgba), &fill_brush)))
                    off_rt->FillGeometry(group.Get(), fill_brush.Get());
            }
        }
        if (FAILED(off_rt->EndDraw()))
            return false;

        ComPtr<ID2D1Bitmap> cached_bmp;
        if (FAILED(rt->CreateBitmapFromWicBitmap(off_pic.Get(), nullptr, &cached_bmp)) || !cached_bmp)
            return false;
        out.bitmap = std::move(cached_bmp);
        out.offset_x = pad_x;
        out.offset_y = pad_y;
        out.width_px = static_cast<float>(bmp_w);
        out.height_px = static_cast<float>(bmp_h);
        return true;
    }

    void draw_styled_text(const Command& cmd)
    {
        ViceHookTextStyle style{};
        if (cmd.text.empty() || !vicehook_get_text_style(cmd.text_style_id, style))
            return;
        const float w = static_cast<float>(width);
        const float h = static_cast<float>(height);
        const float scale = (std::isfinite(cmd.text_scale) && cmd.text_scale > 0.0f) ? cmd.text_scale : 1.0f;
        const StyledTextKey key{
            cmd.text, cmd.text_style_id,
            float_bits(cmd.w > 0.0f ? cmd.w : 0.0f),
            float_bits(cmd.h > 0.0f ? cmd.h : 0.0f),
            float_bits(scale),
        };
        auto it = styled_text_cache.find(key);
        if (it == styled_text_cache.end()) {
            StyledTextEntry entry{};
            if (!build_styled_text(cmd, style, entry))
                return;
            if (styled_text_cache.size() >= 256u)
                styled_text_cache.clear();
            it = styled_text_cache.emplace(key, std::move(entry)).first;
        }
        const StyledTextEntry& entry = it->second;
        if (!entry.bitmap)
            return;
        const bool has_box_w = cmd.w > 0.0f;
        const float no_box_w = std::max(w * 4.0f, 16384.0f);
        float origin_x = cmd.x * w;
        if (!has_box_w) {
            if (style.align == 1)
                origin_x -= 0.5f * no_box_w;
            else if (style.align == 2)
                origin_x -= no_box_w;
        }
        const float origin_y = cmd.y * h;
        const float dx = origin_x + entry.offset_x;
        const float dy = origin_y + entry.offset_y;
        rt->DrawBitmap(entry.bitmap.Get(),
                       D2D1::RectF(dx, dy, dx + entry.width_px, dy + entry.height_px),
                       1.0f, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
    }

    void paint(const std::vector<Command>& commands, std::chrono::steady_clock::time_point now)
    {
        std::erase_if(memory_bitmaps, [](const auto& entry) { return entry.first.expired(); });
        anim_wait_ = -1;
        const float w = static_cast<float>(width);
        const float h = static_cast<float>(height);
        rt->BeginDraw();
        rt->Clear(D2D1::ColorF(0.0f, 0.0f, 0.0f, 0.0f));
        enum class ScopeKind : uint8_t { mask, clip };
        std::vector<ScopeKind> scopes;
        for (const Command& cmd : commands) {
            switch (cmd.kind) {
            case Kind::mask_begin: {
                // What follows, up to the mask end, is drawn through the grid's opacity, smoothly stretched.
                const UINT32 mw = cmd.mask_w;
                const UINT32 mh = cmd.mask_h;
                if (!mw || !mh || cmd.mask.size() != static_cast<std::size_t>(mw) * mh)
                    break;
                std::vector<uint32_t> px(cmd.mask.size());
                for (std::size_t i = 0; i < px.size(); ++i)
                    px[i] = static_cast<uint32_t>(cmd.mask[i]) * 0x01010101u; // premultiplied white
                ComPtr<ID2D1Bitmap> bmp;
                ComPtr<ID2D1BitmapBrush> mask;
                ComPtr<ID2D1Layer> layer;
                const auto bp = D2D1::BitmapProperties(
                    D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_PREMULTIPLIED));
                if (SUCCEEDED(rt->CreateBitmap(D2D1::SizeU(mw, mh), px.data(), mw * 4u, bp, &bmp)) &&
                    SUCCEEDED(rt->CreateBitmapBrush(
                        bmp.Get(),
                        D2D1::BitmapBrushProperties(D2D1_EXTEND_MODE_CLAMP, D2D1_EXTEND_MODE_CLAMP,
                                                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR),
                        &mask)) &&
                    SUCCEEDED(rt->CreateLayer(&layer))) {
                    mask->SetTransform(D2D1::Matrix3x2F::Scale(w / static_cast<float>(mw), h / static_cast<float>(mh)));
                    rt->PushLayer(D2D1::LayerParameters(D2D1::InfiniteRect(), nullptr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                                                        D2D1::IdentityMatrix(), 1.0f, mask.Get(),
                                                        D2D1_LAYER_OPTIONS_NONE),
                                  layer.Get());
                    scopes.push_back(ScopeKind::mask);
                }
                break;
            }
            case Kind::mask_end:
                if (!scopes.empty() && scopes.back() == ScopeKind::mask) {
                    rt->PopLayer();
                    scopes.pop_back();
                }
                break;
            case Kind::clip_begin: {
                const float cx0 = cmd.x * w;
                const float cy0 = cmd.y * h;
                const float cx1 = (cmd.x + std::max(0.0f, cmd.w)) * w;
                const float cy1 = (cmd.y + std::max(0.0f, cmd.h)) * h;
                rt->PushAxisAlignedClip(D2D1::RectF(cx0, cy0, cx1, cy1), D2D1_ANTIALIAS_MODE_ALIASED);
                scopes.push_back(ScopeKind::clip);
                break;
            }
            case Kind::clip_end: {
                const bool has_clip = std::any_of(scopes.begin(), scopes.end(),
                                                  [](ScopeKind s) { return s == ScopeKind::clip; });
                if (has_clip) {
                    while (!scopes.empty()) {
                        const ScopeKind top = scopes.back();
                        scopes.pop_back();
                        if (top == ScopeKind::mask) {
                            rt->PopLayer();
                        } else {
                            rt->PopAxisAlignedClip();
                            break;
                        }
                    }
                }
                break;
            }
            case Kind::image_additive:
                if (scopes.empty() && !add_light(cmd, now)) {
                    rt.Reset();
                    return;
                }
                break;
            case Kind::image: {
                const int index = take_frame(cmd, now);
                ID2D1Bitmap* bmp = bitmap(cmd, index);
                if (!bmp)
                    break;
                const D2D1_SIZE_F sz = bmp->GetSize();
                const float x = cmd.x * w;
                const float y = cmd.y * h;
                const float bw = cmd.w * w;
                const float bh = cmd.h > 0.0f ? cmd.h * h : sz.width > 0.0f ? bw * sz.height / sz.width : 0.0f;
                rt->DrawBitmap(bmp, D2D1::RectF(x, y, x + bw, y + bh), static_cast<float>(cmd.rgba & 0xFFu) / 255.0f,
                               D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
                break;
            }
            case Kind::image_part: {
                ID2D1Bitmap* bmp = bitmap(cmd, -1);
                if (!bmp)
                    break;
                const D2D1_SIZE_F sz = bmp->GetSize();
                const float sx0 = std::clamp(cmd.src_x, 0.0f, sz.width);
                const float sy0 = std::clamp(cmd.src_y, 0.0f, sz.height);
                const float sx1 = std::clamp(cmd.src_x + cmd.src_w, 0.0f, sz.width);
                const float sy1 = std::clamp(cmd.src_y + cmd.src_h, 0.0f, sz.height);
                if (sx1 <= sx0 || sy1 <= sy0)
                    break;
                const float x = cmd.x * w;
                const float y = cmd.y * h;
                const float bw = cmd.w * w;
                const float bh = cmd.h > 0.0f ? cmd.h * h : bw * (cmd.src_h / cmd.src_w);
                if (bw <= 0.0f || bh <= 0.0f)
                    break;
                rt->DrawBitmap(bmp, D2D1::RectF(x, y, x + bw, y + bh), static_cast<float>(cmd.rgba & 0xFFu) / 255.0f,
                               D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1::RectF(sx0, sy0, sx1, sy1));
                break;
            }
            case Kind::image_part_sdf: {
                const float x = cmd.x * w;
                const float y = cmd.y * h;
                const float bw = cmd.w * w;
                const float bh = cmd.h * h;
                const int dw_i = static_cast<int>(std::lround(bw));
                const int dh_i = static_cast<int>(std::lround(bh));
                if (dw_i <= 0 || dh_i <= 0 || dw_i > 4096 || dh_i > 4096)
                    break;
                const auto bmp = sdf_bitmap(cmd, static_cast<uint32_t>(dw_i), static_cast<uint32_t>(dh_i));
                if (!bmp)
                    break;
                rt->DrawBitmap(bmp.Get(), D2D1::RectF(x, y, x + bw, y + bh), 1.0f,
                               D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
                break;
            }
            case Kind::line:
                if (cmd.points.size() == 4u) {
                    brush->SetColor(colour(cmd.rgba));
                    rt->DrawLine(D2D1::Point2F(cmd.points[0] * w, cmd.points[1] * h),
                                 D2D1::Point2F(cmd.points[2] * w, cmd.points[3] * h), brush.Get(),
                                 std::max(0.5f, cmd.w * h));
                }
                break;
            case Kind::polygon: {
                if (cmd.points.size() < 6u)
                    break;
                ComPtr<ID2D1PathGeometry> geometry;
                ComPtr<ID2D1GeometrySink> sink;
                if (FAILED(d2d->CreatePathGeometry(&geometry)) || FAILED(geometry->Open(&sink)))
                    break;
                sink->BeginFigure(D2D1::Point2F(cmd.points[0] * w, cmd.points[1] * h), D2D1_FIGURE_BEGIN_FILLED);
                for (std::size_t i = 2; i + 1 < cmd.points.size(); i += 2)
                    sink->AddLine(D2D1::Point2F(cmd.points[i] * w, cmd.points[i + 1] * h));
                sink->EndFigure(D2D1_FIGURE_END_CLOSED);
                if (SUCCEEDED(sink->Close())) {
                    brush->SetColor(colour(cmd.rgba));
                    rt->FillGeometry(geometry.Get(), brush.Get());
                }
                break;
            }
            case Kind::rect:
                brush->SetColor(colour(cmd.rgba));
                rt->FillRectangle(D2D1::RectF(cmd.x * w, cmd.y * h, (cmd.x + cmd.w) * w, (cmd.y + cmd.h) * h),
                                  brush.Get());
                break;
            case Kind::gradient: {
                const float gx = cmd.x * w;
                const float gy = cmd.y * h;
                const float gw = cmd.w * w;
                const float gh = cmd.h * h;
                if (gw <= 0.0f || gh <= 0.0f)
                    break;
                const D2D1_GRADIENT_STOP stops[2] = {
                    {0.0f, colour(cmd.rgba)},
                    {1.0f, colour(cmd.rgba_secondary)},
                };
                ComPtr<ID2D1GradientStopCollection> stop_col;
                if (FAILED(rt->CreateGradientStopCollection(stops, 2u, D2D1_GAMMA_2_2,
                                                            D2D1_EXTEND_MODE_CLAMP, &stop_col))) {
                    break;
                }
                const D2D1_POINT_2F p0 = D2D1::Point2F(gx, gy);
                const D2D1_POINT_2F p1 = cmd.gradient_across != 0 ? D2D1::Point2F(gx + gw, gy)
                                                                  : D2D1::Point2F(gx, gy + gh);
                ComPtr<ID2D1LinearGradientBrush> grad;
                if (FAILED(rt->CreateLinearGradientBrush(
                        D2D1::LinearGradientBrushProperties(p0, p1), stop_col.Get(), &grad))) {
                    break;
                }
                const float max_r = std::min(gw, gh) * 0.5f;
                const float rad = std::clamp(cmd.corner_radius * h, 0.0f, max_r);
                const float line_px = cmd.stroke_width > 0.0f ? cmd.stroke_width * h : 0.0f;
                if (line_px > 0.0f && line_px < std::min(gw, gh)) {
                    const float inset = line_px * 0.5f;
                    const D2D1_RECT_F rc = D2D1::RectF(gx + inset, gy + inset, gx + gw - inset, gy + gh - inset);
                    if (rad > 0.0f) {
                        const float ir = std::max(0.0f, rad - inset);
                        rt->DrawRoundedRectangle(D2D1::RoundedRect(rc, ir, ir), grad.Get(), line_px);
                    } else {
                        rt->DrawRectangle(rc, grad.Get(), line_px);
                    }
                } else {
                    const D2D1_RECT_F rc = D2D1::RectF(gx, gy, gx + gw, gy + gh);
                    if (rad > 0.0f)
                        rt->FillRoundedRectangle(D2D1::RoundedRect(rc, rad, rad), grad.Get());
                    else
                        rt->FillRectangle(rc, grad.Get());
                }
                break;
            }
            case Kind::text: {
                const float px = std::max(6.0f, cmd.size_or_opacity * h);
                IDWriteTextFormat* fmt = format(cmd.font, px);
                if (!fmt)
                    break;
                fmt->SetTextAlignment(cmd.align == VISE_TEXT_ALIGN_CENTER ? DWRITE_TEXT_ALIGNMENT_CENTER
                                      : cmd.align == VISE_TEXT_ALIGN_RIGHT ? DWRITE_TEXT_ALIGNMENT_TRAILING
                                                                           : DWRITE_TEXT_ALIGNMENT_LEADING);
                const float x = cmd.x * w;
                const float y = cmd.y * h;
                const D2D1_RECT_F box = cmd.align == VISE_TEXT_ALIGN_CENTER ? D2D1::RectF(x - w, y, x + w, y + px * 2.0f)
                                        : cmd.align == VISE_TEXT_ALIGN_RIGHT ? D2D1::RectF(x - w, y, x, y + px * 2.0f)
                                                                             : D2D1::RectF(x, y, x + w, y + px * 2.0f);
                const std::wstring text = widen(cmd.text);
                brush->SetColor(colour(cmd.rgba));
                rt->DrawText(text.c_str(), static_cast<UINT32>(text.size()), fmt, box, brush.Get());
                break;
            }
            case Kind::text_styled:
                draw_styled_text(cmd);
                break;
            }
        }
        while (!scopes.empty()) {
            const ScopeKind top = scopes.back();
            scopes.pop_back();
            if (top == ScopeKind::mask)
                rt->PopLayer();
            else
                rt->PopAxisAlignedClip();
        }
        if (FAILED(rt->EndDraw()))
            rt.Reset();
    }

    // The picture as straight-alpha RGBA8, tight rows.
    bool read_back()
    {
        const WICRect all{0, 0, static_cast<INT>(width), static_cast<INT>(height)};
        ComPtr<IWICBitmapLock> lock;
        UINT stride = 0;
        UINT size = 0;
        BYTE* bits = nullptr;
        if (FAILED(picture->Lock(&all, WICBitmapLockRead, &lock)) || FAILED(lock->GetStride(&stride)) ||
            FAILED(lock->GetDataPointer(&size, &bits)) || !bits) {
            return false;
        }
        try {
            rgba.resize(static_cast<std::size_t>(width) * height * 4u);
        } catch (...) {
            return false;
        }
        for (uint32_t y = 0; y < height; ++y) {
            const auto* src = reinterpret_cast<const uint32_t*>(bits + static_cast<std::size_t>(y) * stride);
            uint8_t* dst = rgba.data() + static_cast<std::size_t>(y) * width * 4u;
            for (uint32_t x = 0; x < width; ++x, dst += 4) {
                const uint32_t p = src[x];
                const uint32_t a = p >> 24u;
                if (a == 0u) {
                    std::memset(dst, 0, 4);
                    continue;
                }
                uint32_t b = p & 0xFFu;
                uint32_t g = (p >> 8u) & 0xFFu;
                uint32_t r = (p >> 16u) & 0xFFu;
                if (a != 255u) {
                    r = std::min(255u, (r * 255u + a / 2u) / a);
                    g = std::min(255u, (g * 255u + a / 2u) / a);
                    b = std::min(255u, (b * 255u + a / 2u) / a);
                }
                dst[0] = static_cast<uint8_t>(r);
                dst[1] = static_cast<uint8_t>(g);
                dst[2] = static_cast<uint8_t>(b);
                dst[3] = static_cast<uint8_t>(a);
            }
        }
        return true;
    }
};

ViceHookRaster::~ViceHookRaster()
{
    {
        std::lock_guard lock(mutex_);
        quit_ = true;
    }
    wake_.notify_all();
    // stop() joins; a thread still here at process exit is already gone.
    if (thread_.joinable())
        thread_.detach();
}

bool ViceHookRaster::start(SinkFn sink, void* sink_ctx, ForegroundFn foreground)
{
    if (running())
        return true;
    if (!sink)
        return false;
    {
        std::lock_guard lock(mutex_);
        quit_ = false;
        last_hud_ = std::chrono::steady_clock::now();
        width_ = height_ = 0u;
        frame_ready_ = false;
        sink_ = sink;
        sink_ctx_ = sink_ctx;
    }
    has_content_.store(false, std::memory_order_release);
    delivered_.store(false, std::memory_order_release);
    refused_.store(false, std::memory_order_release);
    ready_.store(0);
    try {
        impl_ = std::make_shared<Impl>();
        thread_ = std::thread([this, foreground] {
            const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
            if (!impl_->init()) {
                impl_.reset();
                if (SUCCEEDED(co))
                    CoUninitialize();
                ready_.store(-1);
                ready_.notify_one();
                return;
            }
            running_.store(true, std::memory_order_release);
            ready_.store(1);
            ready_.notify_one();
            thread_main(foreground);
            impl_.reset();
            if (SUCCEEDED(co))
                CoUninitialize();
        });
    } catch (...) {
        return false;
    }
    ready_.wait(0);
    if (ready_.load() < 0) {
        thread_.join();
        return false;
    }
    return true;
}

void ViceHookRaster::stop() noexcept
{
    {
        std::lock_guard lock(mutex_);
        quit_ = true;
    }
    wake_.notify_all();
    if (thread_.joinable() && thread_.get_id() != std::this_thread::get_id())
        thread_.join();
    window_owner_.store(nullptr, std::memory_order_release);
    running_.store(false, std::memory_order_release);
    has_content_.store(false, std::memory_order_release);
    delivered_.store(false, std::memory_order_release);
    std::lock_guard lock(mutex_);
    next_.clear();
    releases_.clear();
    frame_ready_ = false;
    {
        std::scoped_lock latest_lock(latest_mutex_);
        latest_rgba_.clear();
        latest_width_ = 0u;
        latest_height_ = 0u;
    }
}

void ViceHookRaster::set_viewport(uint32_t width, uint32_t height) noexcept
{
    if (width == 0u || height == 0u || width > kMaxPictureDim || height > kMaxPictureDim)
        return;
    {
        std::lock_guard lock(mutex_);
        last_hud_ = std::chrono::steady_clock::now();
        if (width == width_ && height == height_ && !window_owner())
            return;
        width_ = width;
        height_ = height;
        frame_ready_ = true;
    }
    wake_.notify_one();
}

void ViceHookRaster::submit(std::vector<Command> commands) noexcept
{
    const bool content = !commands.empty();
    const bool prev_content = has_content_.exchange(content, std::memory_order_acq_rel);
    if (!content) {
        delivered_.store(false, std::memory_order_release);
        if (!prev_content)
            return;
    }
    {
        std::lock_guard lock(mutex_);
        next_ = std::move(commands);
        frame_ready_ = true;
    }
    wake_.notify_one();
}

bool ViceHookRaster::showing() const noexcept
{
    return has_content_.load(std::memory_order_acquire) && delivered_.load(std::memory_order_acquire);
}

void ViceHookRaster::preload(std::vector<std::string> utf8_paths) noexcept
{
    if (utf8_paths.empty())
        return;
    try {
        std::lock_guard lock(mutex_);
        for (auto& path : utf8_paths) {
            if (releases_.size() >= CompatOverlayState::max_textures)
                break;
            releases_.push_back("+" + std::move(path));
        }
    } catch (...) {
        return;
    }
    wake_.notify_one();
}

void ViceHookRaster::release(std::string utf8_path) noexcept
{
    if (utf8_path.empty())
        return;
    try {
        std::lock_guard lock(mutex_);
        if (releases_.size() >= 2 * CompatOverlayState::max_textures)
            return;
        releases_.push_back("-" + std::move(utf8_path));
    } catch (...) {
        return;
    }
    wake_.notify_one();
}

void ViceHookRaster::thread_main(ForegroundFn foreground) noexcept
{
    ViceHookWindow window;
    const auto close_window = [&] {
        window.close();
        window_owner_.store(nullptr, std::memory_order_release);
    };
    // Keep the owned window responsive even when a static frame is cached.
    const auto window_wait = [](int ms) { return ms < 0 || ms > 50 ? 50 : ms; };
    Impl& impl = *impl_;
    std::vector<Command> painted;
    bool painted_valid = false;
    int wait_ms = -1;
    for (;;) {
        std::vector<Command> frame;
        std::vector<std::string> requests;
        uint32_t w = 0u;
        uint32_t h = 0u;
        bool have_frame = false;
        SinkFn sink = nullptr;
        void* sink_ctx = nullptr;
        try {
            std::unique_lock lock(mutex_);
            const auto ready = [&] { return quit_ || frame_ready_ || !releases_.empty(); };
            bool timed_out = false;
            if (wait_ms < 0) {
                wake_.wait(lock, ready);
            } else {
                timed_out = !wake_.wait_for(lock, std::chrono::milliseconds(wait_ms), ready);
            }
            if (quit_)
                return;
            requests.swap(releases_);
            if (frame_ready_) {
                frame_ready_ = false;
                frame = next_; // keep next_: a resize repaints it
                have_frame = true;
            } else if (timed_out && requests.empty()) {
                frame = next_;
                have_frame = true;
            }
            w = width_;
            h = height_;
            const auto last_hud = last_hud_;
            sink = sink_;
            sink_ctx = sink_ctx_;
            lock.unlock();
            for (const auto& request : requests) {
                const std::string path = request.substr(1);
                if (request[0] == '-') {
                    impl.release(path);
                    if (painted_valid)
                        painted_valid = false; // repaint: a released texture may be on screen
                } else {
                    impl.preload(path);
                }
            }
            if (!have_frame)
                continue;
            // Only use a desktop surface when the host stops delivering HUD
            // callbacks. A loaded Streamline module alone says nothing about that.
            const auto now = std::chrono::steady_clock::now();
            const bool fallback = foreground && !frame.empty() &&
                                  now - last_hud >= std::chrono::seconds(1);
            const auto target = fallback ? ViceHookWindow::game_client(foreground())
                                         : ViceHookWindow::Target{};
            if (!target.owner && window_owner()) {
                close_window();
                painted_valid = false;
            }
            if (frame.empty()) {
                painted.clear();
                impl.memory_bitmaps.clear();
                painted_valid = false; // nothing to show; the next frame is painted afresh
                {
                    std::scoped_lock latest_lock(latest_mutex_);
                    latest_rgba_.clear();
                    latest_width_ = 0u;
                    latest_height_ = 0u;
                }
                wait_ms = -1;
                continue;
            }
            if (fallback) {
                delivered_.store(false, std::memory_order_release);
                if (!target.owner) {
                    wait_ms = 250;
                    continue;
                }
                w = static_cast<uint32_t>(target.size.cx);
                h = static_cast<uint32_t>(target.size.cy);
            } else if (w == 0u || h == 0u) {
                wait_ms = foreground ? 1000 : -1;
                continue;
            }
            const bool resized = w != impl.width || h != impl.height || !impl.rt;
            int peek_wait = -1;
            const bool moved = impl.animation_moved(frame, now, peek_wait);
            const bool current = fallback ? window.matches(target) : showing() && !refused();
            if (!resized && painted_valid && current && frame == painted && !moved) {
                wait_ms = fallback ? window_wait(peek_wait) : peek_wait;
                continue;
            }
            if (impl.resize(w, h))
                impl.paint(frame, now);
            if (!impl.rt || (!fallback && !impl.read_back())) {
                close_window();
                refused_.store(true, std::memory_order_release);
                wait_ms = -1;
                continue;
            }
            if (!has_content_.load(std::memory_order_acquire)) {
                wait_ms = -1;
                continue; // closed while painting
            }
            if (fallback) {
                if (foreground() != target.owner) {
                    close_window();
                    wait_ms = 250;
                    continue;
                }
                painted_valid = window.present(target, impl.picture.Get());
                window_owner_.store(painted_valid ? target.owner : nullptr, std::memory_order_release);
                if (painted_valid) {
                    painted = std::move(frame);
                    if (impl.read_back()) {
                        std::scoped_lock latest_lock(latest_mutex_);
                        latest_rgba_ = impl.rgba;
                        latest_width_ = impl.width;
                        latest_height_ = impl.height;
                    }
                }
                wait_ms = window_wait(impl.anim_wait_);
            } else if (sink(sink_ctx, impl.rgba.data(), impl.width, impl.height) != 0) {
                refused_.store(false, std::memory_order_release);
                delivered_.store(true, std::memory_order_release);
                {
                    std::scoped_lock latest_lock(latest_mutex_);
                    latest_rgba_ = impl.rgba;
                    latest_width_ = impl.width;
                    latest_height_ = impl.height;
                }
                painted = frame;
                painted_valid = true;
                wait_ms = impl.anim_wait_;
            } else {
                refused_.store(true, std::memory_order_release);
                wait_ms = -1;
            }
        } catch (...) {
            close_window();
            impl.rt.Reset();
            refused_.store(true, std::memory_order_release);
            painted_valid = false;
            wait_ms = -1;
        }
    }
}

bool ViceHookRaster::paint_once(const std::vector<Command>& commands, uint32_t width, uint32_t height,
                                std::vector<uint8_t>& out_rgba)
{
    if (width == 0u || height == 0u || width > kMaxPictureDim || height > kMaxPictureDim)
        return false;
    const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    bool ok = false;
    {
        Impl impl;
        if (impl.init() && impl.resize(width, height)) {
            impl.paint(commands, std::chrono::steady_clock::now());
            if (impl.rt && impl.read_back()) {
                out_rgba = std::move(impl.rgba);
                ok = true;
            }
        }
    }
    if (SUCCEEDED(co))
        CoUninitialize();
    return ok;
}

bool ViceHookRaster::copy_latest_rgba(std::vector<uint8_t>& out_rgba, uint32_t& out_width,
                                      uint32_t& out_height) const noexcept
{
    try {
        std::scoped_lock lock(latest_mutex_);
        if (latest_width_ == 0u || latest_height_ == 0u || latest_rgba_.empty()) {
            out_rgba.clear();
            out_width = 0u;
            out_height = 0u;
            return false;
        }
        out_rgba = latest_rgba_;
        out_width = latest_width_;
        out_height = latest_height_;
        return true;
    } catch (...) {
        out_rgba.clear();
        out_width = 0u;
        out_height = 0u;
        return false;
    }
}

bool vicehook_write_png_bgra(const std::wstring& path, uint32_t width, uint32_t height,
                             const uint8_t* bgra) noexcept
{
    if (path.empty() || !bgra || width == 0u || height == 0u ||
        width > kMaxPictureDim || height > kMaxPictureDim) {
        return false;
    }
    const uint64_t total_bytes = static_cast<uint64_t>(width) * static_cast<uint64_t>(height) * 4ull;
    if (total_bytes > 256ull * 1024ull * 1024ull)
        return false;

    const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    bool ok = false;
    {
        ComPtr<IWICImagingFactory> wic;
        ComPtr<IWICStream> stream;
        ComPtr<IWICBitmapEncoder> encoder;
        ComPtr<IWICBitmapFrameEncode> frame;
        if (SUCCEEDED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                       IID_PPV_ARGS(wic.ReleaseAndGetAddressOf()))) &&
            SUCCEEDED(wic->CreateStream(stream.ReleaseAndGetAddressOf())) &&
            SUCCEEDED(stream->InitializeFromFilename(path.c_str(), GENERIC_WRITE)) &&
            SUCCEEDED(wic->CreateEncoder(GUID_ContainerFormatPng, nullptr,
                                         encoder.ReleaseAndGetAddressOf())) &&
            SUCCEEDED(encoder->Initialize(stream.Get(), WICBitmapEncoderNoCache)) &&
            SUCCEEDED(encoder->CreateNewFrame(frame.ReleaseAndGetAddressOf(), nullptr)) &&
            SUCCEEDED(frame->Initialize(nullptr)) &&
            SUCCEEDED(frame->SetSize(width, height))) {
            WICPixelFormatGUID format = GUID_WICPixelFormat32bppBGRA;
            if (SUCCEEDED(frame->SetPixelFormat(&format))) {
                const UINT stride = width * 4u;
                if (IsEqualGUID(format, GUID_WICPixelFormat32bppBGRA)) {
                    if (SUCCEEDED(frame->WritePixels(height, stride, static_cast<UINT>(total_bytes),
                                                     const_cast<BYTE*>(bgra))) &&
                        SUCCEEDED(frame->Commit()) &&
                        SUCCEEDED(encoder->Commit())) {
                        ok = true;
                    }
                } else {
                    ComPtr<IWICBitmap> src_bmp;
                    ComPtr<IWICFormatConverter> converter;
                    if (SUCCEEDED(wic->CreateBitmapFromMemory(
                            width, height, GUID_WICPixelFormat32bppBGRA, stride,
                            static_cast<UINT>(total_bytes), const_cast<BYTE*>(bgra),
                            src_bmp.ReleaseAndGetAddressOf())) &&
                        SUCCEEDED(wic->CreateFormatConverter(converter.ReleaseAndGetAddressOf())) &&
                        SUCCEEDED(converter->Initialize(src_bmp.Get(), format,
                                                        WICBitmapDitherTypeNone, nullptr, 0.0,
                                                        WICBitmapPaletteTypeCustom)) &&
                        SUCCEEDED(frame->WriteSource(converter.Get(), nullptr)) &&
                        SUCCEEDED(frame->Commit()) &&
                        SUCCEEDED(encoder->Commit())) {
                        ok = true;
                    }
                }
            }
        }
    }
    if (SUCCEEDED(co))
        CoUninitialize();
    return ok;
}

float ViceHookRaster::measure_text_width(std::string_view utf8, float size,
                                         float viewport_w, float viewport_h, int font) noexcept
{
    if (utf8.empty() || !std::isfinite(size) || size <= 0.0f || size > 1.0e6f ||
        !std::isfinite(viewport_w) || !std::isfinite(viewport_h) ||
        viewport_w < 1.0f || viewport_h < 1.0f) {
        return 0.0f;
    }
    try {
        const int n = MultiByteToWideChar(
            CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), nullptr, 0);
        if (n <= 0)
            return 0.0f;
        std::wstring wide(static_cast<std::size_t>(n), L'\0');
        MultiByteToWideChar(
            CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), wide.data(), n);

        const ComPtr<IDWriteFactory> dw = shared_dwrite();
        if (!dw)
            return 0.0f;
        const float px = std::max(6.0f, size * viewport_h);
        const ResolvedFont face = resolve_font(font);
        ComPtr<IDWriteTextFormat> fmt;
        if (FAILED(dw->CreateTextFormat(face.family.c_str(), face.collection.Get(), face.weight, face.style,
                                        face.stretch, px, L"en-us", &fmt))) {
            return 0.0f;
        }
        (void)fmt->SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        ComPtr<IDWriteTextLayout> layout;
        if (FAILED(dw->CreateTextLayout(wide.c_str(), static_cast<UINT32>(wide.size()), fmt.Get(),
                                        1.0e6f, px * 2.0f, &layout))) {
            return 0.0f;
        }
        DWRITE_TEXT_METRICS metrics{};
        if (FAILED(layout->GetMetrics(&metrics)))
            return 0.0f;
        const float width = metrics.widthIncludingTrailingWhitespace / viewport_w;
        return std::isfinite(width) && width > 0.0f ? width : 0.0f;
    } catch (...) {
        return 0.0f;
    }
}

float ViceHookRaster::measure_text_height(std::string_view utf8, float size,
                                          float viewport_w, float viewport_h, int font) noexcept
{
    if (utf8.empty() || !std::isfinite(size) || size <= 0.0f || size > 1.0e6f ||
        !std::isfinite(viewport_w) || !std::isfinite(viewport_h) ||
        viewport_w < 1.0f || viewport_h < 1.0f) {
        return 0.0f;
    }
    try {
        const int n = MultiByteToWideChar(
            CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), nullptr, 0);
        if (n <= 0)
            return 0.0f;
        std::wstring wide(static_cast<std::size_t>(n), L'\0');
        MultiByteToWideChar(
            CP_UTF8, 0, utf8.data(), static_cast<int>(utf8.size()), wide.data(), n);

        const ComPtr<IDWriteFactory> dw = shared_dwrite();
        if (!dw)
            return 0.0f;
        const float px = std::max(6.0f, size * viewport_h);
        const ResolvedFont face = resolve_font(font);
        ComPtr<IDWriteTextFormat> fmt;
        if (FAILED(dw->CreateTextFormat(face.family.c_str(), face.collection.Get(), face.weight, face.style,
                                        face.stretch, px, L"en-us", &fmt))) {
            return 0.0f;
        }
        (void)fmt->SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        ComPtr<IDWriteTextLayout> layout;
        if (FAILED(dw->CreateTextLayout(wide.c_str(), static_cast<UINT32>(wide.size()), fmt.Get(),
                                        1.0e6f, 1.0e6f, &layout))) {
            return 0.0f;
        }
        DWRITE_TEXT_METRICS metrics{};
        if (FAILED(layout->GetMetrics(&metrics)))
            return 0.0f;
        const float height = metrics.height / viewport_h;
        return std::isfinite(height) && height > 0.0f ? height : 0.0f;
    } catch (...) {
        return 0.0f;
    }
}

} // namespace vise::compat
