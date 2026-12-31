#include "engine_audio.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <numbers>
#include <utility>

namespace vise::luau {
namespace {

constexpr double kHalfPi = std::numbers::pi * 0.5;

bool natives_ready(const vise::Host& host) noexcept
{
    return static_cast<bool>(host) && host.has_natives();
}

bool invoke_ok(vise::Host& host, std::uint64_t hash, vise::NativeCall& call) noexcept
{
    return natives_ready(host) && host.invoke_native(hash, &call.ctx) == VISE_OK;
}

void track_owned_bank(EngineAudioScriptState& state, std::uint32_t bank_hash) noexcept
{
    try {
        for (const std::uint32_t existing : state.owned_banks) {
            if (existing == bank_hash)
                return;
        }
        state.owned_banks.push_back(bank_hash);
    } catch (...) {
    }
}

void untrack_owned_bank(EngineAudioScriptState& state, std::uint32_t bank_hash) noexcept
{
    std::erase(state.owned_banks, bank_hash);
}

} // namespace

bool validate_engine_bands(std::span<const float> band_rpms) noexcept
{
    if (band_rpms.size() < min_engine_loops || band_rpms.size() > max_engine_loops)
        return false;
    float prev = 0.0f;
    for (const float rpm : band_rpms) {
        if (!std::isfinite(rpm) || rpm <= prev)
            return false;
        prev = rpm;
    }
    return true;
}

float compute_engine_pitch(float rpm, float ref_rpm) noexcept
{
    if (!std::isfinite(rpm) || !std::isfinite(ref_rpm) || rpm <= 0.0f || ref_rpm <= 0.0f)
        return min_engine_pitch_ratio;
    return std::clamp(rpm / ref_rpm, min_engine_pitch_ratio, max_engine_pitch_ratio);
}

float compute_throttle_scale(float throttle) noexcept
{
    const float clamped = std::isfinite(throttle) ? std::clamp(throttle, 0.0f, 1.0f) : 0.0f;
    return 0.25f + 0.75f * clamped;
}

std::size_t compute_engine_mix(std::span<const float> band_rpms, float rpm, float throttle,
                               float ref_rpm_override, std::span<EngineBandMix> out_mix) noexcept
{
    const std::size_t count = band_rpms.size();
    if (!validate_engine_bands(band_rpms) || out_mix.size() < count)
        return 0u;

    const bool use_override = std::isfinite(ref_rpm_override) && ref_rpm_override > 0.0f;
    for (std::size_t i = 0u; i < count; ++i) {
        const float ref = use_override ? ref_rpm_override : band_rpms[i];
        out_mix[i].gain = 0.0f;
        out_mix[i].pitch = compute_engine_pitch(rpm, ref);
    }

    if (!std::isfinite(rpm) || rpm < 0.0f)
        return count;

    const float throttle_scale = compute_throttle_scale(throttle);
    if (count == 1u) {
        out_mix[0].gain = throttle_scale;
        return count;
    }

    if (rpm <= band_rpms.front()) {
        out_mix[0].gain = throttle_scale;
        return count;
    }

    if (rpm >= band_rpms.back()) {
        out_mix[count - 1u].gain = throttle_scale;
        return count;
    }

    for (std::size_t i = 0u; i + 1u < count; ++i) {
        const float lo = band_rpms[i];
        const float hi = band_rpms[i + 1u];
        if (rpm >= lo && rpm <= hi) {
            const double span = static_cast<double>(hi) - static_cast<double>(lo);
            const double t = span > 0.0 ? std::clamp((static_cast<double>(rpm) - static_cast<double>(lo)) / span,
                                                     0.0, 1.0)
                                        : 0.0;
            const double angle = t * kHalfPi;
            out_mix[i].gain = static_cast<float>(std::cos(angle)) * throttle_scale;
            out_mix[i + 1u].gain = static_cast<float>(std::sin(angle)) * throttle_scale;
            break;
        }
    }
    return count;
}

bool native_bank_register(vise::Host& host, std::uint32_t bank_hash) noexcept
{
    if (bank_hash == 0u || !natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_u32(bank_hash))
        return false;
    if (!invoke_ok(host, kNativeRegisterScriptAudioBank, call))
        return false;
    return call.ctx.return_count == 0u || call.return_bool();
}

bool native_bank_loaded(vise::Host& host, std::uint32_t bank_hash) noexcept
{
    if (bank_hash == 0u || !natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_u32(bank_hash))
        return false;
    if (!invoke_ok(host, kNativeIsScriptAudioBankLoaded, call))
        return false;
    return call.ctx.return_count > 0u && call.return_bool();
}

bool native_bank_unregister(vise::Host& host, std::uint32_t bank_hash) noexcept
{
    if (bank_hash == 0u || !natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_u32(bank_hash))
        return false;
    if (!invoke_ok(host, kNativeUnregisterScriptAudioBank, call))
        return false;
    return call.ctx.return_count == 0u || call.return_bool();
}

bool native_get_vehicle_rpm(vise::Host& host, vise::NativeHandle vehicle, float& out_rpm) noexcept
{
    out_rpm = -1.0f;
    if (!vehicle.valid() || !natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(vehicle))
        return false;
    if (!invoke_ok(host, kNativeGetVehicleEnveffScale, call))
        return false;
    const float rpm = call.return_f32();
    if (!std::isfinite(rpm))
        return false;
    out_rpm = rpm;
    return true;
}

bool native_get_control_normal(vise::Host& host, std::int32_t pad_index, std::uint32_t control_hash,
                               float& out_value) noexcept
{
    out_value = 0.0f;
    if (control_hash == 0u || !natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_i32(pad_index) || !call.push_u32(control_hash))
        return false;
    if (!invoke_ok(host, kNativeGetControlNormal, call))
        return false;
    const float val = call.return_f32();
    if (!std::isfinite(val))
        return false;
    out_value = val;
    return true;
}

bool native_get_entity_coords(vise::Host& host, vise::NativeHandle entity, vise::Vec3& out_pos) noexcept
{
    out_pos = {};
    if (!entity.valid() || !natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(entity) || !call.push_bool(true))
        return false;
    if (!invoke_ok(host, kNativeGetEntityCoords, call))
        return false;
    const vise::Vec3 pos = call.return_vec3();
    if (!std::isfinite(pos.x) || !std::isfinite(pos.y) || !std::isfinite(pos.z))
        return false;
    out_pos = pos;
    return true;
}

bool engine_audio_bank_register(vise::Host& host, EngineAudioScriptState& state, std::uint32_t bank_hash) noexcept
{
    if (!native_bank_register(host, bank_hash))
        return false;
    track_owned_bank(state, bank_hash);
    return true;
}

bool engine_audio_bank_loaded(vise::Host& host, std::uint32_t bank_hash) noexcept
{
    return native_bank_loaded(host, bank_hash);
}

bool engine_audio_bank_unregister(vise::Host& host, EngineAudioScriptState& state, std::uint32_t bank_hash) noexcept
{
    untrack_owned_bank(state, bank_hash);
    return native_bank_unregister(host, bank_hash);
}

std::uint32_t engine_audio_bind(const void* owner, EngineAudioScriptState& state, vise::NativeHandle vehicle,
                                std::vector<EngineLoopAsset> loops, const EngineBindOptions& opts) noexcept
{
    if (owner == nullptr || !vehicle.valid() || state.binds.size() >= max_engine_binds)
        return 0u;
    if (loops.size() < min_engine_loops || loops.size() > max_engine_loops)
        return 0u;

    std::array<float, max_engine_loops> band_rpms{};
    for (std::size_t i = 0u; i < loops.size(); ++i)
        band_rpms[i] = loops[i].rpm;
    if (!validate_engine_bands(std::span<const float>(band_rpms.data(), loops.size())))
        return 0u;

    if (!spatial_has_room(loops.size()))
        return 0u;

    EngineAudioBind bind{};
    try {
        bind.layers.reserve(loops.size());
    } catch (...) {
        return 0u;
    }

    for (EngineLoopAsset& asset : loops) {
        // Start muted until the first script tick reads live RPM and vehicle position.
        const std::uint32_t voice_id =
            spatial_play_loop(owner, std::move(asset.wav), 0.0, 0.0, 0.0, opts.reach, 0.0f, 1.0f);
        if (voice_id == 0u) {
            for (const EngineLoopVoice& started : bind.layers)
                (void)spatial_stop(owner, started.voice_id);
            return 0u;
        }
        bind.layers.push_back(EngineLoopVoice{voice_id, asset.rpm});
    }

    bind.id = state.next_bind_id;
    state.next_bind_id = (state.next_bind_id == 0xFFFFFFFFu) ? 1u : (state.next_bind_id + 1u);
    bind.vehicle = vehicle;
    bind.ref_rpm_override = opts.ref_rpm_override;
    bind.throttle_control = opts.throttle_control;
    bind.last_rpm = -1.0f;

    try {
        state.binds.push_back(std::move(bind));
    } catch (...) {
        for (const EngineLoopVoice& started : bind.layers)
            (void)spatial_stop(owner, started.voice_id);
        return 0u;
    }
    return state.binds.back().id;
}

bool engine_audio_unbind(const void* owner, EngineAudioScriptState& state, std::uint32_t bind_id) noexcept
{
    for (auto it = state.binds.begin(); it != state.binds.end(); ++it) {
        if (it->id != bind_id)
            continue;
        for (const EngineLoopVoice& layer : it->layers)
            (void)spatial_stop(owner, layer.voice_id);
        state.binds.erase(it);
        return true;
    }
    return false;
}

void engine_audio_tick(const void* owner, vise::Host& host, EngineAudioScriptState& state) noexcept
{
    if (owner == nullptr || state.binds.empty())
        return;

    for (EngineAudioBind& bind : state.binds) {
        const std::size_t count = bind.layers.size();
        if (count == 0u || count > max_engine_loops)
            continue;

        float rpm = -1.0f;
        const bool rpm_ok = native_get_vehicle_rpm(host, bind.vehicle, rpm);
        bind.last_rpm = rpm_ok ? rpm : -1.0f;

        if (!rpm_ok || rpm < 0.0f) {
            for (const EngineLoopVoice& layer : bind.layers)
                (void)spatial_set_loop_gain(owner, layer.voice_id, 0.0f);
            continue;
        }

        float throttle = 1.0f;
        if (bind.throttle_control != 0u) {
            float raw_throttle = 0.0f;
            if (native_get_control_normal(host, 0, bind.throttle_control, raw_throttle))
                throttle = std::clamp(raw_throttle, 0.0f, 1.0f);
            else
                throttle = 0.0f;
        }

        std::array<float, max_engine_loops> band_rpms{};
        for (std::size_t i = 0u; i < count; ++i)
            band_rpms[i] = bind.layers[i].rpm;

        std::array<EngineBandMix, max_engine_loops> mix{};
        const std::size_t mixed =
            compute_engine_mix(std::span<const float>(band_rpms.data(), count), rpm, throttle, bind.ref_rpm_override,
                               std::span<EngineBandMix>(mix.data(), count));
        if (mixed != count)
            continue;

        vise::Vec3 pos{};
        const bool has_pos = native_get_entity_coords(host, bind.vehicle, pos);
        for (std::size_t i = 0u; i < count; ++i) {
            const EngineLoopVoice& layer = bind.layers[i];
            if (has_pos) {
                (void)spatial_update_loop(owner, layer.voice_id, static_cast<double>(pos.x),
                                          static_cast<double>(pos.y), static_cast<double>(pos.z), mix[i].gain,
                                          mix[i].pitch);
            } else {
                (void)spatial_update_loop(owner, layer.voice_id, std::numeric_limits<double>::quiet_NaN(),
                                          std::numeric_limits<double>::quiet_NaN(),
                                          std::numeric_limits<double>::quiet_NaN(), mix[i].gain, mix[i].pitch);
            }
        }
    }
}

void engine_audio_release(const void* owner, vise::Host& host, EngineAudioScriptState& state) noexcept
{
    for (const EngineAudioBind& bind : state.binds) {
        for (const EngineLoopVoice& layer : bind.layers)
            (void)spatial_stop(owner, layer.voice_id);
    }
    state.binds.clear();

    if (natives_ready(host)) {
        for (const std::uint32_t bank_hash : state.owned_banks)
            (void)native_bank_unregister(host, bank_hash);
    }
    state.owned_banks.clear();
}

} // namespace vise::luau
