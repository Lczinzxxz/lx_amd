// ViceHook 0.30.0 Wave 3 compatibility implementations (0.21.0, 0.27.0, 0.29.2).
// Included at the end of vicehook_dll.cpp to share runtime, native, overlay, and cleanup helpers.
namespace {

constexpr uint32_t kWave3PaintSlotHashes[5] = {
    0xFDB508CBu, // PAINT1_COLOUR
    0x96853611u, // PAINT2_COLOUR
    0x5A3D8325u, // PAINT3_COLOUR
    0xE2A9482Fu, // PAINT4_COLOUR
    0xCA4430C4u, // PAINT5_COLOUR
};
constexpr uint32_t kWave3PaintSlot4FallbackHash = 0x32A87BF6u;

constexpr uint32_t kWave3PedalKeyGas = 0xEA0151DCu;   // throttle
constexpr uint32_t kWave3PedalKeyBrake = 0x0E83633Cu; // brake
constexpr size_t kWave3MaxPedalHolds = 64u;
constexpr size_t kWave3MaxFontCache = 128u;
constexpr size_t kWave3MaxDerivedStyleCache = 256u;
constexpr uint64_t kWave3PaintRetryMs = 1000u;

// Verified 1.0.2.1 on-foot camera view-mode controller constants
// (MIT: ACDevkit/Kerosene src/firstperson.cpp & ChuangHoward902/first-person-native).
constexpr uintptr_t kWave3CamCallSiteRva = 0x04224457u;
constexpr uintptr_t kWave3CamSwitchRva = 0x00AA00F0u;
constexpr uintptr_t kWave3CamVtableRva = 0x065B7D70u;
constexpr uintptr_t kWave3CamUpdateRva = 0x042240E0u;
constexpr uintptr_t kWave3CamModeOff = 0x98u;
constexpr uintptr_t kWave3CamRequestOff = 0xA8u;
constexpr uint64_t kWave3CamRestoreTimeoutMs = 2000u;

struct Wave3CamSig {
    uintptr_t rva;
    uint8_t len;
    uint8_t bytes[24];
};

constexpr Wave3CamSig kWave3CamSigs[] = {
    {kWave3CamCallSiteRva - 3u, 11u,
     {0x48, 0x89, 0xF1, 0xE8, 0x94, 0xBC, 0x87, 0xFC, 0x48, 0x89, 0xF1}},
    {kWave3CamSwitchRva, 22u,
     {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0x8B,
      0x89, 0xA4, 0x00, 0x00, 0x00, 0x8B, 0x9E, 0xA8, 0x00, 0x00, 0x00}},
    {kWave3CamSwitchRva + 0x41u, 7u, {0x83, 0xBE, 0x98, 0x00, 0x00, 0x00, 0x02}},
};

struct Wave3LabColor {
    double L = 0.0;
    double a = 0.0;
    double b = 0.0;
};

struct Wave3PaintEntry {
    uint32_t part = 0u;
    uint32_t rgb24 = 0u;
    Wave3LabColor lab{};
};

struct Wave3PedalHold {
    uint64_t veh_a = 0u;
    uint64_t veh_b = 0u;
    int pedal = 0;
    float value = 0.0f;
    uint64_t expires_ms = 0u;
    HMODULE owner = nullptr;
};

struct Wave3CameraState {
    // Live 1.0.2.1 probe & capture state
    int live_probe = 0; // 0 = unchecked, 1 = verified, -1 = unavailable
    bool live_faulted = false;
    bool live_patched = false;
    bool live_applied = false;
    bool live_restoring = false;
    int32_t live_orig_rel = 0;
    int32_t live_saved_req = -1;
    uintptr_t live_base = 0u;
    uintptr_t live_component = 0u;
    uint8_t* live_stub = nullptr; // Allocated near image; kept alive across unloads to avoid dangling branch
    uint64_t live_restore_deadline_ms = 0u;

    // Shared desired override state (live & offline native fallback)
    int desired_mode = -1; // -1 none, 0 third person, 2 first person
    bool pending_native_restore = false;
    HMODULE owner = nullptr;
};

struct Wave3State {
    std::mutex mutex;

    // drawGameText caches
    std::unordered_map<std::string, int> font_cache;
    std::unordered_map<uint64_t, int> derived_style_cache;

    // paintNearest / vehiclePaintNearest cache (slots 1..5 -> index 0..4)
    std::array<std::vector<Wave3PaintEntry>, 5> paint_slots;
    bool paint_loaded = false;
    std::atomic<bool> paint_loaded_fast{false};
    std::atomic<bool> paint_requested{false};
    uint64_t last_paint_probe_ms = 0u;

    // cameraViewMode / cameraViewModeSet state
    Wave3CameraState cam;
    std::atomic<bool> cam_tick_active{false};

    // vehiclePedal timed holds
    std::vector<Wave3PedalHold> pedal_holds;
    std::atomic<bool> pedal_holds_active{false};
};

void wave3_sync_cam_active_locked(Wave3State& st) noexcept
{
    const bool active = st.cam.live_patched || st.cam.desired_mode != -1 ||
                        st.cam.live_restoring || st.cam.pending_native_restore;
    st.cam_tick_active.store(active, std::memory_order_release);
}

Wave3State& wave3_state()
{
    static Wave3State state;
    return state;
}

uint64_t wave3_now_ms() noexcept
{
    return GetTickCount64();
}

std::string wave3_ascii_lower(std::string_view s)
{
    std::string out;
    out.reserve(s.size());
    for (const char ch : s) {
        if (ch >= 'A' && ch <= 'Z')
            out.push_back(static_cast<char>(ch - 'A' + 'a'));
        else
            out.push_back(ch);
    }
    return out;
}

std::string_view wave3_trim(std::string_view s) noexcept
{
    while (!s.empty() && (s.front() == ' ' || s.front() == '\t' || s.front() == '\r' || s.front() == '\n'))
        s.remove_prefix(1u);
    while (!s.empty() && (s.back() == ' ' || s.back() == '\t' || s.back() == '\r' || s.back() == '\n'))
        s.remove_suffix(1u);
    return s;
}

std::string wave3_wide_to_utf8(std::wstring_view ws)
{
    if (ws.empty())
        return {};
    const int needed = WideCharToMultiByte(
        CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), nullptr, 0, nullptr, nullptr);
    if (needed <= 0)
        return {};
    std::string out(static_cast<size_t>(needed), '\0');
    const int written = WideCharToMultiByte(
        CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), out.data(), needed, nullptr, nullptr);
    if (written <= 0)
        return {};
    out.resize(static_cast<size_t>(written));
    return out;
}

std::wstring wave3_utf8_to_wide(std::string_view s)
{
    if (s.empty())
        return {};
    const int needed = MultiByteToWideChar(
        CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
    if (needed <= 0)
        return {};
    std::wstring out(static_cast<size_t>(needed), L'\0');
    const int written = MultiByteToWideChar(
        CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), needed);
    if (written <= 0)
        return {};
    out.resize(static_cast<size_t>(written));
    return out;
}

HMODULE wave3_self_module() noexcept
{
    HMODULE mod = nullptr;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            reinterpret_cast<LPCWSTR>(&wave3_self_module), &mod)) {
        return nullptr;
    }
    return mod;
}

std::filesystem::path wave3_resolve_self_dir()
{
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (!rt.self_dir.empty())
            return rt.self_dir;
    }
    const HMODULE mod = wave3_self_module();
    if (!mod)
        return {};
    wchar_t buf[32768]{};
    const DWORD len = GetModuleFileNameW(mod, buf, static_cast<DWORD>(std::size(buf)));
    if (len == 0u || len >= std::size(buf))
        return {};
    return std::filesystem::path(buf, buf + len).parent_path();
}

// ---- CIE76 Delta E & Paint Catalog Cache (0.27.0) --------------------------

double wave3_srgb_to_linear(uint8_t c) noexcept
{
    const double s = static_cast<double>(c) / 255.0;
    return (s <= 0.04045) ? (s / 12.92) : std::pow((s + 0.055) / 1.055, 2.4);
}

double wave3_lab_f(double t) noexcept
{
    constexpr double kDelta = 6.0 / 29.0;
    constexpr double kDelta3 = kDelta * kDelta * kDelta;
    constexpr double kInv3Delta2 = (29.0 * 29.0) / (3.0 * 6.0 * 6.0);
    return (t > kDelta3) ? std::cbrt(t) : (t * kInv3Delta2 + 4.0 / 29.0);
}

Wave3LabColor wave3_rgb24_to_lab(uint32_t rgb24) noexcept
{
    const double r = wave3_srgb_to_linear(static_cast<uint8_t>((rgb24 >> 16u) & 0xFFu));
    const double g = wave3_srgb_to_linear(static_cast<uint8_t>((rgb24 >> 8u) & 0xFFu));
    const double b = wave3_srgb_to_linear(static_cast<uint8_t>(rgb24 & 0xFFu));
    // sRGB (IEC 61966-2-1) -> CIE XYZ (D65 reference white Xn=0.95047, Yn=1.0, Zn=1.08883)
    const double x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    const double y = (0.2126729 * r + 0.7151522 * g + 0.0721750 * b) / 1.00000;
    const double z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    const double fx = wave3_lab_f(x);
    const double fy = wave3_lab_f(y);
    const double fz = wave3_lab_f(z);
    return Wave3LabColor{
        116.0 * fy - 16.0,
        500.0 * (fx - fy),
        200.0 * (fy - fz),
    };
}

float wave3_cie76(const Wave3LabColor& p, const Wave3LabColor& q) noexcept
{
    const double dL = p.L - q.L;
    const double da = p.a - q.a;
    const double db = p.b - q.b;
    return static_cast<float>(std::sqrt(dL * dL + da * da + db * db));
}

int wave3_paint_slot_from_hash(uint32_t slot_hash) noexcept
{
    for (int i = 0; i < 5; ++i) {
        if (kWave3PaintSlotHashes[i] == slot_hash)
            return i + 1;
    }
    if (slot_hash == kWave3PaintSlot4FallbackHash)
        return 4;
    return 0;
}

uint32_t wave3_packed_abgr_to_rgb24(uint32_t packed_abgr) noexcept
{
    const uint32_t r = packed_abgr & 0xFFu;
    const uint32_t g = (packed_abgr >> 8u) & 0xFFu;
    const uint32_t b = (packed_abgr >> 16u) & 0xFFu;
    return (r << 16u) | (g << 8u) | b;
}

bool wave3_append_unique_paint(std::array<std::vector<Wave3PaintEntry>, 5>& buckets,
                               int slot_1_to_5,
                               uint32_t part_hash,
                               uint32_t rgb24)
{
    if (slot_1_to_5 < 1 || slot_1_to_5 > 5 || part_hash == 0u)
        return false;
    auto& vec = buckets[static_cast<size_t>(slot_1_to_5 - 1)];
    for (const auto& existing : vec) {
        if (existing.part == part_hash)
            return false;
    }
    vec.push_back(Wave3PaintEntry{part_hash, rgb24 & 0x00FFFFFFu, wave3_rgb24_to_lab(rgb24)});
    return true;
}

