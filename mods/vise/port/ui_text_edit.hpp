#pragma once

// The one-line text field a slider turns into when the player Ctrl+clicks it, presses Enter on it or tabs to it, as
// Dear ImGui's SliderScalar does through TempInputScalar: the slider's value in its format ("%.3f", "%d"), all
// selected; what the player types applies to the value as soon as it parses; Enter or a click elsewhere keeps it,
// Escape puts the value back. Upstream passes no slider flags, so a typed value is not clamped to the slider's range.
//
// This file holds the editing itself (text, cursor, selection) and the number rules; OverlayUi draws the field and
// feeds it keys.

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <string_view>
#include <utility>

namespace vise::port {

// DataTypeFormatString with the slider's format, then ImStrTrimBlanks (TempInputScalar).
inline std::string slider_value_text(double value, bool is_int)
{
    char buf[64];
    if (is_int)
        std::snprintf(buf, sizeof(buf), "%d", static_cast<int>(value));
    else
        std::snprintf(buf, sizeof(buf), "%.3f", static_cast<double>(static_cast<float>(value)));
    std::string_view s(buf);
    while (!s.empty() && (s.front() == ' ' || s.front() == '\t'))
        s.remove_prefix(1u);
    while (!s.empty() && (s.back() == ' ' || s.back() == '\t'))
        s.remove_suffix(1u);
    return std::string(s);
}

// DataTypeApplyFromText for ImGuiDataType_Float ("%f") and ImGuiDataType_S32 ("%d"): leading blanks skipped, an
// empty or unreadable text leaves the value alone (false).
inline bool parse_slider_value(const std::string& text, bool is_int, double& out)
{
    const char* s = text.c_str();
    while (*s == ' ' || *s == '\t')
        ++s;
    if (*s == '\0')
        return false;
    if (is_int) {
        int v = 0;
        if (std::sscanf(s, "%d", &v) < 1)
            return false;
        out = static_cast<double>(v);
    } else {
        float v = 0.0f;
        if (std::sscanf(s, "%f", &v) < 1)
            return false;
        out = static_cast<double>(v);
    }
    return true;
}

// RoundScalarWithFormatT<float> with "%.3f": what a dragged or stepped float slider keeps.
inline float round_slider_float(float v)
{
    char buf[64];
    std::snprintf(buf, sizeof(buf), "%.3f", static_cast<double>(v));
    const char* p = buf;
    while (*p == ' ')
        ++p;
    return static_cast<float>(std::atof(p));
}

// Text, cursor and selection of the field, in code points. The selection runs from `anchor` to `cursor`.
class UiTextEdit {
public:
    // TempInputScalar's text buffer is 32 bytes with its terminator.
    static constexpr std::size_t max_bytes = 31u;

    void reset(std::string_view utf8)
    {
        text_.clear();
        for (std::size_t i = 0u; i < utf8.size();) {
            uint32_t c = 0u;
            i += decode(utf8, i, c);
            text_.push_back(c);
        }
        select_all();
    }

    const std::u32string& text() const { return text_; }
    std::size_t cursor() const { return cursor_; }
    std::size_t anchor() const { return anchor_; }
    bool has_selection() const { return anchor_ != cursor_; }
    std::size_t sel_begin() const { return anchor_ < cursor_ ? anchor_ : cursor_; }
    std::size_t sel_end() const { return anchor_ < cursor_ ? cursor_ : anchor_; }

    std::string utf8() const { return utf8(0u, text_.size()); }
    std::string utf8(std::size_t from, std::size_t to) const
    {
        std::string out;
        for (std::size_t i = from; i < to && i < text_.size(); ++i)
            append_utf8(out, text_[i]);
        return out;
    }

    void select_all()
    {
        anchor_ = 0u;
        cursor_ = text_.size();
    }

    // A character the player typed, after InputTextFilterCharacter with the flags TempInputScalar uses
    // (AutoSelectAll, LocalizeDecimalPoint): no control characters, DEL or private-use code points, and ',' reads
    // as the decimal point '.'. False when it was refused or the field is full.
    bool type(uint32_t c)
    {
        if (c < 0x20u || c == 0x7Fu || (c >= 0xE000u && c <= 0xF8FFu) || c > 0xFFFFu)
            return false;
        if (c == ',')
            c = '.';
        const std::size_t keep_bytes = utf8_size(0u, sel_begin()) + utf8_size(sel_end(), text_.size());
        if (keep_bytes + utf8_size_of(c) > max_bytes)
            return false;
        erase_selection();
        text_.insert(text_.begin() + static_cast<std::ptrdiff_t>(cursor_), c);
        anchor_ = ++cursor_;
        return true;
    }

