// Sandbox Physics Toys for VI Xbox Series 1.0.2.1.
// Attribution (MIT License): ACDevkit/Kerosene (src/sandbox.cpp,
// research/sandbox/NOTES.md; Gamen0ut PR #174).

#include "trainer.hpp"

#include "menu_rows.hpp"
#include "scarlett_runtime.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <string>
#include <vector>

namespace vise_menu {
namespace {

using namespace sandbox;

constexpr float kTwoPi = 6.28318530718f;
constexpr uint32_t kJoltShakeHash = natives::joaat32("JOLT_SHAKE");
constexpr uint32_t kFxSmokePlane  = natives::joaat32("veh_engine_smoke_plane");
constexpr uint32_t kFxDownwash    = natives::joaat32("veh_air_downwash_dirt");
constexpr uint32_t kFxSparksLrg   = natives::joaat32("ent_amb_electric_sparks_lrg");
constexpr uint32_t kFxCrackle     = natives::joaat32("ent_amb_electric_crackle");
constexpr uint32_t kFxBurstLoop   = natives::joaat32("ent_anm_electric_sparks_burst_loop");
constexpr uint32_t kFxBonfire     = natives::joaat32("ent_amb_fire_bonfire");
constexpr uint32_t kFxTorch       = natives::joaat32("ent_amb_fire_torch");

bool same_ent(vise::NativeHandle a, vise::NativeHandle b) noexcept {
    return a.lo == b.lo && a.hi == b.hi;
}

bool live_entity(const natives::Invoker& inv, vise::NativeHandle e) noexcept {
    return Trainer::entity_guid_callable(e) && inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, e);
}

float dist3(vise::Vec3 a, vise::Vec3 b) noexcept {
    const float dx = a.x - b.x;
    const float dy = a.y - b.y;
    const float dz = a.z - b.z;
    return std::sqrt(dx * dx + dy * dy + dz * dz);
}

vise::Vec3 cam_forward_from_rot(vise::Vec3 rot_rad) noexcept {
    const float pitch = std::isfinite(rot_rad.x) ? rot_rad.x : 0.0f;
    const float yaw = std::isfinite(rot_rad.z) ? rot_rad.z : 0.0f;
    const float cp = std::cos(pitch);
    return {-std::sin(yaw) * cp, std::cos(yaw) * cp, std::sin(pitch)};
}

void push_entity(const natives::Invoker& inv, vise::NativeHandle e, vise::Vec3 impulse) noexcept {
    if (!live_entity(inv, e) || !finite_vec(impulse)) {
        return;
    }
    inv.call<void>(natives::hash::APPLY_FORCE_TO_ENTITY,
                   e,
                   static_cast<int32_t>(1),
                   impulse,
                   vise::Vec3{0.0f, 0.0f, 0.0f},
                   static_cast<int32_t>(0),
                   false, true, true, false, true);
}

bool ptfx_core_ready(const natives::Invoker& inv) noexcept {
    if (!inv.ready()) {
        return false;
    }
    if (inv.call<bool>(natives::hash::HAS_NAMED_PTFX_ASSET_LOADED, kPtfxCoreAssetHash)) {
        return true;
    }
    inv.call<void>(natives::hash::REQUEST_NAMED_PTFX_ASSET, kPtfxCoreAssetHash);
    return false;
}

int32_t ptfx_start_at(const natives::Invoker& inv, uint32_t fx_hash, vise::Vec3 pos, float scale) noexcept {
    if (!ptfx_core_ready(inv) || !finite_vec(pos)) {
        return 0;
    }
    inv.call<void>(natives::hash::USE_PARTICLE_FX_ASSET, kPtfxCoreAssetHash);
    return inv.call<int32_t>(
        natives::hash::START_PTFX_LOOPED_AT_COORD,
        fx_hash, pos, vise::Vec3{0.0f, 0.0f, 0.0f}, scale,
        false, false, false, false, static_cast<int32_t>(0));
}

int32_t ptfx_start_on_entity(const natives::Invoker& inv, uint32_t fx_hash,
                             vise::NativeHandle e, vise::Vec3 off, float scale) noexcept {
    if (!ptfx_core_ready(inv) || !live_entity(inv, e)) {
        return 0;
    }
    inv.call<void>(natives::hash::USE_PARTICLE_FX_ASSET, kPtfxCoreAssetHash);
    return inv.call<int32_t>(
        natives::hash::START_PTFX_LOOPED_ON_ENTITY,
        fx_hash, e, off, vise::Vec3{0.0f, 0.0f, 0.0f}, scale,
        false, false, false, false, static_cast<int32_t>(0));
}

void ptfx_release(const natives::Invoker& inv, int32_t& handle) noexcept {
    if (handle <= 0) {
        return;
    }
    if (inv.ready()) {
        inv.call<void>(natives::hash::STOP_PARTICLE_FX_LOOPED, handle, false);
    }
    handle = 0;
}

void ptfx_stop(const natives::Invoker& inv, int32_t& handle) noexcept {
    if (handle <= 0) {
        return;
    }
    if (inv.ready()) {
        inv.call<void>(natives::hash::STOP_PARTICLE_FX_LOOPED, handle, false);
        inv.call<void>(natives::hash::REMOVE_PARTICLE_FX, handle, false);
    }
    handle = 0;
}

FxEmitter make_emitter(SandboxRuntime& rt, uint32_t fx_hash, float scale) noexcept {
    FxEmitter em{};
    em.fx_hash = fx_hash;
    em.scale = scale;
    for (float& s : em.seed) {
        s = rt.next_unit();
    }
    return em;
}

void place_emitter(const natives::Invoker& inv, FxEmitter& em, vise::Vec3 pos) noexcept {
    if (!finite_vec(pos)) {
        return;
    }
    if (em.handle > 0 && !inv.call<bool>(natives::hash::DOES_PARTICLE_FX_LOOPED_EXIST, em.handle)) {
        ptfx_stop(inv, em.handle);
    }
    if (em.handle <= 0) {
        em.handle = ptfx_start_at(inv, em.fx_hash, pos, em.scale);
    } else {
        inv.call<void>(natives::hash::SET_PARTICLE_FX_LOOPED_OFFSETS, em.handle, pos, vise::Vec3{0.0f, 0.0f, 0.0f});
    }
}

void stop_all_emitters(const natives::Invoker& inv, std::vector<FxEmitter>& set) noexcept {
    for (FxEmitter& em : set) {
        ptfx_stop(inv, em.handle);
    }
    set.clear();
}

void release_caught_gravity(const natives::Invoker& inv, std::vector<CaughtEntry>& list) noexcept {
    for (const CaughtEntry& c : list) {
        if (live_entity(inv, c.entity)) {
            inv.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, c.entity, true);
        }
    }
    list.clear();
}

void steer_caught(const natives::Invoker& inv, CaughtEntry& c, vise::Vec3 vel, double now) noexcept {
    if (!live_entity(inv, c.entity) || !finite_vec(vel)) {
        return;
    }
    if (c.is_ped && !inv.call<bool>(natives::hash::IS_PED_RAGDOLL, c.entity)) {
        if (now - c.kicked_at > 0.6) {
            push_entity(inv, c.entity, {vel.x * 0.3f, vel.y * 0.3f, 6.0f});
            c.kicked_at = now;
        }
        return;
    }
    inv.call<void>(natives::hash::FREEZE_ENTITY_POSITION, c.entity, false);
    inv.call<void>(natives::hash::SET_ENTITY_VELOCITY, c.entity, vel);
}

bool probe_los(const natives::Invoker& inv,
               vise::Vec3 from,
               vise::Vec3 to,
               int32_t flags,
               vise::NativeHandle ignore,
               vise::Vec3& out_hit,
               vise::NativeHandle* out_ent = nullptr) noexcept {
    if (!inv.ready() || !finite_vec(from) || !finite_vec(to)) {
        return false;
    }
    const int32_t h = inv.call<int32_t>(
        natives::hash::START_EXPENSIVE_SYNC_LOS_PROBE,
        from, to, flags, ignore, static_cast<int32_t>(7));
    if (h == 0) {
        return false;
    }
    int32_t did_hit = 0;
    natives::AlignedVec3 hit_pos{};
    natives::AlignedVec3 hit_norm{};
    vise::NativeHandle hit_ent{};
    const int32_t st = inv.call<int32_t>(
        natives::hash::GET_SHAPE_TEST_RESULT,
        h, &did_hit, &hit_pos, &hit_norm, &hit_ent, false);
    if (st != 2 || did_hit == 0) {
        return false;
    }
    out_hit = hit_pos.to_vec3();
    if (out_ent != nullptr) {
        *out_ent = hit_ent;
    }
    return finite_vec(out_hit);
}

bool probe_floor_under(const natives::Invoker& inv, vise::Vec3 at, vise::NativeHandle ignore, float& out_z) noexcept {
    vise::Vec3 hit{};
    if (!probe_los(inv, {at.x, at.y, at.z + 2.0f}, {at.x, at.y, at.z - 8.0f}, 1 | 2 | 16, ignore, hit)) {
        return false;
    }
    out_z = hit.z;
    return true;
}

float ground_z_at(const natives::Invoker& inv, vise::Vec3 at, float fallback_z) noexcept {
    float gz = 0.0f;
    natives::AlignedVec3 normal{};
    if (inv.call<bool>(natives::hash::GET_GROUND_Z_AND_NORMAL,
                       vise::Vec3{at.x, at.y, at.z + 50.0f}, &gz, &normal) &&
        std::isfinite(gz) && std::fabs(gz - fallback_z) < 60.0f) {
        return gz;
    }
    return fallback_z;
}

struct NearbyEntity {
    vise::NativeHandle entity{};
    vise::Vec3 pos{};
    float dist = 0.0f;
};

} // namespace

namespace sandbox {

void wake_cannon_vehicle(const natives::Invoker& inv,
                         vise::NativeHandle veh,
                         vise::Vec3 velocity,
                         bool apply_impulse) noexcept {
    if (!inv.ready() || !Trainer::entity_guid_callable(veh)) {
        return;
    }
    struct Ops {
        const natives::Invoker& inv;
        vise::NativeHandle veh;
        void set_mission_entity(bool a, bool b) {
            inv.call<void>(natives::hash::SET_ENTITY_AS_MISSION_ENTITY, veh, a, b);
        }
        void load_collision(bool on) {
            inv.call<void>(natives::hash::SET_ENTITY_LOAD_COLLISION_FLAG, veh, on);
        }
        void clear_freeze_waiting_on_collision(bool on) {
            inv.call<void>(natives::hash::SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION, veh, on);
        }
        void enable_collision(bool on, bool keep_physics, bool p3) {
            inv.call<void>(natives::hash::SET_ENTITY_COLLISION, veh, on, keep_physics, p3);
        }
        void unfreeze(bool frozen) {
            inv.call<void>(natives::hash::FREEZE_ENTITY_POSITION, veh, frozen);
        }
        void set_dynamic(bool on) {
            inv.call<void>(natives::hash::SET_ENTITY_DYNAMIC, veh, on);
        }
        void set_entity_gravity(bool on) {
            inv.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, veh, on);
        }
        void set_vehicle_gravity(bool on) {
            inv.call<void>(natives::hash::SET_VEHICLE_GRAVITY, veh, on);
        }
        void activate_physics() {
            inv.call<void>(natives::hash::ACTIVATE_PHYSICS, veh);
        }
        void set_engine_on(bool on, bool instantly, bool disable_auto_start) {
            inv.call<void>(natives::hash::SET_VEHICLE_ENGINE_ON, veh, on, instantly, disable_auto_start);
        }
        void set_forward_speed(float speed, bool deferred) {
            inv.call<void>(natives::hash::SET_VEHICLE_FORWARD_SPEED, veh, speed, deferred);
        }
        void set_velocity(vise::Vec3 vel) {
            inv.call<void>(natives::hash::SET_ENTITY_VELOCITY, veh, vel);
        }
        void apply_launch_impulse(vise::Vec3 impulse) {
            if (!finite_vec(impulse)) {
                return;
            }
            inv.call<void>(natives::hash::APPLY_FORCE_TO_ENTITY,
                           veh,
                           static_cast<int32_t>(1),
                           impulse,
                           vise::Vec3{0.0f, 0.0f, 0.0f},
                           static_cast<int32_t>(0),
                           false, true, true, false, true);
        }
    };
    run_vehicle_cannon_wake(Ops{inv, veh}, velocity, apply_impulse);
}

} // namespace sandbox

