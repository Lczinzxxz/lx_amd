#include <vise/dev_bridge.hpp>
#include <vise/social_feed.hpp>

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <winsock2.h>
#  include <ws2tcpip.h>
#  include <windows.h>
#else
#  include <arpa/inet.h>
#  include <cerrno>
#  include <netinet/in.h>
#  include <sys/select.h>
#  include <sys/socket.h>
#  include <sys/time.h>
#  include <unistd.h>
#endif

#include <algorithm>
#include <array>
#include <charconv>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

#if defined(PENGVIN_NATIVE)
namespace vise::port {
// port/dev_bridge_platform.cpp: a socket listening on the machine's 127.0.0.1:port, or -1 and error.
int dev_bridge_listen(uint16_t port, uint32_t backlog, std::string& error) noexcept;
} // namespace vise::port
#endif

namespace vise::core {
namespace {

constexpr std::size_t kMaxHttpHeaderBytes = 16u * 1024u;
constexpr std::size_t kMaxHttpBodyBytes = 512u * 1024u;
constexpr uint32_t kMaxConcurrentClients = 8u;
constexpr uint32_t kMaxImageExtent = 16384u;
constexpr uint64_t kMaxImagePixels = 64ull * 1024ull * 1024ull;
constexpr uint32_t kSocketTimeoutMs = 5000u;

#ifdef _WIN32
using NativeSocket = SOCKET;
constexpr NativeSocket kInvalidNativeSocket = INVALID_SOCKET;

NativeSocket to_native_socket(intptr_t raw) noexcept
{
    return (raw < 0) ? INVALID_SOCKET : static_cast<SOCKET>(raw);
}

intptr_t from_native_socket(NativeSocket sock) noexcept
{
    return (sock == INVALID_SOCKET) ? -1 : static_cast<intptr_t>(sock);
}

void close_native_socket(NativeSocket sock) noexcept
{
    if (sock != INVALID_SOCKET) {
        (void)shutdown(sock, SD_BOTH);
        (void)closesocket(sock);
    }
}

void set_socket_timeouts(NativeSocket sock, uint32_t ms) noexcept
{
    const DWORD tv = static_cast<DWORD>(ms);
    (void)setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char*>(&tv), sizeof(tv));
    (void)setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, reinterpret_cast<const char*>(&tv), sizeof(tv));
}
#else
using NativeSocket = int;
constexpr NativeSocket kInvalidNativeSocket = -1;

NativeSocket to_native_socket(intptr_t raw) noexcept
{
    return static_cast<int>(raw);
}

intptr_t from_native_socket(NativeSocket sock) noexcept
{
    return static_cast<intptr_t>(sock);
}

void close_native_socket(NativeSocket sock) noexcept
{
    if (sock >= 0) {
        (void)shutdown(sock, SHUT_RDWR);
        (void)close(sock);
    }
}

void set_socket_timeouts(NativeSocket sock, uint32_t ms) noexcept
{
    struct timeval tv{};
    tv.tv_sec = static_cast<long>(ms / 1000u);
    tv.tv_usec = static_cast<long>((ms % 1000u) * 1000u);
    (void)setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    (void)setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
}
#endif

// ---- Byte / CRC32 / Adler32 / PNG / Base64 helpers ----

void append_be32(std::vector<uint8_t>& out, uint32_t v)
{
    out.push_back(static_cast<uint8_t>((v >> 24u) & 0xFFu));
    out.push_back(static_cast<uint8_t>((v >> 16u) & 0xFFu));
    out.push_back(static_cast<uint8_t>((v >> 8u) & 0xFFu));
    out.push_back(static_cast<uint8_t>(v & 0xFFu));
}

const std::array<uint32_t, 256>& crc32_table() noexcept
{
    static const std::array<uint32_t, 256> table = []() noexcept {
        std::array<uint32_t, 256> t{};
        for (uint32_t n = 0u; n < 256u; ++n) {
            uint32_t c = n;
            for (int k = 0; k < 8; ++k) {
                if ((c & 1u) != 0u)
                    c = 0xEDB88320u ^ (c >> 1u);
                else
                    c >>= 1u;
            }
            t[n] = c;
        }
        return t;
    }();
    return table;
}

uint32_t crc32_update(uint32_t crc, const uint8_t* data, std::size_t len) noexcept
{
    const auto& table = crc32_table();
    uint32_t c = crc;
    for (std::size_t i = 0u; i < len; ++i)
        c = table[(c ^ data[i]) & 0xFFu] ^ (c >> 8u);
    return c;
}

uint32_t reverse_bits(uint32_t code, int bit_count) noexcept
{
    uint32_t rev = 0u;
    for (int i = 0; i < bit_count; ++i) {
        rev = (rev << 1u) | (code & 1u);
        code >>= 1u;
    }
    return rev;
}

struct BitWriter {
    std::vector<uint8_t>& out;
    uint64_t bit_buf = 0u;
    int bit_count = 0;

    void write_bits(uint32_t val, int count)
    {
        bit_buf |= (static_cast<uint64_t>(val) << bit_count);
        bit_count += count;
        while (bit_count >= 8) {
            out.push_back(static_cast<uint8_t>(bit_buf & 0xFFu));
            bit_buf >>= 8u;
            bit_count -= 8;
        }
    }

    void write_fixed_litlen(uint32_t sym)
    {
        if (sym <= 143u) {
            write_bits(reverse_bits(0x30u + sym, 8), 8);
        } else if (sym <= 255u) {
            write_bits(reverse_bits(0x190u + (sym - 144u), 9), 9);
        } else if (sym <= 279u) {
            write_bits(reverse_bits(sym - 256u, 7), 7);
        } else {
            write_bits(reverse_bits(0xC0u + (sym - 280u), 8), 8);
        }
    }

    void write_fixed_match(uint32_t length, uint32_t distance)
    {
        static constexpr std::array<uint16_t, 29> kLenBase = {
            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31,
            35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258
        };
        static constexpr std::array<uint8_t, 29> kLenExtra = {
            0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2,
            3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0
        };
        static constexpr std::array<uint16_t, 30> kDistBase = {
            1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193,
            257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577
        };
        static constexpr std::array<uint8_t, 30> kDistExtra = {
            0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6,
            7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13
        };

        uint32_t len_idx = 28u;
        if (length < 258u) {
            for (uint32_t i = 0u; i < 28u; ++i) {
                if (length < kLenBase[i + 1u]) {
                    len_idx = i;
                    break;
                }
            }
        }
        write_fixed_litlen(257u + len_idx);
        if (kLenExtra[len_idx] > 0u)
            write_bits(length - kLenBase[len_idx], kLenExtra[len_idx]);

        uint32_t dist_idx = 29u;
        for (uint32_t i = 0u; i < 29u; ++i) {
            if (distance < kDistBase[i + 1u]) {
                dist_idx = i;
                break;
            }
        }
        write_bits(reverse_bits(dist_idx, 5), 5);
        if (kDistExtra[dist_idx] > 0u)
            write_bits(distance - kDistBase[dist_idx], kDistExtra[dist_idx]);
    }

    void flush()
    {
        if (bit_count > 0) {
            out.push_back(static_cast<uint8_t>(bit_buf & 0xFFu));
            bit_buf = 0u;
            bit_count = 0;
        }
    }
};

void deflate_stored_blocks(const uint8_t* data, std::size_t len, std::vector<uint8_t>& out)
{
    std::size_t offset = 0u;
    do {
        const std::size_t remaining = len - offset;
        const std::size_t chunk = (remaining > 65535u) ? 65535u : remaining;
        const bool is_final = (offset + chunk >= len);
        out.push_back(is_final ? 0x01u : 0x00u);
        const auto ulen = static_cast<uint16_t>(chunk);
        const auto nlen = static_cast<uint16_t>(~ulen);
        out.push_back(static_cast<uint8_t>(ulen & 0xFFu));
        out.push_back(static_cast<uint8_t>((ulen >> 8u) & 0xFFu));
        out.push_back(static_cast<uint8_t>(nlen & 0xFFu));
        out.push_back(static_cast<uint8_t>((nlen >> 8u) & 0xFFu));
        if (chunk > 0u)
            out.insert(out.end(), data + offset, data + offset + chunk);
        offset += chunk;
    } while (offset < len);
}

void deflate_fixed_lz77(const uint8_t* data, std::size_t len, std::vector<uint8_t>& out)
{
    // Worst-case stored block size: 5 bytes header per 65535-byte block.
    const std::size_t stored_blocks_count = (len == 0u) ? 1u : ((len + 65534u) / 65535u);
    const std::size_t stored_total = len + stored_blocks_count * 5u;

    std::vector<uint8_t> compressed;
    compressed.reserve(std::min<std::size_t>(len + 64u, stored_total));

    BitWriter bw{compressed};
    bw.write_bits(1u, 1); // BFINAL = 1
    bw.write_bits(1u, 2); // BTYPE = 01 (fixed Huffman)

    constexpr uint32_t kHashBits = 15u;
    constexpr uint32_t kHashSize = 1u << kHashBits;
    constexpr uint32_t kHashMask = kHashSize - 1u;
    std::vector<int32_t> head(kHashSize, -1);

    const auto hash3 = [&](std::size_t pos) noexcept -> uint32_t {
        const uint32_t v = static_cast<uint32_t>(data[pos]) |
                           (static_cast<uint32_t>(data[pos + 1u]) << 8u) |
                           (static_cast<uint32_t>(data[pos + 2u]) << 16u);
        return ((v * 2654435761u) >> (32u - kHashBits)) & kHashMask;
    };

    std::size_t i = 0u;
    while (i < len) {
        uint32_t best_len = 0u;
        uint32_t best_dist = 0u;

        if (i + 3u <= len) {
            const uint32_t h = hash3(i);
            const int32_t prev = head[h];
            head[h] = static_cast<int32_t>(i);
            if (prev >= 0) {
                const std::size_t dist = i - static_cast<std::size_t>(prev);
                if (dist >= 1u && dist <= 32768u) {
                    const std::size_t max_len = std::min<std::size_t>(258u, len - i);
                    std::size_t match_len = 0u;
                    while (match_len < max_len &&
                           data[static_cast<std::size_t>(prev) + match_len] == data[i + match_len]) {
                        ++match_len;
                    }
                    if (match_len >= 3u) {
                        best_len = static_cast<uint32_t>(match_len);
                        best_dist = static_cast<uint32_t>(dist);
                    }
                }
            }
        }

        if (best_len >= 3u) {
            bw.write_fixed_match(best_len, best_dist);
            const std::size_t end_pos = i + best_len;
            for (std::size_t p = i + 1u; p < end_pos && p + 3u <= len; ++p)
                head[hash3(p)] = static_cast<int32_t>(p);
            i = end_pos;
        } else {
            bw.write_fixed_litlen(data[i]);
            ++i;
        }
    }

    bw.write_fixed_litlen(256u); // End of block
    bw.flush();

    if (compressed.size() < stored_total) {
        out.insert(out.end(), compressed.begin(), compressed.end());
    } else {
        deflate_stored_blocks(data, len, out);
    }
}

