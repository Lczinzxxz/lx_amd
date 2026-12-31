#pragma once

#include "hover_preview_target.hpp"
#include "scarlett_runtime.hpp"

#include <cmath>
#include <cstdint>
#include <vector>

namespace vise_menu {

// VI cancels FORCE_APPLY_* when RELEASE_OUTFIT_COLLECTION runs on the same tick.
inline constexpr double kOutfitCollectionReleaseDelay = 2.0;
inline constexpr double kWardrobeRestoreReapplyDelay = 0.35;
inline constexpr std::size_t kMaxDeferredOutfitCollections = 8u;
inline constexpr int kVehiclePresetSettleTicks = 4;
inline constexpr double kSameVehicleVariantDebounce = 0.080;
inline constexpr double kInPlacePresetDebounce = 0.050;
inline constexpr double kInPlacePresetReapplyDelay = 0.30;

struct VehiclePreviewCreatePlan {
    uint64_t create_key = 0u;
    bool preset_hash_mode = false;
    bool post_spawn_apply_preset = false;
};

[[nodiscard]] VehiclePreviewCreatePlan plan_vehicle_preview_create(HoverPreviewTarget target) noexcept;

struct DeferredOutfitCollection {
    uint32_t handle = 0xFFFFu;
    double remaining_seconds = 0.0;
};

template <typename ReleaseFn>
void enqueue_deferred_outfit_collection(std::vector<DeferredOutfitCollection>& queue,
                                        uint32_t handle,
                                        ReleaseFn&& release_now) {
    if (!natives::is_valid_outfit_collection(handle)) {
        return;
    }
    if (queue.size() >= kMaxDeferredOutfitCollections) {
        const uint32_t oldest = queue.front().handle;
        queue.erase(queue.begin());
        if (natives::is_valid_outfit_collection(oldest)) {
            release_now(oldest);
        }
    }
    queue.push_back(DeferredOutfitCollection{handle, kOutfitCollectionReleaseDelay});
}

template <typename ReleaseFn>
void poll_deferred_outfit_collections(std::vector<DeferredOutfitCollection>& queue,
                                      double dt,
                                      ReleaseFn&& release_now) {
    const double step = (std::isfinite(dt) && dt > 0.0) ? dt : 0.0;
    for (auto it = queue.begin(); it != queue.end();) {
        it->remaining_seconds -= step;
        if (it->remaining_seconds <= 0.0) {
            if (natives::is_valid_outfit_collection(it->handle)) {
                release_now(it->handle);
            }
            it = queue.erase(it);
        } else {
            ++it;
        }
    }
}

template <typename ReleaseFn>
void flush_deferred_outfit_collections(std::vector<DeferredOutfitCollection>& queue,
                                       ReleaseFn&& release_now) {
    for (const DeferredOutfitCollection& entry : queue) {
        if (natives::is_valid_outfit_collection(entry.handle)) {
            release_now(entry.handle);
        }
    }
    queue.clear();
}

[[nodiscard]] bool gameplay_ped_ready(const natives::Invoker& inv, vise::NativeHandle ped) noexcept;
[[nodiscard]] uint32_t capture_ped_appearance(const natives::Invoker& inv, vise::NativeHandle ped) noexcept;
[[nodiscard]] bool apply_ped_appearance(const natives::Invoker& inv, vise::NativeHandle ped,
                                       uint32_t collection) noexcept;

class HoverPreview {
public:
    struct EntityTasks {
        bool (*submit)(const natives::Invoker&, HoverPreviewTarget, vise::Vec3, float,
                       scarlett::AsyncEntityTask&, bool& transient_retry) noexcept;
        int (*poll)(scarlett::AsyncEntityTask&, vise::NativeHandle&, bool&) noexcept;
    };

    struct DebugState {
        HoverPreviewKind kind = HoverPreviewKind::None;
        uint64_t target_hash = 0u;
        uint32_t target_variant = 0u;
        const char* phase = "debounce";
        bool activated = false;
        uint32_t appearance_collection = 0xFFFFu;
        bool appearance_changed = false;
        bool release_after_restore = false;
        bool restore_reapply_pending = false;
        std::size_t previewed_categories_count = 0u;
        std::size_t previewed_items_count = 0u;
        std::size_t deferred_collections_count = 0u;
        uint64_t preview_count = 0u;
        uint64_t restore_count = 0u;
        uint64_t strip_count = 0u;
        uint64_t reapply_count = 0u;
    };

