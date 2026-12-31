#pragma once

// Engine-native Fast Run physics-timestep hooks for VI 1.0.2.1
// (game_scarlett_master.exe).
//
// Technique & 1.0.2.1 physics/contact/anim RVA discovery credited to
// ApolloVulpez / QuicksilverVI (https://github.com/ApolloVulpez/QuicksilverVI,
// MIT License).
//
// Why this works when SET_ENTITY_VELOCITY and move-rate natives do not:
// RAGE 9 root-motion locomotion overwrites the ped's horizontal velocity every
// step inside the controller before the physics solver and integrator run.
// Scaling only the local player ped's collider timestep (dt4) at integration,
// scaling velocity proportionally into the contact solver + collider speed cap
// (and unscaling right before integration), undoing angular rotation scaling,
// and mildly scaling the ped's anim context timestep yields smooth, true
// mult-x running speed with full native wall/stair/slope collision at 1.0x
// world time.
//
// Safety guarantees:
//   - Lazy install: patches zero bytes until Fast Run (> 1.01x) is first used.
//   - Exact byte verification on every patch site (compatible with standalone
//     quicksilver.asi; if bytes already differ, skips cleanly without conflict).
//   - Suspends other threads and verifies no thread RIP lies inside patch range
//     during both install and uninstall.
//   - Restores every patched byte and unregisters unwind tables on shutdown.

#include "scarlett_runtime.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE) && defined(_M_X64)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <tlhelp32.h>
#define VISE_MENU_FAST_RUN_ENGINE 1
#elif (!defined(_WIN32) || defined(PENGVIN_NATIVE)) && (defined(__x86_64__) || defined(_M_X64))
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif
// PengVIn: the same engine over its ABI 1.6 code calls (near blocks, paused patches, unwind
// tables). On older hosts near_alloc fails and ensure_installed() reports false.
#include "vise_menu_platform.hpp"
#include "vise_menu_win32.hpp"
#include <vise/game_call.hpp>
#define VISE_MENU_FAST_RUN_ENGINE 1
#endif

#ifndef VISE_GAME_CALL
#define VISE_GAME_CALL
#endif