void append_png_chunk(std::vector<uint8_t>& out,
                      const char type[4],
                      const uint8_t* data,
                      std::size_t len)
{
    append_be32(out, static_cast<uint32_t>(len));
    const uint8_t type_bytes[4] = {
        static_cast<uint8_t>(type[0]),
        static_cast<uint8_t>(type[1]),
        static_cast<uint8_t>(type[2]),
        static_cast<uint8_t>(type[3]),
    };
    out.insert(out.end(), type_bytes, type_bytes + 4u);
    if (len > 0u && data != nullptr)
        out.insert(out.end(), data, data + len);

    uint32_t crc = 0xFFFFFFFFu;
    crc = crc32_update(crc, type_bytes, 4u);
    if (len > 0u && data != nullptr)
        crc = crc32_update(crc, data, len);
    append_be32(out, crc ^ 0xFFFFFFFFu);
}

float half_to_float(uint16_t h) noexcept
{
    const uint32_t sign = (static_cast<uint32_t>(h & 0x8000u)) << 16u;
    const uint32_t exp = (h >> 10u) & 0x1Fu;
    const uint32_t mant = h & 0x03FFu;
    uint32_t f_bits = 0u;
    if (exp == 0u) {
        if (mant == 0u) {
            f_bits = sign;
        } else {
            uint32_t m = mant;
            int32_t e = -14;
            while ((m & 0x0400u) == 0u) {
                m <<= 1u;
                --e;
            }
            m &= 0x03FFu;
            f_bits = sign | (static_cast<uint32_t>(e + 127) << 23u) | (m << 13u);
        }
    } else if (exp == 31u) {
        f_bits = sign | 0x7F800000u | (mant << 13u);
    } else {
        f_bits = sign | ((exp + (127u - 15u)) << 23u) | (mant << 13u);
    }
    float out = 0.0f;
    std::memcpy(&out, &f_bits, sizeof(out));
    return out;
}

uint8_t hdr_linear_to_srgb8(float v) noexcept
{
    if (!std::isfinite(v) || v <= 0.0f)
        return 0u;
    // Gentle Reinhard tonemap so HDR > 1.0 remains readable instead of flat white.
    const float mapped = v / (1.0f + v);
    const float srgb = (mapped <= 0.0031308f)
                           ? (mapped * 12.92f)
                           : (1.055f * std::pow(mapped, 1.0f / 2.4f) - 0.055f);
    const float clamped = std::clamp(srgb, 0.0f, 1.0f);
    return static_cast<uint8_t>(clamped * 255.0f + 0.5f);
}

// ---- String / JSON / HTTP helpers ----

std::string to_ascii_lower(std::string_view s)
{
    std::string out;
    out.reserve(s.size());
    for (char ch : s) {
        if (ch >= 'A' && ch <= 'Z')
            out.push_back(static_cast<char>(ch - 'A' + 'a'));
        else
            out.push_back(ch);
    }
    return out;
}

std::string_view trim_ows(std::string_view s) noexcept
{
    while (!s.empty() && (s.front() == ' ' || s.front() == '\t' || s.front() == '\r' || s.front() == '\n'))
        s.remove_prefix(1u);
    while (!s.empty() && (s.back() == ' ' || s.back() == '\t' || s.back() == '\r' || s.back() == '\n'))
        s.remove_suffix(1u);
    return s;
}

bool constant_time_equals(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    uint8_t diff = 0u;
    for (std::size_t i = 0u; i < a.size(); ++i)
        diff |= static_cast<uint8_t>(static_cast<uint8_t>(a[i]) ^ static_cast<uint8_t>(b[i]));
    return diff == 0u;
}

void append_json_escaped(std::string& out, std::string_view text)
{
    out.push_back('"');
    for (char ch : text) {
        const auto byte = static_cast<unsigned char>(ch);
        switch (ch) {
        case '"':  out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\b': out += "\\b"; break;
        case '\f': out += "\\f"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (byte < 0x20u) {
                char buf[8]{};
                std::snprintf(buf, sizeof(buf), "\\u%04x", static_cast<unsigned int>(byte));
                out += buf;
            } else {
                out.push_back(ch);
            }
            break;
        }
    }
    out.push_back('"');
}

std::string make_error_json(std::string_view message)
{
    std::string out = "{\"ok\":false,\"error\":";
    append_json_escaped(out, message);
    out.push_back('}');
    return out;
}

const char* log_level_name_lower(vise_log_level_t level) noexcept
{
    switch (level) {
    case VISE_LOG_TRACE: return "trace";
    case VISE_LOG_DEBUG: return "debug";
    case VISE_LOG_INFO:  return "info";
    case VISE_LOG_WARN:  return "warn";
    case VISE_LOG_ERROR: return "error";
    default:             return "info";
    }
}

bool parse_log_level_query(std::string_view text, vise_log_level_t& out)
{
    const std::string lower = to_ascii_lower(text);
    if (lower == "trace") { out = VISE_LOG_TRACE; return true; }
    if (lower == "debug") { out = VISE_LOG_DEBUG; return true; }
    if (lower == "info")  { out = VISE_LOG_INFO;  return true; }
    if (lower == "warn" || lower == "warning") { out = VISE_LOG_WARN; return true; }
    if (lower == "error") { out = VISE_LOG_ERROR; return true; }
    return false;
}

int hex_digit(char ch) noexcept
{
    if (ch >= '0' && ch <= '9') return ch - '0';
    if (ch >= 'a' && ch <= 'f') return ch - 'a' + 10;
    if (ch >= 'A' && ch <= 'F') return ch - 'A' + 10;
    return -1;
}

std::string url_decode(std::string_view s)
{
    std::string out;
    out.reserve(s.size());
    for (std::size_t i = 0u; i < s.size(); ++i) {
        if (s[i] == '+') {
            out.push_back(' ');
        } else if (s[i] == '%' && i + 2u < s.size()) {
            const int hi = hex_digit(s[i + 1u]);
            const int lo = hex_digit(s[i + 2u]);
            if (hi >= 0 && lo >= 0) {
                out.push_back(static_cast<char>((hi << 4) | lo));
                i += 2u;
                continue;
            }
            out.push_back(s[i]);
        } else {
            out.push_back(s[i]);
        }
    }
    return out;
}

std::unordered_map<std::string, std::string> parse_query_string(std::string_view query)
{
    std::unordered_map<std::string, std::string> params;
    std::size_t pos = 0u;
    while (pos < query.size()) {
        std::size_t amp = query.find('&', pos);
        if (amp == std::string_view::npos)
            amp = query.size();
        const std::string_view pair = query.substr(pos, amp - pos);
        if (!pair.empty()) {
            const std::size_t eq = pair.find('=');
            if (eq == std::string_view::npos) {
                params[url_decode(pair)] = "";
            } else {
                params[url_decode(pair.substr(0u, eq))] = url_decode(pair.substr(eq + 1u));
            }
        }
        pos = amp + 1u;
    }
    return params;
}

template <typename UInt>
bool parse_unsigned(std::string_view s, UInt& out) noexcept
{
    if (s.empty())
        return false;
    for (char ch : s) {
        if (ch < '0' || ch > '9')
            return false;
    }
    UInt val = 0u;
    const auto [ptr, ec] = std::from_chars(s.data(), s.data() + s.size(), val, 10);
    if (ec != std::errc{} || ptr != s.data() + s.size())
        return false;
    out = val;
    return true;
}

// Minimal strict JSON object parser for POST /v1/eval {"code":"...","timeout_ms":2000}
struct JsonCursor {
    std::string_view src;
    std::size_t pos = 0u;

