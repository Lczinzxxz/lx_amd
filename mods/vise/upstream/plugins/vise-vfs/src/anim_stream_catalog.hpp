#pragma once

// Body included from stream_index.hpp inside namespace vise_vfs, after the
// animation type constants. System headers are included there, at global scope.

inline constexpr uint64_t kClipVirtualBase = 0x50000000ULL;
inline constexpr std::size_t kMaxClipBuckets       = 4096u;
inline constexpr std::size_t kMaxClipNodes         = 4096u;
inline constexpr std::size_t kMaxCatalogEntries    = 1024u;
inline constexpr std::size_t kMaxCatalogJsonBytes  = 256u * 1024u;
inline constexpr std::size_t kMaxMrfParseBytes     = 16u * 1024u * 1024u;
inline constexpr uint32_t kMaxMrfTableCount        = 1000000u;
inline constexpr uint32_t kMaxMrfStateChildren     = 4096u;

[[nodiscard]] inline constexpr bool is_animation_stream_type(uint32_t type_id) noexcept {
    return type_id == kNetworkDefFileTypeId || type_id == kClipDictFileTypeId ||
           type_id == kFrameFilterFileTypeId || type_id == kMotionMatcherFileTypeId;
}

[[nodiscard]] inline constexpr const char* animation_stream_kind_name(uint32_t type_id) noexcept {
    switch (type_id) {
        case kClipDictFileTypeId:      return "clip_dict";
        case kNetworkDefFileTypeId:    return "network_def";
        case kFrameFilterFileTypeId:   return "frame_filter";
        case kMotionMatcherFileTypeId: return "motion_matcher";
        default:                       return nullptr;
    }
}

[[nodiscard]] inline bool is_animation_loose_ext(std::string_view ext) noexcept {
    return ext == "zcd" || ext == "mrf" || ext == "zfd" || ext == "zmmd";
}

struct AnimValidateResult {
    bool ok = false;
    const char* reason = "animation stream rejected";
    uint32_t move_name_hash = 0u;
    uint32_t sys_size = 0u;
    uint32_t gfx_size = 0u;
};

struct AnimClipRecord {
    std::string name;
    uint32_t hash32 = 0u;
    float duration = 0.f;
};

struct AnimClipDictParse {
    bool ok = false;
    const char* reason = "zcd: clip table rejected";
    std::string dict_name;
    uint32_t dict_hash = 0u;
    std::vector<AnimClipRecord> clips;
};

namespace anim_detail {

[[nodiscard]] inline bool read_pod(const uint8_t* data, std::size_t size, std::size_t off,
                                   void* dst, std::size_t n) noexcept {
    if (data == nullptr || dst == nullptr || n == 0u || off > size || size - off < n) {
        return false;
    }
    std::memcpy(dst, data + off, n);
    return true;
}

[[nodiscard]] inline bool read_u16(const uint8_t* data, std::size_t size, std::size_t off,
                                   uint16_t& out) noexcept {
    return read_pod(data, size, off, &out, sizeof(out));
}

[[nodiscard]] inline bool read_u32(const uint8_t* data, std::size_t size, std::size_t off,
                                   uint32_t& out) noexcept {
    return read_pod(data, size, off, &out, sizeof(out));
}

[[nodiscard]] inline bool read_i32(const uint8_t* data, std::size_t size, std::size_t off,
                                   int32_t& out) noexcept {
    return read_pod(data, size, off, &out, sizeof(out));
}

[[nodiscard]] inline bool read_u64(const uint8_t* data, std::size_t size, std::size_t off,
                                   uint64_t& out) noexcept {
    return read_pod(data, size, off, &out, sizeof(out));
}

[[nodiscard]] inline bool read_f32(const uint8_t* data, std::size_t size, std::size_t off,
                                   float& out) noexcept {
    return read_pod(data, size, off, &out, sizeof(out));
}

[[nodiscard]] inline constexpr uint32_t rsc_nibble_version(uint32_t sys_flags, uint32_t gfx_flags) noexcept {
    return ((sys_flags & 0xFu) << 4u) | (gfx_flags & 0xFu);
}

[[nodiscard]] inline bool rsc_pages_fit(std::uint64_t file_size, uint32_t sys_size,
                                        uint32_t gfx_size) noexcept {
    const std::uint64_t pages = static_cast<std::uint64_t>(sys_size) + static_cast<std::uint64_t>(gfx_size);
    return file_size >= 16ull + pages;
}

[[nodiscard]] inline char ascii_lower(char ch) noexcept {
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch + ('a' - 'A')) : ch;
}

[[nodiscard]] inline bool ext_is(std::string_view ext, std::string_view expect) noexcept {
    if (ext.size() != expect.size()) {
        return false;
    }
    for (std::size_t i = 0u; i < ext.size(); ++i) {
        if (ascii_lower(ext[i]) != expect[i]) {
            return false;
        }
    }
    return true;
}

struct FilePrefix {
    bool ok = false;
    const char* reason = "animation stream file is unreadable";
    std::uint64_t file_size = 0u;
    std::vector<uint8_t> bytes;
};

