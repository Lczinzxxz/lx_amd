#pragma once

// Read-only access to entries of the title's RPF9 archives, for the shared-table
// merge (table_merge.hpp): open an archive, decrypt its table of contents, find an
// entry by its 64-bit name key (in the archive or in a nested one), and read it:
// CTR-decrypted and its zlib chunks inflated. Header-only, C++20, portable.
//
// Nothing of the title is stored here: the keys, cipher tables and the TOC IVs are
// found by their shape in the `.rdata` of the player's own executable at run time.
//
// A port of the reading half of vicerpf-core 0.2.1 (`src/rpf.rs`, `src/exe.rs`,
// `src/crypto.rs`), as bundled with s21carloader's builder:
//   Copyright (c) 2026 Ethan Aldrich
//   MIT License. The full notice is in docs/licenses/vicerpf-core.txt.
// The loose RSC8 header follows vicerpf's `loose_header` (same author and licence).
// The inflater is written for this file (RFC 1950 / RFC 1951).

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <functional>
#include <map>
#include <memory>
#include <optional>
#include <span>
#include <stdexcept>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

namespace vise_vfs::rpf9 {

using Bytes = std::vector<std::uint8_t>;
using View = std::span<const std::uint8_t>;

struct Error : std::runtime_error {
    using std::runtime_error::runtime_error;
};

namespace detail {

[[noreturn]] inline void fail(const std::string& message) {
    throw Error(message);
}

inline void ensure(bool condition, const char* message) {
    if (!condition) {
        fail(message);
    }
}

inline void need(View d, std::size_t at, std::size_t n) {
    if (at > d.size() || d.size() - at < n) {
        fail("read past the end of the data");
    }
}

[[nodiscard]] inline std::uint16_t rd16(View d, std::size_t at) {
    need(d, at, 2u);
    return static_cast<std::uint16_t>(d[at] | (d[at + 1u] << 8u));
}

[[nodiscard]] inline std::uint32_t rd32(View d, std::size_t at) {
    need(d, at, 4u);
    std::uint32_t v = 0u;
    for (std::size_t i = 0; i < 4u; ++i) {
        v |= static_cast<std::uint32_t>(d[at + i]) << (8u * i);
    }
    return v;
}

[[nodiscard]] inline std::uint64_t rd64(View d, std::size_t at) {
    need(d, at, 8u);
    std::uint64_t v = 0u;
    for (std::size_t i = 0; i < 8u; ++i) {
        v |= static_cast<std::uint64_t>(d[at + i]) << (8u * i);
    }
    return v;
}

[[nodiscard]] inline std::size_t align(std::size_t x, std::size_t a) {
    return (x + a - 1u) / a * a;
}

[[nodiscard]] inline std::string hex64(std::uint64_t v) {
    static constexpr char kDigits[] = "0123456789abcdef";
    std::string s(16u, '0');
    for (int i = 15; i >= 0; --i) {
        s[static_cast<std::size_t>(i)] = kDigits[v & 0xFu];
        v >>= 4u;
    }
    return s;
}

}  // namespace detail

// ---- inflate (RFC 1951 raw DEFLATE, RFC 1950 zlib) -------------------------------------------

namespace inflate_detail {

struct Bits {
    View in;
    std::size_t pos = 0u;
    std::uint32_t buf = 0u;
    int count = 0;

