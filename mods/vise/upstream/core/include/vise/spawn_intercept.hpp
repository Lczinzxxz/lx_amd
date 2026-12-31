#pragma once

// Fault-isolated NPC and vehicle spawn interception registry and C ABI bridge.
//
// Filters and declarative rules observe (kind, model_hash, x, y, z, heading)
// before a spawn is submitted to the game, and may allow, block, or substitute
// model_hash. Every callback runs inside vise::core::invoke_guarded with a
// thread-local recursion guard, wall-clock timeout quarantine, and owner-scoped
// cleanup on plugin or script unload.

#include <vise.h>

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_SPAWN_INTERCEPT_API_VERSION 1u

enum vise_spawn_kind {
    VISE_SPAWN_KIND_NONE    = 0u,
    VISE_SPAWN_KIND_PED     = 1u << 0u,
    VISE_SPAWN_KIND_VEHICLE = 1u << 1u,
    VISE_SPAWN_KIND_ANY     = VISE_SPAWN_KIND_PED | VISE_SPAWN_KIND_VEHICLE
};

enum vise_spawn_action {
    VISE_SPAWN_ACTION_ALLOW   = 0,
    VISE_SPAWN_ACTION_BLOCK   = 1,
    VISE_SPAWN_ACTION_REPLACE = 2
};

enum vise_spawn_source {
    VISE_SPAWN_SOURCE_UNKNOWN     = 0u,
    VISE_SPAWN_SOURCE_VISE_NATIVE = 1u,
    VISE_SPAWN_SOURCE_GAME_HOOK   = 2u
};

typedef struct vise_spawn_request_v1 {
    uint32_t size;                /* sizeof(vise_spawn_request_v1) */
    uint32_t kind;                /* VISE_SPAWN_KIND_PED or VISE_SPAWN_KIND_VEHICLE */
    uint32_t source;              /* VISE_SPAWN_SOURCE_* */
    uint32_t flags;               /* reserved, 0 */
    uint64_t model_hash;          /* current model hash; mutable on REPLACE */
    uint64_t original_model_hash; /* initial model hash before any filter ran */
    float x;
    float y;
    float z;
    float heading;                /* radians */
} vise_spawn_request_v1;

typedef struct vise_spawn_decision_v1 {
    uint32_t size;       /* sizeof(vise_spawn_decision_v1) */
    int32_t action;      /* VISE_SPAWN_ACTION_* */
    uint64_t model_hash; /* effective model hash (replaced or original) */
    uint32_t filters_run;
    uint32_t bypassed;   /* non-zero if disabled or skipped by recursion guard */
} vise_spawn_decision_v1;

typedef struct vise_spawn_rule_v1 {
    uint32_t size;                  /* sizeof(vise_spawn_rule_v1) */
    uint32_t kind_mask;             /* VISE_SPAWN_KIND_PED / VEHICLE / ANY */
    int32_t priority;               /* lower runs first */
    int32_t action;                 /* VISE_SPAWN_ACTION_BLOCK or REPLACE */
    const uint64_t *match_models;   /* NULL or match_count==0 matches any model */
    uint32_t match_count;
    uint32_t replace_count;
    const uint64_t *replace_models; /* required non-empty when action == REPLACE */
    float chance;                   /* 0.0f..1.0f probability */
    uint32_t flags;                 /* reserved, 0 */
} vise_spawn_rule_v1;

typedef struct vise_spawn_intercept_stats_v1 {
    uint32_t size;
    uint32_t active_filters;
    uint32_t quarantined_filters;
    uint32_t enabled;
    uint32_t game_ped_hook_active;
    uint32_t game_vehicle_hook_active;
    uint64_t ped_seen;
    uint64_t ped_blocked;
    uint64_t ped_replaced;
    uint64_t vehicle_seen;
    uint64_t vehicle_blocked;
    uint64_t vehicle_replaced;
    uint64_t filter_faults;
    uint64_t filter_timeouts;
    uint64_t recursion_skips;
} vise_spawn_intercept_stats_v1;

