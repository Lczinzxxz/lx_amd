#include <vise/spawn_intercept.hpp>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>

namespace vise::core {
namespace {

thread_local uint32_t tl_bypass_depth = 0u;

struct FilterInvokeCtx {
    vise_spawn_filter_fn fn = nullptr;
    void* user = nullptr;
    vise_spawn_request_v1* request = nullptr;
    int32_t action = VISE_SPAWN_ACTION_ALLOW;
    bool threw_cpp = false;
};

void filter_invoke_thunk(void* raw)
{
    auto& ctx = *static_cast<FilterInvokeCtx*>(raw);
    try {
        ctx.action = ctx.fn(ctx.user, ctx.request);
    } catch (...) {
        ctx.threw_cpp = true;
    }
}

const char* kind_name(SpawnKind kind) noexcept
{
    switch (kind) {
    case SpawnKind::ped:
        return "ped";
    case SpawnKind::vehicle:
        return "vehicle";
    default:
        return "unknown";
    }
}

const char* source_name(SpawnSource source) noexcept
{
    switch (source) {
    case SpawnSource::vise_native:
        return "vise_native";
    case SpawnSource::game_hook:
        return "game_hook";
    default:
        return "unknown";
    }
}

const char* action_name(SpawnAction action) noexcept
{
    switch (action) {
    case SpawnAction::block:
        return "block";
    case SpawnAction::replace:
        return "replace";
    case SpawnAction::allow:
    default:
        return "allow";
    }
}

float sanitize_float(float v) noexcept
{
    return std::isfinite(v) ? v : 0.0f;
}

bool valid_kind_mask(uint32_t mask) noexcept
{
    return mask != 0u && (mask & ~static_cast<uint32_t>(VISE_SPAWN_KIND_ANY)) == 0u;
}

bool valid_single_kind(SpawnKind kind) noexcept
{
    return kind == SpawnKind::ped || kind == SpawnKind::vehicle;
}

} // namespace

SpawnInterceptor::ScopedBypass::ScopedBypass() noexcept
{
    ++tl_bypass_depth;
}

SpawnInterceptor::ScopedBypass::~ScopedBypass() noexcept
{
    if (tl_bypass_depth > 0u)
        --tl_bypass_depth;
}

SpawnInterceptor::SpawnInterceptor() noexcept
{
    api_table_.size = static_cast<uint32_t>(sizeof(vise_spawn_intercept_api_v1));
    api_table_.version = VISE_SPAWN_INTERCEPT_API_VERSION;
    api_table_.ctx = this;
    api_table_.available = 1u;
    api_table_.register_filter = &SpawnInterceptor::api_register_filter;
    api_table_.register_rule = &SpawnInterceptor::api_register_rule;
    api_table_.unregister = &SpawnInterceptor::api_unregister;
    api_table_.clear_owner = &SpawnInterceptor::api_clear_owner;
    api_table_.set_enabled = &SpawnInterceptor::api_set_enabled;
    api_table_.is_enabled = &SpawnInterceptor::api_is_enabled;
    api_table_.get_stats = &SpawnInterceptor::api_get_stats;
    api_table_.evaluate = &SpawnInterceptor::api_evaluate;
}

vise_status_t SpawnInterceptor::register_filter(uint64_t owner_id,
                                                uint32_t kind_mask,
                                                int32_t priority,
                                                vise_spawn_filter_fn fn,
                                                void* user,
                                                vise_handle_t& out_handle) noexcept
{
    out_handle = {};
    if (!fn || !valid_kind_mask(kind_mask))
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    for (std::size_t i = 0u; i < slots_.size(); ++i) {
        auto& slot = slots_[i];
        if (slot.occupied)
            continue;
        slot.generation = slot.generation + 1u;
        if (slot.generation == 0u)
            slot.generation = 1u;
        slot.occupied = true;
        slot.quarantined = false;
        slot.is_rule = false;
        slot.sequence = next_sequence_++;
        slot.owner_id = owner_id;
        slot.kind_mask = kind_mask;
        slot.priority = priority;
        slot.timeout_strikes = 0u;
        slot.fn = fn;
        slot.user = user;
        slot.rule_action = VISE_SPAWN_ACTION_ALLOW;
        slot.rule_chance = 1.0f;
        slot.match_models.clear();
        slot.replace_models.clear();
        out_handle.id = static_cast<uint32_t>(i + 1u);
        out_handle.generation = slot.generation;
        activate_registration_locked();
        return VISE_OK;
    }
    return VISE_ERR_OUT_OF_MEMORY;
}

vise_status_t SpawnInterceptor::register_rule(uint64_t owner_id,
                                              const vise_spawn_rule_v1& rule,
                                              vise_handle_t& out_handle) noexcept
{
    out_handle = {};
    if (rule.size < sizeof(vise_spawn_rule_v1))
        return VISE_ERR_INVALID_ARG;
    if (!valid_kind_mask(rule.kind_mask))
        return VISE_ERR_INVALID_ARG;
    if (rule.action != VISE_SPAWN_ACTION_BLOCK && rule.action != VISE_SPAWN_ACTION_REPLACE)
        return VISE_ERR_INVALID_ARG;
    if (rule.match_count > max_rule_models || rule.replace_count > max_rule_models)
        return VISE_ERR_INVALID_ARG;
    if (rule.match_count > 0u && !rule.match_models)
        return VISE_ERR_INVALID_ARG;
    if (rule.action == VISE_SPAWN_ACTION_REPLACE) {
        if (rule.replace_count == 0u || !rule.replace_models)
            return VISE_ERR_INVALID_ARG;
        for (uint32_t i = 0u; i < rule.replace_count; ++i) {
            if (rule.replace_models[i] == 0u)
                return VISE_ERR_INVALID_ARG;
        }
    }
    if (!std::isfinite(rule.chance))
        return VISE_ERR_INVALID_ARG;

    try {
        std::vector<uint64_t> match_copy;
        if (rule.match_count > 0u) {
            match_copy.assign(rule.match_models, rule.match_models + rule.match_count);
        }
        std::vector<uint64_t> replace_copy;
        if (rule.action == VISE_SPAWN_ACTION_REPLACE) {
            replace_copy.assign(rule.replace_models, rule.replace_models + rule.replace_count);
        }

        std::lock_guard<std::mutex> lock(mutex_);
        for (std::size_t i = 0u; i < slots_.size(); ++i) {
            auto& slot = slots_[i];
            if (slot.occupied)
                continue;
            slot.generation = slot.generation + 1u;
            if (slot.generation == 0u)
                slot.generation = 1u;
            slot.occupied = true;
            slot.quarantined = false;
            slot.is_rule = true;
            slot.sequence = next_sequence_++;
            slot.owner_id = owner_id;
            slot.kind_mask = rule.kind_mask;
            slot.priority = rule.priority;
            slot.timeout_strikes = 0u;
            slot.fn = nullptr;
            slot.user = nullptr;
            slot.rule_action = rule.action;
            slot.rule_chance = std::clamp(rule.chance, 0.0f, 1.0f);
            slot.match_models = std::move(match_copy);
            slot.replace_models = std::move(replace_copy);
            out_handle.id = static_cast<uint32_t>(i + 1u);
            out_handle.generation = slot.generation;
            activate_registration_locked();
            return VISE_OK;
        }
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
}

vise_status_t SpawnInterceptor::unregister(vise_handle_t handle) noexcept
{
    if (handle.id == 0u || handle.id > slots_.size())
        return VISE_ERR_NOT_FOUND;
    std::lock_guard<std::mutex> lock(mutex_);
    auto& slot = slots_[handle.id - 1u];
    if (!slot.occupied || slot.generation != handle.generation)
        return VISE_ERR_NOT_FOUND;
    if (!slot.quarantined)
        active_filters_.fetch_sub(1u, std::memory_order_release);
    slot.occupied = false;
    slot.quarantined = false;
    slot.is_rule = false;
    slot.fn = nullptr;
    slot.user = nullptr;
    slot.match_models.clear();
    slot.replace_models.clear();
    return VISE_OK;
}

uint32_t SpawnInterceptor::clear_owner(uint64_t owner_id) noexcept
{
    uint32_t removed = 0u;
    std::lock_guard<std::mutex> lock(mutex_);
    for (auto& slot : slots_) {
        if (!slot.occupied || slot.owner_id != owner_id)
            continue;
        if (!slot.quarantined)
            active_filters_.fetch_sub(1u, std::memory_order_release);
        slot.occupied = false;
        slot.quarantined = false;
        slot.is_rule = false;
        slot.fn = nullptr;
        slot.user = nullptr;
        slot.match_models.clear();
        slot.replace_models.clear();
        ++removed;
    }
    return removed;
}

void SpawnInterceptor::clear_all() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    active_filters_.store(0u, std::memory_order_release);
    for (auto& slot : slots_) {
        slot.occupied = false;
        slot.quarantined = false;
        slot.is_rule = false;
        slot.fn = nullptr;
        slot.user = nullptr;
        slot.match_models.clear();
        slot.replace_models.clear();
    }
}

void SpawnInterceptor::set_enabled(bool enabled) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    enable_overridden_ = true;
    if (enabled && active_filters_.load(std::memory_order_relaxed) != 0u)
        install_game_hooks_locked();
    enabled_.store(enabled, std::memory_order_release);
}

