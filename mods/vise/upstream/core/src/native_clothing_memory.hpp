#pragma once

#include <vise/fault_guard.hpp>
#include <vise/jump_hook.hpp>
#include <vise/native_registry.hpp>

#include <array>
#include <atomic>
#include <cstdint>
#include <cstring>
#include <span>
#include <string>

#if defined(PENGVIN_NATIVE)
#include "native_clothing_hooks.hpp" // PengVIn port (vise/port)
#include "title_code.hpp"            // PengVIn port (vise/port)
#endif

namespace vise::core::native_clothing {

inline bool image_range(uintptr_t base, uint32_t size, uintptr_t rva, std::size_t length) noexcept
{
    return base != 0u && base <= UINTPTR_MAX - size && rva <= size && length <= size - rva;
}

inline bool read_bytes(const void* source, void* destination, std::size_t size) noexcept
{
    struct Copy { const void* source; void* destination; std::size_t size; } copy{source, destination, size};
    return !invoke_guarded([](void* user) {
        const auto& c = *static_cast<Copy*>(user);
        std::memcpy(c.destination, c.source, c.size);
    }, &copy).faulted;
}

inline bool bytes_match(uintptr_t base, uint32_t size, uintptr_t rva, const uint8_t* bytes,
                        std::size_t length) noexcept
{
    std::array<uint8_t, 64> actual{};
#if defined(PENGVIN_NATIVE)
    // PengVIn port: the title's own bytes (port/title_code.hpp), not a hook PengVIn or another mod
    // wrote there; the hooks below join those functions' detour chains.
    return length <= actual.size() && image_range(base, size, rva, length) &&
           pengvin_vise_title_code(reinterpret_cast<const void*>(base + rva), actual.data(), length) &&
           std::memcmp(actual.data(), bytes, length) == 0;
#else
    return length <= actual.size() && image_range(base, size, rva, length) &&
           read_bytes(reinterpret_cast<const void*>(base + rva), actual.data(), length) &&
           std::memcmp(actual.data(), bytes, length) == 0;
#endif
}

#if defined(PENGVIN_NATIVE)
// PengVIn port: each hook is a link in PengVIn's detour chain for the function
// (port/native_clothing_hooks.hpp). The chain checks `bytes` against the
// function's own bytes (other links on it are not a mismatch) and moves the
// first instructions itself, so move_len has no use there.
inline bool hook_installed(const JumpHook& hook) noexcept
{
    return vise::port::native_clothing::hook_installed(&hook);
}

inline bool install_hook(JumpHook& hook, std::atomic<void*>& original, uintptr_t base, uint32_t size,
                         uintptr_t rva, void* detour, std::span<const uint8_t> bytes,
                         std::size_t move_len, std::string& error)
{
    (void)move_len;
    if (hook_installed(hook))
        return true;
    if (!image_range(base, size, rva, bytes.size())) {
        error = "game code does not match";
        return false;
    }
    return vise::port::native_clothing::hook_install(&hook, reinterpret_cast<void*>(base + rva), detour, bytes,
                                                     original, error);
}

inline bool remove_hook(JumpHook& hook) noexcept
{
    return vise::port::native_clothing::hook_remove(&hook);
}
#else
inline bool hook_installed(const JumpHook& hook) noexcept
{
    return hook.installed();
}

// JumpHook keeps published trampolines mapped. On restart keep the first
// trampoline immutable, including for calls already entering an old detour.
inline bool install_hook(JumpHook& hook, std::atomic<void*>& original, uintptr_t base, uint32_t size,
                         uintptr_t rva, void* detour, std::span<const uint8_t> bytes,
                         std::size_t move_len, std::string& error)
{
    if (hook.installed())
        return true;
    if (!bytes_match(base, size, rva, bytes.data(), bytes.size())) {
        error = "game code does not match";
        return false;
    }
    return hook.install(reinterpret_cast<void*>(base + rva), detour, bytes, move_len, std::nullopt,
                        &error, original.load(std::memory_order_acquire) ? nullptr : &original);
}

inline bool remove_hook(JumpHook& hook) noexcept
{
    return !hook.installed() || hook.uninstall();
}
#endif

// The game owns the replacement arrays and may reclaim them on a database
// reload. Keep only a bounded journal of published headers. Restore a header
// only while its owner and our exact replacement are still current.
struct ArrayEdit {
    uint8_t* const* owner_slot = nullptr;
    uint8_t* owner = nullptr;
    uint8_t* header = nullptr;
    uint8_t* original = nullptr;
    uint8_t* replacement = nullptr;
    uint16_t original_count = 0, original_cap = 0, count = 0, cap = 0;
};
inline std::array<ArrayEdit, 8192> array_edits{};
inline std::size_t array_edit_count = 0u;

template <typename T>
T read(const uint8_t* p)
{
    T result{};
    std::memcpy(&result, p, sizeof(result));
    return result;
}

template <typename T>
void publish(uint8_t* p, T value)
{
    // All game array headers are naturally aligned. Refuse malformed ones
    // before publishing rather than issuing a torn pointer store.
    std::atomic_ref<T>(*reinterpret_cast<T*>(p)).store(value, std::memory_order_release);
}

// Count first when shrinking, pointer first when growing. Restoring a header
// can grow it if another catalog copied one of our rows before we removed it.
inline void publish_header(uint8_t* header, uint8_t* data, uint16_t count, uint16_t cap,
                           uint16_t old_count, bool update_capacity)
{
    if (count < old_count)
        publish<uint16_t>(header + 8u, count);
    if (update_capacity)
        publish<uint16_t>(header + 10u, cap);
    publish<uint8_t*>(header, data);
    if (count >= old_count)
        publish<uint16_t>(header + 8u, count);
}

// Our arrays that newer ones took the place of. A lookup may still be in one,
// so each waits for replaced_array_passes calls of free_replaced_arrays().
// Counting calls instead of time holds even when the whole game was suspended.
// This is a grace period, not a guarantee: a single thread stopped in the middle
// of a lookup for all of it would go on in freed memory.
struct ReplacedArray {
    uint8_t* data = nullptr;
    uint32_t passes = 0u;
};
inline std::array<ReplacedArray, 1024> replaced_arrays{};
inline std::size_t replaced_array_count = 0u;
inline std::size_t replaced_arrays_lost = 0u; // no room: never freed
inline constexpr uint32_t replaced_array_passes = 10u;

inline void free_later(uint8_t* data) noexcept
{
    if (replaced_array_count < replaced_arrays.size())
        replaced_arrays[replaced_array_count++] = {data, 0u};
    else
        ++replaced_arrays_lost;
}

// Called only on the serialized script dispatch, inside a fault guard.
// `free_replaced`: free our array this one replaces, later. Only for tables no
// game code keeps a pointer into after its lookup. The game's own is kept.
inline bool publish_array(uintptr_t owner_slot, uint8_t* owner, uint8_t* header,
                          uint8_t* replacement, uint16_t count, const uint8_t* expected,
                          uint16_t expected_count, bool update_capacity = true,
                          bool free_replaced = false)
{
    if (!owner || !header || !replacement || (reinterpret_cast<uintptr_t>(header) & 7u) != 0u)
        return false;
    auto* slot = reinterpret_cast<uint8_t* const*>(owner_slot);
    if (*slot != owner)
        return false;
    const auto old = read<uint8_t*>(header);
    const auto old_count = read<uint16_t>(header + 8u);
    const auto old_cap = read<uint16_t>(header + 10u);
    if (old != expected || old_count != expected_count)
        return false;
    const auto cap = update_capacity ? count : old_cap;
    bool ours = false;
    ArrayEdit* edit = nullptr;
    for (std::size_t i = array_edit_count; i > 0u; --i) {
        auto& e = array_edits[i - 1u];
        if (e.owner_slot == slot && e.owner == owner && e.header == header &&
            e.replacement == old && e.count == old_count && e.cap == old_cap) {
            edit = &e;
            break;
        }
    }
    if (!edit) {
        if (array_edit_count == array_edits.size())
            return false;
        edit = &array_edits[array_edit_count++];
        *edit = {slot, owner, header, old, replacement, old_count, old_cap, count, cap};
    } else {
        edit->replacement = replacement;
        edit->count = count;
        edit->cap = cap;
        ours = true;
    }
    publish_header(header, replacement, count, cap, old_count, update_capacity);
    if (free_replaced && ours)
        free_later(old);
    return true;
}

// Call about once a second on the script dispatch, inside a fault guard.
// `release` is the game's free. Returns how many it freed.
template <typename ReleaseFn>
inline std::size_t free_replaced_arrays(ReleaseFn release)
{
    const std::size_t waiting = replaced_array_count;
    replaced_array_count = 0u; // nothing is freed twice if `release` faults
    for (std::size_t i = 0u; i < waiting; ++i) {
        ReplacedArray array = replaced_arrays[i];
        if (++array.passes < replaced_array_passes)
            replaced_arrays[replaced_array_count++] = array;
        else
            release(array.data);
    }
    return waiting - replaced_array_count;
}

inline void restore_arrays(bool discard = true) noexcept
{
    // The dispatch is drained before this runs. A game reload or another
    // catalog editing a header can invalidate a journal entry; leave it alone.
    for (std::size_t i = array_edit_count; i > 0u; --i) {
        auto& e = array_edits[i - 1u];
        if (!e.owner_slot)
            continue;
        (void)invoke_guarded([](void* user) {
            auto& a = *static_cast<ArrayEdit*>(user);
            if (*a.owner_slot != a.owner || read<uint8_t*>(a.header) != a.replacement ||
                read<uint16_t>(a.header + 8u) != a.count || read<uint16_t>(a.header + 10u) != a.cap)
                return;
            publish_header(a.header, a.original, a.original_count, a.original_cap, a.count, true);
            a = {};
        }, &e);
        if (discard)
            e = {};
    }
    if (discard)
        array_edit_count = 0u;
}

} // namespace vise::core::native_clothing
