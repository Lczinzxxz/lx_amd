#pragma once

// RPM-driven multi-band engine audio sampler and script audio bank helpers
// for VI 1.0.2.1 (vise.audio.bank_* / engine_bind / engine_unbind).
//
// Pure pitch and crossfade math compiles and runs offline without XAudio2.
// Live looping playback shares spatial_audio's XAudio2 engine and 32-voice cap.

#include "spatial_audio.hpp"

#include <vise.hpp>

#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

namespace vise::luau {

// Maximum concurrent engine binds per script (inside spatial_audio's 32-voice cap).
inline constexpr std::size_t max_engine_binds = 4u;
// Allowed RPM loop layers per bound vehicle.
inline constexpr std::size_t min_engine_loops = 1u;
inline constexpr std::size_t max_engine_loops = 4u;

// Default pitch=1 reference RPM when ref_rpm is unspecified and a band has no RPM.
inline constexpr float default_engine_ref_rpm = 4000.0f;
inline constexpr float min_engine_pitch_ratio = 0.5f;
inline constexpr float max_engine_pitch_ratio = 2.5f;

// Verified VI Xbox Series 1.0.2.1 native hashes.
inline constexpr std::uint64_t kNativeRegisterScriptAudioBank = 0x214EBCB20C3E758FULL;   // AUDIO::_REGISTER_SCRIPT_AUDIO_BANK
inline constexpr std::uint64_t kNativeIsScriptAudioBankLoaded = 0x49243ABE3D72C715ULL;   // AUDIO::_IS_SCRIPT_AUDIO_BANK_LOADED
inline constexpr std::uint64_t kNativeUnregisterScriptAudioBank = 0xFE4F0E7CBEA7E1B1ULL; // AUDIO::_UNREGISTER_SCRIPT_AUDIO_BANK
inline constexpr std::uint64_t kNativeGetVehicleEnveffScale = 0xC69FD0AC27EBDCDCULL;     // VEHICLE::GET_VEHICLE_ENVEFF_SCALE (avg RPM)
inline constexpr std::uint64_t kNativeGetControlNormal = 0xACD84A9C13C36472ULL;          // PAD::GET_CONTROL_NORMAL
inline constexpr std::uint64_t kNativeGetEntityCoords = 0x6C660BB25792A0F9ULL;           // ENTITY::GET_ENTITY_COORDS

struct EngineBandMix {
    float gain = 0.0f;  // [0, 1] dynamic layer gain before spatial distance & master volume
    float pitch = 1.0f; // [0.5, 2.5] XAudio2 frequency ratio
};

// Returns true when 1..4 finite, positive, strictly ascending RPM bands are given.
[[nodiscard]] bool validate_engine_bands(std::span<const float> band_rpms) noexcept;

// Computes clamped XAudio2 frequency ratio: clamp(rpm / ref_rpm, 0.5, 2.5).
// Returns min_engine_pitch_ratio when rpm or ref_rpm is non-finite or <= 0.
[[nodiscard]] float compute_engine_pitch(float rpm, float ref_rpm) noexcept;

// Computes throttle presence multiplier: 0.25 + 0.75 * clamp(throttle, 0, 1).
// Off-throttle keeps idle presence so lift-off never hard-cuts.
[[nodiscard]] float compute_throttle_scale(float throttle) noexcept;

// Evaluates equal-power crossfade gains and per-layer pitch ratios for `band_rpms`.
// - If `rpm < 0` or non-finite, all output gains are 0 (engine off / invalid entity).
// - When `ref_rpm_override > 0`, every band pitches against `rpm / ref_rpm_override`.
// - When `ref_rpm_override <= 0`, each band pitches against its own recorded `band_rpms[i]`.
// Returns the number of bands written (0 on invalid input).
[[nodiscard]] std::size_t compute_engine_mix(std::span<const float> band_rpms, float rpm, float throttle,
                                             float ref_rpm_override, std::span<EngineBandMix> out_mix) noexcept;

struct EngineLoopAsset {
    std::vector<std::uint8_t> wav;
    float rpm = 0.0f;
};

struct EngineBindOptions {
    float ref_rpm_override = 0.0f; // <= 0 uses each band's own rpm as pitch=1
    std::uint32_t throttle_control = 0u;
    Reach reach{3.0, 60.0, 1.0};
};

struct EngineLoopVoice {
    std::uint32_t voice_id = 0u;
    float rpm = 0.0f;
};

struct EngineAudioBind {
    std::uint32_t id = 0u;
    vise::NativeHandle vehicle{};
    float ref_rpm_override = 0.0f;
    std::uint32_t throttle_control = 0u;
    float last_rpm = -1.0f;
    std::vector<EngineLoopVoice> layers;
};

struct EngineAudioScriptState {
    std::vector<std::uint32_t> owned_banks;
    std::vector<EngineAudioBind> binds;
    std::uint32_t next_bind_id = 1u;
};

// Low-level native bridges (safe when natives are unavailable: return false).
[[nodiscard]] bool native_bank_register(vise::Host& host, std::uint32_t bank_hash) noexcept;
[[nodiscard]] bool native_bank_loaded(vise::Host& host, std::uint32_t bank_hash) noexcept;
[[nodiscard]] bool native_bank_unregister(vise::Host& host, std::uint32_t bank_hash) noexcept;
[[nodiscard]] bool native_get_vehicle_rpm(vise::Host& host, vise::NativeHandle vehicle, float& out_rpm) noexcept;
[[nodiscard]] bool native_get_control_normal(vise::Host& host, std::int32_t pad_index, std::uint32_t control_hash,
                                             float& out_value) noexcept;
[[nodiscard]] bool native_get_entity_coords(vise::Host& host, vise::NativeHandle entity,
                                            vise::Vec3& out_pos) noexcept;

// Script-scoped audio bank operations (auto-unregistered on script unload).
[[nodiscard]] bool engine_audio_bank_register(vise::Host& host, EngineAudioScriptState& state,
                                              std::uint32_t bank_hash) noexcept;
[[nodiscard]] bool engine_audio_bank_loaded(vise::Host& host, std::uint32_t bank_hash) noexcept;
[[nodiscard]] bool engine_audio_bank_unregister(vise::Host& host, EngineAudioScriptState& state,
                                                std::uint32_t bank_hash) noexcept;

// Binds 1..4 decoded WAV loop layers to `vehicle`. Returns non-zero bind id, or 0 on failure.
[[nodiscard]] std::uint32_t engine_audio_bind(const void* owner, EngineAudioScriptState& state,
                                              vise::NativeHandle vehicle, std::vector<EngineLoopAsset> loops,
                                              const EngineBindOptions& opts) noexcept;

// Unbinds and stops all voices for `bind_id`. Returns true if found.
bool engine_audio_unbind(const void* owner, EngineAudioScriptState& state, std::uint32_t bind_id) noexcept;

// Updates RPM, throttle, position, crossfade gains, and pitch ratios on the script thread.
void engine_audio_tick(const void* owner, vise::Host& host, EngineAudioScriptState& state) noexcept;

// Stops all bound engine voices and unregisters script-owned audio banks on unload.
void engine_audio_release(const void* owner, vise::Host& host, EngineAudioScriptState& state) noexcept;

} // namespace vise::luau