bool wave3_populate_paints_live(std::array<std::vector<Wave3PaintEntry>, 5>& out_slots) noexcept
{
    if (!is_live_game_session() || getGameVersion() != kStoryBuild ||
        !nativeExists(vise::natives::VEHICLE::_GET_PURCHASABLE_PAINT_RGB)) {
        return false;
    }
    const uintptr_t base = reinterpret_cast<uintptr_t>(getGameBase());
    if (base < 0x10000u)
        return false;

    uintptr_t catalog_ptr = 0u;
    uintptr_t db_base = 0u;
    if (!memRead(reinterpret_cast<const void*>(base + vise::core::kModItemCatalogRva),
                 &catalog_ptr, sizeof(catalog_ptr)) ||
        !memRead(reinterpret_cast<const void*>(base + vise::core::kItemDatabaseBaseRva),
                 &db_base, sizeof(db_base)) ||
        catalog_ptr < 0x10000u || db_base < 0x10000u) {
        return false;
    }

    uintptr_t offsets_ptr = 0u;
    uint32_t capacity = 0u;
    uint32_t count = 0u;
    if (!memRead(reinterpret_cast<const void*>(catalog_ptr + vise::core::kCatalogCapacityOffset),
                 &capacity, sizeof(capacity)) ||
        !memRead(reinterpret_cast<const void*>(catalog_ptr + vise::core::kCatalogCountOffset),
                 &count, sizeof(count)) ||
        !memRead(reinterpret_cast<const void*>(catalog_ptr + vise::core::kCatalogOffsetsOffset),
                 &offsets_ptr, sizeof(offsets_ptr)) ||
        offsets_ptr < 0x10000u || count == 0u || count > capacity ||
        capacity > vise::core::kModKitMaxCatalogEntries) {
        return false;
    }

    size_t added = 0u;
    try {
        for (uint32_t i = 0u; i < count; ++i) {
            uint32_t delta = 0u;
            if (!memRead(reinterpret_cast<const void*>(offsets_ptr + static_cast<uintptr_t>(i) * sizeof(uint32_t)),
                         &delta, sizeof(delta)) ||
                delta == 0u ||
                delta > std::numeric_limits<uintptr_t>::max() - db_base) {
                continue;
            }
            const uintptr_t entry = db_base + static_cast<uintptr_t>(delta);
            uint8_t valid = 0u;
            uintptr_t meta_ptr = 0u;
            uint32_t mod_hash = 0u;
            if (!memRead(reinterpret_cast<const void*>(entry + vise::core::kModItemValidOffset),
                         &valid, sizeof(valid)) ||
                valid != 1u ||
                !memRead(reinterpret_cast<const void*>(entry + vise::core::kModItemMetaOffset),
                         &meta_ptr, sizeof(meta_ptr)) ||
                meta_ptr < 0x10000u ||
                !memRead(reinterpret_cast<const void*>(entry + vise::core::kModItemHashOffset),
                         &mod_hash, sizeof(mod_hash)) ||
                mod_hash == 0u) {
                continue;
            }
            uint32_t slot_hash = 0u;
            if (!memRead(reinterpret_cast<const void*>(meta_ptr + vise::core::kModItemMetaSlotOffset),
                         &slot_hash, sizeof(slot_hash))) {
                continue;
            }
            const int slot = wave3_paint_slot_from_hash(slot_hash);
            if (slot == 0)
                continue;

            int32_t r = 0;
            int32_t g = 0;
            int32_t b = 0;
            vise_native_ctx_v1 call{};
            if (!invoke_game_ctx(vise::natives::VEHICLE::_GET_PURCHASABLE_PAINT_RGB,
                                 {static_cast<uint64_t>(mod_hash),
                                  reinterpret_cast<uint64_t>(&r),
                                  reinterpret_cast<uint64_t>(&g),
                                  reinterpret_cast<uint64_t>(&b)},
                                 call) ||
                call.return_count == 0u || (call.returns[0] & 0xFFFFFFFFu) == 0u) {
                continue;
            }
            const uint32_t rc = static_cast<uint32_t>(std::clamp(r, 0, 255));
            const uint32_t gc = static_cast<uint32_t>(std::clamp(g, 0, 255));
            const uint32_t bc = static_cast<uint32_t>(std::clamp(b, 0, 255));
            const uint32_t rgb24 = (rc << 16u) | (gc << 8u) | bc;
            if (wave3_append_unique_paint(out_slots, slot, mod_hash, rgb24))
                ++added;
        }
    } catch (...) {
        return false;
    }
    return added > 0u;
}

bool wave3_populate_paints_via_natives(std::array<std::vector<Wave3PaintEntry>, 5>& out_slots) noexcept
{
    // Non-live/offline hosts only: on live 1.0.2.1, VISE::_GET_PAINT_INFO_AT enumerates
    // g_PaintCatalog (raw paint hashes) rather than g_ModItemCatalog mod-item hashes.
    if (is_live_game_session() ||
        !nativeExists(vise::core::get_paint_count_hash) ||
        !nativeExists(vise::core::get_paint_info_at_hash)) {
        return false;
    }
    vise_native_ctx_v1 cnt_call{};
    if (!invoke_game_ctx(vise::core::get_paint_count_hash, {}, cnt_call) ||
        cnt_call.return_count == 0u) {
        return false;
    }
    const int32_t raw_count = static_cast<int32_t>(cnt_call.returns[0]);
    if (raw_count <= 0)
        return false;
    const uint32_t count = std::min<uint32_t>(
        static_cast<uint32_t>(raw_count), vise::core::vehicle_cosmetics_max_catalog_entries);

    const bool has_slot_native = nativeExists(vise::natives::VEHICLE::_GET_VEHICLE_MOD_ITEM_SLOT);
    const bool has_rgb_native = nativeExists(vise::core::get_paint_rgb_hash);

    size_t added = 0u;
    try {
        for (uint32_t i = 0u; i < count; ++i) {
            vise_native_ctx_v1 info_call{};
            if (!invoke_game_ctx(vise::core::get_paint_info_at_hash, {static_cast<uint64_t>(i)}, info_call) ||
                info_call.return_count < 2u) {
                continue;
            }
            const uint32_t part_hash = static_cast<uint32_t>(info_call.returns[0] & 0xFFFFFFFFu);
            if (part_hash == 0u)
                continue;
            uint32_t packed_abgr = static_cast<uint32_t>(info_call.returns[1] & 0xFFFFFFFFu);
            if (packed_abgr == 0u && has_rgb_native) {
                vise_native_ctx_v1 rgb_call{};
                if (invoke_game_ctx(vise::core::get_paint_rgb_hash, {static_cast<uint64_t>(part_hash)}, rgb_call) &&
                    rgb_call.return_count >= 2u && rgb_call.returns[0] != 0u) {
                    packed_abgr = static_cast<uint32_t>(rgb_call.returns[1] & 0xFFFFFFFFu);
                }
            }

            int slot = 1;
            if (has_slot_native) {
                vise_native_ctx_v1 slot_call{};
                if (invoke_game_ctx(vise::natives::VEHICLE::_GET_VEHICLE_MOD_ITEM_SLOT,
                                    {static_cast<uint64_t>(part_hash)}, slot_call) &&
                    slot_call.return_count > 0u) {
                    const uint32_t slot_hash = static_cast<uint32_t>(slot_call.returns[0] & 0xFFFFFFFFu);
                    if (slot_hash != 0u && slot_hash != UINT32_MAX) {
                        slot = wave3_paint_slot_from_hash(slot_hash);
                        if (slot == 0)
                            continue; // valid non-paint vehicle mod slot
                    }
                }
            }

            const uint32_t rgb24 = wave3_packed_abgr_to_rgb24(packed_abgr);
            if (wave3_append_unique_paint(out_slots, slot, part_hash, rgb24))
                ++added;
        }
    } catch (...) {
        return false;
    }
    return added > 0u;
}

bool wave3_paint_backend_present() noexcept
{
    if (wave3_state().paint_loaded_fast.load(std::memory_order_acquire))
        return true;
    {
        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);
        if (st.paint_loaded)
            return true;
    }
    if (is_live_game_session()) {
        return getGameVersion() == kStoryBuild && getGameBase() != nullptr &&
               nativeExists(vise::natives::VEHICLE::_GET_PURCHASABLE_PAINT_RGB);
    }
    return nativeExists(vise::core::get_paint_count_hash) &&
           nativeExists(vise::core::get_paint_info_at_hash);
}

void wave3_ensure_paints_loaded(bool force_now, bool on_script_thread) noexcept
{
    if (!on_script_thread)
        return;
    if (wave3_state().paint_loaded_fast.load(std::memory_order_acquire))
        return;
    const uint64_t now = wave3_now_ms();
    {
        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);
        if (st.paint_loaded)
            return;
        if (!force_now && st.last_paint_probe_ms != 0u &&
            now - st.last_paint_probe_ms < kWave3PaintRetryMs) {
            st.paint_requested.store(true, std::memory_order_release);
            return;
        }
        st.last_paint_probe_ms = now;
    }

    std::array<std::vector<Wave3PaintEntry>, 5> fresh;
    const bool ok = is_live_game_session()
                        ? wave3_populate_paints_live(fresh)
                        : wave3_populate_paints_via_natives(fresh);
    if (!ok)
        return;

    auto& st = wave3_state();
    std::scoped_lock lock(st.mutex);
    if (!st.paint_loaded) {
        st.paint_slots = std::move(fresh);
        st.paint_loaded = true;
        st.paint_loaded_fast.store(true, std::memory_order_release);
    }
}

// ---- 1.0.2.1 On-Foot Camera View Mode Controller (0.29.2) ------------------

bool wave3_cam_write_rel32(uintptr_t addr, int32_t rel) noexcept
{
#ifdef VISE_VH_PENGVIN
    (void)addr;
    (void)rel;
    return false;
#else
    void* target = reinterpret_cast<void*>(addr);
    DWORD old_prot = 0u;
    if (!VirtualProtect(target, 4u, PAGE_EXECUTE_READWRITE, &old_prot))
        return false;
    bool ok = true;
#if defined(_MSC_VER)
    __try {
        *static_cast<volatile int32_t*>(target) = rel;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        ok = false;
    }
#else
    *static_cast<volatile int32_t*>(target) = rel;
#endif
    DWORD tmp = 0u;
    VirtualProtect(target, 4u, old_prot, &tmp);
    FlushInstructionCache(GetCurrentProcess(), target, 4u);
    return ok;
#endif
}

