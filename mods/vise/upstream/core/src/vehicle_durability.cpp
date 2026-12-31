#include <vise/vehicle_durability.hpp>
#include <vise/game_call.hpp>

#include <vise/near_hook.hpp>
#include <vise/vehicle_part_params.hpp>

#include "hook_memory.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>
#include <string_view>
#include <thread>
#include <utility>

#if defined(_WIN32)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#endif
#if defined(PENGVIN_NATIVE)
extern "C" {
bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_memory_writable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept;
bool pengvin_vise_install_detour(void* site, const uint8_t* expected, size_t expected_len, void* detour,
                                 void** out_trampoline) noexcept;
bool pengvin_vise_remove_detour(void* site) noexcept;
const char* pengvin_vise_last_detour_refusal() noexcept;
}
#endif

namespace vise::core {
namespace {

template <typename T>
[[nodiscard]] T load_pod(const uint8_t* src) noexcept
{
    T value{};
    std::memcpy(&value, src, sizeof(value));
    return value;
}

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
template <typename T>
void store_pod(uint8_t* dst, T value) noexcept
{
    std::memcpy(dst, &value, sizeof(value));
}
#endif

void set_error(std::string* out_error, std::string_view message)
{
    if (out_error != nullptr)
        out_error->assign(message);
}

bool valid_rule_id(const char* id, std::size_t& out_len) noexcept
{
    out_len = 0u;
    if (id == nullptr)
        return false;
    std::size_t len = 0u;
    while (len < VISE_DURABILITY_RULE_ID_MAX && id[len] != '\0') {
        const unsigned char ch = static_cast<unsigned char>(id[len]);
        const bool ok = (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') ||
                        (ch >= '0' && ch <= '9') || ch == '_' || ch == '-' ||
                        ch == ':' || ch == '.';
        if (!ok)
            return false;
        ++len;
    }
    if (len == 0u || len >= VISE_DURABILITY_RULE_ID_MAX)
        return false;
    out_len = len;
    return true;
}

bool valid_rule_numbers(float min_strength, float max_strength, float dent_scale) noexcept
{
    if (!std::isfinite(min_strength) || !std::isfinite(max_strength) || !std::isfinite(dent_scale))
        return false;
    if (min_strength < 0.0f || max_strength < 0.0f)
        return false;
    if (max_strength > 0.0f && max_strength <= min_strength)
        return false;
    if (dent_scale < 0.0f || dent_scale > 1.0f)
        return false;
    return true;
}

bool match_crumple_rule(float soft,
                        const CrumpleRule* rules,
                        int rule_count,
                        bool use_builtin_grades,
                        float& out_share) noexcept
{
    if (!(soft > 0.0f) || !std::isfinite(soft))
        return false;

    if (rules != nullptr && rule_count > 0) {
        const float strength = 1.0f / soft;
        if (std::isfinite(strength)) {
            for (int i = 0; i < rule_count; ++i) {
                const CrumpleRule& r = rules[i];
                if (!std::isfinite(r.min_strength) || !std::isfinite(r.max_strength))
                    continue;
                if (strength >= r.min_strength &&
                    (r.max_strength == 0.0f || strength < r.max_strength)) {
                    out_share = r.dent_scale;
                    return true;
                }
            }
        }
    }

    if (use_builtin_grades && soft < kCrumpleNormalSoftMax) {
        out_share = (soft < kCrumpleBracedSoftMax)
                        ? kCrumpleBracedShare
                        : kCrumpleReinforcedShare;
        return true;
    }

    return false;
}

double compute_row_new_bend(const float (&before)[kCrumpleFloats],
                            const float (&now)[kCrumpleFloats]) noexcept
{
    float best = 0.0f;
    for (int f = 1; f < kCrumpleFloats; ++f) {
        const float delta = std::fabs(now[f] - before[f]);
        if (std::isfinite(delta) && delta < kCrumpleTelemetryDeltaLimit && delta > best)
            best = delta;
    }
    return static_cast<double>(best);
}

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
uint64_t to_millionths(double value) noexcept
{
    if (!std::isfinite(value) || value <= 0.0)
        return 0u;
    const double scaled = value * 1e6;
    if (scaled >= static_cast<double>(std::numeric_limits<uint64_t>::max()))
        return std::numeric_limits<uint64_t>::max();
    return static_cast<uint64_t>(scaled);
}
#endif

thread_local uint32_t g_crumple_step_depth = 0u;
thread_local uint32_t g_crash_glass_depth = 0u;

struct CrumpleDepthScope {
    CrumpleDepthScope() noexcept { ++g_crumple_step_depth; }
    ~CrumpleDepthScope() noexcept { --g_crumple_step_depth; }
    CrumpleDepthScope(const CrumpleDepthScope&) = delete;
    CrumpleDepthScope& operator=(const CrumpleDepthScope&) = delete;
};

struct LastErrorGuard {
#if defined(_WIN32)
    DWORD saved = GetLastError();
    ~LastErrorGuard() noexcept { SetLastError(saved); }
#else
    ~LastErrorGuard() noexcept = default;
#endif
    LastErrorGuard() noexcept = default;
    LastErrorGuard(const LastErrorGuard&) = delete;
    LastErrorGuard& operator=(const LastErrorGuard&) = delete;
};

bool code_address_sane(std::uintptr_t address, std::size_t length) noexcept
{
    constexpr uint64_t kUserMax = 0x00007FFFFFFFFFFFull;
    return address != 0u && address <= kUserMax && length != 0u &&
           length - 1u <= kUserMax - address;
}

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
struct InFlightScope {
    std::atomic<uint32_t>& counter;
    explicit InFlightScope(std::atomic<uint32_t>& c) noexcept : counter(c)
    {
        counter.fetch_add(1u, std::memory_order_acq_rel);
    }
    ~InFlightScope() noexcept
    {
        counter.fetch_sub(1u, std::memory_order_acq_rel);
    }
    InFlightScope(const InFlightScope&) = delete;
    InFlightScope& operator=(const InFlightScope&) = delete;
};

bool rva_inside_image(uintptr_t image_base,
                      std::size_t image_size,
                      uintptr_t rva,
                      std::size_t span_bytes) noexcept
{
    if (image_base == 0u || image_size == 0u || span_bytes == 0u)
        return false;
    if (rva > image_size || span_bytes > image_size - rva)
        return false;
    return code_address_sane(image_base + rva, span_bytes);
}

struct ReadMemCtx {
    const void* src = nullptr;
    void* dst = nullptr;
    std::size_t len = 0u;
};

void guarded_memcpy_read(void* user)
{
    const auto* ctx = static_cast<const ReadMemCtx*>(user);
    std::memcpy(ctx->dst, ctx->src, ctx->len);
}

struct WriteMemCtx {
    void* dst = nullptr;
    const void* src = nullptr;
    std::size_t len = 0u;
};

void guarded_memcpy_write(void* user)
{
    const auto* ctx = static_cast<const WriteMemCtx*>(user);
    std::memcpy(ctx->dst, ctx->src, ctx->len);
}

#if VISE_NEAR_HOOK_WIN64
bool win32_pages_have_access(const void* addr, std::size_t len, bool require_write, bool require_exec) noexcept
{
    const auto start = reinterpret_cast<std::uintptr_t>(addr);
    if (!code_address_sane(start, len))
        return false;
    const auto end = start + len;
    for (auto cursor = start; cursor < end;) {
        MEMORY_BASIC_INFORMATION info{};
        if (VirtualQuery(reinterpret_cast<const void*>(cursor), &info, sizeof(info)) == 0u ||
            info.State != MEM_COMMIT || (info.Protect & PAGE_GUARD) != 0u)
            return false;
        const DWORD prot = info.Protect & 0xFFu;
        if (require_exec) {
            if (prot != PAGE_EXECUTE && prot != PAGE_EXECUTE_READ &&
                prot != PAGE_EXECUTE_READWRITE && prot != PAGE_EXECUTE_WRITECOPY)
                return false;
        } else if (require_write) {
            if (prot != PAGE_READWRITE && prot != PAGE_WRITECOPY &&
                prot != PAGE_EXECUTE_READWRITE && prot != PAGE_EXECUTE_WRITECOPY)
                return false;
        } else {
            if (prot == PAGE_NOACCESS)
                return false;
        }
        const auto base = reinterpret_cast<std::uintptr_t>(info.BaseAddress);
        if (info.RegionSize > std::numeric_limits<std::uintptr_t>::max() - base ||
            base + info.RegionSize <= cursor)
            return false;
        cursor = std::min(end, base + info.RegionSize);
    }
    return true;
}
#endif // VISE_NEAR_HOOK_WIN64

bool safe_read_memory(const void* src, void* dst, std::size_t len) noexcept
{
    if (src == nullptr || dst == nullptr || len == 0u)
        return false;
#if VISE_NEAR_HOOK_WIN64
    if (!win32_pages_have_access(src, len, false, false))
        return false;
#else
    if (!pengvin_vise_memory_readable(reinterpret_cast<std::uintptr_t>(src), len))
        return false;
#endif
    ReadMemCtx ctx{src, dst, len};
    return !invoke_guarded(&guarded_memcpy_read, &ctx).faulted;
}

bool safe_write_memory(void* dst, const void* src, std::size_t len) noexcept
{
    if (dst == nullptr || src == nullptr || len == 0u)
        return false;
#if VISE_NEAR_HOOK_WIN64
    if (!win32_pages_have_access(dst, len, true, false))
        return false;
#else
    if (!pengvin_vise_memory_writable(reinterpret_cast<std::uintptr_t>(dst), len))
        return false;
#endif
    WriteMemCtx ctx{dst, src, len};
    return !invoke_guarded(&guarded_memcpy_write, &ctx).faulted;
}

bool read_exec_code(std::uintptr_t address, std::span<uint8_t> out, void*) noexcept
{
    if (out.empty() || !code_address_sane(address, out.size()))
        return false;
#if VISE_NEAR_HOOK_WIN64
    if (!win32_pages_have_access(reinterpret_cast<const void*>(address), out.size(), false, true))
        return false;
    ReadMemCtx ctx{reinterpret_cast<const void*>(address), out.data(), out.size()};
    return !invoke_guarded(&guarded_memcpy_read, &ctx).faulted;
#else
    return pengvin_vise_title_code(reinterpret_cast<const void*>(address), out.data(), out.size());
#endif
}

bool verify_code_signature(uintptr_t addr, std::span<const uint8_t> expected) noexcept
{
    if (expected.empty() || expected.size() > 64u)
        return false;
    std::array<uint8_t, 64> live{};
    if (!read_exec_code(addr, std::span(live).first(expected.size()), nullptr))
        return false;
    return std::equal(expected.begin(), expected.end(), live.begin());
}

#if VISE_NEAR_HOOK_WIN64
hook_memory::PatchResult commit_bytes_patch(void* target,
                                            std::span<const uint8_t> expected,
                                            std::span<const uint8_t> replacement,
                                            std::atomic<void*>* published = nullptr,
                                            void* trampoline = nullptr) noexcept
{
    if (target == nullptr || expected.empty() || expected.size() != replacement.size() ||
        expected.size() > 64u)
        return {"invalid patch window", false};

    const auto start = reinterpret_cast<std::uintptr_t>(target);
    const std::size_t len = expected.size();

    for (int attempt = 0; attempt < hook_memory::patch_attempts; ++attempt) {
        hook_memory::OtherThreadsSuspended others;
        if (!others.suspend())
            return {"durability hook could not suspend process threads", false};
        if (others.any_inside(start - 1u, start + len)) {
            others.resume();
            Sleep(1);
            continue;
        }

        std::array<uint8_t, 64> live{};
        if (!read_exec_code(start, std::span(live).first(len), nullptr) ||
            !std::equal(expected.begin(), expected.end(), live.begin()))
            return {"durability hook target bytes changed before patching", false};

        struct Protection {
            void* address = nullptr;
            std::size_t length = 0u;
            DWORD previous = 0u;
        };
        std::array<Protection, 2> protections{};
        std::size_t prot_count = 0u;
        const auto restore_protections = [&]() noexcept {
            bool ok = true;
            while (prot_count != 0u) {
                auto& p = protections[--prot_count];
                DWORD ignored = 0u;
                if (!VirtualProtect(p.address, p.length, p.previous, &ignored))
                    ok = false;
            }
            return ok;
        };

        for (auto cursor = start; cursor < start + len;) {
            MEMORY_BASIC_INFORMATION info{};
            if (prot_count == protections.size() ||
                VirtualQuery(reinterpret_cast<void*>(cursor), &info, sizeof(info)) == 0u) {
                (void)restore_protections();
                return {"durability hook target protection could not be queried", false};
            }
            const auto end = std::min(start + len,
                reinterpret_cast<std::uintptr_t>(info.BaseAddress) + info.RegionSize);
            auto& item = protections[prot_count];
            item.address = reinterpret_cast<void*>(cursor);
            item.length = end - cursor;
            if (!VirtualProtect(item.address, item.length, PAGE_EXECUTE_READWRITE, &item.previous) &&
                !VirtualProtect(item.address, item.length, PAGE_READWRITE, &item.previous)) {
                (void)restore_protections();
                return {"durability hook target could not be made writable", false};
            }
            ++prot_count;
            cursor = end;
        }

        if (published != nullptr)
            published->store(trampoline, std::memory_order_release);
        std::memcpy(target, replacement.data(), len);
        const bool prot_restored = restore_protections();
        const bool flushed = FlushInstructionCache(GetCurrentProcess(), target, len) != 0;
        if (!prot_restored)
            return {"durability hook committed, but page protection could not be restored", true};
        if (!flushed)
            return {"durability hook committed, but instruction cache flush failed", true};
        return {nullptr, true};
    }

    return {"a thread stayed inside the durability hook window", false};
}
#endif // VISE_NEAR_HOOK_WIN64
#endif // VISE_NEAR_HOOK_WIN64 || PENGVIN_NATIVE

struct TakeHitCallCtx {
    void (*fn)(uint8_t* hit, void* user) = nullptr;
    uint8_t* hit = nullptr;
    void* user = nullptr;
};

void invoke_take_hit_thunk(void* arg)
{
    auto* ctx = static_cast<TakeHitCallCtx*>(arg);
    if (ctx->fn != nullptr)
        ctx->fn(ctx->hit, ctx->user);
}

// Active process-wide manager pointer for static Win64 detour thunks.
std::atomic<VehicleDurabilityManager*> g_active_durability_manager{nullptr};

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
using CrumpleStepFn = void (VISE_GAME_CALL *)(uint8_t* metal, float dt, void* corners);
using GlassTakeHitFn = void (VISE_GAME_CALL *)(uint8_t* hit);
using GlassMayBeHitFn = uint32_t (VISE_GAME_CALL *)(uint8_t* car, int piece, uint32_t even_open, uint8_t* open);
using GlassPieceHitFn = uint32_t (VISE_GAME_CALL *)(uint8_t* piece, const float* pos, uint32_t close_by);
using GlassThrownFn = uint32_t (VISE_GAME_CALL *)(uint8_t* person, uint8_t* car, void* hit,
                                   float force, float limit, uint32_t always);

using StateOfFn = uint8_t* (VISE_GAME_CALL *)(uint32_t car_number);
using PiecesOfFn = uint8_t* (VISE_GAME_CALL *)(uint8_t* car);
using BoneOfFn = int (VISE_GAME_CALL *)(uint8_t* pieces, uint32_t bone_number);
using PiecesForFn = void* (VISE_GAME_CALL *)(uint32_t car_number);
using WindowPieceFn = uint32_t (VISE_GAME_CALL *)(void* pieces, int window_id);
using PieceGoneFn = uint32_t (VISE_GAME_CALL *)(uint32_t car_number, uint32_t piece);
using ResolveVehicleFn = uintptr_t (VISE_GAME_CALL *)(const uint64_t* guid16);
using ResolveGuidFn = uintptr_t (VISE_GAME_CALL *)(const EntityPoolHandle* guid);

void VISE_GAME_CALL live_crumple_step_detour(uint8_t* metal, float dt, void* corners)
{
    auto* mgr = g_active_durability_manager.load(std::memory_order_acquire);
    if (mgr != nullptr)
        mgr->on_live_crumple_step(metal, dt, corners);
}

void VISE_GAME_CALL live_take_hit_detour(uint8_t* hit)
{
    auto* mgr = g_active_durability_manager.load(std::memory_order_acquire);
    if (mgr != nullptr)
        mgr->on_live_take_hit(hit);
}

uint32_t VISE_GAME_CALL live_may_be_hit_detour(uint8_t* car, int piece, uint32_t even_open, uint8_t* open)
{
    auto* mgr = g_active_durability_manager.load(std::memory_order_acquire);
    return mgr != nullptr ? mgr->on_live_may_be_hit(car, piece, even_open, open) : 0u;
}

uint32_t VISE_GAME_CALL live_glass_hit_detour(uint8_t* piece, const float* pos, uint32_t close_by)
{
    auto* mgr = g_active_durability_manager.load(std::memory_order_acquire);
    return mgr != nullptr ? mgr->on_live_glass_hit(piece, pos, close_by) : 0u;
}

uint32_t VISE_GAME_CALL live_thrown_detour(uint8_t* person, uint8_t* car, void* hit,
                            float force, float limit, uint32_t always)
{
    auto* mgr = g_active_durability_manager.load(std::memory_order_acquire);
    return mgr != nullptr ? mgr->on_live_thrown(person, car, hit, force, limit, always) : 0u;
}

struct LiveGameCallEnv {
    void* state_of = nullptr;
    void* pieces_of = nullptr;
    void* bone_of = nullptr;
    void* pieces_for = nullptr;
    void* window_piece = nullptr;
    void* piece_gone = nullptr;
    std::atomic<void*>* take_hit_orig = nullptr;
    std::atomic<void*>* may_be_hit_orig = nullptr;
    std::atomic<void*>* glass_hit_orig = nullptr;
    std::atomic<void*>* thrown_orig = nullptr;
    std::atomic<uint64_t>* faults = nullptr;
};

struct StateOfCall {
    StateOfFn fn = nullptr;
    uint32_t number = 0u;
    uint8_t* out = nullptr;
};

void call_state_of_thunk(void* arg)
{
    auto* c = static_cast<StateOfCall*>(arg);
    c->out = c->fn(c->number);
}

struct PiecesOfCall {
    PiecesOfFn fn = nullptr;
    uint8_t* car = nullptr;
    uint8_t* out = nullptr;
};

void call_pieces_of_thunk(void* arg)
{
    auto* c = static_cast<PiecesOfCall*>(arg);
    c->out = c->fn(c->car);
}

struct BoneOfCall {
    BoneOfFn fn = nullptr;
    uint8_t* pieces = nullptr;
    uint32_t bone_number = 0u;
    int out = -1;
};

void call_bone_of_thunk(void* arg)
{
    auto* c = static_cast<BoneOfCall*>(arg);
    c->out = c->fn(c->pieces, c->bone_number);
}

struct PiecesForCall {
    PiecesForFn fn = nullptr;
    uint32_t car_number = 0u;
    void* out = nullptr;
};

void call_pieces_for_thunk(void* arg)
{
    auto* c = static_cast<PiecesForCall*>(arg);
    c->out = c->fn(c->car_number);
}

struct WindowPieceCall {
    WindowPieceFn fn = nullptr;
    void* pieces = nullptr;
    int window_id = 0;
    uint32_t out = kGlassInvalidPieceId;
};

void call_window_piece_thunk(void* arg)
{
    auto* c = static_cast<WindowPieceCall*>(arg);
    c->out = c->fn(c->pieces, c->window_id);
}

struct PieceGoneCall {
    PieceGoneFn fn = nullptr;
    uint32_t car_number = 0u;
    uint32_t piece = 0u;
    uint32_t out = 1u;
};

void call_piece_gone_thunk(void* arg)
{
    auto* c = static_cast<PieceGoneCall*>(arg);
    c->out = c->fn(c->car_number, c->piece);
}

struct ResolveVehCall {
    ResolveVehicleFn fn = nullptr;
    const uint64_t* guid16 = nullptr;
    uintptr_t out = 0u;
};

void call_resolve_veh_thunk(void* arg)
{
    auto* c = static_cast<ResolveVehCall*>(arg);
    c->out = c->fn(c->guid16);
}

struct ResolveGuidCall {
    ResolveGuidFn fn = nullptr;
    const EntityPoolHandle* guid = nullptr;
    uintptr_t out = 0u;
};

void call_resolve_guid_thunk(void* arg)
{
    auto* c = static_cast<ResolveGuidCall*>(arg);
    c->out = c->fn(c->guid);
}

void live_glass_take_hit_orig(uint8_t* hit, void* user)
{
    auto* env = static_cast<LiveGameCallEnv*>(user);
    void* const raw = env->take_hit_orig->load(std::memory_order_acquire);
    if (raw != nullptr) {
        GlassTakeHitFn fn = nullptr;
        std::memcpy(&fn, &raw, sizeof(fn));
        fn(hit);
    }
}

uint32_t live_glass_may_be_hit_orig(uint8_t* car, int piece, uint32_t even_open,
                                    uint8_t* open, void* user)
{
    auto* env = static_cast<LiveGameCallEnv*>(user);
    void* const raw = env->may_be_hit_orig->load(std::memory_order_acquire);
    if (raw == nullptr)
        return 0u;
    GlassMayBeHitFn fn = nullptr;
    std::memcpy(&fn, &raw, sizeof(fn));
    return fn(car, piece, even_open, open);
}

uint32_t live_glass_piece_hit_orig(uint8_t* piece, const float* pos, uint32_t close_by,
                                   void* user)
{
    auto* env = static_cast<LiveGameCallEnv*>(user);
    void* const raw = env->glass_hit_orig->load(std::memory_order_acquire);
    if (raw == nullptr)
        return 0u;
    GlassPieceHitFn fn = nullptr;
    std::memcpy(&fn, &raw, sizeof(fn));
    return fn(piece, pos, close_by);
}

uint32_t live_glass_thrown_orig(uint8_t* person, uint8_t* car, void* hit,
                                float force, float limit, uint32_t always, void* user)
{
    auto* env = static_cast<LiveGameCallEnv*>(user);
    void* const raw = env->thrown_orig->load(std::memory_order_acquire);
    if (raw == nullptr)
        return 0u;
    GlassThrownFn fn = nullptr;
    std::memcpy(&fn, &raw, sizeof(fn));
    return fn(person, car, hit, force, limit, always);
}

bool live_glass_bulletproof(uint32_t car_number, void* user)
{
    auto* env = static_cast<LiveGameCallEnv*>(user);
    if (env->state_of == nullptr)
        return false;
    StateOfCall call{};
    std::memcpy(&call.fn, &env->state_of, sizeof(call.fn));
    call.number = car_number;
    if (invoke_guarded(&call_state_of_thunk, &call).faulted) {
        env->faults->fetch_add(1u, std::memory_order_relaxed);
        return false;
    }
    if (call.out == nullptr)
        return false;
    uint32_t flags = 0u;
    if (!default_entity_pool_read(
            reinterpret_cast<uintptr_t>(call.out) + kVehicleStateFlagsOffset,
            &flags, sizeof(flags)))
        return false;
    return is_vehicle_state_bulletproof(flags);
}

bool live_glass_has_windscreen(uint32_t car_number, void* user)
{
    auto* env = static_cast<LiveGameCallEnv*>(user);
    if (env->pieces_for == nullptr || env->window_piece == nullptr || env->piece_gone == nullptr)
        return false;

    PiecesForCall pf{};
    std::memcpy(&pf.fn, &env->pieces_for, sizeof(pf.fn));
    pf.car_number = car_number;
    if (invoke_guarded(&call_pieces_for_thunk, &pf).faulted) {
        env->faults->fetch_add(1u, std::memory_order_relaxed);
        return false;
    }
    if (pf.out == nullptr)
        return false;

    WindowPieceCall wp{};
    std::memcpy(&wp.fn, &env->window_piece, sizeof(wp.fn));
    wp.pieces = pf.out;
    wp.window_id = kWindowBoneWindscreen;
    if (invoke_guarded(&call_window_piece_thunk, &wp).faulted) {
        env->faults->fetch_add(1u, std::memory_order_relaxed);
        return false;
    }
    const uint16_t piece_id = static_cast<uint16_t>(wp.out & 0xFFFFu);
    if (piece_id == kGlassInvalidPieceId)
        return false;

    PieceGoneCall pg{};
    std::memcpy(&pg.fn, &env->piece_gone, sizeof(pg.fn));
    pg.car_number = car_number;
    pg.piece = static_cast<uint32_t>(piece_id);
    if (invoke_guarded(&call_piece_gone_thunk, &pg).faulted) {
        env->faults->fetch_add(1u, std::memory_order_relaxed);
        return false;
    }
    return (pg.out & 0xFFu) == 0u;
}

bool live_glass_is_window(uint8_t* car, int16_t piece, void* user)
{
    auto* env = static_cast<LiveGameCallEnv*>(user);
    if (car == nullptr || piece < 0 || env->pieces_of == nullptr || env->bone_of == nullptr)
        return false;

    PiecesOfCall po{};
    std::memcpy(&po.fn, &env->pieces_of, sizeof(po.fn));
    po.car = car;
    if (invoke_guarded(&call_pieces_of_thunk, &po).faulted) {
        env->faults->fetch_add(1u, std::memory_order_relaxed);
        return false;
    }
    if (po.out == nullptr)
        return false;

    uintptr_t all_ptr = 0u;
    if (!default_entity_pool_read(
            reinterpret_cast<uintptr_t>(po.out) + kPiecesExtraOffset,
            &all_ptr, sizeof(all_ptr)) || all_ptr == 0u)
        return false;

    uintptr_t rows_ptr = 0u;
    uint16_t count = 0u;
    if (!default_entity_pool_read(all_ptr + kPiecesRowsOffset, &rows_ptr, sizeof(rows_ptr)) ||
        !default_entity_pool_read(all_ptr + kPiecesCountOffset, &count, sizeof(count)) ||
        rows_ptr == 0u || static_cast<uint16_t>(piece) >= count)
        return false;

    uintptr_t model_ptr = 0u;
    if (!default_entity_pool_read(
            reinterpret_cast<uintptr_t>(car) + entity_archetype_offset,
            &model_ptr, sizeof(model_ptr)) || model_ptr == 0u)
        return false;

    uintptr_t bones_holder = 0u;
    uintptr_t bones_ptr = 0u;
    if (!default_entity_pool_read(model_ptr + kVehicleModelBonesPtrOffset,
                                  &bones_holder, sizeof(bones_holder)) ||
        bones_holder == 0u ||
        !default_entity_pool_read(bones_holder, &bones_ptr, sizeof(bones_ptr)) ||
        bones_ptr == 0u)
        return false;

    uint32_t bone_number = 0u;
    const uintptr_t row_addr =
        rows_ptr + static_cast<std::size_t>(piece) * kPiecesRowStride + kPiecesRowBoneNumOffset;
    if (!default_entity_pool_read(row_addr, &bone_number, sizeof(bone_number)))
        return false;

    BoneOfCall bo{};
    std::memcpy(&bo.fn, &env->bone_of, sizeof(bo.fn));
    bo.pieces = po.out;
    bo.bone_number = bone_number;
    if (invoke_guarded(&call_bone_of_thunk, &bo).faulted) {
        env->faults->fetch_add(1u, std::memory_order_relaxed);
        return false;
    }
    if (bo.out < 0)
        return false;

    for (int w = kWindowBoneWindscreen; w <= kWindowBoneLast; ++w) {
        int16_t bone = -1;
        if (!default_entity_pool_read(
                bones_ptr + static_cast<std::size_t>(w) * sizeof(int16_t),
                &bone, sizeof(bone)))
            return false;
        if (static_cast<int>(bone) == bo.out)
            return true;
    }
    return false;
}

bool live_glass_readable(const void* ptr, std::size_t bytes, void*) noexcept
{
    if (ptr == nullptr || bytes == 0u)
        return false;
#if VISE_NEAR_HOOK_WIN64
    return win32_pages_have_access(ptr, bytes, false, false);
#else
    return pengvin_vise_memory_readable(reinterpret_cast<std::uintptr_t>(ptr), bytes);
#endif
}

bool live_glass_read_bytes(const void* ptr, void* dst, std::size_t bytes, void*) noexcept
{
    return safe_read_memory(ptr, dst, bytes);
}

bool live_glass_write_byte(uint8_t* ptr, uint8_t value, void*) noexcept
{
    return safe_write_memory(ptr, &value, sizeof(value));
}
#endif // VISE_NEAR_HOOK_WIN64

// C-ABI bridge trampolines.
int32_t VISE_CALL bridge_is_available(void* ctx)
{
    auto* mgr = static_cast<VehicleDurabilityManager*>(ctx);
    return (mgr != nullptr && mgr->is_available()) ? 1 : 0;
}

vise_status_t VISE_CALL bridge_add_crumple_rule(void* ctx,
                                                uint64_t owner_tag,
                                                const vise_crumple_rule_v1* rule)
{
    auto* mgr = static_cast<VehicleDurabilityManager*>(ctx);
    if (mgr == nullptr || rule == nullptr || rule->size < sizeof(vise_crumple_rule_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->add_crumple_rule(owner_tag, *rule);
}

vise_status_t VISE_CALL bridge_remove_crumple_rule(void* ctx,
                                                   uint64_t owner_tag,
                                                   const char* rule_id)
{
    auto* mgr = static_cast<VehicleDurabilityManager*>(ctx);
    if (mgr == nullptr || rule_id == nullptr)
        return VISE_ERR_INVALID_ARG;
    return mgr->remove_crumple_rule(owner_tag, rule_id);
}

uint32_t VISE_CALL bridge_clear_owner_rules(void* ctx, uint64_t owner_tag)
{
    auto* mgr = static_cast<VehicleDurabilityManager*>(ctx);
    return mgr != nullptr ? mgr->clear_owner_rules(owner_tag) : 0u;
}

vise_status_t VISE_CALL bridge_set_vehicle_dent_scale(void* ctx,
                                                      uint64_t,
                                                      uint64_t,
                                                      uint64_t,
                                                      float)
{
    if (ctx == nullptr)
        return VISE_ERR_INVALID_ARG;
    // Per spec, no verified CVehicle* <-> metal* offset exists in 1.0.2.1.
    // Never guess C01+0x3C0; return VISE_ERR_NOT_SUPPORTED cleanly.
    return VISE_ERR_NOT_SUPPORTED;
}

vise_status_t VISE_CALL bridge_set_glass_crash_safe(void* ctx,
                                                    uint64_t owner_tag,
                                                    int32_t enabled)
{
    auto* mgr = static_cast<VehicleDurabilityManager*>(ctx);
    if (mgr == nullptr)
        return VISE_ERR_INVALID_ARG;
    return mgr->set_glass_crash_safe(owner_tag, enabled != 0);
}

vise_status_t VISE_CALL bridge_set_windscreen_eject_safe(void* ctx,
                                                         uint64_t owner_tag,
                                                         int32_t enabled)
{
    auto* mgr = static_cast<VehicleDurabilityManager*>(ctx);
    if (mgr == nullptr)
        return VISE_ERR_INVALID_ARG;
    return mgr->set_windscreen_eject_safe(owner_tag, enabled != 0);
}

vise_status_t VISE_CALL bridge_stats(void* ctx, vise_durability_stats_v1* out)
{
    auto* mgr = static_cast<VehicleDurabilityManager*>(ctx);
    if (mgr == nullptr || out == nullptr || out->size < sizeof(vise_durability_stats_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->get_stats(*out);
}

} // namespace

// ---------------------------------------------------------------------------
// Portable pure-logic crumple scaling
// ---------------------------------------------------------------------------

CrumpleStepResult apply_crumple_step_scaling(CrumpleStepView& step) noexcept
{
    CrumpleStepResult result{};
    if (step.count <= 0 || step.count > kCrumpleMost || step.rows == nullptr)
        return result;

    for (int i = 0; i < step.count; ++i) {
        CrumpleRowView& row = step.rows[i];

        float rule_share = 1.0f;
        bool matched = match_crumple_rule(row.soft, step.rules, step.rule_count,
                                          step.use_builtin_grades, rule_share);
        const bool has_override = step.metal_scale_set && step.metal_scale != 1.0f;

        if ((row.flags & kCrumpleSkipFlags) != 0u) {
            if (matched || has_override)
                ++result.skipped_locked;
            continue;
        }

        float share = 1.0f;
        if (matched) {
            share = step.metal_scale_set ? (rule_share * step.metal_scale) : rule_share;
        } else if (has_override) {
            share = step.metal_scale;
        } else {
            ++result.skipped_no_rule;
            continue;
        }

        if (!std::isfinite(share)) {
            ++result.non_finite_kept;
            continue;
        }
        share = std::clamp(share, 0.0f, 1.0f);

        const double row_wanted = compute_row_new_bend(row.before, row.now);

        if (share != 1.0f) {
            for (int f = 0; f < kCrumpleFloats; ++f) {
                const float delta = row.now[f] - row.before[f];
                const float v = row.before[f] + delta * share;
                if (std::isfinite(v)) {
                    row.now[f] = v;
                } else {
                    ++result.non_finite_kept;
                }
            }
        }

        const double row_kept = compute_row_new_bend(row.before, row.now);
        result.wanted += row_wanted;
        result.kept += row_kept;
        ++result.scaled_rows;
    }

    return result;
}

CrumpleRawStepOutcome run_crumple_step_on_buffer(
    uint8_t* metal,
    float dt,
    void* corners,
    const CrumpleRule* rules,
    int rule_count,
    bool use_builtin_grades,
    float metal_scale,
    bool metal_scale_set,
    const CrumpleRawStepCallbacks& callbacks,
    void* user) noexcept
{
    CrumpleRawStepOutcome outcome{};

    const auto call_original = [&]() noexcept {
        if (callbacks.original_step != nullptr) {
            CrumpleDepthScope depth_guard;
            callbacks.original_step(metal, dt, corners, user);
        }
    };

    const bool has_rules = use_builtin_grades || (rules != nullptr && rule_count > 0);
    const bool has_override = metal_scale_set && metal_scale != 1.0f;
    if (!has_rules && !has_override) {
        outcome.fast_forwarded = true;
        call_original();
        return outcome;
    }

    if (g_crumple_step_depth != 0u) {
        outcome.fast_forwarded = true;
        if (callbacks.original_step != nullptr)
            callbacks.original_step(metal, dt, corners, user);
        return outcome;
    }

    if (metal == nullptr) {
        outcome.rejected = true;
        call_original();
        return outcome;
    }

    const auto read_mem = [&](const void* src, void* dst, std::size_t len) noexcept -> bool {
        if (callbacks.read_bytes != nullptr)
            return callbacks.read_bytes(src, dst, len, user);
        std::memcpy(dst, src, len);
        return true;
    };

    const auto write_mem = [&](void* dst, const void* src, std::size_t len) noexcept -> bool {
        if (callbacks.write_bytes != nullptr)
            return callbacks.write_bytes(dst, src, len, user);
        std::memcpy(dst, src, len);
        return true;
    };

    // Guard A: read count (+0x24) and rows pointer (+0x28).
    uint8_t hdr_bytes[12]{};
    if (!read_mem(metal + kCrumpleCountOffset, hdr_bytes, sizeof(hdr_bytes))) {
        outcome.faulted = true;
        call_original();
        return outcome;
    }

    const int32_t count = load_pod<int32_t>(hdr_bytes);
    const uintptr_t rows_addr = load_pod<uintptr_t>(hdr_bytes + 4u);
    if (count < 1 || count > kCrumpleMost || rows_addr == 0u) {
        outcome.rejected = true;
        call_original();
        return outcome;
    }

    auto* const rows_base = reinterpret_cast<uint8_t*>(rows_addr);

    // Pre-scan (flags, soft) only so stock vehicles skip the bend float snapshot.
    std::array<CrumpleRowView, kCrumpleMost> views{};
    std::array<bool, kCrumpleMost> eligible{};
    int eligible_count = 0;
    int prescan_locked = 0;
    int prescan_no_rule = 0;

    for (int i = 0; i < count; ++i) {
        uint8_t row_hdr[8]{};
        const uint8_t* const row_ptr = rows_base + static_cast<std::size_t>(i) * kCrumpleRowStride;
        if (!read_mem(row_ptr, row_hdr, sizeof(row_hdr))) {
            outcome.faulted = true;
            call_original();
            return outcome;
        }
        views[static_cast<std::size_t>(i)].flags = row_hdr[kCrumpleRowFlagsOffset];
        views[static_cast<std::size_t>(i)].soft =
            load_pod<float>(row_hdr + kCrumpleRowSoftnessOffset);

        float dummy_share = 1.0f;
        const bool matched = match_crumple_rule(views[static_cast<std::size_t>(i)].soft,
                                                rules, rule_count, use_builtin_grades,
                                                dummy_share);
        if ((views[static_cast<std::size_t>(i)].flags & kCrumpleSkipFlags) != 0u) {
            if (matched || has_override)
                ++prescan_locked;
            continue;
        }
        if (matched || has_override) {
            eligible[static_cast<std::size_t>(i)] = true;
            ++eligible_count;
        } else {
            ++prescan_no_rule;
        }
    }

    if (eligible_count == 0) {
        outcome.scaling.skipped_locked = prescan_locked;
        outcome.scaling.skipped_no_rule = prescan_no_rule;
        call_original();
        return outcome;
    }

    // Guard B: snapshot before[29] for all eligible rows.
    outcome.snapshotted = true;
    if (callbacks.on_snapshot != nullptr)
        callbacks.on_snapshot(count, user);

    for (int i = 0; i < count; ++i) {
        if (!eligible[static_cast<std::size_t>(i)])
            continue;
        const uint8_t* const bend_ptr =
            rows_base + static_cast<std::size_t>(i) * kCrumpleRowStride + kCrumpleBendOffset;
        if (!read_mem(bend_ptr, views[static_cast<std::size_t>(i)].before,
                      sizeof(views[static_cast<std::size_t>(i)].before))) {
            outcome.faulted = true;
            call_original();
            return outcome;
        }
    }

    // Invoke original step outside the read guards so game exceptions are never swallowed.
    call_original();

    // Guard C: re-read post-step now[29] for eligible rows.
    std::array<std::array<float, kCrumpleFloats>, kCrumpleMost> raw_now{};
    for (int i = 0; i < count; ++i) {
        if (!eligible[static_cast<std::size_t>(i)])
            continue;
        const uint8_t* const bend_ptr =
            rows_base + static_cast<std::size_t>(i) * kCrumpleRowStride + kCrumpleBendOffset;
        if (!read_mem(bend_ptr, views[static_cast<std::size_t>(i)].now,
                      sizeof(views[static_cast<std::size_t>(i)].now))) {
            outcome.faulted = true;
            return outcome;
        }
        std::memcpy(raw_now[static_cast<std::size_t>(i)].data(),
                    views[static_cast<std::size_t>(i)].now,
                    sizeof(views[static_cast<std::size_t>(i)].now));
    }

    CrumpleStepView step_view{};
    step_view.count = count;
    step_view.rows = views.data();
    step_view.rules = rules;
    step_view.rule_count = rule_count;
    step_view.metal_scale = metal_scale;
    step_view.metal_scale_set = metal_scale_set;
    step_view.use_builtin_grades = use_builtin_grades;

    outcome.scaling = apply_crumple_step_scaling(step_view);

    // Guard D: write back only floats whose bits changed.
    for (int i = 0; i < count; ++i) {
        if (!eligible[static_cast<std::size_t>(i)])
            continue;
        uint8_t* const bend_ptr =
            rows_base + static_cast<std::size_t>(i) * kCrumpleRowStride + kCrumpleBendOffset;
        for (int f = 0; f < kCrumpleFloats; ++f) {
            const float updated = views[static_cast<std::size_t>(i)].now[f];
            const float original = raw_now[static_cast<std::size_t>(i)][static_cast<std::size_t>(f)];
            if (std::memcmp(&updated, &original, sizeof(float)) == 0)
                continue;
            if (!write_mem(bend_ptr + static_cast<std::size_t>(f) * sizeof(float),
                           &updated, sizeof(float))) {
                outcome.faulted = true;
                return outcome;
            }
        }
    }

    return outcome;
}

// ---------------------------------------------------------------------------
// Portable crash-glass & windscreen-ejection predicates & dispatchers
// ---------------------------------------------------------------------------

bool is_crash_glass_hit(const uint8_t* hit, std::size_t len) noexcept
{
    if (hit == nullptr || len < kGlassHitRecordSize)
        return false;
    const uint32_t instigator =
        load_pod<uint32_t>(hit + kGlassHitInstigatorOffset) & kGlassInstigatorMask;
    if (instigator != kGlassInstigatorEmpty)
        return false;
    const uint32_t weapon = load_pod<uint32_t>(hit + kGlassHitWeaponOffset);
    if (weapon != kGlassCrashWeaponSentinel)
        return false;
    const uint32_t secondary = load_pod<uint32_t>(hit + kGlassHitSecondaryOffset);
    const uint32_t tertiary = load_pod<uint32_t>(hit + kGlassHitTertiaryOffset);
    return secondary == 0u && tertiary == 0u;
}

bool is_whole_window_hit_pos(const float* pos) noexcept
{
    if (pos == nullptr)
        return false;
    uint32_t bits[3]{};
    std::memcpy(bits, pos, sizeof(bits));
    return bits[0] == kGlassFltMaxBits &&
           bits[1] == kGlassFltMaxBits &&
           bits[2] == kGlassFltMaxBits;
}

uint32_t current_crash_glass_depth() noexcept
{
    return g_crash_glass_depth;
}

CrashGlassDepthScope::CrashGlassDepthScope() noexcept
{
    ++g_crash_glass_depth;
}

CrashGlassDepthScope::~CrashGlassDepthScope() noexcept
{
    if (g_crash_glass_depth > 0u)
        --g_crash_glass_depth;
}

bool GlassPolicySnapshot::wants_crash_glass(uintptr_t vehicle_ptr,
                                            uint32_t vehicle_number) const noexcept
{
    for (const auto& entry : overrides) {
        const bool match_ptr = (vehicle_ptr != 0u && entry.vehicle_ptr == vehicle_ptr);
        const bool match_num = (vehicle_number != 0u && entry.vehicle_number == vehicle_number);
        if ((match_ptr || match_num) && entry.crash_glass_immune.has_value())
            return *entry.crash_glass_immune;
    }
    return global_crash_glass;
}

bool GlassPolicySnapshot::wants_windscreen_eject(uintptr_t vehicle_ptr,
                                                 uint32_t vehicle_number) const noexcept
{
    for (const auto& entry : overrides) {
        const bool match_ptr = (vehicle_ptr != 0u && entry.vehicle_ptr == vehicle_ptr);
        const bool match_num = (vehicle_number != 0u && entry.vehicle_number == vehicle_number);
        if ((match_ptr || match_num) && entry.windscreen_eject_immune.has_value())
            return *entry.windscreen_eject_immune;
    }
    return global_windscreen_eject;
}

GlassRuntimeState::GlassRuntimeState()
{
    policy.store(std::make_shared<const GlassPolicySnapshot>(), std::memory_order_release);
}

namespace {

bool glass_read_bytes(const GlassHooks& hooks,
                      void* user,
                      const void* ptr,
                      void* dst,
                      std::size_t bytes) noexcept
{
    if (ptr == nullptr || dst == nullptr || bytes == 0u)
        return false;
    if (hooks.read_bytes != nullptr)
        return hooks.read_bytes(ptr, dst, bytes, user);
    if (hooks.readable != nullptr && !hooks.readable(ptr, bytes, user))
        return false;
    std::memcpy(dst, ptr, bytes);
    return true;
}

} // namespace

void glass_dispatch_take_hit(GlassRuntimeState& rt,
                             const GlassHooks& hooks,
                             void* user,
                             uint8_t* hit) noexcept
{
    const auto passthrough = [&]() noexcept {
        if (hooks.take_hit != nullptr)
            hooks.take_hit(hit, user);
    };

    if (rt.shutting_down.load(std::memory_order_acquire) ||
        rt.take_hit_disabled.load(std::memory_order_acquire) ||
        !rt.any_policy_active.load(std::memory_order_acquire)) {
        passthrough();
        return;
    }

    auto snap = rt.policy.load(std::memory_order_acquire);
    if (!snap || (!snap->global_crash_glass && !snap->any_crash_override)) {
        snap.reset();
        passthrough();
        return;
    }

    uint8_t hit_copy[kGlassHitRecordSize]{};
    if (!glass_read_bytes(hooks, user, hit, hit_copy, sizeof(hit_copy))) {
        snap.reset();
        passthrough();
        return;
    }

    const uint32_t vehicle_num = load_pod<uint32_t>(hit_copy + kGlassHitVehicleNumOffset);
    const bool want = snap->wants_crash_glass(0u, vehicle_num);
    snap.reset();

    if (!want || !is_crash_glass_hit(hit_copy, sizeof(hit_copy))) {
        passthrough();
        return;
    }

    rt.glass_hits.fetch_add(1u, std::memory_order_relaxed);

    if (hooks.bulletproof == nullptr || !hooks.bulletproof(vehicle_num, user)) {
        passthrough();
        return;
    }

    FaultReport report{};
    {
        CrashGlassDepthScope depth_guard;
        TakeHitCallCtx call_ctx{hooks.take_hit, hit, user};
        const auto guard_fn =
            (hooks.invoke_guarded_fn != nullptr) ? hooks.invoke_guarded_fn : &invoke_guarded;
        report = guard_fn(&invoke_take_hit_thunk, &call_ctx);
    }

    if (report.faulted) {
        rt.faults.fetch_add(1u, std::memory_order_relaxed);
        rt.take_hit_disabled.store(true, std::memory_order_release);
        if (rt.on_fault != nullptr) {
            void* target_ptr = nullptr;
            std::memcpy(&target_ptr, &hooks.take_hit, sizeof(target_ptr));
            rt.on_fault("glass.take_hit", target_ptr, report);
        }
    }
}

uint32_t glass_dispatch_may_be_hit(GlassRuntimeState& rt,
                                   const GlassHooks& hooks,
                                   void* user,
                                   uint8_t* car,
                                   int piece,
                                   uint32_t even_open,
                                   uint8_t* open) noexcept
{
    const uint32_t may =
        hooks.may_be_hit != nullptr ? hooks.may_be_hit(car, piece, even_open, open, user) : 0u;

    [[maybe_unused]] LastErrorGuard last_error_guard;

    if (rt.shutting_down.load(std::memory_order_acquire) ||
        rt.may_be_hit_disabled.load(std::memory_order_acquire))
        return may;

    if (g_crash_glass_depth == 0u || (may & 0xFFu) == 0u || car == nullptr)
        return may;

    uint8_t car_copy[kVehicleMinRecordSize]{};
    if (!glass_read_bytes(hooks, user, car, car_copy, sizeof(car_copy)))
        return may;

    if (car_copy[entity_type_offset] != entity_type_vehicle)
        return may;

    const uint32_t car_number = load_pod<uint32_t>(car_copy + kVehicleNumberOffset);
    auto snap = rt.policy.load(std::memory_order_acquire);
    const bool want =
        snap && snap->wants_crash_glass(reinterpret_cast<uintptr_t>(car), car_number);
    snap.reset();
    if (!want)
        return may;

    if (piece < std::numeric_limits<int16_t>::min() ||
        piece > std::numeric_limits<int16_t>::max())
        return may;

    if (hooks.is_window == nullptr ||
        !hooks.is_window(car, static_cast<int16_t>(piece), user))
        return may;

    rt.windows_spared.fetch_add(1u, std::memory_order_relaxed);
    return 0u;
}

uint32_t glass_dispatch_piece_hit(GlassRuntimeState& rt,
                                  const GlassHooks& hooks,
                                  void* user,
                                  uint8_t* piece,
                                  const float* pos,
                                  uint32_t close_by) noexcept
{
    if (!rt.shutting_down.load(std::memory_order_acquire) &&
        !rt.glass_hit_disabled.load(std::memory_order_acquire) &&
        rt.any_policy_active.load(std::memory_order_acquire) &&
        piece != nullptr && pos != nullptr) {
        auto snap = rt.policy.load(std::memory_order_acquire);
        const bool active = snap && (snap->global_crash_glass || snap->any_crash_override);
        snap.reset();

        if (active) {
            uint8_t piece_copy[kGlassPieceMinSize]{};
            float pos_copy[3]{};
            if (glass_read_bytes(hooks, user, piece, piece_copy, sizeof(piece_copy)) &&
                glass_read_bytes(hooks, user, pos, pos_copy, sizeof(pos_copy))) {
                const uint8_t flags = piece_copy[kGlassPieceFlagsOffset];
                const uint8_t kind = piece_copy[kGlassPieceKindOffset];
                if ((flags & (kGlassFlagCrashed | kGlassFlagClosing)) == kGlassFlagCrashed &&
                    (kind & kGlassKindUnbreakable) != 0u &&
                    !is_whole_window_hit_pos(pos_copy)) {
                    const uint8_t updated = static_cast<uint8_t>(flags & ~kGlassFlagCrashed);
                    bool wrote = true;
                    if (hooks.write_byte != nullptr)
                        wrote = hooks.write_byte(piece + kGlassPieceFlagsOffset, updated, user);
                    else
                        piece[kGlassPieceFlagsOffset] = updated;
                    if (wrote)
                        rt.marks_restored.fetch_add(1u, std::memory_order_relaxed);
                }
            }
        }
    }

    return hooks.glass_hit != nullptr ? hooks.glass_hit(piece, pos, close_by, user) : 0u;
}

uint32_t glass_dispatch_thrown(GlassRuntimeState& rt,
                               const GlassHooks& hooks,
                               void* user,
                               uint8_t* person,
                               uint8_t* car,
                               void* hit,
                               float force,
                               float limit,
                               uint32_t always) noexcept
{
    const uint32_t out =
        hooks.thrown != nullptr
            ? hooks.thrown(person, car, hit, force, limit, always, user)
            : 0u;

    if ((out & 0xFFu) == 0u)
        return out;

    if (rt.shutting_down.load(std::memory_order_acquire) ||
        rt.thrown_disabled.load(std::memory_order_acquire) ||
        !rt.any_policy_active.load(std::memory_order_acquire))
        return out;

    uint8_t car_copy[kVehicleMinRecordSize]{};
    if (!glass_read_bytes(hooks, user, car, car_copy, sizeof(car_copy)))
        return out;

    if (car_copy[entity_type_offset] != entity_type_vehicle)
        return out;

    const uint32_t car_number = load_pod<uint32_t>(car_copy + kVehicleNumberOffset);
    auto snap = rt.policy.load(std::memory_order_acquire);
    const bool want =
        snap && snap->wants_windscreen_eject(reinterpret_cast<uintptr_t>(car), car_number);
    snap.reset();
    if (!want)
        return out;

    const bool bp = (hooks.bulletproof != nullptr) && hooks.bulletproof(car_number, user);
    const bool ws = bp && (hooks.has_windscreen != nullptr) &&
                    hooks.has_windscreen(car_number, user);
    if (bp && ws) {
        rt.ejections_blocked.fetch_add(1u, std::memory_order_relaxed);
        return 0u;
    }

    rt.ejections_allowed.fetch_add(1u, std::memory_order_relaxed);
    return out;
}

// ---------------------------------------------------------------------------
// Cooperative E9 / FF 25 chaining planner & Windows x64 hook wrapper
// ---------------------------------------------------------------------------

GlassChainPlan plan_glass_hook_site(std::uintptr_t site,
                                    std::uintptr_t detour,
                                    std::span<const uint8_t> stock_signature,
                                    std::size_t stock_patch_len,
                                    HookCodeReader read,
                                    void* read_user,
                                    std::uintptr_t image_base,
                                    std::size_t image_size) noexcept
{
    GlassChainPlan refused{};
    if (read == nullptr || site == 0u || detour == 0u ||
        stock_patch_len < InlineHook::min_patch_len ||
        stock_patch_len > stock_signature.size() ||
        stock_signature.size() > InlineHook::max_patch_len ||
        !code_address_sane(site, stock_signature.size()))
        return refused;

    if (detour >= site && detour < site + stock_patch_len)
        return refused;

    std::array<uint8_t, InlineHook::max_patch_len> live{};
    if (!read(site, std::span(live).first(stock_signature.size()), read_user))
        return refused;

    if (std::equal(stock_signature.begin(), stock_signature.end(), live.begin())) {
        return GlassChainPlan{GlassChainMode::stock, stock_patch_len, stock_patch_len, 0u};
    }

    const auto probe_successor = [&](std::uintptr_t target) noexcept -> bool {
        if (!code_address_sane(target, 1u))
            return false;
        if (target == detour)
            return false;
        if (target >= site && target < site + stock_patch_len)
            return false;
        std::array<uint8_t, 1> probe{};
        return read(target, probe, read_user);
    };

    // Case 1: 5-byte foreign E9 rel32.
    if (live[0] == 0xE9u) {
        const int32_t disp = load_pod<int32_t>(live.data() + 1u);
        const int64_t next_signed = static_cast<int64_t>(site) + 5 + static_cast<int64_t>(disp);
        if (next_signed <= 0)
            return refused;
        const auto successor = static_cast<std::uintptr_t>(next_signed);
        if (!probe_successor(successor))
            return refused;
        return GlassChainPlan{GlassChainMode::cave_rel32, 5u, 5u, successor};
    }

    // Case 2: FF 25 [rip + disp32] indirect jump (either inline 14B or external 6B slot).
    if (live[0] == 0xFFu && live[1] == 0x25u) {
        const int32_t disp = load_pod<int32_t>(live.data() + 2u);
        const int64_t slot_signed = static_cast<int64_t>(site) + 6 + static_cast<int64_t>(disp);
        if (slot_signed <= 0)
            return refused;
        const auto slot = static_cast<std::uintptr_t>(slot_signed);
        const bool inline_slot = (slot == site + 6u);

        if (!inline_slot && slot < site + stock_patch_len && slot + sizeof(uint64_t) > site)
            return refused;

        uint64_t successor_u64 = 0u;
        if (inline_slot) {
            successor_u64 = load_pod<uint64_t>(live.data() + 6u);
        } else {
            std::array<uint8_t, sizeof(uint64_t)> slot_bytes{};
            if (!code_address_sane(slot, sizeof(uint64_t)) || !read(slot, slot_bytes, read_user))
                return refused;
            successor_u64 = load_pod<uint64_t>(slot_bytes.data());
        }

        const auto successor = static_cast<std::uintptr_t>(successor_u64);
        if (successor == site + 14u || successor == site + stock_patch_len)
            return refused;
        if (!probe_successor(successor))
            return refused;

        if (inline_slot) {
            // Confirm bytes [14, stock_patch_len) are stock tail or NOP/INT3 padding.
            for (std::size_t i = 14u; i < stock_patch_len; ++i) {
                if (live[i] != stock_signature[i] && live[i] != 0x90u && live[i] != 0xCCu)
                    return refused;
            }
            if (image_base != 0u && image_size != 0u &&
                successor >= image_base && successor < image_base + image_size)
                return refused;
            return GlassChainPlan{GlassChainMode::replace_abs14, 14u, 14u, successor};
        }

        return GlassChainPlan{GlassChainMode::cave_indirect6, 6u, 6u, successor};
    }

    return refused;
}

GlassChainedHook::~GlassChainedHook() noexcept
{
    (void)uninstall_keep_trampoline();
}

bool GlassChainedHook::install(void* target,
                               void* detour,
                               std::span<const uint8_t> stock_signature,
                               std::size_t stock_patch_len,
                               std::uintptr_t image_base,
                               std::size_t image_size,
                               std::string* out_error,
                               std::atomic<void*>* out_trampoline)
{
    if (out_error != nullptr)
        out_error->clear();
    if (installed_) {
        set_error(out_error, "glass hook is already installed");
        return false;
    }
    if (target == nullptr || detour == nullptr) {
        set_error(out_error, "glass hook target and detour must not be null");
        return false;
    }

#if VISE_NEAR_HOOK_WIN64
    const auto site_addr = reinterpret_cast<std::uintptr_t>(target);
    const auto detour_addr = reinterpret_cast<std::uintptr_t>(detour);
    const GlassChainPlan plan = plan_glass_hook_site(
        site_addr, detour_addr, stock_signature, stock_patch_len,
        &read_exec_code, nullptr, image_base, image_size);

    if (plan.mode == GlassChainMode::refuse) {
        set_error(out_error, "glass site occupied by an unknown or conflicting hook");
        return false;
    }

    if (plan.mode == GlassChainMode::stock) {
        if (!stock_hook_.install(target, detour, stock_signature.first(stock_patch_len),
                                 stock_patch_len, out_error, out_trampoline))
            return false;
        target_ = target;
        trampoline_ = stock_hook_.trampoline();
        mode_ = GlassChainMode::stock;
        patch_len_ = stock_patch_len;
        installed_ = true;
        return true;
    }

    // Snapshot original foreign jump bytes before patching.
    std::array<uint8_t, 16> orig{};
    if (!read_exec_code(site_addr, std::span(orig).first(plan.patch_len), nullptr)) {
        set_error(out_error, "could not read glass hook site");
        return false;
    }

    std::array<uint8_t, 16> repl{};
    void* tramp_ptr = nullptr;

    if (plan.mode == GlassChainMode::cave_rel32) {
        hook_memory::ExecutableBlock block(site_addr);
        uint8_t* const cave = block.data();
        if (cave == nullptr) {
            set_error(out_error, "no nearby memory within +-2 GiB for glass E9 chain");
            return false;
        }
        int32_t disp = 0;
        if (!hook_memory::rel32(site_addr + 5u, reinterpret_cast<std::uintptr_t>(cave), disp)) {
            set_error(out_error, "glass E9 chain cave out of rel32 range");
            return false;
        }
        hook_memory::write_abs_jmp64(cave, detour_addr);
        uint8_t* const tramp = cave + 32u;
        hook_memory::write_abs_jmp64(tramp, plan.successor);
        if (!block.make_executable()) {
            set_error(out_error, "could not make glass E9 chain cave executable");
            return false;
        }
        repl[0] = 0xE9u;
        store_pod<int32_t>(repl.data() + 1u, disp);
        const auto res = commit_bytes_patch(
            target, std::span(orig).first(5u), std::span(repl).first(5u),
            out_trampoline, tramp);
        if (!res.committed) {
            set_error(out_error, res.error != nullptr ? res.error : "glass E9 chain commit failed");
            return false;
        }
        block.retain();
        tramp_ptr = tramp;
    } else if (plan.mode == GlassChainMode::cave_indirect6) {
        hook_memory::ExecutableBlock block(site_addr);
        uint8_t* const cave = block.data();
        if (cave == nullptr) {
            set_error(out_error, "no nearby memory within +-2 GiB for glass FF 25 chain");
            return false;
        }
        int32_t disp = 0;
        if (!hook_memory::rel32(site_addr + 6u, reinterpret_cast<std::uintptr_t>(cave), disp)) {
            set_error(out_error, "glass FF 25 chain slot out of rel32 range");
            return false;
        }
        store_pod<uint64_t>(cave, static_cast<uint64_t>(detour_addr));
        uint8_t* const tramp = cave + 32u;
        hook_memory::write_abs_jmp64(tramp, plan.successor);
        if (!block.make_executable()) {
            set_error(out_error, "could not make glass FF 25 chain block executable");
            return false;
        }
        repl[0] = 0xFFu;
        repl[1] = 0x25u;
        store_pod<int32_t>(repl.data() + 2u, disp);
        const auto res = commit_bytes_patch(
            target, std::span(orig).first(6u), std::span(repl).first(6u),
            out_trampoline, tramp);
        if (!res.committed) {
            set_error(out_error, res.error != nullptr ? res.error : "glass FF 25 chain commit failed");
            return false;
        }
        block.retain();
        tramp_ptr = tramp;
    } else {
        // replace_abs14: allocate trampoline jumping to foreign successor, replace 14B FF 25.
        void* const tramp_mem = VirtualAlloc(nullptr, 64u, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if (tramp_mem == nullptr) {
            set_error(out_error, "could not allocate glass abs14 chain trampoline");
            return false;
        }
        auto* const tramp = static_cast<uint8_t*>(tramp_mem);
        hook_memory::write_abs_jmp64(tramp, plan.successor);
        DWORD old_prot = 0u;
        if (!VirtualProtect(tramp, 64u, PAGE_EXECUTE_READ, &old_prot) ||
            !FlushInstructionCache(GetCurrentProcess(), tramp, 64u)) {
            (void)VirtualFree(tramp, 0u, MEM_RELEASE);
            set_error(out_error, "could not make glass abs14 chain trampoline executable");
            return false;
        }
        hook_memory::write_abs_jmp64(repl.data(), detour_addr);
        const auto res = commit_bytes_patch(
            target, std::span(orig).first(14u), std::span(repl).first(14u),
            out_trampoline, tramp);
        if (!res.committed) {
            (void)VirtualFree(tramp, 0u, MEM_RELEASE);
            set_error(out_error, res.error != nullptr ? res.error : "glass abs14 chain commit failed");
            return false;
        }
        tramp_ptr = tramp;
    }

    target_ = target;
    trampoline_ = tramp_ptr;
    mode_ = plan.mode;
    patch_len_ = plan.patch_len;
    original_bytes_ = orig;
    patched_bytes_ = repl;
    installed_ = true;
    return true;
#elif defined(PENGVIN_NATIVE)
    static_assert(sizeof(std::atomic<void*>) == sizeof(void*) &&
                  std::atomic<void*>::is_always_lock_free);
    (void)stock_patch_len;
    (void)image_base;
    (void)image_size;
    void* fallback_tramp = nullptr;
    void** tramp_slot = out_trampoline != nullptr
                            ? reinterpret_cast<void**>(out_trampoline)
                            : &fallback_tramp;
    const std::size_t exp_len = std::min<std::size_t>(stock_signature.size(), 32u);
    if (!pengvin_vise_install_detour(target, stock_signature.data(), exp_len, detour, tramp_slot)) {
        const char* why = pengvin_vise_last_detour_refusal();
        set_error(out_error, why ? why : "glass detour install refused");
        return false;
    }
    target_ = target;
    trampoline_ = out_trampoline != nullptr
                      ? out_trampoline->load(std::memory_order_acquire)
                      : fallback_tramp;
    mode_ = GlassChainMode::stock;
    patch_len_ = exp_len;
    installed_ = true;
    return true;
#else
    (void)stock_signature;
    (void)stock_patch_len;
    (void)image_base;
    (void)image_size;
    (void)out_trampoline;
    set_error(out_error, "glass hooks require Windows x64");
    return false;
#endif
}

bool GlassChainedHook::uninstall_keep_trampoline() noexcept
{
    if (!installed_)
        return false;

#if defined(PENGVIN_NATIVE)
    const bool ok = target_ != nullptr && pengvin_vise_remove_detour(target_);
    if (ok) {
        target_ = nullptr;
        trampoline_ = nullptr;
        mode_ = GlassChainMode::refuse;
        patch_len_ = 0u;
        installed_ = false;
    }
    return ok;
#else
    if (mode_ == GlassChainMode::stock) {
        const bool ok = stock_hook_.uninstall_keep_trampoline();
        if (ok) {
            target_ = nullptr;
            trampoline_ = nullptr;
            mode_ = GlassChainMode::refuse;
            patch_len_ = 0u;
            installed_ = false;
        }
        return ok;
    }

#if VISE_NEAR_HOOK_WIN64
    const auto res = commit_bytes_patch(
        target_,
        std::span(patched_bytes_).first(patch_len_),
        std::span(original_bytes_).first(patch_len_));
    if (!res.committed)
        return false;
    // Keep trampoline/cave allocated for process lifetime.
    target_ = nullptr;
    trampoline_ = nullptr;
    mode_ = GlassChainMode::refuse;
    patch_len_ = 0u;
    original_bytes_ = {};
    patched_bytes_ = {};
    installed_ = false;
    return true;
#else
    return false;
#endif
#endif
}

// ---------------------------------------------------------------------------
// VehicleDurabilityManager
// ---------------------------------------------------------------------------

VehicleDurabilityManager::VehicleDurabilityManager() = default;

VehicleDurabilityManager::~VehicleDurabilityManager()
{
    shutdown();
}

bool VehicleDurabilityManager::attach_game_image(
    uintptr_t image_base,
    std::size_t image_size,
    void (*on_fault)(const char* stage, const void* target, const FaultReport& report) noexcept,
    std::string* out_error)
{
    if (out_error != nullptr)
        out_error->clear();

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire)) {
        set_error(out_error, "durability subsystem is shut down");
        return false;
    }
    if (image_base == 0u || image_size == 0u) {
        set_error(out_error, "invalid game image bounds");
        return false;
    }

    glass_.on_fault = on_fault;
    image_attached_ = true;

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    image_base_ = image_base;
    image_size_ = image_size;
    // Verify crumple step 64-byte prologue without patching yet.
    crumple_site_verified_ =
        rva_inside_image(image_base, image_size, kCrumpleStepRva, kCrumpleStepPrologue.size()) &&
        verify_code_signature(image_base + kCrumpleStepRva, kCrumpleStepPrologue);

    // Verify all 6 glass helper callees (16 bytes each).
    const auto verify_helper = [&](uintptr_t rva, std::span<const uint8_t> sig, void*& out_fn) {
        out_fn = nullptr;
        if (!rva_inside_image(image_base, image_size, rva, sig.size()))
            return false;
        if (!verify_code_signature(image_base + rva, sig))
            return false;
        out_fn = reinterpret_cast<void*>(image_base + rva);
        return true;
    };

    const bool h1 = verify_helper(kGlassHelperStateOfRva, kGlassHelperStateOfPrologue, helper_state_of_);
    const bool h2 = verify_helper(kGlassHelperPiecesOfRva, kGlassHelperPiecesOfPrologue, helper_pieces_of_);
    const bool h3 = verify_helper(kGlassHelperBoneOfRva, kGlassHelperBoneOfPrologue, helper_bone_of_);
    const bool h4 = verify_helper(kGlassHelperPiecesForRva, kGlassHelperPiecesForPrologue, helper_pieces_for_);
    const bool h5 = verify_helper(kGlassHelperWindowPieceRva, kGlassHelperWindowPiecePrologue, helper_window_piece_);
    const bool h6 = verify_helper(kGlassHelperPieceGoneRva, kGlassHelperPieceGonePrologue, helper_piece_gone_);
    glass_helpers_verified_ = h1 && h2 && h3 && h4 && h5 && h6;

    // Probe the 4 glass hook sites (stock OR valid E9/FF 25 chain).
    const auto site_ok = [&](uintptr_t rva, void* detour,
                             std::span<const uint8_t> sig, std::size_t patch_len) {
        if (!rva_inside_image(image_base, image_size, rva, sig.size()))
            return false;
        const auto plan = plan_glass_hook_site(
            image_base + rva, reinterpret_cast<std::uintptr_t>(detour),
            sig, patch_len, &read_exec_code, nullptr, image_base, image_size);
        return plan.mode != GlassChainMode::refuse;
    };

    const bool s_may = site_ok(kGlassMayBeHitRva, reinterpret_cast<void*>(&live_may_be_hit_detour),
                               kGlassMayBeHitPrologue, kGlassMayBeHitPatchLen);
    const bool s_take = site_ok(kGlassTakeHitRva, reinterpret_cast<void*>(&live_take_hit_detour),
                                kGlassTakeHitPrologue, kGlassTakeHitPatchLen);
    const bool s_piece = site_ok(kGlassPieceHitRva, reinterpret_cast<void*>(&live_glass_hit_detour),
                                 kGlassPieceHitPrologue, kGlassPieceHitPatchLen);
    const bool s_thrown = site_ok(kGlassThrownRva, reinterpret_cast<void*>(&live_thrown_detour),
                                  kGlassThrownPrologue, kGlassThrownPatchLen);
    glass_sites_verified_ = glass_helpers_verified_ && s_may && s_take && s_piece && s_thrown;

    // Optional vehicle GUID resolver helpers (0x00D35050 primary, 0x004372D0 fallback).
    helper_resolve_vehicle_ = nullptr;
    if (rva_inside_image(image_base, image_size, vehicle_part_resolve_rva, 16u)) {
        std::array<uint8_t, 16> code{};
        if (read_exec_code(image_base + vehicle_part_resolve_rva, code, nullptr) &&
            vehicle_resolve_prologue_matches(code.data(), code.size())) {
            helper_resolve_vehicle_ = reinterpret_cast<void*>(image_base + vehicle_part_resolve_rva);
        }
    }
    helper_resolve_guid_ = nullptr;
    if (rva_inside_image(image_base, image_size, entity_guid_lookup_rva, 16u)) {
        std::array<uint8_t, 1> probe{};
        if (read_exec_code(image_base + entity_guid_lookup_rva, probe, nullptr))
            helper_resolve_guid_ = reinterpret_cast<void*>(image_base + entity_guid_lookup_rva);
    }

    if (!crumple_site_verified_ || !glass_sites_verified_) {
        set_error(out_error, "one or more 1.0.2.1 vehicle durability sites did not verify");
        return false;
    }
    return true;
#else
    crumple_site_verified_ = false;
    glass_helpers_verified_ = false;
    glass_sites_verified_ = false;
    set_error(out_error, "live durability hooks require Windows x64");
    return false;
#endif
}

void VehicleDurabilityManager::set_vehicle_resolver(const VehicleResolverCallbacks& resolver) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    resolver_ = resolver;
}

void VehicleDurabilityManager::shutdown() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    shutting_down_.store(true, std::memory_order_release);
    glass_.shutting_down.store(true, std::memory_order_release);
    crumple_active_.store(false, std::memory_order_release);
    glass_.any_policy_active.store(false, std::memory_order_release);

    // Uninstall order: takeHit first (stops new TLS raises), then mayBeHit,
    // then glassHit, thrown, and crumpleStep. Keep trampolines allocated.
    (void)take_hit_hook_.uninstall_keep_trampoline();
    (void)may_be_hit_hook_.uninstall_keep_trampoline();
    (void)glass_hit_hook_.uninstall_keep_trampoline();
    (void)thrown_hook_.uninstall_keep_trampoline();
#if defined(PENGVIN_NATIVE)
    if (crumple_installed_ && crumple_site_ != nullptr) {
        (void)pengvin_vise_remove_detour(crumple_site_);
        crumple_site_ = nullptr;
        crumple_installed_ = false;
    }
#else
    (void)crumple_hook_.uninstall_keep_trampoline();
#endif
    hooks_mask_.store(0u, std::memory_order_release);

    // Bounded drain for in-flight detours (never spin forever).
    for (int i = 0; i < 200; ++i) {
        if (in_flight_.load(std::memory_order_acquire) == 0u)
            break;
        std::this_thread::yield();
    }

    VehicleDurabilityManager* expected = this;
    (void)g_active_durability_manager.compare_exchange_strong(
        expected, nullptr, std::memory_order_acq_rel);

    owned_rules_.clear();
    builtin_crumple_enabled_ = false;
    glass_safe_owners_.clear();
    windscreen_safe_owners_.clear();
    vehicle_overrides_.clear();
    metal_overrides_ = {};
    metal_override_count_.store(0u, std::memory_order_release);
    publish_crumple_state_locked();
    publish_glass_policy_locked();
}

bool VehicleDurabilityManager::is_available() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire) || !image_attached_)
        return false;
    return crumple_site_verified_ && glass_sites_verified_;
}

