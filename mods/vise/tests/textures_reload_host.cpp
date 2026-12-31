// Steps for tests/textures_reload.rs and tests/textures_swap.rs: built-in vise-textures (its own sources, see
// build.rs) with a fake PengVIn host, a fake VISE host and a title folder holding tiny texture pools.
#include <runtime.hpp>
#include <vise.hpp>

#include <pengvin_mod.h>

#include <fcntl.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

extern "C" {
vise_status_t vise_textures_plugin_init(const vise_host_api_v1* host, vise_plugin_info_v1* info);
void vise_textures_plugin_shutdown(const vise_host_api_v1* host);
bool vise_textures_plugin_reload(void) noexcept;
}

namespace {

namespace fs = std::filesystem;

std::string g_failure;

#define CHECK(cond)                                                                              \
    do {                                                                                         \
        if (!(cond)) {                                                                           \
            g_failure = std::string(__FILE__) + ":" + std::to_string(__LINE__) + ": " #cond;     \
            return false;                                                                        \
        }                                                                                        \
    } while (0)

// ---- the title's folder ---------------------------------------------------------------------------
constexpr int kPools = 31;  // the reload test uses the first
constexpr std::uint64_t kPoolBytes = 4096u;
constexpr std::uint64_t kIndexAt = 256u;  // the ETPF header, after 3 chunk words
constexpr std::uint32_t kStockTextures = 2u;

fs::path g_root;
std::string g_mod_dir;
std::string g_title_dir;

template <class T>
void put(std::vector<char>& bytes, std::size_t at, T value)
{
    std::memcpy(bytes.data() + at, &value, sizeof(value));
}

std::string pool_name(int pool) { return "test_" + std::to_string(pool + 1) + ".ttpf"; }

void write_file(const fs::path& path, const std::vector<char>& bytes)
{
    fs::create_directories(path.parent_path());
    std::ofstream(path, std::ios::binary).write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
}

void write_pool(int pool = 0)
{
    std::vector<char> b(kPoolBytes, 0);
    std::memcpy(b.data(), "RDS5", 4);
    put<std::uint32_t>(b, 4, 3u);
    put<std::uint64_t>(b, 8, 8192u);  // virtual size
    put<std::uint64_t>(b, 16, 0u);
    put<std::uint64_t>(b, 24, 1u << 30u);
    put<std::uint64_t>(b, 32, (kPoolBytes / 256u) | (2ull << 30u));
    std::memcpy(b.data() + kIndexAt, "ETPF", 4);
    put<std::uint32_t>(b, kIndexAt + 8, kStockTextures);
    put<std::uint32_t>(b, kIndexAt + 12, 512u);
    put<std::uint64_t>(b, kIndexAt + 16 + 32, 0x10u);
    put<std::uint64_t>(b, kIndexAt + 16 + 40, 0x20u);
    write_file(g_root / "title/data/ttdb/props" / pool_name(pool), b);
}

void write_texture(const std::string& name, std::uint64_t key, char fill, int pool = 0)
{
    const std::string rel = "data\\ttdb\\props\\" + pool_name(pool);
    std::vector<char> b(512u + 4096u, fill);
    std::memset(b.data(), 0, 512u);
    std::memcpy(b.data(), "DGTX", 4);
    put<std::uint32_t>(b, 4, 2u);
    put<std::uint32_t>(b, 8, 2u);  // add
    put<std::uint32_t>(b, 12, 4096u);
    put<std::uint64_t>(b, 16, key);
    put<std::uint32_t>(b, 40, 4096u);
    put<std::uint32_t>(b, 44, 1u);
    put<std::uint32_t>(b, 48, 4096u);
    put<std::uint16_t>(b, 176, static_cast<std::uint16_t>(rel.size()));
    std::memcpy(b.data() + 178, rel.data(), rel.size());
    write_file(g_root / "vise/mods/textures" / name, b);
}

// ---- PengVIn ----------------------------------------------------------------------------------------
struct Watcher {
    pengvin_file_watcher_t calls{};
    std::uintptr_t user = 0u;
};

std::mutex g_watch_mx;
std::map<std::uint64_t, Watcher> g_watchers;
std::uint64_t g_last_handle = 0u;
pengvin_host_api_t g_host{};

std::uint64_t fake_watch(std::uintptr_t, const pengvin_file_watcher_t* watcher, std::uintptr_t user)
{
    std::lock_guard lock(g_watch_mx);
    g_watchers[++g_last_handle] = Watcher{*watcher, user};
    return g_last_handle;
}

bool fake_unwatch(std::uintptr_t, std::uint64_t handle)
{
    std::lock_guard lock(g_watch_mx);
    return g_watchers.erase(handle) != 0u;
}

bool fake_query(std::uintptr_t, std::uintptr_t, pengvin_memory_region_t*) { return false; }

std::size_t watchers()
{
    std::lock_guard lock(g_watch_mx);
    return g_watchers.size();
}

// The one live watcher; its worker registers it shortly after a start.
bool wait_for_watcher(Watcher& out)
{
    for (int i = 0; i < 5000; ++i) {
        {
            std::lock_guard lock(g_watch_mx);
            if (!g_watchers.empty()) {
                out = g_watchers.rbegin()->second;
                return true;
            }
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return false;
}

std::uint64_t open_pool(const Watcher& w, int pool = 0)
{
    const std::string path = g_title_dir + "/data/ttdb/props/" + pool_name(pool);
    return w.calls.on_open(w.user, reinterpret_cast<const std::uint8_t*>(path.data()), path.size(), kPoolBytes);
}

// The title's read of `size` bytes at `offset`; empty when the plugin leaves it to the disk.
std::vector<std::uint8_t> read_pool(const Watcher& w, std::uint64_t token, std::uint64_t offset, std::uint64_t size)
{
    pengvin_read_info_t req{};
    req.size = sizeof(req);
    req.path_kind = PENGVIN_PATH_DSTORAGE;
    req.offset = offset;
    req.source_size = size;
    req.destination_size = size;
    const pengvin_read_plan_t plan = w.calls.before_read(w.user, token, &req);
    if (plan.kind != PENGVIN_PLAN_SKIP) {
        return {};
    }
    std::vector<std::uint8_t> out(size);
    if (w.calls.after_read(w.user, token, &req, out.data(), out.size(), 0u, plan.cookie) !=
        static_cast<std::int64_t>(size)) {
        return {};
    }
    return out;
}

// How many textures the index served through `w` lists, 0 when it is not served.
std::uint32_t textures_served(const Watcher& w, std::uint64_t token)
{
    const auto header = read_pool(w, token, kIndexAt, 16u);
    std::uint32_t count = 0u;
    if (header.size() == 16u) {
        std::memcpy(&count, header.data() + 8, sizeof(count));
    }
    return count;
}

// ---- VISE Core --------------------------------------------------------------------------------------
vise_host_api_v1 g_vise{};
std::vector<std::string> g_log;
vise_tick_fn g_tick = nullptr;

void VISE_CALL fake_log(void*, vise_log_level_t, vise_str_view_t message)
{
    g_log.emplace_back(vise::view(message));
}

vise_status_t VISE_CALL fake_register_tick(void*, vise_tick_fn fn, void*, vise_handle_t* out)
{
    g_tick = fn;
    *out = vise_handle_t{};
    return VISE_OK;
}

vise_status_t VISE_CALL fake_unregister_tick(void*, vise_handle_t)
{
    g_tick = nullptr;
    return VISE_OK;
}

vise_status_t VISE_CALL fake_target_image(void*, vise_target_image_info_v1* out)
{
    out->base_address = 0x140000000u;
    out->image_size = 0x0B06D000u;
    out->coff_timestamp = 0x6AF783D4u;
    out->build = vise::view("1.0.2.1");
    return VISE_OK;
}

bool logged(const std::string& text)
{
    for (int i = 0; i < 50 && g_tick != nullptr; ++i) {
        g_tick(nullptr, 0.0);
    }
    for (const std::string& line : g_log) {
        if (line.find(text) != std::string::npos) {
            return true;
        }
    }
    return false;
}

// The log line of the last search for pool records.
std::string last_search()
{
    for (int i = 0; i < 50 && g_tick != nullptr; ++i) {
        g_tick(nullptr, 0.0);
    }
    const auto line = std::find_if(g_log.rbegin(), g_log.rend(), [](const std::string& l) {
        return l.find("pool record(s) in") != std::string::npos;
    });
    return line == g_log.rend() ? std::string{} : *line;
}

bool start_plugin()
{
    vise_plugin_info_v1 info{};
    info.size = sizeof(info);
    g_log.clear();
    return vise_textures_plugin_init(&g_vise, &info) == VISE_OK;
}

Watcher g_claimed;
std::uint64_t g_token = 0u;

// ---- steps --------------------------------------------------------------------------------------------
void set_hosts()
{
    g_title_dir = (g_root / "title").string();
    g_mod_dir = (g_root / "vise").string();
    fs::create_directories(g_mod_dir);
    g_host.abi_version = PENGVIN_MOD_ABI_VERSION;
    g_host.size = sizeof(g_host);
    g_host.title_dir = pengvin_utf8_t{reinterpret_cast<const std::uint8_t*>(g_title_dir.data()), g_title_dir.size()};
    g_host.world.watch_files = &fake_watch;
    g_host.world.unwatch_files = &fake_unwatch;
    g_host.regions.query = &fake_query;
    g_vise.size = sizeof(g_vise);
    g_vise.abi_major = VISE_ABI_MAJOR;
    g_vise.abi_minor = VISE_ABI_MINOR;
    g_vise.log = &fake_log;
    g_vise.register_tick = &fake_register_tick;
    g_vise.unregister_tick = &fake_unregister_tick;
    g_vise.target_image = &fake_target_image;
}

bool nothing_happens_without_the_plugin()
{
    set_hosts();
    write_pool();
    CHECK(!vise_textures_plugin_reload());
    CHECK(watchers() == 0u);
    return true;
}

bool an_empty_folder_is_standby()
{
    CHECK(start_plugin());
    CHECK(logged("standby: no .dgtex texture files"));
    CHECK(vise_textures_plugin_reload());
    CHECK(watchers() == 0u);
    return true;
}

bool late_files_are_planned_and_watched()
{
    write_texture("one/a.dgtex", 0x30u, 'a');
    CHECK(vise_textures_plugin_reload());
    Watcher w;
    CHECK(wait_for_watcher(w));
    CHECK(watchers() == 1u);
    CHECK(logged("applying 1 pool(s)"));
    return true;
}

bool a_second_mod_replaces_the_plan_and_its_watcher()
{
    Watcher first;
    CHECK(wait_for_watcher(first));
    write_texture("two/b.dgtex", 0x40u, 'b');
    CHECK(vise_textures_plugin_reload());
    Watcher second;
    CHECK(wait_for_watcher(second));
    CHECK(watchers() == 1u);
    CHECK(second.user != first.user);
    // An open that was already on its way to the first watcher when it was taken out.
    CHECK(open_pool(first) == 0u);
    return true;
}

bool a_shutdown_and_a_new_start_take_the_same_files()
{
    vise_textures_plugin_shutdown(&g_vise);
    CHECK(watchers() == 0u);
    CHECK(g_tick == nullptr);
    CHECK(!vise_textures_plugin_reload());
    CHECK(start_plugin());
    Watcher w;
    CHECK(wait_for_watcher(w));
    CHECK(watchers() == 1u);
    return true;
}

// The title opens the pool on its threads while mods still register. Whichever comes first, the open that got
// an answer keeps the plan it was answered from.
bool an_open_and_reloads_race()
{
    std::atomic<bool> stop{false};
    std::atomic<std::uint64_t> token{0u};
    std::mutex claimed_mx;
    std::vector<std::thread> title;
    for (int t = 0; t < 4; ++t) {
        title.emplace_back([&, t] {
            // Some reloads get through before the pool is opened.
            std::this_thread::sleep_for(std::chrono::milliseconds(200 + t));
            while (!stop.load() && token.load() == 0u) {
                Watcher w;
                if (!wait_for_watcher(w)) {
                    return;
                }
                if (const std::uint64_t got = open_pool(w); got != 0u) {
                    std::lock_guard lock(claimed_mx);
                    token.store(got);
                    g_claimed = w;
                }
            }
        });
    }
    std::atomic<int> done{0};
    std::atomic<bool> refused{false};
    std::vector<std::thread> mods;
    for (int m = 0; m < 2; ++m) {
        mods.emplace_back([&] {
            const auto give_up = std::chrono::steady_clock::now() + std::chrono::seconds(20);
            while (!refused.load() && std::chrono::steady_clock::now() < give_up) {
                if (vise_textures_plugin_reload()) {
                    ++done;
                    std::this_thread::sleep_for(std::chrono::milliseconds(3));
                } else {
                    refused.store(true);
                }
            }
        });
    }
    for (auto& t : mods) {
        t.join();
    }
    stop.store(true);
    for (auto& t : title) {
        t.join();
    }
    CHECK(done.load() > 0);
    CHECK(refused.load());
    CHECK(token.load() == 1u);
    CHECK(watchers() == 1u);
    g_token = token.load();
    return true;
}

bool a_claimed_pool_keeps_its_plan()
{
    CHECK(textures_served(g_claimed, g_token) == kStockTextures + 2u);
    write_texture("three/c.dgtex", 0x50u, 'c');
    CHECK(!vise_textures_plugin_reload());
    CHECK(logged("apply from the next launch"));
    CHECK(watchers() == 1u);
    CHECK(textures_served(g_claimed, g_token) == kStockTextures + 2u);
    const auto keys = read_pool(g_claimed, g_token, kIndexAt + 16u + 4u * 16u, 4u * 8u);
    CHECK(keys.size() == 32u && keys[16] == 0x30u && keys[24] == 0x40u);
    const auto data = read_pool(g_claimed, g_token, kPoolBytes + 4096u, 4096u);
    CHECK(data.size() == 4096u && data.front() == 'b' && data.back() == 'b');
    return true;
}

bool after_shutdown_nothing_is_watched_or_reloaded()
{
    vise_textures_plugin_shutdown(&g_vise);
    vise_textures_plugin_shutdown(&g_vise);
    CHECK(logged("unloaded cleanly"));
    CHECK(watchers() == 0u);
    CHECK(!vise_textures_plugin_reload());
    // A read that was under way still finds the plan.
    CHECK(textures_served(g_claimed, g_token) == kStockTextures + 2u);
    // Nor does a new start take that plan away.
    CHECK(start_plugin());
    CHECK(logged("already opened a planned texture pool"));
    CHECK(watchers() == 0u);
    CHECK(textures_served(g_claimed, g_token) == kStockTextures + 2u);
    vise_textures_plugin_shutdown(&g_vise);
    return true;
}

// ---- the title's pool records ---------------------------------------------------------------------------
constexpr std::size_t kPage = 4096u;
constexpr std::size_t kMiB = 1u << 20;
constexpr std::size_t kGiB = 1u << 30;
constexpr std::uintptr_t kUserEnd = 0x7FFF'FFFF'0000u;

// What the title keeps of an open pool: its file, its size in memory and its chunk table.
struct Record {
    std::uint64_t object;
    std::uint64_t virtual_size;
    std::uint64_t pad[2];
    std::uint64_t table;
    std::uint32_t count;
    std::uint32_t pad2;
};
static_assert(sizeof(Record) == 48u);

constexpr std::uint64_t kStockTable[3] = {0u, 1u << 30u, (kPoolBytes / 256u) | (2ull << 30u)};

struct FakeRegion {
    std::uintptr_t begin;
    std::uintptr_t end;
    std::uint32_t owner;
};
std::vector<FakeRegion> g_regions;  // by address; everything else is free. Changed only between reads.
std::atomic<int> g_queries{0};

bool query_regions(std::uintptr_t, std::uintptr_t addr, pengvin_memory_region_t* out)
{
    ++g_queries;
    if (addr >= kUserEnd) {
        return false;
    }
    out->base = addr / kPage * kPage;
    out->allocation_base = 0u;
    out->owner = 0u;
    out->state = PENGVIN_MEM_FREE;
    out->protect = 0u;
    out->kind = 0u;
    std::uintptr_t end = kUserEnd;
    for (const FakeRegion& r : g_regions) {
        if (addr < r.begin) {
            end = std::min(end, r.begin);
        } else if (addr < r.end) {
            end = r.end;
            out->allocation_base = r.begin;
            out->owner = r.owner;
            out->state = PENGVIN_MEM_COMMIT;
            out->protect = 0x04u;
            out->kind = PENGVIN_MEM_PRIVATE;
            break;
        }
    }
    out->region_size = end - out->base;
    return true;
}

void add_region(const void* at, std::size_t bytes, std::uint32_t owner)
{
    const auto begin = reinterpret_cast<std::uintptr_t>(at) / kPage * kPage;
    const auto end = (reinterpret_cast<std::uintptr_t>(at) + bytes + kPage - 1u) / kPage * kPage;
    g_regions.push_back({begin, end, owner});
    std::sort(g_regions.begin(), g_regions.end(), [](const auto& a, const auto& b) { return a.begin < b.begin; });
}

char* map_memory(std::size_t bytes)
{
    void* const at = mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    return at == MAP_FAILED ? nullptr : static_cast<char*>(at);
}

std::size_t resident_pages(const char* at, std::size_t bytes)
{
    std::vector<unsigned char> pages(bytes / kPage);
    if (mincore(const_cast<char*>(at), bytes, pages.data()) != 0) {
        return ~std::size_t{0};
    }
    return static_cast<std::size_t>(
        std::count_if(pages.begin(), pages.end(), [](unsigned char p) { return (p & 1u) != 0u; }));
}

std::uint64_t object_of(int pool) { return 0x7E00'0000'0000u + static_cast<std::uint64_t>(pool) * 0x1C0u; }

// The record at `at`, its chunk table right after it.
Record* make_record(char* at, int pool)
{
    std::memcpy(at + sizeof(Record), kStockTable, sizeof(kStockTable));
    const Record record{object_of(pool), 8192u, {}, reinterpret_cast<std::uint64_t>(at + sizeof(Record)), 3u, 0u};
    std::memcpy(at, &record, sizeof(record));
    return reinterpret_cast<Record*>(at);
}

bool swapped(const Record* r)
{
    const auto* const table = reinterpret_cast<const std::uint64_t*>(r->table);
    return table != reinterpret_cast<const std::uint64_t*>(r + 1) && r->count > 3u && r->virtual_size > 8192u &&
           table[0] == kStockTable[0] && table[1] == kStockTable[1];
}

Watcher g_swap_watcher;
bool g_no_swap = false;

// The title's read of the pool's index, which the plugin answers once it has seen to the record.
bool read_index(int pool)
{
    return textures_served(g_swap_watcher, static_cast<std::uint64_t>(pool + 1)) == kStockTextures + 1u;
}

double ms_since(std::chrono::steady_clock::time_point start)
{
    return std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start).count();
}

bool a_reload_forgets_the_known_regions()
{
    set_hosts();
    g_host.regions.query = &query_regions;
    for (int pool = 0; pool < kPools; ++pool) {
        write_pool(pool);
        char name[32];
        std::snprintf(name, sizeof(name), "%02d.dgtex", pool);  // plans come in this order
        write_texture(name, 0x30u, 'a', pool);
    }
    CHECK(start_plugin());
    CHECK(wait_for_watcher(g_swap_watcher));
    // Without the open, which would claim the plans for good.
    char* const heap = map_memory(kMiB);
    CHECK(heap != nullptr);
    add_region(heap, kMiB, PENGVIN_REGION_OWNER_TITLE);
    const Record* const record = make_record(heap + 5u * kPage, 0);
    g_swap_watcher.calls.on_object(g_swap_watcher.user, 1u, object_of(0));
    CHECK(vise_textures::known_record_regions() == 0u);
    CHECK(read_index(0));
    CHECK(swapped(record));
    CHECK(vise_textures::known_record_regions() == 1u);
    CHECK(vise_textures_plugin_reload());
    CHECK(vise_textures::known_record_regions() == 0u);
    g_regions.clear();
    CHECK(munmap(heap, kMiB) == 0);
    CHECK(wait_for_watcher(g_swap_watcher));
    return true;
}

char* g_sparse = nullptr;
constexpr std::size_t kSparseBytes = 8u * kGiB;
char* g_heap = nullptr;
constexpr std::size_t kHeapBytes = 64u * kMiB;
constexpr int kTogether = 22;

bool pools_swap_beside_sparse_memory()
{
    constexpr std::size_t kNoise = 128u * kMiB;
    g_sparse = map_memory(kSparseBytes);
    char* const noise = map_memory(kNoise);
    g_heap = map_memory(kHeapBytes);
    CHECK(g_sparse != nullptr && noise != nullptr && g_heap != nullptr);
    std::memset(noise, 0x5A, kNoise);
    std::memset(g_heap, 0x5A, kHeapBytes);
    // Steps below write a few of its pages, and huge ones would bring their neighbours into RAM.
    CHECK(madvise(g_sparse, kSparseBytes, MADV_NOHUGEPAGE) == 0);
    add_region(g_sparse, kSparseBytes, PENGVIN_REGION_OWNER_TITLE);
    add_region(noise, kNoise, PENGVIN_REGION_OWNER_HOST);
    add_region(g_heap, kHeapBytes, PENGVIN_REGION_OWNER_TITLE);
    CHECK(resident_pages(g_sparse, kSparseBytes) == 0u);

    // Every pool is open from the start, most of them without a chunk table yet.
    for (int pool = 0; pool < kPools; ++pool) {
        CHECK(open_pool(g_swap_watcher, pool) == static_cast<std::uint64_t>(pool + 1));
        g_swap_watcher.calls.on_object(g_swap_watcher.user, static_cast<std::uint64_t>(pool + 1), object_of(pool));
    }
    // Copies on the host's heap that the real records have to win from, and a pointer that is no record.
    std::vector<Record*> copies;
    double first = 0.0;
    double slowest = 0.0;
    double total = 0.0;
    int most_queries = 0;
    for (int pool = 0; pool < kTogether; ++pool) {
        copies.push_back(make_record(noise + static_cast<std::size_t>(pool) * 512u, pool));
        const std::uint64_t object = object_of(pool);
        std::memcpy(g_heap + static_cast<std::size_t>(pool) * 8u, &object, sizeof(object));
        const Record* const record = make_record(g_heap + 40u * kMiB + static_cast<std::size_t>(pool) * 1024u, pool);
        g_queries.store(0);
        const auto start = std::chrono::steady_clock::now();
        CHECK(read_index(pool));
        const double took = ms_since(start);
        CHECK(swapped(record));
        total += took;
        if (pool == 0) {
            first = took;
        } else {
            slowest = std::max(slowest, took);
            most_queries = std::max(most_queries, g_queries.load());
        }
    }
    std::printf("22 pools beside 8 GiB sparse memory: %.2f ms in all, the first %.2f ms, the slowest after it %.3f ms, "
                "at most %d region queries\n", total, first, slowest, most_queries);
    for (const Record* copy : copies) {
        CHECK(!swapped(copy));
    }
    CHECK(vise_textures::known_record_regions() == 1u);
    CHECK(most_queries <= 4);  // the known region and the chunk table, not the address space
    CHECK(total < 2000.0);     // each pool alone took many times that
    return true;
}

// The known region is gone. The next record is in a region with a hole the host does not know of yet.
bool memory_given_back_is_not_trusted()
{
    CHECK(mprotect(g_heap, kHeapBytes, PROT_NONE) == 0);
    std::erase_if(g_regions, [](const FakeRegion& r) { return r.begin == reinterpret_cast<std::uintptr_t>(g_heap); });
    char* const other = map_memory(4u * kMiB);
    CHECK(other != nullptr);
    std::memset(other, 0x5A, 4u * kMiB);
    CHECK(munmap(other + 64u * kPage, 3u * kPage) == 0);
    add_region(other, 4u * kMiB, PENGVIN_REGION_OWNER_TITLE);
    const Record* const record = make_record(other + 70u * kPage, kTogether);
    CHECK(read_index(kTogether));
    CHECK(swapped(record));
    CHECK(vise_textures::known_record_regions() == 2u);
    return true;
}

// The known regions are still there but hold no more records.
bool a_record_in_another_region_across_two_windows_is_found()
{
    char* const other = map_memory(4u * kMiB);
    CHECK(other != nullptr);
    std::memset(other, 0x5A, 4u * kMiB);
    add_region(other, 4u * kMiB, PENGVIN_REGION_OWNER_TITLE);
    const Record* const record = make_record(other + kMiB - 24u, kTogether + 1);
    CHECK(read_index(kTogether + 1));
    CHECK(swapped(record));
    CHECK(vise_textures::known_record_regions() == 3u);
    return true;
}

// mincore calls the pages of the card driver's mappings absent whatever they hold (Linux 6.17 and before). A
// locked mapping of a file that is not in the page cache looks the same to the search.
bool a_record_the_kernel_calls_absent_is_found()
{
    constexpr std::size_t kBytes = 16u * kPage;
    const std::string path = (g_root / "absent").string();
    const int file = open(path.c_str(), O_RDWR | O_CREAT | O_CLOEXEC, 0600);
    CHECK(file >= 0);
    CHECK(ftruncate(file, kBytes) == 0);
    void* const at = mmap(nullptr, kBytes, PROT_READ | PROT_WRITE, MAP_PRIVATE, file, 0);
    CHECK(at != MAP_FAILED);
    char* const memory = static_cast<char*>(at);
    CHECK(mlock2(memory, kBytes, MLOCK_ONFAULT) == 0);
    // Written to the file as it will read at `memory`.
    alignas(Record) char bytes[sizeof(Record) + sizeof(kStockTable)];
    make_record(bytes, kTogether + 2)->table = reinterpret_cast<std::uint64_t>(memory + 9u * kPage + sizeof(Record));
    CHECK(pwrite(file, bytes, sizeof(bytes), 9u * kPage) == static_cast<ssize_t>(sizeof(bytes)));
    CHECK(fsync(file) == 0);
    CHECK(posix_fadvise(file, 0, 0, POSIX_FADV_DONTNEED) == 0);
    std::printf("the locked file mapping: %zu of %zu pages in RAM\n", resident_pages(memory, kBytes), kBytes / kPage);
    add_region(memory, kBytes, PENGVIN_REGION_OWNER_TITLE);
    CHECK(read_index(kTogether + 2));
    CHECK(swapped(reinterpret_cast<const Record*>(memory + 9u * kPage)));
    close(file);
    return true;
}

bool a_record_on_the_hosts_heap_is_found()
{
    static const std::unique_ptr<char[]> memory = std::make_unique<char[]>(64u * kPage);
    add_region(memory.get(), 64u * kPage, PENGVIN_REGION_OWNER_HOST);
    const Record* const record = make_record(memory.get() + 20u * kPage, kTogether + 3);
    CHECK(read_index(kTogether + 3));
    CHECK(swapped(record));
    CHECK(vise_textures::known_record_regions() == 5u);
    // The host's memory comes after all of the title's, the sparse region too (the searches before this one ended
    // in smaller regions), and none of that was faulted in.
    CHECK(last_search().find("in the host's memory") != std::string::npos);
    CHECK(resident_pages(g_sparse, kSparseBytes) == 0u);
    return true;
}

// Moves pages of the sparse region to swap. False when the host has none, or the kernel keeps them.
bool page_out(char* at, std::size_t bytes)
{
    for (int i = 0; i < 50; ++i) {
        if (madvise(at, bytes, MADV_PAGEOUT) != 0) {
            return false;
        }
        if (resident_pages(at, bytes) == 0u) {
            return true;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    return false;
}

// Records in swapped-out pages amid memory nothing ever wrote, which mincore and MADV_COLD cannot tell apart.
bool a_swapped_out_record_is_found()
{
    // Whole in one page, and across a page in swap and one in RAM, either way round.
    char* const whole = g_sparse + 5u * kGiB;
    char* const into_ram = g_sparse + 6u * kGiB;
    char* const into_swap = g_sparse + 7u * kGiB;
    struct Case {
        char* record;
        char* out;     // the page to swap out
        char* in_ram;  // the page that stays, if any
    };
    const Case cases[] = {
        {whole + 128u, whole, nullptr},
        {into_ram + kPage - 24u, into_ram, into_ram + kPage},
        {into_swap + kPage - 24u, into_swap + kPage, into_swap},
    };
    std::size_t touched = 0u;
    int pool = kTogether + 4;
    for (const Case& c : cases) {
        const Record* const record = make_record(c.record, pool);
        touched += c.in_ram != nullptr ? 2u : 1u;
        if (!page_out(c.out, kPage)) {
            std::printf("SKIPPED: this machine does not swap out a page on request, so no record in swap was looked for\n");
            g_no_swap = true;
            std::memset(c.record, 0, sizeof(Record) + sizeof(kStockTable));
            return true;
        }
        CHECK(resident_pages(c.out, kPage) == 0u);
        CHECK(c.in_ram == nullptr || resident_pages(c.in_ram, kPage) == 1u);
        CHECK(read_index(pool));
        CHECK(swapped(record));
        CHECK(last_search().find("in swapped-out memory") != std::string::npos);
        CHECK(resident_pages(g_sparse, kSparseBytes) == touched);
        ++pool;
    }
    CHECK(vise_textures::known_record_regions() == 6u);
    std::printf("%s\n", last_search().c_str());
    return true;
}

// Without /proc/self/pagemap a record in swap is missed, which the log must not call a search of everything.
bool without_a_page_map_the_log_does_not_say_everywhere()
{
    if (g_no_swap) {
        return true;
    }
    constexpr int kPool = kTogether + 7;
    char* const page = g_sparse + 3u * kGiB;
    const Record* const record = make_record(page + 128u, kPool);
    if (!page_out(page, kPage)) {
        std::printf("SKIPPED: the page did not go to swap this time\n");
        std::memset(page, 0, kPage);
        return true;
    }
    // The /proc files of a process that may not dump core belong to root.
    const int dumpable = prctl(PR_GET_DUMPABLE);
    CHECK(prctl(PR_SET_DUMPABLE, 0) == 0);
    const int file = open("/proc/self/pagemap", O_RDONLY | O_CLOEXEC);
    if (file >= 0) {
        close(file);
        std::printf("SKIPPED: this user may read any page map\n");
    } else {
        CHECK(read_index(kPool));  // answered all the same
        CHECK(resident_pages(page, kPage) == 0u);
        CHECK(last_search().find("does not say what is swapped out") != std::string::npos);
        CHECK(last_search().find("1 not found yet") != std::string::npos);
        CHECK(!logged("everywhere"));
    }
    CHECK(prctl(PR_SET_DUMPABLE, dumpable) == 0);
    // The next try, as the worker makes them.
    CHECK(read_index(kPool));
    CHECK(swapped(record));
    return true;
}

// The known regions are looked through first; a miss there must not have them read again with all the rest.
bool a_search_that_misses_reads_nothing_twice()
{
    // Each search so far ended where it should have.
    CHECK(logged("by a known one"));
    CHECK(logged("in the title's memory"));
    CHECK(logged("in the host's memory"));
    CHECK(!logged("everywhere"));
    double all = static_cast<double>(resident_pages(g_sparse, kSparseBytes) * kPage);
    for (const FakeRegion& r : g_regions) {
        if (r.begin != reinterpret_cast<std::uintptr_t>(g_sparse)) {
            all += static_cast<double>(r.end - r.begin);
        }
    }
    all /= static_cast<double>(kMiB);
    CHECK(read_index(kPools - 1));  // it has no record
    const std::string search = last_search();
    std::printf("%s, of %.1f MiB\n", search.c_str(), all);
    CHECK(search.find("(everywhere, ") != std::string::npos);
    const std::size_t at = search.find("everywhere, ") + std::strlen("everywhere, ");
    const double read = std::strtod(search.c_str() + at, nullptr);
    CHECK(read > 128.0);      // the noise at least
    CHECK(read < all + 1.0);  // windows and parts overlap a little; the known regions alone are over 8 MiB
    return true;
}

bool a_shutdown_forgets_the_known_regions()
{
    CHECK(vise_textures::known_record_regions() != 0u);
    vise_textures_plugin_shutdown(&g_vise);
    CHECK(vise_textures::known_record_regions() == 0u);
    return true;
}

}  // namespace

extern "C" {

const pengvin_host_api_t* pengvin_vise_host() noexcept { return &g_host; }
const char* pengvin_vise_mod_dir() noexcept { return g_mod_dir.c_str(); }

const char* vise_textures_reload_test(const char* step, const char* folder)
{
    g_root = folder;
#define STEP(name)                                                                               \
    if (std::strcmp(step, #name) == 0) {                                                         \
        return name() ? nullptr : g_failure.c_str();                                             \
    }
    STEP(nothing_happens_without_the_plugin)
    STEP(an_empty_folder_is_standby)
    STEP(late_files_are_planned_and_watched)
    STEP(a_second_mod_replaces_the_plan_and_its_watcher)
    STEP(a_shutdown_and_a_new_start_take_the_same_files)
    STEP(an_open_and_reloads_race)
    STEP(a_claimed_pool_keeps_its_plan)
    STEP(after_shutdown_nothing_is_watched_or_reloaded)
#undef STEP
    return "no such step";
}

const char* vise_textures_swap_test(const char* step, const char* folder)
{
    g_root = folder;
#define STEP(name)                                                                               \
    if (std::strcmp(step, #name) == 0) {                                                         \
        return name() ? nullptr : g_failure.c_str();                                             \
    }
    STEP(a_reload_forgets_the_known_regions)
    STEP(pools_swap_beside_sparse_memory)
    STEP(memory_given_back_is_not_trusted)
    STEP(a_record_in_another_region_across_two_windows_is_found)
    STEP(a_record_the_kernel_calls_absent_is_found)
    STEP(a_record_on_the_hosts_heap_is_found)
    STEP(a_swapped_out_record_is_found)
    STEP(without_a_page_map_the_log_does_not_say_everywhere)
    STEP(a_search_that_misses_reads_nothing_twice)
    STEP(a_shutdown_forgets_the_known_regions)
#undef STEP
    return "no such step";
}

}  // extern "C"
