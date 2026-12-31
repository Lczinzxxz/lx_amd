#include <vise/weather_wind_natives.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>
#include <limits>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::core {
namespace {

constexpr uintptr_t kMinValidPtr = 0x10000u;
#ifdef _WIN32
constexpr uintptr_t kMaxUserAddr = 0x00007FFFFFFEFFFFull;
#endif
constexpr double kMinWindDirLenSq = 1e-12;

struct GuardedMemcpyArgs {
    void* dst = nullptr;
    const void* src = nullptr;
    std::size_t size = 0u;
};

void guarded_memcpy_thunk(void* user)
{
    auto& args = *static_cast<GuardedMemcpyArgs*>(user);
    std::memcpy(args.dst, args.src, args.size);
}

struct CustomReadArgs {
    WeatherWindMemoryReadFn fn = nullptr;
    uintptr_t addr = 0u;
    void* dst = nullptr;
    std::size_t size = 0u;
    bool ok = false;
};

void custom_read_thunk(void* user)
{
    auto& args = *static_cast<CustomReadArgs*>(user);
    args.ok = args.fn(args.addr, args.dst, args.size);
}

struct CustomWriteArgs {
    WeatherWindMemoryWriteFn fn = nullptr;
    uintptr_t addr = 0u;
    const void* src = nullptr;
    std::size_t size = 0u;
    bool ok = false;
};

void custom_write_thunk(void* user)
{
    auto& args = *static_cast<CustomWriteArgs*>(user);
    args.ok = args.fn(args.addr, args.src, args.size);
}

#ifdef _WIN32
bool range_has_protection(uintptr_t addr, std::size_t size, DWORD required_mask) noexcept
{
    if (addr < kMinValidPtr || addr > kMaxUserAddr || size == 0u ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size ||
        (addr + size) > (kMaxUserAddr + 1u)) {
        return false;
    }
    uintptr_t cursor = addr;
    const uintptr_t end = addr + size;
    while (cursor < end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!::VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)))
            return false;
        if (mbi.State != MEM_COMMIT ||
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
            (mbi.Protect & required_mask) == 0u) {
            return false;
        }
        const uintptr_t region_end =
            reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        if (region_end <= cursor)
            return false;
        cursor = region_end;
    }
    return true;
}
#endif

void report_fault(WeatherWindNativesState& state,
                  const char* stage,
                  uintptr_t addr,
                  const FaultReport& report) noexcept
{
    state.disabled.store(true, std::memory_order_release);
    if (state.on_fault)
        state.on_fault(stage, reinterpret_cast<const void*>(addr), report);
}

bool ready_for_call(const WeatherWindNativesState* state) noexcept
{
    if (!state || state->disabled.load(std::memory_order_acquire))
        return false;
    if (state->thread_ready && !state->thread_ready())
        return false;
    return true;
}

bool read_state_bytes(WeatherWindNativesState& state,
                      const char* stage,
                      uintptr_t addr,
                      void* dst,
                      std::size_t size) noexcept
{
    if (!dst || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
    if (state.read_bytes) {
        CustomReadArgs args{state.read_bytes, addr, dst, size, false};
        const FaultReport report = invoke_guarded(custom_read_thunk, &args);
        if (report.faulted) {
            report_fault(state, stage, addr, report);
            return false;
        }
        return args.ok;
    }
#ifdef _WIN32
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kReadMask))
        return false;
#endif
    GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    const FaultReport report = invoke_guarded(guarded_memcpy_thunk, &args);
    if (report.faulted) {
        report_fault(state, stage, addr, report);
        return false;
    }
    return true;
}

bool write_state_bytes(WeatherWindNativesState& state,
                       const char* stage,
                       uintptr_t addr,
                       const void* src,
                       std::size_t size) noexcept
{
    if (!src || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
    if (state.write_bytes) {
        CustomWriteArgs args{state.write_bytes, addr, src, size, false};
        const FaultReport report = invoke_guarded(custom_write_thunk, &args);
        if (report.faulted) {
            report_fault(state, stage, addr, report);
            return false;
        }
        return args.ok;
    }
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWriteMask))
        return false;
