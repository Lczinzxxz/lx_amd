// ViceHook 0.34.0 full-parity bridge implementations (remaining 41 SDK exports through 0.34.0).
// Included at the end of vicehook_dll.cpp to share runtime(), script_context(),
// invoke_game_ctx(), ui_api(), ext030_state(), memRead(), and cleanup helpers.

namespace {

// Optional VISE core / mock extension native hashes for runtime subsystems that
// can be provided either by VISE core hooks or offline test fixtures.
constexpr uint64_t kParityWeaponStatGetHash = 0x5649534557534754ull;     // "VISEWSGT"
constexpr uint64_t kParityWeaponStatSetHash = 0x5649534557535354ull;     // "VISEWSST"
constexpr uint64_t kParityPedBodyCountHash = 0x5649534550424354ull;      // "VISEPBCT"
constexpr uint64_t kParityPedBodyAtHash = 0x5649534550424154ull;         // "VISEPBAT"
constexpr uint64_t kParityPedBodyGetHash = 0x5649534550424754ull;        // "VISEPBGT"
constexpr uint64_t kParityPedBodySetHash = 0x5649534550425354ull;        // "VISEPBST"
constexpr uint64_t kParityAwardAddHash = 0x5649534541574144ull;          // "VISEAWAD"
constexpr uint64_t kParityAwardRemoveHash = 0x564953454157524Dull;       // "VISEAWRM"
constexpr uint64_t kParityWheelInfoHash = 0x5649534556574849ull;         // "VISEVWHI"
constexpr uint64_t kParityOutfitCategoryHash = 0x564953454F434154ull;    // "VISEOCAT"
constexpr uint64_t kParityPhoneContactCountHash = 0x5649534550434354ull; // "VISEPCCT"
constexpr uint64_t kParityPhoneContactAtHash = 0x5649534550434154ull;    // "VISEPCAT"
constexpr uint64_t kParityPhoneSimCountHash = 0x5649534550534354ull;     // "VISEPSCT"
constexpr uint64_t kParityPhoneSimAtHash = 0x5649534550534154ull;        // "VISEPSAT"
constexpr uint64_t kParityPhoneSimThreadCountHash = 0x5649534550544354ull; // "VISEPTCT"
constexpr uint64_t kParityPhoneSimThreadAtHash = 0x5649534550544154ull;    // "VISEPTAT"
constexpr uint64_t kParityLegacySirenTrafficHash = 0x1D980479F9763512ull;  // SET_VEHICLE_ACT_AS_IF_HAS_SIREN_ON
constexpr uint64_t kParityOutfitItemNativeHash = 0x564953454F434931ull;    // VISE::_GET_OUTFIT_COLLECTION_ITEM
constexpr uint64_t kParityOutfitLoadNativeHash = 0x564953454F434C31ull;    // VISE::_LOAD_OUTFIT_COLLECTION
constexpr uint64_t kParityWardrobeSlotOfHash = 0x5649534557534C54ull;      // VISE::_WARDROBE_SLOT_OF
constexpr uint32_t kParityWeaponUnarmed = 0xA2719263u;
constexpr uint32_t kParityDefaultOutfitVariant = 0x44E21C90u;

constexpr uint32_t kParity1021Timestamp = 0x6AF783D4u;
constexpr uint32_t kParity1021MinImageSize = 0x0B06D000u;
#ifndef VISE_VH_PENGVIN
// Verified VI 1.0.2.1 DirectStorage layout (matches plugins/vise-textures/src/runtime.cpp).
constexpr uintptr_t kParityDsGetFactoryIatRva = 0x6793FB8u;
constexpr GUID kParityDsFactoryIid = {
    0x62959D11u, 0xD45Fu, 0x4884u, {0xA0u, 0xA3u, 0xF7u, 0x86u, 0x2Eu, 0xA2u, 0x43u, 0xAEu}};
constexpr int kParityDsOpenFileSlot = 4;
constexpr int kParityDsCreateQueueSlot = 10;
constexpr int kParityDsEnqueueSlot = 3;
constexpr uint64_t kParityDsZlibFlag = 1ull;
constexpr uint64_t kParityDsMemorySourceFlag = 1ull << 22u;
#endif
constexpr size_t kParityMaxSwapBytes = 256u * 1024u * 1024u;
constexpr size_t kParityMaxSwaps = 4096u;
constexpr size_t kParityMaxHudCards = 16u;
constexpr size_t kParityMaxDressedPeds = 256u;
constexpr uint64_t kParityOutfitSuppressMs = 3000u;
constexpr uint64_t kParityUpdatesCooldownMs = 60000u;

// Verified 1.0.2.1 COutfitManager & CModelInfo RVAs (docs/re-deep/wardrobe-ped-models-1.0.2.1.md).
constexpr uintptr_t kParityOutfitManagerItemCatalogsRva = 0x0AB566C0u;
constexpr uintptr_t kParityOutfitManagerItemCatalogCountRva = 0x0AB566BCu;
constexpr uintptr_t kParityModelSlotArrayRva = 0x076D5C98u;
constexpr uintptr_t kParityModelSlotStrideRva = 0x076D5CA0u;
constexpr uintptr_t kParityModelMaxSlotsRva = 0x076D5CA8u;
constexpr uintptr_t kParityModelOccupiedBitmapRva = 0x076D5CC0u;

#ifndef VISE_VH_PENGVIN
struct ParityDsRequest {
    uint64_t options;
    void* destination;
    uint64_t page_offset;
    uint32_t destination_size;
    uint32_t pad0;
    const void* source;
    uint64_t offset;
    uint32_t source_size;
    uint32_t intermediate_size;
    uint64_t tag;
    const char* name;
};
static_assert(sizeof(ParityDsRequest) == 0x48u, "DirectStorage request layout");

struct ParityDsQueueDesc {
    uint64_t source_type;
    uint16_t capacity;
    int8_t priority;
    const char* name;
    uint64_t unknown;
};

using ParityDsGetFactoryFn = HRESULT (*)(const GUID*, void**);
using ParityDsOpenFileFn = HRESULT (*)(void*, const wchar_t*, const GUID*, void**);
using ParityDsCreateQueueFn = HRESULT (*)(void*, const ParityDsQueueDesc*, const GUID*, void**);
using ParityDsEnqueueFn = void (*)(void*, const ParityDsRequest*);
#endif

struct ParitySwapPiece {
    std::string store_leaf; // lower-case leaf filename, empty = any store
    uint64_t offset = 0u;
    uint32_t stored_size = 0u;
    uint32_t size = 0u;
    std::shared_ptr<const std::vector<uint8_t>> bytes;
};

struct ParitySwapGroup {
    int id = 0;
    HMODULE owner = nullptr;
    std::vector<ParitySwapPiece> pieces;
    std::atomic<int> reads{0};
};

struct ParityOpenPoolFile {
    const void* file_obj = nullptr;
    std::string leaf_lower;
};

struct ParityWeaponStatKey {
    uint32_t weapon = 0u;
    uint32_t stat_idx = 0u;
    bool operator==(const ParityWeaponStatKey&) const = default;
};

struct ParityWeaponStatBackup {
    ParityWeaponStatKey key{};
    float original = 0.0f;
    HMODULE owner = nullptr;
};

struct ParitySirenRec {
    uint64_t a = 0u;
    uint64_t b = 0u;
    HMODULE owner = nullptr;
};

struct ParityHudCardRec {
    int id = 0;
    int layer = 0;
    HMODULE owner = nullptr;
    uint64_t expires_ms = 0u;
    bool opened = false;
    bool cleared = false;
    bool layer_shown = false;
};

struct ParityEntityKey {
    uint64_t a = 0u;
    uint64_t b = 0u;
    bool operator==(const ParityEntityKey&) const = default;
};

struct ParityEntityKeyHash {
    size_t operator()(const ParityEntityKey& k) const noexcept
    {
        return static_cast<size_t>(k.a ^ (k.b * 0x9E3779B97F4A7C15ull));
    }
};

struct ParityState {
    // Catalog / part values / thumb error diagnostics
    std::mutex catalog_mu;
    std::string last_catalog_error;
    std::string last_thumb_error;
    uint32_t cached_part_values_build = 0u;
    bool cached_part_values_loaded = false;
    vise::compat::PartValueMap part_values;
    std::unordered_map<uint32_t, uint32_t> outfit_category_cache;
    bool outfit_category_loaded = false;

    // Siren traffic tracking
    std::mutex siren_mu;
    std::vector<ParitySirenRec> siren_vehicles;
    std::vector<std::pair<uint64_t, uint64_t>> pending_siren_offs;

    // Weapon aim/recoil stat backups
    std::mutex weapon_stat_mu;
    std::vector<ParityWeaponStatBackup> weapon_stat_backups;
    std::vector<std::pair<ParityWeaponStatKey, float>> pending_weapon_stat_restores;

    // Added awards tracking
    std::mutex award_mu;
    std::unordered_map<uint32_t, HMODULE> added_awards;
    std::vector<uint32_t> pending_award_removes;

    // Updates state machine (ViceHook.ini [updates] check)
    std::mutex updates_mu;
    int updates_answer_cached = -2; // -2 unloaded, -1 not asked, 0 no, 1 yes
    int updates_status = 0;         // 0 none, 1 running, 2 done
    int updates_requests = 0;
    uint64_t updates_last_pass_ms = 0u;
    std::vector<VhUpdate> updates_entries;

    // HUD text cards (type 12) + phone open tracking
    std::mutex card_mu;
    std::deque<ParityHudCardRec> hud_cards;
    bool phone_was_open = false;
    int active_card_phone_layer = 0;

    // DirectStorage texture swap table
    std::mutex tex_mu;
    int next_swap_id = 1;
    std::vector<std::shared_ptr<ParitySwapGroup>> swaps;
    // Keep retired buffers alive until shutdown so async DirectStorage reads never UAF.
    std::vector<std::shared_ptr<const std::vector<uint8_t>>> swap_quarantine;
    std::vector<ParityOpenPoolFile> open_pools;
    bool ds_hook_attempted = false;
    bool ds_hook_installed = false;
#ifndef VISE_VH_PENGVIN
    std::atomic<ParityDsOpenFileFn> ds_prev_open{nullptr};
    std::atomic<ParityDsEnqueueFn> ds_prev_enqueue{nullptr};
    void** ds_open_slot = nullptr;
    void** ds_enqueue_slot = nullptr;
#endif

    // pedsDressed tracking
    std::mutex dressed_mu;
    bool dressed_watching = false;
    std::unordered_map<ParityEntityKey, uint64_t, ParityEntityKeyHash> ped_outfit_sigs;
    std::unordered_map<ParityEntityKey, uint64_t, ParityEntityKeyHash> outfit_apply_suppress_until;
    std::vector<Ped> last_frame_dressed;

    // phoneCall last-call retention
    std::mutex call_mu;
    VhPhoneCall last_call{};
    bool has_last_call = false;