bool wave3_cam_write_i32(uintptr_t addr, int32_t val) noexcept
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call([&] {
        *reinterpret_cast<volatile int32_t*>(addr) = val;
    });
#elif defined(_MSC_VER)
    __try {
        *reinterpret_cast<volatile int32_t*>(addr) = val;
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    *reinterpret_cast<volatile int32_t*>(addr) = val;
    return true;
#endif
}

uint8_t* wave3_cam_alloc_near(uintptr_t target_addr) noexcept
{
#ifdef VISE_VH_PENGVIN
    (void)target_addr;
    return nullptr;
#else
    SYSTEM_INFO si{};
    GetSystemInfo(&si);
    const uintptr_t gran = si.dwAllocationGranularity ? static_cast<uintptr_t>(si.dwAllocationGranularity) : 0x10000u;
    constexpr uintptr_t kMaxDelta = 0x7FF00000u;
    const uintptr_t lo = (target_addr > kMaxDelta) ? (target_addr - kMaxDelta) : gran;
    const uintptr_t hi = (target_addr <= std::numeric_limits<uintptr_t>::max() - kMaxDelta)
                             ? (target_addr + kMaxDelta)
                             : std::numeric_limits<uintptr_t>::max();
    const auto align_up = [gran](uintptr_t v) noexcept -> uintptr_t {
        return (v + (gran - 1u)) & ~(gran - 1u);
    };

    uintptr_t cursor = align_up(target_addr);
    while (cursor < hi) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)) == 0u)
            break;
        const uintptr_t reg_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        const uintptr_t reg_end = reg_base + mbi.RegionSize;
        if (mbi.State == MEM_FREE) {
            const uintptr_t cand = align_up(std::max(reg_base, cursor));
            if (cand >= lo && cand < hi && cand + 0x1000u <= reg_end) {
                void* p = VirtualAlloc(reinterpret_cast<void*>(cand), 0x1000u,
                                       MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
                if (p != nullptr)
                    return static_cast<uint8_t*>(p);
            }
        }
        if (reg_end <= cursor)
            break;
        cursor = align_up(reg_end);
    }

    uintptr_t down = (target_addr > gran) ? ((target_addr - gran) & ~(gran - 1u)) : 0u;
    while (down >= lo) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<const void*>(down), &mbi, sizeof(mbi)) == 0u)
            break;
        const uintptr_t reg_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        const uintptr_t reg_end = reg_base + mbi.RegionSize;
        if (mbi.State == MEM_FREE) {
            const uintptr_t upper =
                std::min(down, (reg_end >= 0x1000u) ? ((reg_end - 0x1000u) & ~(gran - 1u)) : 0u);
            if (upper >= reg_base && upper >= lo && upper < hi) {
                void* p = VirtualAlloc(reinterpret_cast<void*>(upper), 0x1000u,
                                       MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
                if (p != nullptr)
                    return static_cast<uint8_t*>(p);
            }
        }
        if (reg_base < lo + gran)
            break;
        down = (reg_base - gran) & ~(gran - 1u);
    }
    return nullptr;
#endif
}

bool wave3_cam_native_fallback_available() noexcept
{
    return !is_live_game_session() &&
           nativeExists(vise::natives::CAMERA::_IS_IN_FULL_FIRST_PERSON_MODE) &&
           nativeExists(vise::natives::CAMERA::SET_FOLLOW_PED_CAM_VIEW_MODE);
}

// Read-only signature check for 1.0.2.1 camera component; never patches game bytes.
bool wave3_cam_probe_live_locked(Wave3CameraState& cam) noexcept
{
#ifdef VISE_VH_PENGVIN
    (void)cam;
    return false;
#else
    if (cam.live_faulted)
        return false;
    if (cam.live_probe != 0)
        return cam.live_probe > 0;
    cam.live_probe = -1;

    if (!is_live_game_session() || getGameVersion() != kStoryBuild)
        return false;
    const uintptr_t base = reinterpret_cast<uintptr_t>(getGameBase());
    if (base < 0x10000u)
        return false;

    for (const auto& sig : kWave3CamSigs) {
        uint8_t buf[24]{};
        if (!memRead(reinterpret_cast<const void*>(base + sig.rva), buf, sig.len) ||
            std::memcmp(buf, sig.bytes, sig.len) != 0) {
            if (sig.rva == kWave3CamCallSiteRva - 3u) {
                log_to_host(VISE_LOG_WARN,
                            "[ViceHook] cameraViewMode: call site already modified by another plugin");
            } else {
                log_to_host(VISE_LOG_WARN,
                            "[ViceHook] cameraViewMode: 1.0.2.1 camera code signature mismatch");
            }
            return false;
        }
    }

    uint64_t slot5 = 0u;
    if (!memRead(reinterpret_cast<const void*>(base + kWave3CamVtableRva + 5u * 8u), &slot5, sizeof(slot5)) ||
        slot5 != static_cast<uint64_t>(base + kWave3CamUpdateRva)) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] cameraViewMode: camera component vtable mismatch");
        return false;
    }

    int32_t orig_rel = 0;
    if (!memRead(reinterpret_cast<const void*>(base + kWave3CamCallSiteRva + 1u), &orig_rel, sizeof(orig_rel)))
        return false;

    cam.live_base = base;
    cam.live_orig_rel = orig_rel;
    cam.live_probe = 1;
    return true;
#endif
}

bool wave3_cam_is_valid_comp_locked(const Wave3CameraState& cam, uintptr_t comp) noexcept
{
    if (comp < 0x10000u || cam.live_base == 0u)
        return false;
    uint64_t vtable = 0u;
    return memRead(reinterpret_cast<const void*>(comp), &vtable, sizeof(vtable)) &&
           vtable == static_cast<uint64_t>(cam.live_base + kWave3CamVtableRva);
}

void wave3_cam_disarm_locked(Wave3CameraState& cam) noexcept
{
    if (!cam.live_patched || cam.live_base == 0u)
        return;
    if (wave3_cam_write_rel32(cam.live_base + kWave3CamCallSiteRva + 1u, cam.live_orig_rel))
        cam.live_patched = false;
}

bool wave3_cam_arm_locked(Wave3CameraState& cam) noexcept
{
    if (cam.live_patched)
        return true;
    if (!wave3_cam_probe_live_locked(cam))
        return false;

    // Re-verify the call-site bytes immediately before patching so a plugin that patched
    // the call site after getHookFeature("cameraViewMode") is never clobbered.
    {
        uint8_t cur[24]{};
        if (!memRead(reinterpret_cast<const void*>(cam.live_base + kWave3CamSigs[0].rva),
                     cur, kWave3CamSigs[0].len) ||
            std::memcmp(cur, kWave3CamSigs[0].bytes, kWave3CamSigs[0].len) != 0) {
            cam.live_probe = -1;
            log_to_host(VISE_LOG_WARN,
                        "[ViceHook] cameraViewMode: call site modified by another plugin before arming");
            return false;
        }
    }

    static constexpr uint8_t kStubCode[] = {
        0x48, 0x89, 0x0D, 0x39, 0x00, 0x00, 0x00,
        0xFF, 0x25, 0x00, 0x00, 0x00, 0x00,
    };
    const auto stub_in_range = [&](const uint8_t* stub) noexcept -> bool {
        if (stub == nullptr)
            return false;
        const int64_t d = static_cast<int64_t>(reinterpret_cast<uintptr_t>(stub)) -
                          static_cast<int64_t>(cam.live_base + kWave3CamCallSiteRva + 5u);
        return d >= INT32_MIN && d <= INT32_MAX;
    };
    if (!stub_in_range(cam.live_stub)) {
        cam.live_stub = wave3_cam_alloc_near(cam.live_base + kWave3CamCallSiteRva);
        if (!stub_in_range(cam.live_stub)) {
            log_to_host(VISE_LOG_WARN, "[ViceHook] cameraViewMode: failed to allocate capture stub");
            return false;
        }
    }

    // Refresh stub code + target switch VA while !cam.live_patched (handles base change across re-init).
    std::memcpy(cam.live_stub, kStubCode, sizeof(kStubCode));
    const uint64_t switch_va = static_cast<uint64_t>(cam.live_base + kWave3CamSwitchRva);
    std::memcpy(cam.live_stub + sizeof(kStubCode), &switch_va, sizeof(switch_va));
    std::atomic_ref<uint64_t>(*reinterpret_cast<uint64_t*>(cam.live_stub + 0x40u))
        .store(0u, std::memory_order_release);
    FlushInstructionCache(GetCurrentProcess(), cam.live_stub, 0x48u);

    const int64_t delta = static_cast<int64_t>(reinterpret_cast<uintptr_t>(cam.live_stub)) -
                          static_cast<int64_t>(cam.live_base + kWave3CamCallSiteRva + 5u);
    if (!wave3_cam_write_rel32(cam.live_base + kWave3CamCallSiteRva + 1u, static_cast<int32_t>(delta)))
        return false;
    cam.live_patched = true;
    return true;
}

uintptr_t wave3_cam_poll_comp_locked(Wave3CameraState& cam) noexcept
{
    if (cam.live_component != 0u && !wave3_cam_is_valid_comp_locked(cam, cam.live_component)) {
        cam.live_component = 0u;
        cam.live_applied = false;
        cam.live_restoring = false;
    }
    if (cam.live_patched && cam.live_stub != nullptr) {
        const uintptr_t caught = static_cast<uintptr_t>(
            std::atomic_ref<uint64_t>(*reinterpret_cast<uint64_t*>(cam.live_stub + 0x40u))
                .load(std::memory_order_acquire));
        if (caught != 0u && wave3_cam_is_valid_comp_locked(cam, caught)) {
            wave3_cam_disarm_locked(cam);
            if (caught != cam.live_component) {
                cam.live_component = caught;
                cam.live_applied = false;
                cam.live_restoring = false;
                int32_t req = -1;
                (void)memRead(reinterpret_cast<const void*>(caught + kWave3CamRequestOff), &req, sizeof(req));
                cam.live_saved_req = (req == 2) ? -1 : req;
            }
        }
    }
    return cam.live_component;
}

