// Tests for rpf9.hpp with synthetic fixtures only: no title data. The cipher tables
// and key blobs are built here from a standard AES-256 key schedule in the layout the
// reader expects, and checked against the FIPS-197 AES-256 example vector.
#include "rpf9.hpp"
#include "table_merge.hpp"

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <vector>

namespace rpf = vise_vfs::rpf9;
using rpf::Bytes;

namespace {

int g_passes = 0;
int g_failures = 0;

void check(bool cond, const char* msg) {
    if (cond) {
        ++g_passes;
    } else {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        ++g_failures;
    }
}

template <typename F>
bool throws(F&& f) {
    try {
        f();
    } catch (const rpf::Error&) {
        return true;
    }
    return false;
}

Bytes unhex(std::string_view s) {
    Bytes out;
    for (std::size_t i = 0; i + 1u < s.size(); i += 2u) {
        out.push_back(static_cast<std::uint8_t>(std::stoul(std::string(s.substr(i, 2u)), nullptr, 16)));
    }
    return out;
}

Bytes text(std::string_view s) {
    return Bytes(s.begin(), s.end());
}

void put16(Bytes& d, std::size_t at, std::uint16_t v) {
    if (d.size() < at + 2u) {
        d.resize(at + 2u, 0u);
    }
    d[at] = static_cast<std::uint8_t>(v);
    d[at + 1u] = static_cast<std::uint8_t>(v >> 8u);
}

void put32(Bytes& d, std::size_t at, std::uint32_t v) {
    if (d.size() < at + 4u) {
        d.resize(at + 4u, 0u);
    }
    for (std::size_t i = 0; i < 4u; ++i) {
        d[at + i] = static_cast<std::uint8_t>(v >> (8u * i));
    }
}

void put64(Bytes& d, std::size_t at, std::uint64_t v) {
    if (d.size() < at + 8u) {
        d.resize(at + 8u, 0u);
    }
    for (std::size_t i = 0; i < 8u; ++i) {
        d[at + i] = static_cast<std::uint8_t>(v >> (8u * i));
    }
}

std::size_t align(std::size_t x, std::size_t a) {
    return (x + a - 1u) / a * a;
}

// ---- inflate ----

// zlib 1.3.2 output for the texts below (Python: zlib.compress / compressobj).
constexpr std::string_view kStored = "7801011100eeff564953452073746f72656420626c6f636b340e0614";  // level 0
constexpr std::string_view kFixed = "78012bc9cc2b29562841228b32739189dcfc94d41c180500a23b11b0";  // Z_FIXED
constexpr std::string_view kDynamic =
    "78da95d2cb0a80201085e17d2f93e3a50b0cee7b8a0869116481d4fb67d2ea2c9259e92c3e919fe1e95aa3e76389ab0f4b9a95e2b60c1ccefd"
    "bc93cff377e3b4459ff2fc9edc16d8307a02df833715afc11378aa78037e006f2bde82d7e075c53bf0a3b05f07de08fbf5d84f09030ef08015"
    "061cf103242b48b8814e5690700349ff277c00d6070290";  // level 9

Bytes dynamic_text() {
    std::string s;
    for (int i = 0; i < 12; ++i) {
        char line[96];
        std::snprintf(line, sizeof(line), "<Item><name>car_%02d</name><colour>%d</colour><rim>r%d</rim></Item>\n", i,
                      (i * 7) % 13, (i * 3) % 5);
        s += line;
    }
    return text(s);
}

void test_inflate() {
    const auto z = [](std::string_view hex) {
        Bytes out;
        rpf::inflate_zlib(unhex(hex), out, 1u << 20u);
        return out;
    };
    check(z(kStored) == text("VISE stored block"), "zlib stored block");
    check(z(kFixed) == text("tints tints tints rims rims rims models models"), "zlib fixed Huffman block");
    check(z(kDynamic) == dynamic_text(), "zlib dynamic Huffman block");

    // The raw DEFLATE stream inside, and what follows it is left alone.
    Bytes zd = unhex(kDynamic);
    Bytes raw(zd.begin() + 2, zd.end() - 4);
    const std::size_t raw_len = raw.size();
    raw.insert(raw.end(), {0xAAu, 0xBBu, 0xCCu});
    Bytes out;
    check(rpf::inflate_raw(raw, out, 1u << 20u) == raw_len && out == dynamic_text(), "raw deflate, its length");

    Bytes bad = unhex(kDynamic);
    bad.back() ^= 1u;
    check(throws([&] { (void)z(std::string_view()); }), "empty zlib stream refused");
    check(throws([&] {
              Bytes o;
              rpf::inflate_zlib(bad, o, 1u << 20u);
          }),
          "zlib checksum mismatch refused");
    Bytes cut = unhex(kDynamic);
    cut.resize(cut.size() / 2u);
    check(throws([&] {
              Bytes o;
              rpf::inflate_zlib(cut, o, 1u << 20u);
          }),
          "cut-short stream refused");
    check(throws([&] {
              Bytes o;
              rpf::inflate_zlib(unhex(kDynamic), o, 100u);
          }),
          "output past the limit refused");
    // Every truncation and every single-byte change: an error or a result, never a crash.
    for (std::size_t n = 0; n < zd.size(); ++n) {
        Bytes t(zd.begin(), zd.begin() + static_cast<std::ptrdiff_t>(n));
        Bytes o;
        try {
            rpf::inflate_zlib(t, o, 1u << 20u);
        } catch (const rpf::Error&) {
        }
        Bytes f = zd;
        f[n] ^= 0x5Au;
        o.clear();
        try {
            rpf::inflate_zlib(f, o, 1u << 20u);
        } catch (const rpf::Error&) {
        }
    }
    check(true, "damaged streams do not crash");
}

// ---- a white-box-shaped AES-256 built from the standard cipher ----

std::uint8_t xt(std::uint8_t a) {
    return static_cast<std::uint8_t>((a << 1u) ^ ((a & 0x80u) != 0u ? 0x1Bu : 0u));
}

std::uint8_t gmul(std::uint8_t a, std::uint8_t b) {
    std::uint8_t r = 0u;
    while (b != 0u) {
        if ((b & 1u) != 0u) {
            r ^= a;
        }
        a = xt(a);
        b >>= 1u;
    }
    return r;
}

std::array<std::uint8_t, 256> sbox() {
    std::array<std::uint8_t, 256> s{};
    for (int x = 0; x < 256; ++x) {
        std::uint8_t inv = 0u;
        for (int y = 1; y < 256 && x != 0; ++y) {
            if (gmul(static_cast<std::uint8_t>(x), static_cast<std::uint8_t>(y)) == 1u) {
                inv = static_cast<std::uint8_t>(y);
                break;
            }
        }
        std::uint8_t v = inv;
        for (int k = 1; k < 5; ++k) {
            v ^= static_cast<std::uint8_t>((inv << k) | (inv >> (8 - k)));
        }
        s[static_cast<std::size_t>(x)] = static_cast<std::uint8_t>(v ^ 0x63u);
    }
    return s;
}

std::uint32_t word(std::uint8_t a, std::uint8_t b, std::uint8_t c, std::uint8_t d) {
    return (static_cast<std::uint32_t>(a) << 24u) | (static_cast<std::uint32_t>(b) << 16u) |
           (static_cast<std::uint32_t>(c) << 8u) | d;
}

std::uint8_t byte_of(std::uint32_t w, std::size_t r) {
    return static_cast<std::uint8_t>(w >> (24u - 8u * r));
}

std::uint32_t rotr(std::uint32_t v, unsigned n) {
    return n == 0u ? v : (v >> n) | (v << (32u - n));
}

struct WhiteBox {
    rpf::TableSet dec_tables, enc_tables;
    rpf::Key dec_key, enc_key;
};

// Tables and key blobs in the reader's layout that compute AES-256 with `key`.
WhiteBox whitebox(const std::array<std::uint8_t, 32>& key) {
    const auto s = sbox();
    std::array<std::uint8_t, 256> si{};
    for (std::size_t x = 0; x < 256u; ++x) {
        si[s[x]] = static_cast<std::uint8_t>(x);
    }
    std::array<std::uint32_t, 60> w{};
    std::uint8_t rcon = 1u;
    for (std::size_t i = 0; i < 60u; ++i) {
        if (i < 8u) {
            w[i] = word(key[4u * i], key[4u * i + 1u], key[4u * i + 2u], key[4u * i + 3u]);
            continue;
        }
        std::uint32_t t = w[i - 1u];
        if (i % 8u == 0u) {
            t = word(s[byte_of(t, 1)], s[byte_of(t, 2)], s[byte_of(t, 3)], s[byte_of(t, 0)]) ^
                (static_cast<std::uint32_t>(rcon) << 24u);
            rcon = xt(rcon);
        } else if (i % 8u == 4u) {
            t = word(s[byte_of(t, 0)], s[byte_of(t, 1)], s[byte_of(t, 2)], s[byte_of(t, 3)]);
        }
        w[i] = w[i - 8u] ^ t;
    }
    WhiteBox b;
    for (std::size_t i = 0; i < 16u; ++i) {
        for (std::size_t x = 0; x < 256u; ++x) {
            b.dec_tables.inb[i][x] = static_cast<std::uint8_t>(x);
            b.enc_tables.inb[i][x] = static_cast<std::uint8_t>(x);
        }
    }
    for (std::size_t c = 0; c < 4u; ++c) {
        for (std::size_t r = 0; r < 4u; ++r) {
            for (std::size_t x = 0; x < 256u; ++x) {
                const std::uint32_t te0 = word(gmul(s[x], 2), s[x], s[x], gmul(s[x], 3));
                const std::uint32_t td0 = word(gmul(si[x], 14), gmul(si[x], 9), gmul(si[x], 13), gmul(si[x], 11));
                b.enc_tables.t[(4u * c + 5u * r) % 16u][x] = rotr(te0, static_cast<unsigned>(8u * r));
                b.dec_tables.t[(4u * c + 13u * r) % 16u][x] = rotr(td0, static_cast<unsigned>(8u * r));
            }
        }
    }
    b.enc_key.magic = rpf::kMagicEnc;
    b.enc_key.rk = w;
    for (std::size_t i = 0; i < 16u; ++i) {
        for (std::size_t x = 0; x < 256u; ++x) {
            b.enc_key.fin[i][x] = static_cast<std::uint8_t>(s[x] ^ byte_of(w[56u + i / 4u], i % 4u));
            b.dec_key.fin[i][x] = static_cast<std::uint8_t>(si[x] ^ byte_of(w[i / 4u], i % 4u));
        }
    }
    // the equivalent inverse cipher: round keys reversed, InvMixColumns on the middle ones
    const auto imc = [](std::uint32_t v) {
        const std::uint8_t a[4] = {byte_of(v, 0), byte_of(v, 1), byte_of(v, 2), byte_of(v, 3)};
        std::uint8_t o[4];
        for (std::size_t r = 0; r < 4u; ++r) {
            o[r] = static_cast<std::uint8_t>(gmul(a[r], 14) ^ gmul(a[(r + 1u) % 4u], 11) ^ gmul(a[(r + 2u) % 4u], 13) ^
                                             gmul(a[(r + 3u) % 4u], 9));
        }
        return word(o[0], o[1], o[2], o[3]);
    };
    b.dec_key.magic = rpf::kMagicDec;
    for (std::size_t round = 0; round < 15u; ++round) {
        for (std::size_t c = 0; c < 4u; ++c) {
            const std::uint32_t v = w[4u * (14u - round) + c];
            b.dec_key.rk[4u * round + c] = (round == 0u || round == 14u) ? v : imc(v);
        }
    }
    return b;
}

std::array<std::uint8_t, 32> seq_key(std::uint8_t start) {
    std::array<std::uint8_t, 32> k{};
    for (std::size_t i = 0; i < 32u; ++i) {
        k[i] = static_cast<std::uint8_t>(start + i);
    }
    return k;
}

rpf::Block block_of(std::string_view hex) {
    const Bytes b = unhex(hex);
    rpf::Block out{};
    std::copy(b.begin(), b.end(), out.begin());
    return out;
}

void cbc_encrypt(const WhiteBox& wb, const rpf::Block& iv, std::span<std::uint8_t> data) {
    rpf::Block prev = iv;
    for (std::size_t at = 0; at + 16u <= data.size(); at += 16u) {
        rpf::Block p{};
        for (std::size_t i = 0; i < 16u; ++i) {
            p[i] = static_cast<std::uint8_t>(data[at + i] ^ prev[i]);
        }
        prev = rpf::rounds(p, wb.enc_key, wb.enc_tables, false);
        std::copy(prev.begin(), prev.end(), data.begin() + static_cast<std::ptrdiff_t>(at));
    }
}

void test_cipher() {
    // FIPS-197 appendix C.3 (AES-256).
    const WhiteBox wb = whitebox(seq_key(0u));
    const rpf::Block plain = block_of("00112233445566778899aabbccddeeff");
    const rpf::Block cipher = block_of("8ea2b7ca516745bfeafc49904b496089");
    check(rpf::rounds(plain, wb.enc_key, wb.enc_tables, false) == cipher, "encrypt tables compute AES-256 (FIPS-197)");
    check(rpf::rounds(cipher, wb.dec_key, wb.dec_tables, true) == plain, "decrypt tables invert it");

    // CBC decryption of what CBC encryption made.
    const rpf::Block iv = block_of("0f0e0d0c0b0a09080706050403020100");
    Bytes data(64u);
    for (std::size_t i = 0; i < data.size(); ++i) {
        data[i] = static_cast<std::uint8_t>(i * 37u + 1u);
    }
    Bytes c = data;
    cbc_encrypt(wb, iv, c);
    check(c != data, "CBC changes the data");
    rpf::cbc_decrypt(wb.dec_tables, wb.dec_key, iv, c);
    check(c == data, "CBC round trip");

    // Striped CTR: the keystream is AES of IV + block number, over the stripes only.
    Bytes big(0x3000u);
    for (std::size_t i = 0; i < big.size(); ++i) {
        big[i] = static_cast<std::uint8_t>(i ^ (i >> 8u));
    }
    const std::array<std::uint64_t, 4> st{0x400u, 0x400u, 0x1000u, 0x200u};
    const rpf::Block ctr_iv = block_of("ffffffffffffffffffffffffffffff00");  // the counter carries
    Bytes x = big;
    rpf::ctr_stripes(wb.enc_tables, wb.enc_key, ctr_iv, x, st);
    Bytes expect = big;
    for (const auto& [a, b] : rpf::stripes(big.size(), st[0], st[1], st[2], st[3])) {
        for (std::uint64_t p = a; p < b; ++p) {
            rpf::Block counter = ctr_iv;
            std::uint64_t add = p / 16u;
            for (int i = 15; i >= 0 && add != 0u; --i) {
                const std::uint64_t v = counter[static_cast<std::size_t>(i)] + (add & 0xFFu);
                counter[static_cast<std::size_t>(i)] = static_cast<std::uint8_t>(v);
                add = (add >> 8u) + (v >> 8u);
            }
            expect[p] ^= rpf::rounds(counter, wb.enc_key, wb.enc_tables, false)[p % 16u];
        }
    }
    check(x == expect, "striped CTR matches AES of the counter");
    rpf::ctr_stripes(wb.enc_tables, wb.enc_key, ctr_iv, x, st);
    check(x == big, "CTR twice gives the data back");

    using Spans = std::vector<std::pair<std::uint64_t, std::uint64_t>>;
    check(rpf::stripes(0x5000u, 0x400u, 0x400u, 0x1C00u, 0u) ==
              Spans{{0u, 0x400u}, {0x400u, 0x800u}, {0x2400u, 0x2800u}, {0x4400u, 0x4800u}},
          "stripes: head, then every period");
    check(rpf::stripes(0x1270u, 0u, 0x1000u, 0u, 0u) == Spans{{0u, 0x1000u}, {0x1000u, 0x1270u}},
          "stripes: all of it");
    check(rpf::stripes(0x100u, 0x400u, 0x400u, 0x1C00u, 0u) == Spans{{0u, 0x100u}}, "stripes: shorter than the head");
    check(rpf::stripes(0x40000u, 0x1000u, 0x1000u, 0x31000u, 0x1000u) ==
              Spans{{0u, 0x1000u}, {0x1000u, 0x2000u}, {0x33000u, 0x34000u}, {0x3F000u, 0x40000u}},
          "stripes: a tail");
}

// ---- chunk descriptors ----

std::uint64_t chunk_word(const rpf::Chunk& c, std::uint8_t fmt, std::uint64_t at) {
    const std::uint64_t stored = c.stored, pad = c.pad, size = c.size, codec = c.codec;
    const std::uint64_t total = stored + pad;
    if (fmt == 2u) {
        return codec << 62u | pad << 58u | (total >> 4u) << 32u | size >> 4u;
    }
    if (fmt == 3u) {
        return codec << 60u | (at >> 4u) << 32u | ((0x10000u - stored) & 0xFFFFu) << 16u | ((0x10000u - size) & 0xFFFFu);
    }
    return codec << 56u | pad << 52u | (total >> 4u) << 28u | size;
}

bool same(const rpf::Chunk& a, const rpf::Chunk& b) {
    return a.stored == b.stored && a.pad == b.pad && a.size == b.size && a.codec == b.codec;
}

void test_chunk_descriptors() {
    const rpf::Chunk f2{0x1234u, 0xCu, 0x20000u, 3u};
    check(same(rpf::chunk_desc(chunk_word(f2, 2u, 0u), 2u), f2), "format 2 descriptor");
    const rpf::Chunk f3{0x8003u, 0xDu, 0x10000u, 3u};
    check(same(rpf::chunk_desc(chunk_word(f3, 3u, 0x40u), 3u), f3), "format 3 descriptor");
    const rpf::Chunk f3s{0x10000u, 0u, 0x10000u, 0u};
    check(same(rpf::chunk_desc(chunk_word(f3s, 3u, 0u), 3u), f3s), "format 3 stored chunk of 64 KiB");
    const rpf::Chunk f4{0x2001u, 0xFu, 0x123456u, 3u};
    check(same(rpf::chunk_desc(chunk_word(f4, 4u, 0u), 4u), f4), "format 4 descriptor");
    check(throws([] { (void)rpf::chunk_desc(0u, 5u); }), "unknown format refused");
}

// ---- synthetic archives ----

constexpr std::uint64_t kNested = 0x1111111111111111ull;
constexpr std::uint64_t kCtr = 0x2222222222222222ull;
constexpr std::uint64_t kTwin = 0x3333333333333333ull;
constexpr std::uint64_t kResource = 0x4444444444444444ull;
constexpr std::uint64_t kDeflate = 0x5555555555555555ull;

struct Spec {
    std::uint64_t name = 0u;
    std::uint8_t ty = 0xFFu;
    Bytes stored;  // as stored in the archive
    std::uint64_t size = 0u;
    bool resource = false;
    std::uint32_t w0 = 0u, w1 = 0u;  // resource words
    std::uint8_t fmt = 0u;
    std::vector<rpf::Chunk> chunks;
    bool cipher = false;
    std::uint32_t key = 0u;
    rpf::Block iv{};
    std::array<std::uint64_t, 4> stripes{};
};

struct TocKeys {
    const WhiteBox* toc = nullptr;   // key 0x10000001, CBC over the first span
    const WhiteBox* rest = nullptr;  // chunk 1's key, CBC over the rest
    std::uint32_t rest_id = 0u;
    rpf::Block fixed_iv{};
    rpf::Block rest_iv{};
};

// An archive: header, TOC (columns name, location, resource location, cipher, chunks;
// one-byte indices), then the entries' stored bytes. `keys` set: the TOC encrypted as
// the title's are (crypt 9: key 0x10000001, the rest under chunk 1's key).
Bytes make_archive(const std::vector<Spec>& specs, const TocKeys* keys) {
    const std::uint64_t cols[5] = {rpf::kColName, rpf::kColLoc, rpf::kColLocRsc, rpf::kColCipher, rpf::kColChunks};
    const std::uint16_t strides[5] = {8u, 24u, 24u, 0x38u, 8u};
    const std::size_t ncol = 5u, count = specs.size();
    // chunk directory: { 1, 0, 0 } (key of the rest), { 2, 0, 24 } (8 bytes of anything)
    const std::size_t a_end = 0x40u + 16u;
    const std::size_t cdl = 32u;
    const std::size_t desc = align(a_end + cdl, 16u);
    const std::size_t idx = desc + ncol * 24u;
    const std::size_t data = align(idx + ncol * count, 8u);
    // values: each column's rows, then the chunk tables
    std::vector<std::vector<std::size_t>> row(ncol, std::vector<std::size_t>(count, 0xFFu));
    std::size_t offs[5];
    std::size_t at = 0u;
    for (std::size_t j = 0; j < ncol; ++j) {
        at = align(at, 8u);
        offs[j] = at;
        std::size_t r = 0u;
        for (std::size_t e = 0; e < count; ++e) {
            const Spec& s = specs[e];
            const bool has = j == 0u || (j == 1u && !s.resource) || (j == 2u && s.resource) || (j == 3u && s.cipher) ||
                             (j == 4u && !s.chunks.empty());
            if (has) {
                row[j][e] = r++;
                at += strides[j];
            }
        }
    }
    std::vector<std::size_t> table_at(count, 0u);
    for (std::size_t e = 0; e < count; ++e) {
        if (!specs[e].chunks.empty()) {
            at = align(at, 8u);
            table_at[e] = at;
            at += specs[e].chunks.size() * 8u;
        }
    }
    const std::size_t toc_end = align(data + at, 16u);
    Bytes t(toc_end, 0u);
    std::memcpy(t.data(), "9FPR", 4u);
    put32(t, 4u, static_cast<std::uint32_t>(toc_end));
    put32(t, 8u, static_cast<std::uint32_t>(toc_end));
    put16(t, 0x1Au, 2u);
    put32(t, 0x1Cu, static_cast<std::uint32_t>(cdl));
    put16(t, 0x20u, static_cast<std::uint16_t>(ncol));
    put32(t, 0x24u, static_cast<std::uint32_t>(count));
    t[0x2Cu] = 1u;
    t[0x2Du] = 1u;
    put16(t, 0x40u, 1u);
    put32(t, 0x44u, 0u);
    put16(t, 0x48u, 2u);
    put32(t, 0x4Cu, 24u);
    if (keys != nullptr) {
        t[0x2Eu] = 9u;
        put32(t, a_end, keys->rest_id);
        put16(t, a_end + 4u, 0x10u);
        std::copy(keys->rest_iv.begin(), keys->rest_iv.end(), t.begin() + static_cast<std::ptrdiff_t>(a_end + 6u));
    }
    for (std::size_t j = 0; j < ncol; ++j) {
        const std::size_t o = desc + j * 24u;
        put64(t, o, cols[j]);
        put32(t, o + 12u, static_cast<std::uint32_t>(offs[j]));
        put16(t, o + 16u, strides[j]);
    }
    // where the entries go: after the TOC, 16-aligned
    std::vector<std::uint64_t> where(count);
    std::uint64_t pos = align(toc_end, 0x100u);
    for (std::size_t e = 0; e < count; ++e) {
        where[e] = pos;
        pos = align(pos + specs[e].stored.size(), 16u);
    }
    for (std::size_t e = 0; e < count; ++e) {
        const Spec& s = specs[e];
        for (std::size_t j = 0; j < ncol; ++j) {
            t[idx + e * ncol + j] = static_cast<std::uint8_t>(row[j][e]);
        }
        const auto value = [&](std::size_t j) { return data + offs[j] + row[j][e] * strides[j]; };
        put64(t, value(0), s.name);
        const std::uint64_t stored16 = align(s.stored.size(), 16u) >> 4u;
        if (s.resource) {
            const std::size_t o = value(2);
            put32(t, o, s.w0);
            put32(t, o + 4u, s.w1);
            put32(t, o + 8u, static_cast<std::uint32_t>(stored16));
            put32(t, o + 12u, static_cast<std::uint32_t>(where[e] >> 4u));
            t[o + 0x10u] = s.ty;
        } else {
            const std::size_t o = value(1);
            put64(t, o, (where[e] >> 4u) | (static_cast<std::uint64_t>(s.ty) << 40u));
            put64(t, o + 8u, stored16);
            put64(t, o + 16u, s.size);
        }
        if (s.cipher) {
            const std::size_t o = value(3);
            put32(t, o, s.key);
            put16(t, o + 4u, 0x11u);
            std::copy(s.iv.begin(), s.iv.end(), t.begin() + static_cast<std::ptrdiff_t>(o + 6u));
            for (std::size_t i = 0; i < 4u; ++i) {
                put64(t, o + 0x18u + i * 8u, s.stripes[i]);
            }
        }
        if (!s.chunks.empty()) {
            const std::size_t o = value(4);
            const std::size_t tab = data + table_at[e];
            put32(t, o, static_cast<std::uint32_t>(tab - o));
            put16(t, o + 4u, static_cast<std::uint16_t>(s.chunks.size()));
            t[o + 6u] = 8u;
            t[o + 7u] = s.fmt;
            std::uint64_t c_at = 0u;
            for (std::size_t k = 0; k < s.chunks.size(); ++k) {
                put64(t, tab + k * 8u, chunk_word(s.chunks[k], s.fmt, c_at));
                c_at += s.chunks[k].stored + s.chunks[k].pad;
            }
        }
    }
    if (keys != nullptr) {
        const std::span<std::uint8_t> all(t);
        cbc_encrypt(*keys->toc, keys->fixed_iv, all.subspan(0x40u, a_end + cdl - 0x40u));
        cbc_encrypt(*keys->rest, keys->rest_iv, all.subspan(a_end + cdl, toc_end - (a_end + cdl)));
    }
    Bytes out = t;
    out.resize(pos, 0u);
    for (std::size_t e = 0; e < count; ++e) {
        std::copy(specs[e].stored.begin(), specs[e].stored.end(), out.begin() + static_cast<std::ptrdiff_t>(where[e]));
    }
    return out;
}

Bytes pad16(Bytes b) {
    b.resize(align(b.size(), 16u), 0u);
    return b;
}

// A PE with one .rdata section holding two table sets (decrypting, then encrypting),
// three key blobs and their records, the extension table and the TOC IV.
Bytes make_exe(const WhiteBox& toc, const WhiteBox& rest, const WhiteBox& file, const rpf::Block& toc_iv) {
    constexpr std::uint64_t kImageBase = 0x140000000ull;
    constexpr std::uint32_t kVa = 0x1000u;
    Bytes rd(0xD800u, 0u);
    const auto put_set = [&rd](std::size_t o, const rpf::TableSet& ts) {
        for (std::size_t i = 0; i < 16u; ++i) {
            std::copy(ts.inb[i].begin(), ts.inb[i].end(), rd.begin() + static_cast<std::ptrdiff_t>(o + i * 256u));
            for (std::size_t j = 0; j < 256u; ++j) {
                put32(rd, o + 0x1000u + i * 1024u + j * 4u, ts.t[i][j]);
            }
        }
    };
    put_set(0x0000u, toc.dec_tables);
    put_set(0x5000u, toc.enc_tables);
    const auto put_blob = [&rd](std::size_t o, const rpf::Key& k) {
        put32(rd, o, k.magic);
        for (std::size_t w = 0; w < 60u; ++w) {
            put32(rd, o + 4u + w * 4u, k.rk[w]);
        }
        for (std::size_t i = 0; i < 16u; ++i) {
            std::copy(k.fin[i].begin(), k.fin[i].end(), rd.begin() + static_cast<std::ptrdiff_t>(o + 244u + i * 256u));
        }
    };
    const std::pair<std::uint32_t, const rpf::Key*> keys[3] = {
        {0x10000001u, &toc.dec_key}, {0x10000002u, &rest.dec_key}, {0x20u, &file.enc_key}};
    for (std::size_t i = 0; i < 3u; ++i) {
        const std::size_t blob = 0xA000u + i * 0x1100u;
        put_blob(blob, *keys[i].second);
        const std::size_t rec = 0xD300u + i * 24u;
        put64(rd, rec, (static_cast<std::uint64_t>(keys[i].first) << 32u) | (2ull << 24u));
        put64(rd, rec + 8u, kImageBase + kVa + blob);
        put64(rd, rec + 16u, 4340u);
    }
    for (std::size_t t = 0; t < 19u; ++t) {
        const std::size_t str = 0xD500u + t * 8u;
        char name[8] = {};
        if (t == 0u) {
            std::memcpy(name, "rpf", 3u);
        } else if (t == 11u) {
            std::memcpy(name, "zmt", 3u);
        } else {
            std::snprintf(name, sizeof(name), "x%02zu", t);
        }
        std::memcpy(rd.data() + str, name, 8u);
        put64(rd, 0xD400u + t * 8u, kImageBase + kVa + str);
    }
    std::copy(toc_iv.begin(), toc_iv.end(), rd.begin() + 0xD700);
    Bytes pe(0x1000u, 0u);
    pe[0] = 'M';
    pe[1] = 'Z';
    put32(pe, 0x3Cu, 0x80u);
    std::memcpy(pe.data() + 0x80u, "PE\0\0", 4u);
    put16(pe, 0x86u, 1u);
    put16(pe, 0x94u, 0xF0u);
    put64(pe, 0x80u + 24u + 24u, kImageBase);
    const std::size_t sec = 0x80u + 24u + 0xF0u;
    std::memcpy(pe.data() + sec, ".rdata", 6u);
    put32(pe, sec + 8u, static_cast<std::uint32_t>(rd.size()));
    put32(pe, sec + 12u, kVa);
    put32(pe, sec + 16u, static_cast<std::uint32_t>(rd.size()));
    put32(pe, sec + 20u, 0x1000u);
    pe.insert(pe.end(), rd.begin(), rd.end());
    return pe;
}

void write_file(const std::filesystem::path& path, const Bytes& body) {
    std::filesystem::create_directories(path.parent_path());
    std::ofstream out(path, std::ios::binary | std::ios::trunc);
    out.write(reinterpret_cast<const char*>(body.data()), static_cast<std::streamsize>(body.size()));
}

void test_title() {
    const WhiteBox toc = whitebox(seq_key(0x10u));
    const WhiteBox rest = whitebox(seq_key(0x50u));
    const WhiteBox file = whitebox(seq_key(0x90u));
    const rpf::Block fixed_iv = block_of("a1b2c3d4e5f60718293a4b5c6d7e8f90");
    const rpf::Block rest_iv = block_of("0102030405060708090a0b0c0d0e0f10");

    // The inner archive (TOC in the clear): a resource of two chunks, a raw deflate entry.
    const Bytes virt_block = text("virtual block of 32 bytes ------");
    const Bytes phys_block = text("physical 16 b --");
    const Bytes z_tints = unhex(kFixed);
    Spec res;
    res.name = kResource;
    res.ty = 11u;
    res.resource = true;
    res.w0 = 32u | 0x5u;  // virtual 32 bytes, version nibble 5
    res.w1 = 16u | 0x3u;  // physical 16 bytes, version nibble 3
    res.fmt = 2u;
    Bytes z_virt;  // zlib of the virtual block: stored (level 0) form, built here
    z_virt = {0x78u, 0x01u, 0x01u, 32u, 0u, 0xDFu, 0xFFu};
    z_virt.insert(z_virt.end(), virt_block.begin(), virt_block.end());
    const std::uint32_t ad = rpf::adler32(virt_block);
    z_virt.insert(z_virt.end(), {static_cast<std::uint8_t>(ad >> 24u), static_cast<std::uint8_t>(ad >> 16u),
                                 static_cast<std::uint8_t>(ad >> 8u), static_cast<std::uint8_t>(ad)});
    res.chunks = {rpf::Chunk{static_cast<std::uint32_t>(z_virt.size()),
                             static_cast<std::uint32_t>(align(z_virt.size(), 16u) - z_virt.size()), 32u, 3u},
                  rpf::Chunk{16u, 0u, 16u, 0u}};
    res.stored = Bytes(16u, 0u);  // the 16 zero bytes ahead of a resource's chunks
    const Bytes zv = pad16(z_virt);
    res.stored.insert(res.stored.end(), zv.begin(), zv.end());
    res.stored.insert(res.stored.end(), phys_block.begin(), phys_block.end());
    Spec defl;
    defl.name = kDeflate;
    defl.ty = 11u;
    const Bytes zd = unhex(kDynamic);
    defl.stored = pad16(Bytes(zd.begin() + 2, zd.end() - 4));
    defl.size = dynamic_text().size();
    const Bytes inner = make_archive({res, defl}, nullptr);

    // The outer archive (encrypted TOC): the nested one, a CTR-encrypted zlib entry, and
    // two entries of one name (types 5 and 11).
    Spec nested;
    nested.name = kNested;
    nested.ty = 0u;
    nested.stored = inner;
    nested.size = inner.size();
    Spec ctr;
    ctr.name = kCtr;
    ctr.ty = 11u;
    ctr.fmt = 3u;
    ctr.chunks = {rpf::Chunk{static_cast<std::uint32_t>(z_tints.size()),
                             static_cast<std::uint32_t>(align(z_tints.size(), 16u) - z_tints.size()),
                             static_cast<std::uint32_t>(text("tints tints tints rims rims rims models models").size()), 3u}};
    ctr.cipher = true;
    ctr.key = 0x20u;
    ctr.iv = block_of("00000000000000000000000000000ff0");
    ctr.stripes = {0x10u, 0x8u, 0x8u, 0u};
    ctr.stored = pad16(z_tints);
    ctr.size = ctr.chunks[0].size;
    rpf::ctr_stripes(file.enc_tables, file.enc_key, ctr.iv, ctr.stored, ctr.stripes);
    Spec twin5;
    twin5.name = kTwin;
    twin5.ty = 5u;
    twin5.stored = pad16(text("type five"));
    twin5.size = 9u;
    Spec twin11 = twin5;
    twin11.ty = 11u;
    twin11.stored = pad16(text("type eleven"));
    twin11.size = 11u;
    TocKeys tk{&toc, &rest, 0x10000002u, fixed_iv, rest_iv};
    const Bytes outer = make_archive({twin5, nested, ctr, twin11}, &tk);

    const std::filesystem::path root =
        std::filesystem::temp_directory_path() / "vise-vfs-rpf9-fixtures" / "title";
    std::error_code ec;
    std::filesystem::remove_all(root, ec);
    write_file(root / rpf::Title::kExeName, make_exe(toc, rest, file, fixed_iv));
    write_file(root / "outer.rpf", outer);
    write_file(root / "sub" / "plain.rpf", inner);

    // Keys and tables found by their shape.
    const rpf::ExeKeys keys = rpf::ExeKeys::load(rpf::file_reader(root / rpf::Title::kExeName));
    check(keys.ext(11u) == "zmt" && keys.ext(0u) == "rpf" && keys.ext(200u).empty(), "extension table found");
    check(keys.key(0x20u, rpf::kMagicEnc).rk == file.enc_key.rk, "key blob found by its record");
    check(throws([&] { (void)keys.key(0x20u, rpf::kMagicDec); }), "a key of the other kind refused");
    check(throws([&] { (void)keys.key(0x99u, rpf::kMagicDec); }), "a missing key refused");

    // Parse the plain TOC alone.
    const auto entries = [&] {
        rpf::Header h;
        std::memcpy(h.raw.data(), inner.data(), 0x40u);
        return rpf::parse_toc(h, rpf::View(inner.data(), h.toc_size()));
    }();
    check(entries.size() == 2u && entries[0].name == kResource && entries[0].rsc &&
              (*entries[0].rsc)[0] == res.w0 && entries[0].size == 48u && entries[0].chunks.size() == 2u &&
              entries[1].name == kDeflate && !entries[1].rsc && entries[1].size == dynamic_text().size(),
          "plain TOC parsed: names, locations, chunk tables");

    rpf::Title title(root);
    std::string ext;
    const Bytes got_ctr = title.read("outer.rpf", 0u, kCtr, 1u << 20u, ext);
    check(got_ctr == text("tints tints tints rims rims rims models models") && ext == "zmt",
          "encrypted TOC, CTR-encrypted zlib entry");
    check(title.read("outer.rpf", 0u, kTwin, 1u << 20u, ext) == text("type eleven"), "type 11 first among one name");
    const Bytes got_res = title.read("outer.rpf", kNested, kResource, 1u << 20u, ext);
    Bytes want_res = text("RSC8");
    want_res.resize(16u, 0u);
    want_res[4] = 0x53u;
    want_res[5] = 0x1Fu;
    put32(want_res, 8u, res.w0);
    put32(want_res, 12u, res.w1);
    want_res.insert(want_res.end(), virt_block.begin(), virt_block.end());
    want_res.insert(want_res.end(), phys_block.begin(), phys_block.end());
    check(got_res == want_res, "nested archive: a resource as a loose RSC8 file");
    check(title.read("outer.rpf", kNested, kDeflate, 1u << 20u, ext) == dynamic_text(), "raw deflate entry");
    check(title.read("sub/plain.rpf", 0u, kDeflate, 1u << 20u, ext) == dynamic_text(), "archive in a subfolder");
    check(throws([&] { (void)title.read("outer.rpf", 0u, 0x77u, 1u << 20u, ext); }), "a missing entry refused");
    check(throws([&] { (void)title.read("outer.rpf", 0x77u, kCtr, 1u << 20u, ext); }), "a missing nested archive");
    check(throws([&] { (void)title.read("none.rpf", 0u, kCtr, 1u << 20u, ext); }), "a missing archive refused");
    check(throws([&] { (void)title.read("outer.rpf", kNested, kDeflate, 100u, ext); }), "an entry past the limit");

    // The stock reader the merge uses.
    namespace tmg = vise_vfs::table_merge;
    const tmg::StockReader reader = tmg::title_reader(title, 1u << 20u);
    Bytes loose;
    std::string why;
    check(reader(tmg::StockRef{"outer.rpf", kNested, kResource}, loose, ext, why) && loose == want_res &&
              ext == "zmt",
          "stock reader gives the loose form and the extension");
    check(!reader(tmg::StockRef{"outer.rpf", 0u, 0x77u}, loose, ext, why) && why.find("no entry") != std::string::npos,
          "stock reader says why it cannot");

    // A title folder with no executable: archives in the clear still open, encrypted ones not.
    const std::filesystem::path bare = root.parent_path() / "bare";
    std::filesystem::remove_all(bare, ec);
    write_file(bare / "plain.rpf", inner);
    write_file(bare / "outer.rpf", outer);
    rpf::Title no_exe(bare);
    check(throws([&] { (void)no_exe.read("outer.rpf", 0u, kCtr, 1u << 20u, ext); }), "no executable, no keys");

    // Damaged TOCs: errors, never crashes.
    const std::uint32_t inner_toc = rpf::detail::rd32(inner, 4u);
    for (std::size_t n = 0x40u; n < inner_toc; ++n) {
        Bytes cut(inner.begin(), inner.begin() + static_cast<std::ptrdiff_t>(inner_toc));
        cut[n] ^= 0xA5u;
        rpf::Header h;
        std::memcpy(h.raw.data(), cut.data(), 0x40u);
        try {
            (void)rpf::parse_toc(h, rpf::View(cut.data(), n));
            (void)rpf::parse_toc(h, cut);
        } catch (const rpf::Error&) {
        }
    }
    for (std::size_t n = 0; n < 0x40u; ++n) {
        Bytes bad = inner;
        bad[n] ^= 0xFFu;
        try {
            (void)rpf::Archive::open(nullptr, [&bad](std::uint64_t o, std::size_t l) {
                if (o > bad.size() || bad.size() - o < l) {
                    throw rpf::Error("short");
                }
                return Bytes(bad.begin() + static_cast<std::ptrdiff_t>(o),
                             bad.begin() + static_cast<std::ptrdiff_t>(o + l));
            }, 0u, bad.size(), "bad");
        } catch (const rpf::Error&) {
        }
    }
    check(true, "damaged TOCs do not crash");
    std::filesystem::remove_all(root.parent_path(), ec);
}

}  // namespace

int main() {
    test_inflate();
    test_cipher();
    test_chunk_descriptors();
    test_title();
    std::printf("vise_vfs_rpf9_tests: %d passed, %d failed\n", g_passes, g_failures);
    return g_failures == 0 ? 0 : 1;
}
