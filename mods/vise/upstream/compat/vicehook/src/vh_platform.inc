// Optional platform surfaces refuse calls when the host has no verified backend.
namespace {
uint64_t named_native(const char* name)
{
    const auto* host = game_host(); uint64_t hash = 0;
    if (!host || !host->resolve_native_name || host->resolve_native_name(host->ctx, {name, std::strlen(name)}, &hash) != VISE_OK) return 0;
    return hash;
}
int64_t native_integer(const char* name, std::initializer_list<uint64_t> args, int64_t fallback)
{
    if (!script_context()) return fallback;
    const uint64_t hash = named_native(name); vise_native_ctx_v1 call{};
    if (!hash || !invoke_game_ctx(hash, args, call) || call.return_count == 0) return fallback;
    return static_cast<int64_t>(call.returns[0]);
}
std::string g_objective_text;
uint32_t g_objective_id = 0;
}
VH_API BOOL giveItem(Ped ped, uint32_t key, int count)
{
    if (!native_on_script_fiber() || !ped.valid() || key == 0 || count < 1 || count > 65535) return FALSE;
    return invoke_bool(0x5649534547495631ull, {ped.a, ped.b, key, static_cast<uint32_t>(count)});
}
VH_API BOOL hudObjective(const char* text, int ms)
{
    if (!script_context() || !valid_text(text, 255) || ms < 0 || ms > 60000) return FALSE;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(0x564953454F424A31ull, {reinterpret_cast<uint64_t>(text), static_cast<uint32_t>(ms)}, call) ||
        !call.return_count || !call.returns[0]) return FALSE;
    g_objective_id = static_cast<uint32_t>(call.returns[0]); g_objective_text = text; return TRUE;
}
VH_API BOOL hudObjectiveClear(void)
{
    if (!script_context() || !g_objective_id || !invoke_bool(0x564953454F424A30ull, {g_objective_id})) return FALSE;
    g_objective_id = 0; g_objective_text.clear(); return TRUE;
}
VH_API int hudObjectiveGet(char* out, int cap)
{
    if (!script_context()) { copy_text({}, out, cap); return -1; }
    return copy_text(g_objective_text, out, cap);
}
VH_API int hudHint(const char* title, const char* body, float seconds)
{
    if (!script_context() || !valid_text(title ? title : "", 255, true) || !valid_text(body, 255) ||
        !std::isfinite(seconds) || seconds <= 0 || seconds > 60) return 0;
    vise_native_ctx_v1 call{};
    return invoke_game_ctx(0x56495345484E5431ull, {reinterpret_cast<uint64_t>(title ? title : ""),
        reinterpret_cast<uint64_t>(body), f32_to_bits(seconds), 0, 0, 0, 0}, call) && call.return_count
        ? static_cast<int>(call.returns[0]) : 0;
}
VH_API void hudHintClear(int id)
{
    if (script_context() && id) (void)invoke_bool(vise::natives::HUD::_CLEAR_MESSAGE_REQUEST, {7, static_cast<uint32_t>(id)});
}
VH_API int hudMessageStatus(int id)
{
    return static_cast<int>(native_integer("HUD::_GET_MESSAGE_REQUEST_STATUS", {7, static_cast<uint32_t>(id)}, -1));
}
VH_API uint32_t hudSubtitle(const char* text, int ms)
{
    if (!script_context() || !valid_text(text, 511) || ms < 1 || ms > 30000) return 0;
    vise_native_ctx_v1 call{};
    return invoke_game_ctx(0x5649534553554231ull, {reinterpret_cast<uint64_t>(text), static_cast<uint32_t>(ms)}, call) && call.return_count
        ? static_cast<uint32_t>(call.returns[0]) : 0;
}
VH_API BOOL hudSubtitleClear(uint32_t id)
{
    return script_context() && id && invoke_bool(0x5649534553554230ull, {id});
}
VH_API int hudSubtitleCount(void) { return static_cast<int>(native_integer("VISE::_GET_SUBTITLE_COUNT", {}, -1)); }
VH_API int hudNotice(int kind, const char* text, float seconds)
{
    if (!script_context() || (kind != VH_NOTICE_TIP && kind != VH_NOTICE_TOAST) || !valid_text(text, 255) ||
        !std::isfinite(seconds) || seconds <= 0 || seconds > 60) return 0;
    vise_gameui_api_v1 api{}; uint32_t id = 0;
    return ui_api(api) && VH_UI_HAS(api, hud_show) && api.hud_show(api.ctx, kind, "", text, 0, seconds, nullptr, 0, &id) == VISE_OK
        ? static_cast<int>(id) : 0;
}
VH_API void hudNoticeClear(int kind, int id)
{
    if (!script_context() || (kind != VH_NOTICE_TIP && kind != VH_NOTICE_TOAST) || !id) return;
    (void)invoke_bool(vise::natives::HUD::_CLEAR_MESSAGE_REQUEST, {static_cast<uint32_t>(kind), static_cast<uint32_t>(id)});
}
VH_API BOOL timecycleSet(uint32_t modifier, float strength)
{
    if (!script_context() || !modifier || !std::isfinite(strength)) return FALSE;
    return invoke_bool(vise::natives::GRAPHICS::_SET_TIMECYCLE_MODIFIER_BY_HASH, {modifier}) &&
           invoke_bool(vise::natives::GRAPHICS::SET_TIMECYCLE_MODIFIER_STRENGTH, {f32_to_bits(strength)});
}
VH_API void timecycleClear(void)
{
    if (script_context()) (void)invoke_bool(vise::natives::GRAPHICS::CLEAR_TIMECYCLE_MODIFIER, {});
}
VH_API int64_t moneyGet(int which)
{
    if (!script_context()) return -1;
    vise_native_ctx_v1 call{};
    if (which == VH_MONEY_WALLET || which == VH_MONEY_STASH) {
        const uint32_t bucket = which == VH_MONEY_WALLET ? kWalletPathset : 0xA1768710u;
        if (!invoke_game_ctx(vise::core::cash_native_hash, {bucket, 0u}, call) || call.return_count == 0u)
            return -1;
        return static_cast<int64_t>(call.returns[0]);
    }
    if (which == VH_MONEY_CHECKING) {
        if (!invoke_game_ctx(vise::core::bank_balance_native_hash, {}, call) || call.return_count == 0u)
            return -1;
        return static_cast<int64_t>(call.returns[0]);
    }
    return -1;
}
VH_API BOOL moneyAdd(int which, int64_t amount)
{
    if (!script_context() || amount == 0 || amount < -999999999 || amount > 999999999) return FALSE;
    if (which == VH_MONEY_WALLET) {
        vise_native_ctx_v1 call{};
        return invoke_game_ctx(vise::core::cash_native_hash, {kWalletPathset, static_cast<uint64_t>(amount)}, call) &&
               (call.return_count == 0u || static_cast<int64_t>(call.returns[0]) >= 0);
    }
    if (which == VH_MONEY_STASH) {
        if (amount < 1) return FALSE;
        vise_native_ctx_v1 call{};
        return invoke_game_ctx(vise::core::cash_native_hash, {0xA1768710u, static_cast<uint64_t>(amount)}, call) &&
               (call.return_count == 0u || static_cast<int64_t>(call.returns[0]) >= 0);
    }
    if (which == VH_MONEY_CHECKING) {
        if (!native_on_script_fiber() || amount < 1 || amount > 16777216) return FALSE;
        vise_native_ctx_v1 call{};
        return invoke_game_ctx(vise::core::bank_credit_native_hash, {static_cast<uint64_t>(amount)}, call) &&
               call.return_count > 0u && static_cast<int64_t>(call.returns[0]) > 0;
    }
    return FALSE;
}
VH_API BOOL mapMarkerInfo(int, VhMarkerInfo* out) { if (out) *out = {}; return FALSE; }
namespace {
int world_snapshot(int kind, Entity* out, int cap)
{
    if (cap < 0 || (cap > 0 && !out))
        return -1;
    if (kind < VH_WORLD_PEDS || kind > VH_WORLD_OBJECTS)
        return -1;
    if (!nativeExists(vise::core::pool_snapshot_hash) ||
        !nativeExists(vise::core::pool_snapshot_at_hash)) {
        return -1;
    }
    vise_native_ctx_v1 snap{};
    if (!invoke_game_ctx(vise::core::pool_snapshot_hash,
                         {static_cast<uint64_t>(static_cast<uint32_t>(kind))}, snap) ||
        snap.return_count == 0u) {
        return -1;
    }
    const int total = static_cast<int>(static_cast<int32_t>(snap.returns[0]));
    if (total < 0)
        return -1;
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i) {
        vise_native_ctx_v1 item{};
        if (invoke_game_ctx(vise::core::pool_snapshot_at_hash,
                            {static_cast<uint64_t>(static_cast<uint32_t>(kind)),
                             static_cast<uint64_t>(static_cast<uint32_t>(i))}, item) &&
            item.return_count >= 2u) {
            out[i] = Entity{item.returns[0], item.returns[1]};
        } else {
            out[i] = Entity{};
        }
    }
    return total;
}
} // namespace