namespace vise_menu::fast_run {

#if defined(VISE_MENU_FAST_RUN_ENGINE)

#ifndef _WIN32
using namespace vise_menu::win32;
#endif

namespace detail {

inline constexpr std::uintptr_t kGameDtRva      = 0x0ABBEF4Cu;
inline constexpr std::uintptr_t kStepMaxRva     = 0x06159EC0u;
inline constexpr std::uintptr_t kPhysLevelRva   = 0x0ABBF348u;
inline constexpr std::uintptr_t kLocalPlayerRva = 0x0AB56E38u;
inline constexpr std::uintptr_t kCompStrideRva  = 0x0ABBEECCu;
inline constexpr std::uintptr_t kCompMapRva     = 0x0ABBEED8u;
inline constexpr std::uintptr_t kCompPoolsRva   = 0x0ABBEEE8u;

inline constexpr std::uintptr_t kPhysSiteRva    = 0x0023777Bu;
inline constexpr std::uintptr_t kRotSiteRva     = 0x04447440u;
inline constexpr std::uintptr_t kContactSiteRva = 0x00399287u;
inline constexpr std::uintptr_t kSpeedCapRva    = 0x051EE9B0u;
inline constexpr std::uintptr_t kAnimCtxSiteRva = 0x04EDEBB3u;

inline constexpr std::uint8_t kPhysBytes[13] = {
    0xC5, 0xF9, 0x6F, 0x45, 0x00, 0x48, 0x8D, 0x94, 0x24, 0xC0, 0x00, 0x00, 0x00,
};
inline constexpr std::uint8_t kRotBytes[8] = {
    0xC5, 0x80, 0x59, 0xDA, 0xC5, 0xE8, 0x57, 0xD2,
};
inline constexpr std::uint8_t kContactBytes[6] = {
    0xC5, 0xF8, 0x28, 0x74, 0x24, 0x40,
};
inline constexpr std::uint8_t kAnimCtxBytes[8] = {
    0xC5, 0xFA, 0x10, 0xB1, 0x90, 0x01, 0x00, 0x00,
};

inline constexpr std::uint32_t kSpeedCapCalls[] = {
    0x001E4A3Fu, 0x001E4B50u, 0x002C5E64u, 0x002C5F75u, 0x002E170Au,
    0x003342C1u, 0x003990CCu, 0x003991DDu, 0x013AD5EBu, 0x013AD6FFu,
    0x0197C1D6u, 0x0197C2E7u, 0x044470F7u, 0x0444791Du, 0x0444844Eu,
    0x0444BB11u, 0x0444BC22u, 0x0444FA72u, 0x0444FB76u, 0x047BC357u,
    0x047BC754u, 0x047BCCC1u, 0x047C15E9u, 0x047C16FDu, 0x05323B99u,
};
inline constexpr std::size_t kNumCapCalls = sizeof(kSpeedCapCalls) / sizeof(kSpeedCapCalls[0]);

struct alignas(16) SharedSlots {
    std::uint64_t player_phys = 0;
    std::uint64_t anim_node = 0;
    float phys_factor = 1.0f;
    float anim_factor = 1.0f;
    float anim_lim = 1e9f;
    float contact_inv = 1.0f;
    std::uint32_t contact_flag = 0;
    float step_max = 1.0f / 15.0f;
    std::uint64_t pad_align = 0;
    float rot_mul4[4] = {1.0f, 1.0f, 1.0f, 1.0f};
    float contact_mul4[4] = {1.0f, 1.0f, 1.0f, 1.0f};
    float contact_v4[4] = {0.0f, 0.0f, 0.0f, 0.0f};
};
static_assert(sizeof(SharedSlots) == 96u, "SharedSlots must be 16-byte aligned with zero padding");

struct PatchRecord {
    std::uintptr_t site = 0;
    std::size_t len = 0;
    std::uint8_t saved[16]{};
    bool active = false;
};

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// PengVIn: the host's guarded read stands in for the SEH copy; code.patch_paused stops every
// other title thread, retries while one is inside the site (8 tries, as the freeze loop on
// Windows) and writes, which replaces SuspendThread + GetThreadContext + VirtualProtect.
inline bool safe_copy(void* dst, const void* src, std::size_t n) noexcept {
    return platform::read(reinterpret_cast<std::uintptr_t>(src), dst, n);
}
#else
struct ThreadFreeze {
    HANDLE handles[512]{};
    int count = 0;
};

inline bool safe_copy(void* dst, const void* src, std::size_t n) noexcept {
    __try {
        std::memcpy(dst, src, n);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
#endif

template <typename T>
inline bool rd(std::uintptr_t addr, T& out) noexcept {
    return addr > 0x10000u && safe_copy(&out, reinterpret_cast<const void*>(addr), sizeof(T));
}

inline bool fits_rel32(std::uintptr_t from, std::uintptr_t to) noexcept {
    const std::intptr_t diff = static_cast<std::intptr_t>(to - from);
    return diff >= -0x7FFF0000ll && diff <= 0x7FFF0000ll;
}

inline std::int32_t rel32_to(std::uintptr_t from, std::uintptr_t to) noexcept {
    return static_cast<std::int32_t>(static_cast<std::intptr_t>(to - from));
}

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
inline bool patch_site(PatchRecord& rec,
                       std::uintptr_t site,
                       std::size_t len,
                       const std::uint8_t* code) noexcept {
    if (len == 0u || len > sizeof(rec.saved)) {
        return false;
    }
    if (!platform::patch_paused(site, code, len, rec.saved, 8u)) {
        return false;
    }
    rec.site = site;
    rec.len = len;
    rec.active = true;
    return true;
}

// Windows writes the saved bytes back even when a thread stayed inside the site. PengVIn
// writes nothing then, so the site stays active and the cave is kept (see cleanup_cave).
inline void restore_site(PatchRecord& rec) noexcept {
    if (!rec.active) {
        return;
    }
    if (platform::patch_paused(rec.site, rec.saved, rec.len, nullptr, 8u)) {
        rec.active = false;
    }
}

inline void* alloc_near(std::uintptr_t /*site*/, std::size_t size) noexcept {
    // Every byte of a near block is within rel32 of every byte of the image.
    return reinterpret_cast<void*>(platform::near_alloc(size, PAGE_EXECUTE_READWRITE));
}
#else
inline bool freeze_other_threads(ThreadFreeze& f, std::uintptr_t lo, std::uintptr_t hi) noexcept {
    bool clear = true;
    f.count = 0;
    const DWORD self = GetCurrentThreadId();
    const DWORD pid = GetCurrentProcessId();
    HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
    if (snap == INVALID_HANDLE_VALUE) {
        return true;
    }
    THREADENTRY32 te{};
    te.dwSize = sizeof(te);
    if (Thread32First(snap, &te)) {
        do {
            if (te.th32OwnerProcessID != pid || te.th32ThreadID == self) {
                continue;
            }
            HANDLE h = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT, FALSE, te.th32ThreadID);
            if (h == nullptr) {
                h = OpenThread(THREAD_SUSPEND_RESUME, FALSE, te.th32ThreadID);
            }
            if (h == nullptr) {
                continue;
            }
            if (SuspendThread(h) == static_cast<DWORD>(-1)) {
                CloseHandle(h);
                continue;
            }
            CONTEXT sync{};
            sync.ContextFlags = CONTEXT_CONTROL;
            if (GetThreadContext(h, &sync) && hi > lo && sync.Rip >= lo && sync.Rip < hi) {
                clear = false;
            }
            if (f.count < 512) {
                f.handles[f.count++] = h;
            } else {
                ResumeThread(h);
                CloseHandle(h);
            }
        } while (Thread32Next(snap, &te));
    }
    CloseHandle(snap);
    return clear;
}

inline void thaw_threads(ThreadFreeze& f) noexcept {
    for (int i = 0; i < f.count; ++i) {
        ResumeThread(f.handles[i]);
        CloseHandle(f.handles[i]);
    }
    f.count = 0;
}

inline bool patch_site(PatchRecord& rec,
                       std::uintptr_t site,
                       std::size_t len,
                       const std::uint8_t* code) noexcept {
    if (len == 0u || len > sizeof(rec.saved)) {
        return false;
    }
    ThreadFreeze freeze{};
    bool clear = false;
    for (int attempt = 0; attempt < 8; ++attempt) {
        clear = freeze_other_threads(freeze, site, site + len);
        if (clear) {
            break;
        }
        thaw_threads(freeze);
        SwitchToThread();
    }
    if (!clear) {
        return false;
    }
    DWORD old_protect = 0;
    bool ok = false;
    if (VirtualProtect(reinterpret_cast<void*>(site), len, PAGE_EXECUTE_READWRITE, &old_protect)) {
        std::memcpy(rec.saved, reinterpret_cast<const void*>(site), len);
        rec.site = site;
        rec.len = len;
        std::memcpy(reinterpret_cast<void*>(site), code, len);
        FlushInstructionCache(GetCurrentProcess(), reinterpret_cast<void*>(site), len);
        VirtualProtect(reinterpret_cast<void*>(site), len, old_protect, &old_protect);
        rec.active = true;
        ok = true;
    }
    thaw_threads(freeze);
    return ok;
}

inline void restore_site(PatchRecord& rec) noexcept {
    if (!rec.active) {
        return;
    }
    ThreadFreeze freeze{};
    for (int attempt = 0; attempt < 8; ++attempt) {
        if (freeze_other_threads(freeze, rec.site, rec.site + rec.len)) {
            break;
        }
        thaw_threads(freeze);
        SwitchToThread();
    }
    DWORD old_protect = 0;
    if (VirtualProtect(reinterpret_cast<void*>(rec.site), rec.len, PAGE_EXECUTE_READWRITE, &old_protect)) {
        std::memcpy(reinterpret_cast<void*>(rec.site), rec.saved, rec.len);
        FlushInstructionCache(GetCurrentProcess(), reinterpret_cast<void*>(rec.site), rec.len);
        VirtualProtect(reinterpret_cast<void*>(rec.site), rec.len, old_protect, &old_protect);
    }
    rec.active = false;
    thaw_threads(freeze);
}

inline void* alloc_near(std::uintptr_t site, std::size_t size) noexcept {
    SYSTEM_INFO si{};
    GetSystemInfo(&si);
    const std::uintptr_t gran = si.dwAllocationGranularity ? si.dwAllocationGranularity : 0x10000u;
    for (std::uintptr_t delta = gran; delta < 0x70000000ull; delta += gran * 16u) {
        for (int sign = 1; sign >= -1; sign -= 2) {
            std::uintptr_t hint = (sign > 0) ? (site + delta) : (site - delta);
            hint &= ~(gran - 1u);
            if (hint < 0x10000u) {
                continue;
            }
            void* mem = VirtualAlloc(reinterpret_cast<void*>(hint), size,
                                     MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            if (mem != nullptr) {
                return mem;
            }
        }
    }
    return nullptr;
}
#endif

inline SharedSlots* g_shared = nullptr;

// Called from the physics integration hook stub when [rsi+8] == shared->player_phys.
extern "C" inline void VISE_GAME_CALL fast_run_phys_hook(std::uint64_t col, float* dt4) noexcept {
    SharedSlots* const s = g_shared;
    if (s == nullptr || col == 0u || dt4 == nullptr) {
        return;
    }
    if (s->contact_flag != 0u) {
        s->contact_flag = 0u;
        float* const v = reinterpret_cast<float*>(col + 0xD0u);
        float* const c = reinterpret_cast<float*>(col + 0x150u);
        const float pf = s->phys_factor;
        const float inv = s->contact_inv;
        const float step = dt4[0] * pf;
        const bool longstep = (pf > 1.01f) && std::isfinite(pf) &&
                              (dt4[0] <= s->anim_lim) && (step > s->step_max);
        if (longstep) {
            const float* const pv = s->contact_v4;
            const float ph = std::sqrt(pv[0] * pv[0] + pv[1] * pv[1]);
            const float hs = std::sqrt(v[0] * v[0] + v[1] * v[1]);
            if (hs > ph && hs > 1e-4f) {
                const float k = ph / hs;
                v[0] *= k;
                v[1] *= k;
            }
            const float base_vz = (std::max)(pv[2], 0.0f);
            if (v[2] > base_vz && step > 1e-4f) {
                v[2] = base_vz + (v[2] - base_vz) * (s->step_max / step);
            }
        }
        for (int i = 0; i < 3; ++i) {
            v[i] *= inv;
            c[i] *= inv;
        }
    }

    const float f = s->phys_factor;
    if (!(f > 1.01f) || !std::isfinite(f)) {
        return;
    }
    if (dt4[0] > s->anim_lim) {
        return;
    }
    for (int i = 0; i < 4; ++i) {
        dt4[i] *= f;
    }
}

} // namespace detail

class FastRunEngine {
public:
    FastRunEngine() = default;
    ~FastRunEngine() noexcept { shutdown(); }

    FastRunEngine(const FastRunEngine&) = delete;
    FastRunEngine& operator=(const FastRunEngine&) = delete;

    // Ensures hooks are installed once on VI 1.0.2.1. Returns true if the
    // physics integration hook is live.
    bool ensure_installed() noexcept {
        if (installed_) {
            return phys_patch_.active;
        }
        if (install_attempted_) {
            return false;
        }
        install_attempted_ = true;

        const std::uintptr_t base = scarlett::game_image_base();
        if (base == 0u) {
            return false;
        }
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        IMAGE_DOS_HEADER dos{};
        IMAGE_NT_HEADERS64 nt{};
        if (!detail::rd(base, dos) || dos.e_magic != IMAGE_DOS_SIGNATURE ||
            !detail::rd(base + static_cast<std::uintptr_t>(dos.e_lfanew), nt) ||
            nt.Signature != IMAGE_NT_SIGNATURE) {
            return false;
        }
        image_base_ = base;
        image_size_ = nt.OptionalHeader.SizeOfImage;
#else
        // PengVIn names the image it mapped and its SizeOfImage (scarlett checked the headers).
        if (base != platform::image_base() || platform::image_size() == 0u) {
            return false;
        }
        image_base_ = base;
        image_size_ = platform::image_size();
#endif

        // Verify the primary physics integration site before allocating a cave.
        std::uint8_t probe[13]{};
        if (!detail::safe_copy(probe,
                               reinterpret_cast<const void*>(base + detail::kPhysSiteRva),
                               sizeof(probe)) ||
            std::memcmp(probe, detail::kPhysBytes, sizeof(probe)) != 0) {
            return false;
        }

        cave_size_ = 0x10000u;
        cave_ = static_cast<std::uint8_t*>(detail::alloc_near(base + image_size_ / 2u, cave_size_));
        if (cave_ == nullptr) {
            return false;
        }
        std::memset(cave_, 0, cave_size_);
        shared_ = reinterpret_cast<detail::SharedSlots*>(cave_);
        *shared_ = detail::SharedSlots{};
        float sm = 0.0f;
        if (detail::rd(base + detail::kStepMaxRva, sm) && sm > 0.01f && sm < 0.5f) {
            shared_->step_max = sm;
        }
        detail::g_shared = shared_;

        std::uint8_t* p = cave_ + 0x1000u;
        std::uint8_t* const end = cave_ + cave_size_;

        p = install_phys_patch(p, end);
        if (!phys_patch_.active) {
            cleanup_cave();
            return false;
        }
        p = install_rot_patch(p, end);
        p = install_contact_patch(p, end);
        p = install_speedcap_patch(p, end);
        p = install_anim_patch(p, end);

        installed_ = true;
        return true;
    }

    // Updates per-frame target pointers and multipliers from the script tick.
    // Pass active=false (or mult <= 1.01f) when off, in vehicle, airborne,
    // ragdolling, swimming, or in noclip/freecam.
    void update(bool active, bool moving, float mult) noexcept {
        if (!installed_ || shared_ == nullptr) {
            return;
        }
        if (!active || !(mult > 1.01f) || !std::isfinite(mult)) {
            deactivate();
            return;
        }

        const float clamped = std::clamp(mult, 1.0f, 5.0f);
        std::uintptr_t ped_ptr = 0u;
        if (!detail::rd(image_base_ + detail::kLocalPlayerRva, ped_ptr) || ped_ptr == 0u) {
            deactivate();
            return;
        }
        const std::uint64_t phys_inst = resolve_phys(ped_ptr);
        if (phys_inst == 0u) {
            deactivate();
            return;
        }

        float gdt = 0.0f;
        if (!detail::rd(image_base_ + detail::kGameDtRva, gdt) || gdt <= 0.0f || gdt > 0.25f) {
            gdt = 1.0f / 60.0f;
        }

        // Mild stride animation speed-up so legs keep pace naturally without
        // looking frantic; only active while the ped is actually moving.
        const float anim_mul = std::clamp(1.0f + 0.35f * (clamped - 1.0f), 1.0f, 2.2f);
        std::uint64_t anim_node = 0u;
        if (moving && anim_patch_.active) {
            if (cached_anim_x_ != 0u && !anim_ctx_valid(cached_anim_x_, ped_ptr)) {
                cached_anim_x_ = 0u;
                cached_anim_node_ = 0u;
            }
            if (cached_anim_x_ == 0u) {
                cached_anim_x_ = find_anim_ctx(ped_ptr);
                if (cached_anim_x_ != 0u) {
                    (void)detail::rd(cached_anim_x_ + 8u, cached_anim_node_);
                }
            }
            anim_node = cached_anim_node_;
        }

        const float inv = 1.0f / clamped;
        shared_->anim_lim = gdt * 2.5f;
        shared_->anim_factor = anim_mul;
        shared_->contact_inv = inv;
        for (float& m : shared_->rot_mul4) {
            m = inv;
        }
        shared_->contact_mul4[0] = clamped;
        shared_->contact_mul4[1] = clamped;
        shared_->contact_mul4[2] = clamped;
        shared_->contact_mul4[3] = 1.0f;
        shared_->phys_factor = clamped;
        std::atomic_thread_fence(std::memory_order_release);
        shared_->anim_node = anim_node;
        shared_->player_phys = phys_inst;
    }

    void deactivate() noexcept {
        if (shared_ == nullptr) {
            return;
        }
        shared_->anim_node = 0u;
        shared_->phys_factor = 1.0f;
        shared_->anim_factor = 1.0f;
        shared_->contact_inv = 1.0f;
        for (float& m : shared_->rot_mul4) {
            m = 1.0f;
        }
        for (float& m : shared_->contact_mul4) {
            m = 1.0f;
        }
        shared_->contact_flag = 0u;
        std::atomic_thread_fence(std::memory_order_release);
        shared_->player_phys = 0u;
    }

    void shutdown() noexcept {
        deactivate();
        if (!installed_) {
            cleanup_cave();
            return;
        }
        detail::restore_site(anim_patch_);
        for (auto& rec : cap_patches_) {
            detail::restore_site(rec);
        }
        detail::restore_site(contact_patch_);
        detail::restore_site(rot_patch_);
        detail::restore_site(phys_patch_);
        if (cap_unwind_ != nullptr) {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
            RtlDeleteFunctionTable(cap_unwind_);
#else
            (void)platform::delete_function_table(cap_unwind_);
#endif
            cap_unwind_ = nullptr;
        }
        installed_ = false;
        install_attempted_ = false;
        cached_anim_x_ = 0u;
        cached_anim_node_ = 0u;
        cleanup_cave();
    }

    [[nodiscard]] bool is_active() const noexcept {
        return installed_ && phys_patch_.active && shared_ != nullptr && shared_->player_phys != 0u;
    }

private:
    void cleanup_cave() noexcept {
        if (detail::g_shared == shared_) {
            detail::g_shared = nullptr;
        }
        shared_ = nullptr;
        if (cave_ != nullptr) {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
            VirtualFree(cave_, 0, MEM_RELEASE);
#else
            // A site PengVIn could not restore still jumps into the cave: keep it then.
            if (any_site_active()) {
                return;
            }
            (void)platform::near_free(reinterpret_cast<std::uintptr_t>(cave_));
#endif
            cave_ = nullptr;
            cave_size_ = 0u;
        }
    }

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    bool any_site_active() const noexcept {
        if (phys_patch_.active || rot_patch_.active || contact_patch_.active || anim_patch_.active) {
            return true;
        }
        return std::any_of(cap_patches_.begin(), cap_patches_.end(),
                           [](const detail::PatchRecord& rec) { return rec.active; });
    }
#endif

    bool in_image(std::uint64_t a) const noexcept {
        return a >= image_base_ && a < image_base_ + image_size_;
    }

    std::uint64_t resolve_phys(std::uint64_t ped) const noexcept {
        std::uint64_t h = 0u, lvl = 0u, tbl = 0u, obj = 0u;
        std::uint32_t v = 0u;
        std::uint16_t gen = 0u;
        if (!detail::rd(ped + 0x38u, h) || h == 0u || !detail::rd(h + 0x10u, v)) {
            return 0u;
        }
        if (v < 1u) {
            v = 1u;
        }
        if (!detail::rd(image_base_ + detail::kPhysLevelRva, lvl) || lvl == 0u ||
            !detail::rd(lvl + 0x28u, tbl) || tbl == 0u) {
            return 0u;
        }
        const std::uint64_t e = tbl + 16ull * (v & 0xFFFFu);
        if (!detail::rd(e + 8u, gen) || gen != static_cast<std::uint16_t>(v >> 16) ||
            !detail::rd(e, obj)) {
            return 0u;
        }
        return obj;
    }

    bool anim_ctx_valid(std::uint64_t x, std::uint64_t ped) const noexcept {
        std::uint64_t node = 0u, ent = 0u;
        float dt = 0.0f;
        if (x < 0x10000u || (x & 7u) != 0u || in_image(x) ||
            !detail::rd(x + 8u, node) || node < 0x10000u || !detail::rd(node, ent)) {
            return false;
        }
        if ((ent & ~0xFull) != ped) {
            return false;
        }
        return detail::rd(x + 0x190u, dt) && dt >= 0.0f && dt < 1.0f;
    }

    std::uint64_t find_anim_ctx(std::uint64_t ped) const noexcept {
        std::uint32_t handle = 0u;
        if (!detail::rd(ped + 0x9Cu, handle) || (handle & 0x3E0000u) != 0x60000u) {
            return 0u;
        }
        std::uint32_t stride = 0u;
        std::uint64_t map = 0u, pools = 0u;
        if (!detail::rd(image_base_ + detail::kCompStrideRva, stride) ||
            !detail::rd(image_base_ + detail::kCompMapRva, map) ||
            !detail::rd(image_base_ + detail::kCompPoolsRva, pools) ||
            stride == 0u || stride > 4096u || stride <= 0x1Cu) {
            return 0u;
        }
        const std::uint32_t idx = handle & 0x1FFFFu;
        std::uint16_t v = 0xFFFFu;
        if (!detail::rd(map + 2ull * (static_cast<std::uint64_t>(idx) * stride + 0x1Cu), v) ||
            v == 0xFFFFu) {
            return 0u;
        }
        std::uint64_t pbase = 0u, esize = 0u;
        if (!detail::rd(pools + 0x1Cu * 16ull, pbase) ||
            !detail::rd(pools + 0x1Cu * 16ull + 8u, esize) || pbase == 0u) {
            return 0u;
        }
        const std::uint64_t comp1c = pbase + static_cast<std::uint64_t>(v) * esize;
        std::uint64_t x = 0u;
        if (detail::rd(comp1c + 0x60u, x) && anim_ctx_valid(x, ped)) {
            return x;
        }
        return 0u;
    }

    std::uint8_t* install_phys_patch(std::uint8_t* p, std::uint8_t* end) noexcept {
        const std::uintptr_t site = image_base_ + detail::kPhysSiteRva;
        if (p + 0x80u > end || !detail::fits_rel32(site + 5u, reinterpret_cast<std::uintptr_t>(p))) {
            return p;
        }
        std::uint8_t* const stub = p;
        auto put32 = [&p](std::int32_t v) {
            std::memcpy(p, &v, 4u);
            p += 4u;
        };
        auto emit = [&p](std::initializer_list<std::uint8_t> bytes) {
            for (const std::uint8_t b : bytes) {
                *p++ = b;
            }
        };
        std::memcpy(p, detail::kPhysBytes, sizeof(detail::kPhysBytes));
        p += sizeof(detail::kPhysBytes);
        emit({0x50});                   // push rax
        emit({0x48, 0x8B, 0x46, 0x08}); // mov rax, [rsi+8]
        emit({0x48, 0x3B, 0x05});       // cmp rax, [rip+player_phys]
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u,
                               reinterpret_cast<std::uintptr_t>(&shared_->player_phys)));
        emit({0x58});                   // pop rax
        emit({0x75});                   // jne back
        std::uint8_t* const j = p++;
        emit({0xC5, 0xF9, 0x7F, 0x02}); // vmovdqa [rdx], xmm0
        emit({0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53, 0x50, 0x51});
        emit({0x48, 0x83, 0xEC, 0x28}); // sub rsp, 0x28
        emit({0x48, 0x89, 0xF1});       // mov rcx, rsi
        emit({0x48, 0xB8});             // mov rax, imm64
        const std::uint64_t fn = reinterpret_cast<std::uint64_t>(&detail::fast_run_phys_hook);
        std::memcpy(p, &fn, 8u);
        p += 8u;
        emit({0xFF, 0xD0});             // call rax
        emit({0x48, 0x83, 0xC4, 0x28}); // add rsp, 0x28
        emit({0x59, 0x58, 0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A});
        emit({0xC5, 0xF9, 0x6F, 0x02}); // vmovdqa xmm0, [rdx]
        *j = static_cast<std::uint8_t>(p - (j + 1u));
        emit({0xE9});                   // jmp site+13
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u, site + 13u));
        FlushInstructionCache(GetCurrentProcess(), stub, static_cast<SIZE_T>(p - stub));

