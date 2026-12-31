#include "stream_needs.hpp"
#include "../../vise-textures/src/residency.hpp"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <map>
#include <set>
#include <span>
#include <string>
#include <string_view>
#include <vector>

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

std::filesystem::path make_root(const char* name) {
    const std::filesystem::path root = std::filesystem::temp_directory_path() / "vise-vfs-needs-fixtures" / name;
    std::error_code ec;
    std::filesystem::remove_all(root, ec);
    std::filesystem::create_directories(root, ec);
    const auto canon = std::filesystem::weakly_canonical(root, ec);
    return ec ? root : canon;
}

void write_file(const std::filesystem::path& path, std::string_view text) {
    std::filesystem::create_directories(path.parent_path());
    std::ofstream out(path, std::ios::binary);
    out.write(text.data(), static_cast<std::streamsize>(text.size()));
}

std::string utf8(const std::filesystem::path& path) {
    const auto u8 = path.u8string();
    return std::string(reinterpret_cast<const char*>(u8.data()), u8.size());
}

void test_parse() {
    using vise_vfs::parse_needs;
    const auto good = parse_needs(
        "\xEF\xBB\xBF# textures the new bumper draws with\r\n"
        "0x24F99B4113561B3F\r\n"
        "  ffffaaf03d8994415  # too long, see below\n");
    check(!good.error.empty() && good.error.find("line 3") != std::string::npos, "17 digits rejected with its line");

    const auto ok = parse_needs(
        "\xEF\xBB\xBF# textures the new bumper draws with\r\n"
        "0x24F99B4113561B3F\r\n"
        "\n"
        "  fffaaf03d8994415  # base colour\n"
        "0X24f99b4113561b3f\n"
        "1");
    check(ok.error.empty() && ok.keys == std::vector<std::uint64_t>{0x24F99B4113561B3Full, 0xFFFAAF03D8994415ull, 1u} &&
              ok.repeats == 1u,
          "keys with and without 0x, any case, comments, BOM, CRLF, repeats dropped");

    for (const char* bad : {"0x", "0x0", "0000000000000000", "xyz", "0x12 34", "-1", "0x1g"}) {
        const auto r = parse_needs(std::string("0x1\n") + bad + "\n");
        check(!r.error.empty() && r.keys.empty() && r.error.find("line 2") != std::string::npos,
              "a bad line rejects the whole file");
    }
    check(parse_needs("").error == "no keys" && parse_needs("# nothing\n\n").error == "no keys", "no keys rejected");
    const auto late_bom = parse_needs("0x1\n0x2\n\xEF\xBB\xBF" "0x24F99B4113561B3F\n");
    check(!late_bom.error.empty() && late_bom.error.find("line 3") != std::string::npos,
          "a byte order mark is allowed on the first line only");

    std::string many;
    for (std::uint64_t k = 1u; k <= vise_vfs::kNeedsMaxKeys + 1u; ++k) {
        char line[24];
        std::snprintf(line, sizeof(line), "%llx\n", static_cast<unsigned long long>(k));
        many += line;
    }
    check(parse_needs(many).error == "more than 4096 keys", "over 4096 keys rejected");
    check(parse_needs(std::string(vise_vfs::kNeedsMaxBytes + 1u, '#')).error == "larger than 256 KiB",
          "over 256 KiB rejected");
}

void test_target() {
    check(vise_vfs::needs_target("C:/g/mods/stream/car.zft.needs") == "C:/g/mods/stream/car.zft", "target path");
    check(vise_vfs::needs_target("C:/g/mods/stream/car.zft.NEEDS") == "C:/g/mods/stream/car.zft", "suffix any case");
    check(vise_vfs::needs_target(".needs").empty() && vise_vfs::needs_target("car.zft").empty(), "no target");
}

