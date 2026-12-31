#include "spatial_audio.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstring>
#include <numbers>
#include <utility>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <xaudio2.h>
#else
// PengVIn Linux port: the players mix into a host stream from a feeder thread.
#include <chrono>
#include <condition_variable>
#include <memory>
#include <mutex>
#include <thread>
#endif

namespace vise::luau {
namespace {

std::uint16_t read_u16(std::span<const std::uint8_t> bytes, std::size_t at) noexcept
{
    return static_cast<std::uint16_t>(bytes[at] | (bytes[at + 1u] << 8));
}

std::uint32_t read_u32(std::span<const std::uint8_t> bytes, std::size_t at) noexcept
{
    return static_cast<std::uint32_t>(read_u16(bytes, at)) |
           (static_cast<std::uint32_t>(read_u16(bytes, at + 2u)) << 16);
}

bool is_tag(std::span<const std::uint8_t> bytes, std::size_t at, const char (&tag)[5]) noexcept
{
    return std::memcmp(bytes.data() + at, tag, 4u) == 0;
}

// WAVE_FORMAT_EXTENSIBLE's sub-format GUIDs for PCM and float share all but
// their first two bytes, which hold the plain format tag.
constexpr std::array<std::uint8_t, 14> kSubFormatTail = {0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80,
                                                         0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71};

constexpr double kPi = std::numbers::pi;
// How far a sound fully to one side leans: the far ear still hears a little.
constexpr double kPanWidth = 0.9;
// Closer than this on the ground, a sound has no side.
constexpr double kNoSide = 0.25;
// The low-pass from `inner` to `outer`: open, then down to 2.5 kHz.
constexpr double kOpenHz = 20000.0;
constexpr double kFarHz = 2500.0;

// PengVIn Linux port: moved out of the _WIN32 players below so both players share them.
constexpr float kLoopMaxFreqRatio = 4.0f;

float sanitize_gain_scale(float gain) noexcept
{
    if (!std::isfinite(gain) || gain <= 0.0f)
        return 0.0f;
    return std::min(gain, 4.0f);
}

float sanitize_pitch_ratio(float ratio) noexcept
{
    if (!std::isfinite(ratio))
        return 1.0f;
    return std::clamp(ratio, 0.25f, kLoopMaxFreqRatio);
}

} // namespace

std::optional<PcmFormat> parse_wav(std::span<const std::uint8_t> file) noexcept
{
    if (file.size() < 12u || !is_tag(file, 0u, "RIFF") || !is_tag(file, 8u, "WAVE"))
        return std::nullopt;
    // The RIFF size may say more or less than the file holds: the chunks are what count.
    std::optional<PcmFormat> format;
    std::size_t at = 12u;
    while (file.size() - at >= 8u) {
        const std::uint32_t size = read_u32(file, at + 4u);
        const std::size_t body = at + 8u;
        const std::size_t left = file.size() - body;
        if (size > left)
            return std::nullopt;
        if (is_tag(file, at, "fmt ")) {
            if (format || size < 16u)
                return std::nullopt;
            PcmFormat f;
            std::uint16_t tag = read_u16(file, body);
            f.channels = read_u16(file, body + 2u);
            f.sample_rate = read_u32(file, body + 4u);
            f.block_align = read_u16(file, body + 12u);
            f.bits = read_u16(file, body + 14u);
            if (tag == 0xFFFEu) {
                if (size < 40u || read_u16(file, body + 16u) < 22u ||
                    std::memcmp(file.data() + body + 26u, kSubFormatTail.data(), kSubFormatTail.size()) != 0)
                    return std::nullopt;
                tag = read_u16(file, body + 24u);
            }
            if (tag == 1u && (f.bits == 8u || f.bits == 16u))
                f.is_float = false;
            else if (tag == 3u && f.bits == 32u)
                f.is_float = true;
            else
                return std::nullopt;
            if (f.channels < 1u || f.channels > 2u || f.sample_rate < 1000u || f.sample_rate > 200000u ||
                static_cast<unsigned>(f.block_align) != static_cast<unsigned>(f.channels) * (f.bits / 8u))
                return std::nullopt;
            format = f;
        } else if (is_tag(file, at, "data")) {
            if (!format)
                return std::nullopt;
            PcmFormat f = *format;
            f.data_offset = body;
            f.data_bytes = size - size % f.block_align;
            if (f.data_bytes == 0u)
                return std::nullopt;
            return f;
        }
        // A chunk of an odd size is followed by a pad byte.
        const std::size_t step = static_cast<std::size_t>(size) + (size & 1u);
        if (step > left)
            break;
        at = body + step;
    }
    return std::nullopt;
}

SpatialMix spatial_mix(const Ears& ears, double x, double y, double z, const Reach& reach) noexcept
{
    SpatialMix mix;
    const bool usable = std::isfinite(ears.x) && std::isfinite(ears.y) && std::isfinite(ears.z) &&
                        std::isfinite(ears.heading) && std::isfinite(x) && std::isfinite(y) && std::isfinite(z) &&
                        std::isfinite(reach.inner) && std::isfinite(reach.outer) && std::isfinite(reach.volume) &&
                        reach.inner > 0.0 && reach.outer > reach.inner && reach.volume >= 0.0;
    const double dx = x - ears.x;
    const double dy = y - ears.y;
    const double flat = usable ? std::hypot(dx, dy) : 0.0;
    const double distance = usable ? std::hypot(flat, z - ears.z) : 0.0;
    if (!usable || !std::isfinite(distance)) {
        mix.gain = 0.0f;
        return mix;
    }

    // Facing and right-hand directions for the game's heading in radians (0 = +Y, pi/2 = -X).
    const double heading = ears.heading;
    double side = 0.0;
    double ahead = 1.0;
    if (flat > kNoSide) {
        side = (dx * std::cos(heading) + dy * std::sin(heading)) / flat;
        ahead = (-dx * std::sin(heading) + dy * std::cos(heading)) / flat;
    }
    const double angle = (std::clamp(side, -1.0, 1.0) * kPanWidth + 1.0) * kPi / 4.0;
    mix.left = static_cast<float>(std::cos(angle));
    mix.right = static_cast<float>(std::sin(angle));

    double gain = 1.0;
    if (distance >= reach.outer) {
        gain = 0.0;
    } else if (distance > reach.inner) {
        gain = reach.inner / distance;
        // The last quarter of the way fades to nothing, so a sound never stops at a step.
        const double fade_from = reach.outer - 0.25 * (reach.outer - reach.inner);
        if (distance > fade_from)
            gain *= (reach.outer - distance) / (reach.outer - fade_from);
    }
    const double t = std::clamp((distance - reach.inner) / (reach.outer - reach.inner), 0.0, 1.0);
    double cutoff = kOpenHz * std::pow(kFarHz / kOpenHz, t);
    if (ahead < 0.0) {
        cutoff *= 1.0 + 0.4 * ahead;
        gain *= 1.0 + 0.15 * ahead;
    }
    mix.gain = static_cast<float>(gain * reach.volume);
    mix.cutoff_hz = static_cast<float>(cutoff);
    return mix;
}

float filter_frequency(float cutoff_hz, std::uint32_t sample_rate) noexcept
{
    if (sample_rate == 0u)
        return 1.0f;
    if (!(cutoff_hz > 0.0f))
        return 0.0f;
    if (static_cast<double>(cutoff_hz) * 6.0 >= static_cast<double>(sample_rate))
        return 1.0f;
    return static_cast<float>(2.0 * std::sin(kPi * static_cast<double>(cutoff_hz) / sample_rate));
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
namespace {

using CreateWithVersionFn = HRESULT(WINAPI*)(IXAudio2**, UINT32, XAUDIO2_PROCESSOR, DWORD);
using CreateFn = HRESULT(WINAPI*)(IXAudio2**, UINT32, XAUDIO2_PROCESSOR);
using IncrementMtaFn = HRESULT(WINAPI*)(void**);

struct XAudio2Api {
    CreateWithVersionFn create_with_version = nullptr;
    CreateFn create = nullptr;
};

XAudio2Api xaudio2_api;

template <class Fn>
void find(HMODULE module, const char* name, Fn& out) noexcept
{
    out = reinterpret_cast<Fn>(reinterpret_cast<void*>(::GetProcAddress(module, name)));
}

BOOL WINAPI load_xaudio2_once(PINIT_ONCE, PVOID, PVOID*) noexcept
{
    // XAudio2 opens the sound device through COM: make sure the process has a
    // multithreaded apartment, which every thread without COM of its own then
    // belongs to. Both modules stay loaded for the life of the process, like
    // winmm.dll, and the apartment is never let go of.
    if (const HMODULE ole = ::LoadLibraryExW(L"ole32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
        IncrementMtaFn increment = nullptr;
        find(ole, "CoIncrementMTAUsage", increment);
        if (increment != nullptr) {
            void* cookie = nullptr;
            (void)increment(&cookie);
        }
    }
    if (const HMODULE xaudio2 = ::LoadLibraryExW(L"xaudio2_9.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
        find(xaudio2, "XAudio2CreateWithVersionInfo", xaudio2_api.create_with_version);
        find(xaudio2, "XAudio2Create", xaudio2_api.create);
    }
    return TRUE;
}

const XAudio2Api& xaudio2() noexcept
{
    static INIT_ONCE once = INIT_ONCE_STATIC_INIT;
    ::InitOnceExecuteOnce(&once, load_xaudio2_once, nullptr, nullptr);
    return xaudio2_api;
}

// Told when the sound device goes away (headphones pulled out): the players
// open again, on the new default device, at the next sound.
class EngineEvents final : public IXAudio2EngineCallback {
public:
    std::atomic<bool> broken{false};

    void STDMETHODCALLTYPE OnProcessingPassStart() noexcept override {}
    void STDMETHODCALLTYPE OnProcessingPassEnd() noexcept override {}
    void STDMETHODCALLTYPE OnCriticalError(HRESULT) noexcept override { broken.store(true); }
};

struct Sound {
    std::uint32_t id = 0;
    const void* owner = nullptr;
    IXAudio2SourceVoice* voice = nullptr;
    std::vector<std::uint8_t> wav; // XAudio2 reads the samples from here while it plays
    PcmFormat format;
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
    Reach reach;
    bool looping = false;
    float gain_scale = 1.0f;
    float pitch = 1.0f;
};

struct Players {
    SRWLOCK lock = SRWLOCK_INIT;
    IXAudio2* engine = nullptr;
    IXAudio2MasteringVoice* master = nullptr;
    EngineEvents events;
    UINT32 out_channels = 0;
    UINT32 out_rate = 0;
    ULONGLONG retry_after = 0; // no device: try again from this tick count
    std::vector<Sound> sounds;
    std::vector<std::pair<const void*, Ears>> ears;
    std::uint32_t next_id = 1;
};

// Never freed, like the decoded sounds of vise.audio.play: XAudio2 may still
// be reading a sound's samples while the process ends.
Players& players() noexcept
{
    static Players& p = *new Players;
    return p;
}

class Locked {
public:
    Locked() noexcept : p(players()) { ::AcquireSRWLockExclusive(&p.lock); }
    ~Locked() { ::ReleaseSRWLockExclusive(&p.lock); }
    Locked(const Locked&) = delete;
    Locked& operator=(const Locked&) = delete;

    Players& p;
};

void close_players(Players& p) noexcept
{
    for (Sound& s : p.sounds)
        s.voice->DestroyVoice();
    p.sounds.clear();
    if (p.master != nullptr)
        p.master->DestroyVoice();
    p.master = nullptr;
    if (p.engine != nullptr) {
        p.engine->UnregisterForCallbacks(&p.events);
        p.engine->Release();
    }
    p.engine = nullptr;
}

bool open_players(Players& p) noexcept
{
    if (p.engine != nullptr && !p.events.broken.load())
        return true;
    if (p.engine != nullptr)
        close_players(p);
    const ULONGLONG now = ::GetTickCount64();
    if (now < p.retry_after)
        return false;
    // With no sound device, one try every few seconds is enough.
    p.retry_after = now + 3000u;

    const XAudio2Api& api = xaudio2();
    IXAudio2* engine = nullptr;
    HRESULT hr = E_FAIL;
    if (api.create_with_version != nullptr)
        hr = api.create_with_version(&engine, 0u, XAUDIO2_DEFAULT_PROCESSOR, NTDDI_VERSION);
    else if (api.create != nullptr)
        hr = api.create(&engine, 0u, XAUDIO2_DEFAULT_PROCESSOR);
    if (FAILED(hr) || engine == nullptr)
        return false;
    IXAudio2MasteringVoice* master = nullptr;
    hr = engine->CreateMasteringVoice(&master, XAUDIO2_DEFAULT_CHANNELS, XAUDIO2_DEFAULT_SAMPLERATE, 0u, nullptr,
                                      nullptr, AudioCategory_GameEffects);
    if (FAILED(hr) || master == nullptr) {
        engine->Release();
        return false;
    }
    XAUDIO2_VOICE_DETAILS details{};
    master->GetVoiceDetails(&details);
    if (details.InputChannels == 0u || details.InputChannels > XAUDIO2_MAX_AUDIO_CHANNELS) {
        master->DestroyVoice();
        engine->Release();
        return false;
    }
    p.events.broken.store(false);
    if (FAILED(engine->RegisterForCallbacks(&p.events))) {
        master->DestroyVoice();
        engine->Release();
        return false;
    }
    p.engine = engine;
    p.master = master;
    p.out_channels = details.InputChannels;
    p.out_rate = details.InputSampleRate;
    p.retry_after = 0;
    return true;
}

// Lets go of sounds that have played to the end, and of everything when the device went away.
void reap(Players& p) noexcept
{
    if (p.engine == nullptr)
        return;
    if (p.events.broken.load()) {
        close_players(p);
        return;
    }
    std::erase_if(p.sounds, [](Sound& s) {
        XAUDIO2_VOICE_STATE state{};
        s.voice->GetState(&state, XAUDIO2_VOICE_NOSAMPLESPLAYED);
        if (state.BuffersQueued != 0u)
            return false;
        s.voice->DestroyVoice();
        return true;
    });
}

const Ears* ears_of(const Players& p, const void* owner) noexcept
{
    for (const auto& [who, ears] : p.ears) {
        if (who == owner)
            return &ears;
    }
    return nullptr;
}

void apply(const Players& p, Sound& s) noexcept
{
    const Ears* ears = ears_of(p, s.owner);
    const SpatialMix mix = spatial_mix(ears != nullptr ? *ears : Ears{s.x, s.y, s.z, 0.0}, s.x, s.y, s.z, s.reach);
    // Rows are output channels, columns the sound's channels. Front left and
    // right come first in every speaker layout; a stereo sound is heard as one.
    std::array<float, 2u * XAUDIO2_MAX_AUDIO_CHANNELS> matrix{};
    const UINT32 in = s.format.channels;
    const float share = in == 2u ? 0.70710677f : 1.0f;
    for (UINT32 c = 0; c < in; ++c) {
        if (p.out_channels == 1u) {
            matrix[c] = share;
        } else {
            matrix[c] = mix.left * share;
            matrix[in + c] = mix.right * share;
        }
    }
    s.voice->SetOutputMatrix(nullptr, in, p.out_channels, matrix.data());
    s.voice->SetVolume(mix.gain * s.gain_scale);
    if (s.looping)
        s.voice->SetFrequencyRatio(s.pitch);
    const XAUDIO2_FILTER_PARAMETERS filter{LowPassFilter, filter_frequency(mix.cutoff_hz, p.out_rate), 1.0f};
    s.voice->SetFilterParameters(&filter);
}

Sound* find_sound(Players& p, const void* owner, std::uint32_t id) noexcept
{
    for (Sound& s : p.sounds) {
        if (s.id == id && s.owner == owner)
            return &s;
    }
    return nullptr;
}

} // namespace

bool spatial_audio_available() noexcept
{
    Locked locked;
    return open_players(locked.p);
}

bool spatial_has_room(std::size_t needed) noexcept
{
    if (needed == 0u || needed > max_spatial_sounds)
        return false;
    Locked locked;
    reap(locked.p);
    return locked.p.sounds.size() <= max_spatial_sounds - needed;
}

namespace {

std::uint32_t start_voice(const void* owner, std::vector<std::uint8_t> wav, double x, double y, double z,
                          const Reach& reach, bool looping, float gain_scale, float frequency_ratio) noexcept
{
    const std::optional<PcmFormat> format = parse_wav(wav);
    if (!format || format->data_bytes > 0xFFFFFFFFu)
        return 0u;
    Locked locked;
    Players& p = locked.p;
    reap(p);
    if (p.sounds.size() >= max_spatial_sounds || !open_players(p))
        return 0u;
    try {
        p.sounds.reserve(max_spatial_sounds);
    } catch (...) {
        return 0u;
    }

    WAVEFORMATEX wave{};
    wave.wFormatTag = format->is_float ? WAVE_FORMAT_IEEE_FLOAT : WAVE_FORMAT_PCM;
    wave.nChannels = format->channels;
    wave.nSamplesPerSec = format->sample_rate;
    wave.nBlockAlign = format->block_align;
    wave.nAvgBytesPerSec = format->sample_rate * format->block_align;
    wave.wBitsPerSample = format->bits;
    IXAudio2SourceVoice* voice = nullptr;
    const float max_freq = looping ? kLoopMaxFreqRatio : XAUDIO2_DEFAULT_FREQ_RATIO;
    if (FAILED(p.engine->CreateSourceVoice(&voice, &wave, XAUDIO2_VOICE_USEFILTER, max_freq, nullptr, nullptr,
                                           nullptr)) ||
        voice == nullptr)
        return 0u;

    Sound& s = p.sounds.emplace_back();
    s.id = p.next_id;
    p.next_id = p.next_id == 0xFFFFFFFFu ? 1u : p.next_id + 1u;
    s.owner = owner;
    s.voice = voice;
    s.wav = std::move(wav);
    s.format = *format;
    s.x = x;
    s.y = y;
    s.z = z;
    s.reach = reach;
    s.looping = looping;
    s.gain_scale = looping ? sanitize_gain_scale(gain_scale) : 1.0f;
    s.pitch = looping ? sanitize_pitch_ratio(frequency_ratio) : 1.0f;
    apply(p, s);

    XAUDIO2_BUFFER buffer{};
    buffer.Flags = looping ? 0u : XAUDIO2_END_OF_STREAM;
    buffer.AudioBytes = static_cast<UINT32>(format->data_bytes);
    buffer.pAudioData = s.wav.data() + format->data_offset;
    if (looping)
        buffer.LoopCount = XAUDIO2_LOOP_INFINITE;
    if (FAILED(voice->SubmitSourceBuffer(&buffer)) || FAILED(voice->Start(0u))) {
        voice->DestroyVoice();
        p.sounds.pop_back();
        return 0u;
    }
    return s.id;
}

} // namespace

std::uint32_t spatial_play(const void* owner, std::vector<std::uint8_t> wav, double x, double y, double z,
                           const Reach& reach) noexcept
{
    return start_voice(owner, std::move(wav), x, y, z, reach, false, 1.0f, 1.0f);
}

std::uint32_t spatial_play_loop(const void* owner, std::vector<std::uint8_t> wav, double x, double y, double z,
                                const Reach& reach, float gain_scale, float frequency_ratio) noexcept
{
    return start_voice(owner, std::move(wav), x, y, z, reach, true, gain_scale, frequency_ratio);
}

bool spatial_update_loop(const void* owner, std::uint32_t id, double x, double y, double z, float gain_scale,
                         float frequency_ratio) noexcept
{
    Locked locked;
    reap(locked.p);
    Sound* s = find_sound(locked.p, owner, id);
    if (s == nullptr || !s->looping)
        return false;
    if (std::isfinite(x) && std::isfinite(y) && std::isfinite(z)) {
        s->x = x;
        s->y = y;
        s->z = z;
    }
    s->gain_scale = sanitize_gain_scale(gain_scale);
    s->pitch = sanitize_pitch_ratio(frequency_ratio);
    apply(locked.p, *s);
    return true;
}

bool spatial_set_loop_gain(const void* owner, std::uint32_t id, float gain_scale) noexcept
{
    Locked locked;
    reap(locked.p);
    Sound* s = find_sound(locked.p, owner, id);
    if (s == nullptr || !s->looping)
        return false;
    s->gain_scale = sanitize_gain_scale(gain_scale);
    apply(locked.p, *s);
    return true;
}

bool spatial_move(const void* owner, std::uint32_t id, double x, double y, double z) noexcept
{
    Locked locked;
    reap(locked.p);
    Sound* s = find_sound(locked.p, owner, id);
    if (s == nullptr)
        return false;
    s->x = x;
    s->y = y;
    s->z = z;
    apply(locked.p, *s);
    return true;
}

bool spatial_stop(const void* owner, std::uint32_t id) noexcept
{
    Locked locked;
    Players& p = locked.p;
    reap(p);
    Sound* s = find_sound(p, owner, id);
    if (s == nullptr)
        return false;
    s->voice->DestroyVoice();
    p.sounds.erase(p.sounds.begin() + (s - p.sounds.data()));
    return true;
}

bool spatial_playing(const void* owner, std::uint32_t id) noexcept
{
    Locked locked;
    reap(locked.p);
    return find_sound(locked.p, owner, id) != nullptr;
}

void spatial_set_ears(const void* owner, const Ears& ears) noexcept
{
    Locked locked;
    Players& p = locked.p;
    bool known = false;
    for (auto& [who, heard] : p.ears) {
        if (who == owner) {
            heard = ears;
            known = true;
        }
    }
    if (!known) {
        try {
            p.ears.emplace_back(owner, ears);
        } catch (...) {
            return;
        }
    }
    reap(p);
    for (Sound& s : p.sounds) {
        if (s.owner == owner)
            apply(p, s);
    }
}

void spatial_stop_all(const void* owner) noexcept
{
    Locked locked;
    Players& p = locked.p;
    std::erase_if(p.sounds, [owner](Sound& s) {
        if (s.owner != owner)
            return false;
        s.voice->DestroyVoice();
        return true;
    });
    std::erase_if(p.ears, [owner](const auto& entry) { return entry.first == owner; });
}

void spatial_shutdown() noexcept
{
    Locked locked;
    Players& p = locked.p;
    close_players(p); // destroys the voices, unregisters the callbacks, releases the engine
    p.ears.clear();
    p.retry_after = 0;
}

#else
// PengVIn Linux port: the players without XAudio2. Every sound, one-shot or
// loop, is mixed here exactly as apply() sets up an XAudio2 voice: resampled
// (with the loop's pitch), through XAudio2's state-variable low-pass, at
// mix.gain * gain_scale, panned by mix.left/right from the owner's own ears,
// a stereo sound heard as one. The sum goes to one stereo host stream, which a
// feeder thread keeps about 50 ms ahead while any sound is playing.
namespace {

constexpr std::uint32_t kMixRate = 48000u;                    // the host stream, and the filter's rate
constexpr std::size_t kBlockFrames = kMixRate / 100u;         // 10 ms, XAudio2's processing pass
constexpr std::size_t kTargetQueuedFrames = kMixRate / 20u;   // 50 ms queued ahead of the device
constexpr auto kBlockTime = std::chrono::milliseconds(10);
constexpr auto kRetryTime = std::chrono::seconds(3);          // like open_players: no stream, try again later
// A stereo sound is heard as one: apply() gives each speaker 0.707 of both channels.
constexpr float kStereoShare = 0.70710677f;

struct Sound {
    std::uint32_t id = 0;
    const void* owner = nullptr;
    std::shared_ptr<const std::vector<float>> pcm; // mono (stereo already folded) at `rate`
    std::uint32_t rate = 0;
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
    Reach reach;
    bool looping = false;
    float gain_scale = 1.0f;
    float pitch = 1.0f;
    // Only the feeder changes these (written back under the lock).
    double phase = 0.0; // source frames played
    float low = 0.0f;   // low-pass state
    float band = 0.0f;
    bool ended = false;          // every sample is in the stream
    std::uint64_t ended_at = 0;  // stream frame where it ends: playing until the device gets there
};

struct Players {
    std::mutex lock;
    std::condition_variable wake;
    HostAudioBackend backend;
    bool has_backend = false;
    std::vector<Sound> sounds;
    std::vector<std::pair<const void*, Ears>> ears;
    std::uint32_t next_id = 1;
    std::thread feeder;
    bool stop = false;
    std::uint32_t stream = 0;          // the feeder's while it runs
    std::uint64_t written_frames = 0;  // into `stream` since it opened
    std::uint64_t played_frames = 0;   // of those, gone to the device
    std::chrono::steady_clock::time_point retry_after{};
    bool told_no_stream = false;
};

// Never freed, like upstream's: the feeder may still run while the process ends.
Players& players() noexcept
{
    static Players& p = *new Players;
    return p;
}

void warn(const Players& p, const char* message) noexcept
{
    if (p.has_backend && p.backend.log_warn != nullptr)
        p.backend.log_warn(message);
}

// The samples of a WAV parse_wav takes, as XAudio2 reads them, interleaved.
// Throws std::bad_alloc.
std::optional<PcmFormat> wav_samples(std::span<const std::uint8_t> wav, std::vector<float>& out)
{
    const std::optional<PcmFormat> format = parse_wav(wav);
    if (!format || format->data_bytes > 0xFFFFFFFFu)
        return std::nullopt;
    const std::size_t count = format->data_bytes / (format->bits / 8u);
    out.resize(count);
    const std::uint8_t* src = wav.data() + format->data_offset;
    for (std::size_t i = 0; i < count; ++i) {
        if (format->bits == 8u) {
            out[i] = (static_cast<float>(src[i]) - 128.0f) / 128.0f;
        } else if (format->bits == 16u) {
            std::int16_t s = 0;
            std::memcpy(&s, src + i * 2u, sizeof(s));
            out[i] = static_cast<float>(s) / 32768.0f;
        } else {
            float s = 0.0f;
            std::memcpy(&s, src + i * 4u, sizeof(s));
            out[i] = std::isfinite(s) ? s : 0.0f; // float samples are not limited: XAudio2 mixes in float
        }
    }
    return format;
}

// A sound's samples as the voice hears them: one channel, a stereo pair as
// kStereoShare * (L + R), which is what apply()'s output matrix sends to each
// speaker. Throws std::bad_alloc.
std::optional<std::pair<PcmFormat, std::shared_ptr<const std::vector<float>>>>
voice_samples(std::span<const std::uint8_t> wav)
{
    std::vector<float> samples;
    const std::optional<PcmFormat> format = wav_samples(wav, samples);
    if (!format)
        return std::nullopt;
    if (format->channels == 2u) {
        const std::size_t frames = samples.size() / 2u;
        for (std::size_t i = 0; i < frames; ++i)
            samples[i] = kStereoShare * (samples[2u * i] + samples[2u * i + 1u]);
        samples.resize(frames);
    }
    return std::pair{*format, std::make_shared<const std::vector<float>>(std::move(samples))};
}

const Ears* ears_of(const Players& p, const void* owner) noexcept
{
    for (const auto& [who, ears] : p.ears) {
        if (who == owner)
            return &ears;
    }
    return nullptr;
}

Sound* find_sound(Players& p, const void* owner, std::uint32_t id) noexcept
{
    for (Sound& s : p.sounds) {
        if (s.id == id && s.owner == owner)
            return &s;
    }
    return nullptr;
}

// Lets go of sounds the device has played to the end.
void reap(Players& p) noexcept
{
    std::erase_if(p.sounds, [&p](const Sound& s) { return s.ended && s.ended_at <= p.played_frames; });
}

// One sound's settings for a block, taken under the lock and mixed outside it.
struct Voice {
    std::uint32_t id = 0;
    std::shared_ptr<const std::vector<float>> pcm;
    bool looping = false;
    double step = 1.0;   // source frames per output frame
    float left = 0.0f;   // gain into each speaker
    float right = 0.0f;
    float filter = 1.0f; // XAudio2's low-pass Frequency, 1 = open
    double phase = 0.0;
    float low = 0.0f;
    float band = 0.0f;
    bool ended = false;
    std::size_t ended_in = 0; // output frames of this block it still filled
};

Voice voice_of(const Players& p, const Sound& s) noexcept
{
    const Ears* ears = ears_of(p, s.owner);
    const SpatialMix mix = spatial_mix(ears != nullptr ? *ears : Ears{s.x, s.y, s.z, 0.0}, s.x, s.y, s.z, s.reach);
    Voice v;
    v.id = s.id;
    v.pcm = s.pcm;
    v.looping = s.looping;
    v.step = static_cast<double>(s.rate) / kMixRate * static_cast<double>(s.looping ? s.pitch : 1.0f);
    const float volume = mix.gain * s.gain_scale;
    v.left = mix.left * volume;
    v.right = mix.right * volume;
    v.filter = filter_frequency(mix.cutoff_hz, kMixRate);
    v.phase = s.phase;
    v.low = s.low;
    v.band = s.band;
    return v;
}

// Adds `frames` frames of the voice to the stereo `out`.
void render(Voice& v, float* out, std::size_t frames) noexcept
{
    const std::vector<float>& pcm = *v.pcm;
    const std::size_t length = pcm.size();
    const double end = static_cast<double>(length);
    for (std::size_t i = 0; i < frames; ++i) {
        if (v.phase >= end) {
            if (!v.looping) {
                v.ended = true;
                v.ended_in = i;
                return;
            }
            v.phase = std::fmod(v.phase, end);
        }
        const std::size_t at = static_cast<std::size_t>(v.phase);
        const float frac = static_cast<float>(v.phase - static_cast<double>(at));
        const float next = at + 1u < length ? pcm[at + 1u] : (v.looping ? pcm[0] : 0.0f);
        const float in = pcm[at] + (next - pcm[at]) * frac;
        float heard = in;
        if (v.filter < 1.0f) {
            // XAudio2's state-variable filter (LowPassFilter, OneOverQ 1):
            // L += F*B; H = x - L - B; B += F*H; out = L.
            v.low += v.filter * v.band;
            const float high = in - v.low - v.band;
            v.band += v.filter * high;
            heard = v.low;
        } else {
            // Open (filter_frequency's 1): the sound passes as it is. The state
            // follows it, so closing the filter later starts without a step.
            v.low = in;
            v.band = 0.0f;
        }
        out[2u * i] += heard * v.left;
        out[2u * i + 1u] += heard * v.right;
        v.phase += v.step;
    }
    if (!v.looping && v.phase >= end) {
        v.ended = true;
        v.ended_in = frames;
    }
}

void feed(Players& p) noexcept
{
    std::vector<Voice> voices;
    std::vector<float> mix;
    std::unique_lock<std::mutex> lk(p.lock);
    for (;;) {
        // Asleep while nothing plays: no wake-ups on normal play.
        p.wake.wait(lk, [&p] { return p.stop || std::any_of(p.sounds.begin(), p.sounds.end(), [](const Sound& s) {
                                          return !s.ended;
                                      }); });
        if (p.stop)
            return;
        // set_host_audio_backend(nullptr) joins this thread before it forgets the backend.
        const HostAudioBackend api = p.backend;
        if (p.stream == 0u) {
            lk.unlock();
            const std::uint32_t opened = api.stream_open(api.ctx, kMixRate, 2u, 1.0f);
            lk.lock();
            if (opened == 0u) {
                // No sound can play: they end now, as on Windows without a device.
                if (!p.told_no_stream) {
                    warn(p, "vise.audio: the host would not open an audio stream, so 3D sounds and engine loops "
                            "are silent; new ones are refused for 3 s after each failed try");
                    p.told_no_stream = true;
                }
                p.sounds.clear();
                p.retry_after = std::chrono::steady_clock::now() + kRetryTime;
                continue;
            }
            p.stream = opened;
            p.written_frames = 0;
            p.played_frames = 0;
        }
        const std::uint32_t stream = p.stream;
        voices.clear();
        try {
            for (const Sound& s : p.sounds) {
                if (!s.ended)
                    voices.push_back(voice_of(p, s));
            }
        } catch (...) {
            voices.clear();
        }
        const std::uint64_t written_before = p.written_frames;
        std::uint64_t written = written_before;
        lk.unlock();

        // Host calls and mixing happen without the lock: scripts never wait on them.
        const std::size_t queued = api.stream_queued(api.ctx, stream); // frames
        std::size_t frames = 0;
        if (queued < kTargetQueuedFrames) {
            const std::size_t missing = kTargetQueuedFrames - queued;
            frames = (missing + kBlockFrames - 1u) / kBlockFrames * kBlockFrames;
        }
        if (frames > 0u) {
            try {
                mix.assign(frames * 2u, 0.0f);
            } catch (...) {
                frames = 0u;
            }
        }
        if (frames > 0u) {
            for (Voice& v : voices)
                render(v, mix.data(), frames);
            // XAudio2 sums its voices in float and only the device output is
            // limited. The host takes [-1, 1] stream samples, so the one limit
            // is here, on the summed mix: a voice's own gain (up to 4 x 4) is
            // never clipped before the others are added to it.
            for (float& s : mix)
                s = std::clamp(s, -1.0f, 1.0f);
            const std::size_t taken = api.stream_write(api.ctx, stream, mix.data(), mix.size()) / 2u;
            written += taken;
        }
        const std::uint64_t still_queued = queued + (written - written_before);

        lk.lock();
        p.written_frames = written;
        p.played_frames = written >= still_queued ? written - still_queued : 0u;
        for (const Voice& v : voices) {
            Sound* s = nullptr;
            for (Sound& candidate : p.sounds) {
                if (candidate.id == v.id) {
                    s = &candidate;
                    break;
                }
            }
            if (s == nullptr) // stopped meanwhile
                continue;
            if (frames > 0u) {
                s->phase = v.phase;
                s->low = v.low;
                s->band = v.band;
                if (v.ended) {
                    s->ended = true;
                    s->ended_at = written_before + v.ended_in;
                }
            }
        }
        reap(p);
        const bool active =
            std::any_of(p.sounds.begin(), p.sounds.end(), [](const Sound& s) { return !s.ended; });
        if (active) {
            p.wake.wait_for(lk, kBlockTime, [&p] { return p.stop; });
            continue;
        }
        // Nothing left to mix: let the device play what is queued, then close the stream.
        const auto drain = std::chrono::microseconds(still_queued * 1000000u / kMixRate);
        const bool woken = p.wake.wait_for(lk, drain, [&p] {
            return p.stop ||
                   std::any_of(p.sounds.begin(), p.sounds.end(), [](const Sound& s) { return !s.ended; });
        });
        if (woken)
            continue;
        p.played_frames = p.written_frames;
        reap(p);
        p.stream = 0u;
        lk.unlock();
        api.stream_close(api.ctx, stream);
        lk.lock();
    }
}

bool can_play(const Players& p) noexcept
{
    return p.has_backend && p.backend.stream_open != nullptr && p.backend.stream_write != nullptr &&
           p.backend.stream_queued != nullptr && p.backend.stream_close != nullptr &&
           std::chrono::steady_clock::now() >= p.retry_after;
}

// Stops every sound and the feeder, closes the stream. Not from the feeder.
void close_players(Players& p) noexcept
{
    std::thread feeder;
    {
        std::scoped_lock lock(p.lock);
        p.stop = true;
        feeder = std::move(p.feeder);
    }
    p.wake.notify_all();
    if (feeder.joinable())
        feeder.join();
    std::uint32_t stream = 0u;
    HostAudioBackend api;
    {
        std::scoped_lock lock(p.lock);
        stream = std::exchange(p.stream, 0u);
        api = p.backend;
        p.sounds.clear();
        p.ears.clear();
        p.retry_after = {};
        p.told_no_stream = false;
    }
    if (stream != 0u && api.stream_close != nullptr)
        api.stream_close(api.ctx, stream);
    // Only now may a new sound start the feeder again.
    std::scoped_lock lock(p.lock);
    p.stop = false;
}

std::uint32_t start_voice(const void* owner, std::vector<std::uint8_t> wav, double x, double y, double z,
                          const Reach& reach, bool looping, float gain_scale, float frequency_ratio) noexcept
{
    try {
        auto samples = voice_samples(wav);
        if (!samples)
            return 0u;
        Players& p = players();
        std::scoped_lock lock(p.lock);
        reap(p);
        if (p.sounds.size() >= max_spatial_sounds || p.stop || !can_play(p))
            return 0u;
        p.sounds.reserve(max_spatial_sounds);
        if (!p.feeder.joinable())
            p.feeder = std::thread([&p] { feed(p); });

        Sound& s = p.sounds.emplace_back();
        s.id = p.next_id;
        p.next_id = p.next_id == 0xFFFFFFFFu ? 1u : p.next_id + 1u;
        s.owner = owner;
        s.pcm = std::move(samples->second);
        s.rate = samples->first.sample_rate;
        s.x = x;
        s.y = y;
        s.z = z;
        s.reach = reach;
        s.looping = looping;
        s.gain_scale = looping ? sanitize_gain_scale(gain_scale) : 1.0f;
        s.pitch = looping ? sanitize_pitch_ratio(frequency_ratio) : 1.0f;
        p.wake.notify_all();
        return s.id;
    } catch (...) {
        return 0u;
    }
}

} // namespace

void set_host_audio_backend(const HostAudioBackend* backend) noexcept
{
    Players& p = players();
    if (backend == nullptr)
        close_players(p);
    std::scoped_lock lock(p.lock);
    p.backend = backend != nullptr ? *backend : HostAudioBackend{};
    p.has_backend = backend != nullptr;
}

bool host_play_clip_wav(std::span<const std::uint8_t> wav) noexcept
{
    try {
        std::vector<float> samples;
        const std::optional<PcmFormat> format = wav_samples(wav, samples);
        if (!format)
            return false;
        HostAudioBackend api;
        {
            Players& p = players();
            std::scoped_lock lock(p.lock);
            if (!p.has_backend || p.backend.clip_play_pcm == nullptr)
                return false;
            api = p.backend;
        }
        return api.clip_play_pcm(api.ctx, 0u, format->sample_rate, format->channels, samples.data(), samples.size(),
                                 1.0f);
    } catch (...) {
        return false;
    }
}

void host_stop_clip() noexcept
{
    HostAudioBackend api;
    {
        Players& p = players();
        std::scoped_lock lock(p.lock);
        if (!p.has_backend || p.backend.clip_stop == nullptr)
            return;
        api = p.backend;
    }
    api.clip_stop(api.ctx, 0u);
}

bool spatial_audio_available() noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    return can_play(p);
}

bool spatial_has_room(std::size_t needed) noexcept
{
    if (needed == 0u || needed > max_spatial_sounds)
        return false;
    Players& p = players();
    std::scoped_lock lock(p.lock);
    reap(p);
    return p.sounds.size() <= max_spatial_sounds - needed;
}

std::uint32_t spatial_play(const void* owner, std::vector<std::uint8_t> wav, double x, double y, double z,
                           const Reach& reach) noexcept
{
    return start_voice(owner, std::move(wav), x, y, z, reach, false, 1.0f, 1.0f);
}

std::uint32_t spatial_play_loop(const void* owner, std::vector<std::uint8_t> wav, double x, double y, double z,
                                const Reach& reach, float gain_scale, float frequency_ratio) noexcept
{
    return start_voice(owner, std::move(wav), x, y, z, reach, true, gain_scale, frequency_ratio);
}

bool spatial_update_loop(const void* owner, std::uint32_t id, double x, double y, double z, float gain_scale,
                         float frequency_ratio) noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    reap(p);
    Sound* s = find_sound(p, owner, id);
    if (s == nullptr || !s->looping)
        return false;
    if (std::isfinite(x) && std::isfinite(y) && std::isfinite(z)) {
        s->x = x;
        s->y = y;
        s->z = z;
    }
    s->gain_scale = sanitize_gain_scale(gain_scale);
    s->pitch = sanitize_pitch_ratio(frequency_ratio);
    return true;
}

bool spatial_set_loop_gain(const void* owner, std::uint32_t id, float gain_scale) noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    reap(p);
    Sound* s = find_sound(p, owner, id);
    if (s == nullptr || !s->looping)
        return false;
    s->gain_scale = sanitize_gain_scale(gain_scale);
    return true;
}

bool spatial_move(const void* owner, std::uint32_t id, double x, double y, double z) noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    reap(p);
    Sound* s = find_sound(p, owner, id);
    if (s == nullptr)
        return false;
    s->x = x;
    s->y = y;
    s->z = z;
    return true;
}

bool spatial_stop(const void* owner, std::uint32_t id) noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    reap(p);
    Sound* s = find_sound(p, owner, id);
    if (s == nullptr)
        return false;
    p.sounds.erase(p.sounds.begin() + (s - p.sounds.data()));
    return true;
}

bool spatial_playing(const void* owner, std::uint32_t id) noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    reap(p);
    return find_sound(p, owner, id) != nullptr;
}

void spatial_set_ears(const void* owner, const Ears& ears) noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    for (auto& [who, heard] : p.ears) {
        if (who == owner) {
            heard = ears;
            return;
        }
    }
    try {
        p.ears.emplace_back(owner, ears);
    } catch (...) {
    }
}

void spatial_stop_all(const void* owner) noexcept
{
    Players& p = players();
    std::scoped_lock lock(p.lock);
    std::erase_if(p.sounds, [owner](const Sound& s) { return s.owner == owner; });
    std::erase_if(p.ears, [owner](const auto& entry) { return entry.first == owner; });
}

void spatial_shutdown() noexcept
{
    close_players(players());
}

#endif

} // namespace vise::luau
