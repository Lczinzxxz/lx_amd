#pragma once

// Shared-table merges for add-on vehicles (`packages/<id>/tables/tables.json`,
// schema `vise.table_merge.v1`). Header-only, C++20, portable: the merge logic,
// manifest parsing and validation, and the loader that turns active packages into
// merged copies of stock table entries. The stock entries are read from the title's
// own archives (rpf9.hpp). Serving the copies goes through the Layer 2 entry-number
// path (`0x<16 hex>.zmt`), see plugin_entry.cpp.
//
// The merge logic is a port of the s21carloader builder (`src/builder/src/main.rs`
// diff_apply, `reg.rs`, `vc.rs`):
//   Copyright (c) 2026 S21
//   MIT License. The full notice is in docs/licenses/s21carloader.txt.
// Layouts are those the builder knows; nothing here goes beyond them.

#include "package_paths.hpp"
#include "rpf9.hpp"
#include "xml_patch_engine.hpp"

#include <vise/mod_package.hpp>

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <exception>
#include <filesystem>
#include <fstream>
#include <functional>
#include <initializer_list>
#include <limits>
#include <map>
#include <optional>
#include <set>
#include <span>
#include <stdexcept>
#include <string>
#include <string_view>
#include <system_error>
#include <unordered_map>
#include <utility>
#include <vector>

namespace vise_vfs::table_merge {

using Bytes = std::vector<std::uint8_t>;
using View = std::span<const std::uint8_t>;

// A table or file that cannot be merged: the builder's `bail!` / `ensure!`.
struct MergeError : std::runtime_error {
    using std::runtime_error::runtime_error;
};

namespace detail {

[[noreturn]] inline void fail(const std::string& message) {
    throw MergeError(message);
}

inline void ensure(bool condition, const char* message) {
    if (!condition) {
        fail(message);
    }
}

inline void need(View d, std::size_t at, std::size_t n) {
    if (at > d.size() || d.size() - at < n) {
        fail("cut short");
    }
}

[[nodiscard]] inline std::uint16_t u16(View d, std::size_t at) {
    need(d, at, 2u);
    return static_cast<std::uint16_t>(d[at] | (d[at + 1u] << 8u));
}

[[nodiscard]] inline std::uint32_t u32(View d, std::size_t at) {
    need(d, at, 4u);
    std::uint32_t v = 0u;
    for (std::size_t i = 0; i < 4u; ++i) {
        v |= static_cast<std::uint32_t>(d[at + i]) << (8u * i);
    }
    return v;
}

[[nodiscard]] inline std::uint64_t u64(View d, std::size_t at) {
    need(d, at, 8u);
    std::uint64_t v = 0u;
    for (std::size_t i = 0; i < 8u; ++i) {
        v |= static_cast<std::uint64_t>(d[at + i]) << (8u * i);
    }
    return v;
}

[[nodiscard]] inline std::uint32_t be32(View d, std::size_t at) {
    need(d, at, 4u);
    return (static_cast<std::uint32_t>(d[at]) << 24u) | (static_cast<std::uint32_t>(d[at + 1u]) << 16u) |
           (static_cast<std::uint32_t>(d[at + 2u]) << 8u) | static_cast<std::uint32_t>(d[at + 3u]);
}

inline void put16(Bytes& d, std::size_t at, std::uint16_t v) {
    need(d, at, 2u);
    d[at] = static_cast<std::uint8_t>(v);
    d[at + 1u] = static_cast<std::uint8_t>(v >> 8u);
}

inline void put32(Bytes& d, std::size_t at, std::uint32_t v) {
    need(d, at, 4u);
    for (std::size_t i = 0; i < 4u; ++i) {
        d[at + i] = static_cast<std::uint8_t>(v >> (8u * i));
    }
}

inline void put64(Bytes& d, std::size_t at, std::uint64_t v) {
    need(d, at, 8u);
    for (std::size_t i = 0; i < 8u; ++i) {
        d[at + i] = static_cast<std::uint8_t>(v >> (8u * i));
    }
}

inline void put_be32(Bytes& d, std::size_t at, std::uint32_t v) {
    need(d, at, 4u);
    d[at] = static_cast<std::uint8_t>(v >> 24u);
    d[at + 1u] = static_cast<std::uint8_t>(v >> 16u);
    d[at + 2u] = static_cast<std::uint8_t>(v >> 8u);
    d[at + 3u] = static_cast<std::uint8_t>(v);
}

inline void push32(Bytes& d, std::uint32_t v) {
    for (std::size_t i = 0; i < 4u; ++i) {
        d.push_back(static_cast<std::uint8_t>(v >> (8u * i)));
    }
}

inline void push64(Bytes& d, std::uint64_t v) {
    for (std::size_t i = 0; i < 8u; ++i) {
        d.push_back(static_cast<std::uint8_t>(v >> (8u * i)));
    }
}

inline void append(Bytes& d, View s) {
    d.insert(d.end(), s.begin(), s.end());
}

[[nodiscard]] inline Bytes slice(View d, std::size_t at, std::size_t n) {
    need(d, at, n);
    return Bytes(d.begin() + static_cast<std::ptrdiff_t>(at), d.begin() + static_cast<std::ptrdiff_t>(at + n));
}

[[nodiscard]] inline Bytes range(View d, std::size_t from, std::size_t to) {
    ensure(from <= to, "cut short");
    return slice(d, from, to - from);
}

inline void pad(Bytes& v, std::size_t al) {
    const std::size_t n = (al - v.size() % al) % al;
    v.resize(v.size() + n, 0u);
}

[[nodiscard]] inline std::size_t round_up(std::size_t v, std::size_t al) {
    return (v + al - 1u) / al * al;
}

[[nodiscard]] inline bool all_zero(View d, std::size_t from, std::size_t to) {
    ensure(from <= to && to <= d.size(), "cut short");
    return std::all_of(d.begin() + static_cast<std::ptrdiff_t>(from), d.begin() + static_cast<std::ptrdiff_t>(to),
                       [](std::uint8_t c) { return c == 0u; });
}

[[nodiscard]] inline std::string hex64(std::uint64_t v) {
    char buf[17];
    std::snprintf(buf, sizeof(buf), "%016llx", static_cast<unsigned long long>(v));
    return buf;
}

[[nodiscard]] inline std::string hex32(std::uint32_t v) {
    char buf[9];
    std::snprintf(buf, sizeof(buf), "%x", static_cast<unsigned>(v));
    return buf;
}

}  // namespace detail

// ---- S21DIFF1 (main.rs) --------------------------------------------------------------------

// 64-bit FNV-1a, as the builder checks a stock entry with.
[[nodiscard]] inline std::uint64_t fnv1a64(View b) noexcept {
    std::uint64_t h = 0xcbf29ce484222325ull;
    for (const std::uint8_t x : b) {
        h ^= x;
        h *= 0x100000001b3ull;
    }
    return h;
}

// Checks a S21DIFF1 file against `stock` (its size and FNV-1a, every change inside it,
// the file's exact length). Throws MergeError with the builder's reason.
inline void diff_check(View d, View stock) {
    using namespace detail;
    ensure(d.size() >= 8u && std::memcmp(d.data(), "S21DIFF1", 8u) == 0, "not a S21DIFF1 file");
    ensure(u64(d, 8u) == stock.size() && u64(d, 16u) == fnv1a64(stock),
           "not the expected game entry (other game version?)");
    std::size_t at = 32u;
    const std::uint32_t n = u32(d, 24u);
    for (std::uint32_t i = 0; i < n; ++i) {
        const std::size_t o = u32(d, at);
        const std::size_t l = u32(d, at + 4u);
        at += 8u;
        ensure(o + l <= stock.size() && at + l <= d.size(), "a change outside");
        at += l;
    }
    ensure(at == d.size(), "S21DIFF1 of the wrong length");
}

// Copies a checked S21DIFF1 file's changes over `z` (the stock entry, or the stock entry
// with earlier diffs on it: same size).
inline void diff_overlay(View d, Bytes& z) {
    using namespace detail;
    std::size_t at = 32u;
    const std::uint32_t n = u32(d, 24u);
    for (std::uint32_t i = 0; i < n; ++i) {
        const std::size_t o = u32(d, at);
        const std::size_t l = u32(d, at + 4u);
        at += 8u;
        ensure(o + l <= z.size() && at + l <= d.size(), "a change outside");
        std::copy(d.begin() + static_cast<std::ptrdiff_t>(at), d.begin() + static_cast<std::ptrdiff_t>(at + l),
                  z.begin() + static_cast<std::ptrdiff_t>(o));
        at += l;
    }
}

// S21DIFF1: the game entry `donor` with the file's changes (diff_apply).
[[nodiscard]] inline Bytes diff_apply(View d, View donor) {
    diff_check(d, donor);
    Bytes z(donor.begin(), donor.end());
    diff_overlay(d, z);
    return z;
}

// ---- the vehicle register (reg.rs) ---------------------------------------------------------

namespace reg {

inline constexpr std::uint64_t B = 0x50000000ull;
inline constexpr std::size_t MOST = 0x100000u;
inline constexpr std::uint32_t ROOT = 0xd25ffb01u;

struct Row {
    std::uint32_t type = 0u;
    std::size_t size = 0u;
    std::uint64_t addr = 0u;
};

struct Schema {
    std::size_t size = 0u;
    std::vector<std::array<std::uint32_t, 4>> fields;
};

using Schemas = std::unordered_map<std::uint32_t, Schema>;

namespace detail {

using namespace table_merge::detail;

// An address in the file: B-based.
[[nodiscard]] inline std::size_t off(std::uint64_t v) {
    ensure(v >= B, "an address below the base");
    return static_cast<std::size_t>(v - B);
}

}  // namespace detail

// (type, size, address) of every block, in the table's order.
[[nodiscard]] inline std::vector<Row> rows(View d) {
    using namespace detail;
    const std::size_t t = off(u64(d, 0x38u));
    std::vector<Row> out;
    const std::size_t n = u16(d, 0x4cu);
    out.reserve(n);
    for (std::size_t k = 0; k < n; ++k) {
        out.push_back(Row{u32(d, t + 16u * k), u32(d, t + 16u * k + 4u), u64(d, t + 16u * k + 8u)});
    }
    return out;
}

// Struct size and fields (hash, offset, kind word, extra) of every schema.
[[nodiscard]] inline Schemas schemas(View d) {
    using namespace detail;
    const std::size_t t = off(u64(d, 0x28u));
    Schemas o;
    const std::size_t n = u16(d, 0x48u);
    for (std::size_t k = 0; k < n; ++k) {
        const std::size_t a = t + 32u * k;
        const std::uint32_t h = u32(d, a);
        const std::size_t p = off(u64(d, a + 16u));
        const std::size_t sz = u32(d, a + 24u);
        const std::uint32_t fl = u32(d, a + 28u);
        Schema s;
        s.size = sz;
        for (std::size_t i = 0; i < (fl >> 16u); ++i) {
            s.fields.push_back({u32(d, p + 16u * i), u32(d, p + 16u * i + 4u), u32(d, p + 16u * i + 8u),
                                u32(d, p + 16u * i + 12u)});
        }
        o[h] = std::move(s);
    }
    return o;
}

struct Rdp {
    std::vector<Row> rows;
    std::size_t root = 0u;
    std::vector<std::uint64_t> list;
};

[[nodiscard]] inline Rdp rdp(View d) {
    using namespace detail;
    Rdp out;
    out.rows = rows(d);
    const auto r = std::find_if(out.rows.begin(), out.rows.end(), [](const Row& x) { return x.type == ROOT; });
    ensure(r != out.rows.end(), "no root block");
    out.root = off(r->addr);
    const std::size_t n = u32(d, out.root + 0x28u);
    const std::uint64_t q = u64(d, out.root + 0x30u);
    const std::size_t i = static_cast<std::size_t>(q & 0xfffffu);
    ensure(i >= 1u && i <= out.rows.size(), "the record list is outside the blocks");
    const std::size_t at = off(out.rows[i - 1u].addr) + static_cast<std::size_t>(q >> 20u);
    out.list.reserve(n);
    for (std::size_t k = 0; k < n; ++k) {
        out.list.push_back(u64(d, at + 8u * k));
    }
    return out;
}

// The records of a register: how many.
[[nodiscard]] inline std::size_t count(View d) {
    return rdp(d).list.size();
}

struct Fragment {
    std::vector<std::pair<std::uint32_t, Bytes>> types;
    std::vector<std::pair<std::uint32_t, std::uint32_t>> recs;
    std::vector<std::pair<std::uint32_t, std::uint32_t>> fix;
};

// A register fragment (S21REG01): its blocks, records and fixups.
[[nodiscard]] inline Fragment fragment(View f) {
    using namespace detail;
    ensure(f.size() >= 24u && std::memcmp(f.data(), "S21REG01", 8u) == 0, "not a register fragment");
    const std::size_t nt = u32(f, 8u);
    const std::size_t nr = u32(f, 12u);
    const std::size_t nf = u32(f, 16u);
    std::size_t at = 24u;
    Fragment out;
    for (std::size_t i = 0; i < nt; ++i) {
        ensure(at + 8u <= f.size(), "fragment cut short");
        const std::uint32_t t = u32(f, at);
        const std::size_t n = u32(f, at + 4u);
        at += 8u;
        ensure(at + n <= f.size(), "fragment cut short");
        out.types.emplace_back(t, slice(f, at, n));
        at += n + (16u - n % 16u) % 16u;
    }
    ensure(at + 8u * (nr + nf) == f.size(), "fragment of the wrong length");
    for (std::size_t i = 0; i < nr; ++i) {
        out.recs.emplace_back(u32(f, at + 8u * i), u32(f, at + 8u * i + 4u));
    }
    at += 8u * nr;
    for (std::size_t i = 0; i < nf; ++i) {
        out.fix.emplace_back(u32(f, at + 8u * i), u32(f, at + 8u * i + 4u));
    }
    return out;
}

namespace detail {

inline void walk(std::uint32_t h, std::size_t o, const Schemas& s, View z, const std::vector<Row>& r, std::size_t nb,
                 std::set<std::size_t>& l, int depth) {
    ensure(depth < 64, "schemas nested too deep");
    const auto it = s.find(h);
    ensure(it != s.end(), "a field of an unknown schema");
    const auto ok = [&](std::size_t at) {
        const std::uint64_t v = u64(z, at);
        const std::size_t i = static_cast<std::size_t>(v & 0xfffffu);
        return nb < i && i <= r.size() && (v >> 20u) < std::max<std::size_t>(r[i - 1u].size, 1u);
    };
    for (const auto& f : it->second.fields) {
        if (f[0] == 0x100u) {
            continue;
        }
        const std::size_t at = o + f[1];
        switch (f[2] & 0xffu) {
        case 5u:
            walk(f[3], at, s, z, r, nb, l, depth + 1);
            break;
        case 0x5cu:
            if (ok(at + 8u)) {
                l.insert(at + 8u);
            }
            break;
        case 7u:
        case 0x42u:
        case 0x52u:
        case 0x50u:
            if (ok(at)) {
                l.insert(at);
            }
            break;
        default:
            break;
        }
    }
}

// Where the references to blocks added after the first `nb` lie (offsets in the file).
[[nodiscard]] inline std::set<std::size_t> refs(View z, const std::vector<Row>& r, const Schemas& s, std::size_t nb) {
    std::set<std::size_t> l;
    const auto ok = [&](std::size_t at) {
        const std::uint64_t v = u64(z, at);
        const std::size_t i = static_cast<std::size_t>(v & 0xfffffu);
        return nb < i && i <= r.size() && (v >> 20u) < std::max<std::size_t>(r[i - 1u].size, 1u);
    };
    for (const Row& row : r) {
        const std::size_t a = off(row.addr);
        const std::size_t k = row.size;
        if (const auto it = s.find(row.type); it != s.end()) {
            const std::size_t size = it->second.size;
            ensure(size != 0u, "a schema of size 0");
            for (std::size_t i = 0; i < k / size; ++i) {
                walk(row.type, a + i * size, s, z, r, nb, l, 0);
            }
        } else if (row.type == 7u) {
            for (std::size_t i = 0; i + 7u < k; i += 8u) {
                if (ok(a + i)) {
                    l.insert(a + i);
                }
            }
        } else if (row.type == 0x5cu) {
            for (std::size_t i = 0; i + 15u < k; i += 16u) {
                if (ok(a + i + 8u)) {
                    l.insert(a + i + 8u);
                }
            }
        }
    }
    return l;
}

// The builder's `Item`: Block(j) < Table < Meta.
struct Item {
    std::size_t a = 0u;
    std::size_t b = 0u;
    int kind = 0;  // 0 block, 1 table, 2 meta
    std::size_t j = 0u;