void test_scan_and_load() {
    const auto root = make_root("scan");
    write_file(root / "pack" / "car.zft", "RSC8");
    write_file(root / "pack" / "car.zft.needs", "0x24F99B4113561B3F\n0xFFFAAF03D8994415\n");
    write_file(root / "pack" / "car_hi.zft", "RSC8");
    write_file(root / "pack" / "car_hi.zft.needs", "0x12 nope\n");
    write_file(root / "pack" / "gone.zdr.needs", "0x1\n");
    write_file(root / "pack" / "layout.zmt", "RBF0");
    write_file(root / "pack" / "layout.zmt.needs", "0x1\n");
    write_file(root / "addon" / "prop.zdr", "RSC8");
    write_file(root / "addon" / "prop.zdr.needs", "0x2\n");

    vise_vfs::StreamIndex index;
    const auto stats = index.scan(root);
    const auto entries = index.snapshot_entries();
    check(stats.file_count == 4u && entries.size() == 4u, "sidecars are not stream files");
    check(stats.needs_sidecars.size() == 5u, "scan lists every sidecar");
    for (const auto& e : entries) {
        check(e.ext != "needs", "no entry for a sidecar");
    }

    std::vector<std::string> messages;
    const auto lists = vise_vfs::load_needs(stats.needs_sidecars, entries, messages);
    check(lists.size() == 2u, "two lists used");
    std::map<std::string, std::vector<std::uint64_t>> by_path;
    for (const auto& l : lists) {
        by_path[l.stream_path] = l.keys;
    }
    check(by_path[utf8(root / "pack" / "car.zft")] ==
              std::vector<std::uint64_t>{0x24F99B4113561B3Full, 0xFFFAAF03D8994415ull},
          "list of car.zft");
    check(by_path[utf8(root / "addon" / "prop.zdr")] == std::vector<std::uint64_t>{2u}, "list of an add-on");
    check(messages.size() == 3u, "one message per unused sidecar");
    std::string all;
    for (const auto& m : messages) {
        all += m + "\n";
    }
    check(all.find("car_hi.zft.needs: line 1 is not a 64-bit texture key; ignored") != std::string::npos,
          "bad sidecar named");
    check(all.find("gone.zdr.needs: no stream file") != std::string::npos, "orphan sidecar named");
    check(all.find("layout.zmt.needs: only .zft, .zdr and .zdd") != std::string::npos, "wrong type named");

    std::error_code ec;
    std::filesystem::remove_all(root, ec);
}

struct FakeOps {
    std::uint64_t pool_owner = 0x1000u;
    std::set<std::uint32_t> loaded;
    std::set<std::uint64_t> known_keys;
    std::size_t room = 100000u;
    bool fault = false;
    bool fault_on_release = false;
    bool unsure = false;  // is_loaded cannot tell
    bool refuse = false;
    std::uint32_t next = 1u;
    std::map<std::uint32_t, std::vector<std::uint64_t>> live;  // handle -> keys
    std::vector<std::uint32_t> released;

    std::uint64_t owner() const { return pool_owner; }
    bool is_loaded(std::uint32_t str_index, bool& is) {
        is = loaded.count(str_index) != 0u;
        return !unsure;
    }
    bool known(std::uint64_t key) { return known_keys.count(key) != 0u; }
    bool has_room(std::size_t count) { return count <= room; }
    std::uint32_t request(std::span<const std::uint64_t> keys) {
        if (refuse) {
            return vise_vfs::kNeedsNoHandle;
        }
        const auto handle = next++;
        room = room >= keys.size() ? room - keys.size() : 0u;
        live[handle] = std::vector<std::uint64_t>(keys.begin(), keys.end());
        return handle;
    }
    void release(std::uint32_t handle) {
        if (fault_on_release) {
            fault = true;
            return;
        }
        released.push_back(handle);
        live.erase(handle);
    }
    bool faulted() const { return fault; }
};