void wave3_cam_step_live_locked(Wave3CameraState& cam) noexcept
{
    if (cam.live_faulted || cam.live_probe <= 0)
        return;
    const uintptr_t comp = wave3_cam_poll_comp_locked(cam);
    if (comp == 0u) {
        if (cam.desired_mode == 0 || cam.desired_mode == 2)
            (void)wave3_cam_arm_locked(cam);
        return;
    }

    if (cam.desired_mode == 0 || cam.desired_mode == 2) {
        if (!wave3_cam_write_i32(comp + kWave3CamRequestOff, static_cast<int32_t>(cam.desired_mode))) {
            cam.live_faulted = true;
            cam.live_applied = false;
            cam.live_restoring = false;
            cam.live_component = 0u;
            wave3_cam_disarm_locked(cam);
            return;
        }
        cam.live_applied = true;
        cam.live_restoring = false;
        return;
    }

    if (cam.live_restoring) {
        int32_t cur_mode = 0;
        if (!memRead(reinterpret_cast<const void*>(comp + kWave3CamModeOff), &cur_mode, sizeof(cur_mode))) {
            cam.live_restoring = false;
            return;
        }
        if (cur_mode == 0 || wave3_now_ms() >= cam.live_restore_deadline_ms) {
            (void)wave3_cam_write_i32(comp + kWave3CamRequestOff, cam.live_saved_req);
            cam.live_restoring = false;
            cam.live_applied = false;
        } else {
            (void)wave3_cam_write_i32(comp + kWave3CamRequestOff, 0);
        }
    }
}

// ---- Manifest parsing for getPluginNeeds (0.21.0) --------------------------

bool wave3_parse_semver(std::string_view text, uint32_t& out_packed) noexcept
{
    text = wave3_trim(text);
    if (!text.empty() && (text.front() == 'v' || text.front() == 'V'))
        text.remove_prefix(1u);
    uint32_t parts[3]{0u, 0u, 0u};
    int idx = 0;
    size_t pos = 0u;
    while (pos < text.size() && idx < 3) {
        size_t dot = text.find('.', pos);
        if (dot == std::string_view::npos)
            dot = text.size();
        const std::string_view seg = text.substr(pos, dot - pos);
        if (seg.empty())
            return false;
        uint32_t val = 0u;
        const auto res = std::from_chars(seg.data(), seg.data() + seg.size(), val, 10);
        if (res.ec != std::errc{} || res.ptr != seg.data() + seg.size() || val > 255u)
            return false;
        parts[idx++] = val;
        if (dot == text.size())
            break;
        pos = dot + 1u;
    }
    if (idx < 2)
        return false;
    out_packed = (parts[0] << 16u) | (parts[1] << 8u) | parts[2];
    return true;
}

bool wave3_tool_exists(const std::filesystem::path& self_dir, std::string_view tool_utf8)
{
    const std::wstring tool_w = wave3_utf8_to_wide(tool_utf8);
    if (tool_w.empty())
        return false;
    std::error_code ec;
    const std::filesystem::path rel(tool_w);
    if (rel.is_absolute())
        return std::filesystem::is_regular_file(rel, ec) && !ec;

    if (!self_dir.empty()) {
        const std::filesystem::path candidates[] = {
            self_dir / rel,
            self_dir / L"mods" / rel,
            self_dir / L"plugins" / rel,
        };
        for (const auto& c : candidates) {
            ec.clear();
            if (std::filesystem::is_regular_file(c, ec) && !ec)
                return true;
        }
    }
    return SearchPathW(nullptr, tool_w.c_str(), nullptr, 0u, nullptr, nullptr) != 0u;
}

std::string wave3_evaluate_plugin_manifest(const std::filesystem::path& self_dir,
                                           std::string_view plugin_name)
{
    try {
        const std::filesystem::path p(wave3_utf8_to_wide(plugin_name));
        std::wstring stem = p.stem().wstring();
        if (stem.empty())
            stem = p.filename().wstring();
        const std::wstring manifest_name = stem + L".manifest.ini";

        std::vector<std::filesystem::path> dirs;
        if (p.has_parent_path())
            dirs.push_back(p.parent_path());
        if (!self_dir.empty()) {
            dirs.push_back(self_dir);
            dirs.push_back(self_dir / L"plugins");
            dirs.push_back(self_dir / L"mods");
        }

        std::filesystem::path manifest_path;
        for (const auto& d : dirs) {
            std::error_code ec;
            const auto cand = d / manifest_name;
            if (std::filesystem::is_regular_file(cand, ec) && !ec) {
                manifest_path = cand;
                break;
            }
        }
        if (manifest_path.empty())
            return "plugin manifest requirements not met";

        std::ifstream ifs(manifest_path, std::ios::binary);
        if (!ifs.is_open())
            return "plugin manifest requirements not met";

        std::string min_vh;
        std::string exports_val;
        std::string tools_val;
        bool in_plugin_section = false;
        std::string line;
        size_t total_bytes = 0u;
        while (std::getline(ifs, line)) {
            total_bytes += line.size() + 1u;
            if (total_bytes > 65536u)
                break;
            std::string_view sv = wave3_trim(line);
            if (sv.size() >= 3u && static_cast<unsigned char>(sv[0]) == 0xEFu &&
                static_cast<unsigned char>(sv[1]) == 0xBBu &&
                static_cast<unsigned char>(sv[2]) == 0xBFu) {
                sv.remove_prefix(3u);
                sv = wave3_trim(sv);
            }
            if (sv.empty() || sv.front() == ';' || sv.front() == '#')
                continue;
            if (sv.front() == '[' && sv.back() == ']') {
                const std::string sec = wave3_ascii_lower(wave3_trim(sv.substr(1u, sv.size() - 2u)));
                in_plugin_section = (sec == "plugin");
                continue;
            }
            if (!in_plugin_section)
                continue;
            const size_t eq = sv.find('=');
            if (eq == std::string_view::npos)
                continue;
            const std::string key = wave3_ascii_lower(wave3_trim(sv.substr(0u, eq)));
            std::string_view val = sv.substr(eq + 1u);
            if (const size_t semi = val.find(';'); semi != std::string_view::npos)
                val = val.substr(0u, semi);
            val = wave3_trim(val);
            if (key == "min_vicehook")
                min_vh.assign(val);
            else if (key == "exports")
                exports_val.assign(val);
            else if (key == "tools")
                tools_val.assign(val);
        }

        std::vector<std::string> reasons;
        if (!min_vh.empty()) {
            uint32_t need_ver = 0u;
            const uint32_t have_ver = getHookVersion();
            if (wave3_parse_semver(min_vh, need_ver) && need_ver > have_ver) {
                char ver_buf[64]{};
                std::snprintf(ver_buf, sizeof(ver_buf), "%u.%u.%u",
                              (have_ver >> 16u) & 0xFFu,
                              (have_ver >> 8u) & 0xFFu,
                              have_ver & 0xFFu);
                reasons.push_back("needs ViceHook " + min_vh + " or newer (this is " + ver_buf + ")");
            }
        }

        if (!exports_val.empty()) {
            const HMODULE self_mod = wave3_self_module();
            std::vector<std::string> missing_exports;
            size_t pos = 0u;
            while (pos < exports_val.size()) {
                size_t comma = exports_val.find(',', pos);
                if (comma == std::string::npos)
                    comma = exports_val.size();
                const std::string_view sym = wave3_trim(
                    std::string_view(exports_val).substr(pos, comma - pos));
                if (!sym.empty()) {
                    const std::string sym_str(sym);
#ifdef VISE_VH_PENGVIN
                    if (!vise::compat::vh_platform::has_exported_symbol(sym_str.c_str()))
                        missing_exports.push_back(sym_str);
#else
                    if (!self_mod || GetProcAddress(self_mod, sym_str.c_str()) == nullptr)
                        missing_exports.push_back(sym_str);
#endif
                }
                if (comma == exports_val.size())
                    break;
                pos = comma + 1u;
            }
            if (!missing_exports.empty()) {
                std::string msg = "missing exports: ";
                for (size_t i = 0u; i < missing_exports.size(); ++i) {
                    if (i > 0u)
                        msg += ", ";
                    msg += missing_exports[i];
                }
                reasons.push_back(std::move(msg));
            }
        }

        if (!tools_val.empty()) {
            size_t pos = 0u;
            while (pos < tools_val.size()) {
                size_t comma = tools_val.find(',', pos);
                if (comma == std::string::npos)
                    comma = tools_val.size();
                const std::string_view tool = wave3_trim(
                    std::string_view(tools_val).substr(pos, comma - pos));
                if (!tool.empty() && !wave3_tool_exists(self_dir, tool))
                    reasons.push_back("needs " + std::string(tool) + ", which isn't here");
                if (comma == tools_val.size())
                    break;
                pos = comma + 1u;
            }
        }

        if (reasons.empty())
            return "plugin manifest requirements not met";

        std::string joined;
        for (size_t i = 0u; i < reasons.size(); ++i) {
            if (i > 0u)
                joined += "; ";
            joined += reasons[i];
        }
        return joined;
    } catch (...) {
        return "plugin manifest requirements not met";
    }
}

// ---- Minimal STORE-mode PKZIP Writer & Redactor for supportBundle (0.21.0) -

uint32_t wave3_crc32(const uint8_t* data, size_t len) noexcept
{
    uint32_t crc = 0xFFFFFFFFu;
    for (size_t i = 0u; i < len; ++i) {
        crc ^= static_cast<uint32_t>(data[i]);
        for (int bit = 0; bit < 8; ++bit)
            crc = (crc >> 1u) ^ (0xEDB88320u & (0u - (crc & 1u)));
    }
    return ~crc;
}

class Wave3ZipWriter {
public:
    struct CentralEntry {
        std::string name;
        uint32_t crc32 = 0u;
        uint32_t size = 0u;
        uint32_t local_offset = 0u;
        uint16_t dos_time = 0u;
        uint16_t dos_date = 0u;
    };

    static void dos_now(uint16_t& out_time, uint16_t& out_date) noexcept
    {
        SYSTEMTIME st{};
        GetLocalTime(&st);
        const uint16_t yr = st.wYear >= 1980u ? static_cast<uint16_t>(st.wYear - 1980u) : 0u;
        out_date = static_cast<uint16_t>(((yr & 0x7Fu) << 9u) | ((st.wMonth & 0x0Fu) << 5u) | (st.wDay & 0x1Fu));
        out_time = static_cast<uint16_t>(((st.wHour & 0x1Fu) << 11u) | ((st.wMinute & 0x3Fu) << 5u) | ((st.wSecond / 2u) & 0x1Fu));
    }

    bool add_entry(std::string_view name, std::string_view payload)
    {
        if (name.empty() || name.size() > 0xFFFFu || payload.size() > 0x7FFFFFFFu)
            return false;
        if (buf_.size() > 0x7FFFFFFFu - payload.size() - name.size() - 128u)
            return false;

        uint16_t dt = 0u;
        uint16_t dd = 0u;
        dos_now(dt, dd);

        const uint32_t crc = wave3_crc32(reinterpret_cast<const uint8_t*>(payload.data()), payload.size());
        const uint32_t sz = static_cast<uint32_t>(payload.size());
        const uint32_t local_off = static_cast<uint32_t>(buf_.size());

        // Local File Header (30 bytes + name + data)
        put_u32(0x04034B50u); // signature
        put_u16(20u);         // version needed (2.0)
        put_u16(0x0800u);     // UTF-8 filename flag
        put_u16(0u);          // method 0 = STORE
        put_u16(dt);
        put_u16(dd);
        put_u32(crc);
        put_u32(sz);
        put_u32(sz);
        put_u16(static_cast<uint16_t>(name.size()));
        put_u16(0u);          // extra len
        buf_.insert(buf_.end(), name.begin(), name.end());
        buf_.insert(buf_.end(), payload.begin(), payload.end());

        entries_.push_back(CentralEntry{std::string(name), crc, sz, local_off, dt, dd});
        return true;
    }

