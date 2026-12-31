#pragma once

#include "natives.hpp"

#include <vise/story_script.hpp>

#include <algorithm>
#include <array>
#include <cctype>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

namespace vise_menu::missions {

// Verified VI Xbox Series 1.0.2.1 script engine & mission launch constants
// from docs/re-deep/script-engine-and-mission-starts-1.0.2.1.md and stage-tables-1.0.2.1.md.
inline constexpr uint64_t kLaunchDescriptorTypeHash = 0xD1BA5181F20C7C5CULL; // native-module launch descriptor
inline constexpr uint64_t kStageJumpEntryTypeHash   = 0xE9CB98105C3E68A7ULL; // shared-module stage-jump entry
inline constexpr double   kMissionTeardownCooldownSec = 30.0; // Prevents streaming teardown crash between launches
inline constexpr double   kMissionStreamTimeoutSec    = 10.0; // Single-script async load timeout

enum class MissionTestTier : uint8_t {
    VerifiedWorking = 0, // Tested in-game on 1.0.2.1: mission thread ran cleanly
    Untested        = 1, // Stage 1 hash read offline from 1.0.2.1 script table; not yet started in-game
    NeedsLauncher   = 2, // Waits at stage 0 for open-world intro scene unless launched with stage entry / launcher
    NoThread        = 3, // Tested in-game: start returned no thread
    KnownCrash      = 4, // Tested in-game: crashed (blocked by default unless risky unlock enabled)
};

[[nodiscard]] constexpr const char* mission_tier_badge(MissionTestTier tier) noexcept {
    switch (tier) {
        case MissionTestTier::VerifiedWorking: return "VERIFIED";
        case MissionTestTier::Untested:        return "UNTESTED";
        case MissionTestTier::NeedsLauncher:   return "LAUNCHER";
        case MissionTestTier::NoThread:        return "NO THREAD";
        case MissionTestTier::KnownCrash:      return "CRASH RISK";
    }
    return "UNKNOWN";
}

struct MissionEntry {
    const char*     script_name;
    const char*     mission_name;
    uint32_t        stage1_hash;    // 0 when script has no stage 1 ("-")
    bool            has_stage1;
    MissionTestTier tier;
    bool            has_warp_coords;
    float           warp_x;
    float           warp_y;
    float           warp_z;

