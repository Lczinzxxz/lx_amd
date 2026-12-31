#pragma once

// Portable animal-control rules for the model changer.
// The trainer applies only published 1.0.2.1 natives. This header does no I/O.

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string_view>

namespace vise_menu::animal_controls {

enum class Species : std::uint8_t { Human, Bird, Aquatic, Quadruped };
enum class Size : std::uint8_t { Small, Medium, Large };
enum class FlightPhase : std::uint8_t { Grounded, Takeoff, Flying, Landing };
enum class AttackPhase : std::uint8_t { Idle, Pounce, Bite, Cooldown };
enum class DriftAction : std::uint8_t { None, ClearTasks, ClearImmediate };

inline constexpr double kFlyStepSec = 0.30;
inline constexpr double kTakeoffFailAfterSec = 1.20;
inline constexpr double kTakeoffFailBeforeSec = 1.60;
inline constexpr double kLandTimeoutSec = 8.0;
inline constexpr double kBiteSec = 0.70;
inline constexpr double kPounceSec = 0.85;
inline constexpr double kAttackCooldownSec = 0.45;
inline constexpr double kDriftIdleSec = 0.60;
inline constexpr float kCruiseSpeed = 2.0f;
inline constexpr float kBoostSpeed = 3.0f;
inline constexpr float kLandSpeed = 1.0f;
inline constexpr float kMinFlyHeight = 2.0f;
inline constexpr float kTakeoffClimb = 12.0f;
inline constexpr float kTakeoffAhead = 8.0f;
inline constexpr float kGlideAhead = 30.0f;
inline constexpr float kHoldAhead = 3.0f;
inline constexpr float kMaxAhead = 42.0f;
inline constexpr float kPitchLift = 10.0f;
inline constexpr float kYawStickRad = 0.65f;
inline constexpr float kPitchStickRad = 0.45f;
inline constexpr float kMaxPitchRad = 1.15f;
inline constexpr float kLandClearance = 0.8f;
inline constexpr float kBiteChaseLimit = 1.2f;
inline constexpr int kPounceFrames = 3;

struct Classification {
    Species species = Species::Human;
    Size size = Size::Medium;
    bool can_fly = false;
    bool dog = false;
};

struct Vec3 {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
};

struct Stick {
    float forward = 0.0f; // -1..1
    float yaw = 0.0f;     // -1..1, positive turns right
    float pitch = 0.0f;   // -1..1, positive climbs
    bool boost = false;
};

struct FlightPose {
    Vec3 origin{};
    float cam_yaw = 0.0f;
    float cam_pitch = 0.0f;
    float heading = 0.0f;
    bool in_air = false;
    bool ground_known = false;
    float ground_z = 0.0f;
};

struct FlightClock {
    FlightPhase phase = FlightPhase::Grounded;
    double phase_start = 0.0;
    double next_step = 0.0;
    bool climb_pending = false;
};

struct AttackClock {
    AttackPhase phase = AttackPhase::Idle;
    double until = 0.0;
    double started = 0.0;
    bool hit = false;
    int pounce_frames = 0;
    float pounce_speed = 0.0f;
};

struct DriftClock {
    int stage = 0;
    double stage_at = 0.0;
    double last_input = 0.0;
};

struct Session {
    FlightClock flight{};
    AttackClock attack{};
    DriftClock drift{};
};

struct FlightOrder {
    bool issue = false;
    bool clear_tasks = false;
    bool failed_takeoff = false;
    float speed = 0.0f;
    Vec3 target{};
};

struct AttackOrder {
    bool face = false;
    float heading = 0.0f;
    bool velocity = false;
    float vx = 0.0f;
    float vy = 0.0f;
    float vz = 0.0f;
    bool charge = false;
    bool apply_damage = false;
    int damage = 0;
    bool clear_tasks = false;
    bool snap = false;
    bool missed = false;
};

struct DriftOrder {
    DriftAction action = DriftAction::None;
};

struct Orders {
    bool ran = false; // false: human or disabled, session was not touched
    const char* hint = nullptr;
    FlightOrder flight{};
    AttackOrder attack{};
    DriftOrder drift{};
};

struct Sense {
    Stick stick{};
    bool takeoff_edge = false;
    bool land_edge = false;
    FlightPose pose{};
    bool attack_edge = false;
    bool target_valid = false;
    float target_distance = 0.0f;
    Vec3 target_pos{};
    float vertical_speed = 0.0f;
    bool player_moving = false;
    float moved_since_bite = 0.0f;
    bool drift_input = false;
    float horizontal_speed = 0.0f;
    bool in_air = false;
    bool ragdoll = false;
    bool jumping = false;
    bool swimming = false;
    bool in_water = true;
};

[[nodiscard]] inline bool engaged(bool enabled, Species species) noexcept {
    return enabled && species != Species::Human;
}

[[nodiscard]] inline float finite_or(float value, float fallback) noexcept {
    return std::isfinite(value) ? value : fallback;
}

[[nodiscard]] inline float clampf(float value, float lo, float hi) noexcept {
    return std::clamp(finite_or(value, 0.0f), lo, hi);
}

[[nodiscard]] inline bool ascii_ieq_at(std::string_view hay, std::size_t at, std::string_view needle) noexcept {
    if (needle.empty() || at > hay.size() || needle.size() > hay.size() - at) {
        return false;
    }
    for (std::size_t i = 0; i < needle.size(); ++i) {
        unsigned char a = static_cast<unsigned char>(hay[at + i]);
        unsigned char b = static_cast<unsigned char>(needle[i]);
        if (a >= 'A' && a <= 'Z') {
            a = static_cast<unsigned char>(a + 32u);
        }
        if (b >= 'A' && b <= 'Z') {
            b = static_cast<unsigned char>(b + 32u);
        }
        if (a != b) {
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline bool ascii_has(std::string_view hay, std::string_view needle) noexcept {
    if (needle.empty() || hay.size() < needle.size()) {
        return false;
    }
    const std::size_t last = hay.size() - needle.size();
    for (std::size_t i = 0; i <= last; ++i) {
        if (ascii_ieq_at(hay, i, needle)) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] inline bool ascii_starts(std::string_view hay, std::string_view prefix) noexcept {
    return ascii_ieq_at(hay, 0, prefix);
}

[[nodiscard]] inline Classification classify_model_name(std::string_view model_name) noexcept {
    Classification out{};
    const bool animal = ascii_starts(model_name, "crb_") || ascii_starts(model_name, "cra_") ||
                        ascii_starts(model_name, "crm_") || ascii_starts(model_name, "crr_") ||
                        ascii_starts(model_name, "crf_") || ascii_starts(model_name, "a_c_");
    if (!animal) {
        return out;
    }

    const bool flightless = ascii_has(model_name, "chicken") || ascii_has(model_name, "dodo") ||
                             ascii_has(model_name, "peafowl") || ascii_has(model_name, "turkey");
    const bool bird_name = ascii_starts(model_name, "crb_") || ascii_has(model_name, "parrot") ||
                            ascii_has(model_name, "goose") || ascii_has(model_name, "_bat_") ||
                            ascii_has(model_name, "fly_blow");
    const bool water = ascii_starts(model_name, "crf_") || ascii_has(model_name, "whale") ||
                       ascii_has(model_name, "dolphin") || ascii_has(model_name, "manatee");
    if (water) {
        out.species = Species::Aquatic;
    } else if (bird_name) {
        out.species = Species::Bird;
        out.can_fly = !flightless;
    } else {
        out.species = Species::Quadruped;
    }
    out.dog = ascii_has(model_name, "_dog_");

    static constexpr std::string_view kLarge[] = {
        "bear", "panther", "tiger", "alligator", "crocodile", "caiman", "shark", "boar",
        "cattle", "horse", "whale", "manatee", "dolphin", "bobcat",
    };
    static constexpr std::string_view kSmall[] = {
        "rat", "mouse", "squirrel", "frog", "toad", "crab", "crawfish", "lobster", "fly_",
        "tarantula", "chihuahua", "maltese", "yorkshire", "rabbit", "finch", "sparrow",
        "chickadee", "robin", "mockingbird",
    };
    for (const std::string_view token : kLarge) {
        if (ascii_has(model_name, token)) {
            out.size = Size::Large;
        }
    }
    for (const std::string_view token : kSmall) {
        if (ascii_has(model_name, token)) {
            out.size = Size::Small;
        }
    }
    return out;
}

[[nodiscard]] inline float reach_of(Size size) noexcept {
    switch (size) {
    case Size::Large: return 3.2f;
    case Size::Small: return 1.4f;
    case Size::Medium:
    default: return 2.4f;
    }
}

[[nodiscard]] inline float pounce_of(Size size) noexcept {
    switch (size) {
    case Size::Large: return reach_of(size) + 4.0f;
    case Size::Small: return reach_of(size) + 1.6f;
    case Size::Medium:
    default: return reach_of(size) + 3.5f;
    }
}

[[nodiscard]] inline int damage_of(Size size) noexcept {
    switch (size) {
    case Size::Large: return 90;
    case Size::Small: return 10;
    case Size::Medium:
    default: return 45;
    }
}

[[nodiscard]] inline float heading_between(Vec3 from, Vec3 to) noexcept {
    return std::atan2(-(finite_or(to.x, 0.0f) - finite_or(from.x, 0.0f)),
                       finite_or(to.y, 0.0f) - finite_or(from.y, 0.0f));
}

[[nodiscard]] inline const char* hint_for(const Classification& cls, FlightPhase phase, bool in_water) noexcept {
    if (cls.species == Species::Bird && cls.can_fly && phase != FlightPhase::Grounded) {
        return "Bird flight: W forward, A/D turn, Space/Ctrl pitch, Shift boost, X land";
    }
    if (cls.species == Species::Aquatic && !in_water) {
        return "This animal needs water";
    }
    return "Animal controls: R attack, Space jump";
}

[[nodiscard]] inline Stick clamp_stick(Stick stick) noexcept {
    stick.forward = clampf(stick.forward, -1.0f, 1.0f);
    stick.yaw = clampf(stick.yaw, -1.0f, 1.0f);
    stick.pitch = clampf(stick.pitch, -1.0f, 1.0f);
    return stick;
}

namespace detail {

[[nodiscard]] inline Vec3 offset_heading(Vec3 origin, float heading, float ahead, float lift) noexcept {
    const float yaw = finite_or(heading, 0.0f);
    const float dist = finite_or(ahead, 0.0f);
    return Vec3{
        finite_or(origin.x, 0.0f) - std::sin(yaw) * dist,
        finite_or(origin.y, 0.0f) + std::cos(yaw) * dist,
        finite_or(origin.z, 0.0f) + finite_or(lift, 0.0f),
    };
}

inline void keep_above_ground(Vec3& target, const FlightPose& pose) noexcept {
    if (!pose.ground_known || !std::isfinite(pose.ground_z)) {
        return;
    }
    const float floor_z = pose.ground_z + kMinFlyHeight;
    if (target.z < floor_z) {
        target.z = floor_z;
    }
}

[[nodiscard]] inline FlightOrder step_flight(FlightClock& clock, const Classification& cls, const Sense& sense,
                                              double now) noexcept {
    FlightOrder order{};
    if (!cls.can_fly || !std::isfinite(now)) {
        return order;
    }
    if (sense.land_edge && (clock.phase == FlightPhase::Takeoff || clock.phase == FlightPhase::Flying)) {
        clock.phase = FlightPhase::Landing;
        clock.phase_start = now;
        clock.next_step = now;
        clock.climb_pending = false;
    }
    if (sense.takeoff_edge && clock.phase == FlightPhase::Grounded) {
        clock.phase = FlightPhase::Takeoff;
        clock.phase_start = now;
        clock.next_step = now;
        clock.climb_pending = true;
    }
    if (clock.phase == FlightPhase::Grounded || now < clock.next_step) {
        return order;
    }

    const FlightPose& pose = sense.pose;
    if (clock.phase == FlightPhase::Takeoff && !pose.in_air) {
        const double elapsed = now - clock.phase_start;
        if (elapsed > kTakeoffFailAfterSec && elapsed < kTakeoffFailBeforeSec) {
            clock.phase = FlightPhase::Grounded;
            clock.climb_pending = false;
            clock.next_step = now + kFlyStepSec;
            order.clear_tasks = true;
            order.failed_takeoff = true;
            return order;
        }
    }

    clock.next_step = now + kFlyStepSec;
    if (clock.phase == FlightPhase::Landing) {
        const float floor_z = (pose.ground_known && std::isfinite(pose.ground_z))
                                  ? pose.ground_z
                                  : finite_or(pose.origin.z, 0.0f) - 18.0f;
        const float drop = finite_or(pose.origin.z, 0.0f) - floor_z;
        const bool landed = !pose.in_air || drop < kLandClearance || (now - clock.phase_start) > kLandTimeoutSec;
        if (landed) {
            clock.phase = FlightPhase::Grounded;
            clock.climb_pending = false;
            order.clear_tasks = true;
            return order;
        }
        const float sink = std::clamp(drop * 0.45f, 1.2f, 8.0f);
        order.target = offset_heading(pose.origin, pose.cam_yaw, 4.0f, -sink);
        if (pose.ground_known && std::isfinite(pose.ground_z)) {
            const float pad = pose.ground_z + 0.35f;
            if (order.target.z < pad) {
                order.target.z = pad;
            }
        }
        order.speed = kLandSpeed;
        order.issue = true;
        return order;
    }

    if (clock.climb_pending) {
        clock.climb_pending = false;
        order.target = offset_heading(pose.origin, pose.heading, kTakeoffAhead, kTakeoffClimb);
        keep_above_ground(order.target, pose);
        order.speed = kCruiseSpeed;
        order.issue = true;
        return order;
    }

    if (clock.phase == FlightPhase::Takeoff && pose.in_air) {
        clock.phase = FlightPhase::Flying;
    }

    const Stick stick = clamp_stick(sense.stick);
    const float yaw = finite_or(pose.cam_yaw, pose.heading) + stick.yaw * kYawStickRad;
    const float pitch = clampf(finite_or(pose.cam_pitch, 0.0f) + stick.pitch * kPitchStickRad,
                               -kMaxPitchRad, kMaxPitchRad);
    float ahead = stick.forward > 0.05f ? kGlideAhead * stick.forward : kHoldAhead;
    if (stick.forward > 0.05f && stick.boost) {
        ahead *= 1.25f;
    }
    ahead = std::clamp(ahead, kHoldAhead, kMaxAhead);
    const float horiz = std::cos(pitch) * ahead;
    order.target = Vec3{
        finite_or(pose.origin.x, 0.0f) - std::sin(yaw) * horiz,
        finite_or(pose.origin.y, 0.0f) + std::cos(yaw) * horiz,
        finite_or(pose.origin.z, 0.0f) + (stick.forward > 0.05f ? std::sin(pitch) * ahead : 0.0f) +
            stick.pitch * kPitchLift,
    };
    keep_above_ground(order.target, pose);
    order.speed = stick.boost ? kBoostSpeed : kCruiseSpeed;
    order.issue = true;
    return order;
}

[[nodiscard]] inline AttackOrder step_attack(AttackClock& clock, const Classification& cls, const Sense& sense,
                                              FlightPhase flight_phase, double now) noexcept {
    AttackOrder order{};
    if (!std::isfinite(now)) {
        return order;
    }
    const float reach = reach_of(cls.size);
    const auto face_velocity = [&](bool first_impulse) {
        const float heading = heading_between(sense.pose.origin, sense.target_pos);
        order.face = true;
        order.heading = heading;
        order.velocity = true;
        order.vx = -std::sin(heading) * clock.pounce_speed;
        order.vy = std::cos(heading) * clock.pounce_speed;
        const bool kick = first_impulse || finite_or(sense.vertical_speed, 0.0f) < 0.5f;
        order.vz = kick ? 3.0f : finite_or(sense.vertical_speed, 3.0f);
    };

    if (clock.phase == AttackPhase::Pounce) {
        if (!sense.target_valid) {
            clock.phase = AttackPhase::Idle;
            clock.pounce_frames = 0;
            order.clear_tasks = true;
            return order;
        }
        if (clock.pounce_frames > 0) {
            const bool first = clock.pounce_frames == kPounceFrames;
            --clock.pounce_frames;
            face_velocity(first);
            return order;
        }
        const bool in_reach = sense.target_distance <= reach;
        const bool close_enough = sense.target_distance <= reach + 0.8f;
        if (in_reach || (now >= clock.until && close_enough)) {
            clock.phase = AttackPhase::Bite;
            clock.started = now;
            clock.until = now + kBiteSec;
            clock.hit = false;
            clock.pounce_frames = 0;
            order.charge = true;
            order.face = true;
            order.heading = heading_between(sense.pose.origin, sense.target_pos);
            if (in_reach) {
                clock.hit = true;
                order.apply_damage = true;
                order.damage = damage_of(cls.size);
            }
            return order;
        }
        if (now >= clock.until) {
            clock.phase = AttackPhase::Cooldown;
            clock.until = now + kAttackCooldownSec;
            clock.pounce_frames = 0;
            order.missed = true;
            order.clear_tasks = true;
        }
        return order;
    }

    if (clock.phase == AttackPhase::Bite) {
        if (!clock.hit && sense.target_valid && sense.target_distance <= reach) {
            clock.hit = true;
            order.apply_damage = true;
            order.damage = damage_of(cls.size);
        }
        const bool chased = sense.moved_since_bite > kBiteChaseLimit;
        const bool moved_off = sense.player_moving && (now - clock.started) > 0.15;
        if (now >= clock.until || !sense.target_valid || moved_off || chased) {
            clock.phase = AttackPhase::Cooldown;
            clock.until = now + kAttackCooldownSec;
            order.clear_tasks = true;
        }
        return order;
    }

    if (clock.phase == AttackPhase::Cooldown) {
        if (now >= clock.until) {
            clock.phase = AttackPhase::Idle;
        }
        return order;
    }

    if (!sense.attack_edge || flight_phase != FlightPhase::Grounded) {
        return order;
    }
    if (!sense.target_valid) {
        order.snap = true;
        return order;
    }
    const float distance = std::max(0.0f, finite_or(sense.target_distance, 0.0f));
    if (distance <= reach) {
        clock.phase = AttackPhase::Bite;
        clock.started = now;
        clock.until = now + kBiteSec;
        clock.hit = true;
        clock.pounce_frames = 0;
        order.charge = true;
        order.face = true;
        order.heading = heading_between(sense.pose.origin, sense.target_pos);
        order.apply_damage = true;
        order.damage = damage_of(cls.size);
        return order;
    }
    const float travel = (distance - reach * 0.6f) / 0.6f;
    clock.phase = AttackPhase::Pounce;
    clock.started = now;
    clock.until = now + kPounceSec;
    clock.hit = false;
    clock.pounce_speed = std::clamp(travel, 3.0f, 13.0f);
    clock.pounce_frames = kPounceFrames;
    const bool first = true;
    --clock.pounce_frames;
    face_velocity(first);
    return order;
}

[[nodiscard]] inline DriftOrder step_drift(DriftClock& clock, const Classification& cls, const Sense& sense,
                                            bool busy, double now) noexcept {
    DriftOrder order{};
    if (!std::isfinite(now)) {
        return order;
    }
    const float speed = std::max(0.0f, finite_or(sense.horizontal_speed, 0.0f));
    if (sense.drift_input || busy) {
        clock.last_input = now;
    }
    if (sense.drift_input || speed < 0.6f) {
        clock.stage = 0;
        return order;
    }
    if (busy || sense.in_air || sense.ragdoll || sense.jumping) {
        return order;
    }
    if ((now - clock.last_input) <= kDriftIdleSec || speed <= 1.0f) {
        return order;
    }
    if (clock.stage == 0) {
        clock.stage = 1;
        clock.stage_at = now;
        order.action = DriftAction::ClearTasks;
        return order;
    }
    if (clock.stage == 1 && (now - clock.stage_at) > kDriftIdleSec &&
        !(cls.species == Species::Aquatic && sense.swimming)) {
        clock.stage = 2;
        clock.stage_at = now;
        order.action = DriftAction::ClearImmediate;
    }
    return order;
}

} // namespace detail

// Human or a disabled toggle returns immediately. `session` is left unchanged.
[[nodiscard]] inline Orders evaluate(Session& session, bool enabled, const Classification& cls, const Sense& sense,
                                     double now) noexcept {
    if (!engaged(enabled, cls.species)) {
        return {};
    }
    Orders out{};
    out.ran = true;
    out.flight = detail::step_flight(session.flight, cls, sense, now);
    const bool flying = session.flight.phase != FlightPhase::Grounded;
    out.attack = detail::step_attack(session.attack, cls, sense, session.flight.phase, now);
    const bool attack_busy = session.attack.phase == AttackPhase::Pounce || session.attack.phase == AttackPhase::Bite;
    out.drift = detail::step_drift(session.drift, cls, sense, flying || attack_busy, now);
    out.hint = hint_for(cls, session.flight.phase, sense.in_water);
    return out;
}

} // namespace vise_menu::animal_controls
