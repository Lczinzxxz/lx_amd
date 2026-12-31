#pragma once

#include <cmath>
#include <cstdint>

namespace vise_menu::scarlett {

// ---------------------------------------------------------------------------
// 1.0.2.1 Engine-Native First-Person Camera View Mode Controller State Machine
// Attribution (MIT License): ACDevkit/Kerosene (src/firstperson.cpp) &
// ChuangHoward902/first-person-native.
//
// Portable, Win32-free state machine that owns component validation,
// transition/restore lifecycle, pause short-circuiting, and clean shutdown.
// Platform layers (scarlett_runtime.cpp on Win32, unit tests on Linux/Win32)
// inject memory and hook callbacks via FirstPersonControllerOps.
// ---------------------------------------------------------------------------

inline constexpr std::uintptr_t kFpCallSiteRva           = 0x04224457u; // call rel32 -> view-mode switch (rcx = camera component)
inline constexpr std::uintptr_t kFpSwitchRva             = 0x00AA00F0u; // void (component*)
inline constexpr std::uintptr_t kFpVtableRva             = 0x065B7D70u; // camera component vtable
inline constexpr std::uintptr_t kFpUpdateRva             = 0x042240E0u; // vtable slot 5 (per-frame update)
inline constexpr std::uintptr_t kFpModeOff               = 0x98u;       // current view mode (0 third person, 2 first person)
inline constexpr std::uintptr_t kFpRequestOff            = 0xA8u;       // requested view mode (-1 none, 0 third, 2 first)
inline constexpr std::int32_t   kFpModeFirst             = 2;
inline constexpr std::int32_t   kFpModeThird             = 0;
inline constexpr std::int32_t   kFpReqNone               = -1;
inline constexpr double         kFpVerifyIntervalSec     = 3.0;
inline constexpr double         kFpVerifyRetryBackoffSec = 30.0;
inline constexpr double         kFpRestoreTimeoutSec     = 2.0;

struct FirstPersonControllerOps {
    void* ctx = nullptr;
    bool (*verify_binary)(void* ctx, std::uintptr_t* out_base, const char** out_why) noexcept = nullptr;
    bool (*arm_hook)(void* ctx, const char** out_why) noexcept = nullptr;
    bool (*disarm_hook)(void* ctx) noexcept = nullptr;
    std::uintptr_t (*read_captured_component)(void* ctx) noexcept = nullptr;
    bool (*read_u64)(void* ctx, std::uintptr_t addr, std::uint64_t& out) noexcept = nullptr;
    bool (*read_i32)(void* ctx, std::uintptr_t addr, std::int32_t& out) noexcept = nullptr;
    bool (*write_i32)(void* ctx, std::uintptr_t addr, std::int32_t val) noexcept = nullptr;
};

struct FirstPersonController {
    int check_state = 0; // 0 = unchecked, 1 = verified, -1 = unavailable
    bool faulted = false;
    bool patched = false;
    bool applied = false;
    bool restoring = false;
    std::int32_t saved_req = kFpReqNone;
    std::uintptr_t base = 0u;
    std::uintptr_t component = 0u;
    double next_verify = 0.0;
    double restore_by = 0.0;
    const char* why = "";

    [[nodiscard]] bool is_component(std::uintptr_t comp, const FirstPersonControllerOps& ops) const noexcept {
        if (comp <= 0x10000u || base == 0u || ops.read_u64 == nullptr) {
            return false;
        }
        std::uint64_t vtable = 0u;
        return ops.read_u64(ops.ctx, comp, vtable) &&
               vtable == static_cast<std::uint64_t>(base + kFpVtableRva);
    }

    bool check(const FirstPersonControllerOps& ops) noexcept {
        if (check_state != 0) {
            return check_state > 0;
        }
        check_state = -1;
        if (ops.verify_binary == nullptr) {
            why = "camera verifier unavailable";
            return false;
        }
        std::uintptr_t verified_base = 0u;
        const char* reason = "";
        if (!ops.verify_binary(ops.ctx, &verified_base, &reason) || verified_base == 0u) {
            why = (reason != nullptr && reason[0] != '\0') ? reason : "camera verification failed";
            return false;
        }
        base = verified_base;
        check_state = 1;
        why = "";
        return true;
    }

