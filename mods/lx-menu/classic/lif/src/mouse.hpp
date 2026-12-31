// larping menu - the mouse while the menu is open.
//
// LarpCity captures the mouse itself (looked up in its source): it clips the cursor to 1x1 pixel at the centre
// of the client area and hides it (ShowCursor, per thread, on the window thread), turns the camera with raw
// mouse input (WM_INPUT) and reads the buttons and the wheel from the window's messages (left = RT, right = LT).
// The clip is put back only on WM_SIZE / WM_MOVE / WM_SETFOCUS / WM_ACTIVATE.
//
// So, with the menu open, the game window's procedure is wrapped: mouse WM_INPUT, buttons and wheel stop there
// (the camera holds still and nothing is shot or aimed), the cursor is shown and freed, and clicks go to the menu.
// The keyboard is left alone, so you can still walk. Closing the menu hides the cursor and puts the clip back.
#pragma once

namespace mouse {

constexpr UINT WM_LARPING_OPEN = WM_APP + 0x4C1;
constexpr UINT WM_LARPING_CLOSE = WM_APP + 0x4C2;

inline HWND g_wnd;
inline WNDPROC g_old;
inline volatile LONG g_capture;  // menu open
inline volatile LONG g_down, g_up, g_wheel, g_rdown;
inline volatile LONG g_held;
// Window thread only:
inline int g_shown;  // ShowCursor(TRUE) calls to undo
inline RECT g_clip;
inline bool g_hadClip;

inline bool isMouseInput(LPARAM l) {
    RAWINPUTHEADER hdr;
    UINT sz = sizeof(hdr);
    if (GetRawInputData(reinterpret_cast<HRAWINPUT>(l), RID_HEADER, &hdr, &sz, sizeof(RAWINPUTHEADER)) == UINT(-1))
        return false;
    return hdr.dwType == RIM_TYPEMOUSE;
}

inline void showCursor() {
    // ShowCursor counts per thread; this runs on the window thread, where the game hid it.
    for (int i = 0; i < 20; ++i) {
        int c = ShowCursor(TRUE);
        ++g_shown;
        if (c >= 0) break;
    }
}

inline void freeCursor() {
    ClipCursor(nullptr);
}

inline LRESULT CALLBACK proc(HWND h, UINT m, WPARAM w, LPARAM l) {
    if (m == WM_LARPING_OPEN) {
        RECT r;
        g_hadClip = GetClipCursor(&r) != FALSE;
        RECT screen = {GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), 0, 0};
        screen.right = screen.left + GetSystemMetrics(SM_CXVIRTUALSCREEN);
        screen.bottom = screen.top + GetSystemMetrics(SM_CYVIRTUALSCREEN);
        // Only a real clip (smaller than the desktop) is put back later.
        g_hadClip = g_hadClip && (r.left > screen.left || r.top > screen.top || r.right < screen.right || r.bottom < screen.bottom);
        g_clip = r;
        freeCursor();
        showCursor();
        SetCursor(LoadCursor(nullptr, IDC_ARROW));
        return 0;
    }
    if (m == WM_LARPING_CLOSE) {
        for (; g_shown > 0; --g_shown) ShowCursor(FALSE);
        if (g_hadClip) {
            ClipCursor(&g_clip);
            SetCursorPos((g_clip.left + g_clip.right) / 2, (g_clip.top + g_clip.bottom) / 2);
        }
        g_hadClip = false;
        return 0;
    }
    if (g_capture) {
        switch (m) {
            case WM_INPUT:
                if (isMouseInput(l)) return DefWindowProcW(h, m, w, l);  // the camera doesn't see it
                break;
            case WM_LBUTTONDOWN:
            case WM_LBUTTONDBLCLK:
                InterlockedIncrement(&g_down);
                InterlockedExchange(&g_held, 1);
                return 0;
            case WM_LBUTTONUP:
                InterlockedIncrement(&g_up);
                InterlockedExchange(&g_held, 0);
                return 0;
            case WM_RBUTTONDOWN:
            case WM_RBUTTONDBLCLK:
                InterlockedIncrement(&g_rdown);
                return 0;
            case WM_RBUTTONUP:
            case WM_MBUTTONDOWN:
            case WM_MBUTTONUP:
            case WM_MBUTTONDBLCLK:
                return 0;
            case WM_XBUTTONDOWN:
            case WM_XBUTTONUP:
            case WM_XBUTTONDBLCLK:
                return TRUE;
            case WM_MOUSEWHEEL:
                InterlockedAdd(&g_wheel, GET_WHEEL_DELTA_WPARAM(w));
                return 0;
            case WM_SETCURSOR:
                if (LOWORD(l) == HTCLIENT) {
                    SetCursor(LoadCursor(nullptr, IDC_ARROW));
                    return TRUE;
                }
                break;
            default:
                break;
        }
    }
    LRESULT r = CallWindowProcW(g_old, h, m, w, l);
    if (g_capture && (m == WM_SIZE || m == WM_MOVE || m == WM_SETFOCUS || m == WM_ACTIVATE || m == WM_ACTIVATEAPP)) {
        freeCursor();  // the game clipped it again
        showCursor();
    }
    return r;
}

// From the script thread: wrap the game window's procedure once (and again if the window changes).
inline void install(HWND wnd) {
    if (!wnd || wnd == g_wnd) return;
    if (g_wnd && g_old && reinterpret_cast<WNDPROC>(GetWindowLongPtrW(g_wnd, GWLP_WNDPROC)) == proc)
        SetWindowLongPtrW(g_wnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(g_old));
    g_old = reinterpret_cast<WNDPROC>(SetWindowLongPtrW(wnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(proc)));
    g_wnd = g_old ? wnd : nullptr;
}

inline void uninstall() {
    if (g_wnd && g_old && reinterpret_cast<WNDPROC>(GetWindowLongPtrW(g_wnd, GWLP_WNDPROC)) == proc)
        SetWindowLongPtrW(g_wnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(g_old));
    g_wnd = nullptr;
}

inline void setCapture(bool on) {
    if (!g_wnd) return;
    if (InterlockedExchange(&g_capture, on ? 1 : 0) == LONG(on)) return;
    InterlockedExchange(&g_held, 0);
    PostMessageW(g_wnd, on ? WM_LARPING_OPEN : WM_LARPING_CLOSE, 0, 0);
}

// The cursor in client pixels (the overlay draws in the same space).
inline bool pos(float* x, float* y) {
    POINT p;
    if (!g_wnd || !GetCursorPos(&p) || !ScreenToClient(g_wnd, &p)) return false;
    *x = float(p.x);
    *y = float(p.y);
    return true;
}

}  // namespace mouse
