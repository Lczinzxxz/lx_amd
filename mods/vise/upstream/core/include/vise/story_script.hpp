#pragma once

#include <vise/game_call.hpp>
#include <vise/script_program_1021.hpp>

#include <array>
#include <atomic>
#include <chrono>
#include <mutex>
#include <span>

namespace vise::core {

enum class StoryArgKind { reference, value };

constexpr StoryArgKind story_arg_kind(uint32_t flags_6c) noexcept
{
    return (flags_6c & 0x1Cu) ? StoryArgKind::value : StoryArgKind::reference;
}

constexpr uint32_t story_payload_qwords(uint16_t size_70) noexcept
{
    return (size_70 + 7u) / 8u;
}

// Packet assembled by 0x03DDF4F0. The native, not the caller, owns buffer.
struct StoryLaunchPacket {
    uint32_t zero, padding;
    uint64_t third, buffer, qwords;
};
static_assert(sizeof(StoryLaunchPacket) == 32);
static_assert(offsetof(StoryLaunchPacket, third) == 8);
static_assert(offsetof(StoryLaunchPacket, buffer) == 16);
static_assert(offsetof(StoryLaunchPacket, qwords) == 24);

enum class StoryLaunchDecision { allow, need_descriptor, size_mismatch, invalid_type };

constexpr StoryLaunchDecision story_launch_allowed(uint32_t argc, bool object_present,
    uint32_t flags_6c, size_t payload_len, uint16_t type_size) noexcept
{
    using enum StoryLaunchDecision;
    if (!argc)
        return object_present ? invalid_type : payload_len ? size_mismatch : allow;
    if (!object_present)
        return need_descriptor;
    if (argc != 1 || (flags_6c & 0x80000000u))
        return invalid_type;
    if (payload_len > type_size ||
        (story_arg_kind(flags_6c) == StoryArgKind::value && payload_len != type_size))
        return size_mismatch;
    return allow;
}

struct StoryTypeRecord {
    uintptr_t address{};
    vise_story_type_v1 info{};
    StoryArgKind arg_kind{};
};

StoryTypeRecord story_type_at(ScriptProgramView program, uint32_t index) noexcept;
StoryTypeRecord find_type_by_hash(ScriptProgramView program, uint64_t hash) noexcept;
uint32_t list_story_types(ScriptProgramView program, std::span<vise_story_type_v1> out) noexcept;
bool story_plain_slots(std::span<const uint8_t> fields, size_t length) noexcept;
bool story_heap_contains(uintptr_t object, size_t size, uintptr_t young, uintptr_t old) noexcept;

class NativeRegistry;

class StoryScriptLauncher {
public:
    using NewObject = void (VISE_GAME_CALL *)(uintptr_t*, uintptr_t);
    void install(uintptr_t image, NativeRegistry& natives, NewObject allocator) noexcept;
    int copy_api(void* out, uint32_t size) noexcept;
    bool pending() const noexcept { return pending_.load(std::memory_order_acquire); }
    void tick(uintptr_t thread, uintptr_t tls) noexcept;
    void expire() noexcept;

private:
    using Clock = std::chrono::steady_clock;
    struct Request {
        vise_story_launch_v1 options{};
        vise_story_type_v1 type{};
        uint32_t length{};
        std::array<uint8_t, UINT16_MAX> bytes{};
        Clock::time_point deadline{};
    };
    struct Result {
        uint32_t id{}, thread{};
        vise_story_result state{};
    };
    struct Tick;
    static void execute(void* user);
    static int VISE_CALL inspect(void*, uint32_t, vise_story_entry_v1*, uint32_t, uint32_t*);
    static int VISE_CALL inspect_type(void*, uint32_t, uint64_t, uint32_t, vise_story_type_v1*);
    static uint32_t VISE_CALL list_types(void*, uint32_t, vise_story_type_v1*, uint32_t);
    static vise_story_result VISE_CALL launch(void*, const vise_story_launch_v1*, const void*,
                                               uint32_t, uint32_t*);
    static vise_story_result VISE_CALL status(void*, uint32_t, uint32_t*);
    void expire_locked() noexcept;
    Result& current() noexcept { return results_[sequence_ % results_.size()]; }

    uintptr_t image_{};
    NativeRegistry* natives_{};
    NewObject allocator_{};
    std::mutex mutex_;
    std::atomic<bool> pending_{false};
    Request request_{};
    uint32_t sequence_{};
    std::array<Result, 16> results_{};
};

} // namespace vise::core