    HoverPreview() noexcept;
    explicit HoverPreview(EntityTasks tasks) noexcept : tasks_(tasks) {}

    void select(const natives::Invoker& inv, HoverPreviewSelection selection);
    void tick(const natives::Invoker& inv, vise::NativeHandle ped, double dt, bool blocked);
    void activate(const natives::Invoker& inv, HoverPreviewKind kind, vise::NativeHandle ped = {},
                  HoverPreviewTarget commit = {});
    void shutdown(const natives::Invoker& inv);
    [[nodiscard]] DebugState debug_state() const noexcept;
    [[nodiscard]] bool has_pinned_task() const noexcept;

private:
    enum class Phase { Debounce, LoadingModel, Submitting, Creating, SettlingPreset, Visible, Finished };

    struct PendingRestoreReapply {
        bool active = false;
        vise::NativeHandle owner{};
        uint32_t collection = 0xFFFFu;
        std::vector<uint32_t> restore_items{};
        std::vector<uint32_t> strip_categories{};
        std::vector<uint32_t> strip_items{};
        double remaining_seconds = 0.0;
    };

    static constexpr uint32_t kNoCollection = 0xFFFFu;

    void release_model(const natives::Invoker& inv);
    void delete_entity(const natives::Invoker& inv, HoverPreviewKind kind, vise::NativeHandle entity);
    void clear_entity(const natives::Invoker& inv, bool keep_model = false);
    void strip_previewed_wardrobe(const natives::Invoker& inv, vise::NativeHandle ped,
                                  const std::vector<uint32_t>& categories,
                                  const std::vector<uint32_t>& items);
    bool restore_appearance(const natives::Invoker& inv);
    void release_appearance(const natives::Invoker& inv);
    void defer_collection_release(const natives::Invoker& inv, uint32_t handle);
    void poll_restore_reapply(const natives::Invoker& inv, double dt);
    void poll_deferred_collections(const natives::Invoker& inv, double dt);
    void flush_deferred_collections(const natives::Invoker& inv);
    void preview_appearance(const natives::Invoker& inv, vise::NativeHandle ped);
    void poll_entity(const natives::Invoker& inv);

    EntityTasks tasks_;
    HoverPreviewSelection selection_{};
    Phase phase_ = Phase::Debounce;
    bool debounce_started_ = false;
    bool activated_ = false;
    double elapsed_ = 0.0;
    uint64_t requested_model_ = 0u;
    uint64_t turntable_model_ = 0u;
    bool same_model_variant_switch_ = false;
    int preset_settle_ticks_ = 0;
    scarlett::AsyncEntityTask task_{};
    HoverPreviewTarget task_target_{};
    bool task_preset_hash_mode_ = false;
    vise::NativeHandle entity_{};
    uint32_t entity_applied_preset_ = 0u;
    bool entity_is_other_kit_ = false;
    uint32_t pending_inplace_preset_ = 0u;
    double inplace_debounce_ = 0.0;
    double inplace_reapply_timer_ = 0.0;
    vise::NativeHandle owner_{};
    float heading_ = 0.0f;
    uint32_t appearance_ = kNoCollection;
    bool appearance_changed_ = false;
    bool release_appearance_after_restore_ = false;
    std::vector<uint32_t> saved_outfit_items_{};
    bool saved_outfit_items_captured_ = false;
    std::vector<uint16_t> previewed_category_indices_{};
    std::vector<uint32_t> previewed_categories_{};
    std::vector<uint32_t> previewed_items_{};
    PendingRestoreReapply pending_restore_reapply_{};
    std::vector<DeferredOutfitCollection> deferred_collections_{};
    uint64_t preview_count_ = 0u;
    uint64_t restore_count_ = 0u;
    uint64_t strip_count_ = 0u;
    uint64_t reapply_count_ = 0u;
};

} // namespace vise_menu