void test_residency() {
    using namespace vise_vfs;
    const auto root = make_root("residency");
    write_file(root / "car.zft", "RSC8");
    write_file(root / "car.zft.needs", "x");
    write_file(root / "tree.zdr", "RSC8");
    StreamIndex index;
    (void)index.scan(root);
    index.set_enabled(true);
    const std::string car = utf8(root / "car.zft");
    std::size_t car_i = 0u;
    std::size_t tree_i = 0u;
    const auto entries = index.snapshot_entries();
    for (std::size_t i = 0u; i < entries.size(); ++i) {
        (entries[i].local_utf8_path == car ? car_i : tree_i) = i;
    }

    std::vector<std::uint64_t> keys;
    for (std::uint64_t k = 1u; k <= 300u; ++k) {
        keys.push_back(k);
    }
    keys.push_back(0xDEADu);  // not known to the title

    NeedsResidency needs;
    needs.reset({NeedsList{car, keys}});
    FakeOps ops;
    for (std::uint64_t k = 1u; k <= 300u; ++k) {
        ops.known_keys.insert(k);
    }
    std::vector<std::string> log;

    needs.update(index, ops, log);
    check(ops.live.empty(), "nothing held while the file has no slot of its own");

    // Bound but the slot is the stock asset's: nothing held.
    check(index.bind_entry(car_i, 7u, kFragmentType, 1u, 2u, true), "car bound");
    index.mark_entry_state_if_generation(index.generation(), car_i, StreamEntryState::SkippedLoaded, 900u);
    ops.loaded.insert(900u);
    needs.update(index, ops, log);
    check(ops.live.empty(), "nothing held for a slot that kept the stock asset");

    index.mark_entry_state_if_generation(index.generation(), car_i, StreamEntryState::ReplacedLate, 900u);
    ops.loaded.clear();
    needs.update(index, ops, log);
    check(ops.live.empty(), "nothing held while the slot is not loaded");

    ops.loaded.insert(900u);
    ops.room = 255u;
    needs.update(index, ops, log);
    check(ops.live.empty() && needs.held_sets() == 0u, "no set requested without room");
    check(log.size() == 1u && log[0].find("1 texture key(s)") != std::string::npos &&
              log[0].find("000000000000dead") != std::string::npos,
          "unknown key left out with one line");

    ops.room = 256u;
    needs.update(index, ops, log);
    check(ops.live.size() == 1u && ops.live.begin()->second.size() == 256u && needs.held_sets() == 1u,
          "first set of 256 requested; the second waits for room");
    check(log.size() == 2u && log[1].find("holding the base mips of 256 of 300 texture(s)") != std::string::npos &&
              log[1].find("the rest when") != std::string::npos,
          "a partial hold says how much is held");
    ops.room = 100000u;
    needs.update(index, ops, log);
    check(ops.live.size() == 2u && needs.held_sets() == 2u, "second set requested");
    std::size_t held = 0u;
    for (const auto& [h, k] : ops.live) {
        (void)h;
        held += k.size();
    }
    check(held == 300u, "the 300 known keys are held");
    check(log.size() == 3u && log[2].find("holding the base mips of 300 texture(s)") != std::string::npos,
          "one line when all are held");
    needs.update(index, ops, log);
    check(ops.live.size() == 2u && ops.next == 3u, "held sets are not requested again");

    ops.loaded.clear();
    needs.update(index, ops, log);
    check(ops.live.empty() && ops.released.size() == 2u && needs.held_sets() == 0u, "let go when unloaded");
    ops.loaded.insert(900u);
    needs.update(index, ops, log);
    check(ops.live.size() == 2u && log.size() == 3u, "held again on the next load, without another line");

    // A load query that cannot tell keeps what is held.
    ops.unsure = true;
    ops.loaded.clear();
    needs.update(index, ops, log);
    check(ops.live.size() == 2u && needs.held_sets() == 2u, "unknown load state keeps the sets");
    ops.unsure = false;
    ops.loaded.insert(900u);

    // The manager was rebuilt: old handles are dropped, not released, and new ones made.
    ops.pool_owner = 0x2000u;
    ops.live.clear();
    const auto released_before = ops.released.size();
    needs.update(index, ops, log);
    check(ops.released.size() == released_before && ops.live.size() == 2u,
          "handles of another manager instance are forgotten");

    // A rescan changes the generation: the list follows its file by path, and an
    // unchanged list keeps its sets through it.
    const auto car_entry = [&]() {
        const auto now = index.snapshot_entries();
        for (std::size_t i = 0u; i < now.size(); ++i) {
            if (now[i].local_utf8_path == car) {
                return i;
            }
        }
        return std::size_t{0};
    };
    (void)index.scan(root);
    needs.replace({NeedsList{car, keys}}, ops);
    check(ops.live.size() == 2u && needs.held_sets() == 2u, "an unchanged list keeps its sets through a rescan");
    needs.update(index, ops, log);
    check(ops.live.size() == 2u, "kept while the entry waits for its sync");
    check(index.bind_entry(car_entry(), 7u, kFragmentType, 1u, 2u, true), "car bound after the rescan");
    index.mark_entry_state_if_generation(index.generation(), car_entry(), StreamEntryState::SkippedLoaded, 900u);
    needs.update(index, ops, log);
    check(ops.live.size() == 2u, "the slot it held before, skipped while loaded, is still its own");
    ops.loaded.clear();
    needs.update(index, ops, log);
    check(ops.live.empty(), "let go when that slot unloads");
    ops.loaded.insert(900u);
    needs.update(index, ops, log);
    check(ops.live.size() == 2u, "held again when that slot reloads");

    // A skipped slot it never held is the stock asset's.
    (void)index.scan(root);
    needs.replace({NeedsList{car, keys}}, ops);
    check(index.bind_entry(car_entry(), 7u, kFragmentType, 1u, 2u, true), "car bound again");
    index.mark_entry_state_if_generation(index.generation(), car_entry(), StreamEntryState::SkippedLoaded, 905u);
    ops.loaded.insert(905u);
    needs.update(index, ops, log);
    check(ops.live.empty(), "let go for a skipped slot it never held");
    ops.loaded.erase(905u);

    index.mark_entry_state_if_generation(index.generation(), car_entry(), StreamEntryState::InterceptedAtMount, 901u);
    ops.loaded.insert(901u);
    needs.update(index, ops, log);
    check(ops.live.size() == 2u, "held for the new slot");

    // A changed list lets go of the old sets.
    (void)index.scan(root);
    needs.replace({NeedsList{car, {1u, 2u}}}, ops);
    check(ops.live.empty() && needs.held_sets() == 0u, "a changed list lets go of its old sets");
    check(index.bind_entry(car_entry(), 7u, kFragmentType, 1u, 2u, true), "car bound once more");
    index.mark_entry_state_if_generation(index.generation(), car_entry(), StreamEntryState::InterceptedAtMount, 901u);
    needs.update(index, ops, log);
    check(ops.live.size() == 1u && ops.live.begin()->second.size() == 2u, "the new list is held");

    needs.release_all(ops);
    check(ops.live.empty() && needs.held_sets() == 0u, "release_all lets go of every set");

    ops.fault = true;
    needs.update(index, ops, log);
    check(ops.live.empty(), "no calls after a fault");
    check(needs.take_abandoned() == 0u, "nothing abandoned when all was let go");

    // A fault while letting go: the rest are not called, and are counted.
    NeedsResidency faulting;
    faulting.reset({NeedsList{car, keys}});
    FakeOps two;
    for (std::uint64_t k = 1u; k <= 300u; ++k) {
        two.known_keys.insert(k);
    }
    two.loaded.insert(901u);
    std::vector<std::string> lines;
    faulting.update(index, two, lines);
    check(two.live.size() == 2u, "two sets held");
    two.fault_on_release = true;
    faulting.release_all(two);
    check(two.fault && two.released.empty() && faulting.held_sets() == 0u && faulting.take_abandoned() == 2u,
          "sets not let go after a fault are counted as abandoned");

    // Granted, then a fault elsewhere: a rescan forgets them without calling, and counts them.
    NeedsResidency granted;
    granted.reset({NeedsList{car, {1u}}});
    FakeOps three;
    three.known_keys = {1u};
    three.loaded.insert(901u);
    granted.update(index, three, lines);
    check(three.live.size() == 1u, "one set held");
    three.fault = true;
    granted.replace({}, three);
    check(three.released.empty() && granted.take_abandoned() == 1u, "a rescan after a fault counts the held set");

    // A request the title refuses is tried again later.
    NeedsResidency second;
    second.reset({NeedsList{car, {1u}}});
    FakeOps refusing;
    refusing.known_keys = {1u};
    refusing.loaded.insert(901u);
    refusing.refuse = true;
    second.update(index, refusing, log);
    check(refusing.live.empty() && second.held_sets() == 0u, "refused request holds nothing");
    refusing.refuse = false;
    second.update(index, refusing, log);
    check(refusing.live.size() == 1u, "refused request tried again");

    // None of the keys known yet: nothing dropped, tried again.
    NeedsResidency third;
    third.reset({NeedsList{car, {5u, 6u}}});
    FakeOps early;
    early.loaded.insert(901u);
    std::vector<std::string> quiet;
    third.update(index, early, quiet);
    check(early.live.empty() && quiet.size() == 1u && quiet[0].find("none of the 2 texture key(s)") != std::string::npos,
          "no key known yet: nothing requested, one line");
    third.update(index, early, quiet);
    check(early.live.empty() && quiet.size() == 1u, "tried again without another line");
    early.known_keys = {5u, 6u};
    third.update(index, early, quiet);
    check(early.live.size() == 1u && early.live.begin()->second.size() == 2u, "requested once the keys are known");

    std::error_code ec;
    std::filesystem::remove_all(root, ec);
}

