#include "hover_preview.hpp"

#include "factory_versions.hpp"
#include "trainer.hpp"
#include "vehicle_catalog.hpp"
#include "wardrobe_catalog_data.hpp"
#include "wardrobe_logic.hpp"

#include <algorithm>
#include <cmath>
#include <numbers>
#include <optional>
#include <vector>

namespace vise_menu {
namespace {

constexpr uint32_t kNoCollection = 0xFFFFu;
constexpr float kTurnRate = 25.0f * std::numbers::pi_v<float> / 180.0f;
constexpr double kModelTimeout = 4.0;
constexpr double kSubmitRetryTimeout = 3.0;

struct PreviewPose {
    vise::Vec3 position;
    float heading;
};

bool finite(vise::Vec3 vec) noexcept {
    return std::isfinite(vec.x) && std::isfinite(vec.y) && std::isfinite(vec.z);
}

bool exists(const natives::Invoker& inv, vise::NativeHandle entity) noexcept {
    return Trainer::entity_guid_callable(entity) &&
           inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, entity);
}

bool same_ped(vise::NativeHandle a, vise::NativeHandle b) noexcept {
    return a.lo == b.lo && a.hi == b.hi;
}

bool inactive(const natives::Invoker& inv, uint64_t native) noexcept {
    vise::NativeCall call{};
    return inv.call_raw(native, call) && !call.return_bool();
}

double debounce(HoverPreviewKind kind) noexcept {
    switch (kind) {
    case HoverPreviewKind::Vehicle: return 0.220;
    case HoverPreviewKind::Weapon: return 0.180;
    case HoverPreviewKind::Wardrobe: return 0.150;
    default: return 0.0;
    }
}

std::optional<PreviewPose> preview_pose(const natives::Invoker& inv, vise::NativeHandle ped,
                                        HoverPreviewTarget target) {
    const auto cam = inv.call<vise::Vec3>(natives::hash::GET_GAMEPLAY_CAM_COORD);
    const auto rot = inv.call<vise::Vec3>(natives::hash::GET_GAMEPLAY_CAM_ROT, int32_t{2});
    const auto player = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
    if (!finite(cam) || !finite(rot) || !finite(player)) {
        return std::nullopt;
    }
    const float x = -std::sin(rot.z);
    const float y = std::cos(rot.z);
    if (target.kind == HoverPreviewKind::Weapon) {
        const float reach = 1.8f * std::cos(rot.x);
        vise::Vec3 pos{cam.x + x * reach, cam.y + y * reach, cam.z + 1.8f * std::sin(rot.x)};
        if (std::hypot(pos.x - player.x, pos.y - player.y, pos.z - (player.z + 0.9f)) < 0.75f) {
            pos.x += y * 0.8f;
            pos.y -= x * 0.8f;
        }
        return PreviewPose{pos, rot.z};
    }

    natives::AlignedVec3 min_bounds{}, max_bounds{};
    inv.call<void>(natives::hash::GET_MODEL_DIMENSIONS, target.hash, &min_bounds, &max_bounds);
    const float radius = std::hypot(std::max(std::abs(min_bounds.x), std::abs(max_bounds.x)),
                                    std::max(std::abs(min_bounds.y), std::abs(max_bounds.y)));
    if (!std::isfinite(radius) || radius > 30.0f || !std::isfinite(min_bounds.z)) {
        return std::nullopt;
    }
    const float distance = std::max(6.5f, radius + 2.0f);
    const vise::Vec3 probe{player.x + x * distance, player.y + y * distance, player.z + 2.5f};
    float ground = 0.0f;
    natives::AlignedVec3 normal{};
    if (!inv.call<bool>(natives::hash::GET_GROUND_Z_AND_NORMAL, probe, &ground, &normal) ||
        !std::isfinite(ground) || ground < player.z - 5.0f || ground > probe.z) {
        return std::nullopt;
    }
    return PreviewPose{{probe.x, probe.y, ground + std::max(0.0f, -min_bounds.z) + 0.12f}, rot.z};
}

bool submit_preview_entity(const natives::Invoker& inv, HoverPreviewTarget target,
                           vise::Vec3 pos, float heading, scarlett::AsyncEntityTask& task,
                           bool& transient_retry) noexcept {
    transient_retry = false;
    if (target.kind == HoverPreviewKind::Vehicle) {
        const auto plan = plan_vehicle_preview_create(target);
        std::string reason;
        if (scarlett::submit_vehicle_create_task(
                inv, plan.create_key, pos, heading, task, &reason, plan.preset_hash_mode)) {
            return true;
        }
        transient_retry = scarlett::is_transient_task_token_reason(reason);
        return false;
    }
    if (scarlett::submit_weapon_object_task(inv, static_cast<uint32_t>(target.hash), pos, heading, task)) {
        return true;
    }
    transient_retry = scarlett::async_task_spawner_ready();
    return false;
}

} // namespace