uint32_t VehicleDurabilityManager::hooks_mask() const noexcept
{
    return hooks_mask_.load(std::memory_order_acquire);
}

bool VehicleDurabilityManager::has_live_crumple_work_locked() const noexcept
{
    return builtin_crumple_enabled_ || !owned_rules_.empty() ||
           metal_override_count_.load(std::memory_order_relaxed) > 0u;
}

void VehicleDurabilityManager::publish_crumple_state_locked() noexcept
{
    crumple_rule_seq_.fetch_add(1u, std::memory_order_release);
    const std::size_t n = std::min(owned_rules_.size(), kCrumpleMaxRules);
    for (std::size_t i = 0u; i < n; ++i)
        published_rules_[i] = owned_rules_[i].rule;
    published_rule_count_ = static_cast<uint32_t>(n);
    crumple_rule_seq_.fetch_add(1u, std::memory_order_release);

    crumple_builtin_atomic_.store(builtin_crumple_enabled_, std::memory_order_release);
    const bool active = !shutting_down_.load(std::memory_order_acquire) &&
                        has_live_crumple_work_locked();
    crumple_active_.store(active, std::memory_order_release);
}

void VehicleDurabilityManager::publish_glass_policy_locked()
{
    auto snap = std::make_shared<GlassPolicySnapshot>();
    snap->global_crash_glass = !glass_safe_owners_.empty();
    snap->global_windscreen_eject = !windscreen_safe_owners_.empty();
    snap->overrides = vehicle_overrides_;
    for (const auto& entry : snap->overrides) {
        if (entry.crash_glass_immune.has_value())
            snap->any_crash_override = true;
        if (entry.windscreen_eject_immune.has_value())
            snap->any_eject_override = true;
    }
    const bool any_active = !shutting_down_.load(std::memory_order_acquire) &&
                            (snap->global_crash_glass || snap->global_windscreen_eject ||
                             snap->any_crash_override || snap->any_eject_override);
    glass_.policy.store(std::move(snap), std::memory_order_release);
    glass_.any_policy_active.store(any_active, std::memory_order_release);
}