VH_API int worldGetAll(int kind, Entity* out, int cap)
{
    return script_context() ? world_snapshot(kind, out, cap) : -1;
}
VH_API uint32_t outfitSave(Ped ped)
{
    if (!native_on_script_fiber() || !ped.valid())
        return 0u;
    if (!nativeExists(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION) ||
        !nativeExists(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION)) {
        return 0u;
    }
    vise_native_ctx_v1 req{};
    if (!invoke_game_ctx(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION, {}, req) ||
        req.return_count == 0u) {
        return 0u;
    }
    const uint32_t coll = static_cast<uint32_t>(req.returns[0] & 0xFFFFFFFFu);
    if (coll == 0u || (coll & 0xFFFFu) == 0xFFFFu)
        return 0u;
    if (!invoke_bool(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION, {ped.a, ped.b, coll})) {
        (void)invoke_bool(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION, {coll});
        return 0u;
    }
    return coll;
}
VH_API BOOL outfitApply(Ped ped, uint32_t outfit)
{
    if (!native_on_script_fiber() || !ped.valid() || outfit == 0u || (outfit & 0xFFFFu) == 0xFFFFu)
        return FALSE;
    const bool has_load = nativeExists(0x564953454F434C31ull);
    const bool has_apply = nativeExists(vise::natives::MISC::_FORCE_APPLY_OUTFIT_FROM_COLLECTION_TO_PED);
    if (!has_load && !has_apply)
        return FALSE;
    vh_parity_note_outfit_applied(ped);
    if (has_load)
        (void)invoke_bool(0x564953454F434C31ull, {outfit});
    if (has_apply)
        return invoke_bool(vise::natives::MISC::_FORCE_APPLY_OUTFIT_FROM_COLLECTION_TO_PED,
                           {outfit, 0u, ped.a, ped.b, 0u})
                   ? TRUE
                   : FALSE;
    return TRUE;
}
VH_API void outfitRelease(uint32_t outfit)
{
    if (script_context() && outfit != 0u && (outfit & 0xFFFFu) != 0xFFFFu &&
        nativeExists(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION)) {
        (void)invoke_bool(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION, {outfit});
    }
}
VH_API BOOL spawnPedOutfit(uint64_t model, Vector3 pos, float heading, uint32_t outfit, Ped* out)
{
    return spawnPed(model, pos, heading, out) && out && outfitApply(*out, outfit);
}
VH_API float getPluginTime(int, float* most) { if (most) *most = -1; return -1; }
VH_API int presentRegister(VhPresentFn, void*) { return 0; }
VH_API BOOL presentUnregister(int) { return FALSE; }
VH_API BOOL presentSeen(void) { return FALSE; }
namespace {
constexpr size_t kVhHookMaxExpected = 256u;
constexpr size_t kVhHookPatchLen = 5u;
constexpr size_t kVhHookCapacity = 256u;
constexpr size_t kVhHookPageSize = 4096u;
constexpr size_t kVhHookBlockBytes = 2u * kVhHookPageSize;
constexpr size_t kVhHookSlotOffset = kVhHookPageSize;
constexpr uint32_t kVhHookSlotDisp = static_cast<uint32_t>(kVhHookSlotOffset - 6u);
constexpr uint8_t kVhHookStubJump[8] = {
    0xFFu, 0x25u,
    static_cast<uint8_t>(kVhHookSlotDisp),
    static_cast<uint8_t>(kVhHookSlotDisp >> 8u),
    static_cast<uint8_t>(kVhHookSlotDisp >> 16u),
    static_cast<uint8_t>(kVhHookSlotDisp >> 24u),
    0xCCu, 0xCCu
};
constexpr uintptr_t kVhHookNearRange = 0x7FF00000u;
constexpr int kVhHookPatchAttempts = 50;
constexpr DWORD kVhHookPatchLockWaitMs = 2000u;

enum class VhHookKind : uint8_t {
    core_entry,
    e9_chain,
};

struct VhHookRecord {
    int id = 0;
    VhHookKind kind = VhHookKind::core_entry;
    HMODULE owner = nullptr;
    void* target = nullptr;
    uint64_t rva = 0u;
    vise_handle_t core_handle{};
    uint8_t* chain_stub = nullptr;
    void* detour = nullptr;
    void* previous_target = nullptr;
    std::array<uint8_t, kVhHookPatchLen> original_bytes{};
    std::array<uint8_t, kVhHookPatchLen> patched_bytes{};
};

struct VhHookState {
    std::mutex mutex;
    int next_id = 1;
    std::vector<VhHookRecord> records;
};

VhHookState& vh_hook_state()
{
    static VhHookState state;
    return state;
}

bool vh_host_has_hook_api(const vise_host_api_v1* host) noexcept
{
    constexpr uint32_t kHookEnd =
        static_cast<uint32_t>(offsetof(vise_host_api_v1, unregister_hook) +
                              sizeof(host->unregister_hook));
    return host != nullptr && host->size >= kHookEnd &&
           host->register_hook != nullptr && host->unregister_hook != nullptr;
}

bool vh_host_hooks_enabled(const vise_host_api_v1* host) noexcept
{
#if (defined(_WIN32) && (defined(_M_X64) || defined(__x86_64__))) || defined(VISE_VH_PENGVIN)
    if (!vh_host_has_hook_api(host) || !host->query_capability)
        return false;
    int32_t present = 0;
    return host->query_capability(host->ctx, {"hooks", 5u}, &present) == VISE_OK && present != 0;
#else
    (void)host;
    return false;
#endif
}

#if defined(_WIN32) && !defined(VISE_VH_PENGVIN) && (defined(_M_X64) || defined(__x86_64__))

size_t vh_code_bytes_at(const void* address, size_t wanted) noexcept
{
    MEMORY_BASIC_INFORMATION mbi{};
    if (!address || VirtualQuery(address, &mbi, sizeof(mbi)) == 0)
        return 0u;
    if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u)
        return 0u;
    const DWORD protect = mbi.Protect & 0xFFu;
    if (protect != PAGE_EXECUTE_READ && protect != PAGE_EXECUTE_READWRITE &&
        protect != PAGE_EXECUTE_WRITECOPY) {
        return 0u;
    }
    const auto start = reinterpret_cast<uintptr_t>(address);
    const auto end = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return std::min<size_t>(wanted, end - start);
}

