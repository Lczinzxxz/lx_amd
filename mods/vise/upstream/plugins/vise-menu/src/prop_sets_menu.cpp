#include "trainer.hpp"

#include "menu_rows.hpp"

namespace vise_menu {
namespace {

constexpr std::string_view kSetPrefix = "obj_sets/";

bool finite(vise::Vec3 v) {
    return std::isfinite(v.x) && std::isfinite(v.y) && std::isfinite(v.z);
}

bool same_handle(vise::NativeHandle a, vise::NativeHandle b) {
    return a.lo == b.lo && a.hi == b.hi;
}

} // namespace

void Trainer::save_current_prop_set(const std::string& name) {
    prune_invalid_spawned_objects();
    const auto ped = get_player_ped();
    if (!ped.valid() || spawned_objects_.empty() || pending_obj_spawn_.phase != ObjectSpawnPhase::Idle ||
        prop_set_playback_.active()) {
        notify("Wait for spawning to finish and place at least one prop");
        return;
    }
    PropSet set;
    set.name = name;
    set.anchor = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
    set.heading = inv_.call<float>(natives::hash::GET_ENTITY_HEADING, ped);
    for (const auto& entry : spawned_objects_) {
        PropPlacement prop;
        prop.model_hash = entry.model_hash64;
        const auto known = std::ranges::find(kVerifiedPropCatalog, prop.model_hash, &VerifiedPropEntry::hash64);
        if (known != kVerifiedPropCatalog.end()) {
            prop.model_name = known->internal_name;
        } else if (entry.label.size() <= 128 && natives::model_hash64(entry.label) == prop.model_hash) {
            prop.model_name = entry.label;
        } else {
            prop.model_name = format_hash64(prop.model_hash);
        }
        prop.position = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, entry.handle, true);
        prop.rotation = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_ROTATION, entry.handle, int32_t{2});
        prop.frozen = entry.frozen;
        prop.dynamic = entry.dynamic;
        prop.collision = entry.collision_enabled;
        set.props.push_back(std::move(prop));
    }
    bool saved;
    {
        std::lock_guard lock(state_mutex_);
        saved = prop_sets_.put(std::move(set));
    }
    notify(saved ? "Saved prop set: " + name : "Could not save prop set. Check the name, space, and save file.");
}

void Trainer::start_prop_set(const std::string& name, bool relative) {
    if (pending_obj_spawn_.phase != ObjectSpawnPhase::Idle || prop_set_playback_.active()) {
        notify("Object spawn already in progress");
        return;
    }

    PropSet set;
    {
        std::lock_guard lock(state_mutex_);
        const auto& entries = prop_sets_.entries();
        const auto it = std::ranges::find(entries, name, &PropSet::name);
        if (it != entries.end()) set = *it;
    }
    const auto ped = get_player_ped();
    if (set.props.empty() || !ped.valid()) {
        notify("Prop set or local player unavailable");
        return;
    }
    prune_invalid_spawned_objects();
    if (set.props.size() > kMaxSpawnedObjects - spawned_objects_.size()) {
        notify("Too many props are placed. Free up space before loading this set.");
        return;
    }
    if (relative) {
        const auto anchor = inv_.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
        const auto heading = inv_.call<float>(natives::hash::GET_ENTITY_HEADING, ped);
        if (!valid_prop_position(anchor) || !std::isfinite(heading)) {
            notify("Could not read the player's position and heading");
            return;
        }
        for (auto& prop : set.props) prop = relative_prop_placement(prop, set, anchor, heading);
    }
    for (const auto& prop : set.props) {
        if (!valid_prop_position(prop.position) || !finite(prop.rotation) ||
            !inv_.call<bool>(natives::hash::IS_MODEL_VALID, prop.model_hash) ||
            inv_.call<bool>(natives::hash::IS_MODEL_A_VEHICLE, prop.model_hash) ||
            inv_.call<bool>(natives::hash::IS_MODEL_A_PED, prop.model_hash)) {
            notify("Invalid prop in set: " + prop.model_name);
            return;
        }
    }
    prop_set_playback_ = {};
    prop_set_playback_.props = std::move(set.props);
    prop_set_playback_.owner = ped;
    notify("Loading prop set: " + set.name);
}

