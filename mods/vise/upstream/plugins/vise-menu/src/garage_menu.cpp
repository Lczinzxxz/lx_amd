#include "trainer.hpp"

#include "menu_rows.hpp"
#include "factory_versions.hpp"
#include "vehicle_catalog.hpp"

namespace vise_menu {
namespace {

constexpr std::string_view kGaragePrefix = "veh_garage/";

bool same_handle(vise::NativeHandle a, vise::NativeHandle b) {
    return a.lo == b.lo && a.hi == b.hi;
}

bool has_item(const std::vector<uint32_t>& items, uint32_t hash) {
    return std::ranges::find(items, hash) != items.end();
}

VehicleHandlingTuning effective_handling(VehicleHandlingTuning tuning, float top_speed_mult) {
    if (top_speed_mult > 1.01f) {
        tuning.power_mult = std::max(tuning.power_mult, top_speed_mult);
        tuning.top_speed_boost_pct = std::max(tuning.top_speed_boost_pct, (top_speed_mult - 1.0f) * 100.0f);
    }
    return sanitize_vehicle_handling_tuning(tuning);
}

void apply_base_handling(const natives::Invoker& inv, vise::NativeHandle vehicle, const VehicleHandlingTuning& raw) {
    const VehicleHandlingTuning t = sanitize_vehicle_handling_tuning(raw);
    const float cheat_bonus = compute_cheat_power_bonus(t.power_mult, t.top_speed_boost_pct);
    inv.call<void>(natives::hash::SET_VEHICLE_REDUCE_GRIP, vehicle, t.drift_mode);
    inv.call<void>(natives::hash::MODIFY_VEHICLE_TOP_SPEED, vehicle, t.top_speed_boost_pct);
    inv.call<void>(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE, vehicle, cheat_bonus);
}

bool is_cosmetic_light(uint32_t group) {
    return group == scarlett::kLightGroupHeadlights || group == scarlett::kLightGroupFullbeam ||
           group == scarlett::kLightGroupAuxDrl || group == scarlett::kLightGroupInterior ||
           group == scarlett::kLightGroupTaxi;
}

std::string garage_preset_label(const GarageVehicle& car) {
    if (!car.factory_preset) return "Parts only";
    const auto* v = factory::find_version(car.model_name, car.factory_preset);
    const std::string prefix = car.factory_preset == car.captured.preset ? "Read: " : "Preset: ";
    return prefix + format_hash32(car.factory_preset) + (v ? std::string(" | ") + v->display : "");
}
} // namespace

void Trainer::load_vehicle_and_prop_stores() {
    auto directory = settings_file_path().parent_path();
    if (directory.empty()) directory = config_dir();
    bool garage_ok;
    bool props_ok;
    {
        std::lock_guard lock(state_mutex_);
        garage_ok = garage_.load(directory);
        props_ok = prop_sets_.load(directory);
    }
    if (!garage_ok) log(VISE_LOG_WARN, "Could not read vise-menu-garage.json");
    if (!props_ok) log(VISE_LOG_WARN, "Could not read vise-menu-propsets.json");
}

bool Trainer::capture_garage_vehicle(GarageVehicle& saved) {
    const auto vehicle = get_player_vehicle(get_player_ped());
    if (!vehicle.valid()) {
        notify("Enter the vehicle you want to save");
        return false;
    }

    saved = {};
    saved.model_hash = inv_.call<uint64_t>(natives::hash::GET_ENTITY_MODEL, vehicle);
    if (!saved.model_hash || !scarlett::read_vehicle_mods(vehicle, saved.mods, saved.plate_style, &saved.captured) ||
        (saved.mods.empty() && !saved.captured.complete())) {
        notify("Vehicle data not ready. Try again in a moment.");
        return false;
    }
    saved.factory_preset = saved.captured.preset;
    if (!saved.factory_preset) {
        for (const auto& version : spawn_versions_) {
            if (same_handle(version.handle, vehicle) && version.model == saved.model_hash) {
                saved.factory_preset = version.preset;
                break;
            }
        }
    }
    // Keep the original mod list. start_garage_spawn filters the copy for each spawn.
    if (const auto* model = find_catalog_vehicle_by_hash(saved.model_hash)) {
        saved.model_name = model->model;
    } else {
        saved.model_name = format_hash64(saved.model_hash);
    }
    const auto paint = [&](uint32_t slot) {
        const auto item = inv_.call<uint32_t>(natives::hash::GET_CURRENT_MOD_ITEM_IN_SLOT, vehicle, slot);
        return has_item(saved.mods, item) ? item : 0u;
    };
    saved.primary_paint = paint(scarlett::kSlotPaint1);
    saved.secondary_paint = paint(scarlett::kSlotPaint2);
    saved.pearlescent_paint = paint(scarlett::kSlotPaintSecondary);
    saved.tertiary_paint = paint(scarlett::kSlotPaint3);

    saved.plate_type = inv_.call<int32_t>(natives::hash::GET_VEHICLE_PLATE_TYPE, vehicle);
    (void)scarlett::read_vehicle_plate_text(vehicle, saved.plate_text);
    saved.plate_text = loadout_detail::sanitize_plate(saved.plate_text);
    saved.dirt = inv_.call<float>(natives::hash::GET_VEHICLE_DIRT_LEVEL, vehicle);
    saved.interior_dirt = inv_.call<float>(natives::hash::GET_INTERIOR_DIRT_LEVEL, vehicle);
    saved.engine_health = inv_.call<float>(natives::hash::GET_VEHICLE_ENGINE_HEALTH, vehicle);
    saved.body_health = inv_.call<float>(natives::hash::GET_VEHICLE_BODY_HEALTH, vehicle);
    saved.tank_health = inv_.call<float>(natives::hash::GET_VEHICLE_PETROL_TANK_HEALTH, vehicle);

    for (const auto hash : scarlett::read_vehicle_light_groups()) {
        if (hash == scarlett::kLightGroupBrake || hash == scarlett::kLightGroupIndicatorLeft ||
            hash == scarlett::kLightGroupIndicatorRight) continue;
        const bool on = inv_.call<bool>(natives::hash::GET_LIGHTS_STATE, vehicle, hash);
        if (on || is_cosmetic_light(hash) || inv_.call<bool>(natives::hash::GET_LIGHTS_FLAG, vehicle, hash)) {
            saved.lights.push_back({hash, on});
        }
    }

    uint32_t tracker = 0;
    const bool slot_found = scarlett::read_vehicle_mod_part(vehicle, scarlett::kTrackerSlotHash, tracker);
    const auto tracker_native = inv_.call<uint32_t>(natives::hash::GET_CURRENT_MOD_ITEM_IN_SLOT, vehicle, scarlett::kTrackerSlotHash);
    saved.has_tracker = (slot_found && tracker && tracker != UINT32_MAX) ||
        (tracker_native && tracker_native != UINT32_MAX) ||
        std::ranges::any_of(saved.mods, scarlett::is_tracker_mod_hash);
    if (inv_.call<bool>(natives::hash::IS_VEHICLE_A_CONVERTIBLE, vehicle, false)) {
        const int roof = inv_.call<int32_t>(natives::hash::GET_CONVERTIBLE_ROOF_STATE, vehicle);
        if (roof >= 0 && roof <= 3) saved.roof_state = (roof == 1 || roof == 2) ? 2 : 0;
    }
    select_garage_handling(vehicle);
    std::lock_guard lock(state_mutex_);
    saved.handling = effective_handling(vehicle_.handling, vehicle_.top_speed_mult);
    return true;
}

void Trainer::save_current_garage_vehicle(const std::string& name, bool overwrite) {
    GarageVehicle saved;
    if (!capture_garage_vehicle(saved)) return;
    saved.name = name;
    const std::string suffix = " | " + garage_preset_label(saved);
    log(VISE_LOG_INFO, "Garage capture " + saved.model_name + " kit=" + format_hash32(saved.captured.kit)
        + " live=" + format_hash32(saved.captured.preset) + " parts=" + std::to_string(saved.mods.size()));
    bool stored;
    {
        std::lock_guard lock(state_mutex_);
        stored = garage_.put(std::move(saved), overwrite);
    }
    notify(stored ? "Saved vehicle: " + name + suffix : "Could not save vehicle. Check the name, space, and save file.");
}

void Trainer::start_garage_spawn(const std::string& name) {
    if (pending_spawn_.phase != SpawnPhase::Idle) {
        notify("Vehicle spawn already in progress");
        return;
    }
    GarageVehicle saved;
    {
        std::lock_guard lock(state_mutex_);
        const auto& entries = garage_.entries();
        const auto it = std::ranges::find(entries, name, &GarageVehicle::name);
        if (it != entries.end()) saved = *it;
    }
    spawn_garage_copy(std::move(saved), false);
}

void Trainer::spawn_garage_copy(GarageVehicle saved, bool beside) {
    if (pending_spawn_.phase != SpawnPhase::Idle) {
        notify("Vehicle spawn already in progress");
        return;
    }
    if (!saved.model_hash) {
        notify("Garage vehicle no longer exists");
        return;
    }
    const bool tracked = saved.has_tracker < 0 ?
        std::ranges::any_of(saved.mods, scarlett::is_tracker_mod_hash) : saved.has_tracker == 1;
    bool strip_trackers = !tracked;
    {
        std::lock_guard lock(state_mutex_);
        strip_trackers |= settings_.spawn_without_tracker;
    }
    if (strip_trackers) std::erase_if(saved.mods, scarlett::is_tracker_mod_hash);
    if (saved.factory_preset) {
        const auto* base = find_catalog_vehicle_by_hash(saved.model_hash);
        const bool listed = base && factory::find_version(base->model, saved.factory_preset);
        saved.factory_preset = garage_spawn_preset(saved, listed, spawn_versions_);
        if (!saved.factory_preset) notify("Unverified preset. Restoring saved parts only.");
    }
    begin_vehicle_spawn_by_hash(saved.model_hash, saved.model_name, saved.name, std::nullopt, beside, saved.factory_preset);
    if (pending_spawn_.phase == SpawnPhase::WaitingModel) {
        auto& state = pending_spawn_.garage.emplace();
        state.saved = std::move(saved);
        state.strip_trackers = strip_trackers;
        state.direct_clone = beside;
    }
}

bool Trainer::advance_garage_restore(vise::NativeHandle vehicle, double elapsed) {
    auto& restore = *pending_spawn_.garage;
    const bool strip_trackers = restore.strip_trackers;
    // Use the saved kit only. Never build a second vehicle to compare versions.
    // A stock assembly can own several dependent items (rims, tyres, trim).
    // Let ADD replace the occupied slot. Never strip the whole stock assembly.
    constexpr uint64_t preload = 0x813BB26FB97959B2ULL;
    if (restore.started < 0.0) {
        restore.started = elapsed;
        if (strip_trackers) (void)scarlett::remove_vehicle_trackers(inv_, vehicle);
    }
    const auto& saved = restore.saved;
    const bool expired = elapsed - restore.started >= 28.0;
    if (!expired && elapsed < restore.ready_at) return false;
    if (!expired && restore.removed < restore.surplus.size()) {
        const size_t end = std::min(restore.removed + 4u, restore.surplus.size());
        for (; restore.removed < end; ++restore.removed) {
            const auto item = restore.surplus[restore.removed];
            inv_.call<void>(natives::hash::SET_VEHICLE_MOD_REMOVE, vehicle, item);
        }
        restore.ready_at = elapsed + 0.35;
        return false;
    }
    if (!expired && restore.next < restore.missing.size()) {
        const size_t end = std::min(restore.next + (restore.loading ? 12u : 6u), restore.missing.size());
        for (; restore.next < end; ++restore.next) {
            const auto hash = restore.missing[restore.next];
            if (strip_trackers && scarlett::is_tracker_mod_hash(hash)) continue;
            if (restore.loading) {
                if (inv_.call<uint32_t>(natives::hash::GET_VEHICLE_MOD_ITEM_SLOT, hash) != UINT32_MAX)
                    inv_.call<void>(preload, hash);
            } else {
                vise::NativeCall call{};
                call.push_handle(vehicle);
                call.push_u32(hash);

                if (!inv_.call_raw(natives::hash::SET_VEHICLE_MOD_ADD, call))
                    log(VISE_LOG_WARN, "Garage add rejected: " + std::to_string(hash));
            }
        }
        if (restore.next == restore.missing.size()) {
            if (restore.loading) {
                restore.loading = false;
                restore.next = 0;
                restore.ready_at = elapsed + 0.15;
            } else {
                restore.ready_at = elapsed + (restore.pass == 3 ? 1.5 : 0.45);
            }
        }
        return false;
    }
    std::vector<uint32_t> installed;
    uint32_t style = 0;
    VehicleFactoryState actual_factory{};
    const bool read_ok = scarlett::read_vehicle_mods(vehicle, installed, style, &actual_factory);
    if (!expired && (!read_ok || (installed.empty() && !saved.mods.empty())) &&
        elapsed - restore.started < 1.5) return false;
    if (strip_trackers && read_ok && !expired && restore.tracker_checks < 3) {
        if (scarlett::remove_vehicle_trackers(inv_, vehicle) > 0) {
            ++restore.tracker_checks;
            restore.ready_at = elapsed + 0.35;
            return false;
        }
    }
    restore.missing.clear();
    for (auto h : saved.mods) if (!has_item(installed, h)) restore.missing.push_back(h);
    const auto extra = std::ranges::count_if(installed, [&](auto h) { return !has_item(saved.mods, h); });
    std::string report = "Garage " + saved.model_name + " preset=" + std::to_string(saved.factory_preset)
        + " pass=" + std::to_string(restore.pass) + " saved=" + std::to_string(saved.mods.size())
        + " installed=" + std::to_string(installed.size()) + " missing=" + std::to_string(restore.missing.size())
        + " extra=" + std::to_string(extra);
    // Remove leftover default parts only after the saved kit has taken effect.
    // A replacement may invalidate dependent parts. Read back and repair them.
    if (read_ok && !expired && !restore.cleaned && extra && !saved.mods.empty() &&
        (restore.missing.empty() || (restore.pass > 0 && restore.missing.size() <= 3))) {
        restore.settling = false;
        restore.cleaned = true;
        for (auto item : installed) {
            if (has_item(saved.mods, item)) continue;
            const auto slot = inv_.call<uint32_t>(natives::hash::GET_VEHICLE_MOD_ITEM_SLOT, item);
            if (!slot || slot == UINT32_MAX || slot == 0xD418625Eu) continue;
            restore.surplus.push_back(item);
        }
        if (!restore.surplus.empty()) {
            log(VISE_LOG_INFO, report + " cleaning=" + std::to_string(restore.surplus.size()));
            restore.next = 0;
            restore.missing.clear();
            return false;
        }
    }
    if (read_ok && !expired && !restore.missing.empty() && restore.pass < 3) {
        log(VISE_LOG_INFO, report);
        // Retry dependent items after their base parts have streamed in.
        std::stable_partition(restore.missing.begin(), restore.missing.end(), [&](auto h) {
            return h != saved.primary_paint && h != saved.secondary_paint &&
                   h != saved.pearlescent_paint && h != saved.tertiary_paint && h != saved.plate_style;
        });
        // Only vacate a verified color slot after a direct install has failed.
        // Retain the old item so a failed replacement can be undone.
        if (restore.pass == 1) {
            const std::pair<uint32_t,uint32_t> colors[] = {
                {scarlett::kSlotPaint1, saved.primary_paint}, {scarlett::kSlotPaint2, saved.secondary_paint},
                {scarlett::kSlotPaintSecondary, saved.pearlescent_paint}, {scarlett::kSlotPaint3, saved.tertiary_paint}};
            for (auto [slot, desired] : colors) {
                if (!desired || !has_item(restore.missing, desired)) continue;
                const auto old = inv_.call<uint32_t>(natives::hash::GET_CURRENT_MOD_ITEM_IN_SLOT, vehicle, slot);
                if (!old || old == desired || has_item(saved.mods, old) || !has_item(installed, old)) continue;
                restore.paint_swaps.emplace_back(slot, old);
                inv_.call<void>(natives::hash::SET_VEHICLE_MOD_REMOVE, vehicle, old);
            }
        }
        restore.settling = false;
        ++restore.pass;
        restore.next = 0;
        restore.loading = true;
        return false;
    }
    // Re-read after the last queued install. A delayed tracker or a dependent
    // assembly can appear a few frames after the visible parts have loaded.
    if (!restore.settling && !expired) {
        restore.settling = true;
        restore.ready_at = elapsed + 0.55;
        return false;
    }
    if (!read_ok || (!saved.mods.empty() && installed.empty())) {
        restore.unreadable = true;
        return true;
    }
    if (strip_trackers) {
        uint32_t part = 0;
        const auto native = inv_.call<uint32_t>(natives::hash::GET_CURRENT_MOD_ITEM_IN_SLOT, vehicle, scarlett::kTrackerSlotHash);
        const bool detected = (native && native != UINT32_MAX) ||
            (scarlett::read_vehicle_mod_part(vehicle, scarlett::kTrackerSlotHash, part) && part && part != UINT32_MAX) ||
            std::ranges::any_of(installed, scarlett::is_tracker_mod_hash);
        if (detected) {
            if (!expired && restore.tracker_checks < 6) {
                ++restore.tracker_checks;
                (void)scarlett::remove_vehicle_trackers(inv_, vehicle);
                restore.ready_at = elapsed + 0.5;
                return false;
            }
            restore.tracker_blocked = true;
            return true;
        }
    }
    restore.extra_count = static_cast<size_t>(extra);
    if (saved.captured.complete() && saved.factory_preset == saved.captured.preset) {
        restore.preset_mismatch = saved.captured != actual_factory;
        restore.failed |= restore.preset_mismatch;
    }
    report += " liveKit=" + format_hash32(actual_factory.kit) + " livePreset=" + format_hash32(actual_factory.preset);
    for (auto [slot, old] : restore.paint_swaps) {
        if (!inv_.call<uint32_t>(natives::hash::GET_CURRENT_MOD_ITEM_IN_SLOT, vehicle, slot))
            inv_.call<void>(natives::hash::SET_VEHICLE_MOD_ADD, vehicle, old);
    }
    restore.failed |= !read_ok || !restore.missing.empty() || extra != 0 || style != saved.plate_style ||
        inv_.call<int32_t>(natives::hash::GET_VEHICLE_PLATE_TYPE, vehicle) != saved.plate_type;
    for (auto h : restore.missing) report += " missingItem=" + std::to_string(h);
    for (auto h : installed) if (!has_item(saved.mods, h)) report += " extraItem=" + std::to_string(h);
    report += " plateStyle=" + std::to_string(style) + "/" + std::to_string(saved.plate_style)
        + " stripTracker=" + std::to_string(strip_trackers);
    log(restore.failed ? VISE_LOG_WARN : VISE_LOG_INFO, report);

    auto clamp_unit = [](float value, float fallback) noexcept -> float {
        return std::isfinite(value) ? std::clamp(value, 0.0f, 1.0f) : fallback;
    };
    if (!saved.plate_text.empty()) {
        std::string applied;
        const bool wrote = scarlett::set_vehicle_plate_text(vehicle, saved.plate_text, &applied);
        std::string actual;
        const bool read_plate = scarlett::read_vehicle_plate_text(vehicle, actual);
        const bool plate_ok = read_plate ? loadout_detail::sanitize_plate(actual) == saved.plate_text :
            (wrote && loadout_detail::sanitize_plate(applied) == saved.plate_text);
        if (!plate_ok) log(VISE_LOG_WARN, "Garage plate text mismatch: " + saved.model_name);
        restore.failed |= !plate_ok;
    }
    inv_.call<void>(natives::hash::SET_VEHICLE_DIRT_LEVEL, vehicle, clamp_unit(saved.dirt, 0.0f));
    inv_.call<void>(natives::hash::SET_INTERIOR_DIRT_LEVEL, vehicle, clamp_unit(saved.interior_dirt, 0.0f));
    inv_.call<void>(natives::hash::SET_VEHICLE_ENGINE_HEALTH, vehicle, clamp_unit(saved.engine_health, 1.0f));
    inv_.call<void>(natives::hash::SET_VEHICLE_BODY_HEALTH, vehicle, clamp_unit(saved.body_health, 1.0f));
    inv_.call<void>(natives::hash::SET_VEHICLE_PETROL_TANK_HEALTH, vehicle, clamp_unit(saved.tank_health, 1.0f));
    const auto light_groups = scarlett::read_vehicle_light_groups();
    for (const auto& light : saved.lights) {
        if (has_item(light_groups, light.group)) {
            inv_.call<void>(natives::hash::SET_LIGHTS_STATE, vehicle, light.group, light.on, int32_t{0}, int32_t{0});
        }
    }

    std::erase_if(garage_handling_, [this](const GarageHandling& entry) {
        return !inv_.call<bool>(natives::hash::DOES_ENTITY_EXIST, entry.handle);
    });
    auto& handling = garage_handling_.emplace_back();
    handling.handle = vehicle;
    handling.tuning = saved.handling;
    apply_base_handling(inv_, vehicle, handling.tuning);
    if (handling_tuning_has_stance(handling.tuning)) {
        const auto stance = handling.stance.apply(vehicle, handling.tuning, scarlett::vehicle_stance_backend_ops());
        restore.failed |= stance != StanceApplyResult::Applied && stance != StanceApplyResult::NoChange;
    }
    if (saved.roof_state >= 0 && inv_.call<bool>(natives::hash::IS_VEHICLE_A_CONVERTIBLE, vehicle, false) &&
        inv_.call<int32_t>(natives::hash::GET_CONVERTIBLE_ROOF_STATE, vehicle) != saved.roof_state)
        inv_.call<void>(saved.roof_state == 2 ? natives::hash::LOWER_CONVERTIBLE_ROOF :
            natives::hash::RAISE_CONVERTIBLE_ROOF, vehicle, true);
    return true;
}

GarageHandling* Trainer::garage_handling_for(vise::NativeHandle vehicle) {
    const auto it = std::ranges::find_if(garage_handling_, [vehicle](const GarageHandling& entry) {
        return same_handle(entry.handle, vehicle);
    });
    return it != garage_handling_.end() ? &*it : nullptr;
}

VehicleStanceController& Trainer::stance_controller_for(vise::NativeHandle vehicle, VehicleStanceController& fallback) {
    auto* entry = garage_handling_for(vehicle);
    return entry ? entry->stance : fallback;
}

void Trainer::discard_unfinished_garage_spawn() {
    if (pending_spawn_.garage && pending_spawn_.phase == SpawnPhase::WaitingTaskResult &&
        pending_spawn_.result_vehicle.valid() &&
        inv_.call<bool>(natives::hash::DOES_ENTITY_EXIST, pending_spawn_.result_vehicle)) {
        inv_.call<void>(natives::hash::DELETE_ENTITY_DEFERRED, pending_spawn_.result_vehicle);
    }
}

void Trainer::select_garage_handling(vise::NativeHandle vehicle) {
    auto* next = garage_handling_for(vehicle);
    if ((!next && !active_garage_vehicle_.valid()) || same_handle(vehicle, active_garage_vehicle_)) return;
    std::lock_guard lock(state_mutex_);
    if (active_garage_vehicle_.valid()) {
        if (auto* previous = garage_handling_for(active_garage_vehicle_)) {
            previous->tuning = effective_handling(vehicle_.handling, vehicle_.top_speed_mult);
        }
        vehicle_.handling = previous_handling_;
        vehicle_.top_speed_mult = previous_top_speed_mult_;
        active_garage_vehicle_ = {};
    }
    if (next) {
        previous_handling_ = vehicle_.handling;
        previous_top_speed_mult_ = vehicle_.top_speed_mult;
        vehicle_.handling = next->tuning;
        vehicle_.top_speed_mult = 1.0f;
        active_garage_vehicle_ = vehicle;
    }
}

void Trainer::reset_garage_handling() {
    select_garage_handling({});
    for (auto& entry : garage_handling_) {
        if (!inv_.call<bool>(natives::hash::DOES_ENTITY_EXIST, entry.handle)) continue;
        apply_base_handling(inv_, entry.handle, {});
        (void)entry.stance.restore_stock(scarlett::vehicle_stance_backend_ops());
    }
    garage_handling_.clear();
}

MenuPage Trainer::build_garage_page(const std::string& menu_id) {
    MenuPage page{};
    page.id = menu_id;
    page.searchable = menu_id == "veh_garage";
    std::lock_guard snapshot_lock(state_mutex_);
    page.subtitle = "SAVED GARAGE (" + std::to_string(garage_.entries().size()) + " / " +
                    std::to_string(garage_.limit()) + ")";
    constexpr std::string_view prefix = "veh_garage_presets/";
    if (menu_id.starts_with(prefix)) {
        const auto name = menu_id.substr(prefix.size());
        const auto& entries = garage_.entries();
        const auto it = std::ranges::find(entries, name, &GarageVehicle::name);
        if (it == entries.end()) return page;
        const auto hash = it->model_hash;
        const auto* base = find_catalog_vehicle_by_hash(hash);
        const auto* model = base ? factory::find_model(base->model) : nullptr;
        if (!model && !it->captured.complete()) return page;
        page.subtitle = "FACTORY PRESET | " + name;
        page.searchable = true;
        const auto add = [&](uint32_t key, std::string label) {
            if (key == it->factory_preset) label = "[Saved] " + label;
            auto row = make_action(label, "Set the preset for the next spawn. Keep saved parts and paint.",
                [this, name, hash, key] {
                    enqueue([this, name, hash, key] {
                        bool ok = false;
                        {
                            std::lock_guard lock(state_mutex_);
                            const auto& cars = garage_.entries();
                            const auto current = std::ranges::find(cars, name, &GarageVehicle::name);
                            if (current != cars.end() && current->model_hash == hash) {
                                auto copy = *current;
                                copy.factory_preset = key;
                                ok = garage_.put(std::move(copy), true);
                            }
                        }
                        notify(ok ? "Updated factory preset: " + name : "Could not update garage entry");
                    });
                });
            row.id = make_row_id(menu_id, std::to_string(key));
            page.rows.push_back(std::move(row));
        };
        if (it->captured.complete())
            add(it->captured.preset, "Captured " + format_hash32(it->captured.preset));
        add(0, "No factory preset");
        if (!model) return page;
        for (size_t i = model->first; i < model->first + model->count; ++i)
            if (factory::versions[i].preset != it->captured.preset)
                add(factory::versions[i].preset, factory::versions[i].display);
        return page;
    }
    if (menu_id.starts_with(kGaragePrefix)) {
        const auto name = menu_id.substr(kGaragePrefix.size());
        const auto& entries = garage_.entries();
        const auto it = std::ranges::find(entries, name, &GarageVehicle::name);
        if (it == entries.end()) return page;
        page.subtitle = name;
        page.rows.push_back(make_action("Spawn", "Spawn the vehicle with its saved customization.",
            [this, name] { enqueue([this, name] { start_garage_spawn(name); }); }));
        page.rows.back().picture = art::vehicle(it->model_hash, true);
        if (const auto* base = find_catalog_vehicle_by_hash(it->model_hash);
            it->captured.complete() || (base && factory::find_model(base->model))) {
            page.rows.push_back(make_submenu("Factory Preset", garage_preset_label(*it),
                                             std::string(prefix) + name));
        }
        page.rows.push_back(make_action("Overwrite With Current Vehicle", "Replace this entry with the vehicle you are in.",
            [this, name] { enqueue([this, name] { save_current_garage_vehicle(name, true); }); }));
        page.rows.push_back(make_text_input("Rename", "Change this vehicle's garage display name.",
            "New vehicle name", [this, name](const std::string& next) {
                enqueue([this, name, next] {
                    bool renamed;
                    {
                        std::lock_guard lock(state_mutex_);
                        renamed = garage_.rename(name, next);
                    }
                    notify(renamed ? "Renamed to " + next : "Could not rename garage vehicle. Use a unique name.");
                });
            }));
        page.rows.push_back(make_action("Delete", "Remove this vehicle from your garage.", [this, name] {
            enqueue([this, name] {
                bool erased;
                {
                    std::lock_guard lock(state_mutex_);
                    erased = garage_.erase(name);
                }
                notify(erased ? "Deleted garage vehicle: " + name : "Could not delete garage vehicle");
            });
        }));
        return page;
    }
    page.rows.push_back(make_text_input("Save Current Vehicle", "Save this vehicle with its current preset, kit and installed parts.",
        "Vehicle display name", [this](const std::string& name) {
            enqueue([this, name] { save_current_garage_vehicle(name, false); });
        }));
    for (const auto& vehicle : garage_.entries()) {
        const std::string description = vehicle.model_name + " | " + garage_preset_label(vehicle);
        page.rows.push_back(make_submenu(vehicle.name, description, std::string(kGaragePrefix) + vehicle.name));
        page.rows.back().picture = art::vehicle(vehicle.model_hash, true);
    }
    return page;
}

} // namespace vise_menu