    int get(int need) {
        std::uint32_t v = buf;
        while (count < need) {
            if (pos >= in.size()) {
                detail::fail("deflate data cut short");
            }
            v |= static_cast<std::uint32_t>(in[pos++]) << count;
            count += 8;
        }
        buf = v >> need;
        count -= need;
        return static_cast<int>(v & ((1u << need) - 1u));
    }
};

// Canonical Huffman code: the number of codes of each length, then the symbols in
// code order.
struct Huffman {
    std::array<int, 16> count{};
    std::vector<int> symbol;
};

// Builds `h` from `n` code lengths. Returns 0 for a complete code, > 0 for an
// incomplete one, < 0 for an over-subscribed one.
inline int build(Huffman& h, const int* length, int n) {
    h.count.fill(0);
    h.symbol.assign(static_cast<std::size_t>(n), 0);
    for (int s = 0; s < n; ++s) {
        ++h.count[static_cast<std::size_t>(length[s])];
    }
    if (h.count[0] == n) {
        return 0;
    }
    int left = 1;
    for (int len = 1; len < 16; ++len) {
        left <<= 1;
        left -= h.count[static_cast<std::size_t>(len)];
        if (left < 0) {
            return left;
        }
    }
    std::array<int, 16> offs{};
    for (int len = 1; len < 15; ++len) {
        offs[static_cast<std::size_t>(len + 1)] = offs[static_cast<std::size_t>(len)] + h.count[static_cast<std::size_t>(len)];
    }
    for (int s = 0; s < n; ++s) {
        if (length[s] != 0) {
            h.symbol[static_cast<std::size_t>(offs[static_cast<std::size_t>(length[s])]++)] = s;
        }
    }
    return left;
}

inline int decode(Bits& b, const Huffman& h) {
    int code = 0;
    int first = 0;
    int index = 0;
    for (int len = 1; len < 16; ++len) {
        code |= b.get(1);
        const int count = h.count[static_cast<std::size_t>(len)];
        if (code - count < first) {
            return h.symbol[static_cast<std::size_t>(index + (code - first))];
        }
        index += count;
        first += count;
        first <<= 1;
        code <<= 1;
    }
    detail::fail("bad deflate code");
}

inline constexpr std::array<int, 29> kLenBase{3,  4,  5,  6,  7,  8,  9,  10, 11,  13,  15,  17,  19,  23, 27,
                                              31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258};
inline constexpr std::array<int, 29> kLenExtra{0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2,
                                               2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0};
inline constexpr std::array<int, 30> kDistBase{1,   2,   3,   4,   5,   7,    9,    13,   17,   25,
                                               33,  49,  65,  97,  129, 193,  257,  385,  513,  769,
                                               1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577};
inline constexpr std::array<int, 30> kDistExtra{0, 0, 0, 0, 1, 1, 2, 2,  3,  3,  4,  4,  5,  5,  6,
                                                6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13};

inline void codes(Bits& b, Bytes& out, std::size_t limit, const Huffman& lencode, const Huffman& distcode) {
    for (;;) {
        int symbol = decode(b, lencode);
        if (symbol < 256) {
            detail::ensure(out.size() < limit, "inflated data larger than allowed");
            out.push_back(static_cast<std::uint8_t>(symbol));
            continue;
        }
        if (symbol == 256) {
            return;
        }
        symbol -= 257;
        detail::ensure(symbol < 29, "bad deflate length code");
        const std::size_t len = static_cast<std::size_t>(kLenBase[static_cast<std::size_t>(symbol)] +
                                                         b.get(kLenExtra[static_cast<std::size_t>(symbol)]));
        const int ds = decode(b, distcode);
        detail::ensure(ds < 30, "bad deflate distance code");
        const std::size_t dist = static_cast<std::size_t>(kDistBase[static_cast<std::size_t>(ds)] +
                                                          b.get(kDistExtra[static_cast<std::size_t>(ds)]));
        detail::ensure(dist <= out.size(), "deflate distance before the start");
        detail::ensure(len <= limit - out.size(), "inflated data larger than allowed");
        const std::size_t from = out.size() - dist;
        for (std::size_t i = 0; i < len; ++i) {
            out.push_back(out[from + i]);
        }
    }
}

inline void stored(Bits& b, Bytes& out, std::size_t limit) {
    b.buf = 0u;
    b.count = 0;
    detail::need(b.in, b.pos, 4u);
    const std::size_t len = b.in[b.pos] | (b.in[b.pos + 1u] << 8u);
    const std::size_t nlen = b.in[b.pos + 2u] | (b.in[b.pos + 3u] << 8u);
    b.pos += 4u;
    detail::ensure(len == (~nlen & 0xFFFFu), "deflate stored block length check failed");
    detail::need(b.in, b.pos, len);
    detail::ensure(len <= limit - out.size(), "inflated data larger than allowed");
    out.insert(out.end(), b.in.begin() + static_cast<std::ptrdiff_t>(b.pos),
               b.in.begin() + static_cast<std::ptrdiff_t>(b.pos + len));
    b.pos += len;
}

inline void fixed(Bits& b, Bytes& out, std::size_t limit) {
    static const std::pair<Huffman, Huffman> tables = [] {
        std::array<int, 288> lengths{};
        for (int s = 0; s < 288; ++s) {
            lengths[static_cast<std::size_t>(s)] = s < 144 ? 8 : s < 256 ? 9 : s < 280 ? 7 : 8;
        }
        std::pair<Huffman, Huffman> t;
        build(t.first, lengths.data(), 288);
        std::array<int, 30> dl{};
        dl.fill(5);
        build(t.second, dl.data(), 30);
        return t;
    }();
    codes(b, out, limit, tables.first, tables.second);
}

inline void dynamic(Bits& b, Bytes& out, std::size_t limit) {
    static constexpr std::array<int, 19> kOrder{16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15};
    const int nlen = b.get(5) + 257;
    const int ndist = b.get(5) + 1;
    const int ncode = b.get(4) + 4;
    detail::ensure(nlen <= 286 && ndist <= 30, "bad deflate code counts");
    std::array<int, 320> lengths{};
    for (int i = 0; i < ncode; ++i) {
        lengths[static_cast<std::size_t>(kOrder[static_cast<std::size_t>(i)])] = b.get(3);
    }
    Huffman lencode;
    detail::ensure(build(lencode, lengths.data(), 19) == 0, "bad deflate code-length code");
    int index = 0;
    while (index < nlen + ndist) {
        int symbol = decode(b, lencode);
        if (symbol < 16) {
            lengths[static_cast<std::size_t>(index++)] = symbol;
            continue;
        }
        int len = 0;
        if (symbol == 16) {
            detail::ensure(index > 0, "deflate repeat with no previous length");
            len = lengths[static_cast<std::size_t>(index - 1)];
            symbol = 3 + b.get(2);
        } else if (symbol == 17) {
            symbol = 3 + b.get(3);
        } else {
            symbol = 11 + b.get(7);
        }
        detail::ensure(index + symbol <= nlen + ndist, "deflate lengths run past their count");
        while (symbol-- > 0) {
            lengths[static_cast<std::size_t>(index++)] = len;
        }
    }
    detail::ensure(lengths[256] != 0, "deflate code without an end-of-block code");
    // An incomplete code is allowed only when it is a single code of length 1.
    const int lerr = build(lencode, lengths.data(), nlen);
    detail::ensure(lerr == 0 || (lerr > 0 && nlen - lencode.count[0] == 1), "bad deflate literal/length code");
    Huffman distcode;
    const int derr = build(distcode, lengths.data() + nlen, ndist);
    detail::ensure(derr == 0 || (derr > 0 && ndist - distcode.count[0] == 1), "bad deflate distance code");
    codes(b, out, limit, lencode, distcode);
}

}  // namespace inflate_detail

// Inflates one raw DEFLATE stream from the start of `in`, appending to `out` (at most
// `limit` bytes in all). Returns the bytes of `in` the stream used; what follows it is
// left alone.
inline std::size_t inflate_raw(View in, Bytes& out, std::size_t limit) {
    using namespace inflate_detail;
    Bits b{in};
    int last = 0;
    do {
        last = b.get(1);
        const int type = b.get(2);
        if (type == 0) {
            stored(b, out, limit);
        } else if (type == 1) {
            fixed(b, out, limit);
        } else if (type == 2) {
            dynamic(b, out, limit);
        } else {
            detail::fail("bad deflate block type");
        }
    } while (last == 0);
    return b.pos;
}

[[nodiscard]] inline std::uint32_t adler32(View d) {
    std::uint32_t a = 1u;
    std::uint32_t b = 0u;
    for (const std::uint8_t x : d) {
        a = (a + x) % 65521u;
        b = (b + a) % 65521u;
    }
    return (b << 16u) | a;
}

// Inflates one zlib stream (header, DEFLATE data, Adler-32) from the start of `in`,
// appending to `out`. Bytes after the stream are left alone.
inline void inflate_zlib(View in, Bytes& out, std::size_t limit) {
    detail::ensure(in.size() >= 2u, "zlib stream cut short");
    const unsigned cmf = in[0];
    const unsigned flg = in[1];
    detail::ensure((cmf & 0x0Fu) == 8u && (cmf >> 4u) <= 7u && (cmf * 256u + flg) % 31u == 0u && (flg & 0x20u) == 0u,
                   "not a zlib stream");
    const std::size_t start = out.size();
    const std::size_t used = inflate_raw(in.subspan(2u), out, limit);
    const std::size_t at = 2u + used;
    detail::need(in, at, 4u);
    const std::uint32_t want = (static_cast<std::uint32_t>(in[at]) << 24u) | (static_cast<std::uint32_t>(in[at + 1u]) << 16u) |
                               (static_cast<std::uint32_t>(in[at + 2u]) << 8u) | in[at + 3u];
    detail::ensure(adler32(View(out).subspan(start)) == want, "zlib checksum mismatch");
}

// ---- the archive cipher (vicerpf-core crypto.rs) -----------------------------------------------

// One direction's tables: 16 x 256 input bytes and the 16 T-tables after them.
struct TableSet {
    std::array<std::array<std::uint8_t, 256>, 16> inb{};
    std::array<std::array<std::uint32_t, 256>, 16> t{};
};

// A key blob: magic, 60 round-key words, 16 x 256 output bytes.
struct Key {
    std::uint32_t magic = 0u;
    std::array<std::uint32_t, 60> rk{};
    std::array<std::array<std::uint8_t, 256>, 16> fin{};
};

inline constexpr std::uint32_t kMagicDec = 0x4E3B9B8Eu;  // CBC decryption (alg 0x10)
inline constexpr std::uint32_t kMagicEnc = 0x2718CE5Du;  // CTR (alg 0x11): the encrypt direction

using Block = std::array<std::uint8_t, 16>;

[[nodiscard]] inline Block rounds(const Block& in, const Key& key, const TableSet& ts, bool dec) {
    std::array<std::uint32_t, 4> s{};
    for (std::size_t w = 0; w < 4u; ++w) {
        s[w] = (static_cast<std::uint32_t>(ts.inb[4u * w][in[4u * w]]) << 24u) |
               (static_cast<std::uint32_t>(ts.inb[4u * w + 1u][in[4u * w + 1u]]) << 16u) |
               (static_cast<std::uint32_t>(ts.inb[4u * w + 2u][in[4u * w + 2u]]) << 8u) |
               static_cast<std::uint32_t>(ts.inb[4u * w + 3u][in[4u * w + 3u]]);
        s[w] ^= key.rk[w];
    }
    // Output column c, row r: table (4c + 13r) % 16 over column (c - r) when decrypting,
    // (4c + 5r) % 16 over column (c + r) when encrypting (inverse / forward ShiftRows).
    const std::size_t mul = dec ? 13u : 5u;
    const std::size_t sign = dec ? 3u : 1u;
    std::size_t k = 4u;
    for (int round = 0; round < 13; ++round) {
        std::array<std::uint32_t, 4> n{};
        for (std::size_t c = 0; c < 4u; ++c) {
            std::uint32_t acc = key.rk[k + c];
            for (std::size_t r = 0; r < 4u; ++r) {
                const std::size_t col = (c + sign * r) % 4u;
                acc ^= ts.t[(4u * c + mul * r) % 16u][(s[col] >> (24u - 8u * r)) & 0xFFu];
            }
            n[c] = acc;
        }
        s = n;
        k += 4u;
    }
    Block out{};
    for (std::size_t i = 0; i < 16u; ++i) {
        const std::size_t c = i / 4u;
        const std::size_t r = i % 4u;
        out[i] = key.fin[i][(s[(c + sign * r) % 4u] >> (24u - 8u * r)) & 0xFFu];
    }
    return out;
}

inline void cbc_decrypt(const TableSet& t, const Key& key, const Block& iv, std::span<std::uint8_t> data) {
    Block prev = iv;
    for (std::size_t at = 0; at + 16u <= data.size(); at += 16u) {
        Block c{};
        std::memcpy(c.data(), data.data() + at, 16u);
        const Block p = rounds(c, key, t, true);
        for (std::size_t i = 0; i < 16u; ++i) {
            data[at + i] = static_cast<std::uint8_t>(p[i] ^ prev[i]);
        }
        prev = c;
    }
}

// The spans of a file that are encrypted: the first `head` bytes, then `enc` of every
// `enc + skip`, then all of the last `tail`.
[[nodiscard]] inline std::vector<std::pair<std::uint64_t, std::uint64_t>> stripes(std::uint64_t len, std::uint64_t head,
                                                                                std::uint64_t enc, std::uint64_t skip,
                                                                                std::uint64_t tail) {
    head = std::min(head, len);
    const std::uint64_t striped_end = std::max(len > tail ? len - tail : 0u, head);
    std::vector<std::pair<std::uint64_t, std::uint64_t>> out;
    if (head > 0u) {
        out.emplace_back(0u, head);
    }
    std::uint64_t pos = head;
    while (enc > 0u && pos < striped_end) {
        out.emplace_back(pos, std::min(pos + enc, striped_end));
        pos += enc + skip;
    }
    if (striped_end < len) {
        out.emplace_back(striped_end, len);
    }
    return out;
}

// CTR over the stripes, the counter (big-endian, 128-bit) following the byte position.
inline void ctr_stripes(const TableSet& t, const Key& key, const Block& iv, std::span<std::uint8_t> data,
                        const std::array<std::uint64_t, 4>& s) {
    std::uint64_t hi = 0u;
    std::uint64_t lo = 0u;
    for (std::size_t i = 0; i < 8u; ++i) {
        hi = (hi << 8u) | iv[i];
        lo = (lo << 8u) | iv[8u + i];
    }
    for (const auto& [a, b] : stripes(data.size(), s[0], s[1], s[2], s[3])) {
        std::uint64_t pos = a;
        while (pos < b) {
            const std::uint64_t n = pos / 16u;
            const std::uint64_t l = lo + n;
            const std::uint64_t h = hi + (l < lo ? 1u : 0u);
            Block counter{};
            for (std::size_t i = 0; i < 8u; ++i) {
                counter[i] = static_cast<std::uint8_t>(h >> (56u - 8u * i));
                counter[8u + i] = static_cast<std::uint8_t>(l >> (56u - 8u * i));
            }
            const Block ks = rounds(counter, key, t, false);
            const std::uint64_t end = std::min(b, (n + 1u) * 16u);
            for (std::uint64_t p = pos; p < end; ++p) {
                data[p] ^= ks[p % 16u];
            }
            pos = end;
        }
    }
}

// ---- keys and tables from the executable (vicerpf-core exe.rs) ---------------------------------

// Reads `len` bytes at `offset` of a file; throws Error when it cannot.
using Reader = std::function<Bytes(std::uint64_t offset, std::size_t len)>;

[[nodiscard]] inline Reader file_reader(const std::filesystem::path& path) {
    auto in = std::make_shared<std::ifstream>(path, std::ios::binary);
    if (!*in) {
        detail::fail("cannot open " + path.filename().string());
    }
    return [in, name = path.filename().string()](std::uint64_t offset, std::size_t len) {
        Bytes b(len);
        in->clear();
        in->seekg(static_cast<std::streamoff>(offset));
        if (!in->read(reinterpret_cast<char*>(b.data()), static_cast<std::streamsize>(len))) {
            detail::fail("cannot read 0x" + detail::hex64(offset) + "+" + std::to_string(len) + " of " + name);
        }
        return b;
    };
}

// The cipher keys, tables and TOC IVs of the executable, found by their shape in its
// `.rdata`: no address is fixed.
// - key records `{ u64 id << 32 | flags << 24, u64 blob VA, u64 length }`: AES blobs
//   (flags 2, 4340 bytes, magic kMagicDec or kMagicEnc);
// - the extension table: 19 pointers to short strings, the first "rpf";
// - the cipher tables: 16 consecutive 256-byte permutations (input tables), the
//   T-tables after them. The set that decrypts and the TOC IVs are settled on the first
//   archive opened; the set that encrypts on the first encrypted zlib entry read.
// Not thread-safe: one merge at a time.
class ExeKeys {
public:
    static constexpr std::uint64_t kBlobLen = 4340u;
    static constexpr std::size_t kExtTypes = 0x13u;