[[nodiscard]] inline FilePrefix read_file_prefix(const std::filesystem::path& path, std::size_t want) {
    FilePrefix out{};
    std::error_code ec;
    if (!std::filesystem::is_regular_file(path, ec) || ec) {
        out.reason = "animation stream file is unreadable";
        return out;
    }
    const auto sz = std::filesystem::file_size(path, ec);
    if (ec) {
        out.reason = "animation stream file is unreadable";
        return out;
    }
    out.file_size = static_cast<std::uint64_t>(sz);
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        out.reason = "animation stream file is unreadable";
        return out;
    }
    const std::size_t n = static_cast<std::size_t>(
        std::min<std::uint64_t>(out.file_size, static_cast<std::uint64_t>(want)));
    out.bytes.resize(n);
    if (n > 0u) {
        in.read(reinterpret_cast<char*>(out.bytes.data()), static_cast<std::streamsize>(n));
        if (static_cast<std::size_t>(in.gcount()) != n) {
            out.reason = "animation stream file is unreadable";
            out.bytes.clear();
            return out;
        }
    }
    out.ok = true;
    out.reason = nullptr;
    return out;
}

[[nodiscard]] inline AnimValidateResult reject(const char* reason) noexcept {
    AnimValidateResult out{};
    out.ok = false;
    out.reason = reason;
    return out;
}

[[nodiscard]] inline AnimValidateResult validate_rsc(const uint8_t* bytes, std::size_t n,
                                                     std::uint64_t file_size, uint32_t expect_version,
                                                     uint32_t min_sys, const char* small,
                                                     const char* magic, const char* version_byte,
                                                     const char* nibble, const char* sys_small,
                                                     const char* truncated) {
    if (n < 16u || file_size < 16u) {
        return reject(small);
    }
    uint32_t mag = 0u;
    uint32_t ver = 0u;
    uint32_t sys_flags = 0u;
    uint32_t gfx_flags = 0u;
    if (!read_u32(bytes, n, 0u, mag) || mag != kRsc8Magic) {
        return reject(magic);
    }
    if (!read_u32(bytes, n, 4u, ver) || static_cast<uint8_t>(ver & 0xFFu) != static_cast<uint8_t>(expect_version)) {
        return reject(version_byte);
    }
    if (!read_u32(bytes, n, 8u, sys_flags) || !read_u32(bytes, n, 12u, gfx_flags)) {
        return reject(small);
    }
    if (rsc_nibble_version(sys_flags, gfx_flags) != expect_version) {
        return reject(nibble);
    }
    const uint32_t sys_size = sys_flags & 0x7FFFFFF0u;
    const uint32_t gfx_size = gfx_flags & 0xFFFFFFF0u;
    if (sys_size < min_sys) {
        return reject(sys_small);
    }
    if (!rsc_pages_fit(file_size, sys_size, gfx_size)) {
        return reject(truncated);
    }
    AnimValidateResult out{};
    out.ok = true;
    out.reason = nullptr;
    out.sys_size = sys_size;
    out.gfx_size = gfx_size;
    return out;
}

} // namespace anim_detail

[[nodiscard]] inline bool vptr_to_off(uint64_t ptr, std::size_t sys_size, std::size_t& out_off) noexcept {
    if (ptr < kClipVirtualBase) {
        return false;
    }
    const uint64_t delta = ptr - kClipVirtualBase;
    if (delta >= static_cast<uint64_t>(sys_size)) {
        return false;
    }
    out_off = static_cast<std::size_t>(delta);
    return true;
}

[[nodiscard]] inline float sanitize_clip_duration(float duration) noexcept {
    if (!std::isfinite(duration) || duration < 0.f) {
        return 0.f;
    }
    return duration;
}

[[nodiscard]] inline std::string strip_clip_name(std::string_view raw) {
    constexpr std::string_view kPack = "pack:/";
    if (raw.size() >= kPack.size()) {
        bool pack = true;
        for (std::size_t i = 0u; i < kPack.size(); ++i) {
            const char ch = anim_detail::ascii_lower(raw[i]);
            if (ch != kPack[i]) {
                pack = false;
                break;
            }
        }
        if (pack) {
            raw.remove_prefix(kPack.size());
        }
    }
    constexpr std::string_view kSuffix = ".clip";
    if (raw.size() >= kSuffix.size()) {
        bool clip = true;
        const std::size_t base = raw.size() - kSuffix.size();
        for (std::size_t i = 0u; i < kSuffix.size(); ++i) {
            if (anim_detail::ascii_lower(raw[base + i]) != kSuffix[i]) {
                clip = false;
                break;
            }
        }
        if (clip) {
            raw.remove_suffix(kSuffix.size());
        }
    }
    return std::string(raw);
}

[[nodiscard]] inline bool read_rage_string(const uint8_t* sys, std::size_t sys_size, std::size_t obj_off,
                                           std::string& out) {
    out.clear();
    if (obj_off > sys_size || sys_size - obj_off < 16u) {
        return false;
    }
    uint16_t len = 0u;
    if (!anim_detail::read_u16(sys, sys_size, obj_off + 8u, len)) {
        return false;
    }
    const bool inl = (sys[obj_off + 15u] & 0x80u) != 0u;
    std::size_t str_off = 0u;
    std::size_t avail = 0u;
    if (inl) {
        str_off = obj_off;
        avail = 8u;
    } else {
        uint64_t ptr = 0u;
        if (!anim_detail::read_u64(sys, sys_size, obj_off, ptr) || ptr == 0u ||
            !vptr_to_off(ptr, sys_size, str_off)) {
            return false;
        }
        avail = sys_size - str_off;
    }
    std::size_t n = static_cast<std::size_t>(len);
    if (n > avail) {
        n = avail;
    }
    n = std::min(n, static_cast<std::size_t>(4096u));
    out.reserve(n);
    for (std::size_t i = 0u; i < n; ++i) {
        const char ch = static_cast<char>(sys[str_off + i]);
        if (ch == '\0') {
            break;
        }
        out.push_back(ch);
    }
    return true;
}

