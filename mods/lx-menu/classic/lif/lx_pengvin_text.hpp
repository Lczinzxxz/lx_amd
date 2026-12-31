#pragma once

#include <wincodec.h>
#include <wrl/client.h>

#include <algorithm>
#include <string>
#include <unordered_map>

namespace lxtext {
using Microsoft::WRL::ComPtr;

struct Glyphs {
    int32_t texture = -1;
    int width = 0;
    int height = 0;
    uint64_t used = 0;
};

struct TextBitmap {
    HDC dc = CreateCompatibleDC(nullptr);
    HFONT font = nullptr;
    HBITMAP bitmap = nullptr;
    HGDIOBJ oldFont = nullptr;
    HGDIOBJ oldBitmap = nullptr;
    ~TextBitmap() {
        if (oldBitmap) SelectObject(dc, oldBitmap);
        if (oldFont) SelectObject(dc, oldFont);
        if (bitmap) DeleteObject(bitmap);
        if (font) DeleteObject(font);
        if (dc) DeleteDC(dc);
    }
};

inline int32_t upload(const pengvin_draw2d_api_t& draw, BYTE* pixels, UINT w, UINT h) {
    struct ComScope {
        HRESULT status = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        ~ComScope() { if (SUCCEEDED(status)) CoUninitialize(); }
    } com;
    if (FAILED(com.status) && com.status != RPC_E_CHANGED_MODE) return -1;
    ComPtr<IWICImagingFactory> factory;
    ComPtr<IWICBitmapEncoder> encoder;
    ComPtr<IWICBitmapFrameEncode> frame;
    ComPtr<IStream> stream;
    if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                IID_PPV_ARGS(factory.GetAddressOf()))) ||
        FAILED(CreateStreamOnHGlobal(nullptr, TRUE, stream.GetAddressOf())) ||
        FAILED(factory->CreateEncoder(GUID_ContainerFormatPng, nullptr, encoder.GetAddressOf())) ||
        FAILED(encoder->Initialize(stream.Get(), WICBitmapEncoderNoCache)) ||
        FAILED(encoder->CreateNewFrame(frame.GetAddressOf(), nullptr)) ||
        FAILED(frame->Initialize(nullptr)) || FAILED(frame->SetSize(w, h))) return -1;
    auto format = GUID_WICPixelFormat32bppBGRA;
    if (FAILED(frame->SetPixelFormat(&format)) || !IsEqualGUID(format, GUID_WICPixelFormat32bppBGRA) ||
        FAILED(frame->WritePixels(h, 4 * w, 4 * w * h, pixels)) ||
        FAILED(frame->Commit()) || FAILED(encoder->Commit())) return -1;

    HGLOBAL block = nullptr;
    STATSTG info{};
    if (FAILED(GetHGlobalFromStream(stream.Get(), &block)) || FAILED(stream->Stat(&info, STATFLAG_NONAME))) return -1;
    auto* bytes = static_cast<const uint8_t*>(GlobalLock(block));
    if (!bytes) return -1;
    const auto id = draw.create_texture_memory(draw.ctx, bytes, static_cast<size_t>(info.cbSize.QuadPart));
    GlobalUnlock(block);
    return id;
}

inline Glyphs rasterize(const pengvin_draw2d_api_t& draw, const std::string& label, int px, uint32_t rgba, int style) {
    if (label.empty() || label.size() > 1024) return {};
    const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, label.data(), int(label.size()), nullptr, 0);
    if (!length) return {};
    std::wstring text(length, L'\0');
    MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, label.data(), int(label.size()), text.data(), length);

    TextBitmap mask;
    if (!mask.dc) return {};
    mask.font = CreateFontW(-px, 0, 0, 0, style ? FW_BOLD : FW_NORMAL, FALSE, FALSE, FALSE,
        DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, DEFAULT_PITCH,
        style == 2 ? L"Bahnschrift" : L"Segoe UI");
    if (!mask.font) return {};
    mask.oldFont = SelectObject(mask.dc, mask.font);
    SIZE measured{};
    if (!GetTextExtentPoint32W(mask.dc, text.data(), length, &measured) || measured.cx <= 0 || measured.cy <= 0 ||
        measured.cx > 4096 || measured.cy > 192) return {};

    BITMAPINFO bitmap{};
    bitmap.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bitmap.bmiHeader.biWidth = measured.cx;
    bitmap.bmiHeader.biHeight = -measured.cy;
    bitmap.bmiHeader.biPlanes = 1;
    bitmap.bmiHeader.biBitCount = 32;
    bitmap.bmiHeader.biCompression = BI_RGB;
    void* buffer = nullptr;
    mask.bitmap = CreateDIBSection(mask.dc, &bitmap, DIB_RGB_COLORS, &buffer, nullptr, 0);
    if (!mask.bitmap || !buffer) return {};
    mask.oldBitmap = SelectObject(mask.dc, mask.bitmap);
    SetTextColor(mask.dc, RGB(255, 255, 255));
    SetBkColor(mask.dc, RGB(0, 0, 0));
    RECT bounds{0, 0, measured.cx, measured.cy};
    if (!ExtTextOutW(mask.dc, 0, 0, ETO_OPAQUE, &bounds, text.data(), length, nullptr)) return {};
    GdiFlush();

    auto* pixels = static_cast<BYTE*>(buffer);
    const size_t bytes = size_t(measured.cx) * size_t(measured.cy) * 4;
    for (size_t i = 0; i < bytes; i += 4) {
        const auto alpha = std::max({pixels[i], pixels[i + 1], pixels[i + 2]});
        pixels[i] = BYTE(rgba >> 8);
        pixels[i + 1] = BYTE(rgba >> 16);
        pixels[i + 2] = BYTE(rgba >> 24);
        pixels[i + 3] = BYTE((uint32_t(alpha) * (rgba & 255u)) / 255u);
    }
    return {upload(draw, pixels, UINT(measured.cx), UINT(measured.cy)), measured.cx, measured.cy, 0};
}

class FontCache {
    std::unordered_map<std::string, Glyphs> rows;
    uint64_t clock = 0;

public:
    bool paint(const pengvin_draw2d_api_t& draw, const char* label, float x, float y, float height,
               uint32_t rgba, int align, int style) {
        const auto px = std::clamp(int(height + 0.5f), 7, 120);
        const std::string key = std::to_string(px) + "/" + std::to_string(rgba) + "/" + std::to_string(style) + "/" + label;
        auto found = rows.find(key);
        if (found == rows.end()) {
            constexpr size_t capacity = 160;
            if (rows.size() >= capacity) {
                const auto oldest = std::min_element(rows.begin(), rows.end(), [](const auto& a, const auto& b) {
                    return a.second.used < b.second.used;
                });
                if (oldest->second.texture >= 0) draw.release_texture(draw.ctx, oldest->second.texture);
                rows.erase(oldest);
            }
            found = rows.emplace(key, rasterize(draw, label, px, rgba, style)).first;
        }
        auto& row = found->second;
        row.used = ++clock;
        if (row.texture < 0) return false;
        const float width = float(row.width);
        if (align == 1) x -= width / 2;
        else if (align == 2) x -= width;
        draw.draw_image(draw.ctx, row.texture, x, y, width, float(row.height), 1);
        return true;
    }
};
}  // namespace lxtext
