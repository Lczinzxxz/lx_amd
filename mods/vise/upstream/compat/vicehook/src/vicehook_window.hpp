#pragma once

#include <windows.h>
#include <wincodec.h>

#include <cstdint>
#include <cwchar>

namespace vise::compat {

// Owned and pumped exclusively by the raster thread. The WIC render target is
// already in the premultiplied BGRA format UpdateLayeredWindow expects.
class ViceHookWindow {
public:
    struct Target {
        HWND owner{};
        POINT origin{};
        SIZE size{};
    };

    static Target game_client(HWND foreground) noexcept
    {
        DWORD pid = 0;
        wchar_t name[64]{};
        RECT rect{};
        POINT origin{};
        if (!foreground || !GetWindowThreadProcessId(foreground, &pid) || pid != GetCurrentProcessId() ||
            !IsWindowVisible(foreground) || IsIconic(foreground) ||
            !GetClassNameW(foreground, name, 64) || std::wcscmp(name, L"sgaWindowClass") != 0 ||
            !GetClientRect(foreground, &rect) || !ClientToScreen(foreground, &origin) ||
            rect.right <= 0 || rect.bottom <= 0 || rect.right > 8192 || rect.bottom > 8192 ||
            static_cast<int64_t>(rect.right) * rect.bottom > 40 * 1024 * 1024)
            return {};
        return {foreground, origin, {rect.right, rect.bottom}};
    }

    ViceHookWindow() = default;
    ViceHookWindow(const ViceHookWindow&) = delete;
    ViceHookWindow& operator=(const ViceHookWindow&) = delete;
    ~ViceHookWindow()
    {
        close();
        if (atom_)
            UnregisterClassW(kClass, instance_);
    }

    void close() noexcept
    {
        if (hwnd_)
            DestroyWindow(hwnd_);
        if (dc_)
            DeleteDC(dc_);
        if (dib_)
            DeleteObject(dib_);
        hwnd_ = nullptr;
        dc_ = nullptr;
        dib_ = nullptr;
        bits_ = nullptr;
    }

    bool matches(const Target& target) noexcept
    {
        if (!hwnd_)
            return false;
        MSG msg{};
        while (PeekMessageW(&msg, hwnd_, 0, 0, PM_REMOVE))
            DispatchMessageW(&msg);
        return IsWindowVisible(hwnd_) && GetWindow(hwnd_, GW_OWNER) == target.owner &&
               target.origin.x == current_.origin.x && target.origin.y == current_.origin.y &&
               target.size.cx == current_.size.cx && target.size.cy == current_.size.cy;
    }

    bool present(Target target, IWICBitmap* picture) noexcept
    {
        if (!target.owner || !picture)
            return false;
        if (!hwnd_ || GetWindow(hwnd_, GW_OWNER) != target.owner ||
            target.size.cx != current_.size.cx || target.size.cy != current_.size.cy) {
            close();
            if (!create(target)) {
                close();
                return false;
            }
        }
        const UINT stride = static_cast<UINT>(target.size.cx) * 4u;
        POINT src{};
        BLENDFUNCTION blend{AC_SRC_OVER, 0, 255, AC_SRC_ALPHA};
        if (FAILED(picture->CopyPixels(nullptr, stride, stride * static_cast<UINT>(target.size.cy),
                                       static_cast<BYTE*>(bits_))) ||
            !UpdateLayeredWindow(hwnd_, nullptr, &target.origin, &target.size, dc_, &src, 0, &blend, ULW_ALPHA)) {
            close();
            return false;
        }
        current_ = target;
        if (!IsWindowVisible(hwnd_))
            ShowWindow(hwnd_, SW_SHOWNOACTIVATE);
        return IsWindowVisible(hwnd_) != FALSE;
    }

private:
    bool create(const Target& target) noexcept
    {
        if (!atom_) {
            WNDCLASSW wc{};
            wc.hInstance = instance_;
            wc.lpfnWndProc = DefWindowProcW;
            wc.lpszClassName = kClass;
            atom_ = RegisterClassW(&wc);
            if (!atom_)
                return false;
        }
        hwnd_ = CreateWindowExW(WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                                kClass, L"", WS_POPUP, target.origin.x, target.origin.y,
                                target.size.cx, target.size.cy, target.owner, nullptr, instance_, nullptr);
        if (!hwnd_)
            return false;
        BITMAPINFO info{};
        info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        info.bmiHeader.biWidth = target.size.cx;
        info.bmiHeader.biHeight = -target.size.cy;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        dc_ = CreateCompatibleDC(nullptr);
        dib_ = CreateDIBSection(dc_, &info, DIB_RGB_COLORS, &bits_, nullptr, 0);
        return dc_ && dib_ && bits_ && SelectObject(dc_, dib_);
    }

    static constexpr wchar_t kClass[] = L"ViceHookOverlay";
    HINSTANCE instance_ = GetModuleHandleW(nullptr);
    ATOM atom_{};
    HWND hwnd_{};
    HDC dc_{};
    HBITMAP dib_{};
    void* bits_{};
    Target current_{};
};

} // namespace vise::compat