    void skip_ws() noexcept
    {
        while (pos < src.size()) {
            const char ch = src[pos];
            if (ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n')
                ++pos;
            else
                break;
        }
    }

    bool consume(char ch) noexcept
    {
        skip_ws();
        if (pos < src.size() && src[pos] == ch) {
            ++pos;
            return true;
        }
        return false;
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

    bool parse_hex4(uint32_t& out) noexcept
    {
        if (pos + 4u > src.size())
            return false;
        uint32_t v = 0u;
        for (int i = 0; i < 4; ++i) {
            const int d = hex_digit(src[pos + static_cast<std::size_t>(i)]);
            if (d < 0)
                return false;
            v = (v << 4u) | static_cast<uint32_t>(d);
        }
        pos += 4u;
        out = v;
        return true;
    }

    bool parse_string(std::string& out)
    {
        skip_ws();
        if (pos >= src.size() || src[pos] != '"')
            return false;
        ++pos;
        out.clear();
        while (pos < src.size()) {
            const char ch = src[pos++];
            if (ch == '"')
                return true;
            if (static_cast<unsigned char>(ch) < 0x20u)
                return false;
            if (ch == '\\') {
                if (pos >= src.size())
                    return false;
                const char esc = src[pos++];
                switch (esc) {
                case '"':  out.push_back('"'); break;
                case '\\': out.push_back('\\'); break;
                case '/':  out.push_back('/'); break;
                case 'b':  out.push_back('\b'); break;
                case 'f':  out.push_back('\f'); break;
                case 'n':  out.push_back('\n'); break;
                case 'r':  out.push_back('\r'); break;
                case 't':  out.push_back('\t'); break;
                case 'u': {
                    uint32_t cp = 0u;
                    if (!parse_hex4(cp))
                        return false;
                    if (cp >= 0xD800u && cp <= 0xDBFFu) {
                        if (pos + 2u <= src.size() && src[pos] == '\\' && src[pos + 1u] == 'u') {
                            pos += 2u;
                            uint32_t lo = 0u;
                            if (!parse_hex4(lo) || lo < 0xDC00u || lo > 0xDFFFu)
                                return false;
                            cp = 0x10000u + (((cp - 0xD800u) << 10u) | (lo - 0xDC00u));
                        } else {
                            return false;
                        }
                    } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
                        return false;
                    }
                    append_utf8(out, cp);
                    break;
                }
                default:
                    return false;
                }
            } else {
                out.push_back(ch);
            }
        }
        return false;
    }

    bool parse_uint32(uint32_t& out) noexcept
    {
        skip_ws();
        if (pos >= src.size())
            return false;
        const std::size_t start = pos;
        while (pos < src.size() && src[pos] >= '0' && src[pos] <= '9')
            ++pos;
        if (pos == start)
            return false;
        uint64_t val = 0u;
        const auto [ptr, ec] = std::from_chars(src.data() + start, src.data() + pos, val, 10);
        if (ec != std::errc{} || ptr != src.data() + pos)
            return false;
        // Tolerate optional trailing ".0" fractional zero if a JSON client sent a float.
        if (pos < src.size() && src[pos] == '.') {
            ++pos;
            const std::size_t frac_start = pos;
            while (pos < src.size() && src[pos] >= '0' && src[pos] <= '9')
                ++pos;
            if (pos == frac_start)
                return false;
        }
        out = (val > static_cast<uint64_t>((std::numeric_limits<uint32_t>::max)()))
                  ? (std::numeric_limits<uint32_t>::max)()
                  : static_cast<uint32_t>(val);
        return true;
    }

    bool skip_value(int depth = 0)
    {
        if (depth > 32)
            return false;
        skip_ws();
        if (pos >= src.size())
            return false;
        const char ch = src[pos];
        if (ch == '"') {
            std::string dummy;
            return parse_string(dummy);
        }
        if (ch == '{') {
            ++pos;
            if (consume('}'))
                return true;
            for (;;) {
                std::string key;
                if (!parse_string(key) || !consume(':') || !skip_value(depth + 1))
                    return false;
                if (consume('}'))
                    return true;
                if (!consume(','))
                    return false;
            }
        }
        if (ch == '[') {
            ++pos;
            if (consume(']'))
                return true;
            for (;;) {
                if (!skip_value(depth + 1))
                    return false;
                if (consume(']'))
                    return true;
                if (!consume(','))
                    return false;
            }
        }
        if (src.substr(pos).starts_with("true")) { pos += 4u; return true; }
        if (src.substr(pos).starts_with("false")) { pos += 5u; return true; }
        if (src.substr(pos).starts_with("null")) { pos += 4u; return true; }
        if (ch == '-' || (ch >= '0' && ch <= '9')) {
            if (src[pos] == '-') ++pos;
            if (pos >= src.size() || src[pos] < '0' || src[pos] > '9')
                return false;
            while (pos < src.size() && src[pos] >= '0' && src[pos] <= '9') ++pos;
            if (pos < src.size() && src[pos] == '.') {
                ++pos;
                if (pos >= src.size() || src[pos] < '0' || src[pos] > '9')
                    return false;
                while (pos < src.size() && src[pos] >= '0' && src[pos] <= '9') ++pos;
            }
            if (pos < src.size() && (src[pos] == 'e' || src[pos] == 'E')) {
                ++pos;
                if (pos < src.size() && (src[pos] == '+' || src[pos] == '-')) ++pos;
                if (pos >= src.size() || src[pos] < '0' || src[pos] > '9')
                    return false;
                while (pos < src.size() && src[pos] >= '0' && src[pos] <= '9') ++pos;
            }
            return true;
        }
        return false;
    }
};

struct EvalBody {
    std::string code;
    uint32_t timeout_ms = kDevBridgeDefaultEvalTimeoutMs;
};

bool parse_eval_body(std::string_view body, EvalBody& out, std::string& out_error)
{
    JsonCursor cur{body, 0u};
    if (!cur.consume('{')) {
        out_error = "expected JSON object";
        return false;
    }
    bool saw_code = false;
    if (!cur.consume('}')) {
        for (;;) {
            std::string key;
            if (!cur.parse_string(key) || !cur.consume(':')) {
                out_error = "malformed JSON field";
                return false;
            }
            if (key == "code") {
                if (!cur.parse_string(out.code)) {
                    out_error = "'code' must be a string";
                    return false;
                }
                saw_code = true;
            } else if (key == "timeout_ms") {
                uint32_t t = kDevBridgeDefaultEvalTimeoutMs;
                if (!cur.parse_uint32(t)) {
                    out_error = "'timeout_ms' must be a non-negative integer";
                    return false;
                }
                out.timeout_ms = std::clamp(t, kDevBridgeMinEvalTimeoutMs, kDevBridgeMaxEvalTimeoutMs);
            } else {
                if (!cur.skip_value()) {
                    out_error = "invalid JSON value";
                    return false;
                }
            }
            if (cur.consume('}'))
                break;
            if (!cur.consume(',')) {
                out_error = "expected ',' or '}' in JSON object";
                return false;
            }
        }
    }
    cur.skip_ws();
    if (cur.pos != body.size()) {
        out_error = "trailing data after JSON object";
        return false;
    }
    if (!saw_code) {
        out_error = "missing required 'code' field";
        return false;
    }
    return true;
}

bool is_buffer_too_small_retry(vise_status_t st, std::size_t out_len, std::size_t cap) noexcept
{
    if (st == VISE_OK || out_len == 0u)
        return false;
    const bool status_matches =
        (st == VISE_ERR_OUT_OF_MEMORY) ||
        (static_cast<int>(st) == static_cast<int>(kDevBridgeBufferTooSmallStatus)) ||
        (static_cast<int>(st) == 9);
    return status_matches && out_len >= cap;
}

template <typename InvokeFn>
bool call_luau_json_api(InvokeFn&& invoke,
                        int& out_http_status,
                        std::string& out_json,
                        std::size_t initial_capacity = 64u * 1024u,
                        bool allow_retry = true)
{
    const std::size_t capacity = std::clamp<std::size_t>(
        initial_capacity, 1u, kDevBridgeMaxLuauResponseBytes);
    std::vector<char> buf(capacity, '\0');
    std::size_t out_len = 0u;
    vise_status_t st = invoke(buf.data(), buf.size(), &out_len);

    // Some Luau calls (notably /v1/eval) can have side effects, so a retry with a larger buffer
    // is only safe for read-only calls. Eval asks for the full limit up front and runs once.
    if (is_buffer_too_small_retry(st, out_len, buf.size())) {
        if (!allow_retry || out_len > kDevBridgeMaxLuauResponseBytes) {
            out_http_status = 500;
            out_json = make_error_json("luau response exceeds 4 MB limit");
            return true;
        }
        const std::size_t grow_to = std::min<std::size_t>(
            std::max<std::size_t>(out_len + 1u, buf.size() * 2u),
            kDevBridgeMaxLuauResponseBytes);
        buf.assign(grow_to, '\0');
        out_len = 0u;
        st = invoke(buf.data(), buf.size(), &out_len);
    }

    if (st == VISE_OK) {
        std::size_t actual = (out_len > 0u && out_len <= buf.size()) ? out_len : 0u;
        if (actual == 0u) {
            while (actual < buf.size() && buf[actual] != '\0')
                ++actual;
        }
        while (actual > 0u && buf[actual - 1u] == '\0')
            --actual;
        out_http_status = 200;
        out_json.assign(buf.data(), actual);
        if (out_json.empty())
            out_json = "{\"ok\":true}";
        return true;
    }

    if (st == VISE_ERR_UNAVAILABLE || st == VISE_ERR_NOT_SUPPORTED) {
        // Preserve structured JSON errors (for example "busy":true from a wedged Luau runtime)
        // while still returning 503 for unavailable infrastructure.
        if (st == VISE_ERR_UNAVAILABLE && out_len > 0u && out_len <= buf.size() &&
            buf[0] == '{') {
            std::size_t actual = out_len;
            while (actual > 0u && buf[actual - 1u] == '\0')
                --actual;
            if (actual > 0u) {
                out_http_status = 503;
                out_json.assign(buf.data(), actual);
                return false;
            }
        }
        out_http_status = 503;
        out_json = make_error_json("luau dev bridge unavailable");
        return false;
    }

    // If the plugin returned a structured JSON error payload alongside a non-OK status,
    // preserve it cleanly.
    if (out_len > 0u && out_len <= buf.size() && buf[0] == '{') {
        std::size_t actual = out_len;
        while (actual > 0u && buf[actual - 1u] == '\0')
            --actual;
        out_http_status = 500;
        out_json.assign(buf.data(), actual);
        return false;
    }

    out_http_status = 500;
    out_json = make_error_json(std::string("luau dev bridge error: ") + vise_status_name(st));
    return false;
}

const char* http_reason_phrase(int status) noexcept
{
    switch (status) {
    case 200: return "OK";
    case 400: return "Bad Request";
    case 401: return "Unauthorized";
    case 403: return "Forbidden";
    case 404: return "Not Found";
    case 405: return "Method Not Allowed";
    case 413: return "Payload Too Large";
    case 415: return "Unsupported Media Type";
    case 500: return "Internal Server Error";
    case 503: return "Service Unavailable";
    default:  return "Error";
    }
}

bool send_all(NativeSocket sock, const uint8_t* data, std::size_t len) noexcept
{
    std::size_t sent_total = 0u;
    while (sent_total < len) {
        const std::size_t remaining = len - sent_total;
        const int chunk = static_cast<int>(std::min<std::size_t>(remaining, 65536u));
        const int sent = static_cast<int>(
            send(sock, reinterpret_cast<const char*>(data + sent_total), chunk, 0));
        if (sent <= 0)
            return false;
        sent_total += static_cast<std::size_t>(sent);
    }
    return true;
}

} // namespace

// ---- Public utility functions ----

bool is_loopback_bind_address(std::string_view bind_address) noexcept
{
    return bind_address == "127.0.0.1";
}

bool convert_dxgi_rows_to_rgba8(const uint8_t* src,
                                std::size_t src_bytes,
                                uint32_t width,
                                uint32_t height,
                                uint32_t row_pitch,
                                DevBridgePixelFormat format,
                                std::vector<uint8_t>& out_rgba)
{
    out_rgba.clear();
    if (src == nullptr || width == 0u || height == 0u ||
        width > kMaxImageExtent || height > kMaxImageExtent ||
        static_cast<uint64_t>(width) * static_cast<uint64_t>(height) > kMaxImagePixels) {
        return false;
    }

    const uint32_t bpp = (format == DevBridgePixelFormat::r16g16b16a16_float) ? 8u : 4u;
    const uint64_t min_row_bytes = static_cast<uint64_t>(width) * static_cast<uint64_t>(bpp);
    if (static_cast<uint64_t>(row_pitch) < min_row_bytes)
        return false;

    const uint64_t needed_bytes =
        static_cast<uint64_t>(height - 1u) * static_cast<uint64_t>(row_pitch) + min_row_bytes;
    if (needed_bytes > static_cast<uint64_t>(src_bytes))
        return false;

    out_rgba.resize(static_cast<std::size_t>(width) * static_cast<std::size_t>(height) * 4u);

    for (uint32_t y = 0u; y < height; ++y) {
        const uint8_t* src_row = src + static_cast<std::size_t>(y) * static_cast<std::size_t>(row_pitch);
        uint8_t* dst_row = out_rgba.data() + static_cast<std::size_t>(y) * static_cast<std::size_t>(width) * 4u;

        switch (format) {
        case DevBridgePixelFormat::rgba8_unorm:
            for (uint32_t x = 0u; x < width; ++x) {
                const std::size_t off = static_cast<std::size_t>(x) * 4u;
                dst_row[off + 0u] = src_row[off + 0u];
                dst_row[off + 1u] = src_row[off + 1u];
                dst_row[off + 2u] = src_row[off + 2u];
                dst_row[off + 3u] = 255u;
            }
            break;
        case DevBridgePixelFormat::bgra8_unorm:
            for (uint32_t x = 0u; x < width; ++x) {
                const std::size_t off = static_cast<std::size_t>(x) * 4u;
                dst_row[off + 0u] = src_row[off + 2u];
                dst_row[off + 1u] = src_row[off + 1u];
                dst_row[off + 2u] = src_row[off + 0u];
                dst_row[off + 3u] = 255u;
            }
            break;
        case DevBridgePixelFormat::r10g10b10a2_unorm:
            for (uint32_t x = 0u; x < width; ++x) {
                uint32_t packed = 0u;
                std::memcpy(&packed, src_row + static_cast<std::size_t>(x) * 4u, sizeof(packed));
                const uint32_t r10 = packed & 0x3FFu;
                const uint32_t g10 = (packed >> 10u) & 0x3FFu;
                const uint32_t b10 = (packed >> 20u) & 0x3FFu;
                const std::size_t off = static_cast<std::size_t>(x) * 4u;
                dst_row[off + 0u] = static_cast<uint8_t>((r10 * 255u + 511u) / 1023u);
                dst_row[off + 1u] = static_cast<uint8_t>((g10 * 255u + 511u) / 1023u);
                dst_row[off + 2u] = static_cast<uint8_t>((b10 * 255u + 511u) / 1023u);
                dst_row[off + 3u] = 255u;
            }
            break;
        case DevBridgePixelFormat::r16g16b16a16_float:
            for (uint32_t x = 0u; x < width; ++x) {
                uint16_t h[4]{};
                std::memcpy(h, src_row + static_cast<std::size_t>(x) * 8u, sizeof(h));
                const std::size_t off = static_cast<std::size_t>(x) * 4u;
                dst_row[off + 0u] = hdr_linear_to_srgb8(half_to_float(h[0]));
                dst_row[off + 1u] = hdr_linear_to_srgb8(half_to_float(h[1]));
                dst_row[off + 2u] = hdr_linear_to_srgb8(half_to_float(h[2]));
                dst_row[off + 3u] = 255u;
            }
            break;
        }
    }
    return true;
}

