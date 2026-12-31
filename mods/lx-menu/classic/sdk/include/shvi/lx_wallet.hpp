#pragma once

#include <cstdint>

namespace shvi::lx_wallet {

inline constexpr char kBalanceNative[] = "LX_STORY_WALLET_BALANCE";
inline constexpr char kAddNative[] = "LX_STORY_WALLET_ADD";
inline constexpr std::int32_t kNormalCapacity = 20'000;
inline constexpr std::int32_t kExpandedCapacity = 99'999'999;
inline constexpr std::int32_t kMaxCredit = 10'000'000;

inline constexpr std::int32_t kNoInventory = -2;
inline constexpr std::int32_t kWaitForStory = -3;
inline constexpr std::int32_t kRefused = -4;
inline constexpr std::int32_t kGameError = -5;
inline constexpr std::int32_t kLimitUnavailable = -6;

}  // namespace shvi::lx_wallet