    // One-time diagnostic log latches
    std::atomic<bool> logged_ped_body_missing{false};
    std::atomic<bool> logged_phone_contacts_missing{false};
    std::atomic<bool> logged_award_add_missing{false};
};

ParityState& parity_state()
{
    static ParityState state;
    return state;
}

std::string parity_ascii_lower(std::string_view s)
{
    std::string out;
    out.reserve(s.size());
    for (unsigned char c : s) {
        if (c >= 'A' && c <= 'Z')
            c = static_cast<unsigned char>(c - 'A' + 'a');
        out.push_back(static_cast<char>(c));
    }
    return out;
}

std::string parity_leaf_lower(std::string_view path)
{
    const size_t pos = path.find_last_of("\\/");
    const std::string_view leaf = (pos == std::string_view::npos) ? path : path.substr(pos + 1u);
    return parity_ascii_lower(leaf);
}

bool parity_is_lower_hex_key(const char* key) noexcept
{
    if (!key)
        return false;
    const size_t len = strnlen_s(key, 32u);
    if (len != 8u && len != 16u)
        return false;
    for (size_t i = 0u; i < len; ++i) {
        const char c = key[i];
        const bool ok = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f');
        if (!ok)
            return false;
    }
    return true;
}

bool parity_is_live_1021(uintptr_t& out_base, size_t& out_size) noexcept
{
    out_base = 0u;
    out_size = 0u;
    if (!is_live_game_session() || getGameVersion() != kParity1021Timestamp)
        return false;
    size_t sz = 0u;
    void* base = getGameImage(&sz);
    if (!base || sz < kParity1021MinImageSize)
        return false;
    out_base = reinterpret_cast<uintptr_t>(base);
    out_size = sz;
    return true;
}

#ifndef VISE_VH_PENGVIN
bool parity_readable_ptr(const void* p, size_t n, bool exec) noexcept
{
    if (!p || n == 0u)
        return false;
    const auto begin = reinterpret_cast<uintptr_t>(p);
    if (begin < 0x10000u || begin > (std::numeric_limits<uintptr_t>::max)() - n)
        return false;
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(p, &mbi, sizeof(mbi)) == 0 || mbi.State != MEM_COMMIT ||
        (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
        return false;
    }
    if (exec &&
        (mbi.Protect &
         (PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY)) == 0u) {
        return false;
    }
    const auto region = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
    if (mbi.RegionSize > (std::numeric_limits<uintptr_t>::max)() - region)
        return false;
    return begin >= region && begin + n <= region + mbi.RegionSize;
}

bool parity_patch_vtable_slot(void** slot, void* fn) noexcept
{
    if (!slot)
        return false;
    DWORD prot = 0u;
    if (VirtualProtect(slot, sizeof(void*), PAGE_READWRITE, &prot) == 0)
        return false;
    InterlockedExchangePointer(slot, fn);
    DWORD ignored = 0u;
    VirtualProtect(slot, sizeof(void*), prot, &ignored);
    FlushInstructionCache(GetCurrentProcess(), slot, sizeof(void*));
    return true;
}

bool parity_seh_copy(void* dst, const void* src, size_t n) noexcept
{
    __try {
        std::memcpy(dst, src, n);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool parity_seh_copy_wpath(wchar_t* dst, size_t cap, const wchar_t* src) noexcept
{
    __try {
        if (!dst || cap < 2u || !src)
            return false;
        for (size_t i = 0u; i + 1u < cap; ++i) {
            const wchar_t c = src[i];
            dst[i] = c == L'/' ? L'\\' : c;
            if (c == L'\0')
                return true;
        }
        return false;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

HRESULT parity_seh_get_factory(ParityDsGetFactoryFn fn, void** out) noexcept
{
    __try {
        return fn ? fn(&kParityDsFactoryIid, out) : E_FAIL;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return E_FAIL;
    }
}

HRESULT parity_seh_create_queue(ParityDsCreateQueueFn fn, void* factory,
                                const ParityDsQueueDesc* desc, void** out) noexcept
{
    __try {
        return fn ? fn(factory, desc, nullptr, out) : E_FAIL;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return E_FAIL;
    }
}

HRESULT parity_seh_call_open_file(ParityDsOpenFileFn fn, void* factory, const wchar_t* path,
                                  const GUID* iid, void** obj) noexcept
{
    __try {
        return fn ? fn(factory, path, iid, obj) : E_FAIL;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return E_FAIL;
    }
}

void parity_seh_call_enqueue(ParityDsEnqueueFn fn, void* queue, const ParityDsRequest* req) noexcept
{
    __try {
        if (fn && req)
            fn(queue, req);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
}

// Chained DirectStorage OpenFile hook: records opened .ttpf file objects without blocking
// or replacing any previously installed hook (such as vise-textures.asi).
HRESULT parity_ds_open_file(void* factory, const wchar_t* path, const GUID* iid, void** obj) noexcept
{
    auto& st = parity_state();
    const ParityDsOpenFileFn prev = st.ds_prev_open.load(std::memory_order_acquire);
    const HRESULT hr = parity_seh_call_open_file(prev, factory, path, iid, obj);
    void* opened = nullptr;
    wchar_t wbuf[1024]{};
    if (FAILED(hr) || !obj || !parity_seh_copy(&opened, obj, sizeof(opened)) || !opened ||
        !parity_seh_copy_wpath(wbuf, std::size(wbuf), path)) {
        return hr;
    }
    try {
        const size_t wlen = std::wcslen(wbuf);
        if (wlen <= 5u || _wcsicmp(wbuf + wlen - 5u, L".ttpf") != 0)
            return hr;
        const wchar_t* leaf_w = wbuf;
        for (size_t i = 0u; i < wlen; ++i) {
            if (wbuf[i] == L'\\' || wbuf[i] == L'/')
                leaf_w = wbuf + i + 1u;
        }
        std::string leaf;
        while (*leaf_w) {
            const wchar_t wc = *leaf_w++;
            char c = (wc < 128) ? static_cast<char>(wc) : '?';
            if (c >= 'A' && c <= 'Z')
                c = static_cast<char>(c - 'A' + 'a');
            leaf.push_back(c);
        }
        std::scoped_lock lock(st.tex_mu);
        for (auto& rec : st.open_pools) {
            if (rec.file_obj == opened) {
                rec.leaf_lower = std::move(leaf);
                return hr;
            }
        }
        if (st.open_pools.size() >= 256u)
            st.open_pools.erase(st.open_pools.begin());
        st.open_pools.push_back(ParityOpenPoolFile{opened, std::move(leaf)});
    } catch (...) {
    }
    return hr;
}

// Chained DirectStorage Enqueue hook: intercepts only registered swap ranges and
// forwards everything else to the previous handler (including vise-textures.asi).
void parity_ds_enqueue(void* queue, const ParityDsRequest* r) noexcept
{
    auto& st = parity_state();
    const ParityDsEnqueueFn prev = st.ds_prev_enqueue.load(std::memory_order_acquire);
    ParityDsRequest req{};
    if (!r || !parity_seh_copy(&req, r, sizeof(req))) {
        parity_seh_call_enqueue(prev, queue, r);
        return;
    }
    std::shared_ptr<const std::vector<uint8_t>> matched_bytes;
    uint32_t matched_size = 0u;
    if (req.source != nullptr && (req.options & kParityDsMemorySourceFlag) == 0u) {
        try {
            std::scoped_lock lock(st.tex_mu);
            if (!st.swaps.empty()) {
                std::string file_leaf;
                for (const auto& rec : st.open_pools) {
                    if (rec.file_obj == req.source) {
                        file_leaf = rec.leaf_lower;
                        break;
                    }
                }
                for (const auto& grp : st.swaps) {
                    for (const auto& piece : grp->pieces) {
                        if (!piece.store_leaf.empty() && piece.store_leaf != file_leaf)
                            continue;
                        if (piece.offset == req.offset &&
                            piece.stored_size == req.source_size &&
                            piece.size == req.destination_size && piece.bytes) {
                            grp->reads.fetch_add(1, std::memory_order_relaxed);
                            matched_bytes = piece.bytes;
                            matched_size = piece.size;
                            break;
                        }
                    }
                    if (matched_bytes)
                        break;
                }
            }
        } catch (...) {
        }
    }
    if (matched_bytes) {
        ParityDsRequest mine = req;
        mine.options = (req.options & ~kParityDsZlibFlag) | kParityDsMemorySourceFlag;
        mine.source = matched_bytes->data();
        mine.offset = 0u;
        mine.source_size = matched_size;
        mine.intermediate_size = 0u;
        parity_seh_call_enqueue(prev, queue, &mine);
        return;
    }
    parity_seh_call_enqueue(prev, queue, r);
}

bool parity_ensure_ds_hooks_locked(ParityState& st, std::string& out_error) noexcept
{
    if (st.ds_hook_installed)
        return true;
    if (!is_live_game_session())
        return true; // Offline/test mode uses in-process swap table without patching DirectStorage.
    if (st.ds_hook_attempted) {
        out_error = "DirectStorage hook previously failed on this image";
        return false;
    }
    st.ds_hook_attempted = true;
    uintptr_t game_base = 0u;
    size_t game_size = 0u;
    if (!parity_is_live_1021(game_base, game_size)) {
        out_error = "DirectStorage texture swaps require VI 1.0.2.1";
        return false;
    }
    auto** const iat = reinterpret_cast<void**>(game_base + kParityDsGetFactoryIatRva);
    if (!parity_readable_ptr(iat, sizeof(void*), false)) {
        out_error = "DirectStorage factory IAT slot is not readable";
        return false;
    }
    auto* const get_factory = reinterpret_cast<ParityDsGetFactoryFn>(*iat);
    if (!parity_readable_ptr(reinterpret_cast<const void*>(get_factory), 1u, true)) {
        out_error = "DirectStorage is not initialized yet";
        return false;
    }
    void* factory = nullptr;
    if (FAILED(parity_seh_get_factory(get_factory, &factory)) ||
        !parity_readable_ptr(factory, sizeof(void*), false)) {
        out_error = "DirectStorage did not return a factory";
        return false;
    }
    auto** const fm = *static_cast<void***>(factory);
    if (!parity_readable_ptr(fm, sizeof(void*) * (kParityDsCreateQueueSlot + 1u), false)) {
        out_error = "DirectStorage factory vtable layout mismatch";
        return false;
    }
    const ParityDsQueueDesc desc{0u, 16u, 0, "vicehook-texswap", 1u};
    void* queue = nullptr;
    auto* const create_queue = reinterpret_cast<ParityDsCreateQueueFn>(fm[kParityDsCreateQueueSlot]);
    if (!parity_readable_ptr(reinterpret_cast<const void*>(create_queue), 1u, true) ||
        FAILED(parity_seh_create_queue(create_queue, factory, &desc, &queue)) ||
        !parity_readable_ptr(queue, sizeof(void*), false)) {
        out_error = "DirectStorage did not create a probe queue";
        return false;
    }
    auto** const qm = *static_cast<void***>(queue);
    if (!parity_readable_ptr(qm, sizeof(void*) * (kParityDsEnqueueSlot + 1u), false) ||
        !parity_readable_ptr(qm[kParityDsEnqueueSlot], 1u, true) ||
        !parity_readable_ptr(fm[kParityDsOpenFileSlot], 1u, true)) {
        out_error = "DirectStorage queue vtable layout mismatch";
        return false;
    }
    // Chain onto whatever handler currently occupies each slot (coexists cleanly with vise-textures.asi).
    st.ds_prev_open.store(reinterpret_cast<ParityDsOpenFileFn>(fm[kParityDsOpenFileSlot]),
                          std::memory_order_release);
    st.ds_prev_enqueue.store(reinterpret_cast<ParityDsEnqueueFn>(qm[kParityDsEnqueueSlot]),
                             std::memory_order_release);
    if (!parity_patch_vtable_slot(&fm[kParityDsOpenFileSlot],
                                  reinterpret_cast<void*>(&parity_ds_open_file))) {
        out_error = "could not patch DirectStorage OpenFile slot";
        return false;
    }
    st.ds_open_slot = &fm[kParityDsOpenFileSlot];
    if (!parity_patch_vtable_slot(&qm[kParityDsEnqueueSlot],
                                  reinterpret_cast<void*>(&parity_ds_enqueue))) {
        (void)parity_patch_vtable_slot(
            st.ds_open_slot, reinterpret_cast<void*>(st.ds_prev_open.load(std::memory_order_acquire)));
        st.ds_open_slot = nullptr;
        out_error = "could not patch DirectStorage Enqueue slot";
        return false;
    }
    st.ds_enqueue_slot = &qm[kParityDsEnqueueSlot];
    st.ds_hook_installed = true;
    return true;
}

void parity_remove_ds_hooks_locked(ParityState& st) noexcept
{
    if (st.ds_enqueue_slot &&
        *st.ds_enqueue_slot == reinterpret_cast<void*>(&parity_ds_enqueue)) {
        (void)parity_patch_vtable_slot(
            st.ds_enqueue_slot,
            reinterpret_cast<void*>(st.ds_prev_enqueue.load(std::memory_order_acquire)));
    }
    if (st.ds_open_slot &&
        *st.ds_open_slot == reinterpret_cast<void*>(&parity_ds_open_file)) {
        (void)parity_patch_vtable_slot(
            st.ds_open_slot,
            reinterpret_cast<void*>(st.ds_prev_open.load(std::memory_order_acquire)));
    }
    st.ds_enqueue_slot = nullptr;
    st.ds_open_slot = nullptr;
    st.ds_hook_installed = false;
    st.ds_hook_attempted = false;
}
#else
bool parity_ensure_ds_hooks_locked(ParityState& st, std::string& out_error) noexcept
{
    st.ds_hook_attempted = true;
    out_error = "DirectStorage texture swaps are not supported on PengVIn";
    return false;
}

void parity_remove_ds_hooks_locked(ParityState& st) noexcept
{
    st.ds_hook_installed = false;
    st.ds_hook_attempted = false;
}
#endif

#ifdef VISE_VH_PENGVIN
extern "C" {
bool pengvin_vise_decode_image(const char* path, uint8_t** out_rgba, uint32_t* out_w, uint32_t* out_h) noexcept;
void pengvin_vise_free_image(uint8_t* ptr) noexcept;
}
#endif

bool parity_decode_png_rgba(const std::wstring& wpath, uint32_t& out_w, uint32_t& out_h,
                            std::vector<uint8_t>& out_rgba, std::string& out_error) noexcept
{
    out_w = 0u;
    out_h = 0u;
    out_rgba.clear();
    out_error.clear();
#ifdef VISE_VH_PENGVIN
    try {
        const std::string utf8 = std::filesystem::path(wpath).string();
        uint8_t* rgba = nullptr;
        uint32_t w = 0u;
        uint32_t h = 0u;
        if (utf8.empty() || !pengvin_vise_decode_image(utf8.c_str(), &rgba, &w, &h) || !rgba || w == 0u || h == 0u) {
            if (rgba)
                pengvin_vise_free_image(rgba);
            out_error = "could not decode PNG file";
            return false;
        }
        const uint64_t total = static_cast<uint64_t>(w) * static_cast<uint64_t>(h) * 4ull;
        if (total == 0u || total > kParityMaxSwapBytes) {
            pengvin_vise_free_image(rgba);
            out_error = "PNG image exceeds texture swap size cap";
            return false;
        }
        out_rgba.assign(rgba, rgba + static_cast<size_t>(total));
        pengvin_vise_free_image(rgba);
        out_w = w;
        out_h = h;
        return true;
    } catch (...) {
        out_rgba.clear();
        out_error = "out of memory decoding PNG";
        return false;
    }
#else
    try {
        const HRESULT co_hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        const bool co_owned = (co_hr == S_OK || co_hr == S_FALSE);
        struct CoGuard {
            bool owned;
            ~CoGuard()
            {
                if (owned)
                    CoUninitialize();
            }
        } guard{co_owned};

        Microsoft::WRL::ComPtr<IWICImagingFactory> wic;
        if (FAILED(CoCreateInstance(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                    IID_PPV_ARGS(&wic))) ||
            !wic) {
            out_error = "WIC factory unavailable";
            return false;
        }
        Microsoft::WRL::ComPtr<IWICBitmapDecoder> decoder;
        Microsoft::WRL::ComPtr<IWICBitmapFrameDecode> frame;
        Microsoft::WRL::ComPtr<IWICFormatConverter> converter;
        if (FAILED(wic->CreateDecoderFromFilename(wpath.c_str(), nullptr, GENERIC_READ,
                                                  WICDecodeMetadataCacheOnDemand, &decoder)) ||
            !decoder || FAILED(decoder->GetFrame(0u, &frame)) || !frame) {
            out_error = "could not decode PNG file";
            return false;
        }
        UINT w = 0u;
        UINT h = 0u;
        if (FAILED(frame->GetSize(&w, &h)) || w == 0u || h == 0u || w > 8192u || h > 8192u) {
            out_error = "PNG dimensions invalid";
            return false;
        }
        if (FAILED(wic->CreateFormatConverter(&converter)) || !converter ||
            FAILED(converter->Initialize(frame.Get(), GUID_WICPixelFormat32bppRGBA,
                                         WICBitmapDitherTypeNone, nullptr, 0.0,
                                         WICBitmapPaletteTypeCustom))) {
            out_error = "PNG format conversion failed";
            return false;
        }
        const uint64_t total = static_cast<uint64_t>(w) * static_cast<uint64_t>(h) * 4ull;
        if (total == 0u || total > kParityMaxSwapBytes) {
            out_error = "PNG image exceeds texture swap size cap";
            return false;
        }
        out_rgba.resize(static_cast<size_t>(total));
        if (FAILED(converter->CopyPixels(nullptr, w * 4u, static_cast<UINT>(total), out_rgba.data()))) {
            out_rgba.clear();
            out_error = "PNG pixel readback failed";
            return false;
        }
        out_w = w;
        out_h = h;
        return true;
    } catch (...) {
        out_rgba.clear();
        out_error = "out of memory decoding PNG";
        return false;
    }
#endif
}

struct ParityStockTtpfEntry {
    uint64_t offset = 0u;
    uint32_t stored_size = 0u;
    uint32_t size = 0u;
    uint32_t flags = 0u;
};

// Reads stock TTPF (RDS5/ETPF) directory from disk and locates a 64-bit texture key.
// Also recognizes linear raw-RGBA test pools (record flags == 0x52415731 "RAW1")
// used in offline verification tests.
bool parity_find_ttpf_key(const std::filesystem::path& store_path, uint64_t key,
                          ParityStockTtpfEntry& out_entry, std::string& out_error) noexcept
{
    out_entry = {};
    out_error.clear();
    try {
        std::ifstream f(store_path, std::ios::binary | std::ios::ate);
        if (!f.is_open()) {
            out_error = "texture store file not found";
            return false;
        }
        const std::streamoff fsize = f.tellg();
        if (fsize < 64 || fsize > (1ll << 34)) {
            out_error = "texture store file size invalid";
            return false;
        }
        uint8_t hdr[64]{};
        if (!f.seekg(0).read(reinterpret_cast<char*>(hdr), 64)) {
            out_error = "could not read texture store header";
            return false;
        }
        if (std::memcmp(hdr, "RDS5", 4u) != 0) {
            out_error = "texture store does not have RDS5 header";
            return false;
        }
        uint64_t etpf_off = 0u;
        uint32_t count = 0u;
        // Scan tail / header for ETPF directory block.
        if (std::memcmp(hdr + 16, "ETPF", 4u) == 0) {
            etpf_off = 16u;
        } else {
            uint64_t chunk_end = 0u;
            std::memcpy(&chunk_end, hdr + 8, sizeof(chunk_end));
            if (chunk_end > 0u && chunk_end + 16u <= static_cast<uint64_t>(fsize)) {
                char magic[4]{};
                if (f.seekg(static_cast<std::streamoff>(chunk_end)).read(magic, 4) &&
                    std::memcmp(magic, "ETPF", 4u) == 0) {
                    etpf_off = chunk_end;
                }
            }
        }
        if (etpf_off == 0u) {
            out_error = "ETPF directory not found in store";
            return false;
        }
        uint8_t etpf_hdr[16]{};
        if (!f.seekg(static_cast<std::streamoff>(etpf_off)).read(reinterpret_cast<char*>(etpf_hdr), 16)) {
            out_error = "could not read ETPF header";
            return false;
        }
        std::memcpy(&count, etpf_hdr + 4, sizeof(count));
        if (count == 0u || count > 262144u) {
            out_error = "ETPF entry count invalid";
            return false;
        }
        const uint64_t records_off = etpf_off + 16u;
        const uint64_t records_bytes = static_cast<uint64_t>(count) * 16ull;
        const uint64_t keys_off = records_off + records_bytes;
        const uint64_t keys_bytes = static_cast<uint64_t>(count) * 8ull;
        if (keys_off + keys_bytes > static_cast<uint64_t>(fsize)) {
            out_error = "ETPF tables extend past store EOF";
            return false;
        }
        std::vector<uint64_t> keys(count);
        if (!f.seekg(static_cast<std::streamoff>(keys_off))
                 .read(reinterpret_cast<char*>(keys.data()), static_cast<std::streamsize>(keys_bytes))) {
            out_error = "could not read ETPF keys";
            return false;
        }
        size_t found_idx = count;
        for (size_t i = 0u; i < keys.size(); ++i) {
            if (keys[i] == key) {
                found_idx = i;
                break;
            }
        }
        if (found_idx == count) {
            out_error = "texture key not found in store";
            return false;
        }
        uint8_t rec[16]{};
        if (!f.seekg(static_cast<std::streamoff>(records_off + static_cast<uint64_t>(found_idx) * 16ull))
                 .read(reinterpret_cast<char*>(rec), 16)) {
            out_error = "could not read ETPF record";
            return false;
        }
        uint32_t rec_flags = 0u;
        uint32_t rec_stored = 0u;
        uint32_t rec_size = 0u;
        uint32_t rec_page_or_off = 0u;
        std::memcpy(&rec_flags, rec + 0, 4u);
        std::memcpy(&rec_stored, rec + 4, 4u);
        std::memcpy(&rec_page_or_off, rec + 8, 4u);
        std::memcpy(&rec_size, rec + 12, 4u);
        out_entry.flags = rec_flags;
        if (rec_flags == 0x52415731u) { // "RAW1" uncompressed linear test record
            out_entry.offset = static_cast<uint64_t>(rec_page_or_off);
            out_entry.stored_size = rec_stored;
            out_entry.size = rec_size;
            return true;
        }
        out_error = "store texture requires pre-tiled Scarlett BC blocks (use textureSwapAdd or cached pieces)";
        return false;
    } catch (...) {
        out_error = "failed inspecting texture store";
        return false;
    }
}

std::filesystem::path parity_resolve_store_path(const char* store_utf8)
{
    std::wstring wstore;
    if (!store_utf8 || !*store_utf8 || !vh0340_utf8_to_wide(store_utf8, wstore))
        return {};
    std::filesystem::path p(wstore);
    std::error_code ec;
    if (p.is_absolute())
        return std::filesystem::is_regular_file(p, ec) ? p : std::filesystem::path{};
    wchar_t env_game[32768]{};
    const DWORD env_len = GetEnvironmentVariableW(L"VISE_GAME_DIR", env_game, 32768u);
    if (env_len > 0u && env_len < 32768u) {
        const auto cand = std::filesystem::path(env_game) / p;
        if (std::filesystem::is_regular_file(cand, ec) && !ec)
            return cand;
        ec.clear();
    }
    auto& rt = runtime();
    std::filesystem::path self_dir;
    {
        std::scoped_lock lock(rt.mutex);
        self_dir = rt.self_dir;
    }
    const std::filesystem::path roots[] = {
        self_dir,
        self_dir.parent_path(),
        self_dir / L"game",
        self_dir.parent_path() / L"game",
    };
    for (const auto& root : roots) {
        if (root.empty())
            continue;
        const auto cand = root / p;
        if (std::filesystem::is_regular_file(cand, ec) && !ec)
            return cand;
        ec.clear();
    }
    return {};
}

// Lookup clothing item -> category (slotOrTagHash) from live 1.0.2.1 COutfitManager
// or VISE::_WARDROBE_SLOT_OF / optional mock category native.
uint32_t parity_lookup_outfit_category(uint32_t item_hash) noexcept
{
    if (item_hash == 0u)
        return 0u;
    if (nativeExists(kParityOutfitCategoryHash)) {
        vise_native_ctx_v1 call{};
        if (invoke_game_ctx(kParityOutfitCategoryHash, {item_hash}, call) && call.return_count > 0u) {
            const uint32_t cat = static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
            if (cat != 0u)
                return cat;
        }
    }
    if (nativeExists(kParityWardrobeSlotOfHash)) {
        vise_native_ctx_v1 call{};
        if (invoke_game_ctx(kParityWardrobeSlotOfHash, {item_hash}, call) && call.return_count > 0u) {
            const uint32_t slot = static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu);
            if (slot != 0u)
                return slot;
        }
    }
    auto& st = parity_state();
    {
        std::scoped_lock lock(st.catalog_mu);
        if (const auto it = st.outfit_category_cache.find(item_hash);
            it != st.outfit_category_cache.end()) {
            return it->second;
        }
        if (st.outfit_category_loaded)
            return 0u;
    }
    uintptr_t game_base = 0u;
    size_t game_size = 0u;
    if (!parity_is_live_1021(game_base, game_size))
        return 0u;
    // Populate item->slotOrTagHash map once from COutfitManager (0x0AB566B0).
    std::unordered_map<uint32_t, uint32_t> scanned;
    uint32_t cat_count = 0u;
    uintptr_t cat_ptr = 0u;
    if (memRead(reinterpret_cast<const void*>(game_base + kParityOutfitManagerItemCatalogCountRva),
                &cat_count, sizeof(cat_count)) &&
        memRead(reinterpret_cast<const void*>(game_base + kParityOutfitManagerItemCatalogsRva),
                &cat_ptr, sizeof(cat_ptr)) &&
        cat_count > 0u && cat_count <= 2u && cat_ptr >= 0x10000u) {
        struct RawOutfitCatalog {
            uintptr_t vtable;
            uint32_t capacity;
            uint32_t count;
            uintptr_t dense_array;
            uint32_t swiss_groups_n;
            uint32_t pad0;
            uintptr_t swiss_groups;
            uint8_t is_ready;
            uint8_t pad1[7];
        };
        static_assert(sizeof(RawOutfitCatalog) == 0x30u);
        for (uint32_t body = 0u; body < cat_count; ++body) {
            RawOutfitCatalog cat{};
            if (!memRead(reinterpret_cast<const void*>(cat_ptr + static_cast<uintptr_t>(body) * 0x30u),
                         &cat, sizeof(cat)) ||
                cat.is_ready != 1u || cat.dense_array < 0x10000u ||
                cat.swiss_groups < 0x10000u || cat.swiss_groups_n == 0u ||
                cat.swiss_groups_n > 8192u || cat.count > 65536u) {
                continue;
            }
            for (uint32_t g = 0u; g < cat.swiss_groups_n; ++g) {
                uint8_t grp[0xD0u]{};
                if (!memRead(reinterpret_cast<const void*>(cat.swiss_groups + static_cast<uintptr_t>(g) * 0xD0u),
                             grp, sizeof(grp))) {
                    break;
                }
                for (uint32_t s = 0u; s < 16u; ++s) {
                    if (grp[s] >= 0x80u)
                        continue;
                    uint32_t h = 0u;
                    uint32_t dense_idx = 0u;
                    std::memcpy(&h, grp + 0x10u + s * 12u, 4u);
                    std::memcpy(&dense_idx, grp + 0x10u + s * 12u + 4u, 4u);
                    if (h == 0u || dense_idx >= cat.count)
                        continue;
                    uint32_t slot_hash = 0u;
                    if (memRead(reinterpret_cast<const void*>(
                                    cat.dense_array + static_cast<uintptr_t>(dense_idx) * 0x58u + 0x18u),
                                &slot_hash, sizeof(slot_hash)) &&
                        slot_hash != 0u) {
                        scanned.try_emplace(h, slot_hash);
                    }
                }
            }
        }
    }
    std::scoped_lock lock(st.catalog_mu);
    st.outfit_category_cache = std::move(scanned);
    st.outfit_category_loaded = true;
    const auto it = st.outfit_category_cache.find(item_hash);
    return it != st.outfit_category_cache.end() ? it->second : 0u;
}

bool parity_check_ped_exists(Ped ped) noexcept
{
    if (!ped.valid())
        return false;
    if (nativeExists(vise::natives::ENTITY::DOES_ENTITY_EXIST) &&
        !invoke_bool(vise::natives::ENTITY::DOES_ENTITY_EXIST, {ped.a, ped.b})) {
        return false;
    }
    if (nativeExists(vise::natives::ENTITY::IS_ENTITY_A_PED) &&
        !invoke_bool(vise::natives::ENTITY::IS_ENTITY_A_PED, {ped.a, ped.b})) {
        return false;
    }
    return true;
}

bool parity_check_vehicle_exists(Vehicle veh) noexcept
{
    if (!veh.valid())
        return false;
    if (nativeExists(vise::natives::ENTITY::DOES_ENTITY_EXIST) &&
        !invoke_bool(vise::natives::ENTITY::DOES_ENTITY_EXIST, {veh.a, veh.b})) {
        return false;
    }
    if (nativeExists(vise::natives::ENTITY::IS_ENTITY_A_VEHICLE) &&
        !invoke_bool(vise::natives::ENTITY::IS_ENTITY_A_VEHICLE, {veh.a, veh.b})) {
        return false;
    }
    return true;
}

struct ParityWornEntry {
    uint32_t item = 0u;
    uint32_t variant = 0u;
    uint32_t category = 0u;
};

bool parity_read_ped_worn(Ped ped, std::vector<ParityWornEntry>& out) noexcept
{
    out.clear();
    if (!parity_check_ped_exists(ped))
        return false;
    if (!nativeExists(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION) ||
        !nativeExists(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION) ||
        !nativeExists(kParityOutfitItemNativeHash) ||
        !nativeExists(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION)) {
        return false;
    }
    vise_native_ctx_v1 req{};
    if (!invoke_game_ctx(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION, {}, req) ||
        req.return_count == 0u) {
        return false;
    }
    const uint32_t coll = static_cast<uint32_t>(req.returns[0] & 0xFFFFFFFFu);
    if (coll == 0u || (coll & 0xFFFFu) == 0xFFFFu)
        return false;

    bool copied = false;
    vise_native_ctx_v1 cp{};
    if (invoke_game_ctx(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION, {ped.a, ped.b, coll}, cp) &&
        (cp.return_count == 0u || cp.returns[0] != 0u)) {
        copied = true;
    }
    if (copied) {
        try {
            for (uint32_t i = 0u; i < 256u; ++i) {
                vise_native_ctx_v1 item_call{};
                if (!invoke_game_ctx(kParityOutfitItemNativeHash, {coll, i}, item_call) ||
                    item_call.return_count == 0u) {
                    break;
                }
                const uint64_t packed = item_call.returns[0];
                if (packed == 0u)
                    break;
                const uint32_t item_hash = static_cast<uint32_t>(packed & 0xFFFFFFFFu);
                const uint32_t variant_hash = static_cast<uint32_t>((packed >> 32u) & 0xFFFFFFFFu);
                if (item_hash == 0u)
                    break;
                out.push_back(ParityWornEntry{item_hash, variant_hash,
                                              parity_lookup_outfit_category(item_hash)});
            }
        } catch (...) {
            copied = false;
        }
    }
    (void)invoke_bool(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION, {coll});
    return copied;
}

int parity_weapon_stat_index(const char* stat) noexcept
{
    if (!stat)
        return -1;
    if (std::strcmp(stat, "accuracy_spread") == 0)
        return 0;
    if (std::strcmp(stat, "recoil_accuracy_max") == 0)
        return 1;
    if (std::strcmp(stat, "recoil_error_time") == 0)
        return 2;
    if (std::strcmp(stat, "recoil_recovery_rate") == 0)
        return 3;
    return -1;
}

bool parity_weapon_stat_read(uint32_t weapon, uint32_t stat_idx, float& out_val) noexcept
{
    out_val = 0.0f;
    if (!nativeExists(kParityWeaponStatGetHash))
        return false;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(kParityWeaponStatGetHash, {weapon, stat_idx}, call) ||
        call.return_count < 2u || call.returns[0] == 0u) {
        return false;
    }
    const float v = bits_to_f32(static_cast<uint32_t>(call.returns[1] & 0xFFFFFFFFu));
    if (!std::isfinite(v))
        return false;
    out_val = v;
    return true;
}

bool parity_weapon_stat_write(uint32_t weapon, uint32_t stat_idx, float value) noexcept
{
    if (!nativeExists(kParityWeaponStatSetHash))
        return false;
    return invoke_bool(kParityWeaponStatSetHash, {weapon, stat_idx, f32_to_bits(value)});
}

uint64_t parity_siren_native_hash() noexcept
{
    if (nativeExists(kParityLegacySirenTrafficHash))
        return kParityLegacySirenTrafficHash;
    if (nativeExists(vise::natives::VEHICLE::_SET_VEHICLE_AI_CAN_USE_SIREN))
        return vise::natives::VEHICLE::_SET_VEHICLE_AI_CAN_USE_SIREN;
    return 0u;
}

bool parity_ped_ammo_natives_ready() noexcept
{
    return nativeExists(vise::natives::WEAPON::GET_CURRENT_PED_WEAPON) &&
           nativeExists(vise::natives::WEAPON::_GET_CURRENT_PED_WEAPON_GUID) &&
           nativeExists(vise::natives::WEAPON::GET_MAX_AMMO_IN_CLIP) &&
           nativeExists(vise::natives::WEAPON::GET_AMMO_IN_CLIP_BY_INVENTORY_UID) &&
           nativeExists(vise::natives::WEAPON::GET_PED_AMMO_TYPE_FROM_WEAPON) &&
           nativeExists(vise::natives::WEAPON::GET_PED_AMMO_BY_TYPE);
}

struct ParityPedWeaponAmmo {
    VhAmmo info{};
    uint64_t guid[2]{};
    bool has_guid = false;
    uint32_t ammo_type = 0u;
};

bool parity_collect_ped_ammo(Ped ped, std::vector<ParityPedWeaponAmmo>& out) noexcept
{
    out.clear();
    if (!script_context() || !parity_check_ped_exists(ped) || !parity_ped_ammo_natives_ready())
        return false;
    // Verified 1.0.2.1 attach-point mask 0x60F: {0, 1, 2, 3, 9, 10}.
    static constexpr int kAttachPoints[] = {0, 1, 2, 3, 9, 10};
    try {
        for (int attach : kAttachPoints) {
            uint64_t hash_slot = 0u;
            vise_native_ctx_v1 cur{};
            if (!invoke_game_ctx(vise::natives::WEAPON::GET_CURRENT_PED_WEAPON,
                                 {ped.a, ped.b, reinterpret_cast<uint64_t>(&hash_slot),
                                  static_cast<uint64_t>(attach), 0u},
                                 cur) ||
                (cur.return_count > 0u && cur.returns[0] == 0u)) {
                continue;
            }
            const uint32_t wh = static_cast<uint32_t>(hash_slot & 0xFFFFFFFFu);
            if (wh == 0u || wh == kParityWeaponUnarmed)
                continue;
            if (std::ranges::any_of(out, [wh](const ParityPedWeaponAmmo& r) { return r.info.weapon == wh; }))
                continue;

            ParityPedWeaponAmmo rec{};
            rec.info.weapon = wh;

            vise_native_ctx_v1 mag_call{};
            if (invoke_game_ctx(vise::natives::WEAPON::GET_MAX_AMMO_IN_CLIP,
                                {ped.a, ped.b, wh, 1u}, mag_call) &&
                mag_call.return_count > 0u) {
                rec.info.magazineSize = static_cast<int32_t>(mag_call.returns[0] & 0xFFFFFFFFu);
            }

            alignas(16) uint64_t guid[2]{};
            vise_native_ctx_v1 guid_call{};
            if (attach == 0 &&
                invoke_game_ctx(vise::natives::WEAPON::_GET_CURRENT_PED_WEAPON_GUID,
                                {ped.a, ped.b, reinterpret_cast<uint64_t>(guid)}, guid_call) &&
                (guid_call.return_count == 0u || guid_call.returns[0] != 0u) &&
                (guid[0] != 0u || guid[1] != 0u)) {
                rec.guid[0] = guid[0];
                rec.guid[1] = guid[1];
                rec.has_guid = true;
            } else if (nativeExists(vise::natives::INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED) &&
                       nativeExists(vise::natives::INVENTORY::_INVENTORY_FIND_GUID_FROM_ITEMID)) {
                vise_native_ctx_v1 inv_call{};
                if (invoke_game_ctx(vise::natives::INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED,
                                    {ped.a, ped.b}, inv_call) &&
                    inv_call.return_count > 0u) {
                    const uint32_t inv_id = static_cast<uint32_t>(inv_call.returns[0] & 0xFFFFFFFFu);
                    vise_native_ctx_v1 fg{};
                    if (invoke_game_ctx(vise::natives::INVENTORY::_INVENTORY_FIND_GUID_FROM_ITEMID,
                                        {inv_id, wh}, fg) &&
                        fg.return_count >= 2u && (fg.returns[0] != 0u || fg.returns[1] != 0u)) {
                        rec.guid[0] = fg.returns[0];
                        rec.guid[1] = fg.returns[1];
                        rec.has_guid = true;
                    }
                }
            }

            if (rec.has_guid) {
                vise_native_ctx_v1 clip_call{};
                if (invoke_game_ctx(vise::natives::WEAPON::GET_AMMO_IN_CLIP_BY_INVENTORY_UID,
                                    {ped.a, ped.b, reinterpret_cast<uint64_t>(rec.guid)}, clip_call) &&
                    clip_call.return_count > 0u) {
                    rec.info.rounds = static_cast<int32_t>(clip_call.returns[0] & 0xFFFFFFFFu);
                }
            }

            vise_native_ctx_v1 type_call{};
            if (invoke_game_ctx(vise::natives::WEAPON::GET_PED_AMMO_TYPE_FROM_WEAPON,
                                {ped.a, ped.b, wh}, type_call) &&
                type_call.return_count > 0u) {
                rec.ammo_type = static_cast<uint32_t>(type_call.returns[0] & 0xFFFFFFFFu);
                if (rec.ammo_type != 0u) {
                    vise_native_ctx_v1 res_call{};
                    if (invoke_game_ctx(vise::natives::WEAPON::GET_PED_AMMO_BY_TYPE,
                                        {ped.a, ped.b, rec.ammo_type}, res_call) &&
                        res_call.return_count > 0u) {
                        const int32_t reserve = static_cast<int32_t>(res_call.returns[0] & 0xFFFFFFFFu);
                        rec.info.total = (reserve >= 0) ? (rec.info.rounds + reserve) : rec.info.rounds;
                    }
                }
            }
            if (rec.info.total < rec.info.rounds)
                rec.info.total = rec.info.rounds;
            out.push_back(rec);
        }
        return true;
    } catch (...) {
        return false;
    }
}

bool parity_is_valid_catalog_kind(const char* kind) noexcept
{
    if (!kind)
        return false;
    static constexpr const char* kKinds[] = {
        "weapon", "vehicle", "ped", "clothing", "kit", "part", "paint", "shopitem",
    };
    for (const char* k : kKinds) {
        if (std::strcmp(kind, k) == 0)
            return true;
    }
    return false;
}

// Live 1.0.2.1 fallback catalog synthesis when no vicerpf cache JSON exists on disk.
bool parity_build_live_catalog_json(std::string_view kind, std::string& out_json) noexcept
{
    out_json.clear();
    uintptr_t game_base = 0u;
    size_t game_size = 0u;
    if (!parity_is_live_1021(game_base, game_size))
        return false;
    try {
        if (kind == "vehicle" || kind == "ped") {
            const uint8_t want_type = (kind == "vehicle") ? 5u : 6u;
            uintptr_t slot_arr = 0u;
            uint32_t slot_stride = 0u;
            uint32_t max_slots = 0u;
            uintptr_t bitmap = 0u;
            if (!memRead(reinterpret_cast<const void*>(game_base + kParityModelSlotArrayRva), &slot_arr, sizeof(slot_arr)) ||
                !memRead(reinterpret_cast<const void*>(game_base + kParityModelSlotStrideRva), &slot_stride, sizeof(slot_stride)) ||
                !memRead(reinterpret_cast<const void*>(game_base + kParityModelMaxSlotsRva), &max_slots, sizeof(max_slots)) ||
                !memRead(reinterpret_cast<const void*>(game_base + kParityModelOccupiedBitmapRva), &bitmap, sizeof(bitmap)) ||
                slot_arr < 0x10000u || bitmap < 0x10000u || slot_stride < sizeof(uintptr_t) ||
                slot_stride > 256u || max_slots == 0u || max_slots > 262144u) {
                return false;
            }
            const size_t bmp_bytes = (static_cast<size_t>(max_slots) + 7u) / 8u;
            std::vector<uint8_t> bmp(bmp_bytes);
            if (!memRead(reinterpret_cast<const void*>(bitmap), bmp.data(), bmp.size()))
                return false;
            out_json = "[";
            bool first = true;
            for (uint32_t idx = 0u; idx < max_slots; ++idx) {
                if ((bmp[idx >> 3u] & (1u << (idx & 7u))) == 0u)
                    continue;
                uintptr_t info = 0u;
                if (!memRead(reinterpret_cast<const void*>(slot_arr + static_cast<uintptr_t>(idx) * slot_stride),
                             &info, sizeof(info)) ||
                    info < 0x10000u) {
                    continue;
                }
                uint8_t mi_type = 0u;
                uint64_t key64 = 0u;
                if (!memRead(reinterpret_cast<const void*>(info + 0x99u), &mi_type, 1u) ||
                    (mi_type & 7u) != want_type ||
                    !memRead(reinterpret_cast<const void*>(info + 0x60u), &key64, sizeof(key64)) ||
                    key64 == 0u) {
                    continue;
                }
                char row[160]{};
                std::snprintf(row, sizeof(row),
                              "%s{\"kind\":\"%s\",\"key\":\"%016llx\",\"id\":\"\",\"label\":\"\",\"name\":\"\"}",
                              first ? "" : ",", std::string(kind).c_str(),
                              static_cast<unsigned long long>(key64));
                out_json += row;
                first = false;
            }
            out_json += "]";
            return !first;
        }
        return false;
    } catch (...) {
        out_json.clear();
        return false;
    }
}

std::filesystem::path parity_vicehook_ini_path()
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return rt.self_dir / L"ViceHook.ini";
}

int parity_load_updates_answer_locked(ParityState& st) noexcept
{
    if (st.updates_answer_cached != -2)
        return st.updates_answer_cached;
    try {
        const auto ini = parity_vicehook_ini_path();
        wchar_t val[32]{};
        const DWORD n = GetPrivateProfileStringW(L"updates", L"check", L"", val, 32u, ini.c_str());
        if (n == 0u) {
            st.updates_answer_cached = -1;
        } else {
            const int parsed = _wtoi(val);
            st.updates_answer_cached = (parsed != 0) ? 1 : 0;
        }
    } catch (...) {
        st.updates_answer_cached = -1;
    }
    return st.updates_answer_cached;
}

uint64_t parity_ped_outfit_signature(Ped ped) noexcept
{
    uint64_t sig = 0xCBF29CE484222325ull;
    const auto mix = [&](uint32_t v) {
        sig ^= static_cast<uint64_t>(v);
        sig *= 0x100000001B3ull;
    };
    if (nativeExists(vise::natives::PED::_GET_EQUIPPED_OUTFIT_FOR_PED)) {
        vise_native_ctx_v1 eq{};
        if (invoke_game_ctx(vise::natives::PED::_GET_EQUIPPED_OUTFIT_FOR_PED, {ped.a, ped.b}, eq) &&
            eq.return_count > 0u) {
            mix(static_cast<uint32_t>(eq.returns[0] & 0xFFFFFFFFu));
        }
    }
    std::vector<ParityWornEntry> worn;
    if (parity_read_ped_worn(ped, worn)) {
        mix(static_cast<uint32_t>(worn.size()));
        for (const auto& w : worn) {
            mix(w.item);
            mix(w.variant);
        }
    }
    return sig;
}

void vh_parity_note_outfit_applied(Ped ped) noexcept
{
    if (!ped.valid())
        return;
    try {
        auto& st = parity_state();
        std::scoped_lock lock(st.dressed_mu);
        st.outfit_apply_suppress_until[ParityEntityKey{ped.a, ped.b}] =
            GetTickCount64() + kParityOutfitSuppressMs;
    } catch (...) {
    }
}

void vh_parity_on_layer_freed(int layer) noexcept
{
    if (layer <= 0)
        return;
    // layerFree already released the overlay if this was the visible layer.
    auto& st = parity_state();
    std::scoped_lock lock(st.card_mu);
    for (auto& card : st.hud_cards) {
        if (card.layer == layer) {
            card.layer = 0;
            card.layer_shown = false;
        }
    }
    if (st.active_card_phone_layer == layer)
        st.active_card_phone_layer = 0;
}

int parity_card_status(int id) noexcept
{
    if (!nativeExists(vise::natives::HUD::_GET_MESSAGE_REQUEST_STATUS))
        return -1;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::HUD::_GET_MESSAGE_REQUEST_STATUS,
                         {12u, static_cast<uint32_t>(id)}, call) ||
        call.return_count == 0u) {
        return -1;
    }
    return static_cast<int>(static_cast<int32_t>(call.returns[0] & 0xFFFFFFFFu));
}

// The host runs bridge_tick on the script thread, outside any plugin fiber.
void vh_parity_tick() noexcept
{
    auto& st = parity_state();

    // 1. Drain deferred unload cleanups on the script thread.
    {
        std::vector<std::pair<uint64_t, uint64_t>> siren_offs;
        {
            std::scoped_lock lock(st.siren_mu);
            siren_offs.swap(st.pending_siren_offs);
        }
        const uint64_t siren_hash = siren_offs.empty() ? 0u : parity_siren_native_hash();
        if (siren_hash != 0u) {
            for (const auto& [va, vb] : siren_offs)
                (void)invoke_bool(siren_hash, {va, vb, 0u});
        }

        std::vector<std::pair<ParityWeaponStatKey, float>> stat_restores;
        {
            std::scoped_lock lock(st.weapon_stat_mu);
            stat_restores.swap(st.pending_weapon_stat_restores);
        }
        for (const auto& [k, orig] : stat_restores)
            (void)parity_weapon_stat_write(k.weapon, k.stat_idx, orig);

        std::vector<uint32_t> award_removes;
        {
            std::scoped_lock lock(st.award_mu);
            award_removes.swap(st.pending_award_removes);
        }
        if (!award_removes.empty() && nativeExists(kParityAwardRemoveHash)) {
            for (uint32_t k : award_removes)
                (void)invoke_bool(kParityAwardRemoveHash, {k});
        }
    }

    // 2. HUD text card phone-open watcher (phone_card event + layer handoff).
    bool has_cards = false;
    {
        std::scoped_lock lock(st.card_mu);
        has_cards = !st.hud_cards.empty();
    }
    if (has_cards) {
        const bool open_now = phoneScreenOpen() != FALSE;
        const uint64_t now_ms = GetTickCount64();
        int opened_card_id = 0;
        int show_layer = 0;
        int hide_layer = 0;
        HMODULE card_owner = nullptr;
        {
            std::scoped_lock lock(st.card_mu);
            const bool was_open = st.phone_was_open;
            st.phone_was_open = open_now;
            if (!was_open && open_now) {
                for (auto it = st.hud_cards.rbegin(); it != st.hud_cards.rend(); ++it) {
                    if (it->cleared || it->expires_ms <= now_ms)
                        continue;
                    if (parity_card_status(it->id) == 6)
                        continue;
                    it->opened = true;
                    opened_card_id = it->id;
                    if (it->layer > 0) {
                        it->layer_shown = true;
                        st.active_card_phone_layer = it->layer;
                        show_layer = it->layer;
                        card_owner = it->owner;
                    }
                    break;
                }
            } else if (was_open && !open_now && st.active_card_phone_layer > 0) {
                hide_layer = std::exchange(st.active_card_phone_layer, 0);
                for (auto& card : st.hud_cards) {
                    if (card.layer_shown)
                        card_owner = card.owner;
                    card.layer_shown = false;
                }
            }
        }
        if (show_layer > 0)
            (void)phone_screen_show(show_layer, card_owner);
        if (hide_layer)
            (void)phone_screen_show(0, card_owner, hide_layer);
        if (opened_card_id > 0) {
            char payload[64]{};
            std::snprintf(payload, sizeof(payload), "{\"id\":%d}", opened_card_id);
            eventEmit("phone_card", payload);
        }
    }

    // 3. pedsDressed per-frame watcher.
    bool watching = false;
    {
        std::scoped_lock lock(st.dressed_mu);
        watching = st.dressed_watching;
    }
    if (watching) {
        std::array<Entity, kParityMaxDressedPeds> peds{};
        const int total = world_snapshot(VH_WORLD_PEDS, peds.data(), static_cast<int>(peds.size()));
        if (total >= 0) {
            const int count = std::min(total, static_cast<int>(peds.size()));
            const uint64_t now_ms = GetTickCount64();
            std::vector<Ped> dressed_now;
            try {
                std::unordered_map<ParityEntityKey, uint64_t, ParityEntityKeyHash> next_sigs;
                next_sigs.reserve(static_cast<size_t>(count));
                for (int i = 0; i < count; ++i) {
                    if (!peds[static_cast<size_t>(i)].valid())
                        continue;
                    const ParityEntityKey key{peds[static_cast<size_t>(i)].a, peds[static_cast<size_t>(i)].b};
                    next_sigs.emplace(key, parity_ped_outfit_signature(peds[static_cast<size_t>(i)]));
                }
                {
                    std::scoped_lock lock(st.dressed_mu);
                    std::erase_if(st.outfit_apply_suppress_until,
                                  [now_ms](const auto& kv) { return kv.second <= now_ms; });
                    for (const auto& [key, sig] : next_sigs) {
                        const auto prev_it = st.ped_outfit_sigs.find(key);
                        const bool changed = (prev_it == st.ped_outfit_sigs.end() || prev_it->second != sig);
                        if (!changed)
                            continue;
                        const auto sup_it = st.outfit_apply_suppress_until.find(key);
                        if (sup_it != st.outfit_apply_suppress_until.end() && sup_it->second > now_ms)
                            continue;
                        dressed_now.push_back(Ped{key.a, key.b});
                    }
                    st.ped_outfit_sigs = std::move(next_sigs);
                    st.last_frame_dressed = dressed_now;
                }
                if (!dressed_now.empty()) {
                    char payload[64]{};
                    std::snprintf(payload, sizeof(payload), "{\"count\":%zu}", dressed_now.size());
                    eventEmit("ped_dressed", payload);
                }
            } catch (...) {
            }
        }
    }
}

void vh_parity_cleanup(HMODULE owner) noexcept
{
    auto& st = parity_state();
    const bool on_script = script_context();

    // 1. Siren traffic turn-off on unload/reload.
    try {
        std::vector<std::pair<uint64_t, uint64_t>> to_off;
        {
            std::scoped_lock lock(st.siren_mu);
            std::erase_if(st.siren_vehicles, [&](const ParitySirenRec& r) {
                if (!owner || r.owner == owner) {
                    to_off.emplace_back(r.a, r.b);
                    return true;
                }
                return false;
            });
            if (!owner)
                st.pending_siren_offs.clear();
        }
        const uint64_t siren_hash = parity_siren_native_hash();
        if (on_script && siren_hash != 0u) {
            for (const auto& [va, vb] : to_off)
                (void)invoke_bool(siren_hash, {va, vb, 0u});
        } else if (owner && !to_off.empty()) {
            std::scoped_lock lock(st.siren_mu);
            st.pending_siren_offs.insert(st.pending_siren_offs.end(), to_off.begin(), to_off.end());
        }
    } catch (...) {
    }

    // 2. Restore modified weapon stats owned by this plugin.
    try {
        std::vector<std::pair<ParityWeaponStatKey, float>> to_restore;
        {
            std::scoped_lock lock(st.weapon_stat_mu);
            std::erase_if(st.weapon_stat_backups, [&](const ParityWeaponStatBackup& b) {
                if (!owner || b.owner == owner) {
                    to_restore.emplace_back(b.key, b.original);
                    return true;
                }
                return false;
            });
            if (!owner)
                st.pending_weapon_stat_restores.clear();
        }
        if (on_script) {
            for (const auto& [k, orig] : to_restore)
                (void)parity_weapon_stat_write(k.weapon, k.stat_idx, orig);
        } else if (owner && !to_restore.empty()) {
            std::scoped_lock lock(st.weapon_stat_mu);
            st.pending_weapon_stat_restores.insert(st.pending_weapon_stat_restores.end(),
                                                   to_restore.begin(), to_restore.end());
        }
    } catch (...) {
    }

    // 3. Remove awards added by this plugin.
    try {
        std::vector<uint32_t> drop_awards;
        {
            std::scoped_lock lock(st.award_mu);
            for (auto it = st.added_awards.begin(); it != st.added_awards.end();) {
                if (!owner || it->second == owner) {
                    drop_awards.push_back(it->first);
                    it = st.added_awards.erase(it);
                } else {
                    ++it;
                }
            }
            if (!owner)
                st.pending_award_removes.clear();
        }
        if (on_script && nativeExists(kParityAwardRemoveHash)) {
            for (uint32_t k : drop_awards)
                (void)invoke_bool(kParityAwardRemoveHash, {k});
        } else if (owner && !drop_awards.empty()) {
            std::scoped_lock lock(st.award_mu);
            st.pending_award_removes.insert(st.pending_award_removes.end(),
                                            drop_awards.begin(), drop_awards.end());
        }
    } catch (...) {
    }

    // 4. Remove DirectStorage texture swaps owned by this plugin (quarantine byte buffers).
    try {
        std::scoped_lock lock(st.tex_mu);
        std::erase_if(st.swaps, [&](const std::shared_ptr<ParitySwapGroup>& grp) {
            if (!owner || grp->owner == owner) {
                for (const auto& piece : grp->pieces) {
                    if (piece.bytes)
                        st.swap_quarantine.push_back(piece.bytes);
                }
                return true;
            }
            return false;
        });
    } catch (...) {
    }

    // 5. Clear HUD text cards owned by this plugin.
    try {
        std::vector<int> cards_to_clear;
        {
            std::scoped_lock lock(st.card_mu);
            for (auto& card : st.hud_cards) {
                if (!owner || card.owner == owner) {
                    if (!card.cleared) {
                        cards_to_clear.push_back(card.id);
                        card.cleared = true;
                    }
                    if (card.layer_shown) {
                        card.layer_shown = false;
                        st.active_card_phone_layer = 0;
                    }
                }
            }
            if (!owner) {
                st.hud_cards.clear();
                st.phone_was_open = false;
                st.active_card_phone_layer = 0;
            }
        }
        if (on_script) {
            for (int id : cards_to_clear)
                (void)invoke_bool(vise::natives::HUD::_CLEAR_MESSAGE_REQUEST, {12u, static_cast<uint32_t>(id)});
        }
    } catch (...) {
    }
}

void vh_parity_shutdown() noexcept
{
    vh_parity_cleanup(nullptr);
    auto& st = parity_state();
    {
        std::scoped_lock lock(st.tex_mu);
        parity_remove_ds_hooks_locked(st);
        st.open_pools.clear();
        st.swaps.clear();
        st.swap_quarantine.clear();
        st.next_swap_id = 1;
    }
    {
        std::scoped_lock lock(st.catalog_mu);
        st.last_catalog_error.clear();
        st.last_thumb_error.clear();
        st.cached_part_values_loaded = false;
        st.cached_part_values_build = 0u;
        st.part_values.clear();
        st.outfit_category_cache.clear();
        st.outfit_category_loaded = false;
    }
    {
        std::scoped_lock lock(st.updates_mu);
        st.updates_answer_cached = -2;
        st.updates_status = 0;
        st.updates_requests = 0;
        st.updates_last_pass_ms = 0u;
        st.updates_entries.clear();
    }
    {
        std::scoped_lock lock(st.dressed_mu);
        st.dressed_watching = false;
        st.ped_outfit_sigs.clear();
        st.outfit_apply_suppress_until.clear();
        st.last_frame_dressed.clear();
    }
    {
        std::scoped_lock lock(st.call_mu);
        st.last_call = {};
        st.has_last_call = false;
    }
    st.logged_ped_body_missing.store(false, std::memory_order_relaxed);
    st.logged_phone_contacts_missing.store(false, std::memory_order_relaxed);
    st.logged_award_add_missing.store(false, std::memory_order_relaxed);
}

int vh_parity_feature(const char* name) noexcept
{
    if (!name || !*name)
        return -1;
    if (!std::strcmp(name, "drawBlur") ||
        !std::strcmp(name, "catalogGet") || !std::strcmp(name, "catalogGetError") ||
        !std::strcmp(name, "vehiclePartValue") ||
        !std::strcmp(name, "thumbGet") || !std::strcmp(name, "thumbGetError") ||
        !std::strcmp(name, "updatesState") || !std::strcmp(name, "updatesAnswer") ||
        !std::strcmp(name, "updatesCheck") || !std::strcmp(name, "updatesStatus") ||
        !std::strcmp(name, "updatesList")) {
        return 1;
    }
    if (!std::strcmp(name, "textureSwapAdd") || !std::strcmp(name, "textureSwapRemove") ||
        !std::strcmp(name, "textureReplace") || !std::strcmp(name, "textureSwapReads")) {
#ifdef VISE_VH_PENGVIN
        return 0;
#else
        uintptr_t base = 0u;
        size_t sz = 0u;
        return (!is_live_game_session() || parity_is_live_1021(base, sz)) ? 1 : 0;
#endif
    }
    if (!std::strcmp(name, "vehicleSirenTraffic")) {
        return parity_siren_native_hash() != 0u ? 1 : 0;
    }
    if (!std::strcmp(name, "weaponStatGet") || !std::strcmp(name, "weaponStatSet") ||
        !std::strcmp(name, "weaponStatClear")) {
        return nativeExists(kParityWeaponStatGetHash) && nativeExists(kParityWeaponStatSetHash) ? 1 : 0;
    }
    if (!std::strcmp(name, "pedAmmo")) {
        return parity_ped_ammo_natives_ready() ? 1 : 0;
    }
    if (!std::strcmp(name, "pedAmmoSet")) {
        return parity_ped_ammo_natives_ready() &&
                       nativeExists(vise::natives::WEAPON::SET_AMMO_IN_CLIP) &&
                       nativeExists(vise::natives::WEAPON::SET_PED_AMMO_BY_TYPE)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "awardHas")) {
        return nativeExists(vise::natives::ITEMDATABASE::_ITEMDATABASE_IS_AWARD_VALID) ||
                       nativeExists(vise::natives::ITEMDATABASE::ITEMDATABASE_IS_BUYABLE_AWARD_VALID)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "awardAdd") || !std::strcmp(name, "awardRemove")) {
        return nativeExists(kParityAwardAddHash) && nativeExists(kParityAwardRemoveHash) ? 1 : 0;
    }
    if (!std::strcmp(name, "vehicleWheels")) {
        return nativeExists(vise::natives::VEHICLE::_GET_VEHICLE_WHEEL_COUNT) ||
                       nativeExists(kParityWheelInfoHash)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pedsDressed")) {
        return nativeExists(vise::core::pool_snapshot_hash) &&
                       nativeExists(vise::core::pool_snapshot_at_hash) &&
                       (nativeExists(vise::natives::PED::_GET_EQUIPPED_OUTFIT_FOR_PED) ||
                        nativeExists(kParityOutfitItemNativeHash))
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pedWorn") || !std::strcmp(name, "pedWornKeys")) {
        return nativeExists(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION) &&
                       nativeExists(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION) &&
                       nativeExists(kParityOutfitItemNativeHash) &&
                       nativeExists(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pedWornRemove") || !std::strcmp(name, "pedWornRemoveCategories")) {
        return nativeExists(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION) &&
                       nativeExists(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION) &&
                       nativeExists(kParityOutfitItemNativeHash) &&
                       nativeExists(vise::natives::PED::_REMOVE_OUTFIT_KIT_FROM_PED)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pedWornEquip")) {
        return nativeExists(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION) &&
                       nativeExists(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION) &&
                       nativeExists(vise::natives::MISC::_INSERT_OUTFIT_COLLECTION_ITEM) &&
                       (nativeExists(kParityOutfitLoadNativeHash) ||
                        nativeExists(vise::natives::MISC::_FORCE_APPLY_OUTFIT_FROM_COLLECTION_TO_PED))
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pedBody")) {
        return nativeExists(kParityPedBodyCountHash) && nativeExists(kParityPedBodyAtHash) ? 1 : 0;
    }
    if (!std::strcmp(name, "pedBodySet")) {
        return nativeExists(kParityPedBodyGetHash) && nativeExists(kParityPedBodySetHash) ? 1 : 0;
    }
    if (!std::strcmp(name, "hudTextCard") || !std::strcmp(name, "hudTextCardStatus") ||
        !std::strcmp(name, "hudTextCardOpened") || !std::strcmp(name, "hudTextCardClear")) {
        vise_gameui_api_v1 api{};
        return ui_api(api) && api.available && VH_UI_HAS(api, hud_show) ? 1 : 0;
    }
    if (!std::strcmp(name, "phoneContacts")) {
        return nativeExists(kParityPhoneContactCountHash) && nativeExists(kParityPhoneContactAtHash) ? 1 : 0;
    }
    if (!std::strcmp(name, "phoneSims")) {
        return nativeExists(kParityPhoneSimCountHash) && nativeExists(kParityPhoneSimAtHash) ? 1 : 0;
    }
    if (!std::strcmp(name, "phoneSimThreads")) {
        return nativeExists(kParityPhoneSimThreadCountHash) && nativeExists(kParityPhoneSimThreadAtHash) ? 1 : 0;
    }
    if (!std::strcmp(name, "outfitSave")) {
        return nativeExists(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION) &&
                       nativeExists(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "outfitApply")) {
        return nativeExists(kParityOutfitLoadNativeHash) ||
                       nativeExists(vise::natives::MISC::_FORCE_APPLY_OUTFIT_FROM_COLLECTION_TO_PED)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "outfitRelease")) {
        return nativeExists(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION) ? 1 : 0;
    }
    if (!std::strcmp(name, "phoneCall")) {
        vise_gameui_api_v1 api{};
        return ui_api(api) && api.available && VH_UI_HAS(api, phone_call_state) ? 1 : 0;
    }
    return -2;
}

} // namespace

