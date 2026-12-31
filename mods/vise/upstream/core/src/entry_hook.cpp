#include <vise/entry_hook.hpp>
#include <vise/inline_hook.hpp>

#include "hook_memory.hpp"

#include <algorithm>
#include <cstring>
#include <initializer_list>
#include <limits>

namespace vise::core {
namespace {

constexpr std::size_t max_insn_len = 15u;

bool one_of(uint8_t value, std::initializer_list<uint8_t> list) noexcept
{
    return std::find(list.begin(), list.end(), value) != list.end();
}

// How the bytes after the opcode are laid out.
struct Shape {
    bool modrm = false;
    std::size_t imm = 0;     // immediate bytes after the ModRM part
    bool group_f6 = false;   // F6 /0 and /1 carry an 8-bit immediate
    bool group_f7 = false;   // F7 /0 and /1 carry a 16/32-bit immediate
    bool reg_zero = false;   // only /0 is known (C6, C7)
    bool reg_below_two = false; // only /0 and /1 are known (FE)
    bool group_ff = false;   // FF: inc, dec, call, jmp, push
    bool relative = false;   // the immediate is a branch displacement
};

// Opcodes of the two-byte map (0F xx) that take a ModRM byte and nothing else.
bool two_byte_modrm(uint8_t op) noexcept
{
    return op == 0x0D || (op >= 0x10 && op <= 0x1F) || (op >= 0x28 && op <= 0x2F) ||
           (op >= 0x40 && op <= 0x6F) || (op >= 0x74 && op <= 0x76) ||
           (op >= 0x7C && op <= 0x7F) || (op >= 0x90 && op <= 0x9F) ||
           one_of(op, {0xA3, 0xA5, 0xAB, 0xAD, 0xAE, 0xAF, 0xB0, 0xB1, 0xB3, 0xB6, 0xB7, 0xB8,
                       0xBB, 0xBC, 0xBD, 0xBE, 0xBF, 0xC0, 0xC1, 0xC3, 0xC7}) ||
           (op >= 0xD0 && op <= 0xFE);
}

// The same map's opcodes that take a ModRM byte and an 8-bit immediate.
bool two_byte_modrm_imm8(uint8_t op) noexcept
{
    return (op >= 0x70 && op <= 0x73) || one_of(op, {0xA4, 0xAC, 0xBA, 0xC2, 0xC4, 0xC5, 0xC6});
}

void put_abs_jmp(uint8_t* dst, std::uintptr_t address) noexcept
{
    // FF 25 00 00 00 00 <u64> : jmp qword ptr [rip + 0]
    const uint8_t jump[] = {0xFF, 0x25, 0x00, 0x00, 0x00, 0x00};
    std::memcpy(dst, jump, sizeof(jump));
    const uint64_t address64 = address;
    std::memcpy(dst + sizeof(jump), &address64, sizeof(address64));
}

constexpr std::size_t abs_jmp_len = 14u;

// Bytes a canonical detour already occupies at a target. A caller that still
// has the unpatched prologue is checked only past this prefix: 5 for E9, 14
// for FF 25 00 00 00 00. Anything else, including a short jump, is ordinary code.
std::size_t installed_detour_prefix(std::span<const uint8_t> code) noexcept
{
    if (code.size() >= EntryPlan::patch_len && code[0] == 0xE9u)
        return EntryPlan::patch_len;
    if (code.size() >= abs_jmp_len && code[0] == 0xFFu && code[1] == 0x25u && code[2] == 0u &&
        code[3] == 0u && code[4] == 0u && code[5] == 0u)
        return abs_jmp_len;
    return 0u;
}

} // namespace

bool decode_entry_insn(std::span<const uint8_t> code, EntryInsn& out) noexcept
{
    out = EntryInsn{};
    const std::size_t limit = std::min(code.size(), max_insn_len);
    std::size_t at = 0;
    const auto next = [&](uint8_t& byte) noexcept {
        if (at >= limit)
            return false;
        byte = code[at++];
        return true;
    };

    uint8_t op = 0;
    bool operand16 = false;
    for (;;) {
        if (!next(op))
            return false;
        if (op == 0x66)
            operand16 = true;
        else if (!one_of(op, {0xF0, 0xF2, 0xF3, 0x26, 0x2E, 0x36, 0x3E, 0x64, 0x65}))
            break;
    }
    bool rex = false;
    bool rex_w = false;
    if ((op & 0xF0u) == 0x40u) {
        rex = true;
        rex_w = (op & 0x08u) != 0u;
        if (!next(op))
            return false;
    }
    const std::size_t imm_z = operand16 && !rex_w ? 2u : 4u;

    Shape shape{};
    if (op == 0x0F) {
        if (!next(op))
            return false;
        if (op == 0x38 || op == 0x3A) {
            const bool imm8 = op == 0x3A;
            if (!next(op))
                return false;
            shape.modrm = true;
            shape.imm = imm8 ? 1u : 0u;
        } else if (op >= 0x80 && op <= 0x8F) {
            if (operand16)
                return false;
            shape.imm = 4u;
            shape.relative = true;
            out.flow = EntryInsn::Flow::jcc_rel;
            out.condition = static_cast<uint8_t>(op & 0x0Fu);
        } else if (two_byte_modrm(op)) {
            shape.modrm = true;
        } else if (two_byte_modrm_imm8(op)) {
            shape.modrm = true;
            shape.imm = 1u;
        } else if (!(op == 0x31 || op == 0x77 || op == 0xA2 || (op >= 0xC8 && op <= 0xCF))) {
            return false; // rdtsc, emms, cpuid and bswap are the ones with nothing after them
        }
    } else if (op == 0xC4 || op == 0xC5) {
        // VEX. It takes the place of the REX and 66/F2/F3 prefixes.
        if (rex || operand16)
            return false;
        unsigned map = 1u;
        uint8_t byte = 0;
        if (!next(byte))
            return false;
        if (op == 0xC4) {
            map = byte & 0x1Fu;
            if (!next(byte))
                return false;
        }
        if (!next(op))
            return false;
        if (map == 1u) {
            shape.modrm = op != 0x77; // vzeroupper, vzeroall
            shape.imm = two_byte_modrm_imm8(op) ? 1u : 0u;
        } else if (map == 2u) {
            shape.modrm = true;
        } else if (map == 3u) {
            shape.modrm = true;
            shape.imm = 1u;
        } else {
            return false;
        }
    } else if (op < 0x40) {
        // The eight arithmetic rows: four ModRM forms, AL imm8, eAX imm.
        const unsigned column = op & 0x07u;
        if (column < 4u)
            shape.modrm = true;
        else if (column == 4u)
            shape.imm = 1u;
        else if (column == 5u)
            shape.imm = imm_z;
        else
            return false;
    } else if ((op >= 0x50 && op <= 0x5F) || (op >= 0x90 && op <= 0x99) ||
               (op >= 0x9C && op <= 0x9F) || (op >= 0xA4 && op <= 0xA7) ||
               (op >= 0xAA && op <= 0xAF) ||
               one_of(op, {0xC9, 0xF5, 0xF8, 0xF9, 0xFC, 0xFD})) {
        // push/pop, nop and xchg, flag and string instructions, leave
    } else if (op == 0x63 || (op >= 0x84 && op <= 0x8E) || (op >= 0xD0 && op <= 0xD3) ||
               (op >= 0xD8 && op <= 0xDF)) {
        shape.modrm = true;
    } else if (op == 0x68 || op == 0xA9) {
        shape.imm = imm_z;
    } else if (op == 0x6A || op == 0xA8 || (op >= 0xB0 && op <= 0xB7)) {
        shape.imm = 1u;
    } else if (op == 0x69 || op == 0x81) {
        shape.modrm = true;
        shape.imm = imm_z;
    } else if (op == 0x6B || op == 0x80 || op == 0x83 || op == 0xC0 || op == 0xC1) {
        shape.modrm = true;
        shape.imm = 1u;
    } else if (op >= 0x70 && op <= 0x7F) {
        shape.imm = 1u;
        shape.relative = true;
        out.flow = EntryInsn::Flow::jcc_rel;
        out.condition = static_cast<uint8_t>(op & 0x0Fu);
    } else if (op >= 0xB8 && op <= 0xBF) {
        shape.imm = rex_w ? 8u : imm_z;
    } else if (op == 0xC2) {
        shape.imm = 2u;
        out.flow = EntryInsn::Flow::ret;
    } else if (op == 0xC3) {
        out.flow = EntryInsn::Flow::ret;
    } else if (op == 0xC6) {
        shape.modrm = true;
        shape.reg_zero = true;
        shape.imm = 1u;
    } else if (op == 0xC7) {
        shape.modrm = true;
        shape.reg_zero = true;
        shape.imm = imm_z;
    } else if (op == 0xE8 || op == 0xE9) {
        if (operand16)
            return false;
        shape.imm = 4u;
        shape.relative = true;
        out.flow = op == 0xE8 ? EntryInsn::Flow::call_rel : EntryInsn::Flow::jmp_rel;
    } else if (op == 0xEB) {
        shape.imm = 1u;
        shape.relative = true;
        out.flow = EntryInsn::Flow::jmp_rel;
    } else if (op == 0xF6) {
        shape.modrm = true;
        shape.group_f6 = true;
    } else if (op == 0xF7) {
        shape.modrm = true;
        shape.group_f7 = true;
    } else if (op == 0xFE) {
        shape.modrm = true;
        shape.reg_below_two = true;
    } else if (op == 0xFF) {
        shape.modrm = true;
        shape.group_ff = true;
    } else {
        return false;
    }

    if (shape.modrm) {
        uint8_t modrm = 0;
        if (!next(modrm))
            return false;
        const unsigned mod = modrm >> 6u;
        const unsigned reg = (modrm >> 3u) & 0x07u;
        const unsigned rm = modrm & 0x07u;
        if ((shape.reg_zero && reg != 0u) || (shape.reg_below_two && reg > 1u))
            return false;
        if (shape.group_f6 && reg < 2u)
            shape.imm = 1u;
        if (shape.group_f7 && reg < 2u)
            shape.imm = imm_z;
        if (shape.group_ff) {
            if (reg == 4u)
                out.flow = EntryInsn::Flow::jmp_indirect;
            else if (reg == 2u)
                out.flow = EntryInsn::Flow::call_indirect;
            else if (reg == 3u || reg == 5u || reg == 7u)
                return false; // far call, far jmp, nothing
        }

        std::size_t disp = mod == 1u ? 1u : mod == 2u ? 4u : 0u;
        if (mod != 3u && rm == 4u) {
            uint8_t sib = 0;
            if (!next(sib))
                return false;
            if (mod == 0u && (sib & 0x07u) == 5u)
                disp = 4u;
        } else if (mod == 0u && rm == 5u) {
            disp = 4u;
            out.rip_disp_offset = static_cast<uint8_t>(at);
        }
        at += disp;
    }

    const std::size_t imm_at = at;
    at += shape.imm;
    if (at > limit)
        return false;
    if (shape.relative) {
        if (shape.imm == 1u) {
            out.relative = static_cast<int8_t>(code[imm_at]);
        } else {
            int32_t relative = 0;
            std::memcpy(&relative, code.data() + imm_at, sizeof(relative));
            out.relative = relative;
        }
    }
    out.length = static_cast<uint8_t>(at);
    return true;
}

const char* plan_entry_hook(std::span<const uint8_t> code, std::uintptr_t target,
                            std::uintptr_t trampoline, EntryPlan& plan) noexcept
{
    using Flow = EntryInsn::Flow;
    plan = EntryPlan{};

    // Only complete, canonical detours are chainable. The site still receives
    // exactly five bytes; the previous destination is copied into our trampoline.
    std::uintptr_t previous = 0u;
    std::size_t detour_length = 0u;
    if (code.size() >= 5u && code[0] == 0xE9u) {
        int32_t displacement = 0;
        std::memcpy(&displacement, code.data() + 1u, sizeof(displacement));
        previous = target + 5u + static_cast<std::uintptr_t>(displacement);
        detour_length = 5u;
    } else if (code.size() >= abs_jmp_len && code[0] == 0xFFu && code[1] == 0x25u &&
               code[2] == 0u && code[3] == 0u && code[4] == 0u && code[5] == 0u) {
        std::memcpy(&previous, code.data() + 6u, sizeof(previous));
        detour_length = abs_jmp_len;
    }
    if (detour_length != 0u) {
        if (previous == 0u || (previous >= target && previous - target < detour_length))
            return "the existing detour jumps into its own bytes";
        put_abs_jmp(plan.code.data(), previous);
        plan.code_len = abs_jmp_len;
        plan.moved_len = detour_length;
        plan.checked_len = detour_length;
        return nullptr;
    }

    struct Moved {
        EntryInsn insn;
        std::size_t offset;
    };
    std::array<Moved, EntryPlan::patch_len> moved{};
    std::size_t count = 0;
    std::size_t covered = 0;
    bool ended = false; // the last instruction never runs on into the next one
    while (covered < EntryPlan::patch_len && !ended) {
        EntryInsn insn{};
        if (covered >= code.size() || !decode_entry_insn(code.subspan(covered), insn))
            return "the function starts with an instruction VISE cannot move";
        ended = insn.flow == Flow::ret || insn.flow == Flow::jmp_rel ||
                insn.flow == Flow::jmp_indirect;
        if (covered == 0u && ended && insn.flow != Flow::ret)
            return "the function starts with a jump: it is a thunk, or something already hooked it";
        // A thread inside the callee when the jump goes in would return into it.
        if ((insn.flow == Flow::call_rel || insn.flow == Flow::call_indirect) &&
            covered + insn.length < EntryPlan::patch_len)
            return "the function calls out from its first bytes and would return into the jump";
        moved[count++] = {insn, covered};
        covered += insn.length;
    }
    for (std::size_t i = covered; i < EntryPlan::patch_len; ++i) {
        // The function ended early: the rest of the jump may only cover padding.
        if (i >= code.size() || (code[i] != 0xCCu && code[i] != 0x90u))
            return "the function is shorter than the 5-byte jump and other code follows it";
    }

    const std::uintptr_t moved_end = target + covered;
    // Every byte the jump covers, padding after a short function included.
    const std::uintptr_t covered_end = target + std::max(covered, EntryPlan::patch_len);
    std::size_t out = 0;
    for (std::size_t i = 0; i < count; ++i) {
        const EntryInsn& insn = moved[i].insn;
        const uint8_t* const bytes = code.data() + moved[i].offset;
        const std::uintptr_t source_end = target + moved[i].offset + insn.length;
        uint8_t* const dst = plan.code.data() + out;
        if (insn.flow == Flow::next || insn.flow == Flow::ret || insn.flow == Flow::jmp_indirect ||
            insn.flow == Flow::call_indirect) {
            std::memcpy(dst, bytes, insn.length);
            if (insn.rip_disp_offset != 0u) {
                int32_t disp = 0;
                std::memcpy(&disp, bytes + insn.rip_disp_offset, sizeof(disp));
                const std::uintptr_t refers_to =
                    source_end + static_cast<std::uintptr_t>(static_cast<intptr_t>(disp));
                if (refers_to >= target && refers_to < target + EntryPlan::patch_len)
                    return "the function's first instructions read the bytes the jump replaces";
                const auto delta = static_cast<int64_t>(refers_to) -
                                   static_cast<int64_t>(trampoline + out + insn.length);
                if (delta < std::numeric_limits<int32_t>::min() ||
                    delta > std::numeric_limits<int32_t>::max())
                    return "the function's first instructions use data the trampoline cannot reach";
                disp = static_cast<int32_t>(delta);
                std::memcpy(dst + insn.rip_disp_offset, &disp, sizeof(disp));
            }
            out += insn.length;
            continue;
        }

        const std::uintptr_t goes_to =
            source_end + static_cast<std::uintptr_t>(static_cast<intptr_t>(insn.relative));
        // A branch to a moved instruction or to covered padding would land on
        // the jump. A call to the very next byte reads its own return address.
        const bool inside = goes_to >= target &&
                            (goes_to < covered_end ||
                             (insn.flow == Flow::call_rel && goes_to == moved_end));
        if (inside)
            return "the function's first instructions branch into its own first bytes";
        if (insn.flow == Flow::jmp_rel) {
            put_abs_jmp(dst, goes_to);
            out += abs_jmp_len;
        } else if (insn.flow == Flow::jcc_rel) {
            // The opposite condition steps over an absolute jump.
            dst[0] = static_cast<uint8_t>(0x70u | (insn.condition ^ 0x01u));
            dst[1] = static_cast<uint8_t>(abs_jmp_len);
            put_abs_jmp(dst + 2u, goes_to);
            out += 2u + abs_jmp_len;
        } else {
            // call qword ptr [rip + 2]; jmp over the address; the address
            const uint8_t call[] = {0xFF, 0x15, 0x02, 0x00, 0x00, 0x00, 0xEB, 0x08};
            std::memcpy(dst, call, sizeof(call));
            const uint64_t address64 = goes_to;
            std::memcpy(dst + sizeof(call), &address64, sizeof(address64));
            out += sizeof(call) + sizeof(address64);
        }
    }
    if (!ended) {
        put_abs_jmp(plan.code.data() + out, moved_end);
        out += abs_jmp_len;
        plan.resumes = true;
    }
    plan.code_len = out;
    plan.moved_len = covered;
    plan.checked_len = std::max(covered, EntryPlan::patch_len);
    return nullptr;
}

// Five instructions of at most 16 rewritten bytes each, or four and one of 15,
// and the jump back.
static_assert(EntryPlan::max_code >= 5u * 16u + max_insn_len + abs_jmp_len);

EntryHook::~EntryHook() noexcept
{
    (void)uninstall();
}

#if VISE_NEAR_HOOK_WIN64

namespace {

// How many bytes at `address` can be read as code: 0 unless it is committed,
// executable, readable memory. Stops at the end of its region.
std::size_t code_bytes_at(const void* address, std::size_t wanted) noexcept
{
    MEMORY_BASIC_INFORMATION mbi{};
    if (address == nullptr || VirtualQuery(address, &mbi, sizeof(mbi)) == 0)
        return 0u;
    if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u)
        return 0u;
    const DWORD protect = mbi.Protect & 0xFFu;
    if (protect != PAGE_EXECUTE_READ && protect != PAGE_EXECUTE_READWRITE &&
        protect != PAGE_EXECUTE_WRITECOPY)
        return 0u;
    const auto start = reinterpret_cast<std::uintptr_t>(address);
    const auto end = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return std::min<std::size_t>(wanted, end - start);
}

// Two pages: the first holds the stub and the trampoline and is made
// executable; the second stays writable and holds the detour's address, so
// pointing the stub elsewhere is one store that cannot fail.
constexpr std::size_t code_bytes = hook_memory::block_size;
constexpr std::size_t block_bytes = 2u * hook_memory::block_size;
constexpr std::size_t detour_slot_offset = code_bytes;
constexpr std::size_t trampoline_offset = 32u;
// The stub: jmp qword ptr [rip + disp32] to that address, then two int3.
constexpr uint32_t slot_disp = static_cast<uint32_t>(detour_slot_offset - 6u);
constexpr uint8_t stub_jump[] = {0xFF, 0x25,
                                 static_cast<uint8_t>(slot_disp),
                                 static_cast<uint8_t>(slot_disp >> 8u),
                                 static_cast<uint8_t>(slot_disp >> 16u),
                                 static_cast<uint8_t>(slot_disp >> 24u),
                                 0xCC, 0xCC};

volatile LONG64* detour_slot(uint8_t* trampoline) noexcept
{
    return reinterpret_cast<volatile LONG64*>(trampoline - trampoline_offset + detour_slot_offset);
}

LONG64 slot_value(const void* address) noexcept
{
    return static_cast<LONG64>(reinterpret_cast<std::uintptr_t>(address));
}

class RelayStubBlock {
public:
    RelayStubBlock() noexcept
        : data_(VirtualAlloc(nullptr, block_bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE))
    {
    }
    ~RelayStubBlock() noexcept
    {
        if (data_ != nullptr)
            (void)VirtualFree(data_, 0u, MEM_RELEASE);
    }
    RelayStubBlock(const RelayStubBlock&) = delete;
    RelayStubBlock& operator=(const RelayStubBlock&) = delete;