bool SpawnInterceptor::enabled() const noexcept
{
    return enabled_.load(std::memory_order_acquire);
}

bool SpawnInterceptor::should_intercept_game_spawn() const noexcept
{
    return active_filters_.load(std::memory_order_acquire) != 0u && enabled();
}

void SpawnInterceptor::set_game_hook_installer(InstallGameHooksFn install, void* user) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    install_game_hooks_ = install;
    install_game_hooks_user_ = user;
    if (should_intercept_game_spawn())
        install_game_hooks_locked();
}

void SpawnInterceptor::activate_registration_locked() noexcept
{
    const bool enable = !enable_overridden_ || enabled();
    if (enable) {
        install_game_hooks_locked();
        enabled_.store(true, std::memory_order_release);
    }
    active_filters_.fetch_add(1u, std::memory_order_release);
}

void SpawnInterceptor::install_game_hooks_locked() noexcept
{
    if (const auto install = install_game_hooks_) {
        install_game_hooks_ = nullptr;
        install(install_game_hooks_user_);
    }
}

void SpawnInterceptor::set_game_hooks_active(bool ped_hook_active,
                                             bool vehicle_hook_active) noexcept
{
    set_ped_game_hook_active(ped_hook_active);
    set_vehicle_game_hook_active(vehicle_hook_active);
}