// ---- 1. Overlay blur (0.21.0) ----------------------------------------------

VH_API void drawBlur(float x, float y, float w, float h, float strength, uint32_t tint)
{
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        !std::isfinite(strength) || w <= 0.0f || h <= 0.0f || strength < 0.0f) {
        return;
    }
    // Per ViceHook spec: in overlay rendering mode (without in-frame backbuffer blur),
    // only the tint rectangle renders over the region, and alpha 0 draws nothing.
    if ((tint & 0xFFu) == 0u)
        return;
    drawRect(x, y, w, h, tint);
}

// ---- 2. Game catalogs, part values & thumbs (0.21.0 - 0.22.0) --------------

VH_API int catalogGet(const char* kind, char* out, int cap)
{
    if (cap < 0 || (cap > 0 && !out))
        return -1;
    if (out && cap > 0)
        out[0] = '\0';
    if (!parity_is_valid_catalog_kind(kind))
        return -1;

    const uint32_t build = getGameVersion();
    const auto resolve_label = [](uint32_t label_hash) -> std::string {
        char buf[512]{};
        const int n = textLabelGet(label_hash, buf, static_cast<int>(sizeof(buf)));
        return (n > 0) ? std::string(buf) : std::string{};
    };

    std::string json;
    std::string err;
    bool ok = vise::compat::read_cached_catalog_json(build ? build : kStoryBuild, kind, resolve_label, json, err);
    if (!ok) {
        ok = parity_build_live_catalog_json(kind, json);
    }
    auto& st = parity_state();
    if (!ok) {
        std::scoped_lock lock(st.catalog_mu);
        st.last_catalog_error = err.empty() ? "catalog unavailable" : err;
        return -1;
    }
    {
        std::scoped_lock lock(st.catalog_mu);
        st.last_catalog_error.clear();
    }
    const int len = static_cast<int>(json.size());
    if (out && cap >= len + 1) {
        std::memcpy(out, json.data(), static_cast<size_t>(len));
        out[len] = '\0';
    }
    return len;
}