    [[nodiscard]] bool supported(const FirstPersonControllerOps& ops) noexcept {
        return !faulted && check(ops);
    }

    void disarm(const FirstPersonControllerOps& ops) noexcept {
        if (!patched) {
            return;
        }
        if (ops.disarm_hook != nullptr && ops.disarm_hook(ops.ctx)) {
            patched = false;
        }
    }

    bool arm(const FirstPersonControllerOps& ops) noexcept {
        if (patched) {
            return true;
        }
        if (ops.arm_hook == nullptr) {
            why = "camera hook unavailable";
            return false;
        }
        const char* reason = nullptr;
        if (!ops.arm_hook(ops.ctx, &reason)) {
            if (reason != nullptr && reason[0] != '\0') {
                why = reason;
            }
            return false;
        }
        patched = true;
        return true;
    }

    void fault(const FirstPersonControllerOps& ops) noexcept {
        faulted = true;
        applied = false;
        restoring = false;
        component = 0u;
        disarm(ops);
        why = "camera memory access faulted; disabled for session";
    }

    void adopt(std::uintptr_t comp, const FirstPersonControllerOps& ops) noexcept {
        component = comp;
        applied = false;
        restoring = false;
        std::int32_t req = kFpReqNone;
        if (ops.read_i32 != nullptr) {
            (void)ops.read_i32(ops.ctx, comp + kFpRequestOff, req);
        }
        saved_req = (req == kFpModeFirst) ? kFpReqNone : req;
    }

    std::uintptr_t acquire_component(double now_seconds, const FirstPersonControllerOps& ops) noexcept {
        if (component != 0u && !is_component(component, ops)) {
            component = 0u;
            applied = false;
            restoring = false;
            next_verify = 0.0;
        }
        const bool finite_now = std::isfinite(now_seconds);
        if (!std::isfinite(next_verify)) {
            next_verify = 0.0;
        }
        if (patched) {
            const std::uintptr_t caught =
                (ops.read_captured_component != nullptr) ? ops.read_captured_component(ops.ctx) : 0u;
            if (caught != 0u && is_component(caught, ops)) {
                disarm(ops);
                if (finite_now) {
                    next_verify = now_seconds + kFpVerifyIntervalSec;
                }
                if (caught != component) {
                    adopt(caught, ops);
                }
            }
        } else if (finite_now ? (now_seconds >= next_verify) : (component == 0u)) {
            if (arm(ops)) {
                // Wait for camera update on next frame(s).
            } else if (finite_now) {
                next_verify = now_seconds + kFpVerifyRetryBackoffSec;
            }
        }
        return component;
    }

    void put_back(double now_seconds, const FirstPersonControllerOps& ops) noexcept {
        if (component != 0u && !is_component(component, ops)) {
            component = 0u;
            applied = false;
            restoring = false;
            return;
        }
        if (!applied || component == 0u) {
            applied = false;
            return;
        }
        applied = false;
        std::int32_t cur = 0;
        if (ops.read_i32 == nullptr || !ops.read_i32(ops.ctx, component + kFpRequestOff, cur)) {
            fault(ops);
            return;
        }
        if (cur != kFpModeFirst) {
            return;
        }
        const std::int32_t target = (saved_req >= 0 && saved_req != kFpModeFirst)
            ? saved_req
            : kFpModeThird;
        if (ops.write_i32 == nullptr || !ops.write_i32(ops.ctx, component + kFpRequestOff, target)) {
            fault(ops);
            return;
        }
        restoring = (target != saved_req);
        restore_by = std::isfinite(now_seconds) ? (now_seconds + kFpRestoreTimeoutSec) : 0.0;
    }

