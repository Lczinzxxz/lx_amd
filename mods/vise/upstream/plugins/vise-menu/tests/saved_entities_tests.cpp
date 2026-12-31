#include "factory_versions.hpp"
#include "garage_store.hpp"
#include "prop_sets.hpp"
#include "weapon_catalog.hpp"

#include <chrono>
#include <cstdio>
#include <iterator>
#include <numbers>
#include <set>

namespace {

using namespace vise_menu;
namespace fs = std::filesystem;

int failures = 0;

void check(bool condition, const char* expression, int line) {
    if (!condition) {
        std::fprintf(stderr, "saved_entities_tests.cpp:%d: %s\n", line, expression);
        ++failures;
    }
}

#define CHECK(expr) check(static_cast<bool>(expr), #expr, __LINE__)

class TempDirectory {
public:
    TempDirectory() : path(make_path()) {
        fs::create_directory(path);
    }

    ~TempDirectory() {
        std::error_code ec;
        fs::remove_all(path, ec);
    }

    const fs::path path;

private:
    static fs::path make_path() {
        static unsigned sequence = 0;
        return fs::temp_directory_path() / ("vise-menu-saved-entities-" +
            std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()) + "-" +
            std::to_string(++sequence));
    }
};

std::string read_file(const fs::path& path) {
    std::ifstream in(path, std::ios::binary);
    return {std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>()};
}

void write_file(const fs::path& path, std::string_view text) {
    std::ofstream out(path, std::ios::binary | std::ios::trunc);
    out << text;
    CHECK(out.good());
}

std::string index_text(std::size_t index, std::size_t width) {
    auto text = std::to_string(index);
    if (text.size() < width) text.insert(0, width - text.size(), '0');
    return text;
}

// Full mods, lights, and handling so 256 of these pass the raised JSON node
// budget and would have been rejected by the old 65536-node ceiling.
GarageVehicle rich_garage_vehicle(std::size_t index) {
    GarageVehicle car;
    car.name = "Slot-" + index_text(index, 3) + "-";
    car.name.resize(64, 'a');
    car.model_hash = 0xA100000000000000ull + static_cast<uint64_t>(index) + 1ull;
    car.model_name = "comet-" + index_text(index, 3) + "-";
    car.model_name.resize(128, 'm');
    car.mods.resize(kMaxGarageMods);
    for (std::size_t mod = 0; mod < car.mods.size(); ++mod) {
        car.mods[mod] = 1000000000u + static_cast<uint32_t>(index) * 1000u + static_cast<uint32_t>(mod) + 1u;
    }
    car.primary_paint = car.mods[0];
    car.secondary_paint = car.mods[1];
    car.pearlescent_paint = car.mods[2];
    car.tertiary_paint = car.mods[3];
    car.plate_style = car.mods[4];
    car.plate_text = "S" + index_text(index, 3);
    car.plate_type = static_cast<int>(index % 4u);
    car.lights.resize(kMaxGarageLightGroups);
    for (std::size_t light = 0; light < car.lights.size(); ++light) {
        car.lights[light].group = 2000000000u + static_cast<uint32_t>(index) * 100u + static_cast<uint32_t>(light) + 1u;
        car.lights[light].on = (light % 2u) == 0u;
    }
    car.handling = {true, 2.7f, 19.125f, 1.84f, -0.75f, -82, -71, -4.25f, 3.25f, 37, 23};
    car.handling.front_height_mm = -80 + static_cast<int>(index % 40u);
    car.handling.rear_track_mm = static_cast<int>(index % 50u);
    constexpr float kFractions[] = {0.0f, 0.25f, 0.5f, 0.75f, 1.0f};
    car.dirt = kFractions[index % 5u];
    car.interior_dirt = kFractions[(index + 1u) % 5u];
    car.engine_health = kFractions[(index + 2u) % 5u];
    car.body_health = kFractions[(index + 3u) % 5u];
    car.tank_health = kFractions[(index + 4u) % 5u];
    return car;
}