VH_API int catalogGetError(char* out, int cap)
{
    auto& st = parity_state();
    std::scoped_lock lock(st.catalog_mu);
    return copy_text(st.last_catalog_error, out, cap);
}

VH_API BOOL vehiclePartValue(uint32_t part, uint32_t field, float* out)
{
    if (part == 0u || field == 0u || !out)
        return FALSE;
    const uint32_t raw_build = getGameVersion();
    const uint32_t build = raw_build ? raw_build : kStoryBuild;
    auto& st = parity_state();
    std::scoped_lock lock(st.catalog_mu);
    if (!st.cached_part_values_loaded || st.cached_part_values_build != build) {
        st.part_values = vise::compat::read_part_values(build);
        st.cached_part_values_build = build;
        st.cached_part_values_loaded = true;
    }
    const auto pit = st.part_values.find(part);
    if (pit == st.part_values.end())
        return FALSE;
    const auto fit = pit->second.find(field);
    if (fit == pit->second.end() || !std::isfinite(fit->second))
        return FALSE;
    *out = fit->second;
    return TRUE;
}

VH_API int thumbGet(const char* kind, const char* key, int size)
{
    auto& st = parity_state();
    const auto fail_thumb = [&](const char* reason) -> int {
        std::scoped_lock lock(st.catalog_mu);
        st.last_thumb_error = reason;
        return -1;
    };
    if (!kind || (std::strcmp(kind, "vehicle") != 0 && std::strcmp(kind, "weapon") != 0 &&
                  std::strcmp(kind, "ped") != 0)) {
        return fail_thumb("unknown thumb kind (expected vehicle, weapon or ped)");
    }
    if (!parity_is_lower_hex_key(key))
        return fail_thumb("invalid thumb key (expected 8 or 16 lowercase hex digits)");
    if (size < 16 || size > 1024)
        return fail_thumb("thumb size must be 16 to 1024");

    const uint32_t raw_build = getGameVersion();
    const uint32_t build = raw_build ? raw_build : kStoryBuild;
    const std::string png_path = vise::compat::find_cached_thumb_png(build, kind, key, size);
    if (png_path.empty())
        return fail_thumb("thumbnail not cached in %LOCALAPPDATA%\\ViceHook\\cache\\thumbs");
    const int tex = createTexture(png_path.c_str());
    if (tex < 0)
        return fail_thumb("could not load cached thumbnail texture");
    {
        std::scoped_lock lock(st.catalog_mu);
        st.last_thumb_error.clear();
    }
    return tex;
}

