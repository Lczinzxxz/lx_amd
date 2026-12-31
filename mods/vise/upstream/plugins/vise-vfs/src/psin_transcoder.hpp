#pragma once

// Portable PSIN -> XML transcoder for vise-vfs.
// Stock binary tuning blobs become plain XML in RAM so vise.xml_patch.v1
// can edit them. Header-only, C++20, no third-party dependencies.
//
// Chunk framing and the 0x3FAC7125 signed-byte Jenkins checksum match the
// 1.0.2.1 on-disk layout. Local blobs use LSCH / LENM / LRSC. Portable blobs
// use PMAP / PSCH / PSIG / optional STDN / STNS. PSCH definitions are
// byte-swapped with the 0x002948A0 remap before the same emitter runs.

#include <cctype>
#include <charconv>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

namespace vise_vfs::psin {

inline constexpr std::size_t kMaxBlobBytes = 16u * 1024u * 1024u;
inline constexpr std::size_t kMaxRecursionDepth = 64u;
inline constexpr std::uint32_t kJenkinsSeed = 0x3FAC7125u;
inline constexpr std::uint32_t kSchemaMarkerHashLimit = 0x1000u;

struct PsinSection {
    std::string tag;
    std::uint32_t offset = 0u;
    std::uint32_t length = 0u;
};

struct PsinInfo {
    std::uint32_t length = 0u;
    std::uint32_t stored_checksum = 0u;
    std::uint32_t computed_checksum = 0u;
    std::uint32_t platform_tag = 0u;
    bool checksum_ok = false;
    bool pmap_layout = false;
    std::vector<PsinSection> sections;
};

using NameTable = std::unordered_map<std::uint32_t, std::string>;

struct TranscodeResult {
    bool ok = false;
    std::string xml;
    std::string error;
};

namespace detail {

inline bool read_be16(std::string_view bytes, std::size_t offset, std::uint16_t& out) noexcept {
    if (offset > bytes.size() || bytes.size() - offset < 2u) {
        return false;
    }
    const auto* p = reinterpret_cast<const unsigned char*>(bytes.data() + offset);
    out = static_cast<std::uint16_t>((static_cast<unsigned>(p[0]) << 8) | static_cast<unsigned>(p[1]));
    return true;
}

inline bool read_be64(std::string_view bytes, std::size_t offset, std::uint64_t& out) noexcept {
    if (offset > bytes.size() || bytes.size() - offset < 8u) {
        return false;
    }
    const auto* p = reinterpret_cast<const unsigned char*>(bytes.data() + offset);
    out = 0u;
    for (int i = 0; i < 8; ++i) {
        out = (out << 8) | static_cast<std::uint64_t>(p[i]);
    }
    return true;
}

inline bool read_be32(std::string_view bytes, std::size_t offset, std::uint32_t& out) noexcept {
    if (offset > bytes.size() || bytes.size() - offset < 4u) {
        return false;
    }
    const auto* p = reinterpret_cast<const unsigned char*>(bytes.data() + offset);
    out = (static_cast<std::uint32_t>(p[0]) << 24) | (static_cast<std::uint32_t>(p[1]) << 16) |
          (static_cast<std::uint32_t>(p[2]) << 8) | static_cast<std::uint32_t>(p[3]);
    return true;
}

inline bool read_bytes(std::string_view bytes, std::size_t offset, std::size_t count, const unsigned char*& out) noexcept {
    if (count > bytes.size() || offset > bytes.size() - count) {
        return false;
    }
    out = reinterpret_cast<const unsigned char*>(bytes.data() + offset);
    return true;
}

template <typename T>
bool load_le(std::string_view bytes, std::size_t offset, T& out) noexcept {
    if (sizeof(T) > bytes.size() || offset > bytes.size() - sizeof(T)) {
        return false;
    }
    T value{};
    std::memcpy(&value, bytes.data() + offset, sizeof(T));
    out = value;
    return true;
}

inline bool tag_eq(std::string_view bytes, std::size_t offset, char a, char b, char c, char d) noexcept {
    const unsigned char* p = nullptr;
    if (!read_bytes(bytes, offset, 4u, p)) {
        return false;
    }
    return p[0] == static_cast<unsigned char>(a) && p[1] == static_cast<unsigned char>(b) &&
           p[2] == static_cast<unsigned char>(c) && p[3] == static_cast<unsigned char>(d);
}

inline std::string tag_string(std::string_view bytes, std::size_t offset) {
    const unsigned char* p = nullptr;
    if (!read_bytes(bytes, offset, 4u, p)) {
        return {};
    }
    std::string tag(4u, '\0');
    tag[0] = static_cast<char>(p[0]);
    tag[1] = static_cast<char>(p[1]);
    tag[2] = static_cast<char>(p[2]);
    tag[3] = static_cast<char>(p[3]);
    return tag;
}

inline bool is_name_start(unsigned char c) noexcept {
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '_' || c == ':';
}

inline bool is_name_char(unsigned char c) noexcept {
    return is_name_start(c) || (c >= '0' && c <= '9') || c == '-' || c == '.' ;
}

inline bool valid_xml_name(std::string_view name) noexcept {
    if (name.empty() || name.size() > 256u || !is_name_start(static_cast<unsigned char>(name.front()))) {
        return false;
    }
    for (const char ch : name) {
        if (!is_name_char(static_cast<unsigned char>(ch))) {
            return false;
        }
    }
    return true;
}

inline void append_hex8(std::string& out, std::uint32_t value) {
    static constexpr char kDigits[] = "0123456789ABCDEF";
    for (int shift = 28; shift >= 0; shift -= 4) {
        out.push_back(kDigits[(value >> shift) & 0xFu]);
    }
}

inline std::string hash_token(std::uint32_t hash) {
    std::string out = "_0x";
    append_hex8(out, hash);
    return out;
}

inline std::string resolve_name(std::uint32_t hash, const NameTable* names) {
    if (names != nullptr) {
        const auto it = names->find(hash);
        if (it != names->end() && valid_xml_name(it->second)) {
            return it->second;
        }
    }
    return hash_token(hash);
}

inline void append_xml_text(std::string& out, std::string_view text) {
    for (const unsigned char c : text) {
        if (c == '&') {
            out += "&amp;";
        } else if (c == '<') {
            out += "&lt;";
        } else if (c == '>') {
            out += "&gt;";
        } else if (c == '\t' || c == '\n' || c == '\r' || c >= 0x20u) {
            out.push_back(static_cast<char>(c));
        } else {
            out += "&#";
            out += std::to_string(static_cast<unsigned>(c));
            out.push_back(';');
        }
    }
}

inline void append_xml_attr(std::string& out, std::string_view text) {
    for (const unsigned char c : text) {
        if (c == '&') {
            out += "&amp;";
        } else if (c == '<') {
            out += "&lt;";
        } else if (c == '"') {
            out += "&quot;";
        } else if (c == '\t' || c == '\n' || c == '\r' || c >= 0x20u) {
            out.push_back(static_cast<char>(c));
        } else {
            out += "&#";
            out += std::to_string(static_cast<unsigned>(c));
            out.push_back(';');
        }
    }
}

inline std::string format_f32(float value, bool& ok) {
    ok = false;
    const double widened = static_cast<double>(value);
    if (!std::isfinite(widened)) {
        return {};
    }
    char buffer[64];
    const std::to_chars_result result =
        std::to_chars(buffer, buffer + sizeof(buffer), widened, std::chars_format::general, 9);
    if (result.ec != std::errc{}) {
        return {};
    }
    ok = true;
    return std::string(buffer, result.ptr);
}

inline bool align16_u32(std::uint32_t value, std::uint32_t& out) noexcept {
    if (value > 0xFFFFFFF0u) {
        return false;
    }
    out = (value + 15u) & ~15u;
    return true;
}

struct SchemaRec {
    std::uint32_t name_hash = 0u;
    std::uint32_t size = 0u;
    std::size_t instance_off = 0u;
};

struct MemberRec {
    std::uint32_t name_hash = 0u;
    std::uint32_t offset = 0u;
    std::uint8_t type = 0u;
    std::uint8_t subtype = 0u;
    std::uint32_t extra = 0u;
    bool marker = false;
};

struct StructRec {
    std::uint32_t name_hash = 0u;
    std::uint32_t aux_hash = 0u;
    std::uint32_t size = 0u;
    std::uint16_t member_count = 0u;
    std::size_t member_begin = 0u;
};

struct EnumValue {
    std::int64_t value = 0;
    std::uint32_t name_hash = 0u;
};

struct EnumRec {
    std::uint32_t name_hash = 0u;
    std::uint32_t aux_hash = 0u;
    std::vector<EnumValue> values;
};

struct Parsed {
    bool pmap = false;
    std::vector<SchemaRec> schema;
    std::vector<StructRec> structs;
    std::vector<MemberRec> members;
    std::vector<EnumRec> enums;
    std::string_view string_pool;
};

inline int field_width(std::uint8_t type) noexcept {
    switch (type) {
    case 0x01:
    case 0x10:
    case 0x11:
        return 1;
    case 0x12:
    case 0x13:
        return 2;
    case 0x14:
    case 0x15:
    case 0x21:
    case 0x4A:
    case 0x62:
        return 4;
    case 0x05:
    case 0x07:
    case 0x16:
    case 0x17:
    case 0x42:
    case 0x65:
        return 8;
    case 0x31:
    case 0x52:
    case 0x5C:
        return 16;
    default:
        return 0;
    }
}

inline std::uint8_t remap_disk_type(std::uint8_t disk, std::uint8_t selector) noexcept {
    const unsigned sel = static_cast<unsigned>(selector) & 0x3Fu;
    switch (disk) {
    case 0x0B: {
        static constexpr std::uint8_t kTable[] = {0x40, 0x42, 0x42, 0x44, 0x45, 0x47, 0x49, 0x4A,
                                                  0x4A, 0x4A, 0x4B, 0x4D, 0x4D, 0x4E, 0x4F, 0x4F};
        return sel < sizeof(kTable) ? kTable[sel] : static_cast<std::uint8_t>(0);
    }
    case 0x0C: {
        static constexpr std::uint8_t kTable[] = {0x05, 0x07, 0x07, 0x07, 0x07, 0x0C, 0x0A};
        return sel < sizeof(kTable) ? kTable[sel] : static_cast<std::uint8_t>(0);
    }
    case 0x0D: {
        static constexpr std::uint8_t kTable[] = {0x52, 0x53, 0x50, 0x58, 0x50, 0x56, 0x5A,
                                                  0x5A, 0x5A, 0x00, 0x5C, 0x54, 0x5E};
        return sel < sizeof(kTable) ? kTable[sel] : static_cast<std::uint8_t>(0);
    }
    case 0x0E: {
        static constexpr std::uint8_t kTable[] = {0x69, 0x62, 0x61, 0x60};
        return sel < sizeof(kTable) ? kTable[sel] : static_cast<std::uint8_t>(0);
    }
    case 0x0F: {
        static constexpr std::uint8_t kTable[] = {0x65, 0x64, 0x63, 0x67, 0x68};
        return sel < sizeof(kTable) ? kTable[sel] : static_cast<std::uint8_t>(0);
    }
    case 0x10: {
        static constexpr std::uint8_t kTable[] = {0x00, 0x71, 0x73, 0x75};
        return sel < sizeof(kTable) ? kTable[sel] : static_cast<std::uint8_t>(0);
    }
    case 0x26: {
        static constexpr std::uint8_t kTable[] = {0x76, 0x77};
        return sel < sizeof(kTable) ? kTable[sel] : static_cast<std::uint8_t>(0);
    }
    case 0x00: return 0x01;
    case 0x01: return 0x10;
    case 0x02: return 0x11;
    case 0x03: return 0x12;
    case 0x04: return 0x13;
    case 0x05: return 0x14;
    case 0x06: return 0x15;
    case 0x07: return 0x21;
    case 0x08:
    case 0x09:
    case 0x0A: return 0x00;
    case 0x11: return 0x36;
    case 0x12: return 0x38;
    case 0x13: return 0x31;
    case 0x14: return 0x33;
    case 0x15: return 0x34;
    case 0x16: return 0x35;
    case 0x17: return 0x36;
    case 0x18: return 0x38;
    case 0x19: return 0x22;
    case 0x1A: return 0x02;
    case 0x1B: return 0x03;
    case 0x1C: return 0x16;
    case 0x1D: return 0x17;
    case 0x1E: return 0x20;
    case 0x1F: return 0x16;
    case 0x20: return 0x17;
    case 0x21: return 0x23;
    case 0x22: return 0x08;
    case 0x23: return 0x30;
    case 0x24: return 0x34;
    case 0x25: return 0x39;
    case 0x27: return 0x0D;
    case 0x28: return 0x32;
    case 0xC8: return 0x44;
    case 0xC9: return 0x49;
    case 0xCA: return 0x5C;
    case 0xCB: return 0x52;
    case 0xCC: return 0x73;
    case 0xCD: return 0x75;
    case 0xCE: return 0x71;
    default: return 0x00;
    }
}

inline const StructRec* find_struct(const Parsed& parsed, std::uint32_t hash) noexcept {
    for (const StructRec& rec : parsed.structs) {
        if (rec.name_hash == hash) {
            return &rec;
        }
    }
    return nullptr;
}

inline const EnumRec* find_enum(const Parsed& parsed, std::uint32_t hash) noexcept {
    for (const EnumRec& rec : parsed.enums) {
        if (rec.name_hash == hash) {
            return &rec;
        }
    }
    return nullptr;
}

struct EmitState {
    const Parsed* parsed = nullptr;
    std::string_view bytes;
    const NameTable* names = nullptr;
    std::string xml;
    std::string error;
    bool failed = false;

