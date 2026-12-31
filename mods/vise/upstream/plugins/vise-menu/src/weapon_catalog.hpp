#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <string_view>

namespace vise_menu {

struct WeaponKeyEntry {
    uint32_t key;
    const char* display;
    const char* category;
    uint32_t default_ammo;
};

// Verified VI 1.0.2.1 32-bit weapon keys (validated via IS_WEAPON_VALID and
// granted individually via Scarlett's weapon inventory transaction).
// Catalog comparison: 0x000NULL/vicehook v0.9.1, menu/weaponlist.h.
// All 11 additions also occur as little-endian keys in the 1.0.2.1 story script
// story000_script.rpf/6f50e302767e8a04.rpf/e8bbb61c255327b4.zscript (0x36B7D..0x36DA1).
inline constexpr uint32_t kCoilShocker = 0xF591E1D5u; // weaponspec_special_stungun_default
inline constexpr std::array<WeaponKeyEntry, 117> kWeaponCatalog = {{
    // Pistols
    {0x63701876u, "Duke 1922",                   "weap_cat_pistols",      120u},
    {0x29EB8AE0u, "Fairview Kalinga .50",        "weap_cat_pistols",      120u},
    {0xB46F4EFEu, "Girardi ES18",                "weap_cat_pistols",      150u},
    {0x362C337Eu, "Girardi ES9",                 "weap_cat_pistols",      120u},
    {0x5875B5DCu, "Klose K17",                   "weap_cat_pistols",      120u},
    {0x58A6DAA2u, "Klose K17 MCD",               "weap_cat_pistols",      150u},
    {0x9FCAD864u, "Schlamm DRX",                 "weap_cat_pistols",      120u},
    {0xA0F6D6A7u, "Scorpio Nipper .38",          "weap_cat_pistols",      120u},
    {0x7F0243FEu, "Pistol", "weap_cat_pistols", 120u},
    // Revolvers
    {0x63900E61u, "Duke Mustang .357",           "weap_cat_revolvers",     90u},
    {0xB0942FB7u, "Hawk & Little .38",           "weap_cat_revolvers",     90u},
    {0x796A1F2Au, "Hawk & Little Morgan",        "weap_cat_revolvers",     90u},
    {0xA96D4140u, "Scorpio Akulus",              "weap_cat_revolvers",     90u},
    {0x40C2BFB8u, "Wortham WCR1",                "weap_cat_revolvers",     90u},
    // SMGs
    {0x78F78BADu, "AdB PD-90",                   "weap_cat_smgs",         250u},
    {0x5EA6E528u, "BZI Vatra",                   "weap_cat_smgs",         250u},
    {0x3B209582u, "Deever Tech DSG",             "weap_cat_smgs",         250u},
    {0x42A2194Au, "Schlamm DW-9",                "weap_cat_smgs",         250u},
    {0x9B877501u, "Vom Feuer VF5",               "weap_cat_smgs",         250u},
    {0xEDDA1BF8u, "Vom Feuer VF5C",              "weap_cat_smgs",         250u},
    {0x241C85A2u, "Wortham W-10",                "weap_cat_smgs",         250u},
    {0x817F229Bu, "Zhang Wu Type 9",             "weap_cat_smgs",         250u},
    // Shotguns
    {0x73C0E6BDu, "Fortune & Son Gorse 425",     "weap_cat_shotguns",      80u},
    {0xF238661Cu, "Fortune & Son Moreland 850",  "weap_cat_shotguns",      80u},
    {0x2E40179Cu, "Girardi AZ1200",              "weap_cat_shotguns",      80u},
    {0xA4C51AAEu, "Girardi Super400",            "weap_cat_shotguns",      80u},
    {0x218CBD7Du, "Girardi Verro",               "weap_cat_shotguns",      80u},
    {0x8A47693Cu, "Goodwin Comshot 12",          "weap_cat_shotguns",      80u},
    {0x62315124u, "Kozlov KVGA-12",              "weap_cat_shotguns",      80u},
    {0x6EE185ACu, "Mason & Keen Longshot",       "weap_cat_shotguns",      80u},
    {0xDD26FA33u, "Mason & Keen Shortstraw",     "weap_cat_shotguns",      80u},
    {0x3A7F4DE1u, "Shrewsbury Drifter",          "weap_cat_shotguns",      80u},
    {0xF6A49C8Cu, "Shrewsbury Hobo",             "weap_cat_shotguns",      80u},
    {0xE33BF980u, "Shotgun", "weap_cat_shotguns", 80u},
    // Assault & Tactical Rifles
    {0xD20C3144u, "AdB FRA",                     "weap_cat_rifles",       240u},
    {0x298D4E30u, "Duke 556",                    "weap_cat_rifles",       240u},
    {0x1CDD313Eu, "Hillinger Heathen",           "weap_cat_rifles",       240u},
    {0x01B42DD9u, "Kozlov Hind",                 "weap_cat_rifles",       240u},
    {0x5DD5E66Du, "Kozlov KZ-59",                "weap_cat_rifles",       240u},
    {0xB371B958u, "Vom Feuer VF-G1",             "weap_cat_rifles",       240u},
    {0xE685E32Fu, "Hawk & Little Mediator",      "weap_cat_rifles",       180u},
    {0xACBF3E81u, "Hillinger M306",              "weap_cat_rifles",       180u},
    {0xCF339C0Du, "Hillinger M306 TMR",          "weap_cat_rifles",       180u},
    {0x77080F3Eu, "Wortham W-14",                "weap_cat_rifles",       180u},
    {0x5694B416u, "Wortham W-22",                "weap_cat_rifles",       180u},
    {0xA13BCF8Eu, "Assault Rifle", "weap_cat_rifles", 240u},
    // Snipers
    {0xF6F083A9u, "Fairview FF-50",              "weap_cat_snipers",       60u},
    {0x2F824957u, "Fairview FF-SR",              "weap_cat_snipers",       60u},
    {0x13A8DC79u, "Fortune & Son Laird 350",     "weap_cat_snipers",       60u},
    {0x3DB03763u, "Shrewsbury SM-69",            "weap_cat_snipers",       60u},
    {0xC4E9D4EDu, "Shrewsbury SMS-01",           "weap_cat_snipers",       60u},
    // Heavy, LMGs & Launchers
    {0xD1882243u, "AdB M350 Combat MG",          "weap_cat_heavy",        300u},
    {0xF2FB85F4u, "Goodwin LMG 6",               "weap_cat_heavy",        300u},
    {0x9C7767FEu, "Arras Bullhead",              "weap_cat_heavy",         20u},
    {0x7115D13Au, "Deever Tech GLR40",           "weap_cat_heavy",         20u},
    {0x1FEF3CBDu, "Hauners H-AT RPG",            "weap_cat_heavy",         20u},
    {0x9A605B86u, "Hillinger Boomer",            "weap_cat_heavy",         20u},
    {0xCECD88ABu, "Arras Flasher",               "weap_cat_heavy",         25u},
    {kCoilShocker, "Coil Shocker",                "weap_cat_heavy",         25u},
    {0x5DDF8E20u, "Hauners H-AT (Homing)", "weap_cat_heavy", 20u},
    // Explosives
    {0x82ACE2D4u, "Flash Grenade",               "weap_cat_explosives",    10u},
    {0xC24E18BFu, "Frag Grenade",                "weap_cat_explosives",    10u},
    {0x517AB3F0u, "Molotov",                     "weap_cat_explosives",    10u},
    {0x25EAE03Cu, "Sticky Bomb",                 "weap_cat_explosives",    10u},
    // Melee
    {0xA856495Au, "Aluminum Bat",                "weap_cat_melee",          1u},
    {0x29E48687u, "Baseball Bat",                "weap_cat_melee",          1u},
    {0x304358EDu, "Baton",                       "weap_cat_melee",          1u},
    {0xE9578D10u, "Brass Knuckles",              "weap_cat_melee",          1u},
    {0x8D6185FCu, "Bushcraft Knife",             "weap_cat_melee",          1u},
    {0x98E79C22u, "Chef's Knife",                "weap_cat_melee",          1u},
    {0xF59F9D17u, "Claw Hammer",                 "weap_cat_melee",          1u},
    {0xD5B28DE0u, "Cleaver",                     "weap_cat_melee",          1u},
    {0x92B24A47u, "Club Hammer",                 "weap_cat_melee",          1u},
    {0x4969611Cu, "Combat Knife",                "weap_cat_melee",          1u},
    {0xD39BACD9u, "Crowbar",                     "weap_cat_melee",          1u},
    {0xEC26DA4Au, "Diving Knife",                "weap_cat_melee",          1u},
    {0xBB98E9A9u, "EDC Knife",                   "weap_cat_melee",          1u},
    {0x1F1A340Cu, "Fillet Knife",                "weap_cat_melee",          1u},
    {0x6B992EEEu, "Hunting Knife",               "weap_cat_melee",          1u},
    {0xED6E6008u, "Machete",                     "weap_cat_melee",          1u},
    {0x72E7B75Cu, "Mallet",                      "weap_cat_melee",          1u},
    {0x2EDAFB4Bu, "Pipe",                        "weap_cat_melee",          1u},
    {0xDC972F17u, "Pipe Wrench",                 "weap_cat_melee",          1u},
    {0x25DCBACCu, "Pool Cue",                    "weap_cat_melee",          1u},
    {0xFB1F3128u, "Shovel",                      "weap_cat_melee",          1u},
    {0x027DF103u, "Sledgehammer",                "weap_cat_melee",          1u},
    {0x44B3E022u, "Spade",                       "weap_cat_melee",          1u},
    {0xA17B7528u, "Survival Knife",              "weap_cat_melee",          1u},
    {0x3DEF9F33u, "Switchblade",                 "weap_cat_melee",          1u},
    {0xC64CC482u, "Torque Wrench",               "weap_cat_melee",          1u},
    {0x8A545EC9u, "Vegetable Knife",             "weap_cat_melee",          1u},
    {0x6531E559u, "Wrench",                      "weap_cat_melee",          1u},
    {0x3BB4EDF6u, "Claw Hammer (01A)", "weap_cat_melee", 1u},
    {0x573FE73Au, "Claw Hammer (03A)", "weap_cat_melee", 1u},
    {0x2ADA4BA0u, "Pipe Wrench (01B)", "weap_cat_melee", 1u},
    {0x57DF654Fu, "Shovel (02A, Variant 1)", "weap_cat_melee", 1u},
    {0xCD41EFD4u, "Shovel (02A, Variant 2)", "weap_cat_melee", 1u},
    {0x535741A4u, "Wrench (04B)", "weap_cat_melee", 1u},
    // Tools & Sports
    {0x9B1C613Cu, "Binoculars",                  "weap_cat_tools_sports",   1u},
    {0xA6023444u, "Camera",                      "weap_cat_tools_sports",   1u},
    {0xCCCA787Du, "Fishing Rod",                 "weap_cat_tools_sports",   1u},
    {0xEBA4BBDEu, "Flashlight",                  "weap_cat_tools_sports",   1u},
    {0xA2FB1CAEu, "Gas Can",                     "weap_cat_tools_sports", 100u},
    {0xD17E2826u, "Metal Detector",              "weap_cat_tools_sports",   1u},
    {0x665A20B5u, "Basketball",                  "weap_cat_tools_sports",   1u},
    {0x0208AC5Fu, "Driver",                      "weap_cat_tools_sports",   1u},
    {0xB77A8708u, "Easter Egg",                  "weap_cat_tools_sports",   1u},
    {0x300AEA9Fu, "Football",                    "weap_cat_tools_sports",   1u},
    {0x2B14D923u, "Iron",                        "weap_cat_tools_sports",   1u},
    {0x9BFBEA47u, "Mini Football",               "weap_cat_tools_sports",   1u},
    {0x74FBF8D2u, "Mini Putter",                 "weap_cat_tools_sports",   1u},
    {0x1D1EABBBu, "Putter",                      "weap_cat_tools_sports",   1u},
    {0x7B806ACEu, "Tennis Racket",               "weap_cat_tools_sports",   1u},
    {0xC35C9BF1u, "Volleyball",                  "weap_cat_tools_sports",   1u},
    {0x6D3C24F6u, "Wedge",                       "weap_cat_tools_sports",   1u},
    {0x48281305u, "Wheee Disc",                  "weap_cat_tools_sports",   1u},
    {0xA120AF7Bu, "Binoculars (High-Tech)", "weap_cat_tools_sports", 1u},
}};

struct WeaponCategory {
    std::string_view id;
    const char* label;
    const char* subtitle;
};

inline constexpr WeaponCategory kWeaponCategories[] = {
    {"weap_cat_pistols", "Pistols", "PISTOLS"},
    {"weap_cat_revolvers", "Revolvers", "REVOLVERS"},
    {"weap_cat_smgs", "SMGs", "SMGS"},
    {"weap_cat_shotguns", "Shotguns", "SHOTGUNS"},
    {"weap_cat_rifles", "Assault & Tactical Rifles", "ASSAULT & TACTICAL"},
    {"weap_cat_snipers", "Snipers", "SNIPERS"},
    {"weap_cat_heavy", "Heavy, LMGs & Launchers", "HEAVY & LAUNCHERS"},
    {"weap_cat_explosives", "Explosives", "EXPLOSIVES"},
    {"weap_cat_melee", "Melee", "MELEE"},
    {"weap_cat_tools_sports", "Tools & Sports", "TOOLS & SPORTS"},
};

[[nodiscard]] constexpr std::size_t weapon_count_in_category(std::string_view id) {
    return static_cast<std::size_t>(std::ranges::count_if(kWeaponCatalog, [id](const auto& entry) {
        return id == entry.category;
    }));
}

} // namespace vise_menu