bool VehicleDurabilityManager::ensure_crumple_hook_locked(std::string* out_error)
{
#if defined(PENGVIN_NATIVE)
    if (crumple_installed_)
        return true;
#else
    if (crumple_hook_.installed())
        return true;
#endif
    if (!image_attached_ || !crumple_site_verified_) {
        set_error(out_error, "crumple hook site is not available");
        return false;
    }

#if VISE_NEAR_HOOK_WIN64
    const uintptr_t site = image_base_ + kCrumpleStepRva;
    if (!verify_code_signature(site, kCrumpleStepPrologue)) {
        crumple_site_verified_ = false;
        set_error(out_error, "crumple prologue no longer matches expected 64 bytes");
        return false;
    }
    g_active_durability_manager.store(this, std::memory_order_release);
    if (!crumple_hook_.install(
            reinterpret_cast<void*>(site),
            reinterpret_cast<void*>(&live_crumple_step_detour),
            std::span(kCrumpleStepPrologue).first(kCrumpleStepPatchLen),
            kCrumpleStepPatchLen,
            out_error,
            &crumple_original_)) {
        return false;
    }
    hooks_mask_.fetch_or(VISE_DURABILITY_HOOK_CRUMPLE, std::memory_order_acq_rel);
    return true;
#elif defined(PENGVIN_NATIVE)
    static_assert(sizeof(std::atomic<void*>) == sizeof(void*) &&
                  std::atomic<void*>::is_always_lock_free);
    const uintptr_t site = image_base_ + kCrumpleStepRva;
    if (!verify_code_signature(site, kCrumpleStepPrologue)) {
        crumple_site_verified_ = false;
        set_error(out_error, "crumple prologue no longer matches expected 64 bytes");
        return false;
    }
    g_active_durability_manager.store(this, std::memory_order_release);
    if (!pengvin_vise_install_detour(
            reinterpret_cast<void*>(site),
            kCrumpleStepPrologue.data(),
            std::min<std::size_t>(kCrumpleStepPatchLen, 32u),
            reinterpret_cast<void*>(&live_crumple_step_detour),
            reinterpret_cast<void**>(&crumple_original_))) {
        const char* why = pengvin_vise_last_detour_refusal();
        set_error(out_error, why ? why : "crumple detour install refused");
        return false;
    }
    crumple_site_ = reinterpret_cast<void*>(site);
    crumple_installed_ = true;
    hooks_mask_.fetch_or(VISE_DURABILITY_HOOK_CRUMPLE, std::memory_order_acq_rel);
    return true;
#else
    set_error(out_error, "crumple hook requires Windows x64");
    return false;
#endif
}