    uint8_t* data() const noexcept { return static_cast<uint8_t*>(data_); }
    bool make_executable() const noexcept
    {
        DWORD old = 0u;
        return data_ != nullptr &&
               VirtualProtect(data_, code_bytes, PAGE_EXECUTE_READ, &old) != 0 &&
               FlushInstructionCache(GetCurrentProcess(), data_, code_bytes) != 0;
    }
    void retain() noexcept { data_ = nullptr; }

private:
    void* data_;
};

} // namespace

bool EntryHook::supported() noexcept
{
    return true;
}

EntryHookResult EntryHook::install(void* target, void* detour, std::span<const uint8_t> expected,
                                   void** out_original, const char** out_reason) noexcept
{
    const auto refuse = [out_reason](EntryHookResult result, const char* reason) noexcept {
        if (out_reason != nullptr)
            *out_reason = reason;
        return result;
    };
    if (out_reason != nullptr)
        *out_reason = nullptr;
    if (installed())
        return refuse(EntryHookResult::busy, "this hook is already installed");

    std::array<uint8_t, max_expected> snapshot{};
    const std::size_t readable = code_bytes_at(target, snapshot.size());
    if (readable == 0u)
        return refuse(EntryHookResult::bad_address, "the hook target is not executable memory");
    if (target == detour || code_bytes_at(detour, 1u) == 0u)
        return refuse(EntryHookResult::bad_address, "the hook detour is not executable memory");
    auto* const site = static_cast<uint8_t*>(target);
    std::memcpy(snapshot.data(), site, readable);
    std::uintptr_t relay = 0u;
    std::uintptr_t relay_slot = 0u;
    const bool chained =
        readable >= EntryPlan::patch_len && inspect_native_relay(target, relay, &relay_slot);
    if (chained && relay == reinterpret_cast<std::uintptr_t>(detour))
        return refuse(EntryHookResult::busy, "the hook detour is already the native relay target");
    // An E9 or FF 25 already at the site hides the stock prologue. A buffer
    // longer than that prefix still has to match the untouched tail; a shorter
    // one is compared in full so it cannot skip the check.
    const std::size_t prefix = installed_detour_prefix(std::span(snapshot).first(readable));
    const std::size_t skip = (prefix != 0u && expected.size() > prefix) ? prefix : 0u;
    if (!expected.empty() &&
        (expected.size() > readable ||
         std::memcmp(snapshot.data() + skip, expected.data() + skip, expected.size() - skip) != 0))
        return refuse(EntryHookResult::bytes_differ,
                      "the function does not start with the expected bytes");

    if (chained) {
        RelayStubBlock block;
        uint8_t* const stub = block.data();
        if (stub == nullptr)
            return refuse(EntryHookResult::no_memory, "could not allocate memory for relay hook");
        std::memcpy(stub, stub_jump, sizeof(stub_jump));
        const uint64_t detour64 = reinterpret_cast<std::uintptr_t>(detour);
        std::memcpy(stub + detour_slot_offset, &detour64, sizeof(detour64));
        uint8_t* const trampoline = stub + trampoline_offset;

        struct PrepareCtx {
            RelayStubBlock* block;
            uint8_t* trampoline;
            void** out_original;
            void* before;
            bool protect_failed;
        } ctx{&block, trampoline, out_original, nullptr, false};
        const auto prepare = [](void* effective, void* user) noexcept -> bool {
            auto& c = *static_cast<PrepareCtx*>(user);
            put_abs_jmp(c.trampoline, reinterpret_cast<std::uintptr_t>(effective));
            if (!c.block->make_executable()) {
                c.protect_failed = true;
                return false;
            }
            if (c.out_original != nullptr)
                c.before = InterlockedExchangePointer(c.out_original, c.trampoline);
            return true;
        };
        const auto rollback = [](void* user) noexcept {
            auto& c = *static_cast<PrepareCtx*>(user);
            if (c.out_original != nullptr)
                (void)InterlockedExchangePointer(c.out_original, c.before);
        };
        auto** const slot = reinterpret_cast<void**>(relay_slot);
        void* chained_target = nullptr;
        if (!hook_memory::install_native_relay_hook(
                slot, reinterpret_cast<void*>(relay), stub, prepare, rollback, &ctx,
                &chained_target)) {
            if (ctx.protect_failed)
                return refuse(EntryHookResult::no_memory,
                              "the hook's stub could not be made executable");
            return refuse(EntryHookResult::busy, "LMB's relay pointer could not be replaced");
        }
        block.retain();
        target_ = site;
        trampoline_ = trampoline;
        relay_slot_ = slot;
        relay_ = chained_target;
        return refuse(EntryHookResult::ok, nullptr);
    }

    const auto address = reinterpret_cast<std::uintptr_t>(target);
    if (address % sizeof(uint64_t) + EntryPlan::patch_len > sizeof(uint64_t))
        return refuse(EntryHookResult::unsupported,
                      "the function's first 5 bytes must lie within one aligned 8-byte word");

    hook_memory::ExecutableBlock block(address, block_bytes);
    uint8_t* const stub = block.data();
    int32_t displacement = 0;
    if (stub == nullptr || !hook_memory::rel32(address + EntryPlan::patch_len,
                                               reinterpret_cast<std::uintptr_t>(stub),
                                               displacement))
        return refuse(EntryHookResult::no_memory, "no free memory within 2 GB of the function");

    // The jump lands on the stub, which goes to the detour with nothing changed.
    // The slot starts a page, so it is aligned for one 8-byte store.
    std::memcpy(stub, stub_jump, sizeof(stub_jump));
    const uint64_t detour64 = reinterpret_cast<std::uintptr_t>(detour);
    std::memcpy(stub + detour_slot_offset, &detour64, sizeof(detour64));
    uint8_t* const trampoline = stub + trampoline_offset;
    EntryPlan plan;
    if (const char* reason = plan_entry_hook(std::span(snapshot).first(readable), address,
                                             reinterpret_cast<std::uintptr_t>(trampoline), plan))
        return refuse(EntryHookResult::unsupported, reason);
    if (snapshot[0] == 0xE9u ||
        (readable >= 14u && snapshot[0] == 0xFFu && snapshot[1] == 0x25u &&
         snapshot[2] == 0u && snapshot[3] == 0u && snapshot[4] == 0u && snapshot[5] == 0u)) {
        std::uintptr_t previous_target = 0u;
        std::memcpy(&previous_target, plan.code.data() + 6u, sizeof(previous_target));
        if (previous_target == reinterpret_cast<std::uintptr_t>(detour) ||
            code_bytes_at(reinterpret_cast<void*>(previous_target), 1u) == 0u)
            return refuse(EntryHookResult::unsupported,
                          "the existing detour target is invalid or already this hook");
    }
    std::memcpy(trampoline, plan.code.data(), plan.code_len);
    if (!block.make_executable(code_bytes))
        return refuse(EntryHookResult::no_memory, "the hook's stub could not be made executable");

    std::array<uint8_t, EntryPlan::patch_len> jump{0xE9u};
    std::memcpy(jump.data() + 1u, &displacement, sizeof(displacement));
    // A detour that runs the moment the jump is written must find its original.
    void* previous = nullptr;
    if (out_original != nullptr)
        previous = InterlockedExchangePointer(out_original, trampoline);
    // All the expected bytes are compared again with the other threads stopped.
    const auto result = hook_memory::patch_code(
        site, std::span(snapshot).first(std::max(plan.checked_len, expected.size())), 0u, jump);
    if (!result.committed) {
        if (out_original != nullptr)
            (void)InterlockedExchangePointer(out_original, previous);
        // The caller's bytes changed after the first check: the same answer.
        if (result.differs_at < expected.size())
            return refuse(EntryHookResult::bytes_differ,
                          "the function does not start with the expected bytes");
        return refuse(EntryHookResult::busy, result.error);
    }

    block.retain();
    target_ = site;
    trampoline_ = trampoline;
    std::copy_n(snapshot.begin(), EntryPlan::patch_len, bytes_.original.begin());
    bytes_.patched = jump;
    return refuse(EntryHookResult::ok, result.error);
}

