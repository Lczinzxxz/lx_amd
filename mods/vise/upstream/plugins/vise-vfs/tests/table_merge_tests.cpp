#include "stream_index.hpp"
#include "table_merge.hpp"

#include <algorithm>
#include <csignal>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <map>
#include <string>
#include <string_view>
#include <vector>

#ifndef _WIN32
#include <sys/resource.h>
#endif

namespace tmg = vise_vfs::table_merge;
using tmg::Bytes;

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
    } catch (const tmg::MergeError&) {
        return true;
    }
    return false;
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

void put16(Bytes& d, std::size_t at, std::uint16_t v) {
    if (d.size() < at + 2u) {
        d.resize(at + 2u, 0u);
    }
    d[at] = static_cast<std::uint8_t>(v);
    d[at + 1u] = static_cast<std::uint8_t>(v >> 8u);
}

std::uint32_t get32(const Bytes& d, std::size_t at) {
    std::uint32_t v = 0u;
    for (std::size_t i = 0; i < 4u; ++i) {
        v |= static_cast<std::uint32_t>(d[at + i]) << (8u * i);
    }
    return v;
}

std::uint64_t get64(const Bytes& d, std::size_t at) {
    std::uint64_t v = 0u;
    for (std::size_t i = 0; i < 8u; ++i) {
        v |= static_cast<std::uint64_t>(d[at + i]) << (8u * i);
    }
    return v;
}

std::uint16_t get16(const Bytes& d, std::size_t at) {
    return static_cast<std::uint16_t>(d[at] | (d[at + 1u] << 8u));
}

std::uint32_t get_be32(const Bytes& d, std::size_t at) {
    return (static_cast<std::uint32_t>(d[at]) << 24u) | (static_cast<std::uint32_t>(d[at + 1u]) << 16u) |
           (static_cast<std::uint32_t>(d[at + 2u]) << 8u) | static_cast<std::uint32_t>(d[at + 3u]);
}

Bytes text(std::string_view s) {
    return Bytes(s.begin(), s.end());
}

constexpr std::uint64_t B = tmg::reg::B;

// ---- S21DIFF1 ----

Bytes make_diff(const Bytes& stock, const std::vector<std::pair<std::uint32_t, Bytes>>& changes) {
    Bytes d = text("S21DIFF1");
    put64(d, 8u, stock.size());
    put64(d, 16u, tmg::fnv1a64(stock));
    put32(d, 24u, static_cast<std::uint32_t>(changes.size()));
    put32(d, 28u, 0u);
    for (const auto& [o, bytes] : changes) {
        const std::size_t at = d.size();
        put32(d, at, o);
        put32(d, at + 4u, static_cast<std::uint32_t>(bytes.size()));
        d.insert(d.end(), bytes.begin(), bytes.end());
    }
    return d;
}

void test_fnv_and_diff() {
    check(tmg::fnv1a64(Bytes{}) == 0xcbf29ce484222325ull, "fnv1a64 of nothing");
    check(tmg::fnv1a64(text("a")) == 0xaf63dc4c8601ec8cull, "fnv1a64 of a");
    const Bytes stock = text("0123456789abcdef");
    const Bytes d = make_diff(stock, {{2u, text("XY")}, {10u, text("Z")}});
    const Bytes out = tmg::diff_apply(d, stock);
    check(std::string(out.begin(), out.end()) == "01XY456789Zbcdef", "diff_apply copies the changes");

    Bytes other = stock;
    other[0] = '9';
    check(throws([&] { (void)tmg::diff_apply(d, other); }), "a diff against another entry is refused");
    Bytes shorter(stock.begin(), stock.end() - 1);
    check(throws([&] { (void)tmg::diff_apply(d, shorter); }), "a diff against another size is refused");
    const Bytes outside = make_diff(stock, {{15u, text("XY")}});
    check(throws([&] { (void)tmg::diff_apply(outside, stock); }), "a change past the end is refused");
    Bytes trailing = d;
    trailing.push_back(0u);
    check(throws([&] { (void)tmg::diff_apply(trailing, stock); }), "a diff of the wrong length is refused");
    check(throws([&] { (void)tmg::diff_apply(text("S21DIFF"), stock); }), "a cut-short diff is refused");

    // Two diffs on one entry: each checked against the stock bytes, the later one wins.
    const Bytes d2 = make_diff(stock, {{3u, text("QQ")}});
    Bytes cur = stock;
    tmg::diff_check(d, stock);
    tmg::diff_overlay(d, cur);
    tmg::diff_check(d2, stock);
    tmg::diff_overlay(d2, cur);
    check(std::string(cur.begin(), cur.end()) == "01XQQ56789Zbcdef", "layered diffs, later wins");
}

// ---- the register ----

constexpr std::uint32_t kRecType = 0x1234u;
constexpr std::uint32_t kDataType = 0x10u;

// A 64 KiB register: root (ROOT, 0x40), record list (7), two records (0x1234, 16 bytes,
// a pointer at +8), a data block (0x10); the block table in the hole after them; the
// schemas (ROOT: an array at +0x28; 0x1234: a pointer at +8) as the closing tables.
Bytes make_register() {
    Bytes d(65536u, 0u);
    put64(d, 8u, B + 0x60u);     // root head
    put64(d, 0x28u, B + 0x200u); // schemas
    put64(d, 0x38u, B + 0xE0u);  // block table
    put16(d, 0x48u, 2u);
    put16(d, 0x4cu, 4u);
    // root: two records, list in block 2
    put32(d, 0x60u + 0x28u, 2u);
    put32(d, 0x60u + 0x2cu, 2u);
    put64(d, 0x60u + 0x30u, 2u);
    // record list
    put64(d, 0xA0u, 3u);
    put64(d, 0xA8u, 3u | (16ull << 20u));
    // records: pointer to the data block
    put64(d, 0xB0u + 8u, 4u);
    put64(d, 0xC0u + 8u, 4u);
    std::memcpy(d.data() + 0xD0u, "STOCKDATA-------", 16u);
    // block table
    const std::uint32_t types[4] = {tmg::reg::ROOT, 7u, kRecType, kDataType};
    const std::uint32_t sizes[4] = {0x40u, 16u, 32u, 16u};
    const std::uint32_t addrs[4] = {0x60u, 0xA0u, 0xB0u, 0xD0u};
    for (std::size_t k = 0; k < 4u; ++k) {
        put32(d, 0xE0u + 16u * k, types[k]);
        put32(d, 0xE0u + 16u * k + 4u, sizes[k]);
        put64(d, 0xE0u + 16u * k + 8u, B + addrs[k]);
    }
    // schemas and their fields
    put32(d, 0x200u, tmg::reg::ROOT);
    put64(d, 0x210u, B + 0x240u);
    put32(d, 0x218u, 0x40u);
    put32(d, 0x21Cu, 1u << 16u);
    put32(d, 0x220u, kRecType);
    put64(d, 0x230u, B + 0x250u);
    put32(d, 0x238u, 16u);
    put32(d, 0x23Cu, 1u << 16u);
    put32(d, 0x240u, 0x1111u);
    put32(d, 0x244u, 0x28u);
    put32(d, 0x248u, 0x5cu);
    put32(d, 0x250u, 0x2222u);
    put32(d, 0x254u, 8u);
    put32(d, 0x258u, 7u);
    return d;
}