void VehicleDurabilityManager::maybe_uninstall_crumple_hook_locked() noexcept
{
#if defined(PENGVIN_NATIVE)
    if (has_live_crumple_work_locked() || !crumple_installed_)
        return;
    if (crumple_site_ != nullptr && pengvin_vise_remove_detour(crumple_site_)) {
        crumple_site_ = nullptr;
        crumple_installed_ = false;
        hooks_mask_.fetch_and(~static_cast<uint32_t>(VISE_DURABILITY_HOOK_CRUMPLE),
                              std::memory_order_acq_rel);
    }
#else
    if (has_live_crumple_work_locked() || !crumple_hook_.installed())
        return;
    if (crumple_hook_.uninstall_keep_trampoline())
        hooks_mask_.fetch_and(~static_cast<uint32_t>(VISE_DURABILITY_HOOK_CRUMPLE),
                              std::memory_order_acq_rel);
#endif
}

bool VehicleDurabilityManager::ensure_glass_hooks_locked(std::string* out_error)
{
    if (!image_attached_ || !glass_helpers_verified_) {
        set_error(out_error, "glass helper prologues are not verified");
        return false;
    }

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    g_active_durability_manager.store(this, std::memory_order_release);

    // Install order: mayBeHit first, then takeHit only if mayBeHit succeeded.
    if (!may_be_hit_hook_.installed()) {
        std::string err;
        if (may_be_hit_hook_.install(
                reinterpret_cast<void*>(image_base_ + kGlassMayBeHitRva),
                reinterpret_cast<void*>(&live_may_be_hit_detour),
                kGlassMayBeHitPrologue,
                kGlassMayBeHitPatchLen,
                image_base_,
                image_size_,
                &err,
                &may_be_hit_original_)) {
            hooks_mask_.fetch_or(VISE_DURABILITY_HOOK_MAY_BE_HIT, std::memory_order_acq_rel);
        } else if (out_error != nullptr && out_error->empty()) {
            *out_error = err;
        }
    }

    if (may_be_hit_hook_.installed() && !take_hit_hook_.installed()) {
        std::string err;
        if (take_hit_hook_.install(
                reinterpret_cast<void*>(image_base_ + kGlassTakeHitRva),
                reinterpret_cast<void*>(&live_take_hit_detour),
                kGlassTakeHitPrologue,
                kGlassTakeHitPatchLen,
                image_base_,
                image_size_,
                &err,
                &take_hit_original_)) {
            hooks_mask_.fetch_or(VISE_DURABILITY_HOOK_TAKE_HIT, std::memory_order_acq_rel);
        } else if (out_error != nullptr && out_error->empty()) {
            *out_error = err;
        }
    }

    if (!glass_hit_hook_.installed()) {
        std::string err;
        if (glass_hit_hook_.install(
                reinterpret_cast<void*>(image_base_ + kGlassPieceHitRva),
                reinterpret_cast<void*>(&live_glass_hit_detour),
                kGlassPieceHitPrologue,
                kGlassPieceHitPatchLen,
                image_base_,
                image_size_,
                &err,
                &glass_hit_original_)) {
            hooks_mask_.fetch_or(VISE_DURABILITY_HOOK_GLASS_HIT, std::memory_order_acq_rel);
        } else if (out_error != nullptr && out_error->empty()) {
            *out_error = err;
        }
    }

    if (!thrown_hook_.installed()) {
        std::string err;
        if (thrown_hook_.install(
                reinterpret_cast<void*>(image_base_ + kGlassThrownRva),
                reinterpret_cast<void*>(&live_thrown_detour),
                kGlassThrownPrologue,
                kGlassThrownPatchLen,
                image_base_,
                image_size_,
                &err,
                &thrown_original_)) {
            hooks_mask_.fetch_or(VISE_DURABILITY_HOOK_THROWN, std::memory_order_acq_rel);
        } else if (out_error != nullptr && out_error->empty()) {
            *out_error = err;
        }
    }

    const uint32_t mask = hooks_mask_.load(std::memory_order_acquire);
    constexpr uint32_t kAllGlass = VISE_DURABILITY_HOOK_MAY_BE_HIT |
                                   VISE_DURABILITY_HOOK_TAKE_HIT |
                                   VISE_DURABILITY_HOOK_GLASS_HIT |
                                   VISE_DURABILITY_HOOK_THROWN;
    return (mask & kAllGlass) == kAllGlass;
#else
    set_error(out_error, "glass hooks require Windows x64");
    return false;
#endif
}