void test_has_room() {
    namespace ts = vise_textures::texture_sets_1021;
    constexpr std::uintptr_t game = 0x140000000u;
    std::map<std::uintptr_t, std::uint64_t> mem;
    const auto word = [&](std::uintptr_t a) {
        const auto it = mem.find(a);
        return it == mem.end() ? std::uint64_t{0} : it->second;
    };
    const auto pool = [&](std::uintptr_t rva, std::uintptr_t at, std::uint32_t capacity, std::uint32_t used) {
        mem[game + rva] = at;
        mem[at + 8] = std::uint64_t{capacity} << 32;
        mem[at + 16] = used;
    };
    check(!ts::has_room(game, 1u, word), "no pools: no room");
    mem[game + ts::kSetStorage] = 1u;
    mem[game + ts::kNodeStorage] = 1u;
    mem[game + ts::kSetQueue + 8] = 1u;
    mem[game + ts::kSetQueue + 0x20] = 1u;
    mem[game + ts::kSetQueue] = std::uint64_t{5} << 32;
    pool(ts::kSetPool, 0x1000u, 10u, 9u);
    pool(ts::kNodePool, 0x2000u, 100u, 50u);
    pool(ts::kEntryPool, 0x3000u, 100u, 40u);
    check(ts::has_room(game, 50u, word) && !ts::has_room(game, 51u, word), "node pool bounds the count");
    mem[game + ts::kSetQueue] = std::uint64_t{0xFFFF} << 32;
    check(!ts::has_room(game, 1u, word), "full set queue: no room");
}