#endif
    GuardedMemcpyArgs args{reinterpret_cast<void*>(addr), src, size};
    const FaultReport report = invoke_guarded(guarded_memcpy_thunk, &args);
    if (report.faulted) {
        report_fault(state, stage, addr, report);
        return false;
    }
    return true;
}

template <typename T>
bool read_val(WeatherWindNativesState& state, const char* stage, uintptr_t addr, T& out) noexcept
{
    return read_state_bytes(state, stage, addr, &out, sizeof(T));
}

template <typename T>
bool write_val(WeatherWindNativesState& state,
               const char* stage,
               uintptr_t addr,
               const T& val) noexcept
{
    return write_state_bytes(state, stage, addr, &val, sizeof(T));
}

bool read_clamped_weather_count(WeatherWindNativesState& state, uint32_t& out_count) noexcept
{
    out_count = 0u;
    uint32_t raw_count = 0u;
    if (!read_val(state, "weather_type_count", state.game.weather_type_count_addr, raw_count))
        return false;
    out_count = (std::min)(raw_count, weather_type_max_count);
    return true;
}

// ---------------------------------------------------------------------------
// Native Handlers
// ---------------------------------------------------------------------------

vise_status_t weather_type_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint32_t count = 0u;
    if (!read_clamped_weather_count(*state, count))
        return VISE_OK;

    ctx.set_return_i32(static_cast<int32_t>(count));
    return VISE_OK;
}

vise_status_t weather_type_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const int32_t index = ctx.arg_i32(0);
    if (index < 0)
        return VISE_OK;

    uint32_t count = 0u;
    if (!read_clamped_weather_count(*state, count))
        return VISE_OK;
    const auto uindex = static_cast<uint32_t>(index);
    if (uindex >= count)
        return VISE_OK;

    uintptr_t table_ptr = 0u;
    if (!read_val(*state, "weather_table_ptr", state->game.weather_type_table_ptr_addr, table_ptr) ||
        table_ptr < kMinValidPtr) {
        return VISE_OK;
    }

    const uint64_t byte_offset =
        static_cast<uint64_t>(uindex) * static_cast<uint64_t>(weather_type_entry_stride);
    if (byte_offset > (std::numeric_limits<uintptr_t>::max)() - table_ptr)
        return VISE_OK;

    uint32_t name_hash = 0u;
    if (!read_val(*state, "weather_type_entry", table_ptr + static_cast<uintptr_t>(byte_offset),
                  name_hash)) {
        return VISE_OK;
    }

    ctx.set_return_u64(name_hash);
    return VISE_OK;
}

vise_status_t weather_get_snow_override_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_f32(weather_override_clear_value);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    float val = weather_override_clear_value;
    if (!read_val(*state, "snow_override_read", state->game.weather_snow_override_addr, val) ||
        !std::isfinite(val)) {
        return VISE_OK;
    }

    ctx.set_return_f32(val);
    return VISE_OK;
}

