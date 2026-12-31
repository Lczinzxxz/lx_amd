#pragma once

// Portable bounded action queue for local/DevBridge control of vise-menu
// (Issue #219). Enqueued from any thread (e.g., DevBridge HTTP / MCP or a
// future local control pipe) and drained on the D3D11/DX12 overlay thread
// before updating input-capture state.

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <string_view>

namespace vise::menu {

enum class DevActionKind : uint8_t {
    None = 0,
    Open,
    Close,
    Toggle,
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    RunAction,
};

struct DevAction {
    static constexpr std::size_t kMaxKeyLength = 160u;

    DevActionKind kind = DevActionKind::None;
    uint64_t seq = 0u;
    std::array<char, kMaxKeyLength + 1u> key{};

    [[nodiscard]] std::string_view key_view() const noexcept
    {
        return std::string_view(key.data(), ::strnlen(key.data(), kMaxKeyLength));
    }
};

enum class DevActionEnqueueResult : uint8_t {
    Accepted = 0,
    RejectedInvalid,
    DroppedFull,
};

inline constexpr std::string_view dev_action_kind_name(DevActionKind kind) noexcept
{
    switch (kind) {
    case DevActionKind::Open: return "open";
    case DevActionKind::Close: return "close";
    case DevActionKind::Toggle: return "toggle";
    case DevActionKind::Up: return "up";
    case DevActionKind::Down: return "down";
    case DevActionKind::Left: return "left";
    case DevActionKind::Right: return "right";
    case DevActionKind::Select: return "select";
    case DevActionKind::Back: return "back";
    case DevActionKind::RunAction: return "run";
    case DevActionKind::None:
    default: return "none";
    }
}

namespace detail {

constexpr char ascii_lower(char ch) noexcept
{
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch - 'A' + 'a') : ch;
}

constexpr bool ascii_is_space(char ch) noexcept
{
    return ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n';
}

constexpr std::string_view trim_ascii(std::string_view s) noexcept
{
    while (!s.empty() && ascii_is_space(s.front()))
        s.remove_prefix(1u);
    while (!s.empty() && ascii_is_space(s.back()))
        s.remove_suffix(1u);
    return s;
}

constexpr bool ascii_iequals(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0u; i < a.size(); ++i) {
        if (ascii_lower(a[i]) != ascii_lower(b[i]))
            return false;
    }
    return true;
}

} // namespace detail

inline constexpr DevActionKind parse_dev_action_kind(std::string_view raw) noexcept
{
    const std::string_view name = detail::trim_ascii(raw);
    if (detail::ascii_iequals(name, "open"))
        return DevActionKind::Open;
    if (detail::ascii_iequals(name, "close"))
        return DevActionKind::Close;
    if (detail::ascii_iequals(name, "toggle"))
        return DevActionKind::Toggle;
    if (detail::ascii_iequals(name, "up"))
        return DevActionKind::Up;
    if (detail::ascii_iequals(name, "down"))
        return DevActionKind::Down;
    if (detail::ascii_iequals(name, "left"))
        return DevActionKind::Left;
    if (detail::ascii_iequals(name, "right"))
        return DevActionKind::Right;
    if (detail::ascii_iequals(name, "select"))
        return DevActionKind::Select;
    if (detail::ascii_iequals(name, "back"))
        return DevActionKind::Back;
    if (detail::ascii_iequals(name, "run"))
        return DevActionKind::RunAction;
    return DevActionKind::None;
}

inline constexpr bool is_valid_dev_action_key(std::string_view key) noexcept
{
    if (key.empty() || key.size() > DevAction::kMaxKeyLength)
        return false;
    bool has_non_space = false;
    for (char ch : key) {
        const auto u = static_cast<unsigned char>(ch);
        if (u < 0x20u || u == 0x7Fu)
            return false;
        if (ch != ' ')
            has_non_space = true;
    }
    return has_non_space;
}

// Fixed-capacity, thread-safe FIFO ring buffer for remote/DevBridge menu
// actions. Never allocates on enqueue or drain; callbacks passed to drain()
// run outside the mutex so handlers cannot deadlock on re-entrant queries.
class MenuDevActionQueue {
public:
    static constexpr std::size_t kMaxPending = 32u;

    DevActionEnqueueResult enqueue(DevActionKind kind, std::string_view key = {}) noexcept
    {
        if (kind == DevActionKind::None)
            return DevActionEnqueueResult::RejectedInvalid;

        const std::string_view trimmed_key = detail::trim_ascii(key);
        if (kind == DevActionKind::RunAction) {
            if (!is_valid_dev_action_key(trimmed_key))
                return DevActionEnqueueResult::RejectedInvalid;
        } else if (!trimmed_key.empty()) {
            return DevActionEnqueueResult::RejectedInvalid;
        }

        std::lock_guard<std::mutex> lock(mutex_);
        if (count_ >= kMaxPending) {
            ++dropped_;
            return DevActionEnqueueResult::DroppedFull;
        }

        DevAction& slot = ring_[tail_];
        slot = {};
        slot.kind = kind;
        slot.seq = ++next_seq_;
        if (!trimmed_key.empty()) {
            std::memcpy(slot.key.data(), trimmed_key.data(), trimmed_key.size());
            slot.key[trimmed_key.size()] = '\0';
        }
        tail_ = (tail_ + 1u) % kMaxPending;
        ++count_;
        ++accepted_;
        return DevActionEnqueueResult::Accepted;
    }

    DevActionEnqueueResult enqueue_named(std::string_view kind_name,
                                         std::string_view key = {}) noexcept
    {
        return enqueue(parse_dev_action_kind(kind_name), key);
    }

    bool try_pop(DevAction& out) noexcept
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (count_ == 0u)
            return false;
        out = ring_[head_];
        head_ = (head_ + 1u) % kMaxPending;
        --count_;
        return true;
    }

    template <typename Fn>
    std::size_t drain(Fn&& fn)
    {
        std::array<DevAction, kMaxPending> snapshot{};
        std::size_t drained = 0u;
        {
            std::lock_guard<std::mutex> lock(mutex_);
            while (count_ > 0u) {
                snapshot[drained++] = ring_[head_];
                head_ = (head_ + 1u) % kMaxPending;
                --count_;
            }
        }
        for (std::size_t i = 0u; i < drained; ++i)
            fn(snapshot[i]);
        return drained;
    }

    void clear() noexcept
    {
        std::lock_guard<std::mutex> lock(mutex_);
        head_ = 0u;
        tail_ = 0u;
        count_ = 0u;
    }

    [[nodiscard]] std::size_t pending() const noexcept
    {
        std::lock_guard<std::mutex> lock(mutex_);
        return count_;
    }

    [[nodiscard]] uint64_t accepted() const noexcept
    {
        std::lock_guard<std::mutex> lock(mutex_);
        return accepted_;
    }

    [[nodiscard]] uint64_t dropped() const noexcept
    {
        std::lock_guard<std::mutex> lock(mutex_);
        return dropped_;
    }

private:
    mutable std::mutex mutex_;
    std::array<DevAction, kMaxPending> ring_{};
    std::size_t head_ = 0u;
    std::size_t tail_ = 0u;
    std::size_t count_ = 0u;
    uint64_t next_seq_ = 0u;
    uint64_t accepted_ = 0u;
    uint64_t dropped_ = 0u;
};

} // namespace vise::menu
