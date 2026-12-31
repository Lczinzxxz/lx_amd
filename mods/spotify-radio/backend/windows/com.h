// SPDX-License-Identifier: GPL-3.0-or-later
// What the Windows files of the backend share: strings and the results of asynchronous calls.
#pragma once
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <asyncinfo.h>
#include <roapi.h>
#include <winstring.h>
#include <wrl/client.h>
#include <windows.foundation.h>
#include <windows.media.control.h>
#include <stdexcept>
#include <string>
namespace radio {
using Microsoft::WRL::ComPtr;
namespace Control = ABI::Windows::Media::Control;

/// This thread may call WinRT and COM while the object lives.
struct Apartment {
    HRESULT made = RoInitialize(RO_INIT_MULTITHREADED);
    ~Apartment() { if (SUCCEEDED(made)) RoUninitialize(); }
};
struct Text {
    HSTRING text{};
    ~Text() { WindowsDeleteString(text); }
    std::string utf8() const {
        UINT32 n{}; const wchar_t *w=WindowsGetStringRawBuffer(text,&n);
        if (!n) return {};
        std::string s(WideCharToMultiByte(CP_UTF8,0,w,int(n),nullptr,0,nullptr,nullptr),0);
        WideCharToMultiByte(CP_UTF8,0,w,int(n),s.data(),int(s.size()),nullptr,nullptr);
        return s;
    }
};
/// Waits at most `ms` for an asynchronous call; whether it finished well.
template<class Operation> bool finished(Operation *operation, unsigned ms) {
    ComPtr<IAsyncInfo> info;
    if (!operation || FAILED(operation->QueryInterface(IID_PPV_ARGS(&info)))) return false;
    AsyncStatus status{};
    for (const auto end=GetTickCount64()+ms;;) {
        if (FAILED(info->get_Status(&status))) return false;
        if (status!=AsyncStatus::Started) return status==AsyncStatus::Completed;
        if (GetTickCount64()>=end) { info->Cancel(); return false; }
        Sleep(1);
    }
}
ComPtr<Control::IGlobalSystemMediaTransportControlsSessionManager> mediaManager();
/// Spotify's own session, whose app is `id`; the first of them when `id` is empty.
ComPtr<Control::IGlobalSystemMediaTransportControlsSession> spotifySession(
    Control::IGlobalSystemMediaTransportControlsSessionManager *manager, const std::string& id);
ComPtr<Control::IGlobalSystemMediaTransportControlsSessionMediaProperties> mediaProperties(
    Control::IGlobalSystemMediaTransportControlsSession *session);
/// The name a track has here: Windows gives none.
std::string trackName(Control::IGlobalSystemMediaTransportControlsSessionMediaProperties *properties);
}