// One record (0x1234) whose pointer goes to the fragment's own data block (0x10).
Bytes make_fragment(std::string_view data16) {
    Bytes f = text("S21REG01");
    put32(f, 8u, 2u);   // types
    put32(f, 12u, 1u);  // records
    put32(f, 16u, 1u);  // fixups
    put32(f, 20u, 0u);
    put32(f, 24u, kRecType);
    put32(f, 28u, 16u);
    Bytes rec(16u, 0u);
    put64(rec, 8u, 2u);  // fragment block 2
    f.insert(f.end(), rec.begin(), rec.end());
    const std::size_t at = f.size();
    put32(f, at, kDataType);
    put32(f, at + 4u, 16u);
    f.insert(f.end(), data16.begin(), data16.end());
    const std::size_t r = f.size();
    put32(f, r, 0u);  // record: type block 0, offset 0
    put32(f, r + 4u, 0u);
    put32(f, r + 8u, 0u);  // fixup: block 0, offset 8
    put32(f, r + 12u, 8u);
    return f;
}

std::size_t loc(const Bytes& d, std::uint64_t v) {
    const auto r = tmg::reg::rows(d);
    return static_cast<std::size_t>(r[(v & 0xfffffu) - 1u].addr - B + (v >> 20u));
}

void test_register_merge() {
    const Bytes reg = make_register();
    check(tmg::reg::count(reg) == 2u, "stock register has two records");
    const auto frag = tmg::reg::fragment(make_fragment("CAR1DATA--------"));
    check(frag.types.size() == 2u && frag.recs.size() == 1u && frag.fix.size() == 1u, "fragment parses");

    Bytes merged;
    try {
        merged = tmg::reg::merge(reg, {make_fragment("CAR1DATA--------"), make_fragment("CAR2DATA--------")});
    } catch (const std::exception& ex) {
        std::fprintf(stderr, "  merge: %s\n", ex.what());
    }
    check(merged.size() == 65536u, "merged register keeps its 64 KiB size");
    if (merged.size() != 65536u) {
        return;
    }
    check(tmg::reg::count(merged) == 4u, "merged register has four records");
    const auto rows = tmg::reg::rows(merged);
    check(rows.size() == 4u, "one block per type");
    check(rows[0].type == tmg::reg::ROOT && rows[1].type == 7u && rows[2].type == kRecType &&
              rows[3].type == kDataType,
          "blocks keep their order");
    check(rows[2].size == 64u && rows[3].size == 48u && rows[1].size == 32u, "added rows go to their type's block");
    const std::size_t root = static_cast<std::size_t>(get64(merged, 8u) - B);
    const std::size_t list = loc(merged, get64(merged, root + 0x30u));
    std::vector<std::string> data;
    for (std::size_t i = 0; i < 4u; ++i) {
        const std::size_t rec = loc(merged, get64(merged, list + 8u * i));
        const std::size_t at = loc(merged, get64(merged, rec + 8u));
        data.emplace_back(merged.begin() + static_cast<std::ptrdiff_t>(at),
                          merged.begin() + static_cast<std::ptrdiff_t>(at + 8u));
    }
    check(data == std::vector<std::string>{"STOCKDAT", "STOCKDAT", "CAR1DATA", "CAR2DATA"},
          "every record reaches its data through the rewritten pointers");
    const std::size_t schemas = static_cast<std::size_t>(get64(merged, 0x28u) - B);
    check(schemas % 16u == 0u && schemas >= 0x2000u, "closing tables moved to a page of their own");
    check(get64(merged, schemas + 0x10u) - B == schemas + 0x40u, "schema field pointer moved with them");

    check(throws([&] { (void)tmg::reg::merge(reg, {text("S21REG00")}); }), "a bad fragment is refused");
    Bytes unknown = make_fragment("CAR1DATA--------");
    put32(unknown, 24u, 0x9999u);
    check(throws([&] { tmg::reg::check_fragment(reg, unknown); }), "a type unknown to the register is refused");
    Bytes bad_fix = make_fragment("CAR1DATA--------");
    put32(bad_fix, bad_fix.size() - 4u, 12u);
    check(throws([&] { tmg::reg::check_fragment(reg, bad_fix); }), "a fixup outside the fragment is refused");
    check(!throws([&] { tmg::reg::check_fragment(reg, make_fragment("CAR1DATA--------")); }), "a good fragment passes");
    Bytes partial = make_fragment("CAR1DATA--------");
    put32(partial, 28u, 20u);
    partial.insert(partial.begin() + 48, 16u, std::uint8_t{0u});  // 4 bytes and the padding to 16
    check(throws([&] { tmg::reg::check_fragment(reg, partial); }), "a block of part of a struct is refused");
    Bytes far_ref = make_fragment("CAR1DATA--------");
    put64(far_ref, 40u, 2u | (16ull << 20u));
    check(throws([&] { tmg::reg::check_fragment(reg, far_ref); }), "a reference past its block's end is refused");
    put64(far_ref, 40u, 2u | (8ull << 20u));
    check(!throws([&] { tmg::reg::check_fragment(reg, far_ref); }), "a reference inside its block passes");
    Bytes far_block = make_fragment("CAR1DATA--------");
    put32(far_block, far_block.size() - 16u, 9u);
    check(throws([&] { tmg::reg::check_fragment(reg, far_block); }),
          "a record in a block the fragment lacks is refused");
    Bytes far_rec = make_fragment("CAR1DATA--------");
    put32(far_rec, far_rec.size() - 12u, 16u);
    check(throws([&] { tmg::reg::check_fragment(reg, far_rec); }), "a record past its block's end is refused");
    Bytes twice = make_fragment("CAR1DATA--------");
    put32(twice, 16u, 2u);
    put32(twice, twice.size(), 0u);  // fixup: block 0, offset 8, again
    put32(twice, twice.size(), 8u);
    check(throws([&] { tmg::reg::check_fragment(reg, twice); }), "a fixup given twice is refused");
    Bytes odd = reg;
    odd.resize(65536u + 16u);
    check(throws([&] { (void)tmg::reg::merge(odd, {}); }), "a register not a multiple of 64 KiB is refused");
}

