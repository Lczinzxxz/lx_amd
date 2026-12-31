#include "runtime.hpp"

#include "budget.hpp"
#include "planner.hpp"
#include "pool_io.hpp"
#include "pool_match.hpp"
#include "residency.hpp"
#include "start_gate.hpp"

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#else
// PengVIn: the Windows calls come from the host (port/textures_platform.hpp); the host's file
// watcher stands where the DirectStorage hooks are.
#include <textures_platform.hpp>
#include <vise/fault_guard.hpp>
#include <string_view>
#endif

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#include "../../vodka_paths.hpp"
#endif
#include "game_root.hpp"

#include <vise/mod_package.hpp>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <filesystem>
#include <fstream>
#include <limits>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

namespace vise_textures {

namespace {

// ---- VI 1.0.2.1 DirectStorage layout --------------------------------------------------------
constexpr DWORD kExpectedImageSize = 0x0B06D000u;    // 184,995,840 bytes
constexpr DWORD kExpectedTimestamp = 0x6AF783D4u;    // COFF TimeDateStamp
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
constexpr std::uintptr_t kGetFactoryIatRva = 0x6793FB8;  // game import slot for DStorageGetFactory
constexpr GUID kFactoryIid = {0x62959D11, 0xD45F, 0x4884, {0xA0, 0xA3, 0xF7, 0x86, 0x2E, 0xA2, 0x43, 0xAE}};
constexpr int kOpenFileSlot = 4;
constexpr int kCreateQueueSlot = 10;
constexpr int kEnqueueSlot = 3;
constexpr std::uint64_t kZlibFlag = 1;
constexpr std::uint64_t kMemorySourceFlag = 1ull << 22;
#endif
constexpr std::size_t kMaxPathChars = 1024;

// ---- log queue (drained on the VISE tick thread) -----------------------------------------------
std::mutex g_log_mx;
std::deque<std::string> g_log_lines;
constexpr std::size_t kMaxQueuedLogs = 4096;
constexpr std::size_t kMaxListedOverBudget = 32;

ULONGLONG g_t0 = 0;

double secs() { return static_cast<double>(GetTickCount64() - g_t0) / 1000.0; }

std::string format(const char* fmt, ...) {
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    std::vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    return buf;
}

void log_line(std::string line) {
    try {
        std::lock_guard<std::mutex> lock(g_log_mx);
        if (g_log_lines.size() < kMaxQueuedLogs) {
            g_log_lines.push_back(std::move(line));
        }
    } catch (...) {
    }
}

std::string narrow(const std::wstring& w) {
    std::string s;
    s.reserve(w.size());
    for (const wchar_t c : w) {
        s.push_back(c < 128 ? static_cast<char>(c) : '?');
    }
    return s;
}

// ---- pool state -----------------------------------------------------------------------------------
struct PoolState {
    PoolPlan plan;
    std::vector<BaseMipSet> base_sets;
    PoolHandleTable handles;
    std::atomic<ULONGLONG> keys_served{0};
    std::atomic<int> reads{0};
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    std::atomic<int> open_count{0};
#endif
};

std::vector<std::unique_ptr<PoolState>> g_pools;
EarlyOpenQueue g_early_opens;
std::uintptr_t g_game = 0;
std::atomic<bool> g_stop{false};
std::atomic<bool> g_early_active{false};
std::atomic<bool> g_before_game{false};
std::atomic<int> g_in_hook{0};
std::thread g_thread;
std::thread g_stage_thread;

struct HookScope {
    HookScope() noexcept { g_in_hook.fetch_add(1, std::memory_order_acq_rel); }
    ~HookScope() noexcept { g_in_hook.fetch_sub(1, std::memory_order_release); }
};

// Open once g_pools is final. The hooks go in before the texture files are read, so
// the game cannot open a pool unseen; a game thread that is early waits here. Nothing
// but stage_dgtex may touch g_pools while the gate is closed.
StartGate g_ready;
constexpr std::chrono::milliseconds kMaxHold{30000};
constexpr ULONGLONG kEarlyCallWaitMs = 5000u;
constexpr std::size_t kMaxReaders = 8;
TextureSetApi g_sets{};
std::uint64_t g_set_owner = 0;
ULONGLONG g_next_check = 0;
bool g_set_fault = false;

bool readable_ptr(const void* p, std::size_t n, bool exec) {
    if (p == nullptr || n == 0u) {
        return false;
    }
    const auto begin = reinterpret_cast<std::uintptr_t>(p);
    if (begin > std::numeric_limits<std::uintptr_t>::max() - n) {
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(p, &mbi, sizeof(mbi)) == 0 || mbi.State != MEM_COMMIT ||
        (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
        return false;
    }
    if (exec && (mbi.Protect & (PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY)) == 0u) {
        return false;
    }
    const auto region = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
    if (mbi.RegionSize > std::numeric_limits<std::uintptr_t>::max() - region) {
        return false;
    }
    return begin >= region && begin + n <= region + mbi.RegionSize;
}

bool safe_copy(void* dst, const void* src, std::size_t n) {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    struct Copy { void* dst; const void* src; std::size_t n; } copy{dst, src, n};
    return !vise::core::invoke_guarded([](void* user) {
        const auto& c = *static_cast<Copy*>(user);
        std::memcpy(c.dst, c.src, c.n);
    }, &copy).faulted;
#else
    __try {
        std::memcpy(dst, src, n);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
}

std::uint64_t word_at(const void* p) {
    std::uint64_t v = 0;
    safe_copy(&v, p, sizeof(v));
    return v;
}

// ---- VI 1.0.2.1 texture sets -------------------------------------------------------------
// A set holds a streaming reference independently of the shader binding.
// Check the actual entry points in addition to the image identity gate.
constexpr std::uintptr_t kSetPool = texture_sets_1021::kSetPool;

std::uint64_t game_word(std::uintptr_t rva) {
    return word_at(reinterpret_cast<const void*>(g_game + rva));
}

bool bind_sets() {
    const auto bind = []<typename Fn>(Fn& fn, std::uintptr_t rva, std::uint64_t first) {
        const auto* p = reinterpret_cast<const void*>(g_game + rva);
        if (!readable_ptr(p, 8, true) || word_at(p) != first) {
            return false;
        }
        fn = reinterpret_cast<Fn>(g_game + rva);
        return true;
    };
    namespace ts = texture_sets_1021;
    const std::uintptr_t find = g_game + ts::kFind;
    const auto* code = reinterpret_cast<const std::uint8_t*>(find);
    if (!readable_ptr(code, kFindEntryBytes, true) || !is_find_entry(code)) {
        return false;
    }
    g_sets.find = reinterpret_cast<decltype(g_sets.find)>(find);
    return bind(g_sets.request, ts::kRequest, ts::kRequestFirst) &&
           bind(g_sets.loaded, ts::kLoaded, ts::kLoadedFirst) &&
           bind(g_sets.release, ts::kRelease, ts::kReleaseFirst);
}

bool can_request(std::size_t count) {
    return texture_sets_1021::has_room(g_game, count, [](std::uintptr_t address) {
        return word_at(reinterpret_cast<const void*>(address));
    });
}

bool seh_update_set(BaseMipSet& set, bool release) {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    struct Args {
        BaseMipSet* set;
        bool release;
    } args{&set, release};
    return !vise::core::invoke_guarded([](void* user) {
        auto& a = *static_cast<Args*>(user);
        if (a.release) {
            a.set->release(g_sets);
        } else {
            a.set->update(g_sets);
        }
    }, &args).faulted;
#else
    __try {
        if (release) {
            set.release(g_sets);
        } else {
            set.update(g_sets);
        }
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
// ---- DirectStorage hooks --------------------------------------------------------------------------
struct DsRequest {
    std::uint64_t options;
    void* destination;
    std::uint64_t page_offset;
    std::uint32_t destination_size;
    std::uint32_t pad0;
    const void* source;
    std::uint64_t offset;
    std::uint32_t source_size;
    std::uint32_t intermediate_size;
    std::uint64_t tag;
    const char* name;
};
static_assert(sizeof(DsRequest) == 0x48, "DirectStorage request layout");

struct DsQueueDesc {
    std::uint64_t source_type;
    std::uint16_t capacity;
    std::int8_t priority;
    const char* name;
    std::uint64_t unknown;
};

using GetFactoryFn = HRESULT (*)(const GUID*, void**);
using OpenFileFn = HRESULT (*)(void*, const wchar_t*, const GUID*, void**);
using CreateQueueFn = HRESULT (*)(void*, const DsQueueDesc*, const GUID*, void**);
using EnqueueFn = void (*)(void*, const DsRequest*);

constexpr std::size_t kMaxQueueHooks = 8;
struct QueueHookEntry {
    void** vtable = nullptr;
    void** slot = nullptr;
    EnqueueFn original = nullptr;
};

std::array<QueueHookEntry, kMaxQueueHooks> g_queue_hooks{};
std::atomic<std::size_t> g_queue_hook_count{0};

std::mutex g_hook_mx;
std::atomic<OpenFileFn> g_open_file{nullptr};
std::atomic<CreateQueueFn> g_create_queue{nullptr};
void** g_open_file_slot = nullptr;
void** g_create_queue_slot = nullptr;
std::atomic<GetFactoryFn> g_real_factory{nullptr};
std::atomic<bool> g_iat_armed{false};
std::atomic<bool> g_early_done{false};
std::atomic<bool> g_factory_hooked{false};
std::mutex g_swap_mx;

void swap_tables();
bool hook_queue_vtable(void** qm);

bool is_pool_file(const wchar_t* path) {
    constexpr std::size_t m = 5;  // ".ttpf"
    const std::size_t n = std::wcslen(path);
    return n > m && _wcsicmp(path + n - m, L".ttpf") == 0;
}

bool seh_read_obj(void** dst, void** src) {
    __try {
        if (dst == nullptr || src == nullptr) {
            return false;
        }
        *dst = *src;
        return *dst != nullptr;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool seh_copy_request(DsRequest* dst, const DsRequest* src) {
    __try {
        if (dst == nullptr || src == nullptr) {
            return false;
        }
        *dst = *src;
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

HRESULT seh_call_get_factory(GetFactoryFn fn, const GUID* iid, void** obj) {
    __try {
        if (fn == nullptr) {
            return E_FAIL;
        }
        return fn(iid, obj);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return E_FAIL;
    }
}

HRESULT seh_call_open_file(OpenFileFn fn, void* factory, const wchar_t* path, const GUID* iid, void** obj) {
    __try {
        if (fn == nullptr) {
            return E_FAIL;
        }
        return fn(factory, path, iid, obj);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return E_FAIL;
    }
}

HRESULT seh_call_create_queue(CreateQueueFn fn, void* factory, const DsQueueDesc* desc, const GUID* iid, void** obj) {
    __try {
        if (fn == nullptr) {
            return E_FAIL;
        }
        return fn(factory, desc, iid, obj);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return E_FAIL;
    }
}

bool seh_call_enqueue(EnqueueFn fn, void* queue, const DsRequest* req) {
    __try {
        if (fn == nullptr || req == nullptr) {
            return false;
        }
        fn(queue, req);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

EnqueueFn find_original_enqueue(void* queue) noexcept {
    const std::size_t count = g_queue_hook_count.load(std::memory_order_acquire);
    if (count == 0) {
        return nullptr;
    }
    void* vtable = nullptr;
    if (queue != nullptr && seh_read_obj(&vtable, static_cast<void**>(queue))) {
        auto** const qm = static_cast<void**>(vtable);
        for (std::size_t i = 0; i < count && i < kMaxQueueHooks; ++i) {
            if (g_queue_hooks[i].vtable == qm) {
                return g_queue_hooks[i].original;
            }
        }
    }
    return g_queue_hooks[0].original;
}

bool bind_opened_pool(std::wstring_view copied, const void* opened) {
    if (opened == nullptr || copied.empty()) {
        return false;
    }
    for (auto& pool : g_pools) {
        const PoolPlan& plan = pool->plan;
        if (path_matches_pool(copied, plan.rel, plan.in_pack)) {
            if (pool->handles.find(opened) == nullptr) {
                const std::size_t slot = pool->handles.bind(opened);
                if (slot < PoolHandleTable::kCapacity) {
                    log_line("the game opened " + narrow(std::wstring(copied)));
                } else {
                    log_line("too many open handles for " + plan.rel + "; keeping existing handles");
                }
            }
            return true;
        }
    }
    return false;
}

struct SwapCommit {
    volatile std::uint64_t* table_slot;
    std::uint64_t new_table;
    volatile std::uint32_t* count_slot;
    std::uint32_t new_count;
    volatile std::uint64_t* virtual_slot;
    std::uint64_t old_virtual;
    std::uint64_t new_virtual;
    bool update_virtual;
};

bool seh_commit_swap(const SwapCommit* w) {
    __try {
        if (w == nullptr || w->table_slot == nullptr || w->count_slot == nullptr) {
            return false;
        }
        InterlockedExchange64(reinterpret_cast<volatile LONG64*>(w->table_slot), static_cast<LONG64>(w->new_table));
        InterlockedExchange(reinterpret_cast<volatile LONG*>(w->count_slot), static_cast<LONG>(w->new_count));
        if (w->update_virtual && w->virtual_slot != nullptr) {
            InterlockedCompareExchange64(reinterpret_cast<volatile LONG64*>(w->virtual_slot),
                                         static_cast<LONG64>(w->new_virtual),
                                         static_cast<LONG64>(w->old_virtual));
        }
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

HRESULT ds_open_file(void* factory, const wchar_t* path, const GUID* iid, void** obj) noexcept {
    HookScope scope;
    const HRESULT hr = seh_call_open_file(g_open_file.load(std::memory_order_acquire), factory, path, iid, obj);
    void* opened = nullptr;
    wchar_t copied[kMaxPathChars]{};
    if (FAILED(hr) || !seh_read_obj(&opened, obj) || !copy_pool_path(copied, kMaxPathChars, path)) {
        return hr;
    }
    try {
        if (!g_ready.is_open()) {
            if (!is_pool_file(copied)) {
                return hr;
            }
            // Record early .ttpf opens before waiting so even if the hold times out,
            // stage_dgtex can still bind this handle before opening the gate.
            g_early_opens.record(std::wstring(copied), opened);
            const ULONGLONG since = GetTickCount64();
            const bool ready = g_ready.wait(kMaxHold);
            log_line(format("held %s for %.1f s until the texture files were read%s", narrow(copied).c_str(),
                            static_cast<double>(GetTickCount64() - since) / 1000.0, ready ? "" : "; gave up waiting"));
            if (!ready || g_stop.load(std::memory_order_acquire)) {
                return hr;
            }
        }
        if (!g_stop.load(std::memory_order_acquire)) {
            bind_opened_pool(copied, opened);
        }
    } catch (...) {
    }
    return hr;
}

HRESULT ds_create_queue(void* factory, const DsQueueDesc* desc, const GUID* iid, void** out_queue) noexcept {
    HookScope scope;
    const HRESULT hr =
        seh_call_create_queue(g_create_queue.load(std::memory_order_acquire), factory, desc, iid, out_queue);
    if (FAILED(hr) || g_stop.load(std::memory_order_acquire)) {
        return hr;
    }
    try {
        void* queue = nullptr;
        void* vtable = nullptr;
        if (seh_read_obj(&queue, out_queue) && seh_read_obj(&vtable, static_cast<void**>(queue))) {
            hook_queue_vtable(static_cast<void**>(vtable));
        }
    } catch (...) {
    }
    return hr;
}

void serve(EnqueueFn original, void* queue, const DsRequest* r, const void* bytes, std::uint32_t size) {
    DsRequest mine = *r;
    mine.options = (r->options & ~kZlibFlag) | kMemorySourceFlag;
    mine.source = bytes;
    mine.offset = 0;
    mine.source_size = size;
    mine.intermediate_size = 0;
    seh_call_enqueue(original, queue, &mine);
}

void ds_enqueue(void* queue, const DsRequest* r) noexcept {
    HookScope scope;
    const EnqueueFn original = find_original_enqueue(queue);
    DsRequest req{};
    if (!seh_copy_request(&req, r)) {
        seh_call_enqueue(original, queue, r);
        return;
    }
    bool served = false;
    try {
        if (g_ready.is_open() && !g_stop.load(std::memory_order_acquire) &&
            req.source != nullptr && (req.options & kMemorySourceFlag) == 0u) {
            for (auto& pool : g_pools) {
                PoolState& p = *pool;
                PoolHandleTable::Binding* const binding = p.handles.find(req.source);
                if (binding == nullptr) {
                    continue;
                }
                const auto ensure_swapped = [&] {
                    if (!binding->swapped.load(std::memory_order_acquire)) {
                        std::lock_guard<std::mutex> lock(g_swap_mx);
                        if (!binding->swapped.load(std::memory_order_relaxed)) {
                            swap_tables();
                        }
                    }
                };
                const PoolPlan& plan = p.plan;
                const std::uint64_t n1 = plan.keys.size();
                if (n1 > std::numeric_limits<std::uint64_t>::max() / 16u ||
                    plan.etpf > std::numeric_limits<std::uint64_t>::max() - 16u) {
                    break;
                }
                const std::uint64_t records_bytes = n1 * 16u;
                const std::uint64_t keys_bytes = n1 * 8u;
                const std::uint64_t records_at = plan.etpf + 16u;
                if (records_bytes > std::numeric_limits<std::uint64_t>::max() - records_at) {
                    break;
                }
                const std::uint64_t keys_at = records_at + records_bytes;
                if (req.offset == plan.etpf && req.destination_size == 16u) {
                    // The game has its chunk table and is about to read the index: swap in the longer table now.
                    ensure_swapped();
                    served = true;
                    serve(original, queue, &req, plan.header.data(), 16u);
                    break;
                }
                if (req.offset == records_at && records_bytes <= 0xFFFFFFFFu && req.destination_size == records_bytes &&
                    plan.records.size() >= static_cast<std::size_t>(records_bytes)) {
                    ensure_swapped();
                    served = true;
                    serve(original, queue, &req, plan.records.data(), static_cast<std::uint32_t>(records_bytes));
                    log_line("served the texture records of " + plan.rel);
                    break;
                }
                if (req.offset == keys_at && keys_bytes <= 0xFFFFFFFFu && req.destination_size == keys_bytes &&
                    plan.keys.size() * sizeof(std::uint64_t) >= static_cast<std::size_t>(keys_bytes)) {
                    ensure_swapped();
                    served = true;
                    serve(original, queue, &req, plan.keys.data(), static_cast<std::uint32_t>(keys_bytes));
                    p.keys_served.store(GetTickCount64(), std::memory_order_release);
                    log_line("served the keys of " + plan.rel);
                    break;
                }
                if (req.offset >= plan.file_size &&
                    plan.region.size() <= std::numeric_limits<std::uint64_t>::max() - plan.file_size &&
                    req.offset < plan.file_size + plan.region.size()) {
                    const std::uint64_t at = req.offset - plan.file_size;
                    if ((req.options & kZlibFlag) == 0u && req.source_size == req.destination_size &&
                        static_cast<std::uint64_t>(req.destination_size) <= plan.region.size() - at) {
                        // Serve BEFORE logging so a logging exception can never let a past-EOF
                        // read fall through to real DirectStorage.
                        served = true;
                        serve(original, queue, &req, plan.region.data() + static_cast<std::size_t>(at),
                              req.destination_size);
                        if (p.reads.fetch_add(1) == 0) {
                            log_line("the game read new texture data from " + plan.rel);
                        }
                        static std::atomic<int> logged{0};
                        if (logged.fetch_add(1) < 64) {
                            std::uint64_t key = 0;
                            std::uint64_t part = 0;
                            for (const PoolPlan::Span& span : plan.spans) {
                                if (at >= span.at && at < span.at + span.size) {
                                    key = span.key;
                                    part = at - span.at;
                                    break;
                                }
                            }
                            log_line(format("read %016llX: bytes %llu-%llu of its data",
                                            static_cast<unsigned long long>(key),
                                            static_cast<unsigned long long>(part),
                                            static_cast<unsigned long long>(part + req.destination_size)));
                        }
                        break;
                    }
                    log_line(format("a read of new data this plugin cannot answer: %s offset 0x%llX, %u -> %u bytes, options 0x%llX",
                                    plan.rel.c_str(), static_cast<unsigned long long>(req.offset), req.source_size,
                                    req.destination_size, static_cast<unsigned long long>(req.options)));
                }
                break;
            }
        }
    } catch (...) {
    }
    if (!served) {
        seh_call_enqueue(original, queue, r);
    }
}

HRESULT seh_get_factory(GetFactoryFn fn, void** o) {
    return seh_call_get_factory(fn, &kFactoryIid, o);
}

HRESULT seh_create_queue(CreateQueueFn fn, void* factory, const DsQueueDesc* desc, void** o) {
    return seh_call_create_queue(fn, factory, desc, nullptr, o);
}

bool patch_slot(void** slot, void* fn) {
    DWORD prot = 0;
    if (VirtualProtect(slot, sizeof(void*), PAGE_READWRITE, &prot) == 0) {
        return false;
    }
    InterlockedExchangePointer(slot, fn);
    DWORD ignored = 0;
    VirtualProtect(slot, sizeof(void*), prot, &ignored);
    FlushInstructionCache(GetCurrentProcess(), slot, sizeof(void*));
    return true;
}

void** factory_slot() { return reinterpret_cast<void**>(g_game + kGetFactoryIatRva); }

bool hook_queue_vtable_locked(void** qm) {
    if (!readable_ptr(qm, sizeof(void*) * (kEnqueueSlot + 1), false) ||
        !readable_ptr(qm[kEnqueueSlot], 1, true)) {
        return false;
    }
    if (qm[kEnqueueSlot] == reinterpret_cast<void*>(&ds_enqueue)) {
        return true;
    }
    const std::size_t count = g_queue_hook_count.load(std::memory_order_relaxed);
    for (std::size_t i = 0; i < count && i < kMaxQueueHooks; ++i) {
        if (g_queue_hooks[i].vtable == qm) {
            return patch_slot(&qm[kEnqueueSlot], reinterpret_cast<void*>(&ds_enqueue));
        }
    }
    if (count >= kMaxQueueHooks) {
        return false;
    }
    g_queue_hooks[count] = QueueHookEntry{qm, &qm[kEnqueueSlot], reinterpret_cast<EnqueueFn>(qm[kEnqueueSlot])};
    g_queue_hook_count.store(count + 1u, std::memory_order_release);
    if (!patch_slot(&qm[kEnqueueSlot], reinterpret_cast<void*>(&ds_enqueue))) {
        g_queue_hook_count.store(count, std::memory_order_release);
        g_queue_hooks[count] = {};
        return false;
    }
    return true;
}

bool hook_queue_vtable(void** qm) {
    if (!readable_ptr(qm, sizeof(void*) * (kEnqueueSlot + 1), false)) {
        return false;
    }
    if (qm[kEnqueueSlot] == reinterpret_cast<void*>(&ds_enqueue)) {
        return true;
    }
    std::lock_guard<std::mutex> lock(g_hook_mx);
    if (g_stop.load(std::memory_order_acquire)) {
        return false;
    }
    return hook_queue_vtable_locked(qm);
}

std::string hook_factory_object_locked(void* factory, bool probe_queue) {
    if (g_factory_hooked.load(std::memory_order_acquire)) {
        return {};
    }
    if (!readable_ptr(factory, sizeof(void*), false)) {
        return "DirectStorage did not hand out its factory";
    }
    auto** const fm = *static_cast<void***>(factory);
    if (!readable_ptr(fm, sizeof(void*) * (kCreateQueueSlot + 1), false) ||
        !readable_ptr(fm[kOpenFileSlot], 1, true) ||
        !readable_ptr(fm[kCreateQueueSlot], 1, true)) {
        return "DirectStorage's factory looks different";
    }
    auto* const orig_create_queue = reinterpret_cast<CreateQueueFn>(fm[kCreateQueueSlot]);
    auto* const orig_open_file = reinterpret_cast<OpenFileFn>(fm[kOpenFileSlot]);
    if (probe_queue) {
        const DsQueueDesc desc{0, 16, 0, "vise-textures", 1};
        void* queue = nullptr;
        if (FAILED(seh_create_queue(orig_create_queue, factory, &desc, &queue)) ||
            !readable_ptr(queue, sizeof(void*), false)) {
            return "DirectStorage did not make a queue";
        }
        auto** const qm = *static_cast<void***>(queue);
        if (!hook_queue_vtable_locked(qm)) {
            return "cannot change DirectStorage's queue method";
        }
    }
    // Patch CreateQueue and Enqueue BEFORE OpenFile so no opened pool can ever enqueue unhooked.
    g_create_queue.store(orig_create_queue, std::memory_order_release);
    if (fm[kCreateQueueSlot] != reinterpret_cast<void*>(&ds_create_queue)) {
        if (!patch_slot(&fm[kCreateQueueSlot], reinterpret_cast<void*>(&ds_create_queue))) {
            return "cannot change DirectStorage's queue-create method";
        }
        g_create_queue_slot = &fm[kCreateQueueSlot];
    }
    g_open_file.store(orig_open_file, std::memory_order_release);
    if (fm[kOpenFileSlot] != reinterpret_cast<void*>(&ds_open_file)) {
        if (!patch_slot(&fm[kOpenFileSlot], reinterpret_cast<void*>(&ds_open_file))) {
            if (g_create_queue_slot != nullptr) {
                patch_slot(g_create_queue_slot, reinterpret_cast<void*>(orig_create_queue));
                g_create_queue_slot = nullptr;
            }
            return "cannot change DirectStorage's file method";
        }
        g_open_file_slot = &fm[kOpenFileSlot];
    }
    g_factory_hooked.store(true, std::memory_order_release);
    return {};
}

std::string install_ds_hooks_with(GetFactoryFn get_factory) {
    if (!readable_ptr(reinterpret_cast<void*>(get_factory), 1, true)) {
        return "DirectStorage is not set up yet";
    }
    void* factory = nullptr;
    if (FAILED(seh_get_factory(get_factory, &factory)) || !readable_ptr(factory, sizeof(void*), false)) {
        return "DirectStorage did not hand out its factory";
    }
    std::lock_guard<std::mutex> lock(g_hook_mx);
    if (g_stop.load(std::memory_order_acquire)) {
        return "stopped";
    }
    return hook_factory_object_locked(factory, /*probe_queue=*/true);
}

std::string install_ds_hooks() {
    void** const iat = factory_slot();
    if (!readable_ptr(iat, sizeof(void*), false)) {
        return "the game's DirectStorage import is not readable";
    }
    auto* const current = reinterpret_cast<GetFactoryFn>(word_at(iat));
    return install_ds_hooks_with(current);
}

// ---- start before the game ----------------------------------------------------------------------
HRESULT first_get_factory(const GUID* iid, void** out) noexcept {
    HookScope scope;
    const GetFactoryFn real_fn = g_real_factory.load(std::memory_order_acquire);
    const HRESULT hr = seh_call_get_factory(real_fn, iid, out);
    if (FAILED(hr)) {
        return hr;
    }
    try {
        if (!g_stop.load(std::memory_order_acquire)) {
            void* factory = nullptr;
            if (seh_read_obj(&factory, out)) {
                std::lock_guard<std::mutex> lock(g_hook_mx);
                if (!g_factory_hooked.load(std::memory_order_acquire) &&
                    !g_stop.load(std::memory_order_acquire)) {
                    // Hook the factory's CreateQueue + OpenFile BEFORE restoring the IAT slot so
                    // no concurrent thread can slip past first_get_factory unhooked.
                    const std::string err = hook_factory_object_locked(factory, /*probe_queue=*/false);
                    void** const slot = factory_slot();
                    if (g_iat_armed.load(std::memory_order_acquire) &&
                        word_at(slot) == reinterpret_cast<std::uint64_t>(&first_get_factory)) {
                        patch_slot(slot, reinterpret_cast<void*>(real_fn));
                        g_iat_armed.store(false, std::memory_order_release);
                    }
                    if (err.empty()) {
                        log_line(format("DirectStorage hooks set on the game's first DirectStorage call, at %.2f s",
                                        secs()));
                    } else {
                        log_line("early DirectStorage hook note: " + err);
                    }
                    g_early_done.store(true, std::memory_order_release);
                }
            }
        }
    } catch (...) {
    }
    return hr;
}

bool try_arm_iat_hook_now(std::string& error_out) {
    std::lock_guard<std::mutex> lock(g_hook_mx);
    if (g_factory_hooked.load(std::memory_order_acquire) || g_iat_armed.load(std::memory_order_acquire)) {
        return true;
    }
    void** const slot = factory_slot();
    if (!readable_ptr(slot, sizeof(void*), false)) {
        return false;
    }
    const std::uint64_t target_fn = word_at(slot);
    if (!readable_ptr(reinterpret_cast<const void*>(target_fn), 1, true)) {
        return false;
    }
    if (target_fn == reinterpret_cast<std::uint64_t>(&first_get_factory)) {
        g_iat_armed.store(true, std::memory_order_release);
        return true;
    }
    g_real_factory.store(reinterpret_cast<GetFactoryFn>(target_fn), std::memory_order_release);
    if (!patch_slot(slot, reinterpret_cast<void*>(&first_get_factory))) {
        error_out = "cannot change the game's DirectStorage import";
        return false;
    }
    g_iat_armed.store(true, std::memory_order_release);
    log_line(format("ready before the game's first DirectStorage call, at %.2f s", secs()));
    return true;
}

void disarm_iat_hook_locked() {
    if (!g_iat_armed.load(std::memory_order_acquire)) {
        return;
    }
    void** const slot = factory_slot();
    const GetFactoryFn real_fn = g_real_factory.load(std::memory_order_acquire);
    if (real_fn != nullptr && readable_ptr(slot, sizeof(void*), false) &&
        word_at(slot) == reinterpret_cast<std::uint64_t>(&first_get_factory)) {
        patch_slot(slot, reinterpret_cast<void*>(real_fn));
    }
    g_iat_armed.store(false, std::memory_order_release);
}

std::string install_before_game() {
    const auto wait = [](int ms) {
        std::this_thread::sleep_for(std::chrono::milliseconds(ms));
        return !g_stop.load(std::memory_order_acquire);
    };
    const ULONGLONG begin = GetTickCount64();
    std::string arm_err;
    while (!g_iat_armed.load(std::memory_order_acquire) &&
           !g_factory_hooked.load(std::memory_order_acquire)) {
        if (try_arm_iat_hook_now(arm_err)) {
            break;
        }
        if (!arm_err.empty()) {
            return arm_err;
        }
        if (GetTickCount64() - begin > 60000u) {
            return "the game's DirectStorage import was never bound";
        }
        if (!wait(1)) {
            return "stopped";
        }
    }
    const ULONGLONG armed_at = GetTickCount64();
    while (!g_early_done.load(std::memory_order_acquire) &&
           !g_factory_hooked.load(std::memory_order_acquire) &&
           GetTickCount64() - armed_at < kEarlyCallWaitMs) {
        if (!wait(5)) {
            std::lock_guard<std::mutex> lock(g_hook_mx);
            disarm_iat_hook_locked();
            return "stopped";
        }
    }
    if (g_factory_hooked.load(std::memory_order_acquire)) {
        return {};
    }
    // The game did not call DStorageGetFactory within kEarlyCallWaitMs (e.g. already called it
    // before VISE attached): restore the IAT slot and fall back to the direct hook loop.
    GetFactoryFn real_fn = nullptr;
    {
        std::lock_guard<std::mutex> lock(g_hook_mx);
        if (g_factory_hooked.load(std::memory_order_acquire)) {
            return {};
        }
        disarm_iat_hook_locked();
        real_fn = g_real_factory.load(std::memory_order_acquire);
    }
    std::string error = "not tried";
    for (int tries = 0; !g_stop.load(std::memory_order_acquire) && tries < 120; ++tries) {
        error = real_fn != nullptr ? install_ds_hooks_with(real_fn) : install_ds_hooks();
        if (error.empty()) {
            log_line(format("DirectStorage hooks set on fallback probe, at %.2f s", secs()));
            return {};
        }
        for (int i = 0; i < 10 && !g_stop.load(std::memory_order_acquire); ++i) {
            std::this_thread::sleep_for(std::chrono::milliseconds(100));
        }
    }
    return error;
}

void remove_ds_hooks() {
    std::lock_guard<std::mutex> lock(g_hook_mx);
    disarm_iat_hook_locked();
    const std::size_t qcount = g_queue_hook_count.load(std::memory_order_acquire);
    for (std::size_t i = 0; i < qcount && i < kMaxQueueHooks; ++i) {
        if (g_queue_hooks[i].slot != nullptr &&
            readable_ptr(g_queue_hooks[i].slot, sizeof(void*), false) &&
            *g_queue_hooks[i].slot == reinterpret_cast<void*>(&ds_enqueue)) {
            patch_slot(g_queue_hooks[i].slot, reinterpret_cast<void*>(g_queue_hooks[i].original));
        }
        g_queue_hooks[i] = {};
    }
    g_queue_hook_count.store(0u, std::memory_order_release);
    if (g_open_file_slot != nullptr && readable_ptr(g_open_file_slot, sizeof(void*), false) &&
        *g_open_file_slot == reinterpret_cast<void*>(&ds_open_file)) {
        patch_slot(g_open_file_slot, reinterpret_cast<void*>(g_open_file.load(std::memory_order_acquire)));
    }
    if (g_create_queue_slot != nullptr && readable_ptr(g_create_queue_slot, sizeof(void*), false) &&
        *g_create_queue_slot == reinterpret_cast<void*>(&ds_create_queue)) {
        patch_slot(g_create_queue_slot, reinterpret_cast<void*>(g_create_queue.load(std::memory_order_acquire)));
    }
    g_open_file_slot = nullptr;
    g_create_queue_slot = nullptr;
    g_factory_hooked.store(false, std::memory_order_release);
    g_early_done.store(false, std::memory_order_release);
}
#else
// ---- PengVIn's file watcher, where Windows has the DirectStorage hooks ---------------------------
// PengVIn's DirectStorage asks the watcher before and after each read of a pool file it claimed
// at the open. A read ds_enqueue serves from memory is skipped on disk here and filled with the
// same bytes in after_read. on_object hands over the file object the game's pool record holds,
// as ds_open_file takes it from the open.
std::mutex g_swap_mx;
std::atomic<std::uint64_t> g_watch{0};
std::mutex g_open_paths_mx;
std::vector<std::string> g_open_paths;  // per pool: the path of its last claimed open, for the log

// What the open callback of one start's watcher looks at. An open can still come in while the watcher is
// being taken out (the host lets a callback that already began finish), so it never touches g_pools before
// `state` says the plans stay: the first matching open claims them, and reload() retires only unclaimed
// ones. Never freed, for the same late open; it is a few bytes per pool.
struct WatchPlans {
    enum State : int { kOpen, kClaimed, kRetired };
    struct Pool {
        std::string rel;
        bool in_pack;
    };
    std::vector<Pool> pools;  // g_pools' order
    std::atomic<int> state{kOpen};

    bool claim() noexcept {
        int was = kOpen;
        return state.compare_exchange_strong(was, kClaimed, std::memory_order_acq_rel) || was == kClaimed;
    }
    bool retire() noexcept {
        int was = kOpen;
        return state.compare_exchange_strong(was, kRetired, std::memory_order_acq_rel) || was == kRetired;
    }
};
WatchPlans* g_watch_plans = nullptr;  // set before the worker starts, read by it and by start/reload

// Looks for the records of all open pools, until it has `due`'s (null: those of every pool whose index the title
// has read). Under g_swap_mx.
void swap_tables(const PoolState* due = nullptr);

// What after_read fills a skipped read with (before_read's cookie).
constexpr std::uint64_t kServeHeader = 1;
constexpr std::uint64_t kServeRecords = 2;
constexpr std::uint64_t kServeKeys = 3;
constexpr std::uint64_t kServeData = 4;

char fold_path_char(char c) {
    if (c == '/') {
        return '\\';
    }
    return c >= 'A' && c <= 'Z' ? static_cast<char>(c - 'A' + 'a') : c;
}

// ends_with's test on PengVIn's paths, which are the host's (with '/').
bool ends_with(std::string_view path, const std::string& tail_ascii) {
    const std::size_t n = path.size();
    const std::size_t m = tail_ascii.size();
    if (n <= m || (path[n - m - 1] != '\\' && path[n - m - 1] != '/')) {
        return false;
    }
    for (std::size_t i = 0; i < m; ++i) {
        if (fold_path_char(path[n - m + i]) != fold_path_char(tail_ascii[i])) {
            return false;
        }
    }
    return true;
}

PoolState* claimed_pool(std::uint64_t token) {
    return token != 0u && token <= g_pools.size() ? g_pools[static_cast<std::size_t>(token - 1u)].get() : nullptr;
}

std::uint64_t fw_on_open(std::uintptr_t user, const std::uint8_t* path, std::size_t len, std::uint64_t) noexcept {
    auto* const plans = reinterpret_cast<WatchPlans*>(user);
    if (plans == nullptr || path == nullptr || len == 0u) {
        return 0;
    }
    try {
        const std::string_view opened(reinterpret_cast<const char*>(path), len);
        const bool pack_dir = opened.find("/pack/") != std::string_view::npos ||
                              opened.find("\\pack\\") != std::string_view::npos;
        for (std::size_t i = 0; i < plans->pools.size(); ++i) {
            const WatchPlans::Pool& pool = plans->pools[i];
            if (ends_with(opened, pool.rel) && (pool.in_pack || !pack_dir)) {
                if (!plans->claim()) {
                    return 0;
                }
                g_pools[i]->open_count.fetch_add(1, std::memory_order_acq_rel);
                std::lock_guard<std::mutex> lock(g_open_paths_mx);
                g_open_paths[i].assign(opened);
                return static_cast<std::uint64_t>(i + 1u);
            }
        }
    } catch (...) {
    }
    return 0;
}

void fw_on_close(std::uintptr_t, std::uint64_t token) noexcept {
    PoolState* const pool = claimed_pool(token);
    if (pool == nullptr) {
        return;
    }
    if (pool->open_count.fetch_sub(1, std::memory_order_acq_rel) == 1) {
        // Every open handle for this pool has closed; clear any unswapped bindings so a later
        // reopen will not force a full memory scan looking for a closed file object.
        const std::size_t n = pool->handles.size();
        for (std::size_t i = 0u; i < n; ++i) {
            auto& b = pool->handles.at(i);
            if (!b.swapped.load(std::memory_order_acquire)) {
                b.file_object.store(nullptr, std::memory_order_release);
                b.swapped.store(true, std::memory_order_release);
            }
        }
    }
}

void fw_on_object(std::uintptr_t, std::uint64_t token, std::uintptr_t object) noexcept {
    PoolState* const pool = claimed_pool(token);
    if (pool == nullptr || object == 0u) {
        return;
    }
    const std::size_t slot = pool->handles.bind(reinterpret_cast<const void*>(object));
    try {
        std::string opened;
        {
            std::lock_guard<std::mutex> lock(g_open_paths_mx);
            opened = g_open_paths[static_cast<std::size_t>(token - 1u)];
        }
        if (slot == PoolHandleTable::kCapacity) {
            log_line("handle table full for " + pool->plan.rel + "; extra handle ignored (" + opened + ")");
        } else {
            log_line("the game opened " + opened);
        }
    } catch (...) {
    }
}

pengvin_read_plan_t fw_before_read(std::uintptr_t, std::uint64_t token, const pengvin_read_info_t* req) noexcept {
    const pengvin_read_plan_t usual{PENGVIN_PLAN_AS_USUAL, 0u, 0u};
    PoolState* const pool = claimed_pool(token);
    if (pool == nullptr || req == nullptr || req->path_kind != PENGVIN_PATH_DSTORAGE) {
        return usual;
    }
    try {
        PoolState& p = *pool;
        const PoolPlan& plan = p.plan;
        const std::uint64_t n1 = plan.keys.size();
        if (n1 > std::numeric_limits<std::uint64_t>::max() / 16u ||
            plan.etpf > std::numeric_limits<std::uint64_t>::max() - 16u) {
            return usual;
        }
        const std::uint64_t records_bytes = n1 * 16u;
        const std::uint64_t keys_bytes = n1 * 8u;
        const std::uint64_t records_at = plan.etpf + 16u;
        if (records_bytes > std::numeric_limits<std::uint64_t>::max() - records_at) {
            return usual;
        }
        const std::uint64_t keys_at = records_at + records_bytes;
        if (req->offset == plan.etpf && req->destination_size == 16u) {
            // The game has its chunk table and is about to read the index: swap in the longer table now.
            const auto needs_swap = [&p]() noexcept {
                const std::size_t n = p.handles.size();
                for (std::size_t i = 0u; i < n; ++i) {
                    if (!p.handles.at(i).swapped.load(std::memory_order_acquire))
                        return true;
                }
                return false;
            };
            if (needs_swap()) {
                std::lock_guard<std::mutex> lock(g_swap_mx);
                if (needs_swap()) {
                    swap_tables(&p);
                }
            }
            return {PENGVIN_PLAN_SKIP, 0u, kServeHeader};
        }
        if (req->offset == records_at && records_bytes <= 0xFFFFFFFFu && req->destination_size == records_bytes &&
            plan.records.size() >= static_cast<std::size_t>(records_bytes)) {
            log_line("served the texture records of " + plan.rel);
            return {PENGVIN_PLAN_SKIP, 0u, kServeRecords};
        }
        if (req->offset == keys_at && keys_bytes <= 0xFFFFFFFFu && req->destination_size == keys_bytes &&
            plan.keys.size() * sizeof(std::uint64_t) >= static_cast<std::size_t>(keys_bytes)) {
            p.keys_served.store(GetTickCount64(), std::memory_order_release);
            log_line("served the keys of " + plan.rel);
            return {PENGVIN_PLAN_SKIP, 0u, kServeKeys};
        }
        if (req->offset >= plan.file_size &&
            plan.region.size() <= std::numeric_limits<std::uint64_t>::max() - plan.file_size &&
            req->offset < plan.file_size + plan.region.size()) {
            const std::uint64_t at = req->offset - plan.file_size;
            if ((req->compression & PENGVIN_COMPRESSION_ZLIB) == 0u && req->source_size == req->destination_size &&
                req->destination_size <= plan.region.size() - at) {
                if (p.reads.fetch_add(1) == 0) {
                    log_line("the game read new texture data from " + plan.rel);
                }
                static std::atomic<int> logged{0};
                if (logged.fetch_add(1) < 64) {
                    std::uint64_t key = 0;
                    std::uint64_t part = 0;
                    for (const PoolPlan::Span& span : plan.spans) {
                        if (at >= span.at && at < span.at + span.size) {
                            key = span.key;
                            part = at - span.at;
                            break;
                        }
                    }
                    log_line(format("read %016llX: bytes %llu-%llu of its data",
                                    static_cast<unsigned long long>(key),
                                    static_cast<unsigned long long>(part),
                                    static_cast<unsigned long long>(part + req->destination_size)));
                }
                return {PENGVIN_PLAN_SKIP, 0u, kServeData};
            }
            log_line(format("a read of new data this plugin cannot answer: %s offset 0x%llX, %llu -> %llu bytes, compression 0x%X",
                            plan.rel.c_str(), static_cast<unsigned long long>(req->offset),
                            static_cast<unsigned long long>(req->source_size),
                            static_cast<unsigned long long>(req->destination_size), req->compression));
        }
    } catch (...) {
    }
    return usual;
}

std::int64_t fw_after_read(std::uintptr_t, std::uint64_t token, const pengvin_read_info_t* req, std::uint8_t* out,
                           std::size_t out_len, std::size_t filled, std::uint64_t cookie) noexcept {
    PoolState* const pool = claimed_pool(token);
    if (cookie == 0u || pool == nullptr || req == nullptr) {
        return static_cast<std::int64_t>(filled);
    }
    const PoolPlan& plan = pool->plan;
    const std::uint8_t* bytes = nullptr;
    switch (cookie) {
    case kServeHeader:
        bytes = plan.header.data();
        break;
    case kServeRecords:
        bytes = plan.records.data();
        break;
    case kServeKeys:
        bytes = reinterpret_cast<const std::uint8_t*>(plan.keys.data());
        break;
    case kServeData:
        bytes = plan.region.data() + static_cast<std::size_t>(req->offset - plan.file_size);
        break;
    default:
        return -1;
    }
    // before_read checked that the plan holds destination_size bytes from there.
    if (out == nullptr || req->destination_size > out_len) {
        return -1;
    }
    std::memcpy(out, bytes, static_cast<std::size_t>(req->destination_size));
    return static_cast<std::int64_t>(req->destination_size);
}

std::string install_ds_hooks() {
    {
        std::lock_guard<std::mutex> lock(g_open_paths_mx);
        g_open_paths.assign(g_pools.size(), std::string{});
    }
    pengvin_file_watcher_t watcher{};
    watcher.size = PENGVIN_FILE_WATCHER_SIZE_V1_6;
    watcher.on_open = &fw_on_open;
    watcher.on_close = &fw_on_close;
    watcher.before_read = &fw_before_read;
    watcher.after_read = &fw_after_read;
    watcher.on_object = &fw_on_object;
    const std::uint64_t handle = platform::watch_files(watcher, reinterpret_cast<std::uintptr_t>(g_watch_plans));
    if (handle == 0u) {
        return "PengVIn did not take the file watcher";
    }
    g_watch.store(handle, std::memory_order_release);
    return {};
}

void remove_ds_hooks() {
    if (const std::uint64_t handle = g_watch.exchange(0u, std::memory_order_acq_rel); handle != 0u) {
        (void)platform::unwatch_files(handle);
    }
}

struct SwapCommit {
    volatile std::uint64_t* table_slot;
    std::uint64_t new_table;
    volatile std::uint32_t* count_slot;
    std::uint32_t new_count;
    volatile std::uint64_t* virtual_slot;
    std::uint64_t old_virtual;
    std::uint64_t new_virtual;
    bool update_virtual;
};

bool seh_commit_swap(const SwapCommit* w) {
    if (w == nullptr || w->table_slot == nullptr || w->count_slot == nullptr) {
        return false;
    }
    return !vise::core::invoke_guarded([](void* user) {
        const auto& c = *static_cast<const SwapCommit*>(user);
#if defined(_MSC_VER) && !defined(__clang__)
        (void)InterlockedExchange64(reinterpret_cast<volatile LONG64*>(c.table_slot),
                                    static_cast<LONG64>(c.new_table));
        (void)InterlockedExchange(reinterpret_cast<volatile LONG*>(c.count_slot),
                                  static_cast<LONG>(c.new_count));
        if (c.update_virtual && c.virtual_slot != nullptr) {
            (void)InterlockedCompareExchange64(reinterpret_cast<volatile LONG64*>(c.virtual_slot),
                                               static_cast<LONG64>(c.new_virtual),
                                               static_cast<LONG64>(c.old_virtual));
        }
#else
        (void)__atomic_exchange_n(c.table_slot, c.new_table, __ATOMIC_SEQ_CST);
        (void)__atomic_exchange_n(c.count_slot, c.new_count, __ATOMIC_SEQ_CST);
        if (c.update_virtual && c.virtual_slot != nullptr) {
            std::uint64_t expected = c.old_virtual;
            (void)__atomic_compare_exchange_n(c.virtual_slot, &expected, c.new_virtual, false,
                                              __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
        }
#endif
    }, const_cast<SwapCommit*>(w)).faulted;
}
#endif

// ---- longer chunk tables --------------------------------------------------------------------------
bool swap_one(PoolState& pool, std::uint8_t* rec) {
    const PoolPlan& plan = pool.plan;
    const std::uint64_t table = word_at(rec + 32);
    const std::uint64_t count = word_at(rec + 40);
    if (plan.chunk_count < 3u || static_cast<std::uint32_t>(count) != plan.chunk_count ||
        plan.stock_chunks.size() < static_cast<std::size_t>(plan.chunk_count) ||
        static_cast<std::size_t>(plan.chunk_count) > (std::numeric_limits<std::size_t>::max() / 8u) ||
        !readable_ptr(reinterpret_cast<const void*>(table), static_cast<std::size_t>(plan.chunk_count) * 8u, false)) {
        return false;
    }
    for (const std::uint32_t k : {0u, 1u, plan.chunk_count / 2u, plan.chunk_count - 1u}) {
        if (word_at(reinterpret_cast<const std::uint8_t*>(table) + static_cast<std::size_t>(k) * 8u) != plan.stock_chunks[k]) {
            return false;
        }
    }
    const std::size_t words = plan.new_chunks.size();
    if (words == 0u || words > 8000000u || words > (std::numeric_limits<std::size_t>::max() / 8u)) {
        return false;
    }
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    auto* const new_table = static_cast<std::uint64_t*>(VirtualAlloc(nullptr, words * 8u, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
#else
    auto* const new_table = static_cast<std::uint64_t*>(platform::alloc_table(words * 8u));
#endif
    if (new_table == nullptr) {
        return false;
    }
    std::memcpy(new_table, plan.new_chunks.data(), words * 8u);
    SwapCommit commit{};
    commit.table_slot = reinterpret_cast<volatile std::uint64_t*>(rec + 32);
    commit.new_table = reinterpret_cast<std::uint64_t>(new_table);
    commit.count_slot = reinterpret_cast<volatile std::uint32_t*>(rec + 40);
    commit.new_count = static_cast<std::uint32_t>(words);
    commit.virtual_slot = reinterpret_cast<volatile std::uint64_t*>(rec + 8);
    commit.old_virtual = plan.virtual_size;
    commit.new_virtual = plan.new_virtual_size;
    commit.update_virtual = word_at(rec + 8) == plan.virtual_size;
    // Kept for the life of the process: game threads may still read the old or new table during a swap.
    // A failed commit is leaked on purpose, because a partial publish must stay readable.
    if (!seh_commit_swap(&commit)) {
        log_line("could not update the chunk table of " + plan.rel);
        return false;
    }
    log_line("swapped the chunk table of " + plan.rel);
    return true;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
void swap_tables() {
    struct Target {
        PoolState* pool = nullptr;
        PoolHandleTable::Binding* binding = nullptr;
        std::uint64_t file_addr = 0;
    };
    std::vector<Target> want;
    for (auto& pool : g_pools) {
        const std::size_t count = pool->handles.size();
        for (std::size_t idx = 0; idx < count; ++idx) {
            auto& binding = pool->handles.at(idx);
            const void* const fobj = binding.file_object.load(std::memory_order_acquire);
            if (fobj != nullptr && !binding.swapped.load(std::memory_order_relaxed)) {
                want.push_back(Target{pool.get(), &binding, reinterpret_cast<std::uint64_t>(fobj)});
            }
        }
    }
    if (want.empty()) {
        return;
    }
    const ULONGLONG start = GetTickCount64();
    constexpr std::size_t kWindow = 1u << 20;
    static std::vector<std::uint8_t> buf(kWindow);
    const auto buf_addr = reinterpret_cast<std::uintptr_t>(buf.data());
    std::uintptr_t cursor = 0x10000u;
    MEMORY_BASIC_INFORMATION mbi{};
    std::size_t left = want.size();
    while (left > 0 && !g_stop.load(std::memory_order_relaxed) &&
           VirtualQuery(reinterpret_cast<LPCVOID>(cursor), &mbi, sizeof(mbi)) != 0) {
        const auto base = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
        const auto end = base + mbi.RegionSize;
        if (end <= cursor) {
            break;
        }
        cursor = end;
        if (mbi.State != MEM_COMMIT || mbi.Type != MEM_PRIVATE || (mbi.Protect & 0xFFu) != PAGE_READWRITE ||
            (mbi.Protect & (PAGE_GUARD | PAGE_WRITECOMBINE | PAGE_NOCACHE)) != 0u) {
            continue;
        }
        // Scan with 40-byte overlap between 1 MiB windows so a 48-byte pool record straddling
        // a window boundary is never skipped.
        for_each_scan_window(base, end, kWindow, 48u, 8u, [&](std::uintptr_t at, std::size_t n) {
            if (left == 0 || g_stop.load(std::memory_order_relaxed)) {
                return false;
            }
            if (ranges_overlap(at, n, buf_addr, buf.size()) ||
                !safe_copy(buf.data(), reinterpret_cast<const void*>(at), n)) {
                return true;
            }
            for (std::size_t i = 0; i + 48 <= n && left > 0; i += 8u) {
                std::uint64_t v = 0;
                std::memcpy(&v, buf.data() + i, sizeof(v));
                for (Target& t : want) {
                    if (!t.binding->swapped.load(std::memory_order_relaxed) &&
                        v == t.file_addr &&
                        swap_one(*t.pool, reinterpret_cast<std::uint8_t*>(at + i))) {
                        t.binding->swapped.store(true, std::memory_order_release);
                        --left;
                    }
                }
            }
            return left > 0;
        });
    }
    log_line(format("looked for %zu pool record(s) in %.1f s; %zu not found yet", want.size(),
                    static_cast<double>(GetTickCount64() - start) / 1000.0, left));
}
#else
// PengVIn: the same search in another order. Going up through the whole address space took about 20 s for each
// pool here, on the thread that loads the title:
//  - PengVIn does not say which memory is write-combined (it answers PAGE_READWRITE), so the test above never
//    leaves out the title's graphics memory. The CPU reads that at 25-45 MB/s when it is on the card.
//  - Nothing was kept from one pool to the next.
//  - Memory the title only committed was faulted in, and any pool that was open but not read yet kept the search
//    going to the very end.
struct Region {
    std::uintptr_t begin = 0;
    std::uintptr_t end = 0;
};
struct KnownRecord {
    std::uintptr_t record = 0;
    Region region;
};
std::vector<KnownRecord> g_known;  // where records were found, the last one first; under g_swap_mx
constexpr std::size_t kMaxKnown = 8;

constexpr std::uintptr_t kPageBytes = 4096;
constexpr std::size_t kWindow = 1u << 20;
constexpr std::size_t kRecordBytes = 48;
constexpr std::size_t kWindowOverlap = 64;  // a record across two windows is whole in the second
alignas(4096) std::uint8_t g_window[kWindow];  // under g_swap_mx

// PengVIn places nearly all of the title's memory below 128 GiB. Only the order depends on it.
constexpr std::uintptr_t kTitleSpaceEnd = 1ull << 37;

class RecordSearch {
public:
    explicit RecordSearch(const PoolState* due) {
        for (auto& pool : g_pools) {
            const std::size_t n = pool->handles.size();
            for (std::size_t bi = 0u; bi < n; ++bi) {
                auto& b = pool->handles.at(bi);
                const auto object = reinterpret_cast<std::uint64_t>(b.file_object.load(std::memory_order_acquire));
                if (object == 0u || b.swapped.load(std::memory_order_relaxed)) {
                    continue;
                }
                const bool is_due =
                    due != nullptr ? pool.get() == due : pool->keys_served.load(std::memory_order_acquire) != 0u;
                targets_.push_back({object, pool.get(), &b, is_due});
                due_ += is_due ? 1u : 0u;
            }
        }
        left_ = due_;
        if (!targets_.empty()) {
            const auto [low, high] = std::minmax_element(
                targets_.begin(), targets_.end(), [](const Target& a, const Target& b) { return a.object < b.object; });
            low_ = low->object;
            span_ = high->object - low->object;
        }
    }

    void run() {
        if (done()) {
            return;
        }
        const auto start = std::chrono::steady_clock::now();
        const char* const where = search();
        const std::chrono::duration<double, std::milli> took = std::chrono::steady_clock::now() - start;
        log_line(format("looked for %zu pool record(s) in %.1f ms (%s, %.1f MiB read); %zu not found yet", due_,
                        took.count(), where, static_cast<double>(read_) / (1024.0 * 1024.0), left_));
    }

private:
    struct Target {
        std::uint64_t object;
        PoolState* pool;
        PoolHandleTable::Binding* binding;
        bool due;
    };

    // Ordinary memory that was not in RAM, and the region it is in.
    struct Skipped {
        Region run;
        Region region;
    };

    bool done() const { return left_ == 0u || g_stop.load(std::memory_order_relaxed); }

    // Says where it ended.
    const char* search() {
        near_known();
        if (done()) {
            return "by a known one";
        }
        std::vector<Region> title;
        std::vector<Region> host;
        std::vector<Region> uncached;
        const std::uintptr_t above = list_regions(0x10000u, kTitleSpaceEnd, title, host);
        title_regions(title, uncached);
        if (!done()) {
            title.clear();
            (void)list_regions(above, std::numeric_limits<std::uintptr_t>::max(), title, host);
            title_regions(title, uncached);
        }
        if (done()) {
            return "in the title's memory";
        }
        // Not where a running title keeps them. The driver's mappings are PengVIn's own buffers here.
        for (const Region& region : host) {
            for (const platform::PageRun& run : runs_of(region)) {
                if (!run.driver) {
                    scan({run.begin, run.end}, region, false);
                }
            }
        }
        if (done()) {
            return "in the host's memory";
        }
        const bool saw_swap = swapped_out();
        if (done()) {
            return "in swapped-out memory";
        }
        for (const Region& run : uncached) {
            scan(run, run, true);
        }
        return saw_swap ? "everywhere" : "in all memory in RAM; the kernel does not say what is swapped out";
    }

    static bool searchable(const MEMORY_BASIC_INFORMATION& mbi) {
        return mbi.State == MEM_COMMIT && mbi.Type == MEM_PRIVATE && (mbi.Protect & 0xFFu) == PAGE_READWRITE &&
               (mbi.Protect & (PAGE_GUARD | PAGE_WRITECOMBINE | PAGE_NOCACHE)) == 0u;
    }

    // What of `region` is in RAM and not read yet. The rest that may hold something goes to skipped_.
    std::vector<platform::PageRun> runs_of(const Region& region) {
        std::vector<platform::PageRun> runs;
        std::vector<platform::PageRun> absent;
        for (const Region& part : unread(region)) {
            if (done()) {
                break;
            }
            platform::page_runs(part.begin, part.end, runs, absent);
        }
        for (const platform::PageRun& run : absent) {
            skipped_.push_back({{run.begin, run.end}, region});
        }
        return runs;
    }

    // `region` without what mark_read got. Each part takes one page of its read neighbour too, for a record across
    // the two.
    std::vector<Region> unread(const Region& region) const {
        std::vector<Region> parts;
        std::uintptr_t at = region.begin;
        std::uintptr_t from = region.begin;
        for (const Region& seen : read_whole_) {
            if (seen.end <= at) {
                continue;
            }
            if (seen.begin >= region.end) {
                break;
            }
            if (seen.begin > at) {
                parts.push_back({from, std::min(region.end, seen.begin + kPageBytes)});
            }
            at = seen.end;
            from = seen.end - kPageBytes;
        }
        if (at < region.end) {
            parts.push_back({from, region.end});
        }
        return parts;
    }

    void mark_read(const std::vector<Region>& regions) {
        read_whole_.insert(read_whole_.end(), regions.begin(), regions.end());
        std::sort(read_whole_.begin(), read_whole_.end(),
                  [](const Region& a, const Region& b) { return a.begin < b.begin; });
        std::size_t kept = 0;
        for (const Region& region : read_whole_) {
            if (kept != 0u && region.begin <= read_whole_[kept - 1u].end) {
                read_whole_[kept - 1u].end = std::max(read_whole_[kept - 1u].end, region.end);
            } else {
                read_whole_[kept++] = region;
            }
        }
        read_whole_.resize(kept);
    }

    // The pages runs_of left out, those of them that were written once: the kernel moved them to swap. Memory that
    // was only committed stays untouched. False when the kernel does not say which are which.
    bool swapped_out() {
        if (skipped_.empty()) {
            return true;
        }
        platform::PageMap map;
        std::vector<platform::PageRun> runs;
        bool all = true;
        for (const Skipped& s : skipped_) {
            if (done()) {
                break;
            }
            // With the page on either side, if that holds something: a record can lie across the two.
            runs.clear();
            all = map.written_runs(std::max(s.region.begin, s.run.begin - kPageBytes),
                                   std::min(s.region.end, s.run.end + kPageBytes), runs) && all;
            for (const platform::PageRun& run : runs) {
                scan({run.begin, run.end}, s.region, false);
            }
        }
        return all;
    }

    // The title makes its pool records together, so the next one is mostly within a few KiB of the last. The
    // host is asked again about every address: the title may have given the memory back.
    void near_known() {
        const std::vector<KnownRecord> known = g_known;
        std::uintptr_t reached = 0;
        for (const std::uintptr_t reach : {std::uintptr_t{1} << 20, std::uintptr_t{1} << 24, std::uintptr_t{1} << 28,
                                           std::numeric_limits<std::uintptr_t>::max()}) {
            for (const KnownRecord& k : known) {
                const std::uintptr_t record = k.record & ~std::uintptr_t{4095};
                if (reached != 0u && std::max(record - k.region.begin, k.region.end - record) <= reached) {
                    continue;  // read whole already
                }
                const std::uintptr_t begin = record - k.region.begin > reach ? record - reach : k.region.begin;
                const std::uintptr_t end = k.region.end - record > reach ? record + reach : k.region.end;
                std::vector<Region> now;
                (void)list_regions(begin, end, now, now);
                for (Region& region : now) {
                    region.end = std::min(region.end, end);
                    for (const platform::PageRun& run : runs_of(region)) {
                        scan({run.begin, run.end}, k.region, run.driver);
                    }
                }
                mark_read(now);
            }
            reached = reach;
        }
    }

    // The searchable regions from `at` to `end`. Returns where the last answer ended.
    std::uintptr_t list_regions(std::uintptr_t at, std::uintptr_t end, std::vector<Region>& title,
                                std::vector<Region>& host) const {
        MEMORY_BASIC_INFORMATION mbi{};
        while (at < end && !done() && platform::walk_query(at, &mbi) != 0) {
            const auto begin = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
            const std::uintptr_t next = begin + mbi.RegionSize;
            if (next <= at) {
                break;
            }
            if (searchable(mbi)) {
                (mbi.Owner == PENGVIN_REGION_OWNER_TITLE ? title : host).push_back({begin, next});
            }
            at = next;
        }
        return at;
    }

    // Small regions first; then what the driver maps and the CPU caches (the title's heap, where PengVIn cannot
    // share its own memory with the card). Uncached memory is added to `uncached` instead.
    void title_regions(std::vector<Region>& regions, std::vector<Region>& uncached) {
        std::sort(regions.begin(), regions.end(),
                  [](const Region& a, const Region& b) { return a.end - a.begin < b.end - b.begin; });
        std::vector<Region> driver;
        for (const Region& region : regions) {
            for (const platform::PageRun& run : runs_of(region)) {
                if (run.driver) {
                    driver.push_back({run.begin, run.end});
                } else {
                    scan({run.begin, run.end}, region, false);
                }
            }
        }
        for (const Region& run : driver) {
            if (done()) {
                return;
            }
            bool slow = true;
            struct Probe { std::uintptr_t at; bool* slow; } probe{run.begin, &slow};
            (void)vise::core::invoke_guarded([](void* user) {
                const auto& p = *static_cast<Probe*>(user);
                *p.slow = platform::reads_uncached(p.at, g_window);
            }, &probe);
            if (slow) {
                uncached.push_back(run);
            } else {
                scan(run, run, true);
            }
        }
    }

    void scan(const Region& run, const Region& region, bool driver) {
        const auto window = reinterpret_cast<std::uintptr_t>(g_window);
        if (run.begin < window + kWindow && window < run.end) {
            // Never the copies in our own window: a copied record passes for the real one.
            if (run.begin < window) {
                scan({run.begin, window}, region, driver);
            }
            if (window + kWindow < run.end) {
                scan({window + kWindow, run.end}, region, driver);
            }
            return;
        }
        for (std::uintptr_t at = run.begin; at < run.end && !done(); at += kWindow - kWindowOverlap) {
            const std::size_t n = std::min<std::size_t>(kWindow, static_cast<std::size_t>(run.end - at));
            read(at, n, driver);
            look(at, n, region);
            if (at + n == run.end) {
                break;
            }
        }
    }

    // Fills the window. Pages that went away meanwhile read as zeros.
    void read(std::uintptr_t at, std::size_t n, bool driver) {
        read_ += n;
        if (copy(g_window, at, n, driver)) {
            return;
        }
        for (std::size_t i = 0; i < n;) {
            const std::size_t part = std::min<std::size_t>(4096u - (at + i) % 4096u, n - i);
            if (!copy(g_window + i, at + i, part, driver)) {
                std::memset(g_window + i, 0, part);
            }
            i += part;
        }
    }

    static bool copy(std::uint8_t* dst, std::uintptr_t src, std::size_t n, bool driver) {
        if (!driver) {
            return safe_copy(dst, reinterpret_cast<const void*>(src), n);
        }
        struct Copy { void* dst; const void* src; std::size_t n; } c{dst, reinterpret_cast<const void*>(src), n};
        return !vise::core::invoke_guarded([](void* user) {
            const auto& c = *static_cast<Copy*>(user);
            platform::copy_streaming(c.dst, c.src, c.n);
        }, &c).faulted;
    }

    void look(std::uintptr_t at, std::size_t n, const Region& region) {
        for (std::size_t i = 0; i + kRecordBytes <= n; i += 8u) {
            std::uint64_t v = 0;
            std::memcpy(&v, g_window + i, sizeof(v));
            if (v - low_ > span_) {
                continue;
            }
            for (const Target& t : targets_) {
                if (v == t.object && !t.binding->swapped.load(std::memory_order_relaxed) &&
                    swap_one(*t.pool, reinterpret_cast<std::uint8_t*>(at + i))) {
                    t.binding->swapped.store(true, std::memory_order_release);
                    left_ -= t.due ? 1u : 0u;
                    remember(at + i, region);
                }
            }
        }
    }

    static void remember(std::uintptr_t record, const Region& region) {
        KnownRecord known{record, region};
        const auto same = std::find_if(g_known.begin(), g_known.end(), [record](const KnownRecord& k) {
            return record >= k.region.begin && record < k.region.end;
        });
        if (same != g_known.end()) {
            known.region = same->region;
            g_known.erase(same);
        } else if (g_known.size() == kMaxKnown) {
            g_known.pop_back();
        }
        g_known.insert(g_known.begin(), known);
    }

    std::vector<Target> targets_;
    std::vector<Region> read_whole_;  // by address, apart from each other
    std::vector<Skipped> skipped_;
    std::size_t due_ = 0;
    std::size_t left_ = 0;
    std::uint64_t low_ = 0;
    std::uint64_t span_ = 0;
    std::uint64_t read_ = 0;
};

void swap_tables(const PoolState* due) { RecordSearch(due).run(); }
#endif

void worker() {
 try {
    // Keep NORMAL priority while arming/installing hooks so the hook setup is not starved
    // by parallel .dgtex reader threads on 6-core CPUs.
    std::string error = "not tried";
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    if (g_before_game.load(std::memory_order_acquire)) {
        error = install_before_game();
    } else
#endif
    {
        for (int tries = 0; !g_stop.load(std::memory_order_acquire) && tries < 120; ++tries) {
            error = install_ds_hooks();
            if (error.empty()) {
                break;
            }
            for (int i = 0; i < 10 && !g_stop.load(std::memory_order_acquire); ++i) {
                std::this_thread::sleep_for(std::chrono::milliseconds(100));
            }
        }
    }
    if (!error.empty()) {
        if (!g_stop.load(std::memory_order_acquire)) {
            log_line("DirectStorage hook not active: " + error + "; texture files in mods/textures were not applied");
        }
        return;
    }
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
#endif
    log_line(format("watching DirectStorage from %.1f s", secs()));
    while (!g_ready.wait(std::chrono::milliseconds(250))) {
        if (g_stop.load(std::memory_order_acquire)) {
            return;
        }
    }
    if (g_stop.load(std::memory_order_acquire)) {
        return;
    }
    if (g_pools.empty()) {
        // Staging produced zero active pools: clean up the DirectStorage hooks we armed early.
        remove_ds_hooks();
        return;
    }
    int retries = 0;
    ULONGLONG last_report = GetTickCount64();
    while (!g_stop.load(std::memory_order_acquire)) {
        std::this_thread::sleep_for(std::chrono::milliseconds(100));
        bool pending = false;
        const ULONGLONG now = GetTickCount64();
        for (auto& pool : g_pools) {
            const ULONGLONG served = pool->keys_served.load(std::memory_order_acquire);
            if (pool->handles.any_unswapped() && served != 0 && now - served >= 100u) {
                pending = true;
            }
        }
        if (pending && retries < 60) {
            ++retries;
            {
                std::lock_guard<std::mutex> lock(g_swap_mx);
                swap_tables();
            }
            for (int i = 0; i < 2 && !g_stop.load(std::memory_order_acquire); ++i) {
                std::this_thread::sleep_for(std::chrono::milliseconds(100));
            }
        }
        if (GetTickCount64() - last_report >= 120000u) {
            last_report = GetTickCount64();
            std::string status = "status:";
            for (auto& pool : g_pools) {
                const PoolPlan& plan = pool->plan;
                status += format(" [%s: index %s, table %s, %d reads]", plan.rel.c_str(),
                                 pool->keys_served.load(std::memory_order_relaxed) != 0 ? "served" : "not read yet",
                                 pool->handles.any_swapped() ? "swapped" : "NOT swapped",
                                 pool->reads.load(std::memory_order_relaxed));
            }
            log_line(status);
        }
    }
 } catch (...) {
    log_line("texture worker stopped after an internal error; texture files may be only partly applied");
 }
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
std::filesystem::path exe_path() {
    wchar_t path[MAX_PATH * 4u]{};
    const DWORD len = GetModuleFileNameW(nullptr, path, static_cast<DWORD>(std::size(path)));
    if (len == 0u || len >= std::size(path)) {
        return {};
    }
    return std::filesystem::path(path);
}
#endif

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
std::filesystem::path find_game_root_pengvin(const std::filesystem::path& base_dir) {
    namespace fs = std::filesystem;
    if (const char* override_env = std::getenv("VISE_GAME_DIR"); override_env && *override_env) {
        const fs::path override_dir(override_env);
        if (has_game_data(override_dir)) return override_dir;
    }
    const auto exe = platform::exe_dir();
    if (has_game_data(exe)) return exe;
    if (base_dir.has_parent_path()) {
        const auto sibling = base_dir.parent_path() / "game";
        if (has_game_data(sibling)) return sibling;
    }
    std::error_code ec;
    const auto cwd = fs::current_path(ec);
    return !ec && has_game_data(cwd) ? cwd : fs::path{};
}
#endif

// A texture file and its size as the folder listing gave it. Asking for the size by
// path opens the file each time, which costs milliseconds behind a virus scanner.
struct FoundFile {
    std::filesystem::path path;
    std::uint64_t size{};
    std::string display_name;
};

bool read_small_file(const std::filesystem::path& path, std::uint64_t size, std::vector<std::uint8_t>& out) {
    if (size == 0 || size > kMaxDgtexBytes) {
        return false;
    }
    out.resize(static_cast<std::size_t>(size));
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        return false;
    }
    in.read(reinterpret_cast<char*>(out.data()), static_cast<std::streamsize>(out.size()));
    // More bytes than the listing said: the file is being written. Do not take the first part of it.
    return in && static_cast<std::size_t>(in.gcount()) == out.size() &&
           in.peek() == std::ifstream::traits_type::eof();
}

std::vector<FoundFile> find_dgtex(const std::filesystem::path& base_dir) {
    namespace fs = std::filesystem;
    namespace mp = vise::mod_package;
    constexpr std::size_t kMaxDgtexFiles = 4096u;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const fs::path packages_dir = base_dir / L"packages";
#else
    const fs::path packages_dir = platform::packages_dir(base_dir);
#endif
    const fs::path textures_dir = mp::loose_folder(base_dir, "textures");
    std::vector<FoundFile> paths;

    auto is_dgtex_ext = [](const fs::path& p) {
        std::wstring ext = p.extension().wstring();
        for (wchar_t& c : ext) {
            if (c >= L'A' && c <= L'Z') {
                c = static_cast<wchar_t>(c - L'A' + L'a');
            }
        }
        return ext == L".dgtex";
    };

    // 1. Scan active packages/<id>/textures/**/*.dgtex in (load_order, id) order
    //    BEFORE loose mods/textures/*.dgtex so loose files win in plan_all (which keeps later entries).
    std::size_t package_count = 0u;
    const auto pkg_scan = mp::scan_packages(packages_dir);
    if (!pkg_scan.root_error.empty()) {
        log_line(pkg_scan.root_error);
    } else {
        for (const auto& entry : pkg_scan.active) {
            if (paths.size() >= kMaxDgtexFiles) {
                break;
            }
            const fs::path pkg_tex_dir = mp::package_subdir_if_valid(entry, "textures");
            if (pkg_tex_dir.empty()) {
                continue;
            }
            std::vector<FoundFile> pkg_files;
            std::error_code ec;
            fs::recursive_directory_iterator it(pkg_tex_dir, fs::directory_options::skip_permission_denied, ec);
            const fs::recursive_directory_iterator end;
            for (; !ec && it != end && (paths.size() + pkg_files.size()) < kMaxDgtexFiles; it.increment(ec)) {
                const fs::path item_path = it->path();
                if (mp::is_link_or_reparse_point(item_path)) {
                    std::error_code follow_ec;
                    if (fs::is_directory(it->status(follow_ec)) && !follow_ec) {
                        it.disable_recursion_pending();
                    }
                    continue;
                }
                std::error_code fec;
                const auto st = it->symlink_status(fec);
                if (fec || fs::is_symlink(st)) {
                    continue;
                }
                if (fs::is_directory(st)) {
                    const std::wstring dir_name = item_path.filename().wstring();
                    if (dir_name.empty() || dir_name.front() == L'.') {
                        it.disable_recursion_pending();
                    }
                    continue;
                }
                if (!fs::is_regular_file(st) || !is_dgtex_ext(item_path)) {
                    continue;
                }
                std::string reason;
                if (!mp::contained_regular_file(item_path, entry.root, reason)) {
                    continue;
                }
                const auto size = it->file_size(fec);
                pkg_files.push_back({
                    item_path,
                    fec ? 0u : static_cast<std::uint64_t>(size),
                    entry.id + "/" + narrow(item_path.filename().wstring()),
                });
            }
            std::sort(pkg_files.begin(), pkg_files.end(),
                      [](const FoundFile& a, const FoundFile& b) { return a.path < b.path; });
            package_count += pkg_files.size();
            for (FoundFile& f : pkg_files) {
                paths.push_back(std::move(f));
            }
        }
    }

    // 2. Scan loose mods/textures/**/*.dgtex last so loose files override packages.
    std::vector<FoundFile> loose_files;
    std::error_code ec;
    if (fs::is_directory(textures_dir, ec) && !ec && !mp::is_link_or_reparse_point(textures_dir)) {
        fs::recursive_directory_iterator it(textures_dir, fs::directory_options::skip_permission_denied, ec);
        const fs::recursive_directory_iterator end;
        for (; !ec && it != end && (paths.size() + loose_files.size()) < kMaxDgtexFiles; it.increment(ec)) {
            const fs::path item_path = it->path();
            if (mp::is_link_or_reparse_point(item_path)) {
                std::error_code follow_ec;
                if (fs::is_directory(it->status(follow_ec)) && !follow_ec) {
                    it.disable_recursion_pending();
                }
                continue;
            }
            std::error_code fec;
            const auto st = it->symlink_status(fec);
            if (fec || fs::is_symlink(st)) {
                continue;
            }
            if (fs::is_directory(st)) {
                const std::wstring dir_name = item_path.filename().wstring();
                if (dir_name.empty() || dir_name.front() == L'.') {
                    it.disable_recursion_pending();
                }
                continue;
            }
            if (!fs::is_regular_file(st) || !is_dgtex_ext(item_path)) {
                continue;
            }
            // The entry holds the size from the listing. 0 when it is not known.
            const auto size = it->file_size(fec);
            loose_files.push_back({
                item_path,
                fec ? 0u : static_cast<std::uint64_t>(size),
                narrow(item_path.filename().wstring()),
            });
        }
    }
    std::sort(loose_files.begin(), loose_files.end(),
              [](const FoundFile& a, const FoundFile& b) { return a.path < b.path; });
    const std::size_t loose_count = loose_files.size();
    for (FoundFile& f : loose_files) {
        paths.push_back(std::move(f));
    }

    if (package_count > 0u) {
        log_line("textures folder: " + narrow(textures_dir.wstring()) + " (" +
                 std::to_string(loose_count) + " loose, " + std::to_string(package_count) +
                 " package .dgtex file(s))");
    } else {
        log_line("textures folder: " + narrow(textures_dir.wstring()) + " (" +
                 std::to_string(paths.size()) + " .dgtex file(s))");
    }
    if (paths.empty()) {
        log_line("standby: no .dgtex texture files in mods/textures or packages (nothing hooked)");
    }
    return paths;
}

void stage_dgtex(const std::vector<FoundFile>& paths, StockPoolReader& reader) {
    struct Loaded {
        NamedDgtex entry;
        std::string why;
    };
    std::vector<const FoundFile*> take;
    take.reserve(paths.size());
    std::uint64_t total_bytes = 0;
    std::uint64_t over_budget_bytes = 0;
    std::vector<std::string> over_budget;
    std::vector<std::string> skipped;
    for (const FoundFile& file : paths) {
        const std::string& label = file.display_name.empty() ? narrow(file.path.filename().wstring()) : file.display_name;
        if (file.size == 0 || file.size > kMaxDgtexBytes) {
            skipped.push_back(label + ": empty, unreadable or too large; skipped");
            continue;
        }
        if (!fits_dgtex_budget(total_bytes, file.size)) {
            over_budget_bytes += file.size;
            over_budget.push_back(label);
            continue;
        }
        total_bytes += file.size;
        take.push_back(&file);
    }

    // One file after the other takes 10 ms and more each while a virus scanner looks at
    // them, half a minute for a few thousand. The results keep the path order.
    std::vector<Loaded> loaded(take.size());
    const std::size_t readers = std::clamp<std::size_t>(std::thread::hardware_concurrency(), 2u, kMaxReaders);
    const ULONGLONG read_start = GetTickCount64();
    for_each_index(take.size(), readers, [&](std::size_t i) {
        if (g_stop.load(std::memory_order_acquire)) {
            return;
        }
        Loaded& one = loaded[i];
        try {
            one.entry.file = take[i]->display_name.empty()
                                 ? narrow(take[i]->path.filename().wstring())
                                 : take[i]->display_name;
            std::vector<std::uint8_t> bytes;
            one.why = read_small_file(take[i]->path, take[i]->size, bytes) ? parse_dgtex(bytes, one.entry.file, one.entry.item)
                                                                           : std::string("cannot read it");
        } catch (...) {
            one.why = "cannot read it";
        }
    });
    if (g_stop.load(std::memory_order_acquire)) {
        return;
    }
    log_line(format("read %zu file(s), %llu MiB, in %.1f s", take.size(), static_cast<unsigned long long>(total_bytes >> 20),
                    static_cast<double>(GetTickCount64() - read_start) / 1000.0));
    std::vector<NamedDgtex> valid;
    valid.reserve(loaded.size());
    for (Loaded& one : loaded) {
        if (one.why.empty()) {
            valid.push_back(std::move(one.entry));
        } else {
            skipped.push_back(one.entry.file + ": " + one.why + "; skipped");
        }
    }
    loaded.clear();
    // The log queue drops lines once it is full: put the budget lines before the
    // other skipped files, and list only some names to leave room for the plan.
    if (!over_budget.empty()) {
        log_line(format("texture budget full: skipped %zu of %zu file(s) (%llu MiB); using %llu of %llu MiB",
                        over_budget.size(), paths.size(), static_cast<unsigned long long>(over_budget_bytes >> 20),
                        static_cast<unsigned long long>(total_bytes >> 20),
                        static_cast<unsigned long long>(kMaxDgtexTotalBytes >> 20)));
        const std::size_t listed = std::min(over_budget.size(), kMaxListedOverBudget);
        for (std::size_t i = 0; i < listed; ++i) {
            log_line(over_budget[i] + ": the texture budget is full; skipped");
        }
        if (listed < over_budget.size()) {
            log_line(format("... and %zu more file(s) over the texture budget", over_budget.size() - listed));
        }
    }
    for (std::string& line : skipped) {
        log_line(std::move(line));
    }

    std::vector<PoolPlan> plans;
    std::vector<std::string> plan_log;
    const std::string error = plan_all(valid, reader, plans, plan_log);
    for (std::string& line : plan_log) {
        log_line(std::move(line));
    }
    if (!error.empty()) {
        log_line("doing nothing: " + error);
        return;
    }
    g_pools.clear();
    g_pools.reserve(plans.size());
    for (PoolPlan& plan : plans) {
        auto state = std::make_unique<PoolState>();
        state->plan = std::move(plan);
        // Blank added keys are left out so a placeholder slot is not pinned black (#660). VISE also pins one
        // that is filled later; here a plan stays as it is once the title opened the pool.
        const auto keys = state->plan.added_keys();
        for (std::size_t index = 0; index < keys.size();) {
            std::size_t end = index;
            while (end < keys.size() && end - index < BaseMipSet::max_keys &&
                   !added_key_payload_is_blank(state->plan, keys[end])) {
                ++end;
            }
            if (end > index) {
                state->base_sets.push_back(BaseMipSet{keys.subspan(index, end - index)});
            }
            index = std::max(end, index + 1u);
        }
        g_pools.push_back(std::move(state));
    }
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    auto* const watch_plans = new WatchPlans;  // never freed: see WatchPlans
    watch_plans->pools.reserve(g_pools.size());
    for (const auto& pool : g_pools) {
        watch_plans->pools.push_back({pool->plan.rel, pool->plan.in_pack});
    }
    g_watch_plans = watch_plans;
#else
    // Replay any .ttpf opens that arrived before staging completed (including any whose
    // StartGate wait timed out) right before g_ready.open() publishes g_pools.
    for (const EarlyPoolOpen& early : g_early_opens.drain()) {
        bind_opened_pool(early.path, early.file_object);
    }
#endif
    log_line("applying " + std::to_string(g_pools.size()) + " pool(s) of texture changes");
}

bool has_dgtex_magic(const std::filesystem::path& path) {
    char magic[4]{};
    std::ifstream in(path, std::ios::binary);
    return static_cast<bool>(in.read(magic, sizeof(magic))) && std::memcmp(magic, "DGTX", sizeof(magic)) == 0;
}

// Whether at least one file starts like a texture file. Folders with nothing usable
// never touch DirectStorage.
bool any_dgtex_header(const std::vector<FoundFile>& paths) {
    for (const FoundFile& file : paths) {
        if (has_dgtex_magic(file.path)) {
            return true;
        }
    }
    return false;
}

// Short-circuiting discovery for vise_plugin_start_early: returns true on the very first
// regular .dgtex file carrying the DGTX header so early startup never blocks core_dll
// scanning thousands of files synchronously.
bool has_any_dgtex_candidate(const std::filesystem::path& base_dir) {
    namespace fs = std::filesystem;
    namespace mp = vise::mod_package;
    auto is_dgtex_ext = [](const fs::path& p) {
        std::wstring ext = p.extension().wstring();
        for (wchar_t& c : ext) {
            if (c >= L'A' && c <= L'Z') {
                c = static_cast<wchar_t>(c - L'A' + L'a');
            }
        }
        return ext == L".dgtex";
    };
    auto scan_dir = [&](const fs::path& root, const fs::path* contain_root) -> bool {
        std::error_code ec;
        if (!fs::is_directory(root, ec) || ec || mp::is_link_or_reparse_point(root)) {
            return false;
        }
        fs::recursive_directory_iterator it(root, fs::directory_options::skip_permission_denied, ec);
        const fs::recursive_directory_iterator end;
        for (; !ec && it != end; it.increment(ec)) {
            const fs::path item_path = it->path();
            if (mp::is_link_or_reparse_point(item_path)) {
                std::error_code follow_ec;
                if (fs::is_directory(it->status(follow_ec)) && !follow_ec) {
                    it.disable_recursion_pending();
                }
                continue;
            }
            std::error_code fec;
            const auto st = it->symlink_status(fec);
            if (fec || fs::is_symlink(st)) {
                continue;
            }
            if (fs::is_directory(st)) {
                const std::wstring dir_name = item_path.filename().wstring();
                if (dir_name.empty() || dir_name.front() == L'.') {
                    it.disable_recursion_pending();
                }
                continue;
            }
            if (!fs::is_regular_file(st) || !is_dgtex_ext(item_path)) {
                continue;
            }
            if (contain_root != nullptr) {
                std::string reason;
                if (!mp::contained_regular_file(item_path, *contain_root, reason)) {
                    continue;
                }
            }
            if (has_dgtex_magic(item_path)) {
                return true;
            }
        }
        return false;
    };

    if (scan_dir(mp::loose_folder(base_dir, "textures"), nullptr)) {
        return true;
    }
    const auto pkg_scan = mp::scan_packages(mp::packages_in(base_dir));
    if (pkg_scan.root_error.empty()) {
        for (const auto& entry : pkg_scan.active) {
            const fs::path pkg_tex_dir = mp::package_subdir_if_valid(entry, "textures");
            if (!pkg_tex_dir.empty() && scan_dir(pkg_tex_dir, &entry.root)) {
                return true;
            }
        }
    }
    return false;
}

}  // namespace

bool copy_pool_path(wchar_t* dst, std::size_t cap, const wchar_t* src) {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    __try {
        if (dst == nullptr || cap < 2u || src == nullptr) {
            return false;
        }
        for (std::size_t i = 0; i + 1u < cap; ++i) {
            const wchar_t c = src[i];
            dst[i] = c == L'/' ? L'\\' : c;
            if (c == L'\0') {
                return true;
            }
        }
        return false;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    if (dst == nullptr || cap < 2u || src == nullptr) {
        return false;
    }
    struct CopyArgs {
        wchar_t* dst;
        std::size_t cap;
        const wchar_t* src;
        bool ok = false;
    } args{dst, cap, src, false};
    const auto fault = vise::core::invoke_guarded([](void* u) {
        auto& a = *static_cast<CopyArgs*>(u);
        for (std::size_t i = 0; i + 1u < a.cap; ++i) {
            const wchar_t c = a.src[i];
            a.dst[i] = c == L'/' ? L'\\' : c;
            if (c == L'\0') {
                a.ok = true;
                return;
            }
        }
    }, &args);
    return !fault.faulted && args.ok;
#endif
}

void start(const std::filesystem::path& base_dir, const TargetImage& target, bool before_game) {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const bool stopped = g_stop.load(std::memory_order_acquire);
    if (before_game && stopped) {
        return;  // VISE restarted, the game is running already: the plain start() does it
    }
    if (g_early_active.load(std::memory_order_acquire) && !stopped) {
        return;  // running since before the game
    }
    if (before_game) {
        // Keep vise_plugin_start_early fast (< few ms) so core_dll is never stalled
        // loading vise-vfs and other plugins while large .dgtex packs stage in the background.
        if (!target.available || target.build != "1.0.2.1" ||
            target.image_size < kExpectedImageSize || target.timestamp != kExpectedTimestamp ||
            target.base == 0 || !has_any_dgtex_candidate(base_dir)) {
            return;  // Let vise_plugin_init run normal standby/diagnostics logging.
        }
        std::string tried;
        const auto game_root = vise::launcher::find_game_root(
            base_dir, exe_path().parent_path(), has_game_data, tried);
        if (!has_game_data(game_root)) {
            return;  // Let vise_plugin_init report the missing game folder cleanly.
        }
        g_ready.close();
        g_early_opens.clear();
        g_stop.store(false, std::memory_order_release);
        g_before_game.store(true, std::memory_order_release);
        g_early_active.store(true, std::memory_order_release);
        g_t0 = GetTickCount64();
        g_sets = {};
        g_set_owner = 0;
        g_set_fault = false;
        g_next_check = 0;
        g_pools.clear();
        g_game = target.base;
        {
            std::lock_guard<std::mutex> lock(g_log_mx);
            g_log_lines.clear();
        }
        log_line(std::string("vise-textures 0.1.0 loaded (VI 1.0.2.1 / VISE)"));
        log_line("game folder: " + narrow(game_root.wstring()));
        // Arm the DStorageGetFactory IAT hook synchronously BEFORE spawning staging/worker
        // so the game's first DirectStorage call cannot beat us.
        std::string arm_err;
        (void)try_arm_iat_hook_now(arm_err);
        g_thread = std::thread(worker);
        g_stage_thread = std::thread([base_dir, game_root] {
            struct OpenOnExit {
                ~OpenOnExit() { g_ready.open(); }
            } open_on_exit;
            try {
                const auto paths = find_dgtex(base_dir);
                if (paths.empty() || g_stop.load(std::memory_order_acquire)) {
                    return;
                }
                StockPoolReader reader = [game_root](const std::string& rel, StockPool& out) {
                    return read_stock_pool_file(game_root, rel, out);
                };
                stage_dgtex(paths, reader);
            } catch (...) {
                log_line("background texture staging failed; staying in standby");
            }
        });
        return;
    }
#else
    (void)before_game;
#endif

    g_ready.close();
    struct OpenOnExit {
        ~OpenOnExit() { g_ready.open(); }
    } open_on_exit;
    g_early_opens.clear();
    g_stop.store(false, std::memory_order_release);
    g_before_game.store(false, std::memory_order_release);
    g_early_active.store(false, std::memory_order_release);
    g_t0 = GetTickCount64();
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    if (g_watch_plans != nullptr && !g_watch_plans->retire()) {
        // The title may still read through the plans it opened; they stay as they are.
        log_line("the game already opened a planned texture pool; texture files apply from the next launch");
        return;
    }
#endif
    g_sets = {};
    g_set_owner = 0;
    g_set_fault = false;
    g_next_check = 0;
    g_pools.clear();
    {
        std::lock_guard<std::mutex> lock(g_log_mx);
        g_log_lines.clear();
    }
    log_line(std::string("vise-textures 0.1.0 loaded (VI 1.0.2.1 / VISE)"));
    if (!target.available) {
        log_line("no matched game image from VISE; standby (nothing hooked)");
        return;
    }
    // Empty installs never inspect game data, touch DirectStorage, or launch a worker.
    const auto paths = find_dgtex(base_dir);
    if (paths.empty()) {
        return;
    }
    if (target.build != "1.0.2.1" || target.image_size < kExpectedImageSize ||
        target.timestamp != kExpectedTimestamp || target.base == 0) {
        log_line("DirectStorage texture-add is only known for VI 1.0.2.1; this image is build '" +
                 target.build + "'; standby (nothing hooked)");
        return;
    }
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    // Without the host calls the hooks need, as when the hooks cannot go in, but said now.
    if (const char* missing = platform::missing()) {
        log_line(std::string("DirectStorage hook not active: ") + missing + "; texture files in mods/textures were not applied");
        return;
    }
#endif
    g_game = target.base;
    std::string tried;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const auto game_root = vise::launcher::find_game_root(
        base_dir, exe_path().parent_path(), has_game_data, tried);
#else
    const auto game_root = find_game_root_pengvin(base_dir);
#endif
    if (!has_game_data(game_root)) {
        log_line("game folder not found; set VISE_GAME_DIR to the folder containing data/ttdb; standby (nothing hooked); tried:" + tried);
        return;
    }
    log_line("game folder: " + narrow(game_root.wstring()));
    StockPoolReader reader = [game_root](const std::string& rel, StockPool& out) {
        return read_stock_pool_file(game_root, rel, out);
    };
    const auto start_worker = [] {
        g_stop.store(false, std::memory_order_release);
        g_thread = std::thread(worker);
    };
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const bool started = any_dgtex_header(paths);
    if (started) {
        start_worker();
    }
    stage_dgtex(paths, reader);
    if (!started && !g_pools.empty()) {
        start_worker();  // The files could not be opened for the first look, but could be read now
    }
#else
    // PengVIn: stage_dgtex() builds g_watch_plans before worker() hands it to platform::watch_files.
    stage_dgtex(paths, reader);
    if (!g_pools.empty()) {
        start_worker();
    }
#endif
}

void tick() {
    if (g_stop.load(std::memory_order_acquire) || !g_ready.is_open() || g_set_fault || g_pools.empty()) {
        return;
    }
    const auto now = GetTickCount64();
    if (now < g_next_check) {
        return;
    }
    g_next_check = now + 250;
    // The manager destroys its pools at 0x3E43250. Handles are indices
    // into that instance and cannot be polled or released in another one.
    if (g_set_owner && game_word(kSetPool) != g_set_owner) {
        for (auto& pool : g_pools) {
            for (auto& set : pool->base_sets) {
                set = BaseMipSet{set.keys};
            }
        }
        g_set_owner = 0;
    }
    for (auto& pool : g_pools) {
        if (!pool->handles.any_swapped() ||
            !pool->keys_served.load(std::memory_order_acquire)) {
            continue;
        }
        for (auto& set : pool->base_sets) {
            if (set.resident) {
                continue;
            }
            if (!g_sets.find && !bind_sets()) {
                g_set_fault = true;
                log_line("texture-set entry points differ; cannot request added base mips");
                return;
            }
            const bool pending = set.requested();
            if (!pending) {
                if (!can_request(set.keys.size())) {
                    continue;
                }
                g_set_owner = game_word(kSetPool);
            }
            if (!seh_update_set(set, false)) {
                g_set_fault = true;
                log_line("texture-set call faulted; stopping base mip requests for " + pool->plan.rel);
                return;
            }
            if (set.resident || (!pending && set.requested())) {
                log_line(format("base mips %s for %zu added texture(s) in %s",
                                set.resident ? "loaded" : "requested", set.keys.size(), pool->plan.rel.c_str()));
            }
        }
    }
}

void stop() {
    g_stop.store(true, std::memory_order_release);
    g_ready.open();
    try {
        if (g_stage_thread.joinable()) {
            g_stage_thread.join();
        }
        if (g_thread.joinable()) {
            g_thread.join();
        }
    } catch (...) {
    }
    if (g_set_owner && game_word(kSetPool) == g_set_owner) {
        for (auto& pool : g_pools) {
            for (auto& set : pool->base_sets) {
                if (set.requested() && !seh_update_set(set, true)) {
                    log_line("could not release base mips for " + pool->plan.rel);
                }
            }
        }
        g_set_owner = 0;
    }
    remove_ds_hooks();
    // Wait briefly for any game thread already inside a DirectStorage detour to exit cleanly.
    const ULONGLONG drain_start = GetTickCount64();
    while (g_in_hook.load(std::memory_order_acquire) > 0 &&
           GetTickCount64() - drain_start < 500u) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    g_early_opens.clear();
    g_early_active.store(false, std::memory_order_release);
    g_before_game.store(false, std::memory_order_release);
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    {
        // A search under way on one of the title's threads ends at its next window, by g_stop.
        std::lock_guard<std::mutex> lock(g_swap_mx);
        g_known.clear();
    }
#endif
    // Planned pools stay allocated for the process lifetime: a game thread may still be
    // inside a detour that read a vtable slot just before the hooks were restored.
}

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
bool reload(const std::filesystem::path& base_dir, const TargetImage& target) {
    if (g_watch_plans != nullptr && !g_watch_plans->retire()) {
        log_line("new texture files came after the game opened a planned texture pool; they apply from the next launch");
        return false;
    }
    stop();
    start(base_dir, target);
    return true;
}
#endif

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
std::size_t known_record_regions() {
    std::lock_guard<std::mutex> lock(g_swap_mx);
    return g_known.size();
}
#endif

void drain_logs(std::vector<std::string>& out) {
    std::lock_guard<std::mutex> lock(g_log_mx);
    constexpr std::size_t kMaxPerTick = 24;
    for (std::size_t i = 0; i < kMaxPerTick && !g_log_lines.empty(); ++i) {
        out.push_back(std::move(g_log_lines.front()));
        g_log_lines.pop_front();
    }
}

}  // namespace vise_textures