uintptr_t vh_align_down(uintptr_t v, uintptr_t a) noexcept
{
    return v - (v % a);
}

bool vh_align_up_checked(uintptr_t v, uintptr_t a, uintptr_t& out) noexcept
{
    const uintptr_t rem = v % a;
    if (rem == 0u) {
        out = v;
        return true;
    }
    const uintptr_t add = a - rem;
    if (v > (std::numeric_limits<uintptr_t>::max)() - add)
        return false;
    out = v + add;
    return true;
}

void* vh_try_alloc_at(uintptr_t addr, size_t size) noexcept
{
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(reinterpret_cast<void*>(addr), &mbi, sizeof(mbi)) == 0)
        return nullptr;
    if (mbi.State != MEM_FREE || mbi.RegionSize < size)
        return nullptr;
    return VirtualAlloc(reinterpret_cast<void*>(addr), size, MEM_RESERVE | MEM_COMMIT,
                        PAGE_READWRITE);
}

void* vh_alloc_near(uintptr_t target, size_t size) noexcept
{
    SYSTEM_INFO si{};
    GetSystemInfo(&si);
    const uintptr_t gran = std::max<uintptr_t>(si.dwAllocationGranularity, kVhHookPageSize);
    const auto app_min = reinterpret_cast<uintptr_t>(si.lpMinimumApplicationAddress);
    const auto app_max = reinterpret_cast<uintptr_t>(si.lpMaximumApplicationAddress);
    uintptr_t min_aligned = 0u;
    if (!vh_align_up_checked(app_min, gran, min_aligned))
        return nullptr;
    const uintptr_t lo =
        std::max<uintptr_t>(target > kVhHookNearRange ? target - kVhHookNearRange : 0u, min_aligned);
    const uintptr_t max_near =
        target <= (std::numeric_limits<uintptr_t>::max)() - kVhHookNearRange
            ? target + kVhHookNearRange
            : (std::numeric_limits<uintptr_t>::max)();
    const uintptr_t hi = std::min<uintptr_t>(max_near, app_max);

    uintptr_t addr = vh_align_down(target, gran);
    while (addr >= lo && addr - lo >= gran) {
        addr -= gran;
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<void*>(addr), &mbi, sizeof(mbi)) == 0)
            break;
        if (mbi.State == MEM_FREE) {
            if (void* p = vh_try_alloc_at(addr, size))
                return p;
        } else {
            const auto alloc_base = reinterpret_cast<uintptr_t>(mbi.AllocationBase);
            uintptr_t next_addr = 0u;
            if (alloc_base != 0u && alloc_base < addr &&
                vh_align_up_checked(alloc_base, gran, next_addr) && next_addr <= addr) {
                addr = next_addr;
            }
        }
    }

    if (!vh_align_up_checked(target, gran, addr))
        return nullptr;
    while (hi >= size && addr <= hi - size) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<void*>(addr), &mbi, sizeof(mbi)) == 0)
            break;
        if (mbi.State == MEM_FREE) {
            if (void* p = vh_try_alloc_at(addr, size))
                return p;
            if (addr > (std::numeric_limits<uintptr_t>::max)() - gran)
                break;
            addr += gran;
        } else {
            const auto base_addr = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
            if (mbi.RegionSize > (std::numeric_limits<uintptr_t>::max)() - base_addr)
                break;
            const uintptr_t region_end = base_addr + mbi.RegionSize;
            uintptr_t next_region = 0u;
            if (!vh_align_up_checked(region_end, gran, next_region))
                break;
            if (addr > (std::numeric_limits<uintptr_t>::max)() - gran)
                break;
            addr = std::max(next_region, addr + gran);
        }
    }
    return nullptr;
}

bool vh_rel32(uintptr_t end, uintptr_t target, int32_t& out) noexcept
{
    const auto delta = static_cast<int64_t>(target) - static_cast<int64_t>(end);
    if (delta < INT32_MIN || delta > INT32_MAX)
        return false;
    out = static_cast<int32_t>(delta);
    return true;
}

volatile LONG64* vh_chain_slot(uint8_t* stub) noexcept
{
    return reinterpret_cast<volatile LONG64*>(stub + kVhHookSlotOffset);
}

LONG64 vh_slot_value(const void* address) noexcept
{
    return static_cast<LONG64>(reinterpret_cast<uintptr_t>(address));
}