vise_status_t weather_set_snow_override_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const float value = ctx.arg_f32(0);
    if (!std::isfinite(value) || value < 0.0f || value > 1.0f)
        return VISE_OK;

    bool need_baseline = false;
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        need_baseline = !state->snow_modified;
    }

    float stock_before = weather_override_clear_value;
    if (need_baseline) {
        if (!read_val(*state, "snow_override_baseline", state->game.weather_snow_override_addr,
                      stock_before)) {
            return VISE_OK;
        }
        if (!std::isfinite(stock_before))
            stock_before = weather_override_clear_value;
    }

    if (!write_val(*state, "snow_override_write", state->game.weather_snow_override_addr, value))
        return VISE_OK;

    {
        std::lock_guard<std::mutex> lock(state->mutex);
        if (!state->snow_modified) {
            state->snow_stock = stock_before;
            state->snow_modified = true;
        }
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t weather_clear_snow_override_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    bool need_baseline = false;
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        need_baseline = !state->snow_modified;
    }

    float stock_before = weather_override_clear_value;
    if (need_baseline) {
        if (!read_val(*state, "snow_override_baseline", state->game.weather_snow_override_addr,
                      stock_before)) {
            return VISE_OK;
        }
        if (!std::isfinite(stock_before))
            stock_before = weather_override_clear_value;
    }

    const float clear_val = weather_override_clear_value;
    if (!write_val(*state, "snow_override_clear", state->game.weather_snow_override_addr, clear_val))
        return VISE_OK;

    {
        std::lock_guard<std::mutex> lock(state->mutex);
        if (!state->snow_modified) {
            state->snow_stock = stock_before;
            state->snow_modified = true;
        }
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t weather_get_wetness_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_f32(0.0f);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    float val = 0.0f;
    if (!read_val(*state, "surface_wetness_read", state->game.weather_surface_wetness_addr, val) ||
        !std::isfinite(val)) {
        return VISE_OK;
    }

    ctx.set_return_f32(val);
    return VISE_OK;
}

vise_status_t weather_set_wetness_override_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const float value = ctx.arg_f32(0);
    if (!std::isfinite(value) || value < 0.0f || value > 1.0f)
        return VISE_OK;

    bool need_baseline = false;
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        need_baseline = !state->wetness_modified;
    }

    float stock_before = weather_override_clear_value;
    if (need_baseline) {
        if (!read_val(*state, "wetness_override_baseline",
                      state->game.weather_wetness_override_addr, stock_before)) {
            return VISE_OK;
        }
        if (!std::isfinite(stock_before))
            stock_before = weather_override_clear_value;
    }

    if (!write_val(*state, "wetness_override_write", state->game.weather_wetness_override_addr,
                   value)) {
        return VISE_OK;
    }

    {
        std::lock_guard<std::mutex> lock(state->mutex);
        if (!state->wetness_modified) {
            state->wetness_stock = stock_before;
            state->wetness_modified = true;
        }
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t weather_clear_wetness_override_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    bool need_baseline = false;
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        need_baseline = !state->wetness_modified;
    }

    float stock_before = weather_override_clear_value;
    if (need_baseline) {
        if (!read_val(*state, "wetness_override_baseline",
                      state->game.weather_wetness_override_addr, stock_before)) {
            return VISE_OK;
        }
        if (!std::isfinite(stock_before))
            stock_before = weather_override_clear_value;
    }

    const float clear_val = weather_override_clear_value;
    if (!write_val(*state, "wetness_override_clear", state->game.weather_wetness_override_addr,
                   clear_val)) {
        return VISE_OK;
    }

    {
        std::lock_guard<std::mutex> lock(state->mutex);
        if (!state->wetness_modified) {
            state->wetness_stock = stock_before;
            state->wetness_modified = true;
        }
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t wind_set_direction_override_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 3u)
        return VISE_OK;

    const float x = ctx.arg_f32(0);
    const float y = ctx.arg_f32(1);
    const float z = ctx.arg_f32(2);
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z))
        return VISE_OK;

    const double dx = static_cast<double>(x);
    const double dy = static_cast<double>(y);
    const double dz = static_cast<double>(z);
    const double len_sq = dx * dx + dy * dy + dz * dz;
    if (!std::isfinite(len_sq) || len_sq <= kMinWindDirLenSq)
        return VISE_OK;

    const double len = std::sqrt(len_sq);
    if (!std::isfinite(len) || len <= 0.0)
        return VISE_OK;

    const std::array<float, 4> normalized{
        static_cast<float>(dx / len),
        static_cast<float>(dy / len),
        static_cast<float>(dz / len),
        0.0f,
    };
    if (!std::isfinite(normalized[0]) || !std::isfinite(normalized[1]) ||
        !std::isfinite(normalized[2])) {
        return VISE_OK;
    }

    bool need_baseline = false;
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        need_baseline = !state->wind_dir_modified;
    }

    std::array<float, 4> stock_vec{0.0f, 0.0f, 0.0f, 0.0f};
    uint8_t stock_active = 0u;
    if (need_baseline) {
        if (!read_val(*state, "wind_dir_vec_baseline", state->game.wind_dir_override_vec_addr,
                      stock_vec) ||
            !read_val(*state, "wind_dir_active_baseline", state->game.wind_dir_override_active_addr,
                      stock_active)) {
            return VISE_OK;
        }
    }

    // Write vector before enabling the active flag so the engine never reads a partial vector.
    const uint8_t active = 1u;
    if (!write_val(*state, "wind_dir_vec_write", state->game.wind_dir_override_vec_addr,
                   normalized) ||
        !write_val(*state, "wind_dir_active_write", state->game.wind_dir_override_active_addr,
                   active)) {
        return VISE_OK;
    }

    {
        std::lock_guard<std::mutex> lock(state->mutex);
        if (!state->wind_dir_modified) {
            state->wind_dir_stock_vec = stock_vec;
            state->wind_dir_stock_active = stock_active;
            state->wind_dir_modified = true;
        }
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t wind_clear_direction_override_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    bool need_baseline = false;
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        need_baseline = !state->wind_dir_modified;
    }

    std::array<float, 4> stock_vec{0.0f, 0.0f, 0.0f, 0.0f};
    uint8_t stock_active = 0u;
    if (need_baseline) {
        if (!read_val(*state, "wind_dir_vec_baseline", state->game.wind_dir_override_vec_addr,
                      stock_vec) ||
            !read_val(*state, "wind_dir_active_baseline", state->game.wind_dir_override_active_addr,
                      stock_active)) {
            return VISE_OK;
        }
    }

    const uint8_t inactive = 0u;
    if (!write_val(*state, "wind_dir_active_clear", state->game.wind_dir_override_active_addr,
                   inactive)) {
        return VISE_OK;
    }

    {
        std::lock_guard<std::mutex> lock(state->mutex);
        if (!state->wind_dir_modified) {
            state->wind_dir_stock_vec = stock_vec;
            state->wind_dir_stock_active = stock_active;
            state->wind_dir_modified = true;
        }
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t clock_get_ms_per_minute_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    int32_t ms = 0;
    if (!read_val(*state, "clock_ms_read", state->game.clock_ms_per_minute_addr, ms))
        return VISE_OK;

    ctx.set_return_i32(ms);
    return VISE_OK;
}