bool garage_vehicle_matches(const GarageVehicle& got, const GarageVehicle& want) {
    if (got.name != want.name || got.model_hash != want.model_hash || got.model_name != want.model_name) return false;
    if (got.captured != want.captured || got.factory_preset != want.factory_preset ||
        got.has_tracker != want.has_tracker || got.roof_state != want.roof_state) return false;
    if (got.primary_paint != want.primary_paint || got.secondary_paint != want.secondary_paint ||
        got.pearlescent_paint != want.pearlescent_paint || got.tertiary_paint != want.tertiary_paint) return false;
    if (got.plate_text != want.plate_text || got.plate_type != want.plate_type || got.plate_style != want.plate_style) {
        return false;
    }
    if (got.mods != want.mods || got.lights.size() != want.lights.size()) return false;
    for (std::size_t i = 0; i < want.lights.size(); ++i) {
        if (got.lights[i].group != want.lights[i].group || got.lights[i].on != want.lights[i].on) return false;
    }
    if (got.dirt != want.dirt || got.interior_dirt != want.interior_dirt || got.engine_health != want.engine_health ||
        got.body_health != want.body_health || got.tank_health != want.tank_health) return false;
    const auto& g = got.handling;
    const auto& w = want.handling;
    return g.drift_mode == w.drift_mode && g.power_mult == w.power_mult &&
           g.top_speed_boost_pct == w.top_speed_boost_pct && g.brake_strength == w.brake_strength &&
           g.brake_bias == w.brake_bias && g.front_height_mm == w.front_height_mm &&
           g.rear_height_mm == w.rear_height_mm && g.front_camber_deg == w.front_camber_deg &&
           g.rear_camber_deg == w.rear_camber_deg && g.front_track_mm == w.front_track_mm &&
           g.rear_track_mm == w.rear_track_mm;
}