void SpawnInterceptor::set_ped_game_hook_active(bool active) noexcept
{
    game_ped_hook_active_.store(active, std::memory_order_release);
}

void SpawnInterceptor::set_vehicle_game_hook_active(bool active) noexcept
{
    game_vehicle_hook_active_.store(active, std::memory_order_release);
}

void SpawnInterceptor::set_timeout_policy(uint32_t soft_timeout_us,
                                          uint32_t hard_timeout_us,
                                          uint32_t strike_limit) noexcept
{
    soft_timeout_us_.store(soft_timeout_us, std::memory_order_release);
    hard_timeout_us_.store(hard_timeout_us, std::memory_order_release);
    strike_limit_.store(strike_limit == 0u ? 1u : strike_limit, std::memory_order_release);
}

void SpawnInterceptor::set_rng_seed(uint64_t seed) noexcept
{
    rng_state_.store(seed != 0u ? seed : 0x9E3779B97F4A7C15ull, std::memory_order_release);
}

void SpawnInterceptor::set_event_sink(EventEmitFn emit_fn,
                                      HasSubscribersFn has_subscribers_fn,
                                      void* user) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    event_emit_ = emit_fn;
    has_subscribers_ = has_subscribers_fn;
    event_user_ = user;
}

void SpawnInterceptor::set_fault_callback(FaultCallbackFn cb, void* user) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    fault_cb_ = cb;
    fault_user_ = user;
}

