// PengVIn port of upstream's vh_audio.cpp (Media Foundation decode, one XAudio2 source voice
// per sound). Here libsndfile decodes the file, and each sound is one host audio stream at
// the file's own rate and channel count, kept fed by one pump thread. Ids, limits, error
// strings and the volume rules are upstream's.

#include "vh_audio.hpp"

#include "pengvin_host.hpp"

#ifdef _WIN32
#  include <windows.h>
#else
#  include <dlfcn.h>
#endif

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

namespace vise::compat {
namespace {

// --- libsndfile, loaded on first use (WAV, AIFF, FLAC, Ogg Vorbis, Opus and, from 1.1, MP3) ---
struct SfInfo {
    int64_t frames;
    int samplerate;
    int channels;
    int format;
    int sections;
    int seekable;
};
constexpr int kSfmRead = 0x10;

struct SndFile {
    using Open = void* (*)(const char*, int, SfInfo*);
    using ReadFloat = int64_t (*)(void*, float*, int64_t);
    using Close = int (*)(void*);
    Open open = nullptr;
    ReadFloat readf = nullptr;
    Close close = nullptr;
};

const SndFile* sndfile() noexcept
{
    static const SndFile* loaded = []() noexcept -> const SndFile* {
#ifdef _WIN32
        HMODULE lib = ::LoadLibraryW(L"libsndfile-1.dll");
        if (!lib)
            lib = ::LoadLibraryW(L"sndfile.dll");
        if (!lib)
            return nullptr;
        static SndFile api;
        api.open = reinterpret_cast<SndFile::Open>(::GetProcAddress(lib, "sf_open"));
        api.readf = reinterpret_cast<SndFile::ReadFloat>(::GetProcAddress(lib, "sf_readf_float"));
        api.close = reinterpret_cast<SndFile::Close>(::GetProcAddress(lib, "sf_close"));
        if (!api.open || !api.readf || !api.close) {
            ::FreeLibrary(lib);
            return nullptr;
        }
        return &api;
#else
        void* lib = ::dlopen("libsndfile.so.1", RTLD_NOW | RTLD_LOCAL);
        if (!lib)
            return nullptr;
        static SndFile api;
        api.open = reinterpret_cast<SndFile::Open>(::dlsym(lib, "sf_open"));
        api.readf = reinterpret_cast<SndFile::ReadFloat>(::dlsym(lib, "sf_readf_float"));
        api.close = reinterpret_cast<SndFile::Close>(::dlsym(lib, "sf_close"));
        if (!api.open || !api.readf || !api.close) {
            ::dlclose(lib);
            return nullptr;
        }
        return &api;
#endif
    }();
    return loaded;
}

std::string utf8_path(const wchar_t* path)
{
    std::string out;
    if (!path)
        return out;
#ifdef _WIN32
    const int need = ::WideCharToMultiByte(CP_UTF8, 0, path, -1, nullptr, 0, nullptr, nullptr);
    if (need <= 1)
        return out;
    out.resize(static_cast<std::size_t>(need - 1));
    ::WideCharToMultiByte(CP_UTF8, 0, path, -1, out.data(), need, nullptr, nullptr);
    return out;
#else
    for (; *path; ++path) {
        const auto cp = static_cast<uint32_t>(*path);
        if (cp < 0x80u) {
            out.push_back(static_cast<char>(cp));
        } else if (cp < 0x800u) {
            out.push_back(static_cast<char>(0xC0u | (cp >> 6)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp < 0x10000u) {
            out.push_back(static_cast<char>(0xE0u | (cp >> 12)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp < 0x110000u) {
            out.push_back(static_cast<char>(0xF0u | (cp >> 18)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 12) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else {
            return {};
        }
    }
    return out;
#endif
}

thread_local std::string last_error;

struct Sound {
    uint32_t stream = 0;
    std::vector<float> pcm; // interleaved
    uint32_t rate = 0;
    uint16_t channels = 0;
    bool loop = false;
    size_t cursor = 0;      // next frame to write
    uint64_t written = 0;   // frames handed to the host, loops included
    uint64_t played = 0;    // frames the host has played
    bool queued = true;     // XAudio2's BuffersQueued > 0
    HMODULE owner = nullptr;
    Vector3 pos{};
    float range = 0;
    float volume = 0;
    float effective = 0;
};

struct Audio {
    std::mutex mutex;
    std::unordered_map<int, std::unique_ptr<Sound>> sounds;
    int next_id = 1;
    std::thread pump;
    std::condition_variable wake;
    bool stop = false;
    ~Audio()
    {
        {
            std::lock_guard lock(mutex);
            stop = true;
        }
        wake.notify_all();
        if (pump.joinable())
            pump.join();
    }
};
Audio& audio()
{
    static Audio state;
    return state;
}

const pengvin_host_api_t* stream_host() noexcept
{
    const auto* h = pengvin_vise_host();
    if (!h)
        return nullptr;
    const auto& a = h->audio;
    return a.stream_open && a.stream_write && a.stream_queued && a.stream_set_volume && a.stream_close ? h : nullptr;
}

void close_stream(Sound& s) noexcept
{
    if (s.stream == 0u)
        return;
    if (const auto* h = stream_host())
        h->audio.stream_close(h->audio.ctx, s.stream);
    s.stream = 0u;
}

void set_gain(Sound& s) noexcept
{
    if (s.stream == 0u)
        return;
    if (const auto* h = stream_host())
        h->audio.stream_set_volume(h->audio.ctx, s.stream, s.effective);
}

bool finite(Vector3 p) { return std::isfinite(p.x) && std::isfinite(p.y) && std::isfinite(p.z); }

// Keeps about 100 ms queued per sound; called with the mutex held.
void feed(Sound& s, const pengvin_host_api_t* h) noexcept
{
    if (s.stream == 0u)
        return;
    const size_t total = s.pcm.size() / s.channels;
    const size_t queued = h->audio.stream_queued(h->audio.ctx, s.stream);
    s.played = s.written >= queued ? s.written - queued : 0u;
    const size_t want = std::max<size_t>(s.rate / 10u, 1u);
    size_t room = queued < want ? want - queued : 0u;
    while (room > 0u) {
        if (s.cursor >= total) {
            if (!s.loop)
                break;
            s.cursor = 0;
        }
        const size_t frames = std::min(room, total - s.cursor);
        const size_t taken = h->audio.stream_write(h->audio.ctx, s.stream, s.pcm.data() + s.cursor * s.channels,
                                                   frames * s.channels) / s.channels;
        s.cursor += taken;
        s.written += taken;
        room -= taken;
        if (taken < frames)
            break;
    }
    if (!s.loop && s.cursor >= total && queued == 0u && s.written == s.played) {
        // The one buffer has played out: XAudio2 reports BuffersQueued 0 from here.
        s.queued = false;
        close_stream(s);
    }
}

void pump_loop()
{
    auto& a = audio();
    std::unique_lock lock(a.mutex);
    while (!a.stop) {
        if (const auto* h = stream_host())
            for (auto& pair : a.sounds)
                feed(*pair.second, h);
        a.wake.wait_for(lock, std::chrono::milliseconds(10));
    }
}

bool decode(const wchar_t* path, Sound& sound)
{
    const SndFile* sf = sndfile();
    if (!sf)
        return false;
    const std::string file = utf8_path(path);
    if (file.empty())
        return false;
    SfInfo info{};
    void* handle = sf->open(file.c_str(), kSfmRead, &info);
    if (!handle)
        return false;
    bool ok = info.samplerate > 0 && info.channels > 0 && info.channels <= 8;
    if (ok) {
        sound.rate = static_cast<uint32_t>(info.samplerate);
        sound.channels = static_cast<uint16_t>(info.channels);
        // Upstream caps the decoded 16-bit PCM at 128 MiB; the same number of frames here.
        const size_t limit_frames = (128u * 1024u * 1024u) / (2u * sound.channels);
        std::vector<float> block(4096u * sound.channels);
        for (;;) {
            const int64_t got = sf->readf(handle, block.data(), 4096);
            if (got <= 0)
                break;
            if (sound.pcm.size() / sound.channels + static_cast<size_t>(got) > limit_frames) {
                ok = false;
                break;
            }
            sound.pcm.insert(sound.pcm.end(), block.begin(), block.begin() + got * sound.channels);
        }
    }
    sf->close(handle);
    return ok && !sound.pcm.empty();
}

} // namespace

int audio_play(const wchar_t* path, Vector3 pos, float range, float volume, bool loop, HMODULE owner)
{
    last_error.clear();
    if (!path || !*path || !finite(pos) || !std::isfinite(range) || range < 0 ||
        !std::isfinite(volume) || volume < 0 || volume > 1) {
        last_error = "invalid sound arguments";
        return 0;
    }
    auto& state = audio();
    try {
        auto sound = std::make_unique<Sound>();
        // Decode outside the lock: the pump keeps feeding the sounds already playing.
        if (!decode(path, *sound)) {
            last_error = "sound file cannot be decoded";
            return 0;
        }
        std::lock_guard lock(state.mutex);
        const auto* h = stream_host();
        if (!h) {
            last_error = "audio device unavailable";
            return 0;
        }
        if (state.sounds.size() >= 256u || state.next_id == std::numeric_limits<int>::max()) {
            last_error = "too many sounds";
            return 0;
        }
        sound->owner = owner;
        sound->pos = pos;
        sound->range = range;
        sound->volume = volume;
        sound->loop = loop;
        sound->effective = range > 0 ? 0 : volume;
        sound->stream = h->audio.stream_open(h->audio.ctx, sound->rate, sound->channels, sound->effective);
        if (sound->stream == 0u) {
            last_error = "audio voice unavailable";
            return 0;
        }
        feed(*sound, h);
        if (sound->written == 0u) {
            close_stream(*sound);
            last_error = "audio playback failed";
            return 0;
        }
        if (!state.pump.joinable())
            state.pump = std::thread(pump_loop);
        const int id = state.next_id++;
        state.sounds.emplace(id, std::move(sound));
        return id;
    } catch (...) {
        last_error = "sound allocation failed";
        return 0;
    }
}

int audio_error(char* out, int cap)
{
    if (out && cap > 0) {
        const auto n = std::min(last_error.size(), static_cast<size_t>(cap - 1));
        std::memcpy(out, last_error.data(), n);
        out[n] = '\0';
    }
    return static_cast<int>(last_error.size());
}

bool audio_stop(int id)
{
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id);
    if (it == a.sounds.end())
        return false;
    close_stream(*it->second);
    a.sounds.erase(it);
    return true;
}

bool audio_volume(int id, float volume)
{
    if (!std::isfinite(volume) || volume < 0 || volume > 1)
        return false;
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id);
    if (it == a.sounds.end())
        return false;
    auto& s = *it->second;
    s.volume = volume;
    if (s.range == 0) {
        s.effective = volume;
        set_gain(s);
    }
    return true;
}

int audio_playing(int id)
{
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id);
    if (it == a.sounds.end())
        return -1;
    return it->second->queued ? 1 : 0;
}

bool audio_state(int id, uint64_t* samples, float* volume)
{
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id);
    if (it == a.sounds.end())
        return false;
    auto& s = *it->second;
    if (s.stream != 0u) {
        if (const auto* h = stream_host()) {
            const size_t queued = h->audio.stream_queued(h->audio.ctx, s.stream);
            s.played = s.written >= queued ? s.written - queued : 0u;
        }
    }
    if (samples)
        *samples = s.played;
    if (volume)
        *volume = s.effective;
    return true;
}

bool audio_move(int id, Vector3 pos)
{
    if (!finite(pos))
        return false;
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    const auto it = a.sounds.find(id);
    if (it == a.sounds.end() || it->second->range <= 0)
        return false;
    it->second->pos = pos;
    return true;
}

bool audio_needs_listener() noexcept
{
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    return std::ranges::any_of(a.sounds, [](const auto& pair) { return pair.second->range > 0; });
}

void audio_tick(Vector3 listener, bool valid) noexcept
{
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    for (auto& pair : a.sounds) {
        auto& s = *pair.second;
        if (s.range <= 0)
            continue;
        const double dx = static_cast<double>(s.pos.x) - listener.x;
        const double dy = static_cast<double>(s.pos.y) - listener.y;
        const double dz = static_cast<double>(s.pos.z) - listener.z;
        const float distance = static_cast<float>(std::sqrt(dx * dx + dy * dy + dz * dz));
        s.effective = valid ? s.volume * std::clamp(1.0f - distance / s.range, 0.0f, 1.0f) : 0;
        set_gain(s);
    }
}

void audio_cleanup(HMODULE owner) noexcept
{
    auto& a = audio();
    std::lock_guard lock(a.mutex);
    std::erase_if(a.sounds, [owner](auto& pair) {
        if (owner && pair.second->owner != owner)
            return false;
        close_stream(*pair.second);
        return true;
    });
}

} // namespace vise::compat