    [[nodiscard]] static ExeKeys load(const Reader& read) {
        using detail::rd32;
        using detail::rd64;
        ExeKeys x;
        const Bytes head = read(0u, 0x1000u);
        detail::ensure(head.size() == 0x1000u && head[0] == 'M' && head[1] == 'Z', "not a PE file");
        const std::size_t pe = rd32(head, 0x3Cu);
        detail::ensure(pe + 0x200u < head.size() && std::memcmp(head.data() + pe, "PE\0\0", 4u) == 0, "not a PE file");
        const std::size_t sections = detail::rd16(head, pe + 6u);
        const std::size_t opt = detail::rd16(head, pe + 20u);
        const std::uint64_t image_base = rd64(head, pe + 24u + 24u);
        bool found = false;
        for (std::size_t i = 0; i < sections; ++i) {
            const std::size_t s = pe + 24u + opt + i * 40u;
            detail::need(head, s, 40u);
            if (std::memcmp(head.data() + s, ".rdata", 6u) == 0) {
                const std::uint32_t vsize = rd32(head, s + 8u);
                const std::uint32_t va = rd32(head, s + 12u);
                const std::uint32_t rsize = rd32(head, s + 16u);
                const std::uint32_t raw = rd32(head, s + 20u);
                detail::ensure(rsize <= (1u << 30u), "implausible .rdata size");
                x.rdata_ = read(raw, rsize);
                x.rdata_.resize(std::max(rsize, vsize), 0u);
                x.va_ = image_base + va;
                found = true;
                break;
            }
        }
        detail::ensure(found, "no .rdata section");
        const Bytes& rd = x.rdata_;
        const auto at = [&x, &rd](std::uint64_t addr, std::size_t len) -> const std::uint8_t* {
            if (addr < x.va_) {
                return nullptr;
            }
            const std::uint64_t o = addr - x.va_;
            if (o > rd.size() || rd.size() - o < len) {
                return nullptr;
            }
            return rd.data() + o;
        };
        // key records
        for (std::size_t o = 0; o + 24u < rd.size(); o += 8u) {
            const std::uint64_t tag = rd64(rd, o);
            if ((tag & 0xFFFFFFu) != 0u || ((tag >> 24u) & 0xFFu) != 2u || rd64(rd, o + 16u) != kBlobLen) {
                continue;
            }
            const std::uint8_t* b = at(rd64(rd, o + 8u), kBlobLen);
            if (b == nullptr) {
                continue;
            }
            const View blob(b, kBlobLen);
            const std::uint32_t magic = rd32(blob, 0u);
            if (magic != kMagicDec && magic != kMagicEnc) {
                continue;
            }
            Key k;
            k.magic = magic;
            for (std::size_t w = 0; w < 60u; ++w) {
                k.rk[w] = rd32(blob, 4u + w * 4u);
            }
            for (std::size_t t = 0; t < 16u; ++t) {
                std::memcpy(k.fin[t].data(), b + 244u + t * 256u, 256u);
            }
            x.keys_[static_cast<std::uint32_t>(tag >> 32u)] = k;
        }
        detail::ensure(x.keys_.count(0x10000001u) != 0u, "no archive keys found (not the expected game program?)");
        // the extension table: entry types to extensions
        const auto short_string = [&at](std::uint64_t p, std::string& out) {
            const std::uint8_t* b = at(p, 8u);
            if (b == nullptr) {
                return false;
            }
            const std::size_t n = static_cast<std::size_t>(std::find(b, b + 8, 0u) - b);
            if (n < 2u || n > 6u) {
                return false;
            }
            out.assign(reinterpret_cast<const char*>(b), n);
            return true;
        };
        for (std::size_t o = 0; o + kExtTypes * 8u < rd.size() && x.exts_.empty(); o += 8u) {
            std::string first;
            if (!short_string(rd64(rd, o), first) || first != "rpf") {
                continue;
            }
            std::vector<std::string> exts(kExtTypes);
            bool all = true;
            for (std::size_t t = 0; t < kExtTypes && all; ++t) {
                all = short_string(rd64(rd, o + t * 8u), exts[t]);
            }
            if (all) {
                x.exts_ = std::move(exts);
            }
        }
        detail::ensure(!x.exts_.empty(), "no file type table found");
        // the input-table sets (16-byte aligned; key blobs' own tables are not)
        for (std::size_t o = 0; o + 0x1000u + 16u * 1024u <= rd.size();) {
            if (permutations(rd, o)) {
                x.sets_.push_back(o);
                o += 0x1000u;
            } else {
                o += 16u;
            }
        }
        detail::ensure(x.sets_.size() >= 2u, "no cipher tables found");
        return x;
    }