bool downscale_rgba8(const uint8_t* src_rgba,
                     uint32_t src_w,
                     uint32_t src_h,
                     uint32_t max_width,
                     std::vector<uint8_t>& out_rgba,
                     uint32_t& out_w,
                     uint32_t& out_h)
{
    out_rgba.clear();
    out_w = 0u;
    out_h = 0u;
    if (src_rgba == nullptr || src_w == 0u || src_h == 0u ||
        src_w > kMaxImageExtent || src_h > kMaxImageExtent ||
        static_cast<uint64_t>(src_w) * static_cast<uint64_t>(src_h) > kMaxImagePixels) {
        return false;
    }

    if (max_width == 0u || src_w <= max_width) {
        const std::size_t bytes =
            static_cast<std::size_t>(src_w) * static_cast<std::size_t>(src_h) * 4u;
        out_rgba.assign(src_rgba, src_rgba + bytes);
        out_w = src_w;
        out_h = src_h;
        return true;
    }

    const uint32_t dst_w = max_width;
    const uint32_t dst_h = std::max<uint32_t>(
        1u,
        static_cast<uint32_t>((static_cast<uint64_t>(src_h) * dst_w + (src_w / 2u)) / src_w));

    out_rgba.resize(static_cast<std::size_t>(dst_w) * static_cast<std::size_t>(dst_h) * 4u);

    for (uint32_t dy = 0u; dy < dst_h; ++dy) {
        const uint32_t sy0 = static_cast<uint32_t>((static_cast<uint64_t>(dy) * src_h) / dst_h);
        uint32_t sy1 = static_cast<uint32_t>((static_cast<uint64_t>(dy + 1u) * src_h) / dst_h);
        if (sy1 <= sy0)
            sy1 = std::min<uint32_t>(sy0 + 1u, src_h);

        for (uint32_t dx = 0u; dx < dst_w; ++dx) {
            const uint32_t sx0 = static_cast<uint32_t>((static_cast<uint64_t>(dx) * src_w) / dst_w);
            uint32_t sx1 = static_cast<uint32_t>((static_cast<uint64_t>(dx + 1u) * src_w) / dst_w);
            if (sx1 <= sx0)
                sx1 = std::min<uint32_t>(sx0 + 1u, src_w);

            uint64_t sum_r = 0u;
            uint64_t sum_g = 0u;
            uint64_t sum_b = 0u;
            uint64_t sum_a = 0u;
            uint64_t count = 0u;

            for (uint32_t sy = sy0; sy < sy1; ++sy) {
                const uint8_t* row = src_rgba + static_cast<std::size_t>(sy) * src_w * 4u;
                for (uint32_t sx = sx0; sx < sx1; ++sx) {
                    const std::size_t off = static_cast<std::size_t>(sx) * 4u;
                    sum_r += row[off + 0u];
                    sum_g += row[off + 1u];
                    sum_b += row[off + 2u];
                    sum_a += row[off + 3u];
                    ++count;
                }
            }

            const std::size_t dst_off =
                (static_cast<std::size_t>(dy) * dst_w + static_cast<std::size_t>(dx)) * 4u;
            out_rgba[dst_off + 0u] = static_cast<uint8_t>((sum_r + count / 2u) / count);
            out_rgba[dst_off + 1u] = static_cast<uint8_t>((sum_g + count / 2u) / count);
            out_rgba[dst_off + 2u] = static_cast<uint8_t>((sum_b + count / 2u) / count);
            out_rgba[dst_off + 3u] = static_cast<uint8_t>((sum_a + count / 2u) / count);
        }
    }

    out_w = dst_w;
    out_h = dst_h;
    return true;
}

uint32_t png_crc32(const uint8_t* data, std::size_t len) noexcept
{
    if (data == nullptr || len == 0u)
        return 0u;
    return crc32_update(0xFFFFFFFFu, data, len) ^ 0xFFFFFFFFu;
}

uint32_t zlib_adler32(const uint8_t* data, std::size_t len) noexcept
{
    constexpr uint32_t kModAdler = 65521u;
    uint32_t a = 1u;
    uint32_t b = 0u;
    if (data != nullptr) {
        for (std::size_t i = 0u; i < len; ++i) {
            a += data[i];
            if (a >= kModAdler)
                a -= kModAdler;
            b += a;
            if (b >= kModAdler)
                b -= kModAdler;
        }
    }
    return (b << 16u) | a;
}

bool encode_png_rgba8(const uint8_t* rgba,
                      uint32_t width,
                      uint32_t height,
                      std::vector<uint8_t>& out_png)
{
    out_png.clear();
    if (rgba == nullptr || width == 0u || height == 0u ||
        width > kMaxImageExtent || height > kMaxImageExtent ||
        static_cast<uint64_t>(width) * static_cast<uint64_t>(height) > kMaxImagePixels) {
        return false;
    }

    const std::size_t rgb_row_bytes = static_cast<std::size_t>(width) * 3u;
    const std::size_t raw_size = static_cast<std::size_t>(height) * (1u + rgb_row_bytes);
    std::vector<uint8_t> raw;
    raw.reserve(raw_size);

    std::vector<uint8_t> row_none(rgb_row_bytes);
    std::vector<uint8_t> row_sub(rgb_row_bytes);

    for (uint32_t y = 0u; y < height; ++y) {
        const uint8_t* src = rgba + static_cast<std::size_t>(y) * static_cast<std::size_t>(width) * 4u;
        uint64_t score_none = 0u;
        uint64_t score_sub = 0u;

        for (uint32_t x = 0u; x < width; ++x) {
            const uint8_t r = src[static_cast<std::size_t>(x) * 4u + 0u];
            const uint8_t g = src[static_cast<std::size_t>(x) * 4u + 1u];
            const uint8_t b = src[static_cast<std::size_t>(x) * 4u + 2u];
            const std::size_t o = static_cast<std::size_t>(x) * 3u;

            row_none[o + 0u] = r;
            row_none[o + 1u] = g;
            row_none[o + 2u] = b;

            const uint8_t lr = (x > 0u) ? row_none[o - 3u] : 0u;
            const uint8_t lg = (x > 0u) ? row_none[o - 2u] : 0u;
            const uint8_t lb = (x > 0u) ? row_none[o - 1u] : 0u;

            const uint8_t sr = static_cast<uint8_t>(r - lr);
            const uint8_t sg = static_cast<uint8_t>(g - lg);
            const uint8_t sb = static_cast<uint8_t>(b - lb);

            row_sub[o + 0u] = sr;
            row_sub[o + 1u] = sg;
            row_sub[o + 2u] = sb;

            score_none += static_cast<uint64_t>(std::abs(static_cast<int>(static_cast<int8_t>(r)))) +
                          static_cast<uint64_t>(std::abs(static_cast<int>(static_cast<int8_t>(g)))) +
                          static_cast<uint64_t>(std::abs(static_cast<int>(static_cast<int8_t>(b))));
            score_sub += static_cast<uint64_t>(std::abs(static_cast<int>(static_cast<int8_t>(sr)))) +
                         static_cast<uint64_t>(std::abs(static_cast<int>(static_cast<int8_t>(sg)))) +
                         static_cast<uint64_t>(std::abs(static_cast<int>(static_cast<int8_t>(sb))));
        }

        if (score_sub < score_none) {
            raw.push_back(1u); // PNG Filter Type 1: Sub
            raw.insert(raw.end(), row_sub.begin(), row_sub.end());
        } else {
            raw.push_back(0u); // PNG Filter Type 0: None
            raw.insert(raw.end(), row_none.begin(), row_none.end());
        }
    }

    std::vector<uint8_t> zlib_stream;
    zlib_stream.reserve(raw.size() / 2u + 64u);
    zlib_stream.push_back(0x78u); // CMF: DEFLATE, 32K window
    zlib_stream.push_back(0x01u); // FLG: fastest, check bits (0x7801 % 31 == 0)
    deflate_fixed_lz77(raw.data(), raw.size(), zlib_stream);
    append_be32(zlib_stream, zlib_adler32(raw.data(), raw.size()));

    static constexpr uint8_t kPngSignature[8] = {
        0x89u, 0x50u, 0x4Eu, 0x47u, 0x0Du, 0x0Au, 0x1Au, 0x0Au
    };
    out_png.reserve(8u + 25u + 12u + zlib_stream.size() + 12u);
    out_png.insert(out_png.end(), kPngSignature, kPngSignature + sizeof(kPngSignature));

    std::vector<uint8_t> ihdr;
    ihdr.reserve(13u);
    append_be32(ihdr, width);
    append_be32(ihdr, height);
    ihdr.push_back(8u); // bit depth
    ihdr.push_back(2u); // color type: Truecolor RGB
    ihdr.push_back(0u); // compression method: deflate
    ihdr.push_back(0u); // filter method: adaptive
    ihdr.push_back(0u); // interlace method: none
    append_png_chunk(out_png, "IHDR", ihdr.data(), ihdr.size());

    append_png_chunk(out_png, "IDAT", zlib_stream.data(), zlib_stream.size());
    append_png_chunk(out_png, "IEND", nullptr, 0u);
    return true;
}