void Trainer::advance_prop_set_playback(vise::NativeHandle ped, double dt) {
    auto& set = prop_set_playback_;
    if (!set.active()) return;
    if (set.cancelled || !same_handle(ped, set.owner)) {
        set = {};
        return;
    }
    if (set.next == set.props.size()) {
        const auto summary = "Placed " + std::to_string(set.spawned) + " / " + std::to_string(set.props.size()) + " props";
        set = {};
        notify(summary);
        return;
    }
    set.delay -= dt;
    if (set.delay > 0.0) return;

    const auto& prop = set.props[set.next++];
    pending_obj_spawn_.phase = ObjectSpawnPhase::WaitingModel;
    pending_obj_spawn_.model_hash = prop.model_hash;
    pending_obj_spawn_.label = prop.model_name;
    pending_obj_spawn_.spawn_pos = prop.position;
    pending_obj_spawn_.place_on_ground = false;
    pending_obj_spawn_.spawn_frozen = prop.frozen;
    pending_obj_spawn_.dynamic = prop.dynamic;
    pending_obj_spawn_.rotation = prop.rotation;
    pending_obj_spawn_.collision = prop.collision;

    inv_.call<void>(natives::hash::REQUEST_MODEL, prop.model_hash, false);
    inv_.call<void>(natives::hash::REQUEST_COLLISION_AT_COORD, prop.position);
}

void Trainer::finish_prop_set_spawn(bool spawned) {
    auto& set = prop_set_playback_;
    if (set.cancelled) {
        if (spawned && !spawned_objects_.empty() && spawned_objects_.back().from_prop_set) {
            delete_spawned_object(spawned_objects_.back());
            spawned_objects_.pop_back();
            sync_spawned_objects_cache();
        }
        set = {};
        return;
    }
    if (spawned) {
        ++set.spawned;
    }
    set.delay = 0.15;
}

void Trainer::clear_prop_set_playback() {
    if (!prop_set_playback_.active()) return;
    // Let an already submitted task deliver its handle so it can be deleted.
    if (pending_obj_spawn_.rotation && pending_obj_spawn_.phase == ObjectSpawnPhase::WaitingEntity) {
        prop_set_playback_.cancelled = true;
        return;
    }
    if (pending_obj_spawn_.rotation) {
        inv_.call<void>(natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED, pending_obj_spawn_.model_hash);
        pending_obj_spawn_ = {};
    }
    prop_set_playback_ = {};
}

void Trainer::clear_loaded_props() {
    clear_prop_set_playback();
    std::erase_if(spawned_objects_, [this](const SpawnedObjectEntry& entry) {
        if (!entry.from_prop_set) return false;
        delete_spawned_object(entry);
        return true;
    });
    sync_spawned_objects_cache();
    notify("Cleared loaded props");
}

MenuPage Trainer::build_prop_sets_page(const std::string& menu_id) {
    MenuPage page{};
    page.id = menu_id;
    page.subtitle = "SAVED PROP SETS";
    page.searchable = menu_id == "obj_sets";
    std::lock_guard snapshot_lock(state_mutex_);
    if (menu_id.starts_with(kSetPrefix)) {
        const auto name = menu_id.substr(kSetPrefix.size());
        const auto& entries = prop_sets_.entries();
        const auto it = std::ranges::find(entries, name, &PropSet::name);
        if (it == entries.end()) return page;
        page.subtitle = name;
        page.rows.push_back(make_action("Load / Spawn Set at Original World Coords", "Restore the original placement.",
            [this, name] { enqueue([this, name] { start_prop_set(name, false); }); }));
        page.rows.push_back(make_action("Spawn Relative to Player", "Move and rotate the layout from your saved position to your current position.",
            [this, name] { enqueue([this, name] { start_prop_set(name, true); }); }));
        page.rows.push_back(make_action("Delete Set", "Remove the saved layout from disk.", [this, name] {
            enqueue([this, name] {
                bool erased;
                {
                    std::lock_guard lock(state_mutex_);
                    erased = prop_sets_.erase(name);
                }
                notify(erased ? "Deleted prop set: " + name : "Could not delete prop set");
            });
        }));
        return page;
    }
    page.rows.push_back(make_text_input("Save Current Placed Props", "Save all tracked props at their current positions.",
        "Prop set name", [this](const std::string& name) { enqueue([this, name] { save_current_prop_set(name); }); }));
    page.rows.push_back(make_action("Clear Loaded Props", "Remove objects spawned by a saved set.",
        [this] { enqueue([this] { clear_loaded_props(); }); }));
    for (const auto& set : prop_sets_.entries()) {
        page.rows.push_back(make_submenu(set.name, std::to_string(set.props.size()) + " props", std::string(kSetPrefix) + set.name));
    }
    return page;
}

} // namespace vise_menu
