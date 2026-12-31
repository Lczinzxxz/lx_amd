#pragma once

#include <vise/native_registry.hpp>
#include <vise/story_script.hpp>
#include <vise_story.hpp>

#include <atomic>
#include <chrono>
#include <mutex>
#include <vector>

namespace vise::core {

class StoryFlow {
public:
    using Clock = std::chrono::steady_clock;

    using Log = void (*)(bool warn, const char* message);
    void install(uintptr_t image, NativeRegistry& natives, bool script_dispatch, Log log);
    [[nodiscard]] bool pending() const noexcept {
        return pending_.load(std::memory_order_acquire) || scripts_.pending();
    }
    int copy_script_api(void* out, uint32_t size) noexcept { return scripts_.copy_api(out, size); }
    // Run before the title's interpreter, on the VM and TLS block supplied by that hook.
    void tick(uintptr_t thread, uint32_t allocator_slot = 0) noexcept;
    // Like tick(), and returns true only when `thread` was positively rejected as a non-story
    // thread (vm_state == 1, root program missing story/shared/story_modes imports).
    [[nodiscard]] bool tick_probe(uintptr_t thread, uint32_t allocator_slot = 0) noexcept;
    // Sample on normal VISE ticks as well, even with no flow request pending.
    void sample_mission_flag() noexcept;
    // Synchronously toggle StopFlow (run=false) or StartFlow (run=true) on the
    // active 1.0.2.1 story VM thread and confirm IsRunning matches `run`.
    bool set_running_sync(uintptr_t thread, bool run) noexcept;

private:
    enum class Op : uint8_t { none, jump, pass };
    struct Tick;
    struct ToggleCall;
    static void resolve(void* user);
    static void run_on_story_thread(void* user);
    static void toggle_on_story_thread(void* user);
    static vise_status_t VISE_CALL run_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL active_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL status_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL save_writes_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL is_running_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL active_count_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL active_node_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL refresh_native(void* user, NativeCallContext& ctx) noexcept;
    static vise_status_t VISE_CALL pass_node_native(void* user, NativeCallContext& ctx) noexcept;

    bool read_mission_flag(bool& active) noexcept;
    bool update_mission_flag(Clock::time_point now, bool& active) noexcept;
    void update_pending() noexcept;
    void schedule_auto_refresh(Clock::time_point now) noexcept;
    void finish(story::FlowStatus result) noexcept;
    void clear_jump_tracking() noexcept;
    void expire_request(Clock::time_point now) noexcept;

    StoryScriptLauncher scripts_;
    NativeRegistry* natives_ = nullptr;
    Log log_ = nullptr;
    const char* waiting_for_ = nullptr;
    uintptr_t young_heap_ = 0;
    uintptr_t old_heap_ = 0;
    uintptr_t image_ = 0;
    uintptr_t mission_flag_ = 0;
    bool jump_supported_ = false;
    bool mission_was_active_ = false;
    bool vm_faulted_ = false;
    std::mutex mutex_;
    std::atomic<bool> pending_{false};
    Op op_ = Op::none;
    uint32_t node_ = 0;
    int32_t pass_code_ = 0;
    story::FlowStatus status_ = story::FlowStatus::idle;
    Clock::time_point deadline_{};
    Clock::time_point next_poll_{};
    Clock::time_point cooldown_until_{};
    uintptr_t controller_ = 0;
#if defined(_WIN32) || defined(__linux__)
    uint64_t jump_task_ = 0;
    uintptr_t jump_initial_context_ = 0;
    uint32_t jump_initial_active_count_ = 0;
    uint32_t jump_polls_ = 0;
    bool jump_saw_busy_ = false;
    Clock::time_point jump_started_at_{};
#endif

    bool refresh_requested_ = false;
    bool snapshot_valid_ = false;
    bool flow_running_ = false;
    Clock::time_point refresh_deadline_{};
    Clock::time_point snapshot_next_auto_refresh_{};
    uintptr_t cached_controller_ = 0;
    std::vector<uint32_t> active_nodes_{};
};

} // namespace vise::core
