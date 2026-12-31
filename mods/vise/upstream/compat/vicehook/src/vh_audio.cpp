#include "vh_audio.hpp"
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <xaudio2.h>
#include <wrl/client.h>
#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

namespace vise::compat {
namespace {
using Microsoft::WRL::ComPtr;
thread_local std::string last_error;
struct Sound {
    IXAudio2SourceVoice* voice = nullptr;
    std::vector<uint8_t> bytes;
    HMODULE owner = nullptr;
    Vector3 pos{};
    float range = 0;
    float volume = 0;
    float effective = 0;
    ~Sound() { if (voice) voice->DestroyVoice(); }
};
struct Audio {
    std::mutex mutex;
    ComPtr<IXAudio2> engine;
    IXAudio2MasteringVoice* master = nullptr;
    std::unordered_map<int, std::unique_ptr<Sound>> sounds;
    int next_id = 1;
    bool mf_started = false;
};
Audio& audio() { static auto* state = new Audio; return *state; }
bool finite(Vector3 p) { return std::isfinite(p.x) && std::isfinite(p.y) && std::isfinite(p.z); }
struct ComScope {
    HRESULT result = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    ~ComScope() { if (SUCCEEDED(result)) CoUninitialize(); }
};
bool decode(Audio& state, const wchar_t* path, Sound& sound, std::vector<uint8_t>& format)
{
    if (!state.mf_started) {
        if (FAILED(MFStartup(MF_VERSION))) return false;
        state.mf_started = true;
    }
    ComPtr<IMFSourceReader> reader;
    ComPtr<IMFMediaType> type;
    if (FAILED(MFCreateSourceReaderFromURL(path, nullptr, &reader)) ||
        FAILED(MFCreateMediaType(&type)) || FAILED(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Audio)) ||
        FAILED(type->SetGUID(MF_MT_SUBTYPE, MFAudioFormat_PCM)) ||
        FAILED(reader->SetStreamSelection(static_cast<DWORD>(MF_SOURCE_READER_ALL_STREAMS), FALSE)) ||
        FAILED(reader->SetStreamSelection(static_cast<DWORD>(MF_SOURCE_READER_FIRST_AUDIO_STREAM), TRUE)) ||
        FAILED(reader->SetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_AUDIO_STREAM), nullptr, type.Get())) ||
        FAILED(reader->GetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_AUDIO_STREAM), &type))) return false;
    WAVEFORMATEX* wave = nullptr;
    UINT32 bytes = 0;
    if (FAILED(MFCreateWaveFormatExFromMFMediaType(type.Get(), &wave, &bytes))) return false;
    format.assign(reinterpret_cast<uint8_t*>(wave), reinterpret_cast<uint8_t*>(wave) + bytes);
    CoTaskMemFree(wave);
    constexpr size_t limit = 128u * 1024u * 1024u;
    for (;;) {
        ComPtr<IMFSample> sample;
        DWORD flags = 0;
        if (FAILED(reader->ReadSample(static_cast<DWORD>(MF_SOURCE_READER_FIRST_AUDIO_STREAM), 0, nullptr, &flags, nullptr, &sample)))
            return false;
        if ((flags & MF_SOURCE_READERF_ERROR) != 0u) return false;
        if (sample) {
            ComPtr<IMFMediaBuffer> buffer;
            if (FAILED(sample->ConvertToContiguousBuffer(&buffer))) return false;
            BYTE* data = nullptr;
            DWORD length = 0;
            if (FAILED(buffer->Lock(&data, nullptr, &length))) return false;
            const bool fits = length <= limit - sound.bytes.size();
            if (fits) sound.bytes.insert(sound.bytes.end(), data, data + length);
            buffer->Unlock();
            if (!fits) return false;
        }
        if ((flags & MF_SOURCE_READERF_ENDOFSTREAM) != 0u) break;
    }
    return !sound.bytes.empty();
}
}
int audio_play(const wchar_t* path, Vector3 pos, float range, float volume, bool loop, HMODULE owner)
{
    last_error.clear();
    if (!path || !*path || !finite(pos) || !std::isfinite(range) || range < 0 ||
        !std::isfinite(volume) || volume < 0 || volume > 1) {
        last_error = "invalid sound arguments"; return 0;
    }
    ComScope com;
    auto& state = audio();
    std::lock_guard lock(state.mutex);
    try {
        auto sound = std::make_unique<Sound>();
        std::vector<uint8_t> format;
        if (!decode(state, path, *sound, format)) { last_error = "sound file cannot be decoded"; return 0; }
        if (!state.engine && (FAILED(XAudio2Create(&state.engine, 0, XAUDIO2_DEFAULT_PROCESSOR)) ||
            FAILED(state.engine->CreateMasteringVoice(&state.master)))) {
            state.engine.Reset(); last_error = "audio device unavailable"; return 0;
        }
        if (state.sounds.size() >= 256u || state.next_id == std::numeric_limits<int>::max()) {
            last_error = "too many sounds"; return 0;
        }
        sound->owner = owner; sound->pos = pos; sound->range = range; sound->volume = volume;
        sound->effective = range > 0 ? 0 : volume;
        if (FAILED(state.engine->CreateSourceVoice(&sound->voice, reinterpret_cast<WAVEFORMATEX*>(format.data())))) {
            last_error = "audio voice unavailable"; return 0;
        }
        XAUDIO2_BUFFER buffer{};
        buffer.Flags = XAUDIO2_END_OF_STREAM;
        buffer.AudioBytes = static_cast<UINT32>(sound->bytes.size());
        buffer.pAudioData = sound->bytes.data();
        buffer.LoopCount = loop ? XAUDIO2_LOOP_INFINITE : 0;
        if (FAILED(sound->voice->SetVolume(sound->effective)) || FAILED(sound->voice->SubmitSourceBuffer(&buffer)) ||
            FAILED(sound->voice->Start())) { last_error = "audio playback failed"; return 0; }
        const int id = state.next_id++;
        state.sounds.emplace(id, std::move(sound));
        return id;
    } catch (...) { last_error = "sound allocation failed"; return 0; }
}
int audio_error(char* out, int cap)
{
    if (out && cap > 0) {
        const auto n = std::min(last_error.size(), static_cast<size_t>(cap - 1));
        std::memcpy(out, last_error.data(), n); out[n] = '\0';
    }
    return static_cast<int>(last_error.size());
}
bool audio_stop(int id) { auto& a = audio(); std::lock_guard lock(a.mutex); return a.sounds.erase(id) != 0u; }
bool audio_volume(int id, float volume)
{
    if (!std::isfinite(volume) || volume < 0 || volume > 1) return false;
    auto& a = audio(); std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id); if (it == a.sounds.end()) return false;
    auto& s = *it->second; s.volume = volume;
    if (s.range == 0) { s.effective = volume; return SUCCEEDED(s.voice->SetVolume(volume)); }
    return true;
}
int audio_playing(int id)
{
    auto& a = audio(); std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id); if (it == a.sounds.end()) return -1;
    XAUDIO2_VOICE_STATE state{}; it->second->voice->GetState(&state);
    return state.BuffersQueued > 0 ? 1 : 0;
}
bool audio_state(int id, uint64_t* samples, float* volume)
{
    auto& a = audio(); std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id); if (it == a.sounds.end()) return false;
    XAUDIO2_VOICE_STATE state{}; it->second->voice->GetState(&state);
    if (samples) *samples = state.SamplesPlayed;
    if (volume) *volume = it->second->effective;
    return true;
}
bool audio_move(int id, Vector3 pos)
{
    if (!finite(pos)) return false;
    auto& a = audio(); std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id);
    if (it == a.sounds.end() || it->second->range <= 0) return false;
    it->second->pos = pos; return true;
}
bool audio_needs_listener() noexcept
{
    auto& a = audio(); std::lock_guard lock(a.mutex);
    return std::ranges::any_of(a.sounds, [](const auto& pair) { return pair.second->range > 0; });
}
void audio_tick(Vector3 listener, bool valid) noexcept
{
    auto& a = audio(); std::lock_guard lock(a.mutex);
    for (auto& pair : a.sounds) {
        auto& s = *pair.second; if (s.range <= 0) continue;
        const double dx = static_cast<double>(s.pos.x) - listener.x;
        const double dy = static_cast<double>(s.pos.y) - listener.y;
        const double dz = static_cast<double>(s.pos.z) - listener.z;
        const float distance = static_cast<float>(std::sqrt(dx * dx + dy * dy + dz * dz));
        s.effective = valid ? s.volume * std::clamp(1.0f - distance / s.range, 0.0f, 1.0f) : 0;
        (void)s.voice->SetVolume(s.effective);
    }
}
void audio_cleanup(HMODULE owner) noexcept
{
    auto& a = audio(); std::lock_guard lock(a.mutex);
    std::erase_if(a.sounds, [owner](const auto& pair) { return !owner || pair.second->owner == owner; });
}
}
