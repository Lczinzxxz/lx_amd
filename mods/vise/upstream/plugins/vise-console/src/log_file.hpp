#pragma once

#include <vise.h>

#include <algorithm>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <utility>

namespace vise::console {

// Strips a "[LEVEL] " prefix from a vise.log line and returns its level
// (`unprefixed` for a line without one).
inline vise_log_level_t parseLevel(std::string_view& line, vise_log_level_t unprefixed = VISE_LOG_INFO)
{
    static constexpr std::pair<std::string_view, vise_log_level_t> labels[] = {
        {"[TRACE] ", VISE_LOG_TRACE}, {"[DEBUG] ", VISE_LOG_DEBUG}, {"[INFO] ", VISE_LOG_INFO},
        {"[WARN] ", VISE_LOG_WARN}, {"[ERROR] ", VISE_LOG_ERROR}};
    for (const auto& [label, level] : labels) {
        if (line.starts_with(label)) {
            line.remove_prefix(label.size());
            return level;
        }
    }
    return unprefixed;
}

// Cuts text to at most max bytes without ending in half a UTF-8 sequence.
inline std::string_view cutUtf8(std::string_view text, size_t max)
{
    if (text.size() <= max)
        return text;
    text = text.substr(0, max);
    size_t lead = text.size();
    while (lead > 0 && (static_cast<unsigned char>(text[lead - 1]) & 0xC0u) == 0x80u)
        --lead;
    if (lead > 0) {
        const auto byte = static_cast<unsigned char>(text[lead - 1]);
        const size_t length = byte >= 0xF0u ? 4u : byte >= 0xE0u ? 3u : byte >= 0xC0u ? 2u : 1u;
        if (text.size() - (lead - 1) < length)
            text = text.substr(0, lead - 1);
    }
    return text;
}

// Hosts before ABI 1.7 have no read_log, so follow vise.log on disk instead.
class LogFile {
public:
    static constexpr uint64_t backlog = 16 * 1024, chunk = 64 * 1024;
    // Message bytes kept per line, as read_log keeps them; the "[LEVEL] "
    // prefix (at most 8 bytes) does not count.
    static constexpr size_t max_line = VISE_LOG_HISTORY_LINE_BYTES, prefix = 8;
    static constexpr size_t tail = 16; // Bytes before the cursor that must not change.

    explicit LogFile(std::filesystem::path path) : path_(std::move(path)) {}

    template <class Line>
    void poll(Line&& line)
    {
        std::ifstream file(path_, std::ios::binary);
        if (!file || !file.seekg(0, std::ios::end))
            return;
        const auto size = static_cast<uint64_t>(std::max<std::streamoff>(0, file.tellg()));
        if (first_) {
            const uint64_t start = size > backlog ? size - backlog : 0;
            std::string before;
            if (!readAt(file, start - std::min<uint64_t>(start, tail), start, before))
                return; // Try again on the next poll.
            first_ = false;
            offset_ = start;
            tail_ = std::move(before);
            // The first line read mid-file is cut off, unless the backlog starts
            // right after a line break.
            skip_ = !tail_.empty() && tail_.back() != '\n';
        } else {
            // The host recreates vise.log at startup. A new file is noticed when
            // it is shorter than the cursor or the bytes before the cursor
            // changed, whatever its size.
            std::string before;
            if (size < offset_ ||
                (readAt(file, offset_ - tail_.size(), offset_, before) && before != tail_))
                restart();
        }
        if (size <= offset_)
            return;
        std::string bytes;
        if (!readAt(file, offset_, offset_ + std::min(size - offset_, chunk), bytes))
            return;
        offset_ += bytes.size();
        tail_ += bytes;
        if (tail_.size() > tail)
            tail_.erase(0, tail_.size() - tail);
        for (const char c : bytes) {
            if (c == '\n') {
                cr_ = false; // A CR right before the line break is not part of the line.
                if (!std::exchange(skip_, false)) {
                    // The host prefixes every message, so a line without a prefix
                    // continues the one before it and keeps its level.
                    std::string_view text(partial_);
                    level_ = parseLevel(text, level_);
                    line(level_, cutUtf8(text, max_line));
                }
                partial_.clear();
                continue;
            }
            if (std::exchange(cr_, false))
                keep('\r'); // The CR was inside the line after all.
            if (c == '\r')
                cr_ = true;
            else
                keep(c);
        }
    }

private:
    // A skipped line is not kept, and a longer one is cut: the rest is dropped
    // up to its end.
    void keep(char c)
    {
        if (!skip_ && partial_.size() < max_line + prefix)
            partial_ += c;
    }

    void restart()
    {
        offset_ = 0;
        tail_.clear();
        partial_.clear();
        skip_ = cr_ = false; // The new file starts on a line.
        level_ = VISE_LOG_INFO;
    }

    static bool readAt(std::ifstream& file, uint64_t from, uint64_t to, std::string& out)
    {
        out.assign(static_cast<size_t>(to - from), '\0');
        if (out.empty())
            return true;
        file.clear();
        return static_cast<bool>(file.seekg(static_cast<std::streamoff>(from))) &&
               static_cast<bool>(file.read(out.data(), static_cast<std::streamsize>(out.size())));
    }

    std::filesystem::path path_;
    uint64_t offset_ = 0;
    std::string tail_;    // The bytes just before offset_ (up to `tail`).
    std::string partial_; // The line read so far.
    bool first_ = true, skip_ = false, cr_ = false;
    vise_log_level_t level_ = VISE_LOG_INFO; // Of the last line read.
};

} // namespace vise::console