    [[nodiscard]] const Key& key(std::uint32_t id, std::uint32_t magic) const {
        const auto it = keys_.find(id);
        if (it == keys_.end()) {
            detail::fail("no key " + std::to_string(id) + " in the executable");
        }
        if (it->second.magic != magic) {
            detail::fail("key " + std::to_string(id) + " is of another kind");
        }
        return it->second;
    }

    // The extension of entry type `ty`; empty for types past the table (registered by
    // the title at run time).
    [[nodiscard]] std::string ext(std::uint8_t ty) const {
        return ty < exts_.size() ? exts_[ty] : std::string();
    }

    // The decrypting tables: settled by the first TOC decrypted (toc_iv), else the first set.
    [[nodiscard]] const TableSet& dec() {
        if (!dec_) {
            dec_ = std::make_unique<TableSet>(table_set(sets_[0]));
        }
        return *dec_;
    }

    // The encrypting tables: settled by settle_enc, else the set 0xA000 bytes after the
    // decrypting one.
    [[nodiscard]] const TableSet& enc() {
        if (!enc_) {
            const TableSet& d = dec();
            std::size_t di = 0u;
            for (std::size_t i = 0; i < sets_.size(); ++i) {
                if (table_set(sets_[i]).inb == d.inb) {
                    di = i;
                    break;
                }
            }
            std::size_t guess = sets_[(di + 1u) % sets_.size()];
            for (const std::size_t o : sets_) {
                if (o == sets_[di] + 0xA000u) {
                    guess = o;
                }
            }
            enc_ = std::make_unique<TableSet>(table_set(guess));
        }
        return *enc_;
    }

    // Settles the encrypting tables, unless done: the first set for which `works` holds.
    void settle_enc(const std::function<bool(const TableSet&)>& works) {
        if (enc_) {
            return;
        }
        for (const std::size_t o : sets_) {
            auto t = std::make_unique<TableSet>(table_set(o));
            if (works(*t)) {
                enc_ = std::move(t);
                return;
            }
        }
    }

