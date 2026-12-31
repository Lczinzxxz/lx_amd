#pragma once

#include <cstdint>
#include <optional>
#include <string_view>

// Portable logic for the Self menu's typed cash amounts and bucket transfers.
// No game or host calls here: the trainer reads balances with VISE::_ADD_CASH
// (delta 0), asks these helpers what to do, and sends the deltas itself.
namespace vise_menu::cash_logic {

inline constexpr int64_t kMinCashAmount = 1;
inline constexpr int64_t kMaxCashAmount = 999'999'999;

// Parses a typed amount: digits, an optional leading '$' and optional comma
// thousands separators ("1500", "$1,500", "1,000,000"). Surrounding spaces are
// ignored. Commas must group digits by three. Returns nullopt for anything
// else or for a value outside 1..999,999,999.
[[nodiscard]] constexpr std::optional<int64_t> parse_cash_amount(std::string_view text) noexcept {
    while (!text.empty() && (text.front() == ' ' || text.front() == '\t')) {
        text.remove_prefix(1);
    }
    while (!text.empty() && (text.back() == ' ' || text.back() == '\t')) {
        text.remove_suffix(1);
    }
    if (!text.empty() && text.front() == '$') {
        text.remove_prefix(1);
    }
    if (text.empty()) {
        return std::nullopt;
    }

    const bool grouped = text.find(',') != std::string_view::npos;
    int64_t value = 0;
    int group_digits = 0;
    bool first_group = true;
    for (const char c : text) {
        if (c == ',') {
            if (group_digits == 0 || (first_group ? group_digits > 3 : group_digits != 3)) {
                return std::nullopt;
            }
            first_group = false;
            group_digits = 0;
            continue;
        }
        if (c < '0' || c > '9') {
            return std::nullopt;
        }
        value = value * 10 + (c - '0');
        if (value > kMaxCashAmount) {
            return std::nullopt;
        }
        ++group_digits;
    }
    if (group_digits == 0 || (grouped && group_digits != 3) || value < kMinCashAmount) {
        return std::nullopt;
    }
    return value;
}

enum class CashTransferVerdict : int {
    Ok = 0,
    SameBucket,
    InvalidAmount,
    InsufficientFunds,
    OverDestinationCap,
};

struct CashTransferPlan {
    CashTransferVerdict verdict;
    int64_t from_after;
    int64_t to_after;
};

// Decides whether `amount` may move from one bucket to another. Refuses when
// the buckets match, the amount is outside 1..999,999,999, the source holds
// less than the amount, or the destination would end above `to_ceiling`
// (the wallet's safety cap, or the inventory ceiling for bank and stash).
[[nodiscard]] constexpr CashTransferPlan plan_cash_transfer(int from_bucket,
                                                            int to_bucket,
                                                            int64_t from_balance,
                                                            int64_t to_balance,
                                                            int64_t amount,
                                                            int64_t to_ceiling) noexcept {
    if (from_bucket == to_bucket) {
        return {CashTransferVerdict::SameBucket, from_balance, to_balance};
    }
    if (amount < kMinCashAmount || amount > kMaxCashAmount) {
        return {CashTransferVerdict::InvalidAmount, from_balance, to_balance};
    }
    if (from_balance < amount) {
        return {CashTransferVerdict::InsufficientFunds, from_balance, to_balance};
    }
    if (to_balance < 0 || to_balance > to_ceiling || amount > to_ceiling - to_balance) {
        return {CashTransferVerdict::OverDestinationCap, from_balance, to_balance};
    }
    return {CashTransferVerdict::Ok, from_balance - amount, to_balance + amount};
}

[[nodiscard]] constexpr const char* cash_transfer_verdict_text(CashTransferVerdict verdict) noexcept {
    switch (verdict) {
        case CashTransferVerdict::Ok:                 return "OK";
        case CashTransferVerdict::SameBucket:         return "From and To are the same bucket";
        case CashTransferVerdict::InvalidAmount:      return "Amount must be $1 to $999,999,999";
        case CashTransferVerdict::InsufficientFunds:  return "Not enough money in the From bucket";
        case CashTransferVerdict::OverDestinationCap: return "To bucket would go over its limit";
    }
    return "Unknown";
}

// A transfer is two VISE::_ADD_CASH calls: take from the source, then give to
// the destination. If the give fails (-1), the amount goes back to the source.
enum class CashTransferStep : int {
    Take = 0,       // _ADD_CASH(from, -amount)
    Give,           // _ADD_CASH(to, +amount)
    Rollback,       // _ADD_CASH(from, +amount)
    Done,           // both calls succeeded
    TakeFailed,     // nothing moved
    RolledBack,     // give failed, source restored
    RollbackFailed, // give failed and the source could not be restored
};

[[nodiscard]] constexpr bool cash_transfer_step_is_final(CashTransferStep step) noexcept {
    return step != CashTransferStep::Take && step != CashTransferStep::Give &&
           step != CashTransferStep::Rollback;
}

// The step after `step`, given that step's _ADD_CASH result (-1 on failure).
[[nodiscard]] constexpr CashTransferStep next_cash_transfer_step(CashTransferStep step,
                                                                 int64_t native_result) noexcept {
    const bool ok = native_result >= 0;
    switch (step) {
        case CashTransferStep::Take:     return ok ? CashTransferStep::Give : CashTransferStep::TakeFailed;
        case CashTransferStep::Give:     return ok ? CashTransferStep::Done : CashTransferStep::Rollback;
        case CashTransferStep::Rollback: return ok ? CashTransferStep::RolledBack : CashTransferStep::RollbackFailed;
        default:                         return step;
    }
}

// The _ADD_CASH delta a pending step sends; 0 for final steps.
[[nodiscard]] constexpr int64_t cash_transfer_step_delta(CashTransferStep step, int64_t amount) noexcept {
    switch (step) {
        case CashTransferStep::Take:     return -amount;
        case CashTransferStep::Give:     return amount;
        case CashTransferStep::Rollback: return amount;
        default:                         return 0;
    }
}

// True when a pending step books on the source bucket (Take, Rollback).
[[nodiscard]] constexpr bool cash_transfer_step_uses_source(CashTransferStep step) noexcept {
    return step == CashTransferStep::Take || step == CashTransferStep::Rollback;
}

} // namespace vise_menu::cash_logic