[[nodiscard]] inline AnimClipDictParse parse_zcd_system_image(const uint8_t* sys, std::size_t sys_size,
                                                              std::string_view fallback_name,
                                                              uint32_t fallback_hash) {
    AnimClipDictParse out{};
    if (sys == nullptr || sys_size < 0xB0u) {
        out.reason = "zcd: system page smaller than dictionary";
        return out;
    }
    uint64_t page_map_ptr = 0u;
    std::size_t page_map_off = 0u;
    if (!anim_detail::read_u64(sys, sys_size, 0x08u, page_map_ptr) ||
        page_map_ptr == 0u ||
        !vptr_to_off(page_map_ptr, sys_size, page_map_off) ||
        static_cast<std::uint64_t>(page_map_off) + 0x18ull > static_cast<std::uint64_t>(sys_size)) {
        out.reason = "zcd: missing or out-of-range pgBasePageMap (+0x08)";
        return out;
    }
    if (sys[page_map_off + 8u] == 0u) {
        out.reason = "zcd: pgBasePageMap has no virtual pages";
        return out;
    }
    uint32_t dict_hash = 0u;
    if (!anim_detail::read_u32(sys, sys_size, 0x68u, dict_hash)) {
        out.reason = "zcd: dictionary hash is out of range";
        return out;
    }
    out.dict_hash = (dict_hash != 0u) ? dict_hash : fallback_hash;
    if (!read_rage_string(sys, sys_size, 0x38u, out.dict_name) || out.dict_name.empty()) {
        out.dict_name.assign(fallback_name.begin(), fallback_name.end());
    }

    uint64_t buckets_ptr = 0u;
    uint32_t bucket_count = 0u;
    if (!anim_detail::read_u64(sys, sys_size, 0x48u, buckets_ptr) ||
        !anim_detail::read_u32(sys, sys_size, 0x50u, bucket_count)) {
        out.reason = "zcd: clip bucket header is out of range";
        return out;
    }
    if (bucket_count == 0u || buckets_ptr == 0u) {
        out.ok = true;
        out.reason = nullptr;
        return out;
    }
    if (bucket_count > static_cast<uint32_t>(kMaxClipBuckets)) {
        out.reason = "zcd: clip bucket count is not plausible";
        return out;
    }
    std::size_t buckets_off = 0u;
    if (!vptr_to_off(buckets_ptr, sys_size, buckets_off)) {
        out.reason = "zcd: clip bucket table pointer is outside the system page";
        return out;
    }
    const uint32_t walk = bucket_count;
    const std::uint64_t table_bytes = static_cast<std::uint64_t>(walk) * 8ull;
    if (static_cast<std::uint64_t>(buckets_off) > static_cast<std::uint64_t>(sys_size) ||
        table_bytes > static_cast<std::uint64_t>(sys_size) - static_cast<std::uint64_t>(buckets_off)) {
        out.reason = "zcd: clip bucket table is truncated";
        return out;
    }

    std::unordered_set<std::size_t> seen;
    seen.reserve(64u);
    std::size_t nodes = 0u;
    for (uint32_t b = 0u; b < walk; ++b) {
        uint64_t node_ptr = 0u;
        if (!anim_detail::read_u64(sys, sys_size, buckets_off + static_cast<std::size_t>(b) * 8u, node_ptr)) {
            out.reason = "zcd: clip bucket table is truncated";
            return out;
        }
        while (node_ptr != 0u) {
            std::size_t node_off = 0u;
            if (!vptr_to_off(node_ptr, sys_size, node_off) ||
                static_cast<std::uint64_t>(node_off) + 0x18ull > static_cast<std::uint64_t>(sys_size)) {
                out.reason = "zcd: clip bucket node is outside the system page";
                return out;
            }
            if (!seen.insert(node_off).second || nodes >= kMaxClipNodes) {
                out.clips.clear();
                out.reason = "zcd: cyclic clip bucket list";
                return out;
            }
            ++nodes;
            uint32_t key_hash = 0u;
            uint64_t clip_ptr = 0u;
            uint64_t next_ptr = 0u;
            if (!anim_detail::read_u32(sys, sys_size, node_off, key_hash) ||
                !anim_detail::read_u64(sys, sys_size, node_off + 0x08u, clip_ptr) ||
                !anim_detail::read_u64(sys, sys_size, node_off + 0x10u, next_ptr)) {
                out.reason = "zcd: clip bucket node is outside the system page";
                return out;
            }
            std::size_t clip_off = 0u;
            if (clip_ptr != 0u && vptr_to_off(clip_ptr, sys_size, clip_off) &&
                static_cast<std::uint64_t>(clip_off) + 0x80ull <= static_cast<std::uint64_t>(sys_size)) {
                AnimClipRecord clip{};
                std::string raw_name;
                if (!read_rage_string(sys, sys_size, clip_off + 0x28u, raw_name)) {
                    raw_name.clear();
                }
                clip.name = strip_clip_name(raw_name);
                uint32_t clip_hash = 0u;
                if (!anim_detail::read_u32(sys, sys_size, clip_off + 0x58u, clip_hash) || clip_hash == 0u) {
                    clip_hash = key_hash;
                }
                clip.hash32 = clip_hash;
                float duration = 0.f;
                if (!anim_detail::read_f32(sys, sys_size, clip_off + 0x78u, duration)) {
                    duration = 0.f;
                }
                clip.duration = sanitize_clip_duration(duration);
                out.clips.push_back(std::move(clip));
            }
            node_ptr = next_ptr;
        }
    }
    out.ok = true;
    out.reason = nullptr;
    return out;
}

struct MoveSignal {
    uint32_t hash = 0u;
    uint8_t type = 0u;
};

