#pragma once

#include "natives.hpp"
#include "object_ped_catalog.hpp"
#include "vehicle_favorites.hpp"

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>

namespace vise_menu {

struct VehicleCategoryInfo {
    const char* id;
    const char* label;
    const char* subtitle;
    const char* description;
    size_t count;
};

struct VehicleVariant {
    const char* model;
    const char* display;
    const char* category;
    uint32_t preset_hash;
};

struct VehicleEntry {
    const char* model;
    const char* display;
    const char* category;
    uint64_t expected_mm3_lo64;
    bool binary_verified;
};

inline constexpr std::array<VehicleCategoryInfo, 25> kVehicleCategories = {{
    {"veh_cat_super", "Super", "SUPER", "Verified supercars.", 8u},
    {"veh_cat_sports", "Sports", "SPORTS", "Verified sports cars.", 30u},
    {"veh_cat_sports_classics", "Sports Classics", "SPORTS CLASSICS", "Verified classic sports cars.", 9u},
    {"veh_cat_muscle", "Muscle", "MUSCLE", "Verified muscle cars.", 28u},
    {"veh_cat_coupes", "Coupes", "COUPES", "Verified coupes.", 4u},
    {"veh_cat_sedans", "Sedans", "SEDANS", "Verified sedans.", 16u},
    {"veh_cat_compacts", "Compacts", "COMPACTS", "Verified compact cars.", 6u},
    {"veh_cat_suvs", "SUVs", "SUVS", "Verified SUVs.", 21u},
    {"veh_cat_offroad", "Off-Road", "OFF-ROAD", "Verified off-road vehicles and 4x4s.", 19u},
    {"veh_cat_pickups", "Pickups & Trucks", "PICKUPS & TRUCKS", "Verified pickup trucks and work rigs.", 19u},
    {"veh_cat_vans", "Vans", "VANS", "Verified vans and campers.", 9u},
    {"veh_cat_motorcycles", "Motorcycles", "MOTORCYCLES", "Verified motorcycles and dirt bikes.", 18u},
    {"veh_cat_bicycles", "Bicycles & Mobility", "BICYCLES & MOBILITY", "Verified bicycles, e-bikes, and mobility scooters.", 10u},
    {"veh_cat_boats", "Boats & Watercraft", "BOATS & WATERCRAFT", "Verified boats, airboats, kayaks, and watercraft.", 31u},
    {"veh_cat_helicopters", "Helicopters", "HELICOPTERS", "Verified helicopters.", 8u},
    {"veh_cat_planes", "Planes", "PLANES", "Verified airplanes and jets.", 11u},
    {"veh_cat_emergency", "Police & Emergency", "POLICE & EMERGENCY", "Police, emergency and coast guard vehicles.", 6u},
    {"veh_cat_military", "Military", "MILITARY", "Verified military armor and combat aircraft.", 6u},
    {"veh_cat_commercial", "Commercial", "COMMERCIAL", "Verified commercial haulers and cargo trucks.", 8u},
    {"veh_cat_industrial", "Industrial", "INDUSTRIAL", "Verified heavy industrial and construction equipment.", 8u},
    {"veh_cat_service", "Service & Buses", "SERVICE & BUSES", "Buses, shuttles, taxis and other service vehicles.", 5u},
    {"veh_cat_utility", "Utility", "UTILITY", "Verified farm, airport, and utility vehicles.", 11u},
    {"veh_cat_trailers", "Trailers", "TRAILERS", "Verified cargo, boat, and specialized trailers.", 28u},
    {"veh_cat_trains", "Trains", "TRAINS", "Verified locomotives, metrotrains, and rail cars.", 8u},
    {"veh_cat_variants", "Damage Variants", "DAMAGE VARIANTS", "Verified damaged and fragment vehicle variants.", 2u},
}};

// Complete verified VI 1.0.2.1 vehicle catalog (329 vehicles across 25 categories)
// sourced directly from docs/re-deep/scarlett-1.0.2.1-assets.json.
inline constexpr std::array<VehicleEntry, 329> kVehicleCatalog = {{
    // Super (8)
    {"emerus", "Progen Emerus", "veh_cat_super", 0x9132B1FA6B156C7CULL, false},
    {"furia", "Piccia Furia", "veh_cat_super", 0x53A3F4AE497E0C3BULL, false},
    {"italirsx", "Grotti Itali RSX", "veh_cat_super", 0xFC18EF4CCE88602DULL, false},
    {"ragno", "Taci Ragno", "veh_cat_super", 0x5CC62112F58B4E42ULL, false},
    {"tempesta", "Pegassi Tempesta", "veh_cat_super", 0xC5DFEB180225A12AULL, false},
    {"thrax", "Truffade Thrax", "veh_cat_super", 0x98616824B640027AULL, false},
    {"vitello", "Pegassi Vitello", "veh_cat_super", 0xB6D4DCD1E5ACCBE0ULL, false},
    {"zorrusso", "Granforma Zorrusso", "veh_cat_super", 0xE2DB600C92AC9F01ULL, false},
    // Sports (30)
    {"akane", "Declasse Akane", "veh_cat_sports", 0x81C17FD1616D25F4ULL, true},
    {"animus", "Obey Animus", "veh_cat_sports", 0xDA58F0E6EFC40711ULL, false},
    {"banshee", "Bravado Banshee", "veh_cat_sports", 0x4892BE1F9E76DE37ULL, false},
    {"carbonizzare", "Grotti Carbonizzare", "veh_cat_sports", 0xAB50F48174204E80ULL, false},
    {"chavosxs", "Dinka Chavos XS", "veh_cat_sports", 0x08B52B6B0C6D8F2CULL, false},
    {"comet7", "Pfister Comet S2", "veh_cat_sports", 0xF061C09618DF81F2ULL, false},
    {"coquette", "Invetero Coquette", "veh_cat_sports", 0xEAAF21F38026627DULL, false},
    {"coquette4", "Invetero Coquette D10", "veh_cat_sports", 0x96F79E5E3405B7E9ULL, false},
    {"cypher", "Ubermacht Cypher", "veh_cat_sports", 0x321B763D05866BADULL, false},
    {"drafter", "Obey 8F Drafter", "veh_cat_sports", 0x23C17EE8ED35894AULL, false},
    {"elegy", "'90 Annis Elegy", "veh_cat_sports", 0xD3A19CECE719C563ULL, false},
    {"fr36", "Fathom FR36", "veh_cat_sports", 0xD8AD81C94214C243ULL, false},
    {"futo", "'85 Karin Futo", "veh_cat_sports", 0x4C4015FEB328AF2CULL, false},
    {"grouse", "'92 Willard Grouse", "veh_cat_sports", 0xD9B8ECE077B55D68ULL, false},
    {"growler", "Pfister Growler", "veh_cat_sports", 0x45F41128D3E3CCE2ULL, false},
    {"jugular", "Ocelot Jugular", "veh_cat_sports", 0x910B1F8191B0BE04ULL, false},
    {"neon", "Pfister Neon", "veh_cat_sports", 0xE37CF089BDAFE9F0ULL, false},
    {"paragon", "Ascot Paragon", "veh_cat_sports", 0xD97CB42A0C5CC67DULL, false},
    {"penumbra", "Maibatsu Penumbra", "veh_cat_sports", 0xF213540D1A44A7F7ULL, false},
    {"penumbraff", "'97 Maibatsu Penumbra FF", "veh_cat_sports", 0xAB82B7E169E2278EULL, false},
    {"raiden", "Coil Raiden", "veh_cat_sports", 0xF2126B1FE8E6E83CULL, false},
    {"schafter3", "Benefactor Schafter V12", "veh_cat_sports", 0x503D4B6178ED53FFULL, false},
    {"schafters", "Benefactor Schafter S", "veh_cat_sports", 0xFC18BB001EEEAB2FULL, false},
    {"spritz", "Benefactor Spritz", "veh_cat_sports", 0xCECE28CC3ED61D3EULL, false},
    {"sugoi", "Dinka Sugoi", "veh_cat_sports", 0x370BE17E0B6B7ED5ULL, false},
    {"sultan", "Emperor Sultan", "veh_cat_sports", 0x17E47FD641C94862ULL, false},
    {"tailgater2", "Obey Tailgater S", "veh_cat_sports", 0x973E6181F0D879DDULL, false},
    {"vectre", "Emperor Vectre", "veh_cat_sports", 0xCAD62DB35E82D608ULL, false},
    {"vstr", "Albany V-STR", "veh_cat_sports", 0xFD47A5EC186F2E11ULL, false},
    {"wymankitcar", "Reynolds Kit Car", "veh_cat_sports", 0x4D7D198C1208432DULL, false},
    // Sports Classics (9)
    {"blista2", "'85 Dinka Blista", "veh_cat_sports_classics", 0x2C2AED8CDC208C27ULL, false},
    {"cheetah2", "'95 Grotti Cheetah", "veh_cat_sports_classics", 0xA7F6AF9F0637077CULL, false},
    {"cometretro", "'88 Pfister Comet", "veh_cat_sports_classics", 0xD13C87879EDBAE35ULL, false},
    {"coquette2", "'64 Invetero Coquette", "veh_cat_sports_classics", 0xD71B36A1BD18A62CULL, false},
    {"infernus2", "'96 Pegassi Infernus", "veh_cat_sports_classics", 0x541613F9417C82BAULL, false},
    {"mambagt", "'64 Declasse Mamba GT", "veh_cat_sports_classics", 0x7BC49229355A3150ULL, false},
    {"sentinelclassic2", "'85 Ubermacht Sentinel", "veh_cat_sports_classics", 0x4956E53AFB9AE09AULL, false},
    {"sungrazer", "'61 Sirius Sungrazer", "veh_cat_sports_classics", 0x4491DD0C59FF2889ULL, false},
    {"transgressor", "'67 Transgressor", "veh_cat_sports_classics", 0x72439F02BA1A9AC3ULL, false},
    // Muscle (28)
    {"bogan", "Bravado Bogan", "veh_cat_muscle", 0xF2AE22B4FF884488ULL, false},
    {"buccaneer", "'65 Albany Buccaneer", "veh_cat_muscle", 0x5E9E7A5F19DC7A1AULL, false},
    {"buffalo", "'07 Bravado Buffalo", "veh_cat_muscle", 0x4A107770FE63D53AULL, false},
    {"buffalo6", "'19 Bravado Buffalo", "veh_cat_muscle", 0x006FB8715D528CAEULL, false},
    {"chino", "'65 Dundreary Chino", "veh_cat_muscle", 0x6B51DDE796318472ULL, false},
    {"devanity", "'59 Albany Devanity", "veh_cat_muscle", 0xE0E74980BEB45423ULL, false},
    {"deviant", "'72 Schyster Deviant", "veh_cat_muscle", 0xA6476A758597B199ULL, false},
    {"dominator", "Vapid Dominator", "veh_cat_muscle", 0x01A1AE9AB2380F78ULL, false},
    {"dominator7", "Vapid Dominator ASP", "veh_cat_muscle", 0xC9B18CF6B7CCF553ULL, false},
    {"dominator9", "Vapid Dominator GT", "veh_cat_muscle", 0x72D7BF7ED381CA0CULL, false},
    {"dominatorclassic", "'65 Vapid Dominator", "veh_cat_muscle", 0x5C47104599AA0B25ULL, false},
    {"gauntlet4", "Bravado Gauntlet Hellfire", "veh_cat_muscle", 0x1E4C5B339626C217ULL, false},
    {"gauntlet5", "'69 Bravado Gauntlet Custom", "veh_cat_muscle", 0x89A0FB6C8537830EULL, false},
    {"hermes", "'50 Albany Hermes", "veh_cat_muscle", 0xD15B07BA93B816BDULL, false},
    {"hustler", "'32 Vapid Hustler", "veh_cat_muscle", 0x2F81C06CC0A606B0ULL, false},
    {"impaler5", "'95 Declasse Impaler SZ", "veh_cat_muscle", 0xA8F68CE7E46E0D83ULL, false},
    {"impaler6", "'80 Declasse Impaler", "veh_cat_muscle", 0x263BED25BE0A4AFAULL, false},
    {"manana", "'77 Albany Manana", "veh_cat_muscle", 0x3FF96578A9E94CCEULL, false},
    {"phoenix", "'77 Imponte Phoenix", "veh_cat_muscle", 0x7D409A35DAD5745BULL, false},
    {"picador", "'72 Declasse Picador", "veh_cat_muscle", 0x0BF60E4074345147ULL, true},
    {"ruiner", "'82 Imponte Ruiner", "veh_cat_muscle", 0xFD7543F31248CA3AULL, false},
    {"slamvan", "'56 Vapid Slamvan", "veh_cat_muscle", 0xC5101D817A676095ULL, false},
    {"stallion", "'68 Classique Stallion", "veh_cat_muscle", 0x48AE8B3AD2BCF538ULL, false},
    {"stanier55", "'55 Vapid Stanier", "veh_cat_muscle", 0xE5735C4129014981ULL, false},
    {"tulip", "'72 Declasse Tulip", "veh_cat_muscle", 0x3D45E1E69EC09232ULL, false},
    {"tulip2", "'78 Declasse Tulip M-100", "veh_cat_muscle", 0x606B327520962239ULL, false},
    {"vamos", "'74 Declasse Vamos", "veh_cat_muscle", 0x4D2A4F546914F0A4ULL, false},
    {"vigero3", "Declasse Vigero ZX Convertible", "veh_cat_muscle", 0x30034415462A23E1ULL, false},
    // Coupes (4)
    {"pmp700", "Schyster PMP 700", "veh_cat_coupes", 0x3907B800D6180FB1ULL, false},
    {"shifter", "Vapid Shifter", "veh_cat_coupes", 0x72B512241F9BB986ULL, false},
    {"windsor2", "Buckingham Windsor Drop", "veh_cat_coupes", 0xE35F4C932B2E9C3FULL, false},
    {"zion2", "Ubermacht APOC", "veh_cat_coupes", 0x460AE9E4BC7992D1ULL, false},
    // Sedans (16)
    {"arcturus", "'93 Dundreary Arcturus", "veh_cat_sedans", 0x6CA96923A869BA29ULL, false},
    {"asterope2", "Karin Asterope GZ", "veh_cat_sedans", 0x3E06C57806FDECD2ULL, false},
    {"clarion", "Clarion", "veh_cat_sedans", 0xE8C66FF6F335D9C2ULL, false},
    {"emperor", "'85 Albany Emperor", "veh_cat_sedans", 0x8DB3B5E206EACA67ULL, false},
    {"feroci", "'98 Karin Feroci", "veh_cat_sedans", 0x096412BE222F408BULL, false},
    {"intruder", "Karin Intruder", "veh_cat_sedans", 0xF859BABFBA9680C7ULL, false},
    {"lasso", "'90 Willard Lasso", "veh_cat_sedans", 0xEBFC100021CE01E2ULL, false},
    {"meritlx", "'20 Declasse Impaler", "veh_cat_sedans", 0xD955DFF62D34D472ULL, false},
    {"moocher", "'83 Willard Moocher", "veh_cat_sedans", 0x071F190F26C024CCULL, true},
    {"parkland", "'71 Declasse Parkland", "veh_cat_sedans", 0xB0BE6E84D970FC62ULL, false},
    {"primo", "Albany Primo", "veh_cat_sedans", 0x334A71C4C0F2E29EULL, false},
    {"stanier", "'98 Vapid Stanier", "veh_cat_sedans", 0x72373068D9E0599EULL, false},
    {"stanierg2", "Vapid Stanier G2", "veh_cat_sedans", 0xBF0A70C52349C98FULL, true},
    {"trotter", "'95 Willard Trotter", "veh_cat_sedans", 0x2559BA9E0E35B891ULL, false},
    {"willard", "Transient", "veh_cat_sedans", 0xB30F87FE30CA5AC0ULL, false},
    {"woodland", "'85 Schyster Woodland", "veh_cat_sedans", 0x78BDE0055076A5DEULL, false},
    // Compacts (6)
    {"aphid", "Bravado Aphid", "veh_cat_compacts", 0x64C00B97DCD65192ULL, false},
    {"greta", "BF Greta", "veh_cat_compacts", 0x1A57DBC37E9F7092ULL, false},
    {"iota", "Maibatsu Iota", "veh_cat_compacts", 0x585D8E38D55ED8B4ULL, false},
    {"lowline", "Vapid Lowline", "veh_cat_compacts", 0xE72C86983FEF4C16ULL, false},
    {"tao", "Nagasaki Tao", "veh_cat_compacts", 0xFA7E8F53297907DCULL, false},
    {"vivanite", "Karin Vivanite", "veh_cat_compacts", 0xBCAF15C845737BDDULL, false},
    // SUVs (21)
    {"aleutian", "Vapid Aleutian", "veh_cat_suvs", 0x96CED66C211414EDULL, false},
    {"allander", "Karin Allander", "veh_cat_suvs", 0xF6A2671DB763F034ULL, false},
    {"astron", "Pfister Astron", "veh_cat_suvs", 0x233129AD7F008CCFULL, false},
    {"baller2", "Gallivanter Baller", "veh_cat_suvs", 0xAC66DA55BED1EB5FULL, false},
    {"baller8", "Gallivanter Baller ST-D", "veh_cat_suvs", 0x40992EE4E6B8203DULL, false},
    {"cavalcade3", "Albany Cavalcade XL", "veh_cat_suvs", 0xE10EC77986103679ULL, false},
    {"dorado", "Bravado Dorado", "veh_cat_suvs", 0x109C27150483CB0FULL, false},
    {"dubsta", "Benefactor Dubsta", "veh_cat_suvs", 0x2E0B7176D1978A5CULL, false},
    {"granger", "Declasse Granger", "veh_cat_suvs", 0x1226EFAFEE3CCE80ULL, false},
    {"granger3600lx", "Declasse Granger 3600LX", "veh_cat_suvs", 0xEAA63C6E490A96D5ULL, false},
    {"gresleyxt", "Bravado Gresley XT", "veh_cat_suvs", 0x879E06ECBD2569E2ULL, false},
    {"jubilee", "Buckingham Jubilee", "veh_cat_suvs", 0xDFEDAFE6AF0544CAULL, false},
    {"landstalker2", "Dundreary Landstalker XL", "veh_cat_suvs", 0x0969E976D376E60BULL, false},
    {"mesa", "Canis Mesa", "veh_cat_suvs", 0xBFB1B6CF400D352AULL, false},
    {"montagne", "Vapid Montagne", "veh_cat_suvs", 0xAB8A9425D879B1C4ULL, false},
    {"montagnexl", "Vapid Montagne XL", "veh_cat_suvs", 0xA50F1E0137DD851FULL, false},
    {"patriot3", "'92 Mammoth Patriot", "veh_cat_suvs", 0x4F973E5E23201EB3ULL, false},
    {"reblagts", "Ubermacht Rebla GTS", "veh_cat_suvs", 0x98DF87F7F6F8963DULL, false},
    {"schutzen", "Benefactor Schutzen", "veh_cat_suvs", 0x2334AD44ED971FF4ULL, false},
    {"toros", "Pegassi Toros", "veh_cat_suvs", 0xA01897A6CC17886AULL, false},
    {"xls", "Benefactor XLS", "veh_cat_suvs", 0x4BAA0F622BBAB2ADULL, false},
    // Off-Road (19)
    {"bandito", "'77 BF Bandito", "veh_cat_offroad", 0xAE4C6DB4025AB2FEULL, false},
    {"bfinjection4", "'73 Injection", "veh_cat_offroad", 0xE1548070616D0EAAULL, false},
    {"blast", "Mer-Can Blast", "veh_cat_offroad", 0xFDA9BEA1D416F987ULL, true},
    {"blazer4", "Nagasaki Street Blazer", "veh_cat_offroad", 0xF72D33977C9E3BBBULL, false},
    {"crawler", "'82 Canis Crawler", "veh_cat_offroad", 0xAEBBE86DFF3FAC68ULL, false},
    {"dominatorbuggy", "'67 Dominator Buggy", "veh_cat_offroad", 0x10B562DEC1E138AAULL, false},
    {"dzy200", "DZY 200", "veh_cat_offroad", 0xA63BAA8E11CBBCFFULL, false},
    {"dzy80", "DZY 80", "veh_cat_offroad", 0x82626DC593D0A997ULL, true},
    {"hellion", "'95 Annis Hellion", "veh_cat_offroad", 0xFDF0D712CD97F52CULL, false},
    {"kamacho", "Canis Kamacho", "veh_cat_offroad", 0x42DC813EB4C33611ULL, true},
    {"marshall", "Vapid Marshall", "veh_cat_offroad", 0x218ED6596DF2B209ULL, false},
    {"outlaw", "Mer-Can Outlaw", "veh_cat_offroad", 0x047F7E807B407545ULL, false},
    {"rancher", "'86 Declasse Rancher", "veh_cat_offroad", 0xFDC2384703533C75ULL, true},
    {"rebel", "'84 Karin Rebel", "veh_cat_offroad", 0xE6D023B848F1A02CULL, true},
    {"riata", "Vapid Riata", "veh_cat_offroad", 0x1798B68C10F9C5D6ULL, true},
    {"riataclassic", "'70 Vapid Riata", "veh_cat_offroad", 0xFD9FB6022CD2E727ULL, false},
    {"swamp", "Bravado Swamp Blaster", "veh_cat_offroad", 0x1064EA864C37F874ULL, true},
    {"verus", "Dinka Verus", "veh_cat_offroad", 0x4B82320CC5293143ULL, false},
    {"wastelander", "HVY Wastelander", "veh_cat_offroad", 0x37BBC46694970469ULL, false},
    // Pickups & Trucks (19)
    {"bison", "Bravado Bison", "veh_cat_pickups", 0x81BDC927EE9C8D03ULL, true},
    {"bison1800", "Bravado Bison 1800", "veh_cat_pickups", 0x090032E09079F6FEULL, true},
    {"bison3800", "Bravado Bison 3800", "veh_cat_pickups", 0x8F3AF4A6D6096AE5ULL, true},
    {"bison4", "'95 Bravado Bison", "veh_cat_pickups", 0x6034E585C058FD02ULL, false},
    {"bison900", "'95 Bravado Bison 900", "veh_cat_pickups", 0x9F29DF31FB88898FULL, true},
    {"bobcatxl", "'84 Declasse Bobcat XL", "veh_cat_pickups", 0x5003005B5D442414ULL, true},
    {"caracara4x4", "Vapid Caracara 4x4", "veh_cat_pickups", 0x72FF33CB56CBAFCBULL, true},
    {"contender", "Karin Contender", "veh_cat_pickups", 0xDEAC79748CD8CB2CULL, true},
    {"declasse500", "'55 Declasse Bobcat 500", "veh_cat_pickups", 0xB9B9435DF4F32CE5ULL, false},
    {"ganado", "'70 Vapid Ganado", "veh_cat_pickups", 0x65A46D35B8A9CFADULL, true},
    {"guardiantx2", "Vapid Guardian TX2", "veh_cat_pickups", 0xA3BA78A119B73731ULL, false},
    {"montagnepu", "Vapid Montagne Pickup", "veh_cat_pickups", 0xF8725D4D916C3935ULL, true},
    {"reclaimer", "Vapid Reclaimer", "veh_cat_pickups", 0x2C53994D504CB073ULL, true},
    {"reclaimerclassic", "'70 Vapid Reclaimer", "veh_cat_pickups", 0x272CFEA2B47C0A26ULL, true},
    {"sandking_4dr", "Vapid Sandking XL", "veh_cat_pickups", 0x5414B212485DF7C9ULL, true},
    {"sandkingxt", "Vapid Sandking XT", "veh_cat_pickups", 0x0BC314DB3E5FF14FULL, true},
    {"walton", "'81 Declasse Walton", "veh_cat_pickups", 0xB74B3DC9EF39491EULL, true},
    {"yosemite", "'67 Declasse Yosemite", "veh_cat_pickups", 0x3A3B70BC9FAEDEE9ULL, true},
    {"yosemite1500", "Declasse Yosemite 1500", "veh_cat_pickups", 0x896C98E9E590C2EBULL, true},
    // Vans (9)
    {"boxville", "Brute Boxville", "veh_cat_vans", 0xEFBDE46D13A6E565ULL, false},
    {"burrito", "'98 Declasse Burrito", "veh_cat_vans", 0x6D2E53BDC0867BE1ULL, false},
    {"journey", "'78 Osprey Journey", "veh_cat_vans", 0x21D5061307A28EDCULL, false},
    {"minivan", "Bravado Sojourn", "veh_cat_vans", 0xAFB9906D03F76A66ULL, false},
    {"rumpo", "Vapid Rumpo", "veh_cat_vans", 0xF1F7FF01F23FE089ULL, false},
    {"speedo", "Vapid Speedo", "veh_cat_vans", 0xFBE64412FD712CE6ULL, false},
    {"taco", "Brute Taco Van", "veh_cat_vans", 0x17CBD2686317A450ULL, false},
    {"youga2", "'74 Bravado Youga", "veh_cat_vans", 0x9694FFEC76339500ULL, false},
    {"yougaxl", "'79 Bravado Youga XL", "veh_cat_vans", 0x96E180FBD7265F71ULL, false},
    // Motorcycles (18)
    {"alvinov1", "Principe Alvino V1", "veh_cat_motorcycles", 0x303FCE14BF767611ULL, false},
    {"avarus", "LCC Avarus", "veh_cat_motorcycles", 0x94A0AD092C470C9DULL, false},
    {"blade500", "Blade 500", "veh_cat_motorcycles", 0x0AF5430C4343839EULL, false},
    {"carbonrs", "Nagasaki Carbon RS", "veh_cat_motorcycles", 0x736D06980A834213ULL, false},
    {"cliffhanger", "'72 Western Cliffhanger", "veh_cat_motorcycles", 0x0664E3ECEF2012C2ULL, false},
    {"double", "Dinka Double-T", "veh_cat_motorcycles", 0xBBE573F0B7DA49A8ULL, false},
    {"enduro", "'72 Dinka Enduro", "veh_cat_motorcycles", 0xC63881012176A9D4ULL, false},
    {"esskey", "Principe Esskey", "veh_cat_motorcycles", 0x87B6C9B709DD0B2FULL, false},
    {"fcr", "Ubermacht FCR 1000", "veh_cat_motorcycles", 0xC7F646CD87F9A2F4ULL, false},
    {"lectro", "Principe Lectro", "veh_cat_motorcycles", 0x3E6C5CF47EB6609DULL, false},
    {"manchez", "Maibatsu Manchez", "veh_cat_motorcycles", 0x502184DCCEADEC47ULL, false},
    {"nightblade2", "Western Nightblade", "veh_cat_motorcycles", 0xA31EFFE428B7274CULL, false},
    {"nimbe", "Nagasaki Nimbe", "veh_cat_motorcycles", 0xA4E829B7E368EF47ULL, false},
    {"pulsebike", "Pulsebike", "veh_cat_motorcycles", 0x036FE6FD0A3959A0ULL, false},
    {"sanchez", "Maibatsu Sanchez", "veh_cat_motorcycles", 0x10D323D555AC74DBULL, true},
    {"sfb1000", "Nagasaki SFB 1000", "veh_cat_motorcycles", 0x074C429DDE950BC5ULL, false},
    {"sovereign107", "Western Sovereign 107", "veh_cat_motorcycles", 0x9E726DFFC8D22DECULL, false},
    {"zombieb", "Western Zombie Bobber", "veh_cat_motorcycles", 0xABC6A0AF403D7B74ULL, false},
    // Bicycles & Mobility (10)
    {"bmx", "Tuff BMX", "veh_cat_bicycles", 0x70D54E4D43616BCBULL, false},
    {"cruiser", "Walter Cruiser", "veh_cat_bicycles", 0xC90B5928E300DA7FULL, false},
    {"crusher", "Walter Crusher", "veh_cat_bicycles", 0x475005FA83394E3EULL, false},
    {"eboost", "Shift-E FAN-E", "veh_cat_bicycles", 0x8EA8FC103C513F9AULL, true},
    {"erode", "Del Perro Erode", "veh_cat_bicycles", 0x80E3E11FE143AFD4ULL, false},
    {"lombike", "Walter Lombike", "veh_cat_bicycles", 0x51FE21298AB08763ULL, false},
    {"mobilityscooter", "Boomazoom", "veh_cat_bicycles", 0x3CBD42C50F146E14ULL, true},
    {"scorcher", "Del Perro Scorcher", "veh_cat_bicycles", 0xB8A9409BD69C586CULL, false},
    {"tribike", "Endurex Aerobike", "veh_cat_bicycles", 0xC6886898E7AAE4AFULL, false},
    {"wheelchair", "Wheelchair", "veh_cat_bicycles", 0x7F6580222551992EULL, false},
    // Boats & Watercraft (31)
    {"airgator", "Airgator Airboat 09", "veh_cat_boats", 0x10880FEC5B245C35ULL, true},
    {"azure", "Seashark Azure", "veh_cat_boats", 0x56A1339AB42CC155ULL, false},
    {"bombora", "Bombora S23 CCS", "veh_cat_boats", 0xC82C4ABAAC7897A2ULL, false},
    {"calder", "Calder CB69", "veh_cat_boats", 0x7929BE798B1D0469ULL, false},
    {"crake", "Decker Crake", "veh_cat_boats", 0x785D0AEFE4DFABBBULL, false},
    {"cretacean", "Rugger Cretacean", "veh_cat_boats", 0xEB823EA1DAEE0460ULL, true},
    {"dibnah", "Calder Dibnah", "veh_cat_boats", 0x253F459366E7DC59ULL, true},
    {"dinghy", "Dingus Como", "veh_cat_boats", 0xCA0D7CD291657C2AULL, false},
    {"flatdeck", "Hulls Flatdeck", "veh_cat_boats", 0xC5BD523449A93C6FULL, false},
    {"fortune", "Rugger Fortune", "veh_cat_boats", 0x14B868D41CBF2B96ULL, true},
    {"hemming", "Rugger Hemming", "veh_cat_boats", 0x743D62FABE07D567ULL, true},
    {"inflatableflamingo", "Inflatable Flamingo", "veh_cat_boats", 0x3B2B126772B99471ULL, false},
    {"inflatabletowring", "Inflatable Towring", "veh_cat_boats", 0xB65A13C589DAA389ULL, false},
    {"jetmax", "Jetmax", "veh_cat_boats", 0x71C465A140565342ULL, true},
    {"kayak", "Crest Kayak", "veh_cat_boats", 0x590417B30B283C70ULL, true},
    {"lurepredator", "L35P", "veh_cat_boats", 0x4788466D317AC90CULL, false},
    {"marquis", "Calder Marquis", "veh_cat_boats", 0xBACEFD457E065833ULL, false},
    {"nepa", "Dingus Nepa", "veh_cat_boats", 0x32C29D59D28ACF7AULL, true},
    {"pontoon", "Hulls Pontoon", "veh_cat_boats", 0x786497C08FD081F8ULL, true},
    {"rhode", "Rugger Rhode", "veh_cat_boats", 0x9B5FFA9D722EF2D7ULL, false},
    {"seacab", "Hulls Seacab", "veh_cat_boats", 0x00408EADCA42BEF4ULL, true},
    {"seaenchantress", "Sea Enchantress", "veh_cat_boats", 0x1D607A69053F1E1DULL, false},
    {"seashark", "Hydroblast", "veh_cat_boats", 0x22E9AE3CD4DC5EFFULL, false},
    {"sedna", "Seashark Sedna", "veh_cat_boats", 0x5C11A6E01395A464ULL, false},
    {"shasa", "Calder Shasa", "veh_cat_boats", 0x59428F74A4FF74E6ULL, false},
    {"skivvy", "Lure Predator L20S", "veh_cat_boats", 0xAF87F68524660D3CULL, false},
    {"speeder700gt", "Speeder 700 GT", "veh_cat_boats", 0xEED924E131E0F119ULL, false},
    {"squalo", "Shitzu Squalo", "veh_cat_boats", 0x1894B0C683E7E218ULL, false},
    {"torlan", "Calder Torlan", "veh_cat_boats", 0x132AA45AE110FEDBULL, false},
    {"voyager", "Voyager", "veh_cat_boats", 0x2D3AD15FD56BCBC0ULL, false},
    {"yakuruna", "Calder Yakuruna", "veh_cat_boats", 0x13BE53D008CE965FULL, true},
    // Helicopters (8)
    {"annihilator", "Annihilator", "veh_cat_helicopters", 0x1D2791CEE56C976BULL, true},
    {"buzzard", "Bottcher Buzzard", "veh_cat_helicopters", 0x964E35F77D2E6F77ULL, true},
    {"cargobob", "Hauners Cargobob", "veh_cat_helicopters", 0x27169B29EB40B641ULL, false},
    {"maverick", "Buckingham Maverick", "veh_cat_helicopters", 0x7261F9EAA39B720EULL, false},
    {"seasparrow", "Nagasaki Sea Sparrow", "veh_cat_helicopters", 0xA71A14DE62ABC578ULL, false},
    {"supervolito", "SuperVolito", "veh_cat_helicopters", 0x1B71D2901009EB57ULL, false},
    {"swift", "Buckingham Swift", "veh_cat_helicopters", 0x82DB2B6C2C21A79AULL, false},
    {"volatus", "Buckingham Volatus", "veh_cat_helicopters", 0xD1AC77F0E14DBC67ULL, false},
    // Planes (11)
    {"216cstreamer", "Streamer 216-C", "veh_cat_planes", 0xA10BB1F7EDA7D841ULL, true},
    {"airmule", "Airmule", "veh_cat_planes", 0x36D5B35F2DB4DECFULL, true},
    {"dodo", "Mammoth Dodo", "veh_cat_planes", 0xAFBE251620DAF34DULL, true},
    {"duster", "Bottcher Duster", "veh_cat_planes", 0xA44599A225B944EEULL, true},
    {"duster2", "Lapwing 300-H", "veh_cat_planes", 0x01707A893E970344ULL, false},
    {"jet", "Bottcher 020", "veh_cat_planes", 0x719E595BD68E4625ULL, true},
    {"jet2", "Bottcher 015A", "veh_cat_planes", 0xC4B9356855245200ULL, true},
    {"mallard", "Lapwing Mallard", "veh_cat_planes", 0xF9C61F0E90752BEDULL, false},
    {"mammatus", "Lapwing Mammatus", "veh_cat_planes", 0x67A1CBFE0ADDFD54ULL, true},
    {"nimbus", "Lapwing Nimbus", "veh_cat_planes", 0xE083106878133705ULL, true},
    {"shamal", "Buckingham Shamal", "veh_cat_planes", 0xA12D0ADFB58E0BC1ULL, true},
    // Emergency (6)
    {"ambulance", "Declasse Ambulance", "veh_cat_emergency", 0x3B0670BEA7102573ULL, true},
    {"ambulance2", "Interstate Ambulance", "veh_cat_emergency", 0x4987C27AFC041E6DULL, false},
    {"coastguard", "Dingus Garda", "veh_cat_emergency", 0x12AD0BECCB5DE87CULL, true},
    {"firetruk2", "MTL Pumper", "veh_cat_emergency", 0x9F174535F0776A5BULL, false},
    {"polmav", "Buckingham Police Maverick", "veh_cat_emergency", 0x58FC7079F9A30ABAULL, false},
    {"riot", "Brute Police Riot", "veh_cat_emergency", 0x0BB9FDEFC4BDE3DBULL, false},
    // Military (6)
    {"apc", "Hauners APC", "veh_cat_military", 0x3E44C05A19E2EBBDULL, true},
    {"brigade", "Hauners Brigade", "veh_cat_military", 0x813B4B530E463889ULL, true},
    {"lazer", "Hauners P-996 LAZER", "veh_cat_military", 0x6C0088BE0B1440A1ULL, true},
    {"rhino", "Hauners Rhino Tank", "veh_cat_military", 0x833F7939ECB6A4E3ULL, true},
    {"ridgway", "Hauners Ridgway", "veh_cat_military", 0x4F0A932DE35A0E73ULL, false},
    {"valkyrie", "Buckingham Valkyrie", "veh_cat_military", 0x8BE72B3190F3264EULL, false},
    // Commercial (8)
    {"benson", "'97 Interstate Benson", "veh_cat_commercial", 0xB1AABBE379E6C06BULL, false},
    {"biff", "Cartright Biff", "veh_cat_commercial", 0xDDEF8843112B2F92ULL, false},
    {"hauler", "Cartright Hauler", "veh_cat_commercial", 0xA2D98D0BFF75BABBULL, true},
    {"mb210", "JoBuilt MB2-10", "veh_cat_commercial", 0x449A8943A9DA8B26ULL, true},
    {"mule", "Maibatsu Mule", "veh_cat_commercial", 0x2E5F37F8732E594FULL, false},
    {"packer", "MTL Packer", "veh_cat_commercial", 0xD9DFB2A33DCC6CD0ULL, true},
    {"phantom3", "'81 JoBuilt Phantom Custom", "veh_cat_commercial", 0xEFA16C1FC306C197ULL, true},
    {"stockade", "'99 Interstate Stockade", "veh_cat_commercial", 0xBD6121AD56729DC4ULL, true},
    // Industrial (8)
    {"bulldozer", "HVY Bulldozer", "veh_cat_industrial", 0xDB4399E43A1C19DEULL, true},
    {"crane", "MTL CR5013", "veh_cat_industrial", 0xF93024C990FA5BEEULL, true},
    {"digger", "B3000 Excavator", "veh_cat_industrial", 0xC5D7B9CD1CA9D5DEULL, true},
    {"dump", "Dump", "veh_cat_industrial", 0x14A504B2366C4081ULL, true},
    {"forklift", "Lifta", "veh_cat_industrial", 0x1E24E10BAA8F013AULL, true},
    {"rubble", "JoBuilt Rubble", "veh_cat_industrial", 0xA8E5B3B75595F855ULL, false},
    {"telehandler", "TH42 Telehandler", "veh_cat_industrial", 0xE335F1738A073FEBULL, true},
    {"tiptruck", "Declasse D7700", "veh_cat_industrial", 0x81641535832FBD74ULL, false},
    // Service & Buses (5)
    {"airbus", "Whiffler Airport Bus", "veh_cat_service", 0xEEBAE6AD3830E800ULL, true},
    {"bus2", "Whiffler Bus", "veh_cat_service", 0x684A6B97B6B0AC27ULL, true},
    {"coach", "Whiffler Dashound", "veh_cat_service", 0x49BCB0CD2D5CEE43ULL, true},
    {"rentalbus", "Brute Rental Bus", "veh_cat_service", 0x8FDCF2BD589C7CA0ULL, true},
    {"shuttle", "Vapid Shuttle", "veh_cat_service", 0xC38702A78B32861BULL, false},
    // Utility (11)
    {"airtug", "HVY Airtug", "veh_cat_utility", 0xF5CCDB992CA0BFD0ULL, true},
    {"caddy", "Maibatsu Caddy", "veh_cat_utility", 0x7859CDC26928CE2DULL, true},
    {"caddy2", "'82 Maibatsu Caddy", "veh_cat_utility", 0xB961DE72C18EDF77ULL, false},
    {"furrowtc2350", "Furrow TC 2350", "veh_cat_utility", 0xEF09B242B682B9A9ULL, false},
    {"golfcarthotrod", "'32 Vapid Golfer", "veh_cat_utility", 0xB59FFDA014CF5C1AULL, false},
    {"muckspreader", "Mucker", "veh_cat_utility", 0xF3482F1C2BBA4F6FULL, false},
    {"ripley", "Brute Ripley", "veh_cat_utility", 0x61E7A0A5901B7F5CULL, false},
    {"sprayer", "Sprayer", "veh_cat_utility", 0x87B4C6DC5B0F23AEULL, true},
    {"spreader", "Spreader", "veh_cat_utility", 0x93081C85322F5E40ULL, false},
    {"towtruck", "'80 Interstate Yankee", "veh_cat_utility", 0x3F0D910B190DB6FCULL, false},
    {"tractor2", "'99 Jack Sheepe Fieldmaster", "veh_cat_utility", 0x384976E3228FB145ULL, false},
    // Trailers (28)
    {"baletrailer", "Bale Trailer", "veh_cat_trailers", 0x36A5593334CF0B3AULL, false},
    {"freighttrailer", "Freight Trailer", "veh_cat_trailers", 0x1D8B67FC5923E749ULL, true},
    {"graintrailer", "Grain Trailer", "veh_cat_trailers", 0xE629C6719A92536FULL, false},
    {"quadtrailer", "Quad Trailer", "veh_cat_trailers", 0x2E6077A8514A5F6CULL, false},
    {"traileradvert", "Advert Trailer", "veh_cat_trailers", 0x812159B63354BDF5ULL, false},
    {"trailerbaggage1", "Baggage Trailer", "veh_cat_trailers", 0x95419D130DB9CFC8ULL, false},
    {"trailerbaggage2", "Baggage Trailer", "veh_cat_trailers", 0x5206C866C9A12887ULL, false},
    {"trailerboats1", "Boat Trailer", "veh_cat_trailers", 0xC6046E50D9AAB079ULL, false},
    {"trailerboats2", "Boat Trailer", "veh_cat_trailers", 0xB237161F01B3A9ADULL, false},
    {"trailerboats3", "Boat Trailer", "veh_cat_trailers", 0x3D4C96A3B2BD14FEULL, false},
    {"trailerboats4", "Boat Trailer", "veh_cat_trailers", 0x5E5E5958D4AD69D2ULL, false},
    {"trailerboats5", "Boat Trailer", "veh_cat_trailers", 0xE9C20F736C4ECA84ULL, false},
    {"trailerbox", "Trailer", "veh_cat_trailers", 0x8AB3B730A31FA764ULL, false},
    {"trailercar", "Trailer", "veh_cat_trailers", 0x1AE7FB9402B19C09ULL, false},
    {"trailerfood", "Trailer", "veh_cat_trailers", 0xC7D11853C8F8DDBDULL, false},
    {"trailerfuel", "Trailer", "veh_cat_trailers", 0x4B07DB8965F39AB4ULL, false},
    {"trailergenerator", "Trailer", "veh_cat_trailers", 0x482842F930E9CB85ULL, false},
    {"trailergooseneck", "Gooseneck Trailer", "veh_cat_trailers", 0x524EE43F28963650ULL, true},
    {"trailerjetfuel", "Trailer", "veh_cat_trailers", 0xDB8CB92A4CBA3353ULL, false},
    {"trailerlivestock", "Trailer", "veh_cat_trailers", 0x590D9A862B150F3BULL, false},
    {"trailermotorbike", "Trailer", "veh_cat_trailers", 0xDDAEB6DEB3F0CBDAULL, false},
    {"trailers", "Trailers", "veh_cat_trailers", 0xFE29572E616C25ADULL, true},
    {"trailersmall", "Trailer", "veh_cat_trailers", 0x7D26ACDBD3BCB481ULL, false},
    {"trailersmoker", "Trailer", "veh_cat_trailers", 0xFD51227D82ADB62FULL, false},
    {"trailertip", "Trailer", "veh_cat_trailers", 0x8FFF5E427EB5B1CEULL, false},
    {"traileruld1", "Trailer", "veh_cat_trailers", 0x8970C692A0DAE75CULL, true},
    {"traileruld2", "Trailer", "veh_cat_trailers", 0x15A062E3FD993486ULL, false},
    {"trailerwyman", "Wyman Trailer", "veh_cat_trailers", 0x7B4E1D9F1CB85552ULL, false},
    // Trains (8)
    {"freight", "Freight '86", "veh_cat_trains", 0x9C1EF98E53D915CFULL, false},
    {"freightcar", "Freight Car", "veh_cat_trains", 0x9D6CE81487AAFE39ULL, false},
    {"freightgrain", "Freight Grain", "veh_cat_trains", 0x64784D26585B4C19ULL, false},
    {"metromule", "Metromule", "veh_cat_trains", 0xFC6D3606FCE5C4B4ULL, true},
    {"metrotrain2", "Metrotrain", "veh_cat_trains", 0x0D9CA116D9C1B64AULL, true},
    {"tankercar", "Tanker", "veh_cat_trains", 0xDDED95FD84DEC483ULL, false},
    {"train", "AML 205", "veh_cat_trains", 0xB93E52D4DD9036FFULL, true},
    {"traincar2", "AML C2", "veh_cat_trains", 0x2B33B0680B745963ULL, true},
    // Damage Variants (2)
    {"bus2_dmg", "Whiffler Bus (Damaged)", "veh_cat_variants", 0x04183F18C5BB63B7ULL, true},
    {"bus2_frag", "Whiffler Bus (Fragment)", "veh_cat_variants", 0x8B94586263CA99C1ULL, true},
}};

// Factory preset hashes from the 1.0.2.1 vehicleinfo catalogs, cross-checked against
// Kerosene's vehicles.txt and vehicle_parts.txt. A preset selects a kit and parts
// for an existing base model. Numbered entries are distinct selectable presets.
inline constexpr auto kVehicleVariants = std::to_array<VehicleVariant>({
    {"coquette4", "Invetero Coquette D10 (Wrapped 1)", "veh_cat_sports", 0x5D4BA9DEu},
    {"coquette4", "Invetero Coquette D10 (Wrapped 2)", "veh_cat_sports", 0x2ADF61F5u},
    {"tempesta", "Pegassi Tempesta (Wrapped 1)", "veh_cat_super", 0x015C91B5u},
    {"tempesta", "Pegassi Tempesta (Wrapped 2)", "veh_cat_super", 0x62E1CF09u},
    {"tempesta", "Pegassi Tempesta (Black)", "veh_cat_super", 0x691E2C3Bu},
    {"stockade", "Gruppe Sechs Stockade", "veh_cat_commercial", 0x526BC3A0u},
    {"scorcher", "Del Perro Scorcher (Version 2)", "veh_cat_bicycles", 0x07A85E2Cu},
    {"ambulance", "Declasse Ambulance 1", "veh_cat_emergency", 0x7F996E99u},
    {"ambulance", "Declasse Ambulance 2", "veh_cat_emergency", 0xEAADF9E2u},
    {"ambulance", "Declasse Ambulance 3", "veh_cat_emergency", 0x2AB73B9Fu},
    {"ambulance", "Declasse Ambulance 4", "veh_cat_emergency", 0xD23AC207u},
    {"ambulance", "Declasse Ambulance 5", "veh_cat_emergency", 0x92E0E465u},
    {"ambulance", "Declasse Ambulance 6", "veh_cat_emergency", 0x6E1A9B59u},
    {"ambulance2", "Interstate Ambulance (Alternate)", "veh_cat_emergency", 0xFA358EC9u},
    {"apc", "Police APC", "veh_cat_emergency", 0xC1445B20u},
    {"bison1800", "Police Bison 1800 1", "veh_cat_emergency", 0x272B583Fu},
    {"bison1800", "Police Bison 1800 2", "veh_cat_emergency", 0x916E4C03u},
    {"blast", "Police Blast", "veh_cat_emergency", 0x825481B7u},
    {"brigade", "Police Brigade", "veh_cat_emergency", 0x86A3B6EDu},
    {"buffalo", "Police Buffalo (2007)", "veh_cat_emergency", 0x1FD2CC6Cu},
    {"buffalo6", "Police Buffalo 1", "veh_cat_emergency", 0x845C4327u},
    {"buffalo6", "Police Buffalo 2", "veh_cat_emergency", 0x84F29776u},
    {"buffalo6", "Police Buffalo 3", "veh_cat_emergency", 0x6FCFC207u},
    {"buzzard", "Police Buzzard 1", "veh_cat_emergency", 0xFB5578D8u},
    {"buzzard", "Police Buzzard 2", "veh_cat_emergency", 0xE1681937u},
    {"buzzard", "Police Buzzard 3", "veh_cat_emergency", 0xA9D7B3AFu},
    {"buzzard", "Police Buzzard 4", "veh_cat_emergency", 0xEDACB07Bu},
    {"buzzard", "Police Buzzard 5", "veh_cat_emergency", 0x5630C72Cu},
    {"coastguard", "Police Garda 1", "veh_cat_emergency", 0xC2198D73u},
    {"coastguard", "Police Garda 2", "veh_cat_emergency", 0x34F77311u},
    {"coastguard", "Police Garda 3", "veh_cat_emergency", 0x1F83156Bu},
    {"coastguard", "Police Garda 4", "veh_cat_emergency", 0x5EE19C45u},
    {"coquette4", "Police Coquette", "veh_cat_emergency", 0x5E3E0034u},
    {"dinghy", "Police Como", "veh_cat_emergency", 0x157486C9u},
    {"gauntlet4", "Police Gauntlet 1", "veh_cat_emergency", 0x087D0BC4u},
    {"gauntlet4", "Police Gauntlet 2", "veh_cat_emergency", 0x829DF565u},
    {"granger", "Police Granger", "veh_cat_emergency", 0xF6263CCAu},
    {"granger3600lx", "Coast Guard Granger 3600LX", "veh_cat_emergency", 0x09BB8533u},
    {"landstalker2", "Police Landstalker", "veh_cat_emergency", 0x82D4A58Cu},
    {"lowline", "Police Lowline 1", "veh_cat_emergency", 0x25A217E7u},
    {"lowline", "Police Lowline 2", "veh_cat_emergency", 0xFEB8CA15u},
    {"lowline", "Police Lowline 3", "veh_cat_emergency", 0xF8C7DE61u},
    {"lowline", "Police Lowline 4", "veh_cat_emergency", 0xA8CE1EF9u},
    {"lowline", "Police Lowline 5", "veh_cat_emergency", 0x8FAD92A8u},
    {"lowline", "Police Lowline 6", "veh_cat_emergency", 0xAA183385u},
    {"lurepredator", "Police Lurepredator", "veh_cat_emergency", 0x283E04D0u},
    {"montagne", "Police Montagne", "veh_cat_emergency", 0xB6213FB3u},
    {"polmav", "Police Maverick 1", "veh_cat_emergency", 0xEEC56AEBu},
    {"polmav", "Police Maverick 2", "veh_cat_emergency", 0x78E2871Eu},
    {"polmav", "Police Maverick 3", "veh_cat_emergency", 0xFE2FBD2Cu},
    {"polmav", "Police Maverick 4", "veh_cat_emergency", 0x6C9538C4u},
    {"polmav", "Police Maverick 5", "veh_cat_emergency", 0x3F2F2C27u},
    {"polmav", "Police Maverick 6", "veh_cat_emergency", 0x1C273A58u},
    {"polmav", "Police Maverick 7", "veh_cat_emergency", 0x54AE2B65u},
    {"polmav", "Police Maverick 8", "veh_cat_emergency", 0x22DBC7C1u},
    {"polmav", "Police Maverick 9", "veh_cat_emergency", 0x91367D67u},
    {"polmav", "Police Maverick 10", "veh_cat_emergency", 0x5582EBC7u},
    {"rhode", "Police Rhode", "veh_cat_emergency", 0xAD63973Au},
    {"riot", "Police Riot 1", "veh_cat_emergency", 0x0948AC66u},
    {"riot", "Police Riot 2", "veh_cat_emergency", 0x178648E1u},
    {"riot", "Police Riot 3", "veh_cat_emergency", 0x07EC61DCu},
    {"riot", "Police Riot (Standard Kit) 1", "veh_cat_emergency", 0x3675F43Au},
    {"riot", "Police Riot (Standard Kit) 2", "veh_cat_emergency", 0xC727EE13u},
    {"stanierg2", "Police Stanier G2 1", "veh_cat_emergency", 0x8BDE041Cu},
    {"stanierg2", "Police Stanier G2 2", "veh_cat_emergency", 0x2CA274DEu},
    {"stanierg2", "Police Stanier G2 3", "veh_cat_emergency", 0x7F8AE636u},
    {"stanierg2", "Police Stanier G2 4", "veh_cat_emergency", 0xD75192A7u},
    {"tempesta", "Police Tempesta", "veh_cat_emergency", 0xAA5C6802u},
    {"verus", "Police Verus", "veh_cat_emergency", 0xB129588Au},
    {"patriot3", "Military Patriot 1", "veh_cat_military", 0x17F1455Eu},
    {"patriot3", "Military Patriot 2", "veh_cat_military", 0x72D8A125u},
    {"patriot3", "Military Patriot 3", "veh_cat_military", 0x97AB04DBu},
    {"patriot3", "Military Patriot 4", "veh_cat_military", 0x177A4C8Au},
    {"bus2", "Whiffler Bus (Alternate)", "veh_cat_service", 0x36F0ACD4u},
    {"minivan", "Sojourn Taxi", "veh_cat_service", 0x1E3584FFu},
    {"packer", "MTL Packer (Alternate)", "veh_cat_service", 0xDC734F41u},
    {"stanierg2", "Stanier G2 Taxi 1", "veh_cat_service", 0x56C55834u},
    {"stanierg2", "Stanier G2 Taxi 2", "veh_cat_service", 0x9B0D3072u},
    {"stanierg2", "Stanier G2 Taxi 3", "veh_cat_service", 0x6A501E37u},
    {"verus", "Lifeguard Verus", "veh_cat_service", 0xD7248959u},
});

// These two 1.0.2.1 factory kits omit body pieces. Preserve only parts
// actually fitted before the swap, never the old paint or livery.
// Body allowlists from Kerosene src/vehpresets.cpp (MIT).
template<class Installed, class Apply, class Restore>
bool apply_vehicle_kit(uint32_t preset, Installed installed, Apply apply, Restore restore) {
    const bool is_stockade = preset == 0x526BC3A0u || preset == 0x6459677Bu;
    if (!is_stockade && preset != 0x691E2C3Bu) return apply();
    constexpr uint32_t stockade[] = {
        0xD4F4F125u, 0x88201601u, 0xF4E59FE4u, 0x44FD5428u, 0x41158B4Cu,
        0x720D918Du, 0xF53E76ADu, 0xBE101AADu, 0xE2FFD230u, 0x004DED54u, 0x7633AF9Du};
    constexpr uint32_t tempesta[] = {0x5CB36189u, 0xF4594156u};
    std::array<uint32_t, std::size(stockade)> before{};
    size_t count = 0;
    const auto remember = [&](const auto& parts) {
        for (auto part : parts) if (installed(part)) before[count++] = part;
    };
    if (is_stockade) remember(stockade);
    else remember(tempesta);
    if (!count || (is_stockade && before[0] != stockade[0])) return false;
    if (!apply()) return false;
    for (size_t i = 0; i < count; ++i) {
        if (!installed(before[i])) restore(before[i]);
    }
    for (size_t i = 0; i < count; ++i) {
        if (!installed(before[i])) return false;
    }
    return true;
}

[[nodiscard]] inline bool is_cross_category_vehicle_variant(const VehicleVariant& variant) noexcept {
    for (const auto& entry : kVehicleCatalog) {
        if (std::string_view(entry.model) == variant.model) {
            return std::string_view(entry.category) != variant.category;
        }
    }
    return true;
}

[[nodiscard]] inline size_t vehicle_category_spawn_count(const VehicleCategoryInfo& category) noexcept {
    size_t count = category.count;
    for (const auto& variant : kVehicleVariants) {
        if (std::string_view(category.id) == variant.category &&
            is_cross_category_vehicle_variant(variant)) {
            ++count;
        }
    }
    return count;
}

[[nodiscard]] inline const VehicleVariant* find_vehicle_variant(std::string_view model,
                                                               uint32_t preset_hash) noexcept {
    for (const auto& variant : kVehicleVariants) {
        if (variant.preset_hash == preset_hash && model == variant.model) {
            return &variant;
        }
    }
    return nullptr;
}

[[nodiscard]] inline const VehicleVariant* find_vehicle_variant_by_preset(uint32_t preset_hash) noexcept {
    if (preset_hash == 0u) {
        return nullptr;
    }
    for (const auto& variant : kVehicleVariants) {
        if (variant.preset_hash == preset_hash) {
            return &variant;
        }
    }
    return nullptr;
}

[[nodiscard]] inline bool parse_preset_hash32(std::string_view raw, uint32_t& out) noexcept {
    out = 0u;
    const std::string_view s = trim_ascii_view(raw);
    if (s.size() < 3u || s[0] != '0' || (s[1] != 'x' && s[1] != 'X')) {
        return false;
    }
    const std::string_view hex = s.substr(2u);
    if (hex.empty() || hex.size() > 8u) {
        return false;
    }
    uint32_t val = 0u;
    for (char ch : hex) {
        uint32_t digit = 0u;
        if (ch >= '0' && ch <= '9') {
            digit = static_cast<uint32_t>(ch - '0');
        } else if (ch >= 'a' && ch <= 'f') {
            digit = static_cast<uint32_t>(10 + (ch - 'a'));
        } else if (ch >= 'A' && ch <= 'F') {
            digit = static_cast<uint32_t>(10 + (ch - 'A'));
        } else {
            return false;
        }
        val = (val << 4u) | digit;
    }
    if (val == 0u) {
        return false;
    }
    out = val;
    return true;
}

[[nodiscard]] inline const VehicleCategoryInfo* find_vehicle_category(std::string_view category_id) noexcept {
    for (const auto& cat : kVehicleCategories) {
        if (category_id == cat.id) {
            return &cat;
        }
    }
    return nullptr;
}

[[nodiscard]] inline const VehicleEntry* find_catalog_vehicle_by_model(std::string_view model) noexcept {
    const std::string key = detail::to_lower_trimmed(model);
    for (const auto& entry : kVehicleCatalog) {
        if (key == entry.model) {
            return &entry;
        }
    }
    return nullptr;
}

[[nodiscard]] inline const VehicleEntry* find_catalog_vehicle_by_hash(uint64_t hash) noexcept {
    if (hash == 0u) {
        return nullptr;
    }
    for (const auto& entry : kVehicleCatalog) {
        if (entry.expected_mm3_lo64 == hash || natives::model_hash64(entry.model) == hash) {
            return &entry;
        }
    }
    return nullptr;
}

struct VehicleSpawnInput {
    uint64_t hash = 0u;
    std::string model;
    std::string display;
    uint32_t factory_preset = 0u;
};

// Resolves the Vehicle Spawner's free-text "Spawn by Name / 0xHash" input.
// Accepts "<model|0xHash64>" or "<model|0xHash64>:<0xPreset32>" (or whitespace-separated
// "<model|0xHash64> <0xPreset32>") to spawn any base model with a specific 32-bit vehicle
// preset hash from g_VehiclePresetCatalog. Returns false for rejected input.
[[nodiscard]] inline bool resolve_vehicle_spawn_input(std::string_view raw, VehicleSpawnInput& out) {
    out = {};
    const std::string_view trimmed = trim_ascii_view(raw);
    if (trimmed.empty()) {
        return false;
    }

    std::string_view model_part = trimmed;
    std::string_view preset_part{};
    if (const size_t colon = trimmed.find(':'); colon != std::string_view::npos) {
        model_part = trim_ascii_view(trimmed.substr(0u, colon));
        preset_part = trim_ascii_view(trimmed.substr(colon + 1u));
        if (model_part.empty() || preset_part.empty()) {
            return false;
        }
    } else if (const size_t space = trimmed.find_first_of(" \t"); space != std::string_view::npos) {
        model_part = trim_ascii_view(trimmed.substr(0u, space));
        preset_part = trim_ascii_view(trimmed.substr(space + 1u));
        if (model_part.empty() || preset_part.empty()) {
            return false;
        }
    }

    uint32_t preset_hash = 0u;
    if (!preset_part.empty() && !parse_preset_hash32(preset_part, preset_hash)) {
        return false;
    }

    std::string label;
    uint64_t hash = 0u;
    if (!parse_model_name_or_hash64(model_part, hash, label)) {
        return false;
    }
    out.hash = hash;
    out.factory_preset = preset_hash;
    if (const auto* entry = find_catalog_vehicle_by_hash(hash)) {
        out.model = entry->model;
        out.display = entry->display;
    } else {
        const bool is_hex = model_part.size() >= 2u && model_part[0] == '0' &&
                            (model_part[1] == 'x' || model_part[1] == 'X');
        out.model = is_hex ? format_hash64(hash) : detail::to_lower_trimmed(model_part);
        out.display = out.model;
    }
    if (preset_hash != 0u) {
        if (const auto* variant = find_vehicle_variant(out.model, preset_hash)) {
            out.display = variant->display;
        } else {
            out.display += " [" + format_hash32(preset_hash) + "]";
        }
    }
    return true;
}

} // namespace vise_menu