VH_API int thumbGetError(char* out, int cap)
{
    auto& st = parity_state();
    std::scoped_lock lock(st.catalog_mu);
    return copy_text(st.last_thumb_error, out, cap);
}

// ---- 3. Vehicle siren traffic & wheels (0.29.2) ----------------------------

VH_API BOOL vehicleSirenTraffic(Vehicle vehicle, BOOL on)
{
    if (!script_context() || !parity_check_vehicle_exists(vehicle))
        return FALSE;
    const uint64_t hash = parity_siren_native_hash();
    if (hash == 0u)
        return FALSE;
    if (!invoke_bool(hash, {vehicle.a, vehicle.b, on != FALSE ? 1u : 0u}))
        return FALSE;

    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = parity_state();
        std::scoped_lock lock(st.siren_mu);
        const auto it = std::ranges::find_if(st.siren_vehicles, [&](const ParitySirenRec& r) {
            return r.a == vehicle.a && r.b == vehicle.b;
        });
        if (on != FALSE) {
            if (it != st.siren_vehicles.end())
                it->owner = owner;
            else
                st.siren_vehicles.push_back(ParitySirenRec{vehicle.a, vehicle.b, owner});
        } else if (it != st.siren_vehicles.end()) {
            st.siren_vehicles.erase(it);
        }
    } catch (...) {
    }
    return TRUE;
}