void Trainer::apply_sandbox_toys_tick(vise::NativeHandle ped, double dt) {
    sandbox_rt_.clock_sec += dt;
    const double now = sandbox_rt_.clock_sec;

    SandboxConfig cfg{};
    bool god_mode = false;
    {
        std::lock_guard<std::mutex> lk(state_mutex_);
        cfg = sanitize_sandbox_config(sandbox_cfg_);
        god_mode = self_.god_mode;
    }

    // Fast-path when all 13 sandbox toys are disabled and no transient/cleanup state
    // remains: skip DOES_ENTITY_EXIST, GET_ENTITY_COORDS, and get_player_vehicle().
    const bool any_active_or_pending =
        count_active_toggles(cfg) > 0 ||
        !sandbox_rt_.floaters.empty() ||
        !sandbox_rt_.tornado_caught.empty() || !sandbox_rt_.tornado_fx.empty() ||
        !sandbox_rt_.tornado_flung.empty() || sandbox_rt_.tornado_placed ||
        !sandbox_rt_.hole_caught.empty() || !sandbox_rt_.hole_fx.empty() ||
        sandbox_rt_.hole_placed ||
        !sandbox_rt_.punched.empty() || !sandbox_rt_.punch_hp.empty() ||
        sandbox_rt_.slam_armed_until > 0.0 || sandbox_rt_.slam_from >= 0.0 ||
        sandbox_rt_.slam_safe_invincible ||
        sandbox_rt_.eject_from >= 0.0 || sandbox_rt_.eject_blow_at > 0.0 ||
        sandbox_rt_.eject_safe_invincible ||
        !sandbox_rt_.low_grav_vehicles.empty() ||
        !sandbox_rt_.chain_fuses.empty() || !sandbox_rt_.chain_alive.empty() ||
        !sandbox_rt_.fires.empty() || !sandbox_rt_.fire_path.empty() ||
        !sandbox_rt_.lit_peds.empty() ||
        !sandbox_rt_.grav_gun_floaters.empty() || !sandbox_rt_.frozen_entities.empty();
    if (!any_active_or_pending) {
        return;
    }

    if (!live_entity(inv_, ped)) {
        return;
    }

    const vise::Vec3 me_pos = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
    if (!finite_vec(me_pos)) {
        return;
    }
    const vise::NativeHandle player_veh = get_player_vehicle(ped);

    auto collect_around_point = [&](vise::Vec3 center, float radius, float below, float above,
                                    int affect, bool flat_check) -> std::vector<NearbyEntity> {
        std::vector<NearbyEntity> out;
        const float reach = std::min(250.0f, dist3(me_pos, center) + radius + above);

        auto try_add = [&](vise::NativeHandle e) {
            if (!live_entity(inv_, e) || same_ent(e, ped) ||
                (player_veh.valid() && same_ent(e, player_veh)) ||
                is_tracked_bodyguard(e)) {
                return;
            }
            for (const NearbyEntity& existing : out) {
                if (same_ent(existing.entity, e)) {
                    return;
                }
            }
            const vise::Vec3 p = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, e, true);
            if (!finite_vec(p)) {
                return;
            }
            if (flat_check) {
                const float d = std::hypot(p.x - center.x, p.y - center.y);
                if (d <= radius && p.z >= center.z - below && p.z <= center.z + above) {
                    out.push_back({e, p, d});
                }
            } else {
                const float d = dist3(p, center);
                if (d <= radius) {
                    out.push_back({e, p, d});
                }
            }
        };

        if (affect != static_cast<int>(AffectFilter::VehiclesOnly)) {
            alignas(16) uint64_t buf[8]{};
            inv_.call<void>(natives::hash::GET_PED_NEARBY_PEDS, ped, buf, static_cast<int32_t>(-1));
            std::vector<vise::NativeHandle> native_peds;
            if (scarlett::scan_managed_entity_array(buf, native_peds, 64u)) {
                for (const auto& h : native_peds) {
                    try_add(h);
                }
            } else {
                for (const auto& entry : scarlett::find_nearby_peds(inv_, ped, me_pos, reach, 64u)) {
                    try_add(entry.handle);
                }
            }
        }
        if (affect != static_cast<int>(AffectFilter::PedsOnly)) {
            alignas(16) uint64_t buf[8]{};
            inv_.call<void>(natives::hash::GET_PED_NEARBY_VEHICLES, ped, buf);
            std::vector<vise::NativeHandle> native_vehs;
            if (scarlett::scan_managed_entity_array(buf, native_vehs, 64u)) {
                for (const auto& h : native_vehs) {
                    try_add(h);
                }
            } else {
                for (const auto& v : scarlett::find_nearby_vehicles(inv_, me_pos, reach, player_veh, 64u)) {
                    try_add(v);
                }
            }
        }
        return out;
    };

    auto catch_new = [&](std::vector<CaughtEntry>& list, const std::vector<NearbyEntity>& found) {
        for (const NearbyEntity& n : found) {
            if (list.size() >= kMaxCaught) {
                return;
            }
            bool known = false;
            for (const CaughtEntry& c : list) {
                if (same_ent(c.entity, n.entity)) {
                    known = true;
                    break;
                }
            }
            if (known) {
                continue;
            }
            const bool is_ped = inv_.call<bool>(natives::hash::IS_ENTITY_A_PED, n.entity);
            if (is_ped) {
                inv_.call<void>(natives::hash::SET_PED_CAN_RAGDOLL, n.entity, true);
            }
            list.push_back({n.entity, is_ped, 0.0});
        }
    };

    // ---- 1. Force Field ----
    if (cfg.force_field && now >= sandbox_rt_.field_next) {
        sandbox_rt_.field_next = now + 0.1;
        for (const NearbyEntity& n : collect_around_point(me_pos, cfg.field_radius, cfg.field_radius, cfg.field_radius,
                                                          cfg.field_affect, false)) {
            push_entity(inv_, n.entity,
                        compute_push_away_impulse(n.pos, me_pos, cfg.field_radius, cfg.field_strength, 0.15f));
        }
    }

    // ---- 2. Gravity Inverter ----
    if (!cfg.gravity_inverter) {
        if (!sandbox_rt_.floaters.empty()) {
            for (const FloaterEntry& f : sandbox_rt_.floaters) {
                if (live_entity(inv_, f.entity)) {
                    inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, f.entity, true);
                }
            }
            sandbox_rt_.floaters.clear();
        }
    } else {
        if (now >= sandbox_rt_.invert_next) {
            sandbox_rt_.invert_next = now + 0.1;
            std::erase_if(sandbox_rt_.floaters, [&](const FloaterEntry& f) {
                return !live_entity(inv_, f.entity);
            });
            for (const NearbyEntity& n : collect_around_point(me_pos, cfg.invert_radius, cfg.invert_radius,
                                                              cfg.invert_radius, cfg.invert_affect, false)) {
                if (sandbox_rt_.floaters.size() >= kMaxFloaters) {
                    break;
                }
                bool known = false;
                for (const FloaterEntry& f : sandbox_rt_.floaters) {
                    if (same_ent(f.entity, n.entity)) {
                        known = true;
                        break;
                    }
                }
                if (known) {
                    continue;
                }
                const bool is_ped = inv_.call<bool>(natives::hash::IS_ENTITY_A_PED, n.entity);
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, n.entity, false);
                if (is_ped) {
                    inv_.call<void>(natives::hash::SET_PED_CAN_RAGDOLL, n.entity, true);
                }
                push_entity(inv_, n.entity, {0.0f, 0.0f, cfg.invert_lift});
                sandbox_rt_.floaters.push_back({n.entity, n.pos.z, now, is_ped});
            }
        }
        for (FloaterEntry& f : sandbox_rt_.floaters) {
            if (!live_entity(inv_, f.entity)) {
                continue;
            }
            const float z = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, f.entity, true).z;
            const bool at_top = z >= f.base_z + cfg.invert_ceiling;
            if (!f.is_ped) {
                if (at_top) {
                    inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, f.entity, vise::Vec3{0.0f, 0.0f, 0.0f});
                } else if (z < f.base_z + 0.5f && now - f.kicked_at > 0.6) {
                    push_entity(inv_, f.entity, {0.0f, 0.0f, cfg.invert_lift});
                    f.kicked_at = now;
                }
                continue;
            }
            if (z < f.base_z + 0.5f && !inv_.call<bool>(natives::hash::IS_PED_RAGDOLL, f.entity) &&
                now - f.kicked_at > 0.6) {
                push_entity(inv_, f.entity, {0.0f, 0.0f, cfg.invert_lift});
                f.kicked_at = now;
                continue;
            }
            inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, f.entity,
                            vise::Vec3{0.0f, 0.0f, at_top ? 0.0f : cfg.invert_lift});
        }
    }

    // ---- 3. Tornado ----
    if (!cfg.tornado) {
        if (!sandbox_rt_.tornado_caught.empty()) {
            release_caught_gravity(inv_, sandbox_rt_.tornado_caught);
        }
        if (!sandbox_rt_.tornado_fx.empty()) {
            stop_all_emitters(inv_, sandbox_rt_.tornado_fx);
        }
        sandbox_rt_.tornado_flung.clear();
        sandbox_rt_.tornado_placed = false;
    } else {
        if (!sandbox_rt_.tornado_placed) {
            const vise::Vec3 fwd = cam_forward_from_rot(
                inv_.call<vise::Vec3>(natives::hash::GET_GAMEPLAY_CAM_ROT, static_cast<int32_t>(2)));
            float fx = fwd.x;
            float fy = fwd.y;
            const float l = std::hypot(fx, fy);
            if (l < 0.1f) { fx = 0.0f; fy = 1.0f; } else { fx /= l; fy /= l; }
            const vise::Vec3 ahead{me_pos.x + fx * 40.0f, me_pos.y + fy * 40.0f, me_pos.z};
            sandbox_rt_.tornado_pos = {ahead.x, ahead.y, ground_z_at(inv_, ahead, me_pos.z)};
            sandbox_rt_.tornado_target = sandbox_rt_.tornado_pos;
            sandbox_rt_.tornado_placed = true;
        }

        if (cfg.tornado_move == static_cast<int>(TornadoMoveMode::Wander) &&
            (now >= sandbox_rt_.tornado_retarget_at || dist3(sandbox_rt_.tornado_pos, sandbox_rt_.tornado_target) < 3.0f)) {
            const vise::Vec3 off = compute_ring_spawn_offset(
                sandbox_rt_.next_unit() * kTwoPi, sandbox_rt_.next_unit(), 0.0f, cfg.tornado_range);
            sandbox_rt_.tornado_target = {me_pos.x + off.x, me_pos.y + off.y, me_pos.z};
            sandbox_rt_.tornado_retarget_at = now + 8.0;
        } else if (cfg.tornado_move == static_cast<int>(TornadoMoveMode::Follow)) {
            sandbox_rt_.tornado_target = me_pos;
        }

        vise::Vec3 move_vel{};
        if (cfg.tornado_move != static_cast<int>(TornadoMoveMode::Stationary)) {
            const float dx = sandbox_rt_.tornado_target.x - sandbox_rt_.tornado_pos.x;
            const float dy = sandbox_rt_.tornado_target.y - sandbox_rt_.tornado_pos.y;
            const float l = std::hypot(dx, dy);
            if (l > 1.0f) {
                move_vel = {dx / l * cfg.tornado_speed, dy / l * cfg.tornado_speed, 0.0f};
                const float fdt = static_cast<float>(std::clamp(dt, 0.0, 0.1));
                sandbox_rt_.tornado_pos.x += move_vel.x * fdt;
                sandbox_rt_.tornado_pos.y += move_vel.y * fdt;
            }
        }

        if (now >= sandbox_rt_.tornado_scan_next) {
            sandbox_rt_.tornado_scan_next = now + 0.1;
            sandbox_rt_.tornado_pos.z = ground_z_at(inv_, sandbox_rt_.tornado_pos, sandbox_rt_.tornado_pos.z);
            std::erase_if(sandbox_rt_.tornado_flung, [&](const FlungEntry& fl) {
                return now > fl.until || !live_entity(inv_, fl.entity);
            });
            auto found = collect_around_point(sandbox_rt_.tornado_pos, cfg.tornado_radius,
                                              5.0f, cfg.tornado_height, cfg.tornado_affect, true);
            std::erase_if(found, [&](const NearbyEntity& n) {
                for (const FlungEntry& fl : sandbox_rt_.tornado_flung) {
                    if (same_ent(fl.entity, n.entity)) {
                        return true;
                    }
                }
                return false;
            });
            catch_new(sandbox_rt_.tornado_caught, found);
        }

        for (std::size_t i = 0u; i < sandbox_rt_.tornado_caught.size();) {
            CaughtEntry& c = sandbox_rt_.tornado_caught[i];
            if (!live_entity(inv_, c.entity)) {
                c = sandbox_rt_.tornado_caught.back();
                sandbox_rt_.tornado_caught.pop_back();
                continue;
            }
            const vise::Vec3 pos = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, c.entity, true);
            const TornadoSteerResult sr = compute_tornado_velocity(
                pos, sandbox_rt_.tornado_pos, cfg.tornado_radius, cfg.tornado_height,
                cfg.tornado_spin, cfg.tornado_lift, move_vel);
            if (sr.escaped) {
                if (sr.flung_out_top) {
                    inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, c.entity, sr.velocity);
                    sandbox_rt_.tornado_flung.push_back({c.entity, now + 4.0});
                }
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, c.entity, true);
                c = sandbox_rt_.tornado_caught.back();
                sandbox_rt_.tornado_caught.pop_back();
                continue;
            }
            steer_caught(inv_, c, sr.velocity, now);
            ++i;
        }

        if (!cfg.tornado_fx) {
            if (!sandbox_rt_.tornado_fx.empty()) {
                stop_all_emitters(inv_, sandbox_rt_.tornado_fx);
            }
        } else {
            const int arms = compute_tornado_arm_count(cfg.tornado_radius);
            if (arms != sandbox_rt_.tornado_fx_arms && !sandbox_rt_.tornado_fx.empty()) {
                stop_all_emitters(inv_, sandbox_rt_.tornado_fx);
            }
            if (sandbox_rt_.tornado_fx.empty()) {
                sandbox_rt_.tornado_fx_arms = arms;
                for (int i = 0; i < arms * kTornadoFxLevels; ++i) {
                    const float share = compute_tornado_level_share(i % kTornadoFxLevels);
                    sandbox_rt_.tornado_fx.push_back(make_emitter(sandbox_rt_, kFxSmokePlane, 2.0f + 1.5f * share));
                }
                sandbox_rt_.tornado_fx.push_back(
                    make_emitter(sandbox_rt_, kFxDownwash, std::max(1.0f, cfg.tornado_radius / 8.0f)));
            }
            const float t = static_cast<float>(now);
            const float band = cfg.tornado_height * 0.86f / static_cast<float>(kTornadoFxLevels - 1);
            for (int i = 0; i < arms * kTornadoFxLevels; ++i) {
                const int arm = i / kTornadoFxLevels;
                const int lv = i % kTornadoFxLevels;
                const float share = compute_tornado_level_share(lv);
                const float ring = cfg.tornado_radius * (0.25f + 0.60f * share);
                const float angle = t * cfg.tornado_spin / std::max(ring, 1.0f) +
                                    static_cast<float>(arm) * kTwoPi / static_cast<float>(arms) + share * 2.0f;
                const float sway = std::sin(t * 0.9f + share * 3.0f) * cfg.tornado_radius * 0.12f * share;
                const float bob = std::sin(t * 1.3f + static_cast<float>(arm) * 2.399963f +
                                           static_cast<float>(lv) * 1.1f) * band * 0.5f;
                const vise::Vec3 ep{
                    sandbox_rt_.tornado_pos.x + std::cos(angle) * ring + sway,
                    sandbox_rt_.tornado_pos.y + std::sin(angle) * ring,
                    sandbox_rt_.tornado_pos.z + std::max(share * cfg.tornado_height + bob, 1.0f),
                };
                place_emitter(inv_, sandbox_rt_.tornado_fx[static_cast<std::size_t>(i)], ep);
            }
            place_emitter(inv_, sandbox_rt_.tornado_fx.back(),
                          {sandbox_rt_.tornado_pos.x, sandbox_rt_.tornado_pos.y, sandbox_rt_.tornado_pos.z + 0.5f});
        }
    }

    // ---- 4. Black Hole ----
    if (!cfg.black_hole) {
        if (!sandbox_rt_.hole_caught.empty()) {
            release_caught_gravity(inv_, sandbox_rt_.hole_caught);
        }
        if (!sandbox_rt_.hole_fx.empty()) {
            stop_all_emitters(inv_, sandbox_rt_.hole_fx);
        }
        sandbox_rt_.hole_placed = false;
    } else {
        if (!sandbox_rt_.hole_placed) {
            vise::Vec3 hit{};
            if (!raycast_from_camera(ped, 300.0f, hit)) {
                const vise::Vec3 cam_pos = inv_.call<vise::Vec3>(natives::hash::GET_GAMEPLAY_CAM_COORD);
                const vise::Vec3 fwd = cam_forward_from_rot(
                    inv_.call<vise::Vec3>(natives::hash::GET_GAMEPLAY_CAM_ROT, static_cast<int32_t>(2)));
                hit = {cam_pos.x + fwd.x * 40.0f, cam_pos.y + fwd.y * 40.0f, cam_pos.z + fwd.z * 40.0f};
                hit.z = ground_z_at(inv_, hit, me_pos.z);
            }
            sandbox_rt_.hole_pos = {hit.x, hit.y, hit.z + cfg.hole_lift};
            sandbox_rt_.hole_placed = true;
        }

        if (now >= sandbox_rt_.hole_scan_next) {
            sandbox_rt_.hole_scan_next = now + 0.1;
            catch_new(sandbox_rt_.hole_caught,
                      collect_around_point(sandbox_rt_.hole_pos, cfg.hole_radius,
                                           cfg.hole_radius, cfg.hole_radius, cfg.hole_affect, true));
        }

        for (std::size_t i = 0u; i < sandbox_rt_.hole_caught.size();) {
            CaughtEntry& c = sandbox_rt_.hole_caught[i];
            if (!live_entity(inv_, c.entity)) {
                c = sandbox_rt_.hole_caught.back();
                sandbox_rt_.hole_caught.pop_back();
                continue;
            }
            const vise::Vec3 pos = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, c.entity, true);
            const BlackHoleSteerResult br = compute_black_hole_velocity(
                pos, sandbox_rt_.hole_pos, cfg.hole_radius, cfg.hole_pull, cfg.hole_swirl, cfg.hole_core);
            if (br.escaped) {
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, c.entity, true);
                c = sandbox_rt_.hole_caught.back();
                sandbox_rt_.hole_caught.pop_back();
                continue;
            }
            if (br.in_core) {
                const bool swallowable =
                    cfg.black_hole_swallow &&
                    !inv_.call<bool>(natives::hash::IS_ENTITY_A_MISSION_ENTITY, c.entity) &&
                    (!c.is_ped || !inv_.call<bool>(natives::hash::IS_PED_A_PLAYER, c.entity));
                if (swallowable) {
                    inv_.call<void>(natives::hash::DELETE_ENTITY_DEFERRED, c.entity);
                    ++sandbox_rt_.hole_swallowed;
                    c = sandbox_rt_.hole_caught.back();
                    sandbox_rt_.hole_caught.pop_back();
                    continue;
                }
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, c.entity, false);
                inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, c.entity, br.velocity);
                ++i;
                continue;
            }
            steer_caught(inv_, c, br.velocity, now);
            ++i;
        }

        if (!cfg.black_hole_fx) {
            if (!sandbox_rt_.hole_fx.empty()) {
                stop_all_emitters(inv_, sandbox_rt_.hole_fx);
            }
        } else {
            constexpr int kHCore = 8;
            constexpr int kHRing = 10;
            constexpr int kHSparks = 6;
            if (sandbox_rt_.hole_fx.empty()) {
                for (int i = 0; i < kHCore; ++i) {
                    sandbox_rt_.hole_fx.push_back(make_emitter(sandbox_rt_, kFxSmokePlane, 1.5f + cfg.hole_core * 0.4f));
                }
                for (int i = 0; i < kHRing; ++i) {
                    const bool spark = (i % 3 == 2);
                    sandbox_rt_.hole_fx.push_back(
                        make_emitter(sandbox_rt_, spark ? kFxSparksLrg : kFxSmokePlane, spark ? 1.5f : 2.0f));
                }
                sandbox_rt_.hole_fx.push_back(make_emitter(sandbox_rt_, kFxCrackle, 1.0f + cfg.hole_core * 0.3f));
                sandbox_rt_.hole_fx.push_back(make_emitter(sandbox_rt_, kFxBurstLoop, 1.0f + cfg.hole_core * 0.3f));
                for (int i = 0; i < kHSparks; ++i) {
                    sandbox_rt_.hole_fx.push_back(
                        make_emitter(sandbox_rt_, (i % 2 != 0) ? kFxBurstLoop : kFxSparksLrg, 2.5f));
                }
            }
            const float t = static_cast<float>(now);
            const vise::Vec3 hc = sandbox_rt_.hole_pos;
            for (int i = 0; i < kHCore; ++i) {
                const auto& r = sandbox_rt_.hole_fx[static_cast<std::size_t>(i)].seed;
                const float rad = cfg.hole_core * (0.4f + 0.3f * r[0]);
                const float a = t * (4.0f + 3.0f * r[1]) + r[2] * kTwoPi;
                const float tilt_a = r[3] * 3.1415927f;
                const float tilt_b = r[0] * kTwoPi;
                const float x = std::cos(a) * rad;
                const float y = std::sin(a) * rad * std::cos(tilt_a);
                const float z = std::sin(a) * rad * std::sin(tilt_a);
                place_emitter(inv_, sandbox_rt_.hole_fx[static_cast<std::size_t>(i)], {
                    hc.x + x * std::cos(tilt_b) - y * std::sin(tilt_b),
                    hc.y + x * std::sin(tilt_b) + y * std::cos(tilt_b),
                    hc.z + z,
                });
            }
            const float ring = cfg.hole_core * 2.5f + 2.0f;
            for (int i = 0; i < kHRing; ++i) {
                auto& em = sandbox_rt_.hole_fx[static_cast<std::size_t>(kHCore + i)];
                const float rr = ring * (0.75f + 0.5f * em.seed[0]);
                const float a = t * 2.2f * ring / rr + static_cast<float>(i) * kTwoPi / static_cast<float>(kHRing) + em.seed[1];
                place_emitter(inv_, em, {
                    hc.x + std::cos(a) * rr,
                    hc.y + std::sin(a) * rr,
                    hc.z + std::sin(a * 2.0f + t + em.seed[2] * kTwoPi) * 0.6f,
                });
            }
            place_emitter(inv_, sandbox_rt_.hole_fx[static_cast<std::size_t>(kHCore + kHRing)], hc);
            place_emitter(inv_, sandbox_rt_.hole_fx[static_cast<std::size_t>(kHCore + kHRing + 1)], hc);
            for (int i = 0; i < kHSparks; ++i) {
                auto& em = sandbox_rt_.hole_fx[static_cast<std::size_t>(kHCore + kHRing + 2 + i)];
                const float a = t * (0.6f + em.seed[0]) + static_cast<float>(i) * kTwoPi / static_cast<float>(kHSparks);
                const float b = (em.seed[1] - 0.5f) * 2.4f;
                const float rad = cfg.hole_core * 1.1f;
                place_emitter(inv_, em, {
                    hc.x + std::cos(a) * std::cos(b) * rad,
                    hc.y + std::sin(a) * std::cos(b) * rad,
                    hc.z + std::sin(b) * rad,
                });
            }
            const float flick = 0.75f + 0.25f * std::sin(t * 23.0f) * std::sin(t * 7.0f);
            inv_.call<void>(natives::hash::DRAW_LIGHT_WITH_RANGE,
                            hc, static_cast<int32_t>(150), static_cast<int32_t>(60), static_cast<int32_t>(255),
                            cfg.hole_core * 8.0f + 15.0f, 250.0f * flick);
        }
    }

    // ---- 5. Super Punch ---- (the last shot only matters to Super Punch)
    if (cfg.super_punch && inv_.call<bool>(natives::hash::IS_PED_SHOOTING, ped)) {
        sandbox_rt_.last_shot_at = now;
    }
    for (std::size_t i = 0u; i < sandbox_rt_.punched.size();) {
        PunchedEntry& p = sandbox_rt_.punched[i];
        bool done = !live_entity(inv_, p.entity) || (now - p.hit_at > 1.6);
        if (!done && p.thrown_at == 0.0) {
            if (!p.is_ped || inv_.call<bool>(natives::hash::IS_PED_RAGDOLL, p.entity) || (now - p.hit_at > 1.2)) {
                p.thrown_at = now;
            } else if (now - p.kicked_at > 0.25) {
                push_entity(inv_, p.entity, {p.dir.x * 4.0f, p.dir.y * 4.0f, 6.0f});
                p.kicked_at = now;
            }
        }
        if (!done && p.thrown_at > 0.0) {
            inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, p.entity,
                            vise::Vec3{p.dir.x * p.speed, p.dir.y * p.speed, p.speed * p.up_share});
            done = (now - p.thrown_at > 0.2);
        }
        if (done) {
            p = sandbox_rt_.punched.back();
            sandbox_rt_.punched.pop_back();
        } else {
            ++i;
        }
    }
    if (!cfg.super_punch) {
        sandbox_rt_.punch_hp.clear();
    } else {
        const bool in_melee = inv_.call<bool>(natives::hash::IS_PED_IN_MELEE_COMBAT, ped);
        const vise::NativeHandle melee_target = inv_.call<vise::NativeHandle>(natives::hash::GET_MELEE_TARGET_FOR_PED, ped);
        std::vector<std::pair<vise::NativeHandle, int32_t>> seen;
        const auto near_all = collect_around_point(me_pos, 8.0f, 8.0f, 8.0f,
                                                   static_cast<int>(AffectFilter::All), false);
        for (const NearbyEntity& n : near_all) {
            if (n.dist > 6.0f) {
                continue;
            }
            const int32_t hp = inv_.call<int32_t>(natives::hash::GET_ENTITY_HEALTH, n.entity);
            int32_t prev_hp = hp;
            for (const auto& kv : sandbox_rt_.punch_hp) {
                if (same_ent(kv.first, n.entity)) {
                    prev_hp = kv.second;
                    break;
                }
            }
            seen.push_back({n.entity, hp});
            if (hp >= prev_hp) {
                continue;
            }
            const bool damaged_by_me = inv_.call<bool>(natives::hash::HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY,
                                                       n.entity, ped, true, false);
            const bool close_unshot = (n.dist < 3.0f) && (now - sandbox_rt_.last_shot_at > 0.5);
            const bool is_target = melee_target.valid() && same_ent(melee_target, n.entity);
            if (!damaged_by_me || (!in_melee && !is_target && !close_unshot)) {
                continue;
            }
            inv_.call<void>(natives::hash::CLEAR_ENTITY_LAST_DAMAGE_ENTITY, n.entity);
            bool already = false;
            for (const PunchedEntry& pe : sandbox_rt_.punched) {
                if (same_ent(pe.entity, n.entity)) {
                    already = true;
                    break;
                }
            }
            if (!already) {
                float dx = n.pos.x - me_pos.x;
                float dy = n.pos.y - me_pos.y;
                const float l = std::hypot(dx, dy);
                if (l < 0.05f) { dx = 0.0f; dy = 1.0f; } else { dx /= l; dy /= l; }
                const bool is_ped = inv_.call<bool>(natives::hash::IS_ENTITY_A_PED, n.entity);
                if (is_ped) {
                    inv_.call<void>(natives::hash::SET_PED_CAN_RAGDOLL, n.entity, true);
                }
                sandbox_rt_.punched.push_back({
                    n.entity, {dx, dy, 0.0f}, now, 0.0, is_ped ? 0.0 : now, is_ped, cfg.punch_speed, cfg.punch_up,
                });
            }
            if (cfg.super_punch_wave) {
                for (const NearbyEntity& other : near_all) {
                    if (same_ent(other.entity, n.entity) || dist3(other.pos, n.pos) > 6.0f) {
                        continue;
                    }
                    push_entity(inv_, other.entity,
                                compute_push_away_impulse(other.pos, n.pos, 6.0f, cfg.punch_speed * 1.2f, 0.4f));
                }
            }
        }
        sandbox_rt_.punch_hp.swap(seen);
    }

    // ---- 6. Ground Slam ----
    if (sandbox_rt_.slam_armed_until > 0.0) {
        if (now > sandbox_rt_.slam_armed_until || player_veh.valid()) {
            sandbox_rt_.slam_armed_until = 0.0;
        } else {
            vise::Vec3 floor_hit{};
            const bool found_floor = probe_los(inv_, me_pos, {me_pos.x, me_pos.y, me_pos.z - 300.0f},
                                               1 | 2 | 16, ped, floor_hit);
            const bool airborne = !found_floor || (me_pos.z - floor_hit.z > 1.5f) ||
                                  inv_.call<bool>(natives::hash::IS_ENTITY_IN_AIR, ped) ||
                                  inv_.call<bool>(natives::hash::IS_PED_FALLING, ped);
            if (airborne) {
                sandbox_rt_.slam_armed_until = 0.0;
                sandbox_rt_.slam_from = now;
                sandbox_rt_.slam_safe_until = 0.0;
                if (!god_mode && !sandbox_rt_.slam_safe_invincible) {
                    inv_.call<void>(natives::hash::SET_ENTITY_INVINCIBLE, ped, true);
                    sandbox_rt_.slam_safe_invincible = true;
                }
            }
        }
    }
    if (sandbox_rt_.slam_from >= 0.0) {
        const double t = now - sandbox_rt_.slam_from;
        float fz = 0.0f;
        const bool floor_near = probe_floor_under(inv_, me_pos, ped, fz);
        const bool landing = floor_near && (me_pos.z - fz < 1.3f);
        if (landing || (t > 0.3 && !inv_.call<bool>(natives::hash::IS_ENTITY_IN_AIR, ped)) || t > 6.0) {
            sandbox_rt_.slam_from = -1.0;
            sandbox_rt_.slam_safe_until = now + 0.6;
            for (const NearbyEntity& n : collect_around_point(me_pos, cfg.slam_radius, cfg.slam_radius,
                                                              cfg.slam_radius, static_cast<int>(AffectFilter::All), false)) {
                push_entity(inv_, n.entity,
                            compute_push_away_impulse(n.pos, me_pos, cfg.slam_radius, cfg.slam_strength, 0.5f));
            }
            inv_.call<void>(natives::hash::SHAKE_GAMEPLAY_CAM, kJoltShakeHash, 1.5f);
            if (cfg.slam_blast) {
                inv_.call<void>(natives::hash::ADD_EXPLOSION,
                                vise::Vec3{me_pos.x, me_pos.y, me_pos.z - 0.8f},
                                static_cast<int32_t>(0), 1.0f, true, false, 1.0f);
            }
        } else {
            const float fdt = static_cast<float>(std::clamp(dt, 0.0, 0.1));
            float z = me_pos.z - cfg.slam_speed * fdt;
            if (floor_near) {
                z = std::max(z, fz + 1.0f);
            }
            inv_.call<void>(natives::hash::SET_ENTITY_COORDS_NO_OFFSET,
                            ped, vise::Vec3{me_pos.x, me_pos.y, z}, false, false, false, -1.0f);
            inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, ped, vise::Vec3{0.0f, 0.0f, -cfg.slam_speed});
        }
    }
    if (sandbox_rt_.slam_safe_invincible && sandbox_rt_.slam_from < 0.0 && now > sandbox_rt_.slam_safe_until) {
        sandbox_rt_.slam_safe_invincible = false;
        if (!god_mode) {
            inv_.call<void>(natives::hash::SET_ENTITY_INVINCIBLE, ped, false);
        }
    }

    // ---- 7. Ejector Seat ----
    if (sandbox_rt_.eject_from >= 0.0) {
        const double t = now - sandbox_rt_.eject_from;
        if (t < 0.4) {
            const float vz = compute_eject_speed_ramp(t, cfg.eject_speed);
            inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, ped, vise::Vec3{0.0f, 0.0f, vz});
        } else if (t > 1.0) {
            if (live_entity(inv_, sandbox_rt_.eject_vehicle)) {
                inv_.call<void>(natives::hash::SET_ENTITY_NO_COLLISION_ENTITY, ped, sandbox_rt_.eject_vehicle, false);
                inv_.call<void>(natives::hash::SET_ENTITY_NO_COLLISION_ENTITY, sandbox_rt_.eject_vehicle, ped, false);
            }
            sandbox_rt_.eject_from = -1.0;
            sandbox_rt_.eject_vehicle = {};
        }
    }
    if (sandbox_rt_.eject_blow_at > 0.0 && now >= sandbox_rt_.eject_blow_at) {
        sandbox_rt_.eject_blow_at = 0.0;
        if (live_entity(inv_, sandbox_rt_.eject_blow_vehicle)) {
            inv_.call<void>(natives::hash::EXPLODE_VEHICLE, sandbox_rt_.eject_blow_vehicle, true, false, vise::NativeHandle{});
        }
        sandbox_rt_.eject_blow_vehicle = {};
    }
    if (sandbox_rt_.eject_safe_invincible && (now - sandbox_rt_.eject_safe_from > 1.0)) {
        if (!inv_.call<bool>(natives::hash::IS_ENTITY_IN_AIR, ped) || (now - sandbox_rt_.eject_safe_from > 20.0)) {
            sandbox_rt_.eject_safe_invincible = false;
            if (!god_mode) {
                inv_.call<void>(natives::hash::SET_ENTITY_INVINCIBLE, ped, false);
            }
        }
    }

    // ---- 8. Earthquake ----
    if (cfg.earthquake) {
        if (now >= sandbox_rt_.quake_cam_next) {
            sandbox_rt_.quake_cam_next = now + 0.35 + static_cast<double>(sandbox_rt_.next_unit()) * 0.30;
            inv_.call<void>(natives::hash::SHAKE_GAMEPLAY_CAM, kJoltShakeHash, 0.15f * cfg.quake_strength);
        }
        if (now >= sandbox_rt_.quake_next) {
            sandbox_rt_.quake_next = now + 0.12 + static_cast<double>(sandbox_rt_.next_unit()) * 0.12;
            for (const NearbyEntity& n : collect_around_point(me_pos, cfg.quake_radius, cfg.quake_radius,
                                                              cfg.quake_radius, static_cast<int>(AffectFilter::All), false)) {
                const float k = cfg.quake_strength * (1.0f - 0.6f * n.dist / std::max(cfg.quake_radius, 1.0f));
                if (inv_.call<bool>(natives::hash::IS_ENTITY_A_PED, n.entity)) {
                    if (inv_.call<bool>(natives::hash::IS_PED_A_PLAYER, n.entity) ||
                        inv_.call<bool>(natives::hash::IS_PED_IN_ANY_VEHICLE, n.entity, false, false, false)) {
                        continue;
                    }
                    if (sandbox_rt_.next_unit() * 1000.0f < k * 6.0f) {
                        inv_.call<void>(natives::hash::SET_PED_CAN_RAGDOLL, n.entity, true);
                        push_entity(inv_, n.entity, {
                            sandbox_rt_.next_signed(k * 0.8f),
                            sandbox_rt_.next_signed(k * 0.8f),
                            k * 0.9f,
                        });
                    }
                } else if ((sandbox_rt_.next_u32() % 3u) == 0u) {
                    push_entity(inv_, n.entity, {
                        sandbox_rt_.next_signed(k * 0.35f),
                        sandbox_rt_.next_signed(k * 0.35f),
                        k * (0.2f + sandbox_rt_.next_unit() * 0.4f),
                    });
                }
            }
            if (cfg.earthquake_own_vehicle && live_entity(inv_, player_veh) && (sandbox_rt_.next_u32() % 3u) == 0u) {
                push_entity(inv_, player_veh, {
                    sandbox_rt_.next_signed(cfg.quake_strength * 0.3f),
                    sandbox_rt_.next_signed(cfg.quake_strength * 0.3f),
                    cfg.quake_strength * (0.2f + sandbox_rt_.next_unit() * 0.4f),
                });
            }
        }
    }

    // ---- 9. Low-Gravity Cars ----
    if (!cfg.low_grav_cars) {
        if (!sandbox_rt_.low_grav_vehicles.empty()) {
            for (const vise::NativeHandle& v : sandbox_rt_.low_grav_vehicles) {
                if (live_entity(inv_, v)) {
                    inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, v, true);
                }
            }
            sandbox_rt_.low_grav_vehicles.clear();
        }
    } else {
        if (now >= sandbox_rt_.low_grav_scan_next) {
            sandbox_rt_.low_grav_scan_next = now + 0.5;
            std::vector<vise::NativeHandle> want;
            if (cfg.low_grav_scope != static_cast<int>(LowGravScope::OthersOnly) && live_entity(inv_, player_veh)) {
                want.push_back(player_veh);
            }
            if (cfg.low_grav_scope != static_cast<int>(LowGravScope::YourVehicle)) {
                for (const NearbyEntity& n : collect_around_point(me_pos, cfg.low_grav_radius, cfg.low_grav_radius,
                                                                  cfg.low_grav_radius,
                                                                  static_cast<int>(AffectFilter::VehiclesOnly), false)) {
                    want.push_back(n.entity);
                }
            }
            auto contains = [](const std::vector<vise::NativeHandle>& vec, vise::NativeHandle h) {
                for (const auto& item : vec) {
                    if (same_ent(item, h)) return true;
                }
                return false;
            };
            for (const vise::NativeHandle& v : sandbox_rt_.low_grav_vehicles) {
                if (live_entity(inv_, v) && !contains(want, v)) {
                    inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, v, true);
                }
            }
            for (const vise::NativeHandle& v : want) {
                if (!contains(sandbox_rt_.low_grav_vehicles, v)) {
                    inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, v, false);
                }
            }
            sandbox_rt_.low_grav_vehicles.swap(want);
        }
        const float down = compute_low_grav_down_impulse(cfg.low_grav_share_pct, dt);
        if (down > 0.0f) {
            for (const vise::NativeHandle& v : sandbox_rt_.low_grav_vehicles) {
                if (live_entity(inv_, v)) {
                    push_entity(inv_, v, {0.0f, 0.0f, -down});
                }
            }
        }
    }

    // ---- 10. Chain Explosions ----
    for (std::size_t i = 0u; i < sandbox_rt_.chain_fuses.size();) {
        if (now < sandbox_rt_.chain_fuses[i].explode_at) {
            ++i;
            continue;
        }
        const vise::NativeHandle v = sandbox_rt_.chain_fuses[i].vehicle;
        if (live_entity(inv_, v) && !inv_.call<bool>(natives::hash::IS_ENTITY_DEAD, v) &&
            (!player_veh.valid() || !same_ent(v, player_veh))) {
            inv_.call<void>(natives::hash::EXPLODE_VEHICLE, v, true, false, vise::NativeHandle{});
        }
        sandbox_rt_.chain_fuses[i] = sandbox_rt_.chain_fuses.back();
        sandbox_rt_.chain_fuses.pop_back();
    }
    if (!cfg.chain_explosions) {
        sandbox_rt_.chain_alive.clear();
    } else if (now >= sandbox_rt_.chain_next) {
        sandbox_rt_.chain_next = now + 0.1;
        std::vector<vise::NativeHandle> alive;
        std::vector<vise::Vec3> blasts;
        for (const NearbyEntity& n : collect_around_point(me_pos, 150.0f, 150.0f, 150.0f,
                                                          static_cast<int>(AffectFilter::VehiclesOnly), false)) {
            if (!inv_.call<bool>(natives::hash::IS_ENTITY_DEAD, n.entity)) {
                alive.push_back(n.entity);
            } else {
                for (const vise::NativeHandle& prev : sandbox_rt_.chain_alive) {
                    if (same_ent(prev, n.entity)) {
                        blasts.push_back(n.pos);
                        break;
                    }
                }
            }
        }
        for (const vise::Vec3& b : blasts) {
            for (const vise::NativeHandle& v : alive) {
                const vise::Vec3 vp = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, v, true);
                if (!finite_vec(vp) || dist3(vp, b) > cfg.chain_radius) {
                    continue;
                }
                bool lit = false;
                for (const ChainFuse& f : sandbox_rt_.chain_fuses) {
                    if (same_ent(f.vehicle, v)) {
                        lit = true;
                        break;
                    }
                }
                if (!lit) {
                    const double jitter = 0.6 + 0.8 * static_cast<double>(sandbox_rt_.next_unit());
                    sandbox_rt_.chain_fuses.push_back({v, now + static_cast<double>(cfg.chain_delay) * jitter});
                }
            }
        }
        sandbox_rt_.chain_alive.swap(alive);
    }

    // ---- 11. Meteor Shower ----
    if (cfg.meteor_shower && now >= sandbox_rt_.meteor_next) {
        sandbox_rt_.meteor_next = now + 1.0 / static_cast<double>(std::max(cfg.meteor_rate, 0.1f));
        const vise::Vec3 off = compute_ring_spawn_offset(
            sandbox_rt_.next_unit() * kTwoPi, sandbox_rt_.next_unit(),
            cfg.meteor_safe_radius, cfg.meteor_radius);
        vise::Vec3 at{me_pos.x + off.x, me_pos.y + off.y, me_pos.z};
        at.z = ground_z_at(inv_, at, me_pos.z);
        inv_.call<void>(natives::hash::ADD_EXPLOSION,
                        at, static_cast<int32_t>(0), cfg.meteor_size, true, false, 0.4f);
    }

    // ---- 12. Fire Trail ----
    while (!sandbox_rt_.fires.empty() &&
           ((now - sandbox_rt_.fires.front().born_at > static_cast<double>(cfg.fire_lifetime)) ||
            static_cast<int>(sandbox_rt_.fires.size()) > cfg.fire_max)) {
        FireSpot& f = sandbox_rt_.fires.front();
        inv_.call<void>(natives::hash::STOP_FIRE_IN_RANGE, f.pos, 1.2f);
        ptfx_release(inv_, f.fx_handle);
        sandbox_rt_.fires.pop_front();
    }
    if (!cfg.fire_trail) {
        sandbox_rt_.fire_path.clear();
    } else if (now >= sandbox_rt_.fire_next) {
        sandbox_rt_.fire_next = now + 0.05;
        const vise::NativeHandle mover = player_veh.valid() ? player_veh : ped;
        const vise::Vec3 here = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, mover, true);
        if (finite_vec(here)) {
            sandbox_rt_.fire_path.push_back({here, now, 0});
            while (!sandbox_rt_.fire_path.empty() && (now - sandbox_rt_.fire_path.front().born_at > 1.0)) {
                sandbox_rt_.fire_path.pop_front();
            }
            const float clear_dist = player_veh.valid() ? 5.0f : 2.5f;
            const FireSpot* spot = nullptr;
            for (auto it = sandbox_rt_.fire_path.rbegin(); it != sandbox_rt_.fire_path.rend(); ++it) {
                if (dist3(it->pos, here) >= clear_dist) {
                    spot = &*it;
                    break;
                }
            }
            if (spot != nullptr &&
                (sandbox_rt_.fires.empty() || dist3(sandbox_rt_.fires.back().pos, spot->pos) >= cfg.fire_spacing)) {
                vise::Vec3 at = spot->pos;
                at.z = ground_z_at(inv_, at, at.z - 1.0f);
                (void)inv_.call<int32_t>(natives::hash::START_SCRIPT_FIRE,
                                         at, 25.0f, uint64_t{0}, 1.0f, static_cast<int32_t>(0));
                const int32_t fx = ptfx_start_at(inv_, kFxBonfire, at, cfg.fire_scale);
                sandbox_rt_.fires.push_back({at, now, fx});
            }
        }
    }

    // ---- 13. Ignition Touch ----
    for (std::size_t i = 0u; i < sandbox_rt_.lit_peds.size();) {
        LitPed& lp = sandbox_rt_.lit_peds[i];
        if (!live_entity(inv_, lp.ped) || (now - lp.lit_at > static_cast<double>(cfg.ignition_flame_sec))) {
            ptfx_release(inv_, lp.fx_handle);
            lp = sandbox_rt_.lit_peds.back();
            sandbox_rt_.lit_peds.pop_back();
        } else {
            ++i;
        }
    }
    if (cfg.ignition_touch && now >= sandbox_rt_.ignite_next) {
        sandbox_rt_.ignite_next = now + 0.1;
        if (cfg.ignition_fireproof && inv_.call<bool>(natives::hash::IS_ENTITY_ON_FIRE, ped)) {
            inv_.call<void>(natives::hash::STOP_ENTITY_FIRE, ped, true, true);
        }
        const bool driving = live_entity(inv_, player_veh);
        const vise::Vec3 origin = driving
            ? inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, player_veh, true)
            : me_pos;
        const bool fast = driving && (inv_.call<float>(natives::hash::GET_ENTITY_SPEED, player_veh) > 3.0f);
        const float scan_r = driving ? 8.0f : (cfg.ignition_range + 2.0f);
        for (const NearbyEntity& n : collect_around_point(origin, scan_r, scan_r, scan_r,
                                                          static_cast<int>(AffectFilter::PedsOnly), false)) {
            bool already = false;
            for (const LitPed& lp : sandbox_rt_.lit_peds) {
                if (same_ent(lp.ped, n.entity)) {
                    already = true;
                    break;
                }
            }
            if (already) {
                continue;
            }
            const bool touched = driving
                ? (inv_.call<bool>(natives::hash::IS_ENTITY_TOUCHING_ENTITY, player_veh, n.entity) || (fast && n.dist < 3.0f))
                : (n.dist <= cfg.ignition_range);
            if (!touched) {
                continue;
            }
            inv_.call<void>(natives::hash::START_ENTITY_FIRE, n.entity, 0.0f, static_cast<int32_t>(0), static_cast<int32_t>(0));
            const int32_t fx = ptfx_start_on_entity(inv_, kFxTorch, n.entity, {0.0f, 0.0f, 0.2f}, 2.0f);
            sandbox_rt_.lit_peds.push_back({n.entity, now, fx});
        }
    }

    // ---- 14. Freeze Gun & Gravity Gun ----
    if ((cfg.freeze_gun || cfg.gravity_gun) && now >= sandbox_rt_.gun_next &&
        inv_.call<bool>(natives::hash::IS_PED_SHOOTING, ped)) {
        sandbox_rt_.gun_next = now + 0.15;
        vise::Vec3 hit_pos{};
        vise::NativeHandle target{};
        if (raycast_from_camera_ex(ped, 300.0f, hit_pos, target, nullptr) &&
            live_entity(inv_, target) &&
            !same_ent(target, ped) &&
            (!player_veh.valid() || !same_ent(target, player_veh)) &&
            !is_tracked_bodyguard(target)) {
            const bool is_ped = inv_.call<bool>(natives::hash::IS_ENTITY_A_PED, target);
            const bool is_veh = inv_.call<bool>(natives::hash::IS_ENTITY_A_VEHICLE, target);
            const bool is_obj = inv_.call<bool>(natives::hash::IS_ENTITY_AN_OBJECT, target);
            if (is_ped || is_veh || is_obj) {
                if (cfg.freeze_gun) {
                    auto it = std::ranges::find_if(sandbox_rt_.frozen_entities, [&](const vise::NativeHandle& h) {
                        return same_ent(h, target);
                    });
                    if (it != sandbox_rt_.frozen_entities.end()) {
                        inv_.call<void>(natives::hash::FREEZE_ENTITY_POSITION, target, false);
                        sandbox_rt_.frozen_entities.erase(it);
                    } else {
                        inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, target, vise::Vec3{0.0f, 0.0f, 0.0f});
                        inv_.call<void>(natives::hash::FREEZE_ENTITY_POSITION, target, true);
                        sandbox_rt_.frozen_entities.push_back(target);
                    }
                } else if (cfg.gravity_gun) {
                    bool extended = false;
                    for (GravityFloater& gf : sandbox_rt_.grav_gun_floaters) {
                        if (same_ent(gf.caught.entity, target)) {
                            gf.until = now + static_cast<double>(cfg.grav_gun_duration);
                            extended = true;
                            break;
                        }
                    }
                    if (!extended) {
                        if (is_ped) {
                            inv_.call<void>(natives::hash::SET_PED_CAN_RAGDOLL, target, true);
                        }
                        inv_.call<void>(natives::hash::FREEZE_ENTITY_POSITION, target, false);
                        inv_.call<void>(natives::hash::SET_ENTITY_DYNAMIC, target, true);
                        inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, target, false);
                        sandbox_rt_.grav_gun_floaters.push_back({
                            {target, is_ped, 0.0},
                            now + static_cast<double>(cfg.grav_gun_duration),
                        });
                    }
                }
            }
        }
    }
    for (std::size_t i = 0u; i < sandbox_rt_.grav_gun_floaters.size();) {
        GravityFloater& gf = sandbox_rt_.grav_gun_floaters[i];
        if (!live_entity(inv_, gf.caught.entity) || now > gf.until) {
            if (live_entity(inv_, gf.caught.entity)) {
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, gf.caught.entity, true);
            }
            gf = sandbox_rt_.grav_gun_floaters.back();
            sandbox_rt_.grav_gun_floaters.pop_back();
            continue;
        }
        const double age = static_cast<double>(cfg.grav_gun_duration) - (gf.until - now);
        const float vz = (age < 1.5) ? cfg.grav_gun_lift : (cfg.grav_gun_lift * 0.08f);
        steer_caught(inv_, gf.caught, {0.0f, 0.0f, vz}, now);
        ++i;
    }
    std::erase_if(sandbox_rt_.frozen_entities, [&](const vise::NativeHandle& h) {
        return !live_entity(inv_, h);
    });
}