void test_garage_capacity() {
    constexpr std::size_t kFixedNodesPerVehicle = 34;
    constexpr std::size_t kNodesPerVehicle =
        kFixedNodesPerVehicle + kMaxGarageMods + 3u * kMaxGarageLightGroups;
    constexpr std::size_t kDocumentNodes = 3u + saved_entities::kMaxEntries * kNodesPerVehicle;
    static_assert(kDocumentNodes > 65536u);
    static_assert(kDocumentNodes <= saved_entities::kMaxJsonNodes);

    TempDirectory legacy_dir;
    const auto legacy_path = legacy_dir.path / "vise-menu-garage.json";
    const char* legacy = R"({
  "version": 1,
  "vehicles": [
    {"name": "Legacy Comet", "model_hash": "0x00000000000000ab", "model_name": "comet", "primary_paint": 11, "secondary_paint": 12, "pearlescent_paint": 13, "tertiary_paint": 14, "plate_text": "LEGACY", "plate_type": 1, "plate_style": 15, "dirt": 0.25, "interior_dirt": 0.5, "engine_health": 1, "body_health": 1, "tank_health": 1, "mods": [11, 12, 13, 14, 15], "lights": [{"group": 7, "on": true}], "handling": {"drift": false, "power": 1, "top_speed_pct": 0, "brake_strength": 1, "brake_bias": 0, "front_height_mm": 0, "rear_height_mm": 0, "front_camber_deg": 0, "rear_camber_deg": 0, "front_track_mm": 0, "rear_track_mm": 0}}
  ]
}
)";
    write_file(legacy_path, legacy);
    GarageStore legacy_store;
    CHECK(legacy_store.limit() == 256);
    CHECK(legacy_store.load(legacy_dir.path));
    CHECK(legacy_store.entries().size() == 1);
    if (!legacy_store.entries().empty()) {
        const auto& saved = legacy_store.entries().front();
        CHECK(saved.name == "Legacy Comet");
        CHECK(saved.model_hash == 0xabull);
        CHECK(saved.model_name == "comet");
        CHECK(saved.factory_preset == 0);
        CHECK(saved.has_tracker == -1 && saved.roof_state == -1);
        CHECK(saved.plate_text == "LEGACY" && saved.plate_type == 1);
        CHECK(saved.mods.size() == 5 && saved.lights.size() == 1 && saved.lights.front().on);
        CHECK(!saved.handling.drift_mode && saved.handling.power_mult == 1.0f);
        CHECK(saved.dirt == 0.25f && saved.engine_health == 1.0f);
    }

    TempDirectory temp;
    const auto path = temp.path / "vise-menu-garage.json";
    GarageStore store;
    CHECK(store.load(temp.path));
    CHECK(store.limit() == saved_entities::kMaxEntries);
    for (std::size_t i = 0; i < saved_entities::kMaxEntries; ++i) {
        CHECK(store.put(rich_garage_vehicle(i)));
    }
    CHECK(store.entries().size() == 256);
    const auto saved_text = read_file(path);
    CHECK(saved_text.size() > 1024u * 1024u);
    CHECK(saved_text.size() <= saved_entities::kMaxFileBytes);

    GarageStore loaded;
    CHECK(loaded.load(temp.path));
    CHECK(loaded.limit() == 256);
    CHECK(loaded.entries().size() == saved_entities::kMaxEntries);
    if (loaded.entries().size() == saved_entities::kMaxEntries) {
        for (std::size_t i = 0; i < loaded.entries().size(); ++i) {
            const auto want = rich_garage_vehicle(i);
            const auto& got = loaded.entries()[i];
            CHECK(got.name == want.name);
            CHECK(got.mods.size() == kMaxGarageMods);
            CHECK(got.lights.size() == kMaxGarageLightGroups);
            CHECK(garage_vehicle_matches(got, want));
        }
    }

    const auto overflow_vehicle = rich_garage_vehicle(saved_entities::kMaxEntries);
    CHECK(!store.put(overflow_vehicle));
    CHECK(store.entries().size() == 256);
    CHECK(read_file(path) == saved_text);

    const auto first_line = saved_text.find("\n    {");
    const auto line_break = first_line == std::string::npos ? std::string::npos : saved_text.find('\n', first_line + 1);
    const auto closing = saved_text.rfind("\n  ]");
    CHECK(first_line != std::string::npos && line_break != std::string::npos && closing != std::string::npos);
    if (first_line != std::string::npos && line_break != std::string::npos && closing != std::string::npos &&
        line_break > first_line + 5 && closing > line_break) {
        auto vehicle_json = saved_text.substr(first_line + 5, line_break - (first_line + 5));
        if (!vehicle_json.empty() && vehicle_json.back() == ',') vehicle_json.pop_back();
        CHECK(!vehicle_json.empty() && vehicle_json.front() == '{' && vehicle_json.back() == '}');
        auto overflow = saved_text;
        overflow.insert(closing, ",\n    " + vehicle_json);
        write_file(path, overflow);
        GarageStore blocked;
        CHECK(!blocked.load(temp.path));
        CHECK(blocked.entries().empty());
        CHECK(!blocked.put(overflow_vehicle));
        write_file(path, saved_text);
        CHECK(store.load(temp.path));
        CHECK(store.entries().size() == 256);
    }

    auto replaced = rich_garage_vehicle(3);
    replaced.dirt = 0.25f;
    CHECK(store.put(replaced, true));
    CHECK(store.entries().size() == 256);
    CHECK(store.entries()[3].name == replaced.name);
    CHECK(store.entries()[3].dirt == 0.25f);
    CHECK(store.entries()[3].mods == replaced.mods);

    CHECK(store.erase(rich_garage_vehicle(10).name));
    CHECK(store.entries().size() == 255);
    CHECK(store.put(rich_garage_vehicle(256)));
    CHECK(store.entries().size() == 256);
    CHECK(!store.put(rich_garage_vehicle(257)));
    CHECK(store.entries().size() == 256);
}

void test_devils_rope_lookup() {
    constexpr auto key = 0xD6B5257Bu;
    const factory::Model* model = nullptr;
    const factory::Version* version = nullptr;
    CHECK(factory::find_version_by_preset(key, model, version));
    CHECK(model && std::string_view(model->model) == "gauntlet4");
    CHECK(version && version == factory::find_version("gauntlet4", key));
    CHECK(!factory::find_version_by_preset(0, model, version));
    CHECK(!model && !version);
}