    bool write_file(const std::filesystem::path& path)
    {
        if (entries_.size() > 0xFFFFu)
            return false;
        const uint32_t cd_offset = static_cast<uint32_t>(buf_.size());
        for (const auto& e : entries_) {
            put_u32(0x02014B50u); // central dir signature
            put_u16(20u);         // version made by
            put_u16(20u);         // version needed
            put_u16(0x0800u);     // UTF-8 filename flag
            put_u16(0u);          // method 0 = STORE
            put_u16(e.dos_time);
            put_u16(e.dos_date);
            put_u32(e.crc32);
            put_u32(e.size);
            put_u32(e.size);
            put_u16(static_cast<uint16_t>(e.name.size()));
            put_u16(0u);          // extra len
            put_u16(0u);          // comment len
            put_u16(0u);          // disk number start
            put_u16(0u);          // internal attrs
            put_u32(0u);          // external attrs
            put_u32(e.local_offset);
            buf_.insert(buf_.end(), e.name.begin(), e.name.end());
        }
        const uint32_t cd_size = static_cast<uint32_t>(buf_.size()) - cd_offset;
        const uint16_t count = static_cast<uint16_t>(entries_.size());

        // End of Central Directory (22 bytes)
        put_u32(0x06054B50u);
        put_u16(0u);
        put_u16(0u);
        put_u16(count);
        put_u16(count);
        put_u32(cd_size);
        put_u32(cd_offset);
        put_u16(0u);

        std::ofstream ofs(path, std::ios::binary | std::ios::trunc);
        if (!ofs.is_open())
            return false;
        if (!buf_.empty())
            ofs.write(reinterpret_cast<const char*>(buf_.data()), static_cast<std::streamsize>(buf_.size()));
        ofs.flush();
        return ofs.good();
    }

private:
    void put_u16(uint16_t v)
    {
        buf_.push_back(static_cast<uint8_t>(v & 0xFFu));
        buf_.push_back(static_cast<uint8_t>((v >> 8u) & 0xFFu));
    }

    void put_u32(uint32_t v)
    {
        buf_.push_back(static_cast<uint8_t>(v & 0xFFu));
        buf_.push_back(static_cast<uint8_t>((v >> 8u) & 0xFFu));
        buf_.push_back(static_cast<uint8_t>((v >> 16u) & 0xFFu));
        buf_.push_back(static_cast<uint8_t>((v >> 24u) & 0xFFu));
    }

    std::vector<uint8_t> buf_;
    std::vector<CentralEntry> entries_;
};

std::string wave3_replace_ci(std::string_view input,
                             std::string_view needle_lower,
                             std::string_view replacement)
{
    if (needle_lower.empty() || input.size() < needle_lower.size())
        return std::string(input);
    const std::string lowered = wave3_ascii_lower(input);
    std::string out;
    out.reserve(input.size());
    size_t pos = 0u;
    while (pos < input.size()) {
        const size_t hit = lowered.find(needle_lower, pos);
        if (hit == std::string::npos) {
            out.append(input.substr(pos));
            break;
        }
        out.append(input.substr(pos, hit - pos));
        out.append(replacement);
        pos = hit + needle_lower.size();
    }
    return out;
}

std::string wave3_redact_userprofile(std::string_view text)
{
    wchar_t prof_w[32768]{};
    const DWORD len = GetEnvironmentVariableW(L"USERPROFILE", prof_w, static_cast<DWORD>(std::size(prof_w)));
    if (len == 0u || len >= std::size(prof_w))
        return std::string(text);
    std::string prof = wave3_wide_to_utf8(std::wstring_view(prof_w, len));
    while (!prof.empty() && (prof.back() == '\\' || prof.back() == '/'))
        prof.pop_back();
    if (prof.empty())
        return std::string(text);

    std::string prof_bs_lower = wave3_ascii_lower(prof);
    std::string prof_fs_lower = prof_bs_lower;
    for (char& ch : prof_fs_lower) {
        if (ch == '\\')
            ch = '/';
    }

    std::string redacted = wave3_replace_ci(text, prof_bs_lower, "%USERPROFILE%");
    if (prof_fs_lower != prof_bs_lower)
        redacted = wave3_replace_ci(redacted, prof_fs_lower, "%USERPROFILE%");
    return redacted;
}

bool wave3_read_file_tail(const std::filesystem::path& path, size_t max_bytes, std::string& out)
{
    std::error_code ec;
    if (std::filesystem::is_symlink(path, ec) || ec)
        return false;
    if (!std::filesystem::is_regular_file(path, ec) || ec)
        return false;
    std::ifstream ifs(path, std::ios::binary | std::ios::ate);
    if (!ifs.is_open())
        return false;
    const std::streamoff total = ifs.tellg();
    if (total < 0)
        return false;
    const size_t total_sz = static_cast<size_t>(total);
    const size_t take = std::min(total_sz, max_bytes);
    const std::streamoff offset = static_cast<std::streamoff>(total_sz - take);
    ifs.seekg(offset, std::ios::beg);
    out.assign(take, '\0');
    if (take > 0u && !ifs.read(out.data(), static_cast<std::streamsize>(take)))
        return false;
    return true;
}

void wave3_append_file_listing_line(const std::filesystem::path& root,
                                    const std::filesystem::path& file_path,
                                    std::string& out)
{
    WIN32_FILE_ATTRIBUTE_DATA fad{};
    if (!GetFileAttributesExW(file_path.c_str(), GetFileExInfoStandard, &fad))
        return;
    const uint64_t fsize = (static_cast<uint64_t>(fad.nFileSizeHigh) << 32u) |
                           static_cast<uint64_t>(fad.nFileSizeLow);
    SYSTEMTIME st{};
    FileTimeToSystemTime(&fad.ftLastWriteTime, &st);
    std::error_code ec;
    const auto rel = std::filesystem::relative(file_path, root, ec);
    std::string rel_utf8 = wave3_wide_to_utf8((ec ? file_path.filename() : rel).wstring());
    for (char& ch : rel_utf8) {
        if (ch == '\\')
            ch = '/';
    }
    char meta[96]{};
    std::snprintf(meta, sizeof(meta), "%04u-%02u-%02u %02u:%02u:%02uZ  %12llu  ",
                  static_cast<unsigned>(st.wYear),
                  static_cast<unsigned>(st.wMonth),
                  static_cast<unsigned>(st.wDay),
                  static_cast<unsigned>(st.wHour),
                  static_cast<unsigned>(st.wMinute),
                  static_cast<unsigned>(st.wSecond),
                  static_cast<unsigned long long>(fsize));
    out += meta;
    out += rel_utf8;
    out += '\n';
}

// ---- drawGameText Font Mapping (0.21.0) ------------------------------------

int wave3_resolve_game_font(const char* font_name) noexcept
{
    if (!font_name || font_name[0] == '\0')
        return 0;
    try {
        std::string_view sv = wave3_trim(font_name);
        if (sv.empty() || sv.size() > 128u)
            return 0;
        const std::string lower = wave3_ascii_lower(sv);
        {
            auto& st = wave3_state();
            std::scoped_lock lock(st.mutex);
            if (const auto it = st.font_cache.find(lower); it != st.font_cache.end())
                return it->second;
        }

        int resolved = -1;
        // Prefer an actually installed family matching the requested name if present,
        // but never pass path separators / drive prefixes into createFont().
        const bool looks_like_path =
            sv.find('\\') != std::string_view::npos ||
            sv.find('/') != std::string_view::npos ||
            sv.find(':') != std::string_view::npos;
        const int custom = looks_like_path ? -1 : createFont(std::string(sv).c_str(), 0, FALSE);
        if (custom >= 64) {
            resolved = custom;
        } else if (lower.find("pricedown") != std::string::npos ||
                   lower.find("heavy") != std::string::npos ||
                   lower.find("black") != std::string::npos ||
                   lower.find("poster") != std::string::npos ||
                   lower.find("impact") != std::string::npos) {
            resolved = 1; // Impact
        } else if (lower.find("condensed_bold") != std::string::npos ||
                   lower.find("cond_bold") != std::string::npos ||
                   lower.find("condensed") != std::string::npos ||
                   lower.find("futura") != std::string::npos ||
                   lower.find("chalet") != std::string::npos ||
                   lower.find("helvetica") != std::string::npos) {
            resolved = 2; // Bahnschrift Bold Condensed
        } else if (lower.find("bold") != std::string::npos ||
                   lower.find("semibold") != std::string::npos ||
                   lower.find("medium") != std::string::npos ||
                   lower.find("art_deco") != std::string::npos) {
            resolved = 3; // Bahnschrift SemiBold SemiCondensed
        } else if (lower.find("light") != std::string::npos ||
                   lower.find("regular") != std::string::npos ||
                   lower.find("book") != std::string::npos ||
                   lower.find("thin") != std::string::npos ||
                   lower.find("plain") != std::string::npos) {
            resolved = 4; // Bahnschrift Light
        } else if (lower.find("serif") != std::string::npos ||
                   lower.find("georgia") != std::string::npos ||
                   lower.find("times") != std::string::npos ||
                   lower.find("garamond") != std::string::npos ||
                   lower.find("cambria") != std::string::npos) {
            resolved = 5; // Georgia
        } else {
            resolved = 0; // Segoe UI SemiBold
        }

        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);
        if (st.font_cache.size() < kWave3MaxFontCache)
            st.font_cache.emplace(lower, resolved);
        return resolved;
    } catch (...) {
        return 0;
    }
}

// ---- Lifecycle Wiring (feature / tick / cleanup) ---------------------------