    // The fixed IV of TOC cipher type `ty`, whose first encrypted block is `c0`: the 16
    // bytes of `.rdata` that turn it into the start of a chunk directory.
    [[nodiscard]] Block toc_iv(std::uint8_t ty, const Key& key, const Block& c0) {
        if (const auto it = ivs_.find(ty); it != ivs_.end()) {
            return it->second;
        }
        const auto plausible = [](const Block& p) {
            const unsigned id0 = p[0] | (p[1] << 8u);
            const unsigned id1 = p[8] | (p[9] << 8u);
            const std::uint32_t off1 = p[12] | (p[13] << 8u) | (p[14] << 16u) | (static_cast<std::uint32_t>(p[15]) << 24u);
            return id0 >= 1u && id0 <= 32u && id1 >= 1u && id1 <= 32u &&
                   std::all_of(p.begin() + 2, p.begin() + 8, [](std::uint8_t b) { return b == 0u; }) && p[10] == 0u &&
                   p[11] == 0u && off1 > 0u && off1 < 0x1000u && off1 % 8u == 0u;
        };
        std::vector<std::optional<std::size_t>> candidates;
        if (dec_) {
            candidates.emplace_back(std::nullopt);
        } else {
            for (const std::size_t o : sets_) {
                candidates.emplace_back(o);
            }
        }
        for (const auto& cand : candidates) {
            std::unique_ptr<TableSet> built = cand ? std::make_unique<TableSet>(table_set(*cand)) : nullptr;
            const TableSet& t = built ? *built : dec();
            Block d = c0;
            cbc_decrypt(t, key, Block{}, d);
            for (std::size_t o = 0; o + 16u < rdata_.size(); o += 16u) {
                Block p{};
                for (std::size_t i = 0; i < 16u; ++i) {
                    p[i] = static_cast<std::uint8_t>(d[i] ^ rdata_[o + i]);
                }
                if (plausible(p)) {
                    Block iv{};
                    std::memcpy(iv.data(), rdata_.data() + o, 16u);
                    if (built) {
                        dec_ = std::move(built);
                    }
                    ivs_[ty] = iv;
                    return iv;
                }
            }
        }
        detail::fail("no IV for TOC cipher type " + std::to_string(ty) + " in the executable");
    }

private:
    // Whether the 16 rows of 256 bytes at `o` are each a permutation of 0..=255.
    [[nodiscard]] static bool permutations(const Bytes& b, std::size_t o) {
        if (o + 16u * 256u > b.size()) {
            return false;
        }
        for (std::size_t r = 0; r < 16u; ++r) {
            std::array<bool, 256> seen{};
            for (std::size_t i = 0; i < 256u; ++i) {
                const std::uint8_t x = b[o + r * 256u + i];
                if (seen[x]) {
                    return false;
                }
                seen[x] = true;
            }
        }
        return true;
    }

    [[nodiscard]] TableSet table_set(std::size_t o) const {
        TableSet t;
        for (std::size_t i = 0; i < 16u; ++i) {
            std::memcpy(t.inb[i].data(), rdata_.data() + o + i * 256u, 256u);
            for (std::size_t j = 0; j < 256u; ++j) {
                t.t[i][j] = detail::rd32(rdata_, o + 0x1000u + i * 1024u + j * 4u);
            }
        }
        return t;
    }

    Bytes rdata_;
    std::uint64_t va_ = 0u;
    std::vector<std::size_t> sets_;
    std::unordered_map<std::uint32_t, Key> keys_;
    std::vector<std::string> exts_;
    std::unique_ptr<TableSet> dec_;
    std::unique_ptr<TableSet> enc_;
    std::map<std::uint8_t, Block> ivs_;
};

// ---- archives (vicerpf-core rpf.rs) --------------------------------------------------------

inline constexpr std::uint64_t kColCipher = 0x286030A358A789FBull;
inline constexpr std::uint64_t kColLoc = 0x33F70DFAF2C50989ull;
inline constexpr std::uint64_t kColLocRsc = 0xBA180AFB232D1B4Bull;
inline constexpr std::uint64_t kColLocAlt = 0x4EAA16DD829995BCull;
inline constexpr std::uint64_t kColName = 0x73BCB72DCE74F11Full;
inline constexpr std::uint64_t kColChunks = 0xE0C12D7A5D4884C5ull;

struct Cipher {
    std::uint32_t key = 0u;
    Block iv{};
    std::array<std::uint64_t, 4> stripes{};  // head, enc, skip, tail
};

struct Chunk {
    std::uint32_t stored = 0u;
    std::uint32_t pad = 0u;
    std::uint32_t size = 0u;
    std::uint8_t codec = 0u;
};

struct Entry {
    std::uint64_t name = 0u;
    std::optional<std::uint8_t> ty;  // index into the executable's extension table; 0 = nested archive
    std::uint64_t offset = 0u;
    std::uint64_t stored = 0u;
    std::uint64_t size = 0u;
    std::optional<Cipher> cipher;
    std::vector<Chunk> chunks;  // empty: stored as is
    // Resources: the location's first two words as stored (block sizes with the version
    // nibbles in their low bits), which a loose copy's RSC8 header repeats.
    std::optional<std::array<std::uint32_t, 2>> rsc;
};

struct Header {
    std::array<std::uint8_t, 0x40> raw{};

