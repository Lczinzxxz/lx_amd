#pragma once

#include <chrono>
#include <cstdint>
#include <limits>

namespace vise::core {

// Extra settle after the first script tick before any dummy D3D12/D3D11 device.
// Long enough for an in-flight NVIDIA pipeline compile to leave PipelineMake,
// short enough that an in-world session still gets its overlay quickly.
inline constexpr std::uint32_t overlay_init_delay_default_ms = 2000u;
inline constexpr std::uint32_t overlay_init_delay_min_ms = 0u;
inline constexpr std::uint32_t overlay_init_delay_max_ms = 120000u;
// Pause between retries when D3D12CreateDevice returns a transient boot error.
inline constexpr std::uint32_t overlay_probe_retry_ms = 500u;

// HRESULTs the NVIDIA driver returns while boot pipelines are still compiling.
// E_OUTOFMEMORY is 0x8007000E (the VODKA 0.7.7 / driver 621.14 failure).
inline constexpr std::uint32_t overlay_hr_out_of_memory = 0x8007000Eu;
inline constexpr std::uint32_t overlay_hr_device_removed = 0x887A0005u;
inline constexpr std::uint32_t overlay_hr_device_hung = 0x887A0006u;
inline constexpr std::uint32_t overlay_hr_device_reset = 0x887A0007u;

// When the live overlay installer may call D3D12CreateDevice / D3D11CreateDevice.
// `wait` means the dummy device must not be created yet.
// `probe` means boot is past the shader-compile window (or deferral is off).
enum class OverlayProbeAction : std::uint8_t {
    wait,
    probe,
};

struct OverlayBootPolicy {
    // Default true. False restores the 0.8.0 "D3D12Core + visible window" probe,
    // which deadlocks VODKA while nvwgf2umx is inside PipelineMake / PipelineWait.
    bool defer_until_ready = true;
    std::uint32_t init_delay_ms = overlay_init_delay_default_ms;
};

// Snapshot the installer can fill without touching DXGI. `graphics_runtime_ready`
// is the caller's own check (D3D12Core loaded, or Wine, plus a visible window).
// `peer_install_pending` keeps the core probe from running beside vise-menu's.
struct OverlayBootObservation {
    bool image_attached = false;
    bool runtime_active = false;
    std::uint64_t script_ticks = 0u;
    std::uint64_t ms_since_first_script_tick = 0u;
    bool graphics_runtime_ready = false;
    bool peer_install_pending = false;
};

// Pure decision used by vise_core and vise-menu. No Win32 calls, so unit tests
// cover the VODKA boot window (30-90s of shader compile, zero script ticks).
[[nodiscard]] constexpr OverlayProbeAction evaluate_overlay_probe(
    const OverlayBootPolicy& policy,
    const OverlayBootObservation& obs) noexcept
{
    if (policy.defer_until_ready) {
        // The game image must be mapped and the runtime active, and at least
        // one script tick must have run. VODKA reaches "window visible +
        // D3D12Core loaded" at frame 3, still inside boot pipeline compilation,
        // and the first script tick only happens after that work finishes.
        if (!obs.image_attached || !obs.runtime_active || obs.script_ticks == 0u)
            return OverlayProbeAction::wait;
        if (obs.ms_since_first_script_tick < static_cast<std::uint64_t>(policy.init_delay_ms))
            return OverlayProbeAction::wait;
    }
    if (!obs.graphics_runtime_ready || obs.peer_install_pending)
        return OverlayProbeAction::wait;
    return OverlayProbeAction::probe;
}

// True for driver failures that are a boot collision, not a permanent miss.
// Callers retry these. Hook-install failures (E_FAIL, E_INVALIDARG) are not listed.
[[nodiscard]] constexpr bool overlay_device_failure_is_transient(std::uint32_t hr) noexcept
{
    return hr == overlay_hr_out_of_memory || hr == overlay_hr_device_removed ||
           hr == overlay_hr_device_hung || hr == overlay_hr_device_reset;
}

// Steady clock in milliseconds. 0 is reserved for "no tick yet", so a clock
// that reports 0 is bumped to 1. Never throws.
[[nodiscard]] inline std::int64_t overlay_steady_ms_now() noexcept
{
    using Rep = std::chrono::milliseconds::rep;
    const Rep count = std::chrono::duration_cast<std::chrono::milliseconds>(
                          std::chrono::steady_clock::now().time_since_epoch())
                          .count();
    if (count <= static_cast<Rep>(0))
        return static_cast<std::int64_t>(1);
    constexpr Rep kMax = static_cast<Rep>(std::numeric_limits<std::int64_t>::max());
    if (count >= kMax)
        return std::numeric_limits<std::int64_t>::max();
    return static_cast<std::int64_t>(count);
}

} // namespace vise::core