    void backspace()
    {
        if (has_selection()) {
            erase_selection();
        } else if (cursor_ > 0u) {
            text_.erase(--cursor_, 1u);
            anchor_ = cursor_;
        }
    }

    void del()
    {
        if (has_selection()) {
            erase_selection();
        } else if (cursor_ < text_.size()) {
            text_.erase(cursor_, 1u);
        }
    }

    // STB_TEXTEDIT_K_LEFT / K_RIGHT: without Shift a selection collapses to its edge, else the cursor moves one.
    void left(bool shift)
    {
        if (shift) {
            if (cursor_ > 0u)
                --cursor_;
            return;
        }
        if (has_selection())
            cursor_ = sel_begin();
        else if (cursor_ > 0u)
            --cursor_;
        anchor_ = cursor_;
    }

    void right(bool shift)
    {
        if (shift) {
            if (cursor_ < text_.size())
                ++cursor_;
            return;
        }
        if (has_selection())
            cursor_ = sel_end();
        else if (cursor_ < text_.size())
            ++cursor_;
        anchor_ = cursor_;
    }

    void home(bool shift) { move_to(0u, shift); }
    void end(bool shift) { move_to(text_.size(), shift); }

    // A click at code point `at` (Shift keeps the selection's other end), or a drag to it.
    void click(std::size_t at, bool shift) { move_to(at, shift); }
    void drag(std::size_t at) { move_to(at, true); }

private:
    void move_to(std::size_t at, bool shift)
    {
        cursor_ = at < text_.size() ? at : text_.size();
        if (!shift)
            anchor_ = cursor_;
    }

    void erase_selection()
    {
        const std::size_t b = sel_begin();
        text_.erase(b, sel_end() - b);
        anchor_ = cursor_ = b;
    }

    static std::size_t utf8_size_of(uint32_t c) { return c < 0x80u ? 1u : c < 0x800u ? 2u : c < 0x10000u ? 3u : 4u; }

    std::size_t utf8_size(std::size_t from, std::size_t to) const
    {
        std::size_t n = 0u;
        for (std::size_t i = from; i < to && i < text_.size(); ++i)
            n += utf8_size_of(text_[i]);
        return n;
    }

    static void append_utf8(std::string& out, uint32_t c)
    {
        if (c < 0x80u) {
            out.push_back(static_cast<char>(c));
        } else if (c < 0x800u) {
            out.push_back(static_cast<char>(0xC0u | (c >> 6u)));
            out.push_back(static_cast<char>(0x80u | (c & 0x3Fu)));
        } else if (c < 0x10000u) {
            out.push_back(static_cast<char>(0xE0u | (c >> 12u)));
            out.push_back(static_cast<char>(0x80u | ((c >> 6u) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (c & 0x3Fu)));
        } else {
            out.push_back(static_cast<char>(0xF0u | (c >> 18u)));
            out.push_back(static_cast<char>(0x80u | ((c >> 12u) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | ((c >> 6u) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (c & 0x3Fu)));
        }
    }

    // One code point from `s` at `i`; returns the bytes used (at least 1, a bad byte reads as U+FFFD).
    static std::size_t decode(std::string_view s, std::size_t i, uint32_t& out)
    {
        const auto b0 = static_cast<uint8_t>(s[i]);
        std::size_t n = b0 < 0x80u ? 1u : (b0 >> 5u) == 0x6u ? 2u : (b0 >> 4u) == 0xEu ? 3u : (b0 >> 3u) == 0x1Eu ? 4u : 0u;
        if (n == 0u || i + n > s.size()) {
            out = 0xFFFDu;
            return 1u;
        }
        uint32_t c = n == 1u ? b0 : n == 2u ? (b0 & 0x1Fu) : n == 3u ? (b0 & 0x0Fu) : (b0 & 0x07u);
        for (std::size_t k = 1u; k < n; ++k) {
            const auto b = static_cast<uint8_t>(s[i + k]);
            if ((b & 0xC0u) != 0x80u) {
                out = 0xFFFDu;
                return 1u;
            }
            c = (c << 6u) | (b & 0x3Fu);
        }
        out = c;
        return n;
    }

    std::u32string text_;
    std::size_t cursor_ = 0u;
    std::size_t anchor_ = 0u;
};

} // namespace vise::port