/* Invoked synchronously before a spawn request is submitted.
 * Return VISE_SPAWN_ACTION_ALLOW, VISE_SPAWN_ACTION_BLOCK, or
 * VISE_SPAWN_ACTION_REPLACE (after writing a non-zero request->model_hash). */
typedef int32_t (VISE_CALL *vise_spawn_filter_fn)(
    void *user,
    vise_spawn_request_v1 *request);

typedef struct vise_spawn_intercept_api_v1 {
    uint32_t size;
    uint32_t version;
    void *ctx;
    uint32_t available;

    vise_status_t (VISE_CALL *register_filter)(
        void *ctx,
        uint64_t owner_id,
        uint32_t kind_mask,
        int32_t priority,
        vise_spawn_filter_fn fn,
        void *user,
        vise_handle_t *out_handle);

    vise_status_t (VISE_CALL *register_rule)(
        void *ctx,
        uint64_t owner_id,
        const vise_spawn_rule_v1 *rule,
        vise_handle_t *out_handle);

    vise_status_t (VISE_CALL *unregister)(
        void *ctx,
        vise_handle_t handle);

    uint32_t (VISE_CALL *clear_owner)(
        void *ctx,
        uint64_t owner_id);

    vise_status_t (VISE_CALL *set_enabled)(
        void *ctx,
        int32_t enabled);

    int32_t (VISE_CALL *is_enabled)(void *ctx);

    vise_status_t (VISE_CALL *get_stats)(
        void *ctx,
        vise_spawn_intercept_stats_v1 *out_stats);

    vise_status_t (VISE_CALL *evaluate)(
        void *ctx,
        const vise_spawn_request_v1 *request,
        vise_spawn_decision_v1 *out_decision);
} vise_spawn_intercept_api_v1;

#ifdef __cplusplus
}
#endif

#ifdef __cplusplus

#include <vise/fault_guard.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string_view>
#include <vector>

namespace vise::core {

enum class SpawnKind : uint32_t {
    none    = VISE_SPAWN_KIND_NONE,
    ped     = VISE_SPAWN_KIND_PED,
    vehicle = VISE_SPAWN_KIND_VEHICLE,
    any     = VISE_SPAWN_KIND_ANY,
};

enum class SpawnAction : int32_t {
    allow   = VISE_SPAWN_ACTION_ALLOW,
    block   = VISE_SPAWN_ACTION_BLOCK,
    replace = VISE_SPAWN_ACTION_REPLACE,
};

enum class SpawnSource : uint32_t {
    unknown     = VISE_SPAWN_SOURCE_UNKNOWN,
    vise_native = VISE_SPAWN_SOURCE_VISE_NATIVE,
    game_hook   = VISE_SPAWN_SOURCE_GAME_HOOK,
};

struct SpawnRequest {
    SpawnKind kind = SpawnKind::none;
    SpawnSource source = SpawnSource::unknown;
    uint64_t model_hash = 0u;
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float heading = 0.0f;
};

struct SpawnDecision {
    SpawnAction action = SpawnAction::allow;
    uint64_t model_hash = 0u;
    uint32_t filters_run = 0u;
    bool bypassed = false;
};

class SpawnInterceptor {
public:
    static constexpr std::size_t max_filters = 64u;
    static constexpr std::size_t max_rule_models = 128u;
    static constexpr uint32_t default_filter_timeout_us = 2000u;
    static constexpr uint32_t default_timeout_strikes = 3u;
    static constexpr uint32_t default_hard_timeout_us = 10000u;

    static constexpr std::string_view ped_spawn_event_name = "vise:ped_spawn";
    static constexpr std::string_view vehicle_spawn_event_name = "vise:vehicle_spawn";

    using EventEmitFn = void (*)(void* user, std::string_view name,
                                 std::string_view payload_json) noexcept;
    using HasSubscribersFn = bool (*)(void* user) noexcept;
    using InstallGameHooksFn = void (*)(void* user) noexcept;
    using FaultCallbackFn = void (*)(void* user, uint64_t owner_id, vise_handle_t handle,
                                     const char* reason, const FaultReport& report) noexcept;