VehiclePreviewCreatePlan plan_vehicle_preview_create(HoverPreviewTarget target) noexcept {
    if (target.kind != HoverPreviewKind::Vehicle) {
        return {};
    }
    const uint32_t preset = target.vehicle_preset();
    if (preset == 0u) {
        return {target.hash, false, false};
    }
    if (factory::is_other_kit_preset(preset)) {
        return {static_cast<uint64_t>(preset), true, false};
    }
    return {target.hash, false, true};
}

bool gameplay_ped_ready(const natives::Invoker& inv, vise::NativeHandle ped) noexcept {
    return exists(inv, ped) &&
           inactive(inv, vise::natives::ANIMSCENE::_IS_CUTSCENE_PLAYING) &&
           inactive(inv, natives::hash::IS_PLAYER_SWITCH_IN_PROGRESS);
}

uint32_t capture_ped_appearance(const natives::Invoker& inv, vise::NativeHandle ped) noexcept {
    vise::NativeCall request{};
    if (!inv.call_raw(natives::hash::REQUEST_OUTFIT_COLLECTION, request) || request.ctx.return_count == 0u) {
        return kNoCollection;
    }
    const uint32_t collection = request.return_u32();
    if (!natives::is_valid_outfit_collection(collection)) {
        return kNoCollection;
    }
    if (inv.call<bool>(natives::hash::COPY_APPEARANCE_OF_PED_TO_COLL, ped, collection) ||
        inv.call<bool>(natives::hash::COPY_PED_OUTFIT_TO_COLLECTION, ped, collection)) {
        return collection;
    }
    inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, collection);
    return kNoCollection;
}

bool apply_ped_appearance(const natives::Invoker& inv, vise::NativeHandle ped, uint32_t collection) noexcept {
    return inv.call<bool>(natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL,
                          collection, uint64_t{0}, ped, uint64_t{0}, uint64_t{0}, uint32_t{0}) ||
           inv.call<bool>(natives::hash::FORCE_APPLY_OUTFIT_FROM_COLL,
                          collection, uint64_t{0}, ped, uint32_t{0});
}

HoverPreview::HoverPreview() noexcept
    : HoverPreview({&submit_preview_entity, &scarlett::poll_async_entity_task}) {}

void HoverPreview::release_model(const natives::Invoker& inv) {
    if (requested_model_ != 0u) {
        inv.call<void>(natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED, requested_model_);
        requested_model_ = 0u;
    }
}

void HoverPreview::delete_entity(const natives::Invoker& inv, HoverPreviewKind kind,
                                 vise::NativeHandle entity) {
    if (!exists(inv, entity)) {
        return;
    }
    inv.call<void>(natives::hash::SET_ENTITY_AS_MISSION_ENTITY, entity, true, true);
    if (kind == HoverPreviewKind::Vehicle) {
        natives::delete_vehicle_safe(inv, entity);
    } else {
        natives::delete_entity_safe(inv, entity);
    }
}

void HoverPreview::clear_entity(const natives::Invoker& inv, bool keep_model) {
    delete_entity(inv, selection_.target.kind, entity_);
    entity_ = {};
    entity_applied_preset_ = 0u;
    entity_is_other_kit_ = false;
    pending_inplace_preset_ = 0u;
    inplace_debounce_ = 0.0;
    inplace_reapply_timer_ = 0.0;
    if (!keep_model) {
        release_model(inv);
    }
    preset_settle_ticks_ = 0;
    // Keep ownership of any submitted task until the result can be deleted.
    phase_ = Phase::Debounce;
    debounce_started_ = false;
    elapsed_ = 0.0;
}

void HoverPreview::strip_previewed_wardrobe(const natives::Invoker& inv,
                                            vise::NativeHandle ped,
                                            const std::vector<uint32_t>& categories,
                                            const std::vector<uint32_t>& items) {
    bool did_strip = false;
    // FORCE_APPLY_OUTFIT_* calls LookFillItem (0x02772770, flags=0), which preserves
    // non-overwritten MetaPed slots. Strip any previewed MetaPed categories (e.g. hoodies,
    // hats, jackets, masks) BEFORE restoring the captured pre-preview appearance so preview
    // layers never stay stuck on top of the original outfit.
    if (!categories.empty() && scarlett::game_image_base() != 0u) {
        if (scarlett::remove_ped_metaped_categories(inv, ped, categories.data(), categories.size())) {
            did_strip = true;
        }
    }
    for (const uint32_t item : items) {
        if (item != 0u) {
            inv.call<void>(natives::hash::REMOVE_OUTFIT_KIT_FROM_PED, ped, item);
            did_strip = true;
        }
    }
    if (did_strip) {
        ++strip_count_;
    }
}