// ---- the walk list ----

Bytes walk_entry(std::uint64_t name, std::uint64_t value) {
    Bytes e;
    put64(e, 0u, name);
    put64(e, 8u, value);
    return e;
}

Bytes make_walk() {
    Bytes d(0x200u, 0u);
    put64(d, 8u, B + 0x80u);
    put64(d, 0x28u, B + 0x100u);
    put64(d, 0x38u, B + 0xA0u);
    put16(d, 0x48u, 0u);
    put16(d, 0x4cu, 2u);
    const Bytes e1 = walk_entry(10u, 0xA1u);
    const Bytes e2 = walk_entry(30u, 0xA3u);
    std::copy(e1.begin(), e1.end(), d.begin() + 0x60);
    std::copy(e2.begin(), e2.end(), d.begin() + 0x70);
    put64(d, 0x80u, 1u);
    put64(d, 0x88u, 1u);
    put16(d, 0x90u, 2u);
    put16(d, 0x92u, 2u);
    put32(d, 0xA0u, 0x100u);
    put32(d, 0xA4u, 32u);
    put64(d, 0xA8u, B + 0x60u);
    put32(d, 0xB0u, 0x2bf76252u);
    put32(d, 0xB4u, 0x20u);
    put64(d, 0xB8u, B + 0x80u);
    std::fill(d.begin() + 0x100, d.begin() + 0x110, std::uint8_t{0xEEu});
    return d;
}

void test_walk_merge() {
    const Bytes walk = make_walk();
    check(tmg::reg::walk_merge(walk, {walk_entry(10u, 0xFFu)}) == walk, "a name it has already leaves it as is");
    Bytes out;
    try {
        out = tmg::reg::walk_merge(walk, {walk_entry(20u, 0xA2u), walk_entry(5u, 0xA0u)});
    } catch (const std::exception& ex) {
        std::fprintf(stderr, "  walk_merge: %s\n", ex.what());
    }
    check(!out.empty() && out.size() % 16u == 0u, "walk list merged");
    if (out.empty()) {
        return;
    }
    const auto rows = tmg::reg::rows(out);
    check(rows.size() == 2u && rows[0].type == 0x100u && rows[0].size == 64u, "entries block holds four");
    const std::size_t root = static_cast<std::size_t>(rows[1].addr - B);
    check(get16(out, root + 16u) == 4u && get16(out, root + 18u) == 4u, "root count and capacity");
    const std::size_t at = loc(out, get64(out, root + 8u));
    check(at == static_cast<std::size_t>(rows[0].addr - B), "root points at the entries");
    std::vector<std::uint64_t> names;
    for (std::size_t i = 0; i < 4u; ++i) {
        names.push_back(get64(out, at + 16u * i));
    }
    check(names == std::vector<std::uint64_t>{5u, 10u, 20u, 30u}, "entries sorted by name");
    check(out[static_cast<std::size_t>(get64(out, 0x28u) - B)] == 0xEEu, "closing tables kept");
    check(throws([&] { (void)tmg::reg::walk_merge(walk, {Bytes(15u, 0u)}); }), "a walk entry is 16 bytes");
}

// ---- PSIN lists ----

Bytes inline_name(std::string_view s) {
    Bytes v(s.begin(), s.end());
    v.resize(15u, 0u);
    v.push_back(static_cast<std::uint8_t>(0x80u | s.size()));
    return v;
}

std::uint64_t ref(std::size_t block, std::size_t offset) {
    return (static_cast<std::uint64_t>(block) + 1u) | (static_cast<std::uint64_t>(offset) << 20u);
}

// Five blocks: hash list (block 1 +8), lights list (block 2 +32), vehicles list (block 5
// +64); one stock vehicle, its name inline in block 3; a moving array at block 2 +0.
tmg::vc::Psin make_psin_parts() {
    tmg::vc::Psin p;
    p.head = text("PSIN");
    p.head.resize(8u, 0u);
    for (std::size_t k = 0; k < 5u; ++k) {
        const std::size_t at = p.head.size();
        put32(p.head, at, 0x42000000u + static_cast<std::uint32_t>(k));
        put32(p.head, at + 4u, 0u);
        put64(p.head, at + 8u, k + 1u < 5u ? 0xAAAAAAAAAAAAAAAAull : 0u);
    }
    p.blocks.resize(5u);
    p.blocks[0].assign(28u, 0u);
    put32(p.blocks[0], 8u, 1u);
    put32(p.blocks[0], 12u, 1u);
    put64(p.blocks[0], 16u, ref(0u, 24u));
    put32(p.blocks[0], 24u, tmg::vc::joaat("stock1"));
    p.blocks[1].assign(48u, 0u);
    put64(p.blocks[1], 0u, ref(3u, 0u));
    put16(p.blocks[1], 8u, 1u);
    put16(p.blocks[1], 10u, 1u);
    put32(p.blocks[1], 32u, 1u);
    put32(p.blocks[1], 36u, 1u);
    put64(p.blocks[1], 40u, ref(2u, 0u));
    p.blocks[2] = inline_name("stock1");
    p.blocks[3] = text("MOVINGARRAYITEM0");
    p.blocks[3].resize(32u, 0u);
    p.blocks[4].assign(80u, 0u);
    put32(p.blocks[4], 64u, 1u);
    put32(p.blocks[4], 68u, 1u);
    put64(p.blocks[4], 72u, ref(2u, 0u));
    p.rest = text("CHKS");
    p.rest.insert(p.rest.end(), {0u, 0u, 0u, 20u});
    p.rest.resize(20u, 0u);
    return p;
}