struct MoveNetworkInfo {
    bool ok = false;
    const char* reason = "mrf: rejected";
    uint32_t version = 0u;
    uint32_t name_hash = 0u;
    bool has_state_machine = false;
    uint32_t state_count = 0u;
    std::vector<MoveSignal> signals;
};

[[nodiscard]] inline const char* move_signal_kind_name(uint8_t type) noexcept {
    switch (type) {
        case 0u: return "bool";
        case 1u: return "float";
        case 2u: return "int";
        case 4u: return "hash";
        case 7u: return "request";
        default: return nullptr;
    }
}

[[nodiscard]] inline MoveNetworkInfo move_network_reject(const char* reason) noexcept {
    MoveNetworkInfo out{};
    out.ok = false;
    out.reason = reason;
    return out;
}

namespace anim_detail {

[[nodiscard]] inline bool move_span_fits(std::size_t off, std::size_t limit, uint32_t size,
                                        std::uint64_t& span) noexcept {
    if (size > (std::numeric_limits<uint32_t>::max)() - 8u) {
        return false;
    }
    span = 8ull + static_cast<std::uint64_t>(size);
    if (static_cast<std::uint64_t>(off) > static_cast<std::uint64_t>(limit)) {
        return false;
    }
    return span <= static_cast<std::uint64_t>(limit) - static_cast<std::uint64_t>(off);
}

// StateMachine (type 1) keeps its on-disk length at +8 and its child count in
// the high half of the word at +0x10. The zero columns are the ones every
// real machine in the corpus leaves clear.
[[nodiscard]] inline bool is_move_statemachine(const uint8_t* data, std::size_t limit, std::size_t off,
                                               uint32_t& child_count, std::uint64_t& span) noexcept {
    child_count = 0u;
    span = 0u;
    if (data == nullptr || off > limit || limit - off < 0x60u) {
        return false;
    }
    uint16_t type = 0u;
    uint16_t flags = 0u;
    if (!read_u16(data, limit, off, type) || type != 1u ||
        !read_u16(data, limit, off + 2u, flags) || flags > 32u) {
        return false;
    }
    uint32_t link = 0u;
    uint32_t at24 = 0u;
    uint32_t at54 = 0u;
    uint32_t at44 = 0u;
    uint32_t size = 0u;
    if (!read_u32(data, limit, off + 0x10u, link) ||
        !read_u32(data, limit, off + 0x24u, at24) ||
        !read_u32(data, limit, off + 0x54u, at54) ||
        !read_u32(data, limit, off + 0x44u, at44) ||
        !read_u32(data, limit, off + 8u, size)) {
        return false;
    }
    const uint32_t count = link >> 16u;
    if (count > kMaxMrfStateChildren) {
        return false;
    }
    const uint32_t stride = count * 8u;
    if (at24 != 0x34u + stride || at54 != 4u + stride || at44 != 0x3F800000u || size < 0x58u) {
        return false;
    }
    static constexpr std::size_t kZeros[] = {
        0x0Cu, 0x14u, 0x18u, 0x1Cu, 0x20u, 0x28u, 0x2Cu, 0x30u,
        0x34u, 0x38u, 0x3Cu, 0x40u, 0x48u, 0x4Cu,
    };
    for (const std::size_t pos : kZeros) {
        uint32_t word = 0u;
        if (!read_u32(data, limit, off + pos, word) || word != 0u) {
            return false;
        }
    }
    if (!move_span_fits(off, limit, size, span)) {
        return false;
    }
    child_count = count;
    return true;
}

[[nodiscard]] inline bool is_move_container(const uint8_t* data, std::size_t limit, std::size_t off,
                                            std::uint64_t& span) noexcept {
    span = 0u;
    if (data == nullptr || off > limit || limit - off < 0x30u) {
        return false;
    }
    uint16_t type = 0u;
    uint16_t flags = 0u;
    if (!read_u16(data, limit, off, type) || type != 0x16u ||
        !read_u16(data, limit, off + 2u, flags) || flags > 32u) {
        return false;
    }
    uint32_t at24 = 0u;
    uint32_t at28 = 0u;
    uint32_t size = 0u;
    uint32_t count = 0u;
    if (!read_u32(data, limit, off + 0x24u, at24) || at24 != 0x0Cu ||
        !read_u32(data, limit, off + 0x28u, at28) || at28 != 8u ||
        !read_u32(data, limit, off + 8u, size) || size < 0x28u ||
        !read_u32(data, limit, off + 0x2Cu, count) || count > 100000u) {
        return false;
    }
    if (!move_span_fits(off, limit, size, span)) {
        return false;
    }
    const std::uint64_t end = static_cast<std::uint64_t>(off) + span;
    std::uint64_t cursor = static_cast<std::uint64_t>(off) + 0x30u;
    for (uint32_t i = 0u; i < count; ++i) {
        if (cursor > end || end - cursor < 4u) {
            return false;
        }
        uint32_t rec = 0u;
        if (!read_u32(data, limit, static_cast<std::size_t>(cursor), rec) || rec < 4u ||
            static_cast<std::uint64_t>(rec) > end - cursor) {
            return false;
        }
        cursor += rec;
    }
    return true;
}

[[nodiscard]] inline bool is_move_sized(const uint8_t* data, std::size_t limit, std::size_t off,
                                       std::uint64_t& span) noexcept {
    span = 0u;
    if (data == nullptr || off > limit || limit - off < 12u) {
        return false;
    }
    uint16_t type = 0u;
    uint16_t flags = 0u;
    if (!read_u16(data, limit, off, type) || type != 3u ||
        !read_u16(data, limit, off + 2u, flags) || flags > 32u) {
        return false;
    }
    uint32_t size = 0u;
    if (!read_u32(data, limit, off + 8u, size) || size < 4u) {
        return false;
    }
    return move_span_fits(off, limit, size, span);
}

[[nodiscard]] inline std::size_t next_move_anchor(const uint8_t* data, std::size_t limit,
                                                  std::size_t off) noexcept {
    std::uint64_t cursor = static_cast<std::uint64_t>(off) + 4u;
    while (cursor + 12u <= static_cast<std::uint64_t>(limit)) {
        const auto at = static_cast<std::size_t>(cursor);
        uint32_t children = 0u;
        std::uint64_t span = 0u;
        if (is_move_statemachine(data, limit, at, children, span) ||
            is_move_container(data, limit, at, span)) {
            return at;
        }
        cursor += 4u;
    }
    return limit;
}

inline void count_move_states(const uint8_t* data, std::size_t begin, std::size_t end,
                              bool& has_state_machine, uint32_t& state_count) noexcept {
    has_state_machine = false;
    state_count = 0u;
    if (data == nullptr || begin > end) {
        return;
    }
    std::size_t off = begin;
    while (off < end) {
        uint32_t children = 0u;
        std::uint64_t span = 0u;
        const bool machine = is_move_statemachine(data, end, off, children, span);
        if (machine) {
            has_state_machine = true;
            const std::uint64_t sum = static_cast<std::uint64_t>(state_count) + children;
            state_count = sum > 0xFFFFFFFFull ? 0xFFFFFFFFu : static_cast<uint32_t>(sum);
        } else if (!is_move_container(data, end, off, span) && !is_move_sized(data, end, off, span)) {
            const std::size_t nxt = next_move_anchor(data, end, off);
            if (nxt <= off) {
                break;
            }
            off = nxt;
            continue;
        }
        if (span == 0u || static_cast<std::uint64_t>(end - off) < span) {
            break;
        }
        off += static_cast<std::size_t>(span);
    }
}

[[nodiscard]] inline bool skip_move_pod(std::size_t size, std::size_t& off, std::size_t n) noexcept {
    if (n == 0u || off > size || size - off < n) {
        return false;
    }
    off += n;
    return true;
}

} // namespace anim_detail