// Shares the same process-specific named mutex as core/src/thread_suspend.cpp so
// core patches and ViceHook E9 chain patches never suspend each other.
HANDLE vh_open_patch_lock(DWORD pid) noexcept
{
    wchar_t name[] = L"Local\\VISE.HookPatch.00000000";
    constexpr wchar_t hex[] = L"0123456789ABCDEF";
    for (size_t i = std::size(name) - 2u; pid != 0u; --i, pid >>= 4u)
        name[i] = hex[pid & 0xFu];
    return CreateMutexW(nullptr, FALSE, name);
}

class VhOtherThreadsSuspended {
public:
    VhOtherThreadsSuspended() noexcept = default;
    ~VhOtherThreadsSuspended() noexcept { resume(); }
    VhOtherThreadsSuspended(const VhOtherThreadsSuspended&) = delete;
    VhOtherThreadsSuspended& operator=(const VhOtherThreadsSuspended&) = delete;

    bool suspend() noexcept
    {
        const DWORD pid = GetCurrentProcessId();
        const DWORD self = GetCurrentThreadId();
        lock_ = vh_open_patch_lock(pid);
        if (!lock_)
            return false;
        const DWORD wait = WaitForSingleObject(lock_, kVhHookPatchLockWaitMs);
        if (wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED) {
            (void)CloseHandle(lock_);
            lock_ = nullptr;
            return false;
        }
        for (int pass = 0; pass < 8; ++pass) {
            const size_t previous_count = count_;
            HANDLE snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if (snapshot == INVALID_HANDLE_VALUE)
                break;
            THREADENTRY32 entry{};
            entry.dwSize = sizeof(entry);
            bool listed = Thread32First(snapshot, &entry) != FALSE;
            while (listed) {
                if (entry.th32OwnerProcessID == pid && entry.th32ThreadID != self) {
                    const auto end = threads_.begin() + static_cast<std::ptrdiff_t>(count_);
                    const bool known = std::find_if(threads_.begin(), end, [&](const Suspended& t) {
                        return t.id == entry.th32ThreadID;
                    }) != end;
                    const auto skip_end =
                        skipped_ids_.begin() + static_cast<std::ptrdiff_t>(skipped_count_);
                    const bool skipped =
                        std::find(skipped_ids_.begin(), skip_end, entry.th32ThreadID) != skip_end;
                    if (!known && !skipped &&
                        (count_ == threads_.size() || !suspend_one(pid, entry.th32ThreadID))) {
                        listed = false;
                        break;
                    }
                }
                entry.dwSize = sizeof(entry);
                SetLastError(ERROR_SUCCESS);
                if (!Thread32Next(snapshot, &entry)) {
                    listed = GetLastError() == ERROR_NO_MORE_FILES;
                    break;
                }
            }
            (void)CloseHandle(snapshot);
            if (!listed)
                break;
            if (count_ == previous_count)
                return true;
        }
        resume();
        return false;
    }

    bool any_inside(uintptr_t lo, uintptr_t hi) const noexcept
    {
        for (size_t i = 0u; i < count_; ++i) {
            CONTEXT ctx{};
            ctx.ContextFlags = CONTEXT_CONTROL;
            if (!GetThreadContext(threads_[i].handle, &ctx)) {
                if (WaitForSingleObject(threads_[i].handle, 0) == WAIT_OBJECT_0)
                    continue;
                return true;
            }
            const auto rip = static_cast<uintptr_t>(ctx.Rip);
            if (rip > lo && rip < hi)
                return true;
        }
        return false;
    }

    void resume() noexcept
    {
        for (size_t i = 0u; i < count_; ++i) {
            (void)ResumeThread(threads_[i].handle);
            (void)CloseHandle(threads_[i].handle);
        }
        count_ = 0u;
        skipped_count_ = 0u;
        if (lock_) {
            (void)ReleaseMutex(lock_);
            (void)CloseHandle(lock_);
            lock_ = nullptr;
        }
    }

private:
    bool suspend_one(DWORD pid, DWORD id) noexcept
    {
        HANDLE thread = OpenThread(SYNCHRONIZE | THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT |
                                       THREAD_QUERY_LIMITED_INFORMATION,
                                   FALSE, id);
        if (!thread) {
            const DWORD err = GetLastError();
            if (err == ERROR_INVALID_PARAMETER)
                return true;
            if (err == ERROR_ACCESS_DENIED) {
                if (skipped_count_ < skipped_ids_.size())
                    skipped_ids_[skipped_count_++] = id;
                return true;
            }
            return false;
        }
        const DWORD owner = GetProcessIdOfThread(thread);
        if (owner != pid) {
            (void)CloseHandle(thread);
            return owner != 0u;
        }
        if (SuspendThread(thread) != static_cast<DWORD>(-1)) {
            threads_[count_++] = {id, thread};
            CONTEXT ctx{};
            ctx.ContextFlags = CONTEXT_CONTROL;
            return GetThreadContext(thread, &ctx) != 0 ||
                   WaitForSingleObject(thread, 0) == WAIT_OBJECT_0;
        }
        const bool exited = WaitForSingleObject(thread, 0) == WAIT_OBJECT_0;
        (void)CloseHandle(thread);
        return exited;
    }

    struct Suspended {
        DWORD id;
        HANDLE handle;
    };
    std::array<Suspended, 2048> threads_{};
    size_t count_ = 0u;
    std::array<DWORD, 128> skipped_ids_{};
    size_t skipped_count_ = 0u;
    HANDLE lock_ = nullptr;
};