void test_psin_roundtrip_and_checksum() {
    const Bytes file = tmg::vc::build(make_psin_parts());
    check(file.size() % 16u == 20u % 16u, "PSIN file built");
    check(get_be32(file, 4u) == file.size() - 20u, "PSIN size field");
    const tmg::vc::Psin p = tmg::vc::parse(file);
    check(p.blocks.size() == 5u && p.blocks[2] == inline_name("stock1"), "PSIN parses back");
    check(tmg::vc::build(p) == file, "parse then build is the same file");
    const std::size_t c = file.size() - 20u;
    Bytes zeroed = file;
    std::fill(zeroed.begin() + static_cast<std::ptrdiff_t>(c + 8u), zeroed.begin() + static_cast<std::ptrdiff_t>(c + 16u),
              std::uint8_t{0u});
    check(get_be32(file, c + 8u) == file.size() && get_be32(file, c + 12u) == tmg::vc::checksum(zeroed),
          "CHKS length and fold");
    check(tmg::vc::joaat("ADDER") == tmg::vc::joaat("adder"), "joaat folds ASCII case");
    check(tmg::vc::joaat("a") == 0xca2e9442u, "joaat of a");
    check(throws([] { (void)tmg::vc::parse(text("NOPE0123456789abcdef")); }), "not a PSIN file");
}

void test_content_merge() {
    const Bytes file = tmg::vc::build(make_psin_parts());
    check(tmg::vc::names(file) == std::vector<std::string>{"stock1"}, "stock content list names one vehicle");
    check(tmg::vc::content_merge(file, {"stock1"}) == file, "a name it has already leaves it as is");
    const Bytes out = tmg::vc::content_merge(file, {"stock1", "newcar"});
    check(tmg::vc::names(out) == std::vector<std::string>{"stock1", "newcar"}, "vehicle added to the list");
    const tmg::vc::Psin p = tmg::vc::parse(out);
    check(get32(p.blocks[1], 32u) == 2u && get32(p.blocks[1], 36u) == 2u, "lights list grown");
    const std::uint64_t q = get64(p.blocks[0], 16u);
    const Bytes& hb = p.blocks[(q & 0xfffffu) - 1u];
    check(get32(p.blocks[0], 8u) == 2u && get32(hb, static_cast<std::size_t>(q >> 20u) + 4u) == tmg::vc::joaat("newcar"),
          "hash list grown with the name's joaat");
    check(throws([&] { (void)tmg::vc::content_merge(file, {"sixteen_chars_xx"}); }), "a name over 15 bytes");
}

Bytes make_psin_fragment(bool good_array) {
    Bytes f = text("S21PSIN1");
    put32(f, 8u, 1u);   // blocks
    put32(f, 12u, 1u);  // fixups
    put32(f, 16u, 1u);  // arrays
    put32(f, 20u, 1u);  // moving arrays
    std::size_t at = 24u;
    // block part: 16 bytes appended to block 3, its first 8 bytes a pointer fixed below
    put32(f, at, 3u);
    put32(f, at + 4u, 16u);
    at += 8u;
    Bytes part = text("--------PARTDATA");
    f.insert(f.end(), part.begin(), part.end());
    at += 16u;
    // fixup: block 3, offset 0 -> block 3, offset 8 of the part
    put32(f, at, 3u);
    put32(f, at + 4u, 0u);
    put32(f, at + 8u, 3u);
    put32(f, at + 12u, 8u);
    at += 16u;
    // array: the hash list (block 1 +8), one 4-byte item, no fixups
    put32(f, at, good_array ? 0u : 4u);
    put32(f, at + 4u, good_array ? 8u : 64u);
    put32(f, at + 8u, 4u);
    put32(f, at + 12u, 1u);
    at += 16u;
    put32(f, at, 0x11223344u);
    put32(f, at + 4u, 0u);
    at += 8u;
    // moving array: block 2 +0, one 16-byte item aligned on 16, no fixups
    put32(f, at, 1u);
    put32(f, at + 4u, 0u);
    put32(f, at + 8u, 16u);
    put32(f, at + 12u, 1u);
    put32(f, at + 16u, 16u);
    at += 20u;
    Bytes item = text("MOVINGARRAYITEM1");
    f.insert(f.end(), item.begin(), item.end());
    at += 16u;
    put32(f, at, 0u);
    return f;
}

void test_psin_append() {
    const Bytes file = tmg::vc::build(make_psin_parts());
    Bytes out;
    try {
        out = tmg::vc::psin_append(file, {make_psin_fragment(true)});
    } catch (const std::exception& ex) {
        std::fprintf(stderr, "  psin_append: %s\n", ex.what());
    }
    check(!out.empty(), "fragment appended");
    if (out.empty()) {
        return;
    }
    const tmg::vc::Psin p = tmg::vc::parse(out);
    check(get32(p.blocks[0], 8u) == 2u && get32(p.blocks[0], 28u) == 0x11223344u, "array item appended at its end");
    check(get64(p.blocks[3], 32u) == ref(3u, 40u), "part's fixup points into the part");
    const std::uint64_t moved = get64(p.blocks[1], 0u);
    check((moved & 0xfffffu) == 4u && (moved >> 20u) == 48u && get16(p.blocks[1], 8u) == 2u &&
              get16(p.blocks[1], 10u) == 2u,
          "moving array moved to its block's end with the item");
    check(std::string(p.blocks[3].begin() + 48, p.blocks[3].begin() + 80) == "MOVINGARRAYITEM0MOVINGARRAYITEM1",
          "moved array keeps its old item first");
    // The vehicles list (block 5 +64) is not at its block's end: refused.
    check(throws([&] { (void)tmg::vc::psin_append(file, {make_psin_fragment(false)}); }),
          "an array not at its block's end is refused");
    Bytes past = make_psin_fragment(true);
    put32(past, 60u, 16u);  // the fixup's target offset: the end of the 16-byte part
    check(throws([&] { (void)tmg::vc::psin_append(file, {past}); }), "a fixup to past its part is refused");
    put32(past, 60u, 15u);
    check(!throws([&] { (void)tmg::vc::psin_append(file, {past}); }), "a fixup to the part's last byte passes");
    check(throws([&] { (void)tmg::vc::psin_append(file, {text("S21PSIN0........................")}); }),
          "not a PSIN fragment");
}