vise_status_t clock_set_ms_per_minute_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<WeatherWindNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const int32_t ms = ctx.arg_i32(0);
    if (ms == 0) {
        int32_t target = clock_default_ms_per_minute;
        {
            std::lock_guard<std::mutex> lock(state->mutex);
            if (state->clock_stock_captured)
                target = state->clock_stock_ms;
        }
        if (!write_val(*state, "clock_ms_restore", state->game.clock_ms_per_minute_addr, target))
            return VISE_OK;
        {
            std::lock_guard<std::mutex> lock(state->mutex);
            state->clock_modified = false;
        }
        ctx.set_return_u64(1u);
        return VISE_OK;
    }

    if (ms < clock_min_ms_per_minute || ms > clock_max_ms_per_minute)
        return VISE_OK;

    bool need_baseline = false;
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        need_baseline = !state->clock_stock_captured;
    }

    int32_t baseline = clock_default_ms_per_minute;
    if (need_baseline) {
        int32_t cur = 0;
        if (!read_val(*state, "clock_ms_baseline", state->game.clock_ms_per_minute_addr, cur))
            return VISE_OK;
        if (cur >= clock_min_ms_per_minute && cur <= clock_max_ms_per_minute)
            baseline = cur;
    }

    if (!write_val(*state, "clock_ms_write", state->game.clock_ms_per_minute_addr, ms))
        return VISE_OK;

    {
        std::lock_guard<std::mutex> lock(state->mutex);
        if (!state->clock_stock_captured) {
            state->clock_stock_ms = baseline;
            state->clock_stock_captured = true;
        }
        state->clock_modified = true;
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

} // namespace

