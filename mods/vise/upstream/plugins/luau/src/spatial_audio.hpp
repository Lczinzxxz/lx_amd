#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <vector>

// Sounds played at a place in the world (vise.audio.play_at): how loud, how
// far left or right and how bright a sound is from where a script's ears are,
// the WAV reader every sound goes through, and the players, which are
// Windows' XAudio2 (xaudio2_9.dll, loaded by name from System32 when the
// first sound starts, so the plugin's import table stays KERNEL32-only).

namespace vise::luau {

// A .wav file play_at reads in full; an .opus file keeps max_opus_file_bytes.
inline constexpr std::size_t max_spatial_wav_bytes = 32u * 1024u * 1024u;
// Sounds playing at once, over every script.
inline constexpr std::size_t max_spatial_sounds = 32u;

struct PcmFormat {
    std::uint16_t channels = 0;    // 1 or 2
    std::uint32_t sample_rate = 0; // 1000 to 200000 Hz, what XAudio2 takes
    std::uint16_t bits = 0;        // 8 or 16 (integer), 32 (float)
    bool is_float = false;
    std::uint16_t block_align = 0; // bytes in one frame (every channel's sample)
    std::size_t data_offset = 0;   // where the samples start in the file
    std::size_t data_bytes = 0;    // whole frames only
};

// A RIFF WAVE file's format and where its samples are. Empty for anything but
// 8- or 16-bit integer or 32-bit float PCM (WAVE_FORMAT_EXTENSIBLE included),
// mono or stereo, with at least one whole frame, and for a broken file.
[[nodiscard]] std::optional<PcmFormat> parse_wav(std::span<const std::uint8_t> file) noexcept;

// Where a script hears from, in game coordinates: usually the camera. The
// heading is in radians, as the game gives it (CAMERA::GET_FINAL_RENDERED_CAM_ROT's
// z, ENTITY::GET_ENTITY_HEADING): 0 faces +Y, pi/2 faces -X.
struct Ears {
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
    double heading = 0.0;
};

// How a sound carries: full volume within `inner` metres, nothing from
// `outer` on, `volume` times that (1 = the file as it is). (Not near and far:
// the Windows headers make those words empty macros.)
struct Reach {
    double inner = 2.0;
    double outer = 40.0;
    double volume = 1.0;
};

// What the players do with a sound heard from the ears.
struct SpatialMix {
    float left = 0.70710677f;   // its share for the left speaker
    float right = 0.70710677f;  // and the right one, left^2 + right^2 = 1
    float gain = 1.0f;          // distance and volume
    float cutoff_hz = 20000.0f; // a low-pass: duller when far away or behind
};

// The mix for a sound at (x, y, z). Silence (gain 0) for a number that is not
// finite, inner <= 0, outer <= inner or a volume below 0.
[[nodiscard]] SpatialMix spatial_mix(const Ears& ears, double x, double y, double z, const Reach& reach) noexcept;

// XAudio2's state-variable low-pass setting for a cutoff at a sample rate:
// 2 sin(pi f / rate), 1 (open) from a sixth of the rate up.
[[nodiscard]] float filter_frequency(float cutoff_hz, std::uint32_t sample_rate) noexcept;

// The players. Every call is safe from any thread. `owner` is the script: a
// sound can be moved, stopped or asked about only by the script that started
// it, and is heard from that script's ears (until it has set them, from where
// the sound is: centred, at its volume).

// True where sounds can play: XAudio2 loads and a sound device opens.
[[nodiscard]] bool spatial_audio_available() noexcept;

// True while at least `needed` places remain below max_spatial_sounds (sounds
// that ended do not count), so a caller can skip reading a file that could not
// play. Always false where there are no sounds. spatial_play still decides:
// another script can take the last place in between.
[[nodiscard]] bool spatial_has_room(std::size_t needed = 1u) noexcept;

// Starts a WAV image (a .wav file, or an .opus file decoded to one) at
// (x, y, z). Its id, never 0; 0 when it cannot play: not a WAV parse_wav
// takes, no XAudio2 or sound device, or max_spatial_sounds already playing.
[[nodiscard]] std::uint32_t spatial_play(const void* owner, std::vector<std::uint8_t> wav, double x, double y,
                                         double z, const Reach& reach) noexcept;

// Starts an infinite-looping WAV voice sharing the same XAudio2 engine and
// max_spatial_sounds voice budget, with dynamic gain_scale and frequency ratio
// (up to 4x) for RPM-driven engine audio layers.
[[nodiscard]] std::uint32_t spatial_play_loop(const void* owner, std::vector<std::uint8_t> wav, double x, double y,
                                              double z, const Reach& reach, float gain_scale,
                                              float frequency_ratio) noexcept;

// Updates a looping voice's world position, dynamic gain multiplier, and pitch ratio.
bool spatial_update_loop(const void* owner, std::uint32_t id, double x, double y, double z, float gain_scale,
                         float frequency_ratio) noexcept;

// Updates only a looping voice's dynamic gain multiplier (e.g. 0 to silence on engine off).
bool spatial_set_loop_gain(const void* owner, std::uint32_t id, float gain_scale) noexcept;

// Moves a playing sound. False once it has ended or was never the owner's.
bool spatial_move(const void* owner, std::uint32_t id, double x, double y, double z) noexcept;

// Stops a sound. True when it was still playing.
bool spatial_stop(const void* owner, std::uint32_t id) noexcept;

// True while the sound plays.
[[nodiscard]] bool spatial_playing(const void* owner, std::uint32_t id) noexcept;

// Sets where the owner hears from; its playing sounds follow at once.
void spatial_set_ears(const void* owner, const Ears& ears) noexcept;

// Stops every sound of the owner and forgets its ears (the script unloads).
void spatial_stop_all(const void* owner) noexcept;

// Stops every sound and lets go of XAudio2, its callbacks included, before the
// plugin's module is unloaded: XAudio2 must not call into it afterwards. The
// next spatial_play opens XAudio2 again. Not from an XAudio2 callback.
void spatial_shutdown() noexcept;

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// PengVIn port: the host audio calls behind vise.audio.*. In place of
// XAudio2, every spatial sound (play_at and engine loops alike) is mixed here
// with spatial_mix, the owner's ears and XAudio2's low-pass, into one stereo
// host stream that a feeder thread keeps about 50 ms ahead. The host's own 3D
// mixer is not used: its one listener and its distance math are not VISE's.
struct HostAudioBackend {
    void* ctx = nullptr;
    bool (*clip_play_pcm)(void* ctx, std::uint32_t slot, std::uint32_t rate, std::uint16_t channels,
                          const float* samples, std::size_t sample_count, float gain) noexcept = nullptr;
    void (*clip_stop)(void* ctx, std::uint32_t slot) noexcept = nullptr;
    // 0 when no stream opens.
    std::uint32_t (*stream_open)(void* ctx, std::uint32_t rate, std::uint16_t channels, float gain) noexcept = nullptr;
    // Interleaved samples in, samples taken out.
    std::size_t (*stream_write)(void* ctx, std::uint32_t handle, const float* samples,
                                std::size_t sample_count) noexcept = nullptr;
    // Frames (not samples) still waiting to play.
    std::size_t (*stream_queued)(void* ctx, std::uint32_t handle) noexcept = nullptr;
    void (*stream_close)(void* ctx, std::uint32_t handle) noexcept = nullptr;
    void (*log_warn)(const char* message) noexcept = nullptr;
};

// Sets the host calls, or with nullptr stops every sound, the feeder thread and
// the stream first and then forgets them. The backend is copied.
void set_host_audio_backend(const HostAudioBackend* backend) noexcept;
// vise.audio.play: one sound at a time, like WinMM's PlaySound (host clip slot 0).
[[nodiscard]] bool host_play_clip_wav(std::span<const std::uint8_t> wav) noexcept;
// Stops what host_play_clip_wav plays (a script unloads).
void host_stop_clip() noexcept;
#endif

} // namespace vise::luau