VH_API int vehicleWheels(Ped vehicle, VhWheel* out, int cap)
{
    if (!script_context() || !parity_check_vehicle_exists(vehicle) || cap < 0 || (cap > 0 && !out))
        return -1;
    int total = 0;
    if (nativeExists(vise::natives::VEHICLE::_GET_VEHICLE_WHEEL_COUNT)) {
        vise_native_ctx_v1 cnt{};
        if (!invoke_game_ctx(vise::natives::VEHICLE::_GET_VEHICLE_WHEEL_COUNT,
                             {vehicle.a, vehicle.b}, cnt) ||
            cnt.return_count == 0u) {
            return 0;
        }
        total = static_cast<int>(static_cast<int32_t>(cnt.returns[0] & 0xFFFFFFFFu));
    } else if (nativeExists(kParityWheelInfoHash)) {
        vise_native_ctx_v1 cnt{};
        if (!invoke_game_ctx(kParityWheelInfoHash, {vehicle.a, vehicle.b, 0xFFFFFFFFu}, cnt) ||
            cnt.return_count == 0u) {
            return 0;
        }
        total = static_cast<int>(static_cast<int32_t>(cnt.returns[0] & 0xFFFFFFFFu));
    } else {
        return 0;
    }
    if (total <= 0)
        return 0;
    if (total > 32)
        total = 32;
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i) {
        VhWheel w{};
        bool filled = false;
        if (nativeExists(kParityWheelInfoHash)) {
            vise_native_ctx_v1 wc{};
            if (invoke_game_ctx(kParityWheelInfoHash,
                                {vehicle.a, vehicle.b, static_cast<uint64_t>(i),
                                 reinterpret_cast<uint64_t>(&w)},
                                wc) &&
                wc.return_count > 0u && wc.returns[0] != 0u) {
                filled = true;
            }
        }
        if (!filled && nativeExists(vise::natives::ANIMSCRIPT::_ANIMSCRIPT_GET_VEHICLE_WHEEL_RADIUS)) {
            vise_native_ctx_v1 rc{};
            if (invoke_game_ctx(vise::natives::ANIMSCRIPT::_ANIMSCRIPT_GET_VEHICLE_WHEEL_RADIUS,
                                {vehicle.a, vehicle.b, static_cast<uint64_t>(i)}, rc) &&
                rc.return_count > 0u) {
                const float r = bits_to_f32(static_cast<uint32_t>(rc.returns[0] & 0xFFFFFFFFu));
                if (std::isfinite(r) && r > 0.0f)
                    w.radius = r;
            }
        }
        out[i] = w;
    }
    return total;
}

// ---- 4. Weapon aim/recoil stats & ped ammo (0.29.2) ------------------------

VH_API BOOL weaponStatGet(uint32_t weapon, const char* stat, float* value)
{
    if (!script_context() || weapon == 0u || !value)
        return FALSE;
    const int idx = parity_weapon_stat_index(stat);
    if (idx < 0)
        return FALSE;
    float cur = 0.0f;
    if (!parity_weapon_stat_read(weapon, static_cast<uint32_t>(idx), cur))
        return FALSE;
    *value = cur;
    return TRUE;
}

VH_API BOOL weaponStatSet(uint32_t weapon, const char* stat, float value)
{
    if (!script_context() || weapon == 0u || !std::isfinite(value) || value < 0.0f || value > 100.0f)
        return FALSE;
    const int idx = parity_weapon_stat_index(stat);
    if (idx < 0)
        return FALSE;
    const uint32_t uidx = static_cast<uint32_t>(idx);
    float before = 0.0f;
    if (!parity_weapon_stat_read(weapon, uidx, before))
        return FALSE;
    if (!parity_weapon_stat_write(weapon, uidx, value))
        return FALSE;
    float after = 0.0f;
    if (!parity_weapon_stat_read(weapon, uidx, after) || std::fabs(after - value) > 1e-3f)
        return FALSE;

    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = parity_state();
        std::scoped_lock lock(st.weapon_stat_mu);
        const ParityWeaponStatKey key{weapon, uidx};
        const auto it = std::ranges::find_if(st.weapon_stat_backups, [&](const ParityWeaponStatBackup& b) {
            return b.key == key;
        });
        if (it == st.weapon_stat_backups.end()) {
            st.weapon_stat_backups.push_back(ParityWeaponStatBackup{key, before, owner});
        } else {
            it->owner = owner;
        }
    } catch (...) {
    }
    return TRUE;
}

VH_API BOOL weaponStatClear(uint32_t weapon, const char* stat)
{
    if (!script_context())
        return FALSE;
    int want_idx = -1;
    if (stat != nullptr) {
        want_idx = parity_weapon_stat_index(stat);
        if (want_idx < 0)
            return FALSE;
    }
    std::vector<std::pair<ParityWeaponStatKey, float>> to_restore;
    try {
        auto& st = parity_state();
        std::scoped_lock lock(st.weapon_stat_mu);
        std::erase_if(st.weapon_stat_backups, [&](const ParityWeaponStatBackup& b) {
            if (weapon != 0u && b.key.weapon != weapon)
                return false;
            if (want_idx >= 0 && b.key.stat_idx != static_cast<uint32_t>(want_idx))
                return false;
            to_restore.emplace_back(b.key, b.original);
            return true;
        });
    } catch (...) {
        return FALSE;
    }
    if (to_restore.empty())
        return FALSE;
    bool any = false;
    for (const auto& [k, orig] : to_restore) {
        if (parity_weapon_stat_write(k.weapon, k.stat_idx, orig))
            any = true;
    }
    return any ? TRUE : FALSE;
}

VH_API int pedAmmo(Ped ped, VhAmmo* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return -1;
    std::vector<ParityPedWeaponAmmo> entries;
    if (!parity_collect_ped_ammo(ped, entries))
        return -1;
    const int total = static_cast<int>(entries.size());
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i)
        out[i] = entries[static_cast<size_t>(i)].info;
    return total;
}

VH_API BOOL pedAmmoSet(Ped ped, uint32_t weapon, int rounds, int total)
{
    if (!script_context() || weapon == 0u || rounds < 0 || total < rounds || total > 100000)
        return FALSE;
    if (!nativeExists(vise::natives::WEAPON::SET_AMMO_IN_CLIP) ||
        !nativeExists(vise::natives::WEAPON::SET_PED_AMMO_BY_TYPE)) {
        return FALSE;
    }
    std::vector<ParityPedWeaponAmmo> entries;
    if (!parity_collect_ped_ammo(ped, entries))
        return FALSE;
    const auto it = std::ranges::find_if(entries, [weapon](const ParityPedWeaponAmmo& r) {
        return r.info.weapon == weapon;
    });
    if (it == entries.end() || !it->has_guid)
        return FALSE;
    const int max_allowed = std::max(it->info.magazineSize, it->info.rounds);
    if (rounds > max_allowed)
        return FALSE;

    if (!invoke_bool(vise::natives::WEAPON::SET_AMMO_IN_CLIP,
                     {ped.a, ped.b, reinterpret_cast<uint64_t>(it->guid),
                      static_cast<uint64_t>(static_cast<uint32_t>(rounds))})) {
        return FALSE;
    }
    if (it->ammo_type != 0u) {
        const int reserve = total - rounds;
        if (!invoke_bool(vise::natives::WEAPON::SET_PED_AMMO_BY_TYPE,
                         {ped.a, ped.b, it->ammo_type,
                          static_cast<uint64_t>(static_cast<uint32_t>(reserve))})) {
            return FALSE;
        }
    }

    // Read back to confirm both values stuck.
    std::vector<ParityPedWeaponAmmo> verify;
    if (!parity_collect_ped_ammo(ped, verify))
        return FALSE;
    const auto vit = std::ranges::find_if(verify, [weapon](const ParityPedWeaponAmmo& r) {
        return r.info.weapon == weapon;
    });
    if (vit == verify.end())
        return FALSE;
    return (vit->info.rounds == rounds && vit->info.total == total) ? TRUE : FALSE;
}

// ---- 5. Awards (0.29.2) ----------------------------------------------------