bool VehicleDurabilityManager::set_builtin_crumple_enabled(bool enabled, std::string* out_error)
{
    if (out_error != nullptr)
        out_error->clear();

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire)) {
        set_error(out_error, "durability subsystem is shut down");
        return false;
    }
    if (enabled && image_attached_ && !ensure_crumple_hook_locked(out_error))
        return false;

    builtin_crumple_enabled_ = enabled;
    publish_crumple_state_locked();
    if (!enabled)
        maybe_uninstall_crumple_hook_locked();
    return true;
}

bool VehicleDurabilityManager::builtin_crumple_enabled() const noexcept
{
    return crumple_builtin_atomic_.load(std::memory_order_acquire);
}

vise_status_t VehicleDurabilityManager::add_crumple_rule(uint64_t owner_tag,
                                                         const vise_crumple_rule_v1& rule,
                                                         std::string* out_error)
{
    if (out_error != nullptr)
        out_error->clear();

    std::size_t id_len = 0u;
    if (!valid_rule_id(rule.id, id_len) ||
        !valid_rule_numbers(rule.min_strength, rule.max_strength, rule.dent_scale)) {
        set_error(out_error, "invalid_rule");
        return VISE_ERR_INVALID_ARG;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire)) {
        set_error(out_error, "unavailable");
        return VISE_ERR_UNAVAILABLE;
    }

    const std::string_view id_view(rule.id, id_len);
    for (auto& existing : owned_rules_) {
        if (existing.id == id_view) {
            if (existing.owner_tag != owner_tag) {
                set_error(out_error, "id_in_use");
                return VISE_ERR_ALREADY_REGISTERED;
            }
            if (image_attached_ && !ensure_crumple_hook_locked(out_error))
                return VISE_ERR_UNAVAILABLE;
            existing.rule = CrumpleRule{rule.min_strength, rule.max_strength, rule.dent_scale};
            publish_crumple_state_locked();
            return VISE_OK;
        }
    }

    if (owned_rules_.size() >= kCrumpleMaxRules) {
        set_error(out_error, "rule_limit_reached");
        return VISE_ERR_OUT_OF_MEMORY;
    }

    if (image_attached_ && !ensure_crumple_hook_locked(out_error))
        return VISE_ERR_UNAVAILABLE;

    owned_rules_.push_back(OwnedCrumpleRule{
        owner_tag,
        std::string(id_view),
        CrumpleRule{rule.min_strength, rule.max_strength, rule.dent_scale},
    });
    publish_crumple_state_locked();
    return VISE_OK;
}