bool HoverPreview::restore_appearance(const natives::Invoker& inv) {
    bool restored_now = false;
    std::vector<uint32_t> saved_restore_items;
    std::vector<uint32_t> saved_strip_categories;
    std::vector<uint32_t> saved_strip_items;
    if (appearance_changed_) {
        if (exists(inv, owner_)) {
            const bool live_restore =
                scarlett::game_image_base() != 0u && saved_outfit_items_captured_;
            if (live_restore) {
                // Collect every originally worn catalog item whose body slot conflicted with
                // any category touched by preview (e.g. original T-Shirt / Shirt / Tank Top
                // before hovering Hoodies).
                std::vector<uint16_t> restored_cat_indices;
                for (const uint32_t worn_hash : saved_outfit_items_) {
                    const auto* worn_ci = wardrobe_catalog::find_wardrobe_item(worn_hash);
                    if (worn_ci == nullptr) {
                        continue;
                    }
                    bool conflicted = false;
                    for (const uint16_t pcat : previewed_category_indices_) {
                        if (wardrobe_logic::wardrobe_categories_conflict(worn_ci->category_idx, pcat) ||
                            wardrobe_logic::wardrobe_categories_conflict(pcat, worn_ci->category_idx)) {
                            conflicted = true;
                            break;
                        }
                    }
                    if (conflicted) {
                        if (std::find(saved_restore_items.begin(), saved_restore_items.end(), worn_hash) ==
                            saved_restore_items.end()) {
                            saved_restore_items.push_back(worn_hash);
                        }
                        if (std::find(restored_cat_indices.begin(), restored_cat_indices.end(),
                                      worn_ci->category_idx) == restored_cat_indices.end()) {
                            restored_cat_indices.push_back(worn_ci->category_idx);
                        }
                    }
                }
                // Strip ONLY the previewed category's own MetaPed slot if the ped was NOT
                // originally wearing an item in that exact category (e.g. strip `hoodies`
                // without stripping `tshirts` or `tanktops`).
                for (const uint16_t pcat : previewed_category_indices_) {
                    if (std::find(restored_cat_indices.begin(), restored_cat_indices.end(), pcat) ==
                        restored_cat_indices.end()) {
                        wardrobe_logic::append_own_metaped_categories_for_wardrobe_category(
                            pcat, saved_strip_categories);
                    }
                }
                // Dress original items first so there is zero naked flash frame, then clear
                // any leftover preview-only MetaPed category and re-apply from cache.
                if (!saved_restore_items.empty()) {
                    (void)scarlett::dress_ped_live_items(
                        inv, owner_, saved_restore_items.data(), saved_restore_items.size());
                }
                if (!saved_strip_categories.empty()) {
                    if (scarlett::remove_ped_metaped_categories(
                            inv, owner_, saved_strip_categories.data(), saved_strip_categories.size())) {
                        ++strip_count_;
                    }
                    if (!saved_restore_items.empty()) {
                        (void)scarlett::dress_ped_live_items(
                            inv, owner_, saved_restore_items.data(), saved_restore_items.size());
                    }
                }
                // If the previewed item wasn't in our catalog (or had no MetaPed category map),
                // fall back to removing the kit hash and re-applying the captured collection.
                if (saved_restore_items.empty() && saved_strip_categories.empty()) {
                    saved_strip_items = previewed_items_;
                    strip_previewed_wardrobe(inv, owner_, {}, saved_strip_items);
                    (void)apply_ped_appearance(inv, owner_, appearance_);
                }
                restored_now = true;
                ++restore_count_;
            } else {
                // Offline / non-live path (or variant preview without live MetaPed dressing).
                strip_previewed_wardrobe(inv, owner_, {}, previewed_items_);
                if (!apply_ped_appearance(inv, owner_, appearance_)) {
                    return false;
                }
                saved_strip_items = previewed_items_;
                restored_now = true;
                ++restore_count_;
            }
        }
        previewed_category_indices_.clear();
        previewed_categories_.clear();
        previewed_items_.clear();
        appearance_changed_ = false;
    }
    if (release_appearance_after_restore_) {
        if (restored_now && natives::is_valid_outfit_collection(appearance_)) {
            if (!saved_restore_items.empty() || !saved_strip_categories.empty() ||
                !saved_strip_items.empty()) {
                pending_restore_reapply_.active = true;
                pending_restore_reapply_.owner = owner_;
                pending_restore_reapply_.collection = appearance_;
                pending_restore_reapply_.restore_items = std::move(saved_restore_items);
                pending_restore_reapply_.strip_categories = std::move(saved_strip_categories);
                pending_restore_reapply_.strip_items = std::move(saved_strip_items);
                pending_restore_reapply_.remaining_seconds = kWardrobeRestoreReapplyDelay;
            }
            defer_collection_release(inv, appearance_);
            appearance_ = kNoCollection;
            appearance_changed_ = false;
            release_appearance_after_restore_ = false;
            saved_outfit_items_.clear();
            saved_outfit_items_captured_ = false;
        } else {
            release_appearance(inv);
        }
    }
    return true;
}

