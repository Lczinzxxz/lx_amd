#pragma once

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>

namespace vise::core {

// Readers must refuse ranges outside their readable executable code storage.
// Supplying a bounded reader makes relay validation usable without OS APIs.
using HookCodeReader = bool (*)(std::uintptr_t, std::span<uint8_t>, void*) noexcept;

struct LmbRelay {
    static constexpr std::size_t max_prologue = 19u;
    std::uintptr_t address = 0u;
    std::uintptr_t detour = 0u;
    std::size_t patch_len = 0u;
    std::array<uint8_t, max_prologue> entry{};
    std::array<uint8_t, 28u + max_prologue> bytes{};
};

bool decode_lmb_relay(std::uintptr_t entry, std::span<const uint8_t> expected,
                      HookCodeReader read, void* user, LmbRelay& out) noexcept;
// Fault-isolated inspection of a relay in the current process. On Windows,
// every code range must also be committed, executable and free of guards.
bool inspect_lmb_relay(const void* entry, std::span<const uint8_t> expected,
                       LmbRelay& out) noexcept;

// LMB 0.9's converted title replaces a function's first five bytes with a jump
// to an import stub (jmp qword ptr [rip + disp32], followed by int3 padding)
// and leaves the rest of the function alone. True when `entry` starts that way
// and the stub's aligned pointer slot leads to executable code. Callers verify
// stock bytes from offset 5 onwards. `out_slot` receives the pointer slot address.
bool decode_native_relay(std::uintptr_t entry, HookCodeReader read_code,
                         HookCodeReader read_data, void* user,
                         std::uintptr_t& destination,
                         std::uintptr_t* out_slot = nullptr) noexcept;
bool inspect_native_relay(const void* entry, std::uintptr_t& destination,
                          std::uintptr_t* out_slot = nullptr) noexcept;

// Hooks targeting LMB's native import relays wait until the first real game
// script runs (after LMB's startup integrity checks finish). Returns the
// number of queued relay pointers that could not be swapped; every later
// install goes live at once. Cheap to call repeatedly.
std::size_t arm_native_relays(std::size_t* out_armed = nullptr) noexcept;
bool native_relays_armed() noexcept;
void reset_native_relays_for_test() noexcept;

// Only the listed 1.0.2.1 UI entries have verified bodies and stack layouts.
// Intercept the common continuation for text, button and picture hooks.
// Other UI hooks forward through the verified previous jump, if present.
class GameUiHook {
public:
    static constexpr std::size_t signature_size = 46u;
    static bool matches(const void* entry, uint32_t rva) noexcept;
    bool install(void* entry, uint32_t rva, void* detour, std::atomic<void*>& original,
                 std::string& error);
    bool uninstall() noexcept;
    bool installed() const noexcept { return site_ != nullptr; }
    GameUiHook() = default;
    ~GameUiHook() noexcept { (void)uninstall(); }
    GameUiHook(const GameUiHook&) = delete;
    GameUiHook& operator=(const GameUiHook&) = delete;
private:
    uint8_t* site_ = nullptr;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE) && (defined(_M_X64) || defined(__x86_64__))
    std::array<uint8_t, signature_size> original_{};
    std::array<uint8_t, signature_size> patched_{};
    std::size_t offset_ = 0u;
    void** relay_slot_ = nullptr;
    uint8_t* relay_stub_ = nullptr;
    void* relay_original_ = nullptr;
    uint8_t* relay_trampoline_ = nullptr;
#endif
};

// A portable patch image. Both application and restoration require ownership
// of the entire window; a successor's patch must never be overwritten.
struct InlineHookPatch {
    static constexpr std::size_t capacity = 64u;
    std::size_t length = 0u;
    std::array<uint8_t, capacity> original{};
    std::array<uint8_t, capacity> replacement{};

    bool prepare(std::span<const uint8_t> snapshot, std::uintptr_t detour,
                 bool preserve_tail = false) noexcept;
    bool apply(std::span<uint8_t> code) const noexcept;
    bool restore(std::span<uint8_t> code) const noexcept;
};

// Clean-room x64 inline prologue detour with automatic restoration on uninstall
// or destruction. Verifies expected prologue bytes before modifying target code.
// Uninstalling leaves the trampoline allocated, because other threads may still
// be using it; the code holding the detour must stay loaded for the same reason.
class InlineHook {
public:
    static constexpr std::size_t min_patch_len = 14u;
    static constexpr std::size_t max_patch_len = InlineHookPatch::capacity;

    InlineHook() noexcept = default;
    ~InlineHook() noexcept;

    InlineHook(const InlineHook&) = delete;
    InlineHook& operator=(const InlineHook&) = delete;
    InlineHook(InlineHook&& other) noexcept;
    InlineHook& operator=(InlineHook&& other) noexcept;

    bool install(void* target,
                 void* detour,
                 std::span<const uint8_t> expected_prologue,
                 std::size_t patch_len,
                 std::string* out_error = nullptr,
                 std::atomic<void*>* out_trampoline = nullptr);

    // Opt-in for the two Graphics-tab collisions, after LMB has installed.
    // The trampoline jumps to LMB's relay; it never relocates its entry E9.
    bool install_lmb_relay(void* target, void* detour,
                           std::span<const uint8_t> expected_prologue,
                           std::string* out_error = nullptr,
                           std::atomic<void*>* out_trampoline = nullptr);

    bool uninstall() noexcept;
    // Restores the target like uninstall() but never frees the trampoline: a thread
    // that already took the detour may still call through it. The trampoline stays
    // allocated until the process exits.
    bool uninstall_keep_trampoline() noexcept;

    void* trampoline() const noexcept;
    bool installed() const noexcept;

private:
    bool install_impl(void* target, void* detour,
                      std::span<const uint8_t> expected_prologue, std::size_t patch_len,
                      bool chain_lmb, std::string* out_error,
                      std::atomic<void*>* out_trampoline);
    void* target_ = nullptr;
    void* trampoline_ = nullptr;
    InlineHookPatch patch_{};
    LmbRelay relay_{};
    std::size_t patch_len_ = 0;
    bool installed_ = false;
};

} // namespace vise::core