void test_tints_and_rig() {
    const Bytes tints = text("<x>\r\n  <data>\r\n    <Item><a>1</a></Item>\r\n    <Item />\r\n    <Item>b</Item>\r\n  "
                             "</data>\r\n</x>\r\n");
    const Bytes merged = tmg::vc::tints_merge(tints, {text("<Item>c</Item>\r\n")});
    const std::string s(merged.begin(), merged.end());
    check(s.find("<Item>b</Item>\r\n<Item>c</Item>\r\n  </data>") != std::string::npos, "tints item after the last one");
    const Bytes table = tmg::vc::tints_table(tints, {text("<Item>c</Item>\r\n")});
    const std::string t(table.begin(), table.end());
    check(t.find("\n<Item>b</Item>\r\n<Item>c</Item>\r\n</data>") != std::string::npos && table.size() <= tints.size(),
          "tints table drops indentation and fits");
    check(throws([&] { (void)tmg::vc::tints_table(tints, {Bytes(200u, 'x')}); }), "tints that do not fit");
    check(throws([] { (void)tmg::vc::tints_merge(text("<data></data>"), {}); }), "a list with no item");

    Bytes rig = text("RBF0body");
    rig.insert(rig.end(), {0xffu, 0xffu, 0xffu, 0xffu});
    const Bytes r = tmg::vc::rig_merge(rig, {text("AA"), text("BB")});
    check(std::string(r.begin(), r.end() - 4) == "RBF0bodyAABB" && r.back() == 0xffu, "rig parts before the end mark");
    check(throws([] { (void)tmg::vc::rig_merge(text("RBF0body0000"), {}); }), "not the rig set manager");
}

void test_loose_rsc8() {
    Bytes file = text("RSC8");
    put32(file, 4u, 0x2Au);
    put32(file, 8u, 0x20u | 0x2u);
    put32(file, 12u, 0xAu);
    Bytes page(32u, 7u);
    file.insert(file.end(), page.begin(), page.end());
    const tmg::LooseEntry e = tmg::split_loose(file);
    check(e.resource && e.body == page, "RSC8 system page split off");
    const Bytes joined = tmg::join_loose(e, Bytes(48u, 9u));
    check(joined.size() == 64u && get32(joined, 8u) == (0x30u | 0x2u) && get32(joined, 12u) == 0xAu,
          "RSC8 header keeps its version nibbles with the new size");
    check(throws([&] { (void)tmg::join_loose(e, Bytes(40u, 0u)); }), "an RSC8 page not a multiple of 16");
    Bytes gfx = file;
    put32(gfx, 12u, 0x100u);
    check(throws([&] { (void)tmg::split_loose(gfx); }), "graphics pages are refused");
    const tmg::LooseEntry plain = tmg::split_loose(text("PSIN...."));
    check(!plain.resource && tmg::join_loose(plain, text("abc")) == text("abc"), "plain entries pass through");
}

// ---- manifest ----

void test_manifest() {
    const auto ok = tmg::parse_manifest(R"({"schema":"vise.table_merge.v1","description":"d",
        "vehicles":["mycar","mycar","car2"],"register":"reg\\mycar.s21reg",
        "parts":[{"table":"models","data":"parts/models.s21psin","note":"n"},{"table":"walk","data":"walk.bin"}],
        "diffs":[{"entry":"0x00000000000000AB","file":"x\\data.rpf","archive":"0x00000000000000CD","data":"a.s21diff"},
                 {"entry":"handling","ext":"zmt","data":"h.s21diff"}]})");
    check(ok.ok, "valid manifest parses");
    if (!ok.ok) {
        std::fprintf(stderr, "  error: %s\n", ok.error.c_str());
        return;
    }
    const tmg::Manifest& m = ok.manifest;
    check(m.vehicles == std::vector<std::string>{"mycar", "car2"}, "vehicles deduplicated in order");
    check(m.reg == "reg/mycar.s21reg", "register path uses slashes");
    check(m.parts.size() == 2u && m.parts[0].kind == tmg::Kind::Models && m.parts[1].kind == tmg::Kind::Walk,
          "parts and their tables");
    check(m.diffs.size() == 2u && m.diffs[0].entry == 0xABu && m.diffs[0].ext == "zmt" &&
              m.diffs[1].entry == tmg::find_table(tmg::Kind::Handling)->entry,
          "diff entries by number and by table name");
    check(m.diffs[0].file == "x/data.rpf" && m.diffs[0].nested == 0xCDu && m.diffs[1].file.empty() &&
              m.diffs[1].nested == 0u,
          "a diff's archive, none for a table");

    const auto rejects = [](std::string_view body, const char* msg) {
        const auto r = tmg::parse_manifest(std::string(R"({"schema":"vise.table_merge.v1",)") + std::string(body) + "}");
        check(!r.ok, msg);
    };
    check(!tmg::parse_manifest(R"({"schema":"vise.byte_ranges.v1","vehicles":["a"]})").ok, "wrong schema");
    check(!tmg::parse_manifest(R"({"schema":"vise.table_merge.v1"})").ok, "nothing to merge");
    rejects(R"("vehicles":["a"],"extra":1)", "unknown key");
    rejects(R"("vehicles":["sixteen_chars_xx"])", "vehicle name too long");
    rejects(R"("vehicles":["two words"])", "vehicle name with a space");
    rejects(R"("register":"../x")", "register path with ..");
    rejects(R"("register":"C:/x")", "register path with a drive");
    rejects(R"("parts":[{"table":"register","data":"x"}])", "register is not a part table");
    rejects(R"("parts":[{"table":"wheels","data":"x"}])", "unknown part table");
    rejects(R"("parts":[{"table":"rig"}])", "part without data");
    rejects(R"("diffs":[{"entry":"0x0","file":"a.rpf","data":"x"}])", "short entry number");
    rejects(R"("diffs":[{"entry":"0x0000000000000000","file":"a.rpf","data":"x"}])", "zero entry number");
    rejects(R"("diffs":[{"entry":"0x00000000000000ab","file":"a.rpf","ext":"ZMT","data":"x"}])", "uppercase ext");
    rejects(R"("diffs":[{"entry":"0x00000000000000ab","file":"a.rpf","data":"x","size":1}])", "unknown diff key");
    rejects(R"("diffs":[{"entry":"0x00000000000000ab","data":"x"}])", "an entry that is not a table needs its file");
    rejects(R"("diffs":[{"entry":"0x00000000000000ab","file":"a.zip","data":"x"}])", "file not an archive");
    rejects(R"("diffs":[{"entry":"0x00000000000000ab","file":"../a.rpf","data":"x"}])", "file outside the title");
    rejects(R"("diffs":[{"entry":"0x00000000000000ab","file":"a.rpf","archive":"cd","data":"x"}])", "bad archive");
    rejects(R"("diffs":[{"entry":"handling","file":"data.rpf","data":"x"}])", "a table's file is known");
    rejects(R"("diffs":[{"entry":"0xffa84d3f6db63be3","archive":"0x00000000000000cd","data":"x"}])",
            "a table's archive is known, by number too");
}