void HoverPreview::poll_restore_reapply(const natives::Invoker& inv, double dt) {
    if (!pending_restore_reapply_.active) {
        return;
    }
    const double step = (std::isfinite(dt) && dt > 0.0) ? dt : 0.0;
    pending_restore_reapply_.remaining_seconds -= step;
    if (pending_restore_reapply_.remaining_seconds > 0.0) {
        return;
    }
    PendingRestoreReapply pending = std::move(pending_restore_reapply_);
    pending_restore_reapply_ = {};
    // Catch any async dress_ped_live_items stream completion that landed after exiting preview.
    if (appearance_changed_ || activated_ || selection_.target.kind == HoverPreviewKind::Wardrobe ||
        !exists(inv, pending.owner)) {
        return;
    }
    if (scarlett::game_image_base() != 0u &&
        (!pending.restore_items.empty() || !pending.strip_categories.empty())) {
        if (!pending.strip_categories.empty()) {
            if (scarlett::remove_ped_metaped_categories(
                    inv, pending.owner, pending.strip_categories.data(),
                    pending.strip_categories.size())) {
                ++strip_count_;
            }
        }
        if (!pending.restore_items.empty()) {
            (void)scarlett::dress_ped_live_items(
                inv, pending.owner, pending.restore_items.data(), pending.restore_items.size());
        }
    } else {
        strip_previewed_wardrobe(inv, pending.owner, {}, pending.strip_items);
        if (natives::is_valid_outfit_collection(pending.collection)) {
            (void)apply_ped_appearance(inv, pending.owner, pending.collection);
        }
    }
    ++reapply_count_;
}

void HoverPreview::defer_collection_release(const natives::Invoker& inv, uint32_t handle) {
    enqueue_deferred_outfit_collection(deferred_collections_, handle, [&](uint32_t ready) {
        inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, ready);
    });
}

void HoverPreview::poll_deferred_collections(const natives::Invoker& inv, double dt) {
    poll_deferred_outfit_collections(deferred_collections_, dt, [&](uint32_t ready) {
        inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, ready);
    });
}

void HoverPreview::flush_deferred_collections(const natives::Invoker& inv) {
    flush_deferred_outfit_collections(deferred_collections_, [&](uint32_t ready) {
        inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, ready);
    });
}

void HoverPreview::release_appearance(const natives::Invoker& inv) {
    if (natives::is_valid_outfit_collection(appearance_)) {
        inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, appearance_);
    }
    appearance_ = kNoCollection;
    appearance_changed_ = false;
    release_appearance_after_restore_ = false;
    saved_outfit_items_.clear();
    saved_outfit_items_captured_ = false;
    previewed_category_indices_.clear();
    previewed_categories_.clear();
    previewed_items_.clear();
}

void HoverPreview::select(const natives::Invoker& inv, HoverPreviewSelection selection) {
    if (selection == selection_) {
        return;
    }
    if (!activated_ &&
        phase_ != Phase::Finished &&
        (selection.target.kind == HoverPreviewKind::Vehicle ||
         selection.target.kind == HoverPreviewKind::Weapon) &&
        selection.target == selection_.target) {
        selection_ = selection;
        return;
    }
    const bool same_vehicle_model =
        !activated_ &&
        selection_.target.kind == HoverPreviewKind::Vehicle &&
        selection.target.kind == HoverPreviewKind::Vehicle &&
        selection.target.hash != 0u &&
        selection.target.hash == selection_.target.hash;
    if (same_vehicle_model) {
        const uint32_t next_preset = selection.target.vehicle_preset();
        const bool next_other_kit = next_preset != 0u && factory::is_other_kit_preset(next_preset);
        // Fast path 1: reuse the live own-kit preview vehicle in-place (zero delete/respawn).
        if (entity_.valid() && !entity_is_other_kit_ &&
            (phase_ == Phase::Visible || phase_ == Phase::SettlingPreset) &&
            next_preset != 0u && !next_other_kit) {
            selection_ = selection;
            if (phase_ == Phase::Visible) {
                pending_inplace_preset_ = next_preset;
                inplace_debounce_ = 0.0;
                inplace_reapply_timer_ = 0.0;
            }
            return;
        }
        // Fast path 2: coalesce own-kit/stock selection changes while a base vehicle task is already in flight.
        if (phase_ == Phase::Creating && task_.active && !task_preset_hash_mode_ && !next_other_kit) {
            selection_ = selection;
            task_target_ = selection.target;
            return;
        }
    }
    const bool keep_model =
        selection.target.kind == HoverPreviewKind::Vehicle &&
        selection.target.hash != 0u &&
        selection.target.hash == requested_model_;
    clear_entity(inv, keep_model);
    if (!same_vehicle_model) {
        turntable_model_ = 0u;
    }
    same_model_variant_switch_ = same_vehicle_model;
    const bool leaving_wardrobe =
        selection.target.kind != HoverPreviewKind::Wardrobe ||
        selection.page_revision != selection_.page_revision;
    release_appearance_after_restore_ = release_appearance_after_restore_ || leaving_wardrobe;
    // On live 1.0.2.1, keep the previous preview item worn while scrolling directly between
    // items on the same wardrobe page so Jason/Lucia never flash naked between hovers.
    if (release_appearance_after_restore_ || scarlett::game_image_base() == 0u) {
        (void)restore_appearance(inv);
    }
    selection_ = selection;
    activated_ = false;
}