// Header, arrA/arrB, and the packed (u32 hash, u8 type) signal table. The node
// stream is walked only far enough to sum StateMachine child counts. A bad
// length fails closed; a corrupt node does not read past the node stream.
[[nodiscard]] inline MoveNetworkInfo parse_move_network(const uint8_t* data, std::size_t size) {
    if (data == nullptr || size < 4u) {
        return move_network_reject("mrf: header truncated");
    }
    uint32_t magic = 0u;
    if (!anim_detail::read_u32(data, size, 0u, magic)) {
        return move_network_reject("mrf: header truncated");
    }
    if (magic == kRsc8Magic) {
        return move_network_reject("mrf: RSC8 container is not a raw MoVE graph");
    }
    if (magic != kMoveMagic) {
        return move_network_reject("mrf: missing MoVE magic");
    }
    if (size < 0x20u) {
        return move_network_reject("mrf: header truncated");
    }
    uint32_t version = 0u;
    uint32_t name_hash = 0u;
    int32_t size_a = 0;
    int32_t size_b = 0;
    if (!anim_detail::read_u32(data, size, 4u, version) ||
        !anim_detail::read_u32(data, size, 0x14u, name_hash) ||
        !anim_detail::read_i32(data, size, 0x18u, size_a) ||
        !anim_detail::read_i32(data, size, 0x1Cu, size_b)) {
        return move_network_reject("mrf: header truncated");
    }
    if (version != kMoveVersion19) {
        return move_network_reject("mrf: version is not 19");
    }
    if (size_a < 0 || size_b < 0) {
        return move_network_reject("mrf: sizeA / sizeB do not cover the tables");
    }

    std::size_t off = 0x20u;
    uint32_t count_a = 0u;
    uint32_t count_b = 0u;
    if (!anim_detail::read_u32(data, size, off, count_a)) {
        return move_network_reject("mrf: signal table truncated");
    }
    if (count_a > kMaxMrfTableCount) {
        return move_network_reject("mrf: count is not plausible");
    }
    const std::uint64_t arr_a_bytes = static_cast<std::uint64_t>(count_a) * 4u;
    if (!anim_detail::skip_move_pod(size, off, static_cast<std::size_t>(4u + arr_a_bytes))) {
        return move_network_reject("mrf: signal table truncated");
    }
    if (!anim_detail::read_u32(data, size, off, count_b)) {
        return move_network_reject("mrf: signal table truncated");
    }
    if (count_b > kMaxMrfTableCount) {
        return move_network_reject("mrf: count is not plausible");
    }
    const std::uint64_t arr_b_bytes = static_cast<std::uint64_t>(count_b) * 4u;
    if (!anim_detail::skip_move_pod(size, off, static_cast<std::size_t>(4u + arr_b_bytes))) {
        return move_network_reject("mrf: signal table truncated");
    }
    if (!anim_detail::skip_move_pod(size, off, 4u)) {
        return move_network_reject("mrf: signal table truncated");
    }
    uint32_t count_c = 0u;
    if (!anim_detail::read_u32(data, size, off, count_c)) {
        return move_network_reject("mrf: signal table truncated");
    }
    if (count_c > kMaxMrfTableCount) {
        return move_network_reject("mrf: count is not plausible");
    }
    if (!anim_detail::skip_move_pod(size, off, 4u)) {
        return move_network_reject("mrf: signal table truncated");
    }
    const std::uint64_t sig_bytes = static_cast<std::uint64_t>(count_c) * 5u;
    if (sig_bytes > static_cast<std::uint64_t>(size) || off > size ||
        static_cast<std::uint64_t>(size - off) < sig_bytes) {
        return move_network_reject("mrf: signal table truncated");
    }

    MoveNetworkInfo out{};
    out.version = version;
    out.name_hash = name_hash;
    out.signals.reserve(count_c);
    for (uint32_t i = 0u; i < count_c; ++i) {
        uint32_t hash = 0u;
        if (!anim_detail::read_u32(data, size, off, hash)) {
            return move_network_reject("mrf: signal table truncated");
        }
        const uint8_t sig_type = data[off + 4u];
        off += 5u;
        out.signals.push_back(MoveSignal{hash, sig_type});
    }
    if (!anim_detail::skip_move_pod(size, off, 10u)) {
        return move_network_reject("mrf: signal table truncated");
    }

    const std::uint64_t heap =
        (static_cast<std::uint64_t>(count_a) + static_cast<std::uint64_t>(count_b)) * 4u;
    if (static_cast<std::uint64_t>(size_a) < 12u + heap) {
        return move_network_reject("mrf: sizeA / sizeB do not cover the tables");
    }
    const std::uint64_t node_bytes = static_cast<std::uint64_t>(size_a) - 12u - heap;
    const std::uint64_t tail = node_bytes + static_cast<std::uint64_t>(size_b);
    if (static_cast<std::uint64_t>(off) > static_cast<std::uint64_t>(size) ||
        tail > static_cast<std::uint64_t>(size) - static_cast<std::uint64_t>(off)) {
        return move_network_reject("mrf: node stream truncated");
    }
    if (static_cast<std::uint64_t>(off) + tail != static_cast<std::uint64_t>(size)) {
        return move_network_reject("mrf: leftover bytes after the network");
    }

    const std::size_t node_end = off + static_cast<std::size_t>(node_bytes);
    anim_detail::count_move_states(data, off, node_end, out.has_state_machine, out.state_count);
    out.ok = true;
    out.reason = nullptr;
    return out;
}

