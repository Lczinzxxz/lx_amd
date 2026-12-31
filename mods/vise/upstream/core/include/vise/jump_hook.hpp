#pragma once

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string>

namespace vise::core {

// Portable inspection callbacks used to verify an existing entry detour before
// cooperatively chaining a forwarding JumpHook in front of it.
using JumpHookMemReader = bool (*)(std::uintptr_t address, std::span<uint8_t> out, void* user) noexcept;
using JumpHookExecCheck = bool (*)(std::uintptr_t address, void* user) noexcept;

struct JumpHookChain {
    std::uintptr_t target = 0u;
    std::size_t consumed_len = 0u;
};

// Returns true when `live` (same length as `expected_prologue`) begins with an
// existing >=5-byte unconditional entry jump (`E9 rel32`, `FF 25 disp32`,
// 12-byte `48 B8 <u64> FF E0`, or inline 14-byte `FF 25 00 00 00 00 <u64>`),
// optionally followed by contiguous `90`/`CC` padding, every remaining byte of
// `expected_prologue` still matches stock code, and the decoded jump target is
// executable and distinct from `detour` and the prologue window.
bool inspect_jump_hook_chain(std::uintptr_t entry,
                             std::uintptr_t detour,
                             std::span<const uint8_t> live,
                             std::span<const uint8_t> expected_prologue,
                             JumpHookMemReader read_mem,
                             JumpHookExecCheck is_exec,
                             void* user,
                             JumpHookChain& out) noexcept;

// Windows x64 function-entry hook. An indirect jump stub preserves registers
// and stack arguments so the detour can use the target's signature.
//
// The five patched bytes must fit in one aligned 8-byte word. Install and
// uninstall write them atomically with other threads suspended, retrying
// up to 50 times while a thread is inside the patch, past its first byte.
// Threads started after the snapshot are outside the suspension guarantee.
// The caller must serialize hook changes and keep the code mapped.
class JumpHook {
public:
    static constexpr std::size_t patch_len = 5u;

    struct RipRelative {
        std::size_t offset;
        std::size_t length;
    };

    JumpHook() noexcept = default;
    // Attempts uninstall() and ignores a refusal. Before releasing the detour
    // or the output, call uninstall() and check that it returned true. A call
    // already on its way into or inside the detour still uses the detour and
    // the output after that.
    ~JumpHook() noexcept;

    JumpHook(const JumpHook&) = delete;
    JumpHook& operator=(const JumpHook&) = delete;

    // Checks at least max(5, move_len) expected bytes and at most 64.
    // move_len == 0 replaces the function with no trampoline. Otherwise move
    // 5 to 16 bytes of whole instructions to a trampoline. When move_len != 0
    // and out_trampoline != nullptr, if another hook or runner already placed a
    // verified >=5-byte entry jump (`E9 rel32` or `FF 25`) over the prefix
    // while leaving the remaining expected prologue bytes intact, install()
    // cooperatively chains in front of it (publishing a trampoline that jumps
    // to the prior detour and restoring the prior 5 entry bytes on uninstall).
    // Either way the caller checks that no branch or return enters the patch:
    // a call that ends inside it leaves a return address there. The caller also
    // checks that the moved instructions are position-independent, except for
    // one optional RIP-relative operand.
    // rip_relative names that instruction within the moved bytes. Its ModRM
    // byte and disp32 must be the last five bytes of the instruction. Install
    // fails if the referenced address is one of the five patched bytes, and
    // the caller keeps the operand's whole memory range clear of them. Install
    // also fails if the trampoline cannot reach the original referenced address.
    // The trampoline has no unwind metadata.
    //
    // Publishes the trampoline (or nullptr for a replacement) before the
    // patch goes live. A refused install leaves out_trampoline alone. Once the
    // jump is written the hook is installed and install() returns true; if
    // restoring page protection or flushing the instruction cache then fails,
    // out_error says so. A detour that calls the original must load it from
    // out_trampoline. While a detour of this installation may still read that
    // output, leave its value alone: give it to no other hook and not to this
    // object's next install().
    bool install(void* target, void* detour, std::span<const uint8_t> expected_prologue,
                 std::size_t move_len = 0u, std::optional<RipRelative> rip_relative = std::nullopt,
                 std::string* out_error = nullptr, std::atomic<void*>* out_trampoline = nullptr);

    // Restores only this hook's jump, and returns true once it is restored,
    // even if restoring page protection or flushing the instruction cache then
    // fails. Any published trampoline and the jump stub stay mapped for
    // in-flight calls.
    bool uninstall() noexcept;

    // Set after the patch is live, so only the thread that installs and
    // uninstalls may read it.
    void* trampoline() const noexcept { return trampoline_; }
    bool installed() const noexcept { return target_ != nullptr; }

private:
    uint8_t* target_ = nullptr;
    uint8_t* trampoline_ = nullptr;
    struct {
        std::array<uint8_t, patch_len> original{};
        std::array<uint8_t, patch_len> patched{};
    } bytes_;
};

} // namespace vise::core