void HoverPreview::activate(const natives::Invoker& inv, HoverPreviewKind kind,
                            vise::NativeHandle ped, HoverPreviewTarget commit) {
    if (selection_.target.kind != kind) {
        return;
    }
    activated_ = true;
    turntable_model_ = 0u;
    same_model_variant_switch_ = false;
    clear_entity(inv, false);
    if (appearance_changed_ && commit == selection_.target && same_ped(owner_, ped) &&
        gameplay_ped_ready(inv, ped) && !release_appearance_after_restore_) {
        pending_restore_reapply_ = {};
        release_appearance(inv);
    } else {
        release_appearance_after_restore_ = true;
        (void)restore_appearance(inv);
    }
}

void HoverPreview::preview_appearance(const natives::Invoker& inv, vise::NativeHandle ped) {
    const auto target = selection_.target;
    const auto item = static_cast<uint32_t>(target.hash);
    const uint32_t character = scarlett::resolve_ped_perschar_hash(inv, ped);
    const auto* catalog = wardrobe_catalog::find_wardrobe_item(item);
    if (character == 0u || wardrobe_logic::is_wardrobe_body_item(item) ||
        (catalog && !wardrobe_catalog::item_matches_gender(
            *catalog, character == scarlett::kPersCharJason, false))) {
        return;
    }
    if (!natives::is_valid_outfit_collection(appearance_)) {
        appearance_ = capture_ped_appearance(inv, ped);
    }
    if (!natives::is_valid_outfit_collection(appearance_)) {
        return;
    }
    if (!saved_outfit_items_captured_ && scarlett::game_image_base() != 0u) {
        saved_outfit_items_captured_ =
            scarlett::read_live_ped_outfit_items(inv, ped, saved_outfit_items_);
    }
    pending_restore_reapply_ = {};
    appearance_changed_ = true;
    if (item != 0u && std::find(previewed_items_.begin(), previewed_items_.end(), item) == previewed_items_.end()) {
        previewed_items_.push_back(item);
    }
    if (catalog != nullptr) {
        if (std::find(previewed_category_indices_.begin(), previewed_category_indices_.end(),
                      catalog->category_idx) == previewed_category_indices_.end()) {
            previewed_category_indices_.push_back(catalog->category_idx);
        }
        wardrobe_logic::append_own_metaped_categories_for_wardrobe_category(
            catalog->category_idx, previewed_categories_);
    }
    bool applied = false;
    if (target.variant == 0u && scarlett::game_image_base() != 0u) {
        applied = scarlett::dress_ped_live_items(inv, ped, &item, 1u);
        if (applied && catalog) {
            std::vector<uint32_t> conflicting;
            wardrobe_logic::append_conflicting_other_metaped_categories(catalog->category_idx, conflicting);
            if (!conflicting.empty() && scarlett::remove_ped_metaped_categories(
                    inv, ped, conflicting.data(), conflicting.size())) {
                applied = scarlett::dress_ped_live_items(inv, ped, &item, 1u);
            }
        }
    } else {
        const auto working = capture_ped_appearance(inv, ped);
        if (natives::is_valid_outfit_collection(working)) {
            const auto pair = natives::pack_outfit_item_pair(item, target.variant);
            applied = inv.call<bool>(natives::hash::INSERT_OUTFIT_COLLECTION_ITEM, working, pair) &&
                      apply_ped_appearance(inv, ped, working);
            if (applied) {
                defer_collection_release(inv, working);
            } else {
                inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, working);
            }
        }
    }
    phase_ = applied ? Phase::Visible : Phase::Finished;
    if (applied) {
        ++preview_count_;
    } else {
        release_appearance_after_restore_ = true;
        (void)restore_appearance(inv);
    }
}