std::string base64_encode(const uint8_t* data, std::size_t len)
{
    static constexpr char kTable[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if (data == nullptr || len == 0u)
        return {};

    std::string out;
    out.reserve(((len + 2u) / 3u) * 4u);

    std::size_t i = 0u;
    while (i + 3u <= len) {
        const uint32_t triple = (static_cast<uint32_t>(data[i]) << 16u) |
                                (static_cast<uint32_t>(data[i + 1u]) << 8u) |
                                static_cast<uint32_t>(data[i + 2u]);
        out.push_back(kTable[(triple >> 18u) & 0x3Fu]);
        out.push_back(kTable[(triple >> 12u) & 0x3Fu]);
        out.push_back(kTable[(triple >> 6u) & 0x3Fu]);
        out.push_back(kTable[triple & 0x3Fu]);
        i += 3u;
    }

    const std::size_t rem = len - i;
    if (rem == 1u) {
        const uint32_t triple = static_cast<uint32_t>(data[i]) << 16u;
        out.push_back(kTable[(triple >> 18u) & 0x3Fu]);
        out.push_back(kTable[(triple >> 12u) & 0x3Fu]);
        out.push_back('=');
        out.push_back('=');
    } else if (rem == 2u) {
        const uint32_t triple = (static_cast<uint32_t>(data[i]) << 16u) |
                                (static_cast<uint32_t>(data[i + 1u]) << 8u);
        out.push_back(kTable[(triple >> 18u) & 0x3Fu]);
        out.push_back(kTable[(triple >> 12u) & 0x3Fu]);
        out.push_back(kTable[(triple >> 6u) & 0x3Fu]);
        out.push_back('=');
    }

    return out;
}

// ---- DevBridge HTTP/1.1 Server ----

struct DevBridge::HttpRequest {
    std::string method;
    std::string path;
    std::string query;
    std::unordered_map<std::string, std::string> headers;
    std::string body;
};

struct DevBridge::HttpResponse {
    int status = 200;
    std::string content_type = "application/json; charset=utf-8";
    std::vector<std::pair<std::string, std::string>> extra_headers;
    std::vector<uint8_t> body;

    static HttpResponse json(int code, std::string_view payload)
    {
        HttpResponse r{};
        r.status = code;
        r.content_type = "application/json; charset=utf-8";
        r.body.assign(payload.begin(), payload.end());
        return r;
    }
};

DevBridge::DevBridge() noexcept = default;

DevBridge::~DevBridge() noexcept
{
    stop();
}

bool DevBridge::start(const DevBridgeConfig& config,
                      DevBridgeCallbacks callbacks,
                      std::string* out_error)
{
    if (running_.load(std::memory_order_acquire)) {
        if (out_error)
            *out_error = "dev_bridge is already running";
        return false;
    }

    if (!is_loopback_bind_address(config.bind_address)) {
        if (out_error)
            *out_error = "dev_bridge refuses non-loopback bind address (only 127.0.0.1 is permitted)";
        return false;
    }

#if defined(PENGVIN_NATIVE)
#ifdef _WIN32
    WSADATA wsa{};
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
        if (out_error)
            *out_error = "WSAStartup failed";
        return false;
    }
    wsa_initialized_ = true;
#endif
    // PengVIn: the title has a network of its own, so PengVIn opens the listener on the machine's 127.0.0.1.
    std::string listen_error;
    NativeSocket sock = to_native_socket(vise::port::dev_bridge_listen(config.port, 16u, listen_error));
    if (sock == kInvalidNativeSocket) {
#ifdef _WIN32
        if (wsa_initialized_) {
            WSACleanup();
            wsa_initialized_ = false;
        }
#endif
        if (out_error)
            *out_error = listen_error;
        return false;
    }
#else
#ifdef _WIN32
    WSADATA wsa{};
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
        if (out_error)
            *out_error = "WSAStartup failed";
        return false;
    }
    wsa_initialized_ = true;
#endif

    NativeSocket sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (sock == kInvalidNativeSocket) {
        if (out_error)
            *out_error = "failed to create loopback socket";
#ifdef _WIN32
        WSACleanup();
        wsa_initialized_ = false;
#endif
        return false;
    }

#ifdef _WIN32
    {
        const BOOL exclusive = TRUE;
        (void)setsockopt(sock, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
                         reinterpret_cast<const char*>(&exclusive), sizeof(exclusive));
    }
#else
    {
        const int reuse = 1;
        (void)setsockopt(sock, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse));
    }
#endif

    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(config.port);

    if (bind(sock, reinterpret_cast<const sockaddr*>(&addr), sizeof(addr)) != 0) {
        close_native_socket(sock);
        if (out_error)
            *out_error = "failed to bind 127.0.0.1:" + std::to_string(config.port);
#ifdef _WIN32
        WSACleanup();
        wsa_initialized_ = false;
#endif
        return false;
    }

    if (listen(sock, 16) != 0) {
        close_native_socket(sock);
        if (out_error)
            *out_error = "listen() failed on loopback socket";
#ifdef _WIN32
        WSACleanup();
        wsa_initialized_ = false;
#endif
        return false;
    }
#endif

    sockaddr_in bound{};
#ifdef _WIN32
    int bound_len = sizeof(bound);
#else
    socklen_t bound_len = sizeof(bound);
#endif
    uint16_t actual_port = config.port;
    if (getsockname(sock, reinterpret_cast<sockaddr*>(&bound), &bound_len) == 0)
        actual_port = ntohs(bound.sin_port);

    config_ = config;
    allow_eval_.store(config.allow_eval, std::memory_order_release);
    callbacks_ = std::move(callbacks);
    stop_requested_.store(false, std::memory_order_release);
    listen_socket_.store(from_native_socket(sock), std::memory_order_release);
    bound_port_.store(actual_port, std::memory_order_release);
    running_.store(true, std::memory_order_release);

    try {
        accept_thread_ = std::thread(&DevBridge::accept_loop, this);
    } catch (...) {
        running_.store(false, std::memory_order_release);
        close_listen_socket();
        bound_port_.store(0u, std::memory_order_release);
#ifdef _WIN32
        WSACleanup();
        wsa_initialized_ = false;
#endif
        if (out_error)
            *out_error = "failed to spawn DevBridge accept thread";
        return false;
    }

    return true;
}

void DevBridge::close_listen_socket() noexcept
{
    const intptr_t prev = listen_socket_.exchange(-1, std::memory_order_acq_rel);
    if (prev >= 0)
        close_native_socket(to_native_socket(prev));
}

void DevBridge::stop() noexcept
{
    if (!running_.exchange(false, std::memory_order_acq_rel) && !accept_thread_.joinable()) {
        close_listen_socket();
#ifdef _WIN32
        if (wsa_initialized_) {
            WSACleanup();
            wsa_initialized_ = false;
        }
#endif
        return;
    }

    stop_requested_.store(true, std::memory_order_release);
    close_listen_socket();

    if (accept_thread_.joinable())
        accept_thread_.join();

    {
        std::unique_lock<std::mutex> lock(worker_mutex_);
        worker_cv_.wait(lock, [this] { return active_workers_ == 0u; });
    }

    bound_port_.store(0u, std::memory_order_release);
    callbacks_ = DevBridgeCallbacks{};

#ifdef _WIN32
    if (wsa_initialized_) {
        WSACleanup();
        wsa_initialized_ = false;
    }
#endif
}

bool DevBridge::running() const noexcept
{
    return running_.load(std::memory_order_acquire);
}

uint16_t DevBridge::bound_port() const noexcept
{
    return bound_port_.load(std::memory_order_acquire);
}

void DevBridge::set_allow_eval(bool allowed) noexcept
{
    allow_eval_.store(allowed, std::memory_order_release);
}

bool DevBridge::allow_eval() const noexcept
{
    return allow_eval_.load(std::memory_order_acquire);
}

void DevBridge::accept_loop() noexcept
{
    while (!stop_requested_.load(std::memory_order_acquire)) {
        const intptr_t raw_sock = listen_socket_.load(std::memory_order_acquire);
        if (raw_sock < 0)
            break;
        const NativeSocket lsock = to_native_socket(raw_sock);

        fd_set read_set{};
        FD_ZERO(&read_set);
        FD_SET(lsock, &read_set);
        timeval tv{};
        tv.tv_sec = 0;
        tv.tv_usec = 50000; // 50 ms wake interval for prompt shutdown

#ifdef _WIN32
        const int ready = select(0, &read_set, nullptr, nullptr, &tv);
#else
        const int ready = select(lsock + 1, &read_set, nullptr, nullptr, &tv);
#endif
        if (ready <= 0)
            continue;
        if (stop_requested_.load(std::memory_order_acquire))
            break;

        sockaddr_in peer{};
#ifdef _WIN32
        int peer_len = sizeof(peer);
#else
        socklen_t peer_len = sizeof(peer);
#endif
        NativeSocket client = accept(lsock, reinterpret_cast<sockaddr*>(&peer), &peer_len);
        if (client == kInvalidNativeSocket)
            continue;

        // Defense-in-depth: also verify the peer is strictly loopback 127.0.0.1.
        if (peer.sin_family != AF_INET || ntohl(peer.sin_addr.s_addr) != INADDR_LOOPBACK) {
            close_native_socket(client);
            continue;
        }

        bool too_many = false;
        {
            std::lock_guard<std::mutex> lock(worker_mutex_);
            if (active_workers_ >= kMaxConcurrentClients) {
                too_many = true;
            } else {
                ++active_workers_;
            }
        }
        if (too_many) {
            const std::string busy =
                "HTTP/1.1 503 Service Unavailable\r\n"
                "Content-Type: application/json; charset=utf-8\r\n"
                "Connection: close\r\n"
                "Content-Length: 39\r\n\r\n"
                "{\"ok\":false,\"error\":\"too many clients\"}";
            (void)send_all(client, reinterpret_cast<const uint8_t*>(busy.data()), busy.size());
            close_native_socket(client);
            continue;
        }

        try {
            // Detached workers let finished connections release their own counter; stop() waits
            // on worker_cv_ for active_workers_ to reach zero, so no unbounded thread vector grows.
            std::thread(&DevBridge::handle_client, this, from_native_socket(client)).detach();
        } catch (...) {
            {
                std::lock_guard<std::mutex> lock(worker_mutex_);
                if (active_workers_ > 0u)
                    --active_workers_;
            }
            worker_cv_.notify_all();
            close_native_socket(client);
        }
    }
}