[[nodiscard]] inline AnimValidateResult validate_animation_loose_file(std::string_view utf8_path,
                                                                      std::string_view ext) {
    if (!is_animation_loose_ext(ext)) {
        AnimValidateResult skip{};
        skip.ok = true;
        skip.reason = nullptr;
        return skip;
    }
    const std::filesystem::path path(
        std::u8string(reinterpret_cast<const char8_t*>(utf8_path.data()), utf8_path.size()));
    const bool zcd = anim_detail::ext_is(ext, "zcd");
    const bool mrf = anim_detail::ext_is(ext, "mrf");
    const bool zfd = anim_detail::ext_is(ext, "zfd");
    const std::size_t want = mrf ? kMaxMrfParseBytes : 16u;
    const auto file = anim_detail::read_file_prefix(path, want);
    if (!file.ok) {
        return anim_detail::reject(file.reason);
    }
    const uint8_t* bytes = file.bytes.data();
    const std::size_t n = file.bytes.size();

    if (mrf) {
        if (file.file_size > static_cast<std::uint64_t>(kMaxMrfParseBytes)) {
            return anim_detail::reject("mrf: file is too large");
        }
        const MoveNetworkInfo parsed = parse_move_network(bytes, n);
        if (!parsed.ok) {
            return anim_detail::reject(parsed.reason != nullptr ? parsed.reason : "mrf: rejected");
        }
        AnimValidateResult out{};
        out.ok = true;
        out.reason = nullptr;
        out.move_name_hash = parsed.name_hash;
        return out;
    }

    if (zcd) {
        return anim_detail::validate_rsc(
            bytes, n, file.file_size, 0x41u, 0xB0u,
            "zcd: file smaller than 32 bytes",
            "zcd: missing RSC8 magic",
            "zcd: resource version byte is not 65",
            "zcd: RSC8 nibble version is not 65",
            "zcd: system page smaller than dictionary",
            "zcd: file truncated before RSC8 pages");
    }
    if (zfd) {
        return anim_detail::validate_rsc(
            bytes, n, file.file_size, 6u, 0x10u,
            "zfd: file smaller than 16 bytes",
            "zfd: missing RSC8 magic",
            "zfd: resource version byte is not 6",
            "zfd: RSC8 nibble version is not 6",
            "zfd: system page is empty",
            "zfd: file truncated before RSC8 pages");
    }
    return anim_detail::validate_rsc(
        bytes, n, file.file_size, 36u, 0x10u,
        "zmmd: file smaller than 16 bytes",
        "zmmd: missing RSC8 magic",
        "zmmd: resource version byte is not 36",
        "zmmd: RSC8 nibble version is not 36",
        "zmmd: system page is empty",
        "zmmd: file truncated before RSC8 pages");
}