VH_API BOOL awardHas(uint32_t key)
{
    if (!script_context() || key == 0u)
        return FALSE;
    {
        auto& st = parity_state();
        std::scoped_lock lock(st.award_mu);
        if (st.added_awards.contains(key))
            return TRUE;
    }
    if (nativeExists(vise::natives::ITEMDATABASE::_ITEMDATABASE_IS_AWARD_VALID) &&
        invoke_bool(vise::natives::ITEMDATABASE::_ITEMDATABASE_IS_AWARD_VALID, {key})) {
        return TRUE;
    }
    if (nativeExists(vise::natives::ITEMDATABASE::ITEMDATABASE_IS_BUYABLE_AWARD_VALID) &&
        invoke_bool(vise::natives::ITEMDATABASE::ITEMDATABASE_IS_BUYABLE_AWARD_VALID, {key})) {
        return TRUE;
    }
    return FALSE;
}

VH_API BOOL awardAdd(uint32_t newKey, uint32_t item, uint32_t like)
{
    if (!script_context() || newKey == 0u || item == 0u || like == 0u)
        return FALSE;
    if (awardHas(newKey) != FALSE)
        return FALSE;
    if (!nativeExists(kParityAwardAddHash)) {
        auto& st = parity_state();
        if (!st.logged_award_add_missing.exchange(true, std::memory_order_relaxed))
            log_to_host(VISE_LOG_WARN, "[ViceHook] awardAdd unavailable: award table backend not bound");
        return FALSE;
    }
    if (!invoke_bool(kParityAwardAddHash, {newKey, item, like}))
        return FALSE;
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = parity_state();
        std::scoped_lock lock(st.award_mu);
        st.added_awards[newKey] = owner;
    } catch (...) {
    }
    return TRUE;
}

VH_API BOOL awardRemove(uint32_t key)
{
    if (!script_context() || key == 0u)
        return FALSE;
    {
        auto& st = parity_state();
        std::scoped_lock lock(st.award_mu);
        if (!st.added_awards.contains(key))
            return FALSE;
    }
    if (!nativeExists(kParityAwardRemoveHash) || !invoke_bool(kParityAwardRemoveHash, {key}))
        return FALSE;
    auto& st = parity_state();
    std::scoped_lock lock(st.award_mu);
    st.added_awards.erase(key);
    return TRUE;
}

// ---- 6. Updates API (0.21.0, offline-safe state machine) -------------------

VH_API int updatesState(void)
{
    auto& st = parity_state();
    std::scoped_lock lock(st.updates_mu);
    return parity_load_updates_answer_locked(st);
}

VH_API void updatesAnswer(BOOL yes)
{
    const int val = (yes != FALSE) ? 1 : 0;
    try {
        const auto ini = parity_vicehook_ini_path();
        (void)WritePrivateProfileStringW(L"updates", L"check", val ? L"1" : L"0", ini.c_str());
    } catch (...) {
    }
    auto& st = parity_state();
    std::scoped_lock lock(st.updates_mu);
    st.updates_answer_cached = val;
}

VH_API BOOL updatesCheck(void)
{
    auto& st = parity_state();
    std::scoped_lock lock(st.updates_mu);
    const int answer = parity_load_updates_answer_locked(st);
    if (answer != 1 || st.updates_status == 1)
        return FALSE;
    const uint64_t now_ms = GetTickCount64();
    if (st.updates_last_pass_ms != 0u && now_ms - st.updates_last_pass_ms < kParityUpdatesCooldownMs)
        return FALSE;

    st.updates_status = 1;
    st.updates_last_pass_ms = now_ms;
    st.updates_entries.clear();
    try {
        VhUpdate self_entry{};
        std::snprintf(self_entry.name, sizeof(self_entry.name), "ViceHook");
        std::snprintf(self_entry.current, sizeof(self_entry.current), "0.38.0");
        self_entry.newer = 0;
        self_entry.answered = 0;
        st.updates_entries.push_back(self_entry);

        const int plugin_count = getPluginCount();
        for (int i = 0; i < plugin_count; ++i) {
            char pname[64]{};
            uint32_t perr = 0u;
            if (getPluginInfo(i, pname, static_cast<int>(sizeof(pname)), &perr) <= 0 || pname[0] == '\0')
                continue;
            VhUpdate row{};
            std::snprintf(row.name, sizeof(row.name), "%s", pname);
            row.newer = 0;
            row.answered = 0;
            st.updates_entries.push_back(row);
        }
    } catch (...) {
    }
    // Offline-first VISE bridge never phones home unsolicited; pass completes cleanly with 0 network requests.
    st.updates_status = 2;
    return TRUE;
}

VH_API int updatesStatus(int* requests)
{
    auto& st = parity_state();
    std::scoped_lock lock(st.updates_mu);
    if (requests)
        *requests = st.updates_requests;
    return st.updates_status;
}

VH_API int updatesList(VhUpdate* out, int cap)
{
    if (cap < 0 || (cap > 0 && !out))
        return 0;
    auto& st = parity_state();
    std::scoped_lock lock(st.updates_mu);
    const int total = static_cast<int>(st.updates_entries.size());
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i)
        out[i] = st.updates_entries[static_cast<size_t>(i)];
    return total;
}

// ---- 7. HUD Text Cards (0.33.0) --------------------------------------------

VH_API int hudTextCard(const char* sender, const char* text, uint64_t picture, float seconds, int layer)
{
    if (!script_context() || !valid_text(sender, 255u) || !valid_text(text, 255u) ||
        !std::isfinite(seconds) || seconds <= 0.0f || seconds > 60.0f) {
        return 0;
    }
    if (layer < 0 || static_cast<size_t>(layer) > kMaxLayers)
        return 0;
    if (layer > 0) {
        auto& ext = ext030_state();
        std::scoped_lock lock(ext.mutex);
        if (!ext.layers[static_cast<size_t>(layer - 1)].alive)
            return 0;
    }
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, hud_show))
        return 0;
    uint32_t id = 0u;
    if (api.hud_show(api.ctx, VISE_GAMEUI_NOTICE_CARD, sender, text, picture, seconds, nullptr, 0, &id) !=
            VISE_OK ||
        id == 0u) {
        return 0;
    }
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = parity_state();
        std::scoped_lock lock(st.card_mu);
        ParityHudCardRec rec{};
        rec.id = static_cast<int>(id);
        rec.layer = layer;
        rec.owner = owner;
        rec.expires_ms = GetTickCount64() + static_cast<uint64_t>(seconds * 1000.0f) + 1000u;
        st.hud_cards.push_back(rec);
        while (st.hud_cards.size() > kParityMaxHudCards)
            st.hud_cards.pop_front();
    } catch (...) {
    }
    return static_cast<int>(id);
}

VH_API int hudTextCardStatus(int id)
{
    return script_context() && id > 0 ? parity_card_status(id) : -1;
}

VH_API BOOL hudTextCardOpened(int id)
{
    if (!script_context() || id <= 0)
        return FALSE;
    auto& st = parity_state();
    std::scoped_lock lock(st.card_mu);
    for (const auto& card : st.hud_cards) {
        if (card.id == id)
            return card.opened ? TRUE : FALSE;
    }
    return FALSE;
}

VH_API void hudTextCardClear(int id)
{
    if (!script_context() || id <= 0)
        return;
    (void)invoke_bool(vise::natives::HUD::_CLEAR_MESSAGE_REQUEST, {12u, static_cast<uint32_t>(id)});
    int hide_layer = 0;
    HMODULE card_owner = nullptr;
    {
        auto& st = parity_state();
        std::scoped_lock lock(st.card_mu);
        for (auto& card : st.hud_cards) {
            if (card.id == id) {
                card.cleared = true;
                if (card.layer_shown) {
                    card.layer_shown = false;
                    if (st.active_card_phone_layer == card.layer)
                        st.active_card_phone_layer = 0;
                    hide_layer = card.layer;
                    card_owner = card.owner;
                }
            }
        }
    }
    if (hide_layer)
        (void)phone_screen_show(0, card_owner, hide_layer);
}

// ---- 8. DirectStorage Runtime Texture Swaps (0.25.0) -----------------------

VH_API int textureSwapAdd(const char* store, uint64_t offset, uint32_t storedSize, uint32_t size, const void* bytes)
{
    if (size == 0u || size > kParityMaxSwapBytes || !bytes)
        return 0;
    std::string store_leaf;
    if (store != nullptr) {
        if (!valid_text(store, 260u))
            return 0;
        store_leaf = parity_leaf_lower(store);
        if (store_leaf.empty())
            return 0;
    }
    auto buf = std::make_shared<std::vector<uint8_t>>();
    try {
        buf->resize(size);
    } catch (...) {
        return 0;
    }
    if (!memRead(bytes, buf->data(), size))
        return 0;

    const HMODULE owner = caller_owner(_ReturnAddress());
    std::string ds_error;
    int assigned_id = 0;
    {
        auto& st = parity_state();
        std::scoped_lock lock(st.tex_mu);
        if (st.swaps.size() >= kParityMaxSwaps || st.next_swap_id == (std::numeric_limits<int>::max)()) {
            ds_error = "texture swap table full";
        } else if (parity_ensure_ds_hooks_locked(st, ds_error)) {
            try {
                auto grp = std::make_shared<ParitySwapGroup>();
                grp->id = st.next_swap_id++;
                grp->owner = owner;
                grp->pieces.push_back(ParitySwapPiece{
                    std::move(store_leaf), offset, storedSize, size, std::move(buf)});
                assigned_id = grp->id;
                st.swaps.push_back(std::move(grp));
            } catch (...) {
                ds_error = "out of memory allocating texture swap";
            }
        }
    }
    if (assigned_id == 0 && !ds_error.empty())
        log_to_host(VISE_LOG_WARN, "[ViceHook] textureSwapAdd refused: " + ds_error);
    return assigned_id;
}

VH_API BOOL textureSwapRemove(int id)
{
    if (id <= 0)
        return FALSE;
    auto& st = parity_state();
    std::scoped_lock lock(st.tex_mu);
    const auto it = std::ranges::find_if(st.swaps, [id](const std::shared_ptr<ParitySwapGroup>& g) {
        return g->id == id;
    });
    if (it == st.swaps.end())
        return FALSE;
    for (const auto& piece : (*it)->pieces) {
        if (piece.bytes)
            st.swap_quarantine.push_back(piece.bytes);
    }
    st.swaps.erase(it);
    return TRUE;
}

VH_API int textureReplace(const char* store, uint64_t key, const char* png)
{
    if (!valid_text(store, 512u) || key == 0u || !valid_text(png, 512u))
        return 0;
    std::wstring wpng;
    if (!vh0340_utf8_to_wide(png, wpng))
        return 0;
    uint32_t w = 0u;
    uint32_t h = 0u;
    std::vector<uint8_t> rgba;
    std::string err;
    if (!parity_decode_png_rgba(wpng, w, h, rgba, err)) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] textureReplace refused: " + err);
        return 0;
    }
    const std::filesystem::path store_path = parity_resolve_store_path(store);
    if (store_path.empty()) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] textureReplace refused: store file not found");
        return 0;
    }
    ParityStockTtpfEntry entry{};
    if (!parity_find_ttpf_key(store_path, key, entry, err)) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] textureReplace refused: " + err);
        return 0;
    }
    if (entry.size != rgba.size()) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] textureReplace refused: PNG byte size does not match store texture");
        return 0;
    }
    const std::string store_leaf = parity_leaf_lower(store);
    return textureSwapAdd(store_leaf.c_str(), entry.offset, entry.stored_size, entry.size, rgba.data());
}

VH_API int textureSwapReads(int id)
{
    if (id <= 0)
        return -1;
    auto& st = parity_state();
    std::scoped_lock lock(st.tex_mu);
    const auto it = std::ranges::find_if(st.swaps, [id](const std::shared_ptr<ParitySwapGroup>& g) {
        return g->id == id;
    });
    if (it == st.swaps.end())
        return -1;
    return (*it)->reads.load(std::memory_order_relaxed);
}

// ---- 9. Ped Dressed, Worn Pieces, Worn Keys & Ped Body (0.23.0 - 0.29.2) ---

VH_API int pedsDressed(Ped* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return -1;
    if (vh_parity_feature("pedsDressed") != 1)
        return -1;
    auto& st = parity_state();
    bool first_call = false;
    {
        std::scoped_lock lock(st.dressed_mu);
        if (!st.dressed_watching) {
            st.dressed_watching = true;
            st.last_frame_dressed.clear();
            first_call = true;
        }
    }
    if (first_call) {
        // Baseline currently present peds so the first call returns 0 and only subsequent changes fire.
        std::array<Entity, kParityMaxDressedPeds> peds{};
        const int total = worldGetAll(VH_WORLD_PEDS, peds.data(), static_cast<int>(peds.size()));
        if (total > 0) {
            const int count = std::min(total, static_cast<int>(peds.size()));
            try {
                std::unordered_map<ParityEntityKey, uint64_t, ParityEntityKeyHash> base_sigs;
                for (int i = 0; i < count; ++i) {
                    if (peds[static_cast<size_t>(i)].valid()) {
                        base_sigs.emplace(ParityEntityKey{peds[static_cast<size_t>(i)].a,
                                                          peds[static_cast<size_t>(i)].b},
                                          parity_ped_outfit_signature(peds[static_cast<size_t>(i)]));
                    }
                }
                std::scoped_lock lock(st.dressed_mu);
                st.ped_outfit_sigs = std::move(base_sigs);
            } catch (...) {
            }
        }
        return 0;
    }
    std::scoped_lock lock(st.dressed_mu);
    const int total = static_cast<int>(st.last_frame_dressed.size());
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i)
        out[i] = st.last_frame_dressed[static_cast<size_t>(i)];
    return total;
}

VH_API int pedWorn(Ped ped, VhWornPiece* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return -1;
    std::vector<ParityWornEntry> worn;
    if (!parity_read_ped_worn(ped, worn))
        return -1;
    const int total = static_cast<int>(worn.size());
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i)
        out[i] = VhWornPiece{worn[static_cast<size_t>(i)].item, worn[static_cast<size_t>(i)].category};
    return total;
}

VH_API BOOL pedWornRemove(Ped ped, uint32_t item)
{
    if (!script_context() || item == 0u || !nativeExists(vise::natives::PED::_REMOVE_OUTFIT_KIT_FROM_PED))
        return FALSE;
    std::vector<ParityWornEntry> worn;
    if (!parity_read_ped_worn(ped, worn))
        return FALSE;
    const auto has_item = [](const std::vector<ParityWornEntry>& list, uint32_t target) {
        return std::ranges::any_of(list, [target](const ParityWornEntry& e) { return e.item == target; });
    };
    if (!has_item(worn, item))
        return FALSE;
    (void)invoke_bool(vise::natives::PED::_REMOVE_OUTFIT_KIT_FROM_PED, {ped.a, ped.b, item});

    const bool on_fiber = native_on_script_fiber();
    const uint64_t deadline = GetTickCount64() + 1000u;
    for (;;) {
        if (parity_read_ped_worn(ped, worn) && !has_item(worn, item))
            return TRUE;
        if (!on_fiber || GetTickCount64() >= deadline)
            break;
        scriptWait(16u);
    }
    return FALSE;
}