    // RAII guard to suppress nested spawn interception on the current thread
    // (for example, while VISE::_CREATE_PED invokes the underlying game handler
    // after already running SpawnInterceptor::evaluate).
    class ScopedBypass {
    public:
        ScopedBypass() noexcept;
        ~ScopedBypass() noexcept;
        ScopedBypass(const ScopedBypass&) = delete;
        ScopedBypass& operator=(const ScopedBypass&) = delete;
    };

    SpawnInterceptor() noexcept;
    SpawnInterceptor(const SpawnInterceptor&) = delete;
    SpawnInterceptor& operator=(const SpawnInterceptor&) = delete;

    // Register a C callback filter. Lower priority executes earlier.
    vise_status_t register_filter(uint64_t owner_id,
                                  uint32_t kind_mask,
                                  int32_t priority,
                                  vise_spawn_filter_fn fn,
                                  void* user,
                                  vise_handle_t& out_handle) noexcept;

    // Register a declarative C++ rule (blocklist, exact replacer, or pool
    // randomizer). Evaluated without touching any script VM, so it is safe on
    // any game thread.
    vise_status_t register_rule(uint64_t owner_id,
                                const vise_spawn_rule_v1& rule,
                                vise_handle_t& out_handle) noexcept;

    vise_status_t unregister(vise_handle_t handle) noexcept;
    uint32_t clear_owner(uint64_t owner_id) noexcept;
    void clear_all() noexcept;

    void set_enabled(bool enabled) noexcept;
    bool enabled() const noexcept;
    bool should_intercept_game_spawn() const noexcept;

    // Called once, under mutex_, when an enabled registration first needs game hooks.
    // The installer can publish hook status through the atomic setters below.
    void set_game_hook_installer(InstallGameHooksFn install, void* user) noexcept;
    void set_game_hooks_active(bool ped_hook_active, bool vehicle_hook_active) noexcept;
    void set_ped_game_hook_active(bool active) noexcept;
    void set_vehicle_game_hook_active(bool active) noexcept;

    // Configure timeout quarantine thresholds (0 disables timeout quarantine).
    void set_timeout_policy(uint32_t soft_timeout_us,
                            uint32_t hard_timeout_us,
                            uint32_t strike_limit) noexcept;

    // Optional deterministic PRNG seed for tests (0 uses a non-zero default seed).
    void set_rng_seed(uint64_t seed) noexcept;

    // Optional event bus hook for emitting "vise:ped_spawn" / "vise:vehicle_spawn".
    void set_event_sink(EventEmitFn emit_fn,
                        HasSubscribersFn has_subscribers_fn,
                        void* user) noexcept;

    // Optional logger callback invoked when a filter faults or times out.
    void set_fault_callback(FaultCallbackFn cb, void* user) noexcept;

    // Evaluate all matching filters in priority order, quarantine any faulting
    // or slow filter, update counters, and emit the structured spawn event.
    SpawnDecision evaluate(const SpawnRequest& request) noexcept;

    vise_spawn_intercept_stats_v1 stats() const noexcept;

    // Returns a stable C ABI vtable pointing at this SpawnInterceptor instance.
    const vise_spawn_intercept_api_v1* api() noexcept;

private:
    struct FilterSlot {
        bool occupied = false;
        bool quarantined = false;
        bool is_rule = false;
        uint32_t generation = 0u;
        uint64_t sequence = 0u;
        uint64_t owner_id = 0u;
        uint32_t kind_mask = 0u;
        int32_t priority = 0;
        uint32_t timeout_strikes = 0u;
        vise_spawn_filter_fn fn = nullptr;
        void* user = nullptr;
        // Declarative rule payload (used when is_rule == true).
        int32_t rule_action = VISE_SPAWN_ACTION_ALLOW;
        float rule_chance = 1.0f;
        std::vector<uint64_t> match_models;
        std::vector<uint64_t> replace_models;
    };

