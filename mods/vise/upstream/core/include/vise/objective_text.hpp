#pragma once

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>

namespace vise::core {

inline constexpr uint64_t objective_show_native_hash = 0x564953454F424A31ull;
inline constexpr uint64_t objective_clear_native_hash = 0x564953454F424A30ull;
inline constexpr const char* objective_show_native_name = "VISE::_SHOW_OBJECTIVE";
inline constexpr const char* objective_clear_native_name = "VISE::_CLEAR_OBJECTIVE";
inline constexpr uint32_t objective_show_native_args = 2u;
inline constexpr uint32_t objective_clear_native_args = 1u;

inline constexpr std::size_t objective_text_max = 255u;
inline constexpr int32_t objective_max_ms = 60000;
inline constexpr std::size_t objective_slot_offset = 0x130u;
inline constexpr std::size_t objective_slot_size = 0x200u;

struct ObjectiveTextGame {
    void* native_lock = nullptr;
    void(VISE_GAME_CALL* lock)(void* lock) = nullptr;
    void(VISE_GAME_CALL* unlock)(void* lock) = nullptr;
    void*(VISE_GAME_CALL* manager)() = nullptr;
    void(VISE_GAME_CALL* set_text)(void* manager, const char* text) = nullptr;
    void(VISE_GAME_CALL* print)(void* manager, int32_t ms) = nullptr;
    void(VISE_GAME_CALL* clear)(void* manager) = nullptr;
};

bool objective_text_from_located(const LocatorResult& located, ObjectiveTextHook& out);

bool resolve_objective_text(const ObjectiveTextHook& hook, uint64_t image_base,
                            uint32_t image_size, ObjectiveTextGame& out) noexcept;

struct ObjectiveTextNative {
    ObjectiveTextGame game{};
    bool (*thread_ready)() noexcept = nullptr;
    void (*on_fault)(const char* step, const void* target, const FaultReport& report) noexcept =
        nullptr;
    std::atomic<bool> disabled{false};

    std::mutex mutex;
    uint32_t shown = 0u;
    uint32_t last_id = 0u;
    std::array<char, objective_text_max + 1u> words{};
};

vise_status_t objective_show_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t objective_clear_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