uint64_t SpawnInterceptor::next_random_u64() noexcept
{
    // Lock-free xorshift64* CAS loop.
    uint64_t cur = rng_state_.load(std::memory_order_relaxed);
    for (;;) {
        uint64_t x = cur != 0u ? cur : 0x9E3779B97F4A7C15ull;
        x ^= x >> 12u;
        x ^= x << 25u;
        x ^= x >> 27u;
        if (rng_state_.compare_exchange_weak(cur, x, std::memory_order_relaxed))
            return x * 0x2545F4914F6CDD1Dull;
    }
}

void SpawnInterceptor::quarantine_slot(vise_handle_t handle, const char* reason,
                                       const FaultReport& report) noexcept
{
    FaultCallbackFn cb = nullptr;
    void* cb_user = nullptr;
    uint64_t owner_id = 0u;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (handle.id > 0u && handle.id <= slots_.size()) {
            auto& slot = slots_[handle.id - 1u];
            if (slot.occupied && slot.generation == handle.generation) {
                if (!slot.quarantined)
                    active_filters_.fetch_sub(1u, std::memory_order_release);
                slot.quarantined = true;
                owner_id = slot.owner_id;
            }
        }
        cb = fault_cb_;
        cb_user = fault_user_;
    }
    if (cb)
        cb(cb_user, owner_id, handle, reason, report);
}

void SpawnInterceptor::emit_spawn_event(const SpawnRequest& request,
                                        const SpawnDecision& decision) noexcept
{
    EventEmitFn emit_fn = nullptr;
    HasSubscribersFn has_subs = nullptr;
    void* user = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        emit_fn = event_emit_;
        has_subs = has_subscribers_;
        user = event_user_;
    }
    if (!emit_fn)
        return;
    if (has_subs && !has_subs(user))
        return;

    const std::string_view event_name =
        request.kind == SpawnKind::ped ? ped_spawn_event_name : vehicle_spawn_event_name;

    char buf[384]{};
    const int n = std::snprintf(
        buf, sizeof(buf),
        "{\"kind\":\"%s\",\"source\":\"%s\",\"action\":\"%s\","
        "\"model\":\"0x%016llX\",\"original_model\":\"0x%016llX\","
        "\"x\":%.4f,\"y\":%.4f,\"z\":%.4f,\"heading\":%.4f}",
        kind_name(request.kind),
        source_name(request.source),
        action_name(decision.action),
        static_cast<unsigned long long>(decision.model_hash),
        static_cast<unsigned long long>(request.model_hash),
        static_cast<double>(sanitize_float(request.x)),
        static_cast<double>(sanitize_float(request.y)),
        static_cast<double>(sanitize_float(request.z)),
        static_cast<double>(sanitize_float(request.heading)));
    if (n <= 0 || static_cast<std::size_t>(n) >= sizeof(buf))
        return;

    emit_fn(user, event_name, std::string_view(buf, static_cast<std::size_t>(n)));
}