void HoverPreview::poll_entity(const natives::Invoker& inv) {
    if (!task_.active) {
        return;
    }
    vise::NativeHandle entity{};
    bool refused = false;
    const auto result = tasks_.poll(task_, entity, refused);
    if (result == 0) {
        return;
    }
    if (phase_ != Phase::Creating) {
        delete_entity(inv, task_target_.kind, entity);
        return;
    }
    if (result < 0 || !exists(inv, entity)) {
        release_model(inv);
        phase_ = Phase::Finished;
        return;
    }
    if (task_target_.kind != HoverPreviewKind::Vehicle) {
        release_model(inv);
    }
    entity_ = entity;
    entity_applied_preset_ = 0u;
    entity_is_other_kit_ = false;
    pending_inplace_preset_ = 0u;
    inplace_debounce_ = 0.0;
    inplace_reapply_timer_ = 0.0;
    inv.call<void>(natives::hash::SET_ENTITY_AS_MISSION_ENTITY, entity_, true, true);
    inv.call<void>(natives::hash::FREEZE_ENTITY_POSITION, entity_, true);
    inv.call<void>(natives::hash::SET_ENTITY_COLLISION, entity_, false, false, false);
    inv.call<void>(natives::hash::SET_ENTITY_INVINCIBLE, entity_, true);
    if (task_target_.kind == HoverPreviewKind::Vehicle) {
        inv.call<void>(natives::hash::SET_VEHICLE_GRAVITY, entity_, false);
        inv.call<void>(natives::hash::SET_VEHICLE_DOORS_LOCKED, entity_, int32_t{2});
        const auto plan = plan_vehicle_preview_create(task_target_);
        if (plan.post_spawn_apply_preset) {
            inv.call<void>(natives::hash::SET_ENTITY_VISIBLE, entity_, false);
            preset_settle_ticks_ = kVehiclePresetSettleTicks;
            phase_ = Phase::SettlingPreset;
            return;
        }
        if (plan.preset_hash_mode) {
            entity_applied_preset_ = task_target_.vehicle_preset();
            entity_is_other_kit_ = true;
        }
        inv.call<void>(natives::hash::SET_ENTITY_ALPHA, entity_, int32_t{200}, false);
    }
    inv.call<void>(natives::hash::SET_ENTITY_VISIBLE, entity_, true);
    ++preview_count_;
    phase_ = Phase::Visible;
}