bool EntryHook::uninstall() noexcept
{
    if (!installed())
        return false;
    // From here new calls, and a thread already at the stub, run the original.
    // A later hook's jump is not ours to remove. Refusing leaves this stub
    // armed, so that hook's trampoline still lands on a live target.
    const LONG64 armed = InterlockedExchange64(detour_slot(trampoline_), slot_value(trampoline_));
    if (relay_slot_ != nullptr) {
        if (!hook_memory::remove_native_relay_hook(relay_slot_, trampoline_ - trampoline_offset,
                                                   relay_)) {
            (void)InterlockedExchange64(detour_slot(trampoline_), armed);
            return false;
        }
        target_ = nullptr;
        trampoline_ = nullptr;
        relay_slot_ = nullptr;
        relay_ = nullptr;
        return true;
    }
    const auto result = hook_memory::patch_code(target_, bytes_.patched, 0u, bytes_.original);
    if (!result.committed) {
        // The jump stays, and so does the hook as it was.
        (void)InterlockedExchange64(detour_slot(trampoline_), armed);
        return false;
    }
    target_ = nullptr;
    trampoline_ = nullptr;
    return true;
}

bool EntryHook::disarm() noexcept
{
    if (!installed())
        return false;
    (void)InterlockedExchange64(detour_slot(trampoline_), slot_value(trampoline_));
    return true;
}

#else

// PengVIn: supported, install, uninstall and disarm are in vise/port/core_platform.cpp.

#endif

} // namespace vise::core
