// SPDX-License-Identifier: GPL-3.0-or-later
// Spotify through Windows' own media controls (what the keyboard's media keys and the volume flyout use), in the
// place of MPRIS on Linux.
#include "com.h"
#include "../mpris.h"
#include "../controller.h"
#include <tlhelp32.h>
#include <algorithm>
#include <cctype>
#include <map>
#include <memory>

namespace radio {
uint64_t monotonicNs() noexcept {
    static const uint64_t rate=[]{ LARGE_INTEGER f; QueryPerformanceFrequency(&f); return uint64_t(f.QuadPart); }();
    LARGE_INTEGER t; QueryPerformanceCounter(&t);
    const auto ticks=uint64_t(t.QuadPart);
    return ticks/rate*1000000000ull + ticks%rate*1000000000ull/rate;
}
namespace {
using namespace ABI::Windows::Foundation;
using Manager=Control::IGlobalSystemMediaTransportControlsSessionManager;
using Session=Control::IGlobalSystemMediaTransportControlsSession;
struct State { Apartment apartment; ComPtr<Manager> manager; uint64_t looked{}; };
// One runtime, one worker: `claimed` in runtime.cpp allows no second.
thread_local std::unique_ptr<State> state;

bool spotify(std::string name) {
    std::transform(name.begin(),name.end(),name.begin(),[](unsigned char c){return char(std::tolower(c));});
    // "Spotify.exe" of the installer, "SpotifyAB.SpotifyMusic_...!Spotify" of the Store.
    return name.starts_with("spotify");
}
template<class Each> void sessions(Manager *manager, Each each) {
    ComPtr<Collections::IVectorView<Control::GlobalSystemMediaTransportControlsSession*>> list; unsigned count{};
    if (FAILED(manager->GetSessions(&list)) || FAILED(list->get_Size(&count))) throw std::runtime_error("Windows media controls are gone");
    for (unsigned i=0;i<count;++i) {
        ComPtr<Session> one; Text id;
        if (SUCCEEDED(list->GetAt(i,&one)) && one && SUCCEEDED(one->get_SourceAppUserModelId(&id.text)) && spotify(id.utf8()))
            if (each(one,id.utf8())) return;
    }
}
// Spotify runs as several processes of one name: the one none of the others started.
uint32_t mainProcess() {
    std::map<uint32_t,uint32_t> all;
    const HANDLE shot=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0);
    if (shot==INVALID_HANDLE_VALUE) return 0;
    PROCESSENTRY32W entry{}; entry.dwSize=sizeof entry;
    for (BOOL more=Process32FirstW(shot,&entry);more;more=Process32NextW(shot,&entry))
        if (!_wcsicmp(entry.szExeFile,L"Spotify.exe")) all[entry.th32ProcessID]=entry.th32ParentProcessID;
    CloseHandle(shot);
    for (const auto& [pid,parent]:all) if (!all.contains(parent)) return pid;
    return 0;
}
std::string app(const std::string& owner) { return owner.substr(0,owner.rfind('#')); }
}
ComPtr<Manager> mediaManager() {
    ComPtr<Control::IGlobalSystemMediaTransportControlsSessionManagerStatics> statics;
    HSTRING_HEADER header; HSTRING name{};
    const wchar_t type[]=L"Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager";
    WindowsCreateStringReference(type,UINT32(std::size(type)-1),&header,&name);
    ComPtr<IAsyncOperation<Control::GlobalSystemMediaTransportControlsSessionManager*>> asked;
    ComPtr<Manager> manager;
    if (FAILED(RoGetActivationFactory(name,IID_PPV_ARGS(&statics))) || FAILED(statics->RequestAsync(&asked)) ||
        !finished(asked.Get(),2000) || FAILED(asked->GetResults(&manager)) || !manager)
        throw std::runtime_error("Windows media controls do not answer");
    return manager;
}
ComPtr<Session> spotifySession(Manager *manager, const std::string& id) {
    ComPtr<Session> found;
    sessions(manager,[&](const auto& one,const std::string& name) { if (id.empty() || name==id) found=one; return bool(found); });
    return found;
}
ComPtr<Control::IGlobalSystemMediaTransportControlsSessionMediaProperties> mediaProperties(Session *session) {
    ComPtr<IAsyncOperation<Control::GlobalSystemMediaTransportControlsSessionMediaProperties*>> asked;
    ComPtr<Control::IGlobalSystemMediaTransportControlsSessionMediaProperties> properties;
    if (FAILED(session->TryGetMediaPropertiesAsync(&asked)) || !finished(asked.Get(),500) || FAILED(asked->GetResults(&properties))) return {};
    return properties;
}
std::string trackName(Control::IGlobalSystemMediaTransportControlsSessionMediaProperties *properties) {
    Text title,artist,album;
    properties->get_Title(&title.text); properties->get_Artist(&artist.text); properties->get_AlbumTitle(&album.text);
    return title.utf8()+"\n"+artist.utf8()+"\n"+album.utf8();
}
Mpris::Mpris() { state=std::make_unique<State>(); state->manager=mediaManager(); }
Mpris::~Mpris() { state.reset(); }
std::vector<std::string> Mpris::players() {
    std::vector<std::string> names;
    sessions(state->manager.Get(),[&](const auto&,const std::string& name) {
        if (std::find(names.begin(),names.end(),name)==names.end()) names.push_back(name);
        return false;
    });
    return names;
}
// The process is part of the name, so that a Spotify started again counts as another one.
std::string Mpris::owner(const std::string& player) { return player+"#"+std::to_string(mainProcess()); }
uint32_t Mpris::pid(const std::string& owner) { return uint32_t(std::strtoul(owner.c_str()+owner.rfind('#')+1,nullptr,10)); }
bool Mpris::changed() {
    const auto now=monotonicNs();
    if (now-state->looked<250000000ull) return false;
    state->looked=now; return true;
}
Track Mpris::read(const std::string& player) {
    Track track;
    const auto session=spotifySession(state->manager.Get(),app(player));
    if (!session) return track;
    ComPtr<Control::IGlobalSystemMediaTransportControlsSessionPlaybackInfo> info;
    ComPtr<Control::IGlobalSystemMediaTransportControlsSessionPlaybackControls> can;
    if (SUCCEEDED(session->GetPlaybackInfo(&info)) && info) {
        Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus status{};
        info->get_PlaybackStatus(&status);
        track.status=status==Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus_Playing ? "Playing" :
            status==Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus_Paused ? "Paused" : "Stopped";
        if (SUCCEEDED(info->get_Controls(&can)) && can) {
            const auto may=[&](auto ask) { boolean yes{}; return SUCCEEDED((can.Get()->*ask)(&yes)) && yes; };
            using Can=Control::IGlobalSystemMediaTransportControlsSessionPlaybackControls;
            // Windows names only what makes sense now: "play" while paused, "pause" while playing.
            const bool toggle=may(&Can::get_IsPlayPauseToggleEnabled);
            track.next=may(&Can::get_IsNextEnabled); track.previous=may(&Can::get_IsPreviousEnabled);
            track.play=toggle || may(&Can::get_IsPlayEnabled); track.pause=toggle || may(&Can::get_IsPauseEnabled);
            track.control=true;
        }
    }
    if (const auto properties=mediaProperties(session.Get())) {
        Text title,artist;
        properties->get_Title(&title.text); properties->get_Artist(&artist.text);
        track.title=title.utf8(); track.artist=artist.utf8();
        track.id=trackName(properties.Get());
        track.artwork=track.id;
    }
    return track;
}
bool Mpris::command(const std::string& player, const std::string& method) {
    const auto now=read(player);
    if (!((method=="Next" && now.next) || (method=="Previous" && now.previous) ||
          (method=="Play" && now.play) || (method=="Pause" && now.pause))) return false;
    const auto session=spotifySession(state->manager.Get(),app(player));
    if (!session) return false;
    ComPtr<IAsyncOperation<bool>> asked; boolean done{};
    const HRESULT sent=method=="Next" ? session->TrySkipNextAsync(&asked) : method=="Previous" ? session->TrySkipPreviousAsync(&asked) :
        method=="Play" ? session->TryPlayAsync(&asked) : session->TryPauseAsync(&asked);
    return SUCCEEDED(sent) && finished(asked.Get(),500) && SUCCEEDED(asked->GetResults(&done)) && done;
}
}