bool vh_chain_patch_5(uint8_t* site, const uint8_t* expected, size_t expected_len,
                      const std::array<uint8_t, kVhHookPatchLen>& replacement,
                      const char** out_error) noexcept
{
    if (out_error)
        *out_error = nullptr;
    const auto start = reinterpret_cast<uintptr_t>(site);
    const auto word_addr = vh_align_down(start, sizeof(uint64_t));
    const auto word_offset = start - word_addr;
    if (word_offset + kVhHookPatchLen > sizeof(uint64_t)) {
        if (out_error)
            *out_error = "target 5-byte jump crosses an 8-byte boundary";
        return false;
    }
    for (int attempt = 0; attempt < kVhHookPatchAttempts; ++attempt) {
        VhOtherThreadsSuspended others;
        if (!others.suspend()) {
            if (out_error)
                *out_error = "could not suspend threads for chain patch";
            return false;
        }
        if (others.any_inside(start, start + kVhHookPatchLen)) {
            others.resume();
            Sleep(1);
            continue;
        }
        if (std::memcmp(site, expected, expected_len) != 0) {
            if (out_error)
                *out_error = "target bytes changed before chain patch";
            return false;
        }
        const uint64_t current = *reinterpret_cast<const volatile uint64_t*>(word_addr);
        uint64_t desired = current;
        auto* bytes = reinterpret_cast<uint8_t*>(&desired) + word_offset;
        if (std::memcmp(bytes, expected, kVhHookPatchLen) != 0) {
            if (out_error)
                *out_error = "target bytes changed before swap";
            return false;
        }
        std::memcpy(bytes, replacement.data(), kVhHookPatchLen);
        auto* const word_ptr = reinterpret_cast<void*>(word_addr);
        DWORD old_prot = 0;
        if (!VirtualProtect(word_ptr, sizeof(uint64_t), PAGE_EXECUTE_READWRITE, &old_prot)) {
            if (out_error)
                *out_error = "target page could not be made writable";
            return false;
        }
        const auto prior = static_cast<uint64_t>(InterlockedCompareExchange64(
            reinterpret_cast<volatile LONG64*>(word_addr), static_cast<LONG64>(desired),
            static_cast<LONG64>(current)));
        DWORD restore_prot = 0;
        (void)VirtualProtect(word_ptr, sizeof(uint64_t), old_prot, &restore_prot);
        if (prior != current) {
            if (out_error)
                *out_error = "target word changed during atomic swap";
            return false;
        }
        (void)FlushInstructionCache(GetCurrentProcess(), word_ptr, sizeof(uint64_t));
        return true;
    }
    if (out_error)
        *out_error = "a thread stayed inside the chain patch window";
    return false;
}

void vh_pin_detour_module(const void* detour) noexcept
{
    if (!detour)
        return;
    HMODULE pinned = nullptr;
    (void)GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                             reinterpret_cast<LPCWSTR>(detour), &pinned);
}

#endif // _WIN32 && x64

int platform_hook_feature(const char* name) noexcept
{
    if (!name || (std::strcmp(name, "hookInstall") != 0 && std::strcmp(name, "hookRemove") != 0))
        return -2;
    return vh_host_hooks_enabled(game_host()) ? 1 : 0;
}

void platform_hooks_cleanup(HMODULE owner) noexcept
{
    if (!owner)
        return;
    const auto* host = game_host();
    size_t stuck = 0u;
    {
        auto& state = vh_hook_state();
        std::scoped_lock lock(state.mutex);
        for (auto it = state.records.begin(); it != state.records.end();) {
            if (it->owner != owner) {
                ++it;
                continue;
            }
            bool removed = false;
            if (it->kind == VhHookKind::core_entry) {
                if (vh_host_has_hook_api(host)) {
                    const vise_status_t st = host->unregister_hook(host->ctx, it->core_handle);
                    removed = (st == VISE_OK || st == VISE_ERR_NOT_FOUND);
                }
            } else {
#if defined(_WIN32) && !defined(VISE_VH_PENGVIN) && (defined(_M_X64) || defined(__x86_64__))
                if (it->chain_stub) {
                    (void)InterlockedExchange64(vh_chain_slot(it->chain_stub),
                                                vh_slot_value(it->previous_target));
                }
                const char* err = nullptr;
                removed = vh_chain_patch_5(static_cast<uint8_t*>(it->target),
                                           it->patched_bytes.data(), kVhHookPatchLen,
                                           it->original_bytes, &err);
#endif
            }
            if (removed) {
                it = state.records.erase(it);
            } else {
#if defined(_WIN32) && !defined(VISE_VH_PENGVIN) && (defined(_M_X64) || defined(__x86_64__))
                vh_pin_detour_module(it->detour);
#endif
                it->owner = nullptr;
                ++stuck;
                ++it;
            }
        }
    }
    if (stuck != 0u) {
        char msg[160]{};
        std::snprintf(msg, sizeof(msg),
                      "[ViceHook] %zu hook(s) could not be removed on plugin unload; module pinned",
                      stuck);
        log_to_host(VISE_LOG_WARN, msg);
    }
}

void platform_hooks_shutdown() noexcept
{
    const auto* host = game_host();
    size_t stuck = 0u;
    {
        auto& state = vh_hook_state();
        std::scoped_lock lock(state.mutex);
        for (auto& rec : state.records) {
            if (rec.kind == VhHookKind::core_entry) {
                if (vh_host_has_hook_api(host))
                    (void)host->unregister_hook(host->ctx, rec.core_handle);
            } else {
#if defined(_WIN32) && !defined(VISE_VH_PENGVIN) && (defined(_M_X64) || defined(__x86_64__))
                if (rec.chain_stub) {
                    (void)InterlockedExchange64(vh_chain_slot(rec.chain_stub),
                                                vh_slot_value(rec.previous_target));
                }
                const char* err = nullptr;
                if (!vh_chain_patch_5(static_cast<uint8_t*>(rec.target),
                                      rec.patched_bytes.data(), kVhHookPatchLen,
                                      rec.original_bytes, &err)) {
                    vh_pin_detour_module(rec.detour);
                    ++stuck;
                }
#endif
            }
        }
        state.records.clear();
    }
    if (stuck != 0u) {
        char msg[160]{};
        std::snprintf(msg, sizeof(msg),
                      "[ViceHook] %zu chained hook(s) could not be restored on shutdown; disarmed",
                      stuck);
        log_to_host(VISE_LOG_WARN, msg);
    }
}
} // namespace

