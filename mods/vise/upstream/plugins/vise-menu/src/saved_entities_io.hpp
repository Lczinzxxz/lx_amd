#pragma once

#include "loadout_presets.hpp"

#include <charconv>
#include <iomanip>
#include <limits>
#include <locale>

namespace vise_menu::saved_entities {

// Saved garage holds 256 vehicles. File and node budgets are 4x the old 64-slot
// limits (2 MiB, 65536 nodes) so a full garage of richly customized vehicles
// still round-trips. Individual stores may use a lower entry cap.
inline constexpr std::size_t kMaxEntries = 256;
inline constexpr std::size_t kMaxFileBytes = 8 * 1024 * 1024;
inline constexpr std::size_t kMaxJsonNodes = 262144;
static_assert(kMaxEntries / 64 == 4);
static_assert(kMaxFileBytes / (2 * 1024 * 1024) == kMaxEntries / 64);
static_assert(kMaxJsonNodes / 65536 == kMaxEntries / 64);

// Persistence accepts only complete documents. Keep number tokens intact so model
// hashes can round-trip without conversion through a floating-point JSON number.
struct Value {
    std::string key;
    std::string_view token;
    std::vector<Value> children;

    [[nodiscard]] const Value& operator[](std::string_view name) const {
        static const Value missing;
        const auto it = std::ranges::find(children, name, &Value::key);
        return is('{') && it != children.end() ? *it : missing;
    }

    [[nodiscard]] bool is(char type) const { return !token.empty() && token.front() == type; }
};

class Reader {
public:
    explicit Reader(std::string_view text) : text_(text) {}

    [[nodiscard]] bool parse(Value& root) {
        return text_.size() <= kMaxFileBytes && value(root, 0) && peek() == '\0' && pos_ == text_.size();
    }

private:
    char peek() {
        pos_ = text_.find_first_not_of(" \t\r\n", pos_);
        if (pos_ == std::string_view::npos) pos_ = text_.size();
        return pos_ < text_.size() ? text_[pos_] : '\0';
    }

    bool take(char token) {
        if (peek() != token) return false;
        ++pos_;
        return true;
    }

    bool quoted(std::string& out) {
        const auto start = pos_;
        for (auto i = start + 1; i < text_.size(); ++i) {
            const char ch = text_[i];
            if (ch == '"') return menu_settings_detail::parse_quoted_string(text_, pos_, out);
            if (static_cast<unsigned char>(ch) < 0x20) return false;
            if (ch == '\\' && (++i == text_.size() || std::string_view{"\"\\/nrt"}.find(text_[i]) == std::string_view::npos)) {
                return false;
            }
        }
        return false;
    }

    bool value(Value& out, unsigned depth) {
        if (depth > 8 || ++nodes_ > kMaxJsonNodes) return false;
        const auto ch = peek();
        const auto start = pos_;
        if (ch == '{' || ch == '[') {
            ++pos_;
            const char end = ch == '{' ? '}' : ']';
            if (!take(end)) {
                do {
                    Value member;
                    if (ch == '{' && (peek() != '"' || !quoted(member.key) || !take(':') ||
                        std::ranges::find(out.children, member.key, &Value::key) != out.children.end())) return false;
                    if (ch == '{' && out.children.size() >= 64) return false;
                    if (!value(member, depth + 1)) return false;
                    out.children.push_back(std::move(member));
                } while (take(','));
                if (!take(end)) return false;
            }
        } else if (ch == '"') {
            std::string ignored;
            if (!quoted(ignored)) return false;
        } else {
            const auto end = text_.find_first_of(" \t\r\n,}]", start);
            pos_ = std::min(end, text_.size());
            const auto token = text_.substr(start, pos_ - start);
            if (token != "true" && token != "false" && token != "null" && !number_token(token)) return false;
        }
        out.token = text_.substr(start, pos_ - start);
        return true;
    }