void HoverPreview::tick(const natives::Invoker& inv, vise::NativeHandle ped, double dt, bool blocked) {
    poll_restore_reapply(inv, dt);
    poll_deferred_collections(inv, dt);
    const auto target = selection_.target;
    const bool ready = !activated_ && !blocked && target.kind != HoverPreviewKind::None &&
                       gameplay_ped_ready(inv, ped);
    if (!ready || !same_ped(ped, owner_)) {
        turntable_model_ = 0u;
        same_model_variant_switch_ = false;
        clear_entity(inv, false);
        release_appearance_after_restore_ = true;
        if (!restore_appearance(inv)) {
            poll_entity(inv);
            return;
        }
        owner_ = ready ? ped : vise::NativeHandle{};
    }

    const bool had_active_task = task_.active;
    poll_entity(inv);
    const bool entered_settling_this_tick =
        had_active_task && !task_.active && phase_ == Phase::SettlingPreset;
    if (!ready || task_.active ||
        (phase_ != Phase::Visible && phase_ != Phase::SettlingPreset &&
         (release_appearance_after_restore_ || scarlett::game_image_base() == 0u) &&
         !restore_appearance(inv))) {
        return;
    }
    if (phase_ == Phase::Debounce && !debounce_started_) {
        debounce_started_ = true;
        return;
    }
    if (phase_ == Phase::SettlingPreset) {
        if (!entity_.valid() || !exists(inv, entity_)) {
            entity_ = {};
            release_model(inv);
            phase_ = Phase::Finished;
            return;
        }
        heading_ = std::remainder(heading_ + kTurnRate * static_cast<float>(dt),
                                  2.0f * std::numbers::pi_v<float>);
        if (entered_settling_this_tick || --preset_settle_ticks_ > 0) {
            return;
        }
        const uint32_t preset = target.vehicle_preset();
        vise::NativeCall preset_call{};
        preset_call.push_handle(entity_);
        preset_call.push_u32(preset);
        const bool fitted = apply_vehicle_kit(
            preset,
            [&](uint32_t part) {
                return inv.call<bool>(natives::hash::IS_MOD_INSTALLED_ON_VEHICLE, entity_, part);
            },
            [&]() {
                return inv.call_raw(natives::hash::APPLY_VEHICLE_PRESET_BY_HASH, preset_call);
            },
            [&](uint32_t part) {
                inv.call<void>(natives::hash::SET_VEHICLE_MOD_ADD, entity_, part, false);
            });
        if (!fitted) {
            delete_entity(inv, HoverPreviewKind::Vehicle, entity_);
            entity_ = {};
            release_model(inv);
            phase_ = Phase::Finished;
            return;
        }
        entity_applied_preset_ = preset;
        entity_is_other_kit_ = false;
        inplace_reapply_timer_ = kInPlacePresetReapplyDelay;
        inv.call<void>(natives::hash::SET_ENTITY_HEADING, entity_, heading_);
        inv.call<void>(natives::hash::SET_ENTITY_ALPHA, entity_, int32_t{200}, false);
        inv.call<void>(natives::hash::SET_ENTITY_VISIBLE, entity_, true);
        ++preview_count_;
        phase_ = Phase::Visible;
        return;
    }
    if (phase_ == Phase::Visible) {
        if (entity_.valid()) {
            if (exists(inv, entity_)) {
                heading_ = std::remainder(heading_ + kTurnRate * static_cast<float>(dt),
                                          2.0f * std::numbers::pi_v<float>);
                inv.call<void>(natives::hash::SET_ENTITY_HEADING, entity_, heading_);
                const double step = (std::isfinite(dt) && dt > 0.0) ? dt : 0.0;
                if (pending_inplace_preset_ != 0u) {
                    inplace_debounce_ += step;
                    if (inplace_debounce_ >= kInPlacePresetDebounce) {
                        const uint32_t next_preset = pending_inplace_preset_;
                        pending_inplace_preset_ = 0u;
                        inplace_debounce_ = 0.0;
                        uint32_t default_preset = 0u;
                        if (const auto* cat = find_catalog_vehicle_by_hash(target.hash)) {
                            if (const auto* fm = factory::find_model(cat->model)) {
                                default_preset = fm->default_preset;
                            }
                        }
                        if (entity_applied_preset_ != 0u && default_preset != 0u &&
                            default_preset != next_preset) {
                            vise::NativeCall reset_call{};
                            reset_call.push_handle(entity_);
                            reset_call.push_u32(default_preset);
                            (void)inv.call_raw(natives::hash::APPLY_VEHICLE_PRESET_BY_HASH, reset_call);
                        }
                        vise::NativeCall preset_call{};
                        preset_call.push_handle(entity_);
                        preset_call.push_u32(next_preset);
                        const bool fitted = apply_vehicle_kit(
                            next_preset,
                            [&](uint32_t part) {
                                return inv.call<bool>(natives::hash::IS_MOD_INSTALLED_ON_VEHICLE, entity_, part);
                            },
                            [&]() {
                                return inv.call_raw(natives::hash::APPLY_VEHICLE_PRESET_BY_HASH, preset_call);
                            },
                            [&](uint32_t part) {
                                inv.call<void>(natives::hash::SET_VEHICLE_MOD_ADD, entity_, part, false);
                            });
                        if (fitted) {
                            entity_applied_preset_ = next_preset;
                            inplace_reapply_timer_ = kInPlacePresetReapplyDelay;
                            ++preview_count_;
                        } else {
                            delete_entity(inv, HoverPreviewKind::Vehicle, entity_);
                            entity_ = {};
                            entity_applied_preset_ = 0u;
                            entity_is_other_kit_ = false;
                            inplace_reapply_timer_ = 0.0;
                            release_model(inv);
                            phase_ = Phase::Finished;
                        }
                    }
                } else if (inplace_reapply_timer_ > 0.0) {
                    inplace_reapply_timer_ -= step;
                    if (inplace_reapply_timer_ <= 0.0) {
                        inplace_reapply_timer_ = 0.0;
                        if (entity_applied_preset_ != 0u && !entity_is_other_kit_) {
                            vise::NativeCall reapply_call{};
                            reapply_call.push_handle(entity_);
                            reapply_call.push_u32(entity_applied_preset_);
                            (void)inv.call_raw(natives::hash::APPLY_VEHICLE_PRESET_BY_HASH, reapply_call);
                        }
                    }
                }
            } else {
                entity_ = {};
                entity_applied_preset_ = 0u;
                entity_is_other_kit_ = false;
                pending_inplace_preset_ = 0u;
                inplace_reapply_timer_ = 0.0;
                release_model(inv);
                phase_ = Phase::Finished;
            }
        }
        return;
    }

    const double active_debounce =
        (target.kind == HoverPreviewKind::Vehicle && same_model_variant_switch_)
            ? kSameVehicleVariantDebounce
            : debounce(target.kind);
    elapsed_ += dt;
    if (phase_ == Phase::Debounce && elapsed_ >= active_debounce) {
        phase_ = Phase::Finished;
        if (target.kind == HoverPreviewKind::Wardrobe) {
            preview_appearance(inv, ped);
        } else if (target.kind == HoverPreviewKind::Weapon) {
            if (inv.call<bool>(natives::hash::IS_WEAPON_VALID, static_cast<uint32_t>(target.hash))) {
                const auto pose = preview_pose(inv, ped, target);
                bool transient_retry = false;
                if (pose && tasks_.submit(inv, target, pose->position, pose->heading, task_, transient_retry)) {
                    task_target_ = target;
                    heading_ = pose->heading;
                    phase_ = Phase::Creating;
                } else if (pose && transient_retry) {
                    elapsed_ = 0.0;
                    phase_ = Phase::Submitting;
                }
            }
        } else if (inv.call<bool>(natives::hash::IS_MODEL_VALID, target.hash) &&
                   inv.call<bool>(natives::hash::IS_MODEL_A_VEHICLE, target.hash)) {
            if (requested_model_ != target.hash) {
                release_model(inv);
                requested_model_ = target.hash;
                inv.call<void>(natives::hash::REQUEST_MODEL, requested_model_);
            }
            elapsed_ = 0.0;
            phase_ = Phase::LoadingModel;
        } else {
            release_model(inv);
        }
    } else if (phase_ == Phase::LoadingModel) {
        if (elapsed_ >= kModelTimeout) {
            release_model(inv);
            phase_ = Phase::Finished;
        } else if (inv.call<bool>(natives::hash::HAS_MODEL_LOADED, requested_model_)) {
            const auto pose = preview_pose(inv, ped, target);
            const float spawn_heading =
                (pose && target.kind == HoverPreviewKind::Vehicle && turntable_model_ == target.hash)
                    ? heading_
                    : (pose ? pose->heading : 0.0f);
            bool transient_retry = false;
            if (pose && tasks_.submit(inv, target, pose->position, spawn_heading, task_, transient_retry)) {
                task_target_ = target;
                task_preset_hash_mode_ = plan_vehicle_preview_create(target).preset_hash_mode;
                heading_ = spawn_heading;
                if (target.kind == HoverPreviewKind::Vehicle) {
                    turntable_model_ = target.hash;
                }
                phase_ = Phase::Creating;
            } else if (pose && transient_retry) {
                elapsed_ = 0.0;
                phase_ = Phase::Submitting;
            } else {
                release_model(inv);
                phase_ = Phase::Finished;
            }
        }
    } else if (phase_ == Phase::Submitting) {
        if (elapsed_ >= kSubmitRetryTimeout) {
            release_model(inv);
            phase_ = Phase::Finished;
        } else {
            const auto pose = preview_pose(inv, ped, target);
            const float spawn_heading =
                (pose && target.kind == HoverPreviewKind::Vehicle && turntable_model_ == target.hash)
                    ? heading_
                    : (pose ? pose->heading : 0.0f);
            bool transient_retry = false;
            if (pose && tasks_.submit(inv, target, pose->position, spawn_heading, task_, transient_retry)) {
                task_target_ = target;
                task_preset_hash_mode_ = plan_vehicle_preview_create(target).preset_hash_mode;
                heading_ = spawn_heading;
                if (target.kind == HoverPreviewKind::Vehicle) {
                    turntable_model_ = target.hash;
                }
                phase_ = Phase::Creating;
            } else if (!pose || !transient_retry) {
                release_model(inv);
                phase_ = Phase::Finished;
            }
        }
    }
}