void WeatherWindNativesState::reset_tracking() noexcept
{
    std::lock_guard<std::mutex> lock(mutex);
    snow_modified = false;
    snow_stock = weather_override_clear_value;
    wetness_modified = false;
    wetness_stock = weather_override_clear_value;
    wind_dir_modified = false;
    wind_dir_stock_vec = {0.0f, 0.0f, 0.0f, 0.0f};
    wind_dir_stock_active = 0u;
    clock_stock_captured = false;
    clock_modified = false;
    clock_stock_ms = clock_default_ms_per_minute;
}

void WeatherWindNativesState::restore_all_overrides() noexcept
{
    bool restore_snow = false;
    float snow_val = weather_override_clear_value;
    bool restore_wetness = false;
    float wetness_val = weather_override_clear_value;
    bool restore_wind = false;
    std::array<float, 4> wind_vec{0.0f, 0.0f, 0.0f, 0.0f};
    uint8_t wind_active = 0u;
    bool restore_clock = false;
    int32_t clock_val = clock_default_ms_per_minute;

    {
        std::lock_guard<std::mutex> lock(mutex);
        restore_snow = snow_modified;
        snow_val = snow_stock;
        snow_modified = false;

        restore_wetness = wetness_modified;
        wetness_val = wetness_stock;
        wetness_modified = false;

        restore_wind = wind_dir_modified;
        wind_vec = wind_dir_stock_vec;
        wind_active = wind_dir_stock_active;
        wind_dir_modified = false;

        restore_clock = clock_modified;
        clock_val = clock_stock_ms;
        clock_modified = false;
    }

    if (disabled.load(std::memory_order_acquire))
        return;

    if (restore_snow && game.weather_snow_override_addr >= kMinValidPtr) {
        (void)write_val(*this, "teardown_snow_override", game.weather_snow_override_addr, snow_val);
        if (disabled.load(std::memory_order_acquire))
            return;
    }

    if (restore_wetness && game.weather_wetness_override_addr >= kMinValidPtr) {
        (void)write_val(*this, "teardown_wetness_override", game.weather_wetness_override_addr,
                        wetness_val);
        if (disabled.load(std::memory_order_acquire))
            return;
    }

    if (restore_wind && game.wind_dir_override_vec_addr >= kMinValidPtr &&
        game.wind_dir_override_active_addr >= kMinValidPtr) {
        if (wind_active == 0u) {
            (void)write_val(*this, "teardown_wind_active", game.wind_dir_override_active_addr,
                            wind_active);
            if (!disabled.load(std::memory_order_acquire)) {
                (void)write_val(*this, "teardown_wind_vec", game.wind_dir_override_vec_addr,
                                wind_vec);
            }
        } else {
            (void)write_val(*this, "teardown_wind_vec", game.wind_dir_override_vec_addr, wind_vec);
            if (!disabled.load(std::memory_order_acquire)) {
                (void)write_val(*this, "teardown_wind_active", game.wind_dir_override_active_addr,
                                wind_active);
            }
        }
        if (disabled.load(std::memory_order_acquire))
            return;
    }

    if (restore_clock && game.clock_ms_per_minute_addr >= kMinValidPtr) {
        (void)write_val(*this, "teardown_clock_ms", game.clock_ms_per_minute_addr, clock_val);
    }
}