void DevBridge::handle_client(intptr_t client_socket) noexcept
{
    struct WorkerGuard {
        std::mutex& mutex;
        std::condition_variable& cv;
        uint32_t& active;
        NativeSocket sock;
        ~WorkerGuard() noexcept
        {
            close_native_socket(sock);
            {
                std::lock_guard<std::mutex> lock(mutex);
                if (active > 0u)
                    --active;
                // Notify while still holding the mutex so stop() cannot return and destroy the
                // condition variable before this guard is done touching it.
                cv.notify_all();
            }
        }
    } guard{worker_mutex_, worker_cv_, active_workers_, to_native_socket(client_socket)};

    const NativeSocket sock = guard.sock;
    set_socket_timeouts(sock, kSocketTimeoutMs);

    const auto send_response = [&](const HttpResponse& resp) {
        std::string head = "HTTP/1.1 " + std::to_string(resp.status) + " " +
                           http_reason_phrase(resp.status) + "\r\n";
        head += "Content-Type: " + resp.content_type + "\r\n";
        head += "Content-Length: " + std::to_string(resp.body.size()) + "\r\n";
        head += "Cache-Control: no-store\r\n";
        head += "Connection: close\r\n";
        for (const auto& [k, v] : resp.extra_headers)
            head += k + ": " + v + "\r\n";
        head += "\r\n";
        if (send_all(sock, reinterpret_cast<const uint8_t*>(head.data()), head.size()) &&
            !resp.body.empty()) {
            (void)send_all(sock, resp.body.data(), resp.body.size());
        }
    };

    try {
        std::string raw;
        raw.reserve(4096u);
        std::size_t header_end = std::string::npos;
        char chunk[2048];

        while (header_end == std::string::npos) {
            const int got = static_cast<int>(recv(sock, chunk, sizeof(chunk), 0));
            if (got <= 0)
                return;
            raw.append(chunk, static_cast<std::size_t>(got));
            header_end = raw.find("\r\n\r\n");
            if (header_end == std::string::npos && raw.size() > kMaxHttpHeaderBytes) {
                send_response(HttpResponse::json(400, make_error_json("request headers too large")));
                return;
            }
        }

        if (header_end > kMaxHttpHeaderBytes) {
            send_response(HttpResponse::json(400, make_error_json("request headers too large")));
            return;
        }

        const std::string_view header_block(raw.data(), header_end);
        const std::size_t line_end = header_block.find("\r\n");
        const std::string_view request_line =
            (line_end == std::string_view::npos) ? header_block : header_block.substr(0u, line_end);

        const std::size_t sp1 = request_line.find(' ');
        const std::size_t sp2 = (sp1 == std::string_view::npos)
                                    ? std::string_view::npos
                                    : request_line.find(' ', sp1 + 1u);
        if (sp1 == std::string_view::npos || sp2 == std::string_view::npos) {
            send_response(HttpResponse::json(400, make_error_json("malformed HTTP request line")));
            return;
        }

        HttpRequest req{};
        req.method.assign(request_line.data(), sp1);
        const std::string_view target = request_line.substr(sp1 + 1u, sp2 - sp1 - 1u);
        const std::size_t qmark = target.find('?');
        if (qmark == std::string_view::npos) {
            req.path.assign(target.data(), target.size());
        } else {
            req.path.assign(target.data(), qmark);
            req.query.assign(target.data() + qmark + 1u, target.size() - qmark - 1u);
        }

        if (line_end != std::string_view::npos) {
            std::size_t pos = line_end + 2u;
            while (pos < header_block.size()) {
                std::size_t next = header_block.find("\r\n", pos);
                if (next == std::string_view::npos)
                    next = header_block.size();
                const std::string_view hline = header_block.substr(pos, next - pos);
                const std::size_t colon = hline.find(':');
                if (colon != std::string_view::npos) {
                    const std::string key = to_ascii_lower(trim_ows(hline.substr(0u, colon)));
                    const std::string_view val = trim_ows(hline.substr(colon + 1u));
                    if (key == "content-length" && req.headers.find(key) != req.headers.end()) {
                        send_response(HttpResponse::json(400, make_error_json("duplicate Content-Length header")));
                        return;
                    }
                    req.headers[key] = std::string(val);
                }
                pos = next + 2u;
            }
        }

        // Browser/CSRF hardening: loopback HTTP otherwise lets a local web page reach the bridge.
        // Reject any Origin header, require a loopback Host header with the bound port, and require
        // JSON POST bodies (so cross-site text/plain requests cannot reach /v1/eval).
        const uint16_t port = bound_port_.load(std::memory_order_acquire);
        const std::string expected_host_port = ":" + std::to_string(port);
        const auto host_it = req.headers.find("host");
        bool host_ok = false;
        if (host_it != req.headers.end()) {
            const std::string host = to_ascii_lower(host_it->second);
            host_ok = host == ("127.0.0.1" + expected_host_port) ||
                      host == ("localhost" + expected_host_port);
        }
        if (!host_ok) {
            send_response(HttpResponse::json(403, make_error_json(
                "forbidden Host header; expected 127.0.0.1:<port> or localhost:<port>")));
            return;
        }
        if (req.headers.find("origin") != req.headers.end()) {
            send_response(HttpResponse::json(403, make_error_json("Origin header is not allowed")));
            return;
        }
        if (req.method == "POST") {
            bool json_content_type = false;
            const auto ct_it = req.headers.find("content-type");
            if (ct_it != req.headers.end()) {
                std::string media_type = ct_it->second;
                const std::size_t semi = media_type.find(';');
                if (semi != std::string::npos)
                    media_type.resize(semi);
                media_type = to_ascii_lower(trim_ows(media_type));
                json_content_type = media_type == "application/json";
            }
            if (!json_content_type) {
                send_response(HttpResponse::json(415, make_error_json(
                    "POST requests must use Content-Type: application/json")));
                return;
            }
        }

        if (!check_auth(req)) {
            HttpResponse unauth = HttpResponse::json(401, make_error_json("unauthorized"));
            unauth.extra_headers.emplace_back("WWW-Authenticate", "Bearer");
            send_response(unauth);
            return;
        }

        std::size_t content_length = 0u;
        if (const auto it = req.headers.find("content-length"); it != req.headers.end()) {
            uint64_t cl = 0u;
            if (!parse_unsigned(it->second, cl)) {
                send_response(HttpResponse::json(400, make_error_json("invalid Content-Length")));
                return;
            }
            if (cl > kMaxHttpBodyBytes) {
                send_response(HttpResponse::json(413, make_error_json("request body exceeds 512 KB limit")));
                return;
            }
            content_length = static_cast<std::size_t>(cl);
        }

        const std::size_t body_offset = header_end + 4u;
        if (raw.size() > body_offset) {
            const std::size_t already = raw.size() - body_offset;
            const std::size_t take = std::min<std::size_t>(already, content_length);
            req.body.assign(raw.data() + body_offset, take);
        }
        while (req.body.size() < content_length) {
            const std::size_t need = content_length - req.body.size();
            const int to_read = static_cast<int>(std::min<std::size_t>(need, sizeof(chunk)));
            const int got = static_cast<int>(recv(sock, chunk, to_read, 0));
            if (got <= 0) {
                send_response(HttpResponse::json(400, make_error_json("truncated request body")));
                return;
            }
            req.body.append(chunk, static_cast<std::size_t>(got));
        }

        send_response(route_request(req));
    } catch (...) {
        try {
            send_response(HttpResponse::json(500, make_error_json("internal server error")));
        } catch (...) {
        }
    }
}

bool DevBridge::check_auth(const HttpRequest& req) const noexcept
{
    if (config_.token.empty())
        return true;
    const auto it = req.headers.find("authorization");
    if (it == req.headers.end())
        return false;
    const std::string_view hdr = it->second;
    constexpr std::string_view kBearer = "Bearer ";
    if (hdr.size() < kBearer.size())
        return false;
    // RFC 7235 scheme comparison is case-insensitive; token comparison is exact constant-time.
    for (std::size_t i = 0u; i < 6u; ++i) {
        char a = hdr[i];
        if (a >= 'A' && a <= 'Z')
            a = static_cast<char>(a - 'A' + 'a');
        char b = kBearer[i];
        if (b >= 'A' && b <= 'Z')
            b = static_cast<char>(b - 'A' + 'a');
        if (a != b)
            return false;
    }
    if (hdr[6] != ' ')
        return false;
    return constant_time_equals(hdr.substr(kBearer.size()), config_.token);
}

DevBridge::HttpResponse DevBridge::route_request(const HttpRequest& req)
{
    if (req.path == "/v1/health") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_health();
    }
    if (req.path == "/v1/logs") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_logs(req.query);
    }
    if (req.path == "/v1/perf") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_perf();
    }
    if (req.path == "/v1/plugins") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_plugins();
    }
    if (req.path == "/v1/scripts") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_scripts();
    }
    if (req.path == "/v1/reload") {
        if (req.method != "POST")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_reload();
    }
    if (req.path == "/v1/eval") {
        if (req.method != "POST")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_eval(req.body);
    }
    if (req.path == "/v1/inspect/player") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_inspect_player();
    }
    if (req.path == "/v1/inspect/anim") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_inspect_anim(req.query);
    }
    if (req.path == "/v1/menu") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_menu();
    }
    if (req.path == "/v1/menu/action") {
        if (req.method != "POST")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_menu_action(req.body);
    }
    if (req.path == "/v1/social") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_social();
    }
    if (req.path == "/v1/screenshot") {
        if (req.method != "GET")
            return HttpResponse::json(405, make_error_json("method not allowed"));
        return handle_screenshot(req.query);
    }
    return HttpResponse::json(404, make_error_json("not found"));
}

DevBridge::HttpResponse DevBridge::handle_health() const
{
    DevBridgeHealth h{};
    if (callbacks_.get_health)
        h = callbacks_.get_health();
    if (!std::isfinite(h.fps) || h.fps < 0.0)
        h.fps = 0.0;

    char fps_buf[32]{};
    std::snprintf(fps_buf, sizeof(fps_buf), "%.2f", h.fps);

    std::string out;
    out.reserve(256u);
    out += "{\"ok\":true,\"vise_version\":";
    append_json_escaped(out, h.vise_version);
    out += ",\"build\":";
    append_json_escaped(out, h.build);
    out += ",\"uptime_ms\":" + std::to_string(h.uptime_ms);
    out += ",\"tick_count\":" + std::to_string(h.tick_count);
    out += ",\"fps\":";
    out += fps_buf;
    out += ",\"game_thread_ready\":";
    out += (h.game_thread_ready ? "true" : "false");
    out += ",\"overlay_installed\":";
    out += (h.overlay_installed ? "true" : "false");
    out += ",\"luau_eval_ready\":";
    out += (h.luau_eval_ready ? "true" : "false");
    out += ",\"luau_plugin_faulted\":";
    out += (h.luau_plugin_faulted ? "true" : "false");
    out += ",\"luau_eval_active\":";
    out += (h.luau_eval_active ? "true" : "false");
    out += ",\"luau_eval_queued\":" + std::to_string(h.luau_eval_queued);
    out += ",\"luau_eval_stalled\":";
    out += (h.luau_eval_stalled ? "true" : "false");
    out += ",\"luau_eval_elapsed_ms\":" + std::to_string(h.luau_eval_elapsed_ms);
    out += ",\"luau_script_tick_stalled\":";
    out += (h.luau_script_tick_stalled ? "true" : "false");
    out += ",\"luau_script_tick_age_ms\":" + std::to_string(h.luau_script_tick_age_ms);
    out += ",\"plugin_count\":" + std::to_string(h.plugin_count);
    out += ",\"eval_allowed\":";
    out += (allow_eval_.load(std::memory_order_acquire) ? "true" : "false");
    out += ",\"port\":" + std::to_string(h.port != 0u ? h.port : bound_port_.load(std::memory_order_acquire));
    out += ",\"selected_port\":" + std::to_string(h.selected_port);
    out += ",\"port_fallback\":";
    out += (h.port_fallback ? "true" : "false");
    out += ",\"screenshot_backend\":";
    append_json_escaped(out, h.screenshot_backend);
    out += ",\"screenshot_backends\":[";
    for (std::size_t i = 0u; i < h.screenshot_backends.size(); ++i) {
        if (i > 0u) out.push_back(',');
        append_json_escaped(out, h.screenshot_backends[i]);
    }
    out += "]}";
    return HttpResponse::json(200, out);
}