// The game function every list starts with, as each kind of loader leaves its thread-block load.
void test_find_entry() {
    std::vector<std::uint8_t> code{0x56, 0x48, 0x83, 0xEC, 0x20, 0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00,
                                   0x00, 0x00, 0x48, 0x89, 0xCE, 0x48, 0x8B, 0x00, 0x83, 0xB8, 0x20};
    const auto with = [&](std::size_t at, std::vector<std::uint8_t> bytes) {
        auto other = code;
        std::copy(bytes.begin(), bytes.end(), other.begin() + static_cast<std::ptrdiff_t>(at));
        return vise_textures::is_find_entry(other.data());
    };
    check(with(0u, {}), "the game's own bytes");
    check(with(5u, {0xE8, 1, 2, 3, 4, 0x0F, 0x1F, 0x40, 0x00}), "the load as a call and a nop");
    check(with(10u, {0x80, 0x14}) && with(10u, {0x78, 0x16}), "the load from the first and last TLS slot");
    check(!with(10u, {0x78, 0x14}) && !with(10u, {0x80, 0x16}), "outside the TLS slots");
    check(!with(10u, {0x84, 0x14}) && !with(10u, {0x30, 0x00}), "between two slots, or another field");
    check(!with(5u, {0xE9}) && !with(0u, {0x57}) && !with(14u, {0x4C}), "other code");
}

}  // namespace

int main() {
    test_find_entry();
    test_parse();
    test_target();
    test_scan_and_load();
    test_residency();
    test_has_room();
    std::printf("vise_vfs_stream_needs_tests: %d passed, %d failed\n", g_passes, g_failures);
    return g_failures == 0 ? 0 : 1;
}