int wave3_feature(const char* name) noexcept
{
    if (!name || name[0] == '\0')
        return -2;
    if (!std::strcmp(name, "drawGameText") ||
        !std::strcmp(name, "getPluginNeeds") ||
        !std::strcmp(name, "supportBundle")) {
        return 1;
    }
    if (!std::strcmp(name, "vehiclePlateGet"))
        return nativeExists(vise::core::get_vehicle_plate_text_hash) ? 1 : 0;
    if (!std::strcmp(name, "vehiclePlateSet"))
        return nativeExists(vise::core::set_vehicle_plate_text_hash) ? 1 : 0;
    if (!std::strcmp(name, "paintNearest"))
        return wave3_paint_backend_present() ? 1 : 0;
    if (!std::strcmp(name, "vehiclePaintNearest")) {
        return (wave3_paint_backend_present() &&
                nativeExists(vise::natives::VEHICLE::_ADD_MOD_ITEM_TO_VEHICLE) &&
                nativeExists(vise::natives::VEHICLE::_GET_VEHICLE_MOD_ITEM_SLOT))
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "cameraViewMode") || !std::strcmp(name, "cameraViewModeSet")) {
#ifdef VISE_VH_PENGVIN
        return 0;
#else
        if (is_live_game_session()) {
            auto& st = wave3_state();
            std::scoped_lock lock(st.mutex);
            return wave3_cam_probe_live_locked(st.cam) ? 1 : 0;
        }
        return wave3_cam_native_fallback_available() ? 1 : 0;
#endif
    }
    if (!std::strcmp(name, "vehiclePedal"))
        return nativeExists(vise::natives::VEHICLE::_SET_VEHICLE_CONTROL_INPUT_FLOAT) ? 1 : 0;
    return -2;
}

void wave3_tick() noexcept
{
    auto& state = wave3_state();
    // bridge_tick() always executes on the game's script thread.
    // Only an off-script cache miss requests a scan. A failed probe must
    // not schedule another full title catalog walk on every retry interval.
    if (state.paint_requested.exchange(false, std::memory_order_acq_rel))
        wave3_ensure_paints_loaded(false, true);

    // 2. Step cameraViewModeSet holds / restore.
    if (state.cam_tick_active.load(std::memory_order_acquire)) {
        int native_hold_mode = -1;
        bool drain_native_restore = false;
        {
            std::scoped_lock lock(state.mutex);
            if (is_live_game_session()) {
                if (state.cam.live_patched || state.cam.desired_mode != -1 || state.cam.live_restoring)
                    wave3_cam_step_live_locked(state.cam);
            } else if (state.cam.desired_mode == 0 || state.cam.desired_mode == 2) {
                native_hold_mode = state.cam.desired_mode;
                state.cam.pending_native_restore = false;
            } else if (state.cam.pending_native_restore) {
                drain_native_restore = true;
                state.cam.pending_native_restore = false;
            }
            wave3_sync_cam_active_locked(state);
        }
        if (wave3_cam_native_fallback_available()) {
            if (native_hold_mode != -1) {
                vise_native_ctx_v1 call{};
                (void)invoke_game_ctx(vise::natives::CAMERA::SET_FOLLOW_PED_CAM_VIEW_MODE,
                                      {static_cast<uint64_t>(static_cast<uint32_t>(native_hold_mode))}, call);
            } else if (drain_native_restore) {
                vise_native_ctx_v1 call{};
                (void)invoke_game_ctx(vise::natives::CAMERA::SET_FOLLOW_PED_CAM_VIEW_MODE, {0u}, call);
                if (nativeExists(vise::natives::CAMERA::_CLEAR_FOLLOW_PED_CAM_VIEW_MODE)) {
                    vise_native_ctx_v1 clear_call{};
                    (void)invoke_game_ctx(vise::natives::CAMERA::_CLEAR_FOLLOW_PED_CAM_VIEW_MODE, {}, clear_call);
                }
            }
        }
    }

    // 3. Step vehiclePedal timed holds.
    if (!state.pedal_holds_active.load(std::memory_order_acquire))
        return;
    if (!nativeExists(vise::natives::VEHICLE::_SET_VEHICLE_CONTROL_INPUT_FLOAT))
        return;
    const uint64_t now = wave3_now_ms();
    std::vector<Wave3PedalHold> active;
    try {
        std::scoped_lock lock(state.mutex);
        std::erase_if(state.pedal_holds, [now](const Wave3PedalHold& h) { return now >= h.expires_ms; });
        state.pedal_holds_active.store(!state.pedal_holds.empty(), std::memory_order_release);
        active = state.pedal_holds;
    } catch (...) {
        return;
    }

    std::vector<std::pair<uint64_t, uint64_t>> dead_vehicles;
    for (const auto& h : active) {
        const Vehicle v{h.veh_a, h.veh_b};
        if (!is_vehicle(v)) {
            dead_vehicles.emplace_back(h.veh_a, h.veh_b);
            continue;
        }
        const uint32_t key = (h.pedal == VH_PEDAL_GAS) ? kWave3PedalKeyGas : kWave3PedalKeyBrake;
        vise_native_ctx_v1 call{};
        (void)invoke_game_ctx(vise::natives::VEHICLE::_SET_VEHICLE_CONTROL_INPUT_FLOAT,
                              {v.a, v.b, static_cast<uint64_t>(key),
                               static_cast<uint64_t>(f32_to_bits(h.value)), 0u},
                              call);
    }
    if (!dead_vehicles.empty()) {
        std::scoped_lock lock(state.mutex);
        std::erase_if(state.pedal_holds, [&](const Wave3PedalHold& h) {
            return std::ranges::any_of(dead_vehicles, [&](const auto& d) {
                return d.first == h.veh_a && d.second == h.veh_b;
            });
        });
        state.pedal_holds_active.store(!state.pedal_holds.empty(), std::memory_order_release);
    }
}

void wave3_cleanup(HMODULE owner) noexcept
{
    bool restore_native_cam = false;
    {
        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);

        // Clean pedal holds
        if (owner == nullptr) {
            st.pedal_holds.clear();
        } else {
            std::erase_if(st.pedal_holds, [owner](const Wave3PedalHold& h) { return h.owner == owner; });
        }
        st.pedal_holds_active.store(!st.pedal_holds.empty(), std::memory_order_release);

        // Clean camera view mode overrides
        if (owner == nullptr) {
            if (st.cam.live_component != 0u &&
                (st.cam.live_applied || st.cam.live_restoring || st.cam.desired_mode != -1) &&
                wave3_cam_is_valid_comp_locked(st.cam, st.cam.live_component)) {
                (void)wave3_cam_write_i32(st.cam.live_component + kWave3CamRequestOff, st.cam.live_saved_req);
            }
            wave3_cam_disarm_locked(st.cam);
            if (!is_live_game_session() && st.cam.desired_mode != -1)
                restore_native_cam = true;
            st.cam.live_probe = 0;
            st.cam.live_faulted = false;
            st.cam.live_applied = false;
            st.cam.live_restoring = false;
            st.cam.live_base = 0u;
            st.cam.live_component = 0u;
            st.cam.live_saved_req = -1;
            st.cam.desired_mode = -1;
            st.cam.pending_native_restore = false;
            st.cam.owner = nullptr;

            // Clear caches on full detach/shutdown
            for (auto& b : st.paint_slots)
                b.clear();
            st.paint_loaded = false;
            st.paint_requested.store(false, std::memory_order_release);
            st.paint_loaded_fast.store(false, std::memory_order_release);
            st.last_paint_probe_ms = 0u;
            st.font_cache.clear();
            st.derived_style_cache.clear();
        } else if (st.cam.owner == owner && st.cam.desired_mode != -1) {
            st.cam.desired_mode = -1;
            st.cam.owner = nullptr;
            if (is_live_game_session()) {
                wave3_cam_disarm_locked(st.cam);
                if (st.cam.live_applied && st.cam.live_component != 0u &&
                    wave3_cam_is_valid_comp_locked(st.cam, st.cam.live_component)) {
                    st.cam.live_restoring = true;
                    st.cam.live_restore_deadline_ms = wave3_now_ms() + kWave3CamRestoreTimeoutMs;
                    (void)wave3_cam_write_i32(st.cam.live_component + kWave3CamRequestOff, 0);
                }
            } else {
                restore_native_cam = true;
            }
        }
        wave3_sync_cam_active_locked(st);
    }

    const DWORD script_tid = runtime().script_thread_id.load(std::memory_order_acquire);
    const bool on_script_thread = script_context() || (script_tid != 0u && script_tid == GetCurrentThreadId());
    if (restore_native_cam && wave3_cam_native_fallback_available()) {
        bool restored = false;
        if (on_script_thread) {
            vise_native_ctx_v1 call{};
            if (invoke_game_ctx(vise::natives::CAMERA::SET_FOLLOW_PED_CAM_VIEW_MODE, {0u}, call)) {
                restored = true;
                if (nativeExists(vise::natives::CAMERA::_CLEAR_FOLLOW_PED_CAM_VIEW_MODE)) {
                    vise_native_ctx_v1 clear_call{};
                    (void)invoke_game_ctx(vise::natives::CAMERA::_CLEAR_FOLLOW_PED_CAM_VIEW_MODE, {}, clear_call);
                }
            }
        }
        if (!restored && owner != nullptr) {
            auto& st = wave3_state();
            std::scoped_lock lock(st.mutex);
            if (st.cam.desired_mode == -1)
                st.cam.pending_native_restore = true;
            wave3_sync_cam_active_locked(st);
        }
    }
}

} // namespace

// ---- Vehicle License Plates (0.21.0) ---------------------------------------

VH_API BOOL vehiclePlateGet(Vehicle v, char* out, int cap)
{
    if (out && cap > 0)
        out[0] = '\0';
    if (!script_context() || !v.valid() || !out || cap < 9 ||
        !nativeExists(vise::core::get_vehicle_plate_text_hash)) {
        return FALSE;
    }

    char buf[16]{};
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::core::get_vehicle_plate_text_hash,
                         {v.a, v.b, reinterpret_cast<uint64_t>(buf), static_cast<uint64_t>(sizeof(buf))},
                         call) ||
        call.return_count == 0u) {
        return FALSE;
    }
    const int len = static_cast<int>(static_cast<int32_t>(call.returns[0]));
    if (len <= 0 || len > 8)
        return FALSE;
    std::memcpy(out, buf, static_cast<size_t>(len));
    out[len] = '\0';
    return TRUE;
}

VH_API BOOL vehiclePlateSet(Vehicle v, const char* text)
{
    if (!script_context() || !v.valid() || !text ||
        !nativeExists(vise::core::set_vehicle_plate_text_hash)) {
        return FALSE;
    }

    char norm[9]{' ', ' ', ' ', ' ', ' ', ' ', ' ', ' ', '\0'};
    size_t len = 0u;
    for (; text[len] != '\0'; ++len) {
        if (len >= 8u)
            return FALSE;
        const char ch = text[len];
        if (ch >= 'a' && ch <= 'z') {
            norm[len] = static_cast<char>(ch - 'a' + 'A');
        } else if ((ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == ' ') {
            norm[len] = ch;
        } else {
            return FALSE;
        }
    }
    if (len == 0u)
        return FALSE;

    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::core::set_vehicle_plate_text_hash,
                         {v.a, v.b, reinterpret_cast<uint64_t>(norm)}, call) ||
        call.return_count == 0u || call.returns[0] == 0u) {
        return FALSE;
    }
    return TRUE;
}

// ---- Game-Font Styled Text (0.21.0) ----------------------------------------