    [[nodiscard]] std::uint32_t u32(std::size_t o) const { return detail::rd32(raw, o); }
    [[nodiscard]] std::uint16_t u16(std::size_t o) const { return detail::rd16(raw, o); }
    [[nodiscard]] std::uint32_t toc_size() const { return u32(4u); }
    [[nodiscard]] std::uint32_t toc_end() const { return u32(8u); }
    [[nodiscard]] std::uint16_t chunk_dir_len() const { return u16(0x1Au); }
    [[nodiscard]] std::uint32_t chunk_data_len() const { return u32(0x1Cu); }
    [[nodiscard]] std::uint16_t columns() const { return u16(0x20u); }
    [[nodiscard]] std::uint16_t trailer_columns() const { return u16(0x22u); }
    [[nodiscard]] std::uint32_t entries() const { return u32(0x24u); }
    [[nodiscard]] std::uint8_t index_width() const { return raw[0x2Cu]; }
    [[nodiscard]] std::uint8_t crypt() const { return raw[0x2Eu]; }
    [[nodiscard]] std::uint32_t digest_len() const { return u32(0x30u); }
};

// One chunk descriptor, by the chunk table's format byte.
[[nodiscard]] inline Chunk chunk_desc(std::uint64_t d, std::uint8_t fmt) {
    const auto lo = static_cast<std::uint32_t>(d);
    const auto hi = static_cast<std::uint32_t>(d >> 32u);
    const auto top = static_cast<std::uint8_t>(d >> 56u);
    Chunk c;
    if (fmt == 2u) {
        const std::uint32_t pad = (hi >> 26u) & 0xFu;
        const std::uint32_t total = static_cast<std::uint32_t>(d >> 28u) & 0xFFFFFF0u;
        detail::ensure(total >= pad, "bad chunk descriptor");
        c = Chunk{total - pad, pad, (lo & 0xFFFFFFu) << 4u, static_cast<std::uint8_t>(top >> 6u)};
    } else if (fmt == 3u) {
        const std::uint32_t stored = 0x10000u - ((static_cast<std::uint32_t>(d >> 16u)) & 0xFFFFu);
        c = Chunk{stored, static_cast<std::uint32_t>(d >> 16u) & 0xFu, 0x10000u - (lo & 0xFFFFu),
                  static_cast<std::uint8_t>((top >> 4u) & 3u)};
    } else if (fmt == 4u) {
        const std::uint32_t pad = (hi >> 20u) & 0xFu;
        const std::uint32_t total = static_cast<std::uint32_t>(d >> 24u) & 0xFFFFFF0u;
        detail::ensure(total >= pad, "bad chunk descriptor");
        c = Chunk{total - pad, pad, lo & 0xFFFFFFFu, static_cast<std::uint8_t>(top & 3u)};
    } else {
        detail::fail("unknown chunk table format " + std::to_string(fmt));
    }
    return c;
}

namespace detail {

struct Sections {
    std::size_t desc, idx, data, tidx, tdata;
};

// Where the column descriptors, main indices, main values, trailer indices and trailer
// values start.
[[nodiscard]] inline Sections sections(const Header& h) {
    const std::size_t ncol = h.columns();
    const std::size_t ntr = h.trailer_columns();
    const std::size_t count = h.entries();
    const std::size_t w = h.index_width();
    ensure((w == 1u || w == 2u || w == 4u) && ntr <= ncol, "unexpected column layout");
    ensure((h.raw[0x2Du] & 1u) == 1u, "section alignment flag 0 is not supported");
    Sections s{};
    s.desc = align(0x40u + align(static_cast<std::size_t>(h.chunk_dir_len()) * 8u, 16u) + h.chunk_data_len(), 16u);
    s.idx = align(s.desc + ncol * 24u, w);
    s.data = align(s.idx + (ncol - ntr) * count * w, 8u);
    s.tidx = align(h.toc_end(), w);
    s.tdata = align(s.tidx + ntr * count * w, 8u);
    return s;
}

}  // namespace detail

// The entries of a decrypted TOC `buf`.
[[nodiscard]] inline std::vector<Entry> parse_toc(const Header& h, View buf) {
    using detail::rd16;
    using detail::rd32;
    using detail::rd64;
    const std::size_t ncol = h.columns();
    const std::size_t ntr = h.trailer_columns();
    const std::size_t count = h.entries();
    const std::size_t w = h.index_width();
    const detail::Sections s = detail::sections(h);
    const std::size_t nmain = ncol - ntr;
    detail::ensure(s.tdata <= buf.size() && s.data <= h.toc_end(), "TOC sections out of range");
    detail::ensure(count <= (1u << 24u), "implausible entry count");
    struct Col {
        std::uint64_t hash;
        std::uint32_t offset;
        std::uint16_t stride;
    };
    std::vector<Col> cols;
    for (std::size_t j = 0; j < ncol; ++j) {
        const std::size_t o = s.desc + j * 24u;
        cols.push_back(Col{rd64(buf, o), rd32(buf, o + 12u), rd16(buf, o + 16u)});
    }
    const auto find = [&cols](std::uint64_t hash) -> std::optional<std::size_t> {
        for (std::size_t j = 0; j < cols.size(); ++j) {
            if (cols[j].hash == hash) {
                return j;
            }
        }
        return std::nullopt;
    };
    const std::size_t null = w == 4u ? 0xFFFFFFFFu : (std::size_t{1} << (8u * w)) - 1u;
    // where entry e's value of column j lives, nullopt when absent
    const auto value = [&](std::size_t e, std::optional<std::size_t> jo) -> std::optional<std::size_t> {
        if (!jo) {
            return std::nullopt;
        }
        const std::size_t j = *jo;
        const bool main = j < nmain;
        const std::size_t ib = main ? s.idx : s.tidx;
        const std::size_t vb = main ? s.data : s.tdata;
        const std::size_t nc = main ? nmain : ntr;
        const std::size_t jj = main ? j : j - nmain;
        const std::size_t o = ib + (e * nc + jj) * w;
        const std::size_t i = w == 1u ? (detail::need(buf, o, 1u), buf[o]) : w == 2u ? rd16(buf, o) : rd32(buf, o);
        const std::size_t at = vb + cols[j].offset + i * cols[j].stride;
        if (i == null || at + cols[j].stride > buf.size()) {
            return std::nullopt;
        }
        return at;
    };
    const auto name = find(kColName);
    const auto cipher = find(kColCipher);
    const auto chunks = find(kColChunks);
    const auto loc = find(kColLoc);
    const auto rsc = find(kColLocRsc);
    const auto alt = find(kColLocAlt);
    std::vector<Entry> entries;
    entries.reserve(count);
    for (std::size_t e = 0; e < count; ++e) {
        Entry x;
        std::uint8_t ty = 0xFFu;
        if (const auto o = value(e, rsc)) {
            const std::uint32_t w0 = rd32(buf, *o);
            const std::uint32_t w1 = rd32(buf, *o + 4u);
            x.rsc = std::array<std::uint32_t, 2>{w0, w1};
            x.offset = static_cast<std::uint64_t>(rd32(buf, *o + 12u)) << 4u;
            x.stored = static_cast<std::uint64_t>(rd32(buf, *o + 8u)) << 4u;
            x.size = static_cast<std::uint64_t>(w1 & 0xFFFFFFF0u) + (w0 & 0x7FFFFFF0u);
            detail::need(buf, *o + 0x10u, 1u);
            ty = buf[*o + 0x10u];
        } else if (const auto o2 = value(e, loc)) {
            x.offset = (rd64(buf, *o2) & 0xFFFFFFFFFFull) << 4u;
            x.stored = (rd64(buf, *o2 + 8u) & 0xFFFFFFFFFFull) << 4u;
            x.size = rd64(buf, *o2 + 16u) & 0xFFFFFFFFFFFull;
            ty = buf[*o2 + 5u];
        } else if (const auto o3 = value(e, alt)) {
            x.offset = static_cast<std::uint64_t>(rd32(buf, *o3 + 4u)) << 4u;
            x.stored = static_cast<std::uint64_t>(rd32(buf, *o3)) << 4u;
            x.size = rd64(buf, *o3 + 8u) & 0xFFFFFFFFFFFFull;
            detail::need(buf, *o3 + 0xEu, 1u);
            ty = buf[*o3 + 0xEu];
        } else {
            detail::fail("entry " + std::to_string(e) + " has no location");
        }
        if (const auto o = value(e, cipher)) {
            const std::uint16_t alg = rd16(buf, *o + 4u);
            detail::ensure(alg == 0x11u, "file cipher alg is not known");
            Cipher c;
            c.key = rd32(buf, *o);
            detail::need(buf, *o + 6u, 16u);
            std::memcpy(c.iv.data(), buf.data() + *o + 6u, 16u);
            for (std::size_t i = 0; i < 4u; ++i) {
                c.stripes[i] = rd64(buf, *o + 0x18u + i * 8u);
            }
            x.cipher = c;
        }
        if (const auto o = value(e, chunks)) {
            const std::size_t rel = rd32(buf, *o);
            const std::size_t n = rd16(buf, *o + 4u);
            detail::need(buf, *o + 7u, 1u);
            const std::uint8_t fmt = buf[*o + 7u];
            const std::size_t t = *o + rel;
            detail::need(buf, t, n * 8u);
            for (std::size_t k = 0; k < n; ++k) {
                x.chunks.push_back(chunk_desc(rd64(buf, t + k * 8u), fmt));
            }
        }
        x.name = name ? (value(e, name) ? rd64(buf, *value(e, name)) : e) : e;
        if (ty != 0xFFu) {
            x.ty = ty;
        }
        entries.push_back(std::move(x));
    }
    return entries;
}

// Decrypts the TOC `buf` (header included) in place; a TOC in the clear needs no keys.
inline void decrypt_toc(ExeKeys* keys, const Header& h, std::span<std::uint8_t> buf) {
    using detail::align;
    const std::uint8_t crypt = h.crypt();
    if (crypt == 0u) {
        return;
    }
    detail::ensure(keys != nullptr, "an encrypted TOC and no executable to read its keys from");
    std::uint32_t key_id = 0u;
    if ((crypt >> 1u) == 4u) {
        key_id = 0x10000001u;
    } else if ((crypt >> 1u) == 1u) {
        key_id = 1u;
    } else {
        detail::fail("TOC cipher type " + std::to_string(crypt >> 1u) + " is not known");
    }
    detail::ensure((crypt & 1u) == 1u, "TOC cipher mode is not known");
    detail::ensure(buf.size() >= 0x50u, "TOC too short");
    const Key& k = keys->key(key_id, kMagicDec);
    Block c0{};
    std::memcpy(c0.data(), buf.data() + 0x40u, 16u);
    const Block iv = keys->toc_iv(static_cast<std::uint8_t>(crypt >> 1u), k, c0);
    const std::size_t a_end = 0x40u + align(static_cast<std::size_t>(h.chunk_dir_len()) * 8u, 16u);
    detail::ensure(a_end + h.chunk_data_len() >= h.digest_len(), "TOC spans out of range");
    const std::size_t ab_end = a_end + h.chunk_data_len() - h.digest_len();
    const std::size_t end = h.toc_end();
    detail::ensure(ab_end >= 0x40u && ab_end <= end && end <= buf.size() && (ab_end - 0x40u) % 16u == 0u,
                   "TOC spans out of range");
    cbc_decrypt(keys->dec(), k, iv, buf.subspan(0x40u, ab_end - 0x40u));
    // chunk 1 = { u32 key, u16 alg, iv[16] } for the rest of the TOC
    const std::size_t n = h.chunk_dir_len();
    for (std::size_t i = 0; i < n; ++i) {
        if (detail::rd16(buf, 0x40u + i * 8u) != 1u) {
            continue;
        }
        const std::size_t at = a_end + detail::rd32(buf, 0x40u + i * 8u + 4u);
        const std::uint32_t rest_key = detail::rd32(buf, at);
        Block rest_iv{};
        detail::need(buf, at + 6u, 16u);
        std::memcpy(rest_iv.data(), buf.data() + at + 6u, 16u);
        detail::ensure((end - ab_end) % 16u == 0u && (buf.size() - end) % 16u == 0u, "TOC rest is not whole blocks");
        const Key& rk = keys->key(rest_key, kMagicDec);
        cbc_decrypt(keys->dec(), rk, rest_iv, buf.subspan(ab_end, end - ab_end));
        // the trailer is a second stream with the same key and IV
        cbc_decrypt(keys->dec(), rk, rest_iv, buf.subspan(end));
        break;
    }
}

// An archive: a file, or a nested archive inside one (`base`, `len`).
class Archive {
public:
    [[nodiscard]] static Archive open(ExeKeys* keys, Reader src, std::uint64_t base, std::uint64_t len,
                                      std::string label) {
        Archive a;
        a.src_ = std::move(src);
        a.base_ = base;
        a.len_ = len;
        a.label_ = std::move(label);
        detail::ensure(len >= 0x40u, "archive too short");
        const Bytes raw = a.src_(base, 0x40u);
        if (std::memcmp(raw.data(), "9FPR", 4u) != 0) {
            detail::fail(a.label_ + " is not an RPF9 archive");
        }
        std::memcpy(a.header_.raw.data(), raw.data(), 0x40u);
        const std::size_t size = a.header_.toc_size();
        if (size < 0x40u || size >= (1u << 28u) || size > len) {
            detail::fail(a.label_ + ": implausible TOC size");
        }
        Bytes buf = a.src_(base, size);
        try {
            decrypt_toc(keys, a.header_, buf);
            a.entries_ = parse_toc(a.header_, buf);
        } catch (const Error& ex) {
            detail::fail(a.label_ + ": " + ex.what());
        }
        return a;
    }