// ---- loader ----

std::filesystem::path make_root(const char* name) {
    const std::filesystem::path root = std::filesystem::temp_directory_path() / "vise-vfs-table-merge-fixtures" / name;
    std::error_code ec;
    std::filesystem::remove_all(root, ec);
    std::filesystem::create_directories(root, ec);
    return root;
}

void write_file(const std::filesystem::path& path, const Bytes& body) {
    std::filesystem::create_directories(path.parent_path());
    std::ofstream out(path, std::ios::binary | std::ios::trunc);
    out.write(reinterpret_cast<const char*>(body.data()), static_cast<std::streamsize>(body.size()));
}

void write_text(const std::filesystem::path& path, std::string_view body) {
    write_file(path, Bytes(body.begin(), body.end()));
}

Bytes read_file(const std::filesystem::path& path) {
    std::ifstream in(path, std::ios::binary);
    return Bytes(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
}

Bytes as_rsc8(const Bytes& page) {
    Bytes file = text("RSC8");
    put32(file, 4u, 0x05u);
    put32(file, 8u, static_cast<std::uint32_t>(page.size()) | 0x0u);
    put32(file, 12u, 0x5u);
    file.insert(file.end(), page.begin(), page.end());
    return file;
}

void test_load() {
    const auto root = make_root("load");
    const Bytes content = tmg::vc::build(make_psin_parts());
    const Bytes reg = make_register();
    const Bytes sheet = text("SHEET-STOCK-0123");
    // The title, as the stock reader gives it: entry -> (where, loose form, extension).
    struct Stock {
        tmg::StockRef ref;
        Bytes loose;
        std::string ext;
    };
    const auto table_ref = [](tmg::Kind kind) {
        const tmg::TableInfo* t = tmg::find_table(kind);
        return tmg::StockRef{std::string(t->archive), t->nested, t->entry};
    };
    const std::vector<Stock> title{
        {table_ref(tmg::Kind::Vehicles), content, "zmt"},
        {table_ref(tmg::Kind::Register), as_rsc8(reg), "zmt"},
        {tmg::StockRef{"x.rpf", 0u, 0xABu}, sheet, "zmt"},
        {table_ref(tmg::Kind::Handling), content, "zmt"},
    };
    std::vector<tmg::StockRef> asked;
    const tmg::StockReader reader = [&](const tmg::StockRef& ref, Bytes& loose, std::string& ext, std::string& why) {
        asked.push_back(ref);
        for (const Stock& s : title) {
            if (s.ref == ref) {
                loose = s.loose;
                ext = s.ext;
                return true;
            }
        }
        why = "no such entry";
        return false;
    };

    const auto a = root / "packages" / "aaa" / "tables";
    write_text(a / "tables.json", R"({"schema":"vise.table_merge.v1","vehicles":["cara"],"register":"a.s21reg",
        "diffs":[{"entry":"0x00000000000000ab","file":"x.rpf","data":"sheet.s21diff"}],
        "parts":[{"table":"handling","data":"h.s21psin"}]})");
    write_file(a / "a.s21reg", make_fragment("CARADATA--------"));
    write_file(a / "sheet.s21diff", make_diff(sheet, {{0u, text("A")}}));
    write_file(a / "h.s21psin", make_psin_fragment(true));

    const auto b = root / "packages" / "bbb" / "tables";
    write_text(b / "tables.json", R"({"schema":"vise.table_merge.v1","vehicles":["carb","cara"],"register":"b.s21reg",
        "diffs":[{"entry":"0x00000000000000ab","file":"x.rpf","data":"sheet.s21diff"},
                 {"entry":"0x00000000000000ab","file":"x.rpf","data":"old.s21diff"},
                 {"entry":"0x00000000000000ab","file":"y.rpf","data":"sheet.s21diff"}],
        "parts":[{"table":"handling","data":"bad.s21psin"},{"table":"rims","data":"missing.s21psin"},
                 {"table":"tints","data":"t.xml"}]})");
    write_file(b / "b.s21reg", make_fragment("CARBDATA--------"));
    write_file(b / "sheet.s21diff", make_diff(sheet, {{15u, text("B")}}));
    write_file(b / "old.s21diff", make_diff(text("SHEET-OLDER-0123"), {{1u, text("X")}}));
    write_file(b / "bad.s21psin", make_psin_fragment(false));
    write_text(b / "t.xml", "<Item>c</Item>");

    const auto c = root / "packages" / "ccc" / "tables";
    write_text(c / "tables.json", R"({"schema":"vise.table_merge.v1","vehicles":["x"],"extra":true})");

    tmg::LoadReport report;
    const std::vector<tmg::PackageTables> order{{"aaa", a}, {"bbb", b}, {"ccc", c}};
    const auto built = tmg::load(order, reader, report);

    check(report.manifests == 3u && report.bad_manifests == 1u, "three manifests, one rejected");
    check(built.size() == 4u, "four entries merged");
    for (const std::string& line : report.messages) {
        std::printf("  note: %s\n", line.c_str());
    }
    const auto find = [&built](std::uint64_t entry) -> const tmg::BuiltEntry* {
        for (const auto& e : built) {
            if (e.entry == entry) {
                return &e;
            }
        }
        return nullptr;
    };
    const tmg::BuiltEntry* sheet_out = find(0xABu);
    check(sheet_out != nullptr && std::string(sheet_out->bytes.begin(), sheet_out->bytes.end()) == "AHEET-STOCK-012B",
          "both packages' diffs on one entry");
    const tmg::BuiltEntry* vehicles = find(tmg::find_table(tmg::Kind::Vehicles)->entry);
    check(vehicles != nullptr && tmg::vc::names(vehicles->bytes) == std::vector<std::string>{"stock1", "cara", "carb"},
          "vehicle names from both packages, once each");
    const tmg::BuiltEntry* registry = find(tmg::find_table(tmg::Kind::Register)->entry);
    check(registry != nullptr && registry->bytes.size() == 16u + 65536u &&
              std::memcmp(registry->bytes.data(), "RSC8", 4u) == 0,
          "register served as an RSC8 resource");
    if (registry != nullptr) {
        const Bytes page(registry->bytes.begin() + 16, registry->bytes.end());
        check(tmg::reg::count(page) == 4u, "register has both packages' records");
    }
    const tmg::BuiltEntry* handling = find(tmg::find_table(tmg::Kind::Handling)->entry);
    check(handling != nullptr && get32(tmg::vc::parse(handling->bytes).blocks[0], 8u) == 2u,
          "good handling part applied, bad one skipped");
    check(report.skipped == 5u, "old diff, diff from another archive, bad part, missing part, tints part skipped");
    const auto was_asked = [&asked](const tmg::StockRef& ref) {
        return std::find(asked.begin(), asked.end(), ref) != asked.end();
    };
    check(asked.size() == 4u && was_asked(table_ref(tmg::Kind::Register)) &&
              was_asked(tmg::StockRef{"x.rpf", 0u, 0xABu}),
          "stock entries read where the tables and the diffs say, tints not read");
    check(report.applied == 8u, "applied: 2 diffs, 2 fragments, 3 vehicle names, 1 part");
    const std::string summary = tmg::format_summary(report, "initial scan");
    check(summary.find("4 entries merged") != std::string::npos &&
              summary.find("1 manifest(s) rejected") != std::string::npos,
          "summary line");

    // No stock entry: every contribution to that entry is skipped with one message.
    tmg::LoadReport none;
    const tmg::StockReader nothing = [](const tmg::StockRef&, Bytes&, std::string&, std::string& why) {
        why = "the title has no x.rpf";
        return false;
    };
    const auto empty = tmg::load(order, nothing, none);
    check(empty.empty() && none.applied == 0u && none.skipped == 13u, "no stock entries, nothing served");
    // A stock entry of another type than the diff says.
    tmg::LoadReport typed;
    const tmg::StockReader other_type = [&](const tmg::StockRef& ref, Bytes& loose, std::string& ext,
                                            std::string& why) {
        const bool ok = reader(ref, loose, ext, why);
        if (ref.entry == 0xABu) {
            ext = "ztd";
        }
        return ok;
    };
    const auto typed_built = tmg::load(order, other_type, typed);
    check(typed_built.size() == 3u && !typed.messages.empty(), "a stock entry of another type is not merged");

    // A diff in an archive the title lacks, given first, does not hide the right one.
    const auto d = root / "packages" / "ddd" / "tables";
    write_text(d / "tables.json", R"({"schema":"vise.table_merge.v1",
        "diffs":[{"entry":"0x00000000000000ab","file":"nope.rpf","data":"a.s21diff"},
                 {"entry":"0x00000000000000ab","file":"x.rpf","data":"a.s21diff"},
                 {"entry":"0x00000000000000ab","file":"X.rpf","data":"b.s21diff"}]})");
    write_file(d / "a.s21diff", make_diff(sheet, {{0u, text("A")}}));
    write_file(d / "b.s21diff", make_diff(sheet, {{15u, text("B")}}));
    tmg::LoadReport placed;
    const auto placed_built = tmg::load({{"ddd", d}}, reader, placed);