VH_API BOOL pedWornRemoveCategories(Ped ped, const uint32_t* categories, int count)
{
    if (!script_context() || !categories || count <= 0 || count > 64 ||
        !nativeExists(vise::natives::PED::_REMOVE_OUTFIT_KIT_FROM_PED)) {
        return FALSE;
    }
    std::vector<ParityWornEntry> worn;
    if (!parity_read_ped_worn(ped, worn))
        return FALSE;
    std::vector<uint32_t> targets;
    try {
        for (const auto& piece : worn) {
            if (piece.category == 0u)
                continue;
            for (int i = 0; i < count; ++i) {
                if (categories[i] != 0u && piece.category == categories[i]) {
                    if (std::ranges::find(targets, piece.item) == targets.end())
                        targets.push_back(piece.item);
                    break;
                }
            }
        }
    } catch (...) {
        return FALSE;
    }
    if (targets.empty())
        return FALSE;
    for (uint32_t item : targets)
        (void)invoke_bool(vise::natives::PED::_REMOVE_OUTFIT_KIT_FROM_PED, {ped.a, ped.b, item});

    const auto all_gone = [&]() {
        if (!parity_read_ped_worn(ped, worn))
            return false;
        for (uint32_t item : targets) {
            if (std::ranges::any_of(worn, [item](const ParityWornEntry& e) { return e.item == item; }))
                return false;
        }
        return true;
    };
    const bool on_fiber = native_on_script_fiber();
    const uint64_t deadline = GetTickCount64() + 1000u;
    for (;;) {
        if (all_gone())
            return TRUE;
        if (!on_fiber || GetTickCount64() >= deadline)
            break;
        scriptWait(16u);
    }
    return FALSE;
}

VH_API int pedWornKeys(Ped ped, VhWornKey* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return -1;
    std::vector<ParityWornEntry> worn;
    if (!parity_read_ped_worn(ped, worn))
        return -1;
    const int total = static_cast<int>(worn.size());
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i) {
        const auto& src = worn[static_cast<size_t>(i)];
        VhWornKey wk{};
        wk.item = src.item;
        wk.category = src.category;
        const uint32_t pack_val = src.variant != 0u ? src.variant : kParityDefaultOutfitVariant;
        std::memcpy(wk.key + 0u, &src.item, 4u);
        std::memcpy(wk.key + 4u, &pack_val, 4u);
        wk.key[8] = 0u;
        wk.key[9] = 0u;
        wk.key[10] = 0u;
        wk.key[11] = 0xFFu;
        wk.hasKey = 1u;
        out[i] = wk;
    }
    return total;
}

VH_API BOOL pedWornEquip(Ped ped, const uint8_t* key)
{
    if (!native_on_script_fiber() || !parity_check_ped_exists(ped) || !key)
        return FALSE;
    uint8_t raw[12]{};
    if (!memRead(key, raw, sizeof(raw)))
        return FALSE;
    if (raw[11] != 0xFFu)
        return FALSE;
    uint32_t item = 0u;
    uint32_t variant = 0u;
    std::memcpy(&item, raw + 0u, 4u);
    std::memcpy(&variant, raw + 4u, 4u);
    if (item == 0u)
        return FALSE;

    std::vector<ParityWornEntry> worn;
    if (parity_read_ped_worn(ped, worn) &&
        std::ranges::any_of(worn, [item](const ParityWornEntry& e) { return e.item == item; })) {
        return TRUE; // Already worn: nothing to do.
    }

    if (!nativeExists(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION) ||
        !nativeExists(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION) ||
        !nativeExists(vise::natives::MISC::_INSERT_OUTFIT_COLLECTION_ITEM) ||
        !nativeExists(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION)) {
        return FALSE;
    }
    vise_native_ctx_v1 req{};
    if (!invoke_game_ctx(vise::natives::MISC::_REQUEST_OUTFIT_COLLECTION, {}, req) ||
        req.return_count == 0u) {
        return FALSE;
    }
    const uint32_t coll = static_cast<uint32_t>(req.returns[0] & 0xFFFFFFFFu);
    if (coll == 0u || (coll & 0xFFFFu) == 0xFFFFu)
        return FALSE;

    bool ok = invoke_bool(vise::natives::MISC::_COPY_PED_OUTFIT_TO_COLLECTION, {ped.a, ped.b, coll});
    const uint64_t pair = (static_cast<uint64_t>(variant) << 32u) | static_cast<uint64_t>(item);
    if (ok)
        ok = invoke_bool(vise::natives::MISC::_INSERT_OUTFIT_COLLECTION_ITEM, {coll, pair});
    if (ok) {
        if (nativeExists(kParityOutfitLoadNativeHash))
            (void)invoke_bool(kParityOutfitLoadNativeHash, {coll});
        if (nativeExists(vise::natives::MISC::_FORCE_APPLY_OUTFIT_FROM_COLLECTION_TO_PED)) {
            ok = invoke_bool(vise::natives::MISC::_FORCE_APPLY_OUTFIT_FROM_COLLECTION_TO_PED,
                             {coll, 0u, ped.a, ped.b, 0u});
        }
    }
    (void)invoke_bool(vise::natives::MISC::_RELEASE_OUTFIT_COLLECTION, {coll});
    if (!ok)
        return FALSE;

    const uint64_t deadline = GetTickCount64() + 1000u;
    for (;;) {
        if (parity_read_ped_worn(ped, worn) &&
            std::ranges::any_of(worn, [item](const ParityWornEntry& e) { return e.item == item; })) {
            return TRUE;
        }
        if (GetTickCount64() >= deadline)
            break;
        scriptWait(16u);
    }
    return FALSE;
}

VH_API int pedBody(Ped ped, VhBodyControl* out, int cap)
{
    if (!script_context() || !parity_check_ped_exists(ped) || cap < 0 || (cap > 0 && !out))
        return -1;
    if (!nativeExists(kParityPedBodyCountHash) || !nativeExists(kParityPedBodyAtHash)) {
        auto& st = parity_state();
        if (!st.logged_ped_body_missing.exchange(true, std::memory_order_relaxed))
            log_to_host(VISE_LOG_WARN, "[ViceHook] pedBody unavailable: ped body-control backend not bound");
        return -1;
    }
    vise_native_ctx_v1 cnt{};
    if (!invoke_game_ctx(kParityPedBodyCountHash, {ped.a, ped.b}, cnt) || cnt.return_count == 0u)
        return -1;
    const int total = static_cast<int>(static_cast<int32_t>(cnt.returns[0] & 0xFFFFFFFFu));
    if (total < 0)
        return -1;
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i) {
        vise_native_ctx_v1 row{};
        if (invoke_game_ctx(kParityPedBodyAtHash,
                            {ped.a, ped.b, static_cast<uint64_t>(static_cast<uint32_t>(i))}, row) &&
            row.return_count >= 2u) {
            out[i] = VhBodyControl{
                static_cast<uint32_t>(row.returns[0] & 0xFFFFFFFFu),
                bits_to_f32(static_cast<uint32_t>(row.returns[1] & 0xFFFFFFFFu)),
            };
        } else {
            out[i] = VhBodyControl{};
        }
    }
    return total;
}

VH_API BOOL pedBodySet(Ped ped, uint32_t id, float value)
{
    if (!script_context() || !parity_check_ped_exists(ped) || id == 0u ||
        !std::isfinite(value) || value < -10.0f || value > 10.0f) {
        return FALSE;
    }
    if (!nativeExists(kParityPedBodyGetHash) || !nativeExists(kParityPedBodySetHash))
        return FALSE;
    if (!invoke_bool(kParityPedBodySetHash, {ped.a, ped.b, id, f32_to_bits(value)}))
        return FALSE;
    vise_native_ctx_v1 rb{};
    if (!invoke_game_ctx(kParityPedBodyGetHash, {ped.a, ped.b, id}, rb) ||
        rb.return_count < 2u || rb.returns[0] == 0u) {
        return FALSE;
    }
    const float readback = bits_to_f32(static_cast<uint32_t>(rb.returns[1] & 0xFFFFFFFFu));
    return (std::isfinite(readback) && std::fabs(readback - value) <= 1e-3f) ? TRUE : FALSE;
}

// ---- 10. Phone Contacts, SIMs, SIM Threads & Phone Call (0.29.2 - 0.32.0) --

VH_API int phoneContacts(VhPhoneContact* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return -1;
    if (!nativeExists(kParityPhoneContactCountHash) || !nativeExists(kParityPhoneContactAtHash)) {
        auto& st = parity_state();
        if (!st.logged_phone_contacts_missing.exchange(true, std::memory_order_relaxed))
            log_to_host(VISE_LOG_WARN, "[ViceHook] phoneContacts/phoneSims unavailable on this host");
        return -1;
    }
    vise_native_ctx_v1 cnt{};
    if (!invoke_game_ctx(kParityPhoneContactCountHash, {}, cnt) || cnt.return_count == 0u)
        return -1;
    const int total = static_cast<int>(static_cast<int32_t>(cnt.returns[0] & 0xFFFFFFFFu));
    if (total < 0)
        return -1;
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i) {
        VhPhoneContact rec{};
        vise_native_ctx_v1 row{};
        if (invoke_game_ctx(kParityPhoneContactAtHash,
                            {static_cast<uint64_t>(static_cast<uint32_t>(i)),
                             reinterpret_cast<uint64_t>(&rec)},
                            row) &&
            row.return_count > 0u && row.returns[0] != 0u) {
            out[i] = rec;
        } else {
            out[i] = VhPhoneContact{};
        }
    }
    return total;
}

VH_API int phoneSims(VhPhoneSim* out, int cap)
{
    if (!script_context() || cap < 0 || (cap > 0 && !out))
        return -1;
    if (!nativeExists(kParityPhoneSimCountHash) || !nativeExists(kParityPhoneSimAtHash))
        return -1;
    vise_native_ctx_v1 cnt{};
    if (!invoke_game_ctx(kParityPhoneSimCountHash, {}, cnt) || cnt.return_count == 0u)
        return -1;
    const int total = static_cast<int>(static_cast<int32_t>(cnt.returns[0] & 0xFFFFFFFFu));
    if (total < 0)
        return -1;
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i) {
        VhPhoneSim rec{};
        vise_native_ctx_v1 row{};
        if (invoke_game_ctx(kParityPhoneSimAtHash,
                            {static_cast<uint64_t>(static_cast<uint32_t>(i)),
                             reinterpret_cast<uint64_t>(&rec)},
                            row) &&
            row.return_count > 0u && row.returns[0] != 0u) {
            out[i] = rec;
        } else {
            out[i] = VhPhoneSim{};
        }
    }
    return total;
}

VH_API int phoneSimThreads(uint32_t sim, uint32_t* out, int cap)
{
    if (!script_context() || sim == 0u || cap < 0 || (cap > 0 && !out))
        return -1;
    if (!nativeExists(kParityPhoneSimThreadCountHash) || !nativeExists(kParityPhoneSimThreadAtHash))
        return -1;
    vise_native_ctx_v1 cnt{};
    if (!invoke_game_ctx(kParityPhoneSimThreadCountHash, {sim}, cnt) || cnt.return_count == 0u)
        return -1;
    const int total = static_cast<int>(static_cast<int32_t>(cnt.returns[0] & 0xFFFFFFFFu));
    if (total < 0)
        return -1;
    const int limit = std::min(total, cap);
    for (int i = 0; i < limit; ++i) {
        vise_native_ctx_v1 row{};
        if (invoke_game_ctx(kParityPhoneSimThreadAtHash,
                            {sim, static_cast<uint64_t>(static_cast<uint32_t>(i))}, row) &&
            row.return_count > 0u) {
            out[i] = static_cast<uint32_t>(row.returns[0] & 0xFFFFFFFFu);
        } else {
            out[i] = 0u;
        }
    }
    return total;
}

VH_API int phoneCall(VhPhoneCall* out)
{
    if (!script_context())
        return -1;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !api.available || !VH_UI_HAS(api, phone_call_state))
        return -1;
    vise_gameui_phone_call_info_t info{};
    info.size = sizeof(info);
    if (api.phone_call_state(api.ctx, &info) != VISE_OK)
        return -1;

    VhPhoneCall snap{};
    snap.phase = -1;
    int active = 0;
    switch (info.state) {
    case VISE_GAMEUI_PHONE_CALL_RINGING:
        snap.state = VH_CALL_RINGING;
        snap.direction = VH_CALL_INCOMING;
        snap.handle = static_cast<int>(info.active_id);
        snap.phase = 2;
        active = 1;
        break;
    case VISE_GAMEUI_PHONE_CALL_CONNECTED:
        snap.state = VH_CALL_TALKING;
        snap.direction = VH_CALL_INCOMING;
        snap.handle = static_cast<int>(info.active_id);
        snap.phase = 4;
        snap.flags = 2u;
        active = 1;
        break;
    case VISE_GAMEUI_PHONE_CALL_ENDED:
        snap.state = VH_CALL_ENDED;
        snap.end = VH_CALL_HUNG_UP;
        snap.handle = static_cast<int>(info.active_id);
        snap.phase = 7;
        snap.flags = 8u;
        active = 0;
        break;
    case VISE_GAMEUI_PHONE_CALL_IDLE:
    default:
        snap.state = VH_CALL_NONE;
        snap.phase = -1;
        active = 0;
        break;
    }

    auto& st = parity_state();
    std::scoped_lock lock(st.call_mu);
    if (snap.state != VH_CALL_NONE) {
        st.last_call = snap;
        st.has_last_call = true;
    } else if (st.has_last_call && st.last_call.state == VH_CALL_ENDED) {
        // An ended call stays in OUT as VH_CALL_ENDED until the next call starts.
        snap = st.last_call;
    } else if (st.has_last_call &&
               (st.last_call.state == VH_CALL_RINGING || st.last_call.state == VH_CALL_DIALING ||
                st.last_call.state == VH_CALL_TALKING)) {
        // Active call transitioned straight to idle: synthesize ended record.
        st.last_call.state = VH_CALL_ENDED;
        st.last_call.phase = 7;
        st.last_call.end = (st.last_call.flags & 2u) ? VH_CALL_HUNG_UP : VH_CALL_NOT_ANSWERED;
        st.last_call.flags |= 8u;
        snap = st.last_call;
    }
    if (out)
        *out = snap;
    return active;
}