void test_manual_preset_capture() {
    TempDirectory temp;
    GarageStore store;
    CHECK(store.load(temp.path));
    constexpr uintptr_t component = 0x100000;
    const VehicleFactoryState snapshot{0xAAAA0123u, 0xD6B5257Bu};
    auto read = [&](uintptr_t addr, VehicleFactoryState& out) {
        CHECK(addr == component + 0x2E0u);
        out = snapshot;
        return true;
    };
    CHECK(read_factory_state(component, read) == snapshot);
    CHECK(!read_factory_state(0, read).complete());
    CHECK(!read_factory_state(UINTPTR_MAX, read).complete());
    const auto no_preset = read_factory_state(component, [](auto, auto& out) {
        out = {123, 0};
        return true;
    });
    CHECK(no_preset.kit == 123 && no_preset.preset == 0 && !no_preset.complete());
    CHECK(!read_factory_state(component, [](auto, auto& out) {
        out = {UINT32_MAX, 123};
        return true;
    }).complete());
    CHECK(!read_factory_state(component, [](auto, auto&){return false;}).complete());
    CHECK(!read_factory_state(component, [](auto, auto& out){
        out = {123, UINT32_MAX}; return true;
    }).complete());
    GarageVehicle car = rich_garage_vehicle(3);
    car.model_name = "gauntlet4";
    car.model_hash = 0x1E4C5B339626C217ull;
    car.captured = snapshot;
    car.factory_preset = car.captured.preset;
    car.has_tracker = 0;
    car.name = "Manual";
    const auto path = temp.path / "vise-menu-garage.json";
    CHECK(store.entries().empty() && !std::filesystem::exists(path));
    CHECK(store.put(car));
    GarageStore reload;
    CHECK(reload.load(temp.path));
    CHECK(reload.entries().size() == 1);
    if (reload.entries().size() != 1) return;
    const auto& saved = reload.entries().front();
    CHECK(garage_vehicle_matches(saved, car));
    CHECK(saved.captured == snapshot && saved.factory_preset == snapshot.preset);
    CHECK(saved.has_tracker == 0);

    auto other = car;
    other.name = "Second preset";
    other.captured.preset = other.factory_preset = 0xDEAD0011u;
    CHECK(store.put(other));
    car.factory_preset = 0; // Overriding the preset must preserve the original capture.
    CHECK(store.put(car, true));
    CHECK(reload.load(temp.path));
    CHECK(reload.entries().size() == 2);
    if (reload.entries().size() != 2) return;
    CHECK(reload.entries()[0].captured == snapshot && reload.entries()[0].factory_preset == 0);
    CHECK(reload.entries()[1].captured == other.captured);
    CHECK(reload.entries()[1].factory_preset == other.factory_preset);
    CHECK(garage_vehicle_matches(reload.entries()[1], other));

    // A zero preset is valid even with a fitted kit. Never borrow the other entry's preset.
    car.captured = no_preset;
    CHECK(store.put(car, true));
    CHECK(reload.load(temp.path));
    if (reload.entries().size() != 2) { CHECK(false); return; }
    CHECK(garage_vehicle_matches(reload.entries()[0], car));
    CHECK(garage_vehicle_matches(reload.entries()[1], other));

    // The game reports zero even though this unlisted preset was fitted successfully.
    struct Spawn { uint64_t model; uint32_t preset; };
    car.factory_preset = other.factory_preset;
    std::vector<Spawn> known{{car.model_hash, car.factory_preset}};
    CHECK(garage_spawn_preset(car, false, known) == car.factory_preset);
    CHECK(store.put(car, true));
    CHECK(reload.load(temp.path));
    if (reload.entries().empty()) { CHECK(false); return; }
    const auto& restored = reload.entries().front();
    CHECK(restored.captured.preset == 0);
    CHECK(garage_spawn_preset(restored, false, known) == car.factory_preset);
    known = {{car.model_hash + 1, car.factory_preset}, {car.model_hash, car.factory_preset + 1}};
    CHECK(garage_spawn_preset(restored, false, known) == 0);
    known.clear();
    CHECK(garage_spawn_preset(restored, false, known) == 0);
    CHECK(garage_vehicle_matches(restored, car));
    CHECK(garage_spawn_preset(other, false, known) == other.factory_preset);
    car.factory_preset = snapshot.preset;
    CHECK(garage_spawn_preset(car, true, known) == snapshot.preset);
}