    struct ActiveCandidate {
        vise_handle_t handle{};
        uint64_t sequence = 0u;
        uint64_t owner_id = 0u;
        int32_t priority = 0;
        bool is_rule = false;
        vise_spawn_filter_fn fn = nullptr;
        void* user = nullptr;
        int32_t rule_action = VISE_SPAWN_ACTION_ALLOW;
        float rule_chance = 1.0f;
        std::vector<uint64_t> match_models;
        std::vector<uint64_t> replace_models;
    };

    uint64_t next_random_u64() noexcept;
    void activate_registration_locked() noexcept;
    void install_game_hooks_locked() noexcept;
    void quarantine_slot(vise_handle_t handle, const char* reason,
                         const FaultReport& report) noexcept;
    void emit_spawn_event(const SpawnRequest& request,
                          const SpawnDecision& decision) noexcept;

    static vise_status_t VISE_CALL api_register_filter(
        void* ctx, uint64_t owner_id, uint32_t kind_mask, int32_t priority,
        vise_spawn_filter_fn fn, void* user, vise_handle_t* out_handle) noexcept;
    static vise_status_t VISE_CALL api_register_rule(
        void* ctx, uint64_t owner_id, const vise_spawn_rule_v1* rule,
        vise_handle_t* out_handle) noexcept;
    static vise_status_t VISE_CALL api_unregister(
        void* ctx, vise_handle_t handle) noexcept;
    static uint32_t VISE_CALL api_clear_owner(
        void* ctx, uint64_t owner_id) noexcept;
    static vise_status_t VISE_CALL api_set_enabled(
        void* ctx, int32_t enabled) noexcept;
    static int32_t VISE_CALL api_is_enabled(void* ctx) noexcept;
    static vise_status_t VISE_CALL api_get_stats(
        void* ctx, vise_spawn_intercept_stats_v1* out_stats) noexcept;
    static vise_status_t VISE_CALL api_evaluate(
        void* ctx, const vise_spawn_request_v1* request,
        vise_spawn_decision_v1* out_decision) noexcept;

    mutable std::mutex mutex_;
    std::array<FilterSlot, max_filters> slots_{};
    uint64_t next_sequence_ = 1u;

    bool enable_overridden_ = false;
    InstallGameHooksFn install_game_hooks_ = nullptr;
    void* install_game_hooks_user_ = nullptr;
    std::atomic<bool> enabled_{false};
    std::atomic<uint32_t> active_filters_{0u};
    std::atomic<bool> game_ped_hook_active_{false};
    std::atomic<bool> game_vehicle_hook_active_{false};
    std::atomic<uint32_t> soft_timeout_us_{default_filter_timeout_us};
    std::atomic<uint32_t> hard_timeout_us_{default_hard_timeout_us};
    std::atomic<uint32_t> strike_limit_{default_timeout_strikes};

    std::atomic<uint64_t> rng_state_{0x9E3779B97F4A7C15ull};

    std::atomic<uint64_t> ped_seen_{0u};
    std::atomic<uint64_t> ped_blocked_{0u};
    std::atomic<uint64_t> ped_replaced_{0u};
    std::atomic<uint64_t> vehicle_seen_{0u};
    std::atomic<uint64_t> vehicle_blocked_{0u};
    std::atomic<uint64_t> vehicle_replaced_{0u};
    std::atomic<uint64_t> filter_faults_{0u};
    std::atomic<uint64_t> filter_timeouts_{0u};
    std::atomic<uint64_t> recursion_skips_{0u};

    EventEmitFn event_emit_ = nullptr;
    HasSubscribersFn has_subscribers_ = nullptr;
    void* event_user_ = nullptr;

    FaultCallbackFn fault_cb_ = nullptr;
    void* fault_user_ = nullptr;

    vise_spawn_intercept_api_v1 api_table_{};
};

} // namespace vise::core

#endif