VH_API void drawGameText(const char* font, const char* utf8,
                         float x, float y, float w, float h, int style)
{
    if (!font || font[0] == '\0' || !utf8 || utf8[0] == '\0' || style < 0)
        return;
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        std::fabs(x) > 1.0e6f || std::fabs(y) > 1.0e6f ||
        std::fabs(w) > 1.0e6f || std::fabs(h) > 1.0e6f) {
        return;
    }

    vise::compat::ViceHookTextStyle desc{};
    if (!vise::compat::vicehook_get_text_style(style, desc))
        return;

    const int resolved_font = wave3_resolve_game_font(font);
    int effective_style = style;
    if (resolved_font != desc.font) {
        const uint64_t cache_key = (static_cast<uint64_t>(static_cast<uint32_t>(style)) << 32u) |
                                   static_cast<uint32_t>(resolved_font);
        bool found = false;
        {
            auto& st = wave3_state();
            std::scoped_lock lock(st.mutex);
            if (const auto it = st.derived_style_cache.find(cache_key);
                it != st.derived_style_cache.end()) {
                effective_style = it->second;
                found = true;
            }
        }
        if (!found) {
            vise::compat::ViceHookTextStyle derived = desc;
            derived.font = resolved_font;
            const int created = vise::compat::vicehook_create_text_style(derived);
            if (created >= 0) {
                effective_style = created;
                auto& st = wave3_state();
                std::scoped_lock lock(st.mutex);
                if (st.derived_style_cache.size() < kWave3MaxDerivedStyleCache)
                    st.derived_style_cache.emplace(cache_key, created);
            }
        }
    }

    drawTextStyled(utf8, x, y, w, h, effective_style);
}

// ---- Plugin Manifest Requirements & Support Bundle (0.21.0) ----------------

VH_API int getPluginNeeds(int index, char* out, int cap)
{
    std::string plugin_name;
    uint32_t err_code = 0u;
    std::filesystem::path self_dir;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (index < 0 || static_cast<size_t>(index) >= rt.plugins.size()) {
            return copy_utf8("", out, cap);
        }
        err_code = rt.plugins[static_cast<size_t>(index)].second;
        if (err_code != VH_PLUGIN_NEEDS && err_code != VH_PLUGIN_SET_ASIDE && err_code != VH_PLUGIN_HELD) {
            return copy_utf8("", out, cap);
        }
        plugin_name = rt.plugins[static_cast<size_t>(index)].first;
        self_dir = rt.self_dir;
    }
    if (err_code == VH_PLUGIN_SET_ASIDE || err_code == VH_PLUGIN_HELD) {
        char why[512]{};
        if (getModAside(plugin_name.c_str(), why, static_cast<int>(sizeof(why))) != 0 && why[0] != '\0')
            return copy_utf8(why, out, cap);
        return copy_utf8(err_code == VH_PLUGIN_SET_ASIDE
                             ? "set aside after a fault in an earlier run"
                             : "held out for this start only (safe mode or culprit search)",
                         out, cap);
    }
    if (self_dir.empty())
        self_dir = wave3_resolve_self_dir();
    const std::string reason = wave3_evaluate_plugin_manifest(self_dir, plugin_name);
    return copy_utf8(reason, out, cap);
}

VH_API BOOL supportBundle(char* outPath, int cap)
{
    if (outPath && cap > 0)
        outPath[0] = '\0';
    if (outPath && cap <= 0)
        return FALSE;

    try {
        std::filesystem::path self_dir;
        std::string log_path;
        std::string layer;
        std::string patterns;
        std::vector<std::pair<std::string, uint32_t>> plugins;
        {
            auto& rt = runtime();
            std::scoped_lock lock(rt.mutex);
            self_dir = rt.self_dir;
            log_path = rt.log_path;
            layer = rt.layer;
            patterns = rt.patterns;
            plugins = rt.plugins;
        }
        if (self_dir.empty())
            self_dir = wave3_resolve_self_dir();
        if (self_dir.empty())
            return FALSE;

        // 1. Build info.txt
        char build_buf[256]{};
        char game_build_buf[128]{};
        (void)getHookBuild(build_buf, static_cast<int>(sizeof(build_buf)));
        (void)getGameBuildName(game_build_buf, static_cast<int>(sizeof(game_build_buf)));
        const uint32_t vh_ver = getHookVersion();
        const uint32_t game_ver = getGameVersion();

        std::string info;
        info.reserve(2048u);
        info += "ViceHook Support Bundle (VISE Compatibility Layer)\n";
        info += "Build: ";
        info += build_buf;
        info += "\nHookVersion: ";
        {
            char vbuf[64]{};
            std::snprintf(vbuf, sizeof(vbuf), "%u.%u.%u (0x%06X)\n",
                          (vh_ver >> 16u) & 0xFFu, (vh_ver >> 8u) & 0xFFu, vh_ver & 0xFFu, vh_ver);
            info += vbuf;
        }
        {
            char gbuf[128]{};
            std::snprintf(gbuf, sizeof(gbuf), "GameVersion: %u (%s)\nNativeCount: %d\n",
                          game_ver, game_build_buf[0] ? game_build_buf : "unknown", getNativeCount());
            info += gbuf;
        }
        info += "Layer: ";
        info += layer.empty() ? "unknown" : layer;
        info += "\nPatterns: ";
        info += patterns.empty() ? "VISE engine pattern inventory unavailable" : patterns;
        info += "\nLogPath: ";
        info += log_path.empty() ? "(none)" : log_path;
        info += "\n\nPlugins (";
        info += std::to_string(plugins.size());
        info += "):\n";
        for (size_t i = 0u; i < plugins.size(); ++i) {
            char pbuf[64]{};
            std::snprintf(pbuf, sizeof(pbuf), "  [%zu] ", i);
            info += pbuf;
            info += plugins[i].first;
            if (plugins[i].second == 0u) {
                info += " (loaded)\n";
            } else if (plugins[i].second == VH_PLUGIN_NEEDS) {
                info += " (needs: ";
                info += wave3_evaluate_plugin_manifest(self_dir, plugins[i].first);
                info += ")\n";
            } else {
                char ebuf[64]{};
                std::snprintf(ebuf, sizeof(ebuf), " (error 0x%08X)\n", plugins[i].second);
                info += ebuf;
            }
        }

        // 2. Build mods.txt (non-symlink bounded walk of self_dir, plugins/, mods/)
        std::string mods_txt;
        mods_txt.reserve(2048u);
        mods_txt += "# Relative paths under ViceHook folder (non-symlink files)\n";
        size_t listed = 0u;
        constexpr size_t kMaxListedFiles = 2048u;
        {
            std::error_code ec;
            for (const auto& entry : std::filesystem::directory_iterator(self_dir, ec)) {
                if (ec || listed >= kMaxListedFiles)
                    break;
                std::error_code iec;
                if (entry.is_symlink(iec) || iec || !entry.is_regular_file(iec) || iec)
                    continue;
                const std::string ext = wave3_ascii_lower(wave3_wide_to_utf8(entry.path().extension().wstring()));
                if (ext == ".asi" || ext == ".dll" || ext == ".ini" || ext == ".log") {
                    wave3_append_file_listing_line(self_dir, entry.path(), mods_txt);
                    ++listed;
                }
            }
        }
        const std::filesystem::path scan_dirs[] = {self_dir / L"plugins", self_dir / L"mods"};
        for (const auto& dir : scan_dirs) {
            std::error_code ec;
            if (!std::filesystem::is_directory(dir, ec) || ec || std::filesystem::is_symlink(dir, ec))
                continue;
            std::filesystem::recursive_directory_iterator it(
                dir, std::filesystem::directory_options::skip_permission_denied, ec);
            std::filesystem::recursive_directory_iterator end;
            while (!ec && it != end && listed < kMaxListedFiles) {
                if (it.depth() > 4) {
                    it.disable_recursion_pending();
                } else {
                    std::error_code iec;
                    if (it->is_symlink(iec) || iec) {
                        it.disable_recursion_pending();
                    } else if (it->is_regular_file(iec) && !iec) {
                        wave3_append_file_listing_line(self_dir, it->path(), mods_txt);
                        ++listed;
                    }
                }
                it.increment(ec);
            }
        }

        Wave3ZipWriter zip;
        if (!zip.add_entry("info.txt", wave3_redact_userprofile(info)) ||
            !zip.add_entry("mods.txt", wave3_redact_userprofile(mods_txt))) {
            return FALSE;
        }

        // 3. Collect logs (last 4 MiB of active log, last 1 MiB of other logs/crash reports)
        std::unordered_set<std::string> seen_zip_names;
        std::filesystem::path active_log_canon;
        if (!log_path.empty()) {
            const std::filesystem::path lp(wave3_utf8_to_wide(log_path));
            std::string body;
            if (wave3_read_file_tail(lp, 4u * 1024u * 1024u, body)) {
                std::string fname = wave3_wide_to_utf8(lp.filename().wstring());
                if (fname.empty())
                    fname = "ViceHook.log";
                const std::string zname = "logs/" + fname;
                seen_zip_names.insert(wave3_ascii_lower(zname));
                (void)zip.add_entry(zname, wave3_redact_userprofile(body));
                std::error_code ec;
                active_log_canon = std::filesystem::weakly_canonical(lp, ec);
            }
        }

        size_t extra_logs = 0u;
        const std::filesystem::path log_dirs[] = {self_dir, self_dir / L"logs"};
        for (const auto& ldir : log_dirs) {
            std::error_code ec;
            if (!std::filesystem::is_directory(ldir, ec) || ec || std::filesystem::is_symlink(ldir, ec))
                continue;
            for (const auto& entry : std::filesystem::directory_iterator(ldir, ec)) {
                if (ec || extra_logs >= 16u)
                    break;
                std::error_code iec;
                if (entry.is_symlink(iec) || iec || !entry.is_regular_file(iec) || iec)
                    continue;
                const std::string fname = wave3_wide_to_utf8(entry.path().filename().wstring());
                const std::string lower = wave3_ascii_lower(fname);
                const bool is_log = lower.ends_with(".log");
                const bool is_crash = (lower.find("crash") != std::string::npos) &&
                                      (lower.ends_with(".txt") || lower.ends_with(".log"));
                if (!is_log && !is_crash)
                    continue;
                std::error_code cec;
                const auto canon = std::filesystem::weakly_canonical(entry.path(), cec);
                if (!active_log_canon.empty() && !cec && canon == active_log_canon)
                    continue;
                const std::string zname = "logs/" + fname;
                if (!seen_zip_names.insert(wave3_ascii_lower(zname)).second)
                    continue;
                std::string body;
                if (wave3_read_file_tail(entry.path(), 1u * 1024u * 1024u, body)) {
                    (void)zip.add_entry(zname, wave3_redact_userprofile(body));
                    ++extra_logs;
                }
            }
        }

        // 4. Collect settings files
        const wchar_t* kSettingsNames[] = {L"ViceHook.ini", L"vise.ini", L"vise_config.ini"};
        const std::filesystem::path cfg_dirs[] = {self_dir, self_dir / L"config"};
        for (const auto& cdir : cfg_dirs) {
            for (const wchar_t* sname : kSettingsNames) {
                const auto p = cdir / sname;
                std::string body;
                if (!wave3_read_file_tail(p, 256u * 1024u, body))
                    continue;
                const std::string zname = "settings/" + wave3_wide_to_utf8(sname);
                if (!seen_zip_names.insert(wave3_ascii_lower(zname)).second)
                    continue;
                (void)zip.add_entry(zname, wave3_redact_userprofile(body));
            }
        }

        // 5. Choose unique ViceHook-support-YYYYMMDD-HHMMSS.zip filename beside ViceHook.dll
        SYSTEMTIME st{};
        GetLocalTime(&st);
        wchar_t base_name[64]{};
        std::swprintf(base_name, std::size(base_name), L"ViceHook-support-%04u%02u%02u-%02u%02u%02u",
                      static_cast<unsigned>(st.wYear),
                      static_cast<unsigned>(st.wMonth),
                      static_cast<unsigned>(st.wDay),
                      static_cast<unsigned>(st.wHour),
                      static_cast<unsigned>(st.wMinute),
                      static_cast<unsigned>(st.wSecond));

        std::filesystem::path zip_path;
        for (int suffix = 0; suffix < 100; ++suffix) {
            std::wstring candidate = base_name;
            if (suffix > 0)
                candidate += L"-" + std::to_wstring(suffix);
            candidate += L".zip";
            const auto full = self_dir / candidate;
            std::error_code ec;
            if (!std::filesystem::exists(full, ec) && !ec) {
                zip_path = full;
                break;
            }
        }
        if (zip_path.empty())
            return FALSE;

        if (!zip.write_file(zip_path)) {
            std::error_code ec;
            std::filesystem::remove(zip_path, ec);
            return FALSE;
        }

        if (outPath && cap > 0) {
            const std::string utf8_path = wave3_wide_to_utf8(zip_path.wstring());
            (void)copy_utf8(utf8_path, outPath, cap);
        }
        return TRUE;
    } catch (...) {
        if (outPath && cap > 0)
            outPath[0] = '\0';
        return FALSE;
    }
}

