#include "storage.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <charconv>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <limits>
#include <system_error>
#include <utility>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <cerrno>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace vise::luau {

namespace {

std::atomic<uint64_t> tmp_counter{0};

bool is_ascii_alpha(char ch) noexcept
{
    return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z');
}

bool is_ascii_digit(char ch) noexcept
{
    return ch >= '0' && ch <= '9';
}

char to_upper_ascii(char ch) noexcept
{
    if (ch >= 'a' && ch <= 'z')
        return static_cast<char>(ch - 'a' + 'A');
    return ch;
}

bool is_windows_reserved_name(std::string_view stem) noexcept
{
    // Strip anything after the first dot, because Windows treats "CON.txt" as reserved too.
    const std::size_t dot = stem.find('.');
    const std::string_view base = (dot == std::string_view::npos) ? stem : stem.substr(0, dot);
    if (base.empty() || base.size() > 4u)
        return false;

    std::string upper;
    upper.reserve(base.size());
    for (char ch : base)
        upper.push_back(to_upper_ascii(ch));

    if (upper == "CON" || upper == "PRN" || upper == "AUX" || upper == "NUL")
        return true;
    if (upper.size() == 4u &&
        (upper.starts_with("COM") || upper.starts_with("LPT")) &&
        upper[3] >= '1' && upper[3] <= '9') {
        return true;
    }
    return false;
}

bool append_checked(std::string& out, std::string_view text, std::size_t max_bytes) noexcept
{
    if (text.size() > max_bytes || out.size() > max_bytes - text.size())
        return false;
    try {
        out.append(text.data(), text.size());
        return true;
    } catch (...) {
        return false;
    }
}

bool append_char_checked(std::string& out, char ch, std::size_t max_bytes) noexcept
{
    if (out.size() >= max_bytes)
        return false;
    try {
        out.push_back(ch);
        return true;
    } catch (...) {
        return false;
    }
}

bool serialize_string(std::string_view text, std::string& out, std::size_t max_bytes) noexcept
{
    static constexpr char hex[] = "0123456789abcdef";
    if (!append_char_checked(out, '"', max_bytes))
        return false;
    for (unsigned char ch : text) {
        switch (ch) {
        case '"':
            if (!append_checked(out, "\\\"", max_bytes))
                return false;
            break;
        case '\\':
            if (!append_checked(out, "\\\\", max_bytes))
                return false;
            break;
        case '\b':
            if (!append_checked(out, "\\b", max_bytes))
                return false;
            break;
        case '\f':
            if (!append_checked(out, "\\f", max_bytes))
                return false;
            break;
        case '\n':
            if (!append_checked(out, "\\n", max_bytes))
                return false;
            break;
        case '\r':
            if (!append_checked(out, "\\r", max_bytes))
                return false;
            break;
        case '\t':
            if (!append_checked(out, "\\t", max_bytes))
                return false;
            break;
        default:
            if (ch < 0x20u) {
                const char esc[6] = {
                    '\\', 'u', '0', '0',
                    hex[(ch >> 4u) & 0x0Fu],
                    hex[ch & 0x0Fu]
                };
                if (!append_checked(out, std::string_view(esc, sizeof(esc)), max_bytes))
                    return false;
            } else {
                if (!append_char_checked(out, static_cast<char>(ch), max_bytes))
                    return false;
            }
            break;
        }
    }
    return append_char_checked(out, '"', max_bytes);
}

bool serialize_number(double num, std::string& out, std::size_t max_bytes) noexcept
{
    if (!std::isfinite(num))
        return false;
    if (num == 0.0)
        num = 0.0; // Normalize -0.0 to 0

    // Emit exact integers cleanly without decimal suffix when in safe 53-bit range.
    constexpr double kMaxExactInt = 9007199254740992.0; // 2^53
    if (std::trunc(num) == num && num >= -kMaxExactInt && num <= kMaxExactInt) {
        const auto iv = static_cast<int64_t>(num);
        char buf[32]{};
        const auto res = std::to_chars(buf, buf + sizeof(buf), iv);
        if (res.ec != std::errc{})
            return false;
        return append_checked(out, std::string_view(buf, static_cast<std::size_t>(res.ptr - buf)),
                              max_bytes);
    }

    char buf[64]{};
#if defined(__cpp_lib_to_chars) && __cpp_lib_to_chars >= 201611L
    const auto res = std::to_chars(buf, buf + sizeof(buf), num);
    if (res.ec == std::errc{}) {
        return append_checked(out, std::string_view(buf, static_cast<std::size_t>(res.ptr - buf)),
                              max_bytes);
    }
#endif
    const int written = std::snprintf(buf, sizeof(buf), "%.17g", num);
    if (written <= 0 || static_cast<std::size_t>(written) >= sizeof(buf))
        return false;
    for (int i = 0; i < written; ++i) {
        if (buf[i] == ',')
            buf[i] = '.';
    }
    return append_checked(out, std::string_view(buf, static_cast<std::size_t>(written)), max_bytes);
}

bool serialize_value(const DataValue& val, std::string& out, std::size_t max_bytes,
                     std::size_t depth) noexcept;

bool serialize_object(const DataObject& obj, std::string& out, std::size_t max_bytes,
                      std::size_t depth) noexcept
{
    if (!append_char_checked(out, '{', max_bytes))
        return false;
    bool first = true;
    for (const auto& [key, value] : obj) {
        if (!first && !append_char_checked(out, ',', max_bytes))
            return false;
        first = false;
        if (!serialize_string(key, out, max_bytes) ||
            !append_char_checked(out, ':', max_bytes) ||
            !serialize_value(value, out, max_bytes, depth + 1u))
            return false;
    }
    return append_char_checked(out, '}', max_bytes);
}

bool serialize_value(const DataValue& val, std::string& out, std::size_t max_bytes,
                     std::size_t depth) noexcept
{
    if (depth > max_data_depth + 2u)
        return false;

    if (val.is_null())
        return append_checked(out, "null", max_bytes);
    if (val.is_bool())
        return append_checked(out, std::get<bool>(val.value) ? "true" : "false", max_bytes);
    if (val.is_number())
        return serialize_number(std::get<double>(val.value), out, max_bytes);
    if (val.is_string())
        return serialize_string(std::get<std::string>(val.value), out, max_bytes);

    if (val.is_array()) {
        const auto& arr = std::get<DataArray>(val.value);
        if (!append_char_checked(out, '[', max_bytes))
            return false;
        for (std::size_t i = 0; i < arr.size(); ++i) {
            if (i > 0u && !append_char_checked(out, ',', max_bytes))
                return false;
            if (!serialize_value(arr[i], out, max_bytes, depth + 1u))
                return false;
        }
        return append_char_checked(out, ']', max_bytes);
    }

    if (val.is_object())
        return serialize_object(std::get<DataObject>(val.value), out, max_bytes, depth);

    return false;
}

class JsonParser {
public:
    static constexpr std::size_t hard_max_depth = 64u;