SpawnDecision SpawnInterceptor::evaluate(const SpawnRequest& request) noexcept
{
    SpawnDecision decision{};
    decision.action = SpawnAction::allow;
    decision.model_hash = request.model_hash;

    if (!valid_single_kind(request.kind) || request.model_hash == 0u)
        return decision;

    const bool game_spawn = request.source == SpawnSource::game_hook;
    if (!(game_spawn ? should_intercept_game_spawn() : enabled())) {
        decision.bypassed = true;
        return decision;
    }

    if (tl_bypass_depth > 0u) {
        recursion_skips_.fetch_add(1u, std::memory_order_relaxed);
        decision.bypassed = true;
        return decision;
    }

    ScopedBypass recursion_guard;

    // Snapshot matching non-quarantined filters under lock, then run unlocked so
    // filters cannot deadlock if they inspect stats or unregister handles.
    std::vector<ActiveCandidate> candidates;
    try {
        const uint32_t kind_bit = static_cast<uint32_t>(request.kind);
        std::lock_guard<std::mutex> lock(mutex_);
        // A registration can disappear between the detour's fast path and this lock.
        if (game_spawn && !should_intercept_game_spawn()) {
            decision.bypassed = true;
            return decision;
        }
        if (request.kind == SpawnKind::ped)
            ped_seen_.fetch_add(1u, std::memory_order_relaxed);
        else
            vehicle_seen_.fetch_add(1u, std::memory_order_relaxed);
        for (std::size_t i = 0u; i < slots_.size(); ++i) {
            const auto& slot = slots_[i];
            if (!slot.occupied || slot.quarantined)
                continue;
            if ((slot.kind_mask & kind_bit) == 0u)
                continue;
            ActiveCandidate c{};
            c.handle.id = static_cast<uint32_t>(i + 1u);
            c.handle.generation = slot.generation;
            c.sequence = slot.sequence;
            c.owner_id = slot.owner_id;
            c.priority = slot.priority;
            c.is_rule = slot.is_rule;
            c.fn = slot.fn;
            c.user = slot.user;
            c.rule_action = slot.rule_action;
            c.rule_chance = slot.rule_chance;
            if (slot.is_rule) {
                c.match_models = slot.match_models;
                c.replace_models = slot.replace_models;
            }
            candidates.push_back(std::move(c));
        }
    } catch (...) {
        // Allocation failure falls open safely.
        emit_spawn_event(request, decision);
        return decision;
    }

    std::sort(candidates.begin(), candidates.end(),
              [](const ActiveCandidate& a, const ActiveCandidate& b) noexcept {
                  if (a.priority != b.priority)
                      return a.priority < b.priority;
                  return a.sequence < b.sequence;
              });

    vise_spawn_request_v1 wire{};
    wire.size = static_cast<uint32_t>(sizeof(vise_spawn_request_v1));
    wire.kind = static_cast<uint32_t>(request.kind);
    wire.source = static_cast<uint32_t>(request.source);
    wire.flags = 0u;
    wire.model_hash = request.model_hash;
    wire.original_model_hash = request.model_hash;
    wire.x = sanitize_float(request.x);
    wire.y = sanitize_float(request.y);
    wire.z = sanitize_float(request.z);
    wire.heading = sanitize_float(request.heading);

    const uint32_t soft_us = soft_timeout_us_.load(std::memory_order_acquire);
    const uint32_t hard_us = hard_timeout_us_.load(std::memory_order_acquire);
    const uint32_t strikes_max = strike_limit_.load(std::memory_order_acquire);

    bool any_replaced = false;

    for (const auto& c : candidates) {
        ++decision.filters_run;

        if (c.is_rule) {
            if (!c.match_models.empty()) {
                const bool matched =
                    std::find(c.match_models.begin(), c.match_models.end(), wire.model_hash) !=
                    c.match_models.end();
                if (!matched)
                    continue;
            }
            if (c.rule_chance <= 0.0f)
                continue;
            if (c.rule_chance < 1.0f) {
                // Uniform double in [0, 1) from upper 53 bits.
                const double u =
                    static_cast<double>(next_random_u64() >> 11u) * (1.0 / 9007199254740992.0);
                if (u >= static_cast<double>(c.rule_chance))
                    continue;
            }
            if (c.rule_action == VISE_SPAWN_ACTION_BLOCK) {
                decision.action = SpawnAction::block;
                decision.model_hash = wire.model_hash;
                break;
            }
            if (c.rule_action == VISE_SPAWN_ACTION_REPLACE && !c.replace_models.empty()) {
                const std::size_t idx =
                    c.replace_models.size() == 1u
                        ? 0u
                        : static_cast<std::size_t>(next_random_u64() % c.replace_models.size());
                const uint64_t next_model = c.replace_models[idx];
                if (next_model != 0u) {
                    wire.model_hash = next_model;
                    decision.model_hash = next_model;
                    any_replaced = true;
                }
            }
            continue;
        }

        if (!c.fn)
            continue;

        const uint64_t prev_model = wire.model_hash;
        FilterInvokeCtx invoke_ctx{};
        invoke_ctx.fn = c.fn;
        invoke_ctx.user = c.user;
        invoke_ctx.request = &wire;

        const auto t0 = std::chrono::steady_clock::now();
        const FaultReport report = invoke_guarded(&filter_invoke_thunk, &invoke_ctx);
        const auto elapsed_us = std::chrono::duration_cast<std::chrono::microseconds>(
                                    std::chrono::steady_clock::now() - t0)
                                    .count();

        if (report.faulted || invoke_ctx.threw_cpp) {
            wire.model_hash = prev_model;
            filter_faults_.fetch_add(1u, std::memory_order_relaxed);
            quarantine_slot(c.handle, report.faulted ? "hardware_fault" : "cpp_exception", report);
            continue;
        }

        if (hard_us > 0u && elapsed_us >= static_cast<long long>(hard_us)) {
            filter_timeouts_.fetch_add(1u, std::memory_order_relaxed);
            quarantine_slot(c.handle, "hard_timeout", FaultReport{});
        } else if (soft_us > 0u && elapsed_us >= static_cast<long long>(soft_us)) {
            filter_timeouts_.fetch_add(1u, std::memory_order_relaxed);
            bool hit_limit = false;
            {
                std::lock_guard<std::mutex> lock(mutex_);
                if (c.handle.id > 0u && c.handle.id <= slots_.size()) {
                    auto& slot = slots_[c.handle.id - 1u];
                    if (slot.occupied && slot.generation == c.handle.generation) {
                        slot.timeout_strikes += 1u;
                        hit_limit = (slot.timeout_strikes >= strikes_max);
                    }
                }
            }
            if (hit_limit)
                quarantine_slot(c.handle, "timeout_strikes", FaultReport{});
        }

        if (invoke_ctx.action == VISE_SPAWN_ACTION_BLOCK) {
            decision.action = SpawnAction::block;
            decision.model_hash = prev_model;
            break;
        }
        if (invoke_ctx.action == VISE_SPAWN_ACTION_REPLACE) {
            if (wire.model_hash != 0u) {
                decision.model_hash = wire.model_hash;
                any_replaced = true;
            } else {
                // Reject invalid zero replacement hash; preserve previous model.
                wire.model_hash = prev_model;
            }
        } else {
            // ALLOW must not silently mutate model_hash.
            wire.model_hash = prev_model;
        }
    }

    if (decision.action != SpawnAction::block && any_replaced &&
        decision.model_hash != request.model_hash) {
        decision.action = SpawnAction::replace;
    }

    if (request.kind == SpawnKind::ped) {
        if (decision.action == SpawnAction::block)
            ped_blocked_.fetch_add(1u, std::memory_order_relaxed);
        else if (decision.action == SpawnAction::replace)
            ped_replaced_.fetch_add(1u, std::memory_order_relaxed);
    } else {
        if (decision.action == SpawnAction::block)
            vehicle_blocked_.fetch_add(1u, std::memory_order_relaxed);
        else if (decision.action == SpawnAction::replace)
            vehicle_replaced_.fetch_add(1u, std::memory_order_relaxed);
    }

    emit_spawn_event(request, decision);
    return decision;
}