DevBridge::HttpResponse DevBridge::handle_logs(std::string_view query) const
{
    const auto params = parse_query_string(query);

    uint64_t since = 0u;
    if (const auto it = params.find("since"); it != params.end() && !it->second.empty()) {
        if (!parse_unsigned(it->second, since))
            return HttpResponse::json(400, make_error_json("invalid 'since' parameter"));
    }

    vise_log_level_t min_level = VISE_LOG_TRACE;
    if (const auto it = params.find("level"); it != params.end() && !it->second.empty()) {
        if (!parse_log_level_query(it->second, min_level))
            return HttpResponse::json(400, make_error_json("invalid 'level' parameter"));
    }

    uint32_t limit = 200u;
    if (const auto it = params.find("limit"); it != params.end() && !it->second.empty()) {
        if (!parse_unsigned(it->second, limit))
            return HttpResponse::json(400, make_error_json("invalid 'limit' parameter"));
        limit = std::clamp(limit, 1u, 1024u);
    }

    struct CollectedEntry {
        uint64_t seq = 0u;
        uint64_t timestamp_ms = 0u;
        vise_log_level_t level = VISE_LOG_INFO;
        std::string message;
    };

    struct Collector {
        vise_log_level_t min_level = VISE_LOG_TRACE;
        const std::function<uint64_t(uint64_t)>* lookup_ts = nullptr;
        std::vector<CollectedEntry> entries;

        static void VISE_CALL on_line(void* user,
                                      uint64_t seq,
                                      vise_log_level_t lvl,
                                      vise_str_view_t msg)
        {
            auto& c = *static_cast<Collector*>(user);
            if (static_cast<int32_t>(lvl) < static_cast<int32_t>(c.min_level))
                return;
            CollectedEntry entry{};
            entry.seq = seq;
            entry.level = lvl;
            if (c.lookup_ts != nullptr && *c.lookup_ts)
                entry.timestamp_ms = (*c.lookup_ts)(seq);
            if (msg.data != nullptr && msg.len > 0u)
                entry.message.assign(msg.data, msg.len);
            c.entries.push_back(std::move(entry));
        }
    } collector{min_level, callbacks_.lookup_log_timestamp_ms ? &callbacks_.lookup_log_timestamp_ms : nullptr, {}};

    uint64_t read_last_seq = since;
    if (callbacks_.log_history != nullptr) {
        read_last_seq = callbacks_.log_history->read(since, &Collector::on_line, &collector);
    }

    std::size_t start_idx = 0u;
    std::size_t count = collector.entries.size();
    uint64_t next_seq = std::max(since, read_last_seq);

    if (count > limit) {
        if (since == 0u) {
            start_idx = count - limit;
            count = limit;
            next_seq = std::max(since, read_last_seq);
        } else {
            count = limit;
            next_seq = collector.entries[count - 1u].seq;
        }
    }

    std::string out;
    out.reserve(128u + count * 96u);
    out += "{\"ok\":true,\"next_seq\":" + std::to_string(next_seq) + ",\"entries\":[";
    for (std::size_t i = 0u; i < count; ++i) {
        if (i > 0u)
            out.push_back(',');
        const auto& e = collector.entries[start_idx + i];
        out += "{\"seq\":" + std::to_string(e.seq);
        out += ",\"timestamp_ms\":" + std::to_string(e.timestamp_ms);
        out += ",\"level\":";
        append_json_escaped(out, log_level_name_lower(e.level));
        out += ",\"message\":";
        append_json_escaped(out, e.message);
        out.push_back('}');
    }
    out += "]}";
    return HttpResponse::json(200, out);
}

DevBridge::HttpResponse DevBridge::handle_perf() const
{
    vise::PerfBudgetTracker::Snapshot snap{};
    if (callbacks_.get_perf)
        snap = callbacks_.get_perf();

    std::string out;
    out.reserve(512u);
    out += "{\"ok\":true,\"frames\":" + std::to_string(snap.frames);
    out += ",\"last_frame_us\":" + std::to_string(snap.last_frame_us);
    out += ",\"frame_hitch_count\":" + std::to_string(snap.frame_hitch_count);
    out += ",\"frame_severe_count\":" + std::to_string(snap.frame_severe_count);
    out += ",\"last_hitch\":";
    append_json_escaped(out, snap.last_hitch);
    out += ",\"scopes\":[";

    const uint32_t count = std::min<uint32_t>(
        snap.slot_count, static_cast<uint32_t>(vise::PerfBudgetTracker::max_slots));
    for (uint32_t i = 0u; i < count; ++i) {
        if (i > 0u)
            out.push_back(',');
        const auto& s = snap.scopes[i];
        out += "{\"name\":";
        append_json_escaped(out, s.name);
        out += ",\"sample_count\":" + std::to_string(s.sample_count);
        out += ",\"avg_us\":" + std::to_string(s.avg_us);
        out += ",\"p95_us\":" + std::to_string(s.p95_us);
        out += ",\"max_us\":" + std::to_string(s.max_us);
        out += ",\"hitch_count\":" + std::to_string(s.hitch_count);
        out.push_back('}');
    }
    out += "]}";
    return HttpResponse::json(200, out);
}

DevBridge::HttpResponse DevBridge::handle_plugins() const
{
    std::vector<DevBridgePluginInfo> plugins;
    if (callbacks_.get_plugins)
        plugins = callbacks_.get_plugins();

    std::string out;
    out.reserve(128u + plugins.size() * 64u);
    out += "{\"ok\":true,\"plugins\":[";
    for (std::size_t i = 0u; i < plugins.size(); ++i) {
        if (i > 0u)
            out.push_back(',');
        out += "{\"name\":";
        append_json_escaped(out, plugins[i].name);
        out += ",\"version\":";
        append_json_escaped(out, plugins[i].version);
        out += ",\"loaded\":";
        out += (plugins[i].loaded ? "true" : "false");
        out += ",\"faulted\":";
        out += (plugins[i].faulted ? "true" : "false");
        out.push_back('}');
    }
    out += "]}";
    return HttpResponse::json(200, out);
}

DevBridge::HttpResponse DevBridge::handle_scripts() const
{
    const vise_luau_dev_list_scripts_fn fn =
        callbacks_.get_luau_list_scripts ? callbacks_.get_luau_list_scripts() : nullptr;
    if (fn == nullptr)
        return HttpResponse::json(503, make_error_json("vise-luau dev_list_scripts symbol unavailable"));

    int status = 500;
    std::string payload;
    (void)call_luau_json_api(
        [fn](char* out_buf, std::size_t out_cap, std::size_t* out_len) {
            return fn(out_buf, out_cap, out_len);
        },
        status,
        payload);
    return HttpResponse::json(status, payload);
}

DevBridge::HttpResponse DevBridge::handle_reload() const
{
    const vise_luau_dev_reload_fn fn =
        callbacks_.get_luau_reload ? callbacks_.get_luau_reload() : nullptr;
    if (fn == nullptr)
        return HttpResponse::json(503, make_error_json("vise-luau dev_reload symbol unavailable"));

    int status = 500;
    std::string payload;
    (void)call_luau_json_api(
        [fn](char* out_buf, std::size_t out_cap, std::size_t* out_len) {
            return fn(out_buf, out_cap, out_len);
        },
        status,
        payload);
    return HttpResponse::json(status, payload);
}

DevBridge::HttpResponse DevBridge::handle_eval(std::string_view body) const
{
    if (!allow_eval_.load(std::memory_order_acquire))
        return HttpResponse::json(403, make_error_json(
            "Luau eval is disabled; enable 'Allow Luau eval' in VISE settings"));

    EvalBody parsed{};
    std::string parse_error;
    if (!parse_eval_body(body, parsed, parse_error))
        return HttpResponse::json(400, make_error_json(parse_error));

    const vise_luau_dev_eval_fn fn =
        callbacks_.get_luau_eval ? callbacks_.get_luau_eval() : nullptr;
    if (fn == nullptr)
        return HttpResponse::json(503, make_error_json("vise-luau dev_eval symbol unavailable"));

    int status = 500;
    std::string payload;
    // Eval can have side effects, so invoke once with the full response limit instead of
    // retrying with a larger buffer when the 64 KB default would overflow.
    (void)call_luau_json_api(
        [fn, &parsed](char* out_buf, std::size_t out_cap, std::size_t* out_len) {
            return fn(parsed.code.data(), parsed.code.size(), parsed.timeout_ms,
                      out_buf, out_cap, out_len);
        },
        status,
        payload,
        kDevBridgeMaxLuauResponseBytes,
        false);
    return HttpResponse::json(status, payload);
}

DevBridge::HttpResponse DevBridge::handle_inspect_player() const
{
    // Fixed read-only snippet; not gated by allow_eval.
    static constexpr std::string_view kSnippet = R"LUAU(
local ok_p, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
if not ok_p or ped == nil then return { available = false, error = tostring(ped) } end
local ok_ex, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", ped)
if not ok_ex or not exists then return { available = false, exists = false } end
local ok_c, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
local ok_h, heading = pcall(vise.native.call, "ENTITY::GET_ENTITY_HEADING", "h->f32", ped)
local ok_m, model = pcall(vise.native.call, "ENTITY::GET_ENTITY_MODEL", "h->u64", ped)
local ok_hp, health = pcall(vise.native.call, "ENTITY::GET_ENTITY_HEALTH", "h->i32", ped)
local ok_mh, max_health = pcall(vise.native.call, "ENTITY::GET_ENTITY_MAX_HEALTH", "h,b->i32", ped, false)
local ok_d, dead = pcall(vise.native.call, "ENTITY::IS_ENTITY_DEAD", "h->b", ped)
local ok_w, wanted = pcall(vise.native.call, "PLAYER::GET_PLAYER_WANTED_LEVEL", "h->i32", ped)
local ok_iv, in_veh = pcall(vise.native.call, "PED::IS_PED_IN_ANY_VEHICLE", "h,b,b,b->b", ped, false, false, false)
local veh = nil
if ok_iv and in_veh then
  local ok_v, v = pcall(vise.native.call, "PED::GET_VEHICLE_PED_IS_USING", "h,b->h", ped, false)
  if ok_v and v ~= nil then
    local ok_ve, ve = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", v)
    local ok_vm, vm = pcall(vise.native.call, "ENTITY::GET_ENTITY_MODEL", "h->u64", v)
    veh = { exists = ok_ve and ve == true, model = if ok_vm then vm else nil }
  end
end
return {
  available = true, exists = true,
  coords = if ok_c then { x = x, y = y, z = z } else nil,
  heading = if ok_h then heading else nil,
  model = if ok_m then model else nil,
  health = if ok_hp then health else nil,
  max_health = if ok_mh then max_health else nil,
  dead = if ok_d then dead else nil,
  wanted_level = if ok_w then wanted else nil,
  in_vehicle = if ok_iv then in_veh else false,
  vehicle = veh,
}
)LUAU";

    const vise_luau_dev_eval_fn fn = callbacks_.get_luau_inspect_eval
        ? callbacks_.get_luau_inspect_eval()
        : (callbacks_.get_luau_eval ? callbacks_.get_luau_eval() : nullptr);
    if (fn == nullptr)
        return HttpResponse::json(503, make_error_json("vise-luau dev_eval symbol unavailable"));

    int status = 500;
    std::string payload;
    (void)call_luau_json_api(
        [fn](char* out_buf, std::size_t out_cap, std::size_t* out_len) {
            return fn(kSnippet.data(), kSnippet.size(), 2000u, out_buf, out_cap, out_len);
        },
        status,
        payload);
    return HttpResponse::json(status, payload);
}