bool resolve_weather_wind_game(uint64_t image_base,
                               uint32_t image_size,
                               WeatherWindGame& out) noexcept
{
    out = {};
    if (image_base < kMinValidPtr || image_size < weather_wind_min_image_size)
        return false;
    if (image_base > (std::numeric_limits<uintptr_t>::max)() - static_cast<uint64_t>(image_size))
        return false;

    const auto rva_fits = [image_size](uintptr_t rva, std::size_t bytes) noexcept -> bool {
        return bytes <= static_cast<std::size_t>(image_size) &&
               rva <= static_cast<uintptr_t>(image_size) - bytes;
    };
    if (!rva_fits(weather_type_count_rva, sizeof(uint32_t)) ||
        !rva_fits(weather_type_table_ptr_rva, sizeof(uintptr_t)) ||
        !rva_fits(weather_surface_wetness_rva, sizeof(float)) ||
        !rva_fits(weather_snow_override_rva, sizeof(float)) ||
        !rva_fits(weather_wetness_override_rva, sizeof(float)) ||
        !rva_fits(wind_dir_override_vec_rva, sizeof(float) * 4u) ||
        !rva_fits(wind_dir_override_active_rva, sizeof(uint8_t)) ||
        !rva_fits(clock_ms_per_minute_rva, sizeof(int32_t))) {
        return false;
    }

    const auto base = static_cast<uintptr_t>(image_base);
    out.image_base = image_base;
    out.image_size = image_size;
    out.weather_type_count_addr = base + weather_type_count_rva;
    out.weather_type_table_ptr_addr = base + weather_type_table_ptr_rva;
    out.weather_surface_wetness_addr = base + weather_surface_wetness_rva;
    out.weather_snow_override_addr = base + weather_snow_override_rva;
    out.weather_wetness_override_addr = base + weather_wetness_override_rva;
    out.wind_dir_override_vec_addr = base + wind_dir_override_vec_rva;
    out.wind_dir_override_active_addr = base + wind_dir_override_active_rva;
    out.clock_ms_per_minute_addr = base + clock_ms_per_minute_rva;
    return true;
}

bool default_weather_wind_read(uintptr_t addr, void* dst, std::size_t size) noexcept
{
    if (!dst || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
#ifdef _WIN32
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kReadMask))
        return false;
#endif
    GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool default_weather_wind_write(uintptr_t addr, const void* src, std::size_t size) noexcept
{
    if (!src || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWriteMask))
        return false;
#endif
    GuardedMemcpyArgs args{reinterpret_cast<void*>(addr), src, size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool default_weather_wind_writable(uintptr_t addr, std::size_t size) noexcept
{
    if (size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    return range_has_protection(addr, size, kWriteMask);
#else
    return true;
#endif
}

vise_status_t register_weather_wind_natives(NativeRegistry& registry,
                                            WeatherWindNativesState& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 12> entries{{
        {weather_type_count_hash, &weather_type_count_native, weather_type_count_name},
        {weather_type_at_hash, &weather_type_at_native, weather_type_at_name},
        {weather_get_snow_override_hash, &weather_get_snow_override_native,
         weather_get_snow_override_name},
        {weather_set_snow_override_hash, &weather_set_snow_override_native,
         weather_set_snow_override_name},
        {weather_clear_snow_override_hash, &weather_clear_snow_override_native,
         weather_clear_snow_override_name},
        {weather_get_wetness_hash, &weather_get_wetness_native, weather_get_wetness_name},
        {weather_set_wetness_override_hash, &weather_set_wetness_override_native,
         weather_set_wetness_override_name},
        {weather_clear_wetness_override_hash, &weather_clear_wetness_override_native,
         weather_clear_wetness_override_name},
        {wind_set_direction_override_hash, &wind_set_direction_override_native,
         wind_set_direction_override_name},
        {wind_clear_direction_override_hash, &wind_clear_direction_override_native,
         wind_clear_direction_override_name},
        {clock_get_ms_per_minute_hash, &clock_get_ms_per_minute_native,
         clock_get_ms_per_minute_name},
        {clock_set_ms_per_minute_hash, &clock_set_ms_per_minute_native,
         clock_set_ms_per_minute_name},
    }};
    for (const auto& entry : entries) {
        const vise_status_t st = registry.register_native(entry.hash, entry.fn, &state, entry.name);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

} // namespace vise::core