vise_spawn_intercept_stats_v1 SpawnInterceptor::stats() const noexcept
{
    vise_spawn_intercept_stats_v1 s{};
    s.size = static_cast<uint32_t>(sizeof(vise_spawn_intercept_stats_v1));
    {
        std::lock_guard<std::mutex> lock(mutex_);
        for (const auto& slot : slots_) {
            if (!slot.occupied)
                continue;
            if (slot.quarantined)
                ++s.quarantined_filters;
            else
                ++s.active_filters;
        }
    }
    s.enabled = enabled_.load(std::memory_order_acquire) ? 1u : 0u;
    s.game_ped_hook_active = game_ped_hook_active_.load(std::memory_order_acquire) ? 1u : 0u;
    s.game_vehicle_hook_active =
        game_vehicle_hook_active_.load(std::memory_order_acquire) ? 1u : 0u;
    s.ped_seen = ped_seen_.load(std::memory_order_relaxed);
    s.ped_blocked = ped_blocked_.load(std::memory_order_relaxed);
    s.ped_replaced = ped_replaced_.load(std::memory_order_relaxed);
    s.vehicle_seen = vehicle_seen_.load(std::memory_order_relaxed);
    s.vehicle_blocked = vehicle_blocked_.load(std::memory_order_relaxed);
    s.vehicle_replaced = vehicle_replaced_.load(std::memory_order_relaxed);
    s.filter_faults = filter_faults_.load(std::memory_order_relaxed);
    s.filter_timeouts = filter_timeouts_.load(std::memory_order_relaxed);
    s.recursion_skips = recursion_skips_.load(std::memory_order_relaxed);
    return s;
}

