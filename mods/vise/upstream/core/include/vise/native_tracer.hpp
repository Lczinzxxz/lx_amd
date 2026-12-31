#pragma once

#include <vise/core_runtime.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_NATIVE_TRACER_API_VERSION 1u

enum vise_native_trace_source {
    VISE_NATIVE_TRACE_GAME_SCRIPT = 1,
    VISE_NATIVE_TRACE_VISE_MOD = 2
};

enum vise_native_trace_format {
    VISE_NATIVE_TRACE_LOG = 0,
    VISE_NATIVE_TRACE_JSONL = 1
};

typedef struct vise_native_trace_event_v1 {
    uint64_t seq, timestamp_us, hash;
    uint32_t source, arg_count;
    uint64_t args[4], result;
    uint32_t is_unnamed;
    char name[96];
} vise_native_trace_event_v1;

typedef struct vise_native_trace_summary_v1 {
    uint64_t hash, hit_count;
    uint32_t arg_count, is_unnamed;
    uint64_t last_args[4], last_result;
    char name[96];
} vise_native_trace_summary_v1;

typedef struct vise_native_trace_stats_v1 {
    uint64_t total_hits, unique_hashes, recorded_events, retained_events;
    uint32_t enabled, game_hook_active;
} vise_native_trace_stats_v1;

typedef struct vise_native_tracer_api_v1 {
    uint32_t size, version;
    void* ctx;
    uint32_t (VISE_CALL *is_enabled)(void*);
    void (VISE_CALL *set_enabled)(void*, uint32_t);
    void (VISE_CALL *set_flags)(void*, uint32_t unnamed_only, uint32_t trace_game,
                                uint32_t trace_mods, uint32_t deduplicate_ms);
    vise_status_t (VISE_CALL *add_allow)(void*, uint64_t);
    vise_status_t (VISE_CALL *add_block)(void*, uint64_t);
    void (VISE_CALL *clear_filters)(void*);
    void (VISE_CALL *clear_records)(void*);
    void (VISE_CALL *stats)(void*, vise_native_trace_stats_v1*);
    uint32_t (VISE_CALL *snapshot_recent)(void*, vise_native_trace_event_v1*, uint32_t);
    uint32_t (VISE_CALL *snapshot_summary)(void*, vise_native_trace_summary_v1*, uint32_t);
    vise_status_t (VISE_CALL *dump_to_file)(void*, const char* utf8_path, uint32_t format);
    /* Reads hash, source, arg_count, args and result only. */
    void (VISE_CALL *record_event)(void*, const vise_native_trace_event_v1*);
} vise_native_tracer_api_v1;

VISE_CORE_API int VISE_CALL vise_core_get_native_tracer_bridge(void* out, uint32_t size);

#ifdef __cplusplus
}

#include <atomic>
#include <filesystem>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace vise::core {

class NativeTracer {
public:
    using Event = vise_native_trace_event_v1;
    using Summary = vise_native_trace_summary_v1;
    using Names = std::unordered_map<uint64_t, std::string>;
    using HookControl = bool (*)(bool) noexcept;

    explicit NativeTracer(uint32_t capacity = 4096);
    void configure(Names names, std::filesystem::path default_file, HookControl hook);
    bool is_enabled() const noexcept { return enabled_.load(std::memory_order_relaxed); }
    bool may_record_game_call(uint64_t hash) const noexcept;
    void set_enabled(bool enabled);
    void set_flags(bool unnamed_only, bool trace_game, bool trace_mods, uint32_t deduplicate_ms);
    vise_status_t add_allow(uint64_t hash) noexcept;
    vise_status_t add_block(uint64_t hash) noexcept;
    void clear_filters();
    void clear_records();
    void record_event(const Event& event) noexcept;
    vise_native_trace_stats_v1 stats() const;
    uint32_t snapshot_recent(Event* out, uint32_t count) const;
    uint32_t snapshot_summary(Summary* out, uint32_t count) const;
    vise_status_t dump_to_file(const char* path, uint32_t format) const noexcept;
    vise_native_tracer_api_v1 bridge() noexcept;

private:
    struct Entry {
        Summary summary{};
        uint64_t last_emitted = 0;
    };
    void update_hook();
    void update_game_prefilter() noexcept;
    bool matches_filters(uint64_t hash) const;
    void copy_recent(Event* out, size_t count) const;

    std::atomic<bool> enabled_{false};
    std::atomic<bool> game_prefilter_{false};
    mutable std::mutex mutex_;
    bool unnamed_only_ = false, game_ = true, mods_ = true, active_ = false;
    HookControl hook_ = nullptr;
    uint64_t interval_us_ = 0, hits_ = 0, emitted_ = 0;
    Names names_;
    std::unordered_set<uint64_t> allow_, block_;
    std::unordered_map<uint64_t, Entry> entries_;
    std::vector<Event> ring_;
    std::filesystem::path file_ = "vise_native_trace.log";
};

#if defined(_WIN64) && defined(_MSC_VER)
bool read_native_trace_memory(const void* source, void* out, std::size_t length) noexcept;
#endif

} // namespace vise::core
#endif