void test_garage() {
    test_devils_rope_lookup();
    test_manual_preset_capture();
    TempDirectory temp;
    const auto path = temp.path / "vise-menu-garage.json";
    GarageStore store;
    CHECK(saved_entities::kMaxEntries == 256);
    CHECK(saved_entities::kMaxFileBytes == 8u * 1024u * 1024u);
    CHECK(saved_entities::kMaxJsonNodes == 262144u);
    CHECK(store.limit() == 256);
    CHECK(store.load(temp.path));
    CHECK(store.entries().empty());

    GarageVehicle car;
    car.name = "  Lucia's \"Night\\Shift\"  ";
    car.model_hash = 0xFFEEDDCCBBAA9988ull;
    car.model_name = "comet";
    car.factory_preset = 0xD6B5257Bu;
    car.has_tracker = 0;
    car.roof_state = 2;
    car.primary_paint = 0xFFFFFFFFu;
    car.secondary_paint = 2;
    car.pearlescent_paint = 3;
    car.tertiary_paint = 4;
    car.plate_text = "LUC 421";
    car.plate_type = 2;
    car.plate_style = 5;
    car.mods = {car.primary_paint, 2, 3, 4, 5, 6, 7};
    car.lights = {{0xC6A2C4F2u, true}, {0x3EDD8F5Cu, false}};
    car.handling = {true, 2.7f, 19.125f, 1.84f, -0.75f, -82, -71, -4.25f, 3.25f, 37, 23};
    car.dirt = 0.12345678f;
    car.interior_dirt = 0.54f;
    car.engine_health = 0.77f;
    car.body_health = 0.5f;
    car.tank_health = 0.92f;
    CHECK(store.put(car));
    CHECK(fs::is_regular_file(path));
    CHECK(std::distance(fs::directory_iterator(temp.path), fs::directory_iterator{}) == 1);

    GarageStore loaded;
    CHECK(loaded.load(temp.path));
    CHECK(loaded.entries().size() == 1);
    if (loaded.entries().empty()) return;
    const auto saved = loaded.entries().front();
    CHECK(saved.name == "Lucia's \"Night\\Shift\"");
    CHECK(saved.model_name == car.model_name && saved.model_hash == car.model_hash);
    CHECK(saved.factory_preset == 0xD6B5257Bu);
    CHECK(saved.has_tracker == 0 && saved.roof_state == 2);
    CHECK(saved.primary_paint == car.primary_paint && saved.secondary_paint == car.secondary_paint);
    CHECK(saved.pearlescent_paint == car.pearlescent_paint && saved.tertiary_paint == car.tertiary_paint);
    CHECK(saved.plate_text == car.plate_text && saved.plate_type == car.plate_type && saved.plate_style == car.plate_style);
    CHECK(saved.mods == car.mods);
    CHECK(saved.lights.size() == 2 && saved.lights.front().group == car.lights.front().group &&
          saved.lights.front().on && !saved.lights.back().on);
    CHECK(saved.dirt == car.dirt && saved.interior_dirt == car.interior_dirt);
    CHECK(saved.engine_health == car.engine_health && saved.body_health == car.body_health && saved.tank_health == car.tank_health);
    const auto& t = saved.handling;
    CHECK(t.drift_mode && t.power_mult == car.handling.power_mult && t.top_speed_boost_pct == car.handling.top_speed_boost_pct);
    CHECK(t.brake_strength == car.handling.brake_strength && t.brake_bias == car.handling.brake_bias);
    CHECK(t.front_height_mm == -82 && t.rear_height_mm == -71 && t.front_camber_deg == -4.25f && t.rear_camber_deg == 3.25f);
    CHECK(t.front_track_mm == 37 && t.rear_track_mm == 23);

    const auto pristine = read_file(path);
    CHECK(pristine.find("\"version\": 2") != std::string::npos);
    car.name = "LUCIA'S \"NIGHT\\SHIFT\"";
    CHECK(!loaded.put(car));
    CHECK(read_file(path) == pristine);
    car.dirt = 0.4f;
    CHECK(loaded.put(car, true));
    CHECK(loaded.entries().front().name == saved.name);
    CHECK(loaded.entries().front().dirt == 0.4f);
    auto other = car;
    other.name = "Another Car";
    CHECK(loaded.put(other));
    CHECK(!loaded.rename(saved.name, "another car"));
    CHECK(loaded.rename(saved.name, "Vice Sunset"));
    CHECK(loaded.erase("ANOTHER CAR"));
    CHECK(!loaded.erase("missing"));
    CHECK(store.load(temp.path) && store.entries().size() == 1 && store.entries().front().name == "Vice Sunset");

    const auto current = read_file(path);
    const auto backup = temp.path / "backup.json";
    fs::rename(path, backup);
    fs::create_directory(path);
    CHECK(!store.rename("Vice Sunset", "Blocked"));
    CHECK(store.entries().front().name == "Vice Sunset");
    fs::remove(path);
    fs::rename(backup, path);
    CHECK(read_file(path) == current);

    const std::string_view bad_json[] = {
        "{\"version\":1,\"vehicles\":[", "{\"version\":1,\"vehicles\":[{}]}",
        "{\"version\":1,\"vehicles\":[],}", "{\"version\":1,\"vehicles\":[]} garbage",
        "{\"version\":1,\"version\":1,\"vehicles\":[]}", "{\"version\":0,\"vehicles\":[]}",
        "{\"version\":3,\"vehicles\":[]}",
        "{\"version\":01,\"vehicles\":[]}", "{\"version\":1,\"vehicles\":[{\"name\":\"bad\\q\"}]}"
    };
    for (const auto raw : bad_json) {
        write_file(path, raw);
        CHECK(!store.load(temp.path));
        CHECK(store.entries().size() == 1 && store.entries().front().name == "Vice Sunset");
        CHECK(!store.put(other));
        CHECK(read_file(path) == raw);
    }
    write_file(path, std::string(saved_entities::kMaxFileBytes + 1, ' '));
    CHECK(!store.load(temp.path));
    write_file(path, current);
    CHECK(store.load(temp.path));
    CHECK(store.erase("Vice Sunset"));
    CHECK(loaded.load(temp.path) && loaded.entries().empty());
    test_garage_capacity();
}

