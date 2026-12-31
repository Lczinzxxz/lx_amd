// SPDX-License-Identifier: GPL-3.0-or-later
// Spotify's sound on Windows, in the place of PipeWire on Linux. Windows (10 2004 and later) hands a program the
// sound of one other program and its children; Spotify itself is turned down in Windows' mixer meanwhile, so that
// only the car radio is heard, and what is captured is turned up by as much. Its own volume comes back at the end;
// a file keeps it for the next start in case the game ends without one.
#include "com.h"
#include "../pipewire_audio.h"
#include "../queue.h"
#include "SpatialProcessor.h"
#include <audioclient.h>
#include <audioclientactivationparams.h>
#include <audiopolicy.h>
#include <mmdeviceapi.h>
#include <tlhelp32.h>
#include <wrl/implements.h>
#include <wrl/ftm.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <fstream>
#include <map>
#include <mutex>
#include <set>
#include <thread>
#include <vector>

namespace radio {
namespace {
constexpr uint32_t rate=48000;
// -60 dB: not heard, and 32-bit samples keep all of the sound.
constexpr float turnedDown=0.001f;
bool isDown(float volume) { return std::abs(volume-turnedDown)<turnedDown*.1f; }

struct Handle {
    HANDLE handle{};
    ~Handle() { if (handle) CloseHandle(handle); }
};
struct Activated : Microsoft::WRL::RuntimeClass<Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>,
        Microsoft::WRL::FtmBase, IActivateAudioInterfaceCompletionHandler> {
    Handle done{CreateEventW(nullptr,TRUE,FALSE,nullptr)};
    STDMETHODIMP ActivateCompleted(IActivateAudioInterfaceAsyncOperation *) override { SetEvent(done.handle); return S_OK; }
};
ComPtr<IAudioClient> soundOf(uint32_t pid) {
    AUDIOCLIENT_ACTIVATION_PARAMS params{};
    params.ActivationType=AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
    params.ProcessLoopbackParams.TargetProcessId=pid;
    params.ProcessLoopbackParams.ProcessLoopbackMode=PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE;
    PROPVARIANT value{}; value.vt=VT_BLOB;
    value.blob.cbSize=sizeof params; value.blob.pBlobData=reinterpret_cast<BYTE*>(&params);
    const auto handler=Microsoft::WRL::Make<Activated>();
    ComPtr<IActivateAudioInterfaceAsyncOperation> asked; ComPtr<IUnknown> made; ComPtr<IAudioClient> client;
    HRESULT result=E_FAIL;
    if (!handler || FAILED(ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,__uuidof(IAudioClient),&value,handler.Get(),&asked)) ||
        WaitForSingleObject(handler->done.handle,2000)!=WAIT_OBJECT_0 ||
        FAILED(asked->GetActivateResult(&result,&made)) || FAILED(result) || FAILED(made.As(&client)))
        throw std::runtime_error("Windows cannot capture Spotify's sound (needs Windows 10 2004 or later)");
    return client;
}
std::set<uint32_t> family(uint32_t root) {
    std::set<uint32_t> all{root};
    const HANDLE shot=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0);
    if (shot==INVALID_HANDLE_VALUE) return all;
    std::multimap<uint32_t,uint32_t> children;
    PROCESSENTRY32W entry{}; entry.dwSize=sizeof entry;
    for (BOOL more=Process32FirstW(shot,&entry);more;more=Process32NextW(shot,&entry)) children.emplace(entry.th32ParentProcessID,entry.th32ProcessID);
    CloseHandle(shot);
    std::vector<uint32_t> open{root};
    while (!open.empty()) {
        const auto parent=open.back(); open.pop_back();
        for (auto [i,end]=children.equal_range(parent);i!=end;++i) if (all.insert(i->second).second) open.push_back(i->second);
    }
    return all;
}
}
struct PipeWireAudio::Impl {
    AudioConfig config;
    sr_output output;
    const std::atomic<bool> *emergencyMute{}, *hostPaused{};
    Queue<MixState,128> states;
    MixState current;
    spotify_radio::SpatialProcessor dsp;
    std::array<short,8192*2> input{}, processed{};
    std::array<float,8192*2> samples{};
    std::atomic<uint64_t> captured{}, rendered{}, overruns{};
    std::atomic<bool> ready{}, broken{}, stop{}, hardMute{true};
    std::thread worker;
    uint32_t playing{};
    uint64_t looked{};
    unsigned turned{};
    struct Session { ComPtr<ISimpleAudioVolume> volume; float before{}; };
    std::map<std::wstring,Session> sessions;
    std::map<std::wstring,float> kept;