VH_API int hookInstall(HMODULE module, void* target, void* detour, void** original,
                       const void* expected, int expectedSize)
{
#if defined(VISE_VH_PENGVIN)
    if (!target || !detour || target == detour)
        return 0;
    if (expectedSize < 0 || static_cast<size_t>(expectedSize) > kVhHookMaxExpected)
        return 0;
    if (expectedSize > 0 && !expected)
        return 0;

    const auto* host = game_host();
    if (!vh_host_has_hook_api(host) || !host->target_image)
        return 0;

    vise_target_image_info_v1 img{};
    img.size = sizeof(img);
    if (host->target_image(host->ctx, &img) != VISE_OK || img.base_address == 0u ||
        img.image_size < kVhHookPatchLen) {
        return 0;
    }

    const auto target_addr = reinterpret_cast<uintptr_t>(target);
    if (target_addr < img.base_address)
        return 0;
    const uint64_t rva = static_cast<uint64_t>(target_addr - img.base_address);
    const uint64_t required_span =
        std::max<uint64_t>(kVhHookPatchLen, static_cast<uint64_t>(expectedSize));
    if (rva >= img.image_size || img.image_size - rva < required_span)
        return 0;

    std::array<uint8_t, kVhHookMaxExpected> exp_buf{};
    if (expectedSize > 0) {
        if (!memRead(expected, exp_buf.data(), static_cast<size_t>(expectedSize))) {
            char buf[160]{};
            std::snprintf(buf, sizeof(buf),
                          "[ViceHook] hookInstall refused at image+0x%llx: unreadable expected buffer",
                          static_cast<unsigned long long>(rva));
            log_to_host(VISE_LOG_WARN, buf);
            return 0;
        }
        // Check against the title's original code bytes (not live patched memory) so hooks
        // chain cleanly with other mods and PengVIn detours already installed at `target`.
        std::array<uint8_t, kVhHookMaxExpected> orig_buf{};
        if (!pengvin_vise_title_code(target, orig_buf.data(), static_cast<size_t>(expectedSize)) ||
            std::memcmp(orig_buf.data(), exp_buf.data(), static_cast<size_t>(expectedSize)) != 0) {
            char buf[160]{};
            std::snprintf(buf, sizeof(buf),
                          "[ViceHook] hookInstall refused at image+0x%llx: expected bytes mismatch",
                          static_cast<unsigned long long>(rva));
            log_to_host(VISE_LOG_WARN, buf);
            return 0;
        }
    }

    HMODULE owner = module;
    if (!owner)
        owner = module_from_address(detour);
    if (!owner)
        owner = module_from_address(_ReturnAddress());

    std::string warn_msg;
    int installed_id = 0;
    {
        auto& state = vh_hook_state();
        std::scoped_lock lock(state.mutex);
        if (state.records.size() >= kVhHookCapacity ||
            state.next_id <= 0 || state.next_id == (std::numeric_limits<int>::max)()) {
            warn_msg = "[ViceHook] hookInstall refused: hook table full";
        } else if (std::ranges::any_of(state.records, [target](const VhHookRecord& r) {
                       return r.target == target;
                   })) {
            char buf[128]{};
            std::snprintf(buf, sizeof(buf),
                          "[ViceHook] hookInstall refused at image+0x%llx: already hooked",
                          static_cast<unsigned long long>(rva));
            warn_msg = buf;
        } else {
            vise_hook_desc_v1 desc{};
            desc.size = sizeof(desc);
            desc.flags = 0u;
            desc.target_rva = rva;
            desc.detour = detour;
            desc.original = original;
            desc.expected = expectedSize > 0 ? exp_buf.data() : nullptr;
            desc.expected_len = static_cast<uint32_t>(
                std::min<int>(expectedSize, static_cast<int>(VISE_HOOK_MAX_EXPECTED_BYTES)));
            desc.reserved = 0u;
            vise_handle_t handle{};
            const vise_status_t st = host->register_hook(host->ctx, &desc, &handle);
            if (st != VISE_OK) {
                char buf[192]{};
                const char* reason = vise_status_name(st);
                std::snprintf(buf, sizeof(buf),
                              "[ViceHook] hookInstall refused at image+0x%llx: %s",
                              static_cast<unsigned long long>(rva),
                              reason ? reason : "unknown");
                warn_msg = buf;
            } else {
                VhHookRecord rec{};
                rec.id = state.next_id++;
                rec.kind = VhHookKind::core_entry;
                rec.owner = owner;
                rec.target = target;
                rec.rva = rva;
                rec.core_handle = handle;
                rec.detour = detour;
                try {
                    state.records.push_back(rec);
                    installed_id = rec.id;
                } catch (...) {
                    (void)host->unregister_hook(host->ctx, handle);
                    warn_msg = "[ViceHook] hookInstall failed: out of memory";
                }
            }
        }
    }
    if (!warn_msg.empty())
        log_to_host(VISE_LOG_WARN, warn_msg);
    return installed_id;
#elif !defined(_WIN32) || (!defined(_M_X64) && !defined(__x86_64__))
    (void)module; (void)target; (void)detour; (void)original; (void)expected; (void)expectedSize;
    return 0;
#else
    if (!target || !detour || target == detour)
        return 0;
    if (expectedSize < 0 || static_cast<size_t>(expectedSize) > kVhHookMaxExpected)
        return 0;
    if (expectedSize > 0 && !expected)
        return 0;

    const auto* host = game_host();
    if (!vh_host_has_hook_api(host) || !host->target_image)
        return 0;

    vise_target_image_info_v1 img{};
    img.size = sizeof(img);
    if (host->target_image(host->ctx, &img) != VISE_OK || img.base_address == 0u ||
        img.image_size < kVhHookPatchLen) {
        return 0;
    }

    const auto target_addr = reinterpret_cast<uintptr_t>(target);
    if (target_addr < img.base_address)
        return 0;
    const uint64_t rva = static_cast<uint64_t>(target_addr - img.base_address);
    const uint64_t required_span =
        std::max<uint64_t>(kVhHookPatchLen, static_cast<uint64_t>(expectedSize));
    if (rva >= img.image_size || img.image_size - rva < required_span)
        return 0;

    if (vh_code_bytes_at(target, kVhHookPatchLen) < kVhHookPatchLen ||
        vh_code_bytes_at(detour, 1u) == 0u) {
        return 0;
    }

    std::array<uint8_t, kVhHookMaxExpected> exp_buf{};
    std::array<uint8_t, kVhHookMaxExpected> live_buf{};
    if (expectedSize > 0) {
        if (!memRead(expected, exp_buf.data(), static_cast<size_t>(expectedSize)))
            return 0;
        SIZE_T bytes_read = 0u;
        if (!ReadProcessMemory(GetCurrentProcess(), target, live_buf.data(),
                               static_cast<SIZE_T>(expectedSize), &bytes_read) ||
            bytes_read != static_cast<SIZE_T>(expectedSize)) {
            return 0;
        }
        if (std::memcmp(live_buf.data(), exp_buf.data(), static_cast<size_t>(expectedSize)) != 0)
            return 0;
    }

    HMODULE owner = module;
    if (!owner)
        owner = module_from_address(detour);
    if (!owner)
        owner = module_from_address(_ReturnAddress());

    std::string warn_msg;
    int installed_id = 0;
    {
        auto& state = vh_hook_state();
        std::scoped_lock lock(state.mutex);
        if (state.records.size() >= kVhHookCapacity ||
            state.next_id <= 0 || state.next_id == (std::numeric_limits<int>::max)()) {
            warn_msg = "[ViceHook] hookInstall refused: hook table full";
        } else if (std::ranges::any_of(state.records, [target](const VhHookRecord& r) {
                       return r.target == target;
                   })) {
            char buf[128]{};
            std::snprintf(buf, sizeof(buf),
                          "[ViceHook] hookInstall refused at image+0x%llx: already hooked",
                          static_cast<unsigned long long>(rva));
            warn_msg = buf;
        } else if (expectedSize >= static_cast<int>(kVhHookPatchLen) && exp_buf[0] == 0xE9u) {
            // 5-byte E9 jump chaining path (e.g. hooking a site another mod already patched).
            if (!vh_host_hooks_enabled(host)) {
                warn_msg = "[ViceHook] hookInstall chain refused: host hooks unavailable";
            } else {
                int32_t prev_disp = 0;
                std::memcpy(&prev_disp, exp_buf.data() + 1u, sizeof(prev_disp));
                const uintptr_t prev_addr =
                    target_addr + kVhHookPatchLen +
                    static_cast<uintptr_t>(static_cast<intptr_t>(prev_disp));
                void* const previous_target = reinterpret_cast<void*>(prev_addr);
                if (!previous_target || previous_target == target || previous_target == detour) {
                    warn_msg = "[ViceHook] hookInstall chain refused: invalid previous target";
                } else if (target_addr % sizeof(uint64_t) + kVhHookPatchLen > sizeof(uint64_t)) {
                    warn_msg = "[ViceHook] hookInstall chain refused: unaligned 5-byte window";
                } else {
                    auto* const stub = static_cast<uint8_t*>(vh_alloc_near(target_addr, kVhHookBlockBytes));
                    int32_t stub_disp = 0;
                    if (!stub || !vh_rel32(target_addr + kVhHookPatchLen,
                                           reinterpret_cast<uintptr_t>(stub), stub_disp)) {
                        if (stub)
                            (void)VirtualFree(stub, 0, MEM_RELEASE);
                        warn_msg = "[ViceHook] hookInstall chain refused: no near memory";
                    } else {
                        std::memcpy(stub, kVhHookStubJump, sizeof(kVhHookStubJump));
                        const uint64_t detour64 = reinterpret_cast<uintptr_t>(detour);
                        std::memcpy(stub + kVhHookSlotOffset, &detour64, sizeof(detour64));
                        DWORD old_prot = 0;
                        if (!VirtualProtect(stub, kVhHookPageSize, PAGE_EXECUTE_READ, &old_prot) ||
                            !FlushInstructionCache(GetCurrentProcess(), stub, kVhHookPageSize)) {
                            (void)VirtualFree(stub, 0, MEM_RELEASE);
                            warn_msg = "[ViceHook] hookInstall chain refused: stub protect failed";
                        } else {
                            std::array<uint8_t, kVhHookPatchLen> jump{0xE9u};
                            std::memcpy(jump.data() + 1u, &stub_disp, sizeof(stub_disp));
                            void* prev_orig = nullptr;
                            if (original)
                                prev_orig = InterlockedExchangePointer(original, previous_target);
                            const char* patch_err = nullptr;
                            const bool ok = vh_chain_patch_5(
                                static_cast<uint8_t*>(target), exp_buf.data(),
                                static_cast<size_t>(expectedSize), jump, &patch_err);
                            if (!ok) {
                                if (original)
                                    (void)InterlockedExchangePointer(original, prev_orig);
                                (void)VirtualFree(stub, 0, MEM_RELEASE);
                                char buf[192]{};
                                std::snprintf(buf, sizeof(buf),
                                              "[ViceHook] hookInstall chain refused at image+0x%llx: %s",
                                              static_cast<unsigned long long>(rva),
                                              patch_err ? patch_err : "patch failed");
                                warn_msg = buf;
                            } else {
                                VhHookRecord rec{};
                                rec.id = state.next_id++;
                                rec.kind = VhHookKind::e9_chain;
                                rec.owner = owner;
                                rec.target = target;
                                rec.rva = rva;
                                rec.chain_stub = stub;
                                rec.detour = detour;
                                rec.previous_target = previous_target;
                                std::memcpy(rec.original_bytes.data(), exp_buf.data(), kVhHookPatchLen);
                                rec.patched_bytes = jump;
                                try {
                                    state.records.push_back(rec);
                                    installed_id = rec.id;
                                } catch (...) {
                                    (void)InterlockedExchange64(vh_chain_slot(stub),
                                                                vh_slot_value(previous_target));
                                    const char* undo_err = nullptr;
                                    (void)vh_chain_patch_5(static_cast<uint8_t*>(target),
                                                           jump.data(), kVhHookPatchLen,
                                                           rec.original_bytes, &undo_err);
                                    if (original)
                                        (void)InterlockedExchangePointer(original, prev_orig);
                                    warn_msg = "[ViceHook] hookInstall chain failed: out of memory";
                                }
                            }
                        }
                    }
                }
            }
        } else if (expectedSize > 0 && exp_buf[0] == 0xE9u) {
            warn_msg = "[ViceHook] hookInstall refused: partial E9 expected span";
        } else {
            // Stock prologue path through VISE core's EntryHook table.
            bool tail_ok = true;
            if (expectedSize > static_cast<int>(VISE_HOOK_MAX_EXPECTED_BYTES)) {
                SIZE_T bytes_read = 0u;
                tail_ok = ReadProcessMemory(GetCurrentProcess(), target, live_buf.data(),
                                            static_cast<SIZE_T>(expectedSize), &bytes_read) &&
                          bytes_read == static_cast<SIZE_T>(expectedSize) &&
                          std::memcmp(live_buf.data(), exp_buf.data(),
                                      static_cast<size_t>(expectedSize)) == 0;
            }
            if (!tail_ok) {
                warn_msg = "[ViceHook] hookInstall refused: target bytes changed";
            } else {
                vise_hook_desc_v1 desc{};
                desc.size = sizeof(desc);
                desc.flags = 0u;
                desc.target_rva = rva;
                desc.detour = detour;
                desc.original = original;
                desc.expected = expectedSize > 0 ? exp_buf.data() : nullptr;
                desc.expected_len = static_cast<uint32_t>(
                    std::min<int>(expectedSize, static_cast<int>(VISE_HOOK_MAX_EXPECTED_BYTES)));
                desc.reserved = 0u;
                vise_handle_t handle{};
                const vise_status_t st = host->register_hook(host->ctx, &desc, &handle);
                if (st != VISE_OK) {
                    char buf[192]{};
                    const char* reason = vise_status_name(st);
                    std::snprintf(buf, sizeof(buf),
                                  "[ViceHook] hookInstall refused at image+0x%llx: %s",
                                  static_cast<unsigned long long>(rva),
                                  reason ? reason : "unknown");
                    warn_msg = buf;
                } else {
                    VhHookRecord rec{};
                    rec.id = state.next_id++;
                    rec.kind = VhHookKind::core_entry;
                    rec.owner = owner;
                    rec.target = target;
                    rec.rva = rva;
                    rec.core_handle = handle;
                    rec.detour = detour;
                    try {
                        state.records.push_back(rec);
                        installed_id = rec.id;
                    } catch (...) {
                        (void)host->unregister_hook(host->ctx, handle);
                        warn_msg = "[ViceHook] hookInstall failed: out of memory";
                    }
                }
            }
        }
    }

    if (!warn_msg.empty())
        log_to_host(VISE_LOG_WARN, warn_msg);
    return installed_id;
#endif
}

