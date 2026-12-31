#include <vise/log_history.hpp>

#include <vector>

namespace vise::core {

namespace {

// Cuts a line to max bytes without leaving half a UTF-8 sequence at its end.
std::string_view cut(std::string_view line, std::size_t max) noexcept
{
    if (line.size() <= max)
        return line;
    line = line.substr(0, max);
    std::size_t lead = line.size();
    while (lead > 0 && (static_cast<unsigned char>(line[lead - 1]) & 0xC0u) == 0x80u)
        --lead;
    if (lead > 0) {
        const auto byte = static_cast<unsigned char>(line[lead - 1]);
        const std::size_t length = byte >= 0xF0u ? 4u : byte >= 0xE0u ? 3u : byte >= 0xC0u ? 2u : 1u;
        if (line.size() - (lead - 1) < length)
            line = line.substr(0, lead - 1);
    }
    return line;
}

} // namespace

uint64_t LogHistory::append(vise_log_level_t level, std::string_view message) noexcept
{
    try {
        std::scoped_lock lock(mutex_);
        // One entry per line, so a multi-line message keeps its rows and each
        // line gets the byte limit. A trailing newline adds no empty line.
        std::size_t start = 0;
        do {
            std::size_t end = message.find('\n', start);
            if (end == std::string_view::npos)
                end = message.size();
            std::string_view line = message.substr(start, end - start);
            if (!line.empty() && line.back() == '\r')
                line.remove_suffix(1);
            line = cut(line, max_line_bytes);
            const uint64_t sequence = last_sequence_ + 1u;
            auto& slot = lines_[static_cast<std::size_t>(sequence % capacity)];
            slot.text.assign(line.data(), line.size());
            slot.sequence = sequence;
            slot.level = level;
            last_sequence_ = sequence;
            start = end + 1;
        } while (start < message.size());
        return last_sequence_;
    } catch (...) {
        return 0u;
    }
}

uint64_t LogHistory::read(uint64_t after_sequence, vise_log_line_fn fn, void* user) const noexcept
{
    std::vector<Line> batch;
    try {
        std::scoped_lock lock(mutex_);
        if (after_sequence >= last_sequence_)
            return after_sequence;
        const uint64_t oldest = last_sequence_ > capacity ? last_sequence_ - capacity + 1u : 1u;
        const uint64_t first = after_sequence + 1u > oldest ? after_sequence + 1u : oldest;
        batch.reserve(static_cast<std::size_t>(last_sequence_ - first + 1u));
        for (uint64_t sequence = first; sequence <= last_sequence_; ++sequence)
            batch.push_back(lines_[static_cast<std::size_t>(sequence % capacity)]);
    } catch (...) {
        return after_sequence;
    }
    uint64_t delivered = after_sequence;
    for (const auto& line : batch) {
        // A line whose callback throws still counts as delivered, so it is not repeated.
        delivered = line.sequence;
        if (!fn)
            continue;
        try {
            fn(user, line.sequence, line.level, {line.text.data(), line.text.size()});
        } catch (...) {
            break;
        }
    }
    return delivered;
}

uint64_t LogHistory::last_sequence() const noexcept
{
    std::scoped_lock lock(mutex_);
    return last_sequence_;
}

} // namespace vise::core