    Impl(const AudioConfig& c, sr_output out, const std::atomic<bool> *mute, const std::atomic<bool> *paused)
        : config(c), output(out), emergencyMute(mute), hostPaused(paused), dsp(c.spatial,rate) { load(); }
    ~Impl() {
        end();
        output.flush(output.context);
        // Spotify's own volume again. A session that is gone keeps its line for the next start.
        for (auto& [id,session]:sessions) {
            float now{};
            if (FAILED(session.volume->GetMasterVolume(&now))) continue;
            if (!isDown(now) || SUCCEEDED(session.volume->SetMasterVolume(session.before,nullptr))) kept.erase(id);
        }
        save();
    }
    void end() { stop.store(true); if (worker.joinable()) worker.join(); stop.store(false); ready.store(false); }

    std::filesystem::path file() const { return config.dataDir/"spotify-volume.txt"; }
    void load() {
        std::wifstream in(file()); std::wstring line;
        while (std::getline(in,line)) if (const auto at=line.find(L'\t'); at!=line.npos) {
            const float volume=std::wcstof(line.c_str(),nullptr);
            if (volume>=0 && volume<=1) kept[line.substr(at+1)]=volume;
        }
    }
    void save() const {
        std::error_code error;
        if (kept.empty()) { std::filesystem::remove(file(),error); return; }
        std::wofstream out(file(),std::ios::trunc);
        for (const auto& [id,volume]:kept) out << volume << L'\t' << id << L'\n';
    }
    // Turns Spotify's sessions down on every output device; how many there are.
    unsigned turnDown(uint32_t pid) {
        const auto all=family(pid); unsigned count{};
        ComPtr<IMMDeviceEnumerator> devices; ComPtr<IMMDeviceCollection> list; UINT many{};
        if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator),nullptr,CLSCTX_ALL,IID_PPV_ARGS(&devices))) ||
            FAILED(devices->EnumAudioEndpoints(eRender,DEVICE_STATE_ACTIVE,&list)) || FAILED(list->GetCount(&many)))
            throw std::runtime_error("Windows' sound devices do not answer");
        for (UINT i=0;i<many;++i) {
            ComPtr<IMMDevice> device; ComPtr<IAudioSessionManager2> manager; ComPtr<IAudioSessionEnumerator> each; int n{};
            if (FAILED(list->Item(i,&device)) || FAILED(device->Activate(__uuidof(IAudioSessionManager2),CLSCTX_ALL,nullptr,&manager)) ||
                FAILED(manager->GetSessionEnumerator(&each)) || FAILED(each->GetCount(&n))) continue;
            for (int k=0;k<n;++k) {
                ComPtr<IAudioSessionControl> control; ComPtr<IAudioSessionControl2> more; ComPtr<ISimpleAudioVolume> volume;
                DWORD owner{}; LPWSTR text{}; float now{};
                if (FAILED(each->GetSession(k,&control)) || FAILED(control.As(&more)) || FAILED(more->GetProcessId(&owner)) ||
                    !all.contains(owner) || FAILED(control.As(&volume)) || FAILED(volume->GetMasterVolume(&now)) ||
                    FAILED(more->GetSessionIdentifier(&text))) continue;
                const std::wstring id=text; CoTaskMemFree(text); ++count;
                if (isDown(now)) {
                    // Still down from a game that ended without giving it back.
                    if (!sessions.contains(id)) { const auto old=kept.find(id); sessions[id]={volume,old==kept.end() ? 1.f : old->second}; }
                    continue;
                }
                // New here, or its slider was moved: that is what comes back later.
                sessions[id]={volume,now};
                if (kept[id]!=now) { kept[id]=now; save(); }
                volume->SetMasterVolume(turnedDown,nullptr);
            }
        }
        return count;
    }
    void render(const float *source, uint32_t frames) noexcept {
        MixState next;
        while (states.pop(next)) current=next;
        const auto now=monotonicNs();
        const bool mute=current.hardMute || hardMute.load(std::memory_order_relaxed) ||
            (emergencyMute && emergencyMute->load(std::memory_order_relaxed)) ||
            (hostPaused && hostPaused->load(std::memory_order_relaxed)) ||
            !ready.load(std::memory_order_relaxed) || now<current.time || now-current.time>current.lifetime;
        if (mute) {
            output.flush(output.context);
            dsp=spotify_radio::SpatialProcessor(config.spatial,rate);
            return;
        }
        for (uint32_t offset=0; offset<frames;) {
            const auto count=std::min<uint32_t>(8192,frames-offset);
            for (uint32_t i=0;i<count*2;++i)
                input[i]=source ? short(std::clamp(source[offset*2+i]/turnedDown,-1.f,1.f)*32767.f) : short{};
            dsp.setRadioVolume(current.volume);
            if (!dsp.render(input.data(),processed.data(),count,current.gain,current.mode))
                std::fill_n(processed.data(),count*2,short{});
            for (uint32_t i=0;i<count*2;++i) samples[i]=processed[i]/32768.f;
            const auto written=std::min<size_t>(count*2,output.write(output.context,samples.data(),count*2));
            rendered.fetch_add(written/2,std::memory_order_relaxed);
            overruns.fetch_add(count-written/2,std::memory_order_relaxed);
            offset+=count;
        }
    }
    void listen(uint32_t pid) noexcept {
        try {
            const Apartment apartment;
            const auto client=soundOf(pid);
            WAVEFORMATEX format{};
            format.wFormatTag=WAVE_FORMAT_IEEE_FLOAT; format.nChannels=2; format.nSamplesPerSec=rate; format.wBitsPerSample=32;
            format.nBlockAlign=8; format.nAvgBytesPerSec=rate*8;
            const Handle filled{CreateEventW(nullptr,FALSE,FALSE,nullptr)};
            ComPtr<IAudioCaptureClient> capture;
            if (FAILED(client->Initialize(AUDCLNT_SHAREMODE_SHARED,AUDCLNT_STREAMFLAGS_LOOPBACK|AUDCLNT_STREAMFLAGS_EVENTCALLBACK,200000,0,&format,nullptr)) ||
                FAILED(client->SetEventHandle(filled.handle)) || FAILED(client->GetService(IID_PPV_ARGS(&capture))) || FAILED(client->Start()))
                throw std::runtime_error("capture");
            while (!stop.load()) {
                WaitForSingleObject(filled.handle,20);
                for (UINT32 packet{};;) {
                    if (FAILED(capture->GetNextPacketSize(&packet))) throw std::runtime_error("capture");
                    if (!packet) break;
                    BYTE *data{}; UINT32 frames{}; DWORD flags{};
                    if (FAILED(capture->GetBuffer(&data,&frames,&flags,nullptr,nullptr))) throw std::runtime_error("capture");
                    render(flags&AUDCLNT_BUFFERFLAGS_SILENT ? nullptr : reinterpret_cast<const float*>(data),frames);
                    captured.fetch_add(frames,std::memory_order_relaxed);
                    capture->ReleaseBuffer(frames);
                }
            }
            client->Stop();
        } catch (...) { broken.store(true); }
    }
    AudioStats service(uint32_t pid) {
        if (broken.load()) throw std::runtime_error("Windows cannot capture Spotify's sound (needs Windows 10 2004 or later)");
        if (!pid) return {captured.load(),rendered.load(),0,overruns.load(),0,"Waiting for Spotify desktop"};
        if (pid!=playing) {
            end(); playing=pid; looked=0;
            worker=std::thread([this,pid]{listen(pid);});
        }
        // Spotify opens a session with its first sound, and a new one for another output device.
        const auto now=monotonicNs();
        if (!looked || now-looked>250000000ull) { looked=now; turned=turnDown(pid); }
        ready.store(turned>0);
        return {captured.load(),rendered.load(),0,overruns.load(),turned,turned ? "Spotify audio routed" : "Waiting for Spotify local audio"};
    }
};
PipeWireAudio::PipeWireAudio(const AudioConfig& config, sr_output output, const std::atomic<bool> *mute, const std::atomic<bool> *paused)
    : impl_(std::make_unique<Impl>(config,output,mute,paused)) {}
PipeWireAudio::~PipeWireAudio()=default;
void PipeWireAudio::update(MixState state) {
    impl_->states.push(state);
    impl_->hardMute.store(state.hardMute,std::memory_order_relaxed);
}
AudioStats PipeWireAudio::service(uint32_t pid) { return impl_->service(pid); }
}