void Trainer::shutdown_sandbox_toys() {
    bool god_mode = false;
    {
        std::lock_guard<std::mutex> lk(state_mutex_);
        god_mode = self_.god_mode;
        sandbox_cfg_.force_field = false;
        sandbox_cfg_.gravity_inverter = false;
        sandbox_cfg_.tornado = false;
        sandbox_cfg_.black_hole = false;
        sandbox_cfg_.super_punch = false;
        sandbox_cfg_.earthquake = false;
        sandbox_cfg_.low_grav_cars = false;
        sandbox_cfg_.chain_explosions = false;
        sandbox_cfg_.meteor_shower = false;
        sandbox_cfg_.fire_trail = false;
        sandbox_cfg_.ignition_touch = false;
        sandbox_cfg_.freeze_gun = false;
        sandbox_cfg_.gravity_gun = false;
    }

    if (inv_.ready()) {
        const auto ped = get_player_ped();
        if ((sandbox_rt_.slam_safe_invincible || sandbox_rt_.eject_safe_invincible) &&
            !god_mode && live_entity(inv_, ped)) {
            inv_.call<void>(natives::hash::SET_ENTITY_INVINCIBLE, ped, false);
        }
        if (sandbox_rt_.eject_from >= 0.0 && live_entity(inv_, ped) && live_entity(inv_, sandbox_rt_.eject_vehicle)) {
            inv_.call<void>(natives::hash::SET_ENTITY_NO_COLLISION_ENTITY, ped, sandbox_rt_.eject_vehicle, false);
            inv_.call<void>(natives::hash::SET_ENTITY_NO_COLLISION_ENTITY, sandbox_rt_.eject_vehicle, ped, false);
        }
        for (const FloaterEntry& f : sandbox_rt_.floaters) {
            if (live_entity(inv_, f.entity)) {
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, f.entity, true);
            }
        }
        release_caught_gravity(inv_, sandbox_rt_.tornado_caught);
        stop_all_emitters(inv_, sandbox_rt_.tornado_fx);
        release_caught_gravity(inv_, sandbox_rt_.hole_caught);
        stop_all_emitters(inv_, sandbox_rt_.hole_fx);
        for (const vise::NativeHandle& v : sandbox_rt_.low_grav_vehicles) {
            if (live_entity(inv_, v)) {
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, v, true);
            }
        }
        for (FireSpot& f : sandbox_rt_.fires) {
            inv_.call<void>(natives::hash::STOP_FIRE_IN_RANGE, f.pos, 1.2f);
            ptfx_release(inv_, f.fx_handle);
        }
        for (LitPed& lp : sandbox_rt_.lit_peds) {
            ptfx_release(inv_, lp.fx_handle);
        }
        for (const vise::NativeHandle& h : sandbox_rt_.frozen_entities) {
            if (live_entity(inv_, h)) {
                inv_.call<void>(natives::hash::FREEZE_ENTITY_POSITION, h, false);
            }
        }
        for (const GravityFloater& gf : sandbox_rt_.grav_gun_floaters) {
            if (live_entity(inv_, gf.caught.entity)) {
                inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, gf.caught.entity, true);
            }
        }
    }

    sandbox_rt_.floaters.clear();
    sandbox_rt_.tornado_caught.clear();
    sandbox_rt_.tornado_flung.clear();
    sandbox_rt_.tornado_fx.clear();
    sandbox_rt_.tornado_placed = false;
    sandbox_rt_.hole_caught.clear();
    sandbox_rt_.hole_fx.clear();
    sandbox_rt_.hole_placed = false;
    sandbox_rt_.punched.clear();
    sandbox_rt_.punch_hp.clear();
    sandbox_rt_.slam_from = -1.0;
    sandbox_rt_.slam_armed_until = 0.0;
    sandbox_rt_.slam_safe_invincible = false;
    sandbox_rt_.eject_from = -1.0;
    sandbox_rt_.eject_vehicle = {};
    sandbox_rt_.eject_safe_invincible = false;
    sandbox_rt_.eject_blow_at = 0.0;
    sandbox_rt_.eject_blow_vehicle = {};
    sandbox_rt_.low_grav_vehicles.clear();
    sandbox_rt_.chain_alive.clear();
    sandbox_rt_.chain_fuses.clear();
    sandbox_rt_.fires.clear();
    sandbox_rt_.fire_path.clear();
    sandbox_rt_.lit_peds.clear();
    sandbox_rt_.frozen_entities.clear();
    sandbox_rt_.grav_gun_floaters.clear();
}

