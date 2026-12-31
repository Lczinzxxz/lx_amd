#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

namespace vise::core {

// What moving one x64 instruction to another address needs to know about it.
struct EntryInsn {
    enum class Flow : uint8_t {
        next,         // runs on into the next instruction
        ret,          // ret, ret imm16
        jmp_rel,      // jmp rel8, jmp rel32
        jcc_rel,      // jcc rel8, jcc rel32
        call_rel,     // call rel32
        jmp_indirect, // jmp r/m64
        call_indirect, // call r/m64
    };

    uint8_t length = 0;
    uint8_t rip_disp_offset = 0; // where a RIP-relative disp32 starts; 0 when there is none
    uint8_t condition = 0;       // the condition of a jcc (its opcode's low four bits)
    Flow flow = Flow::next;
    int32_t relative = 0;        // the displacement of a *_rel branch
};

// Decodes the instruction at the start of code. Returns false for an
// instruction it does not know, one cut short by the end of code, and one
// that only works where it is (loop, jrcxz, an address-size prefix).
bool decode_entry_insn(std::span<const uint8_t> code, EntryInsn& out) noexcept;

// The moved start of a hooked function.
struct EntryPlan {
    static constexpr std::size_t patch_len = 5u;
    static constexpr std::size_t max_code = 160u;

    // The function's first instructions, rewritten to run at the trampoline's
    // address and, when `resumes`, followed by a jump back into the function.
    std::array<uint8_t, max_code> code{};
    std::size_t code_len = 0;
    std::size_t moved_len = 0;   // bytes of the function those instructions take up
    std::size_t checked_len = 0; // bytes of the function the plan depends on (at least 5)
    bool resumes = false;
};

// Plans a 5-byte jump at `target`, a function whose first bytes are `code`:
// the instructions under the jump are rewritten to run at `trampoline`.
// Relative branches become absolute ones and RIP-relative operands are
// re-aimed. A function shorter than the jump is accepted when only padding
// (int3 or nop) follows it. Returns nullptr on success, otherwise why the
// function cannot be hooked; nothing but `plan` is written either way.
const char* plan_entry_hook(std::span<const uint8_t> code, std::uintptr_t target,
                            std::uintptr_t trampoline, EntryPlan& plan) noexcept;

enum class EntryHookResult {
    ok,
    bad_address, // the target or the detour is not committed, executable memory
    bytes_differ, // the target does not start with the expected bytes
    unsupported, // the function's start cannot be moved, or this is not Windows x64
    no_memory,   // no free memory within 2 GB of the target
    busy,        // the jump could not be written or removed right now
};

// Windows x64 hook on a function's entry that works out by itself which
// instructions to move. The detour is reached through a stub that keeps every
// register and the stack, so it takes the target's own signature, and it
// calls the original through the trampoline.
//
// The jump is written the way JumpHook writes it: its five bytes must lie in
// one aligned 8-byte word (true of any 16-byte aligned function), the other
// threads are suspended meanwhile, and nothing is written while one of them
// is inside those bytes. Code elsewhere in the function must not jump into
// bytes 1 to 4 of it. The stub and the trampoline are never freed, because a
// thread may still be on its way through them after uninstall(); the detour's
// code has to stay mapped for the same reason.
class EntryHook {
public:
    static constexpr std::size_t max_expected = 32u;

    // True where install() can succeed.
    static bool supported() noexcept;

    EntryHook() noexcept = default;
    // Attempts uninstall() and ignores a refusal.
    ~EntryHook() noexcept;

    EntryHook(const EntryHook&) = delete;
    EntryHook& operator=(const EntryHook&) = delete;

    // expected: optional bytes (at most max_expected) the target must start
    // with; when an LMB 0.9 native import relay sits at bytes 0..4 and
    // expected.size() > 5, bytes 5.. are verified against stock code and the
    // hook chains through the relay's import pointer (deferred until
    // arm_native_relays() runs so LMB's startup checks see untouched code and
    // IAT entries). out_original, if given, receives the trampoline before the
    // jump goes live, so a detour that runs at once can already call it; a
    // refused install puts its old value back. out_reason, if given, receives a
    // static string saying why an install was refused, or what went wrong
    // after the jump was written (the hook is installed then).
    EntryHookResult install(void* target, void* detour, std::span<const uint8_t> expected = {},
                            void** out_original = nullptr,
                            const char** out_reason = nullptr) noexcept;

    // Puts the function's own five bytes back, but only while they still hold
    // this hook's jump. Returns true once they are back; from then on no new
    // call enters the detour, not even one already at the stub. On false the
    // hook is left as it was.
    bool uninstall() noexcept;

    // For a hook that will not come out: new calls go to the original (the
    // trampoline) instead of the detour, and the jump stays. A call already
    // inside the detour finishes there; uninstall() still works later.
    // Cannot fail on an installed hook; false only when none is installed.
    bool disarm() noexcept;

    bool installed() const noexcept { return target_ != nullptr; }
    void* target() const noexcept { return target_; }
    // Set once the jump is live, so only the installing thread may read it.
    void* trampoline() const noexcept { return trampoline_; }

private:
    uint8_t* target_ = nullptr;
    uint8_t* trampoline_ = nullptr;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE) && (defined(_M_X64) || defined(__x86_64__))
    void** relay_slot_ = nullptr; // set when hooked through a native relay's import pointer
    void* relay_ = nullptr;       // target that import pointer held before this hook
#endif
    struct {
        std::array<uint8_t, EntryPlan::patch_len> original{};
        std::array<uint8_t, EntryPlan::patch_len> patched{};
    } bytes_;
};

} // namespace vise::core