    void fail(std::string message) {
        if (!failed) {
            failed = true;
            error = std::move(message);
        }
    }
};

inline bool range_ok(std::size_t offset, std::size_t width, std::size_t limit) noexcept {
    return width <= limit && offset <= limit - width;
}

inline void emit_instance(EmitState& state, std::size_t schema_index, std::size_t depth);

inline void emit_field(EmitState& state, std::uint8_t type, std::uint8_t subtype, std::uint32_t extra,
                       std::size_t absolute, std::size_t depth) {
    if (state.failed) {
        return;
    }
    const int width = field_width(type);
    if (width <= 0 || !range_ok(absolute, static_cast<std::size_t>(width), state.bytes.size())) {
        state.fail("field read out of bounds");
        return;
    }
    const std::size_t at = absolute;
    switch (type) {
    case 0x01:
    case 0x10:
    case 0x11: {
        const unsigned char* p = nullptr;
        if (!read_bytes(state.bytes, at, 1u, p)) {
            state.fail("field read out of bounds");
            return;
        }
        const unsigned raw = p[0];
        if (type == 0x10) {
            state.xml += std::to_string(static_cast<int>(static_cast<std::int8_t>(raw)));
        } else {
            state.xml += std::to_string(raw);
        }
        return;
    }
    case 0x12:
    case 0x13: {
        if (type == 0x12) {
            std::int16_t value = 0;
            if (!load_le(state.bytes, at, value)) {
                state.fail("field read out of bounds");
                return;
            }
            state.xml += std::to_string(static_cast<int>(value));
        } else {
            std::uint16_t value = 0;
            if (!load_le(state.bytes, at, value)) {
                state.fail("field read out of bounds");
                return;
            }
            state.xml += std::to_string(static_cast<unsigned>(value));
        }
        return;
    }
    case 0x14: {
        std::int32_t value = 0;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        state.xml += std::to_string(static_cast<long long>(value));
        return;
    }
    case 0x15: {
        std::uint32_t value = 0u;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        state.xml += std::to_string(static_cast<unsigned long long>(value));
        return;
    }
    case 0x16: {
        std::int64_t value = 0;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        state.xml += std::to_string(value);
        return;
    }
    case 0x17: {
        std::uint64_t value = 0u;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        state.xml += std::to_string(value);
        return;
    }
    case 0x21: {
        float value = 0.f;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        bool ok = false;
        const std::string text = format_f32(value, ok);
        if (!ok) {
            state.fail("non-finite float");
            return;
        }
        append_xml_attr(state.xml, text);
        return;
    }
    case 0x31: {
        float xyzw[4] = {};
        for (int i = 0; i < 4; ++i) {
            if (!load_le(state.bytes, at + static_cast<std::size_t>(i) * 4u, xyzw[i])) {
                state.fail("field read out of bounds");
                return;
            }
        }
        static constexpr char kAxes[4] = {'x', 'y', 'z', 'w'};
        for (int i = 0; i < 4; ++i) {
            bool ok = false;
            const std::string text = format_f32(xyzw[i], ok);
            if (!ok) {
                state.fail("non-finite float");
                return;
            }
            state.xml.push_back(' ');
            state.xml.push_back(kAxes[i]);
            state.xml += "=\"";
            append_xml_attr(state.xml, text);
            state.xml.push_back('"');
        }
        return;
    }
    case 0x4A: {
        std::uint32_t value = 0u;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        append_xml_text(state.xml, resolve_name(value, state.names));
        return;
    }
    case 0x42: {
        std::uint64_t coded = 0u;
        if (!load_le(state.bytes, at, coded)) {
            state.fail("field read out of bounds");
            return;
        }
        if (coded == 0u || coded == 0xAAAAAAAAAAAAAAAAull) {
            return;
        }
        const auto pool_off = static_cast<std::uint32_t>(coded & 0xFFFFFFFFull);
        const auto pool_len = static_cast<std::uint32_t>(coded >> 32);
        const std::string_view pool = state.parsed->string_pool;
        if (static_cast<std::size_t>(pool_off) > pool.size()) {
            state.fail("string reference out of bounds");
            return;
        }
        std::size_t length = pool_len;
        if (pool_len == 0u) {
            length = 0u;
            while (static_cast<std::size_t>(pool_off) + length < pool.size() &&
                   pool[static_cast<std::size_t>(pool_off) + length] != '\0' && length < 4096u) {
                ++length;
            }
        }
        if (static_cast<std::size_t>(pool_off) > pool.size() || length > pool.size() - pool_off) {
            state.fail("string reference out of bounds");
            return;
        }
        append_xml_text(state.xml, pool.substr(pool_off, length));
        return;
    }
    case 0x62: {
        std::int32_t value = 0;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        const EnumRec* en = find_enum(*state.parsed, extra);
        if (en != nullptr) {
            for (const EnumValue& item : en->values) {
                if (item.value == static_cast<std::int64_t>(value)) {
                    append_xml_text(state.xml, resolve_name(item.name_hash, state.names));
                    return;
                }
            }
        }
        state.xml += std::to_string(static_cast<long long>(value));
        return;
    }
    case 0x65: {
        std::uint32_t value = 0u;
        if (!load_le(state.bytes, at, value)) {
            state.fail("field read out of bounds");
            return;
        }
        append_hex8(state.xml, value);
        return;
    }
    case 0x05:
    case 0x07: {
        std::uint64_t coded = 0u;
        if (!load_le(state.bytes, at, coded)) {
            state.fail("field read out of bounds");
            return;
        }
        if (coded == 0xAAAAAAAAAAAAAAAAull) {
            return;
        }
        if (coded >= state.parsed->schema.size()) {
            state.fail("struct reference out of range");
            return;
        }
        const auto index = static_cast<std::size_t>(coded);
        const SchemaRec& target = state.parsed->schema[index];
        if (target.name_hash != extra && find_struct(*state.parsed, extra) == nullptr) {
            state.fail("struct reference hash missing");
            return;
        }
        if (find_struct(*state.parsed, target.name_hash) == nullptr) {
            state.fail("struct reference hash missing");
            return;
        }
        emit_instance(state, index, depth + 1u);
        return;
    }
    case 0x52:
    case 0x5C: {
        std::uint64_t first = 0u;
        std::uint64_t second = 0u;
        if (!load_le(state.bytes, at, first) || !load_le(state.bytes, at + 8u, second)) {
            state.fail("field read out of bounds");
            return;
        }
        const std::uint64_t pointer = (type == 0x5C) ? second : first;
        const std::uint64_t count_word = (type == 0x5C) ? first : second;
        if (count_word > 1000000u) {
            state.fail("array count rejected");
            return;
        }
        const auto count = static_cast<std::size_t>(count_word);
        const int stride = field_width(subtype);
        if (stride <= 0) {
            state.fail("unsupported array element type");
            return;
        }
        const auto index = static_cast<std::uint32_t>(pointer & 0xFFFFFu);
        const std::uint64_t byte_off = (pointer >> 20) & 0xFFFFFFFFFull;
        if (index == 0u || static_cast<std::size_t>(index) > state.parsed->schema.size()) {
            state.fail("array pointer out of range");
            return;
        }
        const SchemaRec& owner = state.parsed->schema[static_cast<std::size_t>(index - 1u)];
        if (byte_off > owner.size) {
            state.fail("array offset out of bounds");
            return;
        }
        const std::size_t stride_u = static_cast<std::size_t>(stride);
        if (count > 0u && stride_u > (owner.size - static_cast<std::size_t>(byte_off)) / count) {
            state.fail("array extent out of bounds");
            return;
        }
        const std::size_t base = owner.instance_off + static_cast<std::size_t>(byte_off);
        for (std::size_t i = 0u; i < count; ++i) {
            if (state.failed) {
                return;
            }
            const std::size_t element = base + i * stride_u;
            if (subtype == 0x31) {
                state.xml += "<Item";
                emit_field(state, subtype, 0u, 0u, element, depth);
                state.xml += "/>";
            } else if (subtype == 0x65) {
                state.xml += "<Item hex=\"1\">";
                emit_field(state, subtype, 0u, 0u, element, depth);
                state.xml += "</Item>";
            } else if (subtype == 0x05 || subtype == 0x07 || subtype == 0x52 || subtype == 0x5C ||
                       subtype == 0x42 || subtype == 0x4A || subtype == 0x62) {
                state.xml += "<Item>";
                emit_field(state, subtype, 0u, 0u, element, depth);
                state.xml += "</Item>";
            } else {
                state.xml += "<Item value=\"";
                emit_field(state, subtype, 0u, 0u, element, depth);
                state.xml += "\"/>";
            }
        }
        return;
    }
    default:
        state.fail("unsupported runtime type");
        return;
    }
}

inline void emit_open_member(EmitState& state, std::uint32_t name_hash, std::uint8_t type) {
    state.xml.push_back('<');
    state.xml += resolve_name(name_hash, state.names);
    if (type == 0x65) {
        state.xml += " hex=\"1\">";
    } else if (type == 0x31) {
        // Vector components are attributes on this start tag.
    } else if (type == 0x05 || type == 0x07 || type == 0x52 || type == 0x5C || type == 0x42 || type == 0x4A ||
               type == 0x62) {
        state.xml.push_back('>');
    } else {
        state.xml += " value=\"";
    }
}

inline void emit_close_member(EmitState& state, std::uint32_t name_hash, std::uint8_t type) {
    const std::string name = resolve_name(name_hash, state.names);
    if (type == 0x65 || type == 0x31 || type == 0x05 || type == 0x07 || type == 0x52 || type == 0x5C ||
        type == 0x42 || type == 0x4A || type == 0x62) {
        if (type == 0x31) {
            state.xml += "/>";
            return;
        }
        state.xml += "</";
        state.xml += name;
        state.xml.push_back('>');
        return;
    }
    state.xml += "\"/>";
}

inline void emit_instance(EmitState& state, std::size_t schema_index, std::size_t depth) {
    if (state.failed) {
        return;
    }
    if (depth > kMaxRecursionDepth) {
        state.fail("recursion depth exceeded");
        return;
    }
    if (schema_index >= state.parsed->schema.size()) {
        state.fail("schema index out of range");
        return;
    }
    const SchemaRec& schema = state.parsed->schema[schema_index];
    const StructRec* rec = find_struct(*state.parsed, schema.name_hash);
    if (rec == nullptr) {
        state.fail("schema hash missing from LSCH");
        return;
    }
    if (static_cast<std::size_t>(rec->member_count) > state.parsed->members.size() ||
        rec->member_begin > state.parsed->members.size() - rec->member_count) {
        state.fail("member table out of bounds");
        return;
    }
    if (schema.size != rec->size) {
        state.fail("schema size does not match LSCH");
        return;
    }
    if (schema.instance_off > state.bytes.size() ||
        static_cast<std::size_t>(schema.size) > state.bytes.size() - schema.instance_off) {
        state.fail("instance out of bounds");
        return;
    }
    for (std::uint16_t i = 0u; i < rec->member_count; ++i) {
        const MemberRec& member = state.parsed->members[rec->member_begin + i];
        if (member.marker) {
            continue;
        }
        const int width = field_width(member.type);
        if (width <= 0) {
            state.fail("unsupported runtime type");
            return;
        }
        const auto width_u = static_cast<std::uint32_t>(width);
        if (member.offset > schema.size || width_u > schema.size - member.offset) {
            state.fail("member offset out of bounds");
            return;
        }
        emit_open_member(state, member.name_hash, member.type);
        emit_field(state, member.type, member.subtype, member.extra, schema.instance_off + member.offset, depth);
        if (state.failed) {
            return;
        }
        emit_close_member(state, member.name_hash, member.type);
    }
}

inline bool take_string_pool(std::string_view blob, const PsinSection& section, std::string_view& pool, std::string& error,
                             const char* label);

inline bool parse_lsch_payload(std::string_view blob, const PsinInfo& info, Parsed& parsed, std::string& error) {
    const PsinSection* psin = nullptr;
    const PsinSection* lsch = nullptr;
    const PsinSection* lenm = nullptr;
    const PsinSection* lsns = nullptr;
    const PsinSection* lrsc = nullptr;
    for (const PsinSection& section : info.sections) {
        if (section.tag == "PSIN") {
            psin = &section;
        } else if (section.tag == "LSCH") {
            lsch = &section;
        } else if (section.tag == "LENM") {
            lenm = &section;
        } else if (section.tag == "LSNS") {
            lsns = &section;
        } else if (section.tag == "LRSC") {
            lrsc = &section;
        }
    }
    if (psin == nullptr || lsch == nullptr || lenm == nullptr || lsns == nullptr || lrsc == nullptr) {
        error = "local schema chunks missing";
        return false;
    }
    if (lrsc->length < 8u + 0x3Eu) {
        error = "LRSC chunk is short";
        return false;
    }
    std::uint16_t struct_count = 0u;
    std::uint16_t enum_count = 0u;
    std::uint16_t schema_count = 0u;
    const std::size_t counts = static_cast<std::size_t>(lrsc->offset) + 8u + 0x38u;
    if (!load_le(blob, counts, struct_count) || !load_le(blob, counts + 2u, enum_count) ||
        !load_le(blob, counts + 4u, schema_count)) {
        error = "LRSC counts out of bounds";
        return false;
    }

    const std::size_t psin_payload = static_cast<std::size_t>(psin->offset) + 8u;
    const std::size_t psin_end = static_cast<std::size_t>(psin->offset) + psin->length;
    if (psin_payload > psin_end) {
        error = "PSIN payload out of bounds";
        return false;
    }
    const std::size_t table_bytes_narrow = static_cast<std::size_t>(schema_count) * 16u;
    if (schema_count != 0u && table_bytes_narrow / 16u != schema_count) {
        error = "schema table overflow";
        return false;
    }
    std::uint32_t table_aligned = 0u;
    if (!align16_u32(static_cast<std::uint32_t>(table_bytes_narrow), table_aligned)) {
        error = "schema table overflow";
        return false;
    }
    if (static_cast<std::size_t>(table_aligned) > psin_end - psin_payload) {
        error = "schema table exceeds PSIN";
        return false;
    }
    parsed.schema.reserve(schema_count);
    std::size_t cursor = psin_payload + table_aligned;
    for (std::uint16_t i = 0u; i < schema_count; ++i) {
        SchemaRec rec;
        const std::size_t at = psin_payload + static_cast<std::size_t>(i) * 16u;
        if (!load_le(blob, at, rec.name_hash) || !load_le(blob, at + 4u, rec.size)) {
            error = "schema record out of bounds";
            return false;
        }
        std::uint32_t aligned = 0u;
        if (!align16_u32(rec.size, aligned)) {
            error = "instance size overflow";
            return false;
        }
        if (cursor > psin_end || static_cast<std::size_t>(aligned) > psin_end - cursor) {
            error = "instance exceeds PSIN";
            return false;
        }
        rec.instance_off = cursor;
        parsed.schema.push_back(rec);
        cursor += aligned;
    }

    const std::size_t lsch_payload = static_cast<std::size_t>(lsch->offset) + 8u;
    const std::size_t lsch_end = static_cast<std::size_t>(lsch->offset) + lsch->length;
    const std::size_t struct_bytes = static_cast<std::size_t>(struct_count) * 0x20u;
    if (struct_count != 0u && struct_bytes / 0x20u != struct_count) {
        error = "LSCH overflow";
        return false;
    }
    if (lsch_payload > lsch_end || struct_bytes > lsch_end - lsch_payload) {
        error = "LSCH struct table exceeds chunk";
        return false;
    }
    parsed.structs.reserve(struct_count);
    std::size_t member_cursor = lsch_payload + struct_bytes;
    for (std::uint16_t i = 0u; i < struct_count; ++i) {
        StructRec rec;
        const std::size_t at = lsch_payload + static_cast<std::size_t>(i) * 0x20u;
        std::uint32_t size = 0u;
        std::uint16_t count = 0u;
        if (!load_le(blob, at, rec.name_hash) || !load_le(blob, at + 0x18u, size) ||
            !load_le(blob, at + 0x1Eu, count)) {
            error = "LSCH record out of bounds";
            return false;
        }
        rec.size = size;
        rec.member_count = count;
        rec.member_begin = parsed.members.size();
        const std::size_t run = static_cast<std::size_t>(count) * 16u;
        if (count != 0u && run / 16u != count) {
            error = "member table overflow";
            return false;
        }
        if (member_cursor > lsch_end || run > lsch_end - member_cursor) {
            error = "member table exceeds LSCH";
            return false;
        }
        for (std::uint16_t m = 0u; m < count; ++m) {
            MemberRec member;
            const std::size_t mat = member_cursor + static_cast<std::size_t>(m) * 16u;
            std::uint8_t type = 0u;
            std::uint8_t subtype = 0u;
            if (!load_le(blob, mat, member.name_hash) || !load_le(blob, mat + 4u, member.offset) ||
                !load_le(blob, mat + 8u, type) || !load_le(blob, mat + 9u, subtype) ||
                !load_le(blob, mat + 12u, member.extra)) {
                error = "member record out of bounds";
                return false;
            }
            member.type = type;
            member.subtype = subtype;
            member.marker = member.name_hash < kSchemaMarkerHashLimit;
            parsed.members.push_back(member);
        }
        member_cursor += run;
        parsed.structs.push_back(rec);
    }

    const std::size_t lenm_payload = static_cast<std::size_t>(lenm->offset) + 8u;
    const std::size_t lenm_end = static_cast<std::size_t>(lenm->offset) + lenm->length;
    const std::size_t enum_bytes = static_cast<std::size_t>(enum_count) * 0x18u;
    if (enum_count != 0u && enum_bytes / 0x18u != enum_count) {
        error = "LENM overflow";
        return false;
    }
    if (lenm_payload > lenm_end || enum_bytes > lenm_end - lenm_payload) {
        error = "LENM table exceeds chunk";
        return false;
    }
    std::size_t value_cursor = lenm_payload + enum_bytes;
    parsed.enums.reserve(enum_count);
    for (std::uint16_t i = 0u; i < enum_count; ++i) {
        EnumRec rec;
        const std::size_t at = lenm_payload + static_cast<std::size_t>(i) * 0x18u;
        std::uint16_t value_count = 0u;
        if (!load_le(blob, at, rec.name_hash) || !load_le(blob, at + 0x10u, value_count)) {
            error = "LENM record out of bounds";
            return false;
        }
        const std::size_t run = static_cast<std::size_t>(value_count) * 16u;
        if (value_count != 0u && run / 16u != value_count) {
            error = "enum value overflow";
            return false;
        }
        if (value_cursor > lenm_end || run > lenm_end - value_cursor) {
            error = "enum values exceed LENM";
            return false;
        }
        rec.values.reserve(value_count);
        for (std::uint16_t v = 0u; v < value_count; ++v) {
            EnumValue item;
            const std::size_t vat = value_cursor + static_cast<std::size_t>(v) * 16u;
            if (!load_le(blob, vat, item.value) || !load_le(blob, vat + 8u, item.name_hash)) {
                error = "enum value out of bounds";
                return false;
            }
            rec.values.push_back(item);
        }
        value_cursor += run;
        parsed.enums.push_back(std::move(rec));
    }

    return take_string_pool(blob, *lsns, parsed.string_pool, error, "LSNS");
}

inline bool take_string_pool(std::string_view blob, const PsinSection& section, std::string_view& pool, std::string& error,
                             const char* label) {
    if (section.length < 8u) {
        error = std::string(label) + " chunk is short";
        return false;
    }
    const std::size_t payload = static_cast<std::size_t>(section.offset) + 8u;
    const std::size_t end = static_cast<std::size_t>(section.offset) + section.length;
    if (payload > end) {
        error = std::string(label) + " payload out of bounds";
        return false;
    }
    if (end - payload < 12u) {
        pool = {};
        return true;
    }
    std::uint32_t byte_len = 0u;
    if (!load_le(blob, payload + 8u, byte_len)) {
        error = std::string(label) + " header out of bounds";
        return false;
    }
    if (static_cast<std::size_t>(byte_len) > end - (payload + 12u)) {
        error = std::string(label) + " length exceeds chunk";
        return false;
    }
    pool = blob.substr(payload + 12u, byte_len);
    return true;
}

inline bool infer_schema_count(std::string_view payload, std::uint32_t& out, std::string& error) {
    out = 0u;
    if (payload.empty()) {
        return true;
    }
    const std::size_t limit = payload.size() / 16u > 4096u ? 4096u : payload.size() / 16u;
    for (std::size_t count = limit; count > 0u; --count) {
        std::uint32_t start = 0u;
        const auto table_bytes = static_cast<std::uint32_t>(count * 16u);
        if (!align16_u32(table_bytes, start) || static_cast<std::size_t>(start) > payload.size()) {
            continue;
        }
        std::size_t cursor = start;
        bool ok = true;
        for (std::size_t i = 0u; i < count; ++i) {
            const std::size_t rec = i * 16u;
            std::uint64_t fill = 0u;
            std::uint32_t size = 0u;
            if (!load_le(payload, rec + 4u, size) || !load_le(payload, rec + 8u, fill) ||
                fill != 0xAAAAAAAAAAAAAAAAull || size > (1u << 20)) {
                ok = false;
                break;
            }
            std::uint32_t aligned = 0u;
            if (!align16_u32(size, aligned) || cursor > payload.size() ||
                static_cast<std::size_t>(aligned) > payload.size() - cursor) {
                ok = false;
                break;
            }
            cursor += aligned;
        }
        if (ok && cursor == payload.size()) {
            out = static_cast<std::uint32_t>(count);
            return true;
        }
    }
    error = "PSIN schema does not fill the chunk";
    return false;
}

inline bool load_schema_rows(std::string_view blob, const PsinSection& psin, std::uint32_t schema_count, Parsed& parsed,
                             std::string& error) {
    const std::size_t psin_payload = static_cast<std::size_t>(psin.offset) + 8u;
    const std::size_t psin_end = static_cast<std::size_t>(psin.offset) + psin.length;
    if (psin_payload > psin_end) {
        error = "PSIN payload out of bounds";
        return false;
    }
    const std::size_t table_bytes_narrow = static_cast<std::size_t>(schema_count) * 16u;
    if (schema_count != 0u && table_bytes_narrow / 16u != schema_count) {
        error = "schema table overflow";
        return false;
    }
    std::uint32_t table_aligned = 0u;
    if (!align16_u32(static_cast<std::uint32_t>(table_bytes_narrow), table_aligned)) {
        error = "schema table overflow";
        return false;
    }
    if (static_cast<std::size_t>(table_aligned) > psin_end - psin_payload) {
        error = "schema table exceeds PSIN";
        return false;
    }
    parsed.schema.reserve(schema_count);
    std::size_t cursor = psin_payload + table_aligned;
    for (std::uint32_t i = 0u; i < schema_count; ++i) {
        SchemaRec rec;
        const std::size_t at = psin_payload + static_cast<std::size_t>(i) * 16u;
        if (!load_le(blob, at, rec.name_hash) || !load_le(blob, at + 4u, rec.size)) {
            error = "schema record out of bounds";
            return false;
        }
        std::uint32_t aligned = 0u;
        if (!align16_u32(rec.size, aligned)) {
            error = "instance size overflow";
            return false;
        }
        if (cursor > psin_end || static_cast<std::size_t>(aligned) > psin_end - cursor) {
            error = "instance exceeds PSIN";
            return false;
        }
        rec.instance_off = cursor;
        parsed.schema.push_back(rec);
        cursor += aligned;
    }
    return true;
}

inline bool parse_disk_member(std::string_view blob, std::size_t at, MemberRec& member, std::string& error) {
    std::uint32_t name = 0u;
    std::uint16_t offset_low = 0u;
    const unsigned char* raw = nullptr;
    if (!load_le(blob, at, name) || !read_bytes(blob, at, 12u, raw) || !read_be32(blob, at, name) ||
        !read_be16(blob, at + 6u, offset_low)) {
        error = "PSCH member out of bounds";
        return false;
    }
    const auto disk = raw[4];
    const auto sel = raw[5];
    member.name_hash = name;
    member.offset = (static_cast<std::uint32_t>(sel >> 6) << 16) | static_cast<std::uint32_t>(offset_low);
    member.type = remap_disk_type(disk, sel);
    member.subtype = 0u;
    member.marker = member.name_hash < kSchemaMarkerHashLimit;
    const bool wide = (static_cast<unsigned>(disk) | 2u) == 0x0Eu;
    std::uint32_t extra = 0u;
    std::uint16_t extra_lo = 0u;
    std::uint16_t extra_hi = 0u;
    if (wide) {
        if (!read_be32(blob, at + 8u, extra)) {
            error = "PSCH member out of bounds";
            return false;
        }
        extra_lo = static_cast<std::uint16_t>(extra & 0xFFFFu);
        extra_hi = static_cast<std::uint16_t>((extra >> 16) & 0xFFFFu);
    } else if (!read_be16(blob, at + 8u, extra_lo) || !read_be16(blob, at + 10u, extra_hi)) {
        error = "PSCH member out of bounds";
        return false;
    } else {
        extra = static_cast<std::uint32_t>(extra_lo) | (static_cast<std::uint32_t>(extra_hi) << 16);
    }
    const unsigned nibble = static_cast<unsigned>(member.type) >> 4;
    if (nibble == 4u || nibble == 8u) {
        member.subtype = wide ? static_cast<std::uint8_t>(extra & 0xFFu) : raw[10];
    } else if (nibble == 5u) {
        const unsigned word = wide ? static_cast<unsigned>(extra >> 16) : extra_hi;
        member.subtype = static_cast<std::uint8_t>((word >> 12) & 0xFu);
    }
    member.extra = extra;
    if (!member.marker && member.type == 0u) {
        error = "unmapped disk type";
        return false;
    }
    return true;
}

inline bool parse_pmap_payload(std::string_view blob, const PsinInfo& info, Parsed& parsed, std::string& error) {
    const PsinSection* psin = nullptr;
    const PsinSection* pmap = nullptr;
    const PsinSection* psch = nullptr;
    const PsinSection* psig = nullptr;
    const PsinSection* stns = nullptr;
    const PsinSection* stdn = nullptr;
    for (const PsinSection& section : info.sections) {
        if (section.tag == "PSIN") {
            psin = &section;
        } else if (section.tag == "PMAP") {
            pmap = &section;
        } else if (section.tag == "PSCH") {
            psch = &section;
        } else if (section.tag == "PSIG") {
            psig = &section;
        } else if (section.tag == "STNS") {
            stns = &section;
        } else if (section.tag == "STDN") {
            stdn = &section;
        }
    }
    if (psin == nullptr || pmap == nullptr || psch == nullptr || psig == nullptr || stns == nullptr) {
        error = "portable schema chunks missing";
        return false;
    }
    if (pmap->length < 12u) {
        error = "PMAP count out of bounds";
        return false;
    }
    std::uint32_t pmap_count = 0u;
    if (!read_be32(blob, static_cast<std::size_t>(pmap->offset) + 8u, pmap_count)) {
        error = "PMAP count out of bounds";
        return false;
    }
    if (pmap_count > 1000000u) {
        error = "PMAP count rejected";
        return false;
    }
    const std::size_t pmap_body = static_cast<std::size_t>(pmap->length) - 12u;
    if (pmap_count != 0u && pmap_body / 8u < pmap_count) {
        error = "PMAP records exceed chunk";
        return false;
    }

    if (psch->length < 12u) {
        error = "PSCH chunk is short";
        return false;
    }
    std::uint32_t def_count = 0u;
    if (!read_be32(blob, static_cast<std::size_t>(psch->offset) + 8u, def_count)) {
        error = "PSCH count out of bounds";
        return false;
    }
    if (def_count > 100000u) {
        error = "PSCH count rejected";
        return false;
    }
    const std::size_t psch_end = static_cast<std::size_t>(psch->offset) + psch->length;
    const std::size_t dir_bytes = static_cast<std::size_t>(def_count) * 8u;
    if (def_count != 0u && dir_bytes / 8u != def_count) {
        error = "PSCH directory overflow";
        return false;
    }
    const std::size_t dir_at = static_cast<std::size_t>(psch->offset) + 0x0Cu;
    if (dir_at > psch_end || dir_bytes > psch_end - dir_at) {
        error = "PSCH directory exceeds chunk";
        return false;
    }

    std::vector<std::uint32_t> aux(def_count, 0u);
    const std::size_t psig_payload = static_cast<std::size_t>(psig->offset) + 8u;
    const std::size_t psig_end = static_cast<std::size_t>(psig->offset) + psig->length;
    if (psig_payload > psig_end) {
        error = "PSIG payload out of bounds";
        return false;
    }
    const std::size_t aux_have = (psig_end - psig_payload) / 4u;
    for (std::size_t i = 0u; i < def_count && i < aux_have; ++i) {
        if (!load_le(blob, psig_payload + i * 4u, aux[i])) {
            error = "PSIG hash out of bounds";
            return false;
        }
    }

    for (std::uint32_t i = 0u; i < def_count; ++i) {
        std::uint32_t key = 0u;
        std::uint32_t def_off = 0u;
        const std::size_t ent = dir_at + static_cast<std::size_t>(i) * 8u;
        if (!read_be32(blob, ent, key) || !read_be32(blob, ent + 4u, def_off)) {
            error = "PSCH directory out of bounds";
            return false;
        }
        if (static_cast<std::size_t>(def_off) >= psch->length) {
            error = "PSCH definition out of bounds";
            return false;
        }
        const std::size_t at = static_cast<std::size_t>(psch->offset) + def_off;
        const unsigned char* kindp = nullptr;
        if (!read_bytes(blob, at, 1u, kindp)) {
            error = "PSCH definition out of bounds";
            return false;
        }
        const unsigned kind = kindp[0];
        const std::uint32_t aux_hash = aux[i];
        if (kind == 0u) {
            if (at > psch_end || psch_end - at < 0x0Cu) {
                error = "PSCH structure out of bounds";
                return false;
            }
            std::uint16_t member_n = 0u;
            std::uint32_t size = 0u;
            if (!read_be16(blob, at + 2u, member_n) || !read_be32(blob, at + 4u, size)) {
                error = "PSCH structure out of bounds";
                return false;
            }
            const std::size_t run = static_cast<std::size_t>(member_n) * 12u;
            if (member_n != 0u && run / 12u != member_n) {
                error = "PSCH member overflow";
                return false;
            }
            const std::size_t members_at = at + 0x0Cu;
            if (members_at > psch_end || run > psch_end - members_at) {
                error = "PSCH members exceed chunk";
                return false;
            }
            StructRec rec;
            rec.name_hash = key;
            rec.aux_hash = aux_hash;
            rec.size = size;
            rec.member_count = member_n;
            rec.member_begin = parsed.members.size();
            for (std::uint16_t m = 0u; m < member_n; ++m) {
                MemberRec member;
                if (!parse_disk_member(blob, members_at + static_cast<std::size_t>(m) * 12u, member, error)) {
                    return false;
                }
                parsed.members.push_back(member);
            }
            parsed.structs.push_back(rec);
        } else if (kind == 1u) {
            if (at > psch_end || psch_end - at < 4u) {
                error = "PSCH enum out of bounds";
                return false;
            }
            std::uint16_t value_n = 0u;
            if (!read_be16(blob, at + 2u, value_n)) {
                error = "PSCH enum out of bounds";
                return false;
            }
            const std::size_t run = static_cast<std::size_t>(value_n) * 16u;
            if (value_n != 0u && run / 16u != value_n) {
                error = "PSCH enum value overflow";
                return false;
            }
            const std::size_t values_at = at + 4u;
            if (values_at > psch_end || run > psch_end - values_at) {
                error = "PSCH enum values exceed chunk";
                return false;
            }
            EnumRec rec;
            rec.name_hash = key;
            rec.aux_hash = aux_hash;
            rec.values.reserve(value_n);
            for (std::uint16_t v = 0u; v < value_n; ++v) {
                EnumValue item;
                std::uint32_t name = 0u;
                std::uint64_t raw_value = 0u;
                const std::size_t vat = values_at + static_cast<std::size_t>(v) * 16u;
                if (!read_be32(blob, vat, name) || !read_be64(blob, vat + 8u, raw_value)) {
                    error = "PSCH enum value out of bounds";
                    return false;
                }
                item.name_hash = name;
                item.value = static_cast<std::int64_t>(raw_value);
                rec.values.push_back(item);
            }
            parsed.enums.push_back(std::move(rec));
        } else {
            error = "PSCH kind rejected";
            return false;
        }
    }

    const std::size_t psin_payload = static_cast<std::size_t>(psin->offset) + 8u;
    const std::size_t psin_end = static_cast<std::size_t>(psin->offset) + psin->length;
    if (psin_payload > psin_end) {
        error = "PSIN payload out of bounds";
        return false;
    }
    std::uint32_t schema_count = 0u;
    if (!infer_schema_count(blob.substr(psin_payload, psin_end - psin_payload), schema_count, error)) {
        return false;
    }
    if (!load_schema_rows(blob, *psin, schema_count, parsed, error)) {
        return false;
    }
    if (!take_string_pool(blob, *stns, parsed.string_pool, error, "STNS")) {
        return false;
    }
    if (parsed.string_pool.empty() && stdn != nullptr) {
        if (!take_string_pool(blob, *stdn, parsed.string_pool, error, "STDN")) {
            return false;
        }
    }
    return true;
}

}  // namespace detail

[[nodiscard]] inline std::uint32_t jenkins_checksum(std::string_view bytes, std::size_t trailer) noexcept {
    std::uint32_t hash = kJenkinsSeed;
    for (std::size_t i = 0u; i < bytes.size(); ++i) {
        std::uint32_t add = 0u;
        if (!(i >= trailer + 8u && i < trailer + 16u)) {
            const auto signed_byte = static_cast<std::int8_t>(static_cast<unsigned char>(bytes[i]));
            add = static_cast<std::uint32_t>(static_cast<std::int32_t>(signed_byte));
        }
        hash += add;
        hash += hash << 10;
        hash ^= hash >> 6;
    }
    hash += hash << 3;
    hash ^= hash >> 11;
    hash += hash << 15;
    return hash;
}

[[nodiscard]] inline bool inspect_psin(std::string_view bytes, PsinInfo& out, std::string& error) {
    out = PsinInfo{};
    error.clear();
    if (bytes.size() > kMaxBlobBytes) {
        error = "PSIN blob exceeds 16 MiB";
        return false;
    }
    if (bytes.size() < 8u || !detail::tag_eq(bytes, 0u, 'P', 'S', 'I', 'N')) {
        error = "input is not PSIN";
        return false;
    }
    std::uint32_t first_len = 0u;
    if (!detail::read_be32(bytes, 4u, first_len)) {
        error = "truncated chunk header";
        return false;
    }
    const bool pmap = first_len >= 8u && static_cast<std::size_t>(first_len) <= bytes.size() - 4u &&
                      detail::tag_eq(bytes, first_len, 'P', 'M', 'A', 'P');
    out.pmap_layout = pmap;

    std::size_t position = 0u;
    int step = 0;
    bool saw_stdn = false;
    while (step < 8) {
        if (position > bytes.size() || bytes.size() - position < 8u) {
            error = "truncated chunk header";
            return false;
        }
        const std::string tag = detail::tag_string(bytes, position);
        std::uint32_t length = 0u;
        if (!detail::read_be32(bytes, position + 4u, length)) {
            error = "truncated chunk header";
            return false;
        }
        if (length < 8u) {
            error = "chunk size is below 8";
            return false;
        }
        if (static_cast<std::size_t>(length) > bytes.size() - position) {
            error = "chunk size exceeds buffer";
            return false;
        }

        const char* expect = nullptr;
        bool last = false;
        if (!pmap) {
            static constexpr const char* kLocal[] = {"PSIN", "LSCH", "LENM", "LSNS", "LGID", "LRSC", "CHKS"};
            if (step >= 7) {
                error = "unexpected chunk after CHKS";
                return false;
            }
            expect = kLocal[step];
            last = step == 6;
        } else if (step == 0) {
            expect = "PSIN";
        } else if (step == 1) {
            expect = "PMAP";
        } else if (step == 2) {
            expect = "PSCH";
        } else if (step == 3) {
            expect = "PSIG";
        } else if (step == 4) {
            if (tag == "STDN") {
                expect = "STDN";
                saw_stdn = true;
            } else if (tag == "STNS") {
                expect = "STNS";
            } else {
                error = "expected STDN or STNS";
                return false;
            }
        } else if (step == 5) {
            expect = saw_stdn ? "STNS" : "CHKS";
            last = !saw_stdn;
        } else if (step == 6) {
            expect = "CHKS";
            last = true;
        } else {
            error = "unexpected chunk after CHKS";
            return false;
        }
        if (tag != expect) {
            error = std::string("expected chunk ") + expect;
            return false;
        }
        if (last && length != 20u) {
            error = "CHKS chunk must be 20 bytes";
            return false;
        }
        PsinSection section;
        section.tag = tag;
        section.offset = static_cast<std::uint32_t>(position);
        section.length = length;
        out.sections.push_back(std::move(section));
        position += length;
        if (last) {
            break;
        }
        ++step;
    }
    if (position != bytes.size()) {
        error = "trailing bytes after CHKS";
        return false;
    }
    const PsinSection& trailer = out.sections.back();
    std::uint32_t declared = 0u;
    std::uint32_t stored = 0u;
    std::uint32_t platform = 0u;
    if (!detail::read_be32(bytes, static_cast<std::size_t>(trailer.offset) + 8u, declared) ||
        !detail::read_be32(bytes, static_cast<std::size_t>(trailer.offset) + 12u, stored) ||
        !detail::read_be32(bytes, static_cast<std::size_t>(trailer.offset) + 16u, platform)) {
        error = "CHKS payload out of bounds";
        return false;
    }
    if (static_cast<std::size_t>(declared) != bytes.size()) {
        error = "CHKS length does not match blob";
        return false;
    }
    out.length = declared;
    out.stored_checksum = stored;
    out.platform_tag = platform;
    out.computed_checksum = jenkins_checksum(bytes, trailer.offset);
    out.checksum_ok = out.computed_checksum == stored;
    if (!out.checksum_ok) {
        error = "CHKS checksum mismatch";
        return false;
    }
    return true;
}

// Lightweight JOAAT map. Each line is `0xXXXXXXXX=Name`. Blank lines, `#` comments,
// and `//` comments are skipped. A malformed line is ignored. The first name for
// a hash is kept.
[[nodiscard]] inline bool load_name_table_text(std::string_view text, NameTable& out) {
    std::size_t cursor = 0u;
    while (cursor < text.size()) {
        std::size_t end = text.find('\n', cursor);
        if (end == std::string_view::npos) {
            end = text.size();
        }
        std::string_view line = text.substr(cursor, end - cursor);
        cursor = end < text.size() ? end + 1u : text.size();
        if (!line.empty() && line.back() == '\r') {
            line.remove_suffix(1u);
        }
        while (!line.empty() && (line.front() == ' ' || line.front() == '\t')) {
            line.remove_prefix(1u);
        }
        while (!line.empty() && (line.back() == ' ' || line.back() == '\t')) {
            line.remove_suffix(1u);
        }
        if (line.empty() || line.front() == '#' || line.starts_with("//")) {
            continue;
        }
        const std::size_t eq = line.find('=');
        if (eq == std::string_view::npos) {
            continue;
        }
        std::string_view key = line.substr(0u, eq);
        std::string_view name = line.substr(eq + 1u);
        while (!key.empty() && (key.back() == ' ' || key.back() == '\t')) {
            key.remove_suffix(1u);
        }
        while (!name.empty() && (name.front() == ' ' || name.front() == '\t')) {
            name.remove_prefix(1u);
        }
        while (!name.empty() && (name.back() == ' ' || name.back() == '\t')) {
            name.remove_suffix(1u);
        }
        if (key.size() < 3u || key[0] != '0' || (key[1] != 'x' && key[1] != 'X')) {
            continue;
        }
        std::uint32_t hash = 0u;
        bool digits = false;
        for (std::size_t i = 2u; i < key.size(); ++i) {
            const unsigned char ch = static_cast<unsigned char>(key[i]);
            unsigned nibble = 0u;
            if (ch >= '0' && ch <= '9') {
                nibble = static_cast<unsigned>(ch - '0');
            } else if (ch >= 'a' && ch <= 'f') {
                nibble = static_cast<unsigned>(ch - 'a' + 10);
            } else if (ch >= 'A' && ch <= 'F') {
                nibble = static_cast<unsigned>(ch - 'A' + 10);
            } else {
                digits = false;
                hash = 0u;
                break;
            }
            if (i - 2u >= 8u) {
                digits = false;
                hash = 0u;
                break;
            }
            digits = true;
            hash = (hash << 4) | nibble;
        }
        if (!digits || !detail::valid_xml_name(name) || out.find(hash) != out.end()) {
            continue;
        }
        out.emplace(hash, std::string(name));
    }
    return true;
}

[[nodiscard]] inline bool transcode_psin_to_xml(std::string_view psin_bytes, const NameTable* names,
                                                 TranscodeResult& out) {
    out = TranscodeResult{};
    PsinInfo info;
    if (!inspect_psin(psin_bytes, info, out.error)) {
        return false;
    }
    detail::Parsed parsed;
    const bool parsed_ok = info.pmap_layout ? detail::parse_pmap_payload(psin_bytes, info, parsed, out.error)
                                            : detail::parse_lsch_payload(psin_bytes, info, parsed, out.error);
    if (!parsed_ok) {
        return false;
    }
    detail::EmitState state;
    state.parsed = &parsed;
    state.bytes = psin_bytes;
    state.names = names;
    state.xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Psin>";
    std::vector<char> referenced(parsed.schema.size(), 0);
    for (const detail::StructRec& rec : parsed.structs) {
        for (std::uint16_t i = 0u; i < rec.member_count; ++i) {
            const detail::MemberRec& member = parsed.members[rec.member_begin + i];
            if (member.marker || (member.type != 0x05 && member.type != 0x07)) {
                continue;
            }
            if (member.offset + 8u < member.offset) {
                continue;
            }
            for (std::size_t s = 0u; s < parsed.schema.size(); ++s) {
                if (parsed.schema[s].name_hash != rec.name_hash) {
                    continue;
                }
                if (member.offset > parsed.schema[s].size || parsed.schema[s].size - member.offset < 8u) {
                    continue;
                }
                std::uint64_t coded = 0u;
                if (!detail::load_le(psin_bytes, parsed.schema[s].instance_off + member.offset, coded)) {
                    continue;
                }
                if (coded < referenced.size() && coded != static_cast<std::uint64_t>(s)) {
                    referenced[static_cast<std::size_t>(coded)] = 1;
                }
            }
        }
    }
    for (std::size_t i = 0u; i < parsed.schema.size(); ++i) {
        if (referenced[i] != 0) {
            continue;
        }
        state.xml.push_back('<');
        state.xml += detail::resolve_name(parsed.schema[i].name_hash, names);
        state.xml.push_back('>');
        detail::emit_instance(state, i, 1u);
        if (state.failed) {
            out.error = state.error.empty() ? "transcode failed" : state.error;
            out.xml.clear();
            return false;
        }
        state.xml += "</";
        state.xml += detail::resolve_name(parsed.schema[i].name_hash, names);
        state.xml.push_back('>');
    }
    state.xml += "</Psin>";
    out.xml = std::move(state.xml);
    out.ok = true;
    out.error.clear();
    return true;
}

}  // namespace vise_vfs::psin
