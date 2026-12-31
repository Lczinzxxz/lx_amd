#include <vise.hpp>
#include <vise_story.hpp>
#include <vise/anim_pose.hpp>
#include <vise/clothing_inventory.hpp>
#include <vise/item_catalog.hpp>
#include <vise/modshop_tables.hpp>
#include <vise/timecycle.hpp>
#include <vise/weapon_register.hpp>
#include <vise/weapon_tuning.hpp>
#include <vise/shop_catalog.hpp>
#include <vise/spawn_intercept.hpp>
#include <vise/subtitle.hpp>
#include <vise/text_labels.hpp>
#include <vise/vehicle_durability.hpp>
#include <vise_story_script.h>
#include <vise_luau.h>

#include "anim_runtime.hpp"
#include "directory_watch.hpp"
#include "vehicle_addons.hpp"
#include "weapon_catalog_runtime.hpp"
#include "guarded_read.hpp"
#include "hot_state.hpp"
#include "input_keys.hpp"
#include "input_pad.hpp"
#include "luau_config.hpp"
#include "native_marshal.hpp"
#include "engine_audio.hpp"
#include "opus_audio.hpp"
#include "package_watch.hpp"
#include "png_export.hpp"
#include "spatial_audio.hpp"
#include "storage.hpp"
#include "tree_watch.hpp"

#include <vise/mod_package.hpp>

#include <lua.h>
#include <luacode.h>
#include <lualib.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <bit>
#include <cctype>
#include <charconv>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <functional>
#include <limits>
#include <map>
#include <set>
#include <memory>
#include <mutex>
#include <new>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <system_error>
#include <thread>
#include <utility>
#include <vector>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <condition_variable>
#include <dlfcn.h>
#include <mutex>
#include <pthread.h>
#include <sys/stat.h>
#endif

namespace {

// A script's VM gets at most its budget (vise.ini max_memory_bytes, 16 MiB unless
// set, 8..32 MiB) from Script::allocate. Luau serves objects up to 1 KiB from its
// own pages (16 KiB, 32 KiB above 512 bytes), one page per size class for GC
// objects and another for plain blocks, so this counts pages, not live data: one
// page in every class is ~1.4 MiB by itself. A live-byte cap would need Luau's
// internal count and a page cap besides.
// Luau starts a collection when its heap reaches gcgoal % (LUAI_GCGOAL, 200) of
// what the last one left alive, and nothing collects to make room for an
// allocation: a script with a little over a third of its budget alive is refused
// memory while most of its heap is garbage, and then stays stuck (a refused
// allocation does no GC work). So, between ticks, a heap past half the budget
// gets a lower goal (Luau collects sooner), and one near the budget a full
// collection, at most once for each further 1/32 of the budget it grows.
constexpr int gc_goal_default = 200;
constexpr int gc_goal_tight = 140;
constexpr unsigned gc_full_logged = 3;
constexpr unsigned interrupt_limit = 120000;
constexpr const char* budget_exceeded_message = "Luau execution budget exceeded";
constexpr const char* time_library_key = "vise.time.os";
constexpr std::size_t handler_limit = 8;
constexpr std::size_t log_limit = 16;
constexpr std::size_t log_length = 256;
constexpr std::size_t max_native_name_in_error = 128;
constexpr int color_stack_limit = 64;
constexpr int font_stack_limit = 32;
constexpr int clip_stack_limit = 32;
constexpr std::size_t max_event_name_bytes = 128;
constexpr std::size_t max_event_subs_per_script = 64;
constexpr std::size_t max_exports_per_script = 64;
constexpr std::size_t max_export_name_bytes = 128;
constexpr std::size_t max_export_args = 16;
constexpr std::size_t max_export_results = 16;
constexpr std::size_t max_export_call_depth = 8;
constexpr std::size_t max_export_error_bytes = 512;
constexpr std::size_t max_event_emit_depth = 8;
constexpr std::size_t max_init_queued_events = 32;
constexpr std::size_t max_timers_per_script = 64;
constexpr double max_timer_delay_ms = 86400000.0;
constexpr double min_timer_interval_ms = 1.0;
constexpr std::string_view runtime_version = "0.2.0";
constexpr std::string_view runtime_engine = "luau";

std::filesystem::path utf8_path(std::string_view utf8)
{
    std::u8string bytes;
    bytes.reserve(utf8.size());
    for (unsigned char ch : utf8)
        bytes.push_back(static_cast<char8_t>(ch));
    return std::filesystem::path(bytes);
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
// Local copies so mmsystem.h is not included: that header pulls winmm.lib in
// with a pragma, and vise-luau.asi keeps a KERNEL32-only import table.
constexpr DWORD kSndAsync = 0x0001u;
constexpr DWORD kSndNoDefault = 0x0002u;
constexpr DWORD kSndMemory = 0x0004u;
constexpr DWORD kSndFilename = 0x00020000u;
using PlaySoundWFn = BOOL(WINAPI*)(LPCWSTR, HMODULE, DWORD);

PlaySoundWFn play_sound_fn = nullptr;

BOOL WINAPI load_play_sound_once(PINIT_ONCE, PVOID, PVOID*) noexcept
{
    const HMODULE mod = ::LoadLibraryExW(L"winmm.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (mod != nullptr)
        play_sound_fn = reinterpret_cast<PlaySoundWFn>(::GetProcAddress(mod, "PlaySoundW"));
    return TRUE;
}

PlaySoundWFn play_sound_w() noexcept
{
    static INIT_ONCE once = INIT_ONCE_STATIC_INIT;
    ::InitOnceExecuteOnce(&once, load_play_sound_once, nullptr, nullptr);
    return play_sound_fn;
}

// PlaySound reads an SND_MEMORY sound while it plays, so a decoded sound has
// to outlive the call that starts it. The sound before it is kept until the
// next one starts: the player thread may still be letting go of it. Neither
// is freed at unload, for the reason winmm.dll stays loaded.
struct DecodedSounds {
    SRWLOCK lock = SRWLOCK_INIT;
    std::vector<std::uint8_t> playing;
    std::vector<std::uint8_t> previous;
};

// Decodes an Ogg Opus file with the system's decoder and plays the result.
bool play_opus_file(PlaySoundWFn play, const std::filesystem::path& file) noexcept
{
    try {
        std::error_code ec;
        const std::uintmax_t size = std::filesystem::file_size(file, ec);
        if (ec || size == 0u || size > vise::luau::max_opus_file_bytes)
            return false;
        std::vector<std::uint8_t> bytes(static_cast<std::size_t>(size));
        std::ifstream in(file, std::ios::binary);
        if (!in.read(reinterpret_cast<char*>(bytes.data()), static_cast<std::streamsize>(bytes.size())))
            return false;
        std::optional<std::vector<std::uint8_t>> wav = vise::luau::decode_ogg_opus_to_wav(bytes);
        if (!wav)
            return false;

        static DecodedSounds& sounds = *new DecodedSounds;
        ::AcquireSRWLockExclusive(&sounds.lock);
        sounds.previous = std::move(sounds.playing);
        sounds.playing = std::move(*wav);
        const BOOL played = play(reinterpret_cast<LPCWSTR>(sounds.playing.data()), nullptr,
                                 kSndMemory | kSndAsync | kSndNoDefault);
        ::ReleaseSRWLockExclusive(&sounds.lock);
        return played != FALSE;
    } catch (...) {
        return false;
    }
}
#endif

void stop_script_audio() noexcept
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    // Playback lives in WinMM. Stop it before the script goes away so the wav
    // is not left locked. The module stays loaded: freeing it under SND_ASYNC
    // would race the player thread.
    if (const PlaySoundWFn play = play_sound_w())
        play(nullptr, nullptr, 0u);
#else
    // PengVIn Linux port: vise.audio.play's sound is the host clip; stop it the same way.
    vise::luau::host_stop_clip();
#endif
}

constexpr std::string_view runtime_platform() noexcept
{
#if defined(_WIN32)
    return "windows";
#elif defined(__linux__)
    return "linux";
#else
    return "unknown";
#endif
}

// Lightweight mutex using SRWLOCK on Windows so vise-luau.asi keeps strictly
// KERNEL32.dll-only static imports and avoids DLL unload destructor ordering issues.
class LightweightMutex {
public:
    void lock() noexcept
    {
#ifdef _WIN32
        ::AcquireSRWLockExclusive(&lock_);
        owner_tid_.store(::GetCurrentThreadId(), std::memory_order_release);
#else
        lock_.lock();
        owner_tid_.store(current_tid(), std::memory_order_release);
        has_owner_.store(true, std::memory_order_release);
#endif
    }

    bool try_lock_for(uint32_t timeout_ms) noexcept
    {
#ifdef _WIN32
        const auto deadline = std::chrono::steady_clock::now() +
                              std::chrono::milliseconds(timeout_ms);
        while (!::TryAcquireSRWLockExclusive(&lock_)) {
            if (std::chrono::steady_clock::now() >= deadline)
                return false;
            ::Sleep(1);
        }
        owner_tid_.store(::GetCurrentThreadId(), std::memory_order_release);
        return true;
#else
        if (!lock_.try_lock_for(std::chrono::milliseconds(timeout_ms)))
            return false;
        owner_tid_.store(current_tid(), std::memory_order_release);
        has_owner_.store(true, std::memory_order_release);
        return true;
#endif
    }

    void unlock() noexcept
    {
#ifdef _WIN32
        owner_tid_.store(0u, std::memory_order_release);
        ::ReleaseSRWLockExclusive(&lock_);
#else
        has_owner_.store(false, std::memory_order_release);
        owner_tid_.store(0u, std::memory_order_release);
        lock_.unlock();
#endif
    }

    bool owned_by_current_thread() const noexcept
    {
#ifdef _WIN32
        const DWORD tid = ::GetCurrentThreadId();
        return tid != 0u && owner_tid_.load(std::memory_order_acquire) == tid;
#else
        return has_owner_.load(std::memory_order_acquire) &&
               owner_tid_.load(std::memory_order_acquire) == current_tid();
#endif
    }

private:
#ifdef _WIN32
    SRWLOCK lock_ = SRWLOCK_INIT;
    std::atomic<DWORD> owner_tid_{0u};
#else
    static std::uint64_t current_tid() noexcept
    {
        const pthread_t self = ::pthread_self();
        std::uint64_t tid = 0u;
        constexpr std::size_t n = sizeof(self) < sizeof(tid) ? sizeof(self) : sizeof(tid);
        std::memcpy(&tid, &self, n);
        return tid;
    }

    std::timed_mutex lock_;
    std::atomic<bool> has_owner_{false};
    std::atomic<std::uint64_t> owner_tid_{0u};
#endif
};

std::uint64_t current_thread_token() noexcept
{
#ifdef _WIN32
    return static_cast<std::uint64_t>(::GetCurrentThreadId());
#else
    const pthread_t self = ::pthread_self();
    std::uint64_t tid = 0u;
    constexpr std::size_t n = sizeof(self) < sizeof(tid) ? sizeof(self) : sizeof(tid);
    std::memcpy(&tid, &self, n);
    return tid;
#endif
}

std::atomic<std::uint64_t> g_next_spawn_owner_id{1u};
// ReVISE: whether vise.ui.window draws in vise.ui.on_menu callbacks (vise_luau_set_script_windows).
std::atomic<bool> g_script_windows{false};
std::atomic<std::uint64_t> g_next_pose_owner_id{1u};
std::atomic<std::uint64_t> g_next_shop_owner_id{1u};
std::atomic<std::uint64_t> g_next_modshop_owner_id{1u};
std::atomic<std::uint64_t> g_next_durability_owner_id{1u};
std::atomic<std::uint64_t> g_next_timecycle_owner_id{1u};
std::atomic<std::uint64_t> g_next_weapon_tuning_owner_id{1u};

constexpr std::int64_t kPoseMaxTtlMs = 86400000LL * 365LL;

[[nodiscard]] bool pose_api_usable(const vise_anim_pose_api_v1* api) noexcept
{
    return api && api->ctx && api->size >= offsetof(vise_anim_pose_api_v1, resolve_ped_handle) && api->set_override &&
           api->clear_ped && api->clear_owner && api->is_hook_active;
}

[[nodiscard]] bool shop_api_usable(const vise_shop_catalog_api_v1* api) noexcept
{
    constexpr auto base =
        static_cast<uint32_t>(offsetof(vise_shop_catalog_api_v1, observed_collections));
    return api && api->ctx && api->size >= base && api->version == VISE_SHOP_CATALOG_API_VERSION &&
           api->add_item && api->remove_item && api->clear_owner && api->is_available &&
           api->get_observed_count;
}

[[nodiscard]] bool item_api_usable(const vise_item_catalog_api_v1* api) noexcept
{
    return api && api->ctx && api->size >= sizeof(vise_item_catalog_api_v1) &&
           api->version == VISE_ITEM_CATALOG_API_VERSION && api->register_item &&
           api->is_registered && api->registered_count && api->list_registered && api->is_available;
}

[[nodiscard]] bool weapon_api_usable(const vise_weapon_api_v1* api) noexcept
{
    return api && api->ctx && api->size >= sizeof(vise_weapon_api_v1) &&
           api->version == VISE_WEAPON_API_VERSION && api->register_weapon &&
           api->is_registered && api->registered_count && api->list_registered && api->is_available;
}

[[nodiscard]] bool shop_snapshot_ready(const vise_shop_catalog_api_v1* api) noexcept
{
    if (!shop_api_usable(api))
        return false;
    constexpr auto need = static_cast<uint32_t>(
        offsetof(vise_shop_catalog_api_v1, observed_collections) +
        sizeof(vise_shop_catalog_api_v1::observed_collections));
    return api->size >= need && api->observed_collections != nullptr;
}

[[nodiscard]] bool modshop_api_usable(const vise_modshop_api_v1* api) noexcept
{
    constexpr auto base = static_cast<uint32_t>(
        offsetof(vise_modshop_api_v1, stats) + sizeof(vise_modshop_api_v1::stats));
    return api && api->ctx && api->version == VISE_MODSHOP_API_VERSION && api->size >= base &&
           api->is_available && api->status && api->list_registered && api->list_shop_items &&
           api->get_part_status && api->stats;
}

[[nodiscard]] bool modshop_has_set_price(const vise_modshop_api_v1* api) noexcept
{
    constexpr auto need = static_cast<uint32_t>(
        offsetof(vise_modshop_api_v1, set_price) + sizeof(vise_modshop_api_v1::set_price));
    return modshop_api_usable(api) && api->size >= need && api->set_price != nullptr;
}

[[nodiscard]] bool modshop_has_get_price(const vise_modshop_api_v1* api) noexcept
{
    constexpr auto need = static_cast<uint32_t>(
        offsetof(vise_modshop_api_v1, get_price) + sizeof(vise_modshop_api_v1::get_price));
    return modshop_api_usable(api) && api->size >= need && api->get_price != nullptr;
}

[[nodiscard]] bool modshop_has_has_part(const vise_modshop_api_v1* api) noexcept
{
    constexpr auto need = static_cast<uint32_t>(
        offsetof(vise_modshop_api_v1, has_part) + sizeof(vise_modshop_api_v1::has_part));
    return modshop_api_usable(api) && api->size >= need && api->has_part != nullptr;
}

[[nodiscard]] bool durability_api_usable(const vise_vehicle_durability_api_v1* api) noexcept
{
    return api && api->ctx && api->version == VISE_VEHICLE_DURABILITY_API_VERSION &&
           api->size >= sizeof(vise_vehicle_durability_api_v1) && api->is_available &&
           api->add_crumple_rule && api->remove_crumple_rule && api->clear_owner_rules &&
           api->set_vehicle_dent_scale && api->set_glass_crash_safe &&
           api->set_windscreen_eject_safe && api->stats;
}

[[nodiscard]] bool timecycle_api_usable(const vise_timecycle_api_v1* api) noexcept
{
    return api && api->ctx && api->version == VISE_TIMECYCLE_API_VERSION &&
           api->size >= sizeof(vise_timecycle_api_v1) && api->is_available && api->status &&
           api->get_script_state && api->find_modifier && api->list_modifiers &&
           api->list_active_modifiers && api->get_var && api->push_modifier &&
           api->remove_modifier && api->set_var_override && api->remove_var_override &&
           api->apply_preset_json && api->clear_owner && api->stats;
}

[[nodiscard]] bool weapon_tuning_api_usable(const vise_weapon_tuning_api_v1* api) noexcept
{
    return api && api->ctx && api->version == VISE_WEAPON_TUNING_API_VERSION &&
           api->size >= sizeof(vise_weapon_tuning_api_v1) && api->is_available &&
           api->list_fields && api->find_field && api->list_weapons && api->get_field &&
           api->get_original_field && api->set_field && api->reset_field && api->clear_owner &&
           api->stats;
}

[[nodiscard]] bool story_script_api_usable(const vise_story_script_api_v1* api) noexcept
{
    return api && api->ctx && api->version == VISE_STORY_SCRIPT_API_VERSION &&
           api->size >= sizeof(vise_story_script_api_v1) && api->inspect && api->inspect_type &&
           api->list_types && api->launch && api->status;
}

const char* story_result_name(vise_story_result result) noexcept
{
    switch (result) {
    case VISE_STORY_IDLE: return "idle";
    case VISE_STORY_QUEUED: return "queued";
    case VISE_STORY_STARTED: return "started";
    case VISE_STORY_BUSY: return "busy";
    case VISE_STORY_NOT_LOADED: return "not_loaded";
    case VISE_STORY_NO_ENTRY: return "no_entry";
    case VISE_STORY_NEED_DESCRIPTOR: return "need_descriptor";
    case VISE_STORY_SIZE_MISMATCH: return "size_mismatch";
    case VISE_STORY_INVALID_TYPE: return "invalid_type";
    case VISE_STORY_POINTER_SLOT: return "pointer_slot";
    case VISE_STORY_UNAVAILABLE: return "unavailable";
    case VISE_STORY_GC_CHANGED: return "gc_changed";
    case VISE_STORY_START_FAILED: return "start_failed";
    case VISE_STORY_SETUP_FAILED: return "setup_failed";
    case VISE_STORY_TIMEOUT: return "timeout";
    case VISE_STORY_EXPIRED: return "expired";
    }
    return "unavailable";
}

using CoreGetApiFn = int(VISE_CALL*)(void* out_api, uint32_t api_size);

[[nodiscard]] CoreGetApiFn resolve_core_api_getter(const char* symbol_name) noexcept
{
    if (symbol_name == nullptr)
        return nullptr;
#ifdef _WIN32
#  ifdef PENGVIN_NATIVE
    HMODULE core = nullptr;
    if (!::GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            reinterpret_cast<LPCWSTR>(&resolve_core_api_getter), &core) ||
        !core)
        return nullptr;
#  else
    HMODULE core = ::GetModuleHandleW(L"vise_core.dll");
    if (!core)
        return nullptr;
#  endif
    FARPROC proc = ::GetProcAddress(core, symbol_name);
    if (!proc)
        return nullptr;
    CoreGetApiFn fn = nullptr;
    static_assert(sizeof(fn) == sizeof(proc));
    std::memcpy(&fn, &proc, sizeof(fn));
    return fn;
#else
    void* sym = nullptr;
    Dl_info dli{};
    if (::dladdr(reinterpret_cast<const void*>(&resolve_core_api_getter), &dli) != 0 &&
        dli.dli_fname != nullptr) {
        if (void* mod = ::dlopen(dli.dli_fname, RTLD_LAZY | RTLD_NOLOAD); mod != nullptr) {
            sym = ::dlsym(mod, symbol_name);
            ::dlclose(mod);
        }
    }
#ifdef RTLD_DEFAULT
    if (!sym)
        sym = ::dlsym(RTLD_DEFAULT, symbol_name);
#else
    if (!sym) {
        void* self = ::dlopen(nullptr, RTLD_LAZY);
        if (self != nullptr) {
            sym = ::dlsym(self, symbol_name);
            ::dlclose(self);
        }
    }
#endif
    if (!sym)
        return nullptr;
    CoreGetApiFn fn = nullptr;
    static_assert(sizeof(fn) == sizeof(sym));
    std::memcpy(&fn, &sym, sizeof(fn));
    return fn;
#endif
}
// 0 is a text_set claim that has not been committed yet. Live scripts start at 1.
std::atomic<std::uint64_t> g_next_text_owner_id{1u};

class ScopedLock {
public:
    explicit ScopedLock(LightweightMutex& mutex) noexcept : mutex_(mutex) { mutex_.lock(); }
    ~ScopedLock() noexcept { mutex_.unlock(); }
    ScopedLock(const ScopedLock&) = delete;
    ScopedLock& operator=(const ScopedLock&) = delete;

private:
    LightweightMutex& mutex_;
};

class TryScopedLock {
public:
    TryScopedLock(LightweightMutex& mutex, uint32_t timeout_ms) noexcept
        : mutex_(mutex), acquired_(mutex.try_lock_for(timeout_ms))
    {
    }
    ~TryScopedLock() noexcept
    {
        if (acquired_)
            mutex_.unlock();
    }
    bool acquired() const noexcept { return acquired_; }
    TryScopedLock(const TryScopedLock&) = delete;
    TryScopedLock& operator=(const TryScopedLock&) = delete;

private:
    LightweightMutex& mutex_;
    bool acquired_;
};

class ReentrantScopedLock {
public:
    explicit ReentrantScopedLock(LightweightMutex& mutex) noexcept
        : mutex_(mutex), acquired_(!mutex.owned_by_current_thread())
    {
        if (acquired_)
            mutex_.lock();
    }
    ~ReentrantScopedLock() noexcept
    {
        if (acquired_)
            mutex_.unlock();
    }
    ReentrantScopedLock(const ReentrantScopedLock&) = delete;
    ReentrantScopedLock& operator=(const ReentrantScopedLock&) = delete;

private:
    LightweightMutex& mutex_;
    bool acquired_;
};

constexpr std::size_t kDevEvalMaxJsonBytes = 1024u * 1024u;
constexpr std::size_t kDevEvalMaxDepth = 12u;
constexpr std::size_t kDevEvalMaxNodes = 4096u;
constexpr std::size_t kDevEvalMaxStringBytes = 64u * 1024u;
constexpr std::size_t kDevEvalMaxPrints = 256u;
constexpr std::size_t kDevEvalMaxPrintLineBytes = 4096u;
constexpr std::size_t kDevEvalMaxPrintTotalBytes = 256u * 1024u;
constexpr std::size_t kDevEvalMaxErrorBytes = 4096u;
constexpr uint32_t kDevEvalDefaultTimeoutMs = 2000u;
constexpr uint32_t kDevEvalMinTimeoutMs = 50u;
constexpr uint32_t kDevEvalMaxTimeoutMs = 10000u;
constexpr std::size_t kDevEvalMaxQueuedJobs = 32u;
constexpr std::size_t kDevEvalRetrySlackBytes = 32u;
constexpr uint32_t kDevScriptTickStalledMs = 5000u;

uint64_t dev_steady_now_ms() noexcept
{
    const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                        std::chrono::steady_clock::now().time_since_epoch())
                        .count();
    return ms > 0 ? static_cast<uint64_t>(ms) : 0u;
}

std::atomic<uint64_t> g_dev_last_tick_ms{0u};
std::atomic<uint64_t> g_dev_eval_started_ms{0u};
std::atomic<uint32_t> g_dev_eval_active{0u};
std::atomic<uint32_t> g_dev_eval_queued{0u};
std::atomic<uint32_t> g_dev_eval_timeout_ms{0u};

std::size_t valid_utf8_seq_len(std::string_view text, std::size_t pos) noexcept
{
    const auto b0 = static_cast<unsigned char>(text[pos]);
    if (b0 < 0x80u)
        return 1u;
    const std::size_t rem = text.size() - pos;
    if (b0 >= 0xC2u && b0 <= 0xDFu && rem >= 2u) {
        const auto b1 = static_cast<unsigned char>(text[pos + 1u]);
        if ((b1 & 0xC0u) == 0x80u)
            return 2u;
        return 0u;
    }
    if (b0 >= 0xE0u && b0 <= 0xEFu && rem >= 3u) {
        const auto b1 = static_cast<unsigned char>(text[pos + 1u]);
        const auto b2 = static_cast<unsigned char>(text[pos + 2u]);
        if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u)
            return 0u;
        if (b0 == 0xE0u && b1 < 0xA0u)
            return 0u;
        if (b0 == 0xEDu && b1 >= 0xA0u)
            return 0u; // UTF-16 surrogates are invalid UTF-8
        return 3u;
    }
    if (b0 >= 0xF0u && b0 <= 0xF4u && rem >= 4u) {
        const auto b1 = static_cast<unsigned char>(text[pos + 1u]);
        const auto b2 = static_cast<unsigned char>(text[pos + 2u]);
        const auto b3 = static_cast<unsigned char>(text[pos + 3u]);
        if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u || (b3 & 0xC0u) != 0x80u)
            return 0u;
        if (b0 == 0xF0u && b1 < 0x90u)
            return 0u;
        if (b0 == 0xF4u && b1 > 0x8Fu)
            return 0u;
        return 4u;
    }
    return 0u;
}

void dev_json_append_string(std::string& out, std::string_view text,
                            std::size_t max_string_bytes = kDevEvalMaxStringBytes)
{
    static constexpr char hex[] = "0123456789abcdef";
    const bool truncated = text.size() > max_string_bytes;
    const std::string_view slice = truncated ? text.substr(0u, max_string_bytes) : text;
    out.push_back('"');
    for (std::size_t i = 0u; i < slice.size();) {
        const auto ch = static_cast<unsigned char>(slice[i]);
        switch (ch) {
        case '"':
            out.append("\\\"");
            ++i;
            break;
        case '\\':
            out.append("\\\\");
            ++i;
            break;
        case '\b':
            out.append("\\b");
            ++i;
            break;
        case '\f':
            out.append("\\f");
            ++i;
            break;
        case '\n':
            out.append("\\n");
            ++i;
            break;
        case '\r':
            out.append("\\r");
            ++i;
            break;
        case '\t':
            out.append("\\t");
            ++i;
            break;
        default:
            if (ch < 0x20u) {
                const char esc[6] = {'\\', 'u', '0', '0', hex[(ch >> 4u) & 0x0Fu], hex[ch & 0x0Fu]};
                out.append(esc, sizeof(esc));
                ++i;
            } else if (ch < 0x80u) {
                out.push_back(static_cast<char>(ch));
                ++i;
            } else {
                const std::size_t seq = valid_utf8_seq_len(slice, i);
                if (seq > 0u) {
                    out.append(slice.data() + i, seq);
                    i += seq;
                } else {
                    const char esc[6] = {'\\', 'u', '0', '0', hex[(ch >> 4u) & 0x0Fu],
                                         hex[ch & 0x0Fu]};
                    out.append(esc, sizeof(esc));
                    ++i;
                }
            }
            break;
        }
    }
    if (truncated)
        out.append("...");
    out.push_back('"');
}

void dev_json_append_uint64(std::string& out, std::uint64_t val)
{
    char buf[32]{};
    const auto res = std::to_chars(buf, buf + sizeof(buf), val);
    if (res.ec == std::errc{})
        out.append(buf, static_cast<std::size_t>(res.ptr - buf));
    else
        out.push_back('0');
}

void dev_json_append_number(std::string& out, double num)
{
    if (std::isnan(num)) {
        out.append("\"NaN\"");
        return;
    }
    if (std::isinf(num)) {
        out.append(num < 0.0 ? "\"-Infinity\"" : "\"Infinity\"");
        return;
    }
    if (num == 0.0)
        num = 0.0;
    constexpr double kMaxExactInt = 9007199254740992.0; // 2^53
    if (std::trunc(num) == num && num >= -kMaxExactInt && num <= kMaxExactInt) {
        const auto iv = static_cast<std::int64_t>(num);
        char buf[32]{};
        const auto res = std::to_chars(buf, buf + sizeof(buf), iv);
        if (res.ec == std::errc{}) {
            out.append(buf, static_cast<std::size_t>(res.ptr - buf));
            return;
        }
    }
    char buf[64]{};
#if defined(__cpp_lib_to_chars) && __cpp_lib_to_chars >= 201611L
    const auto res = std::to_chars(buf, buf + sizeof(buf), num);
    if (res.ec == std::errc{}) {
        out.append(buf, static_cast<std::size_t>(res.ptr - buf));
        return;
    }
#endif
    const int written = std::snprintf(buf, sizeof(buf), "%.17g", num);
    if (written > 0 && static_cast<std::size_t>(written) < sizeof(buf)) {
        for (int i = 0; i < written; ++i) {
            if (buf[i] == ',')
                buf[i] = '.';
        }
        out.append(buf, static_cast<std::size_t>(written));
    } else {
        out.append("null");
    }
}

void dev_json_append_lua_value(lua_State* vm, int idx, std::string& out, std::size_t depth,
                               std::size_t& nodes, std::vector<const void*>& active_tables)
{
    if (out.size() >= kDevEvalMaxJsonBytes) {
        out.append("\"<truncated>\"");
        return;
    }
    if (++nodes > kDevEvalMaxNodes) {
        out.append("\"<truncated>\"");
        return;
    }
    const int abs_idx = lua_absindex(vm, idx);
    const int tp = lua_type(vm, abs_idx);
    switch (tp) {
    case LUA_TNONE:
    case LUA_TNIL:
        out.append("null");
        return;
    case LUA_TBOOLEAN:
        out.append(lua_toboolean(vm, abs_idx) != 0 ? "true" : "false");
        return;
    case LUA_TNUMBER:
        dev_json_append_number(out, lua_tonumber(vm, abs_idx));
        return;
    case LUA_TSTRING: {
        std::size_t len = 0u;
        const char* text = lua_tolstring(vm, abs_idx, &len);
        dev_json_append_string(out, std::string_view(text ? text : "", len));
        return;
    }
    case LUA_TVECTOR: {
        const float* v = lua_tovector(vm, abs_idx);
        if (!v) {
            out.append("null");
            return;
        }
        out.push_back('[');
        dev_json_append_number(out, static_cast<double>(v[0]));
        out.push_back(',');
        dev_json_append_number(out, static_cast<double>(v[1]));
        out.push_back(',');
        dev_json_append_number(out, static_cast<double>(v[2]));
        out.push_back(']');
        return;
    }
    case LUA_TBUFFER: {
        std::size_t len = 0u;
        (void)lua_tobuffer(vm, abs_idx, &len);
        out.append("\"<buffer:");
        dev_json_append_uint64(out, static_cast<std::uint64_t>(len));
        out.append(" bytes>\"");
        return;
    }
    case LUA_TTABLE: {
        if (depth >= kDevEvalMaxDepth) {
            out.append("\"<max depth>\"");
            return;
        }
        const void* ptr = lua_topointer(vm, abs_idx);
        if (ptr != nullptr &&
            std::find(active_tables.begin(), active_tables.end(), ptr) != active_tables.end()) {
            out.append("\"<cycle>\"");
            return;
        }
        if (!lua_checkstack(vm, 6)) {
            out.append("\"<stack limit>\"");
            return;
        }
        struct ActiveGuard {
            std::vector<const void*>& stack;
            bool pushed = false;
            ActiveGuard(std::vector<const void*>& s, const void* p) : stack(s)
            {
                if (p != nullptr) {
                    stack.push_back(p);
                    pushed = true;
                }
            }
            ~ActiveGuard()
            {
                if (pushed)
                    stack.pop_back();
            }
        } guard(active_tables, ptr);

        bool all_array_indices = true;
        std::size_t count = 0u;
        std::size_t max_index = 0u;
        lua_pushnil(vm);
        while (lua_next(vm, abs_idx) != 0) {
            ++count;
            if (all_array_indices) {
                if (lua_type(vm, -2) == LUA_TNUMBER) {
                    const double k = lua_tonumber(vm, -2);
                    if (std::isfinite(k) && std::trunc(k) == k && k >= 1.0 &&
                        k <= static_cast<double>(kDevEvalMaxNodes)) {
                        const auto iv = static_cast<std::size_t>(k);
                        if (iv > max_index)
                            max_index = iv;
                    } else {
                        all_array_indices = false;
                    }
                } else {
                    all_array_indices = false;
                }
            }
            lua_pop(vm, 1);
            if (count > kDevEvalMaxNodes)
                break;
        }

        if (count == 0u) {
            out.append("{}");
            return;
        }

        if (all_array_indices && max_index == count) {
            out.push_back('[');
            for (std::size_t i = 0u; i < count; ++i) {
                if (i > 0u)
                    out.push_back(',');
                if (out.size() >= kDevEvalMaxJsonBytes || nodes >= kDevEvalMaxNodes) {
                    out.append("\"<truncated>\"");
                    break;
                }
                lua_rawgeti(vm, abs_idx, static_cast<int>(i + 1u));
                dev_json_append_lua_value(vm, -1, out, depth + 1u, nodes, active_tables);
                lua_pop(vm, 1);
            }
            out.push_back(']');
            return;
        }

        struct TableField {
            std::string key;
            int key_ref = LUA_NOREF;
        };
        std::vector<TableField> fields;
        fields.reserve(std::min(count, kDevEvalMaxNodes));
        lua_pushnil(vm);
        while (lua_next(vm, abs_idx) != 0) {
            TableField field;
            const int kt = lua_type(vm, -2);
            if (kt == LUA_TSTRING) {
                std::size_t klen = 0u;
                const char* ks = lua_tolstring(vm, -2, &klen);
                field.key.assign(ks ? ks : "", std::min(klen, kDevEvalMaxStringBytes));
            } else if (kt == LUA_TNUMBER) {
                dev_json_append_number(field.key, lua_tonumber(vm, -2));
            } else if (kt == LUA_TBOOLEAN) {
                field.key = lua_toboolean(vm, -2) != 0 ? "true" : "false";
            } else {
                field.key = std::string("<") + lua_typename(vm, kt) + ">";
            }
            field.key_ref = lua_ref(vm, -2);
            fields.push_back(std::move(field));
            lua_pop(vm, 1);
            if (fields.size() >= kDevEvalMaxNodes) {
                lua_pop(vm, 1);
                break;
            }
        }
        std::sort(fields.begin(), fields.end(),
                  [](const TableField& a, const TableField& b) { return a.key < b.key; });

        out.push_back('{');
        bool first = true;
        for (const auto& field : fields) {
            if (out.size() >= kDevEvalMaxJsonBytes || nodes >= kDevEvalMaxNodes)
                break;
            if (!first)
                out.push_back(',');
            first = false;
            dev_json_append_string(out, field.key);
            out.push_back(':');
            lua_getref(vm, field.key_ref);
            lua_rawget(vm, abs_idx);
            dev_json_append_lua_value(vm, -1, out, depth + 1u, nodes, active_tables);
            lua_pop(vm, 1);
        }
        for (const auto& field : fields)
            lua_unref(vm, field.key_ref);
        out.push_back('}');
        return;
    }
    default:
        out.append("\"<");
        out.append(lua_typename(vm, tp));
        out.append(">\"");
        return;
    }
}

vise_status_t write_dev_json_out(std::string_view json, char* out_json, size_t out_cap,
                                 size_t* out_len) noexcept
{
    if (!out_json && out_cap != 0u)
        return VISE_ERR_INVALID_ARG;
    if (!out_json && !out_len)
        return VISE_ERR_INVALID_ARG;
    const std::size_t required = json.size() + 1u;
    if (!out_json || out_cap < required) {
        if (out_len)
            *out_len = required;
        return VISE_ERR_OUT_OF_MEMORY;
    }
    if (!json.empty())
        std::memcpy(out_json, json.data(), json.size());
    out_json[json.size()] = '\0';
    if (out_len)
        *out_len = json.size();
    return VISE_OK;
}

struct DevEvalJob {
    std::string code;
    uint32_t timeout_ms = kDevEvalDefaultTimeoutMs;
    bool done = false;
    bool cancelled = false;
    bool ok = false;
    std::string result_json = "null";
    std::vector<std::string> prints;
    std::string error;
    double elapsed_ms = 0.0;
};

struct DevReloadJob {
    bool done = false;
    bool ok = false;
    std::size_t reloaded = 0u;
    std::string message;
};

// Synchronizes DevBridge requests with Runtime::tick. Uses SRWLOCK + CONDITION_VARIABLE on
// Windows so vise-luau.asi keeps strictly KERNEL32.dll-only static imports.
struct DevBridgeState {
    DevBridgeState() noexcept
    {
#ifdef _WIN32
        ::InitializeSRWLock(&lock);
        ::InitializeConditionVariable(&cv);
#endif
    }

    void lock_state() noexcept
    {
#ifdef _WIN32
        ::AcquireSRWLockExclusive(&lock);
#else
        lock.lock();
#endif
    }

    void unlock_state() noexcept
    {
#ifdef _WIN32
        ::ReleaseSRWLockExclusive(&lock);
#else
        lock.unlock();
#endif
    }

    void wake_all() noexcept
    {
#ifdef _WIN32
        ::WakeAllConditionVariable(&cv);
#else
        cv.notify_all();
#endif
    }

    bool wait_until_done(const bool& done_flag, uint32_t timeout_ms) noexcept
    {
        const auto deadline =
            std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
#ifdef _WIN32
        ::AcquireSRWLockExclusive(&lock);
        while (!done_flag) {
            const auto now = std::chrono::steady_clock::now();
            if (now >= deadline)
                break;
            const auto remaining =
                std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now).count();
            const DWORD wait_ms =
                remaining <= 0 ? 1u : static_cast<DWORD>(std::min<long long>(remaining, 10000LL));
            (void)::SleepConditionVariableSRW(&cv, &lock, wait_ms, 0u);
        }
        const bool finished = done_flag;
        ::ReleaseSRWLockExclusive(&lock);
        return finished;
#else
        std::unique_lock<std::mutex> guard(lock);
        return cv.wait_until(guard, deadline, [&]() { return done_flag; });
#endif
    }

#ifdef _WIN32
    SRWLOCK lock = SRWLOCK_INIT;
    CONDITION_VARIABLE cv = CONDITION_VARIABLE_INIT;
#else
    std::mutex lock;
    std::condition_variable cv;
#endif
    std::vector<std::shared_ptr<DevEvalJob>> eval_queue;
    std::vector<std::shared_ptr<DevReloadJob>> reload_queue;
    bool force_reload_pending = false;
    bool shutdown = false;
};

std::string build_dev_eval_json(bool ok, std::string_view result_json,
                                const std::vector<std::string>& prints, std::string_view error,
                                double elapsed_ms, bool busy = false)
{
    std::string out;
    out.reserve(128u + result_json.size() + error.size());
    out.append("{\"ok\":");
    out.append(ok ? "true" : "false");
    if (busy)
        out.append(",\"busy\":true");
    out.append(",\"result\":");
    out.append(result_json.empty() ? "null" : result_json);
    out.append(",\"prints\":[");
    for (std::size_t i = 0u; i < prints.size(); ++i) {
        if (i > 0u)
            out.push_back(',');
        dev_json_append_string(out, prints[i], kDevEvalMaxPrintLineBytes);
    }
    out.append("],\"error\":");
    dev_json_append_string(out, error, kDevEvalMaxErrorBytes);
    out.append(",\"elapsed_ms\":");
    const double rounded_ms =
        (std::isfinite(elapsed_ms) && elapsed_ms >= 0.0)
            ? std::round(elapsed_ms * 1000.0) / 1000.0
            : 0.0;
    dev_json_append_number(out, rounded_ms);
    out.push_back('}');
    return out;
}

std::string build_dev_reload_json(bool ok, std::size_t reloaded, std::string_view message)
{
    std::string out;
    out.reserve(96u + message.size());
    out.append("{\"ok\":");
    out.append(ok ? "true" : "false");
    out.append(",\"reloaded\":");
    dev_json_append_uint64(out, static_cast<std::uint64_t>(reloaded));
    out.append(",\"message\":");
    dev_json_append_string(out, message, kDevEvalMaxErrorBytes);
    out.push_back('}');
    return out;
}

// Case-insensitive ASCII Jenkins One-At-A-Time hash (RAGE engine convention).
uint32_t compute_joaat(std::string_view text) noexcept
{
    uint32_t hash = 0;
    for (char ch : text) {
        auto byte = static_cast<unsigned char>(ch);
        if (byte >= 'A' && byte <= 'Z')
            byte = static_cast<unsigned char>(byte - 'A' + 'a');
        hash += static_cast<uint32_t>(byte);
        hash += (hash << 10u);
        hash ^= (hash >> 6u);
    }
    hash += (hash << 3u);
    hash ^= (hash >> 11u);
    hash += (hash << 15u);
    return hash;
}

// Case-sensitive raw-byte Jenkins One-At-A-Time hash (parEnumData / literal keys).
uint32_t compute_joaat_lit(std::string_view text) noexcept
{
    uint32_t hash = 0;
    for (char ch : text) {
        const auto byte = static_cast<unsigned char>(ch);
        hash += static_cast<uint32_t>(byte);
        hash += (hash << 10u);
        hash ^= (hash >> 6u);
    }
    hash += (hash << 3u);
    hash ^= (hash >> 11u);
    hash += (hash << 15u);
    return hash;
}

constexpr uint8_t mm3_model_lower(char ch) noexcept
{
    if (ch == '\\')
        return static_cast<uint8_t>('/');
    const auto byte = static_cast<uint8_t>(static_cast<unsigned char>(ch));
    if (byte >= static_cast<uint8_t>('A') && byte <= static_cast<uint8_t>('Z'))
        return static_cast<uint8_t>(byte - static_cast<uint8_t>('A') + static_cast<uint8_t>('a'));
    return byte;
}

constexpr uint64_t mm3_rotl64(uint64_t x, unsigned r) noexcept
{
    return (x << r) | (x >> (64u - r));
}

constexpr uint64_t mm3_fmix64(uint64_t k) noexcept
{
    k ^= k >> 33u;
    k *= 0xff51afd7ed558ccdULL;
    k ^= k >> 33u;
    k *= 0xc4ceb9fe1a85ec53ULL;
    k ^= k >> 33u;
    return k;
}

// Case-insensitive MurmurHash3_x64_128 low 64-bit hash (seed = 0, A-Z -> a-z, '\\' -> '/'),
// matching VI 1.0.2.1 CModelInfo / sdk/include/vise_game.hpp model_hash64().
uint64_t compute_mm3_64(std::string_view text) noexcept
{
    constexpr uint64_t c1 = 0x87c37b91114253d5ULL;
    constexpr uint64_t c2 = 0x4cf5ad432745937fULL;

    const std::size_t len = text.size();
    const std::size_t nblocks = len / 16u;
    uint64_t h1 = 0u;
    uint64_t h2 = 0u;

    for (std::size_t i = 0u; i < nblocks; ++i) {
        uint64_t k1 = 0u;
        uint64_t k2 = 0u;
        const std::size_t base = i * 16u;
        for (std::size_t b = 0u; b < 8u; ++b) {
            k1 |= static_cast<uint64_t>(mm3_model_lower(text[base + b])) << (b * 8u);
            k2 |= static_cast<uint64_t>(mm3_model_lower(text[base + 8u + b])) << (b * 8u);
        }

        k1 *= c1;
        k1 = mm3_rotl64(k1, 31u);
        k1 *= c2;
        h1 ^= k1;

        h1 = mm3_rotl64(h1, 27u);
        h1 += h2;
        h1 = h1 * 5u + 0x52dce729ULL;

        k2 *= c2;
        k2 = mm3_rotl64(k2, 33u);
        k2 *= c1;
        h2 ^= k2;

        h2 = mm3_rotl64(h2, 31u);
        h2 += h1;
        h2 = h2 * 5u + 0x38495ab5ULL;
    }

    const std::size_t tail = nblocks * 16u;
    uint64_t k1 = 0u;
    uint64_t k2 = 0u;

    switch (len & 15u) {
    case 15u: k2 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 14u])) << 48u; [[fallthrough]];
    case 14u: k2 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 13u])) << 40u; [[fallthrough]];
    case 13u: k2 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 12u])) << 32u; [[fallthrough]];
    case 12u: k2 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 11u])) << 24u; [[fallthrough]];
    case 11u: k2 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 10u])) << 16u; [[fallthrough]];
    case 10u: k2 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 9u])) << 8u; [[fallthrough]];
    case 9u:
        k2 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 8u]));
        k2 *= c2;
        k2 = mm3_rotl64(k2, 33u);
        k2 *= c1;
        h2 ^= k2;
        [[fallthrough]];
    case 8u: k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 7u])) << 56u; [[fallthrough]];
    case 7u: k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 6u])) << 48u; [[fallthrough]];
    case 6u: k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 5u])) << 40u; [[fallthrough]];
    case 5u: k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 4u])) << 32u; [[fallthrough]];
    case 4u: k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 3u])) << 24u; [[fallthrough]];
    case 3u: k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 2u])) << 16u; [[fallthrough]];
    case 2u: k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 1u])) << 8u; [[fallthrough]];
    case 1u:
        k1 ^= static_cast<uint64_t>(mm3_model_lower(text[tail + 0u]));
        k1 *= c1;
        k1 = mm3_rotl64(k1, 31u);
        k1 *= c2;
        h1 ^= k1;
        break;
    default:
        break;
    }

    h1 ^= static_cast<uint64_t>(len);
    h2 ^= static_cast<uint64_t>(len);

    h1 += h2;
    h2 += h1;

    h1 = mm3_fmix64(h1);
    h2 = mm3_fmix64(h2);

    h1 += h2;
    return h1;
}

using vise::luau::NativeSlotType;
using vise::luau::ParsedSignature;
using vise::luau::format_hex_u64;
using vise::luau::parse_hex_u64;
using vise::luau::parse_i64_string;
using vise::luau::parse_signature;
using vise::luau::parse_u64_string;

std::string_view lua_string_arg(lua_State* vm, int idx)
{
    std::size_t len = 0;
    const char* text = lua_tolstring(vm, idx, &len);
    return text != nullptr ? std::string_view(text, len) : std::string_view{};
}

int resolve_lua_vk_arg(lua_State* vm, int idx)
{
    const int arg_type = lua_type(vm, idx);
    if (arg_type == LUA_TNUMBER) {
        const double vk = lua_tonumber(vm, idx);
        if (!std::isfinite(vk) || vk < 0.0 || vk > 255.0 || std::trunc(vk) != vk)
            return -1;
        return static_cast<int>(vk);
    }
    if (arg_type == LUA_TSTRING) {
        std::size_t len = 0;
        const char* name = lua_tolstring(vm, idx, &len);
        return vise::luau::resolve_virtual_key(std::string_view(name, len));
    }
    luaL_typeerror(vm, idx, "number or string");
}

// A gamepad button or axis name. Unknown names are not an error: the caller answers
// false / 0 for them, the same as an unknown key name.
std::string_view check_lua_pad_name(lua_State* vm, int idx)
{
    if (lua_type(vm, idx) != LUA_TSTRING)
        luaL_typeerror(vm, idx, "string");
    std::size_t len = 0;
    const char* name = lua_tolstring(vm, idx, &len);
    return std::string_view(name, len);
}

bool lua_to_data_value(lua_State* vm, int idx, vise::luau::DataValue& out, std::size_t depth,
                       std::size_t& nodes, std::size_t max_nodes, std::size_t max_string_bytes,
                       const char*& err_msg)
{
    if (depth > vise::luau::max_data_depth) {
        err_msg = "table nesting depth limit exceeded";
        return false;
    }
    if (++nodes > max_nodes) {
        err_msg = "value exceeds node limit";
        return false;
    }

    const int abs_idx = lua_absindex(vm, idx);
    const int type = lua_type(vm, abs_idx);
    switch (type) {
    case LUA_TNIL:
        out = vise::luau::DataValue(nullptr);
        return true;
    case LUA_TBOOLEAN:
        out = vise::luau::DataValue(lua_toboolean(vm, abs_idx) != 0);
        return true;
    case LUA_TNUMBER: {
        const double num = lua_tonumber(vm, abs_idx);
        if (!std::isfinite(num)) {
            err_msg = "numbers must be finite";
            return false;
        }
        out = vise::luau::DataValue(num);
        return true;
    }
    case LUA_TSTRING: {
        std::size_t len = 0;
        const char* text = lua_tolstring(vm, abs_idx, &len);
        if (len > max_string_bytes) {
            err_msg = "string exceeds size limit";
            return false;
        }
        out = vise::luau::DataValue(std::string(text, len));
        return true;
    }
    case LUA_TTABLE: {
        if (!lua_checkstack(vm, 4)) {
            err_msg = "Luau stack overflow";
            return false;
        }

        bool saw_string = false;
        bool saw_int = false;
        std::size_t int_count = 0;
        std::size_t max_int_key = 0;

        lua_pushnil(vm);
        while (lua_next(vm, abs_idx) != 0) {
            const int kt = lua_type(vm, -2);
            if (kt == LUA_TSTRING) {
                saw_string = true;
            } else if (kt == LUA_TNUMBER) {
                const double k = lua_tonumber(vm, -2);
                if (!std::isfinite(k) || std::trunc(k) != k || k < 1.0 ||
                    k > static_cast<double>(max_nodes)) {
                    lua_pop(vm, 2);
                    err_msg = "table keys must be strings or 1..N array indices";
                    return false;
                }
                const auto idx_val = static_cast<std::size_t>(k);
                saw_int = true;
                ++int_count;
                if (idx_val > max_int_key)
                    max_int_key = idx_val;
            } else {
                lua_pop(vm, 2);
                err_msg = "table keys must be strings or 1..N array indices";
                return false;
            }
            if (saw_string && saw_int) {
                lua_pop(vm, 2);
                err_msg = "table cannot mix string and numeric keys";
                return false;
            }
            lua_pop(vm, 1);
        }

        if (!saw_string && !saw_int) {
            out = vise::luau::DataValue(vise::luau::DataObject{});
            return true;
        }

        if (saw_int) {
            if (max_int_key != int_count) {
                err_msg = "array table indices must be contiguous 1..N";
                return false;
            }
            vise::luau::DataArray arr(int_count);
            for (std::size_t i = 0; i < int_count; ++i) {
                lua_rawgeti(vm, abs_idx, static_cast<int>(i + 1u));
                vise::luau::DataValue elem;
                const bool ok = lua_to_data_value(vm, -1, elem, depth + 1u, nodes, max_nodes,
                                                  max_string_bytes, err_msg);
                lua_pop(vm, 1);
                if (!ok)
                    return false;
                arr[i] = std::move(elem);
            }
            out = vise::luau::DataValue(std::move(arr));
            return true;
        }

        vise::luau::DataObject obj;
        lua_pushnil(vm);
        while (lua_next(vm, abs_idx) != 0) {
            std::size_t klen = 0;
            const char* kstr = lua_tolstring(vm, -2, &klen);
            if (klen > vise::luau::max_storage_key_bytes) {
                lua_pop(vm, 2);
                err_msg = "table key exceeds length limit";
                return false;
            }
            std::string key(kstr, klen);
            vise::luau::DataValue val;
            const bool ok = lua_to_data_value(vm, -1, val, depth + 1u, nodes, max_nodes,
                                              max_string_bytes, err_msg);
            lua_pop(vm, 1);
            if (!ok) {
                lua_pop(vm, 1);
                return false;
            }
            obj.insert_or_assign(std::move(key), std::move(val));
        }
        out = vise::luau::DataValue(std::move(obj));
        return true;
    }
    default:
        err_msg = "unsupported value type (expected nil, boolean, number, string, or table)";
        return false;
    }
}

void push_data_value(lua_State* vm, const vise::luau::DataValue& val)
{
    luaL_checkstack(vm, 4, "data value stack");
    if (val.is_null()) {
        lua_pushnil(vm);
    } else if (val.is_bool()) {
        lua_pushboolean(vm, std::get<bool>(val.value) ? 1 : 0);
    } else if (val.is_number()) {
        lua_pushnumber(vm, std::get<double>(val.value));
    } else if (val.is_string()) {
        const auto& str = std::get<std::string>(val.value);
        lua_pushlstring(vm, str.data(), str.size());
    } else if (val.is_array()) {
        const auto& arr = std::get<vise::luau::DataArray>(val.value);
        lua_createtable(vm, static_cast<int>(arr.size()), 0);
        for (std::size_t i = 0; i < arr.size(); ++i) {
            push_data_value(vm, arr[i]);
            lua_rawseti(vm, -2, static_cast<int>(i + 1u));
        }
    } else if (val.is_object()) {
        const auto& obj = std::get<vise::luau::DataObject>(val.value);
        lua_createtable(vm, 0, static_cast<int>(obj.size()));
        for (const auto& [k, v] : obj) {
            lua_pushlstring(vm, k.data(), k.size());
            push_data_value(vm, v);
            lua_rawset(vm, -3);
        }
    } else {
        lua_pushnil(vm);
    }
}

void open_library(lua_State* vm, const char* name, lua_CFunction loader)
{
    lua_pushcfunction(vm, loader, name);
    lua_pushstring(vm, name);
    lua_call(vm, 1, 0);
}

// vise.time.* call the matching function of Luau's os library (kept in the registry), passing
// every argument and returning every result.
int call_time_library(lua_State* vm, const char* name)
{
    const int args = lua_gettop(vm);
    lua_getfield(vm, LUA_REGISTRYINDEX, time_library_key);
    lua_getfield(vm, -1, name);
    lua_remove(vm, -2);
    lua_insert(vm, 1);
    lua_call(vm, args, LUA_MULTRET);
    return lua_gettop(vm);
}

// Luau's os library casts these numbers to int or time_t without checking them, which is
// undefined behaviour for NaN, infinities and values out of range: refuse those first.
constexpr double max_time_seconds = 1e15;    // ~31 million years either side of 1970
// Luau's os.time works the date out in int arithmetic (365 * year, months folded into the
// year); fields within 10^6 keep that well inside int.
constexpr double max_date_field = 1e6;

void check_time_arg(lua_State* vm, int idx)
{
    if (lua_isnoneornil(vm, idx))
        return;
    const double value = luaL_checknumber(vm, idx);
    if (!std::isfinite(value) || std::fabs(value) > max_time_seconds)
        luaL_argerror(vm, idx, "time out of range");
}

int time_now(lua_State* vm)
{
    if (lua_istable(vm, 1)) {
        for (const char* field : {"year", "month", "day", "hour", "min", "sec"}) {
            lua_rawgetfield(vm, 1, field);
            if (lua_isnumber(vm, -1)) {
                const double value = lua_tonumber(vm, -1);
                if (!std::isfinite(value) || std::fabs(value) > max_date_field)
                    luaL_errorL(vm, "field '%s' is out of range in date table", field);
            }
            lua_pop(vm, 1);
        }
    }
    const int results = call_time_library(vm, "time");
    // Luau reads the fields as UTC and answers nil for a date before 1970, on every system;
    // say so instead of handing back a nil the types do not allow.
    if (results > 0 && lua_isnil(vm, -1))
        luaL_errorL(vm, "vise.time.now: dates before 1970 cannot be turned into a time");
    return results;
}

int time_date(lua_State* vm)
{
    check_time_arg(vm, 2);
    const int results = call_time_library(vm, "date");
    if (results > 0 && lua_isnil(vm, -1))
        luaL_errorL(vm, "vise.time.date: this time cannot be shown as a date on this system");
    return results;
}

int time_clock(lua_State* vm)
{
    return call_time_library(vm, "clock");
}

int time_diff(lua_State* vm)
{
    check_time_arg(vm, 1);
    check_time_arg(vm, 2);
    // Luau's os.difftime cuts both times to whole seconds first; subtract them as given.
    lua_pushnumber(vm, luaL_checknumber(vm, 1) - luaL_optnumber(vm, 2, 0.0));
    return 1;
}

// Calling a nil `print` only says "attempt to call a nil value"; name the replacement instead.
int removed_print(lua_State* vm)
{
    luaL_errorL(vm, "print is not available in VISE Luau; use vise.log(message)");
}

float check_finite_float(lua_State* vm, int idx, const char* err_msg)
{
    const double val = luaL_checknumber(vm, idx);
    const float f = static_cast<float>(val);
    if (!std::isfinite(val) || !std::isfinite(f))
        luaL_argerror(vm, idx, err_msg);
    return f;
}

float opt_finite_float(lua_State* vm, int idx, float fallback, const char* err_msg)
{
    if (lua_isnoneornil(vm, idx))
        return fallback;
    return check_finite_float(vm, idx, err_msg);
}

uint32_t parse_ui_color_target(lua_State* vm, int idx)
{
    const int arg_type = lua_type(vm, idx);
    if (arg_type == LUA_TNUMBER) {
        const double num = lua_tonumber(vm, idx);
        if (!std::isfinite(num) || std::trunc(num) != num || num < 0.0 ||
            num > static_cast<double>(VISE_LUAU_UI_COLOR_TITLE_BG)) {
            luaL_argerror(vm, idx, "UI color target id must be 0..5");
        }
        return static_cast<uint32_t>(num);
    }
    if (arg_type == LUA_TSTRING) {
        std::size_t len = 0;
        const char* name = lua_tolstring(vm, idx, &len);
        const std::string_view key(name, len);
        if (key == "window_bg")
            return VISE_LUAU_UI_COLOR_WINDOW_BG;
        if (key == "text")
            return VISE_LUAU_UI_COLOR_TEXT;
        if (key == "button")
            return VISE_LUAU_UI_COLOR_BUTTON;
        if (key == "button_hover")
            return VISE_LUAU_UI_COLOR_BUTTON_HOVER;
        if (key == "border")
            return VISE_LUAU_UI_COLOR_BORDER;
        if (key == "title_bg")
            return VISE_LUAU_UI_COLOR_TITLE_BG;
        luaL_argerror(vm, idx, "unknown UI color target");
    }
    luaL_typeerror(vm, idx, "number or string");
}

float read_opt_table_float(lua_State* vm, int table_idx, const char* field, float fallback)
{
    lua_getfield(vm, table_idx, field);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return fallback;
    }
    if (!lua_isnumber(vm, -1)) {
        lua_pop(vm, 1);
        luaL_errorL(vm, "window option '%s' must be a finite number", field);
    }
    const double val = lua_tonumber(vm, -1);
    lua_pop(vm, 1);
    const float f = static_cast<float>(val);
    if (!std::isfinite(val) || !std::isfinite(f))
        luaL_errorL(vm, "window option '%s' must be a finite number", field);
    return f;
}

bool read_opt_table_bool(lua_State* vm, int table_idx, const char* field)
{
    lua_getfield(vm, table_idx, field);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return false;
    }
    if (!lua_isboolean(vm, -1)) {
        lua_pop(vm, 1);
        luaL_errorL(vm, "window option '%s' must be a boolean", field);
    }
    const bool result = lua_toboolean(vm, -1) != 0;
    lua_pop(vm, 1);
    return result;
}

bool read_color_channel(lua_State* vm, int table_idx, const char* key, int index,
                        bool optional, float fallback, float& out)
{
    lua_getfield(vm, table_idx, key);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        lua_rawgeti(vm, table_idx, index);
    }
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        if (optional) {
            out = fallback;
            return true;
        }
        return false;
    }
    if (!lua_isnumber(vm, -1)) {
        lua_pop(vm, 1);
        return false;
    }
    const double val = lua_tonumber(vm, -1);
    lua_pop(vm, 1);
    const float f = static_cast<float>(val);
    if (!std::isfinite(val) || !std::isfinite(f))
        return false;
    out = f;
    return true;
}

bool read_opt_bg_color(lua_State* vm, int table_idx, std::array<float, 4>& rgba)
{
    lua_getfield(vm, table_idx, "bg");
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return false;
    }
    if (!lua_istable(vm, -1)) {
        lua_pop(vm, 1);
        luaL_errorL(vm, "window option 'bg' must be a {r, g, b, a} table");
    }
    const int bg_idx = lua_gettop(vm);
    const bool ok = read_color_channel(vm, bg_idx, "r", 1, false, 0.0f, rgba[0]) &&
                    read_color_channel(vm, bg_idx, "g", 2, false, 0.0f, rgba[1]) &&
                    read_color_channel(vm, bg_idx, "b", 3, false, 0.0f, rgba[2]) &&
                    read_color_channel(vm, bg_idx, "a", 4, true, 1.0f, rgba[3]);
    lua_pop(vm, 1);
    if (!ok)
        luaL_errorL(vm, "window option 'bg' requires finite numeric r, g, b[, a]");
    return true;
}

struct FreeDeleter {
    void operator()(char* ptr) const noexcept
    {
        std::free(ptr);
    }
};

struct LuaStateDeleter {
    void operator()(lua_State* vm) const noexcept
    {
        lua_close(vm);
    }
};

class Script;
struct Runtime;

class EventBus {
public:
    struct Subscription {
        uint64_t token = 0;
        std::string name;
        Script* owner = nullptr;
        int fn_ref = LUA_NOREF;
        bool active = false;
    };

    std::size_t emit_depth() const noexcept { return emit_depth_; }

    std::size_t active_listener_count() const noexcept
    {
        std::size_t count = 0;
        for (const auto& sub : subs_) {
            if (sub.active)
                ++count;
        }
        return count;
    }

    bool has_active_listener(std::string_view name) const noexcept
    {
        for (const auto& sub : subs_) {
            if (sub.active && sub.name == name)
                return true;
        }
        return false;
    }

    uint64_t subscribe(Script* owner, std::string name, int fn_ref, bool active)
    {
        std::size_t owned = 0;
        for (const auto& sub : subs_) {
            if (sub.owner == owner)
                ++owned;
        }
        if (owned >= max_event_subs_per_script)
            return 0u;
        const uint64_t token = ++next_token_;
        subs_.push_back({token, std::move(name), owner, fn_ref, active});
        return token;
    }

    bool unsubscribe(Script* owner, uint64_t token, lua_State* vm) noexcept
    {
        for (auto it = subs_.begin(); it != subs_.end(); ++it) {
            if (it->token == token && it->owner == owner) {
                const int ref = it->fn_ref;
                subs_.erase(it);
                if (vm && ref != LUA_NOREF)
                    lua_unref(vm, ref);
                return true;
            }
        }
        return false;
    }

    void activate_owner(Script* owner) noexcept
    {
        for (auto& sub : subs_) {
            if (sub.owner == owner)
                sub.active = true;
        }
        // The previous version of the file has unloaded by now; drop any entry it left.
        std::vector<std::string> mine;
        for (const auto& ex : exports_) {
            if (ex.owner == owner)
                mine.push_back(ex.name);
        }
        std::erase_if(exports_, [&](const Export& other) {
            return other.owner != owner &&
                   std::find(mine.begin(), mine.end(), other.name) != mine.end();
        });
        for (auto& ex : exports_) {
            if (ex.owner == owner)
                ex.active = true;
        }
    }

    void unsubscribe_owner(Script* owner) noexcept
    {
        std::erase_if(subs_, [owner](const Subscription& sub) { return sub.owner == owner; });
        std::erase_if(exports_, [owner](const Export& ex) { return ex.owner == owner; });
    }

    // vise.exports: functions a script offers to the others, by name.
    struct Export {
        std::string name;
        Script* owner = nullptr;
        // The file's name: a new version of the same file may provide a name its running
        // version holds, and takes it over when it activates.
        std::string owner_name;
        int fn_ref = LUA_NOREF;
        bool active = false;
    };

    enum class ProvideResult { ok, taken, limit };

    // `replaced_ref` is the owner's previous function for the name, for the caller to unref.
    ProvideResult provide(Script* owner, std::string_view owner_name, std::string name, int fn_ref,
                          bool active, int& replaced_ref, std::string& taken_by)
    {
        replaced_ref = LUA_NOREF;
        std::size_t owned = 0;
        for (auto& ex : exports_) {
            if (ex.owner == owner) {
                if (ex.name == name) {
                    replaced_ref = std::exchange(ex.fn_ref, fn_ref);
                    return ProvideResult::ok;
                }
                ++owned;
            } else if (ex.name == name && ex.owner_name != owner_name) {
                taken_by = ex.owner_name;
                return ProvideResult::taken;
            }
        }
        if (owned >= max_exports_per_script)
            return ProvideResult::limit;
        exports_.push_back({std::move(name), owner, std::string(owner_name), fn_ref, active});
        return ProvideResult::ok;
    }

    // Returns the revoked function's ref (LUA_NOREF when the owner did not provide `name`).
    int revoke(Script* owner, std::string_view name) noexcept
    {
        for (auto it = exports_.begin(); it != exports_.end(); ++it) {
            if (it->owner == owner && it->name == name) {
                const int ref = it->fn_ref;
                exports_.erase(it);
                return ref;
            }
        }
        return LUA_NOREF;
    }

    // A version that is still loading calls its own new entries; everyone else the active ones.
    const Export* find_export(std::string_view name, const Script* caller) const noexcept
    {
        for (const auto& ex : exports_) {
            if (ex.name == name && ex.owner == caller && !ex.active)
                return &ex;
        }
        for (const auto& ex : exports_) {
            if (ex.name == name && ex.active)
                return &ex;
        }
        return nullptr;
    }

    std::vector<std::string> export_names() const
    {
        std::vector<std::string> names;
        for (const auto& ex : exports_) {
            if (ex.active)
                names.push_back(ex.name);
        }
        std::sort(names.begin(), names.end());
        names.erase(std::unique(names.begin(), names.end()), names.end());
        return names;
    }

    std::size_t& export_call_depth() noexcept { return export_call_depth_; }

    std::size_t emit(Script* emitter, std::string_view name, const vise::luau::DataValue& payload,
                     bool allow_natives, bool self_only, bool peers_only);

private:
    uint64_t next_token_ = 0;
    std::size_t emit_depth_ = 0;
    std::vector<Subscription> subs_;
    std::vector<Export> exports_;
    std::size_t export_call_depth_ = 0;
};

// Fingerprint the bytes actually compiled. A same-size edit inside the file clock's
// two-second window still counts. A settled file reuses its hash and is not opened.
// A missing or unreadable dependency can later become usable.
using vise::luau::ModuleVersion;
using vise::luau::ModuleVersions;
using vise::luau::flat_shadow_key;
constexpr std::size_t max_watched_modules_per_script = 64;
// The game's picture dictionary rejects names over this many bytes (game_ui text_max).
constexpr std::size_t max_picture_name_bytes = 255u;

// Module names are compared as file identities: case-insensitive only where the
// filesystem is (Windows), exact on case-sensitive filesystems.
bool same_module_identity(std::string_view lhs, std::string_view rhs) noexcept
{
#ifdef _WIN32
    if (lhs.size() != rhs.size())
        return false;
    for (std::size_t i = 0u; i < lhs.size(); ++i) {
        auto fold = [](char ch) {
            return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch - 'A' + 'a') : ch;
        };
        if (fold(lhs[i]) != fold(rhs[i]))
            return false;
    }
    return true;
#else
    return lhs == rhs;
#endif
}

const char* read_module_file(const std::filesystem::path& path, std::size_t limit,
                             std::string& source)
{
    std::ifstream file(path, std::ios::binary);
    if (!file)
        return "require() could not open module";
    source.clear();
    char block[8192];
    do {
        file.read(block, sizeof(block));
        if (file.bad() || (file.fail() && !file.eof()))
            return "require() failed to read module";
        const auto count = static_cast<std::size_t>(file.gcount());
        if (count > limit - source.size())
            return "require() module exceeds source size limit";
        source.append(block, count);
    } while (!file.eof());
    return nullptr;
}

// Size and write time as one attribute read returns them, for a file already resolved.
struct ModuleQuickStamp {
    std::uint64_t size = 0;
    std::int64_t modified = 0;
    bool operator==(const ModuleQuickStamp&) const = default;
};

struct ModuleFingerprint {
    std::uintmax_t file_size = 0;
    std::filesystem::file_time_type last_write_time{};
    ModuleVersion version;
    // Where the module resolved and its attributes then. A settled module whose
    // attributes still match is not resolved again: resolving checks every folder on
    // the way for links, which cost about 0.3 ms a module on Windows, and a script
    // with 64 modules paid that on every 250 ms poll.
    std::filesystem::path path;
    std::optional<ModuleQuickStamp> quick;
    // The folders from the scripts folder down to the module's: the full resolve
    // rejects a link or reparse point on any of them, so the quick path checks them too.
    std::vector<std::filesystem::path> folders;
};

// Folder checks already made this poll: every module of a mod shares the same few.
using ModuleFolderChecks = std::map<std::filesystem::path, bool>;

using ModuleFingerprintCache = std::map<std::string, ModuleFingerprint>;

struct ModuleStamp {
    std::uintmax_t file_size = 0;
    std::filesystem::file_time_type last_write_time{};
};

ModuleVersion hash_module_source(const std::string& source)
{
    return std::hash<std::string>{}(source);
}

// One attribute read without opening the file. None for a link, a reparse point, a
// folder or a file that is gone: those take the full resolve.
std::optional<ModuleQuickStamp> module_quick_stamp(const std::filesystem::path& file) noexcept
{
#ifdef _WIN32
    WIN32_FILE_ATTRIBUTE_DATA data{};
    if (!GetFileAttributesExW(file.c_str(), GetFileExInfoStandard, &data))
        return std::nullopt;
    if ((data.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0)
        return std::nullopt;
    ModuleQuickStamp stamp;
    stamp.size = (static_cast<std::uint64_t>(data.nFileSizeHigh) << 32) | data.nFileSizeLow;
    stamp.modified = static_cast<std::int64_t>(
        (static_cast<std::uint64_t>(data.ftLastWriteTime.dwHighDateTime) << 32) |
        data.ftLastWriteTime.dwLowDateTime);
    return stamp;
#else
    struct stat info{};
    if (::lstat(file.c_str(), &info) != 0 || !S_ISREG(info.st_mode))
        return std::nullopt;
    ModuleQuickStamp stamp;
    stamp.size = static_cast<std::uint64_t>(info.st_size);
#if defined(__APPLE__)
    stamp.modified = static_cast<std::int64_t>(info.st_mtimespec.tv_sec) * 1000000000 +
                     info.st_mtimespec.tv_nsec;
#else
    stamp.modified = static_cast<std::int64_t>(info.st_mtim.tv_sec) * 1000000000 +
                     info.st_mtim.tv_nsec;
#endif
    return stamp;
#endif
}

// A plain folder: no link, no reparse point. One attribute read, without opening it.
bool module_folder_plain(const std::filesystem::path& folder) noexcept
{
#ifdef _WIN32
    const DWORD attributes = GetFileAttributesW(folder.c_str());
    return attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_DIRECTORY) != 0 &&
           (attributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0;
#else
    struct stat info{};
    return ::lstat(folder.c_str(), &info) == 0 && S_ISDIR(info.st_mode);
#endif
}

bool module_folders_plain(const std::vector<std::filesystem::path>& folders,
                          ModuleFolderChecks* checks) noexcept
{
    try {
        for (const auto& folder : folders) {
            if (checks) {
                const auto [it, inserted] = checks->try_emplace(folder, false);
                if (inserted)
                    it->second = module_folder_plain(folder);
                if (!it->second)
                    return false;
            } else if (!module_folder_plain(folder)) {
                return false;
            }
        }
        return true;
    } catch (...) {
        return false;
    }
}

// The folders from `directory` down to `file`'s, or none when `file` is not under it
// (the quick path is then never used for that module).
std::vector<std::filesystem::path> module_folders(const std::filesystem::path& directory,
                                                  const std::filesystem::path& file)
{
    auto trimmed = [](std::filesystem::path path) {
        path = path.lexically_normal();
        if (!path.has_filename() && path.has_relative_path())
            path = path.parent_path();
        return path;
    };
    const auto root = trimmed(directory);
    std::vector<std::filesystem::path> folders;
    for (auto folder = file.parent_path(); folders.size() < 64u; folder = folder.parent_path()) {
        folders.push_back(folder);
        if (trimmed(folder) == root)
            return folders;
        if (folder == folder.parent_path())
            break;
    }
    return {};
}

// Size and mtime without opening the file. Symlinks are not modules.
std::optional<ModuleStamp> module_stamp(const std::filesystem::path& file)
{
    std::error_code ec;
    const auto linked = std::filesystem::symlink_status(file, ec);
    if (ec || !std::filesystem::is_regular_file(linked))
        return std::nullopt;
    const std::filesystem::directory_entry entry(file, ec);
    if (ec)
        return std::nullopt;
    ModuleStamp stamp;
    stamp.file_size = entry.file_size(ec);
    if (ec)
        return std::nullopt;
    stamp.last_write_time = entry.last_write_time(ec);
    if (ec)
        return std::nullopt;
    return stamp;
}

void store_module_fingerprint(ModuleFingerprintCache& cache, const std::filesystem::path& directory,
                              const std::string& key, const std::filesystem::path& path,
                              const ModuleStamp& stamp, const std::string& source,
                              std::optional<ModuleQuickStamp> quick)
{
    ModuleFingerprint fresh;
    fresh.file_size = stamp.file_size;
    fresh.last_write_time = stamp.last_write_time;
    fresh.version = hash_module_source(source);
    fresh.path = path;
    // `quick` must have been read before the full stamp and the source: a write after
    // it then leaves the file's attributes different from `quick`, and the next poll
    // takes the full path. Read after the source, it could match newer bytes than the
    // version kept here, and that edit would never be seen.
    fresh.quick = quick;
    if (fresh.quick) {
        fresh.folders = module_folders(directory, path);
        if (fresh.folders.empty())
            fresh.quick.reset();
    }
    cache.insert_or_assign(key, std::move(fresh));
}

const char* read_module(const std::filesystem::path& directory, std::string_view name,
                        std::size_t limit, std::string& source, std::string* file_key = nullptr);

// Hash of a require() module. Settled files reuse the cached hash and are not opened.
ModuleVersion module_version_cached(const std::filesystem::path& directory, const std::string& key,
                                    std::size_t limit, std::string& source, bool force_reload,
                                    ModuleFingerprintCache& cache,
                                    ModuleFolderChecks* folder_checks = nullptr)
{
    if (!force_reload) {
        const auto found = cache.find(key);
        if (found != cache.end() && found->second.version.has_value() && found->second.quick &&
            !vise::luau::metadata_within_grace(found->second.last_write_time)) {
            const auto quick = module_quick_stamp(found->second.path);
            if (quick && *quick == *found->second.quick &&
                module_folders_plain(found->second.folders, folder_checks))
                return found->second.version;
        }
    }
    const auto path = vise::luau::resolve_module_path(directory, key);
    if (!path) {
        cache.erase(key);
        return std::nullopt;
    }
    // Before the full stamp and the read (see store_module_fingerprint).
    const auto quick = module_quick_stamp(*path);
    const auto stamp = module_stamp(*path);
    if (!stamp) {
        cache.erase(key);
        return std::nullopt;
    }
    if (!force_reload) {
        const auto found = cache.find(key);
        if (found != cache.end() && found->second.file_size == stamp->file_size &&
            found->second.last_write_time == stamp->last_write_time &&
            found->second.version.has_value() &&
            !vise::luau::metadata_within_grace(stamp->last_write_time)) {
            // The kept version matches this full stamp, read after `quick`: from now on
            // the quick path may stand in for the resolve.
            if (quick && (found->second.path != *path || found->second.quick != quick)) {
                auto folders = module_folders(directory, *path);
                if (!folders.empty()) {
                    found->second.path = *path;
                    found->second.quick = quick;
                    found->second.folders = std::move(folders);
                }
            }
            return found->second.version;
        }
    }
    if (read_module(directory, key, limit, source) != nullptr) {
        cache.erase(key);
        return std::nullopt;
    }
    store_module_fingerprint(cache, directory, key, *path, *stamp, source, quick);
    return hash_module_source(source);
}

void remember_module_version(ModuleFingerprintCache& cache, const std::filesystem::path& directory,
                             const std::string& key, const std::string& source)
{
    const auto path = vise::luau::resolve_module_path(directory, key);
    if (!path) {
        cache.erase(key);
        return;
    }
    const auto stamp = module_stamp(*path);
    if (!stamp) {
        cache.erase(key);
        return;
    }
    // The source was read before this stamp, so no quick stamp: the next poll's full
    // check adds one once the stamp is confirmed.
    store_module_fingerprint(cache, directory, key, *path, *stamp, source, std::nullopt);
}

const char* read_module(const std::filesystem::path& directory, std::string_view name,
                        std::size_t limit, std::string& source, std::string* file_key)
{
    const auto path = vise::luau::resolve_module_path(directory, name);
    if (!path)
        return "require() rejected invalid or missing module";
    // One key per file: on Windows "Counter" and "counter" find the same file, and
    // canonical() spells it as it is on disk, so both names share one module.
    if (file_key != nullptr) {
        std::error_code canonical_ec;
        const auto canonical = std::filesystem::canonical(*path, canonical_ec);
        const auto key_utf8 = (canonical_ec ? *path : canonical).generic_u8string();
        file_key->assign(key_utf8.begin(), key_utf8.end());
    }
    return read_module_file(*path, limit, source);
}

// Background-watched cache for `%LOCALAPPDATA%\VISE\custom_menu_cmd.json`.
// Eliminates per-frame NTFS CreateFileW/ReadFile/parse_json syscalls when
// scripts call `vise.menu.poll_cmd()` every tick: on Windows, a sleeping
// background watcher waits on FindFirstChangeNotificationW and publishes a
// monotonic atomic sequence only when the mailbox actually changes, so idle
// script frames do a single atomic load (zero syscalls, zero locks, zero JSON
// parsing).
class MenuCmdCache {
public:
    struct Snapshot {
        bool has_cmd = false;
        std::string raw;
        std::string menu_id;
    };

    MenuCmdCache() = default;
    ~MenuCmdCache() noexcept { stop(); }

    MenuCmdCache(const MenuCmdCache&) = delete;
    MenuCmdCache& operator=(const MenuCmdCache&) = delete;

    bool initialized() const noexcept { return initialized_; }

    void stop() noexcept
    {
#ifdef _WIN32
        if (stop_event_ != nullptr)
            ::SetEvent(stop_event_);
        if (watcher_.joinable())
            watcher_.join();
        if (stop_event_ != nullptr) {
            ::CloseHandle(stop_event_);
            stop_event_ = nullptr;
        }
        if (wake_event_ != nullptr) {
            ::CloseHandle(wake_event_);
            wake_event_ = nullptr;
        }
#endif
    }

    void notify_dir_activity() noexcept
    {
#ifdef _WIN32
        if (wake_event_ != nullptr)
            ::SetEvent(wake_event_);
#endif
    }

    // Synchronous refresh (used on script load, initial poll, non-Windows periodic
    // refresh, or large dt ticks such as offline unit test dispatch(0.25)).
    void refresh_sync() noexcept
    {
        try {
            Snapshot fresh = read_from_disk();
            {
                std::lock_guard lock(mutex_);
                if (shared_.has_cmd != fresh.has_cmd || shared_.raw != fresh.raw) {
                    shared_ = std::move(fresh);
                    published_seq_.fetch_add(1u, std::memory_order_release);
                }
                local_ = shared_;
                local_seq_ = published_seq_.load(std::memory_order_acquire);
            }
            initialized_ = true;
            ensure_watcher_started();
        } catch (...) {
        }
    }

    // Called once per tick on the script thread (under runtime_mutex).
    void on_tick(double dt) noexcept
    {
        if (!initialized_)
            return;
        const double step = (std::isfinite(dt) && dt > 0.0) ? dt : 0.0;
#ifdef _WIN32
        // Live frames run at dt ~ 0.004..0.05s and rely exclusively on the zero-syscall
        // FindFirstChangeNotificationW background watcher. Large synthetic ticks (e.g.
        // offline test dispatch(0.25)) refresh deterministically once per tick.
        if (step >= 0.20)
            refresh_sync();
#else
        non_win_accum_ += step;
        if (non_win_accum_ >= 0.10) {
            non_win_accum_ = 0.0;
            refresh_sync();
        }
#endif
    }

    // Fast path called from Script::menu_poll_cmd on the script thread (under runtime_mutex).
    // Zero syscalls and zero locks when published_seq_ == local_seq_.
    const Snapshot& current(bool force_sync) noexcept
    {
        if (force_sync || !initialized_) {
            refresh_sync();
            return local_;
        }
        const std::uint64_t seq = published_seq_.load(std::memory_order_acquire);
        if (seq != local_seq_) {
            std::lock_guard lock(mutex_);
            local_ = shared_;
            local_seq_ = published_seq_.load(std::memory_order_acquire);
        }
        return local_;
    }

private:
    static std::string parse_menu_id(std::string_view command)
    {
        using namespace vise::luau;
        DataValue root;
        if (!parse_json(command, root, max_menu_bridge_bytes) || !root.is_object())
            return {};
        const auto& fields = std::get<DataObject>(root.value);
        const auto id = fields.find("menu_id");
        if (id == fields.end() || !id->second.is_string())
            return {};
        return std::get<std::string>(id->second.value);
    }

    static Snapshot read_from_disk() noexcept
    {
        Snapshot out{};
        try {
            auto raw = vise::luau::read_menu_bridge_cmd_json();
            if (raw && !raw->empty()) {
                out.has_cmd = true;
                out.menu_id = parse_menu_id(*raw);
                out.raw = std::move(*raw);
            }
        } catch (...) {
            out = {};
        }
        return out;
    }

    void ensure_watcher_started() noexcept
    {
#ifdef _WIN32
        if (watcher_.joinable())
            return;
        try {
            const auto dir = vise::luau::resolve_menu_bridge_dir();
            if (!dir || dir->empty())
                return;
            watch_dir_ = dir->lexically_normal();
            stop_event_ = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
            wake_event_ = ::CreateEventW(nullptr, FALSE, FALSE, nullptr);
            if (stop_event_ == nullptr || wake_event_ == nullptr) {
                stop();
                return;
            }
            watcher_ = std::thread(&MenuCmdCache::watcher_loop, this);
        } catch (...) {
            stop();
        }
#endif
    }

#ifdef _WIN32
    void publish_from_disk_background() noexcept
    {
        try {
            Snapshot fresh = read_from_disk();
            if (!fresh.has_cmd) {
                // Retry once after a tiny wait in case an atomic replace is mid-rename.
                if (::WaitForSingleObject(stop_event_, 2u) == WAIT_OBJECT_0)
                    return;
                fresh = read_from_disk();
            }
            std::lock_guard lock(mutex_);
            if (shared_.has_cmd != fresh.has_cmd || shared_.raw != fresh.raw) {
                shared_ = std::move(fresh);
                published_seq_.fetch_add(1u, std::memory_order_release);
            }
        } catch (...) {
        }
    }

    void watcher_loop() noexcept
    {
        HANDLE change = INVALID_HANDLE_VALUE;
        auto close_change = [&]() noexcept {
            if (change != INVALID_HANDLE_VALUE && change != nullptr)
                ::FindCloseChangeNotification(change);
            change = INVALID_HANDLE_VALUE;
        };
        auto try_open_change = [&]() noexcept -> bool {
            if (change != INVALID_HANDLE_VALUE)
                return true;
            const DWORD attrs = ::GetFileAttributesW(watch_dir_.c_str());
            if (attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0u ||
                (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0u) {
                return false;
            }
            constexpr DWORD kFilter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE |
                                      FILE_NOTIFY_CHANGE_LAST_WRITE;
            change = ::FindFirstChangeNotificationW(watch_dir_.c_str(), FALSE, kFilter);
            return change != INVALID_HANDLE_VALUE && change != nullptr;
        };

        for (;;) {
            if (try_open_change()) {
                HANDLE handles[3] = {stop_event_, wake_event_, change};
                const DWORD res = ::WaitForMultipleObjects(3u, handles, FALSE, INFINITE);
                if (res == WAIT_OBJECT_0)
                    break;
                if (res == WAIT_OBJECT_0 + 2u) {
                    // Re-arm BEFORE reading so no concurrent write is lost.
                    if (!::FindNextChangeNotification(change))
                        close_change();
                    publish_from_disk_background();
                } else if (res == WAIT_OBJECT_0 + 1u) {
                    publish_from_disk_background();
                } else {
                    close_change();
                    if (::WaitForSingleObject(stop_event_, 100u) == WAIT_OBJECT_0)
                        break;
                }
            } else {
                HANDLE handles[2] = {stop_event_, wake_event_};
                const DWORD res = ::WaitForMultipleObjects(2u, handles, FALSE, 250u);
                if (res == WAIT_OBJECT_0)
                    break;
                if (try_open_change())
                    publish_from_disk_background();
            }
        }
        close_change();
    }

    std::filesystem::path watch_dir_;
    HANDLE stop_event_ = nullptr;
    HANDLE wake_event_ = nullptr;
    std::thread watcher_;
#else
    double non_win_accum_ = 0.0;
#endif
    std::mutex mutex_;
    std::atomic<std::uint64_t> published_seq_{0u};
    Snapshot shared_{};
    Snapshot local_{};
    std::uint64_t local_seq_ = 0u;
    bool initialized_ = false;
};

// All VMs in a runtime share one mailbox. A script replaces only its own
// pages. Use the chunk name so a successful reload inherits the owner's slot.
class MenuRegistry {
    using Pages = vise::luau::DataArray;
    std::map<std::string, Pages> owners_;
    std::map<std::string, std::string, std::less<>> page_owners_;
    MenuCmdCache cmd_cache_;

public:
    bool accepts_menu_id(const std::string& owner, std::string_view menu_id) const noexcept
    {
        if (menu_id.empty())
            return false;
        const auto match = page_owners_.find(menu_id);
        return match != page_owners_.end() && match->second == owner;
    }

    bool accepts(const std::string& owner, std::string_view command) const
    {
        using namespace vise::luau;
        DataValue root;
        if (!parse_json(command, root, max_menu_bridge_bytes) || !root.is_object())
            return false;
        const auto& fields = std::get<DataObject>(root.value);
        const auto id = fields.find("menu_id");
        if (id == fields.end() || !id->second.is_string())
            return false;
        const auto match = page_owners_.find(std::get<std::string>(id->second.value));
        return match != page_owners_.end() && match->second == owner;
    }

    const MenuCmdCache::Snapshot& poll_cmd_cached(bool force_sync) noexcept
    {
        return cmd_cache_.current(force_sync);
    }

    void tick_cmd_cache(double dt) noexcept { cmd_cache_.on_tick(dt); }

    bool update(const std::string& owner, const Pages& pages, bool preview)
    {
        using namespace vise::luau;
        auto next = owners_;
        if (pages.empty())
            next.erase(owner);
        else
            next[owner] = pages;

        DataArray combined;
        std::map<std::string, std::string, std::less<>> ids;
        for (const auto& entry : next) {
            for (const auto& page : entry.second) {
                if (!page.is_object() || combined.size() >= 64u)
                    return false;
                const auto& fields = std::get<DataObject>(page.value);
                const auto it = fields.find("id");
                if (it == fields.end() || !it->second.is_string())
                    return false;
                const auto& raw = std::get<std::string>(it->second.value);
                // Match vise-menu's ID filtering before checking ownership.
                std::string id;
                for (char c : raw) {
                    if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                        (c >= '0' && c <= '9') || c == '_' || c == '-' || c == '.')
                        id.push_back(c);
                    if (id.size() == 64u)
                        break;
                }
                if (id.empty() || !ids.emplace(id, entry.first).second)
                    return false;
                combined.push_back(page);
            }
        }
        DataObject root;
        root.emplace("menus", std::move(combined));
        std::string json;
        if (!serialize_json(DataValue(std::move(root)), json, max_menu_bridge_bytes))
            return false;
        if (preview) {
            DataValue checked;
            return parse_json(json, checked, max_menu_bridge_bytes);
        }
        if (!write_menu_bridge_json(json))
            return false;
        cmd_cache_.notify_dir_activity();
        owners_.swap(next);
        page_owners_.swap(ids);
        return true;
    }

    void release(const std::string& owner, vise::Host host) noexcept
    {
        if (!owners_.contains(owner))
            return;
        try {
            if (update(owner, {}, false))
                return;
        } catch (...) {
        }
        owners_.erase(owner);
        std::erase_if(page_owners_, [&](const auto& entry) { return entry.second == owner; });
        host.log(VISE_LOG_WARN, "Could not remove unloaded script pages from custom_menu.json");
    }
};

class Script {
public:
    struct PerfStats {
        uint64_t ticks = 0;
        double last_ms = 0.0;
        double avg_ms = 0.0;
        double max_ms = 0.0;
        double total_ms = 0.0;
        double memory_kb = 0.0;
        std::size_t handlers = 0;
        std::size_t timers = 0;
    };

    ModuleVersions dependencies;

    Script(vise::Host host, Runtime* runtime_owner, MenuRegistry& menus,
           const std::optional<vise_luau_ui_bridge_v1>* ui_bridge_slot,
           EventBus* event_bus, vise::luau::ScriptStorage* shared_storage,
           std::optional<std::filesystem::path> owned_storage_path,
           bool storage_path_rejected = false,
           std::size_t max_storage_bytes = vise::luau::default_max_storage_bytes,
           bool enable_require = false,
           std::size_t max_memory_bytes = vise::luau::default_max_memory_bytes,
           std::optional<vise::luau::PackageInfo> package = std::nullopt)
        : host_(host), runtime_(runtime_owner), menus_(menus), ui_bridge_slot_(ui_bridge_slot),
          event_bus_(event_bus), storage_path_rejected_(storage_path_rejected),
          enable_require_(enable_require), memory_budget_(max_memory_bytes),
          package_(std::move(package)),
          vm_(lua_newstate(allocate, this))
    {
        menu_handlers_.fill(LUA_NOREF);
        hud_handlers_.fill(LUA_NOREF);
        unload_handlers_.fill(LUA_NOREF);
        spawn_owner_id_ = g_next_spawn_owner_id.fetch_add(1u, std::memory_order_relaxed);
        pose_owner_id_ = g_next_pose_owner_id.fetch_add(1u, std::memory_order_relaxed);
        shop_owner_id_ = g_next_shop_owner_id.fetch_add(1u, std::memory_order_relaxed);
        modshop_owner_id_ = g_next_modshop_owner_id.fetch_add(1u, std::memory_order_relaxed);
        durability_owner_id_ = g_next_durability_owner_id.fetch_add(1u, std::memory_order_relaxed);
        timecycle_owner_id_ = g_next_timecycle_owner_id.fetch_add(1u, std::memory_order_relaxed);
        weapon_tuning_owner_id_ =
            g_next_weapon_tuning_owner_id.fetch_add(1u, std::memory_order_relaxed);
        text_owner_id_ = g_next_text_owner_id.fetch_add(1u, std::memory_order_relaxed);
        if (shared_storage) {
            storage_ = shared_storage;
        } else if (owned_storage_path) {
            owned_storage_.emplace(std::move(*owned_storage_path), max_storage_bytes);
            storage_ = &*owned_storage_;
        } else {
            owned_storage_.emplace(std::filesystem::path{}, max_storage_bytes);
            storage_ = &*owned_storage_;
        }
    }

    ~Script() noexcept
    {
        // Failed initializers never enter unload().
        release_texture_sets();
        release_owned_subtitles(true);
        release_gameui_entries();
        release_spawn_entries();
        release_owned_canvases();
        release_anim_resources();
        release_pose_overrides();
        release_shop_entries();
        release_modshop_entries();
        release_durability_entries();
        release_timecycle_entries();
        release_weapon_tuning_entries();
        // Sounds started while loading, by a script whose load then failed.
        vise::luau::spatial_stop_all(this);
        if (event_bus_)
            event_bus_->unsubscribe_owner(this);
    }

    Script(const Script&) = delete;
    Script& operator=(const Script&) = delete;

    // Why a running script is being released. `reload` and `removed` happen on the script
    // tick; `shutdown` does not, so natives stay unavailable there.
    enum class UnloadReason { reload, removed, shutdown };

    bool load(const std::string& source, const char* chunk = "=offline Luau");
    bool dev_eval(std::string_view code, std::string& out_result_json,
                  std::vector<std::string>& out_prints, std::string& out_error);
    std::size_t memory_bytes() const noexcept { return used_; }
    const std::string& last_error() const noexcept { return last_error_; }

    // What a refused allocation is reported as: the budget, and where it is set.
    std::string memory_budget_message() const
    {
        return "Luau VM memory budget exceeded (" + std::to_string(memory_budget_ / 1024u) +
               " KiB; vise.ini max_memory_bytes sets it, 8..32 MiB)";
    }
    void activate();
    void tick(double dt);
    // O(1). False when this script has no on_tick and no other per-tick work.
    bool needs_tick() const noexcept
    {
        return handler_count_ != 0u || input_watch_count_ != 0 || pad_watched_ || dropped_logs_ != 0u ||
               !timers_.empty() || !gameui_setting_rows_.empty() || !anim_resources_.pending.empty() ||
               !engine_audio_.binds.empty() || used_ >= (memory_budget_ * 7u) / 8u;
    }
    void report_dropped_logs() noexcept;
    void unload(UnloadReason reason);
    // On a reload: calls this version's vise.hot.keep function and copies what it returns.
    // Null when it has none, or the copy failed (which is logged).
    std::unique_ptr<vise::luau::HotState> capture_hot_state();
    // What vise.hot.take() returns while the next version initializes.
    void set_hot_state(std::unique_ptr<vise::luau::HotState> state) noexcept
    {
        hot_incoming_ = std::move(state);
    }
    void release_owned_canvases() noexcept;
    void release_gameui_entries() noexcept;
    void release_gameui_text_keys() noexcept;
    void release_gameui_text_sets() noexcept;
    void release_gameui_settings_sections() noexcept;
    void release_gameui_settings_rows() noexcept;
    void release_owned_notices() noexcept;
    void release_gameui_pictures() noexcept;
    // `teardown` drops a handle even when clear returns false: the script is
    // going away and nothing will retry it. Unload keeps a failed handle so the
    // destructor can try once more.
    void release_owned_subtitles(bool teardown) noexcept;
    void release_anim_resources() noexcept;
    void release_pose_overrides() noexcept;
    void release_shop_entries() noexcept;
    void release_modshop_entries() noexcept;
    void release_durability_entries() noexcept;
    void release_timecycle_entries() noexcept;
    void release_weapon_tuning_entries() noexcept;
    void set_replacing_script(Script* running) noexcept { replacing_script_ = running; }
    void commit_modshop_and_durability() noexcept;
    void rollback_core_overrides(Script* running) noexcept;
    bool hold_gameui_picture(const vise_gameui_api_v1& bridge, uint64_t key) noexcept;
    bool hold_gameui_picture_once(const vise_gameui_api_v1& bridge, uint64_t key) noexcept;
    bool outside_tick() const noexcept { return loading_ || (!current_ && !in_tick_event_); }
    void release_spawn_entries() noexcept;
    void detach_spawn() noexcept { release_spawn_entries(); }
    vise_status_t release_radio_station(uint32_t id, bool discard) noexcept;
    void release_texture_sets() noexcept;
    void detach_gameui() noexcept
    {
        release_gameui_entries();
        release_texture_sets();
        for (const auto& row : gameui_setting_rows_) {
            if (row.callback != LUA_NOREF)
                lua_unref(vm_.get(), row.callback);
        }
        gameui_setting_rows_.clear();
        release_gameui_text_keys();
        release_gameui_text_sets();
        release_gameui_map_styles();
        release_gameui_map_sprites();
        release_gameui_map_rows();
        gameui_map_rows_.clear();
    }
    // For a new version that failed to start, before it is destroyed.
    void discard_gameui_map_styles(const Script* running) noexcept;
    void discard_gameui_map_sprites(const Script* running) noexcept;
    void publish_gameui_map_sprite_swaps() noexcept;
    void release_gameui_map_rows(const Script* restore = nullptr) noexcept;
    void inherit_gameui_map_rows(Script& retiring) noexcept;
    void dispatch_ui(bool overlay_open, const vise_luau_ui_bridge_v1& bridge);
    bool in_menu_handler_ = false; // an on_menu callback runs, not an on_hud one
    std::size_t live_menu_handler_count() const noexcept
    {
        std::size_t count = 0u;
        for (std::size_t i = 0u; i < menu_handler_count_; ++i) {
            if (menu_handlers_[i] != LUA_NOREF)
                ++count;
        }
        return count;
    }
    std::size_t live_hud_handler_count() const noexcept
    {
        std::size_t count = 0u;
        for (std::size_t i = 0u; i < hud_handler_count_; ++i) {
            if (hud_handlers_[i] != LUA_NOREF)
                ++count;
        }
        return count;
    }
    void invoke_event_listener(int fn_ref, const vise::luau::DataValue& payload,
                               bool allow_natives, bool same_script);
    // Runs one of this script's vise.exports functions for another script (or itself).
    bool invoke_export(int fn_ref, const std::vector<vise::luau::DataValue>& args,
                       std::vector<vise::luau::DataValue>& results, std::string& error,
                       bool allow_natives, bool same_script);
    void publish_init_logs() const noexcept;
    bool is_loading() const noexcept { return loading_; }
    const Runtime* owner_runtime() const noexcept { return runtime_; }
    const vise::luau::PackageInfo* package() const noexcept
    {
        return package_ ? &*package_ : nullptr;
    }
    // "@/<relative>" inside a package script -> the real file inside the package.
    // Returns nothing for flat scripts, non-package paths, and escapes.
    std::optional<std::filesystem::path> package_asset(std::string_view path) const
    {
        if (!package_ || !path.starts_with("@/"))
            return std::nullopt;
        return vise::luau::resolve_package_asset(*package_, path.substr(2u));
    }
    std::string_view display_name() const noexcept
    {
        if (!chunk_.empty() && chunk_.front() == '@')
            return std::string_view(chunk_).substr(1);
        return chunk_;
    }
    PerfStats perf_stats() const noexcept
    {
        PerfStats out{};
        out.ticks = perf_ticks_;
        out.last_ms = perf_last_ms_;
        out.avg_ms = perf_ticks_ > 0 ? (perf_total_ms_ / static_cast<double>(perf_ticks_)) : 0.0;
        out.max_ms = perf_max_ms_;
        out.total_ms = perf_total_ms_;
        out.memory_kb = static_cast<double>(used_) / 1024.0;
        out.handlers = handler_count_;
        out.timers = active_timer_count();
        return out;
    }
    void reset_perf_stats() noexcept
    {
        perf_ticks_ = 0;
        perf_last_ms_ = 0.0;
        perf_max_ms_ = 0.0;
        perf_total_ms_ = 0.0;
    }
    bool flush_storage() noexcept { return !storage_ || storage_->flush(); }
    std::size_t storage_key_count() const noexcept { return storage_ ? storage_->size() : 0u; }
    std::size_t active_timer_count() const noexcept
    {
        std::size_t count = 0;
        for (const auto& timer : timers_) {
            if (!timer.cancelled && timer.fn_ref != LUA_NOREF)
                ++count;
        }
        return count;
    }
    const std::filesystem::path* storage_path() const noexcept
    {
        // The temporary initialization store has no file path.
        return owned_storage_ ? &owned_storage_->file_path() : nullptr;
    }

private:
    struct Handler {
        int function = LUA_NOREF;
        int thread_ref = LUA_NOREF;
        lua_State* thread = nullptr;
        double remaining = 0;
    };

    struct LogLine {
        std::array<char, log_length> text{};
        std::size_t length = 0;
    };

    struct QueuedEvent {
        std::string name;
        vise::luau::DataValue payload;
    };

    struct EventCallContext {
        int fn_ref = LUA_NOREF;
        const vise::luau::DataValue* payload = nullptr;
    };

    struct ExportCallContext {
        int fn_ref = LUA_NOREF;
        const std::vector<vise::luau::DataValue>* args = nullptr;
        std::vector<vise::luau::DataValue>* results = nullptr;
        std::string error;
    };

    struct UnloadCallContext {
        int fn_ref = LUA_NOREF;
        std::string_view reason;
    };

    struct Timer {
        uint64_t id = 0;
        int fn_ref = LUA_NOREF;
        double remaining_ms = 0.0;
        double interval_ms = 0.0;
        bool repeating = false;
        bool cancelled = false;
    };

    static Script& script(lua_State* vm)
    {
        return *static_cast<Script*>(lua_callbacks(vm)->userdata);
    }

    static void* allocate(void* userdata, void* block, std::size_t old_size,
                          std::size_t new_size) noexcept;
    static void interrupt(lua_State*, int gc);
    static int install_api(lua_State*);
    static int dev_eval_print(lua_State*);
    static int require_module(lua_State*);
    static int log(lua_State*);
    static int register_tick(lua_State*);
    static int register_unload(lua_State*);
    static int hot_keep(lua_State*);
    static int hot_take(lua_State*);
    static int call_hot_keep_trampoline(lua_State*);
    static int wait(lua_State*);
    static int joaat(lua_State*);
    static int joaat_lit(lua_State*);
    static int mm3_64(lua_State*);
    static int version(lua_State*);
    static int platform(lua_State*);
    static int stats(lua_State*);
    static int perf_stats(lua_State*);
    static int perf_reset(lua_State*);
    static int perf_now_ms(lua_State*);
    static int native_available(lua_State*);
    static int native_resolve(lua_State*);
    static int native_handle_valid(lua_State*);
    static int native_call(lua_State*);
    static int story_run_flow(lua_State*);
    static int story_is_mission_active(lua_State*);
    static int story_list_missions(lua_State*);
    static int story_flow_status(lua_State*);
    static int story_flow_is_running(lua_State*);
    static int story_flow_active_count(lua_State*);
    static int story_flow_active_node(lua_State*);
    static int story_flow_refresh(lua_State*);
    static int story_flow_pass_node(lua_State*);
    static int story_inspect_script(lua_State*);
    static int story_inspect_type(lua_State*);
    static int story_list_script_types(lua_State*);
    static int story_launch_with_args(lua_State*);
    static int story_launch_script_status(lua_State*);
    static int subtitle_show(lua_State*);
    static int subtitle_clear(lua_State*);
    static int wardrobe_count(lua_State*);
    static int wardrobe_get(lua_State*);
    static int wardrobe_has(lua_State*);
    static int wardrobe_add(lua_State*);
    static int anim_hash(lua_State*);
    static int anim_dict_exists(lua_State*);
    static int anim_request_dict(lua_State*);
    static int anim_has_dict_loaded(lua_State*);
    static int anim_release_dict(lua_State*);
    static int anim_play(lua_State*);
    static int anim_stop(lua_State*);
    static int anim_is_playing(lua_State*);
    static int anim_list_custom(lua_State*);
    static int anim_graph_list(lua_State*);
    static int anim_graph_has(lua_State*);
    static int anim_graph_info(lua_State*);
    static int anim_graph_send_signal(lua_State*);
    static int anim_graph_trigger_event(lua_State*);
    static int anim_graph_set_bool(lua_State*);
    static int anim_graph_set_float(lua_State*);
    static int anim_graph_set_int(lua_State*);
    static int anim_graph_set_hash(lua_State*);
    static int anim_graph_get_bool(lua_State*);
    static int anim_graph_get_float(lua_State*);
    static int anim_graph_get_int(lua_State*);
    static int anim_graph_get_hash(lua_State*);
    static int anim_graph_request_transition(lua_State*);
    static int anim_pose_set(lua_State*);
    static int anim_pose_set_many(lua_State*);
    static int anim_pose_clear(lua_State*);
    static int anim_pose_clear_all(lua_State*);
    static int anim_pose_is_available(lua_State*);
    static const vise_anim_pose_api_v1* pose_api(lua_State* vm);
    static int shop_is_available(lua_State*);
    static int shop_add_item(lua_State*);
    static int shop_remove_item(lua_State*);
    static int shop_clear(lua_State*);
    static int shop_observed_count(lua_State*);
    static int shop_observed_collections(lua_State*);
    static const vise_shop_catalog_api_v1* shop_api(lua_State* vm);
    static int modshop_is_available(lua_State*);
    static int modshop_status(lua_State*);
    static int modshop_list_registered(lua_State*);
    static int modshop_list_shop_items(lua_State*);
    static int modshop_get_part_status(lua_State*);
    static int modshop_register_part(lua_State*);
    static int modshop_remove_part(lua_State*);
    static int modshop_clear(lua_State*);
    static int modshop_set_price(lua_State*);
    static int modshop_get_price(lua_State*);
    static int modshop_has_part(lua_State*);
    static int modshop_stats(lua_State*);
    static std::optional<vise_modshop_api_v1> modshop_api(lua_State* vm);
    static int durability_is_available(lua_State*);
    static int durability_add_crumple_rule(lua_State*);
    static int durability_remove_crumple_rule(lua_State*);
    static int durability_clear_crumple_rules(lua_State*);
    static int durability_set_vehicle_dent_scale(lua_State*);
    static int durability_set_glass_crash_safe(lua_State*);
    static int durability_set_windscreen_eject_safe(lua_State*);
    static int durability_stats(lua_State*);
    static std::optional<vise_vehicle_durability_api_v1> durability_api(lua_State* vm);
    static int timecycle_is_available(lua_State*);
    static int timecycle_status(lua_State*);
    static int timecycle_get_script_state(lua_State*);
    static int timecycle_find_modifier(lua_State*);
    static int timecycle_list_modifiers(lua_State*);
    static int timecycle_list_active_modifiers(lua_State*);
    static int timecycle_get_var(lua_State*);
    static int timecycle_set_var(lua_State*);
    static int timecycle_reset_var(lua_State*);
    static int timecycle_push_modifier(lua_State*);
    static int timecycle_remove_modifier(lua_State*);
    static int timecycle_apply_preset(lua_State*);
    static int timecycle_clear(lua_State*);
    static int timecycle_stats(lua_State*);
    static std::optional<vise_timecycle_api_v1> timecycle_api(lua_State* vm);
    static int weapon_tuning_is_available(lua_State*);
    static int weapon_tuning_get_field(lua_State*);
    static int weapon_tuning_get_original_field(lua_State*);
    static int weapon_tuning_set_field(lua_State*);
    static int weapon_tuning_reset_field(lua_State*);
    static int weapon_tuning_clear(lua_State*);
    static int weapon_tuning_list_fields(lua_State*);
    static int weapon_tuning_find_field(lua_State*);
    static int weapon_tuning_list_weapons(lua_State*);
    static int weapon_tuning_stats(lua_State*);
    static std::optional<vise_weapon_tuning_api_v1> weapon_tuning_api(lua_State* vm);
    static int item_is_available(lua_State*);
    static int item_register_wheel_item(lua_State*);
    static int item_is_registered(lua_State*);
    static int item_list_registered(lua_State*);
    static const vise_item_catalog_api_v1* item_api(lua_State* vm);
    static int weapon_can_register(lua_State*);
    static int weapon_register(lua_State*);
    static int weapon_is_registered(lua_State*);
    static int weapon_registered_count(lua_State*);
    static int weapon_list_registered(lua_State*);
    static const vise_weapon_api_v1* registered_weapon_api(lua_State* vm);
    static int vehicle_addons_list(lua_State*);
    static int vehicle_addons_has(lua_State*);
    static std::vector<vise::luau::VehicleAddon> vehicle_addons_for(lua_State* vm);
    static vise::luau::weapon::WeaponCatalogSnapshot weapon_snapshot(lua_State* vm);
    static int weapon_is_available(lua_State*);
    static int weapon_catalog(lua_State*);
    static int weapon_find(lua_State*);
    static int weapon_ammo_catalog(lua_State*);
    static int weapon_default_ammo(lua_State*);
    static int native_interface_call(lua_State*);
    static int memory_read(lua_State*);
    static int memory_read_string(lua_State*);
    static int input_mods_key(lua_State*);
    static int input_is_key_down(lua_State*);
    static int input_is_down(lua_State*);
    static int input_just_pressed(lua_State*);
    static int input_pad_connected(lua_State*);
    static int input_pad_is_down(lua_State*);
    static int input_pad_just_pressed(lua_State*);
    static int input_pad_axis(lua_State*);
    static int input_pad_type(lua_State*);
    static int input_pad_name(lua_State*);
    static int input_pad_backend(lua_State*);
    static int events_on(lua_State*);
    static int events_off(lua_State*);
    static int events_emit(lua_State*);
    static int exports_provide(lua_State*);
    static int exports_revoke(lua_State*);
    static int exports_has(lua_State*);
    static int exports_call(lua_State*);
    static int exports_list(lua_State*);
    static int call_export_trampoline(lua_State*);
    void forward_event_to_host(std::string_view name,
                               const vise::luau::DataValue& payload) const noexcept;
    static int timer_after(lua_State*);
    static int timer_every(lua_State*);
    static int timer_cancel(lua_State*);
    static int timer_clear(lua_State*);
    static int storage_get(lua_State*);
    static int storage_set(lua_State*);
    static int storage_remove(lua_State*);
    static int storage_clear(lua_State*);
    static int storage_keys(lua_State*);
    static int menu_sync(lua_State*);
    static int menu_poll_cmd(lua_State*);
    static int ui_available(lua_State*);
    static int ui_on_menu(lua_State*);
    static int ui_on_hud(lua_State*);
    static int ui_window(lua_State*);
    static int ui_text(lua_State*);
    static int ui_button(lua_State*);
    static int ui_checkbox(lua_State*);
    static int ui_slider_float(lua_State*);
    static int ui_slider_int(lua_State*);
    static int ui_separator(lua_State*);
    static int ui_same_line(lua_State*);
    static int ui_push_color(lua_State*);
    static int ui_pop_color(lua_State*);
    static int ui_draw_rect(lua_State*);
    static int ui_draw_text(lua_State*);
    static int ui_draw_line(lua_State*);
    static int ui_draw_image(lua_State*);
    static int ui_load_font(lua_State*);
    static int ui_push_font(lua_State*);
    static int ui_pop_font(lua_State*);
    static int ui_measure_text(lua_State*);
    static int ui_canvas_create(lua_State*);
    static int ui_canvas_update(lua_State*);
    static int ui_canvas_draw(lua_State*);
    static int ui_canvas_destroy(lua_State*);
    static int ui_viewport_size(lua_State*);
    static int ui_push_clip_rect(lua_State*);
    static int ui_pop_clip_rect(lua_State*);
    static int ui_draw_rect_outline(lua_State*);
    static int ui_draw_game_atlas(lua_State*);
    static int ui_draw_rect_gradient(lua_State*);
    static int ui_draw_text_px(lua_State*);
    static int ui_measure_text_px(lua_State*);
    static int gameui_available(lua_State*);
    static int gameui_generation(lua_State*);
    static int gameui_status(lua_State*);
    static int gameui_notice(lua_State*);
    static int gameui_cancel(lua_State*);
    static int gameui_hud(lua_State*);
    static int gameui_hud_poll(lua_State*);
    static int gameui_prompt(lua_State*);
    static int gameui_prompt_pressed(lua_State*);
    static int gameui_prompt_hide(lua_State*);
    static int gameui_group(lua_State*);
    static int gameui_group_poll(lua_State*);
    static int gameui_group_close(lua_State*);
    static int gameui_page(lua_State*);
    static int gameui_page_close(lua_State*);
    static int gameui_page_update(lua_State*);
    static int gameui_page_poll(lua_State*);
    static int gameui_mission_flag(lua_State*);
    static int gameui_save_get(lua_State*);
    static int gameui_save_set(lua_State*);
    static int gameui_save_reset(lua_State*);
    static int gameui_phone_app_add(lua_State*);
    static int gameui_phone_app_remove(lua_State*);
    static int gameui_phone_app_poll(lua_State*);
    static int gameui_phone_home_apps(lua_State*);
    static int gameui_phone_unlocked_apps(lua_State*);
    static int gameui_phone_home_status(lua_State*);
    static int gameui_phone_selected_app(lua_State*);
    static int gameui_phone_open_app(lua_State*);
    static int gameui_phone_messages(lua_State*);
    static int gameui_phone_reminders(lua_State*);
    static int gameui_phone_app_lock(lua_State*);
    static int gameui_phone_app_dot(lua_State*);
    static int gameui_phone_label_watch(lua_State*);
    static int gameui_phone_label_show(lua_State*);
    static int gameui_phone_label_rows(lua_State*);
    static int gameui_phone_contact_add(lua_State*);
    static int gameui_phone_contact_remove(lua_State*);
    static int gameui_phone_contact_poll(lua_State*);
    static int gameui_phone_contact_callable_add(lua_State*);
    static int gameui_phone_contact_callable_remove(lua_State*);
    static int gameui_phone_contact_callable_clear(lua_State*);
    static int gameui_phone_contact_callable_poll(lua_State*);
    static int gameui_phone_contact_callable_choose(lua_State*);
    static int gameui_phone_reminder_add(lua_State*);
    static int gameui_phone_message_send(lua_State*);
    static int gameui_phone_feed_post(lua_State*);
    static int gameui_phone_wallpaper_set(lua_State*);
    static int gameui_phone_picture_set(lua_State*);
    static int gameui_phone_is_open(lua_State*);
    static int gameui_phone_screen_rect(lua_State*);
    static int gameui_phone_set_screen_rect(lua_State*);
    static int gameui_phone_call_show(lua_State*);
    static int gameui_phone_call_update(lua_State*);
    static int gameui_phone_call_end(lua_State*);
    static int gameui_phone_call_state(lua_State*);
    static int gameui_phone_screen_state(lua_State*);
    static int gameui_phone_overlay_set(lua_State*);
    static int gameui_pause_row_add(lua_State*);
    static int gameui_pause_row_remove(lua_State*);
    static int gameui_settings_section_add(lua_State*);
    static int gameui_settings_section_remove(lua_State*);
    static int gameui_settings_row_add(lua_State*);
    static int gameui_settings_row_remove(lua_State*);
    static int gameui_radio_station_add(lua_State*);
    static int gameui_radio_station_remove(lua_State*);
    static int gameui_radio_tile_set(lua_State*);
    static int gameui_picture_load(lua_State*);
    static int screen_png(lua_State*, bool from_rgba);
    static int capture_png(lua_State* vm) { return screen_png(vm, false); }
    static int save_rgba_png(lua_State* vm) { return screen_png(vm, true); }
    static int gameui_picture_rgba(lua_State*);
    static int gameui_raster_frame(lua_State*);
    static int gameui_sprite_budget(lua_State*);
    static int gameui_picture_release(lua_State*);
    static int gameui_picture_bind(lua_State*);
    static int gameui_game_atlas(lua_State*);
    static int gameui_need_text(lua_State*);
    static int gameui_glyph_atlas(lua_State*);
    static int gameui_texture_set(lua_State*);
    static int gameui_texture_set_release(lua_State*);
    static int gameui_text_key(lua_State*);
    static int gameui_text_key_release(lua_State*);
    static int gameui_text_set(lua_State*);
    static int gameui_text_override(lua_State*);
    static int gameui_text_set_common(lua_State*, bool over_title);
    static int gameui_phone_select_watch(lua_State*);
    static int gameui_phone_select_poll(lua_State*);
    static int gameui_text_clear(lua_State*);
    static int gameui_map_style_add(lua_State*);
    static int gameui_map_style_remove(lua_State*);
    static int gameui_map_sprite_add(lua_State*);
    static int gameui_map_sprite_remove(lua_State*);
    static int gameui_map_sprite_swap(lua_State*);
    static int gameui_map_row_add(lua_State*);
    static int gameui_map_row_remove(lua_State*);
    static int spawn_available(lua_State*);
    static int spawn_is_enabled(lua_State*);
    static int spawn_set_enabled(lua_State*);
    static int spawn_stats(lua_State*);
    static int spawn_add_rule(lua_State*);
    static int spawn_on_ped(lua_State*);
    static int spawn_on_vehicle(lua_State*);
    static int spawn_on_spawn(lua_State*);
    static int spawn_remove(lua_State*);
    static int spawn_clear(lua_State*);
    static int spawn_register_callback_impl(lua_State* vm, uint32_t kind_mask, int fn_idx,
                                            int prio_idx);
    static int32_t VISE_CALL spawn_filter_trampoline(void* user,
                                                     vise_spawn_request_v1* request) noexcept;
    static int call_spawn_filter_trampoline(lua_State*);
    int32_t invoke_spawn_filter(int fn_ref, vise_spawn_request_v1& request) noexcept;
    static const vise_spawn_intercept_api_v1* spawn_bridge(lua_State* vm);
    static int audio_play(lua_State*);
    static int audio_play_at(lua_State*);
    static int audio_move(lua_State*);
    static int audio_stop(lua_State*);
    static int audio_playing(lua_State*);
    static int audio_listener(lua_State*);
    static int audio_bank_register(lua_State*);
    static int audio_bank_loaded(lua_State*);
    static int audio_bank_unregister(lua_State*);
    static int audio_engine_bind(lua_State*);
    static int audio_engine_unbind(lua_State*);
    static std::optional<std::filesystem::path> resolve_audio_path(const Script& self, std::string_view raw_path);
    static std::optional<std::filesystem::path> audio_file(lua_State* vm, const char* api);
    static int prepare_thread(lua_State*);
    static int call_event_trampoline(lua_State*);
    static int call_unload_trampoline(lua_State*);
    const vise_luau_ui_bridge_v1& require_ui_bridge(lua_State* vm, const char* fn_name) const;
    const vise_luau_ui_bridge_v1* bound_ui_bridge() const noexcept;
    static const vise_gameui_api_v1* gameui_bridge(lua_State* vm);
    const vise_gameui_api_v1* bound_gameui() const noexcept;
    void release_gameui_map_styles() noexcept;
    void release_gameui_map_sprites() noexcept;
    void clear_gameui_map_sprite_swaps() noexcept;
    uint32_t previous_gameui_map_sprite_swap(uint32_t stock) const noexcept;
    void take_gameui_map_sprite_swap(uint32_t stock) noexcept;
    void step(Handler& handler, double dt);
    void tick_timers(double elapsed_ms);
    bool invoke_timer_callback(int fn_ref);
    int schedule_timer(lua_State* vm, double delay_ms, double interval_ms, bool repeating);
    void compact_timers() noexcept;
    void run_ui_handler(int& handler_ref, const vise_luau_ui_bridge_v1& bridge);
    void release_thread(Handler& handler);
    // Logs a failure; true when it also logged where an over-budget callback was.
    bool report(lua_State* vm, std::string_view phase);
    void log_trace(std::string_view trace);
    void reset_execution() noexcept;
    void keep_heap_room() noexcept;
    void pump_gameui_settings();

    vise::Host host_;
    Runtime* runtime_ = nullptr;
    MenuRegistry& menus_;
    std::optional<vise::luau::DataArray> pending_pages_;
    bool menu_publisher_ = false;
    const std::optional<vise_luau_ui_bridge_v1>* ui_bridge_slot_ = nullptr;
    const vise_luau_ui_bridge_v1* ui_bridge_active_ = nullptr;
    EventBus* event_bus_ = nullptr;
    std::optional<vise::luau::ScriptStorage> owned_storage_;
    vise::luau::ScriptStorage* storage_ = nullptr;
    bool storage_path_rejected_ = false;
    bool enable_require_ = false;
    std::size_t memory_budget_ = vise::luau::default_max_memory_bytes; // set before vm_ allocates
    std::optional<vise::luau::PackageInfo> package_;
    std::size_t used_ = 0;
    bool allocation_denied_ = false;
    int gc_goal_ = gc_goal_default;      // the goal keep_heap_room last gave Luau
    std::size_t gc_full_floor_ = 0;      // the heap after the last full collection
    unsigned gc_full_count_ = 0;
    std::unique_ptr<lua_State, LuaStateDeleter> vm_;
    std::array<Handler, handler_limit> handlers_{};
    std::size_t handler_count_ = 0;
    std::array<int, handler_limit> menu_handlers_{};
    std::size_t menu_handler_count_ = 0;
    std::array<int, handler_limit> hud_handlers_{};
    std::size_t hud_handler_count_ = 0;
    std::array<int, handler_limit> unload_handlers_{};
    std::size_t unload_handler_count_ = 0;
    int hot_keep_fn_ = LUA_NOREF;
    std::unique_ptr<vise::luau::HotState> hot_incoming_;
    bool unloading_ = false;
    bool storage_frozen_ = false;
    Handler* current_ = nullptr;
    bool in_tick_event_ = false;
    unsigned interrupts_ = 0;
    std::string budget_trace_; // where the script was when it ran out of steps
    unsigned export_calls_ = 0; // vise.exports functions of this script running now
    int color_stack_depth_ = 0;
    int color_stack_floor_ = 0;
    int font_stack_depth_ = 0;
    int font_stack_floor_ = 0;
    int clip_stack_depth_ = 0;
    int clip_stack_floor_ = 0;
    std::vector<uint32_t> owned_canvases_;
    // Notice and raw HUD message ids. Both are taken down with notice_cancel.
    std::vector<uint32_t> owned_notices_;
    std::vector<uint32_t> owned_prompts_;
    std::vector<uint32_t> owned_pause_rows_;
    std::vector<uint32_t> owned_groups_;
    std::vector<uint64_t> owned_pages_;
    std::vector<uint32_t> owned_phone_apps_;
    // Label watches this script holds. The core counts holders and puts forced
    // rows back when the last one lets go, so a reloaded script keeps them.
    std::vector<uint32_t> owned_label_watches_;
    std::vector<uint32_t> owned_select_watches_;
    std::vector<uint32_t> owned_phone_contacts_;
    // Callable Contacts rows this script registered. contact_clear and unload
    // remove only these ids. The process-wide C clear stays with the host.
    std::vector<uint32_t> owned_callable_contacts_;
    uint32_t owned_phone_call_id_ = 0u;
    uint32_t owned_phone_overlay_token_ = 0u;
    bool loading_ = true;
    std::string chunk_; // "@<file>.luau" for a watched script.
    std::array<uint8_t, 256> input_watched_{};
    uint16_t input_watch_count_ = 0;
    std::array<uint8_t, 256> input_prev_{};
    std::array<uint8_t, 256> input_curr_{};
    bool pad_watched_ = false;
    // Unknown key / button / axis names this script was told about (a few, once each).
    std::set<std::string, std::less<>> warned_input_names_;
    void warn_unknown_input_name(std::string_view kind, std::string_view name) noexcept;
    uint32_t pad_prev_ = 0;
    uint32_t pad_curr_ = 0;
    std::vector<QueuedEvent> init_events_;
    std::vector<Timer> timers_;
    uint64_t next_timer_id_ = 0;
    bool iterating_timers_ = false;
    struct GameUiSettingCallback {
        uint32_t section = 0u;
        uint32_t id = 0u;
        int callback = LUA_NOREF;
    };
    std::vector<GameUiSettingCallback> gameui_setting_rows_;
    // Settings rows this script added and has not successfully removed.
    // Section removal retires the rows of that section; the rest go on unload.
    struct OwnedSettingsRow {
        uint32_t section = 0u;
        uint32_t id = 0u;
    };
    std::vector<OwnedSettingsRow> owned_settings_rows_;
    // Settings sections this script added. The core keeps one live section;
    // unload removes whichever of these ids is still that section.
    std::vector<uint32_t> owned_settings_sections_;
    std::vector<uint64_t> texture_sets_used_; // game texture sets this script asked for
    vise_status_t release_texture_set(uint64_t key, bool discard) noexcept;
    std::map<uint32_t, uint32_t> gameui_text_keys_;
    // Hashes this script passed to text_set. Unload clears one only while this
    // script is still the last writer (see Runtime::text_set_owners).
    std::vector<uint32_t> gameui_text_sets_;
    // This instance's id in Runtime::text_set_owners. 0 is not a live owner.
    uint64_t text_owner_id_ = 0u;
    // Picture keys this script loaded, and how many holds it still has.
    // Loading the same key again counts again; picture_release drops one.
    std::map<uint64_t, uint32_t> gameui_pictures_;
    // Non-zero subtitle handles this script showed, oldest first.
    std::vector<uint32_t> owned_subtitles_;
    vise::luau::anim::AnimScriptResources anim_resources_;
    // A map style this script holds: its holds, and the name and fields of its
    // last add, to put back if a new version that changed them fails to start.
    struct GameUiMapStyleHold {
        uint32_t holds = 0u;
        std::string name;
        vise_gameui_map_style_v1 style{};
    };
    std::map<uint32_t, GameUiMapStyleHold> gameui_map_styles_;
    struct GameUiMapSpriteHold {
        uint32_t holds = 0u;
        std::string name;
        uint32_t revision = 0u;
    };
    std::map<uint32_t, GameUiMapSpriteHold> gameui_map_sprites_;
    // Title sprite hash -> this script's sprite hash, for the swaps this script made.
    std::map<uint32_t, uint32_t> gameui_map_sprite_swaps_;
    struct GameUiMapRowHold {
        uint32_t holds = 0u;
        std::string name;
        std::string label;
        std::string image_path;
        uint32_t parent = 0u;
        uint32_t flags = 0u;
    };
    std::map<uint32_t, GameUiMapRowHold> gameui_map_rows_;
    // The chunk name, the same for every version of a script: its map style
    // names are joined to it, so two scripts' names never meet.
    std::string identity_;
    std::array<LogLine, log_limit> init_logs_{};
    std::size_t init_log_count_ = 0;
    std::size_t tick_log_count_ = 0;
    std::size_t ui_log_count_ = 0;
    std::size_t dropped_logs_ = 0; // vise.log lines past a budget, reported on the next tick
    uint64_t perf_ticks_ = 0;
    double perf_last_ms_ = 0.0;
    double perf_max_ms_ = 0.0;
    double perf_total_ms_ = 0.0;
    struct SpawnFilterEntry {
        uint64_t token = 0u;
        vise_handle_t handle{};
        int fn_ref = LUA_NOREF;
        bool is_rule = false;
        Script* owner = nullptr;
    };
    uint64_t spawn_owner_id_ = 0u;
    uint64_t pose_owner_id_ = 0u;
    uint64_t shop_owner_id_ = 0u;
    struct OwnedModshopPart {
        std::string id;
        std::string mod_id;
        std::string label;
        uint32_t item_hash = 0u;
        uint32_t part_hash = 0u;
        uint32_t slot_hash = 0u;
        uint32_t shop_hash = 0u;
        uint32_t list_hash = 0u;
        uint32_t category_hash = 0u;
        uint32_t fits_hash = 0u;
        uint32_t name_label_hash = 0u;
        uint32_t about_label_hash = 0u;
        uint32_t price = 0u;
        int32_t has_price = 0;
        float strength = 0.0f;
        int32_t has_strength = 0;
        float coverage = 1.0f;
        float dent_scale = 1.0f;
        uint32_t flags = 0u;
    };
    struct OwnedCrumpleRuleSpec {
        std::string id;
        float min_strength = 0.0f;
        float max_strength = 0.0f;
        float dent_scale = 1.0f;
    };
    uint64_t modshop_owner_id_ = 0u;
    uint64_t durability_owner_id_ = 0u;
    bool modshop_touched_ = false;
    bool durability_touched_ = false;
    bool timecycle_touched_ = false;
    bool weapon_tuning_touched_ = false;
    uint64_t timecycle_owner_id_ = 0u;
    uint64_t weapon_tuning_owner_id_ = 0u;
    bool durability_glass_safe_ = false;
    bool durability_windscreen_safe_ = false;
    Script* replacing_script_ = nullptr;
    std::vector<OwnedModshopPart> owned_modshop_parts_;
    std::vector<OwnedCrumpleRuleSpec> owned_crumple_rules_;
    std::vector<OwnedModshopPart> suspended_modshop_parts_;
    std::vector<OwnedCrumpleRuleSpec> suspended_crumple_rules_;
    std::vector<std::pair<uint64_t, uint64_t>> durability_vehicle_overrides_;
    uint64_t next_spawn_token_ = 1u;
    bool in_spawn_filter_ = false;
    std::vector<std::unique_ptr<SpawnFilterEntry>> spawn_filters_;
    std::map<std::string, int> module_cache_;         // by the name passed to require()
    std::map<std::string, int> module_file_cache_;    // by the module file (see read_module)
    std::vector<std::string> module_loading_stack_;   // module files being loaded
    std::string last_error_;
    vise::luau::EngineAudioScriptState engine_audio_;
    std::vector<std::string>* dev_eval_prints_ = nullptr;
    std::size_t dev_eval_print_bytes_ = 0u;
    bool dev_eval_api_installed_ = false;
};

std::size_t EventBus::emit(Script* emitter, std::string_view name,
                           const vise::luau::DataValue& payload, bool allow_natives,
                           bool self_only, bool peers_only)
{
    struct DepthGuard {
        std::size_t& depth;
        explicit DepthGuard(std::size_t& d) noexcept : depth(d) { ++depth; }
        ~DepthGuard() noexcept { --depth; }
    };

    DepthGuard guard(emit_depth_);
    std::vector<uint64_t> snapshot;
    snapshot.reserve(subs_.size());
    for (const auto& sub : subs_) {
        if (sub.name != name)
            continue;
        if (self_only) {
            if (sub.owner != emitter)
                continue;
        } else if (peers_only) {
            if (!sub.active || sub.owner == emitter)
                continue;
        } else {
            if (!sub.active)
                continue;
        }
        snapshot.push_back(sub.token);
    }

    std::size_t delivered = 0;
    for (uint64_t token : snapshot) {
        Script* target = nullptr;
        int fn_ref = LUA_NOREF;
        for (const auto& sub : subs_) {
            if (sub.token == token) {
                target = sub.owner;
                fn_ref = sub.fn_ref;
                break;
            }
        }
        if (!target || fn_ref == LUA_NOREF)
            continue;
        target->invoke_event_listener(fn_ref, payload, allow_natives, target == emitter);
        ++delivered;
    }
    return delivered;
}

void* Script::allocate(void* userdata, void* block, std::size_t old_size,
                       std::size_t new_size) noexcept
{
    auto& self = *static_cast<Script*>(userdata);
    // A bad old_size must not wrap used_ and pin the script over budget forever.
    std::size_t retained = self.used_;
    if (block != nullptr)
        retained = old_size >= self.used_ ? 0u : self.used_ - old_size;
    if (new_size == 0) {
        std::free(block);
        self.used_ = retained;
        return nullptr;
    }
    if (retained > self.memory_budget_ || new_size > self.memory_budget_ - retained) {
        self.allocation_denied_ = true;
        return nullptr;
    }

    void* result = std::realloc(block, new_size);
    if (result)
        self.used_ = retained + new_size;
    return result;
}

void Script::interrupt(lua_State* vm, int gc)
{
    auto& self = script(vm);
    if (gc < 0 && ++self.interrupts_ >= interrupt_limit) {
        // A timer or event callback runs under lua_cpcall, whose frames are gone by the time
        // the error is reported, so keep where the script was now.
        if (self.budget_trace_.empty())
            self.budget_trace_ = lua_debugtrace(vm);
        luaL_errorL(vm, "%s", budget_exceeded_message);
    }
}

void Script::reset_execution() noexcept
{
    interrupts_ = 0;
    allocation_denied_ = false;
    budget_trace_.clear();
}

void Script::keep_heap_room() noexcept
{
    auto* vm = vm_.get();
    if (!vm)
        return;
    const std::size_t budget = memory_budget_;
    const int goal = used_ >= budget / 2 ? gc_goal_tight
                     : used_ < budget * 3 / 8 ? gc_goal_default
                                              : gc_goal_;
    if (goal != gc_goal_) {
        lua_gc(vm, LUA_GCSETGOAL, goal);
        gc_goal_ = goal;
    }
    if (used_ < budget * 7 / 8) {
        gc_full_floor_ = 0;
        return;
    }
    if (gc_full_floor_ != 0 && used_ < gc_full_floor_ + budget / 32)
        return;
    const std::size_t before = used_;
    lua_gc(vm, LUA_GCCOLLECT, 0);
    gc_full_floor_ = used_;
    if (++gc_full_count_ <= gc_full_logged) {
        std::array<char, 160> text{};
        const int length = std::snprintf(text.data(), text.size(),
                                         "Luau heap near its %zu KiB budget: a full collection took it from %zu to %zu KiB",
                                         budget / 1024, before / 1024, used_ / 1024);
        if (length > 0)
            host_.log(VISE_LOG_INFO,
                      std::string_view(text.data(), std::min<std::size_t>(static_cast<std::size_t>(length),
                                                                          text.size() - 1)));
    }
}

bool Script::load(const std::string& source, const char* chunk)
{
    if (!vm_) {
        host_.log(VISE_LOG_ERROR, "Luau reload rejected: cannot create VM");
        return false;
    }

    if (storage_path_rejected_) {
        host_.log(VISE_LOG_WARN, "Luau storage path unsafe; using isolated in-memory storage");
    } else if (owned_storage_ && owned_storage_->disk_backed() && !owned_storage_->load()) {
        // The first write would replace the whole file with only the new keys: keep it intact.
        host_.log(VISE_LOG_WARN,
                  "Luau storage file unreadable, corrupt or over max_storage_bytes; "
                  "storage is read-only this session so the file is kept");
        storage_frozen_ = true;
    }

    identity_ = chunk;
    std::size_t length = 0;
    const std::unique_ptr<char, FreeDeleter> bytecode(
        luau_compile(source.data(), source.size(), nullptr, &length));
    if (!bytecode) {
        host_.log(VISE_LOG_ERROR, "Luau reload rejected: cannot allocate bytecode");
        return false;
    }

    chunk_ = chunk;
    auto* vm = vm_.get();
    auto* callbacks = lua_callbacks(vm);
    callbacks->userdata = this;
    callbacks->interrupt = interrupt;
    reset_execution();
    // Module initializers and self-delivered events see the same staged writes
    // as the entry script. No failed candidate can overwrite the running save.
    auto staged = storage_->stage();
    auto* destination = std::exchange(storage_, &staged);
    const bool initialized = lua_cpcall(vm, install_api, nullptr) == LUA_OK &&
                             luau_load(vm, chunk, bytecode.get(), length, 0) == LUA_OK &&
                             lua_pcall(vm, 0, 0, 0) == LUA_OK;
    storage_ = destination;
    if (!initialized) {
        report(vm, "Luau reload rejected");
        return false;
    }
    if (!storage_->commit(std::move(staged))) {
        host_.log(VISE_LOG_ERROR, "Luau reload rejected: failed to commit script storage");
        return false;
    }
    std::erase_if(gameui_map_styles_, [](const auto& entry) { return entry.second.holds == 0u; });
    std::erase_if(gameui_map_sprites_, [](const auto& entry) { return entry.second.holds == 0u; });
    std::erase_if(gameui_map_rows_, [](const auto& entry) { return entry.second.holds == 0u; });
    loading_ = false;
    return true;
}

int Script::dev_eval_print(lua_State* vm)
{
    auto& self = script(vm);
    if (!self.dev_eval_prints_)
        return 0;
    if (self.dev_eval_prints_->size() >= kDevEvalMaxPrints ||
        self.dev_eval_print_bytes_ >= kDevEvalMaxPrintTotalBytes) {
        return 0;
    }
    const int n = lua_gettop(vm);
    std::string line;
    for (int i = 1; i <= n; ++i) {
        if (i > 1)
            line.push_back('\t');
        std::size_t len = 0u;
        const char* s = luaL_tolstring(vm, i, &len);
        if (s != nullptr && len > 0u) {
            const std::size_t room =
                line.size() < kDevEvalMaxPrintLineBytes ? kDevEvalMaxPrintLineBytes - line.size() : 0u;
            const std::size_t take = std::min(len, room);
            line.append(s, take);
        }
        lua_pop(vm, 1);
        if (line.size() >= kDevEvalMaxPrintLineBytes)
            break;
    }
    self.dev_eval_print_bytes_ += line.size();
    self.dev_eval_prints_->push_back(std::move(line));
    return 0;
}

bool Script::dev_eval(std::string_view code, std::string& out_result_json,
                      std::vector<std::string>& out_prints, std::string& out_error)
{
    out_result_json = "null";
    out_prints.clear();
    out_error.clear();

    if (!vm_) {
        out_error = "cannot create Luau VM";
        return false;
    }

    identity_ = "=dev_eval";
    chunk_ = "=dev_eval";
    auto* vm = vm_.get();
    auto* callbacks = lua_callbacks(vm);
    callbacks->userdata = this;
    callbacks->interrupt = interrupt;
    reset_execution();

    struct EvalScopeGuard {
        Script& self;
        bool prev_loading;
        bool prev_in_tick;
        std::vector<std::string>* prev_prints;
        std::size_t prev_print_bytes;
        explicit EvalScopeGuard(Script& s, std::vector<std::string>* prints) noexcept
            : self(s), prev_loading(s.loading_), prev_in_tick(s.in_tick_event_),
              prev_prints(s.dev_eval_prints_), prev_print_bytes(s.dev_eval_print_bytes_)
        {
            self.loading_ = false;
            self.in_tick_event_ = true;
            self.dev_eval_prints_ = prints;
            self.dev_eval_print_bytes_ = 0u;
        }
        ~EvalScopeGuard() noexcept
        {
            self.loading_ = prev_loading;
            self.in_tick_event_ = prev_in_tick;
            self.dev_eval_prints_ = prev_prints;
            self.dev_eval_print_bytes_ = prev_print_bytes;
        }
    } scope(*this, &out_prints);

    if (!dev_eval_api_installed_) {
        if (lua_cpcall(vm, install_api, nullptr) != LUA_OK) {
            if (lua_type(vm, -1) == LUA_TSTRING) {
                std::size_t len = 0u;
                const char* s = lua_tolstring(vm, -1, &len);
                out_error.assign(s ? s : "", std::min(len, kDevEvalMaxErrorBytes));
            } else {
                out_error = "failed to initialize Luau eval environment";
            }
            lua_settop(vm, 0);
            return false;
        }
        luaL_sandboxthread(vm);
        dev_eval_api_installed_ = true;
    }

    const int base_top = lua_gettop(vm);
    bool loaded = false;

    // Try compiling as an expression first (`return <code>`), falling back to a statement chunk.
    std::string expr_source;
    expr_source.reserve(7u + code.size());
    expr_source.append("return ");
    expr_source.append(code.data(), code.size());
    std::size_t expr_bc_len = 0u;
    const std::unique_ptr<char, FreeDeleter> expr_bc(
        luau_compile(expr_source.data(), expr_source.size(), nullptr, &expr_bc_len));
    if (expr_bc && luau_load(vm, "=dev_eval", expr_bc.get(), expr_bc_len, 0) == LUA_OK) {
        loaded = true;
    } else {
        lua_settop(vm, base_top);
        std::size_t stmt_bc_len = 0u;
        const std::unique_ptr<char, FreeDeleter> stmt_bc(
            luau_compile(code.data(), code.size(), nullptr, &stmt_bc_len));
        if (!stmt_bc) {
            out_error = "cannot allocate Luau bytecode";
            return false;
        }
        if (luau_load(vm, "=dev_eval", stmt_bc.get(), stmt_bc_len, 0) == LUA_OK) {
            loaded = true;
        } else {
            if (lua_type(vm, -1) == LUA_TSTRING) {
                std::size_t len = 0u;
                const char* s = lua_tolstring(vm, -1, &len);
                out_error.assign(s ? s : "", std::min(len, kDevEvalMaxErrorBytes));
            } else {
                out_error = "Luau syntax error";
            }
            lua_settop(vm, base_top);
            return false;
        }
    }

    if (!loaded) {
        out_error = "Luau compile failed";
        lua_settop(vm, base_top);
        return false;
    }

    reset_execution();
    const int status = lua_pcall(vm, 0, LUA_MULTRET, 0);
    if (status != LUA_OK) {
        if (allocation_denied_) {
            out_error = memory_budget_message();
        } else if (lua_type(vm, -1) == LUA_TSTRING) {
            std::size_t len = 0u;
            const char* s = lua_tolstring(vm, -1, &len);
            out_error.assign(s ? s : "", std::min(len, kDevEvalMaxErrorBytes));
        } else {
            out_error = "Luau runtime error";
        }
        lua_settop(vm, base_top);
        return false;
    }

    const int nret = lua_gettop(vm) - base_top;
    out_result_json.clear();
    std::size_t nodes = 0u;
    std::vector<const void*> active_tables;
    if (nret <= 0) {
        out_result_json = "null";
    } else if (nret == 1) {
        dev_json_append_lua_value(vm, base_top + 1, out_result_json, 0u, nodes, active_tables);
    } else {
        out_result_json.push_back('[');
        for (int i = 0; i < nret; ++i) {
            if (i > 0)
                out_result_json.push_back(',');
            dev_json_append_lua_value(vm, base_top + 1 + i, out_result_json, 0u, nodes,
                                      active_tables);
        }
        out_result_json.push_back(']');
    }
    lua_settop(vm, base_top);
    return true;
}

void Script::activate()
{
    if (pending_pages_) {
        if (!menus_.update(chunk_, *pending_pages_, false)) {
            host_.log(VISE_LOG_WARN, "Could not publish initial Luau menus");
            menus_.release(chunk_, host_);
        }
        pending_pages_.reset();
    } else {
        menus_.release(chunk_, host_);
    }
    if (!event_bus_)
        return;
    event_bus_->activate_owner(this);
    auto queued = std::move(init_events_);
    init_events_.clear();
    for (const auto& ev : queued) {
        if (event_bus_->emit_depth() < max_event_emit_depth) {
            event_bus_->emit(this, ev.name, ev.payload, false, false, true);
            forward_event_to_host(ev.name, ev.payload);
        }
    }
}

void attach_anim_flag_tables(lua_State* vm)
{
    lua_createtable(vm, 0, 7);
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kFlagLoop));
    lua_setfield(vm, -2, "LOOP");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kFlagHoldLastFrame));
    lua_setfield(vm, -2, "HOLD_LAST_FRAME");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kFlagUpperBody));
    lua_setfield(vm, -2, "UPPER_BODY");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kFlagSecondary));
    lua_setfield(vm, -2, "SECONDARY");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kFlagAdditive));
    lua_setfield(vm, -2, "ADDITIVE");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kFlagUpperBodyOnly));
    lua_setfield(vm, -2, "UPPER_BODY_ONLY");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kFlagBlockIk));
    lua_setfield(vm, -2, "BLOCK_IK");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "flags");

    lua_createtable(vm, 0, 5);
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kIkDisableLeg));
    lua_setfield(vm, -2, "DISABLE_LEG_IK");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kIkDisableArm));
    lua_setfield(vm, -2, "DISABLE_ARM_IK");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kIkDisableHead));
    lua_setfield(vm, -2, "DISABLE_HEAD_IK");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kIkDisableTorso));
    lua_setfield(vm, -2, "DISABLE_TORSO_IK");
    lua_pushnumber(vm, static_cast<double>(vise::luau::anim::kIkDisableAll));
    lua_setfield(vm, -2, "DISABLE_ALL");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "ik_flags");
}

int Script::install_api(lua_State* vm)
{
    open_library(vm, "", luaopen_base);
    // Keep host log sink as the sole output channel (capture print() during DevBridge eval).
    lua_pushcfunction(vm, script(vm).dev_eval_prints_ ? dev_eval_print : removed_print, "print");
    lua_setglobal(vm, "print");
    open_library(vm, LUA_MATHLIBNAME, luaopen_math);
    open_library(vm, LUA_STRLIBNAME, luaopen_string);
    open_library(vm, LUA_TABLIBNAME, luaopen_table);
    open_library(vm, LUA_BITLIBNAME, luaopen_bit32);
    open_library(vm, LUA_BUFFERLIBNAME, luaopen_buffer);
    // Luau's os library is only time, date, clock and difftime. Scripts get them as vise.time;
    // the os global stays absent, so the table moves to the registry for the wrappers.
    open_library(vm, LUA_OSLIBNAME, luaopen_os);
    lua_getglobal(vm, LUA_OSLIBNAME);
    lua_setfield(vm, LUA_REGISTRYINDEX, time_library_key);
    lua_pushnil(vm);
    lua_setglobal(vm, LUA_OSLIBNAME);

    lua_createtable(vm, 0, 16);
    lua_pushcfunction(vm, log, "vise.log");
    lua_setfield(vm, -2, "log");
    lua_pushcfunction(vm, register_tick, "vise.on_tick");
    lua_setfield(vm, -2, "on_tick");
    lua_pushcfunction(vm, register_unload, "vise.on_unload");
    lua_setfield(vm, -2, "on_unload");
    lua_pushcfunction(vm, wait, "WAIT");
    lua_pushvalue(vm, -1);
    lua_setglobal(vm, "WAIT");
    lua_setfield(vm, -2, "wait");
    lua_pushcfunction(vm, joaat, "vise.joaat");
    lua_setfield(vm, -2, "joaat");
    lua_pushcfunction(vm, joaat_lit, "vise.joaat_lit");
    lua_setfield(vm, -2, "joaat_lit");
    lua_pushcfunction(vm, mm3_64, "vise.mm3_64");
    lua_setfield(vm, -2, "mm3_64");
    lua_pushcfunction(vm, version, "vise.version");
    lua_setfield(vm, -2, "version");
    lua_pushcfunction(vm, platform, "vise.platform");
    lua_setfield(vm, -2, "platform");
    lua_pushcfunction(vm, stats, "vise.stats");
    lua_setfield(vm, -2, "stats");

    lua_createtable(vm, 0, 4);
    lua_pushcfunction(vm, capture_png, "vise.screen.capture_png");
    lua_setfield(vm, -2, "capture_png");
    lua_pushcfunction(vm, save_rgba_png, "vise.screen.save_rgba_png");
    lua_setfield(vm, -2, "save_rgba_png");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "screen");

    lua_createtable(vm, 0, 4);
    lua_pushcfunction(vm, time_now, "vise.time.now");
    lua_setfield(vm, -2, "now");
    lua_pushcfunction(vm, time_date, "vise.time.date");
    lua_setfield(vm, -2, "date");
    lua_pushcfunction(vm, time_clock, "vise.time.clock");
    lua_setfield(vm, -2, "clock");
    lua_pushcfunction(vm, time_diff, "vise.time.diff");
    lua_setfield(vm, -2, "diff");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "time");

    lua_createtable(vm, 0, 3);
    lua_pushcfunction(vm, perf_stats, "vise.perf.stats");
    lua_setfield(vm, -2, "stats");
    lua_pushcfunction(vm, perf_reset, "vise.perf.reset");
    lua_setfield(vm, -2, "reset");
    lua_pushcfunction(vm, perf_now_ms, "vise.perf.now_ms");
    lua_setfield(vm, -2, "now_ms");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "perf");

    lua_createtable(vm, 0, 2);
    lua_pushcfunction(vm, hot_keep, "vise.hot.keep");
    lua_setfield(vm, -2, "keep");
    lua_pushcfunction(vm, hot_take, "vise.hot.take");
    lua_setfield(vm, -2, "take");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "hot");

    lua_createtable(vm, 0, 5);
    lua_pushcfunction(vm, native_available, "vise.native.available");
    lua_setfield(vm, -2, "available");
    lua_pushcfunction(vm, native_resolve, "vise.native.resolve");
    lua_setfield(vm, -2, "resolve");
    lua_pushcfunction(vm, native_handle_valid, "vise.native.handle_valid");
    lua_setfield(vm, -2, "handle_valid");
    lua_pushcfunction(vm, native_call, "vise.native.call");
    lua_setfield(vm, -2, "call");
    lua_pushcfunction(vm, native_interface_call, "vise.native.interface_call");
    lua_setfield(vm, -2, "interface_call");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "native");

    lua_createtable(vm, 0, 14);
    lua_pushcfunction(vm, story_run_flow, "vise.story.run_flow");
    lua_setfield(vm, -2, "run_flow");
    lua_pushcfunction(vm, story_is_mission_active, "vise.story.is_mission_active");
    lua_setfield(vm, -2, "is_mission_active");
    lua_pushcfunction(vm, story_list_missions, "vise.story.list_missions");
    lua_setfield(vm, -2, "list_missions");
    lua_pushcfunction(vm, story_flow_status, "vise.story.flow_status");
    lua_setfield(vm, -2, "flow_status");
    lua_pushcfunction(vm, story_flow_is_running, "vise.story.flow_is_running");
    lua_setfield(vm, -2, "flow_is_running");
    lua_pushcfunction(vm, story_flow_active_count, "vise.story.flow_active_count");
    lua_setfield(vm, -2, "flow_active_count");
    lua_pushcfunction(vm, story_flow_active_node, "vise.story.flow_active_node");
    lua_setfield(vm, -2, "flow_active_node");
    lua_pushcfunction(vm, story_flow_refresh, "vise.story.flow_refresh");
    lua_setfield(vm, -2, "flow_refresh");
    lua_pushcfunction(vm, story_flow_pass_node, "vise.story.flow_pass_node");
    lua_setfield(vm, -2, "flow_pass_node");
    lua_pushcfunction(vm, story_inspect_script, "vise.story.inspect_script");
    lua_setfield(vm, -2, "inspect_script");
    lua_pushcfunction(vm, story_inspect_type, "vise.story.inspect_type");
    lua_setfield(vm, -2, "inspect_type");
    lua_pushcfunction(vm, story_list_script_types, "vise.story.list_script_types");
    lua_setfield(vm, -2, "list_script_types");
    lua_pushcfunction(vm, story_launch_with_args, "vise.story.launch_with_args");
    lua_setfield(vm, -2, "launch_with_args");
    lua_pushcfunction(vm, story_launch_script_status, "vise.story.launch_script_status");
    lua_setfield(vm, -2, "launch_script_status");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "story");

    lua_createtable(vm, 0, 2);
    lua_pushcfunction(vm, subtitle_show, "vise.subtitle.show");
    lua_setfield(vm, -2, "show");
    lua_pushcfunction(vm, subtitle_clear, "vise.subtitle.clear");
    lua_setfield(vm, -2, "clear");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "subtitle");

    lua_createtable(vm, 0, 4);
    lua_pushcfunction(vm, wardrobe_count, "vise.wardrobe.count");
    lua_setfield(vm, -2, "count");
    lua_pushcfunction(vm, wardrobe_get, "vise.wardrobe.get");
    lua_setfield(vm, -2, "get");
    lua_pushcfunction(vm, wardrobe_has, "vise.wardrobe.has");
    lua_setfield(vm, -2, "has");
    lua_pushcfunction(vm, wardrobe_add, "vise.wardrobe.add");
    lua_setfield(vm, -2, "add");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "wardrobe");

    lua_createtable(vm, 0, 13);
    lua_pushcfunction(vm, anim_hash, "vise.anim.hash");
    lua_setfield(vm, -2, "hash");
    lua_pushcfunction(vm, anim_dict_exists, "vise.anim.dict_exists");
    lua_setfield(vm, -2, "dict_exists");
    lua_pushcfunction(vm, anim_request_dict, "vise.anim.request_dict");
    lua_setfield(vm, -2, "request_dict");
    lua_pushcfunction(vm, anim_has_dict_loaded, "vise.anim.has_dict_loaded");
    lua_setfield(vm, -2, "has_dict_loaded");
    lua_pushcfunction(vm, anim_release_dict, "vise.anim.release_dict");
    lua_setfield(vm, -2, "release_dict");
    lua_pushcfunction(vm, anim_play, "vise.anim.play");
    lua_setfield(vm, -2, "play");
    lua_pushcfunction(vm, anim_stop, "vise.anim.stop");
    lua_setfield(vm, -2, "stop");
    lua_pushcfunction(vm, anim_is_playing, "vise.anim.is_playing");
    lua_setfield(vm, -2, "is_playing");
    lua_pushcfunction(vm, anim_list_custom, "vise.anim.list_custom");
    lua_setfield(vm, -2, "list_custom");
    lua_createtable(vm, 0, 5);
    lua_pushcfunction(vm, anim_pose_set, "vise.anim.pose.set");
    lua_setfield(vm, -2, "set");
    lua_pushcfunction(vm, anim_pose_set_many, "vise.anim.pose.set_many");
    lua_setfield(vm, -2, "set_many");
    lua_pushcfunction(vm, anim_pose_clear, "vise.anim.pose.clear");
    lua_setfield(vm, -2, "clear");
    lua_pushcfunction(vm, anim_pose_clear_all, "vise.anim.pose.clear_all");
    lua_setfield(vm, -2, "clear_all");
    lua_pushcfunction(vm, anim_pose_is_available, "vise.anim.pose.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "pose");
    lua_createtable(vm, 0, 14);
    lua_pushcfunction(vm, anim_graph_list, "vise.anim.graph.list");
    lua_setfield(vm, -2, "list");
    lua_pushcfunction(vm, anim_graph_info, "vise.anim.graph.info");
    lua_setfield(vm, -2, "info");
    lua_pushcfunction(vm, anim_graph_has, "vise.anim.graph.has");
    lua_setfield(vm, -2, "has");
    lua_pushcfunction(vm, anim_graph_send_signal, "vise.anim.graph.send_signal");
    lua_setfield(vm, -2, "send_signal");
    lua_pushcfunction(vm, anim_graph_trigger_event, "vise.anim.graph.trigger_event");
    lua_setfield(vm, -2, "trigger_event");
    lua_pushcfunction(vm, anim_graph_set_bool, "vise.anim.graph.set_bool");
    lua_setfield(vm, -2, "set_bool");
    lua_pushcfunction(vm, anim_graph_set_float, "vise.anim.graph.set_float");
    lua_setfield(vm, -2, "set_float");
    lua_pushcfunction(vm, anim_graph_set_int, "vise.anim.graph.set_int");
    lua_setfield(vm, -2, "set_int");
    lua_pushcfunction(vm, anim_graph_set_hash, "vise.anim.graph.set_hash");
    lua_setfield(vm, -2, "set_hash");
    lua_pushcfunction(vm, anim_graph_get_bool, "vise.anim.graph.get_bool");
    lua_setfield(vm, -2, "get_bool");
    lua_pushcfunction(vm, anim_graph_get_float, "vise.anim.graph.get_float");
    lua_setfield(vm, -2, "get_float");
    lua_pushcfunction(vm, anim_graph_get_int, "vise.anim.graph.get_int");
    lua_setfield(vm, -2, "get_int");
    lua_pushcfunction(vm, anim_graph_get_hash, "vise.anim.graph.get_hash");
    lua_setfield(vm, -2, "get_hash");
    lua_pushcfunction(vm, anim_graph_request_transition, "vise.anim.graph.request_transition");
    lua_setfield(vm, -2, "request_transition");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "graph");
    attach_anim_flag_tables(vm);
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "anim");

    lua_createtable(vm, 0, 6);
    lua_pushcfunction(vm, shop_is_available, "vise.shop.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_pushcfunction(vm, shop_add_item, "vise.shop.add_item");
    lua_setfield(vm, -2, "add_item");
    lua_pushcfunction(vm, shop_remove_item, "vise.shop.remove_item");
    lua_setfield(vm, -2, "remove_item");
    lua_pushcfunction(vm, shop_clear, "vise.shop.clear");
    lua_setfield(vm, -2, "clear");
    lua_pushcfunction(vm, shop_observed_count, "vise.shop.observed_count");
    lua_setfield(vm, -2, "observed_count");
    lua_pushcfunction(vm, shop_observed_collections, "vise.shop.observed_collections");
    lua_setfield(vm, -2, "observed_collections");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "shop");

    lua_createtable(vm, 0, 4);
    lua_pushcfunction(vm, item_is_available, "vise.item.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_pushcfunction(vm, item_register_wheel_item, "vise.item.register_wheel_item");
    lua_setfield(vm, -2, "register_wheel_item");
    lua_pushcfunction(vm, item_is_registered, "vise.item.is_registered");
    lua_setfield(vm, -2, "is_registered");
    lua_pushcfunction(vm, item_list_registered, "vise.item.list_registered");
    lua_setfield(vm, -2, "list_registered");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "item");

    lua_createtable(vm, 0, 2);
    lua_pushcfunction(vm, vehicle_addons_list, "vise.vehicle_addons.list");
    lua_setfield(vm, -2, "list");
    lua_pushcfunction(vm, vehicle_addons_has, "vise.vehicle_addons.has");
    lua_setfield(vm, -2, "has");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "vehicle_addons");

    lua_createtable(vm, 0, 14);
    lua_pushcfunction(vm, timecycle_is_available, "vise.timecycle.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_pushcfunction(vm, timecycle_status, "vise.timecycle.status");
    lua_setfield(vm, -2, "status");
    lua_pushcfunction(vm, timecycle_get_script_state, "vise.timecycle.get_script_state");
    lua_setfield(vm, -2, "get_script_state");
    lua_pushcfunction(vm, timecycle_find_modifier, "vise.timecycle.find_modifier");
    lua_setfield(vm, -2, "find_modifier");
    lua_pushcfunction(vm, timecycle_list_modifiers, "vise.timecycle.list_modifiers");
    lua_setfield(vm, -2, "list_modifiers");
    lua_pushcfunction(vm, timecycle_list_active_modifiers, "vise.timecycle.list_active_modifiers");
    lua_setfield(vm, -2, "list_active_modifiers");
    lua_pushcfunction(vm, timecycle_get_var, "vise.timecycle.get_var");
    lua_setfield(vm, -2, "get_var");
    lua_pushcfunction(vm, timecycle_set_var, "vise.timecycle.set_var");
    lua_setfield(vm, -2, "set_var");
    lua_pushcfunction(vm, timecycle_reset_var, "vise.timecycle.reset_var");
    lua_setfield(vm, -2, "reset_var");
    lua_pushcfunction(vm, timecycle_push_modifier, "vise.timecycle.push_modifier");
    lua_setfield(vm, -2, "push_modifier");
    lua_pushcfunction(vm, timecycle_remove_modifier, "vise.timecycle.remove_modifier");
    lua_setfield(vm, -2, "remove_modifier");
    lua_pushcfunction(vm, timecycle_apply_preset, "vise.timecycle.apply_preset");
    lua_setfield(vm, -2, "apply_preset");
    lua_pushcfunction(vm, timecycle_clear, "vise.timecycle.clear");
    lua_setfield(vm, -2, "clear");
    lua_pushcfunction(vm, timecycle_stats, "vise.timecycle.stats");
    lua_setfield(vm, -2, "stats");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "timecycle");

    lua_createtable(vm, 0, 12);
    lua_pushcfunction(vm, modshop_is_available, "vise.modshop.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_pushcfunction(vm, modshop_status, "vise.modshop.status");
    lua_setfield(vm, -2, "status");
    lua_pushcfunction(vm, modshop_list_registered, "vise.modshop.list_registered");
    lua_setfield(vm, -2, "list_registered");
    lua_pushcfunction(vm, modshop_list_shop_items, "vise.modshop.list_shop_items");
    lua_setfield(vm, -2, "list_shop_items");
    lua_pushcfunction(vm, modshop_get_part_status, "vise.modshop.get_part_status");
    lua_setfield(vm, -2, "get_part_status");
    lua_pushcfunction(vm, modshop_register_part, "vise.modshop.register_part");
    lua_setfield(vm, -2, "register_part");
    lua_pushcfunction(vm, modshop_remove_part, "vise.modshop.remove_part");
    lua_setfield(vm, -2, "remove_part");
    lua_pushcfunction(vm, modshop_clear, "vise.modshop.clear");
    lua_setfield(vm, -2, "clear");
    lua_pushcfunction(vm, modshop_set_price, "vise.modshop.set_price");
    lua_setfield(vm, -2, "set_price");
    lua_pushcfunction(vm, modshop_get_price, "vise.modshop.get_price");
    lua_setfield(vm, -2, "get_price");
    lua_pushcfunction(vm, modshop_has_part, "vise.modshop.has_part");
    lua_setfield(vm, -2, "has_part");
    lua_pushcfunction(vm, modshop_stats, "vise.modshop.stats");
    lua_setfield(vm, -2, "stats");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "modshop");

    lua_createtable(vm, 0, 2);
    lua_pushcfunction(vm, durability_is_available, "vise.vehicle.durability_available");
    lua_setfield(vm, -2, "durability_available");
    lua_createtable(vm, 0, 8);
    lua_pushcfunction(vm, durability_is_available, "vise.vehicle.durability.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_pushcfunction(vm, durability_add_crumple_rule, "vise.vehicle.durability.add_crumple_rule");
    lua_setfield(vm, -2, "add_crumple_rule");
    lua_pushcfunction(vm, durability_remove_crumple_rule,
                      "vise.vehicle.durability.remove_crumple_rule");
    lua_setfield(vm, -2, "remove_crumple_rule");
    lua_pushcfunction(vm, durability_clear_crumple_rules,
                      "vise.vehicle.durability.clear_crumple_rules");
    lua_setfield(vm, -2, "clear_crumple_rules");
    lua_pushcfunction(vm, durability_set_vehicle_dent_scale,
                      "vise.vehicle.durability.set_vehicle_dent_scale");
    lua_setfield(vm, -2, "set_vehicle_dent_scale");
    lua_pushcfunction(vm, durability_set_glass_crash_safe,
                      "vise.vehicle.durability.set_bulletproof_glass_crash_safe");
    lua_setfield(vm, -2, "set_bulletproof_glass_crash_safe");
    lua_pushcfunction(vm, durability_set_windscreen_eject_safe,
                      "vise.vehicle.durability.set_bulletproof_windscreen_eject_safe");
    lua_setfield(vm, -2, "set_bulletproof_windscreen_eject_safe");
    lua_pushcfunction(vm, durability_stats, "vise.vehicle.durability.stats");
    lua_setfield(vm, -2, "stats");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "durability");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "vehicle");

    lua_createtable(vm, 0, 11);
    lua_pushcfunction(vm, weapon_is_available, "vise.weapon.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_pushcfunction(vm, weapon_catalog, "vise.weapon.catalog");
    lua_setfield(vm, -2, "catalog");
    lua_pushcfunction(vm, weapon_find, "vise.weapon.find");
    lua_setfield(vm, -2, "find");
    lua_pushcfunction(vm, weapon_ammo_catalog, "vise.weapon.ammo_catalog");
    lua_setfield(vm, -2, "ammo_catalog");
    lua_pushcfunction(vm, weapon_default_ammo, "vise.weapon.default_ammo");
    lua_setfield(vm, -2, "default_ammo");
    lua_pushcfunction(vm, weapon_can_register, "vise.weapon.can_register");
    lua_setfield(vm, -2, "can_register");
    lua_pushcfunction(vm, weapon_register, "vise.weapon.register");
    lua_setfield(vm, -2, "register");
    lua_pushcfunction(vm, weapon_is_registered, "vise.weapon.is_registered");
    lua_setfield(vm, -2, "is_registered");
    lua_pushcfunction(vm, weapon_registered_count, "vise.weapon.registered_count");
    lua_setfield(vm, -2, "registered_count");
    lua_pushcfunction(vm, weapon_list_registered, "vise.weapon.list_registered");
    lua_setfield(vm, -2, "list_registered");
    lua_createtable(vm, 0, 10);
    lua_pushcfunction(vm, weapon_tuning_is_available, "vise.weapon.tuning.is_available");
    lua_setfield(vm, -2, "is_available");
    lua_pushcfunction(vm, weapon_tuning_get_field, "vise.weapon.tuning.get_field");
    lua_setfield(vm, -2, "get_field");
    lua_pushcfunction(vm, weapon_tuning_get_original_field, "vise.weapon.tuning.get_original_field");
    lua_setfield(vm, -2, "get_original_field");
    lua_pushcfunction(vm, weapon_tuning_set_field, "vise.weapon.tuning.set_field");
    lua_setfield(vm, -2, "set_field");
    lua_pushcfunction(vm, weapon_tuning_reset_field, "vise.weapon.tuning.reset_field");
    lua_setfield(vm, -2, "reset_field");
    lua_pushcfunction(vm, weapon_tuning_clear, "vise.weapon.tuning.clear");
    lua_setfield(vm, -2, "clear");
    lua_pushcfunction(vm, weapon_tuning_list_fields, "vise.weapon.tuning.list_fields");
    lua_setfield(vm, -2, "list_fields");
    lua_pushcfunction(vm, weapon_tuning_find_field, "vise.weapon.tuning.find_field");
    lua_setfield(vm, -2, "find_field");
    lua_pushcfunction(vm, weapon_tuning_list_weapons, "vise.weapon.tuning.list_weapons");
    lua_setfield(vm, -2, "list_weapons");
    lua_pushcfunction(vm, weapon_tuning_stats, "vise.weapon.tuning.stats");
    lua_setfield(vm, -2, "stats");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "tuning");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "weapon");

    lua_createtable(vm, 0, 2);
    lua_pushcfunction(vm, memory_read, "vise.memory.read");
    lua_setfield(vm, -2, "read");
    lua_pushcfunction(vm, memory_read_string, "vise.memory.read_string");
    lua_setfield(vm, -2, "read_string");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "memory");

    lua_createtable(vm, 0, 11);
    lua_pushcfunction(vm, input_mods_key, "vise.input.mods_key");
    lua_setfield(vm, -2, "mods_key");
    lua_pushcfunction(vm, input_is_key_down, "vise.input.is_key_down");
    lua_setfield(vm, -2, "is_key_down");
    lua_pushcfunction(vm, input_is_down, "vise.input.is_down");
    lua_setfield(vm, -2, "is_down");
    lua_pushcfunction(vm, input_just_pressed, "vise.input.just_pressed");
    lua_setfield(vm, -2, "just_pressed");
    lua_pushcfunction(vm, input_pad_connected, "vise.input.pad_connected");
    lua_setfield(vm, -2, "pad_connected");
    lua_pushcfunction(vm, input_pad_is_down, "vise.input.pad_is_down");
    lua_setfield(vm, -2, "pad_is_down");
    lua_pushcfunction(vm, input_pad_just_pressed, "vise.input.pad_just_pressed");
    lua_setfield(vm, -2, "pad_just_pressed");
    lua_pushcfunction(vm, input_pad_axis, "vise.input.pad_axis");
    lua_setfield(vm, -2, "pad_axis");
    lua_pushcfunction(vm, input_pad_type, "vise.input.pad_type");
    lua_setfield(vm, -2, "pad_type");
    lua_pushcfunction(vm, input_pad_name, "vise.input.pad_name");
    lua_setfield(vm, -2, "pad_name");
    lua_pushcfunction(vm, input_pad_backend, "vise.input.pad_backend");
    lua_setfield(vm, -2, "pad_backend");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "input");

    lua_createtable(vm, 0, 3);
    lua_pushcfunction(vm, events_on, "vise.events.on");
    lua_setfield(vm, -2, "on");
    lua_pushcfunction(vm, events_off, "vise.events.off");
    lua_setfield(vm, -2, "off");
    lua_pushcfunction(vm, events_emit, "vise.events.emit");
    lua_setfield(vm, -2, "emit");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "events");

    lua_createtable(vm, 0, 5);
    lua_pushcfunction(vm, exports_provide, "vise.exports.provide");
    lua_setfield(vm, -2, "provide");
    lua_pushcfunction(vm, exports_revoke, "vise.exports.revoke");
    lua_setfield(vm, -2, "revoke");
    lua_pushcfunction(vm, exports_has, "vise.exports.has");
    lua_setfield(vm, -2, "has");
    lua_pushcfunction(vm, exports_call, "vise.exports.call");
    lua_setfield(vm, -2, "call");
    lua_pushcfunction(vm, exports_list, "vise.exports.list");
    lua_setfield(vm, -2, "list");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "exports");

    lua_createtable(vm, 0, 4);
    lua_pushcfunction(vm, timer_after, "vise.timer.after");
    lua_setfield(vm, -2, "after");
    lua_pushcfunction(vm, timer_every, "vise.timer.every");
    lua_setfield(vm, -2, "every");
    lua_pushcfunction(vm, timer_cancel, "vise.timer.cancel");
    lua_setfield(vm, -2, "cancel");
    lua_pushcfunction(vm, timer_clear, "vise.timer.clear");
    lua_setfield(vm, -2, "clear");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "timer");

    lua_createtable(vm, 0, 5);
    lua_pushcfunction(vm, storage_get, "vise.storage.get");
    lua_setfield(vm, -2, "get");
    lua_pushcfunction(vm, storage_set, "vise.storage.set");
    lua_setfield(vm, -2, "set");
    lua_pushcfunction(vm, storage_remove, "vise.storage.remove");
    lua_setfield(vm, -2, "remove");
    lua_pushcfunction(vm, storage_clear, "vise.storage.clear");
    lua_setfield(vm, -2, "clear");
    lua_pushcfunction(vm, storage_keys, "vise.storage.keys");
    lua_setfield(vm, -2, "keys");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "storage");

    lua_createtable(vm, 0, 11);
    lua_pushcfunction(vm, audio_play, "vise.audio.play");
    lua_setfield(vm, -2, "play");
    lua_pushcfunction(vm, audio_play_at, "vise.audio.play_at");
    lua_setfield(vm, -2, "play_at");
    lua_pushcfunction(vm, audio_move, "vise.audio.move");
    lua_setfield(vm, -2, "move");
    lua_pushcfunction(vm, audio_stop, "vise.audio.stop");
    lua_setfield(vm, -2, "stop");
    lua_pushcfunction(vm, audio_playing, "vise.audio.playing");
    lua_setfield(vm, -2, "playing");
    lua_pushcfunction(vm, audio_listener, "vise.audio.listener");
    lua_setfield(vm, -2, "listener");
    lua_pushcfunction(vm, audio_bank_register, "vise.audio.bank_register");
    lua_setfield(vm, -2, "bank_register");
    lua_pushcfunction(vm, audio_bank_loaded, "vise.audio.bank_loaded");
    lua_setfield(vm, -2, "bank_loaded");
    lua_pushcfunction(vm, audio_bank_unregister, "vise.audio.bank_unregister");
    lua_setfield(vm, -2, "bank_unregister");
    lua_pushcfunction(vm, audio_engine_bind, "vise.audio.engine_bind");
    lua_setfield(vm, -2, "engine_bind");
    lua_pushcfunction(vm, audio_engine_unbind, "vise.audio.engine_unbind");
    lua_setfield(vm, -2, "engine_unbind");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "audio");

    lua_createtable(vm, 0, 2);
    lua_pushcfunction(vm, menu_sync, "vise.menu.sync");
    lua_setfield(vm, -2, "sync");
    lua_pushcfunction(vm, menu_poll_cmd, "vise.menu.poll_cmd");
    lua_setfield(vm, -2, "poll_cmd");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "menu");

    lua_createtable(vm, 0, 33);
    lua_pushcfunction(vm, ui_available, "vise.ui.available");
    lua_setfield(vm, -2, "available");
    lua_pushcfunction(vm, ui_on_menu, "vise.ui.on_menu");
    lua_setfield(vm, -2, "on_menu");
    lua_pushcfunction(vm, ui_on_hud, "vise.ui.on_hud");
    lua_setfield(vm, -2, "on_hud");
    lua_pushcfunction(vm, ui_window, "vise.ui.window");
    lua_setfield(vm, -2, "window");
    lua_pushcfunction(vm, ui_text, "vise.ui.text");
    lua_setfield(vm, -2, "text");
    lua_pushcfunction(vm, ui_button, "vise.ui.button");
    lua_setfield(vm, -2, "button");
    lua_pushcfunction(vm, ui_checkbox, "vise.ui.checkbox");
    lua_setfield(vm, -2, "checkbox");
    lua_pushcfunction(vm, ui_slider_float, "vise.ui.slider_float");
    lua_setfield(vm, -2, "slider_float");
    lua_pushcfunction(vm, ui_slider_int, "vise.ui.slider_int");
    lua_setfield(vm, -2, "slider_int");
    lua_pushcfunction(vm, ui_separator, "vise.ui.separator");
    lua_setfield(vm, -2, "separator");
    lua_pushcfunction(vm, ui_same_line, "vise.ui.same_line");
    lua_setfield(vm, -2, "same_line");
    lua_pushcfunction(vm, ui_push_color, "vise.ui.push_color");
    lua_setfield(vm, -2, "push_color");
    lua_pushcfunction(vm, ui_pop_color, "vise.ui.pop_color");
    lua_setfield(vm, -2, "pop_color");
    lua_pushcfunction(vm, ui_draw_rect, "vise.ui.draw_rect");
    lua_setfield(vm, -2, "draw_rect");
    lua_pushcfunction(vm, ui_draw_text, "vise.ui.draw_text");
    lua_setfield(vm, -2, "draw_text");
    lua_pushcfunction(vm, ui_draw_line, "vise.ui.draw_line");
    lua_setfield(vm, -2, "draw_line");
    lua_pushcfunction(vm, ui_draw_image, "vise.ui.draw_image");
    lua_setfield(vm, -2, "draw_image");
    lua_pushcfunction(vm, ui_load_font, "vise.ui.load_font");
    lua_setfield(vm, -2, "load_font");
    lua_pushcfunction(vm, ui_push_font, "vise.ui.push_font");
    lua_setfield(vm, -2, "push_font");
    lua_pushcfunction(vm, ui_pop_font, "vise.ui.pop_font");
    lua_setfield(vm, -2, "pop_font");
    lua_pushcfunction(vm, ui_measure_text, "vise.ui.measure_text");
    lua_setfield(vm, -2, "measure_text");
    lua_pushcfunction(vm, ui_canvas_create, "vise.ui.canvas_create");
    lua_setfield(vm, -2, "canvas_create");
    lua_pushcfunction(vm, ui_canvas_update, "vise.ui.canvas_update");
    lua_setfield(vm, -2, "canvas_update");
    lua_pushcfunction(vm, ui_canvas_draw, "vise.ui.canvas_draw");
    lua_setfield(vm, -2, "canvas_draw");
    lua_pushcfunction(vm, ui_canvas_destroy, "vise.ui.canvas_destroy");
    lua_setfield(vm, -2, "canvas_destroy");
    lua_pushcfunction(vm, ui_viewport_size, "vise.ui.viewport_size");
    lua_setfield(vm, -2, "viewport_size");
    lua_pushcfunction(vm, ui_push_clip_rect, "vise.ui.push_clip_rect");
    lua_setfield(vm, -2, "push_clip_rect");
    lua_pushcfunction(vm, ui_pop_clip_rect, "vise.ui.pop_clip_rect");
    lua_setfield(vm, -2, "pop_clip_rect");
    lua_pushcfunction(vm, ui_draw_rect_outline, "vise.ui.draw_rect_outline");
    lua_setfield(vm, -2, "draw_rect_outline");
    lua_pushcfunction(vm, ui_draw_game_atlas, "vise.ui.draw_game_atlas");
    lua_setfield(vm, -2, "draw_game_atlas");
    lua_pushcfunction(vm, ui_draw_rect_gradient, "vise.ui.draw_rect_gradient");
    lua_setfield(vm, -2, "draw_rect_gradient");
    lua_pushcfunction(vm, ui_draw_text_px, "vise.ui.draw_text_px");
    lua_setfield(vm, -2, "draw_text_px");
    lua_pushcfunction(vm, ui_measure_text_px, "vise.ui.measure_text_px");
    lua_setfield(vm, -2, "measure_text_px");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "ui");

    lua_createtable(vm, 0, 9);
    lua_pushcfunction(vm, gameui_available, "vise.gameui.available");
    lua_setfield(vm, -2, "available");
    lua_pushcfunction(vm, gameui_generation, "vise.gameui.generation");
    lua_setfield(vm, -2, "generation");
    lua_pushcfunction(vm, gameui_status, "vise.gameui.status");
    lua_setfield(vm, -2, "status");
    lua_pushcfunction(vm, gameui_notice, "vise.gameui.notice");
    lua_setfield(vm, -2, "notice");
    lua_pushcfunction(vm, gameui_cancel, "vise.gameui.cancel");
    lua_setfield(vm, -2, "cancel");
    lua_pushcfunction(vm, gameui_hud, "vise.gameui.hud");
    lua_setfield(vm, -2, "hud");
    lua_pushcfunction(vm, gameui_hud_poll, "vise.gameui.hud_poll");
    lua_setfield(vm, -2, "hud_poll");
    lua_pushcfunction(vm, gameui_prompt, "vise.gameui.prompt");
    lua_setfield(vm, -2, "prompt");
    lua_pushcfunction(vm, gameui_prompt_pressed, "vise.gameui.prompt_pressed");
    lua_setfield(vm, -2, "prompt_pressed");
    lua_pushcfunction(vm, gameui_prompt_hide, "vise.gameui.prompt_hide");
    lua_setfield(vm, -2, "prompt_hide");
    lua_pushcfunction(vm, gameui_group, "vise.gameui.group");
    lua_setfield(vm, -2, "group");
    lua_pushcfunction(vm, gameui_group_poll, "vise.gameui.group_poll");
    lua_setfield(vm, -2, "group_poll");
    lua_pushcfunction(vm, gameui_group_close, "vise.gameui.group_close");
    lua_setfield(vm, -2, "group_close");
    lua_pushcfunction(vm, gameui_page, "vise.gameui.page");
    lua_setfield(vm, -2, "page");
    lua_pushcfunction(vm, gameui_page_close, "vise.gameui.page_close");
    lua_setfield(vm, -2, "page_close");
    lua_pushcfunction(vm, gameui_page_update, "vise.gameui.page_update");
    lua_setfield(vm, -2, "page_update");
    lua_pushcfunction(vm, gameui_page_poll, "vise.gameui.page_poll");
    lua_setfield(vm, -2, "page_poll");
    lua_pushcfunction(vm, gameui_mission_flag, "vise.gameui.mission_flag");
    lua_setfield(vm, -2, "mission_flag");
    lua_pushcfunction(vm, gameui_phone_contact_add, "vise.gameui.phone_contact_add");
    lua_setfield(vm, -2, "phone_contact_add");
    lua_pushcfunction(vm, gameui_phone_contact_remove, "vise.gameui.phone_contact_remove");
    lua_setfield(vm, -2, "phone_contact_remove");
    lua_pushcfunction(vm, gameui_phone_contact_poll, "vise.gameui.phone_contact_poll");
    lua_setfield(vm, -2, "phone_contact_poll");
    lua_pushcfunction(vm, gameui_save_get, "vise.gameui.save_get");
    lua_setfield(vm, -2, "save_get");
    lua_pushcfunction(vm, gameui_save_set, "vise.gameui.save_set");
    lua_setfield(vm, -2, "save_set");
    lua_pushcfunction(vm, gameui_save_reset, "vise.gameui.save_reset");
    lua_setfield(vm, -2, "save_reset");

    lua_createtable(vm, 0, 33);
    lua_pushcfunction(vm, gameui_phone_app_add, "vise.gameui.phone.app_add");
    lua_setfield(vm, -2, "app_add");
    lua_pushcfunction(vm, gameui_phone_app_remove, "vise.gameui.phone.app_remove");
    lua_setfield(vm, -2, "app_remove");
    lua_pushcfunction(vm, gameui_phone_app_poll, "vise.gameui.phone.app_poll");
    lua_setfield(vm, -2, "app_poll");
    lua_pushcfunction(vm, gameui_phone_home_apps, "vise.gameui.phone.home_apps");
    lua_setfield(vm, -2, "home_apps");
    lua_pushcfunction(vm, gameui_phone_unlocked_apps, "vise.gameui.phone.unlocked_apps");
    lua_setfield(vm, -2, "unlocked_apps");
    lua_pushcfunction(vm, gameui_phone_home_status, "vise.gameui.phone.home_status");
    lua_setfield(vm, -2, "home_status");
    lua_pushcfunction(vm, gameui_phone_selected_app, "vise.gameui.phone.selected_app");
    lua_setfield(vm, -2, "selected_app");
    lua_pushcfunction(vm, gameui_phone_open_app, "vise.gameui.phone.open_app");
    lua_setfield(vm, -2, "open_app");
    lua_pushcfunction(vm, gameui_phone_messages, "vise.gameui.phone.messages");
    lua_setfield(vm, -2, "messages");
    lua_pushcfunction(vm, gameui_phone_reminders, "vise.gameui.phone.reminders");
    lua_setfield(vm, -2, "reminders");
    lua_pushcfunction(vm, gameui_phone_app_lock, "vise.gameui.phone.app_lock");
    lua_setfield(vm, -2, "app_lock");
    lua_pushcfunction(vm, gameui_phone_app_dot, "vise.gameui.phone.app_dot");
    lua_setfield(vm, -2, "app_dot");
    lua_pushcfunction(vm, gameui_phone_label_watch, "vise.gameui.phone.label_watch");
    lua_setfield(vm, -2, "label_watch");
    lua_pushcfunction(vm, gameui_phone_label_show, "vise.gameui.phone.label_show");
    lua_setfield(vm, -2, "label_show");
    lua_pushcfunction(vm, gameui_phone_select_watch, "vise.gameui.phone.select_watch");
    lua_setfield(vm, -2, "select_watch");
    lua_pushcfunction(vm, gameui_phone_select_poll, "vise.gameui.phone.select_poll");
    lua_setfield(vm, -2, "select_poll");
    lua_pushcfunction(vm, gameui_phone_label_rows, "vise.gameui.phone.label_rows");
    lua_setfield(vm, -2, "label_rows");
    lua_pushcfunction(vm, gameui_phone_reminder_add, "vise.gameui.phone.reminder_add");
    lua_setfield(vm, -2, "reminder_add");
    lua_pushcfunction(vm, gameui_phone_message_send, "vise.gameui.phone.message_send");
    lua_setfield(vm, -2, "message_send");
    lua_pushcfunction(vm, gameui_phone_feed_post, "vise.gameui.phone.feed_post");
    lua_setfield(vm, -2, "feed_post");
    lua_pushcfunction(vm, gameui_phone_wallpaper_set, "vise.gameui.phone.wallpaper_set");
    lua_setfield(vm, -2, "wallpaper_set");
    lua_pushcfunction(vm, gameui_phone_picture_set, "vise.gameui.phone.picture_set");
    lua_setfield(vm, -2, "picture_set");
    lua_pushcfunction(vm, gameui_phone_is_open, "vise.gameui.phone.is_open");
    lua_setfield(vm, -2, "is_open");
    lua_pushcfunction(vm, gameui_phone_screen_rect, "vise.gameui.phone.screen_rect");
    lua_setfield(vm, -2, "screen_rect");
    lua_pushcfunction(vm, gameui_phone_set_screen_rect, "vise.gameui.phone.set_screen_rect");
    lua_setfield(vm, -2, "set_screen_rect");
    lua_pushcfunction(vm, gameui_phone_contact_callable_add, "vise.gameui.phone.contact_add");
    lua_setfield(vm, -2, "contact_add");
    lua_pushcfunction(vm, gameui_phone_contact_callable_remove, "vise.gameui.phone.contact_remove");
    lua_setfield(vm, -2, "contact_remove");
    lua_pushcfunction(vm, gameui_phone_contact_callable_clear, "vise.gameui.phone.contact_clear");
    lua_setfield(vm, -2, "contact_clear");
    lua_pushcfunction(vm, gameui_phone_contact_callable_poll, "vise.gameui.phone.contact_poll");
    lua_setfield(vm, -2, "contact_poll");
    lua_pushcfunction(vm, gameui_phone_contact_callable_choose, "vise.gameui.phone.contact_choose");
    lua_setfield(vm, -2, "contact_choose");
    lua_pushcfunction(vm, gameui_phone_call_show, "vise.gameui.phone.call_show");
    lua_setfield(vm, -2, "call_show");
    lua_pushcfunction(vm, gameui_phone_call_update, "vise.gameui.phone.call_update");
    lua_setfield(vm, -2, "call_update");
    lua_pushcfunction(vm, gameui_phone_call_end, "vise.gameui.phone.call_end");
    lua_setfield(vm, -2, "call_end");
    lua_pushcfunction(vm, gameui_phone_call_state, "vise.gameui.phone.call_state");
    lua_setfield(vm, -2, "call_state");
    lua_pushcfunction(vm, gameui_phone_screen_state, "vise.gameui.phone.screen_state");
    lua_setfield(vm, -2, "screen_state");
    lua_pushcfunction(vm, gameui_phone_overlay_set, "vise.gameui.phone.overlay_set");
    lua_setfield(vm, -2, "overlay_set");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "phone");

    lua_createtable(vm, 0, 2);
    lua_pushcfunction(vm, gameui_pause_row_add, "vise.gameui.pause.row_add");
    lua_setfield(vm, -2, "row_add");
    lua_pushcfunction(vm, gameui_pause_row_remove, "vise.gameui.pause.row_remove");
    lua_setfield(vm, -2, "row_remove");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "pause");

    lua_createtable(vm, 0, 4);
    lua_pushcfunction(vm, gameui_settings_section_add, "vise.gameui.settings.section_add");
    lua_setfield(vm, -2, "section_add");
    lua_pushcfunction(vm, gameui_settings_section_remove, "vise.gameui.settings.section_remove");
    lua_setfield(vm, -2, "section_remove");
    lua_pushcfunction(vm, gameui_settings_row_add, "vise.gameui.settings.row_add");
    lua_setfield(vm, -2, "row_add");
    lua_pushcfunction(vm, gameui_settings_row_remove, "vise.gameui.settings.row_remove");
    lua_setfield(vm, -2, "row_remove");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "settings");

    lua_createtable(vm, 0, 3);
    lua_pushcfunction(vm, gameui_radio_station_add, "vise.gameui.radio.station_add");
    lua_setfield(vm, -2, "station_add");
    lua_pushcfunction(vm, gameui_radio_station_remove, "vise.gameui.radio.station_remove");
    lua_setfield(vm, -2, "station_remove");
    lua_pushcfunction(vm, gameui_radio_tile_set, "vise.gameui.radio.tile_set");
    lua_setfield(vm, -2, "tile_set");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "radio");

    lua_pushcfunction(vm, gameui_picture_load, "vise.gameui.picture_load");
    lua_setfield(vm, -2, "picture_load");
    lua_pushcfunction(vm, gameui_picture_rgba, "vise.gameui.picture_rgba");
    lua_setfield(vm, -2, "picture_rgba");
    lua_pushcfunction(vm, gameui_raster_frame, "vise.gameui.raster_frame");
    lua_setfield(vm, -2, "raster_frame");
    lua_pushcfunction(vm, gameui_sprite_budget, "vise.gameui.sprite_budget");
    lua_setfield(vm, -2, "sprite_budget");
    lua_pushcfunction(vm, gameui_picture_release, "vise.gameui.picture_release");
    lua_setfield(vm, -2, "picture_release");
    lua_pushcfunction(vm, gameui_picture_bind, "vise.gameui.picture_bind");
    lua_setfield(vm, -2, "picture_bind");
    lua_pushcfunction(vm, gameui_game_atlas, "vise.gameui.game_atlas");
    lua_setfield(vm, -2, "game_atlas");
    lua_pushcfunction(vm, gameui_need_text, "vise.gameui.need_text");
    lua_setfield(vm, -2, "need_text");
    lua_pushcfunction(vm, gameui_glyph_atlas, "vise.gameui.glyph_atlas");
    lua_setfield(vm, -2, "glyph_atlas");
    lua_pushcfunction(vm, gameui_texture_set, "vise.gameui.texture_set");
    lua_setfield(vm, -2, "texture_set");
    lua_pushcfunction(vm, gameui_texture_set_release, "vise.gameui.texture_set_release");
    lua_setfield(vm, -2, "texture_set_release");
    lua_pushcfunction(vm, gameui_text_key, "vise.gameui.text_key");
    lua_setfield(vm, -2, "text_key");
    lua_pushcfunction(vm, gameui_text_key_release, "vise.gameui.text_key_release");
    lua_setfield(vm, -2, "text_key_release");
    lua_pushcfunction(vm, gameui_text_set, "vise.gameui.text_set");
    lua_setfield(vm, -2, "text_set");
    lua_pushcfunction(vm, gameui_text_clear, "vise.gameui.text_clear");
    lua_setfield(vm, -2, "text_clear");
    lua_pushcfunction(vm, gameui_text_override, "vise.gameui.text_override");
    lua_setfield(vm, -2, "text_override");

    lua_createtable(vm, 0, 4);
    lua_pushcfunction(vm, gameui_map_style_add, "vise.gameui.map.style_add");
    lua_setfield(vm, -2, "style_add");
    lua_pushcfunction(vm, gameui_map_style_remove, "vise.gameui.map.style_remove");
    lua_setfield(vm, -2, "style_remove");
    lua_pushcfunction(vm, gameui_map_sprite_add, "vise.gameui.map.sprite_add");
    lua_setfield(vm, -2, "sprite_add");
    lua_pushcfunction(vm, gameui_map_sprite_remove, "vise.gameui.map.sprite_remove");
    lua_setfield(vm, -2, "sprite_remove");
    lua_pushcfunction(vm, gameui_map_sprite_swap, "vise.gameui.map.sprite_swap");
    lua_setfield(vm, -2, "sprite_swap");
    lua_pushcfunction(vm, gameui_map_row_add, "vise.gameui.map.row_add");
    lua_setfield(vm, -2, "row_add");
    lua_pushcfunction(vm, gameui_map_row_remove, "vise.gameui.map.row_remove");
    lua_setfield(vm, -2, "row_remove");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "map");

    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "gameui");

    lua_createtable(vm, 0, 10);
    lua_pushcfunction(vm, spawn_available, "vise.spawn.available");
    lua_setfield(vm, -2, "available");
    lua_pushcfunction(vm, spawn_is_enabled, "vise.spawn.is_enabled");
    lua_setfield(vm, -2, "is_enabled");
    lua_pushcfunction(vm, spawn_set_enabled, "vise.spawn.set_enabled");
    lua_setfield(vm, -2, "set_enabled");
    lua_pushcfunction(vm, spawn_stats, "vise.spawn.stats");
    lua_setfield(vm, -2, "stats");
    lua_pushcfunction(vm, spawn_add_rule, "vise.spawn.add_rule");
    lua_setfield(vm, -2, "add_rule");
    lua_pushcfunction(vm, spawn_on_ped, "vise.spawn.on_ped");
    lua_setfield(vm, -2, "on_ped");
    lua_pushcfunction(vm, spawn_on_vehicle, "vise.spawn.on_vehicle");
    lua_setfield(vm, -2, "on_vehicle");
    lua_pushcfunction(vm, spawn_on_spawn, "vise.spawn.on_spawn");
    lua_setfield(vm, -2, "on_spawn");
    lua_pushcfunction(vm, spawn_remove, "vise.spawn.remove");
    lua_setfield(vm, -2, "remove");
    lua_pushcfunction(vm, spawn_clear, "vise.spawn.clear");
    lua_setfield(vm, -2, "clear");
    lua_setreadonly(vm, -1, true);
    lua_setfield(vm, -2, "spawn");

    // A package's identity is fixed for the life of every version of its entry:
    // reading it from the manifest is the script's only view of the folder.
    if (const auto* package = script(vm).package()) {
        lua_createtable(vm, 0, 4);
        const auto field = [vm](const char* name, const std::string& value) {
            lua_pushlstring(vm, value.data(), value.size());
            lua_setfield(vm, -2, name);
        };
        field("id", package->id);
        field("name", package->name);
        field("version", package->version);
        field("entry", package->entry);
        lua_setreadonly(vm, -1, true);
        lua_setfield(vm, -2, "mod");
    }
    lua_setreadonly(vm, -1, true);
    lua_setglobal(vm, "vise");
    if (script(vm).enable_require_) {
        lua_pushcfunction(vm, require_module, "require");
        lua_setglobal(vm, "require");
    }
    luaL_sandbox(vm);
    return 0;
}

int Script::log(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t length = 0;
    const char* text = luaL_checklstring(vm, 1, &length);
    length = std::min(length, log_length);

    if (self.loading_) {
        if (self.init_log_count_ < self.init_logs_.size()) {
            auto& line = self.init_logs_[self.init_log_count_++];
            std::copy_n(text, length, line.text.data());
            line.length = length;
        } else {
            ++self.dropped_logs_;
        }
    } else if (self.ui_bridge_active_ != nullptr) {
        if (self.ui_log_count_ < log_limit) {
            ++self.ui_log_count_;
            self.host_.log(VISE_LOG_INFO, std::string_view(text, length));
        } else {
            ++self.dropped_logs_;
        }
    } else if (self.tick_log_count_ < log_limit) {
        ++self.tick_log_count_;
        self.host_.log(VISE_LOG_INFO, std::string_view(text, length));
    } else {
        ++self.dropped_logs_;
    }
    return 0;
}

int Script::register_tick(lua_State* vm)
{
    auto& self = script(vm);
    luaL_checktype(vm, 1, LUA_TFUNCTION);
    if (!self.loading_)
        luaL_errorL(vm, "register tick handlers during initialization");
    if (self.handler_count_ == self.handlers_.size())
        luaL_errorL(vm, "Luau tick handler limit exceeded");

    self.handlers_[self.handler_count_].function = lua_ref(vm, 1);
    ++self.handler_count_;
    return 0;
}

int Script::register_unload(lua_State* vm)
{
    auto& self = script(vm);
    luaL_checktype(vm, 1, LUA_TFUNCTION);
    if (self.unloading_)
        luaL_errorL(vm, "unload handlers cannot be registered while unloading");
    if (self.unload_handler_count_ == self.unload_handlers_.size())
        luaL_errorL(vm, "Luau unload handler limit exceeded");

    self.unload_handlers_[self.unload_handler_count_] = lua_ref(vm, 1);
    ++self.unload_handler_count_;
    return 0;
}

int Script::wait(lua_State* vm)
{
    auto* handler = script(vm).current_;
    if (!handler || handler->thread != vm) {
        if (script(vm).export_calls_ > 0)
            luaL_errorL(vm, "WAIT cannot pause a function offered with vise.exports.provide: it must "
                            "return without waiting (use vise.timer.after for later work)");
        luaL_errorL(vm, "WAIT requires a running tick handler");
    }
    const auto milliseconds = luaL_checknumber(vm, 1);
    if (!std::isfinite(milliseconds) || milliseconds < 0 || milliseconds > 60000)
        luaL_errorL(vm, "WAIT expects 0 to 60000 milliseconds");

    handler->remaining = milliseconds / 1000.0;
    return lua_yield(vm, 0);
}

int Script::joaat(lua_State* vm)
{
    std::size_t length = 0;
    const char* text = luaL_checklstring(vm, 1, &length);
    const uint32_t hash = compute_joaat(std::string_view(text, length));
    lua_pushnumber(vm, static_cast<double>(hash));
    return 1;
}

int Script::joaat_lit(lua_State* vm)
{
    std::size_t length = 0;
    const char* text = luaL_checklstring(vm, 1, &length);
    const uint32_t hash = compute_joaat_lit(std::string_view(text, length));
    lua_pushnumber(vm, static_cast<double>(hash));
    return 1;
}

int Script::mm3_64(lua_State* vm)
{
    std::size_t length = 0;
    const char* text = luaL_checklstring(vm, 1, &length);
    const uint64_t hash = compute_mm3_64(std::string_view(text, length));
    std::array<char, 18> hex{};
    format_hex_u64(hash, hex);
    lua_pushlstring(vm, hex.data(), hex.size());
    return 1;
}

int Script::version(lua_State* vm)
{
    lua_createtable(vm, 0, 4);
    lua_pushlstring(vm, runtime_version.data(), runtime_version.size());
    lua_setfield(vm, -2, "version");
    lua_pushnumber(vm, static_cast<double>(VISE_ABI_MAJOR));
    lua_setfield(vm, -2, "abi_major");
    lua_pushnumber(vm, static_cast<double>(VISE_ABI_MINOR));
    lua_setfield(vm, -2, "abi_minor");
    lua_pushlstring(vm, runtime_engine.data(), runtime_engine.size());
    lua_setfield(vm, -2, "engine");
    return 1;
}

int Script::platform(lua_State* vm)
{
    constexpr std::string_view name = runtime_platform();
    lua_pushlstring(vm, name.data(), name.size());
    return 1;
}

int Script::native_available(lua_State* vm)
{
    lua_pushboolean(vm, script(vm).host_.has_natives() ? 1 : 0);
    return 1;
}

int Script::native_resolve(lua_State* vm)
{
    std::size_t length = 0;
    const char* name = luaL_checklstring(vm, 1, &length);
    uint64_t hash = 0;
    if (script(vm).host_.resolve_native_name(std::string_view(name, length), &hash) != VISE_OK) {
        lua_pushnil(vm);
        return 1;
    }
    std::array<char, 18> hex{};
    format_hex_u64(hash, hex);
    lua_pushlstring(vm, hex.data(), hex.size());
    return 1;
}

int Script::native_handle_valid(lua_State* vm)
{
    if (lua_type(vm, 1) != LUA_TSTRING) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    std::size_t length = 0;
    const char* bytes = lua_tolstring(vm, 1, &length);
    if (length != 16u || !bytes) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    bool non_zero = false;
    for (std::size_t i = 0; i < 16u; ++i) {
        if (bytes[i] != 0) {
            non_zero = true;
            break;
        }
    }
    lua_pushboolean(vm, non_zero ? 1 : 0);
    return 1;
}

// Game code reads and writes vector arguments with aligned 16-byte moves (movaps), which
// fault on anything less, and a Luau buffer's bytes are only 8-byte aligned. A buf argument
// that is not 16-byte aligned therefore reaches the native as an aligned copy, which goes
// back into the Luau buffer after the call.
constexpr std::uintptr_t native_buffer_alignment = 16u;

struct BufferCopies {
    struct Copy {
        void* luau = nullptr;
        const void* passed = nullptr;
        std::size_t len = 0;
    };
    std::array<Copy, VISE_NATIVE_MAX_ARGS> items{};
    std::size_t count = 0;

    // The address already passed for this buffer, if it came before in the same call (a copy,
    // or the buffer itself when it needed none): one buffer passed twice must stay one
    // address, or the second copy would undo writes to the first.
    [[nodiscard]] const void* find(const void* luau) const noexcept
    {
        for (std::size_t i = 0; i < count; ++i) {
            if (items[i].luau == luau)
                return items[i].passed;
        }
        return nullptr;
    }

    void copy_back() const noexcept
    {
        for (std::size_t i = 0; i < count; ++i) {
            if (items[i].passed != items[i].luau)
                std::memcpy(items[i].luau, items[i].passed, items[i].len);
        }
    }
};

void pack_native_args(lua_State* vm, const ParsedSignature& sig, int first_arg,
                      vise::NativeCall& call, BufferCopies& copies)
{
    const int provided = lua_gettop(vm) - (first_arg - 1);
    if (provided != static_cast<int>(sig.arg_lua_count)) {
        luaL_errorL(vm, "native signature expects %d arguments, got %d",
                   static_cast<int>(sig.arg_lua_count), provided);
    }

    int arg_idx = first_arg;
    for (std::size_t i = 0; i < sig.arg_type_count; ++i) {
        switch (sig.args[i]) {
        case NativeSlotType::i32: {
            const double val = luaL_checknumber(vm, arg_idx);
            if (!std::isfinite(val) || val < -2147483648.0 || val > 2147483647.0)
                luaL_argerror(vm, arg_idx, "i32 argument out of range");
            call.push_i32(static_cast<int32_t>(val));
            arg_idx += 1;
            break;
        }
        case NativeSlotType::u32: {
            const double val = luaL_checknumber(vm, arg_idx);
            if (!std::isfinite(val) || val < 0.0 || val > 4294967295.0)
                luaL_argerror(vm, arg_idx, "u32 argument out of range");
            call.push_u32(static_cast<uint32_t>(val));
            arg_idx += 1;
            break;
        }
        case NativeSlotType::boolean: {
            call.push_bool(luaL_checkboolean(vm, arg_idx) != 0);
            arg_idx += 1;
            break;
        }
        case NativeSlotType::f32: {
            const double val = luaL_checknumber(vm, arg_idx);
            const float f = static_cast<float>(val);
            if (!std::isfinite(val) || !std::isfinite(f))
                luaL_argerror(vm, arg_idx, "f32 argument must be finite");
            call.push_f32(f);
            arg_idx += 1;
            break;
        }
        case NativeSlotType::i64: {
            const int arg_type = lua_type(vm, arg_idx);
            if (arg_type == LUA_TSTRING) {
                std::size_t len = 0;
                const char* text = lua_tolstring(vm, arg_idx, &len);
                int64_t parsed = 0;
                if (!parse_i64_string(std::string_view(text, len), parsed))
                    luaL_argerror(vm, arg_idx, "invalid i64 string");
                call.push_i64(parsed);
            } else if (arg_type == LUA_TNUMBER) {
                const double val = lua_tonumber(vm, arg_idx);
                if (!std::isfinite(val) || val < -9223372036854775808.0 ||
                    val >= 9223372036854775808.0) {
                    luaL_argerror(vm, arg_idx, "i64 argument out of range");
                }
                call.push_i64(static_cast<int64_t>(val));
            } else {
                luaL_typeerror(vm, arg_idx, "number or string");
            }
            arg_idx += 1;
            break;
        }
        case NativeSlotType::u64: {
            const int arg_type = lua_type(vm, arg_idx);
            if (arg_type == LUA_TSTRING) {
                std::size_t len = 0;
                const char* text = lua_tolstring(vm, arg_idx, &len);
                uint64_t parsed = 0;
                if (!parse_u64_string(std::string_view(text, len), parsed))
                    luaL_argerror(vm, arg_idx, "invalid u64 string");
                call.push_u64(parsed);
            } else if (arg_type == LUA_TNUMBER) {
                const double val = lua_tonumber(vm, arg_idx);
                if (!std::isfinite(val) || val < 0.0 || val >= 18446744073709551616.0)
                    luaL_argerror(vm, arg_idx, "u64 argument out of range");
                call.push_u64(static_cast<uint64_t>(val));
            } else {
                luaL_typeerror(vm, arg_idx, "number or string");
            }
            arg_idx += 1;
            break;
        }
        case NativeSlotType::handle: {
            std::size_t len = 0;
            const char* bytes = luaL_checklstring(vm, arg_idx, &len);
            if (len != 16u)
                luaL_argerror(vm, arg_idx, "handle must be a 16-byte string");
            uint64_t lo = 0;
            uint64_t hi = 0;
            std::memcpy(&lo, bytes, sizeof(lo));
            std::memcpy(&hi, bytes + sizeof(lo), sizeof(hi));
            call.push_handle({lo, hi});
            arg_idx += 1;
            break;
        }
        case NativeSlotType::vec3: {
            const double dx = luaL_checknumber(vm, arg_idx);
            const double dy = luaL_checknumber(vm, arg_idx + 1);
            const double dz = luaL_checknumber(vm, arg_idx + 2);
            const float x = static_cast<float>(dx);
            const float y = static_cast<float>(dy);
            const float z = static_cast<float>(dz);
            if (!std::isfinite(dx) || !std::isfinite(x))
                luaL_argerror(vm, arg_idx, "vec3 x argument must be finite");
            if (!std::isfinite(dy) || !std::isfinite(y))
                luaL_argerror(vm, arg_idx + 1, "vec3 y argument must be finite");
            if (!std::isfinite(dz) || !std::isfinite(z))
                luaL_argerror(vm, arg_idx + 2, "vec3 z argument must be finite");
            call.push_vec3({x, y, z});
            arg_idx += 3;
            break;
        }
        case NativeSlotType::buffer:
        case NativeSlotType::script_struct: {
            // The buffer is an argument on the Luau stack, so it stays alive (and Luau's
            // collector never moves it) until the native returns.
            // A script struct starts with an 8-byte header and its fields are 16-byte aligned
            // after it (TASK_FOLLOW_NAV_MESH_TO_COORD reads its target with vmovaps at +0x08).
            const std::uintptr_t offset =
                sig.args[i] == NativeSlotType::script_struct ? 8u : 0u;
            std::size_t len = 0;
            void* bytes = luaL_checkbuffer(vm, arg_idx, &len);
            if (len == 0u || !bytes)
                luaL_argerror(vm, arg_idx, "buf argument must not be empty");
            auto address = reinterpret_cast<std::uintptr_t>(bytes);
            const void* copied = copies.find(bytes);
            if (copied != nullptr &&
                reinterpret_cast<std::uintptr_t>(copied) % native_buffer_alignment == offset) {
                address = reinterpret_cast<std::uintptr_t>(copied);
            } else if (copied != nullptr) {
                luaL_argerror(vm, arg_idx, "one buffer passed as buf and sbuf");
            } else if (address % native_buffer_alignment == offset) {
                copies.items[copies.count] = {bytes, bytes, len};
                copies.count += 1u;
            } else {
                // The copy is a Luau buffer left on the stack, like a str argument's copy: it
                // stays alive and in place until the native returns, and it counts against
                // the script's memory limit.
                luaL_checkstack(vm, 1, "native buf argument");
                auto* room = static_cast<char*>(
                    lua_newbuffer(vm, len + native_buffer_alignment - 1u + offset));
                address = ((reinterpret_cast<std::uintptr_t>(room) + native_buffer_alignment - 1u) &
                           ~(native_buffer_alignment - 1u)) +
                          offset;
                auto* aligned = reinterpret_cast<void*>(address);
                std::memcpy(aligned, bytes, len);
                copies.items[copies.count] = {bytes, aligned, len};
                copies.count += 1u;
            }
            call.push_u64(static_cast<uint64_t>(address));
            arg_idx += 1;
            break;
        }
        case NativeSlotType::string: {
            // Numbers are not coerced: a count passed where text belongs is a mistake.
            if (lua_type(vm, arg_idx) != LUA_TSTRING)
                luaL_typeerror(vm, arg_idx, "string");
            std::size_t len = 0;
            const char* text = lua_tolstring(vm, arg_idx, &len);
            if (std::memchr(text, 0, len) != nullptr)
                luaL_argerror(vm, arg_idx, "str argument must not contain a NUL byte");
            // The native gets its own copy, in a Luau buffer left on the stack: it stays
            // alive and in place until the native returns, it counts against the script's
            // memory limit, and a native that writes to it cannot reach the Luau string.
            luaL_checkstack(vm, 1, "native string argument");
            auto* copy = static_cast<char*>(lua_newbuffer(vm, len + 1u));
            std::memcpy(copy, text, len);
            copy[len] = '\0';
            call.push_u64(static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(copy)));
            arg_idx += 1;
            break;
        }
        }
    }
}

int push_native_returns(lua_State* vm, const ParsedSignature& sig, const vise::NativeCall& call)
{
    if (sig.ret_lua_count > 0u)
        luaL_checkstack(vm, static_cast<int>(sig.ret_lua_count), "native return stack");

    uint32_t slot = 0;
    for (std::size_t i = 0; i < sig.ret_type_count; ++i) {
        switch (sig.rets[i]) {
        case NativeSlotType::i32:
            lua_pushnumber(vm, static_cast<double>(call.return_i32(slot)));
            slot += 1u;
            break;
        case NativeSlotType::u32:
            lua_pushnumber(vm, static_cast<double>(static_cast<uint32_t>(call.return_u64(slot))));
            slot += 1u;
            break;
        case NativeSlotType::boolean:
            lua_pushboolean(vm, call.return_bool(slot) ? 1 : 0);
            slot += 1u;
            break;
        case NativeSlotType::f32:
            lua_pushnumber(vm, static_cast<double>(call.return_f32(slot)));
            slot += 1u;
            break;
        case NativeSlotType::i64:
            lua_pushnumber(vm, static_cast<double>(static_cast<int64_t>(call.return_u64(slot))));
            slot += 1u;
            break;
        case NativeSlotType::u64: {
            std::array<char, 18> hex{};
            format_hex_u64(call.return_u64(slot), hex);
            lua_pushlstring(vm, hex.data(), hex.size());
            slot += 1u;
            break;
        }
        case NativeSlotType::handle: {
            const vise::NativeHandle handle = call.return_handle(slot);
            char bytes[16]{};
            std::memcpy(bytes, &handle.lo, sizeof(handle.lo));
            std::memcpy(bytes + sizeof(handle.lo), &handle.hi, sizeof(handle.hi));
            lua_pushlstring(vm, bytes, sizeof(bytes));
            slot += 2u;
            break;
        }
        case NativeSlotType::vec3: {
            const vise::Vec3 v = call.return_vec3(slot);
            lua_pushnumber(vm, static_cast<double>(v.x));
            lua_pushnumber(vm, static_cast<double>(v.y));
            lua_pushnumber(vm, static_cast<double>(v.z));
            slot += 2u;
            break;
        }
        case NativeSlotType::buffer:
        case NativeSlotType::script_struct:
            // parse_signature() rejects buf returns.
            slot += 1u;
            break;
        case NativeSlotType::string: {
            // The cell is whatever the native left there; read it without trusting it.
            std::array<char, vise::luau::max_native_string_bytes> text;
            const vise::luau::CStringRead read =
                vise::luau::read_c_string(call.return_u64(slot), text.data(), text.size());
            if (read.ok)
                lua_pushlstring(vm, text.data(), read.length);
            else
                lua_pushnil(vm);
            slot += 1u;
            break;
        }
        }
    }
    return static_cast<int>(sig.ret_lua_count);
}

// Only expose typed argument spans during the synchronous host call.
struct TestCall {
    uint64_t hash;
    const ParsedSignature& signature;
    const vise_native_ctx_v1& ctx;
    const BufferCopies& copies;
};
thread_local const TestCall* current_test_call = nullptr;

int Script::native_call(lua_State* vm)
{
    auto& self = script(vm);

    std::size_t target_len = 0;
    const char* target_str = luaL_checklstring(vm, 1, &target_len);
    const std::string_view target(target_str, target_len);
    if (target.empty())
        luaL_argerror(vm, 1, "native target must not be empty");

    std::size_t sig_len = 0;
    const char* sig_str = luaL_checklstring(vm, 2, &sig_len);

    ParsedSignature sig{};
    const char* parse_err = nullptr;
    if (!parse_signature(std::string_view(sig_str, sig_len), sig, parse_err))
        luaL_argerror(vm, 2, parse_err);

    vise::NativeCall call{};
    BufferCopies copies{};
    pack_native_args(vm, sig, 3, call, copies);

    uint64_t hash = 0;
    if (target.size() >= 2u && target[0] == '0' && (target[1] == 'x' || target[1] == 'X')) {
        if (!parse_hex_u64(target, hash) || hash == 0u)
            luaL_argerror(vm, 1, "invalid 64-bit hex native hash");
    } else {
        const vise_status_t resolve_status = self.host_.resolve_native_name(target, &hash);
        if (resolve_status != VISE_OK) {
            luaL_errorL(vm, "vise.native.call resolve failed for '%.*s': %s",
                        static_cast<int>(std::min(target.size(), max_native_name_in_error)),
                        target.data(), vise_status_name(resolve_status));
        }
    }

    if (self.loading_ || (!self.current_ && !self.in_tick_event_))
        luaL_errorL(vm, "vise.native.call failed: %s", vise_status_name(VISE_ERR_UNAVAILABLE));

    // The host receives a pointer and a size, so validate the size against the
    // real Luau buffer before calling the getter by name or by hash.
    if (hash == vise::core::text_label_get_native_hash) {
        if (sig.arg_type_count != vise::core::text_label_get_native_args ||
            sig.args[0] != NativeSlotType::u32 || sig.args[1] != NativeSlotType::buffer ||
            sig.args[2] != NativeSlotType::i32) {
            luaL_argerror(vm, 2, "VISE::_GET_TEXT_LABEL requires u32,buf,i32 arguments");
        }
        std::size_t capacity = 0u;
        (void)luaL_checkbuffer(vm, 4, &capacity);
        const auto size = static_cast<int32_t>(static_cast<uint32_t>(call.ctx.args[2]));
        if (size < 1 || static_cast<std::size_t>(size) > capacity)
            luaL_argerror(vm, 5, "text label size must be within the output buffer length");
    }

    const TestCall active{hash, sig, call.ctx, copies};
    const auto* previous = current_test_call;
    current_test_call = &active;
    const vise_status_t status = self.host_.invoke_native(hash, call);
    current_test_call = previous;
    copies.copy_back();
    if (status != VISE_OK)
        luaL_errorL(vm, "vise.native.call failed: %s", vise_status_name(status));

    return push_native_returns(vm, sig, call);
}

namespace {

int story_error(lua_State* vm, const char* message)
{
    lua_pushnil(vm);
    lua_pushstring(vm, message);
    return 2;
}

} // namespace

int Script::story_run_flow(lua_State* vm)
{
    auto& self = script(vm);
    if (self.loading_ || (!self.current_ && !self.in_tick_event_))
        return story_error(vm, "run_flow requires a script tick");

    const vise::story::Mission* mission = nullptr;
    if (lua_type(vm, 1) == LUA_TNUMBER) {
        const double node = lua_tonumber(vm, 1);
        if (!std::isfinite(node) || node <= 0.0 || node > 4294967295.0 || std::trunc(node) != node)
            return story_error(vm, "expected a uint32 flow node");
        mission = vise::story::find(static_cast<uint32_t>(node));
    } else if (lua_type(vm, 1) == LUA_TSTRING) {
        std::size_t size = 0;
        const char* name = lua_tolstring(vm, 1, &size);
        bool ambiguous = false;
        mission = vise::story::find(std::string_view(name, size), ambiguous);
        if (ambiguous)
            return story_error(vm, "ambiguous mission name; use the flow node hash");
    }
    if (!mission)
        return story_error(vm, "unknown story flow node");

    vise::NativeCall call{};
    call.push_u32(mission->node);
    const auto status = self.host_.invoke_native(vise::story::flow_run_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushboolean(vm, call.return_bool());
    if (!call.return_bool()) {
        lua_pushliteral(vm, "active mission, flow request or teardown cooldown");
        return 2;
    }
    return 1;
}

int Script::story_is_mission_active(lua_State* vm)
{
    vise::NativeCall call{};
    const auto status = script(vm).host_.invoke_native(vise::story::mission_active_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushboolean(vm, call.return_bool());
    return 1;
}

int Script::story_flow_status(lua_State* vm)
{
    vise::NativeCall call{};
    const auto status = script(vm).host_.invoke_native(vise::story::flow_status_hash, call);
    if (status != VISE_OK) {
        lua_pushnil(vm);
        lua_pushnil(vm);
        lua_pushstring(vm, vise_status_name(status));
        return 3;
    }
    lua_pushstring(vm, vise::story::status_name(static_cast<vise::story::FlowStatus>(call.return_i32(1))));
    lua_pushnumber(vm, static_cast<double>(call.return_u64()));
    return 2;
}

int Script::story_list_missions(lua_State* vm)
{
    lua_createtable(vm, static_cast<int>(vise::story::missions.size()), 0);
    int index = 1;
    for (const auto& mission : vise::story::missions) {
        lua_createtable(vm, 0, 6);
        lua_pushnumber(vm, mission.node);
        lua_setfield(vm, -2, "node");
        if (mission.title[0] != '\0') {
            lua_pushstring(vm, mission.title);
            lua_setfield(vm, -2, "title");
        }
        if (mission.id[0] != '\0') {
            lua_pushstring(vm, mission.id);
            lua_setfield(vm, -2, "id");
        }
        lua_pushstring(vm, vise::story::category_name(mission.category));
        lua_setfield(vm, -2, "category");
        lua_pushinteger(vm, mission.chapter);
        lua_setfield(vm, -2, "chapter");
        lua_pushboolean(vm, mission.self_start);
        lua_setfield(vm, -2, "self_start");
        lua_rawseti(vm, -2, index++);
    }
    return 1;
}

bool read_u32_arg(lua_State* vm, int index, uint32_t& out, bool allow_zero)
{
    const double raw = luaL_checknumber(vm, index);
    const double min_value = allow_zero ? 0.0 : 1.0;
    if (!std::isfinite(raw) || raw < min_value || raw > 4294967295.0 || std::floor(raw) != raw)
        return false;
    out = static_cast<uint32_t>(raw);
    return true;
}

// A missing ped is one zero cell (the local inventory). A 16-byte string is a
// handle and takes two cells, matching vise.native.call's `h` packing.
bool push_wardrobe_ped(lua_State* vm, int index, vise::NativeCall& call)
{
    if (lua_isnoneornil(vm, index))
        return call.push_u32(0u);
    const int type = lua_type(vm, index);
    if (type == LUA_TSTRING) {
        std::size_t len = 0;
        const char* bytes = lua_tolstring(vm, index, &len);
        if (!bytes)
            return false;
        if (len == 16u) {
            uint64_t lo = 0;
            uint64_t hi = 0;
            std::memcpy(&lo, bytes, sizeof(lo));
            std::memcpy(&hi, bytes + sizeof(lo), sizeof(hi));
            return call.push_u64(lo) && call.push_u64(hi);
        }
        uint64_t parsed = 0;
        if (!parse_u64_string(std::string_view(bytes, len), parsed) || parsed > 4294967295ull)
            return false;
        return call.push_u32(static_cast<uint32_t>(parsed));
    }
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (!std::isfinite(value) || value < 0.0 || value > 4294967295.0 ||
            std::floor(value) != value)
            return false;
        return call.push_u32(static_cast<uint32_t>(value));
    }
    return false;
}

int Script::story_flow_is_running(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "flow_is_running requires a script tick");
    vise::NativeCall call{};
    const auto status = self.host_.invoke_native(vise::story::flow_is_running_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushboolean(vm, call.return_bool());
    return 1;
}

int Script::story_flow_active_count(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "flow_active_count requires a script tick");
    vise::NativeCall call{};
    const auto status = self.host_.invoke_native(vise::story::flow_active_count_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushnumber(vm, static_cast<double>(call.return_u32()));
    return 1;
}

int Script::story_flow_active_node(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "flow_active_node requires a script tick");
    uint32_t index = 0;
    if (!read_u32_arg(vm, 1, index, true))
        return story_error(vm, "expected a uint32 node index");
    vise::NativeCall call{};
    if (!call.push_u32(index))
        return story_error(vm, "out_of_memory");
    const auto status = self.host_.invoke_native(vise::story::flow_active_node_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushnumber(vm, static_cast<double>(call.return_u32()));
    return 1;
}

int Script::story_flow_refresh(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "flow_refresh requires a script tick");
    vise::NativeCall call{};
    const auto status = self.host_.invoke_native(vise::story::flow_refresh_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushboolean(vm, call.return_bool());
    return 1;
}

int Script::story_flow_pass_node(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "flow_pass_node requires a script tick");
    uint32_t node = 0;
    if (!read_u32_arg(vm, 1, node, false))
        return story_error(vm, "expected a uint32 flow node");
    int32_t code = vise::story::kDefaultPassCode;
    if (!lua_isnoneornil(vm, 2)) {
        const double raw = luaL_checknumber(vm, 2);
        if (!std::isfinite(raw) || raw < 0.0 ||
            raw > static_cast<double>(vise::story::kMaxPassCode) || std::floor(raw) != raw)
            return story_error(vm, "result_code must be an integer 0..4");
        code = static_cast<int32_t>(raw);
    }
    vise::NativeCall call{};
    if (!call.push_u32(node) || !call.push_i32(code))
        return story_error(vm, "out_of_memory");
    const auto status = self.host_.invoke_native(vise::story::flow_pass_node_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushboolean(vm, call.return_bool());
    return 1;
}

namespace {

bool read_script_hash(lua_State* vm, int index, uint32_t& out)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TNUMBER) {
        const double raw = lua_tonumber(vm, index);
        if (!std::isfinite(raw) || raw < 1.0 || raw > 4294967295.0 || std::floor(raw) != raw)
            return false;
        out = static_cast<uint32_t>(raw);
        return true;
    }
    if (type != LUA_TSTRING)
        return false;
    std::size_t length = 0;
    const char* text = lua_tolstring(vm, index, &length);
    if (!text || length == 0)
        return false;
    const std::string_view view(text, length);
    if (view.size() > 2 && view[0] == '0' && (view[1] == 'x' || view[1] == 'X')) {
        uint64_t parsed = 0;
        if (!parse_u64_string(view, parsed) || parsed == 0 || parsed > 4294967295ull)
            return false;
        out = static_cast<uint32_t>(parsed);
        return true;
    }
    out = compute_joaat(view);
    return out != 0u;
}

bool read_type_hash(lua_State* vm, int index, uint64_t& out)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TNUMBER) {
        const double raw = lua_tonumber(vm, index);
        if (!std::isfinite(raw) || raw < 0.0 || raw > 9007199254740991.0 || std::floor(raw) != raw)
            return false;
        out = static_cast<uint64_t>(raw);
        return true;
    }
    if (type != LUA_TSTRING)
        return false;
    std::size_t length = 0;
    const char* text = lua_tolstring(vm, index, &length);
    if (!text || length == 0)
        return false;
    return parse_u64_string(std::string_view(text, length), out);
}

void push_type_hash(lua_State* vm, uint64_t hash)
{
    char hex[19]{};
    std::snprintf(hex, sizeof(hex), "0x%016llX", static_cast<unsigned long long>(hash));
    lua_pushstring(vm, hex);
}

void push_story_type(lua_State* vm, const vise_story_type_v1& type, bool found)
{
    lua_createtable(vm, 0, 9);
    lua_pushboolean(vm, found);
    lua_setfield(vm, -2, "found");
    lua_pushnumber(vm, type.program_hash);
    lua_setfield(vm, -2, "program_hash");
    push_type_hash(vm, type.type_hash);
    lua_setfield(vm, -2, "type_hash");
    lua_pushnumber(vm, type.local_index);
    lua_setfield(vm, -2, "local_index");
    lua_pushnumber(vm, type.kind);
    lua_setfield(vm, -2, "kind");
    lua_pushnumber(vm, type.flags);
    lua_setfield(vm, -2, "flags");
    lua_pushstring(vm, (type.flags & 0x1Cu) != 0u ? "value" : "reference");
    lua_setfield(vm, -2, "arg_kind");
    lua_pushnumber(vm, type.payload_size);
    lua_setfield(vm, -2, "payload_size");
    lua_pushboolean(vm, type.has_ctor != 0);
    lua_setfield(vm, -2, "has_ctor");
}

bool read_payload(lua_State* vm, int index, std::vector<uint8_t>& out)
{
    out.clear();
    if (lua_isnoneornil(vm, index))
        return true;
    if (lua_type(vm, index) == LUA_TSTRING) {
        std::size_t length = 0;
        const char* bytes = lua_tolstring(vm, index, &length);
        if (!bytes || length > UINT16_MAX)
            return false;
        out.assign(reinterpret_cast<const uint8_t*>(bytes),
                   reinterpret_cast<const uint8_t*>(bytes) + length);
        return true;
    }
    if (lua_type(vm, index) != LUA_TTABLE)
        return false;
    const int count = lua_objlen(vm, index);
    if (count < 0 || static_cast<unsigned>(count) > UINT16_MAX)
        return false;
    out.resize(static_cast<std::size_t>(count));
    for (int i = 1; i <= count; ++i) {
        lua_rawgeti(vm, index, i);
        const double value = lua_type(vm, -1) == LUA_TNUMBER ? lua_tonumber(vm, -1) : -1.0;
        lua_pop(vm, 1);
        if (!std::isfinite(value) || value < 0.0 || value > 255.0 || std::floor(value) != value)
            return false;
        out[static_cast<std::size_t>(i - 1)] = static_cast<uint8_t>(value);
    }
    return true;
}

bool read_opt_u32_field(lua_State* vm, int table, const char* field, uint32_t& out, bool present_flag,
                        uint8_t& flag)
{
    lua_getfield(vm, table, field);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return true;
    }
    const double raw = lua_type(vm, -1) == LUA_TNUMBER ? lua_tonumber(vm, -1) : -1.0;
    lua_pop(vm, 1);
    if (!std::isfinite(raw) || raw < 0.0 || raw > 4294967295.0 || std::floor(raw) != raw)
        return false;
    out = static_cast<uint32_t>(raw);
    if (present_flag)
        flag = 1;
    return true;
}

bool read_launch_options(lua_State* vm, int index, vise_story_launch_v1& options)
{
    if (lua_isnoneornil(vm, index))
        return true;
    if (lua_type(vm, index) != LUA_TTABLE)
        return false;
    if (!read_opt_u32_field(vm, index, "entry_hash", options.entry_hash, true, options.use_entry))
        return false;
    if (!read_opt_u32_field(vm, index, "stage_hash", options.stage_hash, false, options.use_entry))
        return false;
    if (!read_opt_u32_field(vm, index, "type_index", options.type_index, true, options.use_index))
        return false;
    lua_getfield(vm, index, "type_hash");
    if (!lua_isnil(vm, -1)) {
        if (!read_type_hash(vm, lua_gettop(vm), options.type_hash)) {
            lua_pop(vm, 1);
            return false;
        }
    }
    lua_pop(vm, 1);
    lua_getfield(vm, index, "skip_guid");
    if (!lua_isnil(vm, -1))
        options.skip_guid = lua_toboolean(vm, -1) ? 1 : 0;
    lua_pop(vm, 1);
    lua_getfield(vm, index, "skip_unpause");
    if (!lua_isnil(vm, -1))
        options.skip_unpause = lua_toboolean(vm, -1) ? 1 : 0;
    lua_pop(vm, 1);
    return true;
}

} // namespace

int Script::subtitle_show(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "show requires a script tick");
    std::size_t length = 0;
    const char* text = luaL_checklstring(vm, 1, &length);
    if (!text || length == 0 || length > vise::core::subtitle_max_text ||
        std::memchr(text, '\0', length) != nullptr)
        return story_error(vm, "subtitle text must be 1..512 bytes without a NUL");
    int32_t duration = 0;
    if (!lua_isnoneornil(vm, 2)) {
        const double raw = luaL_checknumber(vm, 2);
        if (!std::isfinite(raw) || raw < -2147483648.0 || raw > 2147483647.0 ||
            std::floor(raw) != raw)
            return story_error(vm, "duration_ms must be an integer");
        duration = static_cast<int32_t>(raw);
    }
    vise::NativeCall call{};
    const auto address = static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(text));
    if (!call.push_u64(address) || !call.push_i32(duration))
        return story_error(vm, "out_of_memory");
    const auto status = self.host_.invoke_native(vise::core::subtitle_show_native_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    const uint32_t handle = call.return_u32();
    if (handle != 0u) {
        try {
            self.owned_subtitles_.push_back(handle);
        } catch (...) {
            vise::NativeCall clear{};
            if (clear.push_u32(handle))
                (void)self.host_.invoke_native(vise::core::subtitle_clear_native_hash, clear);
            return story_error(vm, "out_of_memory");
        }
    }
    lua_pushnumber(vm, static_cast<double>(handle));
    return 1;
}

int Script::subtitle_clear(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "clear requires a script tick");
    uint32_t handle = 0;
    const bool omitted = lua_isnoneornil(vm, 1);
    if (!omitted && !read_u32_arg(vm, 1, handle, true))
        return story_error(vm, "handle must be a u32");
    if (omitted || handle == 0u) {
        // Native handle 0 clears the last subtitle anyone showed. This wrapper
        // clears only the latest handle this script still owns.
        if (self.owned_subtitles_.empty()) {
            lua_pushboolean(vm, 0);
            return 1;
        }
        handle = self.owned_subtitles_.back();
    }
    vise::NativeCall call{};
    if (!call.push_u32(handle))
        return story_error(vm, "out_of_memory");
    const auto status = self.host_.invoke_native(vise::core::subtitle_clear_native_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    // False means the subtitle is still up (unknown handle, or RemoveSubtitle
    // refused it). Keep the handle so a later clear or unload can retry.
    if (call.return_bool()) {
        auto& owned = self.owned_subtitles_;
        const auto it = std::find(owned.begin(), owned.end(), handle);
        if (it != owned.end())
            owned.erase(it);
    }
    lua_pushboolean(vm, call.return_bool());
    return 1;
}

int Script::wardrobe_count(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "count requires a script tick");
    vise::NativeCall call{};
    if (!push_wardrobe_ped(vm, 1, call))
        return story_error(vm, "ped must be a u32, a hex string, or a 16-byte handle");
    const auto status =
        self.host_.invoke_native(vise::core::wardrobe_item_count_native_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushnumber(vm, static_cast<double>(call.return_u32()));
    return 1;
}

int Script::wardrobe_get(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "get requires a script tick");
    if (lua_gettop(vm) < 1)
        return story_error(vm, "expected an item index");
    const bool with_ped = lua_gettop(vm) >= 2;
    vise::NativeCall call{};
    if (with_ped) {
        if (!push_wardrobe_ped(vm, 1, call))
            return story_error(vm, "ped must be a u32, a hex string, or a 16-byte handle");
    } else if (!call.push_u32(0u)) {
        return story_error(vm, "out_of_memory");
    }
    uint32_t index = 0;
    if (!read_u32_arg(vm, with_ped ? 2 : 1, index, true))
        return story_error(vm, "expected a uint32 item index");
    if (!call.push_u32(index))
        return story_error(vm, "out_of_memory");
    const auto status = self.host_.invoke_native(vise::core::wardrobe_get_item_native_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushnumber(vm, static_cast<double>(call.return_u32()));
    return 1;
}

int Script::wardrobe_has(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "has requires a script tick");
    uint32_t item = 0;
    if (!read_u32_arg(vm, 1, item, true))
        return story_error(vm, "expected a uint32 item hash");
    vise::NativeCall call{};
    if (!push_wardrobe_ped(vm, 2, call) || !call.push_u32(item))
        return story_error(vm, "ped must be a u32, a hex string, or a 16-byte handle");
    const auto status = self.host_.invoke_native(vise::core::wardrobe_has_item_native_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushboolean(vm, call.return_bool());
    return 1;
}

int Script::wardrobe_add(lua_State* vm)
{
    auto& self = script(vm);
    if (self.outside_tick())
        return story_error(vm, "add requires a script tick");
    uint32_t item = 0;
    if (!read_u32_arg(vm, 1, item, true))
        return story_error(vm, "expected a uint32 item hash");
    uint32_t slot = 0;
    if (!lua_isnoneornil(vm, 2) && !read_u32_arg(vm, 2, slot, true))
        return story_error(vm, "expected a uint32 slot hash");
    vise::NativeCall call{};
    if (!push_wardrobe_ped(vm, 3, call) || !call.push_u32(item) || !call.push_u32(slot))
        return story_error(vm, "ped must be a u32, a hex string, or a 16-byte handle");
    const auto status = self.host_.invoke_native(vise::core::wardrobe_add_item_native_hash, call);
    if (status != VISE_OK)
        return story_error(vm, vise_status_name(status));
    lua_pushboolean(vm, call.return_bool());
    return 1;
}

namespace {

[[nodiscard]] bool read_anim_hash_arg(lua_State* vm, int index, uint32_t& out)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TSTRING) {
        std::size_t length = 0;
        const char* text = lua_tolstring(vm, index, &length);
        const auto parsed = vise::luau::anim::parse_anim_hash_text(std::string_view(text, length));
        if (parsed.kind == vise::luau::anim::HashParseKind::empty)
            luaL_error(vm, "anim hash string is empty");
        if (parsed.kind != vise::luau::anim::HashParseKind::ok)
            luaL_error(vm, "invalid anim hash");
        out = parsed.value;
        return true;
    }
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (!std::isfinite(value) || value < 0.0 || value > 4294967295.0 ||
            std::floor(value) != value) {
            luaL_error(vm, "anim hash must be a uint32");
        }
        out = static_cast<uint32_t>(value);
        return true;
    }
    luaL_typeerror(vm, index, "string or number");
}

[[nodiscard]] bool read_entity_arg(lua_State* vm, int index, vise::NativeHandle& out)
{
    std::size_t length = 0;
    const char* bytes = luaL_checklstring(vm, index, &length);
    if (length != 16u)
        luaL_argerror(vm, index, "entity must be a 16-byte handle");
    std::memcpy(&out.lo, bytes, sizeof(out.lo));
    std::memcpy(&out.hi, bytes + sizeof(out.lo), sizeof(out.hi));
    return true;
}

[[nodiscard]] bool read_ped_handle(lua_State* vm, int index, vise::NativeHandle& out)
{
    std::size_t length = 0;
    const char* bytes = luaL_checklstring(vm, index, &length);
    if (length != 16u)
        luaL_argerror(vm, index, "ped must be a 16-byte handle");
    std::memcpy(&out.lo, bytes, sizeof(out.lo));
    std::memcpy(&out.hi, bytes + sizeof(out.lo), sizeof(out.hi));
    return true;
}

[[nodiscard]] bool read_graph_i32(lua_State* vm, int index, int32_t& out, bool required)
{
    if (!required && lua_isnoneornil(vm, index)) {
        out = 0;
        return true;
    }
    if (lua_type(vm, index) != LUA_TNUMBER)
        luaL_typeerror(vm, index, "number");
    const double value = lua_tonumber(vm, index);
    if (!std::isfinite(value) || value < -2147483648.0 || value > 2147483647.0 ||
        std::floor(value) != value) {
        luaL_error(vm, required ? "value must be an i32" : "duration must be an i32");
    }
    out = static_cast<int32_t>(value);
    return true;
}

[[nodiscard]] bool read_graph_bool(lua_State* vm, int index, bool& out, bool required)
{
    if (!required && lua_isnoneornil(vm, index)) {
        out = false;
        return true;
    }
    if (lua_type(vm, index) != LUA_TBOOLEAN)
        luaL_typeerror(vm, index, "boolean");
    out = lua_toboolean(vm, index) != 0;
    return true;
}

[[nodiscard]] bool read_graph_f32(lua_State* vm, int index, float& out)
{
    if (lua_type(vm, index) != LUA_TNUMBER)
        luaL_typeerror(vm, index, "number");
    const double value = lua_tonumber(vm, index);
    if (!std::isfinite(value) || value > static_cast<double>(std::numeric_limits<float>::max()) ||
        value < -static_cast<double>(std::numeric_limits<float>::max())) {
        luaL_error(vm, "value must be a finite float");
    }
    out = static_cast<float>(value);
    if (!std::isfinite(out))
        luaL_error(vm, "value must be a finite float");
    return true;
}

[[nodiscard]] bool read_exact_u64(lua_State* vm, int index, uint64_t& out)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (!std::isfinite(value) || value < 0.0 || value > 9007199254740992.0 ||
            std::floor(value) != value) {
            return false;
        }
        out = static_cast<uint64_t>(value);
        return true;
    }
    if (type == LUA_TSTRING) {
        std::size_t length = 0;
        const char* text = lua_tolstring(vm, index, &length);
        return parse_u64_string(std::string_view(text, length), out);
    }
    return false;
}

[[nodiscard]] bool read_opt_bool_field(lua_State* vm, int table, const char* key, bool& dest)
{
    lua_getfield(vm, table, key);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return true;
    }
    if (lua_type(vm, -1) != LUA_TBOOLEAN) {
        lua_pop(vm, 1);
        luaL_error(vm, "anim option '%s' must be a boolean", key);
    }
    dest = lua_toboolean(vm, -1) != 0;
    lua_pop(vm, 1);
    return true;
}

[[nodiscard]] bool read_opt_float_field(lua_State* vm, int table, const char* key, float& dest)
{
    lua_getfield(vm, table, key);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return true;
    }
    if (lua_type(vm, -1) != LUA_TNUMBER) {
        lua_pop(vm, 1);
        luaL_error(vm, "anim option '%s' must be a number", key);
    }
    dest = static_cast<float>(lua_tonumber(vm, -1));
    lua_pop(vm, 1);
    return true;
}

void read_vec3_field(lua_State* vm, int table, const char* key, float out[3])
{
    lua_getfield(vm, table, key);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return;
    }
    if (lua_type(vm, -1) != LUA_TTABLE)
        luaL_error(vm, "anim option '%s' must be a table", key);
    const char* names[3] = {"x", "y", "z"};
    for (int axis = 0; axis < 3; ++axis) {
        lua_getfield(vm, -1, names[axis]);
        if (lua_isnil(vm, -1)) {
            lua_pop(vm, 1);
            lua_rawgeti(vm, -1, axis + 1);
        }
        if (lua_type(vm, -1) != LUA_TNUMBER)
            luaL_error(vm, "anim option '%s' needs a number", key);
        const double value = lua_tonumber(vm, -1);
        if (!std::isfinite(value))
            luaL_error(vm, "anim option '%s' must be finite", key);
        out[axis] = static_cast<float>(value);
        lua_pop(vm, 1);
    }
    lua_pop(vm, 1);
}

void push_play_status(lua_State* vm, const char* status, uint32_t dict_hash, uint32_t clip_hash)
{
    lua_createtable(vm, 0, 3);
    lua_pushstring(vm, status);
    lua_setfield(vm, -2, "status");
    lua_pushnumber(vm, static_cast<double>(dict_hash));
    lua_setfield(vm, -2, "dict_hash");
    lua_pushnumber(vm, static_cast<double>(clip_hash));
    lua_setfield(vm, -2, "clip_hash");
}

} // namespace

int Script::anim_hash(lua_State* vm)
{
    uint32_t hash = 0u;
    (void)read_anim_hash_arg(vm, 1, hash);
    lua_pushnumber(vm, static_cast<double>(hash));
    return 1;
}

int Script::anim_dict_exists(lua_State* vm)
{
    uint32_t hash = 0u;
    (void)read_anim_hash_arg(vm, 1, hash);
    auto& self = script(vm);
    bool exists = false;
    if (!vise::luau::anim::native_dict_exists(self.host_, hash, exists)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, exists ? 1 : 0);
    return 1;
}

int Script::anim_request_dict(lua_State* vm)
{
    uint32_t hash = 0u;
    (void)read_anim_hash_arg(vm, 1, hash);
    auto& self = script(vm);
    if (!vise::luau::anim::native_request_dict(self.host_, hash)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, vise::luau::anim::track_owned_dict(self.anim_resources_, hash) ? 1 : 0);
    return 1;
}

int Script::anim_has_dict_loaded(lua_State* vm)
{
    uint32_t hash = 0u;
    (void)read_anim_hash_arg(vm, 1, hash);
    auto& self = script(vm);
    bool loaded = false;
    if (!vise::luau::anim::native_has_dict_loaded(self.host_, hash, loaded)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, loaded ? 1 : 0);
    return 1;
}

int Script::anim_release_dict(lua_State* vm)
{
    uint32_t hash = 0u;
    (void)read_anim_hash_arg(vm, 1, hash);
    auto& self = script(vm);
    (void)vise::luau::anim::untrack_owned_dict(self.anim_resources_, hash);
    lua_pushboolean(vm, vise::luau::anim::native_remove_dict(self.host_, hash) ? 1 : 0);
    return 1;
}

int Script::anim_play(lua_State* vm)
{
    vise::NativeHandle entity{};
    (void)read_entity_arg(vm, 1, entity);
    uint32_t dict_hash = 0u;
    uint32_t clip_hash = 0u;
    (void)read_anim_hash_arg(vm, 2, dict_hash);
    (void)read_anim_hash_arg(vm, 3, clip_hash);

    vise::luau::anim::AnimPlayOptions options{};
    bool auto_request = true;
    double timeout = vise::luau::anim::kDefaultPlayTimeoutSec;
    if (!lua_isnoneornil(vm, 4)) {
        if (lua_type(vm, 4) != LUA_TTABLE)
            luaL_typeerror(vm, 4, "table");
        (void)read_opt_float_field(vm, 4, "blend_in", options.blend_in);
        (void)read_opt_float_field(vm, 4, "blend_out", options.blend_out);
        (void)read_opt_float_field(vm, 4, "rate", options.rate);
        lua_getfield(vm, 4, "duration_ms");
        if (!lua_isnil(vm, -1)) {
            if (lua_type(vm, -1) != LUA_TNUMBER)
                luaL_error(vm, "anim option 'duration_ms' must be an integer");
            const double value = lua_tonumber(vm, -1);
            if (!std::isfinite(value) || value < -2147483648.0 || value > 2147483647.0 ||
                std::floor(value) != value) {
                luaL_error(vm, "anim option 'duration_ms' is out of range");
            }
            options.duration_ms = static_cast<int32_t>(value);
        }
        lua_pop(vm, 1);
        (void)read_opt_float_field(vm, 4, "start_phase", options.start_phase);
        (void)read_opt_float_field(vm, 4, "weight", options.weight);
        (void)read_opt_bool_field(vm, 4, "loop", options.loop);
        (void)read_opt_bool_field(vm, 4, "hold_last_frame", options.hold_last_frame);
        (void)read_opt_bool_field(vm, 4, "upper_body", options.upper_body);
        (void)read_opt_bool_field(vm, 4, "secondary", options.secondary);
        bool movable = false;
        (void)read_opt_bool_field(vm, 4, "movable", movable);
        if (movable)
            options.secondary = true;
        (void)read_opt_bool_field(vm, 4, "additive", options.additive);
        (void)read_opt_bool_field(vm, 4, "block_ik", options.block_ik);
        lua_getfield(vm, 4, "flags");
        if (!lua_isnil(vm, -1) && !read_exact_u64(vm, lua_gettop(vm), options.extra_flags))
            luaL_error(vm, "anim option 'flags' must be an integer");
        lua_pop(vm, 1);
        lua_getfield(vm, 4, "secondary_flags");
        if (!lua_isnil(vm, -1) && !read_exact_u64(vm, lua_gettop(vm), options.secondary_flags))
            luaL_error(vm, "anim option 'secondary_flags' must be an integer");
        lua_pop(vm, 1);
        lua_getfield(vm, 4, "ik_flags");
        if (!lua_isnil(vm, -1) && !read_exact_u64(vm, lua_gettop(vm), options.ik_flags))
            luaL_error(vm, "anim option 'ik_flags' must be an integer");
        lua_pop(vm, 1);
        lua_getfield(vm, 4, "filter");
        if (!lua_isnil(vm, -1))
            (void)read_anim_hash_arg(vm, lua_gettop(vm), options.filter_hash_lo);
        lua_pop(vm, 1);
        read_vec3_field(vm, 4, "pos", options.pos);
        read_vec3_field(vm, 4, "rot", options.rot);
        (void)read_opt_bool_field(vm, 4, "auto_request", auto_request);
        lua_getfield(vm, 4, "timeout");
        if (!lua_isnil(vm, -1)) {
            if (lua_type(vm, -1) != LUA_TNUMBER)
                luaL_error(vm, "anim option 'timeout' must be a number");
            timeout = lua_tonumber(vm, -1);
        }
        lua_pop(vm, 1);
    }
    if (!std::isfinite(timeout) || timeout <= 0.0)
        timeout = vise::luau::anim::kDefaultPlayTimeoutSec;
    if (timeout < 0.05)
        timeout = 0.05;
    if (timeout > 120.0)
        timeout = 120.0;

    auto& self = script(vm);
    if (!vise::luau::anim::natives_ready(self.host_)) {
        push_play_status(vm, "unavailable", dict_hash, clip_hash);
        return 1;
    }
    const vise::luau::anim::ScriptedAnimParams params =
        vise::luau::anim::build_scripted_anim_params(dict_hash, clip_hash, options);
    bool loaded = false;
    if (!vise::luau::anim::native_has_dict_loaded(self.host_, dict_hash, loaded)) {
        push_play_status(vm, "unavailable", dict_hash, clip_hash);
        return 1;
    }
    if (loaded) {
        if (!vise::luau::anim::native_play(self.host_, entity, params)) {
            push_play_status(vm, "unavailable", dict_hash, clip_hash);
            return 1;
        }
        push_play_status(vm, "playing", dict_hash, clip_hash);
        return 1;
    }
    if (auto_request) {
        if (vise::luau::anim::native_request_dict(self.host_, dict_hash))
            (void)vise::luau::anim::track_owned_dict(self.anim_resources_, dict_hash);
    }
    if (self.anim_resources_.pending.size() >= vise::luau::anim::kMaxPendingPlaysPerScript) {
        push_play_status(vm, "unavailable", dict_hash, clip_hash);
        return 1;
    }
    try {
        vise::luau::anim::PendingAnimPlay pending;
        pending.entity = entity;
        pending.dict_hash = dict_hash;
        pending.clip_hash = clip_hash;
        pending.params = params;
        pending.timeout_sec = timeout;
        self.anim_resources_.pending.push_back(pending);
    } catch (...) {
        push_play_status(vm, "unavailable", dict_hash, clip_hash);
        return 1;
    }
    push_play_status(vm, "queued", dict_hash, clip_hash);
    return 1;
}

int Script::anim_stop(lua_State* vm)
{
    vise::NativeHandle entity{};
    (void)read_entity_arg(vm, 1, entity);
    auto& self = script(vm);
    vise::luau::anim::cancel_pending_for_entity(self.anim_resources_, entity);
    const bool named = !lua_isnoneornil(vm, 2) || !lua_isnoneornil(vm, 3);
    if (named) {
        uint32_t dict_hash = 0u;
        uint32_t clip_hash = 0u;
        (void)read_anim_hash_arg(vm, 2, dict_hash);
        (void)read_anim_hash_arg(vm, 3, clip_hash);
        float blend_out = 4.0f;
        if (!lua_isnoneornil(vm, 4)) {
            if (lua_type(vm, 4) != LUA_TNUMBER)
                luaL_typeerror(vm, 4, "number");
            blend_out = static_cast<float>(lua_tonumber(vm, 4));
        }
        lua_pushboolean(vm, vise::luau::anim::native_stop_task(self.host_, entity, dict_hash, clip_hash,
                                                               blend_out)
                                ? 1
                                : 0);
        return 1;
    }
    const bool primary = vise::luau::anim::native_stop_playback(self.host_, entity, false);
    const bool secondary = vise::luau::anim::native_stop_playback(self.host_, entity, true);
    lua_pushboolean(vm, (primary && secondary) ? 1 : 0);
    return 1;
}

int Script::anim_is_playing(lua_State* vm)
{
    vise::NativeHandle entity{};
    (void)read_entity_arg(vm, 1, entity);
    uint32_t dict_hash = 0u;
    uint32_t clip_hash = 0u;
    (void)read_anim_hash_arg(vm, 2, dict_hash);
    (void)read_anim_hash_arg(vm, 3, clip_hash);
    int32_t task_flag = 3;
    if (!lua_isnoneornil(vm, 4)) {
        if (lua_type(vm, 4) != LUA_TNUMBER)
            luaL_typeerror(vm, 4, "number");
        const double value = lua_tonumber(vm, 4);
        if (!std::isfinite(value) || value < -2147483648.0 || value > 2147483647.0 ||
            std::floor(value) != value) {
            luaL_error(vm, "task_flag must be an i32");
        }
        task_flag = static_cast<int32_t>(value);
    }
    bool playing = false;
    if (!vise::luau::anim::native_is_playing(script(vm).host_, entity, dict_hash, clip_hash, task_flag,
                                             playing)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, playing ? 1 : 0);
    return 1;
}

namespace {

void push_graph_signal(lua_State* vm, const vise::luau::anim::AnimGraphSignal& sig)
{
    int records = 0;
    if (sig.has_hash)
        ++records;
    if (sig.has_kind)
        ++records;
    if (!sig.name.empty())
        ++records;
    lua_createtable(vm, 0, records > 0 ? records : 1);
    if (sig.has_hash) {
        lua_pushnumber(vm, static_cast<double>(sig.hash));
        lua_setfield(vm, -2, "hash");
    }
    if (sig.has_kind) {
        lua_pushlstring(vm, sig.kind.data(), sig.kind.size());
        lua_setfield(vm, -2, "kind");
    }
    if (!sig.name.empty()) {
        lua_pushlstring(vm, sig.name.data(), sig.name.size());
        lua_setfield(vm, -2, "name");
    }
}

void push_custom_anim_asset(lua_State* vm, const vise::luau::anim::CustomAnimAsset& asset, bool graph_meta)
{
    int records = 7;
    if (graph_meta) {
        records += asset.has_name_hash ? 1 : 0;
        records += asset.has_version ? 1 : 0;
        records += asset.has_state_count ? 1 : 0;
        records += asset.has_signal_count ? 1 : 0;
        records += asset.has_signals ? 1 : 0;
    }
    lua_createtable(vm, 0, records);
    lua_pushlstring(vm, asset.kind.data(), asset.kind.size());
    lua_setfield(vm, -2, "kind");
    lua_pushlstring(vm, asset.name.data(), asset.name.size());
    lua_setfield(vm, -2, "name");
    lua_pushnumber(vm, static_cast<double>(asset.hash32));
    lua_setfield(vm, -2, "hash32");
    lua_pushnumber(vm, static_cast<double>(asset.str_index));
    lua_setfield(vm, -2, "str_index");
    lua_pushboolean(vm, asset.addon ? 1 : 0);
    lua_setfield(vm, -2, "addon");
    lua_pushlstring(vm, asset.path.data(), asset.path.size());
    lua_setfield(vm, -2, "path");
    lua_createtable(vm, static_cast<int>(asset.clips.size()), 0);
    for (std::size_t c = 0; c < asset.clips.size(); ++c) {
        const auto& clip = asset.clips[c];
        lua_createtable(vm, 0, 3);
        lua_pushlstring(vm, clip.name.data(), clip.name.size());
        lua_setfield(vm, -2, "name");
        lua_pushnumber(vm, static_cast<double>(clip.hash32));
        lua_setfield(vm, -2, "hash32");
        lua_pushnumber(vm, clip.duration);
        lua_setfield(vm, -2, "duration");
        lua_rawseti(vm, -2, static_cast<int>(c + 1u));
    }
    lua_setfield(vm, -2, "clips");
    if (!graph_meta)
        return;
    if (asset.has_name_hash) {
        lua_pushnumber(vm, static_cast<double>(asset.name_hash));
        lua_setfield(vm, -2, "name_hash");
    }
    if (asset.has_version) {
        lua_pushnumber(vm, static_cast<double>(asset.version));
        lua_setfield(vm, -2, "version");
    }
    if (asset.has_state_count) {
        lua_pushnumber(vm, static_cast<double>(asset.state_count));
        lua_setfield(vm, -2, "state_count");
    }
    if (asset.has_signal_count) {
        lua_pushnumber(vm, static_cast<double>(asset.signal_count));
        lua_setfield(vm, -2, "signal_count");
    }
    if (asset.has_signals) {
        lua_createtable(vm, static_cast<int>(asset.signals.size()), 0);
        for (std::size_t s = 0; s < asset.signals.size(); ++s) {
            push_graph_signal(vm, asset.signals[s]);
            lua_rawseti(vm, -2, static_cast<int>(s + 1u));
        }
        lua_setfield(vm, -2, "signals");
    }
}

void push_custom_anim_list(lua_State* vm, const std::vector<vise::luau::anim::CustomAnimAsset>& assets,
                           bool graph_meta)
{
    lua_createtable(vm, static_cast<int>(assets.size()), 0);
    for (std::size_t i = 0; i < assets.size(); ++i) {
        push_custom_anim_asset(vm, assets[i], graph_meta);
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
}

// Trimmed name or 0x hash. Empty and malformed hex raise. A hex literal does not also match by name.
void read_graph_lookup_text(lua_State* vm, int index, uint32_t& hash, std::string& name, bool& match_name)
{
    std::size_t length = 0;
    const char* text = lua_tolstring(vm, index, &length);
    const std::string_view raw(text != nullptr ? text : "", text != nullptr ? length : 0u);
    std::size_t begin = 0u;
    std::size_t end = raw.size();
    while (begin < end && (raw[begin] == ' ' || raw[begin] == '\t'))
        ++begin;
    while (end > begin && (raw[end - 1u] == ' ' || raw[end - 1u] == '\t'))
        --end;
    const std::string_view trimmed = raw.substr(begin, end - begin);
    if (trimmed.empty())
        luaL_error(vm, "anim hash string is empty");
    const auto parsed = vise::luau::anim::parse_anim_hash_text(trimmed);
    if (parsed.kind != vise::luau::anim::HashParseKind::ok)
        luaL_error(vm, "invalid anim hash");
    hash = parsed.value;
    const bool hex = trimmed.size() >= 2u && trimmed[0] == '0' && (trimmed[1] == 'x' || trimmed[1] == 'X');
    if (!hex)
        name.assign(trimmed.data(), trimmed.size());
    match_name = !hex;
}

[[nodiscard]] bool read_graph_key_and_ped(lua_State* vm, vise::NativeHandle& ped, uint32_t& key)
{
    (void)read_ped_handle(vm, 1, ped);
    (void)read_anim_hash_arg(vm, 2, key);
    return true;
}

} // namespace

int Script::anim_list_custom(lua_State* vm)
{
    std::vector<vise::luau::anim::CustomAnimAsset> assets;
    try {
        assets = vise::luau::anim::list_custom_assets();
    } catch (...) {
        lua_createtable(vm, 0, 0);
        return 1;
    }
    push_custom_anim_list(vm, assets, false);
    return 1;
}

int Script::anim_graph_list(lua_State* vm)
{
    std::vector<vise::luau::anim::CustomAnimAsset> assets;
    try {
        assets = vise::luau::anim::list_network_defs();
    } catch (...) {
        lua_createtable(vm, 0, 0);
        return 1;
    }
    push_custom_anim_list(vm, assets, true);
    return 1;
}

int Script::anim_graph_info(lua_State* vm)
{
    if (lua_type(vm, 1) != LUA_TSTRING)
        luaL_typeerror(vm, 1, "string");
    uint32_t hash = 0u;
    std::string name;
    bool match_name = false;
    read_graph_lookup_text(vm, 1, hash, name, match_name);
    vise::luau::anim::CustomAnimAsset asset;
    bool found = false;
    try {
        found = vise::luau::anim::find_network_def(hash, name, match_name, asset);
    } catch (...) {
        found = false;
    }
    if (!found) {
        lua_pushnil(vm);
        return 1;
    }
    push_custom_anim_asset(vm, asset, true);
    return 1;
}

int Script::anim_graph_has(lua_State* vm)
{
    uint32_t hash = 0u;
    std::string name;
    bool match_name = false;
    if (lua_type(vm, 1) == LUA_TSTRING)
        read_graph_lookup_text(vm, 1, hash, name, match_name);
    else
        (void)read_anim_hash_arg(vm, 1, hash);
    lua_pushboolean(vm, vise::luau::anim::has_network_def(hash, name, match_name) ? 1 : 0);
    return 1;
}

int Script::anim_graph_send_signal(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t signal = 0u;
    (void)read_ped_handle(vm, 1, ped);
    (void)read_anim_hash_arg(vm, 2, signal);
    lua_pushboolean(vm, vise::luau::anim::native_send_signal(script(vm).host_, ped, signal) ? 1 : 0);
    return 1;
}

int Script::anim_graph_trigger_event(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t event_hash = 0u;
    (void)read_ped_handle(vm, 1, ped);
    (void)read_anim_hash_arg(vm, 2, event_hash);
    lua_pushboolean(
        vm, vise::luau::anim::native_trigger_blackboard_event(script(vm).host_, ped, event_hash) ? 1 : 0);
    return 1;
}

int Script::anim_graph_set_bool(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    bool value = false;
    int32_t scope = 0;
    (void)read_graph_key_and_ped(vm, ped, key);
    (void)read_graph_bool(vm, 3, value, true);
    (void)read_graph_i32(vm, 4, scope, false);
    lua_pushboolean(
        vm, vise::luau::anim::native_set_blackboard_bool(script(vm).host_, ped, key, value, scope) ? 1 : 0);
    return 1;
}

int Script::anim_graph_set_float(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    float value = 0.0f;
    int32_t scope = 0;
    (void)read_graph_key_and_ped(vm, ped, key);
    (void)read_graph_f32(vm, 3, value);
    (void)read_graph_i32(vm, 4, scope, false);
    lua_pushboolean(
        vm, vise::luau::anim::native_set_blackboard_float(script(vm).host_, ped, key, value, scope) ? 1 : 0);
    return 1;
}

int Script::anim_graph_set_int(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    int32_t value = 0;
    int32_t scope = 0;
    (void)read_graph_key_and_ped(vm, ped, key);
    (void)read_graph_i32(vm, 3, value, true);
    (void)read_graph_i32(vm, 4, scope, false);
    lua_pushboolean(
        vm, vise::luau::anim::native_set_blackboard_int(script(vm).host_, ped, key, value, scope) ? 1 : 0);
    return 1;
}

int Script::anim_graph_set_hash(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    uint32_t value = 0u;
    int32_t scope = 0;
    (void)read_graph_key_and_ped(vm, ped, key);
    (void)read_anim_hash_arg(vm, 3, value);
    (void)read_graph_i32(vm, 4, scope, false);
    lua_pushboolean(
        vm, vise::luau::anim::native_set_blackboard_hash(script(vm).host_, ped, key, value, scope) ? 1 : 0);
    return 1;
}

int Script::anim_graph_get_bool(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    bool value = false;
    (void)read_graph_key_and_ped(vm, ped, key);
    if (!vise::luau::anim::native_get_blackboard_bool(script(vm).host_, ped, key, value)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, value ? 1 : 0);
    return 1;
}

int Script::anim_graph_get_float(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    float value = 0.0f;
    (void)read_graph_key_and_ped(vm, ped, key);
    if (!vise::luau::anim::native_get_blackboard_float(script(vm).host_, ped, key, value)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushnumber(vm, static_cast<double>(value));
    return 1;
}

int Script::anim_graph_get_int(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    int32_t value = 0;
    (void)read_graph_key_and_ped(vm, ped, key);
    if (!vise::luau::anim::native_get_blackboard_int(script(vm).host_, ped, key, value)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushnumber(vm, static_cast<double>(value));
    return 1;
}

int Script::anim_graph_get_hash(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t key = 0u;
    uint32_t value = 0u;
    (void)read_graph_key_and_ped(vm, ped, key);
    if (!vise::luau::anim::native_get_blackboard_hash(script(vm).host_, ped, key, value)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushnumber(vm, static_cast<double>(value));
    return 1;
}

int Script::anim_graph_request_transition(lua_State* vm)
{
    vise::NativeHandle ped{};
    uint32_t state = 0u;
    bool p3 = false;
    bool accepted = false;
    (void)read_ped_handle(vm, 1, ped);
    (void)read_anim_hash_arg(vm, 2, state);
    (void)read_graph_bool(vm, 3, p3, false);
    if (!vise::luau::anim::native_request_transition(script(vm).host_, ped, state, p3, accepted)) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, accepted ? 1 : 0);
    return 1;
}

namespace {

int push_pose_unavailable(lua_State* vm)
{
    lua_pushboolean(vm, 0);
    lua_pushliteral(vm, "anim pose service unavailable");
    return 2;
}

struct PosePedArg {
    uint64_t lo = 0u;
    uint64_t hi = 0u;
    bool script_handle = false;
};

struct PoseBoneArg {
    bool is_name = false;
    uint32_t value = 0u;
};

constexpr const char* kPosePedError =
    "ped must be a non-zero integer, a 16-byte handle, {lo, hi}, or a hex string";

[[nodiscard]] bool hex_nibble(char ch, int& out) noexcept
{
    if (ch >= '0' && ch <= '9') {
        out = ch - '0';
        return true;
    }
    if (ch >= 'a' && ch <= 'f') {
        out = 10 + (ch - 'a');
        return true;
    }
    if (ch >= 'A' && ch <= 'F') {
        out = 10 + (ch - 'A');
        return true;
    }
    return false;
}

[[nodiscard]] bool parse_hex_qword16(std::string_view hex, uint64_t& out) noexcept
{
    if (hex.size() != 16u)
        return false;
    uint64_t value = 0u;
    for (const char ch : hex) {
        int digit = 0;
        if (!hex_nibble(ch, digit))
            return false;
        value = (value << 4u) | static_cast<uint64_t>(digit);
    }
    out = value;
    return true;
}

[[nodiscard]] bool read_pose_handle_half(lua_State* vm, int table, const char* key, int array_index,
                                         uint64_t& out, bool& present)
{
    lua_getfield(vm, table, key);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        lua_rawgeti(vm, table, array_index);
    }
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        present = false;
        out = 0u;
        return true;
    }
    present = true;
    const bool ok = read_exact_u64(vm, -1, out);
    lua_pop(vm, 1);
    return ok;
}

[[nodiscard]] bool read_pose_ped(lua_State* vm, int index, PosePedArg& out)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TNUMBER) {
        uint64_t value = 0u;
        if (!read_exact_u64(vm, index, value) || value == 0u)
            luaL_error(vm, kPosePedError);
        out.lo = value;
        out.hi = 0u;
        out.script_handle = false;
        return true;
    }
    if (type == LUA_TSTRING) {
        std::size_t length = 0u;
        const char* text = lua_tolstring(vm, index, &length);
        if (text == nullptr)
            luaL_error(vm, kPosePedError);
        if (length == 16u) {
            uint64_t lo = 0u;
            uint64_t hi = 0u;
            std::memcpy(&lo, text, sizeof(lo));
            std::memcpy(&hi, text + sizeof(lo), sizeof(hi));
            if (lo == 0u && hi == 0u)
                luaL_error(vm, kPosePedError);
            out.lo = lo;
            out.hi = hi;
            out.script_handle = true;
            return true;
        }
        const std::string_view view(text, length);
        std::string_view hex = view;
        if (length == 34u && view[0] == '0' && (view[1] == 'x' || view[1] == 'X'))
            hex = view.substr(2u);
        if (hex.size() == 32u) {
            uint64_t lo = 0u;
            uint64_t hi = 0u;
            if (!parse_hex_qword16(hex.substr(0u, 16u), lo) || !parse_hex_qword16(hex.substr(16u), hi) ||
                (lo == 0u && hi == 0u)) {
                luaL_error(vm, kPosePedError);
            }
            out.lo = lo;
            out.hi = hi;
            out.script_handle = true;
            return true;
        }
        uint64_t value = 0u;
        if (!parse_u64_string(view, value) || value == 0u)
            luaL_error(vm, kPosePedError);
        out.lo = value;
        out.hi = 0u;
        out.script_handle = false;
        return true;
    }
    if (type == LUA_TTABLE) {
        const int table = lua_absindex(vm, index);
        uint64_t lo = 0u;
        uint64_t hi = 0u;
        bool has_lo = false;
        bool has_hi = false;
        if (!read_pose_handle_half(vm, table, "lo", 1, lo, has_lo) ||
            !read_pose_handle_half(vm, table, "hi", 2, hi, has_hi)) {
            luaL_error(vm, kPosePedError);
        }
        if ((!has_lo && !has_hi) || (lo == 0u && hi == 0u))
            luaL_error(vm, kPosePedError);
        out.lo = lo;
        out.hi = hi;
        out.script_handle = true;
        return true;
    }
    luaL_error(vm, kPosePedError);
}

[[nodiscard]] bool read_pose_bone(lua_State* vm, int index, PoseBoneArg& out)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TSTRING) {
        std::size_t length = 0;
        const char* text = lua_tolstring(vm, index, &length);
        if (!text || length == 0u)
            luaL_error(vm, "bone name is empty");
        out.is_name = true;
        out.value = compute_joaat(std::string_view(text, length));
        return true;
    }
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (!std::isfinite(value) || value < 0.0 || value > 4294967295.0 || std::floor(value) != value)
            luaL_error(vm, "bone hash must be a uint32");
        out.is_name = false;
        out.value = static_cast<uint32_t>(value);
        return true;
    }
    luaL_typeerror(vm, index, "string or number");
}

[[nodiscard]] const vise::AnimPoseApiExt* pose_api_ext(const vise_anim_pose_api_v1* api) noexcept
{
    // set_overrides_batch is appended. A host built before that field still
    // exposes the handle callbacks when size reaches the new field.
    if (api == nullptr ||
        static_cast<std::size_t>(api->size) < offsetof(vise::AnimPoseApiExt, set_overrides_batch))
        return nullptr;
    const auto* ext = reinterpret_cast<const vise::AnimPoseApiExt*>(api);
    if (ext->set_override_handle == nullptr || ext->clear_ped_handle == nullptr ||
        ext->clear_bone_handle == nullptr) {
        return nullptr;
    }
    return ext;
}

[[nodiscard]] bool pose_batch_ready(const vise_anim_pose_api_v1* api, const vise::AnimPoseApiExt* ext) noexcept
{
    return ext != nullptr && api != nullptr &&
           static_cast<std::size_t>(api->size) >= sizeof(vise::AnimPoseApiExt) &&
           ext->set_overrides_batch != nullptr;
}

[[nodiscard]] int32_t native_bone_index(vise::Host& host, uint64_t lo, uint64_t hi, uint32_t name_hash)
{
    vise::NativeCall call;
    if (!call.push_handle(vise::NativeHandle{lo, hi}) || !call.push_i32(static_cast<int32_t>(name_hash)))
        return -1;
    constexpr uint64_t kGetEntityBoneIndexByName = 0x3893EDB145357016ull;
    const auto status = host.invoke_native(kGetEntityBoneIndexByName, call);
    if (status != VISE_OK)
        return -1;
    const int32_t index = call.return_i32();
    return index >= 0 ? index : -1;
}

[[nodiscard]] bool query_pose_bone_count(const vise_anim_pose_api_v1* api, const PosePedArg& ped,
                                         uint32_t& out_count)
{
    const vise::AnimPoseApiExt* ext = pose_api_ext(api);
    if (ext == nullptr || ext->bone_count == nullptr)
        return false;
    uint32_t count = 0u;
    if (ext->bone_count(api->ctx, ped.lo, ped.hi, &count) != VISE_OK)
        return false;
    out_count = count;
    return true;
}

[[nodiscard]] bool resolve_pose_bone_known(vise::Host& host, const vise_anim_pose_api_v1* api, const PosePedArg& ped,
                                           const PoseBoneArg& bone, bool have_count, uint32_t count,
                                           uint32_t& out_index, const char*& error)
{
    if (bone.is_name) {
        int32_t found = -1;
        if (ped.script_handle)
            found = native_bone_index(host, ped.lo, ped.hi, bone.value);
        if (found < 0) {
            const vise::AnimPoseApiExt* ext = pose_api_ext(api);
            if (ext != nullptr && ext->resolve_bone_name != nullptr) {
                uint32_t index = 0u;
                if (ext->resolve_bone_name(api->ctx, ped.lo, ped.hi, bone.value, &index) == VISE_OK)
                    found = static_cast<int32_t>(index);
            }
        }
        if (found < 0) {
            error = "bone_not_found";
            return false;
        }
        if (have_count && count > 0u && static_cast<uint32_t>(found) >= count) {
            error = "bone_not_found";
            return false;
        }
        out_index = static_cast<uint32_t>(found);
        return true;
    }
    if (have_count && count > 0u && bone.value >= count) {
        error = "bone_out_of_range";
        return false;
    }
    out_index = bone.value;
    return true;
}

[[nodiscard]] bool resolve_pose_bone(vise::Host& host, const vise_anim_pose_api_v1* api, const PosePedArg& ped,
                                     const PoseBoneArg& bone, uint32_t& out_index, const char*& error)
{
    uint32_t count = 0u;
    const bool have_count = query_pose_bone_count(api, ped, count);
    return resolve_pose_bone_known(host, api, ped, bone, have_count, count, out_index, error);
}

[[nodiscard]] bool read_finite_f32(double value, float& out)
{
    if (!std::isfinite(value) || value > static_cast<double>(std::numeric_limits<float>::max()) ||
        value < -static_cast<double>(std::numeric_limits<float>::max())) {
        return false;
    }
    out = static_cast<float>(value);
    return std::isfinite(out);
}

void read_pose_component(lua_State* vm, const char* key, int axis, float& out)
{
    lua_getfield(vm, -1, key);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        lua_rawgeti(vm, -1, axis);
    }
    if (lua_type(vm, -1) != LUA_TNUMBER)
        luaL_error(vm, "pose component must be a number");
    if (!read_finite_f32(lua_tonumber(vm, -1), out))
        luaL_error(vm, "pose component must be finite");
    lua_pop(vm, 1);
}

struct PoseOptionPresence {
    bool weight = false;
    bool additive = false;
    bool ttl = false;
};

void read_pose_ttl_field(lua_State* vm, int table, const char* key, int64_t& out, bool& present)
{
    lua_getfield(vm, table, key);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        present = false;
        return;
    }
    if (lua_type(vm, -1) != LUA_TNUMBER)
        luaL_error(vm, "pose option '%s' must be an integer", key);
    const double value = lua_tonumber(vm, -1);
    lua_pop(vm, 1);
    if (!std::isfinite(value) || value < 0.0 || value > static_cast<double>(kPoseMaxTtlMs) ||
        std::floor(value) != value) {
        luaL_error(vm, "pose option '%s' is out of range", key);
    }
    out = static_cast<int64_t>(value);
    present = true;
}

void read_pose_weight_additive_ttl(lua_State* vm, int table_index, vise_anim_pose_override_v1& override,
                                   PoseOptionPresence& presence, bool allow_ttl_ms)
{
    const int table = lua_absindex(vm, table_index);
    lua_getfield(vm, table, "weight");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER)
            luaL_error(vm, "pose option 'weight' must be a number");
        float weight = 0.0f;
        if (!read_finite_f32(lua_tonumber(vm, -1), weight) || weight < 0.0f || weight > 1.0f)
            luaL_error(vm, "pose option 'weight' must be from 0 to 1");
        override.weight = weight;
        presence.weight = true;
    }
    lua_pop(vm, 1);

    lua_getfield(vm, table, "additive");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TBOOLEAN)
            luaL_error(vm, "anim option 'additive' must be a boolean");
        const bool additive = lua_toboolean(vm, -1) != 0;
        if (additive)
            override.flags |= VISE_ANIM_POSE_ADDITIVE;
        else
            override.flags &= ~static_cast<uint32_t>(VISE_ANIM_POSE_ADDITIVE);
        presence.additive = true;
    }
    lua_pop(vm, 1);

    bool saw_ttl = false;
    int64_t ttl_value = override.ttl_ms;
    read_pose_ttl_field(vm, table, "ttl", ttl_value, saw_ttl);
    if (allow_ttl_ms) {
        bool saw_ttl_ms = false;
        int64_t ttl_ms_value = override.ttl_ms;
        read_pose_ttl_field(vm, table, "ttl_ms", ttl_ms_value, saw_ttl_ms);
        if (saw_ttl && saw_ttl_ms && ttl_value != ttl_ms_value)
            luaL_error(vm, "pose option 'ttl_ms' conflicts with 'ttl'");
        if (saw_ttl_ms) {
            ttl_value = ttl_ms_value;
            saw_ttl = true;
        }
    }
    if (saw_ttl) {
        override.ttl_ms = ttl_value;
        presence.ttl = true;
    }
}

void read_pose_channels(lua_State* vm, int table_index, vise_anim_pose_override_v1& override)
{
    const int table = lua_absindex(vm, table_index);
    lua_getfield(vm, table, "rot");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TTABLE)
            luaL_error(vm, "pose option 'rot' must be a table");
        read_pose_component(vm, "x", 1, override.rot_x);
        read_pose_component(vm, "y", 2, override.rot_y);
        read_pose_component(vm, "z", 3, override.rot_z);
        read_pose_component(vm, "w", 4, override.rot_w);
        override.flags |= VISE_ANIM_POSE_WRITE_ROTATION;
    }
    lua_pop(vm, 1);

    lua_getfield(vm, table, "pos");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TTABLE)
            luaL_error(vm, "pose option 'pos' must be a table");
        read_pose_component(vm, "x", 1, override.pos_x);
        read_pose_component(vm, "y", 2, override.pos_y);
        read_pose_component(vm, "z", 3, override.pos_z);
        override.flags |= VISE_ANIM_POSE_WRITE_TRANSLATION;
    }
    lua_pop(vm, 1);

    lua_getfield(vm, table, "scale");
    if (!lua_isnil(vm, -1)) {
        const int scale_type = lua_type(vm, -1);
        if (scale_type == LUA_TNUMBER) {
            float uniform = 0.0f;
            if (!read_finite_f32(lua_tonumber(vm, -1), uniform))
                luaL_error(vm, "pose option 'scale' must be finite");
            override.scale_x = uniform;
            override.scale_y = uniform;
            override.scale_z = uniform;
            override.flags |= VISE_ANIM_POSE_WRITE_SCALE;
        } else if (scale_type == LUA_TTABLE) {
            read_pose_component(vm, "x", 1, override.scale_x);
            read_pose_component(vm, "y", 2, override.scale_y);
            read_pose_component(vm, "z", 3, override.scale_z);
            override.flags |= VISE_ANIM_POSE_WRITE_SCALE;
        } else {
            luaL_error(vm, "pose option 'scale' must be a table or a number");
        }
    }
    lua_pop(vm, 1);
}

void read_pose_options(lua_State* vm, int table_index, vise_anim_pose_override_v1& override,
                       PoseOptionPresence& presence, bool allow_ttl_ms)
{
    read_pose_weight_additive_ttl(vm, table_index, override, presence, allow_ttl_ms);
    read_pose_channels(vm, table_index, override);
}

struct PoseBatchItem {
    PoseBoneArg bone{};
    vise_anim_pose_override_v1 ov{};
    PoseOptionPresence presence{};
};

enum class PoseBatchRead : std::uint8_t { ok = 0, empty = 1, too_large = 2 };

constexpr uint32_t kPoseWriteMask = VISE_ANIM_POSE_WRITE_ROTATION | VISE_ANIM_POSE_WRITE_TRANSLATION |
                                    VISE_ANIM_POSE_WRITE_SCALE;

void fill_batch_item(lua_State* vm, int key_index, int value_index, bool from_list,
                     const vise_anim_pose_override_v1& shared, PoseBatchItem& out)
{
    if (lua_type(vm, value_index) != LUA_TTABLE)
        luaL_error(vm, "pose batch entry must be a table");
    const int value = lua_absindex(vm, value_index);
    out.ov = shared;
    out.presence = {};
    lua_getfield(vm, value, "bone");
    const bool has_bone = !lua_isnil(vm, -1);
    if (from_list || has_bone) {
        if (!has_bone)
            luaL_error(vm, "pose batch entry needs a bone");
        (void)read_pose_bone(vm, -1, out.bone);
        lua_pop(vm, 1);
    } else {
        lua_pop(vm, 1);
        (void)read_pose_bone(vm, key_index, out.bone);
    }
    read_pose_options(vm, value, out.ov, out.presence, true);
    if ((out.ov.flags & kPoseWriteMask) == 0u)
        luaL_error(vm, "pose options need rot, pos, or scale");
}

[[nodiscard]] bool pose_batch_key_in_list(lua_State* vm, int key, int len)
{
    if (lua_type(vm, key) != LUA_TNUMBER)
        return false;
    const double k = lua_tonumber(vm, key);
    return std::isfinite(k) && std::floor(k) == k && k >= 1.0 && k <= static_cast<double>(len);
}

// A dense 1..n array whose elements each carry `bone` is the list form.
// `{ [1] = { rot = ... } }` is not: that key is bone 1.
[[nodiscard]] bool pose_batch_dense_list(lua_State* vm, int table, int& len)
{
    len = lua_objlen(vm, table);
    const int cap = static_cast<int>(vise::kPoseBatchMaxOverrides);
    if (len <= 0 || len > cap)
        return false;
    for (int i = 1; i <= len; ++i) {
        lua_rawgeti(vm, table, i);
        if (lua_type(vm, -1) != LUA_TTABLE) {
            lua_pop(vm, 1);
            return false;
        }
        lua_getfield(vm, -1, "bone");
        const bool has_bone = !lua_isnil(vm, -1);
        lua_pop(vm, 2);
        if (!has_bone)
            return false;
    }
    lua_pushnil(vm);
    while (lua_next(vm, table) != 0) {
        const bool in_list = pose_batch_key_in_list(vm, -2, len);
        lua_pop(vm, 1);
        if (!in_list) {
            lua_pop(vm, 1);
            return false;
        }
    }
    return true;
}

[[nodiscard]] PoseBatchRead collect_pose_batch(lua_State* vm, int table, const vise_anim_pose_override_v1& shared,
                                               std::vector<PoseBatchItem>& items)
{
    luaL_checkstack(vm, 8, "pose batch");
    int len = 0;
    if (pose_batch_dense_list(vm, table, len)) {
        items.reserve(static_cast<std::size_t>(len));
        for (int i = 1; i <= len; ++i) {
            lua_rawgeti(vm, table, i);
            PoseBatchItem item;
            fill_batch_item(vm, 0, -1, true, shared, item);
            lua_pop(vm, 1);
            items.push_back(std::move(item));
        }
    } else {
        lua_pushnil(vm);
        while (lua_next(vm, table) != 0) {
            if (items.size() >= static_cast<std::size_t>(vise::kPoseBatchMaxOverrides)) {
                lua_pop(vm, 2);
                return PoseBatchRead::too_large;
            }
            const int value = lua_absindex(vm, -1);
            const int key = lua_absindex(vm, -2);
            PoseBatchItem item;
            fill_batch_item(vm, key, value, false, shared, item);
            items.push_back(std::move(item));
            lua_pop(vm, 1);
        }
    }
    if (items.empty())
        return PoseBatchRead::empty;
    return PoseBatchRead::ok;
}

[[nodiscard]] bool pose_batch_options_agree(const std::vector<PoseBatchItem>& items, float& weight, bool& additive,
                                            int64_t& ttl_ms)
{
    bool saw_weight = false;
    bool saw_additive = false;
    bool saw_ttl = false;
    for (const PoseBatchItem& item : items) {
        if (item.presence.weight) {
            if (saw_weight && item.ov.weight != weight)
                return false;
            saw_weight = true;
            weight = item.ov.weight;
        }
        if (item.presence.additive) {
            const bool bit = (item.ov.flags & VISE_ANIM_POSE_ADDITIVE) != 0u;
            if (saw_additive && bit != additive)
                return false;
            saw_additive = true;
            additive = bit;
        }
        if (item.presence.ttl) {
            if (saw_ttl && item.ov.ttl_ms != ttl_ms)
                return false;
            saw_ttl = true;
            ttl_ms = item.ov.ttl_ms;
        }
    }
    return true;
}

} // namespace

int Script::anim_pose_is_available(lua_State* vm)
{
    const auto* api = pose_api(vm);
    lua_pushboolean(vm, (api != nullptr && api->is_hook_active(api->ctx) != 0) ? 1 : 0);
    return 1;
}

int Script::anim_pose_set(lua_State* vm)
{
    const auto* api = pose_api(vm);
    if (!api)
        return push_pose_unavailable(vm);

    PosePedArg ped{};
    PoseBoneArg bone{};
    (void)read_pose_ped(vm, 1, ped);
    (void)read_pose_bone(vm, 2, bone);

    vise_anim_pose_override_v1 override{};
    override.size = sizeof(override);
    override.weight = 1.0f;
    override.rot_w = 1.0f;

    if (!lua_isnoneornil(vm, 3)) {
        if (lua_type(vm, 3) != LUA_TTABLE)
            luaL_typeerror(vm, 3, "table");
        PoseOptionPresence presence;
        read_pose_options(vm, 3, override, presence, false);
        (void)presence;
    }

    if ((override.flags & (VISE_ANIM_POSE_WRITE_ROTATION | VISE_ANIM_POSE_WRITE_TRANSLATION |
                           VISE_ANIM_POSE_WRITE_SCALE)) == 0u)
        luaL_error(vm, "pose options need rot, pos, or scale");

    auto& self = script(vm);
    const char* bone_error = nullptr;
    uint32_t bone_index = 0u;
    if (!resolve_pose_bone(self.host_, api, ped, bone, bone_index, bone_error)) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, bone_error);
        return 2;
    }
    override.bone = bone_index;

    const vise::AnimPoseApiExt* ext = pose_api_ext(api);
    vise_status_t status = VISE_ERR_UNAVAILABLE;
    if (ext != nullptr) {
        status = ext->set_override_handle(api->ctx, ped.lo, ped.hi, self.pose_owner_id_, &override);
    } else if (!ped.script_handle && ped.hi == 0u) {
        status = api->set_override(api->ctx, ped.lo, self.pose_owner_id_, &override);
    } else {
        return push_pose_unavailable(vm);
    }
    if (status != VISE_OK) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, vise_status_name(status));
        return 2;
    }
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::anim_pose_set_many(lua_State* vm)
{
    const auto* api = pose_api(vm);
    if (!api)
        return push_pose_unavailable(vm);
    PosePedArg ped{};
    (void)read_pose_ped(vm, 1, ped);
    if (lua_type(vm, 2) != LUA_TTABLE)
        luaL_typeerror(vm, 2, "table");

    vise_anim_pose_override_v1 shared{};
    shared.size = static_cast<uint32_t>(sizeof(shared));
    shared.weight = 1.0f;
    shared.rot_w = 1.0f;
    if (!lua_isnoneornil(vm, 3)) {
        if (lua_type(vm, 3) != LUA_TTABLE)
            luaL_typeerror(vm, 3, "table");
        PoseOptionPresence shared_presence;
        read_pose_weight_additive_ttl(vm, 3, shared, shared_presence, true);
        (void)shared_presence;
    }

    const int bones = lua_absindex(vm, 2);
    std::vector<PoseBatchItem> items;
    switch (collect_pose_batch(vm, bones, shared, items)) {
    case PoseBatchRead::empty:
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "pose batch is empty");
        return 2;
    case PoseBatchRead::too_large:
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "pose batch is too large");
        return 2;
    case PoseBatchRead::ok:
        break;
    }

    float weight = shared.weight;
    bool additive = (shared.flags & VISE_ANIM_POSE_ADDITIVE) != 0u;
    int64_t ttl_ms = shared.ttl_ms;
    if (!pose_batch_options_agree(items, weight, additive, ttl_ms)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "pose_option_conflict");
        return 2;
    }

    auto& self = script(vm);
    uint32_t bone_count = 0u;
    const bool have_count = query_pose_bone_count(api, ped, bone_count);
    std::vector<vise_anim_pose_override_v1> rows;
    rows.reserve(items.size());
    for (PoseBatchItem& item : items) {
        const char* bone_error = nullptr;
        uint32_t bone_index = 0u;
        if (!resolve_pose_bone_known(self.host_, api, ped, item.bone, have_count, bone_count, bone_index,
                                     bone_error)) {
            lua_pushboolean(vm, 0);
            lua_pushstring(vm, bone_error);
            return 2;
        }
        item.ov.bone = bone_index;
        item.ov.weight = weight;
        item.ov.ttl_ms = ttl_ms;
        item.ov.size = static_cast<uint32_t>(sizeof(item.ov));
        if (additive)
            item.ov.flags |= VISE_ANIM_POSE_ADDITIVE;
        else
            item.ov.flags &= ~static_cast<uint32_t>(VISE_ANIM_POSE_ADDITIVE);
        rows.push_back(item.ov);
    }

    const vise::AnimPoseApiExt* ext = pose_api_ext(api);
    const auto count = static_cast<uint32_t>(rows.size());
    vise_status_t status = VISE_ERR_UNAVAILABLE;
    if (pose_batch_ready(api, ext)) {
        status = ext->set_overrides_batch(api->ctx, ped.lo, ped.hi, self.pose_owner_id_, rows.data(), count);
    } else if (ext != nullptr) {
        status = VISE_OK;
        for (const vise_anim_pose_override_v1& row : rows) {
            status = ext->set_override_handle(api->ctx, ped.lo, ped.hi, self.pose_owner_id_, &row);
            if (status != VISE_OK)
                break;
        }
    } else if (!ped.script_handle && ped.hi == 0u) {
        status = VISE_OK;
        for (const vise_anim_pose_override_v1& row : rows) {
            status = api->set_override(api->ctx, ped.lo, self.pose_owner_id_, &row);
            if (status != VISE_OK)
                break;
        }
    } else {
        return push_pose_unavailable(vm);
    }
    if (status != VISE_OK) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, vise_status_name(status));
        return 2;
    }
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::anim_pose_clear(lua_State* vm)
{
    const auto* api = pose_api(vm);
    if (!api)
        return push_pose_unavailable(vm);
    PosePedArg ped{};
    (void)read_pose_ped(vm, 1, ped);
    const vise::AnimPoseApiExt* ext = pose_api_ext(api);
    vise_status_t status = VISE_ERR_UNAVAILABLE;
    if (!lua_isnoneornil(vm, 2)) {
        PoseBoneArg bone{};
        (void)read_pose_bone(vm, 2, bone);
        auto& self = script(vm);
        const char* bone_error = nullptr;
        uint32_t bone_index = 0u;
        if (!resolve_pose_bone(self.host_, api, ped, bone, bone_index, bone_error)) {
            lua_pushboolean(vm, 0);
            lua_pushstring(vm, bone_error);
            return 2;
        }
        if (ext == nullptr)
            return push_pose_unavailable(vm);
        status = ext->clear_bone_handle(api->ctx, ped.lo, ped.hi, bone_index);
    } else if (ext != nullptr) {
        status = ext->clear_ped_handle(api->ctx, ped.lo, ped.hi);
    } else if (!ped.script_handle && ped.hi == 0u) {
        status = api->clear_ped(api->ctx, ped.lo);
    } else {
        return push_pose_unavailable(vm);
    }
    if (status != VISE_OK) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, vise_status_name(status));
        return 2;
    }
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::anim_pose_clear_all(lua_State* vm)
{
    const auto* api = pose_api(vm);
    if (!api)
        return push_pose_unavailable(vm);
    auto& self = script(vm);
    const auto status = api->clear_owner(api->ctx, self.pose_owner_id_);
    if (status != VISE_OK) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, vise_status_name(status));
        return 2;
    }
    lua_pushboolean(vm, 1);
    return 1;
}

void Script::release_anim_resources() noexcept
{
    vise::luau::anim::release_script_anims(host_, anim_resources_);
}

void Script::release_owned_subtitles(bool teardown) noexcept
{
    // A clear that reenters show can publish a new handle. A few passes cover
    // that without following a callback that shows again forever.
    for (int pass = 0; pass < 8 && !owned_subtitles_.empty(); ++pass) {
        std::vector<uint32_t> handles;
        handles.swap(owned_subtitles_);
        std::vector<uint32_t> keep;
        for (const uint32_t handle : handles) {
            vise::NativeCall call{};
            bool cleared = false;
            if (call.push_u32(handle)) {
                const auto status =
                    host_.invoke_native(vise::core::subtitle_clear_native_hash, call);
                cleared = status == VISE_OK && call.return_bool();
            }
            if (cleared || teardown)
                continue;
            try {
                keep.push_back(handle);
            } catch (...) {
                // Cannot remember it. The destructor still runs one last pass.
            }
        }
        if (!teardown) {
            if (keep.empty())
                return;
            try {
                owned_subtitles_.insert(owned_subtitles_.end(), keep.begin(), keep.end());
            } catch (...) {
            }
            return;
        }
    }
    if (teardown)
        owned_subtitles_.clear();
}

int Script::native_interface_call(lua_State* vm)
{
    auto& self = script(vm);

    const double type_id_num = luaL_checknumber(vm, 1);
    if (!std::isfinite(type_id_num) || type_id_num < 0.0 || type_id_num > 4294967295.0 ||
        std::trunc(type_id_num) != type_id_num) {
        luaL_argerror(vm, 1, "type_id must be a uint32");
    }
    const double slot_num = luaL_checknumber(vm, 2);
    if (!std::isfinite(slot_num) || slot_num < 0.0 || slot_num > 4294967295.0 ||
        std::trunc(slot_num) != slot_num) {
        luaL_argerror(vm, 2, "method_slot must be a uint32");
    }

    std::size_t sig_len = 0;
    const char* sig_str = luaL_checklstring(vm, 3, &sig_len);

    ParsedSignature sig{};
    const char* parse_err = nullptr;
    if (!parse_signature(std::string_view(sig_str, sig_len), sig, parse_err))
        luaL_argerror(vm, 3, parse_err);

    vise::NativeCall call{};
    BufferCopies copies{};
    pack_native_args(vm, sig, 4, call, copies);

    if (self.loading_ || (!self.current_ && !self.in_tick_event_)) {
        luaL_errorL(vm, "vise.native.interface_call failed: %s",
                   vise_status_name(VISE_ERR_UNAVAILABLE));
    }

    const vise_status_t status = self.host_.invoke_interface(
        static_cast<uint32_t>(type_id_num), static_cast<uint32_t>(slot_num), call);
    copies.copy_back();
    if (status != VISE_OK)
        luaL_errorL(vm, "vise.native.interface_call failed: %s", vise_status_name(status));

    return push_native_returns(vm, sig, call);
}

namespace {

// An address as scripts hold it: the hex string a `u64` return gives, or a number.
uint64_t check_address_arg(lua_State* vm, int idx)
{
    const int type = lua_type(vm, idx);
    if (type == LUA_TSTRING) {
        std::size_t len = 0;
        const char* text = lua_tolstring(vm, idx, &len);
        uint64_t parsed = 0;
        if (!parse_u64_string(std::string_view(text, len), parsed))
            luaL_argerror(vm, idx, "invalid address string");
        return parsed;
    }
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, idx);
        if (!std::isfinite(value) || value < 0.0 || value >= 18446744073709551616.0 ||
            value != std::floor(value)) {
            luaL_argerror(vm, idx, "address out of range");
        }
        return static_cast<uint64_t>(value);
    }
    luaL_typeerror(vm, idx, "number or string");
}

} // namespace

int Script::memory_read(lua_State* vm)
{
    const uint64_t address = check_address_arg(vm, 1);
    // A number and nothing else: the address may be a string, so a string here is far more
    // likely the two arguments swapped than a size.
    luaL_checktype(vm, 2, LUA_TNUMBER);
    const double size = lua_tonumber(vm, 2);
    if (!(size >= 1.0) || size > static_cast<double>(vise::luau::max_memory_read_bytes) ||
        size != std::floor(size)) {
        luaL_argerror(vm, 2, "size must be a whole number from 1 to 4096");
    }
    // Read into scratch first, so an unreadable address leaves no buffer behind.
    std::array<char, vise::luau::max_memory_read_bytes> bytes;
    const auto count = static_cast<std::size_t>(size);
    if (!vise::luau::read_bytes(address, bytes.data(), count)) {
        lua_pushnil(vm);
        return 1;
    }
    std::memcpy(lua_newbuffer(vm, count), bytes.data(), count);
    return 1;
}

int Script::memory_read_string(lua_State* vm)
{
    const uint64_t address = check_address_arg(vm, 1);
    std::array<char, vise::luau::max_native_string_bytes> text;
    const vise::luau::CStringRead read = vise::luau::read_c_string(address, text.data(), text.size());
    if (read.ok)
        lua_pushlstring(vm, text.data(), read.length);
    else
        lua_pushnil(vm);
    return 1;
}

// An unknown name reads as not pressed (or 0), as documented. Say so once per name so a
// typo in a key name does not fail silently; a handful of names per script at most.
void Script::warn_unknown_input_name(std::string_view kind, std::string_view name) noexcept
{
    constexpr std::size_t max_warned_names = 16u;
    constexpr std::size_t max_shown_bytes = 32u;
    try {
        std::string key(kind);
        key += ':';
        key.append(name.substr(0, max_shown_bytes));
        if (warned_input_names_.size() >= max_warned_names || warned_input_names_.contains(key))
            return;
        warned_input_names_.insert(key);
        std::string shown;
        for (const char ch : name.substr(0, max_shown_bytes))
            shown += (ch >= 0x20 && ch < 0x7F) ? ch : '?';
        if (name.size() > max_shown_bytes)
            shown += "...";
        const bool axis = kind == "axis";
        host_.log(VISE_LOG_WARN, std::string(display_name()) + ": vise.input does not know the " + std::string(kind) +
                                     " name '" + shown + "'; it always reads as " +
                                     (axis ? "0" : "not pressed") + " (see the names in docs/modding-guide.md)");
    } catch (...) {
    }
}

int Script::input_is_key_down(lua_State* vm)
{
    const double vk = luaL_checknumber(vm, 1);
    if (!std::isfinite(vk) || vk < 0.0 || vk > 255.0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, vise::luau::is_virtual_key_down_foreground(static_cast<int>(vk)) ? 1 : 0);
    return 1;
}

int Script::input_is_down(lua_State* vm)
{
    const int vk = resolve_lua_vk_arg(vm, 1);
    if (vk < 0) {
        if (lua_type(vm, 1) == LUA_TSTRING)
            script(vm).warn_unknown_input_name("key", lua_string_arg(vm, 1));
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, vise::luau::is_virtual_key_down_foreground(vk) ? 1 : 0);
    return 1;
}

int Script::input_just_pressed(lua_State* vm)
{
    auto& self = script(vm);
    const int vk = resolve_lua_vk_arg(vm, 1);
    if (vk < 0 && lua_type(vm, 1) == LUA_TSTRING)
        self.warn_unknown_input_name("key", lua_string_arg(vm, 1));
    if (vk < 0 || self.loading_) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const auto idx = static_cast<std::size_t>(vk);
    if (self.input_watched_[idx] == 0u) {
        self.input_watched_[idx] = 1u;
        if (self.input_watch_count_ < 256)
            ++self.input_watch_count_;
        self.input_prev_[idx] = 0u;
        self.input_curr_[idx] = vise::luau::is_virtual_key_down_foreground(vk) ? 1u : 0u;
    }
    const bool pressed = (self.input_curr_[idx] != 0u) && (self.input_prev_[idx] == 0u);
    lua_pushboolean(vm, pressed ? 1 : 0);
    return 1;
}

int Script::input_pad_connected(lua_State* vm)
{
    vise::luau::request_pad_polling();
    lua_pushboolean(vm, vise::luau::current_pad_state().connected ? 1 : 0);
    return 1;
}

int Script::input_pad_is_down(lua_State* vm)
{
    const std::string_view name = check_lua_pad_name(vm, 1);
    const uint32_t mask = vise::luau::resolve_pad_button(name);
    if (mask == 0u)
        script(vm).warn_unknown_input_name("button", name);
    vise::luau::request_pad_polling();
    lua_pushboolean(vm, (vise::luau::current_pad_state().buttons & mask) != 0u ? 1 : 0);
    return 1;
}

int Script::input_pad_just_pressed(lua_State* vm)
{
    auto& self = script(vm);
    const std::string_view name = check_lua_pad_name(vm, 1);
    const uint32_t mask = vise::luau::resolve_pad_button(name);
    if (mask == 0u)
        self.warn_unknown_input_name("button", name);
    vise::luau::request_pad_polling();
    if (mask == 0u || self.loading_) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    // Buttons are sampled once per tick for each script that asks, so a press is seen by
    // every script and stays "just pressed" for the whole tick.
    if (!self.pad_watched_) {
        self.pad_watched_ = true;
        self.pad_prev_ = 0u;
        self.pad_curr_ = vise::luau::current_pad_state().buttons;
    }
    const bool pressed = (self.pad_curr_ & mask) != 0u && (self.pad_prev_ & mask) == 0u;
    lua_pushboolean(vm, pressed ? 1 : 0);
    return 1;
}

int Script::input_pad_axis(lua_State* vm)
{
    const std::string_view name = check_lua_pad_name(vm, 1);
    const int axis = vise::luau::resolve_pad_axis(name);
    if (axis < 0)
        script(vm).warn_unknown_input_name("axis", name);
    vise::luau::request_pad_polling();
    const double value =
        axis < 0 ? 0.0
                 : static_cast<double>(
                       vise::luau::current_pad_state().axes[static_cast<std::size_t>(axis)]);
    lua_pushnumber(vm, value);
    return 1;
}

int Script::input_pad_type(lua_State* vm)
{
    vise::luau::request_pad_polling();
    const std::string_view kind = vise::luau::current_pad_type();
    lua_pushlstring(vm, kind.data(), kind.size());
    return 1;
}

int Script::input_pad_name(lua_State* vm)
{
    vise::luau::request_pad_polling();
    const std::string_view name = vise::luau::current_pad_name();
    if (name.empty()) {
        lua_pushnil(vm);
    } else {
        lua_pushlstring(vm, name.data(), name.size());
    }
    return 1;
}

int Script::input_pad_backend(lua_State* vm)
{
    vise::luau::request_pad_polling();
    const std::string_view backend = vise::luau::current_pad_backend();
    lua_pushlstring(vm, backend.data(), backend.size());
    return 1;
}

namespace {

std::string_view check_export_name(lua_State* vm, int idx)
{
    std::size_t len = 0;
    const char* ptr = luaL_checklstring(vm, idx, &len);
    const std::string_view name(ptr, len);
    if (name.empty() || name.size() > max_export_name_bytes ||
        name.find('\0') != std::string_view::npos) {
        luaL_argerror(vm, idx, "export name must be 1..128 bytes without NUL");
    }
    return name;
}

} // namespace

int Script::exports_provide(lua_State* vm)
{
    auto& self = script(vm);
    const std::string_view name = check_export_name(vm, 1);
    luaL_checktype(vm, 2, LUA_TFUNCTION);
    if (!self.event_bus_)
        luaL_errorL(vm, "vise.exports unavailable");

    const int fn_ref = lua_ref(vm, 2);
    int replaced_ref = LUA_NOREF;
    std::string taken_by;
    const auto result = self.event_bus_->provide(&self, self.display_name(), std::string(name),
                                                 fn_ref, !self.loading_, replaced_ref, taken_by);
    if (result != EventBus::ProvideResult::ok) {
        lua_unref(vm, fn_ref);
        if (result == EventBus::ProvideResult::limit)
            luaL_errorL(vm, "vise.exports.provide: limit of %d names per script reached",
                        static_cast<int>(max_exports_per_script));
        luaL_errorL(vm, "vise.exports.provide: '%.*s' is already provided by %s",
                    static_cast<int>(name.size()), name.data(), taken_by.c_str());
    }
    if (replaced_ref != LUA_NOREF)
        lua_unref(vm, replaced_ref);
    return 0;
}

int Script::exports_revoke(lua_State* vm)
{
    auto& self = script(vm);
    const std::string_view name = check_export_name(vm, 1);
    const int ref = self.event_bus_ ? self.event_bus_->revoke(&self, name) : LUA_NOREF;
    if (ref != LUA_NOREF)
        lua_unref(vm, ref);
    lua_pushboolean(vm, ref != LUA_NOREF ? 1 : 0);
    return 1;
}

int Script::exports_has(lua_State* vm)
{
    auto& self = script(vm);
    const std::string_view name = check_export_name(vm, 1);
    const bool found = self.event_bus_ && self.event_bus_->find_export(name, &self) != nullptr;
    lua_pushboolean(vm, found ? 1 : 0);
    return 1;
}

int Script::exports_list(lua_State* vm)
{
    auto& self = script(vm);
    const auto names = self.event_bus_ ? self.event_bus_->export_names() : std::vector<std::string>{};
    lua_createtable(vm, static_cast<int>(names.size()), 0);
    for (std::size_t i = 0; i < names.size(); ++i) {
        lua_pushlstring(vm, names[i].data(), names[i].size());
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

int Script::exports_call(lua_State* vm)
{
    auto& self = script(vm);
    const std::string_view name = check_export_name(vm, 1);
    if (!self.event_bus_)
        luaL_errorL(vm, "vise.exports unavailable");
    const auto* entry = self.event_bus_->find_export(name, &self);
    if (!entry)
        luaL_errorL(vm, "vise.exports.call: no script provides '%.*s'",
                    static_cast<int>(name.size()), name.data());
    if (self.event_bus_->export_call_depth() >= max_export_call_depth)
        luaL_errorL(vm, "vise.exports.call('%.*s'): call depth limit of %d reached",
                    static_cast<int>(name.size()), name.data(),
                    static_cast<int>(max_export_call_depth));
    Script* callee = entry->owner;
    const int fn_ref = entry->fn_ref;

    const int arg_count = lua_gettop(vm) - 1;
    if (arg_count > static_cast<int>(max_export_args))
        luaL_errorL(vm, "vise.exports.call: at most %d arguments", static_cast<int>(max_export_args));
    // One value limit for all the arguments together: a table passed twice is copied twice.
    std::vector<vise::luau::DataValue> args(static_cast<std::size_t>(arg_count));
    std::size_t nodes = 0;
    for (int i = 0; i < arg_count; ++i) {
        const char* err_msg = nullptr;
        if (!lua_to_data_value(vm, i + 2, args[static_cast<std::size_t>(i)], 0u, nodes,
                               vise::luau::max_storage_value_nodes,
                               vise::luau::max_data_string_bytes, err_msg)) {
            luaL_argerror(vm, i + 2, err_msg ? err_msg : "cannot pass this value");
        }
    }

    std::vector<vise::luau::DataValue> results;
    std::string error;
    bool ok = false;
    {
        struct DepthGuard {
            std::size_t& depth;
            explicit DepthGuard(std::size_t& d) noexcept : depth(d) { ++depth; }
            ~DepthGuard() noexcept { --depth; }
        } guard(self.event_bus_->export_call_depth());
        // Natives work in the provided function when they would work for the caller: in a
        // tick handler, timer or event callback, not during init or from a UI callback.
        const bool allow_natives = (self.ui_bridge_active_ == nullptr) &&
                                   (self.current_ != nullptr || self.in_tick_event_);
        ok = callee->invoke_export(fn_ref, args, results, error, allow_natives,
                                   callee == &self);
    }
    if (!ok) {
        const std::size_t shown = std::min(error.size(), max_export_error_bytes);
        // An error from a nested call already names the call that failed: pass it on as is.
        if (error.find("vise.exports.call(") != std::string::npos)
            luaL_errorL(vm, "%.*s", static_cast<int>(shown), error.data());
        luaL_errorL(vm, "vise.exports.call('%.*s') failed: %.*s", static_cast<int>(name.size()),
                    name.data(), static_cast<int>(shown), error.data());
    }
    luaL_checkstack(vm, static_cast<int>(results.size()) + 4, "vise.exports.call results");
    for (const auto& value : results)
        push_data_value(vm, value);
    return static_cast<int>(results.size());
}

int Script::call_export_trampoline(lua_State* vm)
{
    auto& ctx = *static_cast<ExportCallContext*>(lua_touserdata(vm, 1));
    const int base = lua_gettop(vm);
    lua_getref(vm, ctx.fn_ref);
    luaL_checkstack(vm, static_cast<int>(ctx.args->size()) + 4, "vise.exports arguments");
    for (const auto& arg : *ctx.args)
        push_data_value(vm, arg);
    lua_call(vm, static_cast<int>(ctx.args->size()), LUA_MULTRET);
    const int count = lua_gettop(vm) - base;
    if (count > static_cast<int>(max_export_results)) {
        ctx.error = "it returned more than " + std::to_string(max_export_results) + " values";
        return 0;
    }
    // One value limit for all the results together: a table returned twice is copied twice.
    ctx.results->assign(static_cast<std::size_t>(count), vise::luau::DataValue(nullptr));
    std::size_t nodes = 0;
    for (int i = 0; i < count; ++i) {
        const char* err_msg = nullptr;
        if (!lua_to_data_value(vm, base + 1 + i, (*ctx.results)[static_cast<std::size_t>(i)], 0u,
                               nodes, vise::luau::max_storage_value_nodes,
                               vise::luau::max_data_string_bytes, err_msg)) {
            ctx.error = "return value " + std::to_string(i + 1) + ": " +
                        (err_msg ? err_msg : "cannot pass this value");
            break;
        }
    }
    return 0;
}

bool Script::invoke_export(int fn_ref, const std::vector<vise::luau::DataValue>& args,
                           std::vector<vise::luau::DataValue>& results, std::string& error,
                           bool allow_natives, bool same_script)
{
    if (!vm_ || fn_ref == LUA_NOREF) {
        error = "the providing script is not running";
        return false;
    }
    auto* vm = vm_.get();
    const int saved_top = lua_gettop(vm);
    const bool prev_in_tick_event = in_tick_event_;
    const unsigned prev_interrupts = interrupts_;
    const bool prev_alloc_denied = allocation_denied_;
    if (!same_script)
        reset_execution();
    in_tick_event_ = allow_natives;

    ExportCallContext ctx{fn_ref, &args, &results, {}};
    ++export_calls_;
    const int status = lua_cpcall(vm, call_export_trampoline, &ctx);
    --export_calls_;
    in_tick_event_ = prev_in_tick_event;
    if (status != LUA_OK) {
        if (allocation_denied_) {
            error = memory_budget_message();
        } else if (lua_type(vm, -1) == LUA_TSTRING) {
            std::size_t length = 0;
            const char* text = lua_tolstring(vm, -1, &length);
            error.assign(text, length);
        } else {
            error = std::string("it raised a ") + luaL_typename(vm, -1) +
                    " instead of a message (pass a string to error())";
        }
    } else {
        error = std::move(ctx.error);
    }
    lua_settop(vm, saved_top);
    // A caught export error must not leave the caller's budget flag stuck.
    allocation_denied_ = prev_alloc_denied;
    if (!same_script)
        interrupts_ = prev_interrupts;
    return status == LUA_OK && error.empty();
}

int Script::events_on(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t name_len = 0;
    const char* name_ptr = luaL_checklstring(vm, 1, &name_len);
    const std::string_view name(name_ptr, name_len);
    if (name.empty() || name.size() > max_event_name_bytes ||
        name.find('\0') != std::string_view::npos) {
        luaL_argerror(vm, 1, "event name must be 1..128 bytes without NUL");
    }
    luaL_checktype(vm, 2, LUA_TFUNCTION);

    if (!self.event_bus_)
        luaL_errorL(vm, "vise.events unavailable");

    const int fn_ref = lua_ref(vm, 2);
    const uint64_t token =
        self.event_bus_->subscribe(&self, std::string(name), fn_ref, !self.loading_);
    if (token == 0u) {
        lua_unref(vm, fn_ref);
        luaL_errorL(vm, "Luau event subscription limit exceeded");
    }
    lua_pushnumber(vm, static_cast<double>(token));
    return 1;
}

int Script::events_off(lua_State* vm)
{
    auto& self = script(vm);
    const double raw = luaL_checknumber(vm, 1);
    if (!std::isfinite(raw) || raw < 1.0 || std::trunc(raw) != raw ||
        raw > 9007199254740992.0 || !self.event_bus_) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const bool removed =
        self.event_bus_->unsubscribe(&self, static_cast<uint64_t>(raw), self.vm_.get());
    lua_pushboolean(vm, removed ? 1 : 0);
    return 1;
}

void Script::forward_event_to_host(std::string_view name,
                                   const vise::luau::DataValue& payload) const noexcept
{
    if (!host_.has_events() || name.empty() || name == "*")
        return;
    try {
        if (payload.is_null()) {
            (void)host_.emit_event(name, {}, VISE_EVENT_EMIT_EXCLUDE_SELF);
            return;
        }
        std::string json;
        if (!vise::luau::serialize_json(payload, json, VISE_EVENT_MAX_PAYLOAD_BYTES)) {
            host_.log(VISE_LOG_WARN,
                      "Luau event '" + std::string(name) +
                          "' exceeded host payload limit; not forwarded to native plugins");
            return;
        }
        (void)host_.emit_event(name, json, VISE_EVENT_EMIT_EXCLUDE_SELF);
    } catch (...) {
        host_.log(VISE_LOG_WARN, "Failed to forward Luau event to host event bus");
    }
}

int Script::events_emit(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t name_len = 0;
    const char* name_ptr = luaL_checklstring(vm, 1, &name_len);
    const std::string_view name(name_ptr, name_len);
    if (name.empty() || name.size() > max_event_name_bytes ||
        name.find('\0') != std::string_view::npos) {
        luaL_argerror(vm, 1, "event name must be 1..128 bytes without NUL");
    }
    if (!self.event_bus_)
        luaL_errorL(vm, "vise.events unavailable");
    if (self.event_bus_->emit_depth() >= max_event_emit_depth)
        luaL_errorL(vm, "vise.events.emit recursion limit exceeded");

    vise::luau::DataValue payload(nullptr);
    if (!lua_isnoneornil(vm, 2)) {
        std::size_t nodes = 0;
        const char* err_msg = nullptr;
        if (!lua_to_data_value(vm, 2, payload, 0u, nodes, vise::luau::max_data_nodes,
                               vise::luau::max_event_string_bytes, err_msg)) {
            luaL_argerror(vm, 2, err_msg ? err_msg : "invalid event payload");
        }
    }

    if (self.loading_) {
        const std::size_t self_delivered =
            self.event_bus_->emit(&self, name, payload, false, true, false);
        if (self.init_events_.size() < max_init_queued_events)
            self.init_events_.push_back({std::string(name), std::move(payload)});
        lua_pushnumber(vm, static_cast<double>(self_delivered));
        return 1;
    }

    const bool allow_natives =
        (self.ui_bridge_active_ == nullptr) && (self.current_ != nullptr || self.in_tick_event_);
    const std::size_t delivered =
        self.event_bus_->emit(&self, name, payload, allow_natives, false, false);
    self.forward_event_to_host(name, payload);
    lua_pushnumber(vm, static_cast<double>(delivered));
    return 1;
}

int Script::schedule_timer(lua_State* vm, double delay_ms, double interval_ms, bool repeating)
{
    if (active_timer_count() >= max_timers_per_script)
        luaL_errorL(vm, "Luau timer limit exceeded");

    const int fn_ref = lua_ref(vm, 2);
    const uint64_t id = ++next_timer_id_;
    timers_.push_back({id, fn_ref, delay_ms, interval_ms, repeating, false});
    lua_pushnumber(vm, static_cast<double>(id));
    return 1;
}

void Script::compact_timers() noexcept
{
    std::erase_if(timers_, [](const Timer& timer) {
        return timer.cancelled || timer.fn_ref == LUA_NOREF;
    });
}

int Script::timer_after(lua_State* vm)
{
    auto& self = script(vm);
    const double delay_ms = luaL_checknumber(vm, 1);
    if (!std::isfinite(delay_ms) || delay_ms < 0.0 || delay_ms > max_timer_delay_ms)
        luaL_argerror(vm, 1, "delay_ms must be a finite number between 0 and 86400000");
    luaL_checktype(vm, 2, LUA_TFUNCTION);
    return self.schedule_timer(vm, delay_ms, 0.0, false);
}

int Script::timer_every(lua_State* vm)
{
    auto& self = script(vm);
    double interval_ms = luaL_checknumber(vm, 1);
    if (!std::isfinite(interval_ms) || interval_ms < 0.0 || interval_ms > max_timer_delay_ms)
        luaL_argerror(vm, 1, "interval_ms must be a finite number between 0 and 86400000");
    luaL_checktype(vm, 2, LUA_TFUNCTION);
    if (interval_ms < min_timer_interval_ms)
        interval_ms = min_timer_interval_ms;
    return self.schedule_timer(vm, interval_ms, interval_ms, true);
}

int Script::timer_cancel(lua_State* vm)
{
    auto& self = script(vm);
    const double raw = luaL_checknumber(vm, 1);
    if (!std::isfinite(raw) || raw < 1.0 || std::trunc(raw) != raw ||
        raw > 9007199254740992.0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const auto target_id = static_cast<uint64_t>(raw);
    for (auto& timer : self.timers_) {
        if (timer.id == target_id && !timer.cancelled && timer.fn_ref != LUA_NOREF) {
            const int ref = timer.fn_ref;
            timer.fn_ref = LUA_NOREF;
            timer.cancelled = true;
            if (self.vm_)
                lua_unref(self.vm_.get(), ref);
            if (!self.iterating_timers_)
                self.compact_timers();
            lua_pushboolean(vm, 1);
            return 1;
        }
    }
    lua_pushboolean(vm, 0);
    return 1;
}

int Script::timer_clear(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t cancelled_count = 0;
    for (auto& timer : self.timers_) {
        if (!timer.cancelled && timer.fn_ref != LUA_NOREF) {
            const int ref = timer.fn_ref;
            timer.fn_ref = LUA_NOREF;
            timer.cancelled = true;
            if (self.vm_)
                lua_unref(self.vm_.get(), ref);
            ++cancelled_count;
        }
    }
    if (!self.iterating_timers_)
        self.timers_.clear();
    lua_pushnumber(vm, static_cast<double>(cancelled_count));
    return 1;
}

int Script::storage_get(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t key_len = 0;
    const char* key_ptr = luaL_checklstring(vm, 1, &key_len);
    const std::string_view key(key_ptr, key_len);
    if (!vise::luau::is_valid_storage_key(key))
        luaL_argerror(vm, 1, "storage key must be 1..128 bytes without NUL");
    if (!self.storage_) {
        lua_pushnil(vm);
        return 1;
    }
    const auto value = self.storage_->get(key);
    if (!value) {
        lua_pushnil(vm);
        return 1;
    }
    push_data_value(vm, *value);
    return 1;
}

int Script::storage_set(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t key_len = 0;
    const char* key_ptr = luaL_checklstring(vm, 1, &key_len);
    const std::string_view key(key_ptr, key_len);
    if (!vise::luau::is_valid_storage_key(key))
        luaL_argerror(vm, 1, "storage key must be 1..128 bytes without NUL");
    if (!self.storage_ || self.storage_frozen_) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    if (lua_isnoneornil(vm, 2)) {
        const bool ok = self.storage_->remove(key, true);
        lua_pushboolean(vm, ok ? 1 : 0);
        return 1;
    }
    vise::luau::DataValue value;
    std::size_t nodes = 0;
    const char* err_msg = nullptr;
    if (!lua_to_data_value(vm, 2, value, 0u, nodes, vise::luau::max_storage_value_nodes,
                           vise::luau::max_data_string_bytes, err_msg))
        luaL_argerror(vm, 2, err_msg ? err_msg : "invalid storage value");
    if (vise::luau::contains_nul_string(value))
        luaL_argerror(vm, 2, "strings in vise.storage cannot hold NUL bytes (\\0)");

    const bool ok = self.storage_->set(key, std::move(value));
    lua_pushboolean(vm, ok ? 1 : 0);
    return 1;
}

int Script::storage_remove(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t key_len = 0;
    const char* key_ptr = luaL_checklstring(vm, 1, &key_len);
    const std::string_view key(key_ptr, key_len);
    if (!vise::luau::is_valid_storage_key(key))
        luaL_argerror(vm, 1, "storage key must be 1..128 bytes without NUL");
    const bool removed =
        (self.storage_ && !self.storage_frozen_) ? self.storage_->remove(key) : false;
    lua_pushboolean(vm, removed ? 1 : 0);
    return 1;
}

int Script::storage_clear(lua_State* vm)
{
    auto& self = script(vm);
    const bool ok = (self.storage_ && !self.storage_frozen_) ? self.storage_->clear() : false;
    lua_pushboolean(vm, ok ? 1 : 0);
    return 1;
}

int Script::storage_keys(lua_State* vm)
{
    auto& self = script(vm);
    if (!self.storage_) {
        lua_createtable(vm, 0, 0);
        return 1;
    }
    const auto keys = self.storage_->keys();
    lua_createtable(vm, static_cast<int>(keys.size()), 0);
    for (std::size_t i = 0; i < keys.size(); ++i) {
        lua_pushlstring(vm, keys[i].data(), keys[i].size());
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

int Script::menu_sync(lua_State* vm)
{
    std::size_t len = 0;
    const char* text = luaL_checklstring(vm, 1, &len);
    auto& self = script(vm);
    self.menu_publisher_ = true;
    bool ok = false;
    try {
        using namespace vise::luau;
        DataValue root;
        if (!self.unloading_ && parse_json({text, len}, root, max_menu_bridge_bytes) &&
            root.is_object()) {
            auto& fields = std::get<DataObject>(root.value);
            const auto it = fields.find("menus");
            if (it != fields.end() && it->second.is_array()) {
                auto& pages = std::get<DataArray>(it->second.value);
                ok = self.menus_.update(self.chunk_, pages, self.loading_);
                if (ok && self.loading_)
                    self.pending_pages_ = std::move(pages);
            }
        }
    } catch (...) {
        ok = false;
    }
    lua_pushboolean(vm, ok ? 1 : 0);
    return 1;
}

int Script::menu_poll_cmd(lua_State* vm)
{
    const auto& self = script(vm);
    const auto& cached = self.menus_.poll_cmd_cached(self.loading_);
    // Read-only listeners and initial stale-click snapshots see the raw mailbox.
    // Once live, publishers only receive commands for pages they actually own.
    if (!cached.has_cmd || (self.menu_publisher_ && !self.loading_ &&
                            !self.menus_.accepts_menu_id(self.chunk_, cached.menu_id))) {
        lua_pushnil(vm);
        return 1;
    }
    lua_pushlstring(vm, cached.raw.data(), cached.raw.size());
    return 1;
}

const vise_luau_ui_bridge_v1& Script::require_ui_bridge(lua_State* vm, const char* fn_name) const
{
    if (!ui_bridge_active_)
        luaL_errorL(vm, "vise.ui.%s requires an active UI callback", fn_name);
    return *ui_bridge_active_;
}

const vise_luau_ui_bridge_v1* Script::bound_ui_bridge() const noexcept
{
    if (ui_bridge_slot_ == nullptr || !ui_bridge_slot_->has_value())
        return nullptr;
    return &ui_bridge_slot_->value();
}

bool ui_bridge_has(const vise_luau_ui_bridge_v1& bridge, std::size_t offset, std::size_t width)
{
    return static_cast<std::size_t>(bridge.size) >= offset + width;
}

int Script::ui_available(lua_State* vm)
{
    const auto& self = script(vm);
    const bool available = self.ui_bridge_slot_ != nullptr && self.ui_bridge_slot_->has_value();
    lua_pushboolean(vm, available ? 1 : 0);
    return 1;
}

int Script::ui_on_menu(lua_State* vm)
{
    auto& self = script(vm);
    luaL_checktype(vm, 1, LUA_TFUNCTION);
    if (!self.loading_)
        luaL_errorL(vm, "register UI menu handlers during initialization");
    if (self.menu_handler_count_ == self.menu_handlers_.size())
        luaL_errorL(vm, "Luau UI handler limit exceeded");

    self.menu_handlers_[self.menu_handler_count_++] = lua_ref(vm, 1);
    return 0;
}

int Script::ui_on_hud(lua_State* vm)
{
    auto& self = script(vm);
    luaL_checktype(vm, 1, LUA_TFUNCTION);
    if (!self.loading_)
        luaL_errorL(vm, "register UI HUD handlers during initialization");
    if (self.hud_handler_count_ == self.hud_handlers_.size())
        luaL_errorL(vm, "Luau UI handler limit exceeded");

    self.hud_handlers_[self.hud_handler_count_++] = lua_ref(vm, 1);
    return 0;
}

int Script::ui_window(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "window");
    const char* title = luaL_checkstring(vm, 1);
    luaL_checktype(vm, 2, LUA_TFUNCTION);
    // ReVISE: as a window that is closed. What the callback does outside its windows still runs.
    if (self.in_menu_handler_ && !g_script_windows.load(std::memory_order_acquire))
        return 0;

    float x = -1.0f;
    float y = -1.0f;
    float w = -1.0f;
    float h = -1.0f;
    uint32_t flags = VISE_LUAU_UI_WINDOW_NONE;
    bool has_bg = false;
    std::array<float, 4> bg{0.0f, 0.0f, 0.0f, 1.0f};

    if (!lua_isnoneornil(vm, 3)) {
        luaL_checktype(vm, 3, LUA_TTABLE);
        x = read_opt_table_float(vm, 3, "x", x);
        y = read_opt_table_float(vm, 3, "y", y);
        w = read_opt_table_float(vm, 3, "w", w);
        h = read_opt_table_float(vm, 3, "h", h);
        if (read_opt_table_bool(vm, 3, "no_title"))
            flags |= VISE_LUAU_UI_WINDOW_NO_TITLE;
        if (read_opt_table_bool(vm, 3, "no_resize"))
            flags |= VISE_LUAU_UI_WINDOW_NO_RESIZE;
        if (read_opt_table_bool(vm, 3, "no_move"))
            flags |= VISE_LUAU_UI_WINDOW_NO_MOVE;
        if (read_opt_table_bool(vm, 3, "no_bg"))
            flags |= VISE_LUAU_UI_WINDOW_NO_BG;
        if (read_opt_table_bool(vm, 3, "auto_resize"))
            flags |= VISE_LUAU_UI_WINDOW_AUTO_RESIZE;
        has_bg = read_opt_bg_color(vm, 3, bg);
    }

    const int depth_before_bg = self.color_stack_depth_;
    bool pushed_bg = false;
    if (has_bg && bridge.push_color) {
        if (self.color_stack_depth_ >= color_stack_limit)
            luaL_errorL(vm, "UI color stack overflow");
        bridge.push_color(bridge.ctx, VISE_LUAU_UI_COLOR_WINDOW_BG, bg[0], bg[1], bg[2], bg[3]);
        ++self.color_stack_depth_;
        pushed_bg = true;
    }

    const int depth_after_bg = self.color_stack_depth_;
    const int font_depth_before_window = self.font_stack_depth_;
    const int clip_depth_before_window = self.clip_stack_depth_;
    const int open =
        bridge.begin_window ? bridge.begin_window(bridge.ctx, title, x, y, w, h, flags) : 0;

    int status = LUA_OK;
    if (open != 0) {
        const int saved_floor = self.color_stack_floor_;
        const int saved_font_floor = self.font_stack_floor_;
        const int saved_clip_floor = self.clip_stack_floor_;
        self.color_stack_floor_ = depth_after_bg;
        self.font_stack_floor_ = font_depth_before_window;
        self.clip_stack_floor_ = clip_depth_before_window;
        lua_pushvalue(vm, 2);
        status = lua_pcall(vm, 0, 0, 0);
        self.color_stack_floor_ = saved_floor;
        self.font_stack_floor_ = saved_font_floor;
        self.clip_stack_floor_ = saved_clip_floor;
    }

    if (self.clip_stack_depth_ > clip_depth_before_window) {
        const int leaked_clips = self.clip_stack_depth_ - clip_depth_before_window;
        if (ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, pop_clip_rect),
                          sizeof(bridge.pop_clip_rect)) &&
            bridge.pop_clip_rect != nullptr) {
            for (int i = 0; i < leaked_clips; ++i)
                bridge.pop_clip_rect(bridge.ctx);
        }
        self.clip_stack_depth_ = clip_depth_before_window;
    }

    if (self.font_stack_depth_ > font_depth_before_window) {
        const int leaked_fonts = self.font_stack_depth_ - font_depth_before_window;
        if (ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, pop_font),
                          sizeof(bridge.pop_font)) &&
            bridge.pop_font != nullptr) {
            for (int i = 0; i < leaked_fonts; ++i)
                bridge.pop_font(bridge.ctx);
        }
        self.font_stack_depth_ = font_depth_before_window;
    }

    if (self.color_stack_depth_ > depth_after_bg) {
        const int leaked = self.color_stack_depth_ - depth_after_bg;
        if (bridge.pop_color)
            bridge.pop_color(bridge.ctx, leaked);
        self.color_stack_depth_ = depth_after_bg;
    }

    if (bridge.begin_window && bridge.end_window)
        bridge.end_window(bridge.ctx);

    if (pushed_bg && self.color_stack_depth_ > depth_before_bg) {
        if (bridge.pop_color)
            bridge.pop_color(bridge.ctx, 1);
        --self.color_stack_depth_;
    }

    if (status != LUA_OK)
        lua_error(vm);
    return 0;
}

int Script::ui_text(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "text");
    const char* text = luaL_checkstring(vm, 1);
    if (bridge.text)
        bridge.text(bridge.ctx, text);
    return 0;
}

int Script::ui_button(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "button");
    const char* label = luaL_checkstring(vm, 1);
    const int clicked = bridge.button ? bridge.button(bridge.ctx, label) : 0;
    lua_pushboolean(vm, clicked != 0 ? 1 : 0);
    return 1;
}

int Script::ui_checkbox(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "checkbox");
    const char* label = luaL_checkstring(vm, 1);
    int checked = luaL_checkboolean(vm, 2) != 0 ? 1 : 0;
    const int changed = bridge.checkbox ? bridge.checkbox(bridge.ctx, label, &checked) : 0;
    lua_pushboolean(vm, checked != 0 ? 1 : 0);
    lua_pushboolean(vm, changed != 0 ? 1 : 0);
    return 2;
}

int Script::ui_slider_float(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "slider_float");
    const char* label = luaL_checkstring(vm, 1);
    float value = check_finite_float(vm, 2, "slider_float value must be finite");
    const float min_v = check_finite_float(vm, 3, "slider_float min must be finite");
    const float max_v = check_finite_float(vm, 4, "slider_float max must be finite");
    const int changed =
        bridge.slider_float ? bridge.slider_float(bridge.ctx, label, &value, min_v, max_v) : 0;
    lua_pushnumber(vm, static_cast<double>(value));
    lua_pushboolean(vm, changed != 0 ? 1 : 0);
    return 2;
}

int Script::ui_slider_int(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "slider_int");
    const char* label = luaL_checkstring(vm, 1);
    const double val_d = luaL_checknumber(vm, 2);
    const double min_d = luaL_checknumber(vm, 3);
    const double max_d = luaL_checknumber(vm, 4);
    constexpr double kMinInt = static_cast<double>(std::numeric_limits<int>::min());
    constexpr double kMaxInt = static_cast<double>(std::numeric_limits<int>::max());
    if (!std::isfinite(val_d) || val_d < kMinInt || val_d > kMaxInt)
        luaL_argerror(vm, 2, "slider_int value out of range");
    if (!std::isfinite(min_d) || min_d < kMinInt || min_d > kMaxInt)
        luaL_argerror(vm, 3, "slider_int min out of range");
    if (!std::isfinite(max_d) || max_d < kMinInt || max_d > kMaxInt)
        luaL_argerror(vm, 4, "slider_int max out of range");

    int value = static_cast<int>(val_d);
    const int min_v = static_cast<int>(min_d);
    const int max_v = static_cast<int>(max_d);
    const int changed =
        bridge.slider_int ? bridge.slider_int(bridge.ctx, label, &value, min_v, max_v) : 0;
    lua_pushnumber(vm, static_cast<double>(value));
    lua_pushboolean(vm, changed != 0 ? 1 : 0);
    return 2;
}

int Script::ui_separator(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "separator");
    if (bridge.separator)
        bridge.separator(bridge.ctx);
    return 0;
}

int Script::ui_same_line(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "same_line");
    if (bridge.same_line)
        bridge.same_line(bridge.ctx);
    return 0;
}

int Script::ui_push_color(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "push_color");
    const uint32_t target = parse_ui_color_target(vm, 1);
    const float r = check_finite_float(vm, 2, "color r must be finite");
    const float g = check_finite_float(vm, 3, "color g must be finite");
    const float b = check_finite_float(vm, 4, "color b must be finite");
    const float a = check_finite_float(vm, 5, "color a must be finite");
    if (self.color_stack_depth_ >= color_stack_limit)
        luaL_errorL(vm, "UI color stack overflow");
    if (bridge.push_color) {
        bridge.push_color(bridge.ctx, target, r, g, b, a);
        ++self.color_stack_depth_;
    }
    return 0;
}

int Script::ui_pop_color(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "pop_color");
    int count = 1;
    if (!lua_isnoneornil(vm, 1)) {
        const double num = luaL_checknumber(vm, 1);
        if (!std::isfinite(num) || std::trunc(num) != num || num < 0.0 ||
            num > static_cast<double>(color_stack_limit)) {
            luaL_argerror(vm, 1, "pop_color count must be a non-negative integer");
        }
        count = static_cast<int>(num);
    }
    const int available = std::max(0, self.color_stack_depth_ - self.color_stack_floor_);
    const int to_pop = std::min(count, available);
    if (to_pop > 0 && bridge.pop_color) {
        bridge.pop_color(bridge.ctx, to_pop);
        self.color_stack_depth_ -= to_pop;
    }
    return 0;
}

int Script::ui_draw_rect(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "draw_rect");
    const float x = check_finite_float(vm, 1, "draw_rect x must be finite");
    const float y = check_finite_float(vm, 2, "draw_rect y must be finite");
    const float w = check_finite_float(vm, 3, "draw_rect w must be finite");
    const float h = check_finite_float(vm, 4, "draw_rect h must be finite");
    const float r = check_finite_float(vm, 5, "draw_rect r must be finite");
    const float g = check_finite_float(vm, 6, "draw_rect g must be finite");
    const float b = check_finite_float(vm, 7, "draw_rect b must be finite");
    const float a = check_finite_float(vm, 8, "draw_rect a must be finite");
    const float rounding = opt_finite_float(vm, 9, 0.0f, "draw_rect rounding must be finite");
    if (bridge.draw_rect)
        bridge.draw_rect(bridge.ctx, x, y, w, h, r, g, b, a, rounding);
    return 0;
}

int Script::ui_draw_text(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "draw_text");
    const float x = check_finite_float(vm, 1, "draw_text x must be finite");
    const float y = check_finite_float(vm, 2, "draw_text y must be finite");
    const char* text = luaL_checkstring(vm, 3);
    const float r = check_finite_float(vm, 4, "draw_text r must be finite");
    const float g = check_finite_float(vm, 5, "draw_text g must be finite");
    const float b = check_finite_float(vm, 6, "draw_text b must be finite");
    const float a = check_finite_float(vm, 7, "draw_text a must be finite");
    uint32_t font_id = 0u;
    if (!lua_isnoneornil(vm, 8)) {
        const double id = luaL_checknumber(vm, 8);
        if (!std::isfinite(id) || std::trunc(id) != id || id < 0.0 || id > 4294967295.0)
            luaL_argerror(vm, 8, "draw_text font_id must be a non-negative integer");
        font_id = static_cast<uint32_t>(id);
    }
    if (font_id != 0u &&
        ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, draw_text_ex),
                      sizeof(bridge.draw_text_ex)) &&
        bridge.draw_text_ex != nullptr) {
        bridge.draw_text_ex(bridge.ctx, x, y, text, r, g, b, a, font_id);
    } else if (bridge.draw_text) {
        bridge.draw_text(bridge.ctx, x, y, text, r, g, b, a);
    }
    return 0;
}

int Script::ui_draw_line(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "draw_line");
    const float x1 = check_finite_float(vm, 1, "draw_line x1 must be finite");
    const float y1 = check_finite_float(vm, 2, "draw_line y1 must be finite");
    const float x2 = check_finite_float(vm, 3, "draw_line x2 must be finite");
    const float y2 = check_finite_float(vm, 4, "draw_line y2 must be finite");
    const float r = check_finite_float(vm, 5, "draw_line r must be finite");
    const float g = check_finite_float(vm, 6, "draw_line g must be finite");
    const float b = check_finite_float(vm, 7, "draw_line b must be finite");
    const float a = check_finite_float(vm, 8, "draw_line a must be finite");
    const float thickness = opt_finite_float(vm, 9, 1.0f, "draw_line thickness must be finite");
    if (bridge.draw_line)
        bridge.draw_line(bridge.ctx, x1, y1, x2, y2, r, g, b, a, thickness);
    return 0;
}

int Script::ui_draw_image(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "draw_image");
    std::size_t length = 0;
    const char* path = luaL_checklstring(vm, 1, &length);
    if (length == 0 || length > 1024)
        luaL_errorL(vm, "draw_image path must be 1 to 1024 bytes");
    if (std::memchr(path, '\0', length) != nullptr)
        luaL_errorL(vm, "draw_image path must not contain NUL bytes");
    const std::string_view path_view(path, length);
    std::string resolved_path;
    if (self.package() && path_view.starts_with("@/")) {
        const auto asset = self.package_asset(path_view);
        if (!asset) {
            // A package path that leaves the package draws nothing; the
            // declared Boolean result still tells the caller so.
            lua_pushboolean(vm, 0);
            return 1;
        }
        const std::u8string utf8 = asset->u8string();
        resolved_path.assign(reinterpret_cast<const char*>(utf8.data()), utf8.size());
        path = resolved_path.c_str();
    }
    const float x = check_finite_float(vm, 2, "draw_image x must be finite");
    const float y = check_finite_float(vm, 3, "draw_image y must be finite");
    const float w = check_finite_float(vm, 4, "draw_image w must be finite");
    const float h = check_finite_float(vm, 5, "draw_image h must be finite");
    const float r = check_finite_float(vm, 6, "draw_image r must be finite");
    const float g = check_finite_float(vm, 7, "draw_image g must be finite");
    const float b = check_finite_float(vm, 8, "draw_image b must be finite");
    const float a = check_finite_float(vm, 9, "draw_image a must be finite");
    const bool drawn = (bridge.draw_image != nullptr) &&
        bridge.draw_image(bridge.ctx, path, x, y, w, h, r, g, b, a) != 0;
    lua_pushboolean(vm, drawn ? 1 : 0);
    return 1;
}

bool Script::report(lua_State* vm, std::string_view phase)
{
    host_.log(VISE_LOG_ERROR, phase);
    bool traced = false;
    if (allocation_denied_) {
        last_error_ = memory_budget_message();
        host_.log(VISE_LOG_ERROR, last_error_);
    } else if (lua_type(vm, -1) == LUA_TSTRING) {
        std::size_t length = 0;
        const char* text = lua_tolstring(vm, -1, &length);
        const std::string_view message(text, length);
        last_error_.assign(message.data(), std::min(length, kDevEvalMaxErrorBytes));
        host_.log(VISE_LOG_ERROR, message.substr(0, std::min(length, log_length)));
        if (!budget_trace_.empty() &&
            message.find(budget_exceeded_message) != std::string_view::npos) {
            host_.log(VISE_LOG_ERROR, "a callback ran past " + std::to_string(interrupt_limit) +
                                          " steps; split long work across ticks with "
                                          "vise.wait(0) or vise.timer.after");
            log_trace(budget_trace_);
            traced = true;
        }
    } else {
        last_error_.assign(phase.data(), std::min(phase.size(), kDevEvalMaxErrorBytes));
    }
    budget_trace_.clear();
    return traced;
}

void Script::log_trace(std::string_view trace)
{
    while (!trace.empty()) {
        const std::size_t end = std::min(trace.find('\n'), trace.size());
        if (end > 0)
            host_.log(VISE_LOG_ERROR, "  at " + std::string(trace.substr(0, end)));
        trace.remove_prefix(std::min(end + 1, trace.size()));
    }
}

void Script::publish_init_logs() const noexcept
{
    for (std::size_t i = 0; i < init_log_count_; ++i) {
        const auto& line = init_logs_[i];
        host_.log(VISE_LOG_INFO, std::string_view(line.text.data(), line.length));
    }
}

int Script::prepare_thread(lua_State* parent)
{
    auto& handler = *static_cast<Handler*>(lua_touserdata(parent, 1));
    auto* thread = lua_newthread(parent);
    handler.thread_ref = lua_ref(parent, -1);
    handler.thread = thread;
    lua_getref(thread, handler.function);
    return 0;
}

void Script::release_thread(Handler& handler)
{
    if (handler.thread_ref != LUA_NOREF)
        lua_unref(vm_.get(), handler.thread_ref);
    handler.thread_ref = LUA_NOREF;
    handler.thread = nullptr;
    handler.remaining = 0;
}

void Script::step(Handler& handler, double dt)
{
    if (handler.function == LUA_NOREF)
        return;
    if (handler.remaining > dt) {
        handler.remaining -= dt;
        return;
    }
    handler.remaining = 0;

    reset_execution();
    auto* parent = vm_.get();
    const bool starting = handler.thread == nullptr;
    if (starting && lua_cpcall(parent, prepare_thread, &handler) != LUA_OK) {
        report(parent, "Luau tick failed");
        lua_pop(parent, 1);
    } else {
        if (starting)
            lua_pushnumber(handler.thread, dt);

        current_ = &handler;
        const int status = lua_resume(handler.thread, parent, starting ? 1 : 0);
        current_ = nullptr;
        if (status == LUA_YIELD)
            return;
        if (status == LUA_OK) {
            release_thread(handler);
            return;
        }
        // A failed resume keeps the coroutine's frames, so the trace shows where it failed;
        // an over-budget handler has already logged the same trace.
        if (!report(handler.thread, "Luau tick failed"))
            log_trace(lua_debugtrace(handler.thread));
        if (chunk_.starts_with('@'))
            host_.log(VISE_LOG_ERROR, "on_tick handler stopped; edit and save " +
                                          chunk_.substr(1) + " to reload it");
        else
            host_.log(VISE_LOG_ERROR, "on_tick handler stopped until the script is reloaded");
    }

    release_thread(handler);
    lua_unref(parent, handler.function);
    handler.function = LUA_NOREF;
}

int Script::call_event_trampoline(lua_State* vm)
{
    const auto& ctx = *static_cast<const EventCallContext*>(lua_touserdata(vm, 1));
    lua_getref(vm, ctx.fn_ref);
    push_data_value(vm, *ctx.payload);
    lua_call(vm, 1, 0);
    return 0;
}

void Script::invoke_event_listener(int fn_ref, const vise::luau::DataValue& payload,
                                   bool allow_natives, bool same_script)
{
    if (!vm_ || fn_ref == LUA_NOREF)
        return;
    auto* vm = vm_.get();
    const int saved_top = lua_gettop(vm);
    const bool prev_in_tick_event = in_tick_event_;
    const unsigned prev_interrupts = interrupts_;
    const bool prev_alloc_denied = allocation_denied_;

    if (!same_script)
        reset_execution();
    in_tick_event_ = allow_natives;

    EventCallContext ctx{fn_ref, &payload};
    const int status = lua_cpcall(vm, call_event_trampoline, &ctx);

    in_tick_event_ = prev_in_tick_event;
    if (status != LUA_OK)
        report(vm, "Luau event handler failed");
    lua_settop(vm, saved_top);
    // Same-script listeners share the interrupt budget, but a caught error
    // must not leave allocation_denied_ set for the rest of the caller's tick.
    allocation_denied_ = prev_alloc_denied;
    if (!same_script)
        interrupts_ = prev_interrupts;
}

bool Script::invoke_timer_callback(int fn_ref)
{
    if (!vm_ || fn_ref == LUA_NOREF)
        return false;
    auto* vm = vm_.get();
    const int saved_top = lua_gettop(vm);
    const bool prev_in_tick_event = in_tick_event_;
    reset_execution();
    in_tick_event_ = true;

    lua_getref(vm, fn_ref);
    const int status = lua_pcall(vm, 0, 0, 0);

    in_tick_event_ = prev_in_tick_event;
    if (status != LUA_OK)
        report(vm, "Luau timer failed");
    lua_settop(vm, saved_top);
    allocation_denied_ = false;
    return status == LUA_OK;
}

void Script::tick_timers(double elapsed_ms)
{
    if (timers_.empty())
        return;

    struct IterateGuard {
        bool& flag;
        explicit IterateGuard(bool& f) noexcept : flag(f) { flag = true; }
        ~IterateGuard() noexcept { flag = false; }
    };

    IterateGuard guard(iterating_timers_);
    const std::size_t initial_count = timers_.size();
    std::array<uint64_t, max_timers_per_script> due_ids{};
    std::size_t due_count = 0;

    for (std::size_t i = 0; i < initial_count; ++i) {
        auto& timer = timers_[i];
        if (timer.cancelled || timer.fn_ref == LUA_NOREF)
            continue;
        timer.remaining_ms -= elapsed_ms;
        if (timer.remaining_ms <= 0.0 && due_count < due_ids.size())
            due_ids[due_count++] = timer.id;
    }

    for (std::size_t idx = 0; idx < due_count; ++idx) {
        const uint64_t id = due_ids[idx];
        int fn_ref = LUA_NOREF;
        bool repeating = false;
        for (auto& timer : timers_) {
            if (timer.id == id && !timer.cancelled && timer.fn_ref != LUA_NOREF) {
                fn_ref = timer.fn_ref;
                repeating = timer.repeating;
                if (repeating) {
                    timer.remaining_ms += timer.interval_ms;
                    if (timer.remaining_ms <= 0.0)
                        timer.remaining_ms = timer.interval_ms;
                } else {
                    timer.fn_ref = LUA_NOREF;
                    timer.cancelled = true;
                }
                break;
            }
        }
        if (fn_ref == LUA_NOREF)
            continue;

        const bool ok = invoke_timer_callback(fn_ref);
        if (!repeating) {
            if (vm_)
                lua_unref(vm_.get(), fn_ref);
        } else if (!ok) {
            for (auto& timer : timers_) {
                if (timer.id == id && !timer.cancelled && timer.fn_ref != LUA_NOREF) {
                    const int ref = timer.fn_ref;
                    timer.fn_ref = LUA_NOREF;
                    timer.cancelled = true;
                    if (vm_)
                        lua_unref(vm_.get(), ref);
                    break;
                }
            }
        }
    }

    compact_timers();
}

int Script::hot_keep(lua_State* vm)
{
    auto& self = script(vm);
    const bool clear = lua_isnoneornil(vm, 1);
    if (!clear)
        luaL_checktype(vm, 1, LUA_TFUNCTION);
    if (self.hot_keep_fn_ != LUA_NOREF)
        lua_unref(vm, std::exchange(self.hot_keep_fn_, LUA_NOREF));
    if (!clear)
        self.hot_keep_fn_ = lua_ref(vm, 1);
    return 0;
}

int Script::hot_take(lua_State* vm)
{
    auto& self = script(vm);
    // Only the version being loaded has incoming state, and only until it is taken.
    const auto state = std::move(self.hot_incoming_);
    if (!state || !self.loading_)
        lua_pushnil(vm);
    else
        state->push(vm);
    return 1;
}

struct HotKeepContext {
    int fn_ref = LUA_NOREF;
    vise::luau::HotState* state = nullptr;
    std::string error;
};

int Script::call_hot_keep_trampoline(lua_State* vm)
{
    auto& ctx = *static_cast<HotKeepContext*>(lua_touserdata(vm, 1));
    lua_getref(vm, ctx.fn_ref);
    lua_call(vm, 0, 1);
    ctx.state->capture(vm, -1, ctx.error);
    return 0;
}

std::unique_ptr<vise::luau::HotState> Script::capture_hot_state()
{
    if (!vm_ || loading_ || unloading_ || hot_keep_fn_ == LUA_NOREF)
        return nullptr;
    auto* vm = vm_.get();
    const int saved_top = lua_gettop(vm);
    const bool prev_in_tick_event = in_tick_event_;
    const unsigned prev_interrupts = interrupts_;
    const bool prev_alloc_denied = allocation_denied_;
    reset_execution();
    // The keep function only reads state: no natives, as in UI callbacks.
    in_tick_event_ = false;

    auto state = std::make_unique<vise::luau::HotState>();
    HotKeepContext ctx{hot_keep_fn_, state.get(), {}};
    const int status = lua_cpcall(vm, call_hot_keep_trampoline, &ctx);
    if (status != LUA_OK) {
        report(vm, "Luau hot state not kept");
        state.reset();
    } else if (!ctx.error.empty()) {
        host_.log(VISE_LOG_ERROR, "Luau hot state not kept");
        host_.log(VISE_LOG_ERROR, ctx.error);
        state.reset();
    }
    in_tick_event_ = prev_in_tick_event;
    lua_settop(vm, saved_top);
    interrupts_ = prev_interrupts;
    allocation_denied_ = prev_alloc_denied;
    return state;
}

int Script::call_unload_trampoline(lua_State* vm)
{
    const auto& ctx = *static_cast<const UnloadCallContext*>(lua_touserdata(vm, 1));
    lua_getref(vm, ctx.fn_ref);
    lua_pushlstring(vm, ctx.reason.data(), ctx.reason.size());
    lua_call(vm, 1, 0);
    return 0;
}

void Script::unload(UnloadReason reason)
{
    // A script that never finished initializing was never running: nothing to clean up.
    if (!vm_ || loading_ || unloading_)
        return;
    unloading_ = true;
    if (reason != UnloadReason::reload)
        menus_.release(chunk_, host_);

    std::string_view reason_name = "shutdown";
    if (reason == UnloadReason::reload)
        reason_name = "reload";
    else if (reason == UnloadReason::removed)
        reason_name = "removed";

    // On a reload in a watched folder the next version has already loaded the storage file
    // into its own copy. A write from here would be overwritten by that copy's next write,
    // so refuse it instead of losing it silently. A file that failed to load stays frozen.
    storage_frozen_ = storage_frozen_ ||
                      (reason == UnloadReason::reload && owned_storage_ &&
                       storage_ == &*owned_storage_ && owned_storage_->disk_backed());

    auto* vm = vm_.get();
    const bool prev_in_tick_event = in_tick_event_;
    in_tick_event_ = reason != UnloadReason::shutdown;
    tick_log_count_ = 0;

    // Newest first, like deferred cleanup: later registrations may depend on earlier ones.
    for (std::size_t i = unload_handler_count_; i-- > 0;) {
        const int fn_ref = std::exchange(unload_handlers_[i], LUA_NOREF);
        if (fn_ref == LUA_NOREF)
            continue;
        reset_execution();
        const int saved_top = lua_gettop(vm);
        UnloadCallContext ctx{fn_ref, reason_name};
        if (lua_cpcall(vm, call_unload_trampoline, &ctx) != LUA_OK)
            report(vm, "Luau unload failed");
        lua_settop(vm, saved_top);
        lua_unref(vm, fn_ref);
    }
    unload_handler_count_ = 0;
    release_gameui_entries();
    release_owned_subtitles(false);
    release_texture_sets();
    release_spawn_entries();
    release_gameui_map_styles();
    release_gameui_map_sprites();
    release_gameui_map_rows();

    // The cleanup is done, but the VM lives until every script leaving in this pass has
    // unloaded. Stop listening now, so an event a later script emits from its own handler
    // cannot restart work here that nothing would clean up.
    if (event_bus_)
        event_bus_->unsubscribe_owner(this);

    in_tick_event_ = prev_in_tick_event;
    if (!storage_frozen_ && storage_ && !storage_->flush())
        host_.log(VISE_LOG_ERROR, "Luau storage flush failed on unload");
    release_owned_canvases();
    release_anim_resources();
    release_pose_overrides();
    release_shop_entries();
    release_modshop_entries();
    release_durability_entries();
    release_timecycle_entries();
    release_weapon_tuning_entries();
    stop_script_audio();
    vise::luau::engine_audio_release(this, host_, engine_audio_);
    vise::luau::spatial_stop_all(this);
}

void Script::report_dropped_logs() noexcept
{
    if (dropped_logs_ == 0)
        return;
    std::string_view name = chunk_;
    if (!name.empty() && (name.front() == '@' || name.front() == '='))
        name.remove_prefix(1);
    char message[256];
    const int written = std::snprintf(
        message, sizeof(message),
        "%.*s%svise.log dropped %zu line%s: a script may log %zu lines per tick (and %zu while loading, %zu per UI frame)",
        static_cast<int>(std::min<std::size_t>(name.size(), 96)), name.data(), name.empty() ? "" : ": ",
        dropped_logs_, dropped_logs_ == 1 ? "" : "s", log_limit, init_logs_.size(), log_limit);
    dropped_logs_ = 0;
    if (written > 0)
        host_.log(VISE_LOG_WARN,
                  std::string_view(message, std::min(static_cast<std::size_t>(written), sizeof(message) - 1)));
}

void Script::tick(double dt)
{
    const auto perf_start = std::chrono::steady_clock::now();
    report_dropped_logs();
    tick_log_count_ = 0;
    keep_heap_room();
    if (input_watch_count_ > 0) {
        for (std::size_t vk = 0; vk < input_watched_.size(); ++vk) {
            if (input_watched_[vk] != 0u) {
                input_prev_[vk] = input_curr_[vk];
                input_curr_[vk] =
                    vise::luau::is_virtual_key_down_foreground(static_cast<int>(vk)) ? 1u : 0u;
            }
        }
    }
    if (pad_watched_) {
        pad_prev_ = pad_curr_;
        pad_curr_ = vise::luau::current_pad_state().buttons;
    }
    const double elapsed = std::isfinite(dt) && dt > 0 ? dt : 0;
    vise::luau::anim::pump_pending_plays(host_, anim_resources_, elapsed);
    tick_timers(elapsed * 1000.0);
    pump_gameui_settings();
    for (std::size_t i = 0; i < handler_count_; ++i)
        step(handlers_[i], elapsed);
    vise::luau::engine_audio_tick(this, host_, engine_audio_);
    const auto perf_end = std::chrono::steady_clock::now();
    const double elapsed_ms =
        std::chrono::duration<double, std::milli>(perf_end - perf_start).count();
    if (std::isfinite(elapsed_ms) && elapsed_ms >= 0.0) {
        ++perf_ticks_;
        perf_last_ms_ = elapsed_ms;
        perf_total_ms_ += elapsed_ms;
        if (elapsed_ms > perf_max_ms_)
            perf_max_ms_ = elapsed_ms;
    }
}

void Script::pump_gameui_settings()
{
    if (gameui_setting_rows_.empty())
        return;
    auto* vm = vm_.get();
    const auto* bridge = gameui_bridge(vm);
    if (!bridge || !bridge->settings_row_poll)
        return;
    // A handler can remove itself, close a section or append rows. Removals
    // invalidate refs in place until the pass ends. Never retain a vector
    // reference across a callback, even when it reports an error.
    const auto count = gameui_setting_rows_.size();
    for (std::size_t i = 0; i < count; ++i) {
        const auto entry = gameui_setting_rows_[i];
        if (entry.callback == LUA_NOREF)
            continue;
        int32_t value = 0;
        int32_t changed = 0;
        const auto status = bridge->settings_row_poll(bridge->ctx, entry.id, &value, &changed);
        if (status == VISE_ERR_NOT_FOUND) {
            lua_unref(vm, entry.callback);
            gameui_setting_rows_[i].callback = LUA_NOREF;
        }
        if (status != VISE_OK || !changed)
            continue;
        const int saved_top = lua_gettop(vm);
        reset_execution();
        lua_getref(vm, entry.callback);
        lua_pushboolean(vm, value != 0);
        const bool previous = std::exchange(in_tick_event_, true);
        const int result = lua_pcall(vm, 1, 0, 0);
        in_tick_event_ = previous;
        if (result != LUA_OK) {
            report(vm, "settings row callback failed");
            auto& ref = gameui_setting_rows_[i].callback;
            if (ref != LUA_NOREF)
                lua_unref(vm, std::exchange(ref, LUA_NOREF));
        }
        lua_settop(vm, saved_top);
    }
    std::erase_if(gameui_setting_rows_, [](const auto& entry) { return entry.callback == LUA_NOREF; });
}

void Script::release_owned_canvases() noexcept
{
    if (owned_canvases_.empty())
        return;
    const vise_luau_ui_bridge_v1* bridge = bound_ui_bridge();
    if (bridge != nullptr &&
        ui_bridge_has(*bridge, offsetof(vise_luau_ui_bridge_v1, destroy_canvas),
                      sizeof(bridge->destroy_canvas)) &&
        bridge->destroy_canvas != nullptr) {
        for (uint32_t id : owned_canvases_)
            bridge->destroy_canvas(bridge->ctx, id);
    }
    owned_canvases_.clear();
}

void Script::run_ui_handler(int& handler_ref, const vise_luau_ui_bridge_v1& bridge)
{
    if (handler_ref == LUA_NOREF)
        return;

    reset_execution();
    auto* vm = vm_.get();
    const int saved_top = lua_gettop(vm);
    ui_bridge_active_ = &bridge;
    color_stack_depth_ = 0;
    color_stack_floor_ = 0;
    font_stack_depth_ = 0;
    font_stack_floor_ = 0;
    clip_stack_depth_ = 0;
    clip_stack_floor_ = 0;

    lua_getref(vm, handler_ref);
    const int status = lua_pcall(vm, 0, 0, 0);

    if (color_stack_depth_ > 0 && bridge.pop_color)
        bridge.pop_color(bridge.ctx, color_stack_depth_);
    color_stack_depth_ = 0;
    color_stack_floor_ = 0;
    if (font_stack_depth_ > 0 &&
        ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, pop_font), sizeof(bridge.pop_font)) &&
        bridge.pop_font != nullptr) {
        for (int i = 0; i < font_stack_depth_; ++i)
            bridge.pop_font(bridge.ctx);
    }
    font_stack_depth_ = 0;
    font_stack_floor_ = 0;
    if (clip_stack_depth_ > 0 &&
        ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, pop_clip_rect),
                      sizeof(bridge.pop_clip_rect)) &&
        bridge.pop_clip_rect != nullptr) {
        for (int i = 0; i < clip_stack_depth_; ++i)
            bridge.pop_clip_rect(bridge.ctx);
    }
    clip_stack_depth_ = 0;
    clip_stack_floor_ = 0;
    ui_bridge_active_ = nullptr;

    if (status != LUA_OK) {
        report(vm, "Luau UI failed");
        lua_unref(vm, handler_ref);
        handler_ref = LUA_NOREF;
    }
    lua_settop(vm, saved_top);
}

void Script::dispatch_ui(bool overlay_open, const vise_luau_ui_bridge_v1& bridge)
{
    ui_log_count_ = 0;
    if (overlay_open) {
        in_menu_handler_ = true;
        for (std::size_t i = 0; i < menu_handler_count_; ++i)
            run_ui_handler(menu_handlers_[i], bridge);
        in_menu_handler_ = false;
    }
    for (std::size_t i = 0; i < hud_handler_count_; ++i)
        run_ui_handler(hud_handlers_[i], bridge);
}

// Lock-free UI dispatch counters updated strictly under runtime_mutex whenever
// scripts load/unload/error or the UI bridge attaches/detaches. Allows DX12
// Present() -> VISE_LUAU_DISPATCH_UI() to return in <5 ns without taking
// runtime_mutex when no script has registered matching UI callbacks.
std::atomic<bool> g_ui_bridge_ready{false};
std::atomic<std::uint32_t> g_ui_handler_count{0u};
std::atomic<std::uint32_t> g_ui_hud_handler_count{0u};

struct Runtime {
    struct StatsSnapshot {
        double uptime_ms = 0.0;
        uint64_t ticks = 0;
        std::size_t scripts_loaded = 0;
        std::size_t active_listeners = 0;
        std::size_t active_timers = 0;
        std::size_t storage_keys = 0;
        double last_tick_us = 0.0;
        double max_tick_us = 0.0;
    };

    struct PerfScriptEntry {
        std::string name;
        Script::PerfStats stats{};
    };

    struct PerfSnapshot {
        uint64_t ticks = 0;
        double total_last_ms = 0.0;
        double total_avg_ms = 0.0;
        double total_max_ms = 0.0;
        std::vector<PerfScriptEntry> scripts;
    };

    explicit Runtime(const vise_host_api_v1* api) : host(api) {}

    static void VISE_CALL tick(void* userdata, double dt) noexcept;
    static void VISE_CALL on_anim_registered(void* userdata, vise_str_view_t name,
                                            vise_str_view_t payload_json) noexcept;
    static void VISE_CALL on_host_event(void* userdata, vise_str_view_t name,
                                        vise_str_view_t payload_json) noexcept;

    StatsSnapshot snapshot_stats(const Script* caller) const noexcept
    {
        StatsSnapshot out{};
        const auto now = std::chrono::steady_clock::now();
        const double elapsed_ms =
            std::chrono::duration<double, std::milli>(now - start_time).count();
        out.uptime_ms = (std::isfinite(elapsed_ms) && elapsed_ms > 0.0) ? elapsed_ms : 0.0;
        out.ticks = ticks;

        if (active) {
            ++out.scripts_loaded;
            out.active_timers += active->active_timer_count();
        }
        for (const auto& entry : watched) {
            if (entry.second.active) {
                ++out.scripts_loaded;
                out.active_timers += entry.second.active->active_timer_count();
            }
        }

        out.active_listeners = event_bus.active_listener_count();

        if (!directory) {
            out.storage_keys = caller && caller->is_loading() ? caller->storage_key_count()
                                                              : queued_storage.size();
        } else {
            const std::filesystem::path* caller_path =
                (caller && caller->is_loading()) ? caller->storage_path() : nullptr;
            bool caller_accounted = false;
            for (const auto& entry : watched) {
                if (!entry.second.active)
                    continue;
                const std::filesystem::path* entry_path = entry.second.active->storage_path();
                if (caller_path && !caller_path->empty() && entry_path &&
                    *caller_path == *entry_path) {
                    out.storage_keys += caller->storage_key_count();
                    caller_accounted = true;
                } else {
                    out.storage_keys += entry.second.active->storage_key_count();
                }
            }
            if (caller && caller->is_loading() && !caller_accounted)
                out.storage_keys += caller->storage_key_count();
        }

        out.last_tick_us = last_tick_us;
        out.max_tick_us = max_tick_us;
        return out;
    }

    double now_ms() const noexcept
    {
        const auto now = std::chrono::steady_clock::now();
        const double elapsed_ms =
            std::chrono::duration<double, std::milli>(now - start_time).count();
        return (std::isfinite(elapsed_ms) && elapsed_ms > 0.0) ? elapsed_ms : 0.0;
    }

    PerfSnapshot snapshot_perf() const
    {
        PerfSnapshot out{};
        out.ticks = perf_ticks;
        out.total_last_ms = perf_last_ms;
        out.total_avg_ms =
            perf_ticks > 0 ? (perf_total_ms / static_cast<double>(perf_ticks)) : 0.0;
        out.total_max_ms = perf_max_ms;

        if (active) {
            out.scripts.push_back(
                PerfScriptEntry{std::string(active->display_name()), active->perf_stats()});
        }
        for (const auto& entry : watched) {
            if (entry.second.active) {
                out.scripts.push_back(PerfScriptEntry{
                    std::string(entry.second.active->display_name()),
                    entry.second.active->perf_stats(),
                });
            }
        }
        std::sort(out.scripts.begin(), out.scripts.end(),
                  [](const PerfScriptEntry& a, const PerfScriptEntry& b) {
                      if (a.stats.avg_ms != b.stats.avg_ms)
                          return a.stats.avg_ms > b.stats.avg_ms;
                      return a.name < b.name;
                  });
        return out;
    }

    void reset_perf() noexcept
    {
        perf_ticks = 0;
        perf_last_ms = 0.0;
        perf_max_ms = 0.0;
        perf_total_ms = 0.0;
        if (active)
            active->reset_perf_stats();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->reset_perf_stats();
        }
    }

    void tick_locked(double dt) noexcept
    {
        const auto tick_start = std::chrono::steady_clock::now();
        ++ticks;
        try {
            if (directory) {
                // Looking up every required module on each poll takes 4 to 10 ms with many mods. It is only
                // needed after a change, and while something waits for a slot.
                const bool scripts_due = scripts_tree.due(directory->directory(), dt);
                const bool packages_due = packages && packages_tree.due(packages->directory(), dt);
                if (scripts_due || directory->unavailable() || !flat_slot_reported.empty())
                    poll_directory(dt);
                if (scripts_due || packages_due || !package_slot_reported.empty())
                    poll_packages(dt);
            } else if (pending) {
                auto source = std::move(*pending);
                pending.reset();
                if (replace(active, source, "=offline Luau", &queued_storage, std::nullopt, false,
                            nullptr, std::nullopt, &queued_last_error)) {
                    queued_source = std::move(source);
                    queued_last_error.clear();
                }
            }
            process_dev_reload_locked();
        } catch (const std::bad_alloc&) {
            host.log(VISE_LOG_ERROR, "Luau reload rejected: allocation failed");
        } catch (const std::filesystem::filesystem_error&) {
            host.log(VISE_LOG_ERROR, "Luau directory scan failed");
        }
        menus.tick_cmd_cache(dt);
        if (active && active->needs_tick())
            active->tick(dt);
        for (auto& entry : watched) {
            if (entry.second.active && entry.second.active->needs_tick())
                entry.second.active->tick(dt);
        }
        if (dev_eval_script && dev_eval_script->needs_tick())
            dev_eval_script->tick(dt);
        process_dev_evals_locked();
        follow_vehicle_shops_locked();
        const auto tick_end = std::chrono::steady_clock::now();
        const double elapsed_us =
            std::chrono::duration<double, std::micro>(tick_end - tick_start).count();
        if (std::isfinite(elapsed_us) && elapsed_us >= 0.0) {
            last_tick_us = elapsed_us;
            if (elapsed_us > max_tick_us)
                max_tick_us = elapsed_us;
            const double elapsed_ms = elapsed_us / 1000.0;
            ++perf_ticks;
            perf_last_ms = elapsed_ms;
            perf_total_ms += elapsed_ms;
            if (elapsed_ms > perf_max_ms)
                perf_max_ms = elapsed_ms;
        }
    }

    void sync_ui_handler_counts_locked() noexcept
    {
        std::size_t menu_total = 0u;
        std::size_t hud_total = 0u;
        if (active) {
            menu_total += active->live_menu_handler_count();
            hud_total += active->live_hud_handler_count();
        }
        for (const auto& entry : watched) {
            if (entry.second.active) {
                menu_total += entry.second.active->live_menu_handler_count();
                hud_total += entry.second.active->live_hud_handler_count();
            }
        }
        g_ui_hud_handler_count.store(static_cast<std::uint32_t>(hud_total),
                                     std::memory_order_release);
        g_ui_handler_count.store(static_cast<std::uint32_t>(menu_total + hud_total),
                                 std::memory_order_release);
    }

    // VISE sends this event only while a plugin subscribes to it by name. The
    // scripts get it through the "*" subscription, like any other.
    void follow_vehicle_shops_locked() noexcept
    {
        constexpr std::string_view event = "vise:vehicle_shop";
        const bool wanted = event_bus.has_active_listener(event);
        if (wanted == (vise_handle_valid(vehicle_shop_handle) != 0))
            return;
        if (wanted) {
            const auto now = std::chrono::steady_clock::now();
            if (now < vehicle_shop_retry)
                return;
            const auto ignore = [](void*, vise_str_view_t, vise_str_view_t) noexcept {};
            if (host.subscribe_event(event, ignore, this, &vehicle_shop_handle) == VISE_OK)
                return;
            vehicle_shop_retry = now + std::chrono::seconds(10); // VISE logs each refusal
        } else {
            (void)host.unsubscribe_event(vehicle_shop_handle);
        }
        vehicle_shop_handle = {};
    }

    void dispatch_ui_locked(bool overlay_open) noexcept
    {
        if (!ui_bridge)
            return;
        const vise_luau_ui_bridge_v1 bridge = *ui_bridge;
        if (active)
            active->dispatch_ui(overlay_open, bridge);
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->dispatch_ui(overlay_open, bridge);
        }
        sync_ui_handler_counts_locked();
    }

    bool replace(std::unique_ptr<Script>& script, const std::string& source, const char* chunk,
                 vise::luau::ScriptStorage* shared_storage,
                 std::optional<std::filesystem::path> owned_storage_path,
                 bool storage_path_rejected, ModuleVersions* candidate_modules = nullptr,
                 std::optional<vise::luau::PackageInfo> package = std::nullopt,
                 std::string* out_error = nullptr)
    {
        auto candidate = std::make_unique<Script>(
            host, this, menus, &ui_bridge, &event_bus, shared_storage, std::move(owned_storage_path),
            storage_path_rejected, limits.max_storage_bytes, directory.has_value(),
            limits.max_memory_bytes, std::move(package));
        // Ask the running version for its state first: the candidate's top level may take it.
        if (script)
            candidate->set_hot_state(script->capture_hot_state());
        struct CandidateRollbackGuard {
            Script* candidate_ptr = nullptr;
            Script* running_ptr = nullptr;
            ~CandidateRollbackGuard() noexcept
            {
                if (!candidate_ptr)
                    return;
                candidate_ptr->set_replacing_script(nullptr);
                candidate_ptr->rollback_core_overrides(running_ptr);
                candidate_ptr->set_hot_state(nullptr);
                candidate_ptr->release_gameui_map_rows(running_ptr);
                if (running_ptr)
                    running_ptr->inherit_gameui_map_rows(*candidate_ptr);
                candidate_ptr->discard_gameui_map_styles(running_ptr);
                candidate_ptr->discard_gameui_map_sprites(running_ptr);
            }
        } rollback_guard{candidate.get(), script.get()};
        // Drain the outgoing writer before the candidate reads or replaces its file.
        if (script && script->storage_path() && !script->flush_storage()) {
            constexpr auto error = "Luau reload rejected: storage flush failed";
            host.log(VISE_LOG_ERROR, error);
            if (out_error)
                *out_error = error;
            return false;
        }
        candidate->set_replacing_script(script.get());
        const bool loaded = candidate->load(source, chunk);
        candidate->set_replacing_script(nullptr);
        candidate->set_hot_state(nullptr);
        if (!loaded) {
            // CandidateRollbackGuard restores the running VM's rows, styles and
            // sprites on return and during stack unwinding if the copy below throws.
            if (candidate_modules)
                *candidate_modules = candidate->dependencies;
            if (out_error) {
                *out_error = candidate->last_error().empty() ? "Luau reload rejected"
                                                             : candidate->last_error();
            }
            return false;
        }
        // Prepare the dependency snapshot while rollback is still armed: an
        // allocation failure here must still restore rows/styles/sprites.
        if (candidate_modules)
            *candidate_modules = candidate->dependencies;
        if (out_error)
            out_error->clear();
        rollback_guard.candidate_ptr = nullptr;
        candidate->commit_modshop_and_durability();
        candidate->publish_gameui_map_sprite_swaps();

        // The candidate initialized, so the running version is going away: let it clean up
        // while its VM, timers and event subscriptions are still intact.
        if (script) {
            script->unload(Script::UnloadReason::reload);
            candidate->inherit_gameui_map_rows(*script);
        }

        // Destroy the prior VM first so its event subscriptions are unregistered
        // before activating the replacement and flushing queued init events.
        script.reset();
        script = std::move(candidate);
        script->activate();
        script->publish_init_logs();
        sync_ui_handler_counts_locked();
        return true;
    }

    void poll_directory(double dt, bool force_reload = false, std::size_t* reloaded_out = nullptr)
    {
        const bool was_unavailable = directory->unavailable();
        bool need_unchanged = force_reload || !flat_slot_reported.empty();
        if (!need_unchanged) {
            for (const auto& entry : watched) {
                if (entry.second.package)
                    continue;
                if ((entry.second.active && !entry.second.active->dependencies.empty()) ||
                    !entry.second.rejected_modules.empty() ||
                    !entry.second.pending_modules.empty()) {
                    need_unchanged = true;
                    break;
                }
            }
        }
        const auto* sources =
            directory->poll(force_reload ? 1.0 : dt, need_unchanged, force_reload);
        if (force_reload && !sources && !directory->unavailable())
            sources = directory->poll(1.0, true, true);
        if (!was_unavailable && directory->unavailable())
            report_directory_unavailable();
        if (!sources) {
            if (directory->unavailable())
                module_fingerprints.clear();
            return;
        }

        // A file over the source limit is not in `sources`. Treat it like an edit that fails
        // to load: the version that is running keeps running. A kept version gives its slot
        // only after a loadable replacement actually initializes (enforce_slot_limit).
        const auto& oversized = directory->oversized();
        for (auto& entry : watched) {
            if (entry.second.package || !entry.second.active || sources->contains(entry.first))
                continue;
            if (oversized.contains(entry.first))
                continue;
            entry.second.active->unload(Script::UnloadReason::removed);
        }
        std::erase_if(watched, [&](const auto& entry) {
            if (entry.second.package)
                return false;
            if (sources->contains(entry.first))
                return false;
            return !(entry.second.active && oversized.contains(entry.first));
        });
        // Resolve shared dependencies once per poll. Keep failed candidates separate
        // so fixing a newly introduced import retries the edit without losing the live VM.
        ModuleVersions current;
        ModuleFolderChecks folder_checks;
        std::string buffer;
        for (const auto& [name, source] : *sources) {
            auto& entry = watched[name];
            const bool running = entry.loaded_source == source;
            const bool rejected_edit = entry.rejected_source == source;
            if (!force_reload && (running || rejected_edit)) {
                auto version_for = [&](const std::string& key) {
                    auto [it, inserted] = current.try_emplace(key);
                    if (inserted)
                        it->second = module_version_cached(directory->directory(), key,
                                                           limits.max_source_bytes, buffer,
                                                           force_reload, module_fingerprints,
                                                           &folder_checks);
                    return it->second;
                };
                auto matches = [&](const ModuleVersions& dependencies) {
                    for (const auto& [key, version] : dependencies) {
                        if (version_for(key) != version)
                            return false;
                    }
                    return true;
                };
                if (running && matches(entry.active->dependencies)) {
                    entry.rejected_source.reset();
                    entry.rejected_modules.clear();
                    entry.pending_modules.clear();
                    continue;
                }
                if (rejected_edit && matches(entry.rejected_modules)) {
                    entry.pending_modules.clear();
                    continue;
                }
                // Only edits need a private snapshot for the second poll.
                ModuleVersions observed;
                auto remember = [&](const ModuleVersions& dependencies) {
                    for (const auto& dependency : dependencies)
                        observed.emplace(dependency.first, version_for(dependency.first));
                };
                if (running)
                    remember(entry.active->dependencies);
                if (rejected_edit)
                    remember(entry.rejected_modules);
                if (entry.pending_modules != observed) {
                    entry.pending_modules = std::move(observed);
                    continue;
                }
            }
            entry.pending_modules.clear();

            // One flat script occupies one max_scripts slot, shared with package entries.
            // Kept oversized versions are only retired after a replacement initializes.
            if (!entry.active &&
                active_script_count() - oversized_active_count() >= limits.max_scripts) {
                if (flat_slot_reported.insert(flat_shadow_key(name)).second) {
                    host.log(VISE_LOG_WARN,
                             "Luau script '" + std::string(name.begin(), name.end()) +
                                 "' not loaded: max_scripts = " +
                                 std::to_string(limits.max_scripts) +
                                 " is already in use by flat scripts and packages");
                }
                continue;
            }

            std::string candidate_source = source;
            const std::string chunk = "@" + std::string(name.begin(), name.end());
            const auto stem_u8 = std::filesystem::path(name).stem().u8string();
            const std::string stem(stem_u8.begin(), stem_u8.end());
            auto storage_path = vise::luau::resolve_storage_path(directory->directory(), stem);
            const bool rejected = !storage_path.has_value();
            if (replace(entry.active, source, chunk.c_str(), nullptr, std::move(storage_path),
                        rejected, &entry.rejected_modules, std::nullopt, &entry.last_error)) {
                flat_slot_reported.erase(flat_shadow_key(name));
                enforce_slot_limit();
                entry.rejected_modules.clear();
                entry.loaded_source = std::move(candidate_source);
                entry.rejected_source.reset();
                entry.last_error.clear();
                if (reloaded_out)
                    ++(*reloaded_out);
            } else {
                entry.rejected_source = std::move(candidate_source);
            }
        }
        std::set<std::string> live_modules;
        for (const auto& entry : watched) {
            if (entry.second.active) {
                for (const auto& dep : entry.second.active->dependencies)
                    live_modules.insert(dep.first);
            }
            for (const auto& dep : entry.second.rejected_modules)
                live_modules.insert(dep.first);
            for (const auto& dep : entry.second.rejected_shared)
                live_modules.insert(dep.first);
        }
        std::erase_if(module_fingerprints, [&](const auto& item) {
            return !live_modules.contains(item.first);
        });
        // Blocked flat names that disappear stop being reported so a later refusal warns again.
        std::set<std::u8string> source_keys;
        for (const auto& [name, source] : *sources)
            source_keys.insert(flat_shadow_key(name));
        std::erase_if(flat_slot_reported, [&source_keys](const std::u8string& key) {
            return !source_keys.contains(key);
        });
        report_oversized(oversized);
        sync_ui_handler_counts_locked();
        directory->accept();
    }

    bool force_reload_locked(std::size_t& reloaded_out, std::string& message_out) noexcept
    {
        reloaded_out = 0u;
        if (dev_eval_script) {
            dev_eval_script->unload(Script::UnloadReason::reload);
            dev_eval_script.reset();
        }
        try {
            if (directory) {
                poll_directory(1.0, true, &reloaded_out);
                if (directory->unavailable()) {
                    message_out = "watched scripts directory is unavailable";
                    return false;
                }
                message_out = "reloaded " + std::to_string(reloaded_out) + " script(s)";
                return true;
            }
            if (pending) {
                auto source = std::move(*pending);
                pending.reset();
                if (replace(active, source, "=offline Luau", &queued_storage, std::nullopt, false,
                            nullptr, std::nullopt, &queued_last_error)) {
                    queued_source = std::move(source);
                    queued_last_error.clear();
                    reloaded_out = 1u;
                    message_out = "reloaded 1 script";
                    return true;
                }
                message_out =
                    queued_last_error.empty() ? "script reload failed" : queued_last_error;
                return false;
            }
            if (active && !queued_source.empty()) {
                if (replace(active, queued_source, "=offline Luau", &queued_storage, std::nullopt,
                            false, nullptr, std::nullopt, &queued_last_error)) {
                    queued_last_error.clear();
                    reloaded_out = 1u;
                    message_out = "reloaded 1 script";
                    return true;
                }
                message_out =
                    queued_last_error.empty() ? "script reload failed" : queued_last_error;
                return false;
            }
            message_out = "no watched directory or active script";
            return true;
        } catch (const std::bad_alloc&) {
            message_out = "Luau reload rejected: allocation failed";
            return false;
        } catch (const std::filesystem::filesystem_error&) {
            message_out = "Luau directory scan failed";
            return false;
        }
    }

    void process_dev_reload_locked() noexcept
    {
        if (!dev_bridge)
            return;
        std::vector<std::shared_ptr<DevReloadJob>> pending_reloads;
        bool should_reload = false;
        dev_bridge->lock_state();
        should_reload = dev_bridge->force_reload_pending || !dev_bridge->reload_queue.empty();
        dev_bridge->force_reload_pending = false;
        pending_reloads.swap(dev_bridge->reload_queue);
        dev_bridge->unlock_state();

        if (!should_reload)
            return;

        std::size_t reloaded = 0u;
        std::string message;
        const bool ok = force_reload_locked(reloaded, message);

        if (!pending_reloads.empty()) {
            dev_bridge->lock_state();
            for (auto& job : pending_reloads) {
                if (!job)
                    continue;
                job->ok = ok;
                job->reloaded = reloaded;
                job->message = message;
                job->done = true;
            }
            dev_bridge->wake_all();
            dev_bridge->unlock_state();
        }
    }

    void process_dev_evals_locked() noexcept
    {
        if (!dev_bridge)
            return;
        std::vector<std::shared_ptr<DevEvalJob>> jobs;
        dev_bridge->lock_state();
        jobs.swap(dev_bridge->eval_queue);
        g_dev_eval_queued.store(0u, std::memory_order_release);
        dev_bridge->unlock_state();

        for (auto& job : jobs) {
            if (!job)
                continue;
            dev_bridge->lock_state();
            const bool cancelled = job->cancelled;
            dev_bridge->unlock_state();
            if (cancelled)
                continue;

            g_dev_eval_timeout_ms.store(job->timeout_ms, std::memory_order_release);
            g_dev_eval_started_ms.store(dev_steady_now_ms(), std::memory_order_release);
            g_dev_eval_active.store(1u, std::memory_order_release);
            const auto start = std::chrono::steady_clock::now();
            bool ok = false;
            std::string result_json = "null";
            std::vector<std::string> prints;
            std::string error;
            try {
                if (!dev_eval_script ||
                    dev_eval_script->memory_bytes() >= (limits.max_memory_bytes * 7u) / 8u) {
                    if (dev_eval_script) {
                        dev_eval_script->unload(Script::UnloadReason::reload);
                        dev_eval_script.reset();
                    }
                    dev_eval_script = std::make_unique<Script>(
                        host, this, menus, &ui_bridge, &event_bus, nullptr, std::nullopt, false,
                        limits.max_storage_bytes, directory.has_value(), limits.max_memory_bytes);
                }
                ok = dev_eval_script->dev_eval(job->code, result_json, prints, error);
            } catch (const std::bad_alloc&) {
                if (dev_eval_script) {
                    dev_eval_script->unload(Script::UnloadReason::reload);
                    dev_eval_script.reset();
                }
                ok = false;
                result_json = "null";
                error = "Luau evaluation out of memory";
            } catch (...) {
                ok = false;
                result_json = "null";
                error = "Luau evaluation threw an unexpected exception";
            }
            const auto end = std::chrono::steady_clock::now();
            const double elapsed_ms =
                std::chrono::duration<double, std::milli>(end - start).count();
            g_dev_eval_active.store(0u, std::memory_order_release);
            g_dev_eval_started_ms.store(0u, std::memory_order_release);
            g_dev_eval_timeout_ms.store(0u, std::memory_order_release);

            dev_bridge->lock_state();
            job->ok = ok;
            job->result_json = std::move(result_json);
            job->prints = std::move(prints);
            job->error = std::move(error);
            job->elapsed_ms = (std::isfinite(elapsed_ms) && elapsed_ms >= 0.0) ? elapsed_ms : 0.0;
            job->done = true;
            dev_bridge->wake_all();
            dev_bridge->unlock_state();
        }
    }

    std::string snapshot_dev_scripts_json() const
    {
        std::string out;
        out.reserve(256u);
        out.append("{\"ok\":true,\"scripts\":[");
        bool first = true;
        auto emit_entry = [&](std::string_view name, std::string_view path, bool is_active,
                              std::string_view last_err, std::size_t mem_bytes) {
            if (!first)
                out.push_back(',');
            first = false;
            out.append("{\"name\":");
            dev_json_append_string(out, name);
            out.append(",\"path\":");
            dev_json_append_string(out, path);
            out.append(",\"active\":");
            out.append(is_active ? "true" : "false");
            out.append(",\"last_error\":");
            dev_json_append_string(out, last_err, kDevEvalMaxErrorBytes);
            out.append(",\"memory_bytes\":");
            dev_json_append_uint64(out, static_cast<std::uint64_t>(mem_bytes));
            out.push_back('}');
        };

        if (directory) {
            for (const auto& [u8name, entry] : watched) {
                const std::string name(reinterpret_cast<const char*>(u8name.data()), u8name.size());
                const std::u8string full_u8 =
                    (directory->directory() / std::filesystem::path(u8name)).u8string();
                const std::string full_path(reinterpret_cast<const char*>(full_u8.data()),
                                            full_u8.size());
                const bool is_active = entry.active != nullptr;
                const std::string_view last_err =
                    !entry.last_error.empty()
                        ? std::string_view(entry.last_error)
                        : (entry.active ? std::string_view(entry.active->last_error())
                                        : std::string_view{});
                const std::size_t mem_bytes = entry.active ? entry.active->memory_bytes() : 0u;
                emit_entry(name, full_path, is_active, last_err, mem_bytes);
            }
            for (const auto& [u8name, kept] : oversized_reported) {
                (void)kept;
                if (watched.contains(u8name))
                    continue;
                const std::string name(reinterpret_cast<const char*>(u8name.data()), u8name.size());
                const std::u8string full_u8 =
                    (directory->directory() / std::filesystem::path(u8name)).u8string();
                const std::string full_path(reinterpret_cast<const char*>(full_u8.data()),
                                            full_u8.size());
                emit_entry(name, full_path, false, "exceeds max_source_bytes", 0u);
            }
        } else {
            if (active) {
                const std::string_view last_err =
                    !queued_last_error.empty() ? std::string_view(queued_last_error)
                                               : std::string_view(active->last_error());
                emit_entry(active->display_name(), "", true, last_err, active->memory_bytes());
            } else if (!queued_last_error.empty()) {
                emit_entry("=offline Luau", "", false, queued_last_error, 0u);
            }
        }

        out.append("]}");
        return out;
    }

    // One flat script or one package entry occupies exactly one max_scripts slot.
    std::size_t active_script_count() const noexcept
    {
        return active_flat_count() + active_package_count();
    }

    std::size_t active_flat_count() const noexcept
    {
        std::size_t count = active ? 1u : 0u;
        for (const auto& entry : watched) {
            if (!entry.second.package && entry.second.active)
                ++count;
        }
        return count;
    }

    std::size_t active_package_count() const noexcept
    {
        std::size_t count = 0u;
        for (const auto& entry : watched) {
            if (entry.second.package && entry.second.active)
                ++count;
        }
        return count;
    }

    // Active last-good versions kept past a source-limit edit. They hold a slot
    // only until a loadable replacement actually needs it.
    std::size_t oversized_active_count() const noexcept
    {
        std::size_t count = 0u;
        for (const auto& entry : watched) {
            if (!entry.second.active)
                continue;
            if (entry.second.package) {
                if (packages && packages->oversized().contains(entry.first))
                    ++count;
            } else if (directory && directory->oversized().contains(entry.first)) {
                ++count;
            }
        }
        return count;
    }

    bool retire_oversized_flat()
    {
        if (!directory)
            return false;
        const auto& oversized = directory->oversized();
        for (auto it = watched.begin(); it != watched.end(); ++it) {
            if (it->second.package || !it->second.active || !oversized.contains(it->first))
                continue;
            it->second.active->unload(Script::UnloadReason::removed);
            watched.erase(it);
            return true;
        }
        return false;
    }

    bool retire_oversized_package()
    {
        if (!packages)
            return false;
        const auto& oversized = packages->oversized();
        for (auto it = watched.begin(); it != watched.end(); ++it) {
            if (!it->second.package || !it->second.active || !oversized.contains(it->first))
                continue;
            it->second.active->unload(Script::UnloadReason::removed);
            watched.erase(it);
            return true;
        }
        return false;
    }

    void enforce_slot_limit()
    {
        while (active_script_count() > limits.max_scripts) {
            if (!retire_oversized_flat() && !retire_oversized_package())
                break;
        }
    }

    void report_package_oversized(const std::set<std::u8string>& oversized)
    {
        std::erase_if(package_oversized_reported, [&oversized](const auto& entry) {
            return !oversized.contains(entry.first);
        });
        for (const auto& key : oversized) {
            const auto running = watched.find(key);
            const bool has_version = running != watched.end() && running->second.active;
            const bool kept = has_version;
            const auto reported = package_oversized_reported.find(key);
            const bool first_report = reported == package_oversized_reported.end();
            if (!first_report && !(reported->second && !kept))
                continue;

            std::string line = "Luau package ";
            if (first_report && !has_version)
                line += "not loaded: ";
            else if (kept)
                line += "not reloaded: ";
            else
                line += "unloaded: ";
            line.append(key.begin(), key.end());
            line += " is over the " + std::to_string(packages->max_source_bytes()) +
                    "-byte source limit";
            if (kept)
                line += "; its last working version keeps running";
            line += " (raise max_source_bytes in vise.ini or move code into modules)";
            host.log(VISE_LOG_WARN, line);
            package_oversized_reported.insert_or_assign(key, kept);
        }
    }

    void poll_packages(double dt)
    {
        if (!packages)
            return;
        const auto* snapshot = packages->poll(dt, true);
        if (!snapshot)
            return;

        const auto& oversized = packages->oversized();

        auto shared_dependencies = [](const ModuleVersions& deps) {
            ModuleVersions shared;
            for (const auto& [key, version] : deps) {
                if (!std::string_view(key).starts_with("@/"))
                    shared.emplace(key, version);
            }
            return shared;
        };
        std::string shared_buffer;
        // Several packages may import the same shared module: cache its
        // fingerprint for the duration of this poll only.
        ModuleVersions shared_current;
        ModuleFolderChecks shared_folder_checks;
        auto shared_version = [&](const std::string& key) {
            auto [it, inserted] = shared_current.try_emplace(key);
            if (inserted) {
                // Settled shared modules reuse the fingerprint. Opening every
                // import on the 250 ms poll is a script-thread stall.
                it->second = module_version_cached(directory->directory(), key,
                                                   limits.max_source_bytes, shared_buffer, false,
                                                   module_fingerprints, &shared_folder_checks);
            }
            return it->second;
        };
        auto shared_matches = [&](const ModuleVersions& deps) {
            for (const auto& [key, version] : deps) {
                if (shared_version(key) != version)
                    return false;
            }
            return true;
        };
        // require() compiles the bytes it read, which can differ from the
        // watcher's earlier read. Record the compiled version for package-local
        // modules so a later edit is not lost; shared modules are tracked
        // separately through the live dependency set.
        auto compiled_module_versions = [](const ModuleVersions& watched_modules,
                                           const ModuleVersions& dependencies) {
            ModuleVersions merged = watched_modules;
            for (const auto& [key, version] : dependencies) {
                std::string_view name(key);
                if (!name.starts_with("@/") || !version)
                    continue;
                const std::string local(name.substr(2u));
                for (auto& [watched_key, watched_version] : merged) {
                    if (!same_module_identity(watched_key, local))
                        continue;
                    watched_version = version;
                    break;
                }
            }
            return merged;
        };

        std::set<std::u8string> present;
        for (const auto& item : snapshot->scripts)
            present.insert(vise::luau::PackageWatch::identity(item.package));
        // Slot refusals for candidates that have disappeared no longer apply.
        std::erase_if(package_slot_reported, [&present](const std::u8string& key) {
            return !present.contains(key);
        });

        for (auto& entry : watched) {
            if (!entry.second.package || !entry.second.active)
                continue;
            if (present.contains(entry.first))
                continue;
            if (oversized.contains(entry.first))
                continue;
            entry.second.active->unload(Script::UnloadReason::removed);
        }
        std::erase_if(watched, [&](const auto& entry) {
            if (!entry.second.package)
                return false;
            if (present.contains(entry.first))
                return false;
            return !(entry.second.active && oversized.contains(entry.first));
        });

        for (const auto& item : snapshot->scripts) {
            const std::u8string key = vise::luau::PackageWatch::identity(item.package);
            auto& entry = watched[key];
            entry.package = item.package;
            // The watcher defers a package whose current files fail the caps or
            // cannot be scanned completely: keep the last working VM untouched.
            if (snapshot->cap_rejected.contains(key)) {
                entry.pending_shared.clear();
                entry.pending_rejected_shared.clear();
                continue;
            }
            const bool running = entry.active && entry.loaded_source == item.source;
            const bool rejected_edit = entry.rejected_source == item.source;
            // Shared modules can be first required from on_tick, after load, so
            // compare the live VM's dependency set, not a load-time copy.
            ModuleVersions live_shared;
            if (running)
                live_shared = shared_dependencies(entry.active->dependencies);
            if (running && entry.loaded_modules == item.modules && shared_matches(live_shared)) {
                entry.rejected_source.reset();
                entry.rejected_modules.clear();
                entry.rejected_shared.clear();
                entry.pending_modules.clear();
                entry.pending_shared.clear();
                entry.pending_rejected_shared.clear();
                continue;
            }
            if (rejected_edit && entry.rejected_modules == item.modules &&
                shared_matches(entry.rejected_shared)) {
                entry.pending_modules.clear();
                entry.pending_shared.clear();
                entry.pending_rejected_shared.clear();
                continue;
            }
            entry.pending_modules.clear();

            // A shared-module change needs the same second matching observation as
            // a flat consumer, for both the running VM and a rejected candidate
            // whose shared repair is being retried.
            if (running && entry.loaded_modules == item.modules) {
                ModuleVersions observed;
                for (const auto& [name, version] : live_shared)
                    observed.emplace(name, shared_version(name));
                if (entry.pending_shared != observed) {
                    entry.pending_shared = std::move(observed);
                    entry.pending_rejected_shared.clear();
                    continue;
                }
                entry.pending_shared.clear();
                entry.pending_rejected_shared.clear();
            } else if (rejected_edit && entry.rejected_modules == item.modules) {
                ModuleVersions observed;
                for (const auto& [name, version] : entry.rejected_shared)
                    observed.emplace(name, shared_version(name));
                if (entry.pending_rejected_shared != observed) {
                    entry.pending_rejected_shared = std::move(observed);
                    entry.pending_shared.clear();
                    continue;
                }
                entry.pending_rejected_shared.clear();
                entry.pending_shared.clear();
            } else {
                entry.pending_shared.clear();
                entry.pending_rejected_shared.clear();
            }

            if (!entry.active &&
                active_script_count() - oversized_active_count() >= limits.max_scripts) {
                if (package_slot_reported.insert(key).second) {
                    host.log(VISE_LOG_WARN,
                             "Luau package '" + item.package.id + "' not loaded: max_scripts = " +
                                 std::to_string(limits.max_scripts) +
                                 " is already in use by flat scripts and other packages");
                }
                continue;
            }

            std::string chunk = "@" + item.package.id + "/" + item.package.entry;
            auto storage_path =
                vise::luau::resolve_storage_path(directory->directory(), item.package.id);
            const bool rejected = !storage_path.has_value();
            ModuleVersions candidate_modules;
            if (replace(entry.active, item.source, chunk.c_str(), nullptr,
                        std::move(storage_path), rejected, &candidate_modules,
                        item.package)) {
                package_slot_reported.erase(key);
                enforce_slot_limit();
                entry.loaded_source = item.source;
                entry.loaded_modules = compiled_module_versions(item.modules, candidate_modules);
                entry.rejected_source.reset();
                entry.rejected_modules.clear();
                entry.rejected_shared.clear();
                entry.pending_shared.clear();
                entry.pending_rejected_shared.clear();
            } else {
                entry.rejected_source = item.source;
                entry.rejected_modules = compiled_module_versions(item.modules, candidate_modules);
                entry.rejected_shared = shared_dependencies(candidate_modules);
                entry.pending_shared.clear();
                entry.pending_rejected_shared.clear();
            }
        }
        report_package_oversized(oversized);
        sync_ui_handler_counts_locked();
        packages->accept();
    }

    // Scripts that are running keep running; new files and edits wait until the folder is usable.
    void report_directory_unavailable()
    {
        using Unavailable = vise::luau::DirectoryWatch::Unavailable;
        std::string line;
        switch (directory->unavailable_reason()) {
        case Unavailable::too_many_scripts:
            line = "Luau scripts folder has " + std::to_string(directory->scripts_found()) +
                   " .luau scripts, over max_scripts = " +
                   std::to_string(directory->max_scripts()) +
                   ", so new scripts and edits are not loaded; raise max_scripts under [luau] "
                   "in vise.ini (up to " + std::to_string(vise::luau::upper_max_scripts) +
                   ") or run 'vise-manage scripts disable <name> --target <game folder>'";
            break;
        case Unavailable::too_many_entries:
            line = "Luau scripts folder has more than " +
                   std::to_string(directory->entry_limit()) +
                   " entries, so new scripts and edits are not loaded; move files that are not "
                   "scripts out of it or raise max_scripts under [luau] in vise.ini (the folder "
                   "may hold 4 entries per script)";
            break;
        default:
            line = "Luau scripts folder is missing or unreadable, so new scripts and edits are "
                   "not loaded";
            break;
        }
        host.log(VISE_LOG_WARN, line);
    }

    // Says once per file why a script over the source limit is not (re)loaded, and once
    // more if the version kept for it has to be retired.
    void report_oversized(const vise::luau::DirectoryWatch::Names& oversized)
    {
        std::erase_if(oversized_reported, [&oversized](const auto& entry) {
            return !oversized.contains(entry.first);
        });
        for (const auto& name : oversized) {
            const auto running = watched.find(name);
            const bool has_version = running != watched.end() && running->second.active;
            const bool kept = has_version;
            const auto reported = oversized_reported.find(name);
            const bool first_report = reported == oversized_reported.end();
            if (!first_report && !(reported->second && !kept))
                continue;

            std::string line = "Luau script ";
            if (first_report && !has_version)
                line += "not loaded: ";
            else if (kept)
                line += "not reloaded: ";
            else
                line += "unloaded: ";
            line.append(name.begin(), name.end());
            line += " is over the " + std::to_string(directory->max_source_bytes()) +
                    "-byte source limit";
            if (kept)
                line += "; its last working version keeps running";
            else if (!first_report && reported->second)
                line += " and the folder is at its max_scripts limit";
            line += " (raise max_source_bytes in vise.ini or move code into require() modules)";
            host.log(VISE_LOG_WARN, line);
            oversized_reported.insert_or_assign(name, kept);
        }
    }

    void release_all_owned_canvases() noexcept
    {
        if (active)
            active->release_owned_canvases();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->release_owned_canvases();
        }
    }

    void release_gameui_resources() noexcept
    {
        if (active)
            active->detach_gameui();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->detach_gameui();
        }
    }

    void release_spawn_resources() noexcept
    {
        if (active)
            active->detach_spawn();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->detach_spawn();
        }
    }

    void release_pose_resources() noexcept
    {
        if (active)
            active->release_pose_overrides();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->release_pose_overrides();
        }
    }

    void release_shop_resources() noexcept
    {
        if (active)
            active->release_shop_entries();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->release_shop_entries();
        }
    }

    void release_modshop_resources() noexcept
    {
        if (active)
            active->release_modshop_entries();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->release_modshop_entries();
        }
    }

    void release_durability_resources() noexcept
    {
        if (active)
            active->release_durability_entries();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->release_durability_entries();
        }
    }

    void release_timecycle_resources() noexcept
    {
        if (active)
            active->release_timecycle_entries();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->release_timecycle_entries();
        }
    }

    void release_weapon_tuning_resources() noexcept
    {
        if (active)
            active->release_weapon_tuning_entries();
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->release_weapon_tuning_entries();
        }
    }

    std::optional<vise_modshop_api_v1> resolve_modshop_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        if (shutting_down)
            return std::nullopt;
        if (modshop_api.has_value())
            return modshop_api;
        const CoreGetApiFn getter = resolve_core_api_getter("vise_core_get_modshop_api_v1");
        if (!getter)
            return std::nullopt;
        vise_modshop_api_v1 local{};
        if (getter(&local, static_cast<uint32_t>(sizeof(local))) == 0)
            return std::nullopt;
        if (!modshop_api_usable(&local))
            return std::nullopt;
        modshop_api = local;
        return modshop_api;
    }

    std::optional<vise_modshop_api_v1> cached_modshop_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        return modshop_api;
    }

    std::optional<vise_vehicle_durability_api_v1> resolve_durability_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        if (shutting_down)
            return std::nullopt;
        if (durability_api.has_value())
            return durability_api;
        const CoreGetApiFn getter =
            resolve_core_api_getter("vise_core_get_vehicle_durability_api_v1");
        if (!getter)
            return std::nullopt;
        vise_vehicle_durability_api_v1 local{};
        if (getter(&local, static_cast<uint32_t>(sizeof(local))) == 0)
            return std::nullopt;
        if (!durability_api_usable(&local))
            return std::nullopt;
        durability_api = local;
        return durability_api;
    }

    std::optional<vise_vehicle_durability_api_v1> cached_durability_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        return durability_api;
    }

    std::optional<vise_timecycle_api_v1> resolve_timecycle_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        if (shutting_down)
            return std::nullopt;
        if (timecycle_api.has_value())
            return timecycle_api;
        const CoreGetApiFn getter = resolve_core_api_getter("vise_core_get_timecycle_api_v1");
        if (!getter)
            return std::nullopt;
        vise_timecycle_api_v1 local{};
        if (getter(&local, static_cast<uint32_t>(sizeof(local))) == 0)
            return std::nullopt;
        if (!timecycle_api_usable(&local))
            return std::nullopt;
        timecycle_api = local;
        return timecycle_api;
    }

    std::optional<vise_timecycle_api_v1> cached_timecycle_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        return timecycle_api;
    }

    std::optional<vise_weapon_tuning_api_v1> resolve_weapon_tuning_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        if (shutting_down)
            return std::nullopt;
        if (weapon_tuning_api.has_value())
            return weapon_tuning_api;
        const CoreGetApiFn getter = resolve_core_api_getter("vise_core_get_weapon_tuning_api_v1");
        if (!getter)
            return std::nullopt;
        vise_weapon_tuning_api_v1 local{};
        if (getter(&local, static_cast<uint32_t>(sizeof(local))) == 0)
            return std::nullopt;
        if (!weapon_tuning_api_usable(&local))
            return std::nullopt;
        weapon_tuning_api = local;
        return weapon_tuning_api;
    }

    std::optional<vise_weapon_tuning_api_v1> cached_weapon_tuning_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        return weapon_tuning_api;
    }

    void clear_pulled_bridges() noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        modshop_api.reset();
        durability_api.reset();
        timecycle_api.reset();
        weapon_tuning_api.reset();
        story_script_api.reset();
        last_story_request = 0u;
    }

    std::optional<vise_story_script_api_v1> resolve_story_script_api() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        if (shutting_down)
            return std::nullopt;
        if (story_script_api.has_value())
            return story_script_api;
        const CoreGetApiFn getter = resolve_core_api_getter("vise_core_get_story_script_api_v1");
        if (!getter)
            return std::nullopt;
        vise_story_script_api_v1 local{};
        if (getter(&local, static_cast<uint32_t>(sizeof(local))) == 0)
            return std::nullopt;
        if (!story_script_api_usable(&local))
            return std::nullopt;
        story_script_api = local;
        return story_script_api;
    }

    void remember_story_request(uint32_t request_id) const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        last_story_request = request_id;
    }

    uint32_t story_request() const noexcept
    {
        std::lock_guard<std::mutex> lock(pulled_bridges_mutex);
        return last_story_request;
    }

    void unload_all(Script::UnloadReason reason) noexcept
    {
        if (dev_eval_script) {
            dev_eval_script->unload(reason);
            dev_eval_script.reset();
        }
        if (active)
            active->unload(reason);
        for (auto& entry : watched) {
            if (entry.second.active)
                entry.second.active->unload(reason);
        }
    }

    struct WatchedScript {
        std::optional<std::string> loaded_source;
        std::optional<std::string> rejected_source;
        ModuleVersions rejected_modules;
        ModuleVersions pending_modules;
        std::string last_error;
        // Package entries reload on any entry or scripts/lib change, so their whole
        // module version map is the dependency set.
        ModuleVersions loaded_modules;
        ModuleVersions pending_shared;
        ModuleVersions pending_rejected_shared;
        ModuleVersions rejected_shared;
        std::optional<vise::luau::PackageInfo> package;
        std::unique_ptr<Script> active;
    };

    vise::Host host;
    vise_handle_t tick_handle{};
    vise_handle_t event_handle{};
    vise_handle_t anim_event_handle{};
    vise_handle_t vehicle_shop_handle{}; // valid while a script listens for the event
    std::chrono::steady_clock::time_point vehicle_shop_retry{}; // not before, after a refusal
    bool shutting_down = false;
    std::chrono::steady_clock::time_point start_time = std::chrono::steady_clock::now();
    uint64_t ticks = 0;
    double last_tick_us = 0.0;
    double max_tick_us = 0.0;
    uint64_t perf_ticks = 0;
    double perf_last_ms = 0.0;
    double perf_max_ms = 0.0;
    double perf_total_ms = 0.0;
    std::optional<vise_luau_ui_bridge_v1> ui_bridge;
    std::atomic<const vise_gameui_api_v1*> gameui{nullptr};
    uint32_t gameui_generation = 0u; // serialized with dispatch by runtime_mutex
    std::atomic<const vise_spawn_intercept_api_v1*> spawn_bridge{nullptr};
    std::atomic<const vise_anim_pose_api_v1*> pose_api{nullptr};
    std::atomic<const vise_shop_catalog_api_v1*> shop_api{nullptr};
    std::atomic<const vise_item_catalog_api_v1*> item_api{nullptr};
    std::atomic<const vise_weapon_api_v1*> weapon_api{nullptr};
    mutable std::mutex pulled_bridges_mutex;
    mutable std::optional<vise_modshop_api_v1> modshop_api;
    mutable std::optional<vise_vehicle_durability_api_v1> durability_api;
    mutable std::optional<vise_timecycle_api_v1> timecycle_api;
    mutable std::optional<vise_weapon_tuning_api_v1> weapon_tuning_api;
    mutable std::optional<vise_story_script_api_v1> story_script_api;
    mutable uint32_t last_story_request = 0u;
    std::atomic<std::uint64_t> script_thread_token{0u};
    // How many scripts use each game texture set VISE holds: the hold goes
    // back to the game only when the last of them releases it.
    mutable std::mutex texture_set_users_mutex;
    mutable std::map<uint64_t, uint32_t> texture_set_users;
    // The host deduplicates stations by name. A candidate and the outgoing
    // script may both hold the same ID. Access is serialized by runtime_mutex.
    using StationOwner = std::pair<const Script*, uint32_t>;
    mutable std::vector<StationOwner> station_owners;
    // Last text_set writer of each hash (Script::text_owner_id_). Unload calls
    // text_clear only for hashes this script still owns. Same lock as above.
    std::map<uint32_t, uint64_t> text_set_owners;
    MenuRegistry menus;
    EventBus event_bus;
    vise::luau::ScriptStorage queued_storage;
    std::optional<std::string> pending;
    std::string queued_source;
    std::string queued_last_error;
    std::unique_ptr<Script> active;
    std::unique_ptr<Script> dev_eval_script;
    std::optional<vise::luau::DirectoryWatch> directory;
    // require() hashes keyed by the name passed to require(). Settled modules are not opened.
    ModuleFingerprintCache module_fingerprints;
    std::optional<vise::luau::PackageWatch> packages;
    vise::port::TreeWatch scripts_tree;
    vise::port::TreeWatch packages_tree;
    vise::luau::LuauLimits limits;
    std::string mods_key;
    std::map<std::u8string, WatchedScript> watched;
    std::set<std::u8string> package_slot_reported;
    std::set<std::u8string> flat_slot_reported;
    // Oversized files already reported; the value is whether a running version was kept.
    std::map<std::u8string, bool> oversized_reported;
    std::shared_ptr<DevBridgeState> dev_bridge = std::make_shared<DevBridgeState>();
    std::map<std::u8string, bool> package_oversized_reported;
};

int Script::input_mods_key(lua_State* vm)
{
    const auto* runtime = script(vm).runtime_;
    if (runtime && !runtime->mods_key.empty())
        lua_pushlstring(vm, runtime->mods_key.data(), runtime->mods_key.size());
    else
        lua_pushnil(vm);
    return 1;
}

// A file's extension in lower case, dot included.
std::string lowercase_extension(const std::filesystem::path& file)
{
    const std::u8string ext_u8 = file.extension().u8string();
    std::string ext(reinterpret_cast<const char*>(ext_u8.data()), ext_u8.size());
    for (char& c : ext)
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return ext;
}

// A whole sound file, when it is 1 byte to `limit` bytes and can be read.
std::optional<std::vector<std::uint8_t>> read_sound_file(const std::filesystem::path& file,
                                                         std::size_t limit)
{
    std::error_code ec;
    const std::uintmax_t size = std::filesystem::file_size(file, ec);
    if (ec || size == 0u || size > limit)
        return std::nullopt;
    try {
        std::vector<std::uint8_t> bytes(static_cast<std::size_t>(size));
        std::ifstream in(file, std::ios::binary);
        if (!in.read(reinterpret_cast<char*>(bytes.data()), static_cast<std::streamsize>(bytes.size())))
            return std::nullopt;
        return bytes;
    } catch (const std::bad_alloc&) {
        return std::nullopt; // play_at gives nil, as for any file it cannot play
    }
}

// x, y and z of a place in the world, from three finite numbers at `first`.
std::array<double, 3> check_sound_place(lua_State* vm, int first, const char* api)
{
    std::array<double, 3> at{};
    for (int i = 0; i < 3; ++i) {
        at[static_cast<std::size_t>(i)] = luaL_checknumber(vm, first + i);
        if (!std::isfinite(at[static_cast<std::size_t>(i)]))
            luaL_errorL(vm, "%s x, y and z must be finite numbers", api);
    }
    return at;
}

// A sound id from argument 1: empty when it is no id play_at gives (it errors
// only when the argument is not a number).
std::optional<std::uint32_t> check_sound_id(lua_State* vm)
{
    const double id = luaL_checknumber(vm, 1);
    if (!std::isfinite(id) || std::trunc(id) != id || id < 1.0 || id > 4294967295.0)
        return std::nullopt;
    return static_cast<std::uint32_t>(id);
}

// One number from play_at's option table, or `fallback` when it is not there.
double read_sound_option(lua_State* vm, int table_idx, const char* field, double fallback)
{
    lua_getfield(vm, table_idx, field);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return fallback;
    }
    const bool is_number = lua_isnumber(vm, -1) != 0;
    const double value = is_number ? lua_tonumber(vm, -1) : 0.0;
    lua_pop(vm, 1);
    if (!is_number || !std::isfinite(value))
        luaL_errorL(vm, "audio.play_at option '%s' must be a finite number", field);
    return value;
}

bool is_relative_asset_subpath(std::string_view path, std::filesystem::path& out_rel)
{
    if (path.empty() || path.size() > 1024u || path.find('\0') != std::string_view::npos)
        return false;
    if (path.size() >= 2u &&
        std::isalpha(static_cast<unsigned char>(path[0])) != 0 &&
        path[1] == ':') {
        return false;
    }
    if (path.size() >= 2u &&
        ((path[0] == '\\' && path[1] == '\\') || (path[0] == '/' && path[1] == '/'))) {
        return false;
    }
    out_rel = utf8_path(path);
    return !out_rel.empty() && !out_rel.is_absolute() &&
           !out_rel.has_root_name() && !out_rel.has_root_directory();
}

bool script_font_file_ok(const Runtime* runtime, std::string_view path)
{
    if (runtime == nullptr || !runtime->directory.has_value())
        return false;
    std::filesystem::path rel_input;
    if (!is_relative_asset_subpath(path, rel_input))
        return false;
    std::error_code ec;
    const std::filesystem::path root =
        std::filesystem::weakly_canonical(runtime->directory->directory(), ec);
    if (ec || root.empty())
        return false;
    const std::filesystem::path target =
        std::filesystem::weakly_canonical(root / rel_input, ec);
    if (ec || target == root)
        return false;
    const std::filesystem::path rel = std::filesystem::relative(target, root, ec);
    if (ec || rel.empty() || rel == "." || rel.is_absolute())
        return false;
    for (const auto& part : rel) {
        if (part == "..")
            return false;
    }
    const std::u8string ext_u8 = target.extension().u8string();
    std::string ext(reinterpret_cast<const char*>(ext_u8.data()), ext_u8.size());
    for (char& c : ext)
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    if (ext != ".ttf" && ext != ".otf")
        return false;
    if (!std::filesystem::is_regular_file(target, ec) || ec)
        return false;
    const auto file_size = std::filesystem::file_size(target, ec);
    return !ec && file_size > 0u && file_size <= 32ull * 1024ull * 1024ull;
}

// A font a package resolves itself: the resolved file still has to be a real
// .ttf/.otf of 1 byte..32 MiB, exactly like a scripts-relative one.
bool font_file_ok(const std::filesystem::path& target)
{
    const std::u8string ext_u8 = target.extension().u8string();
    std::string ext(reinterpret_cast<const char*>(ext_u8.data()), ext_u8.size());
    for (char& c : ext)
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    if (ext != ".ttf" && ext != ".otf")
        return false;
    std::error_code ec;
    if (!std::filesystem::is_regular_file(target, ec) || ec)
        return false;
    const auto file_size = std::filesystem::file_size(target, ec);
    return !ec && file_size > 0u && file_size <= 32ull * 1024ull * 1024ull;
}

int Script::ui_load_font(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t length = 0;
    const char* path = luaL_checklstring(vm, 1, &length);
    if (length == 0 || length > 1024 || std::memchr(path, '\0', length) != nullptr) {
        lua_pushnil(vm);
        return 1;
    }
    const double size_px = luaL_checknumber(vm, 2);
    if (!std::isfinite(size_px) || size_px < 6.0 || size_px > 128.0) {
        lua_pushnil(vm);
        return 1;
    }
    const std::string_view path_view(path, length);
    std::string resolved_path;
    bool font_ok = false;
    if (self.package() && path_view.starts_with("@/")) {
        const auto asset = self.package_asset(path_view);
        if (asset) {
            const std::u8string utf8 = asset->u8string();
            resolved_path.assign(reinterpret_cast<const char*>(utf8.data()), utf8.size());
            path = resolved_path.c_str();
            font_ok = font_file_ok(*asset);
        }
    } else {
        font_ok = script_font_file_ok(self.runtime_, path_view);
    }
    const vise_luau_ui_bridge_v1* bridge = self.bound_ui_bridge();
    if (bridge == nullptr ||
        !ui_bridge_has(*bridge, offsetof(vise_luau_ui_bridge_v1, load_font),
                       sizeof(bridge->load_font)) ||
        bridge->load_font == nullptr || !font_ok) {
        lua_pushnil(vm);
        return 1;
    }
    const uint32_t handle = bridge->load_font(bridge->ctx, path, static_cast<float>(size_px));
    if (handle == 0u)
        lua_pushnil(vm);
    else
        lua_pushnumber(vm, static_cast<double>(handle));
    return 1;
}

int Script::ui_push_font(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "push_font");
    const double id = luaL_checknumber(vm, 1);
    if (!std::isfinite(id) || std::trunc(id) != id || id < 1.0 || id > 4294967295.0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    if (self.font_stack_depth_ >= font_stack_limit ||
        !ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, push_font),
                       sizeof(bridge.push_font)) ||
        bridge.push_font == nullptr) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const int pushed = bridge.push_font(bridge.ctx, static_cast<uint32_t>(id));
    if (pushed == 0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    ++self.font_stack_depth_;
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::ui_pop_font(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "pop_font");
    if (self.font_stack_depth_ <= self.font_stack_floor_)
        return 0;
    if (ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, pop_font), sizeof(bridge.pop_font)) &&
        bridge.pop_font != nullptr)
        bridge.pop_font(bridge.ctx);
    --self.font_stack_depth_;
    return 0;
}

int Script::ui_measure_text(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "measure_text");
    const char* text = luaL_checkstring(vm, 1);
    uint32_t font_id = 0u;
    if (!lua_isnoneornil(vm, 2)) {
        const double id = luaL_checknumber(vm, 2);
        if (!std::isfinite(id) || std::trunc(id) != id || id < 0.0 || id > 4294967295.0)
            luaL_argerror(vm, 2, "measure_text font_id must be a non-negative integer");
        font_id = static_cast<uint32_t>(id);
    }
    float width = 0.0f;
    float height = 0.0f;
    if (ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, measure_text),
                      sizeof(bridge.measure_text)) &&
        bridge.measure_text != nullptr) {
        bridge.measure_text(bridge.ctx, text, font_id, &width, &height);
    }
    lua_pushnumber(vm, static_cast<double>(width));
    lua_pushnumber(vm, static_cast<double>(height));
    return 2;
}

int Script::ui_canvas_create(lua_State* vm)
{
    auto& self = script(vm);
    const double w_num = luaL_checknumber(vm, 1);
    const double h_num = luaL_checknumber(vm, 2);
    if (!std::isfinite(w_num) || std::trunc(w_num) != w_num || w_num < 1.0 || w_num > 4294967295.0)
        luaL_argerror(vm, 1, "canvas width must be a positive integer");
    if (!std::isfinite(h_num) || std::trunc(h_num) != h_num || h_num < 1.0 || h_num > 4294967295.0)
        luaL_argerror(vm, 2, "canvas height must be a positive integer");

    const vise_luau_ui_bridge_v1* bridge = self.bound_ui_bridge();
    if (bridge == nullptr ||
        !ui_bridge_has(*bridge, offsetof(vise_luau_ui_bridge_v1, create_canvas),
                       sizeof(bridge->create_canvas)) ||
        bridge->create_canvas == nullptr) {
        lua_pushnil(vm);
        return 1;
    }

    const uint32_t handle = bridge->create_canvas(
        bridge->ctx, static_cast<uint32_t>(w_num), static_cast<uint32_t>(h_num));
    if (handle == 0u) {
        lua_pushnil(vm);
        return 1;
    }
    self.owned_canvases_.push_back(handle);
    lua_pushnumber(vm, static_cast<double>(handle));
    return 1;
}

int Script::ui_canvas_update(lua_State* vm)
{
    auto& self = script(vm);
    const double id_num = luaL_checknumber(vm, 1);
    if (!std::isfinite(id_num) || std::trunc(id_num) != id_num || id_num < 1.0 ||
        id_num > 4294967295.0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const auto id = static_cast<uint32_t>(id_num);

    std::size_t byte_len = 0u;
    const void* pixels = luaL_checkbuffer(vm, 2, &byte_len);
    uint32_t stride = 0u;
    if (!lua_isnoneornil(vm, 3)) {
        const double stride_num = luaL_checknumber(vm, 3);
        if (!std::isfinite(stride_num) || std::trunc(stride_num) != stride_num ||
            stride_num < 0.0 || stride_num > 4294967295.0) {
            luaL_argerror(vm, 3, "canvas stride must be a non-negative integer");
        }
        stride = static_cast<uint32_t>(stride_num);
    }

    const bool owned = std::find(self.owned_canvases_.begin(), self.owned_canvases_.end(), id) !=
                       self.owned_canvases_.end();
    const vise_luau_ui_bridge_v1* bridge = self.bound_ui_bridge();
    if (!owned || pixels == nullptr || byte_len == 0u || bridge == nullptr ||
        !ui_bridge_has(*bridge, offsetof(vise_luau_ui_bridge_v1, update_canvas),
                       sizeof(bridge->update_canvas)) ||
        bridge->update_canvas == nullptr) {
        lua_pushboolean(vm, 0);
        return 1;
    }

    const int ok = bridge->update_canvas(
        bridge->ctx, id, static_cast<const uint8_t*>(pixels), byte_len, stride);
    lua_pushboolean(vm, ok != 0 ? 1 : 0);
    return 1;
}

int Script::ui_canvas_draw(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "canvas_draw");
    const double id_num = luaL_checknumber(vm, 1);
    if (!std::isfinite(id_num) || std::trunc(id_num) != id_num || id_num < 1.0 ||
        id_num > 4294967295.0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const auto id = static_cast<uint32_t>(id_num);
    const float x = check_finite_float(vm, 2, "canvas_draw x must be finite");
    const float y = check_finite_float(vm, 3, "canvas_draw y must be finite");
    const float w = check_finite_float(vm, 4, "canvas_draw w must be finite");
    const float h = check_finite_float(vm, 5, "canvas_draw h must be finite");
    const float r = opt_finite_float(vm, 6, 1.0f, "canvas_draw r must be finite");
    const float g = opt_finite_float(vm, 7, 1.0f, "canvas_draw g must be finite");
    const float b = opt_finite_float(vm, 8, 1.0f, "canvas_draw b must be finite");
    const float a = opt_finite_float(vm, 9, 1.0f, "canvas_draw a must be finite");

    const bool owned = std::find(self.owned_canvases_.begin(), self.owned_canvases_.end(), id) !=
                       self.owned_canvases_.end();
    if (!owned || w <= 0.0f || h <= 0.0f ||
        !ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, draw_canvas),
                       sizeof(bridge.draw_canvas)) ||
        bridge.draw_canvas == nullptr) {
        lua_pushboolean(vm, 0);
        return 1;
    }

    const int drawn = bridge.draw_canvas(bridge.ctx, id, x, y, w, h, r, g, b, a);
    lua_pushboolean(vm, drawn != 0 ? 1 : 0);
    return 1;
}

int Script::ui_canvas_destroy(lua_State* vm)
{
    auto& self = script(vm);
    const double id_num = luaL_checknumber(vm, 1);
    if (!std::isfinite(id_num) || std::trunc(id_num) != id_num || id_num < 1.0 ||
        id_num > 4294967295.0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const auto id = static_cast<uint32_t>(id_num);
    const auto it = std::find(self.owned_canvases_.begin(), self.owned_canvases_.end(), id);
    if (it == self.owned_canvases_.end()) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    self.owned_canvases_.erase(it);

    const vise_luau_ui_bridge_v1* bridge = self.bound_ui_bridge();
    if (bridge != nullptr &&
        ui_bridge_has(*bridge, offsetof(vise_luau_ui_bridge_v1, destroy_canvas),
                      sizeof(bridge->destroy_canvas)) &&
        bridge->destroy_canvas != nullptr) {
        bridge->destroy_canvas(bridge->ctx, id);
    }
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::ui_viewport_size(lua_State* vm)
{
    const auto& self = script(vm);
    float width = 0.0f;
    float height = 0.0f;
    const vise_luau_ui_bridge_v1* bridge = self.bound_ui_bridge();
    if (bridge != nullptr &&
        ui_bridge_has(*bridge, offsetof(vise_luau_ui_bridge_v1, get_viewport_size),
                      sizeof(bridge->get_viewport_size)) &&
        bridge->get_viewport_size != nullptr) {
        bridge->get_viewport_size(bridge->ctx, &width, &height);
    }
    lua_pushnumber(vm, static_cast<double>(width));
    lua_pushnumber(vm, static_cast<double>(height));
    return 2;
}

int Script::ui_push_clip_rect(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "push_clip_rect");
    const float x = check_finite_float(vm, 1, "push_clip_rect x must be finite");
    const float y = check_finite_float(vm, 2, "push_clip_rect y must be finite");
    const float w = check_finite_float(vm, 3, "push_clip_rect w must be finite");
    const float h = check_finite_float(vm, 4, "push_clip_rect h must be finite");
    if (w < 0.0f)
        luaL_argerror(vm, 3, "push_clip_rect w must be non-negative");
    if (h < 0.0f)
        luaL_argerror(vm, 4, "push_clip_rect h must be non-negative");
    if (self.clip_stack_depth_ >= clip_stack_limit)
        luaL_errorL(vm, "UI clip stack overflow");
    if (ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, push_clip_rect),
                      sizeof(bridge.push_clip_rect)) &&
        bridge.push_clip_rect != nullptr) {
        bridge.push_clip_rect(bridge.ctx, x, y, w, h);
        ++self.clip_stack_depth_;
    }
    return 0;
}

int Script::ui_pop_clip_rect(lua_State* vm)
{
    auto& self = script(vm);
    const auto& bridge = self.require_ui_bridge(vm, "pop_clip_rect");
    if (self.clip_stack_depth_ <= self.clip_stack_floor_)
        return 0;
    if (ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, pop_clip_rect),
                      sizeof(bridge.pop_clip_rect)) &&
        bridge.pop_clip_rect != nullptr) {
        bridge.pop_clip_rect(bridge.ctx);
    }
    --self.clip_stack_depth_;
    return 0;
}

int Script::ui_draw_rect_outline(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "draw_rect_outline");
    const float x = check_finite_float(vm, 1, "draw_rect_outline x must be finite");
    const float y = check_finite_float(vm, 2, "draw_rect_outline y must be finite");
    const float w = check_finite_float(vm, 3, "draw_rect_outline w must be finite");
    const float h = check_finite_float(vm, 4, "draw_rect_outline h must be finite");
    const float r = check_finite_float(vm, 5, "draw_rect_outline r must be finite");
    const float g = check_finite_float(vm, 6, "draw_rect_outline g must be finite");
    const float b = check_finite_float(vm, 7, "draw_rect_outline b must be finite");
    const float a = check_finite_float(vm, 8, "draw_rect_outline a must be finite");
    const float rounding =
        opt_finite_float(vm, 9, 0.0f, "draw_rect_outline rounding must be finite");
    const float thickness =
        opt_finite_float(vm, 10, 1.0f, "draw_rect_outline thickness must be finite");
    if (w <= 0.0f || h <= 0.0f)
        return 0;
    if (ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, draw_rect_outline),
                      sizeof(bridge.draw_rect_outline)) &&
        bridge.draw_rect_outline != nullptr) {
        bridge.draw_rect_outline(bridge.ctx, x, y, w, h, r, g, b, a, rounding, thickness);
    }
    return 0;
}

int Script::ui_draw_game_atlas(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "draw_game_atlas");
    const float x = check_finite_float(vm, 1, "draw_game_atlas x must be finite");
    const float y = check_finite_float(vm, 2, "draw_game_atlas y must be finite");
    const float w = check_finite_float(vm, 3, "draw_game_atlas w must be finite");
    const float h = check_finite_float(vm, 4, "draw_game_atlas h must be finite");
    const float u0 = check_finite_float(vm, 5, "draw_game_atlas u0 must be finite");
    const float v0 = check_finite_float(vm, 6, "draw_game_atlas v0 must be finite");
    const float u1 = check_finite_float(vm, 7, "draw_game_atlas u1 must be finite");
    const float v1 = check_finite_float(vm, 8, "draw_game_atlas v1 must be finite");
    const float r = opt_finite_float(vm, 9, 1.0f, "draw_game_atlas r must be finite");
    const float g = opt_finite_float(vm, 10, 1.0f, "draw_game_atlas g must be finite");
    const float b = opt_finite_float(vm, 11, 1.0f, "draw_game_atlas b must be finite");
    const float a = opt_finite_float(vm, 12, 1.0f, "draw_game_atlas a must be finite");
    if (w <= 0.0f || h <= 0.0f ||
        !ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, draw_game_atlas),
                       sizeof(bridge.draw_game_atlas)) ||
        bridge.draw_game_atlas == nullptr) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const int drawn = bridge.draw_game_atlas(bridge.ctx, x, y, w, h, u0, v0, u1, v1, r, g, b, a);
    lua_pushboolean(vm, drawn != 0 ? 1 : 0);
    return 1;
}

int32_t opt_i32_arg(lua_State* vm, int idx, int32_t fallback, const char* err_msg)
{
    if (lua_isnoneornil(vm, idx))
        return fallback;
    const double value = luaL_checknumber(vm, idx);
    if (!std::isfinite(value) || std::trunc(value) != value || value < -2147483648.0 ||
        value > 2147483647.0) {
        luaL_argerror(vm, idx, err_msg);
    }
    return static_cast<int32_t>(value);
}

int Script::ui_draw_rect_gradient(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "draw_rect_gradient");
    const float x = check_finite_float(vm, 1, "draw_rect_gradient x must be finite");
    const float y = check_finite_float(vm, 2, "draw_rect_gradient y must be finite");
    const float w = check_finite_float(vm, 3, "draw_rect_gradient w must be finite");
    const float h = check_finite_float(vm, 4, "draw_rect_gradient h must be finite");
    const float r0 = check_finite_float(vm, 5, "draw_rect_gradient r0 must be finite");
    const float g0 = check_finite_float(vm, 6, "draw_rect_gradient g0 must be finite");
    const float b0 = check_finite_float(vm, 7, "draw_rect_gradient b0 must be finite");
    const float a0 = check_finite_float(vm, 8, "draw_rect_gradient a0 must be finite");
    const float r1 = check_finite_float(vm, 9, "draw_rect_gradient r1 must be finite");
    const float g1 = check_finite_float(vm, 10, "draw_rect_gradient g1 must be finite");
    const float b1 = check_finite_float(vm, 11, "draw_rect_gradient b1 must be finite");
    const float a1 = check_finite_float(vm, 12, "draw_rect_gradient a1 must be finite");
    const int32_t direction = opt_i32_arg(vm, 13, 0, "draw_rect_gradient direction must be an integer");
    if (w <= 0.0f || h <= 0.0f ||
        !ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, draw_rect_gradient),
                       sizeof(bridge.draw_rect_gradient)) ||
        bridge.draw_rect_gradient == nullptr) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    bridge.draw_rect_gradient(bridge.ctx, x, y, w, h, r0, g0, b0, a0, r1, g1, b1, a1, direction);
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::ui_draw_text_px(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "draw_text_px");
    const float x = check_finite_float(vm, 1, "draw_text_px x must be finite");
    const float y = check_finite_float(vm, 2, "draw_text_px y must be finite");
    const char* text = luaL_checkstring(vm, 3);
    const float size_px = check_finite_float(vm, 4, "draw_text_px size_px must be finite");
    const float r = check_finite_float(vm, 5, "draw_text_px r must be finite");
    const float g = check_finite_float(vm, 6, "draw_text_px g must be finite");
    const float b = check_finite_float(vm, 7, "draw_text_px b must be finite");
    const float a = check_finite_float(vm, 8, "draw_text_px a must be finite");
    const int32_t weight = opt_i32_arg(vm, 9, 0, "draw_text_px weight must be an integer");
    const int32_t align = opt_i32_arg(vm, 10, 0, "draw_text_px align must be an integer");
    if (size_px <= 0.0f ||
        !ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, draw_text_px),
                       sizeof(bridge.draw_text_px)) ||
        bridge.draw_text_px == nullptr) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    bridge.draw_text_px(bridge.ctx, x, y, text, size_px, weight, r, g, b, a, align);
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::ui_measure_text_px(lua_State* vm)
{
    const auto& bridge = script(vm).require_ui_bridge(vm, "measure_text_px");
    const char* text = luaL_checkstring(vm, 1);
    const float size_px = check_finite_float(vm, 2, "measure_text_px size_px must be finite");
    const int32_t weight = opt_i32_arg(vm, 3, 0, "measure_text_px weight must be an integer");
    float width = 0.0f;
    float height = 0.0f;
    if (size_px > 0.0f &&
        ui_bridge_has(bridge, offsetof(vise_luau_ui_bridge_v1, measure_text_px),
                      sizeof(bridge.measure_text_px)) &&
        bridge.measure_text_px != nullptr) {
        bridge.measure_text_px(bridge.ctx, text, size_px, weight, &width, &height);
    }
    lua_pushnumber(vm, static_cast<double>(width));
    lua_pushnumber(vm, static_cast<double>(height));
    return 2;
}

std::optional<std::filesystem::path> Script::resolve_audio_path(const Script& self, std::string_view raw_path)
{
    if (!self.runtime_ || !self.runtime_->directory.has_value())
        return std::nullopt;

    std::optional<std::filesystem::path> target;
    if (self.package() && raw_path.starts_with("@/")) {
        target = self.package_asset(raw_path);
    } else {
        std::filesystem::path rel_input;
        if (!is_relative_asset_subpath(raw_path, rel_input))
            return std::nullopt;
        std::error_code ec;
        const std::filesystem::path root =
            std::filesystem::weakly_canonical(self.runtime_->directory->directory(), ec);
        if (ec || root.empty())
            return std::nullopt;
        const std::filesystem::path candidate =
            std::filesystem::weakly_canonical(root / rel_input, ec);
        if (ec || candidate == root)
            return std::nullopt;
        const std::filesystem::path rel = std::filesystem::relative(candidate, root, ec);
        if (ec || rel.empty() || rel == "." || rel.is_absolute())
            return std::nullopt;
        for (const auto& part : rel) {
            if (part == "..")
                return std::nullopt;
        }
        target = candidate;
    }
    if (!target)
        return std::nullopt;
    const std::string ext = lowercase_extension(*target);
    std::error_code ec;
    if ((ext != ".wav" && ext != ".opus") || !std::filesystem::is_regular_file(*target, ec) ||
        ec) {
        return std::nullopt;
    }
    return target;
}

// The sound file a script names: a .wav or .opus file inside its scripts
// directory. Errors for a path that is not a string, empty, over 1024 bytes or
// with a NUL byte; empty for any other path that is no such file.
std::optional<std::filesystem::path> Script::audio_file(lua_State* vm, const char* api)
{
    auto& self = script(vm);
    std::size_t length = 0;
    const char* path = luaL_checklstring(vm, 1, &length);
    if (length == 0 || length > 1024)
        luaL_errorL(vm, "%s path must be 1 to 1024 bytes", api);
    if (std::memchr(path, '\0', length) != nullptr)
        luaL_errorL(vm, "%s path must not contain NUL bytes", api);
    return resolve_audio_path(self, std::string_view(path, length));
}

int Script::audio_play(lua_State* vm)
{
    const std::optional<std::filesystem::path> target = audio_file(vm, "audio.play");
    if (!target) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const bool is_opus = lowercase_extension(*target) == ".opus";

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const PlaySoundWFn play = play_sound_w();
    BOOL played = FALSE;
    if (play != nullptr) {
        // A .wav goes to WinMM as a file. An .opus file is decoded first and played from memory.
        played = is_opus ? (play_opus_file(play, *target) ? TRUE : FALSE)
                         : play(target->c_str(), nullptr, kSndFilename | kSndAsync | kSndNoDefault);
    }
    lua_pushboolean(vm, played ? 1 : 0);
#else
    // PengVIn Linux port: decode .wav/.opus and play via host clip_play_pcm.
    std::optional<std::vector<std::uint8_t>> wav;
    if (is_opus) {
        const auto file = read_sound_file(*target, vise::luau::max_opus_file_bytes);
        if (file)
            wav = vise::luau::decode_ogg_opus_to_wav(*file);
    } else {
        wav = read_sound_file(*target, vise::luau::max_spatial_wav_bytes);
    }
    const bool played = wav && vise::luau::host_play_clip_wav(*wav);
    lua_pushboolean(vm, played ? 1 : 0);
#endif
    return 1;
}

int Script::audio_play_at(lua_State* vm)
{
    auto& self = script(vm);
    const std::optional<std::filesystem::path> target = audio_file(vm, "audio.play_at");
    const std::array<double, 3> at = check_sound_place(vm, 2, "audio.play_at");
    vise::luau::Reach reach;
    if (!lua_isnoneornil(vm, 5)) {
        luaL_checktype(vm, 5, LUA_TTABLE);
        reach.volume = read_sound_option(vm, 5, "volume", reach.volume);
        reach.inner = read_sound_option(vm, 5, "near", reach.inner);
        reach.outer = read_sound_option(vm, 5, "far", reach.outer);
        if (reach.volume < 0.0 || reach.volume > 4.0)
            luaL_errorL(vm, "audio.play_at volume must be 0 to 4");
        if (reach.inner <= 0.0 || reach.outer <= reach.inner)
            luaL_errorL(vm, "audio.play_at needs 0 < near < far");
    }
    std::optional<std::vector<std::uint8_t>> wav;
    // No file is read or decoded while every place is taken.
    if (target && vise::luau::spatial_has_room()) {
        if (lowercase_extension(*target) == ".opus") {
            const auto file = read_sound_file(*target, vise::luau::max_opus_file_bytes);
            if (file)
                wav = vise::luau::decode_ogg_opus_to_wav(*file);
        } else {
            wav = read_sound_file(*target, vise::luau::max_spatial_wav_bytes);
        }
    }
    const std::uint32_t id =
        wav ? vise::luau::spatial_play(&self, std::move(*wav), at[0], at[1], at[2], reach) : 0u;
    if (id == 0u)
        lua_pushnil(vm);
    else
        lua_pushnumber(vm, static_cast<double>(id));
    return 1;
}

int Script::audio_move(lua_State* vm)
{
    auto& self = script(vm);
    const std::optional<std::uint32_t> id = check_sound_id(vm);
    const std::array<double, 3> at = check_sound_place(vm, 2, "audio.move");
    lua_pushboolean(vm, id && vise::luau::spatial_move(&self, *id, at[0], at[1], at[2]) ? 1 : 0);
    return 1;
}

int Script::audio_stop(lua_State* vm)
{
    auto& self = script(vm);
    const std::optional<std::uint32_t> id = check_sound_id(vm);
    lua_pushboolean(vm, id && vise::luau::spatial_stop(&self, *id) ? 1 : 0);
    return 1;
}

int Script::audio_playing(lua_State* vm)
{
    auto& self = script(vm);
    const std::optional<std::uint32_t> id = check_sound_id(vm);
    lua_pushboolean(vm, id && vise::luau::spatial_playing(&self, *id) ? 1 : 0);
    return 1;
}

int Script::audio_listener(lua_State* vm)
{
    auto& self = script(vm);
    const std::array<double, 3> at = check_sound_place(vm, 1, "audio.listener");
    const double heading = luaL_checknumber(vm, 4);
    if (!std::isfinite(heading))
        luaL_errorL(vm, "audio.listener heading must be a finite number");
    vise::luau::spatial_set_ears(&self, vise::luau::Ears{at[0], at[1], at[2], heading});
    return 0;
}

namespace {

uint32_t check_audio_hash_arg(lua_State* vm, int idx, const char* api, const char* field)
{
    const int t = lua_type(vm, idx);
    if (t == LUA_TSTRING) {
        std::size_t len = 0u;
        const char* text = lua_tolstring(vm, idx, &len);
        if (text == nullptr || len == 0u || len > 256u)
            luaL_errorL(vm, "%s %s must be 1 to 256 bytes", api, field);
        if (std::memchr(text, '\0', len) != nullptr)
            luaL_errorL(vm, "%s %s must not contain NUL bytes", api, field);
        const std::string_view sv(text, len);
        uint64_t hex = 0u;
        if (sv.size() >= 3u && sv.size() <= 10u && sv[0] == '0' && (sv[1] == 'x' || sv[1] == 'X') &&
            vise::luau::parse_hex_u64(sv, hex) && hex >= 1u && hex <= 0xFFFFFFFFu) {
            return static_cast<uint32_t>(hex);
        }
        const uint32_t hashed = compute_joaat(sv);
        if (hashed == 0u)
            luaL_errorL(vm, "%s %s resolved to zero hash", api, field);
        return hashed;
    }
    if (t == LUA_TNUMBER) {
        const double v = lua_tonumber(vm, idx);
        if (!std::isfinite(v) || std::trunc(v) != v || v < 1.0 || v > 4294967295.0)
            luaL_errorL(vm, "%s %s must be a non-zero uint32", api, field);
        return static_cast<uint32_t>(v);
    }
    luaL_errorL(vm, "%s %s must be a string or uint32 number", api, field);
}

vise::NativeHandle check_engine_vehicle_arg(lua_State* vm, int idx)
{
    const int t = lua_type(vm, idx);
    if (t == LUA_TSTRING) {
        std::size_t len = 0u;
        const char* bytes = lua_tolstring(vm, idx, &len);
        if (bytes == nullptr || len != 16u)
            luaL_errorL(vm, "audio.engine_bind vehicle string must be a 16-byte handle");
        vise::NativeHandle h{};
        std::memcpy(&h.lo, bytes, sizeof(h.lo));
        std::memcpy(&h.hi, bytes + sizeof(h.lo), sizeof(h.hi));
        if (!h.valid())
            luaL_errorL(vm, "audio.engine_bind vehicle handle must be non-zero");
        return h;
    }
    if (t == LUA_TNUMBER) {
        const double v = lua_tonumber(vm, idx);
        if (!std::isfinite(v) || std::trunc(v) != v || v < 1.0 || v > 9007199254740991.0)
            luaL_errorL(vm, "audio.engine_bind vehicle must be a positive integer or 16-byte handle");
        return vise::NativeHandle{static_cast<uint64_t>(v), 0u};
    }
    luaL_errorL(vm, "audio.engine_bind vehicle must be a 16-byte handle or positive integer");
}

std::optional<std::vector<std::uint8_t>> load_decoded_audio_file(const std::filesystem::path& target)
{
    if (lowercase_extension(target) == ".opus") {
        const auto file = read_sound_file(target, vise::luau::max_opus_file_bytes);
        if (!file)
            return std::nullopt;
        return vise::luau::decode_ogg_opus_to_wav(*file);
    }
    return read_sound_file(target, vise::luau::max_spatial_wav_bytes);
}

} // namespace

int Script::audio_bank_register(lua_State* vm)
{
    auto& self = script(vm);
    const uint32_t hash = check_audio_hash_arg(vm, 1, "audio.bank_register", "name");
    if (self.outside_tick()) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, vise::luau::engine_audio_bank_register(self.host_, self.engine_audio_, hash) ? 1 : 0);
    return 1;
}

int Script::audio_bank_loaded(lua_State* vm)
{
    auto& self = script(vm);
    const uint32_t hash = check_audio_hash_arg(vm, 1, "audio.bank_loaded", "name");
    if (self.outside_tick()) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, vise::luau::engine_audio_bank_loaded(self.host_, hash) ? 1 : 0);
    return 1;
}

int Script::audio_bank_unregister(lua_State* vm)
{
    auto& self = script(vm);
    const uint32_t hash = check_audio_hash_arg(vm, 1, "audio.bank_unregister", "name");
    if (self.outside_tick()) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    lua_pushboolean(vm, vise::luau::engine_audio_bank_unregister(self.host_, self.engine_audio_, hash) ? 1 : 0);
    return 1;
}

int Script::audio_engine_bind(lua_State* vm)
{
    auto& self = script(vm);
    const vise::NativeHandle vehicle = check_engine_vehicle_arg(vm, 1);
    luaL_checktype(vm, 2, LUA_TTABLE);

    vise::luau::EngineBindOptions opts{};
    opts.reach.volume = read_sound_option(vm, 2, "volume", opts.reach.volume);
    opts.reach.inner = read_sound_option(vm, 2, "near", opts.reach.inner);
    opts.reach.outer = read_sound_option(vm, 2, "far", opts.reach.outer);
    if (opts.reach.volume < 0.0 || opts.reach.volume > 4.0)
        luaL_errorL(vm, "audio.engine_bind volume must be 0 to 4");
    if (opts.reach.inner <= 0.0 || opts.reach.outer <= opts.reach.inner)
        luaL_errorL(vm, "audio.engine_bind needs 0 < near < far");

    lua_getfield(vm, 2, "ref_rpm");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER)
            luaL_errorL(vm, "audio.engine_bind ref_rpm must be a finite positive number");
        const double ref = lua_tonumber(vm, -1);
        if (!std::isfinite(ref) || ref <= 0.0 || ref > 100000.0)
            luaL_errorL(vm, "audio.engine_bind ref_rpm must be a finite positive number");
        opts.ref_rpm_override = static_cast<float>(ref);
    }
    lua_pop(vm, 1);

    lua_getfield(vm, 2, "throttle_control");
    if (!lua_isnil(vm, -1))
        opts.throttle_control = check_audio_hash_arg(vm, -1, "audio.engine_bind", "throttle_control");
    lua_pop(vm, 1);

    lua_getfield(vm, 2, "loops");
    if (lua_type(vm, -1) != LUA_TTABLE)
        luaL_errorL(vm, "audio.engine_bind requires opts.loops table");

    const int raw_count = lua_objlen(vm, -1);
    if (raw_count < static_cast<int>(vise::luau::min_engine_loops) ||
        raw_count > static_cast<int>(vise::luau::max_engine_loops)) {
        luaL_errorL(vm, "audio.engine_bind loops must contain 1 to 4 entries");
    }

    struct LoopSpec {
        std::filesystem::path file;
        float rpm = 0.0f;
    };
    std::vector<LoopSpec> specs;
    specs.reserve(static_cast<std::size_t>(raw_count));
    std::vector<float> rpms;
    rpms.reserve(static_cast<std::size_t>(raw_count));

    bool all_paths_resolved = true;
    for (int i = 1; i <= raw_count; ++i) {
        lua_rawgeti(vm, -1, i);
        if (lua_type(vm, -1) != LUA_TTABLE)
            luaL_errorL(vm, "audio.engine_bind loops[%d] must be a table", i);

        lua_getfield(vm, -1, "path");
        if (lua_type(vm, -1) != LUA_TSTRING)
            luaL_errorL(vm, "audio.engine_bind loops[%d].path must be a string", i);
        std::size_t path_len = 0u;
        const char* path_str = lua_tolstring(vm, -1, &path_len);
        if (path_len == 0u || path_len > 1024u || std::memchr(path_str, '\0', path_len) != nullptr)
            luaL_errorL(vm, "audio.engine_bind loops[%d].path must be 1 to 1024 non-NUL bytes", i);
        const std::optional<std::filesystem::path> resolved =
            resolve_audio_path(self, std::string_view(path_str, path_len));
        lua_pop(vm, 1);

        lua_getfield(vm, -1, "rpm");
        if (lua_type(vm, -1) != LUA_TNUMBER)
            luaL_errorL(vm, "audio.engine_bind loops[%d].rpm must be a finite positive number", i);
        const double rpm_val = lua_tonumber(vm, -1);
        lua_pop(vm, 1);
        if (!std::isfinite(rpm_val) || rpm_val <= 0.0 || rpm_val > 100000.0)
            luaL_errorL(vm, "audio.engine_bind loops[%d].rpm must be a finite positive number", i);

        const float rpm_f = static_cast<float>(rpm_val);
        rpms.push_back(rpm_f);
        if (resolved)
            specs.push_back(LoopSpec{*resolved, rpm_f});
        else
            all_paths_resolved = false;

        lua_pop(vm, 1); // loops[i]
    }
    lua_pop(vm, 1); // opts.loops

    if (!vise::luau::validate_engine_bands(rpms))
        luaL_errorL(vm, "audio.engine_bind loops must have strictly ascending positive rpm values");

    if (!all_paths_resolved || self.engine_audio_.binds.size() >= vise::luau::max_engine_binds ||
        !vise::luau::spatial_has_room(specs.size())) {
        lua_pushnil(vm);
        return 1;
    }

    std::vector<vise::luau::EngineLoopAsset> decoded;
    decoded.reserve(specs.size());
    for (const LoopSpec& spec : specs) {
        auto wav = load_decoded_audio_file(spec.file);
        if (!wav) {
            lua_pushnil(vm);
            return 1;
        }
        decoded.push_back(vise::luau::EngineLoopAsset{std::move(*wav), spec.rpm});
    }

    const std::uint32_t id =
        vise::luau::engine_audio_bind(&self, self.engine_audio_, vehicle, std::move(decoded), opts);
    if (id == 0u)
        lua_pushnil(vm);
    else
        lua_pushnumber(vm, static_cast<double>(id));
    return 1;
}

int Script::audio_engine_unbind(lua_State* vm)
{
    auto& self = script(vm);
    const std::optional<std::uint32_t> id = check_sound_id(vm);
    lua_pushboolean(vm, id && vise::luau::engine_audio_unbind(&self, self.engine_audio_, *id) ? 1 : 0);
    return 1;
}

int Script::require_module(lua_State* vm)
{
    auto& self = script(vm);
    std::size_t name_len = 0;
    const char* name_ptr = luaL_checklstring(vm, 1, &name_len);
    const std::string_view name_view(name_ptr, name_len);

    if (!self.runtime_ || !self.runtime_->directory.has_value())
        luaL_errorL(vm, "require() is unavailable without a watched scripts directory");

    const std::string module_key(name_view);
    if (const auto it = self.module_cache_.find(module_key); it != self.module_cache_.end()) {
        lua_getref(vm, it->second);
        return 1;
    }

    if (self.module_loading_stack_.size() >= vise::luau::max_require_depth)
        luaL_errorL(vm, "require() nesting depth limit exceeded");

    std::string source;
    std::string file_key;
    std::string chunk_name;
    const bool package_module = name_view.starts_with("@/");
    // What the polls watch the module as. A plain name that is a file of the package is a package module too: as a
    // shared one it would be looked for in scripts/lib, never be there, and reload the package for ever.
    std::string watched_key = module_key;
    try {
        const char* error = nullptr;
        if (package_module) {
            if (!self.package_)
                luaL_errorL(vm, "require() package modules are only available inside a package");
            const std::string_view local_name = name_view.substr(2u);
            const auto path =
                vise::luau::resolve_package_module_path(self.package_->root, local_name);
            if (!path) {
                error = "require() rejected invalid or missing package module";
            } else {
                // The file cache key is the canonical package module path, so two
                // spellings of one module share the loaded copy here as well.
                std::error_code canonical_ec;
                const auto canonical = std::filesystem::canonical(*path, canonical_ec);
                const auto key_utf8 = (canonical_ec ? *path : canonical).generic_u8string();
                file_key.assign(key_utf8.begin(), key_utf8.end());
                error = read_module_file(*path, self.runtime_->limits.max_source_bytes, source);
            }
            chunk_name = "@" + self.package_->id + "/scripts/lib/" +
                         std::string(local_name) + ".luau";
        } else {
            // Inside a package, check the package's own scripts/lib/ first so mods using
            // standard require("foo") or require("lib/foo") work identically whether
            // installed flat in scripts/ or inside packages/<id>/ (#646).
            std::optional<std::filesystem::path> pkg_fallback_path;
            if (self.package_) {
                std::string_view local_name = name_view;
                pkg_fallback_path =
                    vise::luau::resolve_package_module_path(self.package_->root, local_name);
                if (!pkg_fallback_path && name_view.starts_with("lib/")) {
                    local_name = name_view.substr(4u);
                    pkg_fallback_path =
                        vise::luau::resolve_package_module_path(self.package_->root, local_name);
                }
                if (pkg_fallback_path)
                    watched_key = "@/" + std::string(local_name);
            }
            if (pkg_fallback_path) {
                std::error_code canonical_ec;
                const auto canonical = std::filesystem::canonical(*pkg_fallback_path, canonical_ec);
                const auto key_utf8 = (canonical_ec ? *pkg_fallback_path : canonical).generic_u8string();
                file_key.assign(key_utf8.begin(), key_utf8.end());
                error = read_module_file(*pkg_fallback_path, self.runtime_->limits.max_source_bytes, source);
                chunk_name = "@" + self.package_->id + "/scripts/lib/" + module_key + ".luau";
            } else {
                error = read_module(self.runtime_->directory->directory(), name_view,
                                    self.runtime_->limits.max_source_bytes, source, &file_key);
                if (!error) {
                    remember_module_version(self.runtime_->module_fingerprints,
                                            self.runtime_->directory->directory(), module_key, source);
                } else {
                    self.runtime_->module_fingerprints.erase(module_key);
                }
                chunk_name = "@lib/" + module_key + ".luau";
            }
        }
        // Package-local names are validated without the two-byte `@/` prefix,
        // and they get their own budget so local imports cannot crowd out the
        // shared modules the package poll watches.
        const bool watched_in_package = std::string_view(watched_key).starts_with("@/");
        const std::size_t local_name_len = watched_in_package ? watched_key.size() - 2u : watched_key.size();
        if (local_name_len <= vise::luau::max_module_name_bytes) {
            const auto same_kind = std::count_if(
                self.dependencies.begin(), self.dependencies.end(),
                [watched_in_package](const auto& dependency) {
                    return std::string_view(dependency.first).starts_with("@/") ==
                           watched_in_package;
                });
            if (static_cast<std::size_t>(same_kind) < max_watched_modules_per_script) {
                ModuleVersion version;
                if (!error)
                    version = hash_module_source(source);
                self.dependencies.try_emplace(watched_key, version);
            }
        }
        if (error)
            luaL_errorL(vm, "%s (%s)", error, module_key.c_str());
    } catch (const std::bad_alloc&) {
        luaL_errorL(vm, "require() out of memory");
    }

    // The same file under another spelling of its name: hand back the module already loaded.
    if (const auto it = self.module_file_cache_.find(file_key); it != self.module_file_cache_.end()) {
        try {
            self.module_cache_.insert_or_assign(module_key, it->second);
        } catch (const std::bad_alloc&) {
            luaL_errorL(vm, "require() out of memory");
        }
        lua_getref(vm, it->second);
        return 1;
    }
    for (const auto& loading_file : self.module_loading_stack_) {
        if (loading_file == file_key)
            luaL_errorL(vm, "circular require detected: %s", module_key.c_str());
    }

    std::size_t bytecode_len = 0;
    const std::unique_ptr<char, FreeDeleter> bytecode(
        luau_compile(source.data(), source.size(), nullptr, &bytecode_len));
    if (!bytecode)
        luaL_errorL(vm, "require() failed to compile module");

    if (luau_load(vm, chunk_name.c_str(), bytecode.get(), bytecode_len, 0) != LUA_OK)
        lua_error(vm);

    self.module_loading_stack_.push_back(file_key);
    const int status = lua_pcall(vm, 0, 1, 0);
    self.module_loading_stack_.pop_back();

    if (status != LUA_OK)
        lua_error(vm);

    const int ref = lua_ref(vm, -1);
    self.module_cache_.insert_or_assign(module_key, ref);
    self.module_file_cache_.insert_or_assign(file_key, ref);
    return 1;
}

int Script::stats(lua_State* vm)
{
    const auto& self = script(vm);
    Runtime::StatsSnapshot snap{};
    if (self.runtime_)
        snap = self.runtime_->snapshot_stats(&self);

    lua_createtable(vm, 0, 8);
    lua_pushnumber(vm, snap.uptime_ms);
    lua_setfield(vm, -2, "uptime_ms");
    lua_pushnumber(vm, static_cast<double>(snap.ticks));
    lua_setfield(vm, -2, "ticks");
    lua_pushnumber(vm, static_cast<double>(snap.scripts_loaded));
    lua_setfield(vm, -2, "scripts_loaded");
    lua_pushnumber(vm, static_cast<double>(snap.active_listeners));
    lua_setfield(vm, -2, "active_listeners");
    lua_pushnumber(vm, static_cast<double>(snap.active_timers));
    lua_setfield(vm, -2, "active_timers");
    lua_pushnumber(vm, static_cast<double>(snap.storage_keys));
    lua_setfield(vm, -2, "storage_keys");
    lua_pushnumber(vm, snap.last_tick_us);
    lua_setfield(vm, -2, "last_tick_us");
    lua_pushnumber(vm, snap.max_tick_us);
    lua_setfield(vm, -2, "max_tick_us");
    return 1;
}

int Script::perf_stats(lua_State* vm)
{
    const auto& self = script(vm);
    Runtime::PerfSnapshot snap{};
    if (self.runtime_)
        snap = self.runtime_->snapshot_perf();

    lua_createtable(vm, 0, 5);
    lua_pushnumber(vm, static_cast<double>(snap.ticks));
    lua_setfield(vm, -2, "ticks");
    lua_pushnumber(vm, snap.total_last_ms);
    lua_setfield(vm, -2, "total_last_ms");
    lua_pushnumber(vm, snap.total_avg_ms);
    lua_setfield(vm, -2, "total_avg_ms");
    lua_pushnumber(vm, snap.total_max_ms);
    lua_setfield(vm, -2, "total_max_ms");

    lua_createtable(vm, static_cast<int>(snap.scripts.size()), 0);
    for (std::size_t i = 0; i < snap.scripts.size(); ++i) {
        const auto& item = snap.scripts[i];
        lua_createtable(vm, 0, 9);
        lua_pushlstring(vm, item.name.data(), item.name.size());
        lua_setfield(vm, -2, "name");
        lua_pushnumber(vm, static_cast<double>(item.stats.ticks));
        lua_setfield(vm, -2, "ticks");
        lua_pushnumber(vm, item.stats.last_ms);
        lua_setfield(vm, -2, "last_ms");
        lua_pushnumber(vm, item.stats.avg_ms);
        lua_setfield(vm, -2, "avg_ms");
        lua_pushnumber(vm, item.stats.max_ms);
        lua_setfield(vm, -2, "max_ms");
        lua_pushnumber(vm, item.stats.total_ms);
        lua_setfield(vm, -2, "total_ms");
        lua_pushnumber(vm, item.stats.memory_kb);
        lua_setfield(vm, -2, "memory_kb");
        lua_pushnumber(vm, static_cast<double>(item.stats.handlers));
        lua_setfield(vm, -2, "handlers");
        lua_pushnumber(vm, static_cast<double>(item.stats.timers));
        lua_setfield(vm, -2, "timers");
        lua_rawseti(vm, -2, static_cast<int>(i + 1));
    }
    lua_setfield(vm, -2, "scripts");
    return 1;
}

int Script::perf_reset(lua_State* vm)
{
    auto& self = script(vm);
    if (self.runtime_)
        self.runtime_->reset_perf();
    return 0;
}

int Script::perf_now_ms(lua_State* vm)
{
    const auto& self = script(vm);
    lua_pushnumber(vm, self.runtime_ ? self.runtime_->now_ms() : 0.0);
    return 1;
}

// ---------------------------------------------------------------------------
// vise.gameui: thin wrappers over the native Game UI table (vise/game_ui.hpp).
// Success returns the id (or true); a refusal returns false and the status
// name. Every surface exists; unimplemented ones answer "not_supported".
// ---------------------------------------------------------------------------

bool gameui_bridge_has(const vise_gameui_api_v1& bridge, std::size_t offset, std::size_t width)
{
    return static_cast<std::size_t>(bridge.size) >= offset + width;
}

bool gameui_has_text_keys(const vise_gameui_api_v1& bridge)
{
    return gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, text_key_release),
                             sizeof(bridge.text_key_release)) &&
           bridge.text_key && bridge.text_key_release;
}

bool gameui_has_text_set(const vise_gameui_api_v1& bridge)
{
    return gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, text_clear),
                             sizeof(bridge.text_clear)) &&
           bridge.text_set && bridge.text_clear;
}

bool gameui_has_text_override(const vise_gameui_api_v1& bridge)
{
    return gameui_has_text_set(bridge) &&
           gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, text_override),
                             sizeof(bridge.text_override)) &&
           bridge.text_override;
}

bool gameui_has_select_watch(const vise_gameui_api_v1& bridge)
{
    return gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, phone_select_poll),
                             sizeof(bridge.phone_select_poll)) &&
           bridge.phone_select_watch && bridge.phone_select_poll;
}

bool gameui_has_map_styles(const vise_gameui_api_v1& bridge)
{
    return gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, map_style_remove),
                             sizeof(bridge.map_style_remove)) &&
           bridge.map_style_add && bridge.map_style_remove;
}

bool gameui_has_map_sprites(const vise_gameui_api_v1& bridge)
{
    return gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, map_sprite_remove),
                             sizeof(bridge.map_sprite_remove)) &&
           bridge.map_sprite_add && bridge.map_sprite_remove;
}

bool gameui_has_map_sprite_swap(const vise_gameui_api_v1& bridge)
{
    return gameui_has_map_sprites(bridge) &&
           gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, map_sprite_swap),
                             sizeof(bridge.map_sprite_swap)) &&
           bridge.map_sprite_swap;
}

bool gameui_has_map_rows(const vise_gameui_api_v1& bridge)
{
    return gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, map_row_remove),
                             sizeof(bridge.map_row_remove)) &&
           bridge.map_row_add && bridge.map_row_remove;
}

const vise_gameui_api_v1* Script::bound_gameui() const noexcept
{
    const auto* bridge = runtime_ ? runtime_->gameui.load(std::memory_order_acquire) : nullptr;
    if (!bridge || bridge->size < offsetof(vise_gameui_api_v1, game_atlas) ||
        bridge->version != VISE_GAMEUI_API_VERSION || !bridge->ctx)
        return nullptr;
    return bridge;
}

const vise_gameui_api_v1* Script::gameui_bridge(lua_State* vm)
{
    return script(vm).bound_gameui();
}

// A restarted core clears its holds if the bridge was unbound first.
void Script::release_gameui_map_styles() noexcept
{
    const auto* bridge = bound_gameui();
    if (bridge && gameui_has_map_styles(*bridge)) {
        for (const auto& [hash, hold] : gameui_map_styles_) {
            for (uint32_t i = 0; i < hold.holds; ++i)
                (void)bridge->map_style_remove(bridge->ctx, hash);
        }
    }
    gameui_map_styles_.clear();
}

void Script::discard_gameui_map_styles(const Script* running) noexcept
{
    const auto* bridge = bound_gameui();
    if (running && bridge && gameui_has_map_styles(*bridge)) {
        for (const auto& entry : gameui_map_styles_) {
            const auto kept = running->gameui_map_styles_.find(entry.first);
            if (kept == running->gameui_map_styles_.end())
                continue;
            auto style = kept->second.style;
            style.name = kept->second.name.c_str();
            uint32_t hash = 0u;
            if (bridge->map_style_add(bridge->ctx, &style, &hash) == VISE_OK)
                (void)bridge->map_style_remove(bridge->ctx, hash);
        }
    }
    release_gameui_map_styles();
}

// Puts the title's own sprites back for every swap this script made.
void Script::clear_gameui_map_sprite_swaps() noexcept
{
    const auto* bridge = bound_gameui();
    if (bridge && gameui_has_map_sprite_swap(*bridge)) {
        for (const auto& [stock, sprite] : gameui_map_sprite_swaps_)
            (void)bridge->map_sprite_swap(bridge->ctx, stock, 0u);
    }
    gameui_map_sprite_swaps_.clear();
}

uint32_t Script::previous_gameui_map_sprite_swap(uint32_t stock) const noexcept
{
    const auto lookup = [this, stock](const Script* active) -> uint32_t {
        if (!active || active == this)
            return 0u;
        const auto it = active->gameui_map_sprite_swaps_.find(stock);
        return it == active->gameui_map_sprite_swaps_.end() ? 0u : it->second;
    };
    if (const auto sprite = lookup(runtime_->active.get()))
        return sprite;
    for (const auto& entry : runtime_->watched) {
        if (const auto sprite = lookup(entry.second.active.get()))
            return sprite;
    }
    return 0u;
}

void Script::take_gameui_map_sprite_swap(uint32_t stock) noexcept
{
    const auto forget = [this, stock](Script* active) {
        if (active && active != this)
            active->gameui_map_sprite_swaps_.erase(stock);
    };
    forget(runtime_->active.get());
    for (const auto& entry : runtime_->watched)
        forget(entry.second.active.get());
}

void Script::publish_gameui_map_sprite_swaps() noexcept
{
    for (const auto& entry : gameui_map_sprite_swaps_)
        take_gameui_map_sprite_swap(entry.first);
}

void Script::release_gameui_map_sprites() noexcept
{
    clear_gameui_map_sprite_swaps();
    const auto* bridge = bound_gameui();
    if (bridge && gameui_has_map_sprites(*bridge)) {
        for (const auto& [hash, hold] : gameui_map_sprites_) {
            for (uint32_t i = 0; i < hold.holds; ++i)
                (void)bridge->map_sprite_remove(bridge->ctx, hash);
        }
    }
    gameui_map_sprites_.clear();
}

void Script::discard_gameui_map_sprites(const Script* running) noexcept
{
    const auto* bridge = bound_gameui();
    // Candidate startup may have displaced a swap owned by any active script.
    if (bridge && gameui_has_map_sprite_swap(*bridge)) {
        for (const auto& [stock, sprite] : gameui_map_sprite_swaps_) {
            const uint32_t previous = previous_gameui_map_sprite_swap(stock);
            if (previous != sprite)
                (void)bridge->map_sprite_swap(bridge->ctx, stock, previous);
        }
    }
    gameui_map_sprite_swaps_.clear();
    if (running && bridge && gameui_has_map_sprites(*bridge)) {
        for (const auto& entry : gameui_map_sprites_) {
            const auto kept = running->gameui_map_sprites_.find(entry.first);
            if (kept == running->gameui_map_sprites_.end() || kept->second.revision == 0u)
                continue;
            vise_gameui_map_sprite_v1 restore{};
            restore.size = sizeof(restore);
            restore.flags = VISE_GAMEUI_MAP_SPRITE_RESTORE;
            restore.name = kept->second.name.c_str();
            restore.restore_revision = kept->second.revision;
            uint32_t hash = 0u;
            const vise_status_t restore_status = bridge->map_sprite_add(bridge->ctx, &restore, &hash);
            if (restore_status != VISE_OK) {
                host_.log(VISE_LOG_WARN, "Failed to restore previous map sprite revision during reload rollback");
            } else if (bridge->map_sprite_remove(bridge->ctx, hash) != VISE_OK) {
                host_.log(VISE_LOG_WARN, "Failed to release balancing map sprite hold during reload rollback");
            }
        }
    }
    release_gameui_map_sprites();
}

void Script::inherit_gameui_map_rows(Script& retiring) noexcept
{
    for (auto& [hash, hold] : gameui_map_rows_) {
        if (auto prior = retiring.gameui_map_rows_.extract(hash))
            hold.holds += prior.mapped().holds;
    }
    gameui_map_rows_.merge(retiring.gameui_map_rows_);
}

void Script::release_gameui_map_rows(const Script* restore) noexcept
{
    const auto* bridge = bound_gameui();
    if (!bridge || !gameui_has_map_rows(*bridge))
        return;

    const auto apply = [&](const GameUiMapRowHold& saved, uint32_t parent, GameUiMapRowHold& live) {
        vise_gameui_map_row_v1 row{};
        row.size = sizeof(row);
        row.name = saved.name.c_str();
        row.label = saved.label.c_str();
        row.parent = parent;
        if (!parent) {
            row.flags = saved.flags;
            row.image_path = saved.image_path.empty() ? nullptr : saved.image_path.c_str();
        }
        uint32_t hash = 0u;
        const auto status = bridge->map_row_add(bridge->ctx, &row, &hash);
        if (status == VISE_OK) {
            ++live.holds;
            live.parent = parent;
        }
        return status;
    };

    decltype(gameui_map_rows_) restored;
    while (!gameui_map_rows_.empty()) {
        const auto before = gameui_map_rows_.size();
        uint32_t blocked_parent = 0u;
        for (auto it = gameui_map_rows_.begin(); it != gameui_map_rows_.end();) {
            if (restore) {
                const auto kept = restore->gameui_map_rows_.find(it->first);
                if (kept != restore->gameui_map_rows_.end() && kept->second.holds != 0u) {
                    const auto& saved = kept->second;
                    const auto status = apply(saved, saved.parent, it->second);
                    if (status == VISE_OK) {
                        restored.insert(gameui_map_rows_.extract(it++));
                    } else {
                        if (status == VISE_ERR_OUT_OF_MEMORY && !saved.parent && it->second.parent)
                            blocked_parent = it->second.parent;
                        ++it;
                    }
                    continue;
                }
            }
            auto& holds = it->second.holds;
            while (holds && bridge->map_row_remove(bridge->ctx, it->first) == VISE_OK)
                --holds;
            if (holds == 0u)
                it = gameui_map_rows_.erase(it);
            else
                ++it;
        }
        if (gameui_map_rows_.size() < before)
            continue;
        if (!blocked_parent)
            break;

        // A promoted group can occupy its own parent's slot. Group blocked
        // rows under one live parent, preferring a row that won't move.
        uint32_t temporary = blocked_parent;
        for (const auto& [hash, saved] : restore->gameui_map_rows_) {
            if (!saved.parent && !gameui_map_rows_.contains(hash)) {
                temporary = hash;
                break;
            }
        }
        bool moved = false;
        for (auto& [hash, live] : gameui_map_rows_) {
            if (hash == temporary || live.parent == temporary)
                continue;
            const auto kept = restore->gameui_map_rows_.find(hash);
            if (kept != restore->gameui_map_rows_.end() && (live.parent || kept->second.parent) &&
                apply(kept->second, temporary, live) == VISE_OK)
                moved = true;
        }
        if (!moved)
            break;
    }

    if (restore) {
        if (!gameui_map_rows_.empty())
            runtime_->host.log(VISE_LOG_WARN, "failed to restore pause-map rows after rejected reload");
        gameui_map_rows_.merge(restored);
        release_gameui_map_rows();
    }
}

int push_gameui_status(lua_State* vm, vise_status_t status)
{
    lua_pushboolean(vm, 0);
    lua_pushstring(vm, vise_status_name(status));
    return 2;
}

int push_gameui_unavailable(lua_State* vm)
{
    lua_pushboolean(vm, 0);
    lua_pushliteral(vm, "game ui bridge unavailable");
    return 2;
}

int push_gameui_id(lua_State* vm, vise_status_t status, uint32_t id)
{
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushnumber(vm, static_cast<double>(id));
    return 1;
}

int push_gameui_ok(lua_State* vm, vise_status_t status)
{
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushboolean(vm, 1);
    return 1;
}

bool read_gameui_kind(lua_State* vm, int index, int32_t& out)
{
    if (lua_type(vm, index) == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (value < 0.0 || value > static_cast<double>(VISE_GAMEUI_NOTICE_CHOICE) ||
            value != static_cast<double>(static_cast<int32_t>(value)))
            return false;
        out = static_cast<int32_t>(value);
        return true;
    }
    const char* name = luaL_checkstring(vm, index);
    struct Kind {
        const char* name;
        int32_t value;
    };
    static constexpr Kind kinds[] = {
        {"tip", VISE_GAMEUI_NOTICE_TIP},       {"toast", VISE_GAMEUI_NOTICE_TOAST},
        {"banner", VISE_GAMEUI_NOTICE_BANNER}, {"big", VISE_GAMEUI_NOTICE_BIG},
        {"card", VISE_GAMEUI_NOTICE_CARD},     {"choice", VISE_GAMEUI_NOTICE_CHOICE},
    };
    for (const auto& kind : kinds) {
        if (std::strcmp(name, kind.name) == 0) {
            out = kind.value;
            return true;
        }
    }
    return false;
}

bool read_gameui_u64(lua_State* vm, int index, uint64_t& out)
{
    out = 0u;
    if (lua_isnoneornil(vm, index))
        return true;
    if (lua_type(vm, index) == LUA_TSTRING) {
        // The whole string, decimal or 0x hex: no sign, no NUL, no overflow.
        std::size_t len = 0u;
        const char* text = lua_tolstring(vm, index, &len);
        uint64_t value = 0u;
        if (!text || !parse_u64_string(std::string_view(text, len), value))
            return false;
        out = value;
        return true;
    }
    if (lua_type(vm, index) == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (!std::isfinite(value) || value < 0.0 || value > 9007199254740992.0 ||
            value != std::floor(value))
            return false;
        out = static_cast<uint64_t>(value);
        return true;
    }
    return false;
}

const char* optional_gameui_text(lua_State* vm, int index)
{
    return lua_isnoneornil(vm, index) ? "" : luaL_checkstring(vm, index);
}

// Answers and groups allow four labels, pages allow five. `storage` keeps the
// bytes alive while `pointers` are passed to the bridge.
bool read_gameui_strings(
    lua_State* vm,
    int index,
    std::vector<std::string>& storage,
    std::vector<const char*>& pointers,
    int limit = 4)
{
    storage.clear();
    pointers.clear();
    if (lua_isnoneornil(vm, index))
        return true;
    if (lua_type(vm, index) != LUA_TTABLE)
        return false;
    const auto count = static_cast<int>(lua_objlen(vm, index));
    if (count > limit)
        return false;
    storage.reserve(static_cast<std::size_t>(count));
    for (int i = 1; i <= count; ++i) {
        lua_rawgeti(vm, index, i);
        if (lua_type(vm, -1) != LUA_TSTRING) {
            lua_pop(vm, 1);
            return false;
        }
        storage.emplace_back(lua_tostring(vm, -1));
        lua_pop(vm, 1);
    }
    pointers.reserve(storage.size());
    for (const auto& text : storage)
        pointers.push_back(text.c_str());
    return true;
}

int Script::gameui_available(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    lua_pushboolean(vm, bridge && bridge->available != 0u ? 1 : 0);
    return 1;
}

int Script::gameui_generation(lua_State* vm)
{
    const auto* runtime = script(vm).owner_runtime();
    lua_pushnumber(vm, runtime ? runtime->gameui_generation : 0u);
    return 1;
}

int Script::gameui_status(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge) {
        lua_pushliteral(vm, "game ui bridge unavailable");
        return 1;
    }
    const char* text = "";
    if (bridge->status && bridge->status(bridge->ctx, &text) == VISE_OK && text) {
        if (gameui_has_map_styles(*bridge) && gameui_has_map_sprites(*bridge) &&
            gameui_has_map_rows(*bridge)) {
            lua_pushstring(vm, text);
        } else {
            try {
                std::string status(text);
                if (!gameui_has_map_styles(*bridge)) {
                    const std::size_t pos = status.find("map=ready");
                    if (pos != std::string::npos)
                        status.replace(pos, 9u, "map=not_supported");
                }
                if (!gameui_has_map_sprites(*bridge)) {
                    const std::size_t pos = status.find("map_sprites=ready");
                    if (pos != std::string::npos)
                        status.replace(pos, 17u, "map_sprites=not_supported");
                }
                if (!gameui_has_map_rows(*bridge)) {
                    const std::size_t pos = status.find("map_rows=ready");
                    if (pos != std::string::npos)
                        status.replace(pos, 14u, "map_rows=not_supported");
                }
                lua_pushlstring(vm, status.data(), status.size());
            } catch (...) {
                lua_pushstring(vm, text);
            }
        }
    } else {
        lua_pushliteral(vm, "status unavailable");
    }
    return 1;
}

int Script::gameui_notice(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->notice_show)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    int32_t kind = 0;
    if (!read_gameui_kind(vm, 1, kind)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "bad notice kind");
        return 2;
    }
    const char* title = optional_gameui_text(vm, 2);
    const char* body = optional_gameui_text(vm, 3);
    uint64_t picture = 0u;
    if (!read_gameui_u64(vm, 4, picture)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "picture must be a 64-bit key (number or decimal/0x string)");
        return 2;
    }
    const double seconds = lua_isnoneornil(vm, 5) ? 0.0 : luaL_checknumber(vm, 5);
    std::vector<std::string> storage;
    std::vector<const char*> answers;
    if (!read_gameui_strings(vm, 6, storage, answers)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "answers must be an array of at most 4 strings");
        return 2;
    }
    auto& owned = script(vm).owned_notices_;
    try {
        owned.reserve(owned.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    uint32_t id = 0u;
    const vise_status_t status =
        bridge->notice_show(bridge->ctx, kind, title, body, picture,
                            static_cast<float>(seconds),
                            answers.empty() ? nullptr : answers.data(),
                            static_cast<uint32_t>(answers.size()), &id);
    if (status == VISE_OK && id != 0u)
        owned.push_back(id);
    return push_gameui_id(vm, status, id);
}

int Script::gameui_hud(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->hud_show)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const auto type = static_cast<int32_t>(luaL_checkinteger(vm, 1));
    const char* title = optional_gameui_text(vm, 2);
    const char* body = optional_gameui_text(vm, 3);
    uint64_t picture = 0u;
    if (!read_gameui_u64(vm, 4, picture)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "picture must be a 64-bit key (number or decimal/0x string)");
        return 2;
    }
    const double seconds = lua_isnoneornil(vm, 5) ? 0.0 : luaL_checknumber(vm, 5);
    std::vector<std::string> storage;
    std::vector<const char*> answers;
    if (!read_gameui_strings(vm, 6, storage, answers)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "answers must be an array of at most 4 strings");
        return 2;
    }
    auto& owned = script(vm).owned_notices_;
    try {
        owned.reserve(owned.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    uint32_t id = 0u;
    const vise_status_t status =
        bridge->hud_show(bridge->ctx, type, title, body, picture,
                         static_cast<float>(seconds),
                         answers.empty() ? nullptr : answers.data(),
                         static_cast<uint32_t>(answers.size()), &id);
    if (status == VISE_OK && id != 0u)
        owned.push_back(id);
    return push_gameui_id(vm, status, id);
}

int Script::gameui_hud_poll(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->hud_poll)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const auto id = static_cast<uint32_t>(luaL_checkinteger(vm, 1));
    int32_t answer = 0;
    const vise_status_t status = bridge->hud_poll(bridge->ctx, id, &answer);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushnumber(vm, static_cast<double>(answer));
    return 1;
}

int Script::gameui_cancel(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->notice_cancel)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const auto id = static_cast<uint32_t>(luaL_checkinteger(vm, 1));
    const vise_status_t status = bridge->notice_cancel(bridge->ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND) {
        auto& owned = script(vm).owned_notices_;
        const auto it = std::find(owned.begin(), owned.end(), id);
        if (it != owned.end())
            owned.erase(it);
    }
    return push_gameui_ok(vm, status);
}

bool read_gameui_id(lua_State* vm, int index, uint32_t& id)
{
    uint64_t value = 0u;
    if (lua_type(vm, index) != LUA_TNUMBER || !read_gameui_u64(vm, index, value) ||
        value == 0u || value > (std::numeric_limits<uint32_t>::max)())
        return false;
    id = static_cast<uint32_t>(value);
    return true;
}

// Reserve before making a host call so allocation failure cannot orphan a handle.
template <typename Add, typename... Args>
int add_gameui_entry(lua_State* vm, std::vector<uint32_t>& owned, Add add, void* ctx, Args... args)
{
    try {
        owned.reserve(owned.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    uint32_t id = 0u;
    const auto status = add(ctx, args..., &id);
    if (status != VISE_OK || id == 0u)
        return push_gameui_status(vm, status == VISE_OK ? VISE_ERR_INTERNAL : status);
    owned.push_back(id);
    return push_gameui_id(vm, status, id);
}

template <typename Remove>
int remove_gameui_entry(lua_State* vm, std::vector<uint32_t>& owned, Remove remove, void* ctx)
{
    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto it = std::find(owned.begin(), owned.end(), id);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const auto status = remove(ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
        owned.erase(it);
    return push_gameui_ok(vm, status);
}

int Script::gameui_prompt(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->prompt_show)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* desc = luaL_checkstring(vm, 1);
    return add_gameui_entry(vm, script(vm).owned_prompts_, bridge->prompt_show, bridge->ctx,
                            desc);
}

int Script::gameui_prompt_pressed(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->prompt_pressed)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& owned = script(vm).owned_prompts_;
    const auto it = std::find(owned.begin(), owned.end(), id);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    int32_t pressed = 0;
    const vise_status_t status = bridge->prompt_pressed(bridge->ctx, id, &pressed);
    if (status == VISE_ERR_NOT_FOUND)
        owned.erase(it);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushboolean(vm, pressed != 0 ? 1 : 0);
    return 1;
}

int Script::gameui_prompt_hide(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->prompt_hide)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    return remove_gameui_entry(vm, script(vm).owned_prompts_, bridge->prompt_hide,
                               bridge->ctx);
}

int Script::gameui_group(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->group_show)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* heading = optional_gameui_text(vm, 1);
    std::vector<std::string> storage;
    std::vector<const char*> choices;
    if (!read_gameui_strings(vm, 2, storage, choices) || choices.empty()) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "choices must be an array of 1 to 4 strings");
        return 2;
    }
    return add_gameui_entry(vm, script(vm).owned_groups_, bridge->group_show, bridge->ctx,
                            heading, choices.data(), static_cast<uint32_t>(choices.size()));
}

int Script::gameui_group_poll(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->group_poll)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& owned = script(vm).owned_groups_;
    const auto it = std::find(owned.begin(), owned.end(), id);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    int32_t choice = 0;
    const vise_status_t status = bridge->group_poll(bridge->ctx, id, &choice);
    if (status == VISE_ERR_NOT_FOUND || (status == VISE_OK && choice > 0))
        owned.erase(it);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushnumber(vm, static_cast<double>(choice));
    return 1;
}

int Script::gameui_group_close(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->group_close)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    return remove_gameui_entry(vm, script(vm).owned_groups_, bridge->group_close,
                               bridge->ctx);
}

int Script::gameui_page(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->page_show)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* heading = luaL_checkstring(vm, 1);
    const char* body = luaL_checkstring(vm, 2);
    std::vector<std::string> storage;
    std::vector<const char*> buttons;
    if (!read_gameui_strings(vm, 3, storage, buttons, 5) || buttons.empty()) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "buttons must be an array of 1 to 5 strings");
        return 2;
    }
    uint64_t priority = 0u;
    uint64_t background = 0u;
    if (!read_gameui_u64(vm, 4, priority) || priority > 255u ||
        !read_gameui_u64(vm, 5, background) || background > 6u)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    uint64_t handle = 0u;
    auto& owned = script(vm).owned_pages_;
    try {
        owned.reserve(owned.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    const vise_status_t status =
        bridge->page_show(bridge->ctx, heading, body, buttons.data(),
                          static_cast<uint32_t>(buttons.size()), static_cast<uint32_t>(priority),
                          static_cast<uint32_t>(background), &handle);
    if (status != VISE_OK || handle == 0u)
        return push_gameui_status(vm, status == VISE_OK ? VISE_ERR_INTERNAL : status);
    owned.push_back(handle);
    std::array<char, 19> text{};
    std::snprintf(text.data(), text.size(), "0x%016llX",
                  static_cast<unsigned long long>(handle));
    lua_pushstring(vm, text.data());
    return 1;
}

int Script::gameui_page_close(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->page_close)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint64_t handle = 0u;
    if (!read_gameui_u64(vm, 1, handle) || handle == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "handle must be a non-zero 64-bit key");
        return 2;
    }
    auto& owned = script(vm).owned_pages_;
    const auto it = std::find(owned.begin(), owned.end(), handle);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const auto status = bridge->page_close(bridge->ctx, handle);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
        owned.erase(it);
    return push_gameui_ok(vm, status);
}

int Script::gameui_page_update(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->page_update)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint64_t handle = 0u;
    if (!read_gameui_u64(vm, 1, handle) || handle == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "handle must be a non-zero 64-bit key");
        return 2;
    }
    auto& owned = script(vm).owned_pages_;
    const auto it = std::find(owned.begin(), owned.end(), handle);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const char* heading = lua_isnoneornil(vm, 2) ? "" : luaL_checkstring(vm, 2);
    const char* body = luaL_checkstring(vm, 3);
    if (!lua_isnoneornil(vm, 4)) {
        if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, page_update_buttons),
                               sizeof(bridge->page_update_buttons)) || !bridge->page_update_buttons)
            return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
        std::vector<std::string> storage;
        std::vector<const char*> buttons;
        if (!read_gameui_strings(vm, 4, storage, buttons, 5) || buttons.empty())
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        return push_gameui_ok(vm, bridge->page_update_buttons(
            bridge->ctx, handle, heading, body, buttons.data(), static_cast<uint32_t>(buttons.size())));
    }
    return push_gameui_ok(vm, bridge->page_update(bridge->ctx, handle, heading, body));
}

int Script::gameui_page_poll(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->page_poll)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint64_t handle = 0u;
    if (!read_gameui_u64(vm, 1, handle) || handle == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "handle must be a non-zero 64-bit key");
        return 2;
    }
    auto& owned = script(vm).owned_pages_;
    const auto it = std::find(owned.begin(), owned.end(), handle);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    int32_t slot = 0;
    const vise_status_t status = bridge->page_poll(bridge->ctx, handle, &slot);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushnumber(vm, static_cast<double>(slot));
    return 1;
}

int Script::gameui_phone_app_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->phone_app_add || !bridge->phone_app_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint64_t icon = 0u;
    uint64_t stock_id = 0u;
    if (!read_gameui_u64(vm, 3, icon) || lua_type(vm, 1) != LUA_TSTRING ||
        (!lua_isnoneornil(vm, 2) && lua_type(vm, 2) != LUA_TSTRING) ||
        (!lua_isnoneornil(vm, 4) && lua_type(vm, 4) != LUA_TNUMBER) ||
        !read_gameui_u64(vm, 4, stock_id) || stock_id > (std::numeric_limits<uint32_t>::max)())
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    // A 4th argument makes the tile a clone of that stock app.
    if (stock_id != 0u &&
        (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_app_add_clone),
                            sizeof(bridge->phone_app_add_clone)) ||
         !bridge->phone_app_add_clone))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    std::size_t name_size = 0u;
    std::size_t label_size = 0u;
    const char* name = lua_tolstring(vm, 1, &name_size);
    const char* label = lua_tolstring(vm, 2, &label_size);
    if (!name_size || std::memchr(name, '\0', name_size) ||
        (label && std::memchr(label, '\0', label_size)))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    auto& owned = script(vm).owned_phone_apps_;
    try {
        owned.reserve(owned.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    uint32_t id = 0u;
    const auto status =
        stock_id != 0u
            ? bridge->phone_app_add_clone(bridge->ctx, name, label, icon,
                                          static_cast<uint32_t>(stock_id), &id)
            : bridge->phone_app_add(bridge->ctx, name, label, icon, &id);
    if (id != 0u && (status == VISE_OK || status == VISE_ERR_UNAVAILABLE)) {
        // The core returns the allocated id even when the home grid is closed.
        if (std::find(owned.begin(), owned.end(), id) == owned.end())
            owned.push_back(id);
        return push_gameui_id(vm, VISE_OK, id);
    }
    return push_gameui_id(vm, status, id);
}

int Script::gameui_phone_app_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->phone_app_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& owned = script(vm).owned_phone_apps_;
    const auto it = std::find(owned.begin(), owned.end(), id);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const auto status = bridge->phone_app_remove(bridge->ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
        owned.erase(it);
    return push_gameui_ok(vm, status);
}

int Script::gameui_phone_app_poll(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_app_poll),
                           sizeof(bridge->phone_app_poll)) || !bridge->phone_app_poll)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto& owned = script(vm).owned_phone_apps_;
    if (std::find(owned.begin(), owned.end(), id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    uint32_t opened_id = 0u;
    const auto status = bridge->phone_app_poll(bridge->ctx, id, &opened_id);
    return push_gameui_id(vm, status, opened_id);
}

void push_phone_app(lua_State* vm, const vise_gameui_phone_app_v1& row)
{
    lua_createtable(vm, 0, 7);
    lua_pushnumber(vm, row.id);
    lua_setfield(vm, -2, "id");
    lua_pushnumber(vm, row.tile_id);
    lua_setfield(vm, -2, "tile_id");
    lua_pushnumber(vm, row.label_hash);
    lua_setfield(vm, -2, "label_hash");
    lua_pushnumber(vm, row.slot);
    lua_setfield(vm, -2, "slot");
    lua_pushboolean(vm, row.locked != 0u);
    lua_setfield(vm, -2, "locked");
    lua_pushboolean(vm, row.custom != 0u);
    lua_setfield(vm, -2, "custom");
    if (row.display_name[0]) {
        const auto* end = std::find(std::begin(row.display_name), std::end(row.display_name), '\0');
        lua_pushlstring(vm, row.display_name, static_cast<std::size_t>(end - row.display_name));
        lua_setfield(vm, -2, "display_name");
    }
}

enum class PhoneHomeView { all, unlocked, status };

int push_phone_home(lua_State* vm, const vise_gameui_api_v1* bridge, PhoneHomeView view)
{
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_home_apps),
                           sizeof(bridge->phone_home_apps)) || !bridge->phone_home_apps)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    vise_gameui_phone_home_v1 home{};
    const auto status = bridge->phone_home_apps(bridge->ctx, &home);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    if (home.count > VISE_GAMEUI_PHONE_HOME_MAX)
        return push_gameui_status(vm, VISE_ERR_UNAVAILABLE);
    if (view == PhoneHomeView::status) {
        lua_createtable(vm, 0, 4);
        lua_pushnumber(vm, home.free_slots);
        lua_setfield(vm, -2, "free_slots");
        lua_pushnumber(vm, home.page_index);
        lua_setfield(vm, -2, "page_index");
        lua_pushnumber(vm, home.page_count);
        lua_setfield(vm, -2, "page_count");
        lua_pushstring(vm, home.overflow_mode == VISE_GAMEUI_PHONE_OVERFLOW_CYCLE ? "cycle" :
                           home.overflow_mode == VISE_GAMEUI_PHONE_OVERFLOW_PAGER ? "pager" : "none");
        lua_setfield(vm, -2, "overflow_mode");
        return 1;
    }
    lua_createtable(vm, static_cast<int>(home.count), 0);
    int index = 0;
    for (uint32_t i = 0u; i < home.count; ++i) {
        if (view == PhoneHomeView::unlocked && home.apps[i].locked)
            continue;
        push_phone_app(vm, home.apps[i]);
        lua_rawseti(vm, -2, ++index);
    }
    return 1;
}

int Script::gameui_phone_home_apps(lua_State* vm)
{
    return push_phone_home(vm, gameui_bridge(vm), PhoneHomeView::all);
}

int Script::gameui_phone_unlocked_apps(lua_State* vm)
{
    return push_phone_home(vm, gameui_bridge(vm), PhoneHomeView::unlocked);
}

int Script::gameui_phone_home_status(lua_State* vm)
{
    return push_phone_home(vm, gameui_bridge(vm), PhoneHomeView::status);
}

int Script::gameui_phone_selected_app(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_selected_app),
                           sizeof(bridge->phone_selected_app)) || !bridge->phone_selected_app)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    vise_gameui_phone_app_v1 row{};
    const auto status = bridge->phone_selected_app(bridge->ctx, &row);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    push_phone_app(vm, row);
    return 1;
}

int Script::gameui_phone_open_app(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_open_app),
                           sizeof(bridge->phone_open_app)) || !bridge->phone_open_app)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t id = 0u;
    const char* name = nullptr;
    if (lua_type(vm, 1) == LUA_TSTRING) {
        std::size_t length = 0u;
        name = lua_tolstring(vm, 1, &length);
        if (!length || std::memchr(name, '\0', length))
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    } else if (!read_gameui_id(vm, 1, id)) {
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    }
    return push_gameui_ok(vm, bridge->phone_open_app(bridge->ctx, id, name));
}

int Script::gameui_phone_messages(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_messages),
                           sizeof(bridge->phone_messages)) || !bridge->phone_messages)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t count = 0u;
    // Keep temporary storage on the VM stack so errors release it too.
    constexpr uint32_t capacity = 4096u;
    auto* rows = static_cast<vise_gameui_phone_message_v1*>(
        lua_newuserdata(vm, sizeof(vise_gameui_phone_message_v1) * capacity));
    const auto status = bridge->phone_messages(bridge->ctx, rows, capacity, &count);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    if (count > capacity)
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    lua_createtable(vm, static_cast<int>(count), 0);
    for (uint32_t i = 0u; i < count; ++i) {
        lua_createtable(vm, 0, 4);
        lua_pushnumber(vm, rows[i].thread_hash);
        lua_setfield(vm, -2, "thread_hash");
        lua_pushnumber(vm, rows[i].slot);
        lua_setfield(vm, -2, "slot");
        lua_pushnumber(vm, rows[i].message_hash);
        lua_setfield(vm, -2, "message_hash");
        lua_pushnumber(vm, rows[i].state);
        lua_setfield(vm, -2, "state");
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

int Script::gameui_phone_reminders(lua_State* vm)
{
    return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
}

// vise.gameui.phone.app_lock(id, locked) -> true | false, reason
int Script::gameui_phone_app_lock(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_app_lock),
                           sizeof(bridge->phone_app_lock)) || !bridge->phone_app_lock)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id) || lua_type(vm, 2) != LUA_TBOOLEAN)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto& owned = script(vm).owned_phone_apps_;
    if (std::find(owned.begin(), owned.end(), id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    return push_gameui_ok(vm, bridge->phone_app_lock(bridge->ctx, id, lua_toboolean(vm, 2) ? 1 : 0));
}

int Script::gameui_phone_app_dot(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_app_dot),
                           sizeof(bridge->phone_app_dot)) || !bridge->phone_app_dot)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id) || lua_type(vm, 2) != LUA_TBOOLEAN)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto& owned = script(vm).owned_phone_apps_;
    if (std::find(owned.begin(), owned.end(), id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    return push_gameui_ok(vm, bridge->phone_app_dot(bridge->ctx, id, lua_toboolean(vm, 2) ? 1 : 0));
}

// A label hash: a nonzero 32-bit number.
bool read_gameui_hash(lua_State* vm, int index, uint32_t& hash)
{
    uint64_t value = 0u;
    if (lua_type(vm, index) != LUA_TNUMBER || !read_gameui_u64(vm, index, value) ||
        value == 0u || value > (std::numeric_limits<uint32_t>::max)())
        return false;
    hash = static_cast<uint32_t>(value);
    return true;
}

// vise.gameui.phone.label_watch(hash, on?) -> true | false, reason
int Script::gameui_phone_label_watch(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_label_watch),
                           sizeof(bridge->phone_label_watch)) || !bridge->phone_label_watch)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t hash = 0u;
    if (!read_gameui_hash(vm, 1, hash))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const int on = lua_isnoneornil(vm, 2) ? 1 : lua_toboolean(vm, 2);
    auto& owned = script(vm).owned_label_watches_;
    const auto it = std::find(owned.begin(), owned.end(), hash);
    if ((it != owned.end()) == (on != 0))
        return push_gameui_ok(vm, VISE_OK);
    if (on) {
        try {
            owned.reserve(owned.size() + 1u);
        } catch (...) {
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
        const vise_status_t status = bridge->phone_label_watch(bridge->ctx, hash, 1);
        if (status == VISE_OK)
            owned.push_back(hash);
        return push_gameui_ok(vm, status);
    }
    // Off always lets go of the hold; a status only tells about the rows.
    owned.erase(it);
    return push_gameui_ok(vm, bridge->phone_label_watch(bridge->ctx, hash, 0));
}

// vise.gameui.phone.label_show(hash, shown_hash) -> true | false, reason
int Script::gameui_phone_label_show(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_label_show),
                           sizeof(bridge->phone_label_show)) || !bridge->phone_label_show)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t hash = 0u;
    uint32_t shown = 0u;
    if (!read_gameui_hash(vm, 1, hash) || !read_gameui_hash(vm, 2, shown))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    return push_gameui_ok(vm, bridge->phone_label_show(bridge->ctx, hash, shown));
}

// vise.gameui.phone.select_watch(hash, on?) -> true | false, reason
int Script::gameui_phone_select_watch(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_select_watch(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t hash = 0u;
    if (!read_gameui_hash(vm, 1, hash))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const int on = lua_isnoneornil(vm, 2) ? 1 : lua_toboolean(vm, 2);
    auto& owned = script(vm).owned_select_watches_;
    const auto it = std::find(owned.begin(), owned.end(), hash);
    if ((it != owned.end()) == (on != 0))
        return push_gameui_ok(vm, VISE_OK);
    if (on) {
        try {
            owned.reserve(owned.size() + 1u);
        } catch (...) {
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
        const vise_status_t status = bridge->phone_select_watch(bridge->ctx, hash, 1);
        if (status == VISE_OK)
            owned.push_back(hash);
        return push_gameui_ok(vm, status);
    }
    owned.erase(it);
    return push_gameui_ok(vm, bridge->phone_select_watch(bridge->ctx, hash, 0));
}

// vise.gameui.phone.select_poll(hash) -> presses | false, reason
int Script::gameui_phone_select_poll(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_select_watch(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t hash = 0u;
    if (!read_gameui_hash(vm, 1, hash))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    uint32_t count = 0u;
    const vise_status_t status = bridge->phone_select_poll(bridge->ctx, hash, &count);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushnumber(vm, static_cast<double>(count));
    return 1;
}

// vise.gameui.phone.label_rows(hash, on?, header?) -> true | false, reason
int Script::gameui_phone_label_rows(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_label_rows),
                           sizeof(bridge->phone_label_rows)) || !bridge->phone_label_rows)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t hash = 0u;
    if (!read_gameui_hash(vm, 1, hash))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    int on = lua_isnoneornil(vm, 2) ? 1 : lua_toboolean(vm, 2);
    // A third argument false: the first row without the section's header.
    if (on != 0 && !lua_isnoneornil(vm, 3) && !lua_toboolean(vm, 3))
        on = 2;
    return push_gameui_ok(vm, bridge->phone_label_rows(bridge->ctx, hash, on));
}

bool gameui_contacts_present(const vise_gameui_api_v1& bridge) noexcept
{
    return gameui_bridge_has(bridge, offsetof(vise_gameui_api_v1, phone_contact_poll),
                             sizeof(bridge.phone_contact_poll)) &&
           bridge.phone_contact_add && bridge.phone_contact_remove && bridge.phone_contact_poll;
}

int Script::gameui_phone_contact_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_contacts_present(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t requested_id = 0u;
    uint64_t picture = 0u;
    if ((!lua_isnoneornil(vm, 4) && !read_gameui_id(vm, 4, requested_id)) ||
        !read_gameui_u64(vm, 3, picture) || lua_type(vm, 1) != LUA_TSTRING ||
        (!lua_isnoneornil(vm, 2) && lua_type(vm, 2) != LUA_TSTRING))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    std::size_t name_size = 0u;
    std::size_t subtitle_size = 0u;
    const char* name = lua_tolstring(vm, 1, &name_size);
    const bool has_subtitle = lua_type(vm, 2) == LUA_TSTRING;
    const char* subtitle = has_subtitle ? lua_tolstring(vm, 2, &subtitle_size) : "";
    if (std::memchr(name, '\0', name_size) || std::memchr(subtitle, '\0', subtitle_size))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    auto& owned = script(vm).owned_phone_contacts_;
    if (requested_id != 0u &&
        std::find(owned.begin(), owned.end(), requested_id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);

    uint32_t id = 0u;
    if (requested_id == 0u) {
        try {
            owned.reserve(owned.size() + 1u);
        } catch (...) {
            return push_gameui_status(vm, VISE_ERR_UNAVAILABLE);
        }
    }
    const auto status = bridge->phone_contact_add(
        bridge->ctx, requested_id, name, subtitle, picture, &id);
    if (status == VISE_OK && requested_id == 0u)
        owned.push_back(id);
    return push_gameui_id(vm, status, id);
}

int Script::gameui_phone_contact_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_contacts_present(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& owned = script(vm).owned_phone_contacts_;
    const auto it = std::find(owned.begin(), owned.end(), id);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);

    const auto status = bridge->phone_contact_remove(bridge->ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
        owned.erase(it);
    return push_gameui_ok(vm, status);
}

int Script::gameui_phone_contact_poll(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_contacts_present(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto& owned = script(vm).owned_phone_contacts_;
    if (std::find(owned.begin(), owned.end(), id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);

    uint32_t called_id = 0u;
    const auto status = bridge->phone_contact_poll(bridge->ctx, id, &called_id);
    return push_gameui_id(vm, status, called_id);
}

// UTF-8 with no controls and no embedded NUL. `max_len` is the byte cap the
// Contacts row stores (255 for a name or subtitle, 63 for a choice).
bool plain_contact_text(const char* text, std::size_t size, std::size_t max_len, bool allow_empty) noexcept
{
    if (text == nullptr)
        return allow_empty && size == 0u;
    if (size > max_len || std::memchr(text, '\0', size) != nullptr)
        return false;
    if (size == 0u)
        return allow_empty;
    for (std::size_t i = 0; i < size; ++i) {
        const auto c = static_cast<unsigned char>(text[i]);
        if (c < 0x20u || c == 0x7Fu)
            return false;
    }
    return true;
}

// Choices stay alive in `storage` for the bridge call. Empty and nil are no choices.
bool read_callable_choices(
    lua_State* vm, int index, std::vector<std::string>& storage, std::vector<const char*>& pointers)
{
    storage.clear();
    pointers.clear();
    if (lua_isnoneornil(vm, index))
        return true;
    if (lua_type(vm, index) != LUA_TTABLE)
        return false;
    const int count = static_cast<int>(lua_objlen(vm, index));
    if (count < 0 || count > static_cast<int>(VISE_GAMEUI_PHONE_CONTACT_MAX_CHOICES))
        return false;
    storage.reserve(static_cast<std::size_t>(count));
    for (int i = 1; i <= count; ++i) {
        lua_rawgeti(vm, index, i);
        std::size_t len = 0u;
        const char* text = nullptr;
        const bool ok = lua_type(vm, -1) == LUA_TSTRING;
        if (ok)
            text = lua_tolstring(vm, -1, &len);
        lua_pop(vm, 1);
        if (!ok || !plain_contact_text(text, len, 63u, false))
            return false;
        storage.emplace_back(text, len);
    }
    pointers.reserve(storage.size());
    for (const auto& row : storage)
        pointers.push_back(row.c_str());
    return true;
}

bool read_choice_index(lua_State* vm, int index, int32_t& out)
{
    if (lua_type(vm, index) != LUA_TNUMBER)
        return false;
    const double value = lua_tonumber(vm, index);
    if (!std::isfinite(value) || value != std::floor(value) ||
        value < static_cast<double>(std::numeric_limits<int32_t>::min()) ||
        value > static_cast<double>(std::numeric_limits<int32_t>::max()))
        return false;
    out = static_cast<int32_t>(value);
    return true;
}

// vise.gameui.phone.contact_add(name, subtitle?, icon_key?, choices?, arm_call?, id?) -> id | false, reason
// Nil opts (no subtitle, icon, choices, or arm_call) arms a ringing call.
int Script::gameui_phone_contact_callable_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_contact_callable_add),
                           sizeof(bridge->phone_contact_callable_add)) ||
        !bridge->phone_contact_callable_add)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    if (lua_type(vm, 1) != LUA_TSTRING ||
        (!lua_isnoneornil(vm, 2) && lua_type(vm, 2) != LUA_TSTRING) ||
        (!lua_isnoneornil(vm, 5) && lua_type(vm, 5) != LUA_TBOOLEAN))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    std::size_t name_size = 0u;
    const char* name = lua_tolstring(vm, 1, &name_size);
    if (!plain_contact_text(name, name_size, 255u, false))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    std::size_t subtitle_size = 0u;
    const bool has_subtitle = lua_type(vm, 2) == LUA_TSTRING;
    const char* subtitle = has_subtitle ? lua_tolstring(vm, 2, &subtitle_size) : nullptr;
    if (has_subtitle && !plain_contact_text(subtitle, subtitle_size, 255u, true))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    uint64_t icon_key = 0u;
    if (!read_gameui_u64(vm, 3, icon_key))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    std::vector<std::string> choice_storage;
    std::vector<const char*> choices;
    if (!read_callable_choices(vm, 4, choice_storage, choices))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    int32_t arm_call = 1;
    if (lua_type(vm, 5) == LUA_TBOOLEAN)
        arm_call = lua_toboolean(vm, 5) != 0 ? 1 : 0;

    uint32_t requested_id = 0u;
    if (!lua_isnoneornil(vm, 6) && !read_gameui_id(vm, 6, requested_id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    auto& owned = script(vm).owned_callable_contacts_;
    if (requested_id != 0u && std::find(owned.begin(), owned.end(), requested_id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    if (requested_id == 0u) {
        try {
            owned.reserve(owned.size() + 1u);
        } catch (...) {
            return push_gameui_status(vm, VISE_ERR_UNAVAILABLE);
        }
    }

    const bool omit_opts = !has_subtitle && lua_isnoneornil(vm, 3) && lua_isnoneornil(vm, 4) &&
                           lua_isnoneornil(vm, 5);
    vise_gameui_phone_contact_opts_v1 opts{};
    const vise_gameui_phone_contact_opts_v1* opts_ptr = nullptr;
    if (!omit_opts) {
        opts.size = static_cast<uint32_t>(sizeof(opts));
        opts.subtitle = subtitle;
        opts.icon_key = icon_key;
        opts.choices = choices.empty() ? nullptr : choices.data();
        opts.choice_count = static_cast<uint32_t>(choices.size());
        opts.arm_call = arm_call;
        opts_ptr = &opts;
    }

    uint32_t id = 0u;
    const auto status =
        bridge->phone_contact_callable_add(bridge->ctx, requested_id, name, opts_ptr, &id);
    if (status == VISE_OK && requested_id == 0u)
        owned.push_back(id);
    return push_gameui_id(vm, status, id);
}

// vise.gameui.phone.contact_remove(id) -> true | false, reason
int Script::gameui_phone_contact_callable_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_contact_callable_remove),
                           sizeof(bridge->phone_contact_callable_remove)) ||
        !bridge->phone_contact_callable_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& owned = script(vm).owned_callable_contacts_;
    const auto it = std::find(owned.begin(), owned.end(), id);
    if (it == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);

    const auto status = bridge->phone_contact_callable_remove(bridge->ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
        owned.erase(it);
    return push_gameui_ok(vm, status);
}

// vise.gameui.phone.contact_clear() -> true | false, reason
// Drops only the callable rows this script registered.
int Script::gameui_phone_contact_callable_clear(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_contact_callable_remove),
                           sizeof(bridge->phone_contact_callable_remove)) ||
        !bridge->phone_contact_callable_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    auto& owned = script(vm).owned_callable_contacts_;
    vise_status_t failure = VISE_OK;
    std::size_t index = owned.size();
    while (index > 0u) {
        --index;
        const auto status = bridge->phone_contact_callable_remove(bridge->ctx, owned[index]);
        if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
            owned.erase(owned.begin() + static_cast<std::ptrdiff_t>(index));
        else if (failure == VISE_OK)
            failure = status;
    }
    return push_gameui_ok(vm, failure);
}

// vise.gameui.phone.contact_poll(id) -> { kind, contact_id, choice, call_id } | false, reason
int Script::gameui_phone_contact_callable_poll(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_contact_callable_poll),
                           sizeof(bridge->phone_contact_callable_poll)) ||
        !bridge->phone_contact_callable_poll)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto& owned = script(vm).owned_callable_contacts_;
    if (std::find(owned.begin(), owned.end(), id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);

    vise_gameui_phone_contact_event_v1 event{};
    event.size = static_cast<uint32_t>(sizeof(event));
    const auto status = bridge->phone_contact_callable_poll(bridge->ctx, id, &event);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);

    const uint32_t kind = event.kind;
    const char* kind_name = "none";
    if (kind == static_cast<uint32_t>(VISE_GAMEUI_PHONE_CONTACT_EVENT_SELECT))
        kind_name = "select";
    else if (kind == static_cast<uint32_t>(VISE_GAMEUI_PHONE_CONTACT_EVENT_CALL))
        kind_name = "call";
    else if (kind == static_cast<uint32_t>(VISE_GAMEUI_PHONE_CONTACT_EVENT_CHOICE))
        kind_name = "choice";

    lua_createtable(vm, 0, 4);
    lua_pushstring(vm, kind_name);
    lua_setfield(vm, -2, "kind");
    lua_pushnumber(vm, static_cast<double>(event.contact_id));
    lua_setfield(vm, -2, "contact_id");
    lua_pushnumber(vm, static_cast<double>(event.choice));
    lua_setfield(vm, -2, "choice");
    lua_pushnumber(vm, static_cast<double>(event.call_id));
    lua_setfield(vm, -2, "call_id");
    return 1;
}

// vise.gameui.phone.contact_choose(id, index) -> true | false, reason
// `index` is 0-based. This queues a choice and does not touch the controller.
int Script::gameui_phone_contact_callable_choose(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_contact_callable_choose),
                           sizeof(bridge->phone_contact_callable_choose)) ||
        !bridge->phone_contact_callable_choose)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t id = 0u;
    int32_t index = 0;
    if (!read_gameui_id(vm, 1, id) || !read_choice_index(vm, 2, index))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto& owned = script(vm).owned_callable_contacts_;
    if (std::find(owned.begin(), owned.end(), id) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);

    return push_gameui_ok(vm, bridge->phone_contact_callable_choose(bridge->ctx, id, index));
}

void Script::release_gameui_text_keys() noexcept
{
    if (gameui_text_keys_.empty())
        return;
    const auto* bridge = bound_gameui();
    if (bridge && gameui_has_text_keys(*bridge)) {
        for (const auto& entry : gameui_text_keys_) {
            for (uint32_t n = 0; n < entry.second; ++n)
                (void)bridge->text_key_release(bridge->ctx, entry.first);
        }
    }
    gameui_text_keys_.clear();
}

void Script::release_gameui_text_sets() noexcept
{
    const auto* bridge = bound_gameui();
    const bool can_clear = bridge && gameui_has_text_set(*bridge);
    auto* owners = runtime_ ? &runtime_->text_set_owners : nullptr;
    // Swap each pass so a text_clear that reenters text_set appends to an
    // empty list. A few passes cover that callback; the last one stops.
    for (int pass = 0; pass < 4 && !gameui_text_sets_.empty(); ++pass) {
        std::vector<uint32_t> hashes;
        hashes.swap(gameui_text_sets_);
        const bool last = pass == 3;
        for (const uint32_t hash : hashes) {
            if (!owners)
                continue;
            const auto it = owners->find(hash);
            if (it == owners->end() || it->second != text_owner_id_)
                continue;
            if (can_clear)
                (void)bridge->text_clear(bridge->ctx, hash);
            const bool reclaimed =
                !last && std::find(gameui_text_sets_.begin(), gameui_text_sets_.end(), hash) !=
                             gameui_text_sets_.end();
            if (reclaimed)
                continue;
            const auto live = owners->find(hash);
            if (live != owners->end() && live->second == text_owner_id_)
                owners->erase(live);
        }
    }
    gameui_text_sets_.clear();
}

void Script::release_owned_notices() noexcept
{
    if (owned_notices_.empty())
        return;
    std::vector<uint32_t> ids;
    ids.swap(owned_notices_);
    const auto* bridge = bound_gameui();
    if (!bridge || !bridge->notice_cancel)
        return;
    for (const uint32_t id : ids) {
        const vise_status_t status = bridge->notice_cancel(bridge->ctx, id);
        if (status != VISE_OK && status != VISE_ERR_NOT_FOUND) {
            try {
                owned_notices_.push_back(id);
            } catch (...) {
            }
        }
    }
}

void Script::release_gameui_settings_sections() noexcept
{
    if (owned_settings_sections_.empty())
        return;
    std::vector<uint32_t> ids;
    ids.swap(owned_settings_sections_);
    const auto* bridge = bound_gameui();
    if (!bridge || !bridge->settings_section_remove)
        return;
    for (std::size_t i = ids.size(); i-- > 0;) {
        const uint32_t id = ids[i];
        const vise_status_t status = bridge->settings_section_remove(bridge->ctx, id);
        if (status != VISE_OK && status != VISE_ERR_NOT_FOUND) {
            try {
                owned_settings_sections_.push_back(id);
            } catch (...) {
            }
            continue;
        }
        std::erase_if(owned_settings_rows_, [id](const OwnedSettingsRow& row) {
            return row.section == id;
        });
        if (!vm_)
            continue;
        for (auto& entry : gameui_setting_rows_) {
            if (entry.section == id && entry.callback != LUA_NOREF)
                lua_unref(vm_.get(), std::exchange(entry.callback, LUA_NOREF));
        }
    }
}

void Script::release_gameui_settings_rows() noexcept
{
    release_gameui_settings_sections();
    if (owned_settings_rows_.empty())
        return;
    std::vector<OwnedSettingsRow> rows;
    rows.swap(owned_settings_rows_);
    const auto* bridge = bound_gameui();
    if (!bridge || !bridge->settings_row_remove)
        return;
    for (const auto& row : rows)
        (void)bridge->settings_row_remove(bridge->ctx, row.id);
}

void Script::release_gameui_pictures() noexcept
{
    if (gameui_pictures_.empty())
        return;
    std::map<uint64_t, uint32_t> held;
    held.swap(gameui_pictures_);
    const auto* bridge = bound_gameui();
    if (!bridge || !bridge->picture_release)
        return;
    for (const auto& [key, count] : held) {
        for (uint32_t n = 0; n < count; ++n)
            (void)bridge->picture_release(bridge->ctx, key);
    }
}

bool Script::hold_gameui_picture_once(const vise_gameui_api_v1& bridge, uint64_t key) noexcept
{
    if (key == 0u || gameui_pictures_.find(key) != gameui_pictures_.end())
        return true;
    return hold_gameui_picture(bridge, key);
}

bool Script::hold_gameui_picture(const vise_gameui_api_v1& bridge, uint64_t key) noexcept
{
    if (key == 0u)
        return true;
    try {
        const auto it = gameui_pictures_.find(key);
        if (it == gameui_pictures_.end()) {
            gameui_pictures_.emplace(key, 1u);
            return true;
        }
        if (it->second == (std::numeric_limits<uint32_t>::max)()) {
            if (bridge.picture_release)
                (void)bridge.picture_release(bridge.ctx, key);
            return false;
        }
        ++it->second;
        return true;
    } catch (...) {
        if (bridge.picture_release)
            (void)bridge.picture_release(bridge.ctx, key);
        return false;
    }
}

void Script::release_gameui_entries() noexcept
{
    // Held even when this script owns no prompts, pages, or phone rows.
    // release_gameui_entries used to return before touching them.
    release_gameui_text_keys();
    release_gameui_text_sets();
    release_gameui_settings_rows();
    release_owned_notices();
    release_gameui_pictures();
    if (runtime_ && vm_) {
        const auto& owners = runtime_->station_owners;
        for (std::size_t i = owners.size(); i-- > 0;) {
            if (owners[i].first == this)
                (void)release_radio_station(owners[i].second, true);
        }
    }
    if (!vm_ || (owned_prompts_.empty() && owned_pause_rows_.empty() &&
                 owned_groups_.empty() && owned_pages_.empty() &&
                 owned_phone_contacts_.empty() && owned_callable_contacts_.empty() &&
                 owned_phone_apps_.empty() &&
                 owned_label_watches_.empty() && owned_select_watches_.empty() &&
                 owned_phone_call_id_ == 0u &&
                 owned_phone_overlay_token_ == 0u))
        return;
    const auto* bridge = gameui_bridge(vm_.get());
    if (bridge && bridge->prompt_hide) {
        for (const auto id : owned_prompts_)
            (void)bridge->prompt_hide(bridge->ctx, id);
    }
    owned_prompts_.clear();
    if (bridge && bridge->pause_row_remove) {
        for (const auto id : owned_pause_rows_)
            (void)bridge->pause_row_remove(bridge->ctx, id);
    }
    owned_pause_rows_.clear();
    if (bridge && bridge->group_close) {
        for (const auto id : owned_groups_)
            (void)bridge->group_close(bridge->ctx, id);
    }
    owned_groups_.clear();
    if (bridge && bridge->page_close) {
        for (const auto handle : owned_pages_)
            (void)bridge->page_close(bridge->ctx, handle);
    }
    owned_pages_.clear();
    if (bridge && bridge->phone_app_remove) {
        for (const auto id : owned_phone_apps_)
            (void)bridge->phone_app_remove(bridge->ctx, id);
    }
    owned_phone_apps_.clear();
    if (bridge && gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_label_watch),
                                    sizeof(bridge->phone_label_watch)) && bridge->phone_label_watch) {
        for (const auto hash : owned_label_watches_)
            (void)bridge->phone_label_watch(bridge->ctx, hash, 0);
    }
    owned_label_watches_.clear();
    if (bridge && gameui_has_select_watch(*bridge)) {
        for (const auto hash : owned_select_watches_)
            (void)bridge->phone_select_watch(bridge->ctx, hash, 0);
    }
    owned_select_watches_.clear();
    if (bridge && gameui_contacts_present(*bridge)) {
        for (const auto id : owned_phone_contacts_)
            (void)bridge->phone_contact_remove(bridge->ctx, id);
    }
    owned_phone_contacts_.clear();
    if (bridge &&
        gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_contact_callable_remove),
                          sizeof(bridge->phone_contact_callable_remove)) &&
        bridge->phone_contact_callable_remove) {
        for (const auto id : owned_callable_contacts_)
            (void)bridge->phone_contact_callable_remove(bridge->ctx, id);
    }
    owned_callable_contacts_.clear();
    if (owned_phone_call_id_ != 0u && bridge &&
        gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_call_end),
                          sizeof(bridge->phone_call_end)) &&
        bridge->phone_call_end) {
        (void)bridge->phone_call_end(bridge->ctx, owned_phone_call_id_);
    }
    owned_phone_call_id_ = 0u;
    if (owned_phone_overlay_token_ != 0u && bridge &&
        gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_overlay_set),
                          sizeof(bridge->phone_overlay_set)) &&
        bridge->phone_overlay_set) {
        (void)bridge->phone_overlay_set(bridge->ctx, owned_phone_overlay_token_, 0, nullptr);
    }
    owned_phone_overlay_token_ = 0u;
}

int Script::gameui_phone_reminder_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->phone_reminder_add)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* title = luaL_checkstring(vm, 1);
    const char* body = optional_gameui_text(vm, 2);
    uint32_t id = 0u;
    const vise_status_t status = bridge->phone_reminder_add(bridge->ctx, title, body, &id);
    return push_gameui_id(vm, status, id);
}

int Script::gameui_phone_message_send(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->phone_message_send)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* thread = luaL_checkstring(vm, 1);
    const char* body = luaL_checkstring(vm, 2);
    uint32_t id = 0u;
    const vise_status_t status = bridge->phone_message_send(bridge->ctx, thread, body, &id);
    return push_gameui_id(vm, status, id);
}

int Script::gameui_phone_feed_post(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->phone_feed_post)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* title = luaL_checkstring(vm, 1);
    const char* body = optional_gameui_text(vm, 2);
    uint64_t picture = 0u;
    if (!read_gameui_u64(vm, 3, picture)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "picture must be a 64-bit key");
        return 2;
    }
    uint32_t id = 0u;
    const vise_status_t status =
        bridge->phone_feed_post(bridge->ctx, title, body, picture, &id);
    return push_gameui_id(vm, status, id);
}

int Script::gameui_phone_wallpaper_set(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->phone_wallpaper_set)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint64_t picture = 0u;
    if (!read_gameui_u64(vm, 1, picture) || picture == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "picture must be a non-zero 64-bit key");
        return 2;
    }
    return push_gameui_ok(vm, bridge->phone_wallpaper_set(bridge->ctx, picture));
}

int Script::gameui_phone_picture_set(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->phone_picture_set)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint64_t picture = 0u;
    if (!read_gameui_u64(vm, 1, picture) || picture == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "picture must be a non-zero 64-bit key");
        return 2;
    }
    return push_gameui_ok(vm, bridge->phone_picture_set(bridge->ctx, picture));
}

int Script::gameui_phone_is_open(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_is_open),
                           sizeof(bridge->phone_is_open)) ||
        !bridge->phone_is_open) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    int32_t open = 0;
    const bool is_open =
        bridge->phone_is_open(bridge->ctx, &open) == VISE_OK && open != 0;
    lua_pushboolean(vm, is_open ? 1 : 0);
    return 1;
}

int Script::gameui_phone_screen_rect(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_screen_rect),
                           sizeof(bridge->phone_screen_rect)) ||
        !bridge->phone_screen_rect) {
        lua_pushnil(vm);
        return 1;
    }
    float x = 0.0f;
    float y = 0.0f;
    float w = 0.0f;
    float h = 0.0f;
    if (bridge->phone_screen_rect(bridge->ctx, &x, &y, &w, &h) != VISE_OK) {
        lua_pushnil(vm);
        return 1;
    }
    lua_pushnumber(vm, static_cast<double>(x));
    lua_pushnumber(vm, static_cast<double>(y));
    lua_pushnumber(vm, static_cast<double>(w));
    lua_pushnumber(vm, static_cast<double>(h));
    return 4;
}

int Script::gameui_phone_set_screen_rect(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_set_screen_rect),
                           sizeof(bridge->phone_set_screen_rect)) ||
        !bridge->phone_set_screen_rect) {
        return push_gameui_unavailable(vm);
    }
    const float x = check_finite_float(vm, 1, "phone.set_screen_rect x must be finite");
    const float y = check_finite_float(vm, 2, "phone.set_screen_rect y must be finite");
    const float w = check_finite_float(vm, 3, "phone.set_screen_rect w must be finite");
    const float h = check_finite_float(vm, 4, "phone.set_screen_rect h must be finite");
    return push_gameui_ok(vm, bridge->phone_set_screen_rect(bridge->ctx, x, y, w, h));
}

namespace {

bool read_phone_call_state_arg(
    lua_State* vm, int index, int32_t default_state, int32_t& out) noexcept
{
    if (lua_isnoneornil(vm, index)) {
        out = default_state;
        return true;
    }
    if (lua_type(vm, index) != LUA_TSTRING)
        return false;
    std::size_t len = 0u;
    const char* text = lua_tolstring(vm, index, &len);
    if (!text)
        return false;
    const std::string_view sv(text, len);
    if (sv == "ringing") {
        out = static_cast<int32_t>(VISE_GAMEUI_PHONE_CALL_RINGING);
        return true;
    }
    if (sv == "connected") {
        out = static_cast<int32_t>(VISE_GAMEUI_PHONE_CALL_CONNECTED);
        return true;
    }
    return false;
}

const char* phone_call_state_name(uint32_t state) noexcept
{
    switch (state) {
    case VISE_GAMEUI_PHONE_CALL_RINGING:
        return "ringing";
    case VISE_GAMEUI_PHONE_CALL_CONNECTED:
        return "connected";
    case VISE_GAMEUI_PHONE_CALL_ENDED:
        return "ended";
    default:
        return "idle";
    }
}

} // namespace

// vise.gameui.phone.call_show(caller, status?, icon_key?, bg_key?, state?) -> id [, "unavailable"] | false, reason
int Script::gameui_phone_call_show(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_call_show),
                           sizeof(bridge->phone_call_show)) ||
        !bridge->phone_call_show)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    if (lua_type(vm, 1) != LUA_TSTRING ||
        (!lua_isnoneornil(vm, 2) && lua_type(vm, 2) != LUA_TSTRING))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    std::size_t caller_len = 0u;
    const char* caller = lua_tolstring(vm, 1, &caller_len);
    std::size_t status_len = 0u;
    const char* status_text = lua_type(vm, 2) == LUA_TSTRING ? lua_tolstring(vm, 2, &status_len) : "";
    if (!caller || caller_len == 0u || std::memchr(caller, '\0', caller_len) ||
        (status_text && std::memchr(status_text, '\0', status_len)))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    uint64_t icon_key = 0u;
    uint64_t background_key = 0u;
    int32_t initial_state = static_cast<int32_t>(VISE_GAMEUI_PHONE_CALL_RINGING);
    if (!read_gameui_u64(vm, 3, icon_key) || !read_gameui_u64(vm, 4, background_key) ||
        !read_phone_call_state_arg(vm, 5, static_cast<int32_t>(VISE_GAMEUI_PHONE_CALL_RINGING),
                                   initial_state))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    uint32_t id = 0u;
    const vise_status_t status = bridge->phone_call_show(
        bridge->ctx, caller, status_text, icon_key, background_key, initial_state, &id);
    if (id != 0u && (status == VISE_OK || status == VISE_ERR_UNAVAILABLE)) {
        script(vm).owned_phone_call_id_ = id;
        lua_pushnumber(vm, static_cast<double>(id));
        if (status == VISE_ERR_UNAVAILABLE) {
            lua_pushstring(vm, vise_status_name(status));
            return 2;
        }
        return 1;
    }
    return push_gameui_status(vm, status);
}

// vise.gameui.phone.call_update(id, caller?, status?, icon_key?, bg_key?, state?) -> true | false, reason
int Script::gameui_phone_call_update(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_call_update),
                           sizeof(bridge->phone_call_update)) ||
        !bridge->phone_call_update)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id) ||
        (!lua_isnoneornil(vm, 2) && lua_type(vm, 2) != LUA_TSTRING) ||
        (!lua_isnoneornil(vm, 3) && lua_type(vm, 3) != LUA_TSTRING))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    std::size_t caller_len = 0u;
    const char* caller = lua_type(vm, 2) == LUA_TSTRING ? lua_tolstring(vm, 2, &caller_len) : nullptr;
    std::size_t status_len = 0u;
    const char* status_text =
        lua_type(vm, 3) == LUA_TSTRING ? lua_tolstring(vm, 3, &status_len) : nullptr;
    if ((caller && std::memchr(caller, '\0', caller_len)) ||
        (status_text && std::memchr(status_text, '\0', status_len)))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    uint64_t icon_key = 0u;
    uint64_t background_key = 0u;
    int32_t next_state = -1;
    if (!read_gameui_u64(vm, 4, icon_key) || !read_gameui_u64(vm, 5, background_key) ||
        !read_phone_call_state_arg(vm, 6, -1, next_state))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    if (script(vm).owned_phone_call_id_ != id)
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);

    return push_gameui_ok(
        vm, bridge->phone_call_update(bridge->ctx, id, caller, status_text, icon_key,
                                      background_key, next_state));
}

// vise.gameui.phone.call_end(id?) -> true | false, reason
int Script::gameui_phone_call_end(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_call_end),
                           sizeof(bridge->phone_call_end)) ||
        !bridge->phone_call_end)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    auto& owned_id = script(vm).owned_phone_call_id_;
    uint32_t id = 0u;
    if (lua_isnoneornil(vm, 1)) {
        if (owned_id == 0u) {
            lua_pushboolean(vm, 1);
            return 1;
        }
        id = owned_id;
    } else {
        if (!read_gameui_id(vm, 1, id))
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        if (owned_id != id)
            return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    }

    const vise_status_t status = bridge->phone_call_end(bridge->ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
        owned_id = 0u;
    return push_gameui_ok(vm, status);
}

// vise.gameui.phone.call_state() -> table | false, reason
int Script::gameui_phone_call_state(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_call_state),
                           sizeof(bridge->phone_call_state)) ||
        !bridge->phone_call_state)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    vise_gameui_phone_call_info_t info{};
    info.size = static_cast<uint32_t>(sizeof(info));
    const vise_status_t status = bridge->phone_call_state(bridge->ctx, &info);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);

    lua_createtable(vm, 0, 6);
    lua_pushstring(vm, phone_call_state_name(info.state));
    lua_setfield(vm, -2, "state");
    lua_pushnumber(vm, static_cast<double>(info.active_id));
    lua_setfield(vm, -2, "active_id");
    lua_pushboolean(vm, info.screen_registered != 0u ? 1 : 0);
    lua_setfield(vm, -2, "screen_registered");
    lua_pushboolean(vm, info.applied != 0u ? 1 : 0);
    lua_setfield(vm, -2, "applied");
    lua_pushboolean(vm, info.is_on_call != 0u ? 1 : 0);
    lua_setfield(vm, -2, "is_on_call");
    lua_pushboolean(vm, info.can_launch != 0u ? 1 : 0);
    lua_setfield(vm, -2, "can_launch");
    return 1;
}

namespace {

const char* phone_focus_kind_name(uint32_t kind) noexcept
{
    switch (kind) {
    case VISE_GAMEUI_PHONE_FOCUS_VISE_APP:
        return "vise_app";
    case VISE_GAMEUI_PHONE_FOCUS_NATIVE_OVERLAY:
        return "native_overlay";
    case VISE_GAMEUI_PHONE_FOCUS_STOCK_APP:
        return "stock_app";
    default:
        return "none";
    }
}

} // namespace

// vise.gameui.phone.screen_state() -> table | false, reason
int Script::gameui_phone_screen_state(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_screen_state),
                           sizeof(bridge->phone_screen_state)) ||
        !bridge->phone_screen_state)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    vise_gameui_phone_state_v1 state{};
    state.size = static_cast<uint32_t>(sizeof(state));
    const vise_status_t status = bridge->phone_screen_state(bridge->ctx, &state);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);

    lua_createtable(vm, 0, 12);
    lua_pushboolean(vm, state.home_active != 0u ? 1 : 0);
    lua_setfield(vm, -2, "home_active");
    lua_pushboolean(vm, state.home_fill_active != 0u ? 1 : 0);
    lua_setfield(vm, -2, "home_fill_active");
    lua_pushboolean(vm, state.native_overlay_busy != 0u ? 1 : 0);
    lua_setfield(vm, -2, "native_overlay_busy");
    lua_pushnumber(vm, static_cast<double>(state.focused_app_id));
    lua_setfield(vm, -2, "focused_app_id");
    lua_pushstring(vm, phone_focus_kind_name(state.focused_app_kind));
    lua_setfield(vm, -2, "focused_app_kind");
    lua_pushnumber(vm, static_cast<double>(state.focused_tile_id));
    lua_setfield(vm, -2, "focused_tile_id");
    lua_pushnumber(vm, static_cast<double>(state.focused_slot));
    lua_setfield(vm, -2, "focused_slot");
    lua_pushnumber(vm, static_cast<double>(state.home_fill_generation));
    lua_setfield(vm, -2, "home_fill_generation");
    lua_pushnumber(vm, static_cast<double>(state.home_clear_generation));
    lua_setfield(vm, -2, "home_clear_generation");
    lua_pushnumber(vm, static_cast<double>(state.home_change_generation));
    lua_setfield(vm, -2, "home_change_generation");
    lua_pushnumber(vm, static_cast<double>(state.overlay_token));
    lua_setfield(vm, -2, "overlay_token");
    if (state.overlay_label[0] != '\0') {
        const auto* end =
            std::find(std::begin(state.overlay_label), std::end(state.overlay_label), '\0');
        lua_pushlstring(vm, state.overlay_label,
                        static_cast<std::size_t>(end - state.overlay_label));
        lua_setfield(vm, -2, "overlay_label");
    }
    return 1;
}

// vise.gameui.phone.overlay_set(token, active, label?) -> true | false, reason
int Script::gameui_phone_overlay_set(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, phone_overlay_set),
                           sizeof(bridge->phone_overlay_set)) ||
        !bridge->phone_overlay_set)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    if (lua_type(vm, 2) != LUA_TBOOLEAN)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const bool active = lua_toboolean(vm, 2) != 0;

    if (active) {
        uint32_t token = 0u;
        if (!read_gameui_id(vm, 1, token))
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        const char* label = nullptr;
        if (!lua_isnoneornil(vm, 3)) {
            if (lua_type(vm, 3) != LUA_TSTRING)
                return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
            std::size_t label_len = 0u;
            label = lua_tolstring(vm, 3, &label_len);
            if (!label || std::memchr(label, '\0', label_len))
                return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        }
        const vise_status_t status = bridge->phone_overlay_set(bridge->ctx, token, 1, label);
        if (status == VISE_OK)
            script(vm).owned_phone_overlay_token_ = token;
        return push_gameui_ok(vm, status);
    }

    auto& owned_token = script(vm).owned_phone_overlay_token_;
    uint32_t token = 0u;
    if (lua_isnoneornil(vm, 1)) {
        if (owned_token == 0u) {
            lua_pushboolean(vm, 1);
            return 1;
        }
        token = owned_token;
    } else if (lua_type(vm, 1) == LUA_TNUMBER && lua_tonumber(vm, 1) == 0.0) {
        token = 0u;
    } else if (!read_gameui_id(vm, 1, token)) {
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    }

    const vise_status_t status = bridge->phone_overlay_set(bridge->ctx, token, 0, nullptr);
    if (status == VISE_OK && (token == 0u || owned_token == token))
        owned_token = 0u;
    return push_gameui_ok(vm, status);
}

int Script::gameui_pause_row_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->pause_row_add)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* label = luaL_checkstring(vm, 1);
    return add_gameui_entry(vm, script(vm).owned_pause_rows_, bridge->pause_row_add, bridge->ctx,
                            label);
}

int Script::gameui_pause_row_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->pause_row_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    return remove_gameui_entry(vm, script(vm).owned_pause_rows_, bridge->pause_row_remove,
                               bridge->ctx);
}

int Script::gameui_settings_section_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->settings_section_add)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* name = luaL_checkstring(vm, 1);
    auto& owned = script(vm).owned_settings_sections_;
    try {
        owned.reserve(owned.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    uint32_t id = 0u;
    const vise_status_t status = bridge->settings_section_add(bridge->ctx, name, &id);
    if (status == VISE_OK && id != 0u)
        owned.push_back(id);
    return push_gameui_id(vm, status, id);
}

int Script::gameui_settings_section_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->settings_section_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const auto id = static_cast<uint32_t>(luaL_checkinteger(vm, 1));
    const vise_status_t status = bridge->settings_section_remove(bridge->ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND) {
        auto& self = script(vm);
        std::erase_if(self.owned_settings_sections_, [id](uint32_t section) { return section == id; });
        // The core drops every row of a removed section. Forget those ids so
        // unload does not call settings_row_remove for rows that are already gone.
        std::erase_if(self.owned_settings_rows_, [id](const OwnedSettingsRow& row) {
            return row.section == id;
        });
        for (auto& entry : script(vm).gameui_setting_rows_) {
            if (entry.section == id && entry.callback != LUA_NOREF)
                lua_unref(vm, std::exchange(entry.callback, LUA_NOREF));
        }
    }
    return push_gameui_ok(vm, status);
}

int Script::gameui_settings_row_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    const auto section = static_cast<uint32_t>(luaL_checkinteger(vm, 1));
    const char* label = luaL_checkstring(vm, 2);

    if (!bridge->settings_row_add_ex || (!lua_isnoneornil(vm, 5) && !bridge->settings_row_poll))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    constexpr int32_t kind = 0;
    if (!lua_isnoneornil(vm, 3) &&
        !(lua_type(vm, 3) == LUA_TNUMBER && lua_tonumber(vm, 3) == 0) &&
        !(lua_type(vm, 3) == LUA_TSTRING && lua_objlen(vm, 3) == 4u &&
          std::strcmp(lua_tostring(vm, 3), "bool") == 0)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "kind must be 0 or \"bool\" (the lent row is a switch)");
        return 2;
    }

    int32_t value = 0;
    if (!lua_isnoneornil(vm, 4)) {
        if (lua_isboolean(vm, 4))
            value = lua_toboolean(vm, 4) ? 1 : 0;
        else if (lua_type(vm, 4) == LUA_TNUMBER &&
                 (lua_tonumber(vm, 4) == 0 || lua_tonumber(vm, 4) == 1))
            value = lua_tonumber(vm, 4) == 1 ? 1 : 0;
        else {
            lua_pushboolean(vm, 0);
            lua_pushliteral(vm, "value must be false/0 or true/1");
            return 2;
        }
    }

    auto& self = script(vm);
    try {
        self.owned_settings_rows_.reserve(self.owned_settings_rows_.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }

    int callback_ref = LUA_NOREF;
    if (!lua_isnoneornil(vm, 5)) {
        if (lua_type(vm, 5) != LUA_TFUNCTION) {
            lua_pushboolean(vm, 0);
            lua_pushliteral(vm, "on_change must be a function");
            return 2;
        }
        auto& rows = self.gameui_setting_rows_;
        try {
            rows.reserve(rows.size() + 1u);
        } catch (...) {
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
        lua_pushvalue(vm, 5);
        callback_ref = lua_ref(vm, -1);
        lua_pop(vm, 1);
    }

    uint32_t id = 0u;
    const vise_status_t status = bridge->settings_row_add_ex(
        bridge->ctx, section, label, kind, value, &id);
    if (status != VISE_OK) {
        if (callback_ref != LUA_NOREF)
            lua_unref(vm, callback_ref);
        return push_gameui_status(vm, status);
    }
    if (id != 0u)
        self.owned_settings_rows_.push_back(OwnedSettingsRow{section, id});
    if (callback_ref != LUA_NOREF)
        self.gameui_setting_rows_.push_back({section, id, callback_ref});
    return push_gameui_id(vm, status, id);
}

int Script::gameui_settings_row_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->settings_row_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const auto id = static_cast<uint32_t>(luaL_checkinteger(vm, 1));
    const vise_status_t status = bridge->settings_row_remove(bridge->ctx, id);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND) {
        std::erase_if(script(vm).owned_settings_rows_, [id](const OwnedSettingsRow& row) {
            return row.id == id;
        });
        for (auto& entry : script(vm).gameui_setting_rows_) {
            if (entry.id == id && entry.callback != LUA_NOREF)
                lua_unref(vm, std::exchange(entry.callback, LUA_NOREF));
        }
    }
    return push_gameui_ok(vm, status);
}

int Script::gameui_radio_station_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->radio_station_add)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* label = luaL_checkstring(vm, 1);
    uint64_t picture = 0u;
    if (!read_gameui_u64(vm, 2, picture)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "picture must be a 64-bit key");
        return 2;
    }
    auto& self = script(vm);
    auto& owners = self.runtime_->station_owners;
    try {
        owners.reserve(owners.size() + 1u);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    uint32_t id = 0u;
    const auto status = bridge->radio_station_add(bridge->ctx, label, picture, &id);
    if (status != VISE_OK || id == 0u)
        return push_gameui_status(vm, status == VISE_OK ? VISE_ERR_INTERNAL : status);
    const Runtime::StationOwner owner{&self, id};
    if (std::find(owners.begin(), owners.end(), owner) == owners.end())
        owners.push_back(owner);
    return push_gameui_id(vm, status, id);
}

vise_status_t Script::release_radio_station(uint32_t id, bool discard) noexcept
{
    auto& owners = runtime_->station_owners;
    const auto it = std::find(owners.begin(), owners.end(), Runtime::StationOwner{this, id});
    if (it == owners.end())
        return VISE_ERR_NOT_FOUND;

    vise_status_t status = VISE_OK;
    const bool shared = std::any_of(owners.begin(), owners.end(), [this, id](const auto& owner) {
        return owner.first != this && owner.second == id;
    });
    if (!shared) {
        const auto* bridge = gameui_bridge(vm_.get());
        status = bridge && bridge->radio_station_remove
                     ? bridge->radio_station_remove(bridge->ctx, id)
                     : VISE_ERR_NOT_SUPPORTED;
    }
    if (discard || status == VISE_OK || status == VISE_ERR_NOT_FOUND)
        owners.erase(it);
    return status;
}

int Script::gameui_radio_station_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->radio_station_remove)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t id = 0u;
    if (!read_gameui_id(vm, 1, id))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    return push_gameui_ok(vm, script(vm).release_radio_station(id, false));
}

int Script::gameui_radio_tile_set(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->radio_tile_set)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t station = 0u;
    if (!read_gameui_id(vm, 1, station))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    const auto& self = script(vm);
    const auto& owners = self.runtime_->station_owners;
    if (std::find(owners.begin(), owners.end(), Runtime::StationOwner{&self, station}) == owners.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    uint64_t picture = 0u;
    if (!read_gameui_u64(vm, 2, picture) || picture == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "picture must be a non-zero 64-bit key");
        return 2;
    }
    return push_gameui_ok(vm, bridge->radio_tile_set(bridge->ctx, station, picture));
}

int push_gameui_picture_key(lua_State* vm, uint64_t key)
{
    std::array<char, 19> text{};
    std::snprintf(text.data(), text.size(), "0x%016llX",
                  static_cast<unsigned long long>(key));
    lua_pushstring(vm, text.data());
    return 1;
}

int Script::gameui_picture_load(lua_State* vm)
{
    auto& self = script(vm);
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->picture_load)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const char* path = luaL_checkstring(vm, 1);
    const char* name = lua_isnoneornil(vm, 2) ? nullptr : luaL_checkstring(vm, 2);

    std::string resolved_path;
    std::string prefixed_name;
    const std::string_view path_view(path);
    if (self.package() && path_view.starts_with("@/")) {
        const auto asset = self.package_asset(path_view);
        if (!asset)
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        const std::u8string utf8 = asset->u8string();
        resolved_path.assign(reinterpret_cast<const char*>(utf8.data()), utf8.size());
        path = resolved_path.c_str();
    }
    if (const auto* package = self.package()) {
        // The game's picture dictionary is global, so a package's default name lives
        // under its id: two packages may both ship "icon.png". A subdirectory below
        // assets/ is part of the name, so `@/assets/a/icon.png` and
        // `@/assets/b/icon.png` stay distinct. An explicit name is the caller's key
        // for the dictionary and joaat lookup: pass it through unchanged.
        if (name == nullptr) {
            std::string_view identity = path_view;
            if (identity.starts_with("@/")) {
                identity.remove_prefix(2u);
                if (identity.starts_with("assets/"))
                    identity.remove_prefix(7u);
            } else {
                const std::size_t slash = identity.find_last_of("/\\");
                if (slash != std::string_view::npos)
                    identity.remove_prefix(slash + 1u);
            }
            const std::size_t dot = identity.rfind('.');
            std::string extension;
            if (dot != std::string_view::npos && dot > 0u) {
                extension.assign(identity.substr(dot + 1u));
                for (char& c : extension) {
                    if (c >= 'A' && c <= 'Z')
                        c = static_cast<char>(c - 'A' + 'a');
                }
                identity = identity.substr(0u, dot);
            }
            prefixed_name = package->id + "/";
            prefixed_name.append(identity);
            // PNG keeps the documented extension-less default; other supported
            // formats carry their extension so icon.png and icon.jpg can coexist.
            if (!extension.empty() && extension != "png") {
                prefixed_name.push_back('.');
                prefixed_name.append(extension);
            }
            if (prefixed_name.size() > max_picture_name_bytes) {
                // Keep a bounded, deterministic key for deep package paths: the
                // dictionary refuses names over 255 bytes. An explicit name still
                // wins, and short paths keep the documented readable form.
                std::uint64_t hash = 14695981039346656037ull;
                for (const unsigned char byte : prefixed_name) {
                    hash ^= byte;
                    hash *= 1099511628211ull;
                }
                std::array<char, 20> suffix{};
                std::snprintf(suffix.data(), suffix.size(), "/%016llx",
                              static_cast<unsigned long long>(hash));
                prefixed_name.assign(package->id);
                prefixed_name.append(suffix.data());
            }
            name = prefixed_name.c_str();
        }
    }

    uint64_t key = 0u;
    const vise_status_t status = bridge->picture_load(bridge->ctx, path, name, &key);
    if (status == VISE_ERR_NOT_SUPPORTED) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "not_supported: the texture-from-pixels insertion path is "
                            "unverified; see docs/game-ui-native-bridge.md");
        return 2;
    }
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    if (!script(vm).hold_gameui_picture(*bridge, key))
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    return push_gameui_picture_key(vm, key);
}

int Script::screen_png(lua_State* vm, bool from_rgba)
{
    auto fail = [vm](const char* reason) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, reason);
        return 2;
    };
    auto& self = script(vm);
    if (!self.runtime_ || !self.runtime_->directory)
        return fail("PNG export requires a watched scripts directory");
    if (lua_type(vm, 1) != LUA_TSTRING) return fail("expected relative PNG path");
    size_t length{};
    const char* name = lua_tolstring(vm, 1, &length);
    const auto integer = [vm](int index, unsigned minimum, unsigned maximum, unsigned& value) {
        if (lua_type(vm, index) != LUA_TNUMBER) return false;
        const double n = lua_tonumber(vm, index);
        if (!(n >= minimum && n <= maximum && n == std::trunc(n))) return false;
        value = static_cast<unsigned>(n);
        return true;
    };
    unsigned width{}, height{};
    const void* pixels = nullptr;
    if (from_rgba) {
        if (!integer(2, 1, 4096, width) || !integer(3, 1, 4096, height))
            return fail("width and height must be integers in 1..4096");
        size_t bytes{};
        if (lua_type(vm, 4) == LUA_TSTRING) pixels = lua_tolstring(vm, 4, &bytes);
        if (lua_type(vm, 4) == LUA_TBUFFER) pixels = lua_tobuffer(vm, 4, &bytes);
        if (!pixels || bytes != width * height * 4u) return fail("expected width * height * 4 RGBA8 bytes");
    }

    vise::luau::png::Options opts{};
    const int table = from_rgba ? 5 : 2;
    if (!lua_isnoneornil(vm, table)) {
        if (!lua_istable(vm, table)) return fail("expected PNG options table");
        unsigned fields = 0;
        lua_pushnil(vm);
        while (lua_next(vm, table)) {
            if (lua_type(vm, -2) != LUA_TSTRING) return fail("unknown PNG option");
            size_t len{};
            const char* key = lua_tolstring(vm, -2, &len);
            const std::string_view field(key, len);
            unsigned* value = nullptr;
            if (field == "x") { value = &opts.x; fields |= 1u; }
            else if (field == "y") { value = &opts.y; fields |= 2u; }
            else if (field == "w") { value = &opts.w; fields |= 4u; }
            else if (field == "h") { value = &opts.h; fields |= 8u; }
            else if (field == "max_width") value = &opts.max_width;
            else if (field == "max_height") value = &opts.max_height;
            else return fail("unknown PNG option");
            if (!integer(-1, field == "x" || field == "y" ? 0u : 1u, 8192u, *value))
                return fail("invalid PNG dimension");
            lua_pop(vm, 1);
        }
        if (fields && fields != 15u) return fail("crop requires x, y, w and h");
    }
    const auto result = vise::luau::png::save(self.runtime_->directory->directory(),
        {name, length}, opts, static_cast<const std::uint8_t*>(pixels), width, height, self.host_.has_natives());
    if (result.error) return fail(result.error);
    lua_pushboolean(vm, 1);
    lua_pushinteger(vm, static_cast<int>(result.width));
    lua_pushinteger(vm, static_cast<int>(result.height));
    return 3;
}

int Script::gameui_picture_rgba(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, picture_rgba),
                           sizeof(bridge->picture_rgba)) || !bridge->picture_rgba)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    std::size_t name_len = 0u;
    const char* name = lua_type(vm, 1) == LUA_TSTRING ? lua_tolstring(vm, 1, &name_len) : nullptr;
    if (!name || name_len == 0u || name_len > 255u || std::memchr(name, '\0', name_len)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "name must be a non-empty string of at most 255 bytes without NUL");
        return 2;
    }

    const double width = lua_tonumber(vm, 2);
    const double height = lua_tonumber(vm, 3);
    if (lua_type(vm, 2) != LUA_TNUMBER || lua_type(vm, 3) != LUA_TNUMBER ||
        !(width >= 1.0 && width <= 4096.0 && height >= 1.0 && height <= 4096.0) ||
        std::trunc(width) != width || std::trunc(height) != height) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "width and height must be integers in 1..4096");
        return 2;
    }
    const auto w = static_cast<uint32_t>(width);
    const auto h = static_cast<uint32_t>(height);
    std::size_t byte_len = 0u;
    const void* pixels = nullptr;
    if (lua_type(vm, 4) == LUA_TBUFFER)
        pixels = lua_tobuffer(vm, 4, &byte_len);
    else if (lua_type(vm, 4) == LUA_TSTRING)
        pixels = lua_tolstring(vm, 4, &byte_len);
    if (!pixels || byte_len != static_cast<std::size_t>(w) * h * 4u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "pixels must be a buffer or string of width * height * 4 RGBA8 bytes");
        return 2;
    }

    uint64_t key = 0u;
    const auto status = bridge->picture_rgba(
        bridge->ctx, name, w, h, static_cast<const uint8_t*>(pixels), byte_len, &key);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    if (!script(vm).hold_gameui_picture(*bridge, key))
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    return push_gameui_picture_key(vm, key);
}

int Script::gameui_raster_frame(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, raster_frame),
                           sizeof(bridge->raster_frame)) ||
        !bridge->raster_frame)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);

    std::size_t name_len = 0u;
    const char* name = lua_type(vm, 1) == LUA_TSTRING ? lua_tolstring(vm, 1, &name_len) : nullptr;
    if (!name || name_len == 0u || name_len > 255u || std::memchr(name, '\0', name_len)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "name must be a non-empty string of at most 255 bytes without NUL");
        return 2;
    }
    const double width = lua_tonumber(vm, 2);
    const double height = lua_tonumber(vm, 3);
    if (lua_type(vm, 2) != LUA_TNUMBER || lua_type(vm, 3) != LUA_TNUMBER ||
        !(width >= 1.0 && width <= 512.0 && height >= 1.0 && height <= 1024.0) ||
        std::trunc(width) != width || std::trunc(height) != height) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "width and height must be integers in 1..512 by 1..1024");
        return 2;
    }
    const auto w = static_cast<uint32_t>(width);
    const auto h = static_cast<uint32_t>(height);
    std::size_t cmd_len = 0u;
    const void* commands = nullptr;
    if (lua_type(vm, 4) == LUA_TBUFFER)
        commands = lua_tobuffer(vm, 4, &cmd_len);
    else if (lua_isnoneornil(vm, 4)) {
        commands = nullptr;
        cmd_len = 0u;
    } else {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "commands must be a buffer");
        return 2;
    }
    if (cmd_len > (1u << 20)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "commands must be at most 1 MiB");
        return 2;
    }

    vise_gameui_raster_image_v1 images[64]{};
    uint32_t image_count = 0u;
    if (!lua_isnoneornil(vm, 5)) {
        if (lua_type(vm, 5) != LUA_TTABLE) {
            lua_pushboolean(vm, 0);
            lua_pushliteral(vm, "images must be a table or nil");
            return 2;
        }
        const int n = lua_objlen(vm, 5);
        if (n < 0 || n > 64) {
            lua_pushboolean(vm, 0);
            lua_pushliteral(vm, "images must hold at most 64 pictures");
            return 2;
        }
        for (int i = 1; i <= n; ++i) {
            lua_rawgeti(vm, 5, i);
            if (lua_type(vm, -1) != LUA_TTABLE) {
                lua_pop(vm, 1);
                lua_pushboolean(vm, 0);
                lua_pushliteral(vm, "each image must be a table");
                return 2;
            }
            lua_getfield(vm, -1, "id");
            lua_getfield(vm, -2, "width");
            lua_getfield(vm, -3, "height");
            lua_getfield(vm, -4, "rgba");
            const double id = lua_tonumber(vm, -4);
            const double iw = lua_tonumber(vm, -3);
            const double ih = lua_tonumber(vm, -2);
            std::size_t pixel_len = 0u;
            const void* pixels = nullptr;
            if (lua_type(vm, -1) == LUA_TBUFFER)
                pixels = lua_tobuffer(vm, -1, &pixel_len);
            else if (lua_type(vm, -1) == LUA_TSTRING)
                pixels = lua_tolstring(vm, -1, &pixel_len);
            const bool dims = lua_type(vm, -4) == LUA_TNUMBER && lua_type(vm, -3) == LUA_TNUMBER &&
                              lua_type(vm, -2) == LUA_TNUMBER && id >= 0.0 && id <= 65535.0 &&
                              std::trunc(id) == id && iw >= 1.0 && ih >= 1.0 &&
                              iw <= 4096.0 && ih <= 4096.0 && std::trunc(iw) == iw && std::trunc(ih) == ih;
            const auto image_w = static_cast<uint32_t>(iw);
            const auto image_h = static_cast<uint32_t>(ih);
            if (!dims || !pixels ||
                pixel_len != static_cast<std::size_t>(image_w) * image_h * 4u) {
                lua_pop(vm, 5);
                lua_pushboolean(vm, 0);
                lua_pushliteral(vm, "image id, width, height or rgba is invalid");
                return 2;
            }
            images[image_count].id = static_cast<uint16_t>(id);
            images[image_count].width = image_w;
            images[image_count].height = image_h;
            images[image_count].rgba = static_cast<const uint8_t*>(pixels);
            ++image_count;
            lua_pop(vm, 5);
        }
    }

    uint64_t key = 0u;
    int32_t skipped = 0;
    const auto status = bridge->raster_frame(
        bridge->ctx, name, w, h, static_cast<const uint8_t*>(commands), cmd_len,
        image_count ? images : nullptr, image_count, &key, &skipped);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    if (!script(vm).hold_gameui_picture_once(*bridge, key))
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    push_gameui_picture_key(vm, key);
    if (skipped == 1) {
        lua_pushliteral(vm, "unchanged");
        return 2;
    }
    if (skipped == 2) {
        lua_pushliteral(vm, "retained");
        return 2;
    }
    return 1;
}

int Script::gameui_sprite_budget(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, sprite_budget),
                           sizeof(bridge->sprite_budget)) ||
        !bridge->sprite_budget)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    vise_gameui_sprite_budget_v1 budget{};
    budget.size = sizeof(budget);
    const auto status = bridge->sprite_budget(bridge->ctx, &budget);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_createtable(vm, 0, 7);
    lua_pushinteger(vm, budget.frame);
    lua_setfield(vm, -2, "frame");
    lua_pushinteger(vm, budget.current);
    lua_setfield(vm, -2, "current");
    lua_pushinteger(vm, budget.peak);
    lua_setfield(vm, -2, "peak");
    lua_pushinteger(vm, budget.cap);
    lua_setfield(vm, -2, "cap");
    lua_pushinteger(vm, budget.warn_at);
    lua_setfield(vm, -2, "warn");
    lua_pushboolean(vm, budget.current >= budget.cap);
    lua_setfield(vm, -2, "over");
    lua_pushinteger(vm, budget.other);
    lua_setfield(vm, -2, "other");
    return 1;
}

int Script::gameui_picture_release(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->picture_release)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint64_t key = 0u;
    if (!read_gameui_u64(vm, 1, key) || key == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "key must be a non-zero 64-bit key (number or 0x string)");
        return 2;
    }
    const vise_status_t status = bridge->picture_release(bridge->ctx, key);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND) {
        auto& held = script(vm).gameui_pictures_;
        const auto it = held.find(key);
        if (it != held.end()) {
            // NOT_FOUND means the key is already gone, so every local hold is stale.
            if (status == VISE_ERR_NOT_FOUND || it->second <= 1u)
                held.erase(it);
            else
                --it->second;
        }
    }
    return push_gameui_ok(vm, status);
}

// vise.gameui.mission_flag() -> true while a mission holds the flag
// SET_MISSION_FLAG sets, false when not, or nil and why.
int Script::gameui_mission_flag(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, mission_flag_get),
                           sizeof(bridge->mission_flag_get)) ||
        !bridge->mission_flag_get) {
        lua_pushnil(vm);
        lua_pushstring(vm, vise_status_name(VISE_ERR_UNAVAILABLE));
        return 2;
    }
    int32_t on = 0;
    const vise_status_t status = bridge->mission_flag_get(bridge->ctx, &on);
    if (status != VISE_OK) {
        lua_pushnil(vm);
        lua_pushstring(vm, vise_status_name(status));
        return 2;
    }
    lua_pushboolean(vm, on != 0);
    return 1;
}

namespace {

// The bridge takes the name NUL-terminated: one with a NUL inside would reach
// it cut short, as another name.
const char* check_save_name(lua_State* vm)
{
    std::size_t length = 0u;
    const char* name = luaL_checklstring(vm, 1, &length);
    if (std::strlen(name) != length)
        luaL_argerror(vm, 1, "a save name holds no NUL");
    return name;
}

} // namespace

// vise.gameui.save_get(name) -> generation, payload (nil when the loaded
// save had none of that name), plus "not_read" when the name could not be
// read for this load (the nil says nothing then); or false and why.
int Script::gameui_save_get(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, save_data_get),
                           sizeof(bridge->save_data_get)) ||
        !bridge->save_data_get)
        return push_gameui_unavailable(vm);
    const char* name = check_save_name(vm);
    char buffer[4096];
    uint64_t generation = 0u;
    uint32_t size = 0u;
    int32_t present = 0;
    const vise_status_t status = bridge->save_data_get(bridge->ctx, name, &generation, buffer,
                                                       sizeof(buffer), &size, &present);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    lua_pushnumber(vm, static_cast<double>(generation));
    if (present < 0) {
        lua_pushnil(vm);
        lua_pushstring(vm, "not_read");
        return 3;
    }
    if (present)
        lua_pushlstring(vm, buffer, size);
    else
        lua_pushnil(vm);
    return 2;
}

// vise.gameui.save_set(name, generation, payload) -> true, or false and why
// ("not_found": a load came between, or the name was not read at it).
int Script::gameui_save_set(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, save_data_set),
                           sizeof(bridge->save_data_set)) ||
        !bridge->save_data_set)
        return push_gameui_unavailable(vm);
    const char* name = check_save_name(vm);
    // A rejected reload keeps the old script running; a payload set by its
    // failed candidate would still go into the next save.
    if (script(vm).loading_)
        luaL_errorL(vm, "vise.gameui.save_set is not available while the script loads; call it from a tick");
    const double generation = luaL_checknumber(vm, 2);
    if (!std::isfinite(generation) || generation < 0.0 || generation > 9007199254740992.0 ||
        generation != std::floor(generation))
        luaL_argerror(vm, 2, "expected a generation from save_get");
    std::size_t size = 0u;
    const char* data = luaL_checklstring(vm, 3, &size);
    if (size > 4096u)
        luaL_argerror(vm, 3, "at most 4096 bytes");
    return push_gameui_ok(vm, bridge->save_data_set(bridge->ctx, name, static_cast<uint64_t>(generation),
                                                    data, static_cast<uint32_t>(size)));
}

// vise.gameui.save_reset() -> generation now current, or false and why.
// Emits vise.save.new_game with { generation = n } when the bus is up.
int Script::gameui_save_reset(lua_State* vm)
{
    auto& self = script(vm);
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, save_data_reset),
                           sizeof(bridge->save_data_reset)) ||
        !bridge->save_data_reset)
        return push_gameui_unavailable(vm);
    if (self.loading_)
        luaL_errorL(vm, "vise.gameui.save_reset is not available while the script loads; call it from a tick");
    uint64_t generation = 0u;
    const vise_status_t status = bridge->save_data_reset(bridge->ctx, &generation);
    if (status != VISE_OK)
        return push_gameui_status(vm, status);
    if (self.event_bus_ && self.event_bus_->emit_depth() < max_event_emit_depth) {
        vise::luau::DataObject body;
        body.emplace("generation", vise::luau::DataValue(static_cast<double>(generation)));
        const vise::luau::DataValue payload(std::move(body));
        const bool allow_natives =
            (self.ui_bridge_active_ == nullptr) && (self.current_ != nullptr || self.in_tick_event_);
        (void)self.event_bus_->emit(&self, "vise.save.new_game", payload, allow_natives, false, false);
        self.forward_event_to_host("vise.save.new_game", payload);
    }
    lua_pushnumber(vm, static_cast<double>(generation));
    return 1;
}

int Script::gameui_picture_bind(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!bridge->picture_bind)
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint64_t asset_key = 0u;
    uint64_t picture_key = 0u;
    // No picture (nil or 0) removes the asset's alias.
    if (!read_gameui_u64(vm, 1, asset_key) || !read_gameui_u64(vm, 2, picture_key) ||
        asset_key == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "asset must be a non-zero 64-bit key, picture a 64-bit key or nil");
        return 2;
    }
    return push_gameui_ok(
        vm, bridge->picture_bind(bridge->ctx, asset_key, picture_key));
}

// vise.gameui.texture_set(key) -> true (loaded), false (loading), or nil and
// why. Asks the game to load one of its texture sets, or one single UI picture,
// and holds it until texture_set_release(key); one the game has loaded already
// is not held.
int Script::gameui_texture_set(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, texture_set_request),
                           sizeof(bridge->texture_set_request)) ||
        !bridge->texture_set_request || !bridge->texture_set_release) {
        lua_pushnil(vm);
        lua_pushliteral(vm, "game ui bridge unavailable");
        return 2;
    }
    uint64_t key = 0u;
    if (!read_gameui_u64(vm, 1, key) || key == 0u) {
        lua_pushnil(vm);
        lua_pushliteral(vm, "key must be a non-zero 64-bit key (number or 0x string)");
        return 2;
    }
    int32_t loaded = 0;
    const vise_status_t status = bridge->texture_set_request(bridge->ctx, key, &loaded);
    if (status != VISE_OK) {
        lua_pushnil(vm);
        lua_pushstring(vm, vise_status_name(status));
        return 2;
    }
    auto& self = script(vm);
    auto& used = self.texture_sets_used_;
    if (std::find(used.begin(), used.end(), key) == used.end()) {
        used.push_back(key);
        if (const Runtime* runtime = self.owner_runtime()) {
            std::lock_guard<std::mutex> guard(runtime->texture_set_users_mutex);
            ++runtime->texture_set_users[key];
        }
    }
    lua_pushboolean(vm, loaded != 0 ? 1 : 0);
    return 1;
}

vise_status_t Script::release_texture_set(uint64_t key, bool discard) noexcept
{
    const auto it = std::find(texture_sets_used_.begin(), texture_sets_used_.end(), key);
    if (it == texture_sets_used_.end())
        return VISE_ERR_NOT_FOUND;

    const Runtime* runtime = owner_runtime();
    if (runtime) {
        std::lock_guard<std::mutex> guard(runtime->texture_set_users_mutex);
        const auto users = runtime->texture_set_users.find(key);
        if (users != runtime->texture_set_users.end() && users->second > 1u) {
            --users->second;
            texture_sets_used_.erase(it);
            return VISE_OK;
        }
    }

    // The host can temporarily refuse an off-thread release. Keep the final
    // owner for a later tick unless the script or bridge is going away.
    const auto* bridge = gameui_bridge(vm_.get());
    const auto status = bridge && bridge->texture_set_release
                            ? bridge->texture_set_release(bridge->ctx, key)
                            : VISE_ERR_UNAVAILABLE;
    if (discard || status == VISE_OK || status == VISE_ERR_NOT_FOUND) {
        texture_sets_used_.erase(it);
        if (runtime) {
            std::lock_guard<std::mutex> guard(runtime->texture_set_users_mutex);
            runtime->texture_set_users.erase(key);
        }
    }
    return status;
}

void Script::release_texture_sets() noexcept
{
    while (!texture_sets_used_.empty())
        (void)release_texture_set(texture_sets_used_.back(), true);
}

int Script::gameui_texture_set_release(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, texture_set_release),
                           sizeof(bridge->texture_set_release)) ||
        !bridge->texture_set_release)
        return push_gameui_unavailable(vm);
    uint64_t key = 0u;
    if (!read_gameui_u64(vm, 1, key) || key == 0u) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "key must be a non-zero 64-bit key (number or 0x string)");
        return 2;
    }
    return push_gameui_ok(vm, script(vm).release_texture_set(key, false));
}

namespace {

int push_gameui_atlas_table(lua_State* vm, const vise_gameui_atlas* atlas, const char* atlas_name)
{
    lua_createtable(vm, 0, 8);
    std::array<char, 19> key{};
    std::snprintf(key.data(), key.size(), "0x%016llX", static_cast<unsigned long long>(atlas->key));
    lua_pushstring(vm, key.data());
    lua_setfield(vm, -2, "key");
    lua_pushstring(vm, atlas_name);
    lua_setfield(vm, -2, "name");
    lua_pushnumber(vm, static_cast<double>(atlas->texture_hash));
    lua_setfield(vm, -2, "hash");
    lua_pushnumber(vm, static_cast<double>(atlas->width));
    lua_setfield(vm, -2, "width");
    lua_pushnumber(vm, static_cast<double>(atlas->height));
    lua_setfield(vm, -2, "height");

    const uint32_t fonts = atlas->fonts ? atlas->font_count : 0u;
    lua_createtable(vm, static_cast<int>(fonts), 0);
    for (uint32_t i = 0; i < fonts; ++i) {
        const auto& font = atlas->fonts[i];
        lua_createtable(vm, 0, 9);
        lua_pushstring(vm, font.face ? font.face : "");
        lua_setfield(vm, -2, "face");
        const std::pair<const char*, double> metrics[] = {
            {"size", static_cast<double>(font.size)}, {"line", static_cast<double>(font.line)},
            {"ascent", static_cast<double>(font.ascent)}, {"descent", static_cast<double>(font.descent)},
            {"pad", static_cast<double>(font.pad)}, {"cap_top", static_cast<double>(font.cap_top)},
            {"cap", static_cast<double>(font.cap)}};
        for (const auto& [name, value] : metrics) {
            lua_pushnumber(vm, value);
            lua_setfield(vm, -2, name);
        }
        const uint32_t glyphs = font.glyphs ? font.glyph_count : 0u;
        lua_createtable(vm, static_cast<int>(glyphs * 7u), 0);
        int at = 0;
        for (uint32_t g = 0; g < glyphs; ++g) {
            const auto& glyph = font.glyphs[g];
            const double values[] = {static_cast<double>(glyph.code), static_cast<double>(glyph.x),
                                     static_cast<double>(glyph.y), static_cast<double>(glyph.w),
                                     static_cast<double>(glyph.h), static_cast<double>(glyph.xoff),
                                     static_cast<double>(glyph.advance)};
            for (const double value : values) {
                lua_pushnumber(vm, value);
                lua_rawseti(vm, -2, ++at);
            }
        }
        lua_setfield(vm, -2, "glyphs");
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    lua_setfield(vm, -2, "fonts");

    const auto rects = [vm](const vise_gameui_atlas_rect* list, uint32_t count, const char* field) {
        lua_createtable(vm, 0, static_cast<int>(list ? count : 0u));
        for (uint32_t i = 0; list && i < count; ++i) {
            if (!list[i].name)
                continue;
            lua_createtable(vm, 4, 0);
            const double values[] = {static_cast<double>(list[i].x), static_cast<double>(list[i].y),
                                     static_cast<double>(list[i].w), static_cast<double>(list[i].h)};
            for (int v = 0; v < 4; ++v) {
                lua_pushnumber(vm, values[v]);
                lua_rawseti(vm, -2, v + 1);
            }
            lua_setfield(vm, -2, list[i].name);
        }
        lua_setfield(vm, -2, field);
    };
    rects(atlas->shapes, atlas->shape_count, "shapes");
    rects(atlas->icons, atlas->icon_count, "icons");
    return 1;
}

} // namespace

// vise.gameui.game_atlas() -> atlas table, or nil and why ("building" while
// VISE draws it). The table: key, name, hash, width, height; fonts = { {face,
// size, line, ascent, descent, pad, cap_top, cap, glyphs = { code, x, y, w,
// h, xoff, advance, ... } } }; shapes and icons = { [name] = { x, y, w, h } }.
int Script::gameui_game_atlas(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, game_atlas),
                           sizeof(bridge->game_atlas)) ||
        !bridge->game_atlas) {
        lua_pushnil(vm);
        lua_pushliteral(vm, "game ui bridge unavailable");
        return 2;
    }
    const vise_gameui_atlas* atlas = nullptr;
    const char* reason = nullptr;
    const vise_status_t status = bridge->game_atlas(bridge->ctx, &atlas, &reason);
    if (status != VISE_OK || !atlas) {
        lua_pushnil(vm);
        if (reason && reason[0])
            lua_pushstring(vm, reason);
        else
            lua_pushstring(vm, status == VISE_OK ? "building" : vise_status_name(status));
        return 2;
    }
    return push_gameui_atlas_table(vm, atlas, "vise_ui_kit_game_atlas");
}

// vise.gameui.need_text(utf8) -> true, or false and reason.
int Script::gameui_need_text(lua_State* vm)
{
    std::size_t len = 0u;
    const char* text = luaL_checklstring(vm, 1, &len);
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, need_text),
                           sizeof(bridge->need_text)) ||
        !bridge->need_text) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "game ui bridge unavailable");
        return 2;
    }
    const vise_status_t status = bridge->need_text(bridge->ctx, text, len);
    if (status != VISE_OK) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, vise_status_name(status));
        return 2;
    }
    lua_pushboolean(vm, 1);
    return 1;
}

// vise.gameui.glyph_atlas() -> supplemental Unicode atlas table, or nil and why.
int Script::gameui_glyph_atlas(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge ||
        !gameui_bridge_has(*bridge, offsetof(vise_gameui_api_v1, glyph_atlas),
                           sizeof(bridge->glyph_atlas)) ||
        !bridge->glyph_atlas) {
        lua_pushnil(vm);
        lua_pushliteral(vm, "game ui bridge unavailable");
        return 2;
    }
    const vise_gameui_atlas* atlas = nullptr;
    const char* reason = nullptr;
    const vise_status_t status = bridge->glyph_atlas(bridge->ctx, &atlas, &reason);
    if (status != VISE_OK || !atlas) {
        lua_pushnil(vm);
        if (reason && reason[0])
            lua_pushstring(vm, reason);
        else
            lua_pushstring(vm, status == VISE_OK ? "building" : vise_status_name(status));
        return 2;
    }
    return push_gameui_atlas_table(vm, atlas, "vise_ui_kit_glyph_atlas");
}

// UTF-8, 1..255 bytes, no controls and no DEL. Ill-formed sequences are
// refused here so text_set does not depend on the core probe for that.
bool served_text_ok(const char* text, std::size_t length)
{
    if (!text || length < 1u || length > 255u)
        return false;
    std::size_t i = 0;
    while (i < length) {
        const auto lead = static_cast<unsigned char>(text[i]);
        if (lead < 0x20u || lead == 0x7Fu)
            return false;
        std::size_t need = 1;
        if (lead >= 0x80u) {
            if ((lead & 0xE0u) == 0xC0u) {
                if (lead < 0xC2u)
                    return false;
                need = 2;
            } else if ((lead & 0xF0u) == 0xE0u) {
                need = 3;
            } else if ((lead & 0xF8u) == 0xF0u && lead <= 0xF4u) {
                need = 4;
            } else {
                return false;
            }
        }
        if (i + need > length)
            return false;
        for (std::size_t k = 1; k < need; ++k) {
            if ((static_cast<unsigned char>(text[i + k]) & 0xC0u) != 0x80u)
                return false;
        }
        if (need == 3u) {
            const auto next = static_cast<unsigned char>(text[i + 1u]);
            if ((lead == 0xE0u && next < 0xA0u) || (lead == 0xEDu && next >= 0xA0u))
                return false;
        } else if (need == 4u) {
            const auto next = static_cast<unsigned char>(text[i + 1u]);
            if ((lead == 0xF0u && next < 0x90u) || (lead == 0xF4u && next >= 0x90u))
                return false;
        }
        i += need;
    }
    return true;
}

bool read_text_hash(lua_State* vm, int index, uint32_t& out)
{
    const double raw = luaL_checknumber(vm, index);
    if (!std::isfinite(raw) || raw < 1.0 || raw > 4294967295.0 || std::floor(raw) != raw)
        return false;
    out = static_cast<uint32_t>(raw);
    return true;
}

int Script::gameui_text_key(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_text_keys(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    std::size_t length = 0;
    const char* text = luaL_checklstring(vm, 1, &length);
    if (std::memchr(text, '\0', length) != nullptr)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    uint32_t hash = 0u;
    const vise_status_t status = bridge->text_key(bridge->ctx, text, &hash);
    if (status == VISE_OK && hash != 0u) {
        auto& held = script(vm).gameui_text_keys_;
        try {
            const auto it = held.find(hash);
            if (it == held.end()) {
                held.emplace(hash, 1u);
            } else if (it->second == (std::numeric_limits<uint32_t>::max)()) {
                // Refuse the extra hold. Incrementing would wrap the count to 0
                // and unload would release nothing.
                (void)bridge->text_key_release(bridge->ctx, hash);
                return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
            } else {
                ++it->second;
            }
        } catch (...) {
            (void)bridge->text_key_release(bridge->ctx, hash);
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
    }
    return push_gameui_id(vm, status, hash);
}

int Script::gameui_text_key_release(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_text_keys(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const double raw = luaL_checknumber(vm, 1);
    if (!std::isfinite(raw) || raw < 1.0 || raw > 4294967295.0 || std::floor(raw) != raw) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "hash must be a non-zero u32");
        return 2;
    }
    auto& held = script(vm).gameui_text_keys_;
    const auto it = held.find(static_cast<uint32_t>(raw));
    if (it == held.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const vise_status_t status = bridge->text_key_release(bridge->ctx, it->first);
    if (status == VISE_OK) {
        if (it->second <= 1u)
            held.erase(it);
        else
            --it->second;
    }
    return push_gameui_ok(vm, status);
}

int Script::gameui_text_set(lua_State* vm)
{
    return gameui_text_set_common(vm, false);
}

// vise.gameui.text_override(hash, text) -> true | false, reason: text_set for a
// hash the title has words under too; text_clear (or unload) puts them back.
int Script::gameui_text_override(lua_State* vm)
{
    return gameui_text_set_common(vm, true);
}

int Script::gameui_text_set_common(lua_State* vm, bool over_title)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_text_set(*bridge) || (over_title && !gameui_has_text_override(*bridge)))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t hash = 0;
    if (!read_text_hash(vm, 1, hash)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "hash must be a non-zero u32");
        return 2;
    }
    std::size_t length = 0;
    const char* text = luaL_checklstring(vm, 2, &length);
    if (!served_text_ok(text, length))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& self = script(vm);
    auto& owned = self.gameui_text_sets_;
    const bool already = std::find(owned.begin(), owned.end(), hash) != owned.end();
    if (!already) {
        try {
            owned.reserve(owned.size() + 1u);
        } catch (...) {
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
    }
    // Reserve the owner slot before text_set. A failed set puts the previous
    // writer back; 0 means the slot was new and must be dropped on failure.
    bool inserted = false;
    if (self.runtime_) {
        try {
            inserted = self.runtime_->text_set_owners.try_emplace(hash, 0u).second;
        } catch (...) {
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
    }
    const vise_status_t status = over_title ? bridge->text_override(bridge->ctx, hash, text)
                                            : bridge->text_set(bridge->ctx, hash, text);
    if (status != VISE_OK) {
        if (inserted)
            self.runtime_->text_set_owners.erase(hash);
        return push_gameui_ok(vm, status);
    }
    if (self.runtime_) {
        const auto it = self.runtime_->text_set_owners.find(hash);
        if (it != self.runtime_->text_set_owners.end())
            it->second = self.text_owner_id_;
        else {
            try {
                self.runtime_->text_set_owners.emplace(hash, self.text_owner_id_);
            } catch (...) {
                (void)bridge->text_clear(bridge->ctx, hash);
                return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
            }
        }
    }
    if (!already)
        owned.push_back(hash);
    return push_gameui_ok(vm, status);
}

int Script::gameui_text_clear(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_text_set(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t hash = 0;
    if (!read_text_hash(vm, 1, hash)) {
        lua_pushboolean(vm, 0);
        lua_pushliteral(vm, "hash must be a non-zero u32");
        return 2;
    }
    auto& self = script(vm);
    auto& owned = self.gameui_text_sets_;
    if (std::find(owned.begin(), owned.end(), hash) == owned.end())
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    auto* owners = self.runtime_ ? &self.runtime_->text_set_owners : nullptr;
    if (owners) {
        const auto owner = owners->find(hash);
        if (owner == owners->end() || owner->second != self.text_owner_id_) {
            // A later text_set replaced these words. Drop the stale claim and
            // leave the current writer's text alone.
            const auto stale = std::find(owned.begin(), owned.end(), hash);
            if (stale != owned.end())
                owned.erase(stale);
            return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
        }
    }
    const vise_status_t status = bridge->text_clear(bridge->ctx, hash);
    if (status == VISE_OK || status == VISE_ERR_NOT_FOUND) {
        // Re-find: text_clear can reenter and grow the vector.
        const auto live = std::find(owned.begin(), owned.end(), hash);
        if (live != owned.end())
            owned.erase(live);
        if (owners) {
            const auto owner = owners->find(hash);
            if (owner != owners->end() && owner->second == self.text_owner_id_)
                owners->erase(owner);
        }
    }
    return push_gameui_ok(vm, status);
}

bool read_gameui_field_u32(lua_State* vm, int index, const char* field, uint32_t& out,
                           bool* present = nullptr)
{
    lua_getfield(vm, index, field);
    bool ok = true;
    const bool given = !lua_isnil(vm, -1);
    if (given) {
        const double value = lua_type(vm, -1) == LUA_TNUMBER ? lua_tonumber(vm, -1) : -1.0;
        ok = value >= 0.0 && value <= 4294967295.0 && value == std::floor(value);
        if (ok)
            out = static_cast<uint32_t>(value);
    }
    lua_pop(vm, 1);
    if (present)
        *present = given;
    return ok;
}

bool read_gameui_map_size(lua_State* vm, float& scale, bool& present)
{
    lua_getfield(vm, 2, "size");
    present = !lua_isnil(vm, -1);
    const double value = lua_type(vm, -1) == LUA_TNUMBER ? lua_tonumber(vm, -1) : 0.0;
    lua_pop(vm, 1);
    if (!present)
        return true;
    if (!(value >= 0.5 && value <= 2.0))
        return false;
    scale = static_cast<float>(value);
    return true;
}

bool read_gameui_field_string(lua_State* vm, int index, const char* field, std::string& out,
                              bool& present)
{
    lua_getfield(vm, index, field);
    bool ok = true;
    present = !lua_isnil(vm, -1);
    if (present) {
        if (lua_type(vm, -1) != LUA_TSTRING) {
            ok = false;
        } else {
            std::size_t len = 0u;
            const char* ptr = lua_tolstring(vm, -1, &len);
            if (!ptr || std::strlen(ptr) != len) {
                ok = false;
            } else {
                try {
                    out.assign(ptr, len);
                } catch (...) {
                    ok = false;
                }
            }
        }
    }
    lua_pop(vm, 1);
    return ok;
}

bool pin_gameui_field_bytes(lua_State* vm, int index, const char* field,
                            const uint8_t*& out_ptr, std::size_t& out_len, bool& out_present,
                            int& pinned_count)
{
    out_ptr = nullptr;
    out_len = 0u;
    out_present = false;
    lua_getfield(vm, index, field);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return true;
    }
    if (lua_type(vm, -1) != LUA_TSTRING) {
        lua_pop(vm, 1);
        return false;
    }
    const char* ptr = lua_tolstring(vm, -1, &out_len);
    if (!ptr) {
        lua_pop(vm, 1);
        return false;
    }
    out_ptr = reinterpret_cast<const uint8_t*>(ptr);
    out_present = true;
    ++pinned_count;
    return true;
}

// vise.gameui.map.style_add(name, { parent?, sprite?, sprite_color?,
// frame_color?, size?, category? }) -> style hash.
int Script::gameui_map_style_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_map_styles(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    std::size_t length = 0u;
    const char* name = luaL_checklstring(vm, 1, &length);
    luaL_checktype(vm, 2, LUA_TTABLE);
    vise_gameui_map_style_v1 style{};
    style.size = sizeof(style);
    bool sprite_color = false;
    bool frame_color = false;
    bool has_size = false;
    bool category = false;
    if (length == 0u || std::strlen(name) != length ||
        !read_gameui_field_u32(vm, 2, "parent", style.parent_style) ||
        !read_gameui_field_u32(vm, 2, "sprite", style.sprite) ||
        !read_gameui_field_u32(vm, 2, "sprite_color", style.sprite_color, &sprite_color) ||
        !read_gameui_field_u32(vm, 2, "frame_color", style.frame_color, &frame_color) ||
        !read_gameui_field_u32(vm, 2, "category", style.category, &category) ||
        !read_gameui_map_size(vm, style.scale, has_size))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    if (category && !gameui_has_map_rows(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    style.flags = (sprite_color ? VISE_GAMEUI_MAP_STYLE_SPRITE_COLOR : 0u) |
                  (frame_color ? VISE_GAMEUI_MAP_STYLE_FRAME_COLOR : 0u) |
                  (has_size ? VISE_GAMEUI_MAP_STYLE_SCALE : 0u) |
                  (category ? VISE_GAMEUI_MAP_STYLE_CATEGORY : 0u);
    auto& self = script(vm);
    std::string scoped;
    try {
        scoped = std::to_string(self.identity_.size()) + ":" + self.identity_;
        scoped.append(name, length);
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    style.name = scoped.c_str();
    uint32_t hash = 0u;
    const vise_status_t status = bridge->map_style_add(bridge->ctx, &style, &hash);
    if (status == VISE_OK) {
        try {
            auto& hold = self.gameui_map_styles_[hash];
            ++hold.holds;
            hold.name = std::move(scoped);
            hold.style = style;
            hold.style.name = nullptr;
        } catch (...) {
            (void)bridge->map_style_remove(bridge->ctx, hash);
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
    }
    return push_gameui_id(vm, status, hash);
}

int Script::gameui_map_style_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_map_styles(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const double raw = luaL_checknumber(vm, 1);
    if (!std::isfinite(raw) || raw < 1.0 || raw > 4294967295.0 || std::floor(raw) != raw)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& self = script(vm);
    auto& held = self.gameui_map_styles_;
    const auto it = held.find(static_cast<uint32_t>(raw));
    if (it == held.end() || it->second.holds == 0u)
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const vise_status_t status = bridge->map_style_remove(bridge->ctx, it->first);
    // A failed reload must restore styles it changed, even after releasing them.
    if (status == VISE_OK && --it->second.holds == 0u && !self.loading_)
        held.erase(it);
    return push_gameui_ok(vm, status);
}

// vise.gameui.map.sprite_add(name, opts) -> sprite hash.
int Script::gameui_map_sprite_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_map_sprites(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    std::size_t length = 0u;
    const char* name = luaL_checklstring(vm, 1, &length);
    luaL_checktype(vm, 2, LUA_TTABLE);
    if (length == 0u || std::strlen(name) != length)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);

    vise_gameui_map_sprite_v1 sprite{};
    sprite.size = sizeof(sprite);
    std::string image_path;
    const uint8_t* rgba_ptr = nullptr;
    std::size_t rgba_len = 0u;
    std::string shape_str;
    std::string frame_str;
    std::string fit_str;
    std::string mask_path;
    const uint8_t* mask_rgba_ptr = nullptr;
    std::size_t mask_rgba_len = 0u;
    bool has_image = false;
    bool has_rgba = false;
    bool has_width = false;
    bool has_height = false;
    bool has_shape = false;
    bool has_frame = false;
    bool has_fit = false;
    bool has_rim = false;
    bool has_rim_color = false;
    bool has_ground = false;
    bool has_mask_rgba = false;
    bool has_mask_width = false;
    bool has_mask_height = false;
    int pinned_bytes = 0;
    const auto fail_invalid = [&]() {
        if (pinned_bytes > 0)
            lua_pop(vm, pinned_bytes);
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    };
    if (!read_gameui_field_string(vm, 2, "image", image_path, has_image) ||
        !pin_gameui_field_bytes(vm, 2, "rgba", rgba_ptr, rgba_len, has_rgba, pinned_bytes) ||
        !read_gameui_field_u32(vm, 2, "width", sprite.width, &has_width) ||
        !read_gameui_field_u32(vm, 2, "height", sprite.height, &has_height) ||
        !read_gameui_field_string(vm, 2, "shape", shape_str, has_shape) ||
        !read_gameui_field_string(vm, 2, "frame", frame_str, has_frame) ||
        !read_gameui_field_string(vm, 2, "fit", fit_str, has_fit) ||
        !read_gameui_field_u32(vm, 2, "rim", sprite.rim_width, &has_rim) ||
        !read_gameui_field_u32(vm, 2, "rim_color", sprite.rim_color, &has_rim_color) ||
        !read_gameui_field_u32(vm, 2, "ground", sprite.ground_color, &has_ground) ||
        !pin_gameui_field_bytes(vm, 2, "mask_rgba", mask_rgba_ptr, mask_rgba_len, has_mask_rgba,
                                pinned_bytes) ||
        !read_gameui_field_u32(vm, 2, "mask_width", sprite.mask_width, &has_mask_width) ||
        !read_gameui_field_u32(vm, 2, "mask_height", sprite.mask_height, &has_mask_height))
        return fail_invalid();

    if (has_image == has_rgba || (has_shape && has_frame))
        return fail_invalid();
    if (has_rgba) {
        if (sprite.width == 0u || sprite.height == 0u || sprite.width > 2048u ||
            sprite.height > 2048u ||
            rgba_len != static_cast<std::size_t>(sprite.width) * sprite.height * 4u)
            return fail_invalid();
    } else if (image_path.empty() || has_width || has_height) {
        return fail_invalid();
    }

    const bool has_any_mask = has_mask_rgba || has_mask_width || has_mask_height;
    if (has_shape) {
        if (shape_str == "circle") {
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_CIRCLE;
        } else if (shape_str == "rounded") {
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_ROUNDED;
        } else if (shape_str == "diamond") {
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_DIAMOND;
        } else if (shape_str == "hexagon") {
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_HEXAGON;
        } else if (shape_str == "shield") {
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_SHIELD;
        } else if (shape_str == "pin") {
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_PIN;
        } else if (shape_str == "silhouette") {
            if (!has_mask_rgba)
                return fail_invalid();
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_SILHOUETTE;
        } else if (!shape_str.empty() && !has_any_mask) {
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_SHAPE_SILHOUETTE;
            mask_path = std::move(shape_str);
        } else {
            return fail_invalid();
        }
    } else if (has_frame) {
        if (frame_str == "safehouse")
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_FRAME_SAFEHOUSE;
        else if (frame_str == "bank")
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_FRAME_BANK;
        else if (frame_str == "none")
            sprite.shape = VISE_GAMEUI_MAP_SPRITE_FRAME_NONE;
        else
            return fail_invalid();
    } else {
        sprite.shape = VISE_GAMEUI_MAP_SPRITE_FRAME_SAFEHOUSE;
    }

    if (sprite.shape != VISE_GAMEUI_MAP_SPRITE_SHAPE_SILHOUETTE && has_any_mask)
        return fail_invalid();
    if (has_mask_rgba) {
        if (sprite.mask_width == 0u || sprite.mask_height == 0u || sprite.mask_width > 2048u ||
            sprite.mask_height > 2048u ||
            mask_rgba_len !=
                static_cast<std::size_t>(sprite.mask_width) * sprite.mask_height * 4u)
            return fail_invalid();
    }

    if (has_fit) {
        if (fit_str == "inside")
            sprite.fit = VISE_GAMEUI_MAP_SPRITE_FIT_INSIDE;
        else if (fit_str == "contain")
            sprite.fit = VISE_GAMEUI_MAP_SPRITE_FIT_CONTAIN;
        else if (fit_str == "cover")
            sprite.fit = VISE_GAMEUI_MAP_SPRITE_FIT_COVER;
        else
            return fail_invalid();
    } else {
        sprite.fit = VISE_GAMEUI_MAP_SPRITE_FIT_INSIDE;
    }

    sprite.flags = (has_rim ? VISE_GAMEUI_MAP_SPRITE_RIM : 0u) |
                   (has_rim_color ? VISE_GAMEUI_MAP_SPRITE_RIM_COLOR : 0u) |
                   (has_ground ? VISE_GAMEUI_MAP_SPRITE_GROUND : 0u);

    auto& self = script(vm);
    std::string scoped;
    try {
        scoped = std::to_string(self.identity_.size()) + ":" + self.identity_;
        scoped.append(name, length);
    } catch (...) {
        if (pinned_bytes > 0)
            lua_pop(vm, pinned_bytes);
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    uint32_t revision = 0u;
    sprite.name = scoped.c_str();
    sprite.image_path = has_image ? image_path.c_str() : nullptr;
    sprite.rgba = has_rgba ? rgba_ptr : nullptr;
    sprite.mask_path = mask_path.empty() ? nullptr : mask_path.c_str();
    sprite.mask_rgba = has_mask_rgba ? mask_rgba_ptr : nullptr;
    sprite.out_revision = &revision;

    uint32_t hash = 0u;
    const vise_status_t status = bridge->map_sprite_add(bridge->ctx, &sprite, &hash);
    if (pinned_bytes > 0)
        lua_pop(vm, pinned_bytes);
    if (status == VISE_OK) {
        try {
            auto& hold = self.gameui_map_sprites_[hash];
            ++hold.holds;
            hold.name = std::move(scoped);
            hold.revision = revision;
        } catch (...) {
            (void)bridge->map_sprite_remove(bridge->ctx, hash);
            return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
        }
    }
    return push_gameui_id(vm, status, hash);
}

int Script::gameui_map_sprite_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_map_sprites(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const double raw = luaL_checknumber(vm, 1);
    if (!std::isfinite(raw) || raw < 1.0 || raw > 4294967295.0 || std::floor(raw) != raw)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& self = script(vm);
    auto& held = self.gameui_map_sprites_;
    const auto it = held.find(static_cast<uint32_t>(raw));
    if (it == held.end() || it->second.holds == 0u)
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const uint32_t sprite = it->first;
    const vise_status_t status = bridge->map_sprite_remove(bridge->ctx, sprite);
    if (status == VISE_OK && --it->second.holds == 0u) {
        // A script's swaps end with its last hold on the sprite.
        auto& swaps = self.gameui_map_sprite_swaps_;
        for (auto swap = swaps.begin(); swap != swaps.end();) {
            if (swap->second != sprite) {
                ++swap;
                continue;
            }
            if (gameui_has_map_sprite_swap(*bridge)) {
                const uint32_t previous =
                    self.loading_ ? self.previous_gameui_map_sprite_swap(swap->first) : 0u;
                (void)bridge->map_sprite_swap(bridge->ctx, swap->first, previous);
            }
            swap = swaps.erase(swap);
        }
        if (!self.loading_)
            held.erase(it);
    }
    return push_gameui_ok(vm, status);
}

// vise.gameui.map.sprite_swap(stock, sprite?): stock is a title sprite hash or its name
// (hashed like the title's ~BLIP_<name>~ text icons); sprite is one this script holds,
// or nil / 0 to put the title's own sprite back.
int Script::gameui_map_sprite_swap(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_map_sprite_swap(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    uint32_t stock = 0u;
    if (lua_type(vm, 1) == LUA_TSTRING) {
        std::size_t len = 0u;
        const char* name = lua_tolstring(vm, 1, &len);
        if (len == 0u || std::memchr(name, '\0', len) != nullptr)
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        stock = compute_joaat(std::string_view(name, len));
    } else {
        const double raw = luaL_checknumber(vm, 1);
        if (!std::isfinite(raw) || raw < 1.0 || raw > 4294967295.0 || std::floor(raw) != raw)
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        stock = static_cast<uint32_t>(raw);
    }
    uint32_t sprite = 0u;
    if (!lua_isnoneornil(vm, 2)) {
        const double raw = luaL_checknumber(vm, 2);
        if (!std::isfinite(raw) || raw < 0.0 || raw > 4294967295.0 || std::floor(raw) != raw)
            return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
        sprite = static_cast<uint32_t>(raw);
    }
    auto& self = script(vm);
    auto& swaps = self.gameui_map_sprite_swaps_;
    if (sprite == 0u) {
        // A script puts back only the swaps it made.
        const auto mine = swaps.find(stock);
        if (mine == swaps.end())
            return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
        const uint32_t previous = self.loading_ ? self.previous_gameui_map_sprite_swap(stock) : 0u;
        const vise_status_t status = bridge->map_sprite_swap(bridge->ctx, stock, previous);
        if (status == VISE_OK || status == VISE_ERR_NOT_FOUND)
            swaps.erase(mine);
        return push_gameui_ok(vm, status == VISE_ERR_NOT_FOUND ? VISE_OK : status);
    }
    const auto held = self.gameui_map_sprites_.find(sprite);
    if (held == self.gameui_map_sprites_.end() || held->second.holds == 0u)
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const vise_status_t status = bridge->map_sprite_swap(bridge->ctx, stock, sprite);
    if (status == VISE_OK) {
        swaps[stock] = sprite;
        if (!self.loading_)
            self.take_gameui_map_sprite_swap(stock);
    }
    return push_gameui_ok(vm, status);
}

bool read_gameui_field_bool(lua_State* vm, int index, const char* field, bool& out)
{
    lua_getfield(vm, index, field);
    const bool given = !lua_isnil(vm, -1);
    bool ok = true;
    if (given) {
        if (lua_type(vm, -1) != LUA_TBOOLEAN)
            ok = false;
        else
            out = lua_toboolean(vm, -1) != 0;
    }
    lua_pop(vm, 1);
    return ok;
}

// vise.gameui.map.row_add(name, { label, parent?, image?, glyph? }) -> row hash.
int Script::gameui_map_row_add(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_map_rows(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    std::size_t length = 0u;
    const char* name = luaL_checklstring(vm, 1, &length);
    luaL_checktype(vm, 2, LUA_TTABLE);
    std::string label;
    std::string image_path;
    uint32_t parent = 0u;
    bool glyph = false;
    bool has_label = false;
    bool has_image = false;
    if (length == 0u || std::strlen(name) != length ||
        !read_gameui_field_string(vm, 2, "label", label, has_label) || label.empty() ||
        !read_gameui_field_u32(vm, 2, "parent", parent) ||
        !read_gameui_field_string(vm, 2, "image", image_path, has_image) ||
        !read_gameui_field_bool(vm, 2, "glyph", glyph))
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    if (has_image && image_path.empty())
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& self = script(vm);
    if (self.unloading_)
        return push_gameui_status(vm, VISE_ERR_UNAVAILABLE);
    if (parent != 0u) {
        const auto pit = self.gameui_map_rows_.find(parent);
        if (pit == self.gameui_map_rows_.end() || pit->second.holds == 0u ||
            pit->second.parent != 0u)
            return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    }
    std::string scoped;
    decltype(self.gameui_map_rows_)::node_type node;
    try {
        scoped = std::to_string(self.identity_.size()) + ":" + self.identity_;
        scoped.append(name, length);
        decltype(self.gameui_map_rows_) pending;
        pending.try_emplace(0u);
        node = pending.extract(pending.begin());
    } catch (...) {
        return push_gameui_status(vm, VISE_ERR_OUT_OF_MEMORY);
    }
    vise_gameui_map_row_v1 row{};
    row.size = sizeof(row);
    row.flags = glyph ? VISE_GAMEUI_MAP_ROW_GLYPH : 0u;
    row.name = scoped.c_str();
    row.label = label.c_str();
    row.parent = parent;
    row.image_path = image_path.empty() ? nullptr : image_path.c_str();
    uint32_t hash = 0u;
    const vise_status_t status = bridge->map_row_add(bridge->ctx, &row, &hash);
    if (status == VISE_OK) {
        node.key() = hash;
        auto& hold = self.gameui_map_rows_.insert(std::move(node)).position->second;
        ++hold.holds;
        hold.name = std::move(scoped);
        hold.label = std::move(label);
        hold.image_path = std::move(image_path);
        hold.parent = parent;
        hold.flags = row.flags;
    }
    return push_gameui_id(vm, status, hash);
}

int Script::gameui_map_row_remove(lua_State* vm)
{
    const auto* bridge = gameui_bridge(vm);
    if (!bridge)
        return push_gameui_unavailable(vm);
    if (!gameui_has_map_rows(*bridge))
        return push_gameui_status(vm, VISE_ERR_NOT_SUPPORTED);
    const double raw = luaL_checknumber(vm, 1);
    if (!std::isfinite(raw) || raw < 1.0 || raw > 4294967295.0 || std::floor(raw) != raw)
        return push_gameui_status(vm, VISE_ERR_INVALID_ARG);
    auto& self = script(vm);
    auto& held = self.gameui_map_rows_;
    const auto it = held.find(static_cast<uint32_t>(raw));
    if (it == held.end() || it->second.holds == 0u)
        return push_gameui_status(vm, VISE_ERR_NOT_FOUND);
    const vise_status_t status = bridge->map_row_remove(bridge->ctx, it->first);
    if (status == VISE_OK && --it->second.holds == 0u && !self.loading_)
        held.erase(it);
    return push_gameui_ok(vm, status);
}

LightweightMutex runtime_mutex;
std::unique_ptr<Runtime> runtime;

namespace {

bool read_spawn_model_hash(lua_State* vm, int idx, uint64_t& out) noexcept
{
    const int abs_idx = lua_absindex(vm, idx);
    const int type = lua_type(vm, abs_idx);
    if (type == LUA_TSTRING) {
        std::size_t len = 0u;
        const char* text = lua_tolstring(vm, abs_idx, &len);
        if (!text || len == 0u)
            return false;
        uint64_t val = 0u;
        if (!parse_u64_string(std::string_view(text, len), val) || val == 0u)
            return false;
        out = val;
        return true;
    }
    if (type == LUA_TNUMBER) {
        const double num = lua_tonumber(vm, abs_idx);
        if (!std::isfinite(num) || num < 1.0 || num > 9007199254740992.0)
            return false;
        const auto whole = static_cast<uint64_t>(num);
        if (static_cast<double>(whole) != num || whole == 0u)
            return false;
        out = whole;
        return true;
    }
    return false;
}

bool read_spawn_model_list(lua_State* vm, int idx, std::vector<uint64_t>& out)
{
    const int abs_idx = lua_absindex(vm, idx);
    if (lua_isnoneornil(vm, abs_idx))
        return true;
    if (lua_istable(vm, abs_idx)) {
        const int len = lua_objlen(vm, abs_idx);
        if (len < 0 || static_cast<std::size_t>(len) > vise::core::SpawnInterceptor::max_rule_models)
            return false;
        out.reserve(static_cast<std::size_t>(len));
        for (int i = 1; i <= len; ++i) {
            lua_rawgeti(vm, abs_idx, i);
            uint64_t h = 0u;
            const bool ok = read_spawn_model_hash(vm, -1, h);
            lua_pop(vm, 1);
            if (!ok)
                return false;
            out.push_back(h);
        }
        return true;
    }
    uint64_t single = 0u;
    if (!read_spawn_model_hash(vm, abs_idx, single))
        return false;
    out.push_back(single);
    return true;
}

bool parse_spawn_kind_mask(const char* text, uint32_t& out_mask) noexcept
{
    if (!text)
        return false;
    const std::string_view sv(text);
    if (sv == "ped") {
        out_mask = VISE_SPAWN_KIND_PED;
        return true;
    }
    if (sv == "vehicle") {
        out_mask = VISE_SPAWN_KIND_VEHICLE;
        return true;
    }
    if (sv == "any" || sv == "all") {
        out_mask = VISE_SPAWN_KIND_ANY;
        return true;
    }
    return false;
}

int push_spawn_unavailable(lua_State* vm)
{
    lua_pushboolean(vm, 0);
    lua_pushliteral(vm, "spawn interception bridge unavailable");
    return 2;
}

struct SpawnFilterCallCtx {
    int fn_ref = LUA_NOREF;
    vise_spawn_request_v1* request = nullptr;
    int32_t action = VISE_SPAWN_ACTION_ALLOW;
};

} // namespace

const vise_spawn_intercept_api_v1* Script::spawn_bridge(lua_State* vm)
{
    const auto& self = script(vm);
    const auto* rt = self.owner_runtime();
    if (!rt)
        return nullptr;
    const auto* bridge = rt->spawn_bridge.load(std::memory_order_acquire);
    if (!bridge || bridge->size < sizeof(vise_spawn_intercept_api_v1) ||
        bridge->version != VISE_SPAWN_INTERCEPT_API_VERSION || !bridge->ctx) {
        return nullptr;
    }
    return bridge;
}

void Script::release_spawn_entries() noexcept
{
    const auto* bridge = runtime_ ? runtime_->spawn_bridge.load(std::memory_order_acquire) : nullptr;
    if (bridge && bridge->ctx && bridge->clear_owner && spawn_owner_id_ != 0u) {
        (void)bridge->clear_owner(bridge->ctx, spawn_owner_id_);
    }
    auto* vm = vm_.get();
    for (auto& entry : spawn_filters_) {
        if (vm && entry && entry->fn_ref != LUA_NOREF)
            lua_unref(vm, entry->fn_ref);
    }
    spawn_filters_.clear();
}

const vise_anim_pose_api_v1* Script::pose_api(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    if (!rt)
        return nullptr;
    const auto* api = rt->pose_api.load(std::memory_order_acquire);
    return pose_api_usable(api) ? api : nullptr;
}

void Script::release_pose_overrides() noexcept
{
    const auto* api = runtime_ ? runtime_->pose_api.load(std::memory_order_acquire) : nullptr;
    if (!pose_api_usable(api) || pose_owner_id_ == 0u)
        return;
    (void)api->clear_owner(api->ctx, pose_owner_id_);
}

const vise_shop_catalog_api_v1* Script::shop_api(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    if (!rt)
        return nullptr;
    const auto* api = rt->shop_api.load(std::memory_order_acquire);
    return shop_api_usable(api) ? api : nullptr;
}

const vise_item_catalog_api_v1* Script::item_api(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    if (!rt)
        return nullptr;
    const auto* api = rt->item_api.load(std::memory_order_acquire);
    return item_api_usable(api) ? api : nullptr;
}

const vise_weapon_api_v1* Script::registered_weapon_api(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    if (!rt)
        return nullptr;
    const auto* api = rt->weapon_api.load(std::memory_order_acquire);
    return weapon_api_usable(api) ? api : nullptr;
}

void Script::release_shop_entries() noexcept
{
    const auto* api = runtime_ ? runtime_->shop_api.load(std::memory_order_acquire) : nullptr;
    if (!shop_api_usable(api) || shop_owner_id_ == 0u)
        return;
    (void)api->clear_owner(api->ctx, shop_owner_id_);
}

namespace {

int push_shop_fail(lua_State* vm, const char* message)
{
    lua_pushboolean(vm, 0);
    lua_pushstring(vm, message ? message : "shop catalog unavailable");
    return 2;
}

// Item hashes reject 0. Category and filter masks allow it.
[[nodiscard]] bool read_shop_u32(lua_State* vm, int index, uint32_t& out, bool allow_zero)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TSTRING) {
        std::size_t length = 0;
        const char* text = lua_tolstring(vm, index, &length);
        if (!text || length == 0u)
            return false;
        out = compute_joaat(std::string_view(text, length));
        return allow_zero || out != 0u;
    }
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (!std::isfinite(value) || value < 0.0 || value > 4294967295.0 || std::floor(value) != value)
            return false;
        out = static_cast<uint32_t>(value);
        return allow_zero || out != 0u;
    }
    return false;
}

// Pushes `primary` or, when that field is nil, `alias`. Caller pops the value.
void push_shop_field(lua_State* vm, int table, const char* primary, const char* alias)
{
    lua_getfield(vm, table, primary);
    if (!lua_isnil(vm, -1) || !alias)
        return;
    lua_pop(vm, 1);
    lua_getfield(vm, table, alias);
}

[[nodiscard]] const char* read_shop_options(lua_State* vm, int table, vise_shop_item_v1& item)
{
    push_shop_field(vm, table, "filter_mask", "filter_mask_match");
    if (!lua_isnil(vm, -1)) {
        uint32_t mask = 0u;
        if (!read_shop_u32(vm, -1, mask, true)) {
            lua_pop(vm, 1);
            return "invalid filter_mask";
        }
        item.filter_mask_match = mask;
    }
    lua_pop(vm, 1);

    push_shop_field(vm, table, "price", "price_override");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER) {
            lua_pop(vm, 1);
            return "invalid price";
        }
        const double value = lua_tonumber(vm, -1);
        const double lo = static_cast<double>(std::numeric_limits<int32_t>::min());
        const double hi = static_cast<double>(std::numeric_limits<int32_t>::max());
        if (!std::isfinite(value) || value < lo || value > hi || std::floor(value) != value) {
            lua_pop(vm, 1);
            return "invalid price";
        }
        item.price_override = static_cast<int32_t>(value);
    }
    lua_pop(vm, 1);

    push_shop_field(vm, table, "force_unlock", nullptr);
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TBOOLEAN) {
            lua_pop(vm, 1);
            return "force_unlock must be a boolean";
        }
        item.force_unlock = lua_toboolean(vm, -1) != 0 ? 1u : 0u;
    }
    lua_pop(vm, 1);

    push_shop_field(vm, table, "category", "category_hash");
    if (!lua_isnil(vm, -1)) {
        uint32_t category = 0u;
        if (!read_shop_u32(vm, -1, category, true)) {
            lua_pop(vm, 1);
            return "invalid category";
        }
        item.category_hash = category;
    }
    lua_pop(vm, 1);
    return nullptr;
}

// Absent or nil leaves `out` unchanged. A present value must be a u32 or a JOAAT name.
[[nodiscard]] const char* read_optional_u32_field(lua_State* vm, int table, const char* primary,
                                                  const char* alias, uint32_t& out,
                                                  const char* invalid)
{
    push_shop_field(vm, table, primary, alias);
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        return nullptr;
    }
    const bool ok = read_shop_u32(vm, -1, out, true);
    lua_pop(vm, 1);
    return ok ? nullptr : invalid;
}

} // namespace

int Script::shop_is_available(lua_State* vm)
{
    const auto* api = shop_api(vm);
    const bool available = api && api->is_available && api->is_available(api->ctx) != 0;
    lua_pushboolean(vm, available ? 1 : 0);
    return 1;
}

int Script::shop_add_item(lua_State* vm)
{
    const auto* api = shop_api(vm);
    if (!api)
        return push_shop_fail(vm, "shop catalog unavailable");

    const bool spec = lua_type(vm, 1) == LUA_TTABLE;
    uint32_t item_hash = 0u;
    if (spec) {
        lua_getfield(vm, 1, "item_hash");
        const bool ok = read_shop_u32(vm, -1, item_hash, false);
        lua_pop(vm, 1);
        if (!ok)
            return push_shop_fail(vm, "invalid item hash");
    } else if (!read_shop_u32(vm, 1, item_hash, false)) {
        return push_shop_fail(vm, "invalid item hash");
    }

    int opts = 0;
    if (spec) {
        opts = 1;
    } else if (!lua_isnoneornil(vm, 2)) {
        if (lua_type(vm, 2) != LUA_TTABLE)
            return push_shop_fail(vm, "options must be a table");
        opts = 2;
    }

    vise_shop_item_v1 item{};
    item.size = static_cast<uint32_t>(sizeof(item));
    item.item_hash = item_hash;
    item.filter_mask_match = 0u;
    item.price_override = -1;
    item.force_unlock = 1u;
    item.category_hash = 0u;
    if (opts != 0) {
        if (const char* error = read_shop_options(vm, opts, item))
            return push_shop_fail(vm, error);
    }

    auto& self = script(vm);
    const auto status = api->add_item(api->ctx, self.shop_owner_id_, &item);
    if (status != VISE_OK)
        return push_shop_fail(vm, vise_status_name(status));
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::shop_remove_item(lua_State* vm)
{
    const auto* api = shop_api(vm);
    if (!api)
        return push_shop_fail(vm, "shop catalog unavailable");
    uint32_t item_hash = 0u;
    if (!read_shop_u32(vm, 1, item_hash, false))
        return push_shop_fail(vm, "invalid item hash");
    const auto status = api->remove_item(api->ctx, script(vm).shop_owner_id_, item_hash);
    if (status != VISE_OK)
        return push_shop_fail(vm, vise_status_name(status));
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::shop_clear(lua_State* vm)
{
    const auto* api = shop_api(vm);
    if (!api)
        return push_shop_fail(vm, "shop catalog unavailable");
    (void)api->clear_owner(api->ctx, script(vm).shop_owner_id_);
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::shop_observed_count(lua_State* vm)
{
    const auto* api = shop_api(vm);
    const uint32_t count = api ? api->get_observed_count(api->ctx) : 0u;
    lua_pushnumber(vm, static_cast<double>(count));
    return 1;
}

int Script::shop_observed_collections(lua_State* vm)
{
    const auto* api = shop_api(vm);
    std::array<vise_shop_observed_collection_v1, VISE_SHOP_OBSERVED_MAX> records{};
    uint32_t count = 0u;
    if (api && shop_snapshot_ready(api)) {
        for (auto& record : records)
            record.size = static_cast<uint32_t>(sizeof(record));
        const auto status = api->observed_collections(
            api->ctx, records.data(), static_cast<uint32_t>(records.size()), &count);
        if (status != VISE_OK || count > records.size())
            count = 0u;
    }

    lua_createtable(vm, static_cast<int>(count), 0);
    for (uint32_t i = 0u; i < count; ++i) {
        const auto& rec = records[i];
        lua_createtable(vm, 0, 6);
        lua_pushnumber(vm, static_cast<double>(rec.collection_id));
        lua_setfield(vm, -2, "collection_id");
        lua_pushnumber(vm, static_cast<double>(rec.sequence));
        lua_setfield(vm, -2, "sequence");
        lua_pushnumber(vm, static_cast<double>(rec.filter_hash));
        lua_setfield(vm, -2, "filter_hash");
        lua_pushnumber(vm, static_cast<double>(rec.item_count));
        lua_setfield(vm, -2, "item_count");

        lua_createtable(vm, static_cast<int>(sizeof(rec.filter_bytes)), 0);
        for (std::size_t b = 0u; b < sizeof(rec.filter_bytes); ++b) {
            lua_pushnumber(vm, static_cast<double>(rec.filter_bytes[b]));
            lua_rawseti(vm, -2, static_cast<int>(b + 1u));
        }
        lua_setfield(vm, -2, "filter_bytes");

        uint32_t samples = rec.sample_count;
        if (samples > VISE_SHOP_OBSERVED_SAMPLE_MAX)
            samples = VISE_SHOP_OBSERVED_SAMPLE_MAX;
        lua_createtable(vm, static_cast<int>(samples), 0);
        for (uint32_t s = 0u; s < samples; ++s) {
            lua_pushnumber(vm, static_cast<double>(rec.sample_hashes[s]));
            lua_rawseti(vm, -2, static_cast<int>(s + 1u));
        }
        lua_setfield(vm, -2, "sample_hashes");
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

int Script::item_is_available(lua_State* vm)
{
    const auto* api = item_api(vm);
    const bool available = api && api->is_available(api->ctx) != 0;
    lua_pushboolean(vm, available ? 1 : 0);
    return 1;
}

int Script::item_register_wheel_item(lua_State* vm)
{
    const auto* api = item_api(vm);
    if (!api)
        return push_shop_fail(vm, "item catalog unavailable");
    if (lua_type(vm, 1) != LUA_TTABLE)
        return push_shop_fail(vm, "options must be a table");

    lua_getfield(vm, 1, "item_id");
    uint32_t item_id = 0u;
    const bool id_ok = read_shop_u32(vm, -1, item_id, false);
    lua_pop(vm, 1);
    if (!id_ok)
        return push_shop_fail(vm, "invalid item_id");

    vise_wheel_item_v1 item{};
    item.size = static_cast<uint32_t>(sizeof(item));
    item.item_id = item_id;
    if (const char* error = read_optional_u32_field(vm, 1, "template_id", nullptr, item.template_id,
                                                    "invalid template_id"))
        return push_shop_fail(vm, error);
    if (const char* error = read_optional_u32_field(vm, 1, "icon_hash", "icon", item.icon_hash,
                                                    "invalid icon_hash"))
        return push_shop_fail(vm, error);
    if (const char* error = read_optional_u32_field(vm, 1, "model_hash", "model", item.model_hash,
                                                    "invalid model_hash"))
        return push_shop_fail(vm, error);

    lua_getfield(vm, 1, "name");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TSTRING) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid name");
        }
        std::size_t length = 0u;
        const char* text = lua_tolstring(vm, -1, &length);
        if (text != nullptr && length != 0u)
            item.name = text;
    }

    uint32_t out_id = 0u;
    const vise_status_t status = api->register_item(api->ctx, &item, &out_id);
    lua_pop(vm, 1);
    (void)out_id;
    if (status != VISE_OK)
        return push_shop_fail(vm, vise_status_name(status));
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::item_is_registered(lua_State* vm)
{
    const auto* api = item_api(vm);
    uint32_t item_id = 0u;
    const bool registered = api != nullptr && read_shop_u32(vm, 1, item_id, false) &&
                            api->is_registered(api->ctx, item_id) != 0;
    lua_pushboolean(vm, registered ? 1 : 0);
    return 1;
}

int Script::item_list_registered(lua_State* vm)
{
    const auto* api = item_api(vm);
    std::array<vise_wheel_item_info_v1, vise::core::kWheelMaxCustom> rows{};
    uint32_t count = 0u;
    if (api) {
        for (auto& row : rows)
            row.size = static_cast<uint32_t>(sizeof(row));
        const auto status = api->list_registered(api->ctx, rows.data(),
                                                 static_cast<uint32_t>(rows.size()), &count);
        if (status != VISE_OK || count > rows.size())
            count = 0u;
    }

    lua_createtable(vm, static_cast<int>(count), 0);
    for (uint32_t i = 0u; i < count; ++i) {
        const auto& rec = rows[i];
        lua_createtable(vm, 0, 6);
        lua_pushnumber(vm, static_cast<double>(rec.item_id));
        lua_setfield(vm, -2, "item_id");
        lua_pushnumber(vm, static_cast<double>(rec.template_id));
        lua_setfield(vm, -2, "template_id");
        lua_pushnumber(vm, static_cast<double>(rec.icon_hash));
        lua_setfield(vm, -2, "icon_hash");
        lua_pushnumber(vm, static_cast<double>(rec.model_hash));
        lua_setfield(vm, -2, "model_hash");
        lua_pushnumber(vm, static_cast<double>(rec.name_label));
        lua_setfield(vm, -2, "name_label");
        if (rec.name != nullptr && rec.name[0] != '\0') {
            lua_pushstring(vm, rec.name);
            lua_setfield(vm, -2, "name");
        }
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

namespace {

void push_weapon_key(lua_State* vm, const char* field, uint64_t key)
{
    if (key == 0u) {
        lua_pushnil(vm);
    } else {
        char text[24];
        std::snprintf(text, sizeof(text), "0x%016llX", static_cast<unsigned long long>(key));
        lua_pushstring(vm, text);
    }
    lua_setfield(vm, -2, field);
}

void push_weapon_info_table(lua_State* vm, const vise_weapon_info_v1& info)
{
    lua_createtable(vm, 0, 12);
    lua_pushnumber(vm, static_cast<double>(info.weapon_hash));
    lua_setfield(vm, -2, "weapon_hash");
    lua_pushnumber(vm, static_cast<double>(info.spec_hash));
    lua_setfield(vm, -2, "spec_hash");
    lua_pushnumber(vm, static_cast<double>(info.spec_hash));
    lua_setfield(vm, -2, "item_hash");
    lua_pushnumber(vm, static_cast<double>(info.template_weapon_hash));
    lua_setfield(vm, -2, "template_weapon_hash");
    lua_pushnumber(vm, static_cast<double>(info.template_spec_hash));
    lua_setfield(vm, -2, "template_spec_hash");
    lua_pushnumber(vm, static_cast<double>(info.label_text));
    lua_setfield(vm, -2, "label_text");
    if (info.label != nullptr)
        lua_pushstring(vm, info.label);
    else
        lua_pushnil(vm);
    lua_setfield(vm, -2, "label");
    if (info.icon_name != nullptr)
        lua_pushstring(vm, info.icon_name);
    else
        lua_pushnil(vm);
    lua_setfield(vm, -2, "icon");
    push_weapon_key(vm, "icon_key", info.icon_key);
    push_weapon_key(vm, "template_icon_key", info.template_icon_key);
    lua_pushnumber(vm, static_cast<double>(info.icon_swapped));
    lua_setfield(vm, -2, "icon_swapped");
    lua_pushboolean(vm, info.droppable != 0u ? 1 : 0);
    lua_setfield(vm, -2, "droppable");
}

bool parse_u64_hex(const char* text, size_t length, uint64_t& out) noexcept
{
    if (!text || length < 3u || length > 18u || text[0] != '0' || (text[1] != 'x' && text[1] != 'X'))
        return false;
    uint64_t value = 0u;
    for (size_t i = 2u; i < length; ++i) {
        const char ch = text[i];
        uint32_t digit = 0u;
        if (ch >= '0' && ch <= '9')
            digit = static_cast<uint32_t>(ch - '0');
        else if (ch >= 'a' && ch <= 'f')
            digit = static_cast<uint32_t>(ch - 'a' + 10);
        else if (ch >= 'A' && ch <= 'F')
            digit = static_cast<uint32_t>(ch - 'A' + 10);
        else
            return false;
        // 16 hex digits fill a u64. Another digit would shift the top nibble out.
        if (value > 0x0FFFFFFFFFFFFFFFull)
            return false;
        value = (value << 4u) | digit;
    }
    out = value;
    return value != 0u;
}

bool copy_small_text(const char* text, size_t length, char* out, size_t cap) noexcept
{
    if (!text || length == 0u || length >= cap || length > 255u)
        return false;
    std::memcpy(out, text, length);
    out[length] = '\0';
    return true;
}

// Reads an optional icon option: nil/false -> none; string "0x..." -> u64 key;
// number -> u64 key (exact up to 2^53); any other string -> texture name.
const char* read_weapon_key_option(lua_State* vm, int table, const char* primary, const char* alias,
                                   char* name_buf, size_t name_cap, uint64_t& key)
{
    key = 0u;
    name_buf[0] = '\0';
    push_shop_field(vm, table, primary, alias);
    const int type = lua_type(vm, -1);
    if (type == LUA_TNIL || type == LUA_TBOOLEAN) {
        lua_pop(vm, 1);
        return nullptr;
    }
    if (type == LUA_TSTRING) {
        size_t length = 0u;
        const char* text = lua_tolstring(vm, -1, &length);
        if (length >= 3u && text[0] == '0' && (text[1] == 'x' || text[1] == 'X')) {
            const bool ok = parse_u64_hex(text, length, key);
            lua_pop(vm, 1);
            return ok ? nullptr : "invalid icon key";
        }
        const bool ok = copy_small_text(text, length, name_buf, name_cap);
        lua_pop(vm, 1);
        return ok ? nullptr : "invalid icon";
    }
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, -1);
        if (!std::isfinite(value) || value < 0.0 || value > 9007199254740991.0 ||
            std::floor(value) != value) {
            lua_pop(vm, 1);
            return "invalid icon";
        }
        key = static_cast<uint64_t>(value);
        lua_pop(vm, 1);
        return nullptr;
    }
    lua_pop(vm, 1);
    return "invalid icon";
}

} // namespace

int Script::weapon_can_register(lua_State* vm)
{
    const auto* api = registered_weapon_api(vm);
    const bool available = api && api->is_available && api->is_available(api->ctx) != 0;
    lua_pushboolean(vm, available ? 1 : 0);
    return 1;
}

int Script::weapon_register(lua_State* vm)
{
    const auto* api = registered_weapon_api(vm);
    if (!api)
        return push_shop_fail(vm, "weapon registration unavailable");
    if (lua_type(vm, 1) != LUA_TTABLE)
        return push_shop_fail(vm, "options must be a table");

    vise_weapon_register_v1 item{};
    item.size = static_cast<uint32_t>(sizeof(item));

    push_shop_field(vm, 1, "name", "weapon");
    if (!read_shop_u32(vm, -1, item.weapon_hash, false)) {
        lua_pop(vm, 1);
        return push_shop_fail(vm, "invalid name");
    }
    lua_pop(vm, 1);

    push_shop_field(vm, 1, "spec", "spec_name");
    if (!lua_isnil(vm, -1)) {
        if (!read_shop_u32(vm, -1, item.spec_hash, false)) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid spec");
        }
    }
    lua_pop(vm, 1);
    if (item.spec_hash == 0u)
        item.spec_hash = item.weapon_hash;

    char template_text[256]{};
    push_shop_field(vm, 1, "template", "template_hash");
    const int template_type = lua_type(vm, -1);
    if (template_type == LUA_TSTRING) {
        size_t length = 0u;
        const char* text = lua_tolstring(vm, -1, &length);
        if (!copy_small_text(text, length, template_text, sizeof(template_text))) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid template");
        }
        if (!read_shop_u32(vm, -1, item.template_hash, false)) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid template");
        }
    } else if (template_type == LUA_TNUMBER) {
        if (!read_shop_u32(vm, -1, item.template_hash, false)) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid template");
        }
    } else {
        lua_pop(vm, 1);
        return push_shop_fail(vm, "invalid template");
    }
    lua_pop(vm, 1);

    char label_buf[256]{};
    push_shop_field(vm, 1, "label", nullptr);
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TSTRING) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid label");
        }
        size_t length = 0u;
        const char* text = lua_tolstring(vm, -1, &length);
        if (length != 0u && !copy_small_text(text, length, label_buf, sizeof(label_buf))) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid label");
        }
    }
    lua_pop(vm, 1);
    if (label_buf[0] != '\0')
        item.label = label_buf;

    char icon_buf[256]{};
    if (const char* error = read_weapon_key_option(vm, 1, "icon", nullptr, icon_buf,
                                                   sizeof(icon_buf), item.icon_key))
        return push_shop_fail(vm, error);
    if (icon_buf[0] != '\0')
        item.icon_name = icon_buf;

    char template_icon_buf[256]{};
    push_shop_field(vm, 1, "template_icon", nullptr);
    if (lua_isnil(vm, -1) && template_text[0] != '\0') {
        lua_pop(vm, 1);
        std::memcpy(template_icon_buf, template_text, sizeof(template_icon_buf));
        item.template_icon_name = template_icon_buf;
    } else {
        lua_pop(vm, 1);
        if (const char* error = read_weapon_key_option(vm, 1, "template_icon", nullptr,
                                                       template_icon_buf,
                                                       sizeof(template_icon_buf),
                                                       item.template_icon_key))
            return push_shop_fail(vm, error);
        if (template_icon_buf[0] != '\0')
            item.template_icon_name = template_icon_buf;
    }

    push_shop_field(vm, 1, "droppable", nullptr);
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TBOOLEAN) {
            lua_pop(vm, 1);
            return push_shop_fail(vm, "invalid droppable");
        }
        const bool droppable = lua_toboolean(vm, -1) != 0;
        lua_pop(vm, 1);
        if (!droppable)
            return push_shop_fail(vm, "droppable=false is not supported; weapons drop natively");
    } else {
        lua_pop(vm, 1);
    }

    vise_weapon_info_v1 info{};
    info.size = static_cast<uint32_t>(sizeof(info));
    const vise_status_t status = api->register_weapon(api->ctx, &item, &info);
    if (status != VISE_OK)
        return push_shop_fail(vm, vise_status_name(status));
    lua_pushboolean(vm, 1);
    push_weapon_info_table(vm, info);
    return 2;
}

int Script::weapon_is_registered(lua_State* vm)
{
    const auto* api = registered_weapon_api(vm);
    uint32_t key = 0u;
    const bool registered = api != nullptr && read_shop_u32(vm, 1, key, false) &&
                            api->is_registered(api->ctx, key) != 0;
    lua_pushboolean(vm, registered ? 1 : 0);
    return 1;
}

int Script::weapon_registered_count(lua_State* vm)
{
    const auto* api = registered_weapon_api(vm);
    const uint32_t count = api ? api->registered_count(api->ctx) : 0u;
    lua_pushnumber(vm, static_cast<double>(count));
    return 1;
}

int Script::weapon_list_registered(lua_State* vm)
{
    const auto* api = registered_weapon_api(vm);
    std::array<vise_weapon_info_v1, vise::core::kWeaponMaxCustom> rows{};
    uint32_t count = 0u;
    if (api) {
        for (auto& row : rows)
            row.size = static_cast<uint32_t>(sizeof(row));
        const auto status = api->list_registered(api->ctx, rows.data(),
                                                 static_cast<uint32_t>(rows.size()), &count);
        if (status != VISE_OK || count > rows.size())
            count = 0u;
    }
    lua_createtable(vm, static_cast<int>(count), 0);
    for (uint32_t i = 0u; i < count; ++i) {
        push_weapon_info_table(vm, rows[i]);
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

namespace {

[[nodiscard]] std::size_t bounded_cstr_len(const char* s, std::size_t cap) noexcept
{
    if (!s)
        return 0u;
    std::size_t len = 0u;
    while (len < cap && s[len] != '\0')
        ++len;
    return len;
}

void push_modshop_part_status(lua_State* vm, const vise_modshop_part_status_v1& rec)
{
    lua_createtable(vm, 0, 15);

    const std::size_t id_len = bounded_cstr_len(rec.id, sizeof(rec.id));
    lua_pushlstring(vm, rec.id, id_len);
    lua_setfield(vm, -2, "id");

    const std::size_t mod_id_len = bounded_cstr_len(rec.mod_id, sizeof(rec.mod_id));
    lua_pushlstring(vm, rec.mod_id, mod_id_len);
    lua_setfield(vm, -2, "mod_id");

    lua_pushstring(vm, rec.is_runtime != 0 ? "runtime" : "declarative");
    lua_setfield(vm, -2, "source");

    lua_pushboolean(vm, rec.installed != 0 ? 1 : 0);
    lua_setfield(vm, -2, "installed");

    lua_pushboolean(vm, rec.available != 0 ? 1 : 0);
    lua_setfield(vm, -2, "available");

    lua_pushnumber(vm, static_cast<double>(rec.item_hash));
    lua_setfield(vm, -2, "item_hash");

    lua_pushnumber(vm, static_cast<double>(rec.part_hash));
    lua_setfield(vm, -2, "part_hash");

    lua_pushnumber(vm, static_cast<double>(rec.slot_hash));
    lua_setfield(vm, -2, "slot_hash");

    lua_pushnumber(vm, static_cast<double>(rec.shop_hash));
    lua_setfield(vm, -2, "shop_hash");

    lua_pushnumber(vm, static_cast<double>(rec.list_hash));
    lua_setfield(vm, -2, "list_hash");

    if (rec.has_strength != 0) {
        lua_pushnumber(vm, static_cast<double>(rec.strength));
        lua_setfield(vm, -2, "strength");
    }

    if (rec.has_price != 0) {
        lua_pushnumber(vm, static_cast<double>(rec.price));
        lua_setfield(vm, -2, "price");
    }

    lua_pushnumber(vm, static_cast<double>(rec.dent_scale));
    lua_setfield(vm, -2, "dent_scale");

    lua_pushnumber(vm, static_cast<double>(rec.coverage));
    lua_setfield(vm, -2, "coverage");

    const std::size_t reason_len = bounded_cstr_len(rec.reason, sizeof(rec.reason));
    if (rec.installed == 0 && reason_len > 0u) {
        lua_pushlstring(vm, rec.reason, reason_len);
        lua_setfield(vm, -2, "reason");
    }
}

[[nodiscard]] bool valid_durability_rule_id(std::string_view id) noexcept
{
    if (id.empty() || id.size() >= VISE_DURABILITY_RULE_ID_MAX)
        return false;
    for (const char ch : id) {
        const unsigned char c = static_cast<unsigned char>(ch);
        const bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                        (c >= '0' && c <= '9') || c == '_' || c == '-' || c == ':' || c == '.';
        if (!ok)
            return false;
    }
    return true;
}

[[nodiscard]] bool read_durability_vehicle_handle(lua_State* vm, int index, uint64_t& out_lo,
                                                  uint64_t& out_hi) noexcept
{
    out_lo = 0u;
    out_hi = 0u;
    const int type = lua_type(vm, index);
    if (type == LUA_TNUMBER) {
        uint64_t value = 0u;
        if (!read_exact_u64(vm, index, value) || value == 0u)
            return false;
        out_lo = value;
        out_hi = 0u;
        return true;
    }
    if (type == LUA_TSTRING) {
        std::size_t length = 0u;
        const char* text = lua_tolstring(vm, index, &length);
        if (text == nullptr || length == 0u)
            return false;
        if (length == 16u) {
            uint64_t lo = 0u;
            uint64_t hi = 0u;
            std::memcpy(&lo, text, sizeof(lo));
            std::memcpy(&hi, text + sizeof(lo), sizeof(hi));
            if (lo == 0u && hi == 0u)
                return false;
            out_lo = lo;
            out_hi = hi;
            return true;
        }
        const std::string_view view(text, length);
        std::string_view hex = view;
        if (length == 34u && view[0] == '0' && (view[1] == 'x' || view[1] == 'X'))
            hex = view.substr(2u);
        if (hex.size() == 32u) {
            uint64_t lo = 0u;
            uint64_t hi = 0u;
            if (!parse_hex_qword16(hex.substr(0u, 16u), lo) ||
                !parse_hex_qword16(hex.substr(16u), hi) || (lo == 0u && hi == 0u)) {
                return false;
            }
            out_lo = lo;
            out_hi = hi;
            return true;
        }
        uint64_t value = 0u;
        if (!parse_u64_string(view, value) || value == 0u)
            return false;
        out_lo = value;
        out_hi = 0u;
        return true;
    }
    return false;
}

int push_api_fail(lua_State* vm, const char* reason)
{
    lua_pushboolean(vm, 0);
    lua_pushstring(vm, reason ? reason : "unavailable");
    return 2;
}

} // namespace

int Script::story_inspect_script(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    const auto api = rt ? rt->resolve_story_script_api() : std::nullopt;
    if (!api)
        return story_error(vm, "unbound");
    uint32_t hash = 0;
    if (!read_script_hash(vm, 1, hash))
        return story_error(vm, "expected a script name or hash");
    uint32_t total = 0;
    if (api->inspect(api->ctx, hash, nullptr, 0u, &total) == 0) {
        lua_createtable(vm, 0, 7);
        lua_pushboolean(vm, 0);
        lua_setfield(vm, -2, "loaded");
        lua_pushnumber(vm, hash);
        lua_setfield(vm, -2, "hash");
        lua_pushnumber(vm, 0);
        lua_setfield(vm, -2, "entry_count");
        lua_pushnumber(vm, 0);
        lua_setfield(vm, -2, "first_hash");
        lua_pushnumber(vm, 0);
        lua_setfield(vm, -2, "first_pc");
        lua_pushnumber(vm, 0);
        lua_setfield(vm, -2, "first_argc");
        lua_createtable(vm, 0, 0);
        lua_setfield(vm, -2, "entries");
        return 1;
    }
    const uint32_t cap = total > VISE_STORY_MAX_ENTRIES ? VISE_STORY_MAX_ENTRIES : total;
    std::vector<vise_story_entry_v1> entries(cap);
    uint32_t reported = 0;
    if (cap != 0u &&
        api->inspect(api->ctx, hash, entries.data(), cap, &reported) == 0)
        return story_error(vm, "unavailable");
    lua_createtable(vm, 0, 7);
    lua_pushboolean(vm, 1);
    lua_setfield(vm, -2, "loaded");
    lua_pushnumber(vm, hash);
    lua_setfield(vm, -2, "hash");
    lua_pushnumber(vm, reported != 0u ? reported : total);
    lua_setfield(vm, -2, "entry_count");
    const uint32_t shown = cap;
    lua_pushnumber(vm, shown ? entries[0].hash : 0u);
    lua_setfield(vm, -2, "first_hash");
    lua_pushnumber(vm, shown ? entries[0].pc : 0u);
    lua_setfield(vm, -2, "first_pc");
    lua_pushnumber(vm, shown ? entries[0].arg_count : 0u);
    lua_setfield(vm, -2, "first_argc");
    lua_createtable(vm, static_cast<int>(shown), 0);
    for (uint32_t i = 0; i < shown; ++i) {
        lua_createtable(vm, 0, 3);
        lua_pushnumber(vm, entries[i].hash);
        lua_setfield(vm, -2, "hash");
        lua_pushnumber(vm, entries[i].pc);
        lua_setfield(vm, -2, "pc");
        lua_pushnumber(vm, entries[i].arg_count);
        lua_setfield(vm, -2, "argc");
        lua_rawseti(vm, -2, static_cast<int>(i + 1));
    }
    lua_setfield(vm, -2, "entries");
    return 1;
}

int Script::story_inspect_type(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    const auto api = rt ? rt->resolve_story_script_api() : std::nullopt;
    if (!api)
        return story_error(vm, "unbound");
    uint32_t script_hash = 0;
    if (!read_script_hash(vm, 1, script_hash))
        return story_error(vm, "expected a script name or hash");
    uint64_t type_hash = 0;
    uint32_t index = 0;
    const int selector = lua_type(vm, 2);
    if (selector == LUA_TNUMBER) {
        const double raw = lua_tonumber(vm, 2);
        if (!std::isfinite(raw) || raw < 0.0 || std::floor(raw) != raw)
            return story_error(vm, "expected a type hash or index");
        if (raw < static_cast<double>(VISE_STORY_MAX_TYPES))
            index = static_cast<uint32_t>(raw);
        else if (raw <= 9007199254740991.0)
            type_hash = static_cast<uint64_t>(raw);
        else
            return story_error(vm, "expected a type hash or index");
    } else if (!read_type_hash(vm, 2, type_hash)) {
        return story_error(vm, "expected a type hash or index");
    }
    vise_story_type_v1 type{};
    const int found = api->inspect_type(api->ctx, script_hash, type_hash, index, &type);
    if (!found)
        type = {};
    push_story_type(vm, type, found != 0);
    return 1;
}

int Script::story_list_script_types(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    const auto api = rt ? rt->resolve_story_script_api() : std::nullopt;
    if (!api)
        return story_error(vm, "unbound");
    uint32_t script_hash = 0;
    if (!read_script_hash(vm, 1, script_hash))
        return story_error(vm, "expected a script name or hash");
    uint32_t limit = VISE_STORY_MAX_TYPES;
    if (!lua_isnoneornil(vm, 2)) {
        const double raw = luaL_checknumber(vm, 2);
        if (!std::isfinite(raw) || raw < 0.0 || raw > static_cast<double>(VISE_STORY_MAX_TYPES) ||
            std::floor(raw) != raw)
            return story_error(vm, "limit must be an integer 0..256");
        limit = static_cast<uint32_t>(raw);
    }
    std::vector<vise_story_type_v1> types(limit);
    const uint32_t count =
        limit == 0u ? 0u : api->list_types(api->ctx, script_hash, types.data(), limit);
    const uint32_t shown = count > limit ? limit : count;
    lua_createtable(vm, static_cast<int>(shown), 0);
    for (uint32_t i = 0; i < shown; ++i) {
        push_story_type(vm, types[i], true);
        lua_rawseti(vm, -2, static_cast<int>(i + 1));
    }
    return 1;
}

int Script::story_launch_with_args(lua_State* vm)
{
    auto* rt = script(vm).owner_runtime();
    const auto api = rt ? rt->resolve_story_script_api() : std::nullopt;
    if (!api)
        return story_error(vm, "unbound");
    vise_story_launch_v1 options{};
    if (!read_script_hash(vm, 1, options.script_hash))
        return story_error(vm, "expected a script name or hash");
    std::vector<uint8_t> payload;
    if (!read_payload(vm, 2, payload))
        return story_error(vm, "payload must be a byte string or array of 0..255");
    if (!read_launch_options(vm, 3, options))
        return story_error(vm, "expected launch options");
    uint32_t request_id = 0;
    const auto result = api->launch(api->ctx, &options, payload.empty() ? nullptr : payload.data(),
                                    static_cast<uint32_t>(payload.size()), &request_id);
    if (rt)
        rt->remember_story_request(request_id);
    if (result == VISE_STORY_QUEUED || result == VISE_STORY_STARTED) {
        lua_pushnumber(vm, request_id);
        lua_pushstring(vm, story_result_name(result));
        return 2;
    }
    lua_pushnil(vm);
    lua_pushstring(vm, story_result_name(result));
    return 2;
}

int Script::story_launch_script_status(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    const auto api = rt ? rt->resolve_story_script_api() : std::nullopt;
    if (!api)
        return story_error(vm, "unbound");
    uint32_t request_id = rt ? rt->story_request() : 0u;
    if (!lua_isnoneornil(vm, 1)) {
        const double raw = luaL_checknumber(vm, 1);
        if (!std::isfinite(raw) || raw < 0.0 || raw > 4294967295.0 || std::floor(raw) != raw)
            return story_error(vm, "expected a uint32 request id");
        request_id = static_cast<uint32_t>(raw);
    }
    uint32_t thread_id = 0;
    const auto result = api->status(api->ctx, request_id, &thread_id);
    lua_createtable(vm, 0, 3);
    lua_pushstring(vm, story_result_name(result));
    lua_setfield(vm, -2, "result");
    lua_pushnumber(vm, thread_id);
    lua_setfield(vm, -2, "thread_id");
    lua_pushnumber(vm, request_id);
    lua_setfield(vm, -2, "request_id");
    return 1;
}

std::optional<vise_modshop_api_v1> Script::modshop_api(lua_State* vm)
{
    auto* rt = script(vm).owner_runtime();
    if (!rt)
        return std::nullopt;
    return rt->resolve_modshop_api();
}

void Script::release_modshop_entries() noexcept
{
    owned_modshop_parts_.clear();
    if (!modshop_touched_ || modshop_owner_id_ == 0u)
        return;
    modshop_touched_ = false;
    const auto api = runtime_ ? runtime_->cached_modshop_api() : std::optional<vise_modshop_api_v1>{};
    if (!api || !api->clear_owner)
        return;
    (void)api->clear_owner(api->ctx, modshop_owner_id_);
}

std::optional<vise_vehicle_durability_api_v1> Script::durability_api(lua_State* vm)
{
    const auto* rt = script(vm).owner_runtime();
    if (!rt)
        return std::nullopt;
    return rt->resolve_durability_api();
}

void Script::release_durability_entries() noexcept
{
    owned_crumple_rules_.clear();
    if (!durability_touched_ || durability_owner_id_ == 0u)
        return;
    durability_touched_ = false;
    const auto api = runtime_ ? runtime_->cached_durability_api()
                              : std::optional<vise_vehicle_durability_api_v1>{};
    if (!api) {
        durability_glass_safe_ = false;
        durability_windscreen_safe_ = false;
        durability_vehicle_overrides_.clear();
        return;
    }
    (void)api->clear_owner_rules(api->ctx, durability_owner_id_);
    if (durability_glass_safe_) {
        (void)api->set_glass_crash_safe(api->ctx, durability_owner_id_, 0);
        durability_glass_safe_ = false;
    }
    if (durability_windscreen_safe_) {
        (void)api->set_windscreen_eject_safe(api->ctx, durability_owner_id_, 0);
        durability_windscreen_safe_ = false;
    }
    for (const auto& [lo, hi] : durability_vehicle_overrides_)
        (void)api->set_vehicle_dent_scale(api->ctx, durability_owner_id_, lo, hi, 0.0f);
    durability_vehicle_overrides_.clear();
}

void Script::release_timecycle_entries() noexcept
{
    if (!timecycle_touched_ || timecycle_owner_id_ == 0u)
        return;
    timecycle_touched_ = false;
    const auto api =
        runtime_ ? runtime_->cached_timecycle_api() : std::optional<vise_timecycle_api_v1>{};
    if (!api || !api->clear_owner)
        return;
    (void)api->clear_owner(api->ctx, timecycle_owner_id_);
}

void Script::release_weapon_tuning_entries() noexcept
{
    if (!weapon_tuning_touched_ || weapon_tuning_owner_id_ == 0u)
        return;
    weapon_tuning_touched_ = false;
    const auto api = runtime_ ? runtime_->cached_weapon_tuning_api()
                              : std::optional<vise_weapon_tuning_api_v1>{};
    if (!api || !api->clear_owner)
        return;
    (void)api->clear_owner(api->ctx, weapon_tuning_owner_id_);
}

void Script::commit_modshop_and_durability() noexcept
{
    suspended_modshop_parts_.clear();
    suspended_crumple_rules_.clear();
}

void Script::rollback_core_overrides(Script* running) noexcept
{
    release_modshop_entries();
    release_durability_entries();
    release_timecycle_entries();
    release_weapon_tuning_entries();

    if (running != nullptr) {
        if (!suspended_modshop_parts_.empty()) {
            const auto api =
                runtime_ ? runtime_->cached_modshop_api() : std::optional<vise_modshop_api_v1>{};
            if (api && api->register_part && running->modshop_owner_id_ != 0u) {
                for (const auto& part : suspended_modshop_parts_) {
                    vise_modshop_part_register_v1 reg{};
                    reg.size = static_cast<uint32_t>(sizeof(reg));
                    reg.item_hash = part.item_hash;
                    reg.part_hash = part.part_hash;
                    reg.slot_hash = part.slot_hash;
                    reg.shop_hash = part.shop_hash;
                    reg.list_hash = part.list_hash;
                    reg.category_hash = part.category_hash;
                    reg.fits_hash = part.fits_hash;
                    reg.name_label_hash = part.name_label_hash;
                    reg.about_label_hash = part.about_label_hash;
                    reg.price = part.price;
                    reg.has_price = part.has_price;
                    reg.strength = part.strength;
                    reg.has_strength = part.has_strength;
                    reg.coverage = part.coverage;
                    reg.dent_scale = part.dent_scale;
                    reg.flags = part.flags;
                    reg.id = part.id.c_str();
                    reg.mod_id = part.mod_id.empty() ? nullptr : part.mod_id.c_str();
                    reg.label = part.label.empty() ? nullptr : part.label.c_str();
                    if (api->register_part(api->ctx, running->modshop_owner_id_, &reg) == VISE_OK) {
                        running->modshop_touched_ = true;
                        try {
                            running->owned_modshop_parts_.push_back(part);
                        } catch (...) {
                        }
                    }
                }
            }
        }
        if (!suspended_crumple_rules_.empty()) {
            const auto api = runtime_ ? runtime_->cached_durability_api()
                                      : std::optional<vise_vehicle_durability_api_v1>{};
            if (api && running->durability_owner_id_ != 0u) {
                for (const auto& spec : suspended_crumple_rules_) {
                    vise_crumple_rule_v1 r{};
                    r.size = static_cast<uint32_t>(sizeof(r));
                    r.min_strength = spec.min_strength;
                    r.max_strength = spec.max_strength;
                    r.dent_scale = spec.dent_scale;
                    const std::size_t n =
                        std::min<std::size_t>(spec.id.size(), VISE_DURABILITY_RULE_ID_MAX - 1u);
                    if (n > 0u)
                        std::memcpy(r.id, spec.id.data(), n);
                    r.id[n] = '\0';
                    if (api->add_crumple_rule(api->ctx, running->durability_owner_id_, &r) ==
                        VISE_OK) {
                        running->durability_touched_ = true;
                        try {
                            running->owned_crumple_rules_.push_back(spec);
                        } catch (...) {
                        }
                    }
                }
            }
        }
    }
    suspended_modshop_parts_.clear();
    suspended_crumple_rules_.clear();
}

int Script::modshop_is_available(lua_State* vm)
{
    const auto api = modshop_api(vm);
    const bool available = api.has_value() && api->is_available(api->ctx) != 0;
    lua_pushboolean(vm, available ? 1 : 0);
    return 1;
}

int Script::modshop_status(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api) {
        lua_pushstring(vm, "unbound");
        return 1;
    }
    char buf[64]{};
    const auto st = api->status(api->ctx, buf, static_cast<uint32_t>(sizeof(buf)));
    const std::size_t len = bounded_cstr_len(buf, sizeof(buf));
    if (st != VISE_OK || len == 0u) {
        lua_pushstring(vm, "unbound");
        return 1;
    }
    lua_pushlstring(vm, buf, len);
    return 1;
}

int Script::modshop_list_registered(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api) {
        lua_createtable(vm, 0, 0);
        return 1;
    }
    constexpr uint32_t kMaxList = 256u;
    std::vector<vise_modshop_part_status_v1> rows(kMaxList);
    for (auto& row : rows)
        row.size = static_cast<uint32_t>(sizeof(row));
    uint32_t count = 0u;
    const auto st = api->list_registered(api->ctx, rows.data(), kMaxList, &count);
    if (st != VISE_OK || count > kMaxList)
        count = 0u;
    lua_createtable(vm, static_cast<int>(count), 0);
    for (uint32_t i = 0u; i < count; ++i) {
        push_modshop_part_status(vm, rows[i]);
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

int Script::modshop_list_shop_items(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api) {
        lua_createtable(vm, 0, 0);
        return 1;
    }
    uint32_t shop_hash = 0u;
    if (!lua_isnoneornil(vm, 1)) {
        if (!read_shop_u32(vm, 1, shop_hash, true)) {
            lua_createtable(vm, 0, 0);
            return 1;
        }
    }
    constexpr uint32_t kMaxList = 256u;
    std::vector<vise_modshop_part_status_v1> rows(kMaxList);
    for (auto& row : rows)
        row.size = static_cast<uint32_t>(sizeof(row));
    uint32_t count = 0u;
    const auto st = api->list_shop_items(api->ctx, shop_hash, rows.data(), kMaxList, &count);
    if (st != VISE_OK || count > kMaxList)
        count = 0u;
    lua_createtable(vm, static_cast<int>(count), 0);
    for (uint32_t i = 0u; i < count; ++i) {
        push_modshop_part_status(vm, rows[i]);
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

int Script::modshop_get_part_status(lua_State* vm)
{
    if (lua_type(vm, 1) != LUA_TSTRING) {
        lua_pushnil(vm);
        return 1;
    }
    std::size_t id_len = 0u;
    const char* id_str = lua_tolstring(vm, 1, &id_len);
    if (!id_str || id_len == 0u || id_len >= 68u || std::memchr(id_str, '\0', id_len) != nullptr) {
        lua_pushnil(vm);
        return 1;
    }
    const auto api = modshop_api(vm);
    if (!api) {
        lua_pushnil(vm);
        return 1;
    }
    char id_buf[68]{};
    std::memcpy(id_buf, id_str, id_len);
    id_buf[id_len] = '\0';

    vise_modshop_part_status_v1 out{};
    out.size = static_cast<uint32_t>(sizeof(out));
    const auto st = api->get_part_status(api->ctx, id_buf, &out);
    if (st != VISE_OK && st != VISE_ERR_NOT_FOUND) {
        lua_pushnil(vm);
        return 1;
    }
    push_modshop_part_status(vm, out);
    return 1;
}

int Script::modshop_register_part(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api || !api->register_part)
        return push_api_fail(vm, "unavailable");
    if (lua_type(vm, 1) != LUA_TTABLE)
        return push_api_fail(vm, "options must be a table");

    lua_getfield(vm, 1, "id");
    if (lua_type(vm, -1) != LUA_TSTRING) {
        lua_pop(vm, 1);
        return push_api_fail(vm, "invalid_id");
    }
    std::size_t id_len = 0u;
    const char* id_str = lua_tolstring(vm, -1, &id_len);
    if (!id_str || id_len == 0u || id_len > 64u || std::memchr(id_str, '\0', id_len) != nullptr) {
        lua_pop(vm, 1);
        return push_api_fail(vm, "invalid_id");
    }
    const std::string id_copy(id_str, id_len);
    lua_pop(vm, 1);

    vise_modshop_part_register_v1 reg{};
    reg.size = static_cast<uint32_t>(sizeof(reg));
    reg.coverage = 1.0f;
    reg.dent_scale = 1.0f;
    reg.id = id_copy.c_str();

    if (const char* err =
            read_optional_u32_field(vm, 1, "item", "item_hash", reg.item_hash, "invalid_item"))
        return push_api_fail(vm, err);
    if (reg.item_hash == 0u) {
        if (const char* err = read_optional_u32_field(vm, 1, "template_item", nullptr,
                                                      reg.item_hash, "invalid_item"))
            return push_api_fail(vm, err);
    }
    if (const char* err =
            read_optional_u32_field(vm, 1, "part", "part_hash", reg.part_hash, "invalid_part"))
        return push_api_fail(vm, err);
    if (reg.part_hash == 0u) {
        if (const char* err = read_optional_u32_field(vm, 1, "template_part", nullptr,
                                                      reg.part_hash, "invalid_part"))
            return push_api_fail(vm, err);
    }
    if (const char* err =
            read_optional_u32_field(vm, 1, "slot", "slot_hash", reg.slot_hash, "invalid_slot"))
        return push_api_fail(vm, err);
    if (const char* err =
            read_optional_u32_field(vm, 1, "shop", "shop_hash", reg.shop_hash, "invalid_shop"))
        return push_api_fail(vm, err);
    if (const char* err =
            read_optional_u32_field(vm, 1, "list", "list_hash", reg.list_hash, "invalid_list"))
        return push_api_fail(vm, err);
    if (const char* err = read_optional_u32_field(vm, 1, "category", "category_hash",
                                                  reg.category_hash, "invalid_category"))
        return push_api_fail(vm, err);
    if (const char* err =
            read_optional_u32_field(vm, 1, "fits", "fits_hash", reg.fits_hash, "invalid_fits"))
        return push_api_fail(vm, err);

    lua_getfield(vm, 1, "price");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_price");
        }
        const double p = lua_tonumber(vm, -1);
        if (!std::isfinite(p) || p < 0.0 || p > static_cast<double>(vise::core::kModShopMaxPrice) ||
            std::floor(p) != p) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_price");
        }
        reg.price = static_cast<uint32_t>(p);
        reg.has_price = 1;
    }
    lua_pop(vm, 1);

    lua_getfield(vm, 1, "strength");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_strength");
        }
        const double s = lua_tonumber(vm, -1);
        if (!std::isfinite(s) || s <= 0.0 || s > 10.0) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_strength");
        }
        reg.strength = static_cast<float>(s);
        reg.has_strength = 1;
    }
    lua_pop(vm, 1);

    lua_getfield(vm, 1, "coverage");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_coverage");
        }
        const double c = lua_tonumber(vm, -1);
        if (!std::isfinite(c) || c < 0.0 || c > 1.0) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_coverage");
        }
        reg.coverage = static_cast<float>(c);
    }
    lua_pop(vm, 1);

    lua_getfield(vm, 1, "dent_scale");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_dent_scale");
        }
        const double ds = lua_tonumber(vm, -1);
        if (!std::isfinite(ds) || ds < 0.0 || ds > 4.0) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_dent_scale");
        }
        reg.dent_scale = static_cast<float>(ds);
    }
    lua_pop(vm, 1);

    std::string mod_id_copy;
    lua_getfield(vm, 1, "mod_id");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TSTRING) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_mod_id");
        }
        std::size_t len = 0u;
        const char* s = lua_tolstring(vm, -1, &len);
        if (!s || len == 0u || len > 64u || std::memchr(s, '\0', len) != nullptr) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_mod_id");
        }
        mod_id_copy.assign(s, len);
        reg.mod_id = mod_id_copy.c_str();
    }
    lua_pop(vm, 1);

    std::string label_copy;
    lua_getfield(vm, 1, "label");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TSTRING) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_label");
        }
        std::size_t len = 0u;
        const char* s = lua_tolstring(vm, -1, &len);
        if (!s || len > 255u || std::memchr(s, '\0', len) != nullptr) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_label");
        }
        label_copy.assign(s, len);
        reg.label = label_copy.c_str();
    }
    lua_pop(vm, 1);

    auto& self = script(vm);
    if (reg.mod_id == nullptr && self.package_.has_value() && !self.package_->id.empty()) {
        mod_id_copy = self.package_->id;
        reg.mod_id = mod_id_copy.c_str();
    }

    auto st = api->register_part(api->ctx, self.modshop_owner_id_, &reg);
    if (st == VISE_ERR_ALREADY_REGISTERED && self.replacing_script_ != nullptr &&
        api->remove_part != nullptr) {
        auto& prev_parts = self.replacing_script_->owned_modshop_parts_;
        auto it = std::find_if(prev_parts.begin(), prev_parts.end(),
                               [&id_copy](const OwnedModshopPart& p) { return p.id == id_copy; });
        if (it != prev_parts.end()) {
            const OwnedModshopPart saved = *it;
            if (api->remove_part(api->ctx, self.replacing_script_->modshop_owner_id_,
                                 id_copy.c_str()) == VISE_OK) {
                prev_parts.erase(it);
                st = api->register_part(api->ctx, self.modshop_owner_id_, &reg);
                if (st == VISE_OK) {
                    const bool already_saved =
                        std::any_of(self.suspended_modshop_parts_.begin(),
                                    self.suspended_modshop_parts_.end(),
                                    [&id_copy](const OwnedModshopPart& p) { return p.id == id_copy; });
                    if (!already_saved)
                        self.suspended_modshop_parts_.push_back(saved);
                } else {
                    vise_modshop_part_register_v1 restore{};
                    restore.size = static_cast<uint32_t>(sizeof(restore));
                    restore.item_hash = saved.item_hash;
                    restore.part_hash = saved.part_hash;
                    restore.slot_hash = saved.slot_hash;
                    restore.shop_hash = saved.shop_hash;
                    restore.list_hash = saved.list_hash;
                    restore.category_hash = saved.category_hash;
                    restore.fits_hash = saved.fits_hash;
                    restore.name_label_hash = saved.name_label_hash;
                    restore.about_label_hash = saved.about_label_hash;
                    restore.price = saved.price;
                    restore.has_price = saved.has_price;
                    restore.strength = saved.strength;
                    restore.has_strength = saved.has_strength;
                    restore.coverage = saved.coverage;
                    restore.dent_scale = saved.dent_scale;
                    restore.flags = saved.flags;
                    restore.id = saved.id.c_str();
                    restore.mod_id = saved.mod_id.empty() ? nullptr : saved.mod_id.c_str();
                    restore.label = saved.label.empty() ? nullptr : saved.label.c_str();
                    if (api->register_part(api->ctx, self.replacing_script_->modshop_owner_id_,
                                           &restore) == VISE_OK) {
                        prev_parts.push_back(saved);
                    }
                }
            }
        }
    }
    if (st == VISE_OK) {
        self.modshop_touched_ = true;
        OwnedModshopPart tracked{};
        tracked.id = id_copy;
        tracked.mod_id = mod_id_copy;
        tracked.label = label_copy;
        tracked.item_hash = reg.item_hash;
        tracked.part_hash = reg.part_hash;
        tracked.slot_hash = reg.slot_hash;
        tracked.shop_hash = reg.shop_hash;
        tracked.list_hash = reg.list_hash;
        tracked.category_hash = reg.category_hash;
        tracked.fits_hash = reg.fits_hash;
        tracked.name_label_hash = reg.name_label_hash;
        tracked.about_label_hash = reg.about_label_hash;
        tracked.price = reg.price;
        tracked.has_price = reg.has_price;
        tracked.strength = reg.strength;
        tracked.has_strength = reg.has_strength;
        tracked.coverage = reg.coverage;
        tracked.dent_scale = reg.dent_scale;
        tracked.flags = reg.flags;
        auto it = std::find_if(self.owned_modshop_parts_.begin(), self.owned_modshop_parts_.end(),
                               [&id_copy](const OwnedModshopPart& p) { return p.id == id_copy; });
        if (it != self.owned_modshop_parts_.end())
            *it = std::move(tracked);
        else
            self.owned_modshop_parts_.push_back(std::move(tracked));
        lua_pushboolean(vm, 1);
        return 1;
    }
    if (st == VISE_ERR_ALREADY_REGISTERED)
        return push_api_fail(vm, "id_in_use");
    return push_api_fail(vm, vise_status_name(st));
}

int Script::modshop_remove_part(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api || !api->remove_part)
        return push_api_fail(vm, "unavailable");
    if (lua_type(vm, 1) != LUA_TSTRING)
        return push_api_fail(vm, "invalid_id");
    std::size_t id_len = 0u;
    const char* id_str = lua_tolstring(vm, 1, &id_len);
    if (!id_str || id_len == 0u || id_len > 64u || std::memchr(id_str, '\0', id_len) != nullptr)
        return push_api_fail(vm, "invalid_id");
    char id_buf[68]{};
    std::memcpy(id_buf, id_str, id_len);
    id_buf[id_len] = '\0';

    auto& self = script(vm);
    const auto st = api->remove_part(api->ctx, self.modshop_owner_id_, id_buf);
    if (st == VISE_OK) {
        const std::string_view key(id_buf, id_len);
        self.owned_modshop_parts_.erase(
            std::remove_if(self.owned_modshop_parts_.begin(), self.owned_modshop_parts_.end(),
                           [key](const OwnedModshopPart& p) { return p.id == key; }),
            self.owned_modshop_parts_.end());
        lua_pushboolean(vm, 1);
        return 1;
    }
    return push_api_fail(vm, vise_status_name(st));
}

int Script::modshop_clear(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api || !api->clear_owner)
        return push_api_fail(vm, "unavailable");
    auto& self = script(vm);
    (void)api->clear_owner(api->ctx, self.modshop_owner_id_);
    self.owned_modshop_parts_.clear();
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::modshop_set_price(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api || !modshop_has_set_price(&*api))
        return push_api_fail(vm, "unavailable");
    uint32_t item_hash = 0u;
    if (!read_shop_u32(vm, 1, item_hash, false))
        return push_api_fail(vm, "invalid_item");
    if (lua_type(vm, 2) != LUA_TNUMBER)
        return push_api_fail(vm, "invalid_price");
    const double p = lua_tonumber(vm, 2);
    if (!std::isfinite(p) || p < 0.0 || p > static_cast<double>(vise::core::kModShopMaxPrice) ||
        std::floor(p) != p) {
        return push_api_fail(vm, "invalid_price");
    }
    if (api->set_price(api->ctx, item_hash, static_cast<uint32_t>(p)) == 0)
        return push_api_fail(vm, "not_found");
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::modshop_get_price(lua_State* vm)
{
    const auto api = modshop_api(vm);
    if (!api || !modshop_has_get_price(&*api)) {
        lua_pushnil(vm);
        return 1;
    }
    uint32_t item_hash = 0u;
    if (!read_shop_u32(vm, 1, item_hash, false)) {
        lua_pushnil(vm);
        return 1;
    }
    uint32_t price = 0u;
    if (api->get_price(api->ctx, item_hash, &price) == 0) {
        lua_pushnil(vm);
        return 1;
    }
    lua_pushnumber(vm, static_cast<double>(price));
    return 1;
}

int Script::modshop_has_part(lua_State* vm)
{
    const auto api = modshop_api(vm);
    uint32_t part_hash = 0u;
    const bool found = api.has_value() && modshop_has_has_part(&*api) &&
                       read_shop_u32(vm, 1, part_hash, false) &&
                       api->has_part(api->ctx, part_hash) != 0;
    lua_pushboolean(vm, found ? 1 : 0);
    return 1;
}

int Script::modshop_stats(lua_State* vm)
{
    vise_modshop_stats_v1 st{};
    st.size = static_cast<uint32_t>(sizeof(st));
    const auto api = modshop_api(vm);
    if (api) {
        if (api->stats(api->ctx, &st) != VISE_OK)
            st = {};
    }
    lua_createtable(vm, 0, 9);
    lua_pushnumber(vm, static_cast<double>(st.mods_queued));
    lua_setfield(vm, -2, "mods_queued");
    lua_pushnumber(vm, static_cast<double>(st.parts_registered));
    lua_setfield(vm, -2, "parts_registered");
    lua_pushnumber(vm, static_cast<double>(st.files_edited));
    lua_setfield(vm, -2, "files_edited");
    lua_pushnumber(vm, static_cast<double>(st.files_skipped));
    lua_setfield(vm, -2, "files_skipped");
    lua_pushnumber(vm, static_cast<double>(st.files_rejected));
    lua_setfield(vm, -2, "files_rejected");
    lua_pushnumber(vm, static_cast<double>(st.duplicate_rows));
    lua_setfield(vm, -2, "duplicate_rows");
    lua_pushnumber(vm, static_cast<double>(st.live_price_sites));
    lua_setfield(vm, -2, "live_price_sites");
    lua_pushnumber(vm, static_cast<double>(st.reader_calls));
    lua_setfield(vm, -2, "reader_calls");
    lua_pushnumber(vm, static_cast<double>(st.edited_mask));
    lua_setfield(vm, -2, "edited_mask");
    return 1;
}

int Script::durability_is_available(lua_State* vm)
{
    const auto api = durability_api(vm);
    const bool available = api.has_value() && api->is_available(api->ctx) != 0;
    lua_pushboolean(vm, available ? 1 : 0);
    return 1;
}

int Script::durability_add_crumple_rule(lua_State* vm)
{
    const auto api = durability_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    if (lua_type(vm, 1) != LUA_TTABLE)
        return push_api_fail(vm, "invalid_rule");

    lua_getfield(vm, 1, "id");
    if (lua_type(vm, -1) != LUA_TSTRING) {
        lua_pop(vm, 1);
        return push_api_fail(vm, "invalid_rule");
    }
    std::size_t id_len = 0u;
    const char* id_str = lua_tolstring(vm, -1, &id_len);
    if (!id_str || !valid_durability_rule_id(std::string_view(id_str, id_len))) {
        lua_pop(vm, 1);
        return push_api_fail(vm, "invalid_rule");
    }
    vise_crumple_rule_v1 rule{};
    rule.size = static_cast<uint32_t>(sizeof(rule));
    std::memcpy(rule.id, id_str, id_len);
    rule.id[id_len] = '\0';
    lua_pop(vm, 1);

    lua_getfield(vm, 1, "min_strength");
    if (lua_type(vm, -1) != LUA_TNUMBER) {
        lua_pop(vm, 1);
        return push_api_fail(vm, "invalid_rule");
    }
    const double min_s = lua_tonumber(vm, -1);
    lua_pop(vm, 1);

    double max_s = 0.0;
    lua_getfield(vm, 1, "max_strength");
    if (!lua_isnil(vm, -1)) {
        if (lua_type(vm, -1) != LUA_TNUMBER) {
            lua_pop(vm, 1);
            return push_api_fail(vm, "invalid_rule");
        }
        max_s = lua_tonumber(vm, -1);
    }
    lua_pop(vm, 1);

    lua_getfield(vm, 1, "dent_scale");
    if (lua_type(vm, -1) != LUA_TNUMBER) {
        lua_pop(vm, 1);
        return push_api_fail(vm, "invalid_rule");
    }
    const double dent_scale = lua_tonumber(vm, -1);
    lua_pop(vm, 1);

    if (!std::isfinite(min_s) || !std::isfinite(max_s) || !std::isfinite(dent_scale) ||
        min_s < 0.0 || max_s < 0.0 || (max_s > 0.0 && max_s <= min_s) || dent_scale < 0.0 ||
        dent_scale > 1.0) {
        return push_api_fail(vm, "invalid_rule");
    }

    rule.min_strength = static_cast<float>(min_s);
    rule.max_strength = static_cast<float>(max_s);
    rule.dent_scale = static_cast<float>(dent_scale);

    auto& self = script(vm);
    auto st = api->add_crumple_rule(api->ctx, self.durability_owner_id_, &rule);
    if (st == VISE_ERR_ALREADY_REGISTERED && self.replacing_script_ != nullptr) {
        const std::string_view key(rule.id, id_len);
        auto& prev_rules = self.replacing_script_->owned_crumple_rules_;
        auto it = std::find_if(prev_rules.begin(), prev_rules.end(),
                               [key](const OwnedCrumpleRuleSpec& r) { return r.id == key; });
        if (it != prev_rules.end()) {
            const OwnedCrumpleRuleSpec saved = *it;
            if (api->remove_crumple_rule(api->ctx, self.replacing_script_->durability_owner_id_,
                                         rule.id) == VISE_OK) {
                prev_rules.erase(it);
                st = api->add_crumple_rule(api->ctx, self.durability_owner_id_, &rule);
                if (st == VISE_OK) {
                    const bool already_saved = std::any_of(
                        self.suspended_crumple_rules_.begin(), self.suspended_crumple_rules_.end(),
                        [key](const OwnedCrumpleRuleSpec& r) { return r.id == key; });
                    if (!already_saved)
                        self.suspended_crumple_rules_.push_back(saved);
                } else {
                    vise_crumple_rule_v1 restore{};
                    restore.size = static_cast<uint32_t>(sizeof(restore));
                    restore.min_strength = saved.min_strength;
                    restore.max_strength = saved.max_strength;
                    restore.dent_scale = saved.dent_scale;
                    const std::size_t n =
                        std::min<std::size_t>(saved.id.size(), VISE_DURABILITY_RULE_ID_MAX - 1u);
                    if (n > 0u)
                        std::memcpy(restore.id, saved.id.data(), n);
                    restore.id[n] = '\0';
                    if (api->add_crumple_rule(api->ctx,
                                              self.replacing_script_->durability_owner_id_,
                                              &restore) == VISE_OK) {
                        prev_rules.push_back(saved);
                    }
                }
            }
        }
    }
    if (st == VISE_OK) {
        self.durability_touched_ = true;
        OwnedCrumpleRuleSpec tracked{std::string(rule.id, id_len), rule.min_strength,
                                     rule.max_strength, rule.dent_scale};
        auto it = std::find_if(
            self.owned_crumple_rules_.begin(), self.owned_crumple_rules_.end(),
            [&tracked](const OwnedCrumpleRuleSpec& r) { return r.id == tracked.id; });
        if (it != self.owned_crumple_rules_.end())
            *it = std::move(tracked);
        else
            self.owned_crumple_rules_.push_back(std::move(tracked));
        lua_pushboolean(vm, 1);
        return 1;
    }
    if (st == VISE_ERR_ALREADY_REGISTERED)
        return push_api_fail(vm, "id_in_use");
    if (st == VISE_ERR_INVALID_ARG)
        return push_api_fail(vm, "invalid_rule");
    if (st == VISE_ERR_OUT_OF_MEMORY)
        return push_api_fail(vm, "rule_limit_reached");
    if (st == VISE_ERR_UNAVAILABLE)
        return push_api_fail(vm, "unavailable");
    return push_api_fail(vm, vise_status_name(st));
}

int Script::durability_remove_crumple_rule(lua_State* vm)
{
    const auto api = durability_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    if (lua_type(vm, 1) != LUA_TSTRING)
        return push_api_fail(vm, "invalid_rule");
    std::size_t id_len = 0u;
    const char* id_str = lua_tolstring(vm, 1, &id_len);
    if (!id_str || !valid_durability_rule_id(std::string_view(id_str, id_len)))
        return push_api_fail(vm, "invalid_rule");
    char id_buf[VISE_DURABILITY_RULE_ID_MAX]{};
    std::memcpy(id_buf, id_str, id_len);
    id_buf[id_len] = '\0';

    auto& self = script(vm);
    const auto st = api->remove_crumple_rule(api->ctx, self.durability_owner_id_, id_buf);
    if (st == VISE_OK) {
        const std::string_view key(id_buf, id_len);
        self.owned_crumple_rules_.erase(
            std::remove_if(self.owned_crumple_rules_.begin(), self.owned_crumple_rules_.end(),
                           [key](const OwnedCrumpleRuleSpec& r) { return r.id == key; }),
            self.owned_crumple_rules_.end());
        lua_pushboolean(vm, 1);
        return 1;
    }
    if (st == VISE_ERR_NOT_FOUND)
        return push_api_fail(vm, "not_found");
    if (st == VISE_ERR_INVALID_ARG)
        return push_api_fail(vm, "invalid_rule");
    return push_api_fail(vm, vise_status_name(st));
}

int Script::durability_clear_crumple_rules(lua_State* vm)
{
    const auto api = durability_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    auto& self = script(vm);
    (void)api->clear_owner_rules(api->ctx, self.durability_owner_id_);
    self.owned_crumple_rules_.clear();
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::durability_set_vehicle_dent_scale(lua_State* vm)
{
    const auto api = durability_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");

    uint64_t guid_lo = 0u;
    uint64_t guid_hi = 0u;
    if (!read_durability_vehicle_handle(vm, 1, guid_lo, guid_hi))
        return push_api_fail(vm, "invalid_vehicle");

    if (lua_type(vm, 2) != LUA_TNUMBER)
        return push_api_fail(vm, "invalid_scale");
    const double scale = lua_tonumber(vm, 2);
    if (!std::isfinite(scale) || scale > 4.0)
        return push_api_fail(vm, "invalid_scale");

    auto& self = script(vm);
    const auto st = api->set_vehicle_dent_scale(api->ctx, self.durability_owner_id_, guid_lo,
                                                guid_hi, static_cast<float>(scale));
    if (st == VISE_OK) {
        self.durability_touched_ = true;
        const auto key = std::make_pair(guid_lo, guid_hi);
        auto it = std::find(self.durability_vehicle_overrides_.begin(),
                            self.durability_vehicle_overrides_.end(), key);
        if (scale <= 0.0) {
            if (it != self.durability_vehicle_overrides_.end())
                self.durability_vehicle_overrides_.erase(it);
        } else if (it == self.durability_vehicle_overrides_.end() &&
                   self.durability_vehicle_overrides_.size() <
                       vise::core::kGlassMaxVehicleOverrides) {
            self.durability_vehicle_overrides_.push_back(key);
        }
        lua_pushboolean(vm, 1);
        return 1;
    }
    if (st == VISE_ERR_NOT_FOUND)
        return push_api_fail(vm, "vehicle_unresolved");
    if (st == VISE_ERR_NOT_SUPPORTED)
        return push_api_fail(vm, "not_supported");
    if (st == VISE_ERR_UNAVAILABLE)
        return push_api_fail(vm, "unavailable");
    return push_api_fail(vm, vise_status_name(st));
}

int Script::durability_set_glass_crash_safe(lua_State* vm)
{
    const auto api = durability_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    if (lua_type(vm, 1) != LUA_TBOOLEAN)
        return push_api_fail(vm, "enabled must be a boolean");
    const bool enable = lua_toboolean(vm, 1) != 0;
    auto& self = script(vm);
    const auto st = api->set_glass_crash_safe(api->ctx, self.durability_owner_id_, enable ? 1 : 0);
    if (st == VISE_OK) {
        self.durability_touched_ = true;
        self.durability_glass_safe_ = enable;
        lua_pushboolean(vm, 1);
        return 1;
    }
    if (st == VISE_ERR_UNAVAILABLE)
        return push_api_fail(vm, "unavailable");
    return push_api_fail(vm, vise_status_name(st));
}

int Script::durability_set_windscreen_eject_safe(lua_State* vm)
{
    const auto api = durability_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    if (lua_type(vm, 1) != LUA_TBOOLEAN)
        return push_api_fail(vm, "enabled must be a boolean");
    const bool enable = lua_toboolean(vm, 1) != 0;
    auto& self = script(vm);
    const auto st =
        api->set_windscreen_eject_safe(api->ctx, self.durability_owner_id_, enable ? 1 : 0);
    if (st == VISE_OK) {
        self.durability_touched_ = true;
        self.durability_windscreen_safe_ = enable;
        lua_pushboolean(vm, 1);
        return 1;
    }
    if (st == VISE_ERR_UNAVAILABLE)
        return push_api_fail(vm, "unavailable");
    return push_api_fail(vm, vise_status_name(st));
}

int Script::durability_stats(lua_State* vm)
{
    vise_durability_stats_v1 st{};
    st.size = static_cast<uint32_t>(sizeof(st));
    const auto api = durability_api(vm);
    if (api) {
        if (api->stats(api->ctx, &st) != VISE_OK)
            st = {};
    }
    lua_createtable(vm, 0, 15);
    lua_pushnumber(vm, static_cast<double>(st.crashes));
    lua_setfield(vm, -2, "crashes");
    lua_pushnumber(vm, static_cast<double>(st.dents_applied));
    lua_setfield(vm, -2, "dents_applied");
    lua_pushnumber(vm, static_cast<double>(st.dents_suppressed));
    lua_setfield(vm, -2, "dents_suppressed");
    lua_pushnumber(vm, static_cast<double>(st.glass_hits));
    lua_setfield(vm, -2, "glass_hits");
    lua_pushnumber(vm, static_cast<double>(st.glass_kept));
    lua_setfield(vm, -2, "glass_kept");
    lua_pushnumber(vm, static_cast<double>(st.ejections));
    lua_setfield(vm, -2, "ejections");
    lua_pushnumber(vm, static_cast<double>(st.ejections_blocked));
    lua_setfield(vm, -2, "ejections_blocked");
    lua_pushnumber(vm, static_cast<double>(st.rules));
    lua_setfield(vm, -2, "rules");
    lua_pushnumber(vm, static_cast<double>(st.glass_safe_owners));
    lua_setfield(vm, -2, "glass_safe_owners");
    lua_pushnumber(vm, static_cast<double>(st.windscreen_safe_owners));
    lua_setfield(vm, -2, "windscreen_safe_owners");
    lua_pushnumber(vm, static_cast<double>(st.hooks_mask));
    lua_setfield(vm, -2, "hooks_mask");
    lua_pushnumber(vm, static_cast<double>(st.faults));
    lua_setfield(vm, -2, "faults");
    lua_pushnumber(vm, static_cast<double>(st.fast_forwards));
    lua_setfield(vm, -2, "fast_forwards");
    lua_pushnumber(vm, static_cast<double>(st.wanted_u));
    lua_setfield(vm, -2, "wanted_u");
    lua_pushnumber(vm, static_cast<double>(st.kept_u));
    lua_setfield(vm, -2, "kept_u");
    return 1;
}

namespace {

[[nodiscard]] const char* tuning_scalar_name(uint32_t scalar) noexcept
{
    switch (scalar) {
    case VISE_WEAPON_TUNING_SCALAR_U32:
        return "u32";
    case VISE_WEAPON_TUNING_SCALAR_I32:
        return "i32";
    default:
        return "f32";
    }
}

[[nodiscard]] bool read_timecycle_id(lua_State* vm, int index, std::string& out)
{
    if (lua_type(vm, index) != LUA_TSTRING)
        return false;
    std::size_t len = 0u;
    const char* text = lua_tolstring(vm, index, &len);
    if (!text || len == 0u || len >= VISE_TIMECYCLE_ID_MAX ||
        std::memchr(text, '\0', len) != nullptr)
        return false;
    out.assign(text, len);
    return true;
}

[[nodiscard]] bool read_optional_fade(lua_State* vm, int index, float& out, bool nil_is_preset)
{
    if (lua_isnoneornil(vm, index)) {
        out = nil_is_preset ? -1.0f : 0.0f;
        return true;
    }
    if (lua_type(vm, index) != LUA_TNUMBER)
        return false;
    const double value = lua_tonumber(vm, index);
    if (!std::isfinite(value) || value < 0.0 || value > vise::core::kTimeCycleMaxFadeSeconds)
        return false;
    out = static_cast<float>(value);
    return true;
}

// Keep the string alive across subsequent option lookups, including __index calls.
struct TimecycleKey {
    uint32_t hash = 0u;
    std::string name;

    const char* text() const noexcept { return name.empty() ? nullptr : name.c_str(); }
};

[[nodiscard]] bool read_timecycle_key(lua_State* vm, int index, TimecycleKey& key)
{
    if (lua_type(vm, index) != LUA_TSTRING)
        return read_shop_u32(vm, index, key.hash, false);
    std::size_t len = 0u;
    const char* text = lua_tolstring(vm, index, &len);
    if (!text || len == 0u || len > 128u || std::memchr(text, '\0', len) != nullptr)
        return false;
    key.name.assign(text, len);
    return true;
}

[[nodiscard]] bool read_timecycle_order(lua_State* vm, const char* field, int32_t& out)
{
    lua_getfield(vm, 1, field);
    const int type = lua_type(vm, -1);
    const double value = type == LUA_TNUMBER ? lua_tonumber(vm, -1) : 0.0;
    lua_pop(vm, 1);
    if (type == LUA_TNIL)
        return true;
    if (type != LUA_TNUMBER || !std::isfinite(value) || value < INT32_MIN ||
        value > INT32_MAX || std::floor(value) != value)
        return false;
    out = static_cast<int32_t>(value);
    return true;
}

void push_timecycle_modifier(lua_State* vm, const vise_timecycle_modifier_info_v1& info)
{
    lua_createtable(vm, 0, 8);
    lua_pushnumber(vm, static_cast<double>(info.name_hash));
    lua_setfield(vm, -2, "name_hash");
    lua_pushnumber(vm, static_cast<double>(info.index));
    lua_setfield(vm, -2, "index");
    lua_pushnumber(vm, static_cast<double>(info.var_count));
    lua_setfield(vm, -2, "var_count");
    lua_pushnumber(vm, static_cast<double>(info.flags));
    lua_setfield(vm, -2, "flags");
    lua_pushnumber(vm, static_cast<double>(info.priority));
    lua_setfield(vm, -2, "priority");
    lua_pushnumber(vm, static_cast<double>(info.curve_index));
    lua_setfield(vm, -2, "curve_index");
    lua_pushnumber(vm, static_cast<double>(info.strength_scale));
    lua_setfield(vm, -2, "strength_scale");
    lua_pushnumber(vm, static_cast<double>(info.child_count));
    lua_setfield(vm, -2, "child_count");
}

void push_timecycle_active(lua_State* vm, const vise_timecycle_active_entry_v1& entry)
{
    lua_createtable(vm, 0, 7);
    lua_pushnumber(vm, static_cast<double>(entry.name_hash));
    lua_setfield(vm, -2, "name_hash");
    lua_pushnumber(vm, static_cast<double>(entry.modifier_index));
    lua_setfield(vm, -2, "modifier_index");
    lua_pushnumber(vm, static_cast<double>(entry.strength));
    lua_setfield(vm, -2, "strength");
    lua_pushnumber(vm, static_cast<double>(entry.priority));
    lua_setfield(vm, -2, "priority");
    lua_pushnumber(vm, static_cast<double>(entry.flags));
    lua_setfield(vm, -2, "flags");
    lua_pushnumber(vm, static_cast<double>(entry.pass));
    lua_setfield(vm, -2, "pass");
    lua_pushboolean(vm, entry.is_vise_layer ? 1 : 0);
    lua_setfield(vm, -2, "is_vise_layer");
}

void push_timecycle_var(lua_State* vm, const vise_timecycle_var_info_v1& info)
{
    lua_createtable(vm, 0, 7);
    lua_pushnumber(vm, static_cast<double>(info.name_hash));
    lua_setfield(vm, -2, "name_hash");
    lua_pushnumber(vm, static_cast<double>(info.index));
    lua_setfield(vm, -2, "index");
    lua_pushnumber(vm, static_cast<double>(info.blend_type));
    lua_setfield(vm, -2, "blend_type");
    lua_pushnumber(vm, static_cast<double>(info.default_value));
    lua_setfield(vm, -2, "default_value");
    lua_pushnumber(vm, static_cast<double>(info.game_value));
    lua_setfield(vm, -2, "game_value");
    lua_pushnumber(vm, static_cast<double>(info.effective_value));
    lua_setfield(vm, -2, "effective_value");
    lua_pushboolean(vm, info.overridden ? 1 : 0);
    lua_setfield(vm, -2, "overridden");
}

void push_tuning_field(lua_State* vm, const vise_weapon_tuning_field_desc_v1& desc)
{
    lua_createtable(vm, 0, 9);
    lua_pushnumber(vm, static_cast<double>(desc.field_id));
    lua_setfield(vm, -2, "field_id");
    lua_pushstring(vm, tuning_scalar_name(desc.scalar_type));
    lua_setfield(vm, -2, "scalar");
    lua_pushnumber(vm, static_cast<double>(desc.scalar_type));
    lua_setfield(vm, -2, "scalar_type");
    lua_pushnumber(vm, static_cast<double>(desc.target_block));
    lua_setfield(vm, -2, "target_block");
    lua_pushnumber(vm, static_cast<double>(desc.byte_offset));
    lua_setfield(vm, -2, "byte_offset");
    lua_pushnumber(vm, static_cast<double>(desc.flags));
    lua_setfield(vm, -2, "flags");
    lua_pushnumber(vm, desc.min_value);
    lua_setfield(vm, -2, "min_value");
    lua_pushnumber(vm, desc.max_value);
    lua_setfield(vm, -2, "max_value");
    const std::size_t name_len = bounded_cstr_len(desc.name, sizeof(desc.name));
    lua_pushlstring(vm, desc.name, name_len);
    lua_setfield(vm, -2, "name");
}

void push_tuning_value(lua_State* vm, const vise_weapon_tuning_value_v1& value)
{
    lua_createtable(vm, 0, 3);
    lua_pushstring(vm, tuning_scalar_name(value.scalar_type));
    lua_setfield(vm, -2, "scalar");
    lua_pushnumber(vm, static_cast<double>(value.scalar_type));
    lua_setfield(vm, -2, "scalar_type");
    double shown = static_cast<double>(value.f32_value);
    if (value.scalar_type == VISE_WEAPON_TUNING_SCALAR_U32)
        shown = static_cast<double>(value.u32_value);
    else if (value.scalar_type == VISE_WEAPON_TUNING_SCALAR_I32)
        shown = static_cast<double>(value.i32_value);
    lua_pushnumber(vm, shown);
    lua_setfield(vm, -2, "value");
}

[[nodiscard]] bool resolve_tuning_field(const vise_weapon_tuning_api_v1& api, lua_State* vm,
                                        int index, vise_weapon_tuning_field_desc_v1& out)
{
    out = {};
    out.size = static_cast<uint32_t>(sizeof(out));
    if (lua_type(vm, index) == LUA_TSTRING) {
        std::size_t len = 0u;
        const char* text = lua_tolstring(vm, index, &len);
        if (!text || len == 0u || len >= VISE_WEAPON_TUNING_FIELD_NAME_MAX ||
            std::memchr(text, '\0', len) != nullptr)
            return false;
        return api.find_field(api.ctx, text, &out) == VISE_OK && out.field_id != 0u;
    }
    uint32_t field_id = 0u;
    if (!read_shop_u32(vm, index, field_id, false))
        return false;
    std::array<vise_weapon_tuning_field_desc_v1, VISE_WEAPON_FIELD_COUNT> rows{};
    for (auto& row : rows)
        row.size = static_cast<uint32_t>(sizeof(row));
    uint32_t count = 0u;
    if (api.list_fields(api.ctx, rows.data(), static_cast<uint32_t>(rows.size()), &count) !=
            VISE_OK || count > rows.size())
        return false;
    for (uint32_t i = 0u; i < count; ++i) {
        if (rows[i].field_id == field_id) {
            out = rows[i];
            return true;
        }
    }
    return false;
}

[[nodiscard]] bool fill_tuning_value(const vise_weapon_tuning_field_desc_v1& desc, double number,
                                     vise_weapon_tuning_value_v1& out)
{
    if (!std::isfinite(number))
        return false;
    out = {};
    out.size = static_cast<uint32_t>(sizeof(out));
    out.scalar_type = desc.scalar_type;
    switch (desc.scalar_type) {
    case VISE_WEAPON_TUNING_SCALAR_F32:
        if (std::abs(number) > std::numeric_limits<float>::max())
            return false;
        out.f32_value = static_cast<float>(number);
        return true;
    case VISE_WEAPON_TUNING_SCALAR_I32:
        if (number < INT32_MIN || number > INT32_MAX || std::floor(number) != number)
            return false;
        out.i32_value = static_cast<int32_t>(number);
        return true;
    case VISE_WEAPON_TUNING_SCALAR_U32:
        if (number < 0.0 || number > UINT32_MAX || std::floor(number) != number)
            return false;
        out.u32_value = static_cast<uint32_t>(number);
        return true;
    default:
        return false;
    }
}

// The bridges report a count first. The second call can return fewer rows if
// the snapshot changed, and every ABI struct must carry its size on input.
template <typename Row, typename List, typename Push>
int push_core_list(lua_State* vm, void* ctx, List list, uint32_t limit, Push push)
{
    uint32_t count = 0u;
    if (list(ctx, nullptr, 0u, &count) != VISE_OK || count == 0u || count > limit) {
        lua_newtable(vm);
        return 1;
    }
    std::vector<Row> rows(count);
    if constexpr (requires(Row& row) { row.size; }) {
        for (auto& row : rows)
            row.size = static_cast<uint32_t>(sizeof(row));
    }
    uint32_t written = 0u;
    if (list(ctx, rows.data(), count, &written) != VISE_OK || written > count)
        written = 0u;
    lua_createtable(vm, static_cast<int>(written), 0);
    for (uint32_t i = 0u; i < written; ++i) {
        push(vm, rows[i]);
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

[[nodiscard]] bool read_timecycle_float(lua_State* vm, const char* field, float& out,
                                         double min_value, double max_value, bool optional = false)
{
    lua_getfield(vm, 1, field);
    const int type = lua_type(vm, -1);
    const double value = type == LUA_TNUMBER ? lua_tonumber(vm, -1) : 0.0;
    lua_pop(vm, 1);
    if (optional && type == LUA_TNIL)
        return true;
    if (type != LUA_TNUMBER || !std::isfinite(value) || value < min_value || value > max_value)
        return false;
    out = static_cast<float>(value);
    return true;
}

[[nodiscard]] const char* read_timecycle_layer(lua_State* vm, const char* field,
                                               char (&id)[VISE_TIMECYCLE_ID_MAX],
                                               TimecycleKey& key, float& fade)
{
    if (lua_type(vm, 1) != LUA_TTABLE)
        return "invalid_arg";
    lua_getfield(vm, 1, "id");
    std::string layer;
    const bool id_ok = read_timecycle_id(vm, -1, layer);
    lua_pop(vm, 1);
    if (!id_ok)
        return "invalid_id";
    std::memcpy(id, layer.c_str(), layer.size() + 1u);

    push_shop_field(vm, 1, field, "name");
    const bool key_ok = read_timecycle_key(vm, -1, key);
    lua_pop(vm, 1);
    if (!key_ok)
        return std::strcmp(field, "var") == 0 ? "invalid_var" : "invalid_modifier";

    lua_getfield(vm, 1, "fade_seconds");
    const bool fade_ok = read_optional_fade(vm, -1, fade, false);
    lua_pop(vm, 1);
    return fade_ok ? nullptr : "invalid_fade";
}

int push_override_result(lua_State* vm, vise_status_t status, bool& touched)
{
    if (status != VISE_OK)
        return push_api_fail(vm, vise_status_name(status));
    touched = true;
    lua_pushboolean(vm, 1);
    return 1;
}

} // namespace

std::optional<vise_timecycle_api_v1> Script::timecycle_api(lua_State* vm)
{
    auto* rt = script(vm).owner_runtime();
    return rt ? rt->resolve_timecycle_api() : std::nullopt;
}

std::optional<vise_weapon_tuning_api_v1> Script::weapon_tuning_api(lua_State* vm)
{
    auto* rt = script(vm).owner_runtime();
    return rt ? rt->resolve_weapon_tuning_api() : std::nullopt;
}

int Script::timecycle_is_available(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    lua_pushboolean(vm, api && api->is_available(api->ctx) != 0);
    return 1;
}

int Script::timecycle_status(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    char buf[64]{};
    if (!api || api->status(api->ctx, buf, static_cast<uint32_t>(sizeof(buf))) != VISE_OK ||
        buf[0] == '\0')
        lua_pushstring(vm, "unbound");
    else
        lua_pushlstring(vm, buf, bounded_cstr_len(buf, sizeof(buf)));
    return 1;
}

int Script::timecycle_get_script_state(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    vise_timecycle_script_state_v1 state{};
    state.size = static_cast<uint32_t>(sizeof(state));
    if (!api || api->get_script_state(api->ctx, &state) != VISE_OK) {
        lua_pushnil(vm);
        return 1;
    }
    lua_createtable(vm, 0, 10);
    lua_pushnumber(vm, state.script_modifier_index);
    lua_setfield(vm, -2, "script_modifier_index");
    lua_pushnumber(vm, state.script_modifier_hash);
    lua_setfield(vm, -2, "script_modifier_hash");
    lua_pushnumber(vm, state.script_modifier_strength);
    lua_setfield(vm, -2, "script_modifier_strength");
    lua_pushnumber(vm, state.transition_modifier_index);
    lua_setfield(vm, -2, "transition_modifier_index");
    lua_pushnumber(vm, state.transition_modifier_hash);
    lua_setfield(vm, -2, "transition_modifier_hash");
    lua_pushnumber(vm, state.transition_strength);
    lua_setfield(vm, -2, "transition_strength");
    lua_pushnumber(vm, state.transition_rate);
    lua_setfield(vm, -2, "transition_rate");
    lua_pushboolean(vm, state.transitioning_out != 0);
    lua_setfield(vm, -2, "transitioning_out");
    lua_pushnumber(vm, state.interior_blend);
    lua_setfield(vm, -2, "interior_blend");
    lua_pushnumber(vm, state.global_modifier_scale);
    lua_setfield(vm, -2, "global_modifier_scale");
    return 1;
}

int Script::timecycle_find_modifier(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    TimecycleKey key;
    vise_timecycle_modifier_info_v1 info{};
    info.size = static_cast<uint32_t>(sizeof(info));
    if (api && read_timecycle_key(vm, 1, key) &&
        api->find_modifier(api->ctx, key.hash, key.text(), &info) == VISE_OK)
        push_timecycle_modifier(vm, info);
    else
        lua_pushnil(vm);
    return 1;
}

int Script::timecycle_list_modifiers(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api) {
        lua_newtable(vm);
        return 1;
    }
    return push_core_list<vise_timecycle_modifier_info_v1>(
        vm, api->ctx, api->list_modifiers, vise::core::kTimeCycleMaxModifiersBound,
        push_timecycle_modifier);
}

int Script::timecycle_list_active_modifiers(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api) {
        lua_newtable(vm);
        return 1;
    }
    return push_core_list<vise_timecycle_active_entry_v1>(
        vm, api->ctx, api->list_active_modifiers, vise::core::kTimeCycleMaxActiveSnapshot,
        push_timecycle_active);
}

int Script::timecycle_get_var(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    TimecycleKey key;
    vise_timecycle_var_info_v1 info{};
    info.size = static_cast<uint32_t>(sizeof(info));
    if (api && read_timecycle_key(vm, 1, key) &&
        api->get_var(api->ctx, key.hash, key.text(), &info) == VISE_OK)
        push_timecycle_var(vm, info);
    else
        lua_pushnil(vm);
    return 1;
}

int Script::timecycle_set_var(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    vise_timecycle_var_override_v1 req{};
    req.size = static_cast<uint32_t>(sizeof(req));
    TimecycleKey key;
    if (const char* error = read_timecycle_layer(vm, "var", req.id, key, req.fade_seconds))
        return push_api_fail(vm, error);
    req.var_hash = key.hash;
    req.var_name = key.text();
    if (!read_timecycle_float(vm, "value", req.value, std::numeric_limits<float>::lowest(),
                              std::numeric_limits<float>::max()))
        return push_api_fail(vm, "invalid_value");
    req.alpha = 1.0f;
    if (!read_timecycle_float(vm, "alpha", req.alpha, 0.0, 1.0, true))
        return push_api_fail(vm, "invalid_alpha");
    push_shop_field(vm, 1, "blend", "blend_mode");
    const int type = lua_type(vm, -1);
    const double blend = type == LUA_TNUMBER ? lua_tonumber(vm, -1) : 0.0;
    lua_pop(vm, 1);
    if ((type != LUA_TNIL && type != LUA_TNUMBER) || !std::isfinite(blend) ||
        blend < 0.0 || blend > static_cast<double>(VISE_TC_BLEND_MAX) || std::floor(blend) != blend)
        return push_api_fail(vm, "invalid_blend");
    req.blend_mode = static_cast<uint32_t>(blend);
    if (!read_timecycle_order(vm, "priority", req.priority))
        return push_api_fail(vm, "invalid_priority");
    auto& self = script(vm);
    const auto st = api->set_var_override(api->ctx, self.timecycle_owner_id_, &req);
    return push_override_result(vm, st, self.timecycle_touched_);
}

int Script::timecycle_reset_var(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    std::string id;
    if (!read_timecycle_id(vm, 1, id))
        return push_api_fail(vm, "invalid_id");
    TimecycleKey key;
    if (!lua_isnoneornil(vm, 2) && !read_timecycle_key(vm, 2, key))
        return push_api_fail(vm, "invalid_var");
    float fade = 0.0f;
    if (!read_optional_fade(vm, 3, fade, false))
        return push_api_fail(vm, "invalid_fade");
    auto& self = script(vm);
    const auto st = api->remove_var_override(api->ctx, self.timecycle_owner_id_, id.c_str(),
                                              key.hash, key.text(), fade);
    return push_override_result(vm, st, self.timecycle_touched_);
}

int Script::timecycle_push_modifier(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    vise_timecycle_modifier_push_v1 req{};
    req.size = static_cast<uint32_t>(sizeof(req));
    TimecycleKey key;
    if (const char* error = read_timecycle_layer(vm, "modifier", req.id, key, req.fade_seconds))
        return push_api_fail(vm, error);
    req.modifier_hash = key.hash;
    req.modifier_name = key.text();
    if (!read_timecycle_float(vm, "strength", req.strength, 0.0,
                              vise::core::kTimeCycleMaxModifierStrength))
        return push_api_fail(vm, "invalid_strength");
    req.priority = -1;
    if (!read_timecycle_order(vm, "priority", req.priority) || req.priority < -1)
        return push_api_fail(vm, "invalid_priority");
    if (!read_timecycle_order(vm, "layer_order", req.layer_order))
        return push_api_fail(vm, "invalid_layer_order");
    auto& self = script(vm);
    const auto st = api->push_modifier(api->ctx, self.timecycle_owner_id_, &req);
    return push_override_result(vm, st, self.timecycle_touched_);
}

int Script::timecycle_remove_modifier(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    std::string id;
    if (!read_timecycle_id(vm, 1, id))
        return push_api_fail(vm, "invalid_id");
    float fade = 0.0f;
    if (!read_optional_fade(vm, 2, fade, false))
        return push_api_fail(vm, "invalid_fade");
    auto& self = script(vm);
    const auto st = api->remove_modifier(api->ctx, self.timecycle_owner_id_, id.c_str(), fade);
    return push_override_result(vm, st, self.timecycle_touched_);
}

int Script::timecycle_apply_preset(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    if (lua_type(vm, 1) != LUA_TSTRING)
        return push_api_fail(vm, "invalid_json");
    std::size_t len = 0u;
    const char* json = lua_tolstring(vm, 1, &len);
    if (!json || len == 0u || len > vise::core::kTimeCycleMaxJsonBytes ||
        std::memchr(json, '\0', len) != nullptr)
        return push_api_fail(vm, "invalid_json");
    float fade = -1.0f;
    if (!read_optional_fade(vm, 2, fade, true))
        return push_api_fail(vm, "invalid_fade");
    char error[256]{};
    auto& self = script(vm);
    // Core applies a preset in steps. Even a failed call can leave owned layers.
    self.timecycle_touched_ = true;
    const auto st = api->apply_preset_json(api->ctx, self.timecycle_owner_id_, json,
                                           static_cast<uint32_t>(len), fade, error,
                                           static_cast<uint32_t>(sizeof(error)));
    if (st != VISE_OK && error[0] != '\0') {
        lua_pushboolean(vm, 0);
        lua_pushlstring(vm, error, bounded_cstr_len(error, sizeof(error)));
        return 2;
    }
    return push_override_result(vm, st, self.timecycle_touched_);
}

int Script::timecycle_clear(lua_State* vm)
{
    const auto api = timecycle_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    auto& self = script(vm);
    (void)api->clear_owner(api->ctx, self.timecycle_owner_id_);
    self.timecycle_touched_ = false;
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::timecycle_stats(lua_State* vm)
{
    vise_timecycle_stats_v1 st{};
    st.size = static_cast<uint32_t>(sizeof(st));
    const auto api = timecycle_api(vm);
    if (api && api->stats(api->ctx, &st) != VISE_OK)
        st = {};
    lua_createtable(vm, 0, 11);
    lua_pushnumber(vm, static_cast<double>(st.loaded_modifiers));
    lua_setfield(vm, -2, "loaded_modifiers");
    lua_pushnumber(vm, static_cast<double>(st.loaded_vars));
    lua_setfield(vm, -2, "loaded_vars");
    lua_pushnumber(vm, static_cast<double>(st.active_game_modifiers));
    lua_setfield(vm, -2, "active_game_modifiers");
    lua_pushnumber(vm, static_cast<double>(st.active_vise_modifiers));
    lua_setfield(vm, -2, "active_vise_modifiers");
    lua_pushnumber(vm, static_cast<double>(st.active_var_overrides));
    lua_setfield(vm, -2, "active_var_overrides");
    lua_pushnumber(vm, static_cast<double>(st.declarative_presets));
    lua_setfield(vm, -2, "declarative_presets");
    lua_pushnumber(vm, static_cast<double>(st.hook_installed));
    lua_setfield(vm, -2, "hook_installed");
    lua_pushnumber(vm, static_cast<double>(st.frames_processed));
    lua_setfield(vm, -2, "frames_processed");
    lua_pushnumber(vm, static_cast<double>(st.modifiers_pushed));
    lua_setfield(vm, -2, "modifiers_pushed");
    lua_pushnumber(vm, static_cast<double>(st.var_writes));
    lua_setfield(vm, -2, "var_writes");
    lua_pushnumber(vm, static_cast<double>(st.faults));
    lua_setfield(vm, -2, "faults");
    return 1;
}

int Script::weapon_tuning_is_available(lua_State* vm)
{
    const auto api = weapon_tuning_api(vm);
    lua_pushboolean(vm, api && api->is_available(api->ctx) != 0);
    return 1;
}

int Script::weapon_tuning_list_fields(lua_State* vm)
{
    const auto api = weapon_tuning_api(vm);
    if (!api) {
        lua_newtable(vm);
        return 1;
    }
    return push_core_list<vise_weapon_tuning_field_desc_v1>(
        vm, api->ctx, api->list_fields, VISE_WEAPON_FIELD_COUNT, push_tuning_field);
}

int Script::weapon_tuning_find_field(lua_State* vm)
{
    const auto api = weapon_tuning_api(vm);
    vise_weapon_tuning_field_desc_v1 desc{};
    if (api && lua_type(vm, 1) == LUA_TSTRING && resolve_tuning_field(*api, vm, 1, desc))
        push_tuning_field(vm, desc);
    else
        lua_pushnil(vm);
    return 1;
}

int Script::weapon_tuning_list_weapons(lua_State* vm)
{
    const auto api = weapon_tuning_api(vm);
    if (!api) {
        lua_newtable(vm);
        return 1;
    }
    return push_core_list<uint32_t>(
        vm, api->ctx, api->list_weapons, vise::core::kWeaponTuningMaxCatalogRows,
        [](lua_State* state, uint32_t hash) { lua_pushnumber(state, hash); });
}

namespace {

int push_tuning_read(lua_State* vm, const std::optional<vise_weapon_tuning_api_v1>& api,
                     bool original)
{
    uint32_t weapon = 0u;
    vise_weapon_tuning_field_desc_v1 desc{};
    if (!api || !read_shop_u32(vm, 1, weapon, false) || !resolve_tuning_field(*api, vm, 2, desc)) {
        lua_pushnil(vm);
        return 1;
    }
    vise_weapon_tuning_value_v1 value{};
    value.size = static_cast<uint32_t>(sizeof(value));
    const auto get = original ? api->get_original_field : api->get_field;
    if (get(api->ctx, weapon, desc.field_id, &value) == VISE_OK)
        push_tuning_value(vm, value);
    else
        lua_pushnil(vm);
    return 1;
}

} // namespace

int Script::weapon_tuning_get_field(lua_State* vm)
{
    return push_tuning_read(vm, weapon_tuning_api(vm), false);
}

int Script::weapon_tuning_get_original_field(lua_State* vm)
{
    return push_tuning_read(vm, weapon_tuning_api(vm), true);
}

int Script::weapon_tuning_set_field(lua_State* vm)
{
    const auto api = weapon_tuning_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    uint32_t weapon = 0u;
    if (!read_shop_u32(vm, 1, weapon, false))
        return push_api_fail(vm, "invalid_weapon");
    vise_weapon_tuning_field_desc_v1 desc{};
    if (!resolve_tuning_field(*api, vm, 2, desc))
        return push_api_fail(vm, "invalid_field");
    if (lua_type(vm, 3) != LUA_TNUMBER)
        return push_api_fail(vm, "invalid_value");
    vise_weapon_tuning_value_v1 value{};
    if (!fill_tuning_value(desc, lua_tonumber(vm, 3), value))
        return push_api_fail(vm, "invalid_value");
    uint32_t flags = VISE_WEAPON_TUNING_SET_STRICT;
    if (!lua_isnoneornil(vm, 4)) {
        if (lua_type(vm, 4) != LUA_TBOOLEAN)
            return push_api_fail(vm, "invalid_flags");
        if (lua_toboolean(vm, 4) != 0)
            flags = VISE_WEAPON_TUNING_SET_CLAMP;
    }
    auto& self = script(vm);
    const auto st =
        api->set_field(api->ctx, self.weapon_tuning_owner_id_, weapon, desc.field_id, &value, flags);
    return push_override_result(vm, st, self.weapon_tuning_touched_);
}

int Script::weapon_tuning_reset_field(lua_State* vm)
{
    const auto api = weapon_tuning_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    uint32_t weapon = 0u;
    if (!read_shop_u32(vm, 1, weapon, false))
        return push_api_fail(vm, "invalid_weapon");
    vise_weapon_tuning_field_desc_v1 desc{};
    if (!resolve_tuning_field(*api, vm, 2, desc))
        return push_api_fail(vm, "invalid_field");
    auto& self = script(vm);
    const auto st = api->reset_field(api->ctx, self.weapon_tuning_owner_id_, weapon, desc.field_id);
    return push_override_result(vm, st, self.weapon_tuning_touched_);
}

int Script::weapon_tuning_clear(lua_State* vm)
{
    const auto api = weapon_tuning_api(vm);
    if (!api)
        return push_api_fail(vm, "unavailable");
    auto& self = script(vm);
    (void)api->clear_owner(api->ctx, self.weapon_tuning_owner_id_);
    self.weapon_tuning_touched_ = false;
    lua_pushboolean(vm, 1);
    return 1;
}

int Script::weapon_tuning_stats(lua_State* vm)
{
    vise_weapon_tuning_stats_v1 st{};
    st.size = static_cast<uint32_t>(sizeof(st));
    const auto api = weapon_tuning_api(vm);
    if (api && api->stats(api->ctx, &st) != VISE_OK)
        st = {};
    lua_createtable(vm, 0, 9);
    lua_pushboolean(vm, st.available ? 1 : 0);
    lua_setfield(vm, -2, "available");
    lua_pushnumber(vm, static_cast<double>(st.weapons_discovered));
    lua_setfield(vm, -2, "weapons_discovered");
    lua_pushnumber(vm, static_cast<double>(st.active_overrides));
    lua_setfield(vm, -2, "active_overrides");
    lua_pushnumber(vm, static_cast<double>(st.tracked_slots));
    lua_setfield(vm, -2, "tracked_slots");
    lua_pushnumber(vm, static_cast<double>(st.active_owners));
    lua_setfield(vm, -2, "active_owners");
    lua_pushnumber(vm, static_cast<double>(st.reads));
    lua_setfield(vm, -2, "reads");
    lua_pushnumber(vm, static_cast<double>(st.writes));
    lua_setfield(vm, -2, "writes");
    lua_pushnumber(vm, static_cast<double>(st.restores));
    lua_setfield(vm, -2, "restores");
    lua_pushnumber(vm, static_cast<double>(st.faults));
    lua_setfield(vm, -2, "faults");
    return 1;
}

namespace {

void push_lstring_field(lua_State* vm, const char* key, std::string_view value)
{
    lua_pushlstring(vm, value.data(), value.size());
    lua_setfield(vm, -2, key);
}

void push_vehicle_addon(lua_State* vm, const vise::luau::VehicleAddon& addon)
{
    lua_createtable(vm, 0, 7);
    push_lstring_field(vm, "id", addon.id);
    push_lstring_field(vm, "name", addon.name);
    push_lstring_field(vm, "model", addon.model);
    push_lstring_field(vm, "hash", addon.hash);
    push_lstring_field(vm, "maker", addon.maker);
    push_lstring_field(vm, "category", addon.category);
    push_lstring_field(vm, "path", addon.path);
}

} // namespace

// Catalog root follows the watched scripts directory: vise-vfs.ini [vfs] stream_dir,
// otherwise <game>/mods/stream, falling back in a live Windows game session to
// %LOCALAPPDATA%/VehicleForge/addons.tsv (Vehicle Forge's default session index).
std::vector<vise::luau::VehicleAddon> Script::vehicle_addons_for(lua_State* vm)
{
    std::vector<vise::luau::VehicleAddon> addons;
    try {
        const auto& self = script(vm);
        if (self.runtime_ == nullptr || !self.runtime_->directory.has_value())
            return addons;
        const std::filesystem::path primary = vise::luau::vehicle_addon_root_for_scripts_dir(
            self.runtime_->directory->directory());
        std::filesystem::path fallback;
#ifdef _WIN32
        const vise_host_api_v1* raw_host = self.runtime_->host.get();
        if (raw_host != nullptr &&
            raw_host->size >= offsetof(vise_host_api_v1, target_image) + sizeof(raw_host->target_image) &&
            raw_host->target_image != nullptr) {
            vise_target_image_info_v1 img{};
            img.size = sizeof(img);
            if (raw_host->target_image(raw_host->ctx, &img) == VISE_OK) {
                wchar_t local_app[32768]{};
                const DWORD len = GetEnvironmentVariableW(L"LOCALAPPDATA", local_app, 32768u);
                if (len > 0u && len < 32768u)
                    fallback = std::filesystem::path(local_app);
            }
        }
#endif
        addons = vise::luau::list_vehicle_addons_with_fallback(primary, fallback);
    } catch (...) {
        addons.clear();
    }
    return addons;
}

int Script::vehicle_addons_list(lua_State* vm)
{
    const auto addons = vehicle_addons_for(vm);
    lua_createtable(vm, static_cast<int>(addons.size()), 0);
    for (std::size_t i = 0u; i < addons.size(); ++i) {
        push_vehicle_addon(vm, addons[i]);
        lua_rawseti(vm, -2, static_cast<int>(i + 1u));
    }
    return 1;
}

int Script::vehicle_addons_has(lua_State* vm)
{
    vise::luau::AddonQuery query;
    const int arg_type = lua_type(vm, 1);
    if (arg_type == LUA_TNUMBER) {
        std::uint64_t hash = 0u;
        if (!vise::luau::addon_hash_from_number(lua_tonumber(vm, 1), hash)) {
            lua_pushboolean(vm, 0);
            return 1;
        }
        query.kind = vise::luau::AddonQueryKind::hash;
        query.hash = hash;
    } else if (arg_type == LUA_TSTRING) {
        std::size_t length = 0u;
        const char* text = lua_tolstring(vm, 1, &length);
        query = vise::luau::parse_addon_query(
            std::string_view(text != nullptr ? text : "", length));
        if (query.kind == vise::luau::AddonQueryKind::invalid) {
            lua_pushboolean(vm, 0);
            return 1;
        }
    } else {
        luaL_argerror(vm, 1, "string or number expected");
    }

    lua_pushboolean(vm, vise::luau::any_addon_matches(vehicle_addons_for(vm), query) ? 1 : 0);
    return 1;
}

enum class WeaponKeyKind : std::uint8_t { ok, absent, bad_type };

[[nodiscard]] WeaponKeyKind read_weapon_key(lua_State* vm, int index, std::uint32_t& out)
{
    const int type = lua_type(vm, index);
    if (type == LUA_TSTRING) {
        std::size_t length = 0u;
        const char* text = lua_tolstring(vm, index, &length);
        if (text == nullptr)
            return WeaponKeyKind::absent;
        out = compute_joaat(std::string_view(text, length));
        return WeaponKeyKind::ok;
    }
    if (type == LUA_TNUMBER) {
        const double value = lua_tonumber(vm, index);
        if (!std::isfinite(value) || value < 0.0 || value > 4294967295.0 || std::floor(value) != value)
            return WeaponKeyKind::absent;
        out = static_cast<std::uint32_t>(value);
        return WeaponKeyKind::ok;
    }
    return WeaponKeyKind::bad_type;
}

void weapon_push_u32(lua_State* vm, const char* key, std::uint32_t value)
{
    lua_pushnumber(vm, static_cast<double>(value));
    lua_setfield(vm, -2, key);
}

void push_weapon_record(lua_State* vm, const vise::luau::weapon::WeaponCatalogEntry& entry)
{
    lua_createtable(vm, 0, 5);
    weapon_push_u32(vm, "hash", entry.hash);
    weapon_push_u32(vm, "group_hash", entry.group_hash);
    if (entry.group_name != nullptr) {
        lua_pushstring(vm, entry.group_name);
        lua_setfield(vm, -2, "group");
    }
    weapon_push_u32(vm, "default_ammo", entry.default_ammo_hash);
    lua_createtable(vm, static_cast<int>(entry.ammo_slots.size()), 0);
    for (std::size_t i = 0u; i < entry.ammo_slots.size(); ++i) {
        lua_createtable(vm, 0, 2);
        weapon_push_u32(vm, "slot_hash", entry.ammo_slots[i].slot_hash);
        weapon_push_u32(vm, "ammo_hash", entry.ammo_slots[i].ammo_hash);
        lua_rawseti(vm, -2, static_cast<int>(i + 1));
    }
    lua_setfield(vm, -2, "ammo_slots");
}

vise::luau::weapon::WeaponCatalogSnapshot Script::weapon_snapshot(lua_State* vm)
{
    std::uintptr_t base = 0u;
    vise_target_image_info_v1 info{};
    info.size = static_cast<std::uint32_t>(sizeof(info));
    const auto& self = script(vm);
    if (self.host_.target_image(&info) == VISE_OK && info.base_address != 0u &&
        info.base_address <= static_cast<std::uint64_t>(std::numeric_limits<std::uintptr_t>::max())) {
        base = static_cast<std::uintptr_t>(info.base_address);
    }
    return vise::luau::weapon::current_weapon_catalog(base);
}

int Script::weapon_is_available(lua_State* vm)
{
    lua_pushboolean(vm, weapon_snapshot(vm).available ? 1 : 0);
    return 1;
}

int Script::weapon_catalog(lua_State* vm)
{
    const auto snap = weapon_snapshot(vm);
    lua_createtable(vm, 0, 4);
    lua_pushboolean(vm, snap.available ? 1 : 0);
    lua_setfield(vm, -2, "available");
    lua_pushnumber(vm, static_cast<double>(snap.available ? snap.count : 0u));
    lua_setfield(vm, -2, "count");
    lua_pushnumber(vm, static_cast<double>(snap.available ? snap.capacity : 0u));
    lua_setfield(vm, -2, "capacity");
    lua_createtable(vm, snap.available ? static_cast<int>(snap.weapons.size()) : 0, 0);
    if (snap.available) {
        for (std::size_t i = 0u; i < snap.weapons.size(); ++i) {
            push_weapon_record(vm, snap.weapons[i]);
            lua_rawseti(vm, -2, static_cast<int>(i + 1u));
        }
    }
    lua_setfield(vm, -2, "weapons");
    return 1;
}

int Script::weapon_find(lua_State* vm)
{
    std::uint32_t key = 0u;
    const WeaponKeyKind kind = read_weapon_key(vm, 1, key);
    if (kind == WeaponKeyKind::bad_type)
        luaL_typeerror(vm, 1, "number or string");
    if (kind != WeaponKeyKind::ok) {
        lua_pushnil(vm);
        return 1;
    }
    const auto snap = weapon_snapshot(vm);
    const auto* entry = vise::luau::weapon::find_weapon(snap, key);
    if (entry == nullptr) {
        lua_pushnil(vm);
        return 1;
    }
    push_weapon_record(vm, *entry);
    return 1;
}

int Script::weapon_ammo_catalog(lua_State* vm)
{
    const auto snap = weapon_snapshot(vm);
    lua_createtable(vm, 0, 4);
    lua_pushboolean(vm, snap.available ? 1 : 0);
    lua_setfield(vm, -2, "available");
    lua_pushnumber(vm, static_cast<double>(snap.available ? snap.ammo_count : 0u));
    lua_setfield(vm, -2, "count");
    lua_pushnumber(vm, static_cast<double>(snap.available ? snap.ammo_capacity : 0u));
    lua_setfield(vm, -2, "capacity");
    lua_createtable(vm, snap.available ? static_cast<int>(snap.ammo.size()) : 0, 0);
    if (snap.available) {
        for (std::size_t i = 0u; i < snap.ammo.size(); ++i) {
            const auto& row = snap.ammo[i];
            lua_createtable(vm, 0, 2);
            weapon_push_u32(vm, "hash", row.hash);
            if (row.has_inner_kind) {
                lua_pushnumber(vm, static_cast<double>(row.inner_kind));
                lua_setfield(vm, -2, "kind");
            }
            lua_rawseti(vm, -2, static_cast<int>(i + 1u));
        }
    }
    lua_setfield(vm, -2, "ammo");
    return 1;
}

int Script::weapon_default_ammo(lua_State* vm)
{
    std::uint32_t key = 0u;
    const WeaponKeyKind kind = read_weapon_key(vm, 1, key);
    if (kind == WeaponKeyKind::bad_type)
        luaL_typeerror(vm, 1, "number or string");
    if (kind != WeaponKeyKind::ok) {
        lua_pushnil(vm);
        return 1;
    }
    const auto snap = weapon_snapshot(vm);
    const auto* entry = vise::luau::weapon::find_weapon(snap, key);
    if (entry == nullptr || entry->default_ammo_hash == 0u) {
        lua_pushnil(vm);
        return 1;
    }
    lua_pushnumber(vm, static_cast<double>(entry->default_ammo_hash));
    return 1;
}

int Script::call_spawn_filter_trampoline(lua_State* vm)
{
    auto* ctx = static_cast<SpawnFilterCallCtx*>(lua_touserdata(vm, 1));
    if (!ctx || !ctx->request || ctx->fn_ref == LUA_NOREF)
        return 0;
    const auto& req = *ctx->request;
    lua_getref(vm, ctx->fn_ref);
    lua_createtable(vm, 0, 8);
    lua_pushstring(vm, req.kind == VISE_SPAWN_KIND_PED
                           ? "ped"
                           : (req.kind == VISE_SPAWN_KIND_VEHICLE ? "vehicle" : "unknown"));
    lua_setfield(vm, -2, "kind");
    lua_pushstring(vm, req.source == VISE_SPAWN_SOURCE_VISE_NATIVE
                           ? "vise_native"
                           : (req.source == VISE_SPAWN_SOURCE_GAME_HOOK ? "game_hook" : "unknown"));
    lua_setfield(vm, -2, "source");
    std::array<char, 18> model_hex{};
    format_hex_u64(req.model_hash, model_hex);
    lua_pushlstring(vm, model_hex.data(), model_hex.size());
    lua_setfield(vm, -2, "model");
    std::array<char, 18> orig_hex{};
    format_hex_u64(req.original_model_hash, orig_hex);
    lua_pushlstring(vm, orig_hex.data(), orig_hex.size());
    lua_setfield(vm, -2, "original_model");
    lua_pushnumber(vm, static_cast<double>(req.x));
    lua_setfield(vm, -2, "x");
    lua_pushnumber(vm, static_cast<double>(req.y));
    lua_setfield(vm, -2, "y");
    lua_pushnumber(vm, static_cast<double>(req.z));
    lua_setfield(vm, -2, "z");
    lua_pushnumber(vm, static_cast<double>(req.heading));
    lua_setfield(vm, -2, "heading");

    lua_call(vm, 1, 1);

    const int ret_type = lua_type(vm, -1);
    if (ret_type == LUA_TNIL || ret_type == LUA_TBOOLEAN) {
        ctx->action = VISE_SPAWN_ACTION_ALLOW;
    } else if (ret_type == LUA_TSTRING) {
        std::size_t len = 0u;
        const char* s = lua_tolstring(vm, -1, &len);
        const std::string_view sv(s ? s : "", len);
        if (sv == "block") {
            ctx->action = VISE_SPAWN_ACTION_BLOCK;
        } else if (sv == "allow" || sv.empty()) {
            ctx->action = VISE_SPAWN_ACTION_ALLOW;
        } else {
            uint64_t replacement = 0u;
            if (parse_u64_string(sv, replacement) && replacement != 0u) {
                ctx->request->model_hash = replacement;
                ctx->action = VISE_SPAWN_ACTION_REPLACE;
            }
        }
    } else if (ret_type == LUA_TNUMBER) {
        uint64_t replacement = 0u;
        if (read_spawn_model_hash(vm, -1, replacement)) {
            ctx->request->model_hash = replacement;
            ctx->action = VISE_SPAWN_ACTION_REPLACE;
        }
    } else if (ret_type == LUA_TTABLE) {
        lua_getfield(vm, -1, "action");
        const char* act = lua_isstring(vm, -1) ? lua_tostring(vm, -1) : nullptr;
        const std::string_view act_sv(act ? act : "");
        lua_pop(vm, 1);
        if (act_sv == "block") {
            ctx->action = VISE_SPAWN_ACTION_BLOCK;
        } else if (act_sv == "replace" || act_sv.empty()) {
            lua_getfield(vm, -1, "model");
            uint64_t replacement = 0u;
            const bool has_model = read_spawn_model_hash(vm, -1, replacement);
            lua_pop(vm, 1);
            if (has_model) {
                ctx->request->model_hash = replacement;
                ctx->action = VISE_SPAWN_ACTION_REPLACE;
            }
        }
    }
    lua_pop(vm, 1);
    return 0;
}

int32_t Script::invoke_spawn_filter(int fn_ref, vise_spawn_request_v1& request) noexcept
{
    if (!vm_ || fn_ref == LUA_NOREF || in_spawn_filter_)
        return VISE_SPAWN_ACTION_ALLOW;
    auto* vm = vm_.get();
    const int saved_top = lua_gettop(vm);
    const bool prev_in_tick_event = in_tick_event_;
    const unsigned prev_interrupts = interrupts_;
    const bool prev_alloc_denied = allocation_denied_;

    in_spawn_filter_ = true;
    in_tick_event_ = false;
    reset_execution();

    SpawnFilterCallCtx ctx{fn_ref, &request, VISE_SPAWN_ACTION_ALLOW};
    const int status = lua_cpcall(vm, call_spawn_filter_trampoline, &ctx);

    in_spawn_filter_ = false;
    in_tick_event_ = prev_in_tick_event;
    if (status != LUA_OK) {
        report(vm, "Luau spawn filter failed");
        ctx.action = VISE_SPAWN_ACTION_ALLOW;
    }
    lua_settop(vm, saved_top);
    interrupts_ = prev_interrupts;
    allocation_denied_ = prev_alloc_denied;
    return ctx.action;
}

int32_t VISE_CALL Script::spawn_filter_trampoline(void* user,
                                                  vise_spawn_request_v1* request) noexcept
{
    auto* entry = static_cast<SpawnFilterEntry*>(user);
    if (!entry || !entry->owner || !request)
        return VISE_SPAWN_ACTION_ALLOW;
    if (!runtime || runtime->shutting_down)
        return VISE_SPAWN_ACTION_ALLOW;
    const uint64_t script_tid = runtime->script_thread_token.load(std::memory_order_acquire);
    if (script_tid != 0u && current_thread_token() != script_tid)
        return VISE_SPAWN_ACTION_ALLOW;
    ReentrantScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_SPAWN_ACTION_ALLOW;
    return entry->owner->invoke_spawn_filter(entry->fn_ref, *request);
}

int Script::spawn_available(lua_State* vm)
{
    const auto* bridge = spawn_bridge(vm);
    lua_pushboolean(vm, bridge && bridge->available != 0u ? 1 : 0);
    return 1;
}

int Script::spawn_is_enabled(lua_State* vm)
{
    const auto* bridge = spawn_bridge(vm);
    const bool en = bridge && bridge->is_enabled && bridge->is_enabled(bridge->ctx) != 0;
    lua_pushboolean(vm, en ? 1 : 0);
    return 1;
}

int Script::spawn_set_enabled(lua_State* vm)
{
    const auto* bridge = spawn_bridge(vm);
    if (!bridge || !bridge->set_enabled)
        return push_spawn_unavailable(vm);
    const bool enabled = lua_toboolean(vm, 1) != 0;
    const vise_status_t st = bridge->set_enabled(bridge->ctx, enabled ? 1 : 0);
    lua_pushboolean(vm, st == VISE_OK ? 1 : 0);
    return 1;
}

int Script::spawn_stats(lua_State* vm)
{
    const auto* bridge = spawn_bridge(vm);
    if (!bridge || !bridge->get_stats) {
        lua_pushnil(vm);
        return 1;
    }
    vise_spawn_intercept_stats_v1 st{};
    st.size = static_cast<uint32_t>(sizeof(st));
    if (bridge->get_stats(bridge->ctx, &st) != VISE_OK) {
        lua_pushnil(vm);
        return 1;
    }
    lua_createtable(vm, 0, 14);
    lua_pushnumber(vm, static_cast<double>(st.active_filters));
    lua_setfield(vm, -2, "active_filters");
    lua_pushnumber(vm, static_cast<double>(st.quarantined_filters));
    lua_setfield(vm, -2, "quarantined_filters");
    lua_pushboolean(vm, st.enabled != 0u ? 1 : 0);
    lua_setfield(vm, -2, "enabled");
    lua_pushboolean(vm, st.game_ped_hook_active != 0u ? 1 : 0);
    lua_setfield(vm, -2, "game_ped_hook_active");
    lua_pushboolean(vm, st.game_vehicle_hook_active != 0u ? 1 : 0);
    lua_setfield(vm, -2, "game_vehicle_hook_active");
    lua_pushnumber(vm, static_cast<double>(st.ped_seen));
    lua_setfield(vm, -2, "ped_seen");
    lua_pushnumber(vm, static_cast<double>(st.ped_blocked));
    lua_setfield(vm, -2, "ped_blocked");
    lua_pushnumber(vm, static_cast<double>(st.ped_replaced));
    lua_setfield(vm, -2, "ped_replaced");
    lua_pushnumber(vm, static_cast<double>(st.vehicle_seen));
    lua_setfield(vm, -2, "vehicle_seen");
    lua_pushnumber(vm, static_cast<double>(st.vehicle_blocked));
    lua_setfield(vm, -2, "vehicle_blocked");
    lua_pushnumber(vm, static_cast<double>(st.vehicle_replaced));
    lua_setfield(vm, -2, "vehicle_replaced");
    lua_pushnumber(vm, static_cast<double>(st.filter_faults));
    lua_setfield(vm, -2, "filter_faults");
    lua_pushnumber(vm, static_cast<double>(st.filter_timeouts));
    lua_setfield(vm, -2, "filter_timeouts");
    lua_pushnumber(vm, static_cast<double>(st.recursion_skips));
    lua_setfield(vm, -2, "recursion_skips");
    return 1;
}

int Script::spawn_add_rule(lua_State* vm)
{
    auto& self = script(vm);
    const auto* bridge = spawn_bridge(vm);
    if (!bridge || !bridge->register_rule)
        return push_spawn_unavailable(vm);
    luaL_checktype(vm, 1, LUA_TTABLE);

    uint32_t kind_mask = VISE_SPAWN_KIND_ANY;
    lua_getfield(vm, 1, "kind");
    if (!lua_isnil(vm, -1)) {
        const char* kind_str = luaL_checkstring(vm, -1);
        if (!parse_spawn_kind_mask(kind_str, kind_mask)) {
            lua_pop(vm, 1);
            luaL_errorL(vm, "vise.spawn.add_rule: kind must be 'ped', 'vehicle', or 'any'");
        }
    }
    lua_pop(vm, 1);

    lua_getfield(vm, 1, "action");
    const char* action_str = luaL_checkstring(vm, -1);
    const std::string_view action_sv(action_str ? action_str : "");
    int32_t action = VISE_SPAWN_ACTION_ALLOW;
    if (action_sv == "block") {
        action = VISE_SPAWN_ACTION_BLOCK;
    } else if (action_sv == "replace") {
        action = VISE_SPAWN_ACTION_REPLACE;
    } else {
        lua_pop(vm, 1);
        luaL_errorL(vm, "vise.spawn.add_rule: action must be 'block' or 'replace'");
    }
    lua_pop(vm, 1);

    int32_t priority = 0;
    lua_getfield(vm, 1, "priority");
    if (!lua_isnil(vm, -1))
        priority = static_cast<int32_t>(luaL_checkinteger(vm, -1));
    lua_pop(vm, 1);

    float chance = 1.0f;
    lua_getfield(vm, 1, "chance");
    if (!lua_isnil(vm, -1)) {
        const double ch = luaL_checknumber(vm, -1);
        if (!std::isfinite(ch)) {
            lua_pop(vm, 1);
            luaL_errorL(vm, "vise.spawn.add_rule: chance must be finite");
        }
        chance = static_cast<float>(std::clamp(ch, 0.0, 1.0));
    }
    lua_pop(vm, 1);

    std::vector<uint64_t> match_models;
    lua_getfield(vm, 1, "match");
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        lua_getfield(vm, 1, "model");
    }
    if (!read_spawn_model_list(vm, -1, match_models)) {
        lua_pop(vm, 1);
        luaL_errorL(vm, "vise.spawn.add_rule: match/model must be a u64 hash or list of hashes");
    }
    lua_pop(vm, 1);

    std::vector<uint64_t> replace_models;
    lua_getfield(vm, 1, "replace_with");
    if (lua_isnil(vm, -1)) {
        lua_pop(vm, 1);
        lua_getfield(vm, 1, "replace");
    }
    if (!read_spawn_model_list(vm, -1, replace_models)) {
        lua_pop(vm, 1);
        luaL_errorL(vm, "vise.spawn.add_rule: replace_with must be a u64 hash or list of hashes");
    }
    lua_pop(vm, 1);

    if (action == VISE_SPAWN_ACTION_REPLACE && replace_models.empty())
        luaL_errorL(vm, "vise.spawn.add_rule: replace action requires non-empty replace_with");

    vise_spawn_rule_v1 rule{};
    rule.size = static_cast<uint32_t>(sizeof(rule));
    rule.kind_mask = kind_mask;
    rule.priority = priority;
    rule.action = action;
    rule.match_models = match_models.empty() ? nullptr : match_models.data();
    rule.match_count = static_cast<uint32_t>(match_models.size());
    rule.replace_models = replace_models.empty() ? nullptr : replace_models.data();
    rule.replace_count = static_cast<uint32_t>(replace_models.size());
    rule.chance = chance;

    vise_handle_t handle{};
    const vise_status_t st =
        bridge->register_rule(bridge->ctx, self.spawn_owner_id_, &rule, &handle);
    if (st != VISE_OK) {
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, vise_status_name(st));
        return 2;
    }

    auto entry = std::make_unique<SpawnFilterEntry>();
    entry->token = self.next_spawn_token_++;
    entry->handle = handle;
    entry->fn_ref = LUA_NOREF;
    entry->is_rule = true;
    entry->owner = &self;
    const uint64_t token = entry->token;
    self.spawn_filters_.push_back(std::move(entry));

    lua_pushnumber(vm, static_cast<double>(token));
    return 1;
}

int Script::spawn_register_callback_impl(lua_State* vm, uint32_t kind_mask, int fn_idx,
                                         int prio_idx)
{
    auto& self = script(vm);
    const auto* bridge = spawn_bridge(vm);
    if (!bridge || !bridge->register_filter)
        return push_spawn_unavailable(vm);
    luaL_checktype(vm, fn_idx, LUA_TFUNCTION);
    const int32_t priority =
        lua_isnoneornil(vm, prio_idx) ? 0 : static_cast<int32_t>(luaL_checkinteger(vm, prio_idx));

    if (runtime && runtime->script_thread_token.load(std::memory_order_acquire) == 0u) {
        runtime->script_thread_token.store(current_thread_token(), std::memory_order_release);
    }

    lua_pushvalue(vm, fn_idx);
    const int fn_ref = lua_ref(vm, -1);
    lua_pop(vm, 1);

    auto entry = std::make_unique<SpawnFilterEntry>();
    entry->token = self.next_spawn_token_++;
    entry->fn_ref = fn_ref;
    entry->is_rule = false;
    entry->owner = &self;

    vise_handle_t handle{};
    const vise_status_t st = bridge->register_filter(
        bridge->ctx, self.spawn_owner_id_, kind_mask, priority, &Script::spawn_filter_trampoline,
        entry.get(), &handle);
    if (st != VISE_OK) {
        lua_unref(vm, fn_ref);
        lua_pushboolean(vm, 0);
        lua_pushstring(vm, vise_status_name(st));
        return 2;
    }
    entry->handle = handle;
    const uint64_t token = entry->token;
    self.spawn_filters_.push_back(std::move(entry));

    lua_pushnumber(vm, static_cast<double>(token));
    return 1;
}

int Script::spawn_on_ped(lua_State* vm)
{
    return spawn_register_callback_impl(vm, VISE_SPAWN_KIND_PED, 1, 2);
}

int Script::spawn_on_vehicle(lua_State* vm)
{
    return spawn_register_callback_impl(vm, VISE_SPAWN_KIND_VEHICLE, 1, 2);
}

int Script::spawn_on_spawn(lua_State* vm)
{
    uint32_t kind_mask = VISE_SPAWN_KIND_ANY;
    int prio_idx = 3;
    if (!lua_isnoneornil(vm, 2)) {
        if (lua_type(vm, 2) == LUA_TNUMBER) {
            prio_idx = 2;
        } else {
            const char* kind_str = luaL_checkstring(vm, 2);
            if (!parse_spawn_kind_mask(kind_str, kind_mask))
                luaL_errorL(vm, "vise.spawn.on_spawn: kind must be 'ped', 'vehicle', or 'any'");
        }
    }
    return spawn_register_callback_impl(vm, kind_mask, 1, prio_idx);
}

int Script::spawn_remove(lua_State* vm)
{
    auto& self = script(vm);
    const double raw_token = luaL_checknumber(vm, 1);
    if (!std::isfinite(raw_token) || raw_token < 1.0) {
        lua_pushboolean(vm, 0);
        return 1;
    }
    const auto token = static_cast<uint64_t>(raw_token);
    const auto* bridge = spawn_bridge(vm);
    for (auto it = self.spawn_filters_.begin(); it != self.spawn_filters_.end(); ++it) {
        if ((*it)->token != token)
            continue;
        if (bridge && bridge->unregister)
            (void)bridge->unregister(bridge->ctx, (*it)->handle);
        if ((*it)->fn_ref != LUA_NOREF)
            lua_unref(vm, (*it)->fn_ref);
        self.spawn_filters_.erase(it);
        lua_pushboolean(vm, 1);
        return 1;
    }
    lua_pushboolean(vm, 0);
    return 1;
}

int Script::spawn_clear(lua_State* vm)
{
    auto& self = script(vm);
    const std::size_t count = self.spawn_filters_.size();
    self.release_spawn_entries();
    lua_pushnumber(vm, static_cast<double>(count));
    return 1;
}

void VISE_CALL Runtime::tick(void* userdata, double dt) noexcept
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime.get() != userdata || runtime->shutting_down)
        return;
    runtime->script_thread_token.store(current_thread_token(), std::memory_order_release);
    g_dev_last_tick_ms.store(dev_steady_now_ms(), std::memory_order_release);
    struct InputTickGuard {
        InputTickGuard() noexcept { vise::luau::poll_input_backend(); }
        ~InputTickGuard() noexcept { vise::luau::end_input_backend_tick(); }
    } input_tick_guard;
    std::uint64_t image_base = 0u;
    vise_target_image_info_v1 image{};
    image.size = sizeof(image);
    if (runtime->host.target_image(&image) == VISE_OK)
        image_base = image.base_address;
    vise::luau::set_pad_game_image_base(image_base);
    vise::luau::poll_pad_backend();
    runtime->tick_locked(dt);
}

void VISE_CALL Runtime::on_anim_registered(void*, vise_str_view_t name,
                                          vise_str_view_t payload_json) noexcept
{
    if (vise::view(name) != "vise.vfs.anim_registered")
        return;
    try {
        (void)vise::luau::anim::ingest_registered_payload(vise::view(payload_json));
    } catch (...) {
    }
}

void VISE_CALL Runtime::on_host_event(void* userdata, vise_str_view_t name,
                                      vise_str_view_t payload_json) noexcept
{
    ReentrantScopedLock lock(runtime_mutex);
    if (!runtime || runtime.get() != userdata || runtime->shutting_down)
        return;
    const auto name_sv = vise::view(name);
    if (name_sv.empty() || name_sv.size() > max_event_name_bytes ||
        name_sv.find('\0') != std::string_view::npos) {
        return;
    }
    if (name_sv == "vise.vfs.anim_registered") {
        try {
            (void)vise::luau::anim::ingest_registered_payload(vise::view(payload_json));
        } catch (...) {
        }
    }
    if (!runtime->event_bus.has_active_listener(name_sv))
        return;
    if (runtime->event_bus.emit_depth() >= max_event_emit_depth) {
        runtime->host.log(VISE_LOG_WARN, "Host event dropped: Luau event recursion limit exceeded");
        return;
    }

    try {
        vise::luau::DataValue payload(nullptr);
        const auto payload_sv = vise::view(payload_json);
        if (!payload_sv.empty()) {
            if (!vise::luau::parse_json(payload_sv, payload, VISE_EVENT_MAX_PAYLOAD_BYTES,
                                        vise::luau::max_data_depth, vise::luau::max_data_nodes)) {
                runtime->host.log(
                    VISE_LOG_WARN,
                    "Host event '" + std::string(name_sv) +
                        "' dropped: payload is not valid JSON or exceeds Luau data limits");
                return;
            }
        }
        (void)runtime->event_bus.emit(nullptr, name_sv, payload, true, false, false);
    } catch (...) {
        runtime->host.log(VISE_LOG_WARN, "Host event dropped: failed to dispatch into Luau");
    }
}

} // namespace

VISE_PLUGIN_ENTRY(const vise_host_api_v1* host, vise_plugin_info_v1* info)
{
    const vise::Host api(host);
    if (const auto status = api.check(); status != VISE_OK)
        return status;
    {
        ScopedLock lock(runtime_mutex);
        if (runtime)
            return VISE_ERR_ALREADY_REGISTERED;
    }
    if (!host->register_tick || !host->unregister_tick || !api.has_capability("script_tick"))
        return VISE_ERR_NOT_SUPPORTED;
    if (const auto status = vise::fill_info(info, "vise-luau", runtime_version, "VISE");
        status != VISE_OK)
        return status;

    auto candidate = std::unique_ptr<Runtime>(new (std::nothrow) Runtime(host));
    if (!candidate)
        return VISE_ERR_OUT_OF_MEMORY;

    Runtime* raw_runtime = candidate.get();
    {
        ScopedLock lock(runtime_mutex);
        if (runtime)
            return VISE_ERR_ALREADY_REGISTERED;
        runtime = std::move(candidate);
    }

    g_dev_last_tick_ms.store(dev_steady_now_ms(), std::memory_order_release);
    g_dev_eval_started_ms.store(0u, std::memory_order_release);
    g_dev_eval_active.store(0u, std::memory_order_release);
    g_dev_eval_queued.store(0u, std::memory_order_release);
    g_dev_eval_timeout_ms.store(0u, std::memory_order_release);

    vise_handle_t tick_handle{};
    const auto status = api.register_tick(Runtime::tick, raw_runtime, &tick_handle);
    if (status != VISE_OK) {
        ScopedLock lock(runtime_mutex);
        if (runtime.get() == raw_runtime)
            runtime.reset();
        return status;
    }

    vise_handle_t event_handle{};
    vise_handle_t anim_event_handle{};
    if (api.has_events()) {
        const auto ev_status =
            api.subscribe_event("*", Runtime::on_host_event, raw_runtime, &event_handle);
        if (ev_status != VISE_OK) {
            (void)api.unregister_tick(tick_handle);
            ScopedLock lock(runtime_mutex);
            if (runtime.get() == raw_runtime)
                runtime.reset();
            return ev_status;
        }
        const auto anim_status = api.subscribe_event(
            "vise.vfs.anim_registered", Runtime::on_anim_registered, raw_runtime, &anim_event_handle);
        if (anim_status != VISE_OK)
            anim_event_handle = {};
    }

    ScopedLock lock(runtime_mutex);
    if (runtime.get() == raw_runtime) {
        runtime->tick_handle = tick_handle;
        runtime->event_handle = event_handle;
        runtime->anim_event_handle = anim_event_handle;
    }
    return VISE_OK;
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1* host)
{
    vise_handle_t tick_handle{};
    vise_handle_t event_handle{};
    vise_handle_t anim_event_handle{};
    vise_handle_t vehicle_shop_handle{};
    std::shared_ptr<DevBridgeState> bridge;
    {
        ScopedLock lock(runtime_mutex);
        if (!runtime || runtime->host.get() != host || runtime->shutting_down)
            return;
        runtime->shutting_down = true;
        g_ui_bridge_ready.store(false, std::memory_order_release);
        g_ui_handler_count.store(0u, std::memory_order_release);
        g_ui_hud_handler_count.store(0u, std::memory_order_release);
        bridge = runtime->dev_bridge;
        runtime->release_all_owned_canvases();
        runtime->ui_bridge.reset();
        runtime->release_gameui_resources();
        runtime->gameui.store(nullptr, std::memory_order_release);
        runtime->release_spawn_resources();
        runtime->spawn_bridge.store(nullptr, std::memory_order_release);
        runtime->release_pose_resources();
        runtime->pose_api.store(nullptr, std::memory_order_release);
        runtime->release_shop_resources();
        runtime->shop_api.store(nullptr, std::memory_order_release);
        runtime->release_modshop_resources();
        runtime->release_durability_resources();
        runtime->release_timecycle_resources();
        runtime->release_weapon_tuning_resources();
        runtime->clear_pulled_bridges();
        runtime->item_api.store(nullptr, std::memory_order_release);
        runtime->weapon_api.store(nullptr, std::memory_order_release);
        tick_handle = runtime->tick_handle;
        event_handle = runtime->event_handle;
        anim_event_handle = runtime->anim_event_handle;
        vehicle_shop_handle = runtime->vehicle_shop_handle;
    }
    if (bridge) {
        bridge->lock_state();
        bridge->shutdown = true;
        for (auto& job : bridge->eval_queue) {
            if (job && !job->done) {
                job->ok = false;
                job->result_json = "null";
                job->error = "Luau runtime shutting down";
                job->done = true;
            }
        }
        bridge->eval_queue.clear();
        for (auto& job : bridge->reload_queue) {
            if (job && !job->done) {
                job->ok = false;
                job->reloaded = 0u;
                job->message = "Luau runtime shutting down";
                job->done = true;
            }
        }
        bridge->reload_queue.clear();
        bridge->force_reload_pending = false;
        g_dev_eval_queued.store(0u, std::memory_order_release);
        bridge->wake_all();
        bridge->unlock_state();
    }
    const vise::Host api(host);
    if (vise_handle_valid(vehicle_shop_handle))
        (void)api.unsubscribe_event(vehicle_shop_handle);
    if (vise_handle_valid(anim_event_handle))
        (void)api.unsubscribe_event(anim_event_handle);
    if (vise_handle_valid(event_handle))
        (void)api.unsubscribe_event(event_handle);
    (void)api.unregister_tick(tick_handle);
    {
        ScopedLock lock(runtime_mutex);
        if (runtime && runtime->host.get() == host) {
            runtime->unload_all(Script::UnloadReason::shutdown);
            runtime.reset();
        }
    }
    g_dev_last_tick_ms.store(0u, std::memory_order_release);
    g_dev_eval_started_ms.store(0u, std::memory_order_release);
    g_dev_eval_active.store(0u, std::memory_order_release);
    g_dev_eval_queued.store(0u, std::memory_order_release);
    g_dev_eval_timeout_ms.store(0u, std::memory_order_release);
    vise::luau::shutdown_input_backend();
    vise::luau::shutdown_pad_backend();
    // After every script let go of its sounds: XAudio2 and its callbacks into
    // this module go before the module can be unloaded.
    vise::luau::spatial_shutdown();
}

VISE_LUAU_QUEUE_SOURCE(vise_str_view_t source)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (runtime->directory)
        return VISE_ERR_UNAVAILABLE;
    if ((!source.data && source.len) || source.len > runtime->limits.max_source_bytes)
        return VISE_ERR_INVALID_ARG;
    try {
        std::string edit(source.data ? source.data : "", source.len);
        runtime->pending = std::move(edit);
        return VISE_OK;
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
}

static vise_status_t watch_scripts(vise_str_view_t directory, vise_str_view_t root)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (runtime->directory)
        return VISE_ERR_ALREADY_REGISTERED;
    if (runtime->pending || runtime->active)
        return VISE_ERR_UNAVAILABLE;
    if (!directory.data || directory.len == 0 || directory.len > 4096)
        return VISE_ERR_INVALID_ARG;

    const auto utf8 = vise::view(directory);
    if (utf8.find('\0') != std::string_view::npos)
        return VISE_ERR_INVALID_ARG;

    try {
        std::filesystem::path path(std::u8string(utf8.begin(), utf8.end()));
        if (!path.is_absolute())
            return VISE_ERR_INVALID_ARG;
#ifdef _WIN32
        const auto drive = path.root_name().native();
        if (drive.size() != 2 || drive[1] != L':')
            return VISE_ERR_INVALID_ARG;
#endif
        std::error_code error;
        const auto scripts_status = std::filesystem::symlink_status(path, error);
        const bool scripts_missing =
            error == std::errc::no_such_file_or_directory ||
            (!error && scripts_status.type() == std::filesystem::file_type::not_found);
        std::error_code follow_error;
        const bool scripts_directory = !error && std::filesystem::is_directory(path, follow_error);
        if (!scripts_directory && !scripts_missing)
            return VISE_ERR_INVALID_ARG;

        // Packages live beside the scripts root; the same rule in core and here
        // covers a custom `scripts_dir`: `<scripts_dir>/../packages/`.
        const std::u8string scripts_u8 = path.u8string();
        const std::string_view scripts_text(
            reinterpret_cast<const char*>(scripts_u8.data()), scripts_u8.size());
        const std::filesystem::path packages_dir =
            vise::mod_package::packages_root_for_scripts({}, scripts_text);
        std::error_code packages_ec;
        const auto packages_status =
            std::filesystem::symlink_status(packages_dir, packages_ec);
        const bool packages_missing =
            packages_ec == std::errc::no_such_file_or_directory ||
            (!packages_ec && packages_status.type() == std::filesystem::file_type::not_found);
        const bool packages_present =
            !packages_missing && !packages_ec &&
            std::filesystem::is_directory(packages_status) &&
            !vise::mod_package::is_link_or_reparse_point(packages_dir);
        // A package-only install may have no flat scripts folder at all; an
        // existing flat path that is not a directory is still rejected.
        if (scripts_missing && !packages_present)
            return VISE_ERR_INVALID_ARG;

        std::filesystem::path config_root;
        if (root.len != 0) {
            if (!root.data || root.len > 4096)
                return VISE_ERR_INVALID_ARG;
            const auto text = vise::view(root);
            if (text.find('\0') != std::string_view::npos)
                return VISE_ERR_INVALID_ARG;
            config_root = std::u8string(text.begin(), text.end());
            if (!config_root.is_absolute())
                return VISE_ERR_INVALID_ARG;
            const auto relative = path.lexically_normal().lexically_relative(config_root.lexically_normal());
            if (relative.empty() || *relative.begin() == "..")
                return VISE_ERR_INVALID_ARG;
        }
        auto config = vise::luau::load_luau_config_for_scripts_dir(path, config_root);
        const auto& limits = config.limits;
        // Build every piece in local state first: a failure here must leave the
        // runtime unregistered so the host can retry the whole call.
        vise::luau::DirectoryWatch directory_watch(path, limits.max_scripts,
                                                   limits.max_source_bytes);
        std::optional<vise::luau::PackageWatch> packages;
        std::set<std::u8string> shadowed_flat;

        if (packages_present) {
            Runtime* raw = runtime.get();
            packages.emplace(packages_dir, limits.max_source_bytes,
                             [raw](std::string_view line) { raw->host.log(VISE_LOG_WARN, line); });
            for (const auto& package : packages->packages()) {
                const std::string flat = package.id + ".luau";
                shadowed_flat.insert(flat_shadow_key(std::u8string_view(
                    reinterpret_cast<const char8_t*>(flat.data()), flat.size())));
            }
            if (!packages->packages().empty()) {
                const std::u8string packages_u8 = packages_dir.u8string();
                const std::string packages_text(reinterpret_cast<const char*>(packages_u8.data()),
                                                packages_u8.size());
                runtime->host.log(
                    VISE_LOG_INFO,
                    "luau packages discovered: " +
                        std::to_string(packages->packages().size()) +
                        " package(s) under '" + packages_text + "'");
            }
            // One startup line per name the package tree takes over, since the
            // watcher drops those flat files before they are ever read.
            for (const auto& package : packages->packages()) {
                std::error_code flat_ec;
                const std::filesystem::path flat = path / (package.id + ".luau");
                if (std::filesystem::is_regular_file(
                        std::filesystem::symlink_status(flat, flat_ec)) &&
                    !flat_ec) {
                    runtime->host.log(VISE_LOG_WARN,
                                      "Luau package '" + package.id +
                                          "' wins over flat script '" + package.id + ".luau'");
                }
            }
        }
        directory_watch.set_shadowed_names(shadowed_flat);

        runtime->limits = limits;
        runtime->mods_key = std::move(config.mods_key);
        runtime->queued_storage.set_max_bytes(limits.max_storage_bytes);
        runtime->directory.emplace(std::move(directory_watch));
        runtime->packages = std::move(packages);
        return VISE_OK;
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (const std::filesystem::filesystem_error&) {
        return VISE_ERR_INVALID_ARG;
    }
}

VISE_LUAU_WATCH_DIRECTORY(vise_str_view_t directory)
{
    return watch_scripts(directory, {});
}

VISE_LUAU_WATCH_DIRECTORY_WITH_ROOT(vise_str_view_t directory, vise_str_view_t root)
{
    if (root.len == 0)
        return VISE_ERR_INVALID_ARG;
    return watch_scripts(directory, root);
}

VISE_LUAU_SET_GAMEUI_BRIDGE(const vise_gameui_api_v1* bridge)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (bridge) {
        if (bridge->size < offsetof(vise_gameui_api_v1, phone_is_open) ||
            bridge->version != VISE_GAMEUI_API_VERSION || !bridge->ctx)
            return VISE_ERR_ABI_MISMATCH;
    }
    if (runtime->gameui.load(std::memory_order_acquire) != bridge) {
        runtime->release_gameui_resources();
        ++runtime->gameui_generation;
        runtime->gameui.store(bridge, std::memory_order_release);
    }
    return VISE_OK;
}

VISE_LUAU_SET_ANIM_POSE_BRIDGE(const vise_anim_pose_api_v1* bridge)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (bridge && !pose_api_usable(bridge))
        return VISE_ERR_ABI_MISMATCH;
    if (runtime->pose_api.load(std::memory_order_acquire) != bridge) {
        runtime->release_pose_resources();
        runtime->pose_api.store(bridge, std::memory_order_release);
    }
    return VISE_OK;
}

VISE_LUAU_SET_SHOP_BRIDGE(const vise_shop_catalog_api_v1* bridge)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (bridge && !shop_api_usable(bridge))
        return VISE_ERR_ABI_MISMATCH;
    if (runtime->shop_api.load(std::memory_order_acquire) != bridge) {
        runtime->release_shop_resources();
        runtime->shop_api.store(bridge, std::memory_order_release);
    }
    return VISE_OK;
}

VISE_LUAU_SET_ITEM_CATALOG_BRIDGE(const vise_item_catalog_api_v1* bridge)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (bridge && !item_api_usable(bridge))
        return VISE_ERR_ABI_MISMATCH;
    runtime->item_api.store(bridge, std::memory_order_release);
    return VISE_OK;
}

VISE_LUAU_SET_WEAPON_BRIDGE(const vise_weapon_api_v1* bridge)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (bridge && !weapon_api_usable(bridge))
        return VISE_ERR_ABI_MISMATCH;
    runtime->weapon_api.store(bridge, std::memory_order_release);
    return VISE_OK;
}

VISE_LUAU_SET_SPAWN_BRIDGE(const vise_spawn_intercept_api_v1* bridge)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (bridge) {
        if (bridge->size < sizeof(vise_spawn_intercept_api_v1) ||
            bridge->version != VISE_SPAWN_INTERCEPT_API_VERSION || !bridge->ctx)
            return VISE_ERR_ABI_MISMATCH;
    }
    if (runtime->spawn_bridge.load(std::memory_order_acquire) != bridge) {
        runtime->release_spawn_resources();
        runtime->spawn_bridge.store(bridge, std::memory_order_release);
    }
    return VISE_OK;
}

VISE_LUAU_SET_UI_BRIDGE(const vise_luau_ui_bridge_v1* bridge)
{
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    if (!bridge) {
        g_ui_bridge_ready.store(false, std::memory_order_release);
        runtime->release_all_owned_canvases();
        runtime->ui_bridge.reset();
        return VISE_OK;
    }
    const auto min_size = static_cast<uint32_t>(offsetof(vise_luau_ui_bridge_v1, load_font));
    if (bridge->size < min_size)
        return VISE_ERR_ABI_MISMATCH;
    vise_luau_ui_bridge_v1 stored{};
    const std::size_t copy_n = std::min(static_cast<std::size_t>(bridge->size), sizeof(stored));
    std::memcpy(&stored, bridge, copy_n);
    stored.size = static_cast<uint32_t>(copy_n);
    if (runtime->ui_bridge.has_value() &&
        (runtime->ui_bridge->ctx != stored.ctx ||
         runtime->ui_bridge->destroy_canvas != stored.destroy_canvas)) {
        runtime->release_all_owned_canvases();
    }
    runtime->ui_bridge = stored;
    runtime->sync_ui_handler_counts_locked();
    g_ui_bridge_ready.store(true, std::memory_order_release);
    return VISE_OK;
}

VISE_LUAU_TEST_ARG(uint64_t hash, uint32_t slot, vise_luau_test_span* out)
{
    const auto* active = current_test_call;
    if (!out || !active || active->hash != hash || slot >= active->ctx.arg_count)
        return 0;
    uint32_t cell = 0;
    for (std::size_t i = 0; i < active->signature.arg_type_count; ++i) {
        const auto type = active->signature.args[i];
        if (cell == slot) {
            auto* data = reinterpret_cast<void*>(static_cast<std::uintptr_t>(active->ctx.args[slot]));
            if (type == NativeSlotType::string) {
                *out = {data, std::strlen(static_cast<const char*>(data)), 0};
                return 1;
            }
            if (type == NativeSlotType::buffer || type == NativeSlotType::script_struct) {
                for (std::size_t j = 0; j < active->copies.count; ++j) {
                    const auto& copy = active->copies.items[j];
                    if (copy.passed == data) {
                        *out = {data, copy.len, 1};
                        return 1;
                    }
                }
            }
            return 0;
        }
        cell += type == NativeSlotType::handle || type == NativeSlotType::vec3 ? 2u : 1u;
    }
    return 0;
}

VISE_LUAU_SET_TEST_KEY(vise_str_view_t name, int down)
{
    const std::string_view key(name.data != nullptr ? name.data : "", name.data != nullptr ? name.len : 0u);
    if (key.empty()) {
        vise::luau::reset_test_keys();
        return VISE_OK;
    }
    const int vk = vise::luau::resolve_virtual_key(key);
    if (vk < 0)
        return VISE_ERR_INVALID_ARG;
    vise::luau::set_test_key(vk, down != 0);
    return VISE_OK;
}

// Offline tests only. A null reader or a zero image base clears the hook.
extern "C" VISE_PLUGIN_EXPORT void VISE_CALL vise_luau_set_test_weapon_catalog(
    std::uintptr_t image_base, vise::luau::weapon::ReadMemFn read, void* ctx)
{
    vise::luau::weapon::set_weapon_catalog_override(image_base, read, ctx);
}

VISE_LUAU_SET_TEST_PAD(vise_str_view_t name, float value)
{
    const std::string_view control(name.data != nullptr ? name.data : "", name.data != nullptr ? name.len : 0u);
    if (control.empty()) {
        vise::luau::reset_test_pad();
        return VISE_OK;
    }
    return vise::luau::set_test_pad(control, value) ? VISE_OK : VISE_ERR_INVALID_ARG;
}

VISE_LUAU_FLUSH_STORAGE(void)
{
    ReentrantScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down)
        return VISE_ERR_UNAVAILABLE;
    bool ok = true;
    if (runtime->active)
        ok = runtime->active->flush_storage() && ok;
    for (auto& entry : runtime->watched) {
        if (entry.second.active)
            ok = entry.second.active->flush_storage() && ok;
    }
    return ok ? VISE_OK : VISE_ERR_INTERNAL;
}

// ReVISE: VISE Menu's "Show Script Windows" (port/vise_menu_overlay_pengvin.cpp passes it on every frame).
extern "C" void vise_luau_set_script_windows(bool shown) noexcept
{
    g_script_windows.store(shown, std::memory_order_release);
}

extern "C" VISE_PLUGIN_EXPORT int32_t VISE_CALL vise_luau_has_ui_handlers(int32_t overlay_open) noexcept
{
    if (!g_ui_bridge_ready.load(std::memory_order_acquire))
        return 0;
    const std::uint32_t needed = overlay_open != 0
                                     ? g_ui_handler_count.load(std::memory_order_acquire)
                                     : g_ui_hud_handler_count.load(std::memory_order_acquire);
    return needed != 0u ? 1 : 0;
}

VISE_LUAU_DISPATCH_UI(int overlay_open)
{
    if (!g_ui_bridge_ready.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    const std::uint32_t needed = overlay_open != 0
                                     ? g_ui_handler_count.load(std::memory_order_acquire)
                                     : g_ui_hud_handler_count.load(std::memory_order_acquire);
    if (needed == 0u)
        return VISE_OK;
    ScopedLock lock(runtime_mutex);
    if (!runtime || runtime->shutting_down || !runtime->ui_bridge)
        return VISE_ERR_UNAVAILABLE;
    runtime->dispatch_ui_locked(overlay_open != 0);
    return VISE_OK;
}

VISE_LUAU_DEV_EVAL(const char* code, size_t code_len, uint32_t timeout_ms, char* out_json,
                   size_t out_cap, size_t* out_len)
{
    if (!code && code_len != 0u)
        return VISE_ERR_INVALID_ARG;
    if (!out_json && out_cap != 0u)
        return VISE_ERR_INVALID_ARG;
    if (!out_json && !out_len)
        return VISE_ERR_INVALID_ARG;

    const uint32_t wait_ms =
        timeout_ms == 0u ? kDevEvalDefaultTimeoutMs
                         : std::clamp(timeout_ms, kDevEvalMinTimeoutMs, kDevEvalMaxTimeoutMs);
    const auto request_start = std::chrono::steady_clock::now();
    const auto elapsed_since_start_ms = [&]() noexcept -> double {
        return std::chrono::duration<double, std::milli>(
                   std::chrono::steady_clock::now() - request_start)
            .count();
    };
    const auto return_busy = [&](std::string_view message) noexcept -> vise_status_t {
        const std::string json =
            build_dev_eval_json(false, "null", {}, message, elapsed_since_start_ms(), true);
        const vise_status_t written = write_dev_json_out(json, out_json, out_cap, out_len);
        if (written == VISE_ERR_OUT_OF_MEMORY && out_len)
            *out_len += kDevEvalRetrySlackBytes;
        return written == VISE_OK ? VISE_ERR_UNAVAILABLE : written;
    };

    const uint64_t now_ms = dev_steady_now_ms();
    if (g_dev_eval_active.load(std::memory_order_acquire) != 0u) {
        const uint64_t started = g_dev_eval_started_ms.load(std::memory_order_acquire);
        const uint32_t active_timeout = g_dev_eval_timeout_ms.load(std::memory_order_acquire);
        if (started != 0u && active_timeout > 0u && now_ms >= started &&
            now_ms - started > active_timeout) {
            return return_busy(
                "Luau runtime busy: a previous eval is still running on the script tick thread; "
                "a faulting/unsafe native call (which can quarantine the Luau plugin) or a "
                "blocking native call can require restarting the game/VISE");
        }
    }
    const uint64_t last_tick = g_dev_last_tick_ms.load(std::memory_order_acquire);
    if (last_tick != 0u && now_ms >= last_tick &&
        now_ms - last_tick > kDevScriptTickStalledMs) {
        return return_busy(
            "Luau runtime busy: the script tick thread is not responding; "
            "a faulting/unsafe native call (which can quarantine the Luau plugin) or a "
            "blocking native call can require restarting the game/VISE");
    }

    std::shared_ptr<DevBridgeState> bridge;
    std::shared_ptr<DevEvalJob> job;
    try {
        {
            TryScopedLock lock(runtime_mutex, wait_ms);
            if (!lock.acquired()) {
                return return_busy(
                    "Luau runtime busy: the script tick thread is not responding; "
                    "a faulting/unsafe native call (which can quarantine the Luau plugin) or a "
                    "blocking native call can require restarting the game/VISE");
            }
            if (!runtime || runtime->shutting_down || !runtime->dev_bridge)
                return VISE_ERR_UNAVAILABLE;
            if (code_len > runtime->limits.max_source_bytes)
                return VISE_ERR_INVALID_ARG;
            bridge = runtime->dev_bridge;
            job = std::make_shared<DevEvalJob>();
            job->code.assign(code ? code : "", code_len);
            job->timeout_ms = wait_ms;
            bridge->lock_state();
            if (bridge->shutdown || bridge->eval_queue.size() >= kDevEvalMaxQueuedJobs) {
                bridge->unlock_state();
                return VISE_ERR_UNAVAILABLE;
            }
            bridge->eval_queue.push_back(job);
            g_dev_eval_queued.fetch_add(1u, std::memory_order_acq_rel);
            bridge->unlock_state();
        }

        const auto queued_at = std::chrono::steady_clock::now();
        const auto lock_elapsed_ms =
            std::chrono::duration_cast<std::chrono::milliseconds>(queued_at - request_start).count();
        const uint32_t remaining_ms =
            lock_elapsed_ms < static_cast<long long>(wait_ms)
                ? static_cast<uint32_t>(wait_ms - lock_elapsed_ms)
                : 0u;
        const bool finished = bridge->wait_until_done(job->done, remaining_ms);

        bool ok = false;
        std::string result_json = "null";
        std::vector<std::string> prints;
        std::string error;
        double elapsed_ms = 0.0;

        bridge->lock_state();
        if (finished || job->done) {
            ok = job->ok;
            result_json = job->result_json;
            prints = job->prints;
            error = job->error;
            elapsed_ms = job->elapsed_ms;
            bridge->unlock_state();
        } else {
            job->cancelled = true;
            bridge->unlock_state();
            elapsed_ms = elapsed_since_start_ms();
            error = "Luau evaluation timed out";
        }

        const std::string json = build_dev_eval_json(ok, result_json, prints, error, elapsed_ms);
        const vise_status_t status = write_dev_json_out(json, out_json, out_cap, out_len);
        // A retry runs the code again, and its elapsed_ms can have more digits than this one's.
        if (status == VISE_ERR_OUT_OF_MEMORY && out_len)
            *out_len += kDevEvalRetrySlackBytes;
        return status;
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

VISE_LUAU_DEV_STATUS(vise_luau_dev_status_v1_t* out)
{
    if (!out)
        return VISE_ERR_INVALID_ARG;
    if (out->size != 0u && out->size < sizeof(vise_luau_dev_status_v1_t))
        return VISE_ERR_INVALID_ARG;

    const uint64_t now = dev_steady_now_ms();
    const bool active = g_dev_eval_active.load(std::memory_order_acquire) != 0u;
    const uint64_t started = g_dev_eval_started_ms.load(std::memory_order_acquire);
    const uint64_t elapsed = (active && started != 0u && now >= started) ? now - started : 0u;
    const uint32_t timeout_ms = g_dev_eval_timeout_ms.load(std::memory_order_acquire);
    const uint64_t last_tick = g_dev_last_tick_ms.load(std::memory_order_acquire);
    const uint64_t tick_age = (last_tick != 0u && now >= last_tick) ? now - last_tick : 0u;

    out->size = sizeof(vise_luau_dev_status_v1_t);
    out->eval_active = active ? 1u : 0u;
    out->eval_queued = g_dev_eval_queued.load(std::memory_order_acquire);
    out->eval_stalled = (active && timeout_ms > 0u && elapsed > timeout_ms) ? 1u : 0u;
    out->script_tick_stalled =
        (last_tick != 0u && tick_age > kDevScriptTickStalledMs) ? 1u : 0u;
    out->eval_elapsed_ms = elapsed;
    out->script_tick_age_ms = tick_age;
    return VISE_OK;
}


VISE_LUAU_DEV_LIST_SCRIPTS(char* out_json, size_t out_cap, size_t* out_len)
{
    if (!out_json && out_cap != 0u)
        return VISE_ERR_INVALID_ARG;
    if (!out_json && !out_len)
        return VISE_ERR_INVALID_ARG;

    try {
        std::string json;
        {
            ScopedLock lock(runtime_mutex);
            if (!runtime || runtime->shutting_down)
                return VISE_ERR_UNAVAILABLE;
            json = runtime->snapshot_dev_scripts_json();
        }
        return write_dev_json_out(json, out_json, out_cap, out_len);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

VISE_LUAU_DEV_RELOAD(char* out_json, size_t out_cap, size_t* out_len)
{
    if (!out_json && out_cap != 0u)
        return VISE_ERR_INVALID_ARG;
    if (!out_json && !out_len)
        return VISE_ERR_INVALID_ARG;

    try {
        std::shared_ptr<DevBridgeState> bridge;
        std::shared_ptr<DevReloadJob> job;
        {
            ScopedLock lock(runtime_mutex);
            if (!runtime || runtime->shutting_down || !runtime->dev_bridge)
                return VISE_ERR_UNAVAILABLE;

            const uint64_t script_tid =
                runtime->script_thread_token.load(std::memory_order_acquire);
            if (script_tid != 0u && script_tid == current_thread_token()) {
                std::size_t reloaded = 0u;
                std::string message;
                const bool ok = runtime->force_reload_locked(reloaded, message);
                const std::string json = build_dev_reload_json(ok, reloaded, message);
                return write_dev_json_out(json, out_json, out_cap, out_len);
            }

            if (!runtime->directory && !runtime->pending && !runtime->active) {
                const std::string json =
                    build_dev_reload_json(true, 0u, "no watched directory or active script");
                return write_dev_json_out(json, out_json, out_cap, out_len);
            }

            bridge = runtime->dev_bridge;
            job = std::make_shared<DevReloadJob>();
            bridge->lock_state();
            if (bridge->shutdown) {
                bridge->unlock_state();
                return VISE_ERR_UNAVAILABLE;
            }
            bridge->force_reload_pending = true;
            bridge->reload_queue.push_back(job);
            bridge->unlock_state();
        }

        const bool finished = bridge->wait_until_done(job->done, kDevEvalDefaultTimeoutMs);
        bool ok = true;
        std::size_t reloaded = 0u;
        std::string message = "reload scheduled for next tick";

        bridge->lock_state();
        if (finished || job->done) {
            ok = job->ok;
            reloaded = job->reloaded;
            message = job->message;
        }
        bridge->unlock_state();

        const std::string json = build_dev_reload_json(ok, reloaded, message);
        return write_dev_json_out(json, out_json, out_cap, out_len);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}
