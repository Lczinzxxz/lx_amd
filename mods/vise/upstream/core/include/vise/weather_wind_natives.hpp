#ifndef VISE_WEATHER_WIND_NATIVES_HPP
#define VISE_WEATHER_WIND_NATIVES_HPP

// Core VISE::_* built-in natives for live weather table enumeration,
// snow/wetness/wind-direction overrides, and clock day-speed control on
// VI 1.0.2.1 (game_scarlett_master.exe, ImageBase=0x140000000,
// SizeOfImage>=0x0B06D000).
//
// Verified against docs/re-deep/weather-time-water-1.0.2.1.md:
//   - Live weather table count     : RVA 0x0AB45E80 (u32, clamped to 256)
//   - Live weather table pointer   : RVA 0x0AB45EB8 (CWeatherType*, stride 0x38, u32 nameHash at +0x00)
//   - Live surface wetness         : RVA 0x0AB46220 (f32 g_surfaceWetness)
//   - Snow override global         : RVA 0x0AB46408 (f32 g_snowOverride; read by CWeather::UpdateSnow
//                                    0x01F6D020 when >= 0.0f; -0.01f clears)
//   - Wetness override global      : RVA 0x0AB46410 (f32 g_wetnessOverride; read by
//                                    CWeather::UpdateWetness 0x00D74BF0; -0.01f clears)
//   - Wind direction override vec  : RVA 0x09E70E10 (vec4 float[4] CWind::m_windDirOverrideVec)
//   - Wind direction override flag : RVA 0x09E70E20 (u8 CWind::m_windDirOverrideActive)
//   - Clock ms per game minute     : RVA 0x07F028E4 (i32 g_msPerGameMinute; stock default 5000)

#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>

namespace vise::core {

// Minimum PE image size covering stock 1.0.2.1 (0x0B06D000) and extended builds.
inline constexpr uint32_t weather_wind_min_image_size = 0x0B06D000u;

// Verified 1.0.2.1 RVAs.
inline constexpr uintptr_t weather_type_count_rva = 0x0AB45E80u;
inline constexpr uintptr_t weather_type_table_ptr_rva = 0x0AB45EB8u;
inline constexpr uintptr_t weather_surface_wetness_rva = 0x0AB46220u;
inline constexpr uintptr_t weather_snow_override_rva = 0x0AB46408u;
inline constexpr uintptr_t weather_wetness_override_rva = 0x0AB46410u;
inline constexpr uintptr_t wind_dir_override_vec_rva = 0x09E70E10u;
inline constexpr uintptr_t wind_dir_override_active_rva = 0x09E70E20u;
inline constexpr uintptr_t clock_ms_per_minute_rva = 0x07F028E4u;

// Verified 1.0.2.1 layout & validation bounds.
inline constexpr std::size_t weather_type_entry_stride = 0x38u;
inline constexpr uint32_t weather_type_max_count = 256u;
inline constexpr float weather_override_clear_value = -0.01f;
inline constexpr int32_t clock_min_ms_per_minute = 100;
inline constexpr int32_t clock_max_ms_per_minute = 600000;
inline constexpr int32_t clock_default_ms_per_minute = 5000;

// Public VISE::_* native hashes and canonical names.
inline constexpr uint64_t weather_type_count_hash = 0x5649534557544354ull; // "VISEWTCT"
inline constexpr const char* weather_type_count_name = "VISE::_WEATHER_TYPE_COUNT";

inline constexpr uint64_t weather_type_at_hash = 0x5649534557544154ull; // "VISEWTAT"
inline constexpr const char* weather_type_at_name = "VISE::_WEATHER_TYPE_AT";

inline constexpr uint64_t weather_get_snow_override_hash = 0x5649534557534E47ull; // "VISEWSNG"
inline constexpr const char* weather_get_snow_override_name = "VISE::_WEATHER_GET_SNOW_OVERRIDE";

inline constexpr uint64_t weather_set_snow_override_hash = 0x5649534557534E53ull; // "VISEWSNS"
inline constexpr const char* weather_set_snow_override_name = "VISE::_WEATHER_SET_SNOW_OVERRIDE";

inline constexpr uint64_t weather_clear_snow_override_hash = 0x5649534557534E43ull; // "VISEWSNC"
inline constexpr const char* weather_clear_snow_override_name =
    "VISE::_WEATHER_CLEAR_SNOW_OVERRIDE";

inline constexpr uint64_t weather_get_wetness_hash = 0x5649534557575447ull; // "VISEWWTG"
inline constexpr const char* weather_get_wetness_name = "VISE::_WEATHER_GET_WETNESS";

inline constexpr uint64_t weather_set_wetness_override_hash = 0x5649534557575453ull; // "VISEWWTS"
inline constexpr const char* weather_set_wetness_override_name =
    "VISE::_WEATHER_SET_WETNESS_OVERRIDE";

inline constexpr uint64_t weather_clear_wetness_override_hash = 0x5649534557575443ull; // "VISEWWTC"
inline constexpr const char* weather_clear_wetness_override_name =
    "VISE::_WEATHER_CLEAR_WETNESS_OVERRIDE";

inline constexpr uint64_t wind_set_direction_override_hash = 0x56495345574E4453ull; // "VISEWNDS"
inline constexpr const char* wind_set_direction_override_name =
    "VISE::_WIND_SET_DIRECTION_OVERRIDE";

inline constexpr uint64_t wind_clear_direction_override_hash = 0x56495345574E4443ull; // "VISEWNDC"
inline constexpr const char* wind_clear_direction_override_name =
    "VISE::_WIND_CLEAR_DIRECTION_OVERRIDE";

inline constexpr uint64_t clock_get_ms_per_minute_hash = 0x56495345434C4D47ull; // "VISECLMG"
inline constexpr const char* clock_get_ms_per_minute_name = "VISE::_CLOCK_GET_MS_PER_MINUTE";

inline constexpr uint64_t clock_set_ms_per_minute_hash = 0x56495345434C4D53ull; // "VISECLMS"
inline constexpr const char* clock_set_ms_per_minute_name = "VISE::_CLOCK_SET_MS_PER_MINUTE";

using WeatherWindMemoryReadFn = bool (*)(uintptr_t addr, void* dst, std::size_t size) noexcept;
using WeatherWindMemoryWriteFn = bool (*)(uintptr_t addr, const void* src, std::size_t size) noexcept;

struct WeatherWindGame {
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    uintptr_t weather_type_count_addr = 0u;
    uintptr_t weather_type_table_ptr_addr = 0u;
    uintptr_t weather_surface_wetness_addr = 0u;
    uintptr_t weather_snow_override_addr = 0u;
    uintptr_t weather_wetness_override_addr = 0u;
    uintptr_t wind_dir_override_vec_addr = 0u;
    uintptr_t wind_dir_override_active_addr = 0u;
    uintptr_t clock_ms_per_minute_addr = 0u;
};

struct WeatherWindNativesState {
    WeatherWindGame game{};
    bool (*thread_ready)() noexcept = nullptr;
    WeatherWindMemoryReadFn read_bytes = nullptr;
    WeatherWindMemoryWriteFn write_bytes = nullptr;
    void (*on_fault)(const char* stage, const void* target,
                     const FaultReport& report) noexcept = nullptr;