vise_status_t VehicleDurabilityManager::remove_crumple_rule(uint64_t owner_tag,
                                                            const char* rule_id) noexcept
{
    std::size_t id_len = 0u;
    if (!valid_rule_id(rule_id, id_len))
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    const std::string_view id_view(rule_id, id_len);
    for (auto it = owned_rules_.begin(); it != owned_rules_.end(); ++it) {
        if (it->id == id_view && it->owner_tag == owner_tag) {
            owned_rules_.erase(it);
            publish_crumple_state_locked();
            maybe_uninstall_crumple_hook_locked();
            return VISE_OK;
        }
    }
    return VISE_ERR_NOT_FOUND;
}

uint32_t VehicleDurabilityManager::clear_owner_rules(uint64_t owner_tag) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    const std::size_t before = owned_rules_.size();
    owned_rules_.erase(
        std::remove_if(owned_rules_.begin(), owned_rules_.end(),
                       [owner_tag](const OwnedCrumpleRule& r) { return r.owner_tag == owner_tag; }),
        owned_rules_.end());
    const uint32_t removed = static_cast<uint32_t>(before - owned_rules_.size());
    if (removed > 0u) {
        publish_crumple_state_locked();
        maybe_uninstall_crumple_hook_locked();
    }
    return removed;
}

