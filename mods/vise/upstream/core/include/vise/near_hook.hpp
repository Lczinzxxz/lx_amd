#pragma once

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>

// NearHook only installs on Windows x64; elsewhere install() fails, and the
// fields only that build uses are left out.
#if defined(_WIN32) && !defined(PENGVIN_NATIVE) && (defined(_M_X64) || defined(__x86_64__))
#  define VISE_NEAR_HOOK_WIN64 1
#else
#  define VISE_NEAR_HOOK_WIN64 0
#endif

namespace vise::core {

// Clean-room x64 hook for game functions whose first 14 bytes can't move to a
// trampoline unchanged (a RIP-relative jump close to the start, for example),
// so InlineHook can't take them. It patches a 5-byte `jmp rel32` to a stub
// allocated within +-2 GB of the target. The stub loads `context` into rdx and
// jumps to the detour, so the detour runs as detour(rcx, context): the target
// must take at most one argument (rcx), as VI native handlers do.
//
// The first `move_len` bytes (5 to 16) move to the trampoline, which then jumps
// back to target + move_len. They must be whole instructions with no
// RIP-relative operand, and nothing may jump into them; the caller checks this
// against the disassembly (the profile's prologue bytes pin it).
//
// The 5 patched bytes are written with one atomic 8-byte compare-exchange, so
// they must lie within one aligned 8-byte word. The process's other threads are
// suspended while it is written, and install retries (50 times, each after a
// Sleep(1), so up to about 0.8 s at the default timer resolution; then fails)
// while one of them is stopped inside those 5 bytes, where it would
// resume in the middle of the jump. If thread enumeration fails or stops before
// ERROR_NO_MORE_FILES, or if a live thread can't be suspended, install fails
// and resumes any threads already suspended. A thread started during the
// install is not covered. Once the jump is written the hook is installed and
// install() returns true; if restoring page protection or flushing the
// instruction cache then fails, out_error says so. Uninstall restores only
// those 5 bytes, and only while they still hold this hook's jump; it returns
// true once they are restored. The stub memory is never freed: a thread may
// still be inside the detour or trampoline after uninstall.
class NearHook {
public:
    static constexpr std::size_t patch_len = 5u;
    static constexpr std::size_t min_move_len = 5u;
    static constexpr std::size_t max_move_len = 16u;

    NearHook() noexcept = default;
    // Attempts uninstall() and ignores a refusal. Before releasing the detour,
    // its context or the output, call uninstall() and check that it returned true.
    // A call already on its way into or inside the detour still uses the
    // detour, its context and the output after that.
    ~NearHook() noexcept;

    NearHook(const NearHook&) = delete;
    NearHook& operator=(const NearHook&) = delete;

    // expected_prologue: the bytes the target must start with (at least
    // move_len of them, at most 64); nothing is changed if they differ.
    // out_trampoline, if given, receives the trampoline before the patch goes
    // live, so a detour that runs at once can already call it; uninstall
    // leaves it set, since a thread may still be on its way through. While a
    // detour of this installation may still read it, leave its value alone:
    // give it to no other hook and not to this object's next install().
    bool install(void* target,
                 void* detour,
                 void* context,
                 std::span<const uint8_t> expected_prologue,
                 std::size_t move_len,
                 std::string* out_error = nullptr,
                 std::atomic<void*>* out_trampoline = nullptr);

    bool uninstall() noexcept;

    void* trampoline() const noexcept;
    bool installed() const noexcept;

private:
    void* target_ = nullptr;
    void* trampoline_ = nullptr;
#if VISE_NEAR_HOOK_WIN64
    void* block_ = nullptr;
    uint64_t original_word_ = 0;
    uint64_t patched_word_ = 0;
#endif
    bool installed_ = false;
};

} // namespace vise::core