void HoverPreview::shutdown(const natives::Invoker& inv) {
    select(inv, {});
    // The host currently ends script-tick native access before live plugin
    // shutdown. Drain a completed task when the host still permits cleanup.
    poll_entity(inv);
    (void)restore_appearance(inv);
    pending_restore_reapply_ = {};
    release_appearance(inv);
    flush_deferred_collections(inv);
    (void)scarlett::retire_async_entity_task(task_);
}

HoverPreview::DebugState HoverPreview::debug_state() const noexcept {
    const char* phase_name = "debounce";
    switch (phase_) {
    case Phase::Debounce: phase_name = "debounce"; break;
    case Phase::LoadingModel: phase_name = "loading_model"; break;
    case Phase::Submitting: phase_name = "submitting"; break;
    case Phase::Creating: phase_name = "creating"; break;
    case Phase::SettlingPreset: phase_name = "settling_preset"; break;
    case Phase::Visible: phase_name = "visible"; break;
    case Phase::Finished: phase_name = "finished"; break;
    }
    return DebugState{
        selection_.target.kind,
        selection_.target.hash,
        selection_.target.variant,
        phase_name,
        activated_,
        appearance_,
        appearance_changed_,
        release_appearance_after_restore_,
        pending_restore_reapply_.active,
        previewed_categories_.size(),
        previewed_items_.size(),
        deferred_collections_.size(),
        preview_count_,
        restore_count_,
        strip_count_,
        reapply_count_,
    };
}

bool HoverPreview::has_pinned_task() const noexcept {
    return scarlett::async_entity_task_pinned(task_);
}

} // namespace vise_menu