#ifdef _WIN32
    check(placed_built.size() == 1u && placed.applied == 2u && placed.skipped == 1u &&
              std::string(placed_built[0].bytes.begin(), placed_built[0].bytes.end()) == "AHEET-STOCK-012B",
          "a wrong archive given first is skipped alone, X.rpf is x.rpf");
#else
    check(placed_built.size() == 1u && placed.applied == 1u && placed.skipped == 2u &&
              std::string(placed_built[0].bytes.begin(), placed_built[0].bytes.end()) == "AHEET-STOCK-0123",
          "a wrong archive given first is skipped alone, X.rpf is not x.rpf");
#endif
    for (const std::string& line : placed.messages) {
        std::printf("  note: %s\n", line.c_str());
    }

    // The extension comes from the stock entry: diffs given first with another one, in an
    // archive the title lacks or in the right one, do not hide the .zmt diff after them.
    const auto e = root / "packages" / "eee" / "tables";
    write_text(e / "tables.json", R"({"schema":"vise.table_merge.v1",
        "diffs":[{"entry":"0x00000000000000ab","file":"nope.rpf","ext":"ztd","data":"a.s21diff"},
                 {"entry":"0x00000000000000ab","file":"x.rpf","ext":"ztd","data":"a.s21diff"},
                 {"entry":"0x00000000000000ab","file":"x.rpf","ext":"zmt","data":"b.s21diff"}]})");
    write_file(e / "a.s21diff", make_diff(sheet, {{0u, text("A")}}));
    write_file(e / "b.s21diff", make_diff(sheet, {{15u, text("B")}}));
    tmg::LoadReport typed_late;
    const auto typed_late_built = tmg::load({{"eee", e}}, reader, typed_late);
    check(typed_late_built.size() == 1u && typed_late.applied == 1u && typed_late.skipped == 2u &&
              typed_late_built[0].file_name() == "0x00000000000000ab.zmt" &&
              std::string(typed_late_built[0].bytes.begin(), typed_late_built[0].bytes.end()) == "SHEET-STOCK-012B",
          "a .ztd diff given first does not hide a .zmt one");
    for (const std::string& line : typed_late.messages) {
        std::printf("  note: %s\n", line.c_str());
    }

    // Publish, then publish less: the stale file goes.
    const auto out = root / "mods" / ".vise_cache" / "tables";
    std::string error;
    check(tmg::publish(out, built, error), "publish writes the entries");
    check(read_file(out / sheet_out->file_name()) == sheet_out->bytes, "published bytes");
    write_text(out / "keep.txt", "not ours");
    check(tmg::publish(out, {*sheet_out}, error), "publish again");
    std::size_t files = 0u;
    for (const auto& item : std::filesystem::directory_iterator(out)) {
        (void)item;
        ++files;
    }
    check(files == 2u && std::filesystem::exists(out / "keep.txt"), "stale entries removed, other files kept");
    check(tmg::publish(out, {}, error) && std::filesystem::exists(out / "keep.txt") &&
              !std::filesystem::exists(out / sheet_out->file_name()),
          "publishing nothing clears the entries");