const vise_spawn_intercept_api_v1* SpawnInterceptor::api() noexcept
{
    return &api_table_;
}

vise_status_t VISE_CALL SpawnInterceptor::api_register_filter(
    void* ctx, uint64_t owner_id, uint32_t kind_mask, int32_t priority,
    vise_spawn_filter_fn fn, void* user, vise_handle_t* out_handle) noexcept
{
    if (!ctx || !out_handle)
        return VISE_ERR_INVALID_ARG;
    return static_cast<SpawnInterceptor*>(ctx)->register_filter(
        owner_id, kind_mask, priority, fn, user, *out_handle);
}

vise_status_t VISE_CALL SpawnInterceptor::api_register_rule(
    void* ctx, uint64_t owner_id, const vise_spawn_rule_v1* rule,
    vise_handle_t* out_handle) noexcept
{
    if (!ctx || !rule || !out_handle)
        return VISE_ERR_INVALID_ARG;
    return static_cast<SpawnInterceptor*>(ctx)->register_rule(owner_id, *rule, *out_handle);
}

vise_status_t VISE_CALL SpawnInterceptor::api_unregister(
    void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    return static_cast<SpawnInterceptor*>(ctx)->unregister(handle);
}

uint32_t VISE_CALL SpawnInterceptor::api_clear_owner(void* ctx, uint64_t owner_id) noexcept
{
    if (!ctx)
        return 0u;
    return static_cast<SpawnInterceptor*>(ctx)->clear_owner(owner_id);
}

vise_status_t VISE_CALL SpawnInterceptor::api_set_enabled(void* ctx, int32_t enabled) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    static_cast<SpawnInterceptor*>(ctx)->set_enabled(enabled != 0);
    return VISE_OK;
}

int32_t VISE_CALL SpawnInterceptor::api_is_enabled(void* ctx) noexcept
{
    if (!ctx)
        return 0;
    return static_cast<SpawnInterceptor*>(ctx)->enabled() ? 1 : 0;
}

vise_status_t VISE_CALL SpawnInterceptor::api_get_stats(
    void* ctx, vise_spawn_intercept_stats_v1* out_stats) noexcept
{
    if (!ctx || !out_stats || out_stats->size < sizeof(vise_spawn_intercept_stats_v1))
        return VISE_ERR_INVALID_ARG;
    *out_stats = static_cast<SpawnInterceptor*>(ctx)->stats();
    return VISE_OK;
}

vise_status_t VISE_CALL SpawnInterceptor::api_evaluate(
    void* ctx, const vise_spawn_request_v1* request,
    vise_spawn_decision_v1* out_decision) noexcept
{
    if (!ctx || !request || !out_decision ||
        request->size < sizeof(vise_spawn_request_v1) ||
        out_decision->size < sizeof(vise_spawn_decision_v1)) {
        return VISE_ERR_INVALID_ARG;
    }
    SpawnRequest req{};
    req.kind = static_cast<SpawnKind>(request->kind);
    req.source = static_cast<SpawnSource>(request->source);
    req.model_hash = request->model_hash;
    req.x = request->x;
    req.y = request->y;
    req.z = request->z;
    req.heading = request->heading;
    const SpawnDecision decision = static_cast<SpawnInterceptor*>(ctx)->evaluate(req);
    out_decision->size = static_cast<uint32_t>(sizeof(vise_spawn_decision_v1));
    out_decision->action = static_cast<int32_t>(decision.action);
    out_decision->model_hash = decision.model_hash;
    out_decision->filters_run = decision.filters_run;
    out_decision->bypassed = decision.bypassed ? 1u : 0u;
    return VISE_OK;
}

} // namespace vise::core