    friend bool operator<(const Item& x, const Item& y) {
        if (x.a != y.a) {
            return x.a < y.a;
        }
        if (x.b != y.b) {
            return x.b < y.b;
        }
        if (x.kind != y.kind) {
            return x.kind < y.kind;
        }
        return x.j < y.j;
    }
};

}  // namespace detail

// `out`: a stock file of `size` bytes, blocks added behind it and the whole block table
// last. `whole`: types whose added block replaces the stock one. Lays the file out the
// way the game's files are: one block per type, the block table in its place, the
// closing tables last on a page of their own.
[[nodiscard]] inline Bytes unify(View out, std::size_t size, const std::vector<std::size_t>& extra,
                                 const std::vector<std::uint32_t>& whole) {
    using namespace detail;
    const std::vector<Row> r = rows(out);
    const Schemas s = schemas(out);
    ensure(off(u64(out, 0x38u)) >= size && size % 16u == 0u, "not a register with blocks added");
    ensure(!r.empty(), "no blocks");
    std::size_t nb = r.size();
    for (std::size_t i = 0; i < r.size(); ++i) {
        if (off(r[i].addr) >= size) {
            nb = i;
            break;
        }
    }
    bool in_order = true;
    for (std::size_t i = 0; i < r.size(); ++i) {
        in_order = in_order && (i >= nb ? off(r[i].addr) >= size : off(r[i].addr) + r[i].size <= size);
    }
    ensure(in_order, "blocks out of order");
    std::set<std::size_t> l = refs(out, r, s, nb);
    l.insert(extra.begin(), extra.end());
    std::vector<Bytes> content;
    std::vector<std::uint32_t> types;
    for (std::size_t j = 0; j < nb; ++j) {
        content.push_back(slice(out, off(r[j].addr), r[j].size));
        types.push_back(r[j].type);
    }
    for (const std::uint32_t t : whole) {
        if (std::count(types.begin(), types.end(), t) != 1) {
            fail("type " + hex32(t) + ": not one block");
        }
        const auto j = static_cast<std::size_t>(std::find(types.begin(), types.end(), t) - types.begin());
        content[j].clear();
    }
    std::unordered_map<std::size_t, std::pair<std::size_t, std::size_t>> place;
    for (std::size_t i = nb; i < r.size(); ++i) {
        const std::uint32_t t = r[i].type;
        const std::size_t k = r[i].size;
        Bytes data = slice(out, off(r[i].addr), k);
        std::optional<std::size_t> home;
        for (std::size_t j = 0; j < nb; ++j) {
            if (types[j] == t && content[j].size() + 16u + k <= MOST) {
                home = j;
            }
        }
        if (home) {
            Bytes& c = content[*home];
            if (const auto it = s.find(t); it != s.end()) {
                ensure(it->second.size != 0u && c.size() % it->second.size == 0u, "block not whole structs");
            } else {
                pad(c, 16u);
            }
            place[i] = {*home, c.size()};
            append(c, data);
        } else {
            types.push_back(t);
            content.push_back(std::move(data));
            place[i] = {content.size() - 1u, 0u};
        }
    }
    std::vector<std::size_t> heads;
    for (const std::size_t o : {std::size_t{0x28u}, std::size_t{0x30u}, std::size_t{0x40u}}) {
        const std::uint64_t v = u64(out, o);
        if (B <= v && v < B + size) {
            heads.push_back(o);
        }
    }
    ensure(!heads.empty(), "no closing tables");
    std::size_t cut = std::numeric_limits<std::size_t>::max();
    for (const std::size_t o : heads) {
        cut = std::min(cut, off(u64(out, o)));
    }
    std::vector<Item> covered;
    for (std::size_t j = 0; j < nb; ++j) {
        if (r[j].size > 0u) {
            covered.push_back(Item{off(r[j].addr), off(r[j].addr) + r[j].size, 0, j});
        }
    }
    std::sort(covered.begin(), covered.end());
    const std::size_t m = off(u64(out, 8u));
    std::vector<std::pair<std::size_t, std::size_t>> holes;
    std::size_t at = 0x60u;
    for (const Item& c : covered) {
        if (c.a > at) {
            holes.emplace_back(at, c.a);
        }
        at = std::max(at, c.b);
    }
    if (cut > at) {
        holes.emplace_back(at, cut);
    }
    std::vector<Item> items = covered;
    std::optional<std::size_t> old_table;
    for (const auto& [a, b] : holes) {
        if (all_zero(out, a, b)) {
            continue;
        }
        Bytes x = range(out, a, b);
        const std::size_t lim = std::min<std::size_t>(16u, (b - a) >= 15u ? (b - a) - 15u : 0u);
        bool hit = false;
        for (std::size_t g = 0; g < lim; g += 8u) {
            if (u32(out, a + g) == r[0].type && u32(out, a + g + 4u) == r[0].size) {
                hit = true;
                break;
            }
        }
        if (hit) {
            std::size_t g = 0u;
            while (u32(out, a + g) != r[0].type) {
                g += 8u;
                ensure(g < 16u, "no block table found");
            }
            old_table = a + g;
            items.push_back(Item{a + g, a + g + 16u * nb, 1, 0u});
            x = range(out, a + g + 16u * nb, b);
            append(x, slice(out, a, g));
        }
        if (std::any_of(x.begin(), x.end(), [](std::uint8_t c) { return c != 0u; })) {
            if (m < a || m >= b) {
                fail("unknown data in a hole at 0x" + hex32(static_cast<std::uint32_t>(a)));
            }
            items.push_back(Item{m, std::min(b, m + 0x30u), 2, 0u});
            ensure(all_zero(out, a, m) || (old_table && a <= *old_table && *old_table < m),
                   "data before the root's head");
        }
    }
    ensure(old_table.has_value(), "no block table found");
    std::sort(items.begin(), items.end());
    const bool has_meta = std::any_of(items.begin(), items.end(), [](const Item& i) { return i.kind == 2; });
    if (!has_meta) {
        ensure(m == 0u || std::any_of(covered.begin(), covered.end(),
                                      [m](const Item& c) { return c.a <= m && m < c.b; }),
               "root head outside the blocks");
    }
    Bytes z = slice(out, 0u, 0x60u);
    std::vector<std::optional<std::size_t>> pos(types.size());
    std::optional<std::size_t> tab;
    std::optional<std::size_t> root;
    const bool big = size % 65536u != 0u;
    const auto put = [big](Bytes& zz, View data, std::size_t al) {
        pad(zz, al);
        if (big && !data.empty() && zz.size() / 65536u != (zz.size() + data.size() - 1u) / 65536u) {
            pad(zz, 65536u);
        }
        const std::size_t a = zz.size();
        append(zz, data);
        return a;
    };
    for (const Item& it : items) {
        if (it.kind == 0) {
            pos[it.j] = put(z, content[it.j], it.a % 16u == 0u ? 16u : 8u);
        } else if (it.kind == 1) {
            tab = put(z, Bytes(16u * types.size(), 0u), 16u);
        } else {
            root = put(z, range(out, it.a, it.b), 16u);
        }
    }
    for (std::size_t j = 0; j < types.size(); ++j) {
        if (!pos[j]) {
            pos[j] = put(z, content[j], 16u);
        }
    }
    ensure(tab.has_value(), "no block table found");
    if (!root) {
        const auto c = std::find_if(covered.begin(), covered.end(),
                                    [m](const Item& x) { return x.a <= m && m < x.b; });
        ensure(c != covered.end(), "root head");
        root = *pos[c->j] + m - off(r[c->j].addr);
    }
    for (std::size_t j = 0; j < types.size(); ++j) {
        put32(z, *tab + 16u * j, types[j]);
        put32(z, *tab + 16u * j + 4u, static_cast<std::uint32_t>(content[j].size()));
        put64(z, *tab + 16u * j + 8u, B + *pos[j]);
    }
    for (const std::size_t o : l) {
        const auto ri = std::find_if(r.begin(), r.end(), [o](const Row& x) {
            return off(x.addr) <= o && o < off(x.addr) + x.size;
        });
        ensure(ri != r.end(), "a reference outside the blocks");
        const auto i = static_cast<std::size_t>(ri - r.begin());
        std::pair<std::size_t, std::size_t> jb{i, 0u};
        if (const auto p = place.find(i); p != place.end()) {
            jb = p->second;
        }
        const std::uint64_t v = u64(out, o);
        const std::size_t target = static_cast<std::size_t>(v & 0xfffffu);
        ensure(target >= 1u, "a reference to a block not added");
        const auto tp = place.find(target - 1u);
        ensure(tp != place.end(), "a reference to a block not added");
        ensure(jb.first < pos.size() && pos[jb.first].has_value(), "a reference outside the blocks");
        const std::size_t at_ = *pos[jb.first] + jb.second + o - off(r[i].addr);
        put64(z, at_, (static_cast<std::uint64_t>(tp->second.first) + 1u) |
                          (((v >> 20u) + static_cast<std::uint64_t>(tp->second.second)) << 20u));
    }
    // The closing tables, from the next page but one at the earliest.
    const std::size_t last = z.size();
    std::size_t b = round_up(last, 4096u);
    b += size % 65536u == 0u ? 4096u : 0u;
    const std::int64_t diff = static_cast<std::int64_t>(cut) - static_cast<std::int64_t>(b);
    b += static_cast<std::size_t>(((diff % 16) + 16) % 16);
    std::size_t end = 0u;
    for (std::size_t p = std::min(size, out.size()); p > 0u; --p) {
        if (out[p - 1u] != 0u) {
            end = p;
            break;
        }
    }
    end = std::min(size, round_up(end, 16u) + 16u);
    z.resize(b, 0u);
    append(z, range(out, cut, end));
    const std::uint64_t mv = static_cast<std::uint64_t>(static_cast<std::int64_t>(b) - static_cast<std::int64_t>(cut));
    for (const std::size_t o : heads) {
        put64(z, o, u64(out, o) + mv);
    }
    put64(z, 0x38u, B + *tab);
    put16(z, 0x4cu, static_cast<std::uint16_t>(types.size()));
    put64(z, 8u, B + *root);
    struct Closing {
        std::size_t head, cnt, step, at;
    };
    for (const Closing c : {Closing{0x28u, 0x48u, 0x20u, 0x10u}, Closing{0x30u, 0x4au, 0x18u, 8u}}) {
        const std::uint64_t q = u64(z, c.head);
        if (B <= q && q < B + z.size()) {
            const std::size_t n = u16(z, c.cnt);
            for (std::size_t k = 0; k < n; ++k) {
                const std::size_t o = static_cast<std::size_t>(q - B) + c.step * k + c.at;
                const std::uint64_t v = u64(z, o);
                if (B <= v && v < B + size) {
                    ensure(static_cast<std::size_t>(v - B) >= cut, "a table pointing before the tables");
                    put64(z, o, v + mv);
                }
            }
        }
    }
    pad(z, size % 65536u == 0u ? 65536u : 16u);
    const std::vector<Row> rr = rows(z);
    bool laid = rr.size() == types.size();
    for (const Row& x : rr) {
        laid = laid && off(x.addr) + x.size <= b;
    }
    ensure(laid, "layout check failed");
    return z;
}

// `reg` with every fragment's records added after its own.
[[nodiscard]] inline Bytes merge(View reg, const std::vector<Bytes>& fragments) {
    using namespace detail;
    const Rdp b = rdp(reg);
    const Schemas s = schemas(reg);
    const std::size_t nb = b.rows.size();
    std::vector<Row> rws = b.rows;
    Bytes out(reg.begin(), reg.end());
    ensure(out.size() % 65536u == 0u, "a register whose size is not a multiple of 64 KB");
    std::vector<std::uint64_t> list = b.list;
    std::vector<std::pair<std::uint32_t, Bytes>> added;
    for (const Bytes& f : fragments) {
        const Fragment fr = fragment(f);
        const std::uint64_t base = nb + added.size();
        for (const auto& t : fr.types) {
            if (!s.contains(t.first) && t.first >= 0x100u) {
                fail("type " + hex32(t.first) + " unknown to this register");
            }
        }
        std::vector<Bytes> data;
        for (const auto& t : fr.types) {
            data.push_back(t.second);
        }
        for (const auto& [bt, bo] : fr.fix) {
            ensure(bt < data.size() && static_cast<std::size_t>(bo) + 8u <= data[bt].size(),
                   "a fixup outside the fragment");
            const std::uint64_t v = u64(data[bt], bo);
            ensure((v & 0xfffffu) >= 1u && (v & 0xfffffu) <= data.size(), "a reference outside the fragment");
            put64(data[bt], bo, ((v & 0xfffffu) + base) | ((v >> 20u) << 20u));
        }
        for (const auto& [ti, at] : fr.recs) {
            list.push_back((static_cast<std::uint64_t>(ti) + base + 1u) | (static_cast<std::uint64_t>(at) << 20u));
        }
        for (std::size_t i = 0; i < fr.types.size(); ++i) {
            added.emplace_back(fr.types[i].first, std::move(data[i]));
        }
    }
    Bytes l;
    l.reserve(8u * list.size());
    for (const std::uint64_t v : list) {
        push64(l, v);
    }
    ensure(l.size() < MOST, "too many records");
    added.emplace_back(7u, std::move(l));
    for (const auto& [t, d] : added) {
        pad(out, 16u);
        rws.push_back(Row{t, d.size(), B + out.size()});
        append(out, d);
    }
    pad(out, 16u);
    const std::size_t tab = out.size();
    for (const Row& x : rws) {
        push32(out, x.type);
        push32(out, static_cast<std::uint32_t>(x.size));
        push64(out, x.addr);
    }
    pad(out, 65536u);
    put64(out, 0x38u, B + tab);
    put16(out, 0x4cu, static_cast<std::uint16_t>(rws.size()));
    const auto n = static_cast<std::uint32_t>(list.size());
    put32(out, b.root + 0x28u, n);
    put32(out, b.root + 0x2cu, n);
    put64(out, b.root + 0x30u, static_cast<std::uint64_t>(nb + added.size()));
    return unify(out, reg.size(), {}, {7u});
}

// Checks one fragment against `reg` the way merge() does, without merging. Throws.
inline void check_fragment(View reg, View f) {
    using namespace detail;
    const Schemas s = schemas(reg);
    const Fragment fr = fragment(f);
    for (const auto& t : fr.types) {
        const auto it = s.find(t.first);
        if (it == s.end() && t.first >= 0x100u) {
            fail("type " + hex32(t.first) + " unknown to this register");
        }
        // unify() would find this only with every fragment merged, and refuse them all.
        if (it != s.end()) {
            ensure(it->second.size != 0u && t.second.size() % it->second.size == 0u, "block not whole structs");
        }
    }
    // A reference merge() cannot follow stays in the register as it is: refuse it here.
    const auto inside = [&fr](std::size_t block, std::uint64_t at) {
        return at < std::max<std::size_t>(fr.types[block].second.size(), 1u);
    };
    // merge() relocates a pointer once per fixup: a second fixup of it would point it elsewhere.
    std::set<std::pair<std::uint32_t, std::uint32_t>> seen;
    for (const auto& [bt, bo] : fr.fix) {
        ensure(bt < fr.types.size() && static_cast<std::size_t>(bo) + 8u <= fr.types[bt].second.size(),
               "a fixup outside the fragment");
        ensure(seen.emplace(bt, bo).second, "a fixup given twice");
        const std::uint64_t v = u64(fr.types[bt].second, bo);
        ensure((v & 0xfffffu) >= 1u && (v & 0xfffffu) <= fr.types.size(), "a reference outside the fragment");
        ensure(inside(static_cast<std::size_t>(v & 0xfffffu) - 1u, v >> 20u), "a reference outside its block");
    }
    for (const auto& [ti, at] : fr.recs) {
        ensure(ti < fr.types.size() && inside(ti, at), "a record outside the fragment");
    }
}

// The walk list (a sorted map of 16-byte entries, name64 first) with `entries` added.
[[nodiscard]] inline Bytes walk_merge(View d, const std::vector<Bytes>& entries) {
    using namespace detail;
    const std::vector<Row> b = rows(d);
    ensure(b.size() == 2u && b[0].type == 0x100u && b[1].type == 0x2bf76252u, "not the walk list");
    const std::size_t root = off(b[1].addr);
    const std::uint64_t one = u64(d, root);
    const std::size_t n = u16(d, root + 16u);
    const std::size_t c = u16(d, root + 18u);
    ensure(one == 1u && n == c && n * 16u == b[0].size, "walk list root");
    const std::size_t at0 = off(b[0].addr);
    std::vector<Bytes> e;
    for (std::size_t i = 0; i < n; ++i) {
        e.push_back(slice(d, at0 + 16u * i, 16u));
    }
    for (const Bytes& x : entries) {
        ensure(x.size() == 16u, "a walk entry is 16 bytes");
        const bool have = std::any_of(e.begin(), e.end(), [&x](const Bytes& y) {
            return std::equal(y.begin(), y.begin() + 8, x.begin());
        });
        if (!have) {
            e.push_back(x);
        }
    }
    std::stable_sort(e.begin(), e.end(), [](const Bytes& x, const Bytes& y) { return u64(x, 0u) < u64(y, 0u); });
    const std::size_t m = e.size();
    if (m == n) {
        return Bytes(d.begin(), d.end());
    }
    Bytes out(d.begin(), d.end());
    pad(out, 16u);
    const std::size_t at = out.size();
    for (const Bytes& x : e) {
        append(out, x);
    }
    const std::size_t tab = out.size();
    std::vector<Row> all = b;
    all.push_back(Row{0x100u, 16u * m, B + at});
    for (const Row& x : all) {
        push32(out, x.type);
        push32(out, static_cast<std::uint32_t>(x.size));
        push64(out, x.addr);
    }
    put64(out, 0x38u, B + tab);
    put16(out, 0x4cu, 3u);
    put64(out, root, 1u);
    put64(out, root + 8u, 3u);
    put16(out, root + 16u, static_cast<std::uint16_t>(m));
    put16(out, root + 18u, static_cast<std::uint16_t>(m));
    return unify(out, d.size(), {root + 8u}, {0x100u});
}

}  // namespace reg

// ---- the vehicle content list and the PSIN / RBF0 / XML lists (vc.rs) -----------------------

namespace vc {

// Jenkins one-at-a-time of the ASCII-lowercased name.
[[nodiscard]] inline std::uint32_t joaat(std::string_view s) noexcept {
    std::uint32_t h = 0u;
    for (char ch : s) {
        if (ch >= 'A' && ch <= 'Z') {
            ch = static_cast<char>(ch - 'A' + 'a');
        }
        h += static_cast<std::uint8_t>(ch);
        h += h << 10u;
        h ^= h >> 6u;
    }
    h += h << 3u;
    h ^= h >> 11u;
    return h + (h << 15u);
}

// The PSIN CHKS fold (seed 0x3FAC7125, bytes sign-extended).
[[nodiscard]] inline std::uint32_t checksum(View d) noexcept {
    std::uint32_t h = 0x3FAC7125u;
    for (const std::uint8_t c : d) {
        h += static_cast<std::uint32_t>(static_cast<std::int32_t>(static_cast<std::int8_t>(c)));
        h += h << 10u;
        h ^= h >> 6u;
    }
    h += h << 3u;
    h ^= h >> 11u;
    return h + (h << 15u);
}

struct Psin {
    Bytes head;
    std::vector<Bytes> blocks;
    Bytes rest;
};

[[nodiscard]] inline Psin parse(View d) {
    using namespace detail;
    ensure(d.size() > 16u && std::memcmp(d.data(), "PSIN", 4u) == 0, "not a PSIN file");
    const std::size_t size = be32(d, 4u);
    ensure(size <= d.size(), "PSIN size");
    std::size_t at = 8u;
    std::vector<std::size_t> sizes;
    for (;;) {
        ensure(at + 24u <= d.size(), "PSIN head");
        const std::size_t s = u32(d, at + 4u);
        const std::uint64_t pad_word = u64(d, at + 8u);
        sizes.push_back(s);
        at += 16u;
        bool seventy = true;
        for (std::size_t i = 0; i < 8u; ++i) {
            seventy = seventy && d[at + i] == 0x70u;
        }
        if (seventy || pad_word != 0xAAAAAAAAAAAAAAAAull) {
            break;
        }
    }
    Psin p;
    p.head = slice(d, 0u, at);
    for (const std::size_t s : sizes) {
        const std::size_t start = round_up(at, 16u);
        ensure(start + s <= size, "PSIN block");
        p.blocks.push_back(slice(d, start, s));
        at = start + s;
    }
    p.rest = range(d, size, d.size());
    return p;
}

[[nodiscard]] inline Bytes build(const Psin& p) {
    using namespace detail;
    Bytes out = p.head;
    for (std::size_t k = 0; k < p.blocks.size(); ++k) {
        put32(out, 8u + 16u * k + 4u, static_cast<std::uint32_t>(p.blocks[k].size()));
    }
    for (std::size_t k = 0; k < p.blocks.size(); ++k) {
        const std::size_t n = (16u - out.size() % 16u) % 16u;
        out.insert(out.end(), n, k == 0u ? std::uint8_t{0x70u} : std::uint8_t{0u});
        append(out, p.blocks[k]);
    }
    out.resize(round_up(out.size(), 16u), 0u);
    put_be32(out, 4u, static_cast<std::uint32_t>(out.size()));
    append(out, p.rest);
    std::optional<std::size_t> c;
    for (std::size_t i = out.size() >= 4u ? out.size() - 4u + 1u : 0u; i > 0u; --i) {
        if (std::memcmp(out.data() + i - 1u, "CHKS", 4u) == 0) {
            c = i - 1u;
            break;
        }
    }
    if (!c) {
        fail("no CHKS");
    }
    ensure(be32(out, *c + 4u) == 20u, "CHKS size");
    need(out, *c + 8u, 8u);
    std::fill(out.begin() + static_cast<std::ptrdiff_t>(*c + 8u), out.begin() + static_cast<std::ptrdiff_t>(*c + 16u),
              std::uint8_t{0u});
    const std::uint32_t total = checksum(out);
    const auto len = static_cast<std::uint32_t>(out.size());
    put_be32(out, *c + 8u, len);
    put_be32(out, *c + 12u, total);
    return out;
}

namespace detail {

using namespace table_merge::detail;

struct Arr {
    std::size_t n = 0u;
    std::size_t tb = 0u;
    std::size_t to = 0u;
};

[[nodiscard]] inline Arr arr(const Psin& p, std::size_t bi, std::size_t o) {
    ensure(bi >= 1u && bi <= p.blocks.size(), "no such PSIN block");
    const Bytes& b = p.blocks[bi - 1u];
    const std::size_t n = u32(b, o);
    const std::uint64_t q = u64(b, o + 8u);
    ensure((q & 0xfffffu) >= 1u && (q & 0xfffffu) <= p.blocks.size(), "a null array");
    return Arr{n, static_cast<std::size_t>(q & 0xfffffu) - 1u, static_cast<std::size_t>(q >> 20u)};
}

[[nodiscard]] inline std::vector<Bytes> items(const Psin& p, std::size_t bi, std::size_t o, std::size_t size) {
    const Arr a = arr(p, bi, o);
    std::vector<Bytes> out;
    for (std::size_t i = 0; i < a.n; ++i) {
        out.push_back(slice(p.blocks[a.tb], a.to + size * i, size));
    }
    return out;
}

[[nodiscard]] inline std::string text(const Psin& p, View raw) {
    need(raw, 0u, 16u);
    if (raw[15] >= 0x80u) {
        const std::size_t l = raw[15] & 0x7fu;
        const Bytes s = slice(raw, 0u, l);
        return std::string(s.begin(), s.end());
    }
    const std::uint64_t v = u64(raw, 0u);
    const std::size_t l = u16(raw, 8u);
    ensure((v & 0xfffffu) >= 1u && (v & 0xfffffu) <= p.blocks.size(), "a name outside the blocks");
    const Bytes s = slice(p.blocks[static_cast<std::size_t>(v & 0xfffffu) - 1u], static_cast<std::size_t>(v >> 20u), l);
    return std::string(s.begin(), s.end());
}

inline void grow(Psin& p, std::size_t bi, std::size_t o, std::size_t size, const std::vector<Bytes>& add) {
    if (add.empty()) {
        return;
    }
    const Arr a = arr(p, bi, o);
    const std::vector<Bytes> old = items(p, bi, o, size);
    Bytes& z = p.blocks[a.tb];
    z.resize(round_up(z.size(), 16u), 0u);
    const std::size_t at = z.size();
    for (const Bytes& x : old) {
        append(z, x);
    }
    for (const Bytes& x : add) {
        append(z, x);
    }
    const auto m = static_cast<std::uint32_t>(a.n + add.size());
    Bytes& b = p.blocks[bi - 1u];
    put32(b, o, m);
    put32(b, o + 4u, m);
    put64(b, o + 8u, (static_cast<std::uint64_t>(a.tb) + 1u) | (static_cast<std::uint64_t>(at) << 20u));
}

[[nodiscard]] inline Bytes inline_name(std::string_view s) {
    if (s.empty() || s.size() > 15u) {
        fail("vehicle name \"" + std::string(s) + "\": 1 to 15 characters");
    }
    Bytes v(s.begin(), s.end());
    v.resize(15u, 0u);
    v.push_back(static_cast<std::uint8_t>(0x80u | s.size()));
    return v;
}

}  // namespace detail

// The vehicles a content list names.
[[nodiscard]] inline std::vector<std::string> names(View data) {
    const Psin p = parse(data);
    std::vector<std::string> out;
    for (const Bytes& r : detail::items(p, 5u, 64u, 16u)) {
        out.push_back(detail::text(p, r));
    }
    return out;
}

// The content list `data` with `cars` added (those it names already are left alone):
// each is named in the vehicles list (block 5 +64), the lights/sheets list (block 2 +32)
// and the hash list (block 1 +8). Grown lists go to the end of their block.
[[nodiscard]] inline Bytes content_merge(View data, const std::vector<std::string>& cars_in) {
    using namespace detail;
    Psin p = parse(data);
    std::vector<std::string> have;
    for (const Bytes& r : items(p, 5u, 64u, 16u)) {
        have.push_back(text(p, r));
    }
    std::vector<std::string> cars;
    for (const std::string& c : cars_in) {
        if (std::find(have.begin(), have.end(), c) == have.end()) {
            cars.push_back(c);
        }
    }
    if (cars.empty()) {
        return Bytes(data.begin(), data.end());
    }
    std::vector<std::string> lights;
    for (const Bytes& r : items(p, 2u, 32u, 16u)) {
        lights.push_back(text(p, r));
    }
    std::vector<std::uint32_t> hashes;
    for (const Bytes& r : items(p, 1u, 8u, 4u)) {
        hashes.push_back(u32(r, 0u));
    }
    std::vector<Bytes> a;
    std::vector<Bytes> b;
    std::vector<Bytes> h;
    for (const std::string& c : cars) {
        a.push_back(inline_name(c));
    }
    for (const std::string& c : cars) {
        if (std::find(lights.begin(), lights.end(), c) == lights.end()) {
            b.push_back(inline_name(c));
        }
    }
    for (const std::string& c : cars) {
        const std::uint32_t x = joaat(c);
        if (std::find(hashes.begin(), hashes.end(), x) == hashes.end()) {
            Bytes v;
            push32(v, x);
            h.push_back(std::move(v));
        }
    }
    grow(p, 5u, 64u, 16u, a);
    grow(p, 2u, 32u, 16u, b);
    grow(p, 1u, 8u, 4u, h);
    return build(p);
}

namespace detail {

[[nodiscard]] inline std::size_t rd(View f, std::size_t& at) {
    ensure(at + 4u <= f.size(), "fragment cut short");
    const std::uint32_t v = u32(f, at);
    at += 4u;
    return v;
}

}  // namespace detail

// Adds one append fragment ("S21PSIN1") to `p`. Throws and leaves `p` unspecified on error;
// psin_append() applies it to a copy.
inline void psin_fragment(Psin& p, View f) {
    using namespace detail;
    ensure(f.size() >= 24u && std::memcmp(f.data(), "S21PSIN1", 8u) == 0, "not a PSIN fragment");
    std::size_t at = 8u;
    const std::size_t nb = rd(f, at);
    const std::size_t nf = rd(f, at);
    const std::size_t na = rd(f, at);
    const std::size_t nm = rd(f, at);
    std::vector<std::pair<std::size_t, Bytes>> parts;
    for (std::size_t i = 0; i < nb; ++i) {
        const std::size_t blk = rd(f, at);
        const std::size_t n = rd(f, at);
        ensure(blk < p.blocks.size() && at + n <= f.size(), "fragment block");
        parts.emplace_back(blk, slice(f, at, n));
        at += n;
    }
    // Where each given block's part starts, and how long it is.
    std::unordered_map<std::size_t, std::pair<std::size_t, std::size_t>> base;
    for (const auto& part : parts) {
        base[part.first] = {p.blocks[part.first].size(), part.second.size()};
    }
    const auto r = [&base](std::size_t tb, std::size_t to) -> std::uint64_t {
        const auto it = base.find(tb);
        ensure(it != base.end(), "fixup to a block not given");
        // The same bound check_fragment() puts on a register reference.
        ensure(to < std::max<std::size_t>(it->second.second, 1u), "fixup to past the part given");
        return (static_cast<std::uint64_t>(tb) + 1u) | (static_cast<std::uint64_t>(it->second.first + to) << 20u);
    };
    for (std::size_t i = 0; i < nf; ++i) {
        const std::size_t blk = rd(f, at);
        const std::size_t o = rd(f, at);
        const std::size_t tb = rd(f, at);
        const std::size_t to = rd(f, at);
        const std::uint64_t v = r(tb, to);
        const auto z = std::find_if(parts.begin(), parts.end(), [blk](const auto& x) { return x.first == blk; });
        ensure(z != parts.end(), "fixup in a block not given");
        ensure(o + 8u <= z->second.size(), "fixup outside");
        put64(z->second, o, v);
    }
    for (const auto& [blk, z] : parts) {
        append(p.blocks[blk], z);
    }
    const auto items_with_fixups = [&](std::size_t size, std::size_t n) {
        ensure(at + size * n <= f.size(), "fragment array");
        Bytes it = slice(f, at, size * n);
        at += size * n;
        for (std::size_t i = 0; i < n; ++i) {
            const std::size_t k = rd(f, at);
            for (std::size_t x = 0; x < k; ++x) {
                const std::size_t o = rd(f, at);
                const std::size_t tb = rd(f, at);
                const std::size_t to = rd(f, at);
                const std::uint64_t v = r(tb, to);
                ensure(i * size + o + 8u <= it.size(), "fixup outside");
                put64(it, i * size + o, v);
            }
        }
        return it;
    };
    for (std::size_t i = 0; i < na; ++i) {
        const std::size_t ab = rd(f, at);
        const std::size_t ao = rd(f, at);
        const std::size_t size = rd(f, at);
        const std::size_t n = rd(f, at);
        ensure(at + size * n <= f.size(), "fragment array");
        const Bytes it = items_with_fixups(size, n);
        const Arr a = arr(p, ab + 1u, ao);
        ensure(a.to + a.n * size == p.blocks[a.tb].size(), "the array is not at its block's end");
        append(p.blocks[a.tb], it);
        const auto m = static_cast<std::uint32_t>(a.n + n);
        Bytes& b = p.blocks[ab];
        put32(b, ao, m);
        put32(b, ao + 4u, m);
    }
    // Arrays (u64 pointer, u16 count, u16 capacity) moved to their block's end with the items.
    for (std::size_t i = 0; i < nm; ++i) {
        const std::size_t rb = rd(f, at);
        const std::size_t ro = rd(f, at);
        const std::size_t size = rd(f, at);
        const std::size_t n = rd(f, at);
        const std::size_t align = rd(f, at);
        ensure(rb < p.blocks.size() && ro + 12u <= p.blocks[rb].size() && at + size * n <= f.size() && align > 0u,
               "fragment moving array");
        const Bytes it = items_with_fixups(size, n);
        const std::uint64_t q = u64(p.blocks[rb], ro);
        const std::size_t c = u16(p.blocks[rb], ro + 8u);
        ensure((q & 0xfffffu) >= 1u, "a null array");
        const std::size_t tb = static_cast<std::size_t>(q & 0xfffffu) - 1u;
        std::size_t to = static_cast<std::size_t>(q >> 20u);
        ensure(tb < p.blocks.size() && to + c * size <= p.blocks[tb].size(), "moving array outside its block");
        if (to + c * size == p.blocks[tb].size()) {
            append(p.blocks[tb], it);  // already moved by another vehicle
        } else {
            const Bytes old = slice(p.blocks[tb], to, c * size);
            const std::size_t padding = (align - p.blocks[tb].size() % align) % align;
            p.blocks[tb].insert(p.blocks[tb].end(), padding, std::uint8_t{0u});
            to = p.blocks[tb].size();
            append(p.blocks[tb], old);
            append(p.blocks[tb], it);
        }
        const auto m = static_cast<std::uint16_t>(c + n);
        Bytes& b = p.blocks[rb];
        put64(b, ro, (static_cast<std::uint64_t>(tb) + 1u) | (static_cast<std::uint64_t>(to) << 20u));
        put16(b, ro + 8u, m);
        put16(b, ro + 10u, m);
    }
    ensure(at == f.size(), "fragment of the wrong length");
}

// A PSIN file with append fragments ("S21PSIN1") added (psin_append).
[[nodiscard]] inline Bytes psin_append(View data, const std::vector<Bytes>& frags) {
    Psin p = parse(data);
    for (const Bytes& f : frags) {
        psin_fragment(p, f);
    }
    return build(p);
}

// End of the last top-level <Item> of the XML list after <data> (and its line end).
[[nodiscard]] inline std::size_t last_item_end(View d) {
    using namespace detail;
    const auto starts = [&d](std::size_t i, std::string_view s) {
        return i <= d.size() && d.size() - i >= s.size() && std::memcmp(d.data() + i, s.data(), s.size()) == 0;
    };
    std::optional<std::size_t> s0;
    for (std::size_t i = 0; i + 6u <= d.size(); ++i) {
        if (starts(i, "<data>")) {
            s0 = i + 6u;
            break;
        }
    }
    if (!s0) {
        fail("no <data>");
    }
    int depth = 0;
    std::optional<std::size_t> end;
    std::size_t i = *s0;
    while (i < d.size()) {
        if (starts(i, "<Item />")) {
            i += 8u;
            continue;
        }
        if (starts(i, "<Item>")) {
            ++depth;
            i += 6u;
            continue;
        }
        if (starts(i, "</Item>")) {
            --depth;
            i += 7u;
            if (depth == 0) {
                std::size_t e = i;
                if (starts(e, "\r\n")) {
                    e += 2u;
                }
                end = e;
            }
            if (depth < 0) {
                break;
            }
            continue;
        }
        if (depth == 0 && starts(i, "</")) {
            break;
        }
        ++i;
    }
    if (!end) {
        fail("no item in the list");
    }
    return *end;
}

// The tints (XML) with the parts' items after the last one.
[[nodiscard]] inline Bytes tints_merge(View base, const std::vector<Bytes>& parts) {
    const std::size_t z = last_item_end(base);
    Bytes out(base.begin(), base.begin() + static_cast<std::ptrdiff_t>(z));
    for (const Bytes& p : parts) {
        detail::append(out, p);
    }
    out.insert(out.end(), base.begin() + static_cast<std::ptrdiff_t>(z), base.end());
    return out;
}

// The builder's tints step: the stock list without its lines' indentation (room for the
// items in the same size), the parts added, and the result no larger than the stock list.
[[nodiscard]] inline Bytes tints_table(View game_own, const std::vector<Bytes>& parts) {
    Bytes base;
    std::size_t start = 0u;
    for (;;) {
        std::size_t stop = start;
        while (stop < game_own.size() && game_own[stop] != '\n') {
            ++stop;
        }
        std::size_t k = start;
        while (k < stop && (game_own[k] == ' ' || game_own[k] == '\t')) {
            ++k;
        }
        base.insert(base.end(), game_own.begin() + static_cast<std::ptrdiff_t>(k),
                    game_own.begin() + static_cast<std::ptrdiff_t>(stop));
        if (stop == game_own.size()) {
            break;
        }
        base.push_back('\n');
        start = stop + 1u;
    }
    Bytes out = tints_merge(base, parts);
    detail::ensure(out.size() <= game_own.size(), "tints: the items do not fit in the game's size");
    return out;
}

// The rig set manager (RBF0) with the parts' items before its last 4 bytes.
[[nodiscard]] inline Bytes rig_merge(View base, const std::vector<Bytes>& parts) {
    detail::ensure(base.size() > 8u && std::memcmp(base.data(), "RBF0", 4u) == 0 &&
                       base[base.size() - 4u] == 0xffu && base[base.size() - 3u] == 0xffu &&
                       base[base.size() - 2u] == 0xffu && base[base.size() - 1u] == 0xffu,
                   "not the rig set manager");
    const std::size_t n = base.size() - 4u;
    Bytes out(base.begin(), base.begin() + static_cast<std::ptrdiff_t>(n));
    for (const Bytes& p : parts) {
        detail::append(out, p);
    }
    out.insert(out.end(), base.begin() + static_cast<std::ptrdiff_t>(n), base.end());
    return out;
}

}  // namespace vc

// ---- the tables vise-vfs serves --------------------------------------------------------------

enum class Kind : std::uint8_t { Register, Vehicles, Models, Walk, Tints, Rig, Rims, Handling };

// The stock entries the builder merges into (main.rs MERGED, CONTENT and SHARED): where
// they live, their entry number, and whether the archive keeps them as a resource.
struct TableInfo {
    Kind kind;
    std::string_view name;      // the manifest's name for it
    std::string_view archive;   // title archive (for the docs and the log)
    std::uint64_t nested;       // nested archive inside it, 0 for none
    std::uint64_t entry;        // entry number
    bool typed;                 // the builder's type 11 (a .zmt streaming entry)
    bool resource;              // RSC8 resource (the builder gives it a virtual size)
};

inline constexpr std::array<TableInfo, 8> kTables{{
    {Kind::Register, "register", "packs.rpf", 0x323df7ea46ec4c21ull, 0x6c515f365f7bdf08ull, true, true},
    {Kind::Vehicles, "vehicles", "packs.rpf", 0x323df7ea46ec4c21ull, 0xfbdbcf412c1e487full, true, false},
    {Kind::Models, "models", "levels.rpf", 0x3a60648d1eaddf1eull, 0x92769c3150ab96c9ull, true, false},
    {Kind::Walk, "walk", "navmeshes.rpf", 0xf657f29853e656afull, 0x9cb6b7b081fcd2d2ull, true, true},
    {Kind::Tints, "tints", "common.rpf", 0u, 0x247939e0c7e03c72ull, false, false},
    {Kind::Rig, "rig", "anim.rpf", 0u, 0x27b40c11f3f04259ull, true, false},
    {Kind::Rims, "rims", "levels.rpf", 0xa82304007614c489ull, 0xa95e3468b8ac9fcaull, true, false},
    {Kind::Handling, "handling", "data.rpf", 0u, 0xffa84d3f6db63be3ull, true, false},
}};

[[nodiscard]] inline const TableInfo* find_table(std::string_view name) noexcept {
    for (const TableInfo& t : kTables) {
        if (t.name == name) {
            return &t;
        }
    }
    return nullptr;
}

[[nodiscard]] inline const TableInfo* find_table(Kind kind) noexcept {
    for (const TableInfo& t : kTables) {
        if (t.kind == kind) {
            return &t;
        }
    }
    return nullptr;
}

[[nodiscard]] inline const TableInfo* find_table_entry(std::uint64_t entry) noexcept {
    for (const TableInfo& t : kTables) {
        if (t.entry == entry) {
            return &t;
        }
    }
    return nullptr;
}

// The loose form of an entry: an RSC8 resource (16-byte header, then the system page;
// no graphics pages) or plain bytes. Diffs and merges work on `body`.
struct LooseEntry {
    bool resource = false;
    std::array<std::uint8_t, 16> header{};
    Bytes body;
};

[[nodiscard]] inline LooseEntry split_loose(View file) {
    using namespace detail;
    LooseEntry e;
    if (file.size() >= 16u && std::memcmp(file.data(), "RSC8", 4u) == 0) {
        const std::uint32_t sys = u32(file, 8u);
        const std::uint32_t gfx = u32(file, 12u);
        const std::size_t sys_size = sys & 0x7FFFFFF0u;
        ensure((gfx & 0xFFFFFFF0u) == 0u, "an RSC8 resource with graphics pages");
        ensure(file.size() >= 16u + sys_size, "RSC8 resource cut short");
        e.resource = true;
        std::copy(file.begin(), file.begin() + 16, e.header.begin());
        e.body = slice(file, 16u, sys_size);
    } else {
        e.body.assign(file.begin(), file.end());
    }
    return e;
}

// `body` in the form of `like`: under its RSC8 header with the system page size updated.
[[nodiscard]] inline Bytes join_loose(const LooseEntry& like, View body) {
    using namespace detail;
    if (!like.resource) {
        return Bytes(body.begin(), body.end());
    }
    ensure(body.size() % 16u == 0u && body.size() <= 0x7FFFFFF0u, "an RSC8 system page of a bad size");
    Bytes out(like.header.begin(), like.header.end());
    const std::uint32_t sys = u32(out, 8u);
    put32(out, 8u, (sys & ~0x7FFFFFF0u) | static_cast<std::uint32_t>(body.size()));
    append(out, body);
    return out;
}

// ---- manifest --------------------------------------------------------------------------------

inline constexpr char kSchemaId[] = "vise.table_merge.v1";
inline constexpr char kManifestName[] = "tables.json";
inline constexpr std::size_t kMaxManifestBytes = 1u << 20;
inline constexpr std::size_t kMaxItems = 256u;
inline constexpr std::uint64_t kMaxFileBytes = 64ull << 20;
using package_paths::kMaxPathBytes;
using package_paths::normalize_relative;
inline constexpr std::size_t kMaxMessages = 64u;

struct PartDecl {
    Kind kind = Kind::Models;
    std::string data;
    std::size_t index = 0u;
};

struct DiffDecl {
    std::uint64_t entry = 0u;
    std::string ext = "zmt";
    std::string file;          // the title archive holding the entry; empty for a table
    std::uint64_t nested = 0u;  // nested archive inside `file`, 0 for none
    std::string data;
    std::size_t index = 0u;
};

struct Manifest {
    std::vector<std::string> vehicles;
    std::string reg;  // "register": a S21REG01 fragment; empty when absent
    std::vector<PartDecl> parts;
    std::vector<DiffDecl> diffs;
};

struct ParseResult {
    bool ok = false;
    std::string error;
    Manifest manifest;
};

// A vehicle name the content list can hold inline: 1 to 15 printable ASCII characters.
[[nodiscard]] inline bool valid_vehicle_name(std::string_view s) noexcept {
    if (s.empty() || s.size() > 15u) {
        return false;
    }
    return std::all_of(s.begin(), s.end(), [](char c) { return c > 0x20 && c < 0x7F; });
}

// `0x` and 16 hex digits (either case), nonzero.
[[nodiscard]] inline bool parse_entry_number(std::string_view s, std::uint64_t& out) noexcept {
    out = 0u;
    if (s.size() != 18u || s[0] != '0' || (s[1] != 'x' && s[1] != 'X')) {
        return false;
    }
    for (const char c : s.substr(2u)) {
        std::uint64_t digit = 0u;
        if (c >= '0' && c <= '9') {
            digit = static_cast<std::uint64_t>(c - '0');
        } else if (c >= 'a' && c <= 'f') {
            digit = static_cast<std::uint64_t>(c - 'a') + 10u;
        } else if (c >= 'A' && c <= 'F') {
            digit = static_cast<std::uint64_t>(c - 'A') + 10u;
        } else {
            return false;
        }
        out = (out << 4u) | digit;
    }
    return out != 0u;
}

// A streaming file extension: 1 to 8 lowercase letters or digits.
[[nodiscard]] inline bool valid_ext(std::string_view s) noexcept {
    return !s.empty() && s.size() <= 8u &&
           std::all_of(s.begin(), s.end(), [](char c) { return (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9'); });
}

namespace detail {

using JsonValue = xml_patch::detail::JsonValue;

[[nodiscard]] inline bool only_keys(const JsonValue& object, std::initializer_list<std::string_view> allowed,
                                    std::string& bad) {
    for (const auto& field : object.object) {
        if (std::find(allowed.begin(), allowed.end(), std::string_view(field.first)) == allowed.end()) {
            bad = field.first;
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline bool ends_with_rpf(std::string_view s) noexcept {
    if (s.size() < 5u) {
        return false;
    }
    const std::string_view tail = s.substr(s.size() - 4u);
    return tail[0] == '.' && (tail[1] | 0x20) == 'r' && (tail[2] | 0x20) == 'p' && (tail[3] | 0x20) == 'f';
}

[[nodiscard]] inline const JsonValue* field(const JsonValue& object, std::string_view key) {
    return xml_patch::detail::object_field(object, key);
}

}  // namespace detail

[[nodiscard]] inline ParseResult parse_manifest(std::string_view text) {
    using detail::JsonValue;
    ParseResult result;
    const auto fail = [&result](std::string message) {
        result.ok = false;
        result.error = std::move(message);
        result.manifest = Manifest{};
        return result;
    };
    if (text.size() > kMaxManifestBytes) {
        return fail("manifest larger than 1 MiB");
    }
    if (text.size() >= 3u && static_cast<unsigned char>(text[0]) == 0xEFu &&
        static_cast<unsigned char>(text[1]) == 0xBBu && static_cast<unsigned char>(text[2]) == 0xBFu) {
        text.remove_prefix(3u);
    }
    xml_patch::detail::JsonParser parser;
    parser.input = text;
    JsonValue root;
    if (!parser.parse_value(root, 0u)) {
        return fail(parser.error);
    }
    parser.skip_ws();
    if (parser.index != text.size()) {
        return fail("JSON: trailing characters");
    }
    if (root.type != JsonValue::Type::Object) {
        return fail("the manifest must be a JSON object");
    }
    std::string bad;
    if (!detail::only_keys(root, {"schema", "description", "vehicles", "register", "parts", "diffs"}, bad)) {
        return fail("unknown key '" + bad + "'");
    }
    const JsonValue* schema = detail::field(root, "schema");
    if (schema == nullptr || schema->type != JsonValue::Type::String || schema->text != kSchemaId) {
        return fail(std::string("schema must be \"") + kSchemaId + "\"");
    }
    if (const JsonValue* d = detail::field(root, "description"); d != nullptr && d->type != JsonValue::Type::String) {
        return fail("description: must be a string");
    }
    Manifest& m = result.manifest;
    std::string error;
    if (const JsonValue* v = detail::field(root, "vehicles"); v != nullptr) {
        if (v->type != JsonValue::Type::Array || v->array.size() > kMaxItems) {
            return fail("vehicles: must be an array of at most 256 names");
        }
        for (std::size_t i = 0; i < v->array.size(); ++i) {
            const JsonValue& n = v->array[i];
            if (n.type != JsonValue::Type::String || !valid_vehicle_name(n.text)) {
                return fail("vehicles[" + std::to_string(i) + "]: 1 to 15 printable ASCII characters, no space");
            }
            if (std::find(m.vehicles.begin(), m.vehicles.end(), n.text) == m.vehicles.end()) {
                m.vehicles.push_back(n.text);
            }
        }
    }
    if (const JsonValue* r = detail::field(root, "register"); r != nullptr) {
        if (r->type != JsonValue::Type::String || !normalize_relative(r->text, m.reg, error)) {
            return fail("register: " + (r->type != JsonValue::Type::String ? std::string("must be a string") : error));
        }
    }
    if (const JsonValue* parts = detail::field(root, "parts"); parts != nullptr) {
        if (parts->type != JsonValue::Type::Array || parts->array.size() > kMaxItems) {
            return fail("parts: must be an array of at most 256 items");
        }
        for (std::size_t i = 0; i < parts->array.size(); ++i) {
            const JsonValue& item = parts->array[i];
            const std::string where = "parts[" + std::to_string(i) + "]: ";
            if (item.type != JsonValue::Type::Object) {
                return fail(where + "must be an object");
            }
            if (!detail::only_keys(item, {"table", "data", "note"}, bad)) {
                return fail(where + "unknown key '" + bad + "'");
            }
            PartDecl decl;
            decl.index = i;
            const JsonValue* table = detail::field(item, "table");
            const TableInfo* info =
                table != nullptr && table->type == JsonValue::Type::String ? find_table(table->text) : nullptr;
            if (info == nullptr || info->kind == Kind::Register || info->kind == Kind::Vehicles) {
                return fail(where + "table: one of models, walk, tints, rig, rims, handling");
            }
            decl.kind = info->kind;
            const JsonValue* data = detail::field(item, "data");
            if (data == nullptr || data->type != JsonValue::Type::String ||
                !normalize_relative(data->text, decl.data, error)) {
                return fail(where + "data: " + (data == nullptr || data->type != JsonValue::Type::String
                                                    ? std::string("must be a string")
                                                    : error));
            }
            if (const JsonValue* note = detail::field(item, "note");
                note != nullptr && note->type != JsonValue::Type::String) {
                return fail(where + "note: must be a string");
            }
            m.parts.push_back(std::move(decl));
        }
    }
    if (const JsonValue* diffs = detail::field(root, "diffs"); diffs != nullptr) {
        if (diffs->type != JsonValue::Type::Array || diffs->array.size() > kMaxItems) {
            return fail("diffs: must be an array of at most 256 items");
        }
        for (std::size_t i = 0; i < diffs->array.size(); ++i) {
            const JsonValue& item = diffs->array[i];
            const std::string where = "diffs[" + std::to_string(i) + "]: ";
            if (item.type != JsonValue::Type::Object) {
                return fail(where + "must be an object");
            }
            if (!detail::only_keys(item, {"entry", "ext", "file", "archive", "data", "note"}, bad)) {
                return fail(where + "unknown key '" + bad + "'");
            }
            DiffDecl decl;
            decl.index = i;
            const JsonValue* entry = detail::field(item, "entry");
            if (entry == nullptr || entry->type != JsonValue::Type::String) {
                return fail(where + "entry: must be \"0x\" and 16 hex digits, or a table name");
            }
            const TableInfo* table = find_table(entry->text);
            if (table != nullptr) {
                decl.entry = table->entry;
            } else if (!parse_entry_number(entry->text, decl.entry)) {
                return fail(where + "entry: must be \"0x\" and 16 hex digits, or a table name");
            } else {
                table = find_table_entry(decl.entry);
            }
            const JsonValue* file = detail::field(item, "file");
            const JsonValue* archive = detail::field(item, "archive");
            if (table != nullptr && (file != nullptr || archive != nullptr)) {
                return fail(where + "file, archive: not given for a table (its archive is known)");
            }
            if (table == nullptr) {
                if (file == nullptr || file->type != JsonValue::Type::String ||
                    !normalize_relative(file->text, decl.file, error)) {
                    return fail(where + "file: the title archive holding the entry, e.g. \"data.rpf\"" +
                                (file != nullptr && file->type == JsonValue::Type::String ? " (" + error + ")"
                                                                                          : std::string()));
                }
                if (!detail::ends_with_rpf(decl.file)) {
                    return fail(where + "file: must name an .rpf archive");
                }
                if (archive != nullptr && (archive->type != JsonValue::Type::String ||
                                           !parse_entry_number(archive->text, decl.nested) || decl.nested == 0u)) {
                    return fail(where + "archive: must be \"0x\" and 16 hex digits (the nested archive's key)");
                }
            }
            if (const JsonValue* ext = detail::field(item, "ext"); ext != nullptr) {
                if (ext->type != JsonValue::Type::String || !valid_ext(ext->text)) {
                    return fail(where + "ext: 1 to 8 lowercase letters or digits");
                }
                decl.ext = ext->text;
            }
            const JsonValue* data = detail::field(item, "data");
            if (data == nullptr || data->type != JsonValue::Type::String ||
                !normalize_relative(data->text, decl.data, error)) {
                return fail(where + "data: " + (data == nullptr || data->type != JsonValue::Type::String
                                                    ? std::string("must be a string")
                                                    : error));
            }
            if (const JsonValue* note = detail::field(item, "note");
                note != nullptr && note->type != JsonValue::Type::String) {
                return fail(where + "note: must be a string");
            }
            m.diffs.push_back(std::move(decl));
        }
    }
    if (m.vehicles.empty() && m.reg.empty() && m.parts.empty() && m.diffs.empty()) {
        return fail("nothing to merge: give vehicles, register, parts or diffs");
    }
    result.ok = true;
    return result;
}

// ---- loader ----------------------------------------------------------------------------------

// `tables/` of one active package, in package order `(load_order, id)`.
struct PackageTables {
    std::string id;
    std::filesystem::path dir;
};

// Where a stock entry lies in the title.
struct StockRef {
    std::string file;           // archive in the title's folder, e.g. "packs.rpf"
    std::uint64_t nested = 0u;  // nested archive inside it, 0 for none
    std::uint64_t entry = 0u;

    [[nodiscard]] bool operator==(const StockRef&) const = default;
    [[nodiscard]] std::string describe() const;
};

// Reads a stock entry in its loose form (an RSC8 resource under its header, else its
// bytes) and the extension of its type (empty when it has none). Returns false with
// `why` set when it cannot.
using StockReader = std::function<bool(const StockRef& ref, Bytes& loose, std::string& ext, std::string& why)>;

// A StockReader over the title's archives.
[[nodiscard]] inline StockReader title_reader(rpf9::Title& title, std::size_t limit) {
    return [&title, limit](const StockRef& ref, Bytes& loose, std::string& ext, std::string& why) {
        try {
            loose = title.read(ref.file, ref.nested, ref.entry, limit, ext);
            return true;
        } catch (const std::exception& ex) {
            why = ex.what();
            return false;
        }
    };
}

// One merged entry, to be served in place of the stock one.
struct BuiltEntry {
    std::uint64_t entry = 0u;
    std::string ext;
    Bytes bytes;

    [[nodiscard]] std::string file_name() const {
        return "0x" + detail::hex64(entry) + "." + ext;
    }
};

struct LoadReport {
    std::size_t manifests = 0u;
    std::size_t bad_manifests = 0u;
    std::size_t applied = 0u;  // diffs, fragments, parts and vehicle names merged
    std::size_t skipped = 0u;
    std::size_t entries = 0u;  // merged entries served
    std::vector<std::string> messages;  // one per skip
    std::vector<std::string> built;     // one per merged entry
    std::size_t dropped_messages = 0u;

    void note(std::string message) {
        if (messages.size() < kMaxMessages) {
            messages.push_back(std::move(message));
        } else {
            ++dropped_messages;
        }
    }
};

namespace detail {

// A regular file, not a symbolic link, no larger than `limit`, read whole.
using package_paths::path_utf8;
using package_paths::utf8_path;

[[nodiscard]] inline bool read_plain(const std::filesystem::path& p, std::uint64_t limit, Bytes& out,
                                     std::string& why) {
    std::error_code ec;
    const auto st = std::filesystem::symlink_status(p, ec);
    if (ec || !std::filesystem::exists(st)) {
        why = "missing";
        return false;
    }
    if (std::filesystem::is_symlink(st) || vise::mod_package::is_link_or_reparse_point(p) ||
        !std::filesystem::is_regular_file(st)) {
        why = "not a plain file";
        return false;
    }
    const auto size = std::filesystem::file_size(p, ec);
    if (ec) {
        why = "unreadable";
        return false;
    }
    if (size == 0u || size > limit) {
        why = "empty or larger than " + std::to_string(limit >> 20u) + " MiB";
        return false;
    }
    std::ifstream in(p, std::ios::binary);
    out.assign(static_cast<std::size_t>(size), 0u);
    if (!in.read(reinterpret_cast<char*>(out.data()), static_cast<std::streamsize>(size))) {
        why = "unreadable";
        return false;
    }
    return true;
}

// A data file inside `dir`, with no link or reparse point on the way down and still
// inside `dir` once resolved.
[[nodiscard]] inline bool read_contained(const std::filesystem::path& dir, std::string_view rel, Bytes& out,
                                         std::string& why) {
    const std::filesystem::path path = dir / utf8_path(rel);
    if (!package_paths::contained_data_file(dir, rel, path)) {
        why = "missing, reached through a link or outside tables/";
        return false;
    }
    return read_plain(path, kMaxFileBytes, out, why);
}

struct Contribution {
    std::string label;  // "<id> diffs[2] (sheet.s21diff)"
    std::string package;
    Bytes bytes;
    StockRef ref;     // a diff's stock entry
    std::string ext;  // a diff's extension, as its manifest gives it
};

struct Target {
    std::string ext;
    StockRef ref;
    bool located = false;
    std::vector<Contribution> diffs;
    std::vector<Contribution> fragments;   // register
    std::vector<Contribution> parts;       // models, walk, tints, rig, rims, handling
    std::vector<std::pair<std::string, std::string>> vehicles;  // name, package
};

[[nodiscard]] inline std::string join_packages(const std::vector<std::string>& ids) {
    std::vector<std::string> seen;
    std::string out;
    for (const std::string& id : ids) {
        if (std::find(seen.begin(), seen.end(), id) != seen.end()) {
            continue;
        }
        seen.push_back(id);
        if (!out.empty()) {
            out += ", ";
        }
        out += id;
    }
    return out;
}

}  // namespace detail

inline std::string StockRef::describe() const {
    return nested != 0u ? file + "/0x" + detail::hex64(nested) : file;
}

// Whether `a` and `b` name one stock entry. The title's folder is case-insensitive on
// Windows, so `X.rpf` and `x.rpf` are one archive there.
[[nodiscard]] inline bool same_stock(const StockRef& a, const StockRef& b) noexcept {
#ifdef _WIN32
    const auto lower = [](char c) { return c >= 'A' && c <= 'Z' ? static_cast<char>(c - 'A' + 'a') : c; };
    return a.nested == b.nested && a.entry == b.entry &&
           std::equal(a.file.begin(), a.file.end(), b.file.begin(), b.file.end(),
                      [&lower](char x, char y) { return lower(x) == lower(y); });
#else
    return a == b;
#endif
}

// Reads `tables/tables.json` of every package in `packages` (package order, lowest first)
// and merges their contributions into copies of the stock entries `stock` reads from the
// title. Never writes.
//
// Per entry: the stock entry, then every diff in package order (each checked against the
// stock entry's size and FNV-1a; a later diff wins where two change the same bytes), then
// the builder's merge for that table (register fragments, vehicle names, list parts).
// A manifest that does not parse is skipped whole; a contribution that cannot be read or
// does not fit its stock entry is skipped alone, with one message. An entry with nothing
// left to change is not served.
[[nodiscard]] inline std::vector<BuiltEntry> load(const std::vector<PackageTables>& packages,
                                                  const StockReader& stock_reader, LoadReport& report) {
    using namespace detail;
    std::map<std::uint64_t, Target> targets;
    const auto target_for = [&targets](const TableInfo& t) -> Target& {
        Target& x = targets[t.entry];
        x.ext = "zmt";
        x.ref = StockRef{std::string(t.archive), t.nested, t.entry};
        x.located = true;
        return x;
    };
    for (const PackageTables& pkg : packages) {
        const std::filesystem::path manifest = pkg.dir / kManifestName;
        Bytes raw;
        std::string why;
        std::error_code ec;
        if (!std::filesystem::exists(std::filesystem::symlink_status(manifest, ec))) {
            continue;
        }
        ++report.manifests;
        if (!read_plain(manifest, kMaxManifestBytes, raw, why)) {
            ++report.bad_manifests;
            report.note(pkg.id + ": tables/tables.json is " + why + "; skipped");
            continue;
        }
        const ParseResult parsed = parse_manifest(std::string_view(reinterpret_cast<const char*>(raw.data()), raw.size()));
        if (!parsed.ok) {
            ++report.bad_manifests;
            report.note(pkg.id + ": tables/tables.json: " + parsed.error);
            continue;
        }
        const Manifest& m = parsed.manifest;
        const auto read_item = [&](const std::string& where, const std::string& rel, Bytes& out) {
            std::string w;
            if (!read_contained(pkg.dir, rel, out, w)) {
                ++report.skipped;
                report.note(where + ": data file " + rel + " is " + w + "; skipped");
                return false;
            }
            return true;
        };
        for (const std::string& name : m.vehicles) {
            target_for(*find_table(Kind::Vehicles)).vehicles.emplace_back(name, pkg.id);
        }
        if (!m.reg.empty()) {
            Bytes b;
            const std::string where = pkg.id + " register";
            if (read_item(where, m.reg, b)) {
                target_for(*find_table(Kind::Register))
                    .fragments.push_back(Contribution{where + " (" + m.reg + ")", pkg.id, std::move(b), {}, {}});
            }
        }
        for (const PartDecl& part : m.parts) {
            Bytes b;
            const TableInfo& info = *find_table(part.kind);
            const std::string where = pkg.id + " parts[" + std::to_string(part.index) + "] " + std::string(info.name);
            if (!read_item(where, part.data, b)) {
                continue;
            }
            Target& t = target_for(info);
            // The same part from two packages (shared rims) goes in once.
            const bool seen = std::any_of(t.parts.begin(), t.parts.end(),
                                          [&b](const Contribution& c) { return c.bytes == b; });
            if (!seen) {
                t.parts.push_back(Contribution{where + " (" + part.data + ")", pkg.id, std::move(b), {}, {}});
            }
        }
        for (const DiffDecl& diff : m.diffs) {
            Bytes b;
            const std::string where = pkg.id + " diffs[" + std::to_string(diff.index) + "] 0x" + hex64(diff.entry);
            if (!read_item(where, diff.data, b)) {
                continue;
            }
            const TableInfo* info = find_table_entry(diff.entry);
            if (info != nullptr && diff.ext != "zmt") {
                ++report.skipped;
                report.note(where + ": the " + std::string(info->name) + " table is a .zmt entry; skipped");
                continue;
            }
            // An entry that is not a table takes its extension from its stock entry, once read.
            Target& t = info != nullptr ? target_for(*info) : targets[diff.entry];
            t.diffs.push_back(Contribution{where + " (" + diff.data + ")", pkg.id, std::move(b),
                                           StockRef{diff.file, diff.nested, diff.entry}, diff.ext});
        }
    }

    std::vector<BuiltEntry> built;
    for (auto& [entry, t] : targets) {
        const TableInfo* info = find_table_entry(entry);
        // Until its stock entry reads, an entry that is not a table has no extension.
        const auto label_of = [&entry, info](const std::string& ext) {
            const std::string name = "0x" + hex64(entry) + (ext.empty() ? std::string() : "." + ext);
            return info != nullptr ? std::string(info->name) + " " + name : name;
        };
        std::string label = label_of(t.ext);
        const auto skip_all = [&](const std::string& why) {
            const std::size_t contributions =
                t.diffs.size() + t.fragments.size() + t.parts.size() + t.vehicles.size();
            report.skipped += contributions;
            report.note(label + ": " + why + "; " + std::to_string(contributions) + " contribution(s) skipped");
        };
        if (info != nullptr && info->kind == Kind::Tints) {
            // An entry of common.rpf with no type: no entry number reaches it through
            // Layer 2, and serving it means rebuilding common.rpf (see the README).
            skip_all("the tints list is an untyped entry of common.rpf, not a streaming entry; vise-vfs does not "
                     "serve it");
            continue;
        }
        Bytes file;
        std::string why;
        std::string stock_ext;
        if (!t.located) {
            // The first place whose stock entry reads is the entry's, so a wrong place
            // given first does not hide a right one given later.
            std::vector<std::pair<StockRef, std::string>> unread;
            for (const Contribution& d : t.diffs) {
                const auto tried = [&d](const auto& u) { return same_stock(u.first, d.ref); };
                if (std::any_of(unread.begin(), unread.end(), tried)) {
                    continue;
                }
                std::string w;
                if (stock_reader && stock_reader(d.ref, file, stock_ext, w)) {
                    t.ref = d.ref;
                    t.located = true;
                    break;
                }
                unread.emplace_back(d.ref, w.empty() ? std::string("no title archives") : w);
            }
            if (!t.located) {
                skip_all("cannot read the stock entry from " + unread.front().first.describe() + " (" +
                         unread.front().second + ")");
                continue;
            }
            t.ext = stock_ext;
            label = label_of(t.ext);
            std::vector<Contribution> here;
            for (Contribution& d : t.diffs) {
                if (same_stock(d.ref, t.ref) && d.ext == t.ext) {
                    here.push_back(std::move(d));
                    continue;
                }
                ++report.skipped;
                if (same_stock(d.ref, t.ref)) {
                    report.note(d.label + ": the stock entry in " + t.ref.describe() + " is " +
                                (t.ext.empty() ? std::string("of a type with no extension") : "a ." + t.ext) +
                                " entry, not ." + d.ext + "; skipped");
                    continue;
                }
                const auto u = std::find_if(unread.begin(), unread.end(),
                                            [&d](const auto& x) { return same_stock(x.first, d.ref); });
                report.note(d.label + ": " +
                            (u != unread.end()
                                 ? "cannot read the stock entry from " + d.ref.describe() + " (" + u->second + ")"
                                 : "in " + d.ref.describe() + ", not " + t.ref.describe() + " as given before") +
                            "; skipped");
            }
            t.diffs = std::move(here);
            if (t.diffs.empty()) {
                continue;  // each diff has its note
            }
        } else if (!stock_reader || !stock_reader(t.ref, file, stock_ext, why)) {
            skip_all("cannot read the stock entry from " + t.ref.describe() + " (" +
                     (why.empty() ? std::string("no title archives") : why) + ")");
            continue;
        }
        if (stock_ext != t.ext) {
            skip_all("the stock entry in " + t.ref.describe() + " is " +
                     (stock_ext.empty() ? std::string("of a type with no extension") : "a ." + stock_ext) +
                     " entry, not ." + t.ext);
            continue;
        }
        LooseEntry loose;
        try {
            loose = split_loose(file);
        } catch (const std::exception& ex) {
            skip_all(std::string("stock entry: ") + ex.what());
            continue;
        }
        if (info != nullptr && info->resource != loose.resource) {
            skip_all(info->resource ? "stock entry is not an RSC8 resource" : "stock entry is an RSC8 resource");
            continue;
        }
        const Bytes stock = loose.body;
        Bytes cur = stock;
        std::vector<std::string> from;
        std::size_t used = 0u;
        for (const Contribution& d : t.diffs) {
            try {
                diff_check(d.bytes, stock);
                diff_overlay(d.bytes, cur);
                from.push_back(d.package);
                ++used;
            } catch (const std::exception& ex) {
                ++report.skipped;
                report.note(d.label + ": " + ex.what() + "; skipped");
            }
        }
        if (info != nullptr && info->kind == Kind::Register && !t.fragments.empty()) {
            std::vector<Bytes> frags;
            std::vector<std::string> ids;
            for (const Contribution& f : t.fragments) {
                try {
                    reg::check_fragment(cur, f.bytes);
                    frags.push_back(f.bytes);
                    ids.push_back(f.package);
                } catch (const std::exception& ex) {
                    ++report.skipped;
                    report.note(f.label + ": " + ex.what() + "; skipped");
                }
            }
            if (!frags.empty()) {
                try {
                    const std::size_t before = reg::count(cur);
                    Bytes merged = reg::merge(cur, frags);
                    report.built.push_back(label + ": " + std::to_string(before) + " records -> " +
                                           std::to_string(reg::count(merged)));
                    cur = std::move(merged);
                    from.insert(from.end(), ids.begin(), ids.end());
                    used += frags.size();
                } catch (const std::exception& ex) {
                    report.skipped += frags.size();
                    report.note(label + ": merging " + std::to_string(frags.size()) + " fragment(s) failed (" +
                                ex.what() + "); skipped");
                }
            }
        }
        if (info != nullptr && info->kind == Kind::Vehicles && !t.vehicles.empty()) {
            std::vector<std::string> wanted;
            std::vector<std::string> ids;
            for (const auto& [n, id] : t.vehicles) {
                if (std::find(wanted.begin(), wanted.end(), n) == wanted.end()) {
                    wanted.push_back(n);
                    ids.push_back(id);
                }
            }
            try {
                const std::size_t before = vc::names(cur).size();
                Bytes merged = vc::content_merge(cur, wanted);
                const std::vector<std::string> listed = vc::names(merged);
                for (const std::string& n : wanted) {
                    detail::ensure(std::find(listed.begin(), listed.end(), n) != listed.end(),
                                   "the content list does not name every vehicle");
                }
                report.built.push_back(label + ": " + std::to_string(before) + " vehicles -> " +
                                       std::to_string(listed.size()));
                cur = std::move(merged);
                from.insert(from.end(), ids.begin(), ids.end());
                used += t.vehicles.size();
            } catch (const std::exception& ex) {
                report.skipped += t.vehicles.size();
                report.note(label + ": adding " + std::to_string(wanted.size()) + " vehicle name(s) failed (" +
                            ex.what() + "); skipped");
            }
        }
        if (info != nullptr && !t.parts.empty()) {
            const Bytes before_parts = cur;
            const std::size_t from_before = from.size();
            std::size_t ok = 0u;
            std::size_t noted = 0u;
            try {
                if (info->kind == Kind::Models || info->kind == Kind::Rims || info->kind == Kind::Handling) {
                    vc::Psin p = vc::parse(cur);
                    for (const Contribution& part : t.parts) {
                        vc::Psin next = p;
                        try {
                            vc::psin_fragment(next, part.bytes);
                            p = std::move(next);
                            from.push_back(part.package);
                            ++ok;
                        } catch (const std::exception& ex) {
                            ++report.skipped;
                            ++noted;
                            report.note(part.label + ": " + ex.what() + "; skipped");
                        }
                    }
                    if (ok > 0u) {
                        cur = vc::build(p);
                    }
                } else if (info->kind == Kind::Walk) {
                    std::vector<Bytes> entries;
                    for (const Contribution& part : t.parts) {
                        if (part.bytes.size() != 16u) {
                            ++report.skipped;
                            ++noted;
                            report.note(part.label + ": a walk entry is 16 bytes; skipped");
                            continue;
                        }
                        entries.push_back(part.bytes);
                        from.push_back(part.package);
                        ++ok;
                    }
                    if (ok > 0u) {
                        cur = reg::walk_merge(cur, entries);
                    }
                } else if (info->kind == Kind::Rig) {
                    std::vector<Bytes> parts;
                    for (const Contribution& part : t.parts) {
                        parts.push_back(part.bytes);
                        from.push_back(part.package);
                        ++ok;
                    }
                    cur = vc::rig_merge(cur, parts);
                }
                if (ok > 0u) {
                    report.built.push_back(label + ": " + std::to_string(ok) + " part(s), " +
                                           std::to_string(before_parts.size()) + " -> " + std::to_string(cur.size()) +
                                           " bytes");
                    used += ok;
                }
            } catch (const std::exception& ex) {
                // The parts are dropped; what came before them (diffs) stays.
                report.skipped += t.parts.size() - noted;
                report.note(label + ": merging " + std::to_string(t.parts.size() - noted) + " part(s) failed (" +
                            ex.what() + "); skipped");
                cur = before_parts;
                from.resize(from_before);
            }
        }
        report.applied += used;
        if (used == 0u || cur == stock) {
            continue;
        }
        try {
            BuiltEntry b;
            b.entry = entry;
            b.ext = t.ext;
            b.bytes = join_loose(loose, cur);
            report.built.push_back(label + ": served from " + join_packages(from) + " (" +
                                   std::to_string(b.bytes.size()) + " bytes)");
            built.push_back(std::move(b));
        } catch (const std::exception& ex) {
            report.skipped += used;
            report.applied -= used;
            report.note(label + ": " + ex.what() + "; skipped");
        }
    }
    report.entries = built.size();
    return built;
}

// Writes `built` to `out_dir` as `0x<16 hex>.<ext>` (through a sibling `.tmp`, then a
// rename) and removes every other `0x<16 hex>.<ext>` file there, so a Rescan that serves
// less leaves nothing stale. Returns false with `error` set when the folder is unusable,
// a stale file stays (the whole folder is served) or an entry is not written in full.
[[nodiscard]] inline bool publish(const std::filesystem::path& out_dir, const std::vector<BuiltEntry>& built,
                                  std::string& error) {
    using namespace detail;
    std::error_code ec;
    if (vise::mod_package::is_link_or_reparse_point(out_dir) ||
        vise::mod_package::is_link_or_reparse_point(out_dir.parent_path())) {
        error = "the output folder is a link";
        return false;
    }
    std::set<std::string> keep;
    for (const BuiltEntry& b : built) {
        keep.insert(b.file_name());
    }
    if (std::filesystem::is_directory(out_dir, ec)) {
        std::filesystem::directory_iterator items(out_dir, ec);
        if (ec) {
            error = "cannot list " + path_utf8(out_dir);
            return false;
        }
        for (const auto& item : items) {
            const std::string leaf = path_utf8(item.path().filename());
            const auto dot = leaf.find('.');
            std::uint64_t n = 0u;
            const bool ours = dot != std::string::npos && parse_entry_number(leaf.substr(0u, dot), n);
            if (ours && keep.count(leaf) == 0u) {
                std::error_code rm;
                std::filesystem::remove(item.path(), rm);
                if (rm) {
                    error = "cannot remove the stale " + path_utf8(item.path());
                    return false;
                }
            }
        }
    }
    if (built.empty()) {
        return true;
    }
    ec.clear();
    std::filesystem::create_directories(out_dir, ec);
    if (ec) {
        error = "cannot create " + path_utf8(out_dir);
        return false;
    }
    for (const BuiltEntry& b : built) {
        const std::filesystem::path final_path = out_dir / utf8_path(b.file_name());
        Bytes existing;
        std::string why;
        if (read_plain(final_path, kMaxFileBytes, existing, why) && existing == b.bytes) {
            continue;
        }
        const std::filesystem::path tmp = out_dir / utf8_path(b.file_name() + ".tmp");
        {
            std::ofstream out(tmp, std::ios::binary | std::ios::trunc);
            out.write(reinterpret_cast<const char*>(b.bytes.data()), static_cast<std::streamsize>(b.bytes.size()));
            out.close();  // what is still buffered fails here, not unseen in the destructor
            if (!out) {
                std::error_code rm;
                std::filesystem::remove(tmp, rm);
                error = "cannot write " + path_utf8(tmp);
                return false;
            }
        }
        std::filesystem::rename(tmp, final_path, ec);
        if (ec) {
            std::error_code rm;
            std::filesystem::remove(final_path, rm);
            ec.clear();
            std::filesystem::rename(tmp, final_path, ec);
            if (ec) {
                std::filesystem::remove(tmp, rm);
                error = "cannot write " + path_utf8(final_path);
                return false;
            }
        }
    }
    return true;
}

// One summary line, as `vise.log` shows it.
[[nodiscard]] inline std::string format_summary(const LoadReport& report, std::string_view label) {
    std::string line = "[vise-vfs] table merge (" + std::string(label) + "): " + std::to_string(report.entries) +
                       " entr" + (report.entries == 1u ? "y" : "ies") + " merged, " + std::to_string(report.applied) +
                       " contribution(s) applied, " + std::to_string(report.skipped) + " skipped, from " +
                       std::to_string(report.manifests) + " manifest(s)";
    if (report.bad_manifests > 0u) {
        line += ", " + std::to_string(report.bad_manifests) + " manifest(s) rejected";
    }
    return line;
}

}  // namespace vise_vfs::table_merge