    JsonParser(std::string_view input, std::size_t max_depth, std::size_t max_nodes) noexcept
        : input_(input), max_depth_(std::min(max_depth, hard_max_depth)), max_nodes_(max_nodes)
    {
    }

    bool parse_storage(DataValue& out) noexcept
    {
        storage_root_ = true;
        return parse(out);
    }

    bool parse(DataValue& out) noexcept
    {
        try {
            if (pos_ == 0u && input_.size() >= 3u &&
                static_cast<unsigned char>(input_[0]) == 0xEFu &&
                static_cast<unsigned char>(input_[1]) == 0xBBu &&
                static_cast<unsigned char>(input_[2]) == 0xBFu) {
                pos_ = 3u;
            }
            skip_ws();
            DataValue parsed;
            if (!parse_value(parsed, 0u))
                return false;
            skip_ws();
            if (pos_ != input_.size())
                return false;
            out = std::move(parsed);
            return true;
        } catch (...) {
            return false;
        }
    }

private:
    void skip_ws() noexcept
    {
        while (pos_ < input_.size()) {
            const char ch = input_[pos_];
            if (ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n')
                ++pos_;
            else
                break;
        }
    }

    bool peek(char& ch) const noexcept
    {
        if (pos_ >= input_.size())
            return false;
        ch = input_[pos_];
        return true;
    }

    bool consume(std::string_view lit) noexcept
    {
        if (input_.size() - pos_ < lit.size())
            return false;
        if (input_.substr(pos_, lit.size()) != lit)
            return false;
        pos_ += lit.size();
        return true;
    }

    bool parse_hex4(uint32_t& out) noexcept
    {
        if (input_.size() - pos_ < 4u)
            return false;
        uint32_t val = 0;
        for (std::size_t i = 0; i < 4u; ++i) {
            const char ch = input_[pos_++];
            uint32_t d = 0;
            if (ch >= '0' && ch <= '9')
                d = static_cast<uint32_t>(ch - '0');
            else if (ch >= 'a' && ch <= 'f')
                d = 10u + static_cast<uint32_t>(ch - 'a');
            else if (ch >= 'A' && ch <= 'F')
                d = 10u + static_cast<uint32_t>(ch - 'A');
            else
                return false;
            val = (val << 4u) | d;
        }
        out = val;
        return true;
    }

    static void append_utf8(std::string& out, uint32_t cp)
    {
        if (cp <= 0x7Fu) {
            out.push_back(static_cast<char>(cp));
        } else if (cp <= 0x7FFu) {
            out.push_back(static_cast<char>(0xC0u | (cp >> 6u)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp <= 0xFFFFu) {
            out.push_back(static_cast<char>(0xE0u | (cp >> 12u)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        } else if (cp <= 0x10FFFFu) {
            out.push_back(static_cast<char>(0xF0u | (cp >> 18u)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 12u) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
            out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
        }
    }

    bool parse_string(std::string& out)
    {
        if (pos_ >= input_.size() || input_[pos_] != '"')
            return false;
        ++pos_;
        out.clear();
        while (pos_ < input_.size()) {
            const char ch = input_[pos_++];
            if (ch == '"')
                return true;
            if (static_cast<unsigned char>(ch) < 0x20u)
                return false;
            if (ch == '\\') {
                if (pos_ >= input_.size())
                    return false;
                const char esc = input_[pos_++];
                switch (esc) {
                case '"': out.push_back('"'); break;
                case '\\': out.push_back('\\'); break;
                case '/': out.push_back('/'); break;
                case 'b': out.push_back('\b'); break;
                case 'f': out.push_back('\f'); break;
                case 'n': out.push_back('\n'); break;
                case 'r': out.push_back('\r'); break;
                case 't': out.push_back('\t'); break;
                case 'u': {
                    uint32_t code = 0;
                    if (!parse_hex4(code))
                        return false;
                    if (code == 0u)
                        return false;
                    if (code >= 0xD800u && code <= 0xDBFFu) {
                        if (!consume("\\u"))
                            return false;
                        uint32_t low = 0;
                        if (!parse_hex4(low) || low < 0xDC00u || low > 0xDFFFu)
                            return false;
                        code = 0x10000u + (((code - 0xD800u) << 10u) | (low - 0xDC00u));
                    } else if (code >= 0xDC00u && code <= 0xDFFFu) {
                        return false;
                    }
                    append_utf8(out, code);
                    break;
                }
                default:
                    return false;
                }
            } else {
                out.push_back(ch);
            }
            if (out.size() > max_data_string_bytes)
                return false;
        }
        return false;
    }

    bool parse_number(double& out) noexcept
    {
        const std::size_t start = pos_;
        if (pos_ < input_.size() && input_[pos_] == '-')
            ++pos_;
        if (pos_ >= input_.size())
            return false;
        if (input_[pos_] == '0') {
            ++pos_;
        } else if (input_[pos_] >= '1' && input_[pos_] <= '9') {
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
        } else {
            return false;
        }
        if (pos_ < input_.size() && input_[pos_] == '.') {
            ++pos_;
            if (pos_ >= input_.size() || !is_ascii_digit(input_[pos_]))
                return false;
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
        }
        if (pos_ < input_.size() && (input_[pos_] == 'e' || input_[pos_] == 'E')) {
            ++pos_;
            if (pos_ < input_.size() && (input_[pos_] == '+' || input_[pos_] == '-'))
                ++pos_;
            if (pos_ >= input_.size() || !is_ascii_digit(input_[pos_]))
                return false;
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
        }

        const std::string_view token = input_.substr(start, pos_ - start);
        if (token.empty() || token.size() > 128u)
            return false;

        double val = 0.0;
#if defined(__cpp_lib_to_chars) && __cpp_lib_to_chars >= 201611L
        const auto res = std::from_chars(token.data(), token.data() + token.size(), val);
        if (res.ec == std::errc{} && res.ptr == token.data() + token.size() && std::isfinite(val)) {
            out = val;
            return true;
        }
        return false;
#else
        char copy[129]{};
        std::copy_n(token.data(), token.size(), copy);
        char* end = nullptr;
        val = std::strtod(copy, &end);
        if (end != copy + token.size() || !std::isfinite(val))
            return false;
        out = val;
        return true;
#endif
    }

    bool parse_value(DataValue& out, std::size_t depth)
    {
        if (depth > max_depth_ || ++nodes_ > max_nodes_)
            return false;
        skip_ws();
        char ch = 0;
        if (!peek(ch))
            return false;

        if (ch == 'n') {
            if (!consume("null"))
                return false;
            out = DataValue(nullptr);
            return true;
        }
        if (ch == 't') {
            if (!consume("true"))
                return false;
            out = DataValue(true);
            return true;
        }
        if (ch == 'f') {
            if (!consume("false"))
                return false;
            out = DataValue(false);
            return true;
        }
        if (ch == '"') {
            std::string str;
            if (!parse_string(str))
                return false;
            out = DataValue(std::move(str));
            return true;
        }
        if (ch == '-' || is_ascii_digit(ch)) {
            double num = 0.0;
            if (!parse_number(num))
                return false;
            out = DataValue(num);
            return true;
        }
        if (ch == '[') {
            if (depth >= max_depth_)
                return false;
            ++pos_;
            DataArray arr;
            skip_ws();
            if (peek(ch) && ch == ']') {
                ++pos_;
                out = DataValue(std::move(arr));
                return true;
            }
            while (true) {
                DataValue elem;
                if (!parse_value(elem, depth + 1u))
                    return false;
                arr.push_back(std::move(elem));
                skip_ws();
                if (!peek(ch))
                    return false;
                if (ch == ']') {
                    ++pos_;
                    out = DataValue(std::move(arr));
                    return true;
                }
                if (ch != ',')
                    return false;
                ++pos_;
            }
        }
        if (ch == '{') {
            if (depth >= max_depth_)
                return false;
            ++pos_;
            DataObject obj;
            skip_ws();
            if (peek(ch) && ch == '}') {
                ++pos_;
                out = DataValue(std::move(obj));
                return true;
            }
            while (true) {
                skip_ws();
                std::string key;
                if (!parse_string(key))
                    return false;
                skip_ws();
                if (!peek(ch) || ch != ':')
                    return false;
                ++pos_;
                if (obj.contains(key))
                    return false;
                if (storage_root_ && depth == 0u) {
                    // Scripts write independent values. One large value must not
                    // spend the next key's budget or make a valid save unreadable.
                    if (obj.size() >= max_storage_keys || !is_valid_storage_key(key))
                        return false;
                    nodes_ = 0u;
                }
                DataValue val;
                if (!parse_value(val, depth + 1u))
                    return false;
                if (!obj.emplace(std::move(key), std::move(val)).second)
                    return false;
                skip_ws();
                if (!peek(ch))
                    return false;
                if (ch == '}') {
                    ++pos_;
                    out = DataValue(std::move(obj));
                    return true;
                }
                if (ch != ',')
                    return false;
                ++pos_;
            }
        }
        return false;
    }

    std::string_view input_;
    std::size_t pos_ = 0;
    std::size_t max_depth_ = 0;
    std::size_t max_nodes_ = 0;
    std::size_t nodes_ = 0;
    bool storage_root_ = false;
};

std::filesystem::path normalize_dir_path(const std::filesystem::path& dir)
{
    std::filesystem::path normalized = dir.lexically_normal();
    while (!normalized.has_filename() && normalized.has_relative_path()) {
        std::filesystem::path parent = normalized.parent_path();
        if (parent == normalized)
            break;
        normalized = std::move(parent);
    }
    return normalized;
}

uint64_t current_process_id() noexcept
{
#ifdef _WIN32
    return static_cast<uint64_t>(::GetCurrentProcessId());
#else
    return static_cast<uint64_t>(::getpid());
#endif
}

bool read_bounded_regular_file(const std::filesystem::path& path, std::size_t max_bytes,
                               std::string& out, bool& not_found) noexcept
{
    not_found = false;
    out.clear();
    constexpr std::size_t max_safe_bytes =
        std::min<std::size_t>(
            std::numeric_limits<std::size_t>::max() - 1u,
            static_cast<std::size_t>(std::numeric_limits<std::streamsize>::max()) - 1u);
    if (max_bytes > max_safe_bytes)
        return false;
    try {
#if !defined(_WIN32)
        const int fd = ::open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
        if (fd < 0) {
            if (errno == ENOENT)
                not_found = true;
            return false;
        }
        struct FdGuard {
            int fd;
            ~FdGuard()
            {
                if (fd >= 0)
                    ::close(fd);
            }
        } guard{fd};

        struct stat st{};
        if (::fstat(fd, &st) != 0 || !S_ISREG(st.st_mode))
            return false;
        if (st.st_size < 0 || static_cast<uint64_t>(st.st_size) > static_cast<uint64_t>(max_bytes))
            return false;

        out.reserve(static_cast<std::size_t>(st.st_size));
        char buf[4096];
        while (true) {
            const std::size_t remaining = (max_bytes - out.size()) + 1u;
            const std::size_t want = std::min(sizeof(buf), remaining);
            const ssize_t n = ::read(fd, buf, want);
            if (n > 0) {
                out.append(buf, static_cast<std::size_t>(n));
                if (out.size() > max_bytes) {
                    out.clear();
                    return false;
                }
            } else if (n == 0) {
                return true;
            } else if (errno == EINTR) {
                continue;
            } else {
                out.clear();
                return false;
            }
        }
#else
        std::error_code ec;
        const auto status = std::filesystem::symlink_status(path, ec);
        if (status.type() == std::filesystem::file_type::not_found) {
            not_found = true;
            return false;
        }
        if (ec || std::filesystem::is_symlink(status) || !std::filesystem::is_regular_file(status))
            return false;

        const auto file_size = std::filesystem::file_size(path, ec);
        if (ec || file_size > max_bytes)
            return false;

        std::ifstream stream(path, std::ios::binary);
        if (!stream)
            return false;
        std::string contents(max_bytes + 1u, '\0');
        stream.read(contents.data(), static_cast<std::streamsize>(contents.size()));
        if (stream.bad())
            return false;
        const auto got = stream.gcount();
        if (!stream.eof() || got < 0 || static_cast<std::size_t>(got) > max_bytes)
            return false;
        contents.resize(static_cast<std::size_t>(got));
        out = std::move(contents);
        return true;
#endif
    } catch (...) {
        out.clear();
        return false;
    }
}

#ifndef _WIN32
bool sync_file(int fd) noexcept
{
    int result;
    do {
        result = ::fsync(fd);
    } while (result < 0 && errno == EINTR);
    return result == 0;
}

bool sync_directory(const std::filesystem::path& path) noexcept
{
    const int fd = ::open(path.empty() ? "." : path.c_str(),
                          O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0)
        return false;
    const bool synced = sync_file(fd);
    const int closed = ::close(fd);
    return synced && closed == 0;
}
#endif

bool write_temp_file_exclusive(const std::filesystem::path& dir, const std::string& base_name,
                               std::string_view data, std::filesystem::path& tmp_path_out, bool durable = false) noexcept
{
    try {
        const uint64_t pid = current_process_id();
        for (int attempt = 0; attempt < 16; ++attempt) {
            const uint64_t seq = tmp_counter.fetch_add(1u, std::memory_order_relaxed);
            std::filesystem::path candidate =
                dir / (base_name + ".tmp." + std::to_string(pid) + "." + std::to_string(seq));
#if !defined(_WIN32)
            const int fd =
                ::open(candidate.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
                       0600);
            if (fd < 0) {
                if (errno == EEXIST)
                    continue;
                return false;
            }

            bool ok = true;
            std::size_t written_total = 0u;
            while (written_total < data.size()) {
                const ssize_t n =
                    ::write(fd, data.data() + written_total, data.size() - written_total);
                if (n > 0) {
                    written_total += static_cast<std::size_t>(n);
                } else if (n < 0 && errno == EINTR) {
                    continue;
                } else {
                    ok = false;
                    break;
                }
            }
            if (ok && durable)
                ok = sync_file(fd);
            const int close_rc = ::close(fd);
            if (!ok || close_rc != 0) {
                ::unlink(candidate.c_str());
                return false;
            }
            tmp_path_out = std::move(candidate);
            return true;
#else
            const HANDLE handle = ::CreateFileW(candidate.c_str(), GENERIC_WRITE, 0, nullptr,
                                                CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
            if (handle == INVALID_HANDLE_VALUE) {
                if (::GetLastError() == ERROR_FILE_EXISTS)
                    continue;
                return false;
            }

            bool ok = true;
            std::size_t written_total = 0u;
            while (written_total < data.size()) {
                const std::size_t chunk =
                    std::min<std::size_t>(data.size() - written_total, 1024u * 1024u);
                DWORD written = 0u;
                if (!::WriteFile(handle, data.data() + written_total, static_cast<DWORD>(chunk),
                                 &written, nullptr) ||
                    written == 0u) {
                    ok = false;
                    break;
                }
                written_total += static_cast<std::size_t>(written);
            }
            if (ok && durable)
                ok = ::FlushFileBuffers(handle) != 0;
            const BOOL closed = ::CloseHandle(handle);
            if (!ok || !closed) {
                std::error_code rm_ec;
                std::filesystem::remove(candidate, rm_ec);
                return false;
            }
            tmp_path_out = std::move(candidate);
            return true;
#endif
        }
        return false;
    } catch (...) {
        return false;
    }
}

bool atomic_replace_file(const std::filesystem::path& tmp_path,
                         const std::filesystem::path& target_path,
                         bool durable = false) noexcept
{
#ifdef _WIN32
    // Readers without delete sharing can temporarily deny atomic replacement.
    const auto max_wait = std::chrono::milliseconds(durable ? 250 : 50);
    const DWORD flags = durable ? MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
                                : MOVEFILE_REPLACE_EXISTING;
    const auto start = std::chrono::steady_clock::now();
    for (unsigned attempt = 0;; ++attempt) {
        if (::MoveFileExW(tmp_path.c_str(), target_path.c_str(), flags))
            return true;
        const DWORD error = ::GetLastError();
        if (error != ERROR_ACCESS_DENIED && error != ERROR_SHARING_VIOLATION)
            return false;
        const DWORD attrs = ::GetFileAttributesW(target_path.c_str());
        if (attrs != INVALID_FILE_ATTRIBUTES &&
            (attrs & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)))
            return false;
        if (std::chrono::steady_clock::now() - start >= max_wait)
            return false;
        // A few yields for a reader that is about to close, then 1, 2, 4, 8, 8... ms.
        if (attempt < 4u)
            ::SwitchToThread();
        else
            ::Sleep(1u << std::min(attempt - 4u, 3u));
    }
#else
    (void)durable;
    std::error_code ec;
    std::filesystem::rename(tmp_path, target_path, ec);
    return !ec;
#endif
}

} // namespace

bool serialize_json(const DataValue& root, std::string& out, std::size_t max_bytes) noexcept
{
    out.clear();
    if (!serialize_value(root, out, max_bytes, 0u)) {
        out.clear();
        return false;
    }
    return true;
}

bool parse_json(std::string_view json, DataValue& out, std::size_t max_bytes,
                std::size_t max_depth, std::size_t max_nodes) noexcept
{
    if (json.empty() || json.size() > max_bytes)
        return false;
    JsonParser parser(json, max_depth, max_nodes);
    return parser.parse(out);
}

bool is_valid_storage_key(std::string_view key) noexcept
{
    if (key.empty() || key.size() > max_storage_key_bytes)
        return false;
    return key.find('\0') == std::string_view::npos;
}

std::optional<std::filesystem::path> resolve_storage_path(
    const std::filesystem::path& scripts_dir, std::string_view script_stem) noexcept
{
    try {
        if (scripts_dir.empty() || !scripts_dir.is_absolute())
            return std::nullopt;
        if (script_stem.empty() || script_stem.size() > max_storage_stem_bytes)
            return std::nullopt;
        if (script_stem.front() == '.' || script_stem.back() == '.')
            return std::nullopt;
        if (script_stem.find("..") != std::string_view::npos)
            return std::nullopt;

        for (char ch : script_stem) {
            if (!(is_ascii_alpha(ch) || is_ascii_digit(ch) || ch == '_' || ch == '-' || ch == '.'))
                return std::nullopt;
        }
        if (is_windows_reserved_name(script_stem))
            return std::nullopt;

        const std::filesystem::path normalized_dir = normalize_dir_path(scripts_dir);

        std::error_code ec;
        if (!std::filesystem::is_directory(normalized_dir, ec) || ec) {
            return std::nullopt;
        }

        const std::filesystem::path data_dir = normalized_dir / ".data";
        ec.clear();
        const auto data_status = std::filesystem::symlink_status(data_dir, ec);
        if (data_status.type() != std::filesystem::file_type::not_found) {
            if (ec || std::filesystem::is_symlink(data_status) ||
                !std::filesystem::is_directory(data_status)) {
                return std::nullopt;
            }
        }

        const std::string filename = std::string(script_stem) + ".json";
        const std::filesystem::path target = data_dir / filename;

        if (target.lexically_normal().parent_path() != data_dir.lexically_normal())
            return std::nullopt;

        ec.clear();
        const auto target_status = std::filesystem::symlink_status(target, ec);
        if (target_status.type() != std::filesystem::file_type::not_found) {
            if (ec || std::filesystem::is_symlink(target_status) ||
                !std::filesystem::is_regular_file(target_status)) {
                return std::nullopt;
            }
        }

        return target;
    } catch (...) {
        return std::nullopt;
    }
}

ScriptStorage::ScriptStorage(std::filesystem::path file_path, std::size_t max_bytes)
    : file_path_(std::move(file_path)),
      max_bytes_(std::clamp(max_bytes, std::size_t{4u * 1024u}, std::size_t{1024u * 1024u}))
{
}

ScriptStorage::ScriptStorage(DataObject entries, std::size_t limit, std::size_t bytes)
    : max_bytes_(limit), entries_(std::move(entries)), bytes_(bytes)
{
}

ScriptStorage::~ScriptStorage()
{
    if (writer_.joinable()) {
        {
            std::unique_lock lock(mutex_);
#ifdef VISE_STORAGE_TEST
            paused_ = false;
            changed_.notify_all();
#endif
            drain(lock);
            stopping_ = true;
        }
        changed_.notify_all();
        writer_.join();
    }
}

#ifdef VISE_STORAGE_TEST
void ScriptStorage::pause_writer(bool paused)
{
    std::lock_guard lock(mutex_);
    paused_ = paused;
    changed_.notify_all();
}

std::size_t ScriptStorage::replacement_count() const noexcept
{
    std::lock_guard lock(mutex_);
    return replacements_;
}
#endif

void ScriptStorage::ensure_writer()
{
    if (disk_backed() && !writer_.joinable())
        writer_ = std::thread(&ScriptStorage::write_loop, this);
}

void ScriptStorage::mark_dirty() noexcept
{
    if (!disk_backed())
        return;
    ++dirty_;
    failed_ = false;
    changed_.notify_all();
}

void ScriptStorage::write_loop() noexcept
{
    std::unique_lock lock(mutex_);
    for (;;) {
        changed_.wait(lock, [this] {
#ifdef VISE_STORAGE_TEST
            if (paused_)
                return false;
#endif
            return stopping_ || (!failed_ && written_ != dirty_);
        });
        if (stopping_)
            return;

        const auto generation = dirty_;
        const auto limit = entries_.empty() ? bytes_ : bytes_ - 1u;
        DataObject snapshot;
        try {
            snapshot = entries_;
        } catch (...) {
            failed_ = true;
            changed_.notify_all();
            continue;
        }
        lock.unlock();
        const auto saved = persist(snapshot, limit);
        snapshot.clear();
        lock.lock();
#ifdef VISE_STORAGE_TEST
        if (saved != SaveResult::failed)
            ++replacements_;
#endif
        if (saved == SaveResult::synced)
            written_ = generation;
        else if (generation == dirty_)
            failed_ = true;
        changed_.notify_all();
    }
}

bool ScriptStorage::drain(std::unique_lock<std::mutex>& lock) noexcept
{
    const auto finished = [this] { return written_ == dirty_ || failed_; };
    changed_.wait(lock, finished);
    if (failed_) {
        failed_ = false;
        changed_.notify_all();
        changed_.wait(lock, finished);
    }
    return !failed_;
}

bool ScriptStorage::flush() noexcept
{
    std::unique_lock lock(mutex_);
    return drain(lock);
}

void ScriptStorage::set_max_bytes(std::size_t max_bytes) noexcept
{
    std::lock_guard lock(mutex_);
    max_bytes_ = std::clamp(max_bytes, std::size_t{4u * 1024u}, std::size_t{1024u * 1024u});
}

ScriptStorage ScriptStorage::stage() const
{
    std::lock_guard lock(mutex_);
    return ScriptStorage(entries_, max_bytes_, bytes_);
}

bool ScriptStorage::commit(ScriptStorage&& staged) noexcept
{
    if (staged.disk_backed() || this == &staged)
        return false;
    try {
        auto candidate = staged.stage();
        std::unique_lock lock(mutex_);
        // Initialization is transactional. Drain prior saves before publishing a candidate.
        if (!drain(lock) || candidate.max_bytes_ != max_bytes_)
            return false;
        if (entries_ == candidate.entries_)
            return true;
        const auto size = candidate.entries_.empty() ? candidate.bytes_ : candidate.bytes_ - 1u;
        if (size > max_bytes_)
            return false;
        auto saved = SaveResult::synced;
        if (disk_backed()) {
            ensure_writer();
            saved = persist(candidate.entries_, size);
            if (saved == SaveResult::failed)
                return false;
        }
        entries_.swap(candidate.entries_);
        bytes_ = candidate.bytes_;
        // Once rename succeeded the candidate owns the save. Retry a failed directory sync.
        if (saved == SaveResult::replaced)
            mark_dirty();
        return true;
    } catch (...) {
        return false;
    }
}

bool ScriptStorage::load() noexcept
{
    std::unique_lock lock(mutex_);
    if (!drain(lock))
        return false;
    entries_.clear();
    bytes_ = 2;
    if (file_path_.empty())
        return true;

    try {
        std::string contents;
        bool not_found = false;
        if (!read_bounded_regular_file(file_path_, max_bytes_, contents, not_found))
            return not_found;
        if (contents.empty())
            return true;

        DataValue parsed;
        // The byte limit still applies to the whole store.
        JsonParser parser(contents, max_data_depth + 2u, max_storage_value_nodes);
        if (!parser.parse_storage(parsed) || !parsed.is_object())
            return false;
        std::string canonical;
        if (!serialize_json(parsed, canonical, std::numeric_limits<std::size_t>::max()))
            return false;
        entries_ = std::move(std::get<DataObject>(parsed.value));
        bytes_ = canonical.size() + (entries_.empty() ? 0u : 1u);
        return true;
    } catch (...) {
        entries_.clear();
        return false;
    }
}

std::optional<DataValue> ScriptStorage::get(std::string_view key) const noexcept
{
    if (!is_valid_storage_key(key))
        return std::nullopt;
    try {
        std::lock_guard lock(mutex_);
        const auto it = entries_.find(std::string(key));
        if (it != entries_.end())
            return it->second;
    } catch (...) {
    }
    return std::nullopt;
}

ScriptStorage::SaveResult ScriptStorage::persist(const DataObject& snapshot, std::size_t limit) noexcept
{
    try {
        std::string serialized;
        if (!serialize_object(snapshot, serialized, limit, 0u))
            return SaveResult::failed;

        std::error_code ec;
        const std::filesystem::path data_dir = file_path_.parent_path();
#ifndef _WIN32
        const auto scripts_dir = data_dir.parent_path();
#endif
        const auto dir_status = std::filesystem::symlink_status(data_dir, ec);
        if (dir_status.type() == std::filesystem::file_type::not_found) {
            ec.clear();
            if (!std::filesystem::create_directory(data_dir, ec) && ec)
                return SaveResult::failed;
            ec.clear();
            const auto created_status = std::filesystem::symlink_status(data_dir, ec);
            if (ec || std::filesystem::is_symlink(created_status) ||
                !std::filesystem::is_directory(created_status)) {
                return SaveResult::failed;
            }
        } else if (ec || std::filesystem::is_symlink(dir_status) ||
                   !std::filesystem::is_directory(dir_status)) {
            return SaveResult::failed;
        }

#ifndef _WIN32
        // Persist the directory entry as well when the first save creates .data.
        // sync_directory refuses links, and the configured scripts folder may be one.
        std::error_code root_ec;
        const auto real_scripts_dir =
            std::filesystem::canonical(scripts_dir.empty() ? "." : scripts_dir, root_ec);
        if (root_ec || !sync_directory(real_scripts_dir))
            return SaveResult::failed;
#endif

        ec.clear();
        const auto target_status = std::filesystem::symlink_status(file_path_, ec);
        if (target_status.type() != std::filesystem::file_type::not_found) {
            if (ec || std::filesystem::is_symlink(target_status) ||
                !std::filesystem::is_regular_file(target_status)) {
                return SaveResult::failed;
            }
        }

        std::filesystem::path tmp_path;
        if (!write_temp_file_exclusive(data_dir, file_path_.filename().string(), serialized,
                                       tmp_path, true)) {
            return SaveResult::failed;
        }

        if (!atomic_replace_file(tmp_path, file_path_, true)) {
            std::filesystem::remove(tmp_path, ec);
            return SaveResult::failed;
        }
#ifndef _WIN32
        if (!sync_directory(data_dir))
            return SaveResult::replaced;
#endif
        return SaveResult::synced;
    } catch (...) {
        return SaveResult::failed;
    }
}

bool contains_nul_string(const DataValue& value) noexcept
{
    if (const auto* text = std::get_if<std::string>(&value.value))
        return text->find('\0') != std::string::npos;
    if (const auto* array = std::get_if<DataArray>(&value.value)) {
        return std::any_of(array->begin(), array->end(),
                           [](const DataValue& item) { return contains_nul_string(item); });
    }
    if (const auto* object = std::get_if<DataObject>(&value.value)) {
        return std::any_of(object->begin(), object->end(), [](const auto& entry) {
            return entry.first.find('\0') != std::string::npos || contains_nul_string(entry.second);
        });
    }
    return false;
}

// Measure only the changed entry. The writer encodes the full map off-thread.
static std::optional<std::size_t> entry_bytes(std::string_view key, const DataValue& value,
                                              std::size_t limit) noexcept
{
    std::string encoded;
    if (!serialize_string(key, encoded, limit) || !serialize_value(value, encoded, limit, 1u))
        return std::nullopt;
    return encoded.size() + 2u; // colon and comma
}

bool ScriptStorage::set(std::string_view key, DataValue value) noexcept
{
    if (!is_valid_storage_key(key) || contains_nul_string(value))
        return false;
    if (value.is_null())
        return remove(key);

    try {
        std::lock_guard lock(mutex_);
        std::string name(key);
        const auto it = entries_.find(name);
        if (it == entries_.end() && entries_.size() >= max_storage_keys)
            return false;
        const auto old = it == entries_.end() ? std::optional<std::size_t>{0u}
                                              : entry_bytes(name, it->second, bytes_);
        const auto added = entry_bytes(name, value, max_bytes_);
        if (!old || !added)
            return false;
        const auto next = bytes_ - *old + *added;
        if (next - 1u > max_bytes_)
            return false;
        ensure_writer();
        entries_.insert_or_assign(std::move(name), std::move(value));
        bytes_ = next;
        mark_dirty();
        return true;
    } catch (...) {
        return false;
    }
}

bool ScriptStorage::remove(std::string_view key, bool missing_ok) noexcept
{
    if (!is_valid_storage_key(key))
        return false;
    try {
        std::lock_guard lock(mutex_);
        const auto it = entries_.find(std::string(key));
        if (it == entries_.end())
            return missing_ok;
        const auto old = entry_bytes(it->first, it->second, bytes_);
        if (!old || (entries_.size() > 1u && bytes_ - *old - 1u > max_bytes_))
            return false;
        ensure_writer();
        bytes_ -= *old;
        entries_.erase(it);
        mark_dirty();
        return true;
    } catch (...) {
        return false;
    }
}

bool ScriptStorage::clear() noexcept
{
    try {
        std::lock_guard lock(mutex_);
        ensure_writer();
        entries_.clear();
        bytes_ = 2;
        mark_dirty();
        return true;
    } catch (...) {
        return false;
    }
}

std::vector<std::string> ScriptStorage::keys() const
{
    std::lock_guard lock(mutex_);
    std::vector<std::string> out;
    out.reserve(entries_.size());
    for (const auto& entry : entries_)
        out.push_back(entry.first);
    return out;
}

namespace {
std::filesystem::path menu_bridge_directory;
}

void set_menu_bridge_dir(std::filesystem::path directory)
{
    menu_bridge_directory = std::move(directory);
}

std::optional<std::filesystem::path> resolve_menu_bridge_dir() noexcept
{
    try {
        if (!menu_bridge_directory.empty())
            return menu_bridge_directory;
#ifdef _WIN32
        wchar_t* local_app_data = nullptr;
        std::size_t len = 0u;
        if (_wdupenv_s(&local_app_data, &len, L"LOCALAPPDATA") == 0 && local_app_data != nullptr) {
            std::filesystem::path dir = std::filesystem::path(local_app_data) / L"VISE";
            std::free(local_app_data);
            if (dir.is_absolute())
                return dir;
        } else if (local_app_data != nullptr) {
            std::free(local_app_data);
        }
        std::error_code ec;
        const auto tmp = std::filesystem::temp_directory_path(ec);
        if (ec || tmp.empty())
            return std::nullopt;
        return tmp / L"VISE";
#else
        std::error_code ec;
        const auto tmp = std::filesystem::temp_directory_path(ec);
        if (ec || tmp.empty())
            return std::nullopt;
        return tmp / "VISE";
#endif
    } catch (...) {
        return std::nullopt;
    }
}

bool write_menu_bridge_json(std::string_view json_text,
                            const std::filesystem::path& bridge_dir_override) noexcept
{
    if (json_text.empty() || json_text.size() > max_menu_bridge_bytes)
        return false;
    if (json_text.find('\0') != std::string_view::npos)
        return false;

    DataValue parsed;
    if (!parse_json(json_text, parsed, max_menu_bridge_bytes) || !parsed.is_object())
        return false;

    try {
        std::filesystem::path dir;
        if (!bridge_dir_override.empty()) {
            if (!bridge_dir_override.is_absolute())
                return false;
            dir = normalize_dir_path(bridge_dir_override);
        } else {
            const auto resolved = resolve_menu_bridge_dir();
            if (!resolved)
                return false;
            dir = normalize_dir_path(*resolved);
        }

        std::error_code ec;
        const auto dir_status = std::filesystem::symlink_status(dir, ec);
        if (dir_status.type() == std::filesystem::file_type::not_found) {
            ec.clear();
            if (!std::filesystem::create_directories(dir, ec) && ec)
                return false;
            ec.clear();
            const auto created_status = std::filesystem::symlink_status(dir, ec);
            if (ec || std::filesystem::is_symlink(created_status) ||
                !std::filesystem::is_directory(created_status)) {
                return false;
            }
        } else if (ec || std::filesystem::is_symlink(dir_status) ||
                   !std::filesystem::is_directory(dir_status)) {
            return false;
        }

        const std::filesystem::path target = dir / "custom_menu.json";
        if (target.lexically_normal().parent_path() != dir.lexically_normal())
            return false;

        ec.clear();
        const auto target_status = std::filesystem::symlink_status(target, ec);
        if (target_status.type() != std::filesystem::file_type::not_found) {
            if (ec || std::filesystem::is_symlink(target_status) ||
                !std::filesystem::is_regular_file(target_status)) {
                return false;
            }
        }

        std::filesystem::path tmp_path;
        if (!write_temp_file_exclusive(dir, "custom_menu.json", json_text, tmp_path))
            return false;

        if (!atomic_replace_file(tmp_path, target)) {
            std::filesystem::remove(tmp_path, ec);
            return false;
        }
        return true;
    } catch (...) {
        return false;
    }
}

std::optional<std::string> read_menu_bridge_cmd_json(
    const std::filesystem::path& bridge_dir_override) noexcept
{
    try {
        std::filesystem::path dir;
        if (!bridge_dir_override.empty()) {
            if (!bridge_dir_override.is_absolute())
                return std::nullopt;
            dir = normalize_dir_path(bridge_dir_override);
        } else {
            const auto resolved = resolve_menu_bridge_dir();
            if (!resolved)
                return std::nullopt;
            dir = normalize_dir_path(*resolved);
        }

        std::error_code ec;
        const auto dir_status = std::filesystem::symlink_status(dir, ec);
        if (ec || std::filesystem::is_symlink(dir_status) ||
            !std::filesystem::is_directory(dir_status)) {
            return std::nullopt;
        }

        const std::filesystem::path target = dir / "custom_menu_cmd.json";
        if (target.lexically_normal().parent_path() != dir.lexically_normal())
            return std::nullopt;

        std::string contents;
        bool not_found = false;
        if (!read_bounded_regular_file(target, max_menu_bridge_bytes, contents, not_found) ||
            contents.empty()) {
            return std::nullopt;
        }

        return contents;
    } catch (...) {
        return std::nullopt;
    }
}

} // namespace vise::luau