DevBridge::HttpResponse DevBridge::handle_inspect_anim(std::string_view query) const
{
    const auto params = parse_query_string(query);
    auto luau_value = [](const std::string& raw) -> std::string {
        if (raw.empty())
            return "nil";
        // Accept 0x... or decimal hashes as numbers; everything else as a safely quoted string.
        bool numeric = raw.size() > 2u && raw[0] == '0' && (raw[1] == 'x' || raw[1] == 'X');
        bool all_hex = numeric;
        for (std::size_t i = 2u; numeric && i < raw.size(); ++i)
            all_hex = all_hex && ((raw[i] >= '0' && raw[i] <= '9') ||
                                  (raw[i] >= 'a' && raw[i] <= 'f') ||
                                  (raw[i] >= 'A' && raw[i] <= 'F'));
        bool all_dec = !raw.empty();
        for (char ch : raw)
            all_dec = all_dec && (ch >= '0' && ch <= '9');
        if ((numeric && all_hex) || all_dec)
            return raw;
        std::string out = "\"";
        for (char ch : raw) {
            switch (ch) {
            case '\\': out += "\\\\"; break;
            case '"': out += "\\\""; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            default:
                if (static_cast<unsigned char>(ch) >= 0x20u)
                    out.push_back(ch);
                break;
            }
        }
        out.push_back('"');
        return out;
    };

    const std::string dict_raw = params.count("dict") ? params.at("dict") : std::string();
    const std::string clip_raw = params.count("clip") ? params.at("clip") : std::string();
    const std::string dict_expr = luau_value(dict_raw);
    const std::string clip_expr = luau_value(clip_raw);

    std::string snippet = "local dict_arg = " + dict_expr + "\nlocal clip_arg = " + clip_expr + "\n";
    snippet += R"LUAU(
if type(vise.anim) ~= "table" then return { available = false, error = "vise.anim API unavailable" } end
local out = { available = true, dict = dict_arg, clip = clip_arg, pose_available = false, custom_packs = {} }
if type(vise.anim.pose) == "table" and type(vise.anim.pose.is_available) == "function" then
  local ok_p, avail = pcall(vise.anim.pose.is_available)
  out.pose_available = ok_p and avail == true
end
if type(vise.anim.list_custom) == "function" then
  local ok_lc, packs = pcall(vise.anim.list_custom)
  if ok_lc and type(packs) == "table" then out.custom_packs = packs; out.custom_pack_count = #packs end
end
if dict_arg ~= nil then
  if type(vise.anim.hash) == "function" then local ok_h, h = pcall(vise.anim.hash, dict_arg); if ok_h then out.dict_hash = h end end
  if type(vise.anim.dict_exists) == "function" then local ok_ex, exists = pcall(vise.anim.dict_exists, dict_arg); if ok_ex then out.dict_exists = exists end end
  if type(vise.anim.has_dict_loaded) == "function" then local ok_ld, loaded = pcall(vise.anim.has_dict_loaded, dict_arg); if ok_ld then out.has_dict_loaded = loaded end end
  if clip_arg ~= nil then
    if type(vise.anim.hash) == "function" then local ok_ch, ch = pcall(vise.anim.hash, clip_arg); if ok_ch then out.clip_hash = ch end end
    local ok_ped, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
    if ok_ped and ped ~= nil and type(vise.anim.is_playing) == "function" then
      local ok_pl, playing = pcall(vise.anim.is_playing, ped, dict_arg, clip_arg)
      if ok_pl then out.is_playing = playing end
    end
  end
end
return out
)LUAU";

    const vise_luau_dev_eval_fn fn = callbacks_.get_luau_inspect_eval
        ? callbacks_.get_luau_inspect_eval()
        : (callbacks_.get_luau_eval ? callbacks_.get_luau_eval() : nullptr);
    if (fn == nullptr)
        return HttpResponse::json(503, make_error_json("vise-luau dev_eval symbol unavailable"));

    int status = 500;
    std::string payload;
    (void)call_luau_json_api(
        [fn, &snippet](char* out_buf, std::size_t out_cap, std::size_t* out_len) {
            return fn(snippet.data(), snippet.size(), 2000u, out_buf, out_cap, out_len);
        },
        status,
        payload);
    return HttpResponse::json(status, payload);
}

DevBridge::HttpResponse DevBridge::handle_social() const
{
    try {
        return HttpResponse::json(200, social_bridge_json());
    } catch (...) {
        return HttpResponse::json(500, make_error_json("social snapshot failed"));
    }
}

DevBridge::HttpResponse DevBridge::handle_menu() const
{
    const vise_menu_dev_state_fn fn =
        callbacks_.get_menu_state ? callbacks_.get_menu_state() : nullptr;
    if (fn == nullptr)
        return HttpResponse::json(503, make_error_json("vise-menu dev_state symbol unavailable"));

    int status = 500;
    std::string payload;
    (void)call_luau_json_api(
        [fn](char* out_buf, std::size_t out_cap, std::size_t* out_len) {
            return fn(out_buf, out_cap, out_len);
        },
        status,
        payload);
    return HttpResponse::json(status, payload);
}

DevBridge::HttpResponse DevBridge::handle_menu_action(std::string_view body) const
{
    const vise_menu_dev_action_fn fn =
        callbacks_.get_menu_action ? callbacks_.get_menu_action() : nullptr;
    if (fn == nullptr)
        return HttpResponse::json(503, make_error_json("vise-menu dev_action symbol unavailable"));

    JsonCursor cur{body, 0u};
    if (!cur.consume('{'))
        return HttpResponse::json(400, make_error_json("expected JSON object"));

    std::string action;
    std::string key;
    bool has_action = false;
    cur.skip_ws();
    if (!cur.consume('}')) {
        for (;;) {
            std::string field;
            if (!cur.parse_string(field) || !cur.consume(':'))
                return HttpResponse::json(400, make_error_json("malformed JSON object"));
            if (field == "action") {
                if (!cur.parse_string(action))
                    return HttpResponse::json(400, make_error_json("'action' must be a string"));
                has_action = true;
            } else if (field == "key") {
                if (!cur.parse_string(key))
                    return HttpResponse::json(400, make_error_json("'key' must be a string"));
            } else if (!cur.skip_value()) {
                return HttpResponse::json(400, make_error_json("invalid JSON value"));
            }
            if (cur.consume(','))
                continue;
            if (cur.consume('}'))
                break;
            return HttpResponse::json(400, make_error_json("expected ',' or '}'"));
        }
    }
    cur.skip_ws();
    if (cur.pos != cur.src.size())
        return HttpResponse::json(400, make_error_json("trailing content after JSON object"));
    if (!has_action || action.empty())
        return HttpResponse::json(400, make_error_json("missing non-empty 'action' field"));
    if (action.find('\0') != std::string::npos || key.find('\0') != std::string::npos)
        return HttpResponse::json(400, make_error_json("menu action and key must not contain NUL bytes"));

    const vise_status_t st = fn(action.c_str(), key.empty() ? nullptr : key.c_str());
    if (st == VISE_OK)
        return HttpResponse::json(200, R"({"ok":true,"queued":true})");
    if (st == VISE_ERR_INVALID_ARG)
        return HttpResponse::json(400, make_error_json("invalid menu action or key"));
    if (st == VISE_ERR_OUT_OF_MEMORY)
        return HttpResponse::json(429, make_error_json("menu action queue is full"));
    if (st == VISE_ERR_UNAVAILABLE)
        return HttpResponse::json(503, make_error_json("vise-menu runtime unavailable"));
    return HttpResponse::json(500, make_error_json("failed to enqueue menu action"));
}

DevBridge::HttpResponse DevBridge::handle_screenshot(std::string_view query) const
{
    const auto params = parse_query_string(query);

    uint32_t max_width = kDevBridgeDefaultScreenshotMaxWidth;
    if (const auto it = params.find("max_width"); it != params.end() && !it->second.empty()) {
        if (!parse_unsigned(it->second, max_width))
            return HttpResponse::json(400, make_error_json("invalid 'max_width' parameter"));
    }

    std::string format = "png";
    if (const auto it = params.find("format"); it != params.end() && !it->second.empty())
        format = to_ascii_lower(it->second);
    if (format != "png" && format != "json")
        return HttpResponse::json(400, make_error_json("format must be 'png' or 'json'"));

    std::string scope = "game";
    if (const auto it = params.find("scope"); it != params.end() && !it->second.empty())
        scope = to_ascii_lower(it->second);
    if (scope != "game" && scope != "composited")
        return HttpResponse::json(400, make_error_json("scope must be 'game' or 'composited'"));

    if (!callbacks_.capture_screenshot)
        return HttpResponse::json(503, make_error_json("screenshot capture unavailable"));

    const DevBridgeScreenshot shot = callbacks_.capture_screenshot(scope, 2000u);
    if (!shot.ok || shot.width == 0u || shot.height == 0u ||
        shot.rgba.size() < static_cast<std::size_t>(shot.width) * static_cast<std::size_t>(shot.height) * 4u) {
        const std::string_view err =
            shot.error.empty() ? std::string_view("screenshot capture failed")
                               : std::string_view(shot.error);
        return HttpResponse::json(503, make_error_json(err));
    }

    std::vector<uint8_t> scaled;
    uint32_t final_w = shot.width;
    uint32_t final_h = shot.height;
    const uint8_t* encode_src = shot.rgba.data();
    if (max_width > 0u && shot.width > max_width) {
        if (!downscale_rgba8(shot.rgba.data(), shot.width, shot.height, max_width,
                             scaled, final_w, final_h)) {
            return HttpResponse::json(500, make_error_json("failed to downscale screenshot"));
        }
        encode_src = scaled.data();
    }

    std::vector<uint8_t> png;
    if (!encode_png_rgba8(encode_src, final_w, final_h, png))
        return HttpResponse::json(500, make_error_json("failed to encode PNG screenshot"));

    const std::string backend = shot.backend.empty() ? std::string("unknown") : shot.backend;
    const std::string crop = shot.crop.empty() ? std::string("full") : shot.crop;
    const std::string reported_scope = shot.scope.empty() ? scope : shot.scope;

    if (format == "json") {
        const std::string b64 = base64_encode(png.data(), png.size());
        std::string out;
        out.reserve(192u + b64.size());
        out += "{\"ok\":true,\"width\":" + std::to_string(final_w);
        out += ",\"height\":" + std::to_string(final_h);
        out += ",\"format\":\"png\",\"backend\":";
        append_json_escaped(out, backend);
        out += ",\"scope\":";
        append_json_escaped(out, reported_scope);
        out += ",\"crop\":";
        append_json_escaped(out, crop);
        out += ",\"overlays_included\":";
        out += (shot.overlays_included ? "true" : "false");
        out += ",\"base64\":\"";
        out += b64;
        out += "\"}";
        return HttpResponse::json(200, out);
    }

    HttpResponse resp{};
    resp.status = 200;
    resp.content_type = "image/png";
    resp.extra_headers.emplace_back("X-Vise-Width", std::to_string(final_w));
    resp.extra_headers.emplace_back("X-Vise-Height", std::to_string(final_h));
    resp.extra_headers.emplace_back("X-Vise-Backend", backend);
    resp.extra_headers.emplace_back("X-Vise-Scope", reported_scope);
    resp.extra_headers.emplace_back("X-Vise-Crop", crop);
    resp.extra_headers.emplace_back("X-Vise-Overlays", shot.overlays_included ? "true" : "false");
    resp.body = std::move(png);
    return resp;
}

} // namespace vise::core