#ifndef _WIN32
    // A write whose tail fails only when the stream is flushed: a 10-byte file size limit
    // under the 16 buffered bytes.
    rlimit was{};
    if (getrlimit(RLIMIT_FSIZE, &was) == 0) {
        const auto old_handler = std::signal(SIGXFSZ, SIG_IGN);
        rlimit small = was;
        small.rlim_cur = 10u;
        if (setrlimit(RLIMIT_FSIZE, &small) == 0) {
            error.clear();
            const bool written = tmg::publish(out, {*sheet_out}, error);
            setrlimit(RLIMIT_FSIZE, &was);
            check(!written && !error.empty() && !std::filesystem::exists(out / sheet_out->file_name()),
                  "an entry not written in full is not published");
        }
        std::signal(SIGXFSZ, old_handler);
    }
    // A stale entry that cannot be removed: the folder is not served.
    const auto stale = out / "0x00000000000000cd.zmt";
    write_text(stale, "STALE");
    std::filesystem::permissions(out, std::filesystem::perms::owner_read | std::filesystem::perms::owner_exec);
    error.clear();
    const bool cleared = tmg::publish(out, {}, error);
    std::filesystem::permissions(out, std::filesystem::perms::owner_all);
    check(std::filesystem::exists(stale) ? !cleared && !error.empty() : cleared,
          "a stale entry that stays fails the publish");
#endif

    std::error_code ec;
    std::filesystem::remove_all(root, ec);
}

// The served table and a package's copy of it by name are one asset: the table wins,
// a loose copy wins over the table.
void test_served_over_named_copy() {
    static_assert(vise_vfs::stem_hash64("vehiclecontent") == 0xfbdbcf412c1e487full);
    static_assert(vise_vfs::stem_hash64("lights_and_vehicleinfo") == 0x6c515f365f7bdf08ull);
    const auto root = make_root("served");
    const auto loose = root / "mods" / "stream";
    const auto cache = root / "mods" / ".vise_cache" / "tables";
    const auto pkg = root / "packages" / "aaa" / "stream";
    std::filesystem::create_directories(loose);
    write_text(cache / "0xfbdbcf412c1e487f.zmt", "MERGED");
    write_text(pkg / "vehiclecontent.zmt", "WHOLE COPY");
    write_text(pkg / "other.zmt", "OTHER");
    const auto kept = [base = std::filesystem::weakly_canonical(root)](const vise_vfs::StreamIndex& index) {
        std::vector<std::string> out;
        for (const auto& e : index.snapshot_entries()) {
            out.push_back(std::filesystem::path(e.local_utf8_path).lexically_relative(base).generic_string());
        }
        std::sort(out.begin(), out.end());
        return out;
    };
    vise_vfs::StreamIndex index;
    const auto st = index.scan(loose, 65536u, {cache, pkg});
    check(st.skipped_stem_collisions == 1u &&
              kept(index) == std::vector<std::string>{"mods/.vise_cache/tables/0xfbdbcf412c1e487f.zmt",
                                                      "packages/aaa/stream/other.zmt"},
          "the merged table wins over a package's copy by name");
    write_text(loose / "vehiclecontent.zmt", "LOOSE");
    const auto st2 = index.scan(loose, 65536u, {cache, pkg});
    check(st2.skipped_stem_collisions == 2u &&
              kept(index) == std::vector<std::string>{"mods/stream/vehiclecontent.zmt",
                                                      "packages/aaa/stream/other.zmt"},
          "a loose copy by name wins over the merged table");
    std::error_code ec;
    std::filesystem::remove_all(root, ec);
}

}  // namespace

int main() {
    test_fnv_and_diff();
    test_register_merge();
    test_walk_merge();
    test_psin_roundtrip_and_checksum();
    test_content_merge();
    test_psin_append();
    test_tints_and_rig();
    test_loose_rsc8();
    test_manifest();
    test_load();
    test_served_over_named_copy();
    std::printf("vise_vfs_table_merge_tests: %d passed, %d failed\n", g_passes, g_failures);
    return g_failures == 0 ? 0 : 1;
}