[[nodiscard]] inline bool load_zcd_system_image(std::string_view utf8_path, std::vector<uint8_t>& out_sys,
                                                const char*& out_reason) {
    out_sys.clear();
    out_reason = "zcd: file is unreadable";
    const std::filesystem::path path(
        std::u8string(reinterpret_cast<const char8_t*>(utf8_path.data()), utf8_path.size()));
    const auto head = anim_detail::read_file_prefix(path, 16u);
    if (!head.ok) {
        out_reason = head.reason;
        return false;
    }
    const auto checked = anim_detail::validate_rsc(
        head.bytes.data(), head.bytes.size(), head.file_size, 0x41u, 0xB0u,
        "zcd: file smaller than 32 bytes",
        "zcd: missing RSC8 magic",
        "zcd: resource version byte is not 65",
        "zcd: RSC8 nibble version is not 65",
        "zcd: system page smaller than dictionary",
        "zcd: file truncated before RSC8 pages");
    if (!checked.ok) {
        out_reason = checked.reason;
        return false;
    }
    constexpr std::uint64_t kMaxSys = 32ull * 1024ull * 1024ull;
    if (static_cast<std::uint64_t>(checked.sys_size) > kMaxSys) {
        out_reason = "zcd: system page too large to parse";
        return false;
    }
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        out_reason = "zcd: file is unreadable";
        return false;
    }
    in.seekg(16, std::ios::beg);
    out_sys.resize(checked.sys_size);
    in.read(reinterpret_cast<char*>(out_sys.data()), static_cast<std::streamsize>(out_sys.size()));
    if (static_cast<std::size_t>(in.gcount()) != out_sys.size()) {
        out_sys.clear();
        out_reason = "zcd: file truncated before RSC8 pages";
        return false;
    }
    out_reason = nullptr;
    return true;
}

struct AnimCatalogCounts {
    std::size_t clip_dicts = 0u;
    std::size_t network_defs = 0u;
    std::size_t frame_filters = 0u;
    std::size_t motion_matchers = 0u;
};

struct AnimCatalogEntry {
    uint32_t file_type_id = kInvalidFileTypeId;
    std::string name;
    uint32_t hash32 = 0u;
    uint32_t str_index = kInvalidStrIndex;
    bool addon = false;
    std::string path;
    std::vector<AnimClipRecord> clips;
    bool network_parsed = false;
    uint32_t version = 0u;
    uint32_t name_hash = 0u;
    bool has_state_machine = false;
    uint32_t state_count = 0u;
    std::vector<MoveSignal> signals;
};

inline void append_json_string(std::string& out, std::string_view text) {
    out.push_back('"');
    for (unsigned char c : text) {
        switch (c) {
            case '"':  out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b"; break;
            case '\f': out += "\\f"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20u) {
                    char esc[8];
                    std::snprintf(esc, sizeof(esc), "\\u%04x", static_cast<unsigned>(c));
                    out += esc;
                } else {
                    out.push_back(static_cast<char>(c));
                }
                break;
        }
    }
    out.push_back('"');
}

inline void append_json_number(std::string& out, float value) {
    const float safe = sanitize_clip_duration(value);
    char buf[64];
    std::snprintf(buf, sizeof(buf), "%.8g", static_cast<double>(safe));
    out += buf;
}

inline void append_catalog_entry_json(std::string& out, const AnimCatalogEntry& entry) {
    const char* kind = animation_stream_kind_name(entry.file_type_id);
    if (kind == nullptr) {
        kind = "unknown";
    }
    out += "{\"kind\":";
    append_json_string(out, kind);
    out += ",\"name\":";
    append_json_string(out, entry.name);
    out += ",\"hash32\":";
    out += std::to_string(entry.hash32);
    out += ",\"str_index\":";
    out += std::to_string(entry.str_index);
    out += ",\"addon\":";
    out += entry.addon ? "true" : "false";
    out += ",\"path\":";
    append_json_string(out, entry.path);
    if (entry.file_type_id == kNetworkDefFileTypeId && entry.network_parsed) {
        out += ",\"version\":";
        out += std::to_string(entry.version);
        out += ",\"name_hash\":";
        out += std::to_string(entry.name_hash);
        out += ",\"signal_count\":";
        out += std::to_string(entry.signals.size());
        out += ",\"signals\":[";
        for (std::size_t i = 0u; i < entry.signals.size(); ++i) {
            if (i > 0u) {
                out.push_back(',');
            }
            const auto& sig = entry.signals[i];
            out += "{\"hash\":";
            out += std::to_string(sig.hash);
            out += ",\"kind\":";
            const char* kind_name = move_signal_kind_name(sig.type);
            if (kind_name != nullptr) {
                append_json_string(out, kind_name);
            } else {
                out.push_back('"');
                out += "type_";
                out += std::to_string(static_cast<unsigned>(sig.type));
                out.push_back('"');
            }
            out.push_back('}');
        }
        out.push_back(']');
        if (entry.has_state_machine) {
            out += ",\"state_count\":";
            out += std::to_string(entry.state_count);
        }
    }
    out += ",\"clips\":[";
    for (std::size_t i = 0u; i < entry.clips.size(); ++i) {
        if (i > 0u) {
            out.push_back(',');
        }
        const auto& clip = entry.clips[i];
        out += "{\"name\":";
        append_json_string(out, clip.name);
        out += ",\"hash32\":";
        out += std::to_string(clip.hash32);
        out += ",\"duration\":";
        append_json_number(out, clip.duration);
        out.push_back('}');
    }
    out += "]}";
}

struct AnimCatalogSnapshot {
    uint64_t generation = 0u;
    std::string json = "[]";
};

class AnimStreamCatalog {
public:
    AnimStreamCatalog() {
        published_.store(std::make_shared<const AnimCatalogSnapshot>(), std::memory_order_release);
    }

    void reset() {
        std::unique_lock lock(mutex_);
        entries_.clear();
        generation_.fetch_add(1u, std::memory_order_acq_rel);
        publish_locked();
    }

    // One published pair: the generation and the JSON bytes change together.
    [[nodiscard]] uint64_t generation() const noexcept {
        const auto snap = published_.load(std::memory_order_acquire);
        return snap ? snap->generation : 0u;
    }

    [[nodiscard]] std::shared_ptr<const AnimCatalogSnapshot> published_snapshot() const noexcept {
        return published_.load(std::memory_order_acquire);
    }