    [[nodiscard]] const std::vector<Entry>& entries() const { return entries_; }
    [[nodiscard]] const std::string& label() const { return label_; }

    // Entry `name`: the one of type 11 first, else the first of that name (the builder's
    // `get`). nullptr when there is none.
    [[nodiscard]] const Entry* find(std::uint64_t name) const {
        const Entry* any = nullptr;
        for (const Entry& e : entries_) {
            if (e.name != name) {
                continue;
            }
            if (e.ty == std::optional<std::uint8_t>(std::uint8_t{11u})) {
                return &e;
            }
            if (any == nullptr) {
                any = &e;
            }
        }
        return any;
    }

    // The entry's bytes: decrypted and decompressed, at most `limit` bytes.
    [[nodiscard]] Bytes read(ExeKeys* keys, const Entry& e, std::size_t limit) const {
        try {
            return read_inner(keys, e, limit);
        } catch (const Error& ex) {
            detail::fail(label_ + "/" + detail::hex64(e.name) + ": " + ex.what());
        }
    }

    // A nested archive stored in `e`, opened in place.
    [[nodiscard]] Archive nested(ExeKeys* keys, const Entry& e) const {
        if (e.cipher || !e.chunks.empty()) {
            detail::fail(label_ + ": nested archive " + detail::hex64(e.name) + " is encrypted or compressed");
        }
        detail::ensure(e.offset <= len_ && e.stored <= len_ - e.offset, "nested archive past its parent");
        return open(keys, src_, base_ + e.offset, e.stored, label_ + "/" + detail::hex64(e.name));
    }

private:
    [[nodiscard]] Bytes read_inner(ExeKeys* keys, const Entry& e, std::size_t limit) const {
        detail::ensure(e.offset <= len_ && e.stored <= len_ - e.offset, "entry past the archive's end");
        detail::ensure(e.size <= limit && e.stored <= static_cast<std::uint64_t>(limit) + 0x10000u,
                       "entry larger than allowed");
        Bytes data = src_(base_ + e.offset, static_cast<std::size_t>(e.stored));
        // Some entries carry zero bytes ahead of their chunks: the chunks end the stored
        // data, and the cipher's stripes and counter start with them.
        std::size_t chunked = 0u;
        for (const Chunk& c : e.chunks) {
            chunked += static_cast<std::size_t>(c.stored) + c.pad;
        }
        detail::ensure(e.chunks.empty() || chunked <= data.size(), "chunks larger than the stored data");
        std::size_t pos = e.chunks.empty() ? 0u : data.size() - chunked;
        if (e.cipher) {
            detail::ensure(keys != nullptr, "an encrypted entry and no executable to read its keys from");
            const Cipher& c = *e.cipher;
            const Key& key = keys->key(c.key, kMagicEnc);
            if (!e.chunks.empty() && e.chunks.front().codec == 3u) {
                // the first encrypted zlib entry settles which tables encrypt
                const Chunk first = e.chunks.front();
                keys->settle_enc([&](const TableSet& t) {
                    Bytes d(data.begin() + static_cast<std::ptrdiff_t>(pos),
                            data.begin() + static_cast<std::ptrdiff_t>(pos + first.stored));
                    ctr_stripes(t, key, c.iv, d, c.stripes);
                    try {
                        Bytes probe;
                        inflate_zlib(d, probe, first.size);
                        return true;
                    } catch (const Error&) {
                        return false;
                    }
                });
            }
            ctr_stripes(keys->enc(), key, c.iv, std::span<std::uint8_t>(data).subspan(pos), c.stripes);
        }
        if (e.chunks.empty()) {
            if (e.size > e.stored) {
                // one raw deflate stream
                Bytes out;
                out.reserve(static_cast<std::size_t>(e.size));
                (void)inflate_raw(data, out, static_cast<std::size_t>(e.size));
                detail::ensure(out.size() == e.size, "deflate entry inflated to another size");
                return out;
            }
            data.resize(static_cast<std::size_t>(e.size));  // stored sizes are padded to 16
            return data;
        }
        Bytes out;
        out.reserve(static_cast<std::size_t>(e.size));
        for (const Chunk& c : e.chunks) {
            detail::need(data, pos, c.stored);
            const View piece(data.data() + pos, c.stored);
            if (c.codec == 0u) {
                const std::size_t n = std::min<std::size_t>(c.size, piece.size());
                detail::ensure(n <= limit - out.size(), "entry larger than allowed");
                out.insert(out.end(), piece.begin(), piece.begin() + static_cast<std::ptrdiff_t>(n));
            } else if (c.codec == 3u) {
                const std::size_t before = out.size();
                inflate_zlib(piece, out, std::min<std::size_t>(limit, before + c.size));
                detail::ensure(out.size() - before == c.size, "zlib chunk inflated to another size");
            } else {
                detail::fail("chunk codec " + std::to_string(c.codec) + " is not supported");
            }
            pos += static_cast<std::size_t>(c.stored) + c.pad;
        }
        return out;
    }