// ---- Nearest Palette Paint by RGB (0.27.0) ---------------------------------

VH_API BOOL paintNearest(int slot, uint32_t rgb,
                         uint32_t* part, uint32_t* colour, float* distance)
{
    if (slot < 1 || slot > 5)
        return FALSE;

    if (script_context())
        wave3_ensure_paints_loaded(true, true);
    else if (!wave3_state().paint_loaded_fast.load(std::memory_order_acquire))
        wave3_state().paint_requested.store(true, std::memory_order_release);

    const uint32_t target_rgb = rgb & 0x00FFFFFFu;
    const Wave3LabColor target_lab = wave3_rgb24_to_lab(target_rgb);

    auto& st = wave3_state();
    std::scoped_lock lock(st.mutex);
    const auto& entries = st.paint_slots[static_cast<size_t>(slot - 1)];
    if (entries.empty())
        return FALSE;

    const Wave3PaintEntry* best = nullptr;
    float best_dist = std::numeric_limits<float>::infinity();
    for (const auto& entry : entries) {
        const float d = (entry.rgb24 == target_rgb) ? 0.0f : wave3_cie76(target_lab, entry.lab);
        if (!best || d < best_dist || (d == best_dist && entry.part < best->part)) {
            best = &entry;
            best_dist = d;
        }
    }
    if (!best)
        return FALSE;

    if (part)
        *part = best->part;
    if (colour)
        *colour = best->rgb24;
    if (distance)
        *distance = best_dist;
    return TRUE;
}

VH_API BOOL vehiclePaintNearest(Vehicle vehicle, int slot, uint32_t rgb,
                                uint32_t* part, uint32_t* colour, float* distance)
{
    if (!script_context() || slot < 1 || slot > 5)
        return FALSE;

    uint32_t found_part = 0u;
    uint32_t found_colour = 0u;
    float found_distance = 0.0f;
    if (!paintNearest(slot, rgb, &found_part, &found_colour, &found_distance))
        return FALSE;

    // Upstream ABI contract: outputs are written whenever a colour was found,
    // even if addVehiclePart subsequently returns FALSE.
    if (part)
        *part = found_part;
    if (colour)
        *colour = found_colour;
    if (distance)
        *distance = found_distance;

    return addVehiclePart(vehicle, found_part);
}

// ---- On-Foot Camera View Mode (0.29.2) -------------------------------------

VH_API int cameraViewMode(void)
{
    if (!script_context())
        return -2;

    if (is_live_game_session()) {
        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);
        if (!wave3_cam_probe_live_locked(st.cam))
            return -2;
        const uintptr_t comp = wave3_cam_poll_comp_locked(st.cam);
        if (comp == 0u) {
            if (!wave3_cam_arm_locked(st.cam))
                return -2;
            return -1;
        }
        int32_t mode = 0;
        if (!memRead(reinterpret_cast<const void*>(comp + kWave3CamModeOff), &mode, sizeof(mode)))
            return -1;
        return (mode == 2) ? 2 : 0;
    }

    if (!wave3_cam_native_fallback_available())
        return -2;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::CAMERA::_IS_IN_FULL_FIRST_PERSON_MODE, {}, call) ||
        call.return_count == 0u) {
        return -2;
    }
    return call.returns[0] != 0u ? 2 : 0;
}

VH_API BOOL cameraViewModeSet(int mode)
{
    if (!script_context())
        return FALSE;
    if (mode != -1 && mode != 0 && mode != 2)
        return FALSE;

    const HMODULE owner = caller_owner(_ReturnAddress());

    if (is_live_game_session()) {
        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);
        if (!wave3_cam_probe_live_locked(st.cam))
            return FALSE;
        const uintptr_t comp = wave3_cam_poll_comp_locked(st.cam);

        if (mode == -1) {
            st.cam.desired_mode = -1;
            st.cam.owner = nullptr;
            wave3_cam_disarm_locked(st.cam);
            if (comp != 0u && st.cam.live_applied) {
                st.cam.live_restoring = true;
                st.cam.live_restore_deadline_ms = wave3_now_ms() + kWave3CamRestoreTimeoutMs;
                (void)wave3_cam_write_i32(comp + kWave3CamRequestOff, 0);
            }
            wave3_sync_cam_active_locked(st);
            return TRUE;
        }

        if (comp == 0u && !wave3_cam_arm_locked(st.cam)) {
            wave3_sync_cam_active_locked(st);
            return FALSE;
        }
        st.cam.desired_mode = mode;
        st.cam.owner = owner;
        st.cam.live_restoring = false;
        if (comp != 0u) {
            if (!wave3_cam_write_i32(comp + kWave3CamRequestOff, static_cast<int32_t>(mode))) {
                st.cam.live_faulted = true;
                st.cam.live_component = 0u;
                st.cam.desired_mode = -1;
                st.cam.owner = nullptr;
                wave3_cam_disarm_locked(st.cam);
                wave3_sync_cam_active_locked(st);
                return FALSE;
            }
            st.cam.live_applied = true;
        }
        wave3_sync_cam_active_locked(st);
        return TRUE;
    }

    if (!wave3_cam_native_fallback_available())
        return FALSE;
    {
        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);
        st.cam.pending_native_restore = false;
        if (mode == -1) {
            st.cam.desired_mode = -1;
            st.cam.owner = nullptr;
        } else {
            st.cam.desired_mode = mode;
            st.cam.owner = owner;
        }
        wave3_sync_cam_active_locked(st);
    }

    vise_native_ctx_v1 call{};
    if (mode == -1) {
        (void)invoke_game_ctx(vise::natives::CAMERA::SET_FOLLOW_PED_CAM_VIEW_MODE, {0u}, call);
        if (nativeExists(vise::natives::CAMERA::_CLEAR_FOLLOW_PED_CAM_VIEW_MODE)) {
            vise_native_ctx_v1 clear_call{};
            (void)invoke_game_ctx(vise::natives::CAMERA::_CLEAR_FOLLOW_PED_CAM_VIEW_MODE, {}, clear_call);
        }
        return TRUE;
    }
    return invoke_game_ctx(vise::natives::CAMERA::SET_FOLLOW_PED_CAM_VIEW_MODE,
                           {static_cast<uint64_t>(static_cast<uint32_t>(mode))}, call)
               ? TRUE
               : FALSE;
}

// ---- Vehicle Pedal Driver Input (0.29.2) -----------------------------------

VH_API BOOL vehiclePedal(Ped vehicle, int pedal, float value, int ms)
{
    if (!script_context() || !vehicle.valid())
        return FALSE;
    if (pedal != VH_PEDAL_GAS && pedal != VH_PEDAL_BRAKE)
        return FALSE;
    if (!std::isfinite(value) || value < 0.0f || value > 1.0f)
        return FALSE;
    if (ms < 1 || ms > 200)
        return FALSE;
    if (!nativeExists(vise::natives::VEHICLE::_SET_VEHICLE_CONTROL_INPUT_FLOAT))
        return FALSE;
    if (!is_vehicle(vehicle))
        return FALSE;

    const uint32_t key = (pedal == VH_PEDAL_GAS) ? kWave3PedalKeyGas : kWave3PedalKeyBrake;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::VEHICLE::_SET_VEHICLE_CONTROL_INPUT_FLOAT,
                         {vehicle.a, vehicle.b, static_cast<uint64_t>(key),
                          static_cast<uint64_t>(f32_to_bits(value)), 0u},
                         call)) {
        return FALSE;
    }

    const uint64_t now = wave3_now_ms();
    const uint64_t expires = now + static_cast<uint64_t>(ms);
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = wave3_state();
        std::scoped_lock lock(st.mutex);
        std::erase_if(st.pedal_holds, [now](const Wave3PedalHold& h) { return now >= h.expires_ms; });
        for (auto& h : st.pedal_holds) {
            if (h.veh_a == vehicle.a && h.veh_b == vehicle.b && h.pedal == pedal) {
                h.value = value;
                h.expires_ms = expires;
                h.owner = owner;
                st.pedal_holds_active.store(true, std::memory_order_release);
                return TRUE;
            }
        }
        if (st.pedal_holds.size() < kWave3MaxPedalHolds) {
            st.pedal_holds.push_back(
                Wave3PedalHold{vehicle.a, vehicle.b, pedal, value, expires, owner});
        }
        st.pedal_holds_active.store(!st.pedal_holds.empty(), std::memory_order_release);
    } catch (...) {
    }
    return TRUE;
}