    [[nodiscard]] constexpr uint32_t script_hash() const noexcept {
        return natives::joaat32(script_name);
    }
};

// Complete 105-entry VI 1.0.2.1 mission & stage-1 catalog transcribed from
// docs/re-deep/stage-tables-1.0.2.1.md (stage hashes verified directly from 1.0.2.1 scripts;
// warp coordinates cross-referenced against verified Leonida mission trigger points).
inline constexpr std::array<MissionEntry, 105> kMissionCatalog = {{
    {"moneyescort",                    "Adventures in Babysitting",          0x8CE5E98Fu, true,  MissionTestTier::Untested,        true,   658.5f,   359.7f,   4.7f},
    {"airportheistbondbus",            "Amateur Hour",                       0x13AD9691u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"safehousetaxiflashback",         "Another Life",                       0xDA8F5F53u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"motelmanagercops",               "Behind on Payments",                 0x113004F1u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"coastguardstealhelis",           "Bird in the Hand",                   0x5FBE3853u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"bodybuilderworkout",             "Blood Sweat and Gear",               0xA4DEC62Cu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"cubanintro",                     "Boobie Time",                        0x0F640E77u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"motelmontage",                   "Breakfast Run",                      0xFC3B297Fu, true,  MissionTestTier::Untested,        true, -5366.9f,  3480.4f,  66.8f},
    {"clubtowerblock",                 "Bricked Up",                         0xA65B8A61u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"introbankaccount",               "Buck Me",                            0xC931F0B2u, true,  MissionTestTier::VerifiedWorking, true, -2689.2f, -6149.8f,   4.8f},
    {"safehouseflatpackfurniture",     "Building a Life",                    0x5FB89049u, true,  MissionTestTier::Untested,        true, -2350.1f, -5535.9f,   6.0f},
    {"robbergetawaydriverprep",        "Car Service",                        0xBC91D1CBu, true,  MissionTestTier::NoThread,        false,    0.0f,     0.0f,   0.0f},
    {"airportheistbondbeach",          "Cash Injections",                    0x583CA151u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairered",                 "Caught Slipping",                    0x5B0D6BE0u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairemotel",               "Checking Out",                       0x6B65EB07u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"moneykidnap",                    "Child's Play",                       0x345B1EE5u, true,  MissionTestTier::Untested,        true,  -476.2f,  -294.4f,   4.0f},
    {"pilotrecoverstash",              "Clean Up After Donnie",              0x00000000u, false, MissionTestTier::NoThread,        false,    0.0f,     0.0f,   0.0f},
    {"introplaneshepherd",             "Clear Skies",                        0x3422ABAEu, true,  MissionTestTier::KnownCrash,      false,    0.0f,     0.0f,   0.0f},
    {"airportheistdrone",              "Close Surveillance",                 0x8557B271u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"hangoutpartnerfreeroamintro",    "Coffee Break",                       0x6B65EB07u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"introprison",                    "Coming Home",                        0x33824F3Bu, true,  MissionTestTier::KnownCrash,      true, -2692.4f, -2952.0f,  12.4f},
    {"mny_car_live",                   "Company Cars",                       0x288DA332u, true,  MissionTestTier::VerifiedWorking, true,  1953.4f,  1573.6f,   4.5f},
    {"bankheistprepacquireexplosives", "Company Property",                   0x16B33AA7u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"clubvideo",                      "Cooties",                            0x00B2DF18u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"credit_check",                   "Credit Check",                       0x527EB29Cu, true,  MissionTestTier::VerifiedWorking, true,  -359.3f,  1693.6f,   3.3f},
    {"robberboatchase",                "Crosstown Traffic",                  0x244D0579u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairefun",                 "Day Release",                        0x87596796u, true,  MissionTestTier::VerifiedWorking, true, -2246.8f, -5273.6f,   4.0f},
    {"clubdeal",                       "Dealer's Choice",                    0x34A583C8u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"showroomtrailercardeliver",      "Delivery Day",                       0x69F864B4u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"airportheistdatahack",           "Delivery Method",                    0xD20F0F33u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"airportheistgangintegration",    "Dirty Work",                         0x8763E801u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairewheelchairescape",    "Discharge Time",                     0x03F19065u, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"coastguardsnifferdog",           "Doggie Bag",                         0x1D38B98Fu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"keysbosscleanup",                "Don Gone",                           0x002BBF65u, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"keysbossplanedinnerdate",        "Down to Earth",                      0x64780A5Cu, true,  MissionTestTier::NoThread,        true, -2547.6f, -5863.2f,   5.7f},
    {"antiquechase",                   "Dubious Provenance (Chase)",         0x5B8515CFu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"antiquegive",                    "Dubious Provenance (Give)",          0x00000000u, false, MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"antiqueintro",                   "Dubious Provenance (Intro)",         0x78A17F6Au, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"antiquerecover",                 "Dubious Provenance (Recover)",       0x00000000u, false, MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"antiquesearch",                  "Dubious Provenance (Search)",        0xB17A0668u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"safehousemovefurniture",         "Feng Shui",                          0x385D19D0u, true,  MissionTestTier::VerifiedWorking, true, -2351.5f, -5526.7f,   7.6f},
    {"robbergetawaydriver",            "First Impressions",                  0x33824F3Bu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"clubgetevidence",                "Fresh Evidence",                     0x469AE579u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"airportheistcateringtruck",      "Fully Catered",                      0xA077DF16u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"gunshoptutorial",                "Gear Up",                            0x7232F359u, true,  MissionTestTier::NoThread,        false,    0.0f,     0.0f,   0.0f},
    {"moteldrivetotown",               "Girls' Trip",                        0xA531E517u, true,  MissionTestTier::NoThread,        false,    0.0f,     0.0f,   0.0f},
    {"gone_fishing",                   "Gone Fishing",                       0x33824F3Bu, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"clublaunchparty",                "Headliners",                         0x2B3A99C3u, true,  MissionTestTier::Untested,        true,  1965.1f,  1165.9f,   6.3f},
    {"airportheisttailbodybuilders",   "Heavy Lifting",                      0x33824F3Bu, true,  MissionTestTier::Untested,        true,  -610.6f,   739.5f,   3.8f},
    {"dealermissingperson",            "Here, Kitty Kitty",                  0xC66EEA94u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"keysbossradarstation",           "Hey Arnold!",                        0x5032F67Cu, true,  MissionTestTier::VerifiedWorking, true, -2741.2f, -6418.5f,   5.3f},
    {"bankheistpreppickupbombs",       "Hidden Charges",                     0x78A539E2u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairehouseattack",         "Home Sweet Home",                    0xA5EE01D0u, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"billionairevisitlawyer",         "Honest Abe",                         0x3359D291u, true,  MissionTestTier::Untested,        true,  -549.4f,   188.9f,   2.6f},
    {"treasurehuntercharter",          "Island Dreams",                      0x8B218CAAu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"keysmodshoptutorial",            "Just a Scratch",                     0xD16AEB92u, true,  MissionTestTier::NoThread,        false,    0.0f,     0.0f,   0.0f},
    {"motelshoppinglist",              "Just Moved In",                      0x27EB33D7u, true,  MissionTestTier::KnownCrash,      false,    0.0f,     0.0f,   0.0f},
    {"keysbossshoprent",               "Lab Fees",                           0xEE1C0C23u, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"dirtdiggerdatatheft",            "Lawyer Up",                          0x33824F3Bu, true,  MissionTestTier::NeedsLauncher,   false,    0.0f,     0.0f,   0.0f},
    {"airportheisttrainingmontage",    "Making Gainz",                       0x6DB6BC29u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"luciasmomhouseflip",             "Mami Knows Best",                    0xBFA9D4DFu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"robbergetvehicle",               "Meet the Heders",                    0x25FA704Fu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"mechanicintro",                  "Moses",                              0xE0D1FFF4u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"moneyhotelmeet",                 "Ocean Beach",                        0x8763E801u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"coastguardcargoship",            "Operation Savage Glory",             0x33824F3Bu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"motelspeaktomanager",            "Overnight Charges",                  0x0409ED64u, true,  MissionTestTier::Untested,        true, -5339.9f,  3508.6f,  67.4f},
    {"moneypartyhard",                 "Party Hard",                         0x21B69146u, true,  MissionTestTier::Untested,        true, -2697.9f,   -79.0f,   5.2f},
    {"clubheli",                       "Photo/Shoot",                        0x13AFE7E4u, true,  MissionTestTier::Untested,        true,  -850.0f, -1538.2f,   8.4f},
    {"keysbossneighborrent",           "Pipework",                           0x3B643C5Eu, true,  MissionTestTier::KnownCrash,      false,    0.0f,     0.0f,   0.0f},
    {"motelcheck",                     "Play Nurse",                         0x5D40B28Du, true,  MissionTestTier::Untested,        true, -5362.9f,  3483.1f,  67.2f},
    {"airportheistarmouredtruck",      "Power Play",                         0x7E1F8673u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"introcredits",                   "Prologue (Credits)",                 0x00000000u, false, MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"introprologue",                  "Prologue (Stage 1)",                 0x2ED3A984u, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"billionaireprecinctassault",     "Protective Custody",                 0x15ECD7EAu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"hangoutpartnerkeyscookout",      "Recalibration",                      0x24BF52EAu, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"clubstealcar",                   "Ride or Die",                        0x24BF52EAu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"bankheistprepstealsafe",         "Safe Word",                          0xCEEF416Bu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"bankheistpreprescuesafecracker", "Security Expert",                    0xBFA9D4DFu, true,  MissionTestTier::Untested,        true,   -54.7f,  3620.9f,   3.3f},
    {"bankheistsetup",                 "Sinfrontera National Bank",          0xB88073D9u, true,  MissionTestTier::Untested,        true,  -939.2f, -1250.3f,   4.9f},
    {"slam_dunk",                      "Slam Dunk",                          0xDF503D08u, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"luciasmomm7",                    "South Leonida Real Estate",          0xA80D4197u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"dealersyntheticscook",           "Spin on This",                       0xED466D90u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionaireconfront",            "Starting From Zero",                 0x33824F3Bu, true,  MissionTestTier::Untested,        true, -2173.7f, -1875.1f,   0.8f},
    {"robberdeathambush",              "Sunset",                             0xA9F4410Au, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"introairboat",                   "Swamped",                            0x26095281u, true,  MissionTestTier::VerifiedWorking, true, -2542.4f, -5829.3f,   5.4f},
    {"syntheticslab",                  "Take Out Kitty Litter",              0x00000000u, false, MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairemeetboss",            "Taking Liberties",                   0xBE41B95Au, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"airportheistrecruit",            "Team Building",                      0xE3346C3Eu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"bankheistfinale",                "The Cartel Heist",                   0x5257E213u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairefinale",              "The End of the Road (Finale)",       0xA024DD3Fu, true,  MissionTestTier::Untested,        true,  -150.2f,  -916.4f, 152.9f},
    {"billionairepenthouse",           "The End of the Road (Penthouse)",    0x3422ABAEu, true,  MissionTestTier::Untested,        true, -1575.8f,   635.2f,   3.9f},
    {"finalecontinue",                 "The End of the Road (Continue)",     0x00000000u, false, MissionTestTier::Untested,        true, -2545.0f, -5814.9f,   3.3f},
    {"bankheistprepcartelkidnap",      "The Missing Link",                   0xCE3E4642u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"motelmudclub",                   "Thrillbillies",                      0x19BC017Fu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"airportheistscope",              "Too Much Baggage",                   0x7A3EB6BCu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"clubscuffle",                    "Top Billing",                        0xB0B4E3AAu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"billionairepickup",              "Tourist Trap",                       0xEEB48D42u, true,  MissionTestTier::VerifiedWorking, true, -2352.3f, -5528.4f,   7.4f},
    {"dirtracerconvoyrobbery",         "Twist Wrist, Smash, Grab",           0x0D78EDD4u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"dealerintro",                    "Tyrone",                             0xFA84C3FCu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"keysbosscarcollateral",          "Unwanted Attention",                 0x7FEFABB6u, true,  MissionTestTier::VerifiedWorking, false,    0.0f,     0.0f,   0.0f},
    {"billionairepregnant",            "VC Baby",                            0x4B450F1Eu, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"airportheistfinale",             "VCIA Takedown",                      0x5F65CB86u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"clubpromoter",                   "Watch It",                           0x02689BC4u, true,  MissionTestTier::Untested,        false,    0.0f,     0.0f,   0.0f},
    {"clubmeet",                       "Welcome to Vice City",               0xF5C6C29Fu, true,  MissionTestTier::Untested,        true, -1324.7f, -1300.1f,  15.1f},
    {"motelwakeup",                    "What's in the Bag?",                 0x7EA21AF5u, true,  MissionTestTier::NoThread,        false,    0.0f,     0.0f,   0.0f},
}};

[[nodiscard]] inline const MissionEntry* find_mission_by_script_hash(uint32_t script_hash) noexcept {
    for (const auto& entry : kMissionCatalog) {
        if (entry.script_hash() == script_hash) {
            return &entry;
        }
    }
    return nullptr;
}

[[nodiscard]] inline std::size_t count_missions_by_tier(MissionTestTier tier) noexcept {
    std::size_t count = 0u;
    for (const auto& entry : kMissionCatalog) {
        if (entry.tier == tier) {
            ++count;
        }
    }
    return count;
}

// Stage selector & custom stage hash parser.
enum class StageSelectionMode : int {
    Stage1     = 0, // First objective stage, requires the managed stage-jump entry
    Stage0     = 1, // Opening stage (no stage-jump entry; works directly for Gone Fishing)
    CustomHash = 2, // User-provided 32-bit stage hash or stage name
};

[[nodiscard]] inline bool parse_stage_hash_input(std::string_view raw, uint32_t& out_hash) noexcept {
    std::size_t start = 0u;
    std::size_t end = raw.size();
    while (start < end && std::isspace(static_cast<unsigned char>(raw[start]))) {
        ++start;
    }
    while (end > start && std::isspace(static_cast<unsigned char>(raw[end - 1u]))) {
        --end;
    }
    if (start >= end) {
        out_hash = 0u;
        return false;
    }
    const std::string_view trimmed = raw.substr(start, end - start);
    if (trimmed.size() >= 3u && trimmed[0] == '0' && (trimmed[1] == 'x' || trimmed[1] == 'X')) {
        uint64_t acc = 0u;
        for (std::size_t i = 2u; i < trimmed.size(); ++i) {
            const unsigned char ch = static_cast<unsigned char>(trimmed[i]);
            uint32_t nib = 0u;
            if (ch >= '0' && ch <= '9') {
                nib = static_cast<uint32_t>(ch - '0');
            } else if (ch >= 'a' && ch <= 'f') {
                nib = static_cast<uint32_t>(10 + (ch - 'a'));
            } else if (ch >= 'A' && ch <= 'F') {
                nib = static_cast<uint32_t>(10 + (ch - 'A'));
            } else {
                out_hash = 0u;
                return false;
            }
            acc = (acc << 4u) | nib;
            if (acc > 0xFFFFFFFFULL) {
                out_hash = 0u;
                return false;
            }
        }
        out_hash = static_cast<uint32_t>(acc);
        return out_hash != 0u;
    }
    out_hash = natives::joaat32(trimmed);
    return out_hash != 0u;
}

[[nodiscard]] inline uint32_t resolve_selected_stage_hash(const MissionEntry& entry,
                                                          StageSelectionMode mode,
                                                          uint32_t custom_hash) noexcept {
    switch (mode) {
        case StageSelectionMode::Stage1:
            return entry.has_stage1 ? entry.stage1_hash : 0u;
        case StageSelectionMode::Stage0:
            return 0u;
        case StageSelectionMode::CustomHash:
            return custom_hash;
    }
    return 0u;
}

// ---------------------------------------------------------------------------
// Active Mission & Save-Safety Guard Engine
// ---------------------------------------------------------------------------
struct ScriptProgramInfo {
    bool     loaded = false;
    bool     has_first_entry = false;
    uint32_t script_hash = 0u;
    uint32_t entry_count = 0u;
    uint32_t first_entry_hash = 0u;
    uint32_t first_entry_pc = 0u;
    uint32_t first_entry_arg_count = 0u;
};

struct ActiveMissionThread {
    int32_t     thread_id = 0;
    uint32_t    script_hash = 0u;
    const char* mission_name = "";
    const char* script_name = "";
    bool        paused = false;
};

enum class MissionLaunchBlockReason {
    Allowed = 0,
    MissionFlagActive,
    MissionThreadRunning,
    TeardownCooldownActive,
    KnownCrashBlocked,
    ScriptNotInStore,
    RequiresManagedLaunchDescriptor,
    PayloadSizeMismatch,
    InvalidLaunchType,
};

struct MissionGuardInput {
    MissionTestTier tier = MissionTestTier::Untested;
    bool            allow_risky_missions = false;
    bool            mission_flag_active = false;
    bool            active_mission_thread_present = false;
    double          teardown_cooldown_remaining_sec = 0.0;
    bool            script_exists_in_store = true;
    uint32_t        entry_arg_count = 0u;
    bool            has_managed_launch_descriptor = false;
    // Passed through story_launch_allowed. Zero matches a descriptor-less replay.
    uint32_t        entry_flags = 0u;
    std::size_t     payload_bytes = 0u;
    uint16_t        type_size = 0u;
};

struct MissionGuardResult {
    MissionLaunchBlockReason reason = MissionLaunchBlockReason::Allowed;
    std::string              message;

    [[nodiscard]] bool allowed() const noexcept {
        return reason == MissionLaunchBlockReason::Allowed;
    }
};

[[nodiscard]] inline MissionGuardResult evaluate_mission_launch_guard(
    const MissionGuardInput& in) {
    if (in.mission_flag_active) {
        return {
            MissionLaunchBlockReason::MissionFlagActive,
            "Blocked: Active mission flag detected. Finish or exit the active mission first to protect your save."
        };
    }
    if (in.active_mission_thread_present) {
        return {
            MissionLaunchBlockReason::MissionThreadRunning,
            "Blocked: A story mission thread is already running. Exit it cleanly before launching another."
        };
    }
    if (in.teardown_cooldown_remaining_sec > 0.01) {
        const int secs = static_cast<int>(std::ceil(in.teardown_cooldown_remaining_sec));
        return {
            MissionLaunchBlockReason::TeardownCooldownActive,
            "Blocked: Wait " + std::to_string(secs) +
                "s for streaming teardown cooldown (prevents back-to-back mission restart crash)."
        };
    }
    if (in.tier == MissionTestTier::KnownCrash && !in.allow_risky_missions) {
        return {
            MissionLaunchBlockReason::KnownCrashBlocked,
            "Blocked: This mission is marked Known Crash on 1.0.2.1. Enable 'Allow Known-Risk Missions' to override."
        };
    }
    if (!in.script_exists_in_store) {
        return {
            MissionLaunchBlockReason::ScriptNotInStore,
            "Mission script hash was not found in the 1.0.2.1 streaming script store."
        };
    }
    switch (vise::core::story_launch_allowed(in.entry_arg_count, in.has_managed_launch_descriptor,
                                            in.entry_flags, in.payload_bytes, in.type_size)) {
    case vise::core::StoryLaunchDecision::need_descriptor:
        return {
            MissionLaunchBlockReason::RequiresManagedLaunchDescriptor,
            "Safe Guard: Script entry requires a same-session RAGE GC launch descriptor (0xD1BA5181F20C7C5C). "
            "Refusing null/unmanaged call to prevent crash; use 'Warp to Mission Start' to trigger it naturally."
        };
    case vise::core::StoryLaunchDecision::size_mismatch:
        return {
            MissionLaunchBlockReason::PayloadSizeMismatch,
            "Safe Guard: Script entry payload size mismatch. The bytes do not fit the program type."
        };
    case vise::core::StoryLaunchDecision::invalid_type:
        return {
            MissionLaunchBlockReason::InvalidLaunchType,
            "Safe Guard: Script entry type is not a single plain launch argument."
        };
    case vise::core::StoryLaunchDecision::allow:
        break;
    }
    return {MissionLaunchBlockReason::Allowed, "OK"};
}

// ---------------------------------------------------------------------------
// Single-Script Non-Blocking Async Streamer (NEVER mass-loads scripts!)
// ---------------------------------------------------------------------------
enum class MissionStreamPhase {
    Idle,
    StreamingScript,
    Ready,
    TimedOut,
    NotFound,
};

struct MissionStreamState {
    MissionStreamPhase phase = MissionStreamPhase::Idle;
    std::size_t        mission_index = 0u;
    uint32_t           script_hash = 0u;
    StageSelectionMode stage_mode = StageSelectionMode::Stage1;
    uint32_t           stage_hash = 0u;
    bool               launch_when_ready = false;
    bool               script_requested = false;
    double             elapsed_sec = 0.0;
};

enum class MissionStreamOutcome {
    NoChange,
    NotFound,
    Ready,
    TimedOut,
};

template <typename ExistsFn, typename LoadedFn, typename RequestFn, typename ReleaseFn>
[[nodiscard]] inline MissionStreamOutcome begin_mission_script_stream(
    MissionStreamState& st,
    std::size_t mission_index,
    StageSelectionMode stage_mode,
    uint32_t stage_hash,
    bool launch_when_ready,
    ExistsFn&& script_exists,
    LoadedFn&& script_loaded,
    RequestFn&& request_script,
    ReleaseFn&& release_script) {
    if (mission_index >= kMissionCatalog.size()) {
        st.phase = MissionStreamPhase::NotFound;
        return MissionStreamOutcome::NotFound;
    }
    const uint32_t target_hash = kMissionCatalog[mission_index].script_hash();
    if (st.script_requested && st.script_hash != 0u && st.script_hash != target_hash) {
        release_script(st.script_hash);
        st.script_requested = false;
    }
    st.mission_index = mission_index;
    st.script_hash = target_hash;
    st.stage_mode = stage_mode;
    st.stage_hash = stage_hash;
    st.launch_when_ready = launch_when_ready;
    st.elapsed_sec = 0.0;

    if (script_loaded(target_hash)) {
        st.phase = MissionStreamPhase::Ready;
        return MissionStreamOutcome::Ready;
    }
    if (!script_exists(target_hash)) {
        st.phase = MissionStreamPhase::NotFound;
        return MissionStreamOutcome::NotFound;
    }
    request_script(target_hash);
    st.script_requested = true;
    st.phase = MissionStreamPhase::StreamingScript;
    return MissionStreamOutcome::NoChange;
}

template <typename LoadedFn, typename ReleaseFn>
[[nodiscard]] inline MissionStreamOutcome advance_mission_stream_tick(
    MissionStreamState& st,
    double dt_sec,
    LoadedFn&& script_loaded,
    ReleaseFn&& release_script,
    double timeout_sec = kMissionStreamTimeoutSec) {
    if (st.phase != MissionStreamPhase::StreamingScript) {
        return MissionStreamOutcome::NoChange;
    }
    const double safe_dt = (std::isfinite(dt_sec) && dt_sec > 0.0) ? dt_sec : 0.0;
    st.elapsed_sec += safe_dt;
    if (script_loaded(st.script_hash)) {
        st.phase = MissionStreamPhase::Ready;
        return MissionStreamOutcome::Ready;
    }
    if (st.elapsed_sec >= timeout_sec) {
        if (st.script_requested && st.script_hash != 0u) {
            release_script(st.script_hash);
        }
        st.script_requested = false;
        st.phase = MissionStreamPhase::TimedOut;
        return MissionStreamOutcome::TimedOut;
    }
    return MissionStreamOutcome::NoChange;
}

// ---------------------------------------------------------------------------
// Live 1.0.2.1 Runtime Probes (implemented SEH-guarded in mission_replay.cpp)
// ---------------------------------------------------------------------------
[[nodiscard]] bool read_mission_flag_1021(bool& out_active) noexcept;
[[nodiscard]] bool inspect_loaded_script_program_1021(uint32_t script_hash,
                                                      ScriptProgramInfo& out_info) noexcept;

// Scans currently running script threads via verified 1.0.2.1 SCRIPT:: iterator natives
// and returns any thread whose script hash matches a story mission in kMissionCatalog.
[[nodiscard]] inline std::vector<ActiveMissionThread> scan_active_mission_threads(
    const natives::Invoker& inv) {
    std::vector<ActiveMissionThread> out;
    if (!inv.ready()) {
        return out;
    }
    inv.call<void>(natives::hash::SCRIPT_THREAD_ITERATOR_RESET);
    constexpr int kMaxThreadsToScan = 256;
    for (int i = 0; i < kMaxThreadsToScan; ++i) {
        const int32_t tid = inv.call<int32_t>(natives::hash::SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID);
        if (tid == 0) {
            break;
        }
        const uint32_t shash = inv.call<uint32_t>(natives::hash::GET_NAME_OF_SCRIPT_WITH_THIS_ID, tid);
        if (shash == 0u) {
            continue;
        }
        if (const MissionEntry* entry = find_mission_by_script_hash(shash)) {
            ActiveMissionThread amt{};
            amt.thread_id = tid;
            amt.script_hash = shash;
            amt.mission_name = entry->mission_name;
            amt.script_name = entry->script_name;
            out.push_back(amt);
        }
    }
    return out;
}

} // namespace vise_menu::missions
