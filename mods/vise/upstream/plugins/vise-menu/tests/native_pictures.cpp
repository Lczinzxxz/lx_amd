#include "preview_cache.hpp"
#include "extra_catalog_data.hpp"
#include "preview_data.hpp"
#include "preview_paths.hpp"
#include "vehicle_catalog.hpp"
#include "ped_catalog_data.hpp"
#include "wardrobe_catalog_data.hpp"
#include "weapon_catalog.hpp"
#include "ttpf.h"
#include <algorithm>
#include <cstdlib>
#include <string_view>
#include <cstdio>
#include <set>
#include <iterator>

// Keep the checks active in Release, including calls that exercise the reader.
#define CHECK(expr)                                                                                            \
    do {                                                                                                       \
        if (!(expr)) {                                                                                         \
            std::fprintf(stderr, "line %d: %s\n", __LINE__, #expr);                                            \
            std::exit(EXIT_FAILURE);                                                                           \
        }                                                                                                      \
    } while (false)

using namespace vise_menu;
namespace pic = vise_menu::art;
std::set<uint64_t> decoded;
template <size_t N> void verify(const pic::Key (&table)[N], bool read_store) {
    uint64_t last = 0;
    for (auto entry : table) {
        CHECK(entry.id > last && entry.texture && pic::lookup(table, entry.id) == entry.texture);
        last = entry.id;
        if (!decoded.insert(entry.texture).second || !read_store)
            continue;
        ttpf::Picture img;
        std::string why;
        if (!ttpf::decode(entry.texture, &img, 1, &why)) {
            std::printf("Fail %llx %s\n", entry.texture, why.c_str());
            std::abort();
        }
        CHECK(img.width <= 512 && img.height <= 256 && img.width > 0 && img.height > 0);
        CHECK(std::any_of(img.bgra.begin(), img.bgra.end(), [](auto c) { return (c >> 24) > 0; }));
    }
}
int main(int argc, char** argv) {
    const bool read_store = argc == 2 && std::string_view(argv[1]) == "--check-store";
    CHECK(argc == 1 || read_store);
    int vc = 0, va = 0, an = 0, inv = 0, cl = 0;
    for (const auto& e : kVehicleCatalog) {
        auto h = natives::model_hash64(e.model);
        CHECK(h == e.expected_mm3_lo64);
        vc += pic::vehicle(h).key != 0;
    }
    for (const auto& e : kVehicleVariants) {
        const auto p = pic::vehicle(natives::model_hash64(e.model), true);
        CHECK(p.badge);
        va += p.key != 0;
    }
    for (const auto& e : ped_catalog::kPedCatalog) {
        if (e.category_idx == 4) {
            CHECK(e.display_name && *e.display_name);
            CHECK(natives::model_hash64(e.name) == e.model_hash64);
            an += pic::animal(e.model_hash64).key != 0;
        } else
            CHECK(!pic::animal(e.model_hash64).key);
    }
    for (const auto& e : kWeaponCatalog)
        inv += pic::inventory_icon(e.key).key != 0;
    for (const auto& e : wardrobe_catalog::kWardrobeItems)
        cl += pic::clothing(e.item_hash).key != 0;
    printf("vehicles %d/329 + %d/80, animals %d/305, inventory %d/117, wardrobe %d/6311\n", vc, va, an, inv,
           cl);
    CHECK(vc == 279 && va == 80 && an == 270 && inv == 113 && cl == 1191);
    CHECK(!pic::vehicle(natives::model_hash64("wheelchair")).key);
    CHECK(pic::vehicle(natives::model_hash64("inflatableflamingo")).key ==
          ttpf::name64("GRID_SML_L_VEH_FLAMINGO"));
    CHECK(pic::object(natives::model_hash64("prop_am_basketball_01a")).key);
    std::set<uint64_t> ids;
    size_t pictured = 0, offset = 0;
    for (const auto& group : extra_catalog::groups) {
        CHECK(group.first == offset && group.count);
        offset += group.count;
    }
    CHECK(offset == std::size(extra_catalog::props));
    for (const auto& prop : extra_catalog::props) {
        CHECK(ids.insert(prop.hash).second && natives::model_hash64(prop.model) == prop.hash);
        if (pic::object(prop.hash).key)
            ++pictured;
    }
    CHECK(pictured == 26 && pictured == std::size(extra_catalog::pictured));
    for (const auto& variant : extra_catalog::variants)
        CHECK(pic::inventory_icon(variant.base).key);
    printf("props %zu/%zu, variants %zu with base art\n", pictured, ids.size(),
           std::size(extra_catalog::variants));
    if (read_store) {
        const auto dir = pic::env(L"VISE_GAME_DIR");
        CHECK(!dir.empty());
        const auto file = pic::under(dir);
        CHECK(!file.empty() && pic::storePath({}) == file);
        std::string why;
        CHECK(ttpf::open(file, &why));
    }
    verify(pic::cars, read_store);
    verify(pic::animals, read_store);
    verify(pic::props, read_store);
    verify(pic::inventory, read_store);
    verify(pic::styles, read_store);
    verify(pic::tattoos, read_store);
    verify(pic::categoryIcons, read_store);
    if (!read_store) {
        // The override prevents fallback to any actual game or launcher directory.
        CHECK(SetEnvironmentVariableW(L"VISE_GAME_DIR", L"VISE_INVALID_PATH?"));
        CHECK(pic::storePath({}).empty());
        {
            pic::PreviewCache empty;
            CHECK(!empty.get(pic::vehicle(pic::cars[0].id)));
        }
        CHECK(!ttpf::isOpen());
        std::printf("PASS offline picture mappings and missing store\n");
        return 0;
    }
    printf("decoded %zu distinct textures\n", decoded.size());
    ttpf::close();
    {
        pic::PreviewCache cache;
        CHECK(!cache.get({}));
        for (auto c : pic::cars) {
            const auto current = cache.get(pic::vehicle(c.id));
            CHECK(!current || current->source.key == c.texture);
        }
        for (auto c : {pic::vehicle(natives::model_hash64("emerus")),
                       pic::animal(natives::model_hash64("crr_alligator_american_m_02")),
                       pic::clothing(static_cast<uint32_t>(pic::tattoos[0].id)),
                       pic::object(natives::model_hash64("prop_am_basketball_01a"))}) {
            std::shared_ptr<const pic::Frame> frame;
            for (int j = 0; j < 2000 && !frame; ++j) {
                frame = cache.get(c);
                if (!frame)
                    Sleep(1);
            }
            CHECK(frame && frame->source.key == c.key && frame->rgba.size() == 512 * 256);
            CHECK(frame == cache.get(c));
            CHECK(std::all_of(frame->rgba.begin(), frame->rgba.end(), [](auto p) { return p >> 24 == 255; }));
        }
    }
    CHECK(!ttpf::isOpen());
    printf("PASS cache, fast scrolling, missing models and shutdown\n");
}