    static bool number_token(std::string_view s) {
        if (s.starts_with('-')) s.remove_prefix(1);
        const auto digits = [&] {
            const auto count = std::min(s.find_first_not_of("0123456789"), s.size());
            s.remove_prefix(count);
            return count != 0;
        };
        if (s.starts_with('0')) s.remove_prefix(1);
        else if (!digits()) return false;
        if (s.starts_with('.')) {
            s.remove_prefix(1);
            if (!digits()) return false;
        }
        if (s.starts_with('e') || s.starts_with('E')) {
            s.remove_prefix(1);
            if (s.starts_with('+') || s.starts_with('-')) s.remove_prefix(1);
            if (!digits()) return false;
        }
        return s.empty();
    }

    std::string_view text_;
    std::size_t pos_ = 0;
    std::size_t nodes_ = 0;
};

template <typename Number>
bool read(const Value& value, Number& out) {
    if (value.token.empty()) return false;
    const auto end = value.token.data() + value.token.size();
    const auto result = std::from_chars(value.token.data(), end, out);
    if (result.ec != std::errc{} || result.ptr != end) return false;
    if constexpr (std::is_floating_point_v<Number>) {
        return std::isfinite(out);
    } else {
        return true;
    }
}

inline bool read(const Value& value, bool& out) {
    if (value.token != "true" && value.token != "false") return false;
    out = value.token == "true";
    return true;
}

inline bool read(const Value& value, std::string& out) {
    std::size_t pos = 0;
    return value.is('"') && menu_settings_detail::parse_quoted_string(value.token, pos, out);
}

inline bool read_model_hash(const Value& value, uint64_t& hash) {
    std::string hex;
    if (!read(value, hex) || !hex.starts_with("0x") || hex.size() != 18) return false;
    const auto end = hex.data() + hex.size();
    const auto result = std::from_chars(hex.data() + 2, end, hash, 16);
    return result.ec == std::errc{} && result.ptr == end && hash != 0;
}

inline void write_model_hash(std::ostream& out, uint64_t hash) {
    out << "\"0x" << std::hex << std::setw(16) << std::setfill('0') << hash << std::dec << '"';
}

inline std::string quote(std::string_view value) {
    return '"' + menu_settings_detail::escape_json(value) + '"';
}

inline std::string clean_name(std::string_view name) {
    return loadout_detail::sanitize_name(name, 64);
}

template <typename Entry>
auto find(std::vector<Entry>& entries, std::string_view name) {
    const auto key = loadout_detail::to_lower_ascii(name);
    return std::ranges::find_if(entries, [&](const auto& entry) {
        return loadout_detail::to_lower_ascii(entry.name) == key;
    });
}

template <typename Entry>
bool decode(std::string_view raw, std::string_view key, std::vector<Entry>& entries,
            bool (*read_entry)(const Value&, Entry&), std::size_t max_entries,
            unsigned min_version = 1, unsigned max_version = 1) {
    Value root;
    unsigned version = 0;
    if (max_entries == 0 || max_entries > kMaxEntries) return false;
    if (!Reader(raw).parse(root) || !read(root["version"], version) ||
        version < min_version || version > max_version) return false;
    const auto& array = root[key];
    if (!array.is('[') || array.children.size() > max_entries) return false;
    std::vector<Entry> parsed;
    for (const auto& value : array.children) {
        Entry entry;
        if (!read_entry(value, entry) || entry.name.empty() || entry.name != clean_name(entry.name) ||
            find(parsed, entry.name) != parsed.end()) return false;
        parsed.push_back(std::move(entry));
    }
    entries = std::move(parsed);
    return true;
}

template <typename Entry>
std::string encode(const std::vector<Entry>& entries, std::string_view key,
                   void (*write_entry)(std::ostream&, const Entry&), unsigned version = 1) {
    std::ostringstream out;
    out.imbue(std::locale::classic());
    out << std::boolalpha << std::setprecision(std::numeric_limits<float>::max_digits10)
        << "{\n  \"version\": " << version << ",\n  " << quote(key) << ": [";
    for (std::size_t i = 0; i < entries.size(); ++i) {
        out << (i == 0 ? "\n    " : ",\n    ");
        write_entry(out, entries[i]);
    }
    out << "\n  ]\n}\n";
    return out.str();
}

template <typename Entry>
class Store {
public:
    Store(std::wstring_view filename, std::string_view key, bool (*reader)(const Value&, Entry&),
          void (*writer)(std::ostream&, const Entry&), std::size_t max_entries = kMaxEntries,
          unsigned write_version = 1, unsigned min_read_version = 1)
        : filename_(filename), key_(key), reader_(reader), writer_(writer),
          max_entries_(max_entries == 0 || max_entries > kMaxEntries ? kMaxEntries : max_entries),
          write_version_(write_version == 0 ? 1 : write_version),
          min_read_version_(min_read_version == 0 || min_read_version > write_version_ ? write_version_ : min_read_version) {}

