#pragma once

// Portable, header-only logic for Wanted > Criminal Record & Heat.
// No native calls here: trainer.cpp maps each step to its LAW:: hash and
// invokes it on the script tick through the guarded invoker.

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>

namespace vise_menu {

// Timed law exemption durations offered by the menu (seconds).
inline constexpr std::array<int, 3> kLawExemptionSecondsChoices = {30, 60, 300};
inline constexpr int kDefaultLawExemptionIndex = 1;

[[nodiscard]] constexpr int clamp_law_exemption_index(int idx) noexcept {
    return std::clamp(idx, 0, static_cast<int>(kLawExemptionSecondsChoices.size()) - 1);
}

[[nodiscard]] constexpr int law_exemption_seconds_for_index(int idx) noexcept {
    return kLawExemptionSecondsChoices[static_cast<std::size_t>(clamp_law_exemption_index(idx))];
}

[[nodiscard]] inline std::string law_exemption_choice_label(int seconds) {
    if (seconds >= 60 && seconds % 60 == 0) {
        return std::to_string(seconds / 60) + " min";
    }
    return std::to_string(seconds) + " s";
}

// Ordered steps for "Wipe All Heat & ID": drop the record first, then the
// open crimes, then witness memory, then face/outfit recognition.
enum class HeatWipeStep : std::uint8_t {
    ClearCrimeRecord,
    AbsolveCrimes,
    AbsolveWitnesses,
    AbsolveRecognition,
};

inline constexpr std::array<HeatWipeStep, 4> kHeatWipePlan = {
    HeatWipeStep::ClearCrimeRecord,
    HeatWipeStep::AbsolveCrimes,
    HeatWipeStep::AbsolveWitnesses,
    HeatWipeStep::AbsolveRecognition,
};

[[nodiscard]] constexpr std::string_view heat_wipe_step_name(HeatWipeStep step) noexcept {
    switch (step) {
    case HeatWipeStep::ClearCrimeRecord:   return "Clear Crime Record";
    case HeatWipeStep::AbsolveCrimes:      return "Absolve Crimes";
    case HeatWipeStep::AbsolveWitnesses:   return "Absolve Witnesses";
    case HeatWipeStep::AbsolveRecognition: return "Absolve Recognition";
    }
    return "Unknown";
}

// CPed +0x5DD9 m_numLawPursuers is a uint8_t; clamp a stray return value.
inline constexpr std::uint32_t kMaxLawPursuersDisplay = 255u;

[[nodiscard]] inline std::string law_pursuers_label(std::uint32_t count) {
    return "Law pursuers: " + std::to_string(std::min(count, kMaxLawPursuersDisplay));
}

} // namespace vise_menu