        std::uint8_t code[13]{0xE9, 0, 0, 0, 0, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90};
        const std::int32_t rel = detail::rel32_to(site + 5u, reinterpret_cast<std::uintptr_t>(stub));
        std::memcpy(code + 1u, &rel, 4u);
        (void)detail::patch_site(phys_patch_, site, sizeof(code), code);
        return p;
    }

    std::uint8_t* install_rot_patch(std::uint8_t* p, std::uint8_t* end) noexcept {
        const std::uintptr_t site = image_base_ + detail::kRotSiteRva;
        std::uint8_t cur[8]{};
        if (!detail::safe_copy(cur, reinterpret_cast<const void*>(site), sizeof(cur)) ||
            std::memcmp(cur, detail::kRotBytes, sizeof(cur)) != 0) {
            return p;
        }
        if (p + 0x40u > end || !detail::fits_rel32(site + 5u, reinterpret_cast<std::uintptr_t>(p))) {
            return p;
        }
        std::uint8_t* const stub = p;
        auto put32 = [&p](std::int32_t v) {
            std::memcpy(p, &v, 4u);
            p += 4u;
        };
        auto emit = [&p](std::initializer_list<std::uint8_t> bytes) {
            for (const std::uint8_t b : bytes) {
                *p++ = b;
            }
        };
        emit({0xC5, 0x80, 0x59, 0xDA}); // vmulps xmm3, xmm15, xmm2
        emit({0x50});                   // push rax
        emit({0x48, 0x8B, 0x46, 0x08}); // mov rax, [rsi+8]
        emit({0x48, 0x3B, 0x05});       // cmp rax, [rip+player_phys]
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u,
                               reinterpret_cast<std::uintptr_t>(&shared_->player_phys)));
        emit({0x58});                   // pop rax
        emit({0x75, 0x08});             // jne skip
        emit({0xC5, 0xE0, 0x59, 0x1D}); // vmulps xmm3, xmm3, [rip+rot_mul4]
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u,
                               reinterpret_cast<std::uintptr_t>(shared_->rot_mul4)));
        emit({0xC5, 0xE8, 0x57, 0xD2}); // skip: vxorps xmm2, xmm2, xmm2
        emit({0xE9});                   // jmp site+8
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u, site + 8u));
        FlushInstructionCache(GetCurrentProcess(), stub, static_cast<SIZE_T>(p - stub));

        std::uint8_t code[8]{0xE9, 0, 0, 0, 0, 0x90, 0x90, 0x90};
        const std::int32_t rel = detail::rel32_to(site + 5u, reinterpret_cast<std::uintptr_t>(stub));
        std::memcpy(code + 1u, &rel, 4u);
        (void)detail::patch_site(rot_patch_, site, sizeof(code), code);
        return p;
    }

    std::uint8_t* install_contact_patch(std::uint8_t* p, std::uint8_t* end) noexcept {
        const std::uintptr_t site = image_base_ + detail::kContactSiteRva;
        std::uint8_t cur[6]{};
        if (!detail::safe_copy(cur, reinterpret_cast<const void*>(site), sizeof(cur)) ||
            std::memcmp(cur, detail::kContactBytes, sizeof(cur)) != 0) {
            return p;
        }
        if (p + 0x80u > end || !detail::fits_rel32(site + 5u, reinterpret_cast<std::uintptr_t>(p))) {
            return p;
        }
        std::uint8_t* const stub = p;
        auto put32 = [&p](std::int32_t v) {
            std::memcpy(p, &v, 4u);
            p += 4u;
        };
        auto emit = [&p](std::initializer_list<std::uint8_t> bytes) {
            for (const std::uint8_t b : bytes) {
                *p++ = b;
            }
        };
        auto rip = [&p, &put32](const void* target, int tail) {
            put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u + static_cast<std::uintptr_t>(tail),
                                   reinterpret_cast<std::uintptr_t>(target)));
        };
        emit({0x50});                   // push rax
        emit({0x48, 0x8B, 0x46, 0x08}); // mov rax, [rsi+8]
        emit({0x48, 0x3B, 0x05});       // cmp rax, [rip+player_phys]
        rip(&shared_->player_phys, 0);
        emit({0x75});                   // jne done
        std::uint8_t* const j = p++;
        emit({0xC5, 0xF8, 0x10, 0xB6, 0xD0, 0x00, 0x00, 0x00}); // vmovups xmm6, [rsi+0xD0]
        emit({0xC5, 0xC8, 0x59, 0x35});                         // vmulps xmm6, xmm6, [rip+contact_mul4]
        rip(shared_->contact_mul4, 0);
        emit({0xC5, 0xF8, 0x11, 0xB6, 0xD0, 0x00, 0x00, 0x00}); // vmovups [rsi+0xD0], xmm6
        emit({0xC5, 0xF8, 0x11, 0x35});                         // vmovups [rip+contact_v4], xmm6
        rip(shared_->contact_v4, 0);
        emit({0xC5, 0xF8, 0x10, 0xB6, 0x50, 0x01, 0x00, 0x00}); // vmovups xmm6, [rsi+0x150]
        emit({0xC5, 0xC8, 0x59, 0x35});                         // vmulps xmm6, xmm6, [rip+contact_mul4]
        rip(shared_->contact_mul4, 0);
        emit({0xC5, 0xF8, 0x11, 0xB6, 0x50, 0x01, 0x00, 0x00}); // vmovups [rsi+0x150], xmm6
        emit({0xC7, 0x05});                                     // mov dword ptr [rip+contact_flag], 1
        rip(&shared_->contact_flag, 4);
        put32(1);
        *j = static_cast<std::uint8_t>(p - (j + 1u));
        emit({0x58});                   // done: pop rax
        std::memcpy(p, detail::kContactBytes, sizeof(detail::kContactBytes));
        p += sizeof(detail::kContactBytes);
        emit({0xE9});                   // jmp site+6
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u, site + 6u));
        FlushInstructionCache(GetCurrentProcess(), stub, static_cast<SIZE_T>(p - stub));

        std::uint8_t code[6]{0xE9, 0, 0, 0, 0, 0x90};
        const std::int32_t rel = detail::rel32_to(site + 5u, reinterpret_cast<std::uintptr_t>(stub));
        std::memcpy(code + 1u, &rel, 4u);
        (void)detail::patch_site(contact_patch_, site, sizeof(code), code);
        return p;
    }

    std::uint8_t* install_speedcap_patch(std::uint8_t* p, std::uint8_t* end) noexcept {
        if (!contact_patch_.active) {
            return p;
        }
        const std::uintptr_t getter = image_base_ + detail::kSpeedCapRva;
        if (p + 0x80u > end || !detail::fits_rel32(reinterpret_cast<std::uintptr_t>(p), getter)) {
            return p;
        }
        std::uint8_t* const stub = p;
        auto put32 = [&p](std::int32_t v) {
            std::memcpy(p, &v, 4u);
            p += 4u;
        };
        auto emit = [&p](std::initializer_list<std::uint8_t> bytes) {
            for (const std::uint8_t b : bytes) {
                *p++ = b;
            }
        };
        auto rip = [&p, &put32](std::uintptr_t target) {
            put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u, target));
        };
        emit({0x48, 0x8B, 0x05}); // mov rax, [rip+player_phys]
        rip(reinterpret_cast<std::uintptr_t>(&shared_->player_phys));
        emit({0x48, 0x85, 0xC0}); // test rax, rax
        emit({0x74});             // jz J
        std::uint8_t* const j1 = p++;
        emit({0x48, 0x3B, 0x48, 0x08}); // cmp rcx, [rax+8]
        emit({0x75});                   // jne J
        std::uint8_t* const j2 = p++;
        std::uint8_t* const f = p;
        emit({0x53});                   // push rbx
        emit({0x48, 0x83, 0xEC, 0x20}); // sub rsp, 0x20
        emit({0x48, 0x89, 0xD3});       // mov rbx, rdx
        emit({0xE8});                   // call getter
        rip(getter);
        emit({0xC4, 0xE2, 0x79, 0x18, 0x0D}); // vbroadcastss xmm1, [rip+phys_factor]
        rip(reinterpret_cast<std::uintptr_t>(&shared_->phys_factor));
        emit({0xC5, 0xF0, 0x59, 0x03});       // vmulps xmm0, xmm1, [rbx]
        emit({0xC5, 0xF8, 0x11, 0x03});       // vmovups [rbx], xmm0
        emit({0x48, 0x83, 0xC4, 0x20});       // add rsp, 0x20
        emit({0x5B, 0xC3});                   // pop rbx; ret
        std::uint8_t* const f_end = p;
        *j1 = static_cast<std::uint8_t>(p - (j1 + 1u));
        *j2 = static_cast<std::uint8_t>(p - (j2 + 1u));
        emit({0xE9}); // jmp getter
        rip(getter);
        while ((reinterpret_cast<std::uintptr_t>(p) & 7u) != 0u) {
            *p++ = 0xCCu;
        }
        std::uint8_t* const uw = p;
        emit({0x01, 0x05, 0x02, 0x00, 0x05, 0x32, 0x01, 0x30});
        auto* const rf = reinterpret_cast<RUNTIME_FUNCTION*>(p);
        p += sizeof(RUNTIME_FUNCTION);
        rf->BeginAddress = static_cast<DWORD>(f - stub);
        rf->EndAddress = static_cast<DWORD>(f_end - stub);
        rf->UnwindData = static_cast<DWORD>(uw - stub);
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        if (RtlAddFunctionTable(rf, 1u, reinterpret_cast<DWORD64>(stub))) {
#else
        if (platform::add_function_table(rf, 1u, reinterpret_cast<DWORD64>(stub))) {
#endif
            cap_unwind_ = rf;
        }
        FlushInstructionCache(GetCurrentProcess(), stub, static_cast<SIZE_T>(p - stub));

        const std::uintptr_t stub_addr = reinterpret_cast<std::uintptr_t>(stub);
        for (std::size_t k = 0u; k < detail::kNumCapCalls; ++k) {
            const std::uintptr_t site = image_base_ + detail::kSpeedCapCalls[k];
            std::uint8_t cur[5]{};
            std::int32_t r = 0;
            if (!detail::safe_copy(cur, reinterpret_cast<const void*>(site), sizeof(cur)) ||
                cur[0] != 0xE8u) {
                continue;
            }
            std::memcpy(&r, cur + 1u, 4u);
            if (site + 5u + static_cast<std::intptr_t>(r) != getter ||
                !detail::fits_rel32(site + 5u, stub_addr)) {
                continue;
            }
            std::uint8_t code[5]{0xE8, 0, 0, 0, 0};
            const std::int32_t rel = detail::rel32_to(site + 5u, stub_addr);
            std::memcpy(code + 1u, &rel, 4u);
            (void)detail::patch_site(cap_patches_[k], site, sizeof(code), code);
        }
        return p;
    }

    std::uint8_t* install_anim_patch(std::uint8_t* p, std::uint8_t* end) noexcept {
        const std::uintptr_t site = image_base_ + detail::kAnimCtxSiteRva;
        std::uint8_t cur[8]{};
        if (!detail::safe_copy(cur, reinterpret_cast<const void*>(site), sizeof(cur)) ||
            std::memcmp(cur, detail::kAnimCtxBytes, sizeof(cur)) != 0) {
            return p;
        }
        if (p + 0x60u > end || !detail::fits_rel32(site + 5u, reinterpret_cast<std::uintptr_t>(p))) {
            return p;
        }
        std::uint8_t* const stub = p;
        auto put32 = [&p](std::int32_t v) {
            std::memcpy(p, &v, 4u);
            p += 4u;
        };
        auto jmp_back = [&]() {
            *p++ = 0xE9u;
            put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u, site + 8u));
        };
        *p++ = 0x50u; // push rax
        *p++ = 0x9Cu; // pushfq
        *p++ = 0x48u;
        *p++ = 0x8Bu;
        *p++ = 0x05u; // mov rax, [rip+anim_node]
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u,
                               reinterpret_cast<std::uintptr_t>(&shared_->anim_node)));
        *p++ = 0x48u;
        *p++ = 0x85u;
        *p++ = 0xC0u; // test rax, rax
        *p++ = 0x74u; // jz not_player
        std::uint8_t* const j0 = p++;
        *p++ = 0x48u;
        *p++ = 0x3Bu;
        *p++ = 0x41u;
        *p++ = 0x08u; // cmp rax, [rcx+8]
        *p++ = 0x75u; // jne not_player
        std::uint8_t* const j1 = p++;
        std::memcpy(p, detail::kAnimCtxBytes, sizeof(detail::kAnimCtxBytes));
        p += sizeof(detail::kAnimCtxBytes);
        *p++ = 0xC5u;
        *p++ = 0xF8u;
        *p++ = 0x2Eu;
        *p++ = 0x35u; // vucomiss xmm6, [rip+anim_lim]
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u,
                               reinterpret_cast<std::uintptr_t>(&shared_->anim_lim)));
        *p++ = 0x77u; // ja done
        std::uint8_t* const ja = p++;
        *p++ = 0xC5u;
        *p++ = 0xCAu;
        *p++ = 0x59u;
        *p++ = 0x35u; // vmulss xmm6, xmm6, [rip+anim_factor]
        put32(detail::rel32_to(reinterpret_cast<std::uintptr_t>(p) + 4u,
                               reinterpret_cast<std::uintptr_t>(&shared_->anim_factor)));
        *ja = static_cast<std::uint8_t>(p - (ja + 1u));
        *p++ = 0x9Du; // popfq
        *p++ = 0x58u; // pop rax
        jmp_back();
        *j1 = static_cast<std::uint8_t>(p - (j1 + 1u));
        *j0 = static_cast<std::uint8_t>(p - (j0 + 1u));
        *p++ = 0x9Du;
        *p++ = 0x58u;
        std::memcpy(p, detail::kAnimCtxBytes, sizeof(detail::kAnimCtxBytes));
        p += sizeof(detail::kAnimCtxBytes);
        jmp_back();
        FlushInstructionCache(GetCurrentProcess(), stub, static_cast<SIZE_T>(p - stub));

        std::uint8_t code[8]{0xE9, 0, 0, 0, 0, 0x90, 0x90, 0x90};
        const std::int32_t rel = detail::rel32_to(site + 5u, reinterpret_cast<std::uintptr_t>(stub));
        std::memcpy(code + 1u, &rel, 4u);
        (void)detail::patch_site(anim_patch_, site, sizeof(code), code);
        return p;
    }

    std::uintptr_t image_base_ = 0u;
    std::uintptr_t image_size_ = 0u;
    std::uint8_t* cave_ = nullptr;
    std::size_t cave_size_ = 0u;
    detail::SharedSlots* shared_ = nullptr;
    detail::PatchRecord phys_patch_{};
    detail::PatchRecord rot_patch_{};
    detail::PatchRecord contact_patch_{};
    detail::PatchRecord anim_patch_{};
    std::array<detail::PatchRecord, detail::kNumCapCalls> cap_patches_{};
    RUNTIME_FUNCTION* cap_unwind_ = nullptr;
    std::uint64_t cached_anim_x_ = 0u;
    std::uint64_t cached_anim_node_ = 0u;
    bool install_attempted_ = false;
    bool installed_ = false;
};

#else

class FastRunEngine {
public:
    bool ensure_installed() noexcept { return false; }
    void update(bool, bool, float) noexcept {}
    void deactivate() noexcept {}
    void shutdown() noexcept {}
    [[nodiscard]] bool is_active() const noexcept { return false; }
};

#endif

} // namespace vise_menu::fast_run