bool approx(float a, float b) { return std::abs(a - b) < 0.0001f; }

void test_prop_set_cap() {
    TempDirectory temp;
    const auto path = temp.path / "vise-menu-propsets.json";
    PropSetStore store;
    CHECK(store.load(temp.path));
    CHECK(kMaxPropSets == 64);
    CHECK(store.limit() == 64);
    for (std::size_t i = 0; i < kMaxPropSets; ++i) {
        PropSet set;
        set.name = "Layout " + std::to_string(i);
        set.anchor = {100.0f, 200.0f, 30.0f};
        set.heading = 0.25f;
        set.props.push_back(
            {0x1000000000000001ull, "prop_cone", {100.0f, 200.0f, 30.0f}, {0.0f, 0.0f, 0.0f}, true, false, true});
        CHECK(store.put(set));
    }
    CHECK(store.entries().size() == 64);
    PropSetStore loaded;
    CHECK(loaded.load(temp.path));
    CHECK(loaded.limit() == kMaxPropSets);
    CHECK(loaded.entries().size() == 64);
    if (loaded.entries().size() == 64) {
        CHECK(loaded.entries().front().name == "Layout 0");
        CHECK(loaded.entries().back().name == "Layout 63");
        CHECK(loaded.entries().front().props.size() == 1);
    }

    PropSet extra;
    extra.name = "Layout overflow";
    extra.anchor = {100.0f, 200.0f, 30.0f};
    extra.heading = 0.25f;
    extra.props.push_back(
        {0x1000000000000001ull, "prop_cone", {100.0f, 200.0f, 30.0f}, {0.0f, 0.0f, 0.0f}, true, false, true});
    const auto full = read_file(path);
    CHECK(!store.put(extra));
    CHECK(store.entries().size() == 64);
    CHECK(read_file(path) == full);

    auto replaced = store.entries().front();
    replaced.heading = 1.0f;
    CHECK(store.put(replaced, true));
    CHECK(store.entries().size() == 64);
    CHECK(store.entries().front().heading == 1.0f);
    CHECK(store.entries().front().name == "Layout 0");
}