MenuPage Trainer::build_sandbox_page(const std::string& menu_id) {
    SandboxConfig cfg{};
    {
        std::lock_guard<std::mutex> lk(state_mutex_);
        cfg = sanitize_sandbox_config(sandbox_cfg_);
    }

    auto affect_choices = []() {
        return std::vector<std::string>(kAffectLabels.begin(), kAffectLabels.end());
    };

    auto trigger_shockwave = [this]() {
        enqueue([this]() {
            const auto ped = get_player_ped();
            if (!live_entity(inv_, ped)) return;
            SandboxConfig c{};
            {
                std::lock_guard<std::mutex> lk(state_mutex_);
                c = sanitize_sandbox_config(sandbox_cfg_);
            }
            const vise::Vec3 center = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
            if (!finite_vec(center)) return;
            const auto player_veh = get_player_vehicle(ped);
            int pushed = 0;

            auto try_push = [&](vise::NativeHandle e) {
                if (!live_entity(inv_, e) || same_ent(e, ped) ||
                    (player_veh.valid() && same_ent(e, player_veh)) ||
                    is_tracked_bodyguard(e)) {
                    return;
                }
                const vise::Vec3 p = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, e, true);
                if (!finite_vec(p) || dist3(p, center) > c.wave_radius) return;
                push_entity(inv_, e, compute_push_away_impulse(p, center, c.wave_radius, c.wave_strength, 0.35f));
                ++pushed;
            };

            if (c.wave_affect != static_cast<int>(AffectFilter::VehiclesOnly)) {
                alignas(16) uint64_t buf[8]{};
                inv_.call<void>(natives::hash::GET_PED_NEARBY_PEDS, ped, buf, static_cast<int32_t>(-1));
                std::vector<vise::NativeHandle> native_peds;
                if (scarlett::scan_managed_entity_array(buf, native_peds, 64u)) {
                    for (const auto& h : native_peds) {
                        try_push(h);
                    }
                } else {
                    for (const auto& entry : scarlett::find_nearby_peds(inv_, ped, center, c.wave_radius, 64u)) {
                        try_push(entry.handle);
                    }
                }
            }
            if (c.wave_affect != static_cast<int>(AffectFilter::PedsOnly)) {
                alignas(16) uint64_t buf[8]{};
                inv_.call<void>(natives::hash::GET_PED_NEARBY_VEHICLES, ped, buf);
                std::vector<vise::NativeHandle> native_vehs;
                if (scarlett::scan_managed_entity_array(buf, native_vehs, 64u)) {
                    for (const auto& h : native_vehs) {
                        try_push(h);
                    }
                } else {
                    for (const auto& v : scarlett::find_nearby_vehicles(inv_, center, c.wave_radius, player_veh, 64u)) {
                        try_push(v);
                    }
                }
            }
            if (c.wave_blast) {
                inv_.call<void>(natives::hash::ADD_EXPLOSION,
                                vise::Vec3{center.x, center.y, center.z - 6.0f},
                                static_cast<int32_t>(2), 0.5f, true, true, 1.0f);
            }
            char buf[64]{};
            std::snprintf(buf, sizeof(buf), "Shockwave pushed %d entities", pushed);
            notify(buf);
        });
    };

    auto trigger_ground_slam = [this]() {
        enqueue([this]() {
            const auto ped = get_player_ped();
            if (!live_entity(inv_, ped)) return;
            if (get_player_vehicle(ped).valid()) {
                notify("Ground Slam: exit your vehicle first");
                return;
            }
            const vise::Vec3 at = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
            vise::Vec3 floor_hit{};
            const bool found = probe_los(inv_, at, {at.x, at.y, at.z - 300.0f}, 1 | 2 | 16, ped, floor_hit);
            const bool airborne = !found || (at.z - floor_hit.z > 1.5f) ||
                                  inv_.call<bool>(natives::hash::IS_ENTITY_IN_AIR, ped) ||
                                  inv_.call<bool>(natives::hash::IS_PED_FALLING, ped);
            bool god_mode = false;
            {
                std::lock_guard<std::mutex> lk(state_mutex_);
                god_mode = self_.god_mode;
            }
            if (airborne) {
                sandbox_rt_.slam_armed_until = 0.0;
                sandbox_rt_.slam_from = sandbox_rt_.clock_sec;
                sandbox_rt_.slam_safe_until = 0.0;
                if (!god_mode && !sandbox_rt_.slam_safe_invincible) {
                    inv_.call<void>(natives::hash::SET_ENTITY_INVINCIBLE, ped, true);
                    sandbox_rt_.slam_safe_invincible = true;
                }
            } else if (inv_.call<bool>(natives::hash::IS_PED_JUMPING, ped)) {
                sandbox_rt_.slam_armed_until = sandbox_rt_.clock_sec + 1.0;
            } else {
                notify("Ground Slam: jump first");
            }
        });
    };

    auto trigger_ejector_seat = [this]() {
        enqueue([this]() {
            const auto ped = get_player_ped();
            if (!live_entity(inv_, ped)) return;
            const auto veh = get_player_vehicle(ped);
            if (!live_entity(inv_, veh)) {
                notify("Ejector Seat: enter a vehicle first");
                return;
            }
            SandboxConfig c{};
            bool god_mode = false;
            {
                std::lock_guard<std::mutex> lk(state_mutex_);
                c = sanitize_sandbox_config(sandbox_cfg_);
                god_mode = self_.god_mode;
            }
            const vise::Vec3 seat = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
            inv_.call<void>(natives::hash::SET_ENTITY_NO_COLLISION_ENTITY, ped, veh, true);
            inv_.call<void>(natives::hash::SET_ENTITY_NO_COLLISION_ENTITY, veh, ped, true);
            inv_.call<void>(natives::hash::CLEAR_PED_TASKS_IMMEDIATELY, ped, false, false);
            inv_.call<void>(natives::hash::SET_ENTITY_COORDS_NO_OFFSET, ped, seat, false, false, false, -1.0f);
            inv_.call<void>(natives::hash::SET_ENTITY_VELOCITY, ped, vise::Vec3{0.0f, 0.0f, c.eject_speed * 0.4f});
            sandbox_rt_.eject_vehicle = veh;
            sandbox_rt_.eject_from = sandbox_rt_.clock_sec;
            if (c.eject_safe_landing && !god_mode) {
                inv_.call<void>(natives::hash::SET_ENTITY_INVINCIBLE, ped, true);
                sandbox_rt_.eject_safe_invincible = true;
                sandbox_rt_.eject_safe_from = sandbox_rt_.clock_sec;
            }
            if (c.eject_explode_vehicle) {
                sandbox_rt_.eject_blow_vehicle = veh;
                sandbox_rt_.eject_blow_at = sandbox_rt_.clock_sec + 0.4;
            }
            notify("Ejector Seat launched!");
        });
    };

    auto trigger_dash = [this]() {
        enqueue([this]() {
            const auto ped = get_player_ped();
            if (!live_entity(inv_, ped)) return;
            const auto veh = get_player_vehicle(ped);
            const auto mover = live_entity(inv_, veh) ? veh : ped;
            SandboxConfig c{};
            {
                std::lock_guard<std::mutex> lk(state_mutex_);
                c = sanitize_sandbox_config(sandbox_cfg_);
            }
            const vise::Vec3 origin = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, mover, true);
            vise::Vec3 dir{};
            if (same_ent(mover, ped)) {
                dir = cam_forward_from_rot(
                    inv_.call<vise::Vec3>(natives::hash::GET_GAMEPLAY_CAM_ROT, static_cast<int32_t>(2)));
            } else {
                const vise::Vec3 fwd = inv_.call<vise::Vec3>(
                    natives::hash::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS, mover, vise::Vec3{0.0f, 1.0f, 0.0f});
                dir = {fwd.x - origin.x, fwd.y - origin.y, 0.0f};
            }
            const float len = std::hypot(dir.x, dir.y);
            if (len < 0.01f) return;
            dir = {dir.x / len, dir.y / len, 0.0f};
            const float half = same_ent(mover, ped) ? 0.4f : 2.8f;
            const vise::Vec3 probe_from{origin.x + dir.x * half, origin.y + dir.y * half, origin.z + 0.3f};
            const vise::Vec3 probe_to{
                probe_from.x + dir.x * c.dash_distance,
                probe_from.y + dir.y * c.dash_distance,
                probe_from.z,
            };
            vise::Vec3 hit{};
            const bool hit_wall = probe_los(inv_, probe_from, probe_to, 1 | 2 | 16, mover, hit);
            const float hit_dist = hit_wall ? std::hypot(hit.x - probe_from.x, hit.y - probe_from.y) : c.dash_distance;
            const DashPlan plan = compute_dash_target(origin, dir, c.dash_distance, hit_wall, hit_dist);
            if (!plan.valid) {
                notify("Dash: obstacle directly ahead");
                return;
            }
            vise::Vec3 dest = plan.target;
            float z_here = 0.0f;
            float z_there = 0.0f;
            if (!inv_.call<bool>(natives::hash::IS_ENTITY_IN_AIR, mover) &&
                probe_floor_under(inv_, origin, mover, z_here) &&
                probe_floor_under(inv_, dest, mover, z_there)) {
                dest.z = z_there + (origin.z - z_here);
            }
            const float speed = inv_.call<float>(natives::hash::GET_ENTITY_SPEED, mover);
            inv_.call<void>(natives::hash::SET_ENTITY_COORDS_NO_OFFSET, mover, dest, false, false, false, -1.0f);
            if (!same_ent(mover, ped) && speed > 1.0f) {
                inv_.call<void>(natives::hash::SET_VEHICLE_FORWARD_SPEED, veh, speed, false);
            }
        });
    };

    // ---- Settings Subpages ----
    if (menu_id == "world_sandbox_wave") {
        MenuPage p{};
        p.id = menu_id;
        p.subtitle = "SANDBOX: SHOCKWAVE & FORCE FIELD";
        p.rows.push_back(make_section("SHOCKWAVE"));
        p.rows.push_back(make_action("Trigger Shockwave Now", "Blasts nearby peds and vehicles radially away from you.", trigger_shockwave, "FIRE"));
        p.rows.push_back(make_float_slider("Shockwave Radius", "Reach around player (3-60 m).", cfg.wave_radius, 3.0f, 60.0f, 1.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.wave_radius = v; }));
        p.rows.push_back(make_float_slider("Shockwave Strength", "Mass-scaled impulse strength (5-150).", cfg.wave_strength, 5.0f, 150.0f, 5.0f, "%.0f",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.wave_strength = v; }));
        p.rows.push_back(make_choice("Shockwave Affects", "Filter entities pushed by Shockwave.", affect_choices(), cfg.wave_affect,
            [this](int idx) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.wave_affect = idx; }));
        p.rows.push_back(make_toggle("Shockwave Blast FX", "Triggers a harmless underground explosion for sound and camera shake.", cfg.wave_blast,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.wave_blast = v; }));
        p.rows.push_back(make_section("FORCE FIELD"));
        p.rows.push_back(make_toggle("Force Field Active", "Continuously repels approaching peds and vehicles (10 Hz).", cfg.force_field,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.force_field = v; }));
        p.rows.push_back(make_float_slider("Force Field Radius", "Repulsion radius (2-30 m).", cfg.field_radius, 2.0f, 30.0f, 0.5f, "%.1f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.field_radius = v; }));
        p.rows.push_back(make_float_slider("Force Field Strength", "Impulse per pulse (2-80).", cfg.field_strength, 2.0f, 80.0f, 1.0f, "%.0f",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.field_strength = v; }));
        p.rows.push_back(make_choice("Force Field Affects", "Filter entities pushed by Force Field.", affect_choices(), cfg.field_affect,
            [this](int idx) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.field_affect = idx; }));
        return p;
    }

    if (menu_id == "world_sandbox_tornado") {
        MenuPage p{};
        p.id = menu_id;
        p.subtitle = "SANDBOX: TORNADO";
        p.rows.push_back(make_toggle("Tornado Active", "Spawns a swirling vortex that lifts and flings nearby entities.", cfg.tornado,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado = v; }));
        p.rows.push_back(make_action("Place Tornado Where Looking", "Moves (and enables) the tornado to your camera aim point.",
            [this]() {
                { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado = true; }
                enqueue([this]() {
                    const auto ped = get_player_ped();
                    if (!live_entity(inv_, ped)) return;
                    vise::Vec3 hit{};
                    if (raycast_from_camera(ped, 300.0f, hit)) {
                        sandbox_rt_.tornado_pos = {hit.x, hit.y, ground_z_at(inv_, hit, hit.z)};
                        sandbox_rt_.tornado_target = sandbox_rt_.tornado_pos;
                        sandbox_rt_.tornado_placed = true;
                        notify("Tornado placed at aim point");
                    } else {
                        sandbox_rt_.tornado_placed = false;
                        notify("Tornado spawned ahead");
                    }
                });
            }, "PLACE"));
        p.rows.push_back(make_toggle("Game Particle FX Funnel", "Draws smoke spiral arms and ground dirt downwash using 1.0.2.1 core PTFX.", cfg.tornado_fx,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_fx = v; }));
        p.rows.push_back(make_choice("Movement Mode", "How the funnel moves around the map.",
            std::vector<std::string>(kTornadoMoveLabels.begin(), kTornadoMoveLabels.end()), cfg.tornado_move,
            [this](int idx) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_move = idx; }));
        p.rows.push_back(make_choice("Affects", "Entities swept up by the funnel.", affect_choices(), cfg.tornado_affect,
            [this](int idx) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_affect = idx; }));
        p.rows.push_back(make_float_slider("Funnel Radius", "Base capture radius (5-50 m).", cfg.tornado_radius, 5.0f, 50.0f, 1.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_radius = v; }));
        p.rows.push_back(make_float_slider("Funnel Height", "Height before entities are flung out (10-120 m).", cfg.tornado_height, 10.0f, 120.0f, 5.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_height = v; }));
        p.rows.push_back(make_float_slider("Spin Speed", "Tangential swirl speed (5-80 m/s).", cfg.tornado_spin, 5.0f, 80.0f, 2.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_spin = v; }));
        p.rows.push_back(make_float_slider("Lift Speed", "Upward vertical speed (2-40 m/s).", cfg.tornado_lift, 2.0f, 40.0f, 1.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_lift = v; }));
        p.rows.push_back(make_float_slider("Travel Speed", "Funnel ground movement speed (0-30 m/s).", cfg.tornado_speed, 0.0f, 30.0f, 1.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado_speed = v; }));
        return p;
    }

    if (menu_id == "world_sandbox_blackhole") {
        MenuPage p{};
        p.id = menu_id;
        p.subtitle = "SANDBOX: BLACK HOLE";
        p.rows.push_back(make_toggle("Black Hole Active", "Opens a gravity singularity that pulls and swallows non-mission entities.", cfg.black_hole,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.black_hole = v; }));
        p.rows.push_back(make_action("Place Black Hole Where Looking", "Opens or repositions the black hole where your camera aims.",
            [this]() {
                { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.black_hole = true; }
                enqueue([this]() {
                    sandbox_rt_.hole_placed = false;
                    notify("Black Hole placed at aim point");
                });
            }, "PLACE"));
        p.rows.push_back(make_action("Collapse Black Hole (Blast)", "Closes the black hole in an explosion and flings remaining nearby entities outward.",
            [this]() {
                { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.black_hole = false; }
                enqueue([this]() {
                    if (!sandbox_rt_.hole_placed) {
                        notify("No active Black Hole to collapse");
                        return;
                    }
                    const vise::Vec3 c = sandbox_rt_.hole_pos;
                    SandboxConfig sc{};
                    {
                        std::lock_guard<std::mutex> lk(state_mutex_);
                        sc = sanitize_sandbox_config(sandbox_cfg_);
                    }
                    release_caught_gravity(inv_, sandbox_rt_.hole_caught);
                    stop_all_emitters(inv_, sandbox_rt_.hole_fx);
                    sandbox_rt_.hole_placed = false;
                    inv_.call<void>(natives::hash::ADD_EXPLOSION, c, static_cast<int32_t>(2), 3.0f, true, false, 1.5f);
                    const auto ped = get_player_ped();
                    const auto player_veh = get_player_vehicle(ped);
                    if (live_entity(inv_, ped)) {
                        auto blast_ent = [&](vise::NativeHandle e) {
                            if (!live_entity(inv_, e) || same_ent(e, ped) ||
                                (player_veh.valid() && same_ent(e, player_veh)) ||
                                is_tracked_bodyguard(e)) {
                                return;
                            }
                            const auto ep = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, e, true);
                            if (finite_vec(ep) && dist3(ep, c) <= sc.hole_radius) {
                                push_entity(inv_, e, compute_push_away_impulse(ep, c, sc.hole_radius, 80.0f, 0.5f));
                            }
                        };
                        alignas(16) uint64_t ped_buf[8]{};
                        inv_.call<void>(natives::hash::GET_PED_NEARBY_PEDS, ped, ped_buf, static_cast<int32_t>(-1));
                        std::vector<vise::NativeHandle> native_peds;
                        if (scarlett::scan_managed_entity_array(ped_buf, native_peds, 64u)) {
                            for (const auto& h : native_peds) blast_ent(h);
                        } else {
                            for (const auto& entry : scarlett::find_nearby_peds(inv_, ped, c, sc.hole_radius, 64u)) {
                                blast_ent(entry.handle);
                            }
                        }
                        alignas(16) uint64_t veh_buf[8]{};
                        inv_.call<void>(natives::hash::GET_PED_NEARBY_VEHICLES, ped, veh_buf);
                        std::vector<vise::NativeHandle> native_vehs;
                        if (scarlett::scan_managed_entity_array(veh_buf, native_vehs, 64u)) {
                            for (const auto& h : native_vehs) blast_ent(h);
                        } else {
                            for (const auto& v : scarlett::find_nearby_vehicles(inv_, c, sc.hole_radius, player_veh, 64u)) {
                                blast_ent(v);
                            }
                        }
                    }
                    char buf[64]{};
                    std::snprintf(buf, sizeof(buf), "Black Hole collapsed (%d swallowed)", sandbox_rt_.hole_swallowed);
                    sandbox_rt_.hole_swallowed = 0;
                    notify(buf);
                });
            }, "BLAST"));
        p.rows.push_back(make_toggle("Swallow Non-Mission Entities", "Deletes ambient peds and vehicles that enter the core (never deletes mission entities).", cfg.black_hole_swallow,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.black_hole_swallow = v; }));
        p.rows.push_back(make_toggle("Game Particle FX & Purple Light", "Draws orbiting smoke/sparks accretion disc and flickering purple core light.", cfg.black_hole_fx,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.black_hole_fx = v; }));
        p.rows.push_back(make_choice("Affects", "Entities pulled by the Black Hole.", affect_choices(), cfg.hole_affect,
            [this](int idx) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.hole_affect = idx; }));
        p.rows.push_back(make_float_slider("Pull Radius", "Capture reach (10-100 m).", cfg.hole_radius, 10.0f, 100.0f, 2.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.hole_radius = v; }));
        p.rows.push_back(make_float_slider("Pull Strength", "Inward velocity strength (5-80).", cfg.hole_pull, 5.0f, 80.0f, 2.0f, "%.0f",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.hole_pull = v; }));
        p.rows.push_back(make_float_slider("Swirl Factor", "Tangential orbital swirl (0.0-1.5).", cfg.hole_swirl, 0.0f, 1.5f, 0.05f, "%.2f",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.hole_swirl = v; }));
        p.rows.push_back(make_float_slider("Core Radius", "Event horizon radius (1.5-15 m).", cfg.hole_core, 1.5f, 15.0f, 0.5f, "%.1f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.hole_core = v; }));
        return p;
    }

    if (menu_id == "world_sandbox_gravity") {
        MenuPage p{};
        p.id = menu_id;
        p.subtitle = "SANDBOX: GRAVITY & LAUNCH";
        p.rows.push_back(make_section("GRAVITY INVERTER"));
        p.rows.push_back(make_toggle("Gravity Inverter Active", "Floats nearby peds and vehicles up to a ceiling; turning off restores gravity.", cfg.gravity_inverter,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.gravity_inverter = v; }));
        p.rows.push_back(make_action("Drop Everything Now", "Immediately restores gravity to all currently floating entities.",
            [this]() {
                enqueue([this]() {
                    for (const FloaterEntry& f : sandbox_rt_.floaters) {
                        if (live_entity(inv_, f.entity)) {
                            inv_.call<void>(natives::hash::SET_ENTITY_HAS_GRAVITY, f.entity, true);
                        }
                    }
                    sandbox_rt_.floaters.clear();
                    notify("Restored gravity to floating entities");
                });
            }));
        p.rows.push_back(make_float_slider("Inverter Radius", "Lift radius around player (5-80 m).", cfg.invert_radius, 5.0f, 80.0f, 5.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.invert_radius = v; }));
        p.rows.push_back(make_float_slider("Float Ceiling", "Height above initial Z (3-80 m).", cfg.invert_ceiling, 3.0f, 80.0f, 1.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.invert_ceiling = v; }));
        p.rows.push_back(make_float_slider("Lift Speed", "Upward velocity (2-30 m/s).", cfg.invert_lift, 2.0f, 30.0f, 1.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.invert_lift = v; }));
        p.rows.push_back(make_choice("Inverter Affects", "Filter floating entities.", affect_choices(), cfg.invert_affect,
            [this](int idx) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.invert_affect = idx; }));

        p.rows.push_back(make_section("LOW-GRAVITY CARS"));
        p.rows.push_back(make_toggle("Low-Gravity Cars Active", "Reduces vehicle gravity to a custom percentage (moon jumps over ramps).", cfg.low_grav_cars,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.low_grav_cars = v; }));
        p.rows.push_back(make_int_slider("Vehicle Gravity %", "Fraction of normal 9.8 m/s^2 gravity kept (0-100%).", cfg.low_grav_share_pct, 0, 100, 5,
            [this](int v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.low_grav_share_pct = v; }));
        p.rows.push_back(make_choice("Low-Gravity Scope", "Which vehicles receive low gravity.",
            std::vector<std::string>(kLowGravScopeLabels.begin(), kLowGravScopeLabels.end()), cfg.low_grav_scope,
            [this](int idx) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.low_grav_scope = idx; }));

        p.rows.push_back(make_section("EJECTOR SEAT & DASH"));
        p.rows.push_back(make_action("Trigger Ejector Seat", "Launches you straight out of your vehicle roof.", trigger_ejector_seat, "EJECT"));
        p.rows.push_back(make_float_slider("Eject Speed", "Upward launch speed (15-100 m/s).", cfg.eject_speed, 15.0f, 100.0f, 5.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.eject_speed = v; }));
        p.rows.push_back(make_toggle("Eject Safe Landing", "Grants temporary fall invincibility until you touch down.", cfg.eject_safe_landing,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.eject_safe_landing = v; }));
        p.rows.push_back(make_toggle("Explode Ejected Vehicle", "Detonates your vehicle 0.4 s after ejection.", cfg.eject_explode_vehicle,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.eject_explode_vehicle = v; }));
        p.rows.push_back(make_action("Trigger Dash Forward", "Short warp forward along aim/heading, safely stopped before walls.", trigger_dash, "DASH"));
        p.rows.push_back(make_float_slider("Dash Distance", "Forward dash distance (3-40 m).", cfg.dash_distance, 3.0f, 40.0f, 1.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.dash_distance = v; }));
        return p;
    }

    if (menu_id == "world_sandbox_combat") {
        MenuPage p{};
        p.id = menu_id;
        p.subtitle = "SANDBOX: MELEE, SLAM & GUNS";
        p.rows.push_back(make_section("SUPER PUNCH"));
        p.rows.push_back(make_toggle("Super Punch Active", "Melee punches throw targets far across the street (gunshots excluded).", cfg.super_punch,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.super_punch = v; }));
        p.rows.push_back(make_toggle("Punch Shockwave", "Each landed punch also blasts nearby peds and vehicles away.", cfg.super_punch_wave,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.super_punch_wave = v; }));
        p.rows.push_back(make_float_slider("Punch Throw Speed", "Launch speed of punched target (10-100 m/s).", cfg.punch_speed, 10.0f, 100.0f, 5.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.punch_speed = v; }));
        p.rows.push_back(make_float_slider("Punch Upward Lift", "Vertical lift ratio (0.0-1.5).", cfg.punch_up, 0.0f, 1.5f, 0.05f, "%.2f",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.punch_up = v; }));

        p.rows.push_back(make_section("GROUND SLAM"));
        p.rows.push_back(make_action("Trigger Ground Slam", "While airborne or jumping on foot, slams straight down with a radial shockwave.", trigger_ground_slam, "SLAM"));
        p.rows.push_back(make_float_slider("Slam Fall Speed", "Downward slam speed (15-100 m/s).", cfg.slam_speed, 15.0f, 100.0f, 5.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.slam_speed = v; }));
        p.rows.push_back(make_float_slider("Slam Radius", "Impact shockwave radius (3-40 m).", cfg.slam_radius, 3.0f, 40.0f, 1.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.slam_radius = v; }));
        p.rows.push_back(make_float_slider("Slam Strength", "Impact throw impulse (10-150).", cfg.slam_strength, 10.0f, 150.0f, 5.0f, "%.0f",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.slam_strength = v; }));
        p.rows.push_back(make_toggle("Slam Blast Effect", "Adds an explosion on landing impact.", cfg.slam_blast,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.slam_blast = v; }));

        p.rows.push_back(make_section("FREEZE & GRAVITY GUNS"));
        p.rows.push_back(make_toggle("Freeze Gun", "Shooting a ped, vehicle, or prop toggles freezing it in place (even mid-air).", cfg.freeze_gun,
            [this](bool v) {
                std::lock_guard<std::mutex> lk(state_mutex_);
                sandbox_cfg_.freeze_gun = v;
                if (v) sandbox_cfg_.gravity_gun = false;
            }));
        p.rows.push_back(make_toggle("Gravity Gun", "Shooting a ped, vehicle, or prop disables its gravity and floats it skyward.", cfg.gravity_gun,
            [this](bool v) {
                std::lock_guard<std::mutex> lk(state_mutex_);
                sandbox_cfg_.gravity_gun = v;
                if (v) sandbox_cfg_.freeze_gun = false;
            }));
        p.rows.push_back(make_float_slider("Gravity Gun Lift", "Upward float speed (1-20 m/s).", cfg.grav_gun_lift, 1.0f, 20.0f, 1.0f, "%.0f m/s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.grav_gun_lift = v; }));
        p.rows.push_back(make_float_slider("Gravity Gun Duration", "Seconds before gravity returns (1-20 s).", cfg.grav_gun_duration, 1.0f, 20.0f, 1.0f, "%.0f s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.grav_gun_duration = v; }));
        p.rows.push_back(make_action("Unfreeze All Entities", "Releases every entity frozen by the Freeze Gun.",
            [this]() {
                enqueue([this]() {
                    for (const vise::NativeHandle& h : sandbox_rt_.frozen_entities) {
                        if (live_entity(inv_, h)) {
                            inv_.call<void>(natives::hash::FREEZE_ENTITY_POSITION, h, false);
                        }
                    }
                    sandbox_rt_.frozen_entities.clear();
                    notify("Unfroze all entities");
                });
            }));
        return p;
    }

    if (menu_id == "world_sandbox_chaos") {
        MenuPage p{};
        p.id = menu_id;
        p.subtitle = "SANDBOX: DISASTERS & FIRE";
        p.rows.push_back(make_section("EARTHQUAKE"));
        p.rows.push_back(make_toggle("Earthquake Active", "Jolts the camera, hops nearby vehicles, and knocks pedestrians off their feet.", cfg.earthquake,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.earthquake = v; }));
        p.rows.push_back(make_float_slider("Quake Strength", "Shake & impulse intensity (1-15).", cfg.quake_strength, 1.0f, 15.0f, 0.5f, "%.1f",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.quake_strength = v; }));
        p.rows.push_back(make_float_slider("Quake Radius", "Affected radius (10-150 m).", cfg.quake_radius, 10.0f, 150.0f, 5.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.quake_radius = v; }));
        p.rows.push_back(make_toggle("Shake Own Vehicle", "Applies quake hops to your own vehicle too.", cfg.earthquake_own_vehicle,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.earthquake_own_vehicle = v; }));

        p.rows.push_back(make_section("METEOR SHOWER & CHAIN EXPLOSIONS"));
        p.rows.push_back(make_toggle("Meteor Shower Active", "Drops random explosions around you outside the safe inner radius.", cfg.meteor_shower,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.meteor_shower = v; }));
        p.rows.push_back(make_float_slider("Meteor Radius", "Outer ring radius (15-150 m).", cfg.meteor_radius, 15.0f, 150.0f, 5.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.meteor_radius = v; }));
        p.rows.push_back(make_float_slider("Meteor Safe Radius", "Inner safe zone around player (5-60 m).", cfg.meteor_safe_radius, 5.0f, 60.0f, 1.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.meteor_safe_radius = v; }));
        p.rows.push_back(make_float_slider("Meteor Rate", "Impacts per second (0.2-8.0 /s).", cfg.meteor_rate, 0.2f, 8.0f, 0.2f, "%.1f /s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.meteor_rate = v; }));
        p.rows.push_back(make_toggle("Chain Explosions", "Wrecked vehicles ignite nearby vehicles after a short fuse (never your own).", cfg.chain_explosions,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.chain_explosions = v; }));
        p.rows.push_back(make_float_slider("Chain Radius", "Distance for blast propagation (3-30 m).", cfg.chain_radius, 3.0f, 30.0f, 1.0f, "%.0f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.chain_radius = v; }));
        p.rows.push_back(make_float_slider("Chain Fuse Delay", "Average delay before neighbor explodes (0.1-3.0 s).", cfg.chain_delay, 0.1f, 3.0f, 0.1f, "%.1f s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.chain_delay = v; }));

        p.rows.push_back(make_section("FIRE TRAIL & IGNITION TOUCH"));
        p.rows.push_back(make_toggle("Fire Trail Active", "Leaves burning bonfire flames behind you as you sprint or drive.", cfg.fire_trail,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.fire_trail = v; }));
        p.rows.push_back(make_action("Extinguish Fire Trail", "Immediately puts out all active fire trail flames.",
            [this]() {
                enqueue([this]() {
                    for (FireSpot& f : sandbox_rt_.fires) {
                        inv_.call<void>(natives::hash::STOP_FIRE_IN_RANGE, f.pos, 1.2f);
                        ptfx_release(inv_, f.fx_handle);
                    }
                    sandbox_rt_.fires.clear();
                    sandbox_rt_.fire_path.clear();
                    notify("Extinguished Fire Trail");
                });
            }));
        p.rows.push_back(make_float_slider("Fire Spacing", "Distance between trail flames (1.0-10.0 m).", cfg.fire_spacing, 1.0f, 10.0f, 0.5f, "%.1f m",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.fire_spacing = v; }));
        p.rows.push_back(make_float_slider("Fire Lifetime", "Seconds each flame burns (2-30 s).", cfg.fire_lifetime, 2.0f, 30.0f, 1.0f, "%.0f s",
            [this](float v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.fire_lifetime = v; }));
        p.rows.push_back(make_toggle("Ignition Touch", "Peds you brush past or tap with your vehicle burst into flames.", cfg.ignition_touch,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.ignition_touch = v; }));
        p.rows.push_back(make_toggle("Ignition Keep Player Fireproof", "Automatically extinguishes fire on the player while Ignition Touch is on.", cfg.ignition_fireproof,
            [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.ignition_fireproof = v; }));
        return p;
    }

    // ---- Main Sandbox Toys Hub ("world_sandbox") ----
    MenuPage p{};
    p.id = "world_sandbox";
    p.subtitle = "SANDBOX TOYS";

    const int active_count = count_active_toggles(cfg);
    p.rows.push_back(make_action(
        "Disable All Sandbox Toys & Clean Up",
        "Turns off every active sandbox toggle, restores gravity, unfreezes entities, and stops all sandbox particle FX.",
        [this]() {
            enqueue([this]() {
                shutdown_sandbox_toys();
                notify("All Sandbox Toys disabled & cleaned up");
            });
        },
        active_count > 0 ? (std::to_string(active_count) + " ON") : "IDLE"));

    p.rows.push_back(make_section("QUICK TOGGLES & ACTIONS"));

    p.rows.push_back(make_action("Shockwave", "Throws every nearby ped and vehicle radially away from you.", trigger_shockwave, "FIRE"));
    p.rows.push_back(make_toggle("Force Field", "Continuously repels approaching peds and vehicles.", cfg.force_field,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.force_field = v; }));
    p.rows.push_back(make_toggle("Gravity Inverter", "Floats nearby peds and vehicles into the air; off restores gravity.", cfg.gravity_inverter,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.gravity_inverter = v; }));
    p.rows.push_back(make_toggle("Tornado", "Spawns a swirling funnel with particle FX that lifts and flings nearby entities.", cfg.tornado,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.tornado = v; }));
    p.rows.push_back(make_toggle("Black Hole", "Opens a gravity singularity where you look that pulls and swallows ambient entities.", cfg.black_hole,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.black_hole = v; }));
    p.rows.push_back(make_toggle("Super Punch", "Melee punches launch peds and vehicles across the street.", cfg.super_punch,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.super_punch = v; }));
    p.rows.push_back(make_action("Ground Slam", "While airborne or jumping on foot, slams down with a shockwave.", trigger_ground_slam, "SLAM"));
    p.rows.push_back(make_action("Ejector Seat", "Launches you straight up out of your current vehicle.", trigger_ejector_seat, "EJECT"));
    p.rows.push_back(make_action("Dash Forward", "Short forward warp along aim/heading, safely stopped before walls.", trigger_dash, "DASH"));
    p.rows.push_back(make_toggle("Low-Gravity Cars", "Reduces vehicle gravity for moon jumps and hangtime.", cfg.low_grav_cars,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.low_grav_cars = v; }));
    p.rows.push_back(make_toggle("Earthquake", "Camera jolts, hopping vehicles, and stumbling pedestrians.", cfg.earthquake,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.earthquake = v; }));
    p.rows.push_back(make_toggle("Meteor Shower", "Random explosions around you outside a safe inner ring.", cfg.meteor_shower,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.meteor_shower = v; }));
    p.rows.push_back(make_toggle("Chain Explosions", "Wrecked vehicles trigger nearby vehicles to detonate.", cfg.chain_explosions,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.chain_explosions = v; }));
    p.rows.push_back(make_toggle("Fire Trail", "Leaves burning bonfire flames behind you as you move.", cfg.fire_trail,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.fire_trail = v; }));
    p.rows.push_back(make_toggle("Ignition Touch", "Peds you touch or tap with your vehicle catch fire.", cfg.ignition_touch,
        [this](bool v) { std::lock_guard<std::mutex> lk(state_mutex_); sandbox_cfg_.ignition_touch = v; }));
    p.rows.push_back(make_toggle("Freeze Gun", "Shoot any ped, vehicle, or prop to freeze/unfreeze it in place.", cfg.freeze_gun,
        [this](bool v) {
            std::lock_guard<std::mutex> lk(state_mutex_);
            sandbox_cfg_.freeze_gun = v;
            if (v) sandbox_cfg_.gravity_gun = false;
        }));
    p.rows.push_back(make_toggle("Gravity Gun", "Shoot any ped, vehicle, or prop to float it skyward.", cfg.gravity_gun,
        [this](bool v) {
            std::lock_guard<std::mutex> lk(state_mutex_);
            sandbox_cfg_.gravity_gun = v;
            if (v) sandbox_cfg_.freeze_gun = false;
        }));

    p.rows.push_back(make_section("TOY SETTINGS & CONTROLS"));
    p.rows.push_back(make_submenu("Shockwave & Force Field Settings", "Radius, impulse strength, entity filter, and blast FX.", "world_sandbox_wave"));
    p.rows.push_back(make_submenu("Tornado Settings", "Place at aim, movement mode, funnel size, spin/lift, and PTFX toggle.", "world_sandbox_tornado"));
    p.rows.push_back(make_submenu("Black Hole Settings", "Place at aim, collapse blast, swallow toggle, pull/swirl, and PTFX.", "world_sandbox_blackhole"));
    p.rows.push_back(make_submenu("Gravity, Ejector & Dash Settings", "Gravity Inverter ceiling, Low-Gravity Cars %, Ejector Seat & Dash.", "world_sandbox_gravity"));
    p.rows.push_back(make_submenu("Super Punch, Slam & Guns Settings", "Punch speed/wave, Ground Slam force, Freeze/Gravity Gun controls.", "world_sandbox_combat"));
    p.rows.push_back(make_submenu("Disasters & Fire Settings", "Earthquake, Meteor Shower, Chain Explosions, Fire Trail & Ignition.", "world_sandbox_chaos"));

    return p;
}

} // namespace vise_menu