    std::atomic<bool> disabled{false};

    mutable std::mutex mutex{};
    bool snow_modified = false;
    float snow_stock = weather_override_clear_value;
    bool wetness_modified = false;
    float wetness_stock = weather_override_clear_value;
    bool wind_dir_modified = false;
    std::array<float, 4> wind_dir_stock_vec{0.0f, 0.0f, 0.0f, 0.0f};
    uint8_t wind_dir_stock_active = 0u;
    bool clock_stock_captured = false;
    bool clock_modified = false;
    int32_t clock_stock_ms = clock_default_ms_per_minute;

    // Resets baseline tracking without touching game memory.
    void reset_tracking() noexcept;

    // Restores any modified snow, wetness, wind-direction, and clock globals
    // back to their captured stock values. Safe to call during shutdown.
    void restore_all_overrides() noexcept;
};

// Resolves 1.0.2.1 weather, wind, and clock global addresses from `image_base` / `image_size`.
[[nodiscard]] bool resolve_weather_wind_game(uint64_t image_base,
                                             uint32_t image_size,
                                             WeatherWindGame& out) noexcept;

// Default fault-guarded process memory helpers (VirtualQuery + SEH on Windows).
[[nodiscard]] bool default_weather_wind_read(uintptr_t addr, void* dst, std::size_t size) noexcept;
[[nodiscard]] bool default_weather_wind_write(uintptr_t addr, const void* src,
                                              std::size_t size) noexcept;
[[nodiscard]] bool default_weather_wind_writable(uintptr_t addr, std::size_t size) noexcept;

// Registers all 12 VISE::_WEATHER_* / _WIND_* / _CLOCK_* natives into `registry`.
[[nodiscard]] vise_status_t register_weather_wind_natives(NativeRegistry& registry,
                                                          WeatherWindNativesState& state);

} // namespace vise::core

#endif // VISE_WEATHER_WIND_NATIVES_HPP