VH_API BOOL hookRemove(int id)
{
#if defined(VISE_VH_PENGVIN)
    if (id <= 0)
        return FALSE;
    const auto* host = game_host();
    auto& state = vh_hook_state();
    std::scoped_lock lock(state.mutex);
    const auto it = std::ranges::find_if(state.records, [id](const VhHookRecord& rec) {
        return rec.id == id;
    });
    if (it == state.records.end())
        return FALSE;
    if (!vh_host_has_hook_api(host))
        return FALSE;
    const vise_status_t st = host->unregister_hook(host->ctx, it->core_handle);
    if (st == VISE_OK) {
        state.records.erase(it);
        return TRUE;
    }
    if (st == VISE_ERR_NOT_FOUND)
        state.records.erase(it);
    return FALSE;
#elif !defined(_WIN32) || (!defined(_M_X64) && !defined(__x86_64__))
    (void)id;
    return FALSE;
#else
    if (id <= 0)
        return FALSE;
    const auto* host = game_host();
    auto& state = vh_hook_state();
    std::scoped_lock lock(state.mutex);
    const auto it = std::ranges::find_if(state.records, [id](const VhHookRecord& rec) {
        return rec.id == id;
    });
    if (it == state.records.end())
        return FALSE;

    if (it->kind == VhHookKind::core_entry) {
        if (!vh_host_has_hook_api(host))
            return FALSE;
        const vise_status_t st = host->unregister_hook(host->ctx, it->core_handle);
        if (st == VISE_OK) {
            state.records.erase(it);
            return TRUE;
        }
        if (st == VISE_ERR_NOT_FOUND)
            state.records.erase(it);
        return FALSE;
    }

    const LONG64 armed = InterlockedExchange64(vh_chain_slot(it->chain_stub),
                                               vh_slot_value(it->previous_target));
    const char* err = nullptr;
    const bool ok = vh_chain_patch_5(static_cast<uint8_t*>(it->target),
                                     it->patched_bytes.data(), kVhHookPatchLen,
                                     it->original_bytes, &err);
    if (!ok) {
        (void)InterlockedExchange64(vh_chain_slot(it->chain_stub), armed);
        return FALSE;
    }
    state.records.erase(it);
    return TRUE;
#endif
}
VH_API void* patternFind(const char* text, int* count)
{
    if (count) *count = 0;
    if (!text) return nullptr;
    std::array<int, 256> pattern{}; size_t length = 0, fixed = 0;
    const char* p = text;
    while (*p) {
        if (*p == ' ' || *p == '\t') { ++p; continue; }
        if (length == pattern.size()) return nullptr;
        if (*p == '?') { ++p; if (*p == '?') ++p; pattern[length++] = -1; }
        else {
            if (!p[1]) return nullptr;
            unsigned value = 0;
            const auto result = std::from_chars(p, p + 2, value, 16);
            if (result.ec != std::errc{} || result.ptr != p + 2) return nullptr;
            pattern[length++] = static_cast<int>(value); ++fixed; p += 2;
        }
        if (*p && *p != ' ' && *p != '\t') return nullptr;
    }
    if (fixed < 4u) return nullptr;
    size_t size = 0; auto* base = static_cast<uint8_t*>(getGameImage(&size));
    if (!base || size < 4096u) return nullptr;
    std::array<uint8_t, 4096> header{};
    if (!memRead(base, header.data(), header.size())) return nullptr;
    IMAGE_DOS_HEADER dos{}; std::memcpy(&dos, header.data(), sizeof(dos));
    if (dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < 0 || static_cast<size_t>(dos.e_lfanew) > header.size() - sizeof(IMAGE_NT_HEADERS64)) return nullptr;
    IMAGE_NT_HEADERS64 nt{}; const size_t nt_at = static_cast<size_t>(dos.e_lfanew);
    std::memcpy(&nt, header.data() + nt_at, sizeof(nt));
    if (nt.Signature != IMAGE_NT_SIGNATURE) return nullptr;
    const size_t sections_at = nt_at + offsetof(IMAGE_NT_HEADERS64, OptionalHeader) + nt.FileHeader.SizeOfOptionalHeader;
    if (sections_at > header.size() || nt.FileHeader.NumberOfSections > (header.size() - sections_at) / sizeof(IMAGE_SECTION_HEADER)) return nullptr;
    int hits = 0; void* first = nullptr;
    for (size_t section = 0; section < nt.FileHeader.NumberOfSections; ++section) {
        IMAGE_SECTION_HEADER sh{}; std::memcpy(&sh, header.data() + sections_at + section * sizeof(sh), sizeof(sh));
        if (!(sh.Characteristics & IMAGE_SCN_CNT_CODE) || sh.VirtualAddress >= size) continue;
        const size_t bytes = std::min(static_cast<size_t>(sh.Misc.VirtualSize), size - sh.VirtualAddress);
        if (bytes < length) continue;
        // Bounded windows keep both allocation and bad-memory handling predictable.
        for (size_t at = 0; at + length <= bytes;) {
            const size_t span = std::min<size_t>(65536u, bytes - at);
            std::vector<uint8_t> window(span);
            if (memRead(base + sh.VirtualAddress + at, window.data(), span)) {
                for (size_t i = 0; i + length <= span; ++i) {
                    bool match = true;
                    for (size_t j = 0; j < length; ++j)
                        if (pattern[j] >= 0 && window[i + j] != pattern[j]) { match = false; break; }
                    if (match) {
                        if (!first) first = base + sh.VirtualAddress + at + i;
                        if (++hits == 16) { if (count) *count = hits; return first; }
                    }
                }
            }
            if (span == bytes - at) break;
            at += span - length + 1u;
        }
    }
    if (count) *count = hits; return first;
}
VH_API int rpfModInstall(const char*) { return 0; }
VH_API int rpfModUninstall(const char*) { return 0; }
VH_API int rpfModList(void) { return 0; }
VH_API int rpfModJobState(int) { return VH_RPFMOD_UNKNOWN; }
VH_API int rpfModJobOutput(int, char* out, int cap) { copy_text({}, out, cap); return -1; }
VH_API int rpfModInfo(char* out, int cap) { return copy_text("vicerpf backend unavailable", out, cap); }
