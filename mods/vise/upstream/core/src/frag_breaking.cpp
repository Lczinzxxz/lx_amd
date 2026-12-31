#include <vise/frag_breaking.hpp>

#include <cstddef>
#include <cstring>

namespace vise::core {
namespace {

// 1.0.2.1 addresses and the first bytes found there.
constexpr uintptr_t kResolveEntityRva = 0x007BA630u;
constexpr uintptr_t kFragInstanceRva = 0x04E258F0u;
constexpr uintptr_t kDisableBreakingRva = 0x00A0AA20u;
constexpr uintptr_t kDisableFragDamageRva = 0x0268C0F0u;
constexpr uintptr_t kAttachPartRva = 0x02685530u; // not called: its bytes hold the part list's offsets

struct CodeCheck {
    uintptr_t rva;
    unsigned char bytes[16];
};

constexpr CodeCheck kChecks[] = {
    // push rsi; sub rsp,0x20; call ...; test rax,rax; je ...
    {kResolveEntityRva, {0x56, 0x48, 0x83, 0xEC, 0x20, 0xE8, 0x96, 0xCC, 0xC7, 0xFF, 0x48, 0x85,
                         0xC0, 0x74, 0x1E, 0x48}},
    // push rsi; sub rsp,0x20; movzx eax,byte [rcx+0x30]; mov rsi,rcx; and al,0xFE; cmp al,2
    {kFragInstanceRva, {0x56, 0x48, 0x83, 0xEC, 0x20, 0x0F, 0xB6, 0x41, 0x30, 0x48, 0x89, 0xCE,
                        0x24, 0xFE, 0x3C, 0x02}},
    // mov al,[rcx+0x1B8]; shl dl,4; and al,0xCF; or dl,al; or dl,0x20
    {kDisableBreakingRva, {0x8A, 0x81, 0xB8, 0x01, 0x00, 0x00, 0xC0, 0xE2, 0x04, 0x24, 0xCF, 0x08,
                           0xC2, 0x80, 0xCA, 0x20}},
    // mov al,[rcx+0x1B8]; shl dl,6; and al,0x3F; or dl,al; or dl,0x80
    {kDisableFragDamageRva, {0x8A, 0x81, 0xB8, 0x01, 0x00, 0x00, 0xC0, 0xE2, 0x06, 0x24, 0x3F, 0x08,
                             0xC2, 0x80, 0xCA, 0x80}},
    // mov rax,[rdx+0x488]; test rax,rax; je ...; mov [rcx+0x478],rax
    {kAttachPartRva, {0x48, 0x8B, 0x82, 0x88, 0x04, 0x00, 0x00, 0x48, 0x85, 0xC0, 0x74, 0x2C, 0x48,
                      0x89, 0x81, 0x78}},
};

struct ResolveCall {
    uintptr_t base = 0u;
    bool matches = false;
};

void resolve_thunk(void* user)
{
    auto& call = *static_cast<ResolveCall*>(user);
    for (const auto& check : kChecks) {
        if (std::memcmp(reinterpret_cast<const void*>(call.base + check.rva), check.bytes,
                        sizeof(check.bytes)) != 0)
            return;
    }
    call.matches = true;
}

struct alignas(16) SetCall {
    uint64_t handle[2]{}; // first, so 16-byte aligned like a script handle cell
    FragBreakingNative* native = nullptr;
    bool can_break = true;
    int32_t applied = 0; // fragment instances set
};

float* break_scale(void* frag) noexcept
{
    return reinterpret_cast<float*>(static_cast<unsigned char*>(frag) + frag_break_scale_offset);
}

unsigned char* pointer_at(const unsigned char* object, uint32_t offset) noexcept
{
    return *reinterpret_cast<unsigned char* const*>(object + offset);
}

// False when the instance was left as it was: its break scale is not the usual
// one and there is no room left to remember it.
bool set_instance(FragBreakingNative& native, void* frag, bool can_break)
{
    const FragBreakingGame& game = native.game;
    const bool disabled = !can_break;

    // The break scale is remembered when this native first sets it to 0 and
    // put back after; the usual 1 needs no room. A slot whose breaking bit is
    // off belongs to an instance the game has since freed at this address.
    FragBreakingNative::Saved* slot = nullptr;
    FragBreakingNative::Saved* free_slot = nullptr;
    for (auto& s : native.saved) {
        if (s.frag == frag)
            slot = &s;
        else if (!s.frag && !free_slot)
            free_slot = &s;
    }
    float* scale = break_scale(frag);
    const bool set_before =
        (*(static_cast<const unsigned char*>(frag) + frag_switches_offset) & 0x10u) != 0u;
    if (disabled && !set_before) {
        if (slot) {
            *slot = {};
            free_slot = slot;
            slot = nullptr;
        }
        if (*scale != 1.0f) {
            if (!free_slot)
                return false;
            free_slot->frag = frag;
            free_slot->scale = *scale;
        }
    } else if (disabled && !slot && *scale != 0.0f && *scale != 1.0f) {
        // The breaking bit is already on, but the scale is not the 0 this
        // native writes and there is no record of it: the game turned the bit
        // on. Remember that scale. With no slot left, leave it alone.
        if (!free_slot)
            return false;
        free_slot->frag = frag;
        free_slot->scale = *scale;
    }
    game.set_disable_breaking(frag, disabled);
    game.set_disable_frag_damage(frag, disabled);
    if (disabled) {
        *scale = 0.0f;
    } else if (set_before) {
        if (slot) {
            *scale = slot->scale;
            *slot = {};
        } else {
            *scale = 1.0f;
        }
    } else if (slot) {
        // can_break true on a recycled address: do not write the old scale.
        *slot = {};
    }
    return true;
}

void set_thunk(void* user)
{
    auto& call = *static_cast<SetCall*>(user);
    auto& native = *call.native;
    void* entity = native.game.resolve_entity(call.handle);
    if (!entity)
        return;
    void* frag = native.game.frag_instance(entity);
    if (!frag)
        return;
    if (set_instance(native, frag, call.can_break))
        call.applied = 1;

    const unsigned char* cache = pointer_at(static_cast<unsigned char*>(frag), frag_cache_offset);
    const unsigned char* part = cache ? pointer_at(cache, cache_first_part_offset) : nullptr;
    for (uint32_t i = 0u; part && i < frag_parts_max; ++i) {
        if (void* part_frag = pointer_at(part, cache_instance_offset)) {
            if (set_instance(native, part_frag, call.can_break))
                ++call.applied;
        }
        part = pointer_at(part, cache_next_part_offset);
    }
}

} // namespace

const char* resolve_frag_breaking(uintptr_t image_base, FragBreakingGame& out) noexcept
{
    if (image_base == 0u)
        return "no image base";
    ResolveCall call{image_base};
    if (invoke_guarded(resolve_thunk, &call).faulted)
        return "the fragment code could not be read";
    if (!call.matches)
        return "the fragment code's bytes differ from 1.0.2.1";
    out = {};
    out.resolve_entity =
        reinterpret_cast<void* (VISE_FRAG_GAME_CALL *)(const void*)>(image_base + kResolveEntityRva);
    out.frag_instance =
        reinterpret_cast<void* (VISE_FRAG_GAME_CALL *)(void*)>(image_base + kFragInstanceRva);
    out.set_disable_breaking =
        reinterpret_cast<void (VISE_FRAG_GAME_CALL *)(void*, bool)>(image_base + kDisableBreakingRva);
    out.set_disable_frag_damage =
        reinterpret_cast<void (VISE_FRAG_GAME_CALL *)(void*, bool)>(
            image_base + kDisableFragDamageRva);
    return nullptr;
}

vise_status_t frag_breaking_native(void* user, NativeCallContext& ctx) noexcept
{
    auto& native = *static_cast<FragBreakingNative*>(user);
    if (native.disabled.load(std::memory_order_acquire) || !native.game.resolve_entity ||
        !native.game.frag_instance || !native.game.set_disable_breaking ||
        !native.game.set_disable_frag_damage)
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < frag_breaking_native_args)
        return VISE_ERR_INVALID_ARG;
    if (native.thread_ready && !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    SetCall call{};
    call.native = &native;
    call.handle[0] = ctx.arg_u64(0);
    call.handle[1] = ctx.arg_u64(1);
    call.can_break = (ctx.arg_u64(2) & 0xFFu) != 0u;
    if (call.handle[0] == 0u) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    const FaultReport report = invoke_guarded(set_thunk, &call);
    if (report.faulted) {
        native.disabled.store(true, std::memory_order_release);
        if (native.on_fault)
            native.on_fault(reinterpret_cast<const void*>(native.game.frag_instance), report);
        return VISE_ERR_UNAVAILABLE;
    }
    ctx.set_return_i32(call.applied);
    return VISE_OK;
}

} // namespace vise::core