vise_status_t VehicleDurabilityManager::set_metal_dent_scale(void* metal, float scale) noexcept
{
    if (metal == nullptr || !std::isfinite(scale) || scale < 0.0f || scale > 1.0f)
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;

    if (scale == 1.0f) {
        metal_override_seq_.fetch_add(1u, std::memory_order_release);
        uint32_t count = 0u;
        for (auto& slot : metal_overrides_) {
            if (slot.metal == metal) {
                slot.metal = nullptr;
                slot.scale = 1.0f;
            }
            if (slot.metal != nullptr)
                ++count;
        }
        metal_override_count_.store(count, std::memory_order_release);
        metal_override_seq_.fetch_add(1u, std::memory_order_release);
        publish_crumple_state_locked();
        maybe_uninstall_crumple_hook_locked();
        return VISE_OK;
    }

    if (image_attached_ && !ensure_crumple_hook_locked(nullptr))
        return VISE_ERR_UNAVAILABLE;

    std::size_t free_idx = kCrumpleMaxMetalOverrides;
    std::size_t match_idx = kCrumpleMaxMetalOverrides;
    for (std::size_t i = 0u; i < kCrumpleMaxMetalOverrides; ++i) {
        if (metal_overrides_[i].metal == metal) {
            match_idx = i;
            break;
        }
        if (metal_overrides_[i].metal == nullptr && free_idx == kCrumpleMaxMetalOverrides)
            free_idx = i;
    }

    const std::size_t dst_idx = (match_idx != kCrumpleMaxMetalOverrides) ? match_idx : free_idx;
    if (dst_idx == kCrumpleMaxMetalOverrides)
        return VISE_ERR_OUT_OF_MEMORY;

    metal_override_seq_.fetch_add(1u, std::memory_order_release);
    metal_overrides_[dst_idx].metal = metal;
    metal_overrides_[dst_idx].scale = scale;
    uint32_t count = 0u;
    for (const auto& slot : metal_overrides_) {
        if (slot.metal != nullptr)
            ++count;
    }
    metal_override_count_.store(count, std::memory_order_release);
    metal_override_seq_.fetch_add(1u, std::memory_order_release);
    publish_crumple_state_locked();
    return VISE_OK;
}

void VehicleDurabilityManager::clear_metal_dent_scales() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    metal_override_seq_.fetch_add(1u, std::memory_order_release);
    metal_overrides_ = {};
    metal_override_count_.store(0u, std::memory_order_release);
    metal_override_seq_.fetch_add(1u, std::memory_order_release);
    publish_crumple_state_locked();
    maybe_uninstall_crumple_hook_locked();
}

vise_status_t VehicleDurabilityManager::set_glass_crash_safe(uint64_t owner_tag,
                                                             bool enabled,
                                                             std::string* out_error)
{
    if (out_error != nullptr)
        out_error->clear();

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire)) {
        set_error(out_error, "unavailable");
        return VISE_ERR_UNAVAILABLE;
    }

    if (enabled) {
        if (image_attached_) {
            (void)ensure_glass_hooks_locked(out_error);
            constexpr uint32_t kCrashGlassRequired =
                VISE_DURABILITY_HOOK_MAY_BE_HIT | VISE_DURABILITY_HOOK_TAKE_HIT;
            if ((hooks_mask_.load(std::memory_order_acquire) & kCrashGlassRequired) !=
                kCrashGlassRequired) {
                if (out_error != nullptr && out_error->empty())
                    set_error(out_error, "crash-glass hooks unavailable");
                return VISE_ERR_UNAVAILABLE;
            }
        }
        glass_safe_owners_.insert(owner_tag);
    } else {
        glass_safe_owners_.erase(owner_tag);
    }
    publish_glass_policy_locked();
    return VISE_OK;
}

vise_status_t VehicleDurabilityManager::set_windscreen_eject_safe(uint64_t owner_tag,
                                                                  bool enabled,
                                                                  std::string* out_error)
{
    if (out_error != nullptr)
        out_error->clear();

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire)) {
        set_error(out_error, "unavailable");
        return VISE_ERR_UNAVAILABLE;
    }

    if (enabled) {
        if (image_attached_) {
            (void)ensure_glass_hooks_locked(out_error);
            if ((hooks_mask_.load(std::memory_order_acquire) & VISE_DURABILITY_HOOK_THROWN) == 0u) {
                if (out_error != nullptr && out_error->empty())
                    set_error(out_error, "windscreen ejection hook unavailable");
                return VISE_ERR_UNAVAILABLE;
            }
        }
        windscreen_safe_owners_.insert(owner_tag);
    } else {
        windscreen_safe_owners_.erase(owner_tag);
    }
    publish_glass_policy_locked();
    return VISE_OK;
}

void VehicleDurabilityManager::release_owner(uint64_t owner_tag) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    const std::size_t before = owned_rules_.size();
    owned_rules_.erase(
        std::remove_if(owned_rules_.begin(), owned_rules_.end(),
                       [owner_tag](const OwnedCrumpleRule& r) { return r.owner_tag == owner_tag; }),
        owned_rules_.end());
    if (owned_rules_.size() != before) {
        publish_crumple_state_locked();
        maybe_uninstall_crumple_hook_locked();
    }

    const bool glass_changed = glass_safe_owners_.erase(owner_tag) > 0u;
    const bool ws_changed = windscreen_safe_owners_.erase(owner_tag) > 0u;
    if (glass_changed || ws_changed)
        publish_glass_policy_locked();
}

bool VehicleDurabilityManager::resolve_vehicle_entry_locked(EntityPoolHandle veh,
                                                            uintptr_t& out_ptr,
                                                            uint32_t& out_number) const noexcept
{
    out_ptr = 0u;
    out_number = 0u;
    if (!veh.valid())
        return false;

    uintptr_t ptr = 0u;
    if (resolver_.resolve_vehicle_guid != nullptr) {
        ptr = resolver_.resolve_vehicle_guid(&veh, resolver_.user);
    } else {
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
        if (helper_resolve_vehicle_ != nullptr) {
            ResolveVehCall c{};
            std::memcpy(&c.fn, &helper_resolve_vehicle_, sizeof(c.fn));
            uint64_t raw[2]{veh.lo, veh.hi};
            c.guid16 = raw;
            if (!invoke_guarded(&call_resolve_veh_thunk, &c).faulted)
                ptr = c.out;
        } else if (helper_resolve_guid_ != nullptr) {
            ResolveGuidCall c{};
            std::memcpy(&c.fn, &helper_resolve_guid_, sizeof(c.fn));
            c.guid = &veh;
            if (!invoke_guarded(&call_resolve_guid_thunk, &c).faulted)
                ptr = c.out;
        }
#endif
    }

    if (ptr == 0u)
        return false;

    uint8_t kind = 0u;
    uint32_t number = 0u;
    const auto read_fn = [&](uintptr_t addr, void* dst, std::size_t len) noexcept -> bool {
        if (resolver_.read_bytes != nullptr)
            return resolver_.read_bytes(addr, dst, len, resolver_.user);
        return default_entity_pool_read(addr, dst, len);
    };

    if (!read_fn(ptr + entity_type_offset, &kind, sizeof(kind)) || kind != entity_type_vehicle)
        return false;
    if (!read_fn(ptr + kVehicleNumberOffset, &number, sizeof(number)))
        return false;

    out_ptr = ptr;
    out_number = number;
    return true;
}

void VehicleDurabilityManager::prune_stale_overrides_locked() noexcept
{
    vehicle_overrides_.erase(
        std::remove_if(vehicle_overrides_.begin(), vehicle_overrides_.end(),
                       [this](GlassPolicyOverride& entry) noexcept {
                           uintptr_t ptr = 0u;
                           uint32_t num = 0u;
                           if (!resolve_vehicle_entry_locked(entry.guid, ptr, num))
                               return true;
                           if (ptr != entry.vehicle_ptr || num != entry.vehicle_number)
                               return true;
                           return false;
                       }),
        vehicle_overrides_.end());
}

bool VehicleDurabilityManager::set_crash_glass_immune(EntityPoolHandle veh,
                                                      std::optional<bool> immune) noexcept
{
    if (!veh.valid())
        return false;

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire))
        return false;

    prune_stale_overrides_locked();

    auto it = std::find_if(vehicle_overrides_.begin(), vehicle_overrides_.end(),
                           [&veh](const GlassPolicyOverride& e) { return e.guid == veh; });

    if (!immune.has_value()) {
        if (it == vehicle_overrides_.end())
            return true;
        it->crash_glass_immune.reset();
        if (!it->windscreen_eject_immune.has_value())
            vehicle_overrides_.erase(it);
        publish_glass_policy_locked();
        return true;
    }

    uintptr_t ptr = 0u;
    uint32_t num = 0u;
    if (!resolve_vehicle_entry_locked(veh, ptr, num))
        return false;

    if (image_attached_) {
        (void)ensure_glass_hooks_locked(nullptr);
        constexpr uint32_t kCrashGlassRequired =
            VISE_DURABILITY_HOOK_MAY_BE_HIT | VISE_DURABILITY_HOOK_TAKE_HIT;
        if ((hooks_mask_.load(std::memory_order_acquire) & kCrashGlassRequired) !=
            kCrashGlassRequired)
            return false;
    }

    if (it != vehicle_overrides_.end()) {
        it->vehicle_ptr = ptr;
        it->vehicle_number = num;
        it->crash_glass_immune = immune;
    } else {
        if (vehicle_overrides_.size() >= kGlassMaxVehicleOverrides)
            return false;
        GlassPolicyOverride entry{};
        entry.guid = veh;
        entry.vehicle_ptr = ptr;
        entry.vehicle_number = num;
        entry.crash_glass_immune = immune;
        vehicle_overrides_.push_back(entry);
    }

    publish_glass_policy_locked();
    return true;
}