void test_prop_sets() {
    TempDirectory temp;
    const auto path = temp.path / "vise-menu-propsets.json";
    PropSetStore store;
    CHECK(store.limit() == kMaxPropSets);
    CHECK(store.load(temp.path));
    PropSet set;
    set.name = "Docks \"Night Layout\"";
    set.anchor = {100, 200, 30};
    set.heading = std::numbers::pi_v<float> / 2;
    set.props = {
        {0xFFFFFFFFFFFFFFFFull, "prop_cone", {102, 202, 33}, {0.5f, -0.25f, 0.3f}, true, false, false},
        {0x9987550000000001ull, "prop_chair", {99, 197, 29}, {-0.4f, 0.9f, -0.2f}, false, true, true},
    };
    CHECK(store.put(set));
    CHECK(!store.put(set));
    PropSetStore loaded;
    CHECK(loaded.load(temp.path));
    CHECK(loaded.entries().size() == 1);
    if (loaded.entries().empty()) return;
    const auto& original = loaded.entries().front();
    CHECK(original.name == set.name && original.heading == set.heading);
    CHECK(original.anchor.x == 100 && original.anchor.y == 200 && original.anchor.z == 30);
    CHECK(original.props.size() == 2);
    if (original.props.size() != 2) return;
    for (std::size_t i = 0; i < set.props.size(); ++i) {
        const auto& want = set.props[i];
        const auto& got = original.props[i];
        CHECK(got.model_hash == want.model_hash && got.model_name == want.model_name);
        CHECK(got.position.x == want.position.x && got.position.y == want.position.y && got.position.z == want.position.z);
        CHECK(got.rotation.x == want.rotation.x && got.rotation.y == want.rotation.y && got.rotation.z == want.rotation.z);
        CHECK(got.frozen == want.frozen && got.dynamic == want.dynamic && got.collision == want.collision);
    }

    const auto first = relative_prop_placement(original.props[0], original, {10, 20, 1}, 0.0f);
    const auto second = relative_prop_placement(original.props[1], original, {10, 20, 1}, 0.0f);
    CHECK(approx(first.position.x, 12) && approx(first.position.y, 18) && approx(first.position.z, 4));
    CHECK(approx(second.position.x, 7) && approx(second.position.y, 21) && approx(second.position.z, 0));
    CHECK(first.rotation.x == 0.5f && first.rotation.y == -0.25f);
    CHECK(approx(first.rotation.z, 0.3f - set.heading));
    CHECK(first.frozen && !first.dynamic && !first.collision && first.model_hash == set.props[0].model_hash);

    const auto pristine = read_file(path);
    auto invalid = set;
    invalid.name = "Invalid";
    invalid.props.front().rotation.z = std::numeric_limits<float>::infinity();
    CHECK(!loaded.put(invalid));
    CHECK(read_file(path) == pristine);
    write_file(path, pristine.substr(0, pristine.size() / 2));
    CHECK(!loaded.load(temp.path));
    CHECK(!loaded.erase(set.name));
    CHECK(loaded.entries().size() == 1);
    write_file(path, pristine);
    CHECK(loaded.load(temp.path));
    CHECK(loaded.erase(set.name));
    CHECK(store.load(temp.path) && store.entries().empty());
    test_prop_set_cap();
}

void test_weapon_catalog() {
    CHECK(kWeaponCatalog.size() >= 117);
    std::set<uint32_t> hashes;
    std::set<std::string_view> categories;
    for (const auto& category : kWeaponCategories) {
        CHECK(categories.insert(category.id).second);
        CHECK(weapon_count_in_category(category.id) > 0);
    }
    for (const auto& entry : kWeaponCatalog) {
        CHECK(entry.key != 0 && hashes.insert(entry.key).second);
        CHECK(!std::string_view(entry.display).empty() && entry.default_ammo > 0);
        CHECK(categories.contains(entry.category));
    }
    for (const auto key : {0x7F0243FEu, 0xE33BF980u, 0xA13BCF8Eu, 0x5DDF8E20u, 0x3BB4EDF6u,
                           0x573FE73Au, 0x2ADA4BA0u, 0x57DF654Fu, 0xCD41EFD4u, 0xA120AF7Bu, 0x535741A4u}) {
        CHECK(hashes.contains(key));
    }
}

} // namespace

int main(int argc, char** argv) {
    if (argc != 2) return 2;
    const std::string_view test = argv[1];
    if (test == "garage") test_garage();
    else if (test == "prop_sets") test_prop_sets();
    else if (test == "weapon_catalog") test_weapon_catalog();
    else return 2;
    return failures == 0 ? 0 : 1;
}