    void finish_restore(double now_seconds, const FirstPersonControllerOps& ops) noexcept {
        if (!restoring) {
            return;
        }
        if (component == 0u || !is_component(component, ops)) {
            component = 0u;
            applied = false;
            restoring = false;
            return;
        }
        std::int32_t mode = 0;
        std::int32_t req = 0;
        if (ops.read_i32 == nullptr ||
            !ops.read_i32(ops.ctx, component + kFpModeOff, mode) ||
            !ops.read_i32(ops.ctx, component + kFpRequestOff, req)) {
            fault(ops);
            return;
        }
        if (mode == kFpModeFirst && std::isfinite(now_seconds) && std::isfinite(restore_by) &&
            now_seconds < restore_by) {
            return;
        }
        if (req == kFpModeThird &&
            (ops.write_i32 == nullptr || !ops.write_i32(ops.ctx, component + kFpRequestOff, saved_req))) {
            fault(ops);
            return;
        }
        restoring = false;
    }

    void tick(bool want_on, bool paused, double now_seconds, const FirstPersonControllerOps& ops) noexcept {
        if (faulted) {
            return;
        }
        if (!want_on || paused) {
            if (check_state > 0) {
                put_back(now_seconds, ops);
                disarm(ops);
                finish_restore(now_seconds, ops);
            }
            return;
        }
        if (!check(ops)) {
            return;
        }
        finish_restore(now_seconds, ops);
        const std::uintptr_t comp = acquire_component(now_seconds, ops);
        if (comp == 0u) {
            return;
        }
        restoring = false;
        std::int32_t req = 0;
        if (ops.read_i32 == nullptr || !ops.read_i32(ops.ctx, comp + kFpRequestOff, req)) {
            fault(ops);
            return;
        }
        if (req != kFpModeFirst) {
            if (!applied) {
                saved_req = req;
            }
            if (ops.write_i32 == nullptr || !ops.write_i32(ops.ctx, comp + kFpRequestOff, kFpModeFirst)) {
                fault(ops);
                return;
            }
        }
        applied = true;
    }

    void shutdown(const FirstPersonControllerOps& ops) noexcept {
        if (check_state > 0 && !faulted) {
            if (component != 0u && is_component(component, ops)) {
                if (applied || restoring) {
                    std::int32_t cur = 0;
                    if (ops.read_i32 == nullptr || !ops.read_i32(ops.ctx, component + kFpRequestOff, cur)) {
                        fault(ops);
                    } else if ((applied && cur == kFpModeFirst) || (restoring && cur == kFpModeThird)) {
                        if (ops.write_i32 == nullptr ||
                            !ops.write_i32(ops.ctx, component + kFpRequestOff, saved_req)) {
                            fault(ops);
                        }
                    }
                }
            }
            disarm(ops);
        } else if (patched) {
            disarm(ops);
        }
        component = 0u;
        applied = false;
        restoring = false;
        next_verify = 0.0;
        restore_by = 0.0;
        saved_req = kFpReqNone;
    }

    [[nodiscard]] int mode(const FirstPersonControllerOps& ops) const noexcept {
        if (component == 0u || faulted || !is_component(component, ops) || ops.read_i32 == nullptr) {
            return -1;
        }
        std::int32_t cur_mode = -1;
        return ops.read_i32(ops.ctx, component + kFpModeOff, cur_mode) ? static_cast<int>(cur_mode) : -1;
    }

    [[nodiscard]] const char* status(bool want_on,
                                     bool paused_freecam,
                                     bool paused_vehicle,
                                     const FirstPersonControllerOps& ops) noexcept {
        if (!supported(ops)) {
            return "Scripted Fallback";
        }
        if (!want_on) {
            return "Off";
        }
        if (paused_freecam) {
            return "Paused (Freecam)";
        }
        if (paused_vehicle) {
            return "Paused (Vehicle)";
        }
        if (component == 0u) {
            return "Binding Camera...";
        }
        return (mode(ops) == kFpModeFirst) ? "Active (1.0.2.1)" : "Switching...";
    }
};

} // namespace vise_menu::scarlett