    Reader src_;
    std::uint64_t base_ = 0u;
    std::uint64_t len_ = 0u;
    std::string label_;
    Header header_;
    std::vector<Entry> entries_;
};

// The 16-byte header of a loose streamed resource from its location's two size words:
// `RSC8`, a version byte ((w0 & 0xF) << 4 | w1 & 0xF), 0x1F, two zero bytes, then w0 and
// w1 (vicerpf's `loose_header`).
[[nodiscard]] inline std::array<std::uint8_t, 16> loose_header(std::uint32_t w0, std::uint32_t w1) {
    std::array<std::uint8_t, 16> h{};
    std::memcpy(h.data(), "RSC8", 4u);
    h[4] = static_cast<std::uint8_t>(((w0 & 0xFu) << 4u) | (w1 & 0xFu));
    h[5] = 0x1Fu;
    for (std::size_t i = 0; i < 4u; ++i) {
        h[8u + i] = static_cast<std::uint8_t>(w0 >> (8u * i));
        h[12u + i] = static_cast<std::uint8_t>(w1 >> (8u * i));
    }
    return h;
}

// The entry as a loose file: a resource under its RSC8 header, else its bytes.
[[nodiscard]] inline Bytes loose(const Entry& e, Bytes data) {
    if (!e.rsc) {
        return data;
    }
    const auto h = loose_header((*e.rsc)[0], (*e.rsc)[1]);
    data.insert(data.begin(), h.begin(), h.end());
    return data;
}

// The title's archives in its folder, opened on demand: the keys come from
// `game_scarlett_master.exe` beside them, read once.
class Title {
public:
    static constexpr char kExeName[] = "game_scarlett_master.exe";

    explicit Title(std::filesystem::path root) : root_(std::move(root)) {}

    // Entry `entry` of `file` (nested archive `nested`, or the file itself when 0) as a
    // loose file (`loose`), at most `limit` bytes, and its extension (empty when its
    // type has none in the executable's table).
    [[nodiscard]] Bytes read(std::string_view file, std::uint64_t nested, std::uint64_t entry, std::size_t limit,
                             std::string& ext) {
        Archive& outer = archive(file);
        const Archive* ar = &outer;
        std::unique_ptr<Archive> inner;
        if (nested != 0u) {
            const auto key = std::string(file) + "/" + detail::hex64(nested);
            auto it = nested_.find(key);
            if (it == nested_.end()) {
                const Entry* n = outer.find(nested);
                if (n == nullptr) {
                    detail::fail(std::string(file) + ": no archive " + detail::hex64(nested));
                }
                it = nested_.emplace(key, std::make_unique<Archive>(outer.nested(&keys(), *n))).first;
            }
            ar = it->second.get();
        }
        const Entry* e = ar->find(entry);
        if (e == nullptr) {
            detail::fail(ar->label() + ": no entry " + detail::hex64(entry));
        }
        ext = e->ty ? keys().ext(*e->ty) : std::string();
        return loose(*e, ar->read(&keys(), *e, limit));
    }

private:
    ExeKeys& keys() {
        if (!keys_) {
            keys_ = std::make_unique<ExeKeys>(ExeKeys::load(file_reader(root_ / kExeName)));
        }
        return *keys_;
    }

    Archive& archive(std::string_view file) {
        const std::string name(file);
        auto it = archives_.find(name);
        if (it == archives_.end()) {
            const std::filesystem::path p = root_ / std::filesystem::path(std::u8string_view(
                                                        reinterpret_cast<const char8_t*>(name.data()), name.size()));
            std::error_code ec;
            const auto len = std::filesystem::file_size(p, ec);
            if (ec) {
                detail::fail("the title has no " + name);
            }
            it = archives_.emplace(name, std::make_unique<Archive>(Archive::open(&keys(), file_reader(p), 0u, len, name)))
                     .first;
        }
        return *it->second;
    }

    std::filesystem::path root_;
    std::unique_ptr<ExeKeys> keys_;
    std::map<std::string, std::unique_ptr<Archive>> archives_;
    std::map<std::string, std::unique_ptr<Archive>> nested_;
};

}  // namespace vise_vfs::rpf9