    void record(uint32_t file_type_id, std::string_view ext, std::string stem, uint32_t hash32,
                uint32_t str_index, bool addon, std::string path) {
        uint32_t type_id = file_type_id;
        if (!is_animation_stream_type(type_id)) {
            if (ext == "zcd") {
                type_id = kClipDictFileTypeId;
            } else if (ext == "mrf") {
                type_id = kNetworkDefFileTypeId;
            } else if (ext == "zfd") {
                type_id = kFrameFilterFileTypeId;
            } else if (ext == "zmmd") {
                type_id = kMotionMatcherFileTypeId;
            } else {
                return;
            }
        }

        AnimCatalogEntry item{};
        item.file_type_id = type_id;
        item.name = std::move(stem);
        item.hash32 = hash32;
        item.str_index = str_index;
        item.addon = addon;
        item.path = std::move(path);

        if (type_id == kClipDictFileTypeId) {
            std::vector<uint8_t> sys;
            const char* reason = nullptr;
            if (load_zcd_system_image(item.path, sys, reason)) {
                const auto parsed = parse_zcd_system_image(sys.data(), sys.size(), item.name, hash32);
                if (parsed.ok) {
                    if (!parsed.dict_name.empty()) {
                        item.name = parsed.dict_name;
                    }
                    if (item.hash32 == 0u) {
                        item.hash32 = parsed.dict_hash;
                    }
                    item.clips = parsed.clips;
                }
            }
        } else if (type_id == kNetworkDefFileTypeId) {
            const auto file = anim_detail::read_file_prefix(
                std::filesystem::path(std::u8string(reinterpret_cast<const char8_t*>(item.path.data()),
                                                    item.path.size())),
                kMaxMrfParseBytes);
            if (file.ok && file.file_size <= static_cast<std::uint64_t>(kMaxMrfParseBytes)) {
                const MoveNetworkInfo parsed = parse_move_network(file.bytes.data(), file.bytes.size());
                if (parsed.ok) {
                    item.network_parsed = true;
                    item.version = parsed.version;
                    item.name_hash = parsed.name_hash;
                    item.has_state_machine = parsed.has_state_machine;
                    item.state_count = parsed.state_count;
                    item.signals = parsed.signals;
                    if (item.hash32 == 0u) {
                        item.hash32 = parsed.name_hash;
                    }
                }
            }
        }

        std::unique_lock lock(mutex_);
        if (entries_.size() >= kMaxCatalogEntries) {
            bool replaced = false;
            for (auto& existing : entries_) {
                if (existing.path == item.path) {
                    existing = std::move(item);
                    replaced = true;
                    break;
                }
            }
            if (!replaced) {
                return;
            }
        } else {
            bool replaced = false;
            for (auto& existing : entries_) {
                if (existing.path == item.path) {
                    existing = std::move(item);
                    replaced = true;
                    break;
                }
            }
            if (!replaced) {
                entries_.push_back(std::move(item));
            }
        }
        generation_.fetch_add(1u, std::memory_order_acq_rel);
        publish_locked();
    }

    [[nodiscard]] std::string entry_json(const AnimCatalogEntry& entry) const {
        std::string out;
        out.reserve(256u);
        append_catalog_entry_json(out, entry);
        return out;
    }

    [[nodiscard]] std::string snapshot_json() const {
        const auto snap = published_snapshot();
        return snap ? snap->json : std::string("[]");
    }

    [[nodiscard]] std::size_t copy_snapshot_json(char* out_buf, std::size_t out_cap) const {
        const auto snap = published_snapshot();
        const std::string_view json = snap ? std::string_view(snap->json) : std::string_view("[]");
        const std::size_t len = json.size();
        if (out_buf != nullptr && out_cap > 0u) {
            const std::size_t n = std::min(len, out_cap - 1u);
            if (n > 0u) {
                std::memcpy(out_buf, json.data(), n);
            }
            out_buf[n] = '\0';
        }
        return len;
    }

    [[nodiscard]] AnimCatalogCounts counts() const {
        AnimCatalogCounts out{};
        std::shared_lock lock(mutex_);
        for (const auto& entry : entries_) {
            switch (entry.file_type_id) {
                case kClipDictFileTypeId:      ++out.clip_dicts; break;
                case kNetworkDefFileTypeId:    ++out.network_defs; break;
                case kFrameFilterFileTypeId:   ++out.frame_filters; break;
                case kMotionMatcherFileTypeId: ++out.motion_matchers; break;
                default: break;
            }
        }
        return out;
    }

    [[nodiscard]] std::vector<AnimCatalogEntry> entries() const {
        std::shared_lock lock(mutex_);
        return entries_;
    }

private:
    void publish_locked() {
        auto snap = std::make_shared<AnimCatalogSnapshot>();
        snap->generation = generation_.load(std::memory_order_relaxed);
        snap->json = snapshot_json_locked();
        published_.store(std::shared_ptr<const AnimCatalogSnapshot>(std::move(snap)),
                         std::memory_order_release);
    }

    [[nodiscard]] std::string snapshot_json_locked() const {
        std::string out;
        out.push_back('[');
        for (std::size_t i = 0u; i < entries_.size(); ++i) {
            std::string piece;
            append_catalog_entry_json(piece, entries_[i]);
            if (out.size() + piece.size() + 2u > kMaxCatalogJsonBytes) {
                break;
            }
            if (out.size() > 1u) {
                out.push_back(',');
            }
            out += piece;
        }
        out.push_back(']');
        return out;
    }

    mutable std::shared_mutex mutex_{};
    std::vector<AnimCatalogEntry> entries_{};
    std::atomic<uint64_t> generation_{0u};
    vise::AtomicSharedPtr<const AnimCatalogSnapshot> published_{};
};