bool VehicleDurabilityManager::set_windscreen_eject_immune(EntityPoolHandle veh,
                                                           std::optional<bool> immune) noexcept
{
    if (!veh.valid())
        return false;

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire))
        return false;

    prune_stale_overrides_locked();

    auto it = std::find_if(vehicle_overrides_.begin(), vehicle_overrides_.end(),
                           [&veh](const GlassPolicyOverride& e) { return e.guid == veh; });

    if (!immune.has_value()) {
        if (it == vehicle_overrides_.end())
            return true;
        it->windscreen_eject_immune.reset();
        if (!it->crash_glass_immune.has_value())
            vehicle_overrides_.erase(it);
        publish_glass_policy_locked();
        return true;
    }

    uintptr_t ptr = 0u;
    uint32_t num = 0u;
    if (!resolve_vehicle_entry_locked(veh, ptr, num))
        return false;

    if (image_attached_) {
        (void)ensure_glass_hooks_locked(nullptr);
        if ((hooks_mask_.load(std::memory_order_acquire) & VISE_DURABILITY_HOOK_THROWN) == 0u)
            return false;
    }

    if (it != vehicle_overrides_.end()) {
        it->vehicle_ptr = ptr;
        it->vehicle_number = num;
        it->windscreen_eject_immune = immune;
    } else {
        if (vehicle_overrides_.size() >= kGlassMaxVehicleOverrides)
            return false;
        GlassPolicyOverride entry{};
        entry.guid = veh;
        entry.vehicle_ptr = ptr;
        entry.vehicle_number = num;
        entry.windscreen_eject_immune = immune;
        vehicle_overrides_.push_back(entry);
    }

    publish_glass_policy_locked();
    return true;
}

void VehicleDurabilityManager::prune_stale_vehicle_overrides() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    const std::size_t before = vehicle_overrides_.size();
    prune_stale_overrides_locked();
    if (vehicle_overrides_.size() != before)
        publish_glass_policy_locked();
}

vise_status_t VehicleDurabilityManager::get_stats(vise_durability_stats_v1& out) const noexcept
{
    if (out.size < sizeof(vise_durability_stats_v1))
        return VISE_ERR_INVALID_ARG;

    const uint32_t caller_size = out.size;
    out = {};
    out.size = caller_size;

    {
        std::lock_guard<std::mutex> lock(mutex_);
        out.rules = static_cast<uint32_t>(owned_rules_.size());
        out.glass_safe_owners = static_cast<uint32_t>(glass_safe_owners_.size());
        out.windscreen_safe_owners = static_cast<uint32_t>(windscreen_safe_owners_.size());
    }

    out.hooks_mask = hooks_mask_.load(std::memory_order_acquire);
    out.crashes = crumple_calls_.load(std::memory_order_relaxed);
    out.dents_applied = crumple_scaled_rows_.load(std::memory_order_relaxed);
    out.dents_suppressed = crumple_suppressed_u_.load(std::memory_order_relaxed);
    out.glass_hits = glass_.glass_hits.load(std::memory_order_relaxed);
    out.glass_kept = glass_.windows_spared.load(std::memory_order_relaxed) +
                     glass_.marks_restored.load(std::memory_order_relaxed);
    out.ejections = glass_.ejections_allowed.load(std::memory_order_relaxed);
    out.ejections_blocked = glass_.ejections_blocked.load(std::memory_order_relaxed);
    out.faults = crumple_faults_.load(std::memory_order_relaxed) +
                 glass_.faults.load(std::memory_order_relaxed);
    out.fast_forwards = crumple_fast_forwards_.load(std::memory_order_relaxed);
    out.wanted_u = crumple_wanted_u_.load(std::memory_order_relaxed);
    out.kept_u = crumple_kept_u_.load(std::memory_order_relaxed);
    return VISE_OK;
}

vise_vehicle_durability_api_v1 VehicleDurabilityManager::api() noexcept
{
    vise_vehicle_durability_api_v1 table{};
    table.size = static_cast<uint32_t>(sizeof(table));
    table.version = VISE_VEHICLE_DURABILITY_API_VERSION;
    table.ctx = this;
    table.is_available = &bridge_is_available;
    table.add_crumple_rule = &bridge_add_crumple_rule;
    table.remove_crumple_rule = &bridge_remove_crumple_rule;
    table.clear_owner_rules = &bridge_clear_owner_rules;
    table.set_vehicle_dent_scale = &bridge_set_vehicle_dent_scale;
    table.set_glass_crash_safe = &bridge_set_glass_crash_safe;
    table.set_windscreen_eject_safe = &bridge_set_windscreen_eject_safe;
    table.stats = &bridge_stats;
    return table;
}

int VehicleDurabilityManager::copy_api(void* out_api, uint32_t api_size) noexcept
{
    if (out_api == nullptr || api_size < offsetof(vise_vehicle_durability_api_v1, ctx) + sizeof(void*))
        return 0;
    const vise_vehicle_durability_api_v1 live = api();
    const uint32_t copy_bytes = std::min<uint32_t>(api_size, live.size);
    std::memcpy(out_api, &live, copy_bytes);
    std::memcpy(out_api, &copy_bytes, sizeof(copy_bytes));
    return 1;
}

// ---------------------------------------------------------------------------
// Live Win64 detour handlers
// ---------------------------------------------------------------------------

void VehicleDurabilityManager::on_live_crumple_step(uint8_t* metal,
                                                    float dt,
                                                    void* corners) noexcept
{
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    InFlightScope in_flight_guard(in_flight_);

    void* const orig_ptr = crumple_original_.load(std::memory_order_acquire);
    if (orig_ptr == nullptr)
        return;
    CrumpleStepFn orig_fn = nullptr;
    std::memcpy(&orig_fn, &orig_ptr, sizeof(orig_fn));

    // Zero-overhead idle bypass: one atomic load, no lock, no metal reads.
    if (!crumple_active_.load(std::memory_order_acquire) ||
        shutting_down_.load(std::memory_order_acquire)) {
        crumple_fast_forwards_.fetch_add(1u, std::memory_order_relaxed);
        orig_fn(metal, dt, corners);
        return;
    }

    crumple_calls_.fetch_add(1u, std::memory_order_relaxed);

    // Lock-free seqlock snapshot of custom rules onto the stack.
    std::array<CrumpleRule, kCrumpleMaxRules> local_rules{};
    int local_rule_count = 0;
    for (int attempt = 0; attempt < 2; ++attempt) {
        const uint32_t s1 = crumple_rule_seq_.load(std::memory_order_acquire);
        if ((s1 & 1u) != 0u)
            continue;
        const uint32_t count = std::min<uint32_t>(published_rule_count_,
                                                  static_cast<uint32_t>(kCrumpleMaxRules));
        for (uint32_t i = 0u; i < count; ++i)
            local_rules[i] = published_rules_[i];
        std::atomic_thread_fence(std::memory_order_acquire);
        const uint32_t s2 = crumple_rule_seq_.load(std::memory_order_acquire);
        if (s1 == s2) {
            local_rule_count = static_cast<int>(count);
            break;
        }
    }

    // Lock-free seqlock lookup of per-metal override.
    float metal_scale = 1.0f;
    bool metal_scale_set = false;
    if (metal_override_count_.load(std::memory_order_acquire) > 0u && metal != nullptr) {
        for (int attempt = 0; attempt < 2; ++attempt) {
            const uint32_t s1 = metal_override_seq_.load(std::memory_order_acquire);
            if ((s1 & 1u) != 0u)
                continue;
            float found_scale = 1.0f;
            bool found = false;
            for (const auto& slot : metal_overrides_) {
                if (slot.metal == static_cast<void*>(metal)) {
                    found_scale = slot.scale;
                    found = true;
                    break;
                }
            }
            std::atomic_thread_fence(std::memory_order_acquire);
            const uint32_t s2 = metal_override_seq_.load(std::memory_order_acquire);
            if (s1 == s2) {
                metal_scale = found_scale;
                metal_scale_set = found;
                break;
            }
        }
    }

    const bool use_builtin = crumple_builtin_atomic_.load(std::memory_order_acquire);

    struct OrigCtx {
        CrumpleStepFn fn;
    };
    OrigCtx orig_ctx{orig_fn};

    CrumpleRawStepCallbacks cbs{};
    cbs.original_step = [](uint8_t* m, float d, void* c, void* u) {
        static_cast<OrigCtx*>(u)->fn(m, d, c);
    };
    cbs.read_bytes = [](const void* src, void* dst, std::size_t len, void*) noexcept {
        return safe_read_memory(src, dst, len);
    };
    cbs.write_bytes = [](void* dst, const void* src, std::size_t len, void*) noexcept {
        return safe_write_memory(dst, src, len);
    };

    const CrumpleRawStepOutcome outcome = run_crumple_step_on_buffer(
        metal, dt, corners,
        local_rule_count > 0 ? local_rules.data() : nullptr,
        local_rule_count,
        use_builtin,
        metal_scale,
        metal_scale_set,
        cbs,
        &orig_ctx);

    if (outcome.fast_forwarded)
        crumple_fast_forwards_.fetch_add(1u, std::memory_order_relaxed);
    if (outcome.rejected)
        crumple_rejected_.fetch_add(1u, std::memory_order_relaxed);
    if (outcome.faulted)
        crumple_faults_.fetch_add(1u, std::memory_order_relaxed);
    if (outcome.scaling.scaled_rows > 0)
        crumple_scaled_rows_.fetch_add(
            static_cast<uint64_t>(outcome.scaling.scaled_rows), std::memory_order_relaxed);
    if (outcome.scaling.skipped_locked > 0)
        crumple_locked_skips_.fetch_add(
            static_cast<uint64_t>(outcome.scaling.skipped_locked), std::memory_order_relaxed);
    if (outcome.scaling.wanted > 0.0) {
        const uint64_t w_u = to_millionths(outcome.scaling.wanted);
        const uint64_t k_u = to_millionths(outcome.scaling.kept);
        crumple_wanted_u_.fetch_add(w_u, std::memory_order_relaxed);
        crumple_kept_u_.fetch_add(k_u, std::memory_order_relaxed);
        if (w_u > k_u)
            crumple_suppressed_u_.fetch_add(w_u - k_u, std::memory_order_relaxed);
    }
#else
    (void)metal;
    (void)dt;
    (void)corners;
#endif
}

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
GlassHooks VehicleDurabilityManager::make_live_glass_hooks() const noexcept
{
    GlassHooks hooks{};
    hooks.take_hit = &live_glass_take_hit_orig;
    hooks.may_be_hit = &live_glass_may_be_hit_orig;
    hooks.glass_hit = &live_glass_piece_hit_orig;
    hooks.thrown = &live_glass_thrown_orig;
    hooks.bulletproof = &live_glass_bulletproof;
    hooks.has_windscreen = &live_glass_has_windscreen;
    hooks.is_window = &live_glass_is_window;
    hooks.readable = &live_glass_readable;
    hooks.read_bytes = &live_glass_read_bytes;
    hooks.write_byte = &live_glass_write_byte;
    hooks.invoke_guarded_fn = &invoke_guarded;
    return hooks;
}
#endif

void VehicleDurabilityManager::on_live_take_hit(uint8_t* hit) noexcept
{
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    InFlightScope in_flight_guard(in_flight_);
    LiveGameCallEnv env{
        helper_state_of_, helper_pieces_of_, helper_bone_of_,
        helper_pieces_for_, helper_window_piece_, helper_piece_gone_,
        &take_hit_original_, &may_be_hit_original_, &glass_hit_original_, &thrown_original_,
        &glass_.faults,
    };
    const GlassHooks hooks = make_live_glass_hooks();
    glass_dispatch_take_hit(glass_, hooks, &env, hit);
#else
    (void)hit;
#endif
}

uint32_t VehicleDurabilityManager::on_live_may_be_hit(uint8_t* car,
                                                      int piece,
                                                      uint32_t even_open,
                                                      uint8_t* open) noexcept
{
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    InFlightScope in_flight_guard(in_flight_);
    LiveGameCallEnv env{
        helper_state_of_, helper_pieces_of_, helper_bone_of_,
        helper_pieces_for_, helper_window_piece_, helper_piece_gone_,
        &take_hit_original_, &may_be_hit_original_, &glass_hit_original_, &thrown_original_,
        &glass_.faults,
    };
    const GlassHooks hooks = make_live_glass_hooks();
    return glass_dispatch_may_be_hit(glass_, hooks, &env, car, piece, even_open, open);
#else
    (void)car;
    (void)piece;
    (void)even_open;
    (void)open;
    return 0u;
#endif
}

uint32_t VehicleDurabilityManager::on_live_glass_hit(uint8_t* piece,
                                                     const float* pos,
                                                     uint32_t close_by) noexcept
{
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    InFlightScope in_flight_guard(in_flight_);
    LiveGameCallEnv env{
        helper_state_of_, helper_pieces_of_, helper_bone_of_,
        helper_pieces_for_, helper_window_piece_, helper_piece_gone_,
        &take_hit_original_, &may_be_hit_original_, &glass_hit_original_, &thrown_original_,
        &glass_.faults,
    };
    const GlassHooks hooks = make_live_glass_hooks();
    return glass_dispatch_piece_hit(glass_, hooks, &env, piece, pos, close_by);
#else
    (void)piece;
    (void)pos;
    (void)close_by;
    return 0u;
#endif
}

uint32_t VehicleDurabilityManager::on_live_thrown(uint8_t* person,
                                                  uint8_t* car,
                                                  void* hit,
                                                  float force,
                                                  float limit,
                                                  uint32_t always) noexcept
{
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    InFlightScope in_flight_guard(in_flight_);
    LiveGameCallEnv env{
        helper_state_of_, helper_pieces_of_, helper_bone_of_,
        helper_pieces_for_, helper_window_piece_, helper_piece_gone_,
        &take_hit_original_, &may_be_hit_original_, &glass_hit_original_, &thrown_original_,
        &glass_.faults,
    };
    const GlassHooks hooks = make_live_glass_hooks();
    return glass_dispatch_thrown(glass_, hooks, &env, person, car, hit, force, limit, always);
#else
    (void)person;
    (void)car;
    (void)hit;
    (void)force;
    (void)limit;
    (void)always;
    return 0u;
#endif
}

VehicleDurabilityManager& vehicle_durability() noexcept
{
    static VehicleDurabilityManager instance;
    return instance;
}

} // namespace vise::core