    [[nodiscard]] std::size_t limit() const { return max_entries_; }

    [[nodiscard]] bool load(const std::filesystem::path& directory) {
        path_ = directory / filename_;
        writable_ = false;
        if (!menu_settings_detail::is_safe_settings_path(path_)) return false;
        std::error_code ec;
        const auto size = std::filesystem::file_size(path_, ec);
        if (ec == std::errc::no_such_file_or_directory) {
            entries_.clear();
            return writable_ = true;
        }
        if (ec || size > kMaxFileBytes) return false;
        std::ifstream in(path_, std::ios::binary);
        std::string raw(static_cast<std::size_t>(size), '\0');
        if (!in.read(raw.data(), static_cast<std::streamsize>(raw.size())) ||
            in.peek() != std::char_traits<char>::eof() || in.bad()) return false;
        writable_ = decode(raw, key_, entries_, reader_, max_entries_, min_read_version_, write_version_);
        return writable_;
    }

    [[nodiscard]] const std::vector<Entry>& entries() const { return entries_; }

    [[nodiscard]] bool put(Entry entry, bool overwrite = false) {
        entry.name = clean_name(entry.name);
        if (entry.name.empty()) return false;
        auto updated = entries_;
        const auto it = find(updated, entry.name);
        if (overwrite) {
            if (it == updated.end()) return false;
            entry.name = it->name;
            *it = std::move(entry);
        } else {
            if (it != updated.end() || updated.size() >= max_entries_) return false;
            updated.push_back(std::move(entry));
        }
        return commit(std::move(updated));
    }

    [[nodiscard]] bool rename(std::string_view name, std::string_view new_name) {
        auto updated = entries_;
        const auto it = find(updated, name);
        if (it == updated.end()) return false;
        it->name = clean_name(new_name);
        return commit(std::move(updated));
    }

    [[nodiscard]] bool erase(std::string_view name) {
        auto updated = entries_;
        const auto it = find(updated, name);
        if (it == updated.end()) return false;
        updated.erase(it);
        return commit(std::move(updated));
    }

private:
    bool commit(std::vector<Entry> updated) {
        if (!writable_) return false;
        const auto text = encode(updated, key_, writer_, write_version_);
        if (!decode(text, key_, updated, reader_, max_entries_, min_read_version_, write_version_) ||
            !menu_settings_detail::atomic_write_text_file(path_, text)) return false;
        entries_ = std::move(updated);
        return true;
    }

    std::wstring_view filename_;
    std::string_view key_;
    bool (*reader_)(const Value&, Entry&);
    void (*writer_)(std::ostream&, const Entry&);
    std::size_t max_entries_ = kMaxEntries;
    unsigned write_version_ = 1;
    unsigned min_read_version_ = 1;
    std::filesystem::path path_;
    std::vector<Entry> entries_;
    bool writable_ = false;
};

} // namespace vise_menu::saved_entities
