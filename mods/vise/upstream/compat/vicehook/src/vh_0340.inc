// ViceHook 0.34.0 compatibility implementations (0.21.0 screenshots, 0.31.0 - 0.34.0 SDK).
// Included at the end of vicehook_dll.cpp to share runtime(), script_context(),
// invoke_game_ctx(), anim_pose_api(), ext020_state(), ext030_state(), and overlay/raster helpers.

#ifndef PW_CLIENTONLY
#  define PW_CLIENTONLY 0x00000001u
#endif
#ifndef PW_RENDERFULLCONTENT
#  define PW_RENDERFULLCONTENT 0x00000002u
#endif

namespace {

constexpr uint32_t kVh0340KnownPadMask =
    0xF3FFu | VH_PADMASK_LT | VH_PADMASK_RT | VH_PADMASK_LEFT_STICK | VH_PADMASK_RIGHT_STICK;
constexpr uint32_t kVh0340PadStartBit = 0x0010u;
constexpr uint32_t kVh0340PadButtonBits = 0xF3FFu;
constexpr uint32_t kVh0340PadNavBits = 0x300Fu;
constexpr size_t kVh0340MaxCapturePending = 8u;
constexpr size_t kVh0340MaxCaptureHistory = 256u;
constexpr uint64_t kVh0340CaptureTimeoutMs = 10000u;
constexpr size_t kVh0340MaxModLogLineBytes = 1024u * 1024u;
constexpr uint64_t kVh0340ModLogRotateBytes = 1024ull * 1024ull;
constexpr size_t kVh0340MaxModLogQueue = 2048u;

struct CaptureJob {
    int id = 0;
    std::filesystem::path target_path;
    bool overlay = false;
    uint64_t created_ms = 0u;
    int state = 0; // 0 waiting, 1 done, -1 failed/timed out
    bool dispatched = false;
    int (VISE_CALL* capture_frame)(void*, uint32_t*, uint32_t*, uint8_t*, uint32_t) = nullptr;
    void* capture_ctx = nullptr;
    HWND hwnd = nullptr;
    std::vector<vise::compat::CompatOverlayState::DrawCommand> overlay_cmds;
};

struct PadHoldEntry {
    HMODULE module = nullptr;
    std::string owner;
    uint32_t mask = 0u;
};

struct IniCacheEntry {
    std::vector<std::string> lines;
    std::unordered_map<std::string, std::unordered_map<std::string, std::string>> sections;
    FILETIME last_write_time{};
    uint64_t last_file_size = 0u;
    uint64_t content_hash = 0u;
    int version = 0;
    bool loaded = false;
    bool existed = false;
    bool valid_utf8 = true;
};

struct ModLogEntry {
    std::filesystem::path path;
    std::string line;
};

struct Vh0340State {
    // Capture screen state
    std::mutex capture_mu;
    std::condition_variable capture_cv;
    std::deque<CaptureJob> capture_jobs;
    std::deque<int> capture_work_ids;
    int next_capture_id = 1;
    std::thread capture_thread;
    bool capture_thread_stop = false;

    // Pad hold state
    std::mutex pad_mu;
    std::vector<PadHoldEntry> active_pad_holds;
    std::vector<PadHoldEntry> current_pad_holds;
    bool logged_start_strip = false;
    std::atomic<uint16_t> last_applied_pad_mask{0u};

    // Cached gameState
    std::mutex state_mu;
    bool state_watching = false;
    uint32_t cached_state_bits = 0u;
    uint32_t cached_state_known = 0u;
    uint64_t cached_state_ms = 0u;

    // Plugin config cache
    std::mutex config_mu;
    std::unordered_map<std::wstring, IniCacheEntry> ini_cache;
    std::atomic<uint64_t> tmp_seq{1u};

    // Async modLog worker
    std::mutex log_mu;
    std::condition_variable log_cv;
    std::deque<ModLogEntry> log_queue;
    std::unordered_map<std::wstring, uint64_t> log_dropped;
    std::thread log_thread;
    bool log_thread_stop = false;

    // Mod set-aside / held registry
    std::mutex aside_mu;
    bool setaside_loaded = false;
    std::filesystem::path setaside_loaded_dir;
    std::unordered_map<std::string, std::string> setaside_entries;
    std::unordered_map<std::string, std::string> held_entries;

    // Pause save hold
    std::mutex pause_save_mu;
    double pause_save_remaining_ms = 0.0;
    std::string pause_save_why;
    HMODULE pause_save_owner = nullptr;
    uint64_t pause_save_banner_until_ms = 0u;
    uint32_t pause_save_last_held_bits = 0u;
    std::atomic<int> pause_saves_refused{0};

    // Saves backup/restore manager
    std::mutex saves_mu;
    std::string saves_last_status;
    std::atomic<bool> saves_busy{false};
    std::thread saves_worker;
};

Vh0340State& vh0340_state()
{
    static Vh0340State state;
    return state;
}

std::string vh0340_wide_to_utf8(std::wstring_view ws)
{
    if (ws.empty())
        return {};
    const int n = WideCharToMultiByte(CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()),
                                      nullptr, 0, nullptr, nullptr);
    if (n <= 0)
        return {};
    std::string out(static_cast<size_t>(n), '\0');
    WideCharToMultiByte(CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), out.data(), n, nullptr, nullptr);
    return out;
}

bool vh0340_is_valid_utf8(std::string_view text) noexcept
{
    if (text.empty())
        return true;
    return MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                               static_cast<int>(text.size()), nullptr, 0) > 0;
}

bool vh0340_utf8_to_wide(std::string_view text, std::wstring& out)
{
    out.clear();
    if (text.empty())
        return true;
    const int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                                      static_cast<int>(text.size()), nullptr, 0);
    if (n <= 0)
        return false;
    out.assign(static_cast<size_t>(n), L'\0');
    MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                        static_cast<int>(text.size()), out.data(), n);
    return true;
}

std::string vh0340_ascii_lower(std::string_view text)
{
    std::string out;
    out.reserve(text.size());
    for (unsigned char c : text) {
        if (c >= 'A' && c <= 'Z')
            c = static_cast<unsigned char>(c + ('a' - 'A'));
        out.push_back(static_cast<char>(c));
    }
    return out;
}

std::wstring vh0340_wide_lower(std::wstring_view text)
{
    std::wstring out;
    out.reserve(text.size());
    for (wchar_t c : text) {
        if (c >= L'A' && c <= L'Z')
            c = static_cast<wchar_t>(c + (L'a' - L'A'));
        out.push_back(c);
    }
    return out;
}

std::string_view vh0340_trim(std::string_view s) noexcept
{
    while (!s.empty() && (s.front() == ' ' || s.front() == '\t'))
        s.remove_prefix(1);
    while (!s.empty() && (s.back() == ' ' || s.back() == '\t'))
        s.remove_suffix(1);
    return s;
}

bool vh0340_has_control_chars(std::string_view s, bool allow_newlines = false) noexcept
{
    for (unsigned char c : s) {
        if (allow_newlines && (c == '\r' || c == '\n' || c == '\t'))
            continue;
        if (c < 0x20u || c == 0x7Fu)
            return true;
    }
    return false;
}

bool vh0340_ends_with_ci(std::string_view s, std::string_view suffix) noexcept
{
    if (s.size() < suffix.size())
        return false;
    const size_t start = s.size() - suffix.size();
    for (size_t i = 0u; i < suffix.size(); ++i) {
        unsigned char a = static_cast<unsigned char>(s[start + i]);
        unsigned char b = static_cast<unsigned char>(suffix[i]);
        if (a >= 'A' && a <= 'Z')
            a = static_cast<unsigned char>(a + ('a' - 'A'));
        if (b >= 'A' && b <= 'Z')
            b = static_cast<unsigned char>(b + ('a' - 'A'));
        if (a != b)
            return false;
    }
    return true;
}

uint64_t vh0340_fnv1a(std::string_view data) noexcept
{
    uint64_t h = 14695981039346656037ull;
    for (unsigned char c : data) {
        h ^= static_cast<uint64_t>(c);
        h *= 1099511628211ull;
    }
    return h;
}

std::filesystem::path vh0340_self_dir()
{
    std::filesystem::path dir;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        dir = rt.self_dir;
    }
    if (dir.empty())
        dir = wave3_resolve_self_dir();
    return dir;
}

bool vh0340_atomic_write_file(const std::filesystem::path& path, std::string_view data) noexcept
{
    try {
        const uint64_t seq = vh0340_state().tmp_seq.fetch_add(1u, std::memory_order_relaxed);
        std::wstring tmp_name = path.wstring() + L".tmp." + std::to_wstring(GetCurrentProcessId()) +
                                L"." + std::to_wstring(seq);
        const HANDLE h = CreateFileW(tmp_name.c_str(), GENERIC_WRITE, 0u, nullptr, CREATE_ALWAYS,
                                     FILE_ATTRIBUTE_NORMAL, nullptr);
        if (h == INVALID_HANDLE_VALUE)
            return false;
        bool write_ok = true;
        size_t offset = 0u;
        while (offset < data.size()) {
            const DWORD chunk = static_cast<DWORD>(
                std::min<size_t>(data.size() - offset, 1024u * 1024u));
            DWORD written = 0u;
            if (!WriteFile(h, data.data() + offset, chunk, &written, nullptr) || written != chunk) {
                write_ok = false;
                break;
            }
            offset += written;
        }
        if (write_ok)
            (void)FlushFileBuffers(h);
        CloseHandle(h);
        if (!write_ok) {
            DeleteFileW(tmp_name.c_str());
            return false;
        }
        if (!MoveFileExW(tmp_name.c_str(), path.c_str(),
                         MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
            DeleteFileW(tmp_name.c_str());
            return false;
        }
        return true;
    } catch (...) {
        return false;
    }
}

// ---- Group 1: Screenshot Capture (0.21.0, GitHub Issue #507) ---------------

HWND vh0340_find_capture_window() noexcept
{
#ifdef VISE_VH_PENGVIN
    return nullptr;
#else
    auto& rt = runtime();
    const DWORD self_pid = GetCurrentProcessId();
    if (HWND owner = rt.raster.window_owner(); is_candidate_game_window(owner, self_pid, nullptr))
        return owner;
    auto& cache = game_view_cache();
    if (HWND cached = cache.game_hwnd.load(std::memory_order_relaxed);
        is_candidate_game_window(cached, self_pid, nullptr)) {
        return cached;
    }
    if (HWND fg = GetForegroundWindow(); is_candidate_game_window(fg, self_pid, nullptr))
        return fg;

    struct Search {
        DWORD pid = 0u;
        HWND best = nullptr;
        int64_t best_area = 0;
    } search{self_pid};
    (void)EnumWindows(
        [](HWND hwnd, LPARAM lp) -> BOOL {
            auto& st = *reinterpret_cast<Search*>(lp);
            RECT rc{};
            if (!is_candidate_game_window(hwnd, st.pid, &rc))
                return TRUE;
            const int64_t area = static_cast<int64_t>(rc.right - rc.left) *
                                 static_cast<int64_t>(rc.bottom - rc.top);
            if (area > st.best_area) {
                st.best = hwnd;
                st.best_area = area;
            }
            return TRUE;
        },
        reinterpret_cast<LPARAM>(&search));
    if (search.best)
        cache.game_hwnd.store(search.best, std::memory_order_relaxed);
    return search.best;
#endif
}

bool vh0340_capture_hwnd_bgra(HWND hwnd, std::vector<uint8_t>& out_bgra,
                              uint32_t& out_w, uint32_t& out_h) noexcept
{
    out_bgra.clear();
    out_w = 0u;
    out_h = 0u;
#ifdef VISE_VH_PENGVIN
    (void)hwnd;
    return false;
#else
    if (!hwnd || !IsWindow(hwnd))
        return false;
    RECT rc{};
    if (!GetClientRect(hwnd, &rc))
        return false;
    const int cw = rc.right - rc.left;
    const int ch = rc.bottom - rc.top;
    if (cw < 1 || ch < 1 || cw > 8192 || ch > 8192 ||
        static_cast<int64_t>(cw) * ch > 40 * 1024 * 1024) {
        return false;
    }

    HDC mem_dc = CreateCompatibleDC(nullptr);
    if (!mem_dc)
        return false;
    struct DcGuard {
        HDC dc = nullptr;
        ~DcGuard() { if (dc) DeleteDC(dc); }
    } dc_guard{mem_dc};

    BITMAPINFO bmi{};
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = cw;
    bmi.bmiHeader.biHeight = -ch; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    void* bits = nullptr;
    HBITMAP dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0u);
    if (!dib || !bits) {
        if (dib)
            DeleteObject(dib);
        return false;
    }
    struct DibGuard {
        HDC dc = nullptr;
        HBITMAP dib = nullptr;
        HGDIOBJ old = nullptr;
        ~DibGuard()
        {
            if (dc && old)
                SelectObject(dc, old);
            if (dib)
                DeleteObject(dib);
        }
    } dib_guard{mem_dc, dib, SelectObject(mem_dc, dib)};

    BOOL ok = PrintWindow(hwnd, mem_dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT);
    if (!ok)
        ok = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT);
    if (!ok) {
        HDC wnd_dc = GetDC(hwnd);
        if (wnd_dc) {
            ok = BitBlt(mem_dc, 0, 0, cw, ch, wnd_dc, 0, 0, SRCCOPY);
            ReleaseDC(hwnd, wnd_dc);
        }
    }
    if (!ok)
        return false;

    try {
        const size_t bytes = static_cast<size_t>(cw) * static_cast<size_t>(ch) * 4u;
        out_bgra.resize(bytes);
        std::memcpy(out_bgra.data(), bits, bytes);
        for (size_t i = 3u; i < bytes; i += 4u)
            out_bgra[i] = 0xFFu;
        out_w = static_cast<uint32_t>(cw);
        out_h = static_cast<uint32_t>(ch);
        return true;
    } catch (...) {
        out_bgra.clear();
        return false;
    }
#endif
}

void vh0340_composite_rgba_over_bgra(uint8_t* dst_bgra, uint32_t dst_w, uint32_t dst_h,
                                     const uint8_t* src_rgba, uint32_t src_w, uint32_t src_h) noexcept
{
    if (!dst_bgra || !src_rgba || dst_w == 0u || dst_h == 0u || src_w == 0u || src_h == 0u)
        return;
    for (uint32_t y = 0u; y < dst_h; ++y) {
        const uint32_t sy = (src_h == dst_h) ? y : static_cast<uint32_t>((static_cast<uint64_t>(y) * src_h) / dst_h);
        const uint8_t* src_row = src_rgba + static_cast<size_t>(sy) * src_w * 4u;
        uint8_t* dst_row = dst_bgra + static_cast<size_t>(y) * dst_w * 4u;
        for (uint32_t x = 0u; x < dst_w; ++x) {
            const uint32_t sx = (src_w == dst_w) ? x : static_cast<uint32_t>((static_cast<uint64_t>(x) * src_w) / dst_w);
            const uint8_t* sp = src_row + static_cast<size_t>(sx) * 4u;
            const uint32_t a = sp[3];
            if (a == 0u)
                continue;
            uint8_t* dp = dst_row + static_cast<size_t>(x) * 4u;
            if (a == 255u) {
                dp[0] = sp[2]; // B
                dp[1] = sp[1]; // G
                dp[2] = sp[0]; // R
                dp[3] = 255u;
            } else {
                const uint32_t inv = 255u - a;
                dp[0] = static_cast<uint8_t>((static_cast<uint32_t>(sp[2]) * a + static_cast<uint32_t>(dp[0]) * inv + 127u) / 255u);
                dp[1] = static_cast<uint8_t>((static_cast<uint32_t>(sp[1]) * a + static_cast<uint32_t>(dp[1]) * inv + 127u) / 255u);
                dp[2] = static_cast<uint8_t>((static_cast<uint32_t>(sp[0]) * a + static_cast<uint32_t>(dp[2]) * inv + 127u) / 255u);
                dp[3] = 255u;
            }
        }
    }
}

void vh0340_expire_captures_locked(Vh0340State& st, uint64_t now_ms) noexcept
{
    for (auto& job : st.capture_jobs) {
        if (job.state == 0 && now_ms >= job.created_ms &&
            (now_ms - job.created_ms) >= kVh0340CaptureTimeoutMs) {
            job.state = -1;
        }
    }
}

void vh0340_capture_worker_main() noexcept
{
    auto& st = vh0340_state();
    for (;;) {
        CaptureJob job{};
        bool have_job = false;
        {
            std::unique_lock lock(st.capture_mu);
            st.capture_cv.wait(lock, [&] {
                return st.capture_thread_stop || !st.capture_work_ids.empty();
            });
            if (st.capture_thread_stop && st.capture_work_ids.empty())
                return;
            const int job_id = st.capture_work_ids.front();
            st.capture_work_ids.pop_front();
            for (auto& item : st.capture_jobs) {
                if (item.id == job_id) {
                    if (item.state == 0) {
                        job = item;
                        have_job = true;
                    }
                    break;
                }
            }
        }
        if (!have_job)
            continue;

        bool ok = false;
        const uint64_t now_ms = GetTickCount64();
        if (now_ms >= job.created_ms && (now_ms - job.created_ms) < kVh0340CaptureTimeoutMs) {
            std::vector<uint8_t> bgra;
            uint32_t width = 0u;
            uint32_t height = 0u;
            bool captured = false;

            if (job.capture_frame) {
                uint32_t w = 0u;
                uint32_t h = 0u;
                if (job.capture_frame(job.capture_ctx, &w, &h, nullptr, 0u) != 0 &&
                    w >= 1u && h >= 1u && w <= 8192u && h <= 8192u &&
                    static_cast<uint64_t>(w) * h <= 40ull * 1024ull * 1024ull) {
                    try {
                        bgra.resize(static_cast<size_t>(w) * static_cast<size_t>(h) * 4u);
                        if (job.capture_frame(job.capture_ctx, &w, &h, bgra.data(),
                                              static_cast<uint32_t>(bgra.size())) != 0) {
                            width = w;
                            height = h;
                            captured = true;
                        }
                    } catch (...) {
                        captured = false;
                    }
                }
            } else if (job.hwnd) {
                captured = vh0340_capture_hwnd_bgra(job.hwnd, bgra, width, height);
            }

            if (captured && job.overlay) {
                std::vector<uint8_t> ov_rgba;
                uint32_t ov_w = 0u;
                uint32_t ov_h = 0u;
                if (!runtime().raster.copy_latest_rgba(ov_rgba, ov_w, ov_h) &&
                    !job.overlay_cmds.empty()) {
                    if (vise::compat::ViceHookRaster::paint_once(job.overlay_cmds, width, height, ov_rgba)) {
                        ov_w = width;
                        ov_h = height;
                    }
                }
                if (!ov_rgba.empty() && ov_w > 0u && ov_h > 0u)
                    vh0340_composite_rgba_over_bgra(bgra.data(), width, height, ov_rgba.data(), ov_w, ov_h);
            }

            if (captured) {
                try {
                    const uint64_t seq = st.tmp_seq.fetch_add(1u, std::memory_order_relaxed);
                    const std::wstring tmp_path = job.target_path.wstring() + L".tmp." +
                                                  std::to_wstring(GetCurrentProcessId()) + L"." +
                                                  std::to_wstring(seq);
                    if (vise::compat::vicehook_write_png_bgra(tmp_path, width, height, bgra.data())) {
                        if (MoveFileExW(tmp_path.c_str(), job.target_path.c_str(),
                                        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
                            ok = true;
                        } else {
                            DeleteFileW(tmp_path.c_str());
                        }
                    } else {
                        DeleteFileW(tmp_path.c_str());
                    }
                } catch (...) {
                    ok = false;
                }
            }
        }

        {
            std::scoped_lock lock(st.capture_mu);
            for (auto& item : st.capture_jobs) {
                if (item.id == job.id) {
                    if (item.state == 0)
                        item.state = ok ? 1 : -1;
                    item.overlay_cmds.clear();
                    break;
                }
            }
        }
    }
}

void vh0340_dispatch_captures_on_tick() noexcept
{
    auto& st = vh0340_state();
    bool need_dispatch = false;
    bool need_overlay_snapshot = false;
    {
        std::scoped_lock lock(st.capture_mu);
        vh0340_expire_captures_locked(st, GetTickCount64());
        for (const auto& job : st.capture_jobs) {
            if (job.state == 0 && !job.dispatched) {
                need_dispatch = true;
                if (job.overlay)
                    need_overlay_snapshot = true;
            }
        }
    }
    if (!need_dispatch)
        return;

    vise_vh_compat_services_v1 svc = get_services();
    const bool has_provider =
        svc.size >= offsetof(vise_vh_compat_services_v1, capture_frame) + sizeof(svc.capture_frame) &&
        svc.capture_frame != nullptr;
    HWND hwnd = has_provider ? nullptr : vh0340_find_capture_window();

    std::vector<vise::compat::CompatOverlayState::DrawCommand> overlay_cmds;
    if (need_overlay_snapshot) {
        try {
            auto& rt = runtime();
            overlay_cmds = rt.overlay.snapshot_resolved();
            append_raster_toasts(rt.overlay, overlay_cmds);
        } catch (...) {
            overlay_cmds.clear();
        }
    }

    {
        std::scoped_lock lock(st.capture_mu);
        if (!st.capture_thread.joinable()) {
            st.capture_thread_stop = false;
            try {
                st.capture_thread = std::thread(&vh0340_capture_worker_main);
            } catch (...) {
                for (auto& job : st.capture_jobs) {
                    if (job.state == 0 && !job.dispatched)
                        job.state = -1;
                }
                return;
            }
        }
        for (auto& job : st.capture_jobs) {
            if (job.state == 0 && !job.dispatched) {
                job.dispatched = true;
                job.capture_frame = has_provider ? svc.capture_frame : nullptr;
                job.capture_ctx = has_provider ? svc.ctx : nullptr;
                job.hwnd = hwnd;
                if (job.overlay)
                    job.overlay_cmds = overlay_cmds;
                try {
                    st.capture_work_ids.push_back(job.id);
                } catch (...) {
                    job.state = -1;
                }
            }
        }
    }
    st.capture_cv.notify_one();
}

void vh0340_stop_capture_worker() noexcept
{
    auto& st = vh0340_state();
    std::thread worker;
    {
        std::scoped_lock lock(st.capture_mu);
        st.capture_thread_stop = true;
        for (auto& job : st.capture_jobs) {
            if (job.state == 0)
                job.state = -1;
        }
        st.capture_work_ids.clear();
        worker = std::move(st.capture_thread);
    }
    st.capture_cv.notify_all();
    if (worker.joinable() && worker.get_id() != std::this_thread::get_id())
        worker.join();
    std::scoped_lock lock(st.capture_mu);
    st.capture_jobs.clear();
    st.capture_thread_stop = false;
}

// ---- Group 2: Pad holds & keyIsDown helpers --------------------------------

uint32_t vh0340_active_pad_hold_mask() noexcept
{
    if (!runtime().pad_holds_enabled.load(std::memory_order_acquire))
        return 0u;
    auto& st = vh0340_state();
    std::scoped_lock lock(st.pad_mu);
    uint32_t mask = 0u;
    for (const auto& h : st.active_pad_holds)
        mask |= h.mask;
    for (const auto& h : st.current_pad_holds)
        mask |= h.mask;
    return mask & ~kVh0340PadStartBit;
}

void vh0340_sync_pad_suppress_mask(bool nav_active) noexcept
{
    const uint32_t hold = vh0340_active_pad_hold_mask();
    const uint16_t effective = static_cast<uint16_t>(
        (nav_active ? kVh0340PadNavBits : 0u) | (hold & kVh0340PadButtonBits & ~kVh0340PadStartBit));
    auto& st = vh0340_state();
    const uint16_t prev = st.last_applied_pad_mask.exchange(effective, std::memory_order_acq_rel);
    if (effective != prev)
        vise::compat::set_vicehook_pad_suppress_mask(effective);
}

void vh0340_rotate_pad_holds(bool nav_active) noexcept
{
    auto& st = vh0340_state();
    {
        std::scoped_lock lock(st.pad_mu);
        st.active_pad_holds.swap(st.current_pad_holds);
        st.current_pad_holds.clear();
    }
    vh0340_sync_pad_suppress_mask(nav_active);
}

// ---- Group 3: gameState sampling helper ------------------------------------

void vh0340_sample_game_state_on_script(uint32_t& out_bits, uint32_t& out_known) noexcept
{
    uint32_t bits = 0u;
    uint32_t known = VH_STATE_MENU | VH_STATE_NOT_READY;

    auto probe_bool_native = [](uint64_t hash, uint32_t flag, uint32_t& b, uint32_t& k) noexcept {
        if (!nativeExists(hash))
            return;
        vise_native_ctx_v1 call{};
        if (invoke_game_ctx(hash, {}, call) && call.return_count >= 1u) {
            k |= flag;
            if (call.returns[0] != 0u)
                b |= flag;
        }
    };

    probe_bool_native(vise::natives::DLC::GET_IS_LOADING_SCREEN_ACTIVE, VH_STATE_LOADING, bits, known);
    probe_bool_native(vise::natives::CAMERA::IS_SCREEN_FADED_OUT, VH_STATE_FADED_OUT, bits, known);

    {
        bool fading_known = false;
        bool fading_on = false;
        if (nativeExists(vise::natives::CAMERA::IS_SCREEN_FADING_OUT)) {
            vise_native_ctx_v1 call{};
            if (invoke_game_ctx(vise::natives::CAMERA::IS_SCREEN_FADING_OUT, {}, call) &&
                call.return_count >= 1u) {
                fading_known = true;
                if (call.returns[0] != 0u)
                    fading_on = true;
            }
        }
        if (nativeExists(vise::natives::CAMERA::IS_SCREEN_FADING_IN)) {
            vise_native_ctx_v1 call{};
            if (invoke_game_ctx(vise::natives::CAMERA::IS_SCREEN_FADING_IN, {}, call) &&
                call.return_count >= 1u) {
                fading_known = true;
                if (call.returns[0] != 0u)
                    fading_on = true;
            }
        }
        if (fading_known) {
            known |= VH_STATE_FADING;
            if (fading_on)
                bits |= VH_STATE_FADING;
        }
    }

    probe_bool_native(vise::natives::STREAMING::IS_PLAYER_SWITCH_IN_PROGRESS, VH_STATE_SWITCHING, bits, known);
    probe_bool_native(vise::natives::ANIMSCENE::_IS_CUTSCENE_PLAYING, VH_STATE_CUTSCENE, bits, known);

    if (nativeExists(vise::natives::PLAYER::PLAYER_PED_ID) &&
        nativeExists(vise::natives::ENTITY::IS_ENTITY_DEAD)) {
        vise_native_ctx_v1 ped_call{};
        if (invoke_game_ctx(vise::natives::PLAYER::PLAYER_PED_ID, {}, ped_call) &&
            ped_call.return_count >= 2u) {
            const Entity ped{ped_call.returns[0], ped_call.returns[1]};
            if (ped.valid()) {
                vise_native_ctx_v1 dead_call{};
                if (invoke_game_ctx(vise::natives::ENTITY::IS_ENTITY_DEAD, {ped.a, ped.b}, dead_call) &&
                    dead_call.return_count >= 1u) {
                    known |= VH_STATE_DEAD;
                    if (dead_call.returns[0] != 0u)
                        bits |= VH_STATE_DEAD;
                }
            }
        }
    }

    {
        vise_gameui_api_v1 api{};
        if (ui_api(api) && api.available &&
            (VH_UI_HAS(api, phone_screen_state) || VH_UI_HAS(api, phone_is_open))) {
            known |= VH_STATE_PHONE;
            if (phoneScreenOpen() != FALSE)
                bits |= VH_STATE_PHONE;
        }
    }

    if (inputOwnerTop(nullptr, 0) > 0)
        bits |= VH_STATE_MENU;

    auto& st = vh0340_state();
    std::scoped_lock lock(st.state_mu);
    st.cached_state_bits = bits;
    st.cached_state_known = known;
    st.cached_state_ms = GetTickCount64();
    out_bits = bits;
    out_known = known;
}

// ---- Group 4: Plugin Config & Rolling Log helpers --------------------------

bool vh0340_is_protected_config_file(const std::filesystem::path& path) noexcept
{
    try {
        const std::string leaf = vh0340_ascii_lower(vh0340_wide_to_utf8(path.filename().wstring()));
        if (leaf.empty())
            return true;
        if (leaf == "vicehook.ini" || leaf == "vicehook.log" || leaf == "vicehook.old.log" ||
            leaf == "vicemenu.ini" || leaf == "vicemenu.log" || leaf == "vicemenu.old.log" ||
            leaf == "vise.ini" || leaf == "vise.log" || leaf == "vise.old.log" ||
            leaf == "vicehook-setaside.txt") {
            return true;
        }
        if (vh0340_ends_with_ci(leaf, ".manifest.ini"))
            return true;
        return false;
    } catch (...) {
        return true;
    }
}

bool vh0340_resolve_caller_file(const void* ret_addr, const wchar_t* ext,
                                std::filesystem::path& out_path) noexcept
{
    out_path.clear();
    HMODULE mod = nullptr;
    if (!ret_addr || !GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                             GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                         reinterpret_cast<LPCWSTR>(ret_addr), &mod) ||
        !mod) {
        return false;
    }
    wchar_t buf[MAX_PATH * 2]{};
    const DWORD len = GetModuleFileNameW(mod, buf, static_cast<DWORD>(std::size(buf)));
    if (len == 0u || len >= std::size(buf))
        return false;
    try {
        std::filesystem::path p(buf, buf + len);
        p.replace_extension(ext);
        if (vh0340_is_protected_config_file(p))
            return false;
        out_path = std::move(p);
        return true;
    } catch (...) {
        return false;
    }
}

bool vh0340_validate_explicit_path(const char* utf8_path, std::string_view required_ext,
                                   std::filesystem::path& out_path) noexcept
{
    out_path.clear();
    if (!utf8_path || utf8_path[0] == '\0')
        return false;
    const std::string_view sv(utf8_path);
    if (vh0340_has_control_chars(sv) || !vh0340_is_valid_utf8(sv))
        return false;
    if (!vh0340_ends_with_ci(sv, required_ext))
        return false;
    try {
        std::wstring wide;
        if (!vh0340_utf8_to_wide(sv, wide))
            return false;
        std::filesystem::path p(wide);
        if (!p.is_absolute())
            return false;
        const std::wstring fname = p.filename().wstring();
        if (fname.size() <= required_ext.size())
            return false;
        if (vh0340_is_protected_config_file(p))
            return false;
        out_path = std::move(p);
        return true;
    } catch (...) {
        return false;
    }
}

bool vh0340_valid_ini_section(const char* section) noexcept
{
    if (!section || section[0] == '\0')
        return true;
    const std::string_view sv(section);
    if (vh0340_has_control_chars(sv) || !vh0340_is_valid_utf8(sv))
        return false;
    return sv.find('[') == std::string_view::npos && sv.find(']') == std::string_view::npos;
}

bool vh0340_valid_ini_key(const char* key) noexcept
{
    if (!key || key[0] == '\0')
        return false;
    const std::string_view sv(key);
    if (vh0340_has_control_chars(sv) || !vh0340_is_valid_utf8(sv))
        return false;
    const std::string_view trimmed = vh0340_trim(sv);
    if (trimmed.empty())
        return false;
    if (trimmed.find('=') != std::string_view::npos ||
        trimmed.find('[') != std::string_view::npos ||
        trimmed.find(']') != std::string_view::npos ||
        trimmed.front() == ';' || trimmed.front() == '#') {
        return false;
    }
    return true;
}

bool vh0340_valid_ini_value(const char* value) noexcept
{
    if (!value)
        return true; // null means delete key
    const std::string_view sv(value);
    if (vh0340_has_control_chars(sv) || !vh0340_is_valid_utf8(sv))
        return false;
    for (size_t i = 1u; i < sv.size(); ++i) {
        if (sv[i] == ';' && (sv[i - 1u] == ' ' || sv[i - 1u] == '\t'))
            return false;
    }
    return true;
}

// Strips inline comment starting with ';' preceded by space or tab.
size_t vh0340_find_inline_comment(std::string_view text) noexcept
{
    for (size_t i = 1u; i < text.size(); ++i) {
        if (text[i] == ';' && (text[i - 1u] == ' ' || text[i - 1u] == '\t'))
            return i - 1u;
    }
    return std::string_view::npos;
}

void vh0340_parse_ini_lines(IniCacheEntry& entry)
{
    entry.sections.clear();
    std::string cur_section;
    for (const std::string& raw_line : entry.lines) {
        std::string_view line(raw_line);
        if (!line.empty() && line.back() == '\r')
            line.remove_suffix(1);
        const std::string_view trimmed = vh0340_trim(line);
        if (trimmed.empty() || trimmed.front() == ';' || trimmed.front() == '#')
            continue;
        if (trimmed.front() == '[') {
            const size_t close = trimmed.find(']');
            if (close != std::string_view::npos) {
                cur_section = vh0340_ascii_lower(vh0340_trim(trimmed.substr(1u, close - 1u)));
            }
            continue;
        }
        const size_t eq = line.find('=');
        if (eq == std::string_view::npos)
            continue;
        const std::string key = vh0340_ascii_lower(vh0340_trim(line.substr(0u, eq)));
        if (key.empty())
            continue;
        std::string_view rhs = line.substr(eq + 1u);
        const size_t comment_pos = vh0340_find_inline_comment(rhs);
        if (comment_pos != std::string_view::npos)
            rhs = rhs.substr(0u, comment_pos);
        entry.sections[cur_section][key] = std::string(vh0340_trim(rhs));
    }
}

std::string vh0340_serialize_ini_lines(const std::vector<std::string>& lines)
{
    std::string out;
    for (const std::string& line : lines) {
        out += line;
        out += "\r\n";
    }
    return out;
}

bool vh0340_read_whole_file(const std::filesystem::path& path, std::string& out,
                            FILETIME& out_mtime, uint64_t& out_size, bool& out_exists) noexcept
{
    out.clear();
    out_mtime = {};
    out_size = 0u;
    out_exists = false;
    WIN32_FILE_ATTRIBUTE_DATA attr{};
    if (!GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &attr))
        return true; // missing file is not an error
    if ((attr.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0u)
        return false;
    out_exists = true;
    out_mtime = attr.ftLastWriteTime;
    out_size = (static_cast<uint64_t>(attr.nFileSizeHigh) << 32u) | attr.nFileSizeLow;
    if (out_size > 4ull * 1024ull * 1024ull)
        return false;
    const HANDLE h = CreateFileW(path.c_str(), GENERIC_READ,
                                 FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                 nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (h == INVALID_HANDLE_VALUE)
        return false;
    try {
        out.resize(static_cast<size_t>(out_size));
        size_t offset = 0u;
        while (offset < out.size()) {
            const DWORD chunk = static_cast<DWORD>(std::min<size_t>(out.size() - offset, 1024u * 1024u));
            DWORD got = 0u;
            if (!ReadFile(h, out.data() + offset, chunk, &got, nullptr) || got == 0u)
                break;
            offset += got;
        }
        out.resize(offset);
        CloseHandle(h);
        return true;
    } catch (...) {
        CloseHandle(h);
        return false;
    }
}

void vh0340_split_lines(std::string_view content, std::vector<std::string>& out_lines)
{
    out_lines.clear();
    if (content.size() >= 3u &&
        static_cast<unsigned char>(content[0]) == 0xEFu &&
        static_cast<unsigned char>(content[1]) == 0xBBu &&
        static_cast<unsigned char>(content[2]) == 0xBFu) {
        content.remove_prefix(3u);
    }
    size_t pos = 0u;
    while (pos < content.size()) {
        const size_t nl = content.find('\n', pos);
        std::string_view line = (nl == std::string_view::npos)
                                    ? content.substr(pos)
                                    : content.substr(pos, nl - pos);
        if (!line.empty() && line.back() == '\r')
            line.remove_suffix(1u);
        out_lines.emplace_back(line);
        if (nl == std::string_view::npos)
            break;
        pos = nl + 1u;
    }
}

IniCacheEntry& vh0340_refresh_ini_locked(Vh0340State& st, const std::filesystem::path& path)
{
    const std::wstring key = vh0340_wide_lower(path.wstring());
    IniCacheEntry& entry = st.ini_cache[key];

    WIN32_FILE_ATTRIBUTE_DATA attr{};
    const bool exists_now = GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &attr) &&
                            (attr.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0u;
    const uint64_t size_now = exists_now
                                  ? ((static_cast<uint64_t>(attr.nFileSizeHigh) << 32u) | attr.nFileSizeLow)
                                  : 0u;

    bool need_read = !entry.loaded;
    if (entry.loaded) {
        if (exists_now != entry.existed) {
            need_read = true;
        } else if (exists_now) {
            const bool mtime_diff =
                attr.ftLastWriteTime.dwLowDateTime != entry.last_write_time.dwLowDateTime ||
                attr.ftLastWriteTime.dwHighDateTime != entry.last_write_time.dwHighDateTime;
            if (mtime_diff || size_now != entry.last_file_size || size_now <= 65536u) {
                need_read = true;
            }
        }
    }

    if (!need_read)
        return entry;

    std::string raw;
    FILETIME mtime{};
    uint64_t fsize = 0u;
    bool existed = false;
    if (!vh0340_read_whole_file(path, raw, mtime, fsize, existed)) {
        entry.valid_utf8 = false;
        entry.loaded = true;
        return entry;
    }

    const uint64_t hash = existed ? vh0340_fnv1a(raw) : 0u;
    const bool external_change = entry.loaded && (existed != entry.existed || hash != entry.content_hash);
    if (entry.loaded && !external_change) {
        entry.last_write_time = mtime;
        entry.last_file_size = fsize;
        return entry;
    }

    entry.existed = existed;
    entry.last_write_time = mtime;
    entry.last_file_size = fsize;
    entry.content_hash = hash;
    entry.valid_utf8 = vh0340_is_valid_utf8(raw);
    if (entry.valid_utf8) {
        vh0340_split_lines(raw, entry.lines);
        vh0340_parse_ini_lines(entry);
    } else {
        entry.lines.clear();
        entry.sections.clear();
    }
    if (external_change)
        ++entry.version;
    entry.loaded = true;
    return entry;
}

int vh0340_config_get_string_path(const std::filesystem::path& path, const char* section,
                                  const char* key, const char* def, char* out, int cap) noexcept
{
    if (!vh0340_valid_ini_section(section) || !vh0340_valid_ini_key(key)) {
        if (!def) {
            copy_utf8({}, out, cap);
            return -1;
        }
        return copy_utf8(def, out, cap);
    }
    try {
        auto& st = vh0340_state();
        std::scoped_lock lock(st.config_mu);
        IniCacheEntry& entry = vh0340_refresh_ini_locked(st, path);
        if (entry.valid_utf8) {
            const std::string sec_l = section ? vh0340_ascii_lower(vh0340_trim(section)) : std::string{};
            const std::string key_l = vh0340_ascii_lower(vh0340_trim(key));
            const auto sit = entry.sections.find(sec_l);
            if (sit != entry.sections.end()) {
                const auto kit = sit->second.find(key_l);
                if (kit != sit->second.end())
                    return copy_utf8(kit->second, out, cap);
            }
        }
    } catch (...) {
    }
    if (!def) {
        copy_utf8({}, out, cap);
        return -1;
    }
    return copy_utf8(def, out, cap);
}

BOOL vh0340_config_set_path(const std::filesystem::path& path, const char* section,
                            const char* key, const char* value) noexcept
{
    if (!vh0340_valid_ini_section(section) || !vh0340_valid_ini_key(key) ||
        !vh0340_valid_ini_value(value)) {
        return FALSE;
    }
    try {
        auto& st = vh0340_state();
        std::scoped_lock lock(st.config_mu);
        IniCacheEntry& entry = vh0340_refresh_ini_locked(st, path);
        if (!entry.valid_utf8)
            return FALSE;

        const std::string target_sec_raw = section ? std::string(vh0340_trim(section)) : std::string{};
        const std::string target_sec_l = vh0340_ascii_lower(target_sec_raw);
        const std::string target_key_raw(vh0340_trim(key));
        const std::string target_key_l = vh0340_ascii_lower(target_key_raw);

        std::string cur_sec;
        size_t found_line = std::string::npos;
        size_t section_header_line = std::string::npos;
        size_t section_insert_at = std::string::npos;
        bool in_target = target_sec_l.empty();
        if (in_target)
            section_insert_at = 0u;

        for (size_t i = 0u; i < entry.lines.size(); ++i) {
            const std::string_view line(entry.lines[i]);
            const std::string_view trimmed = vh0340_trim(line);
            if (!trimmed.empty() && trimmed.front() == '[') {
                const size_t close = trimmed.find(']');
                if (close != std::string_view::npos) {
                    cur_sec = vh0340_ascii_lower(vh0340_trim(trimmed.substr(1u, close - 1u)));
                    in_target = (cur_sec == target_sec_l);
                    if (in_target && section_header_line == std::string::npos) {
                        section_header_line = i;
                        section_insert_at = i + 1u;
                    }
                    continue;
                }
            }
            if (!in_target)
                continue;
            if (!trimmed.empty() && trimmed.front() != ';' && trimmed.front() != '#') {
                const size_t eq = line.find('=');
                if (eq != std::string_view::npos) {
                    section_insert_at = i + 1u;
                    const std::string k = vh0340_ascii_lower(vh0340_trim(line.substr(0u, eq)));
                    if (k == target_key_l) {
                        found_line = i;
                        break;
                    }
                }
            } else if (section_header_line != std::string::npos && !trimmed.empty()) {
                section_insert_at = i + 1u;
            }
        }

        if (value == nullptr) {
            if (found_line != std::string::npos)
                entry.lines.erase(entry.lines.begin() + static_cast<ptrdiff_t>(found_line));
            else
                return TRUE;
        } else {
            const std::string_view val_sv = vh0340_trim(value);
            if (found_line != std::string::npos) {
                const std::string& old_line = entry.lines[found_line];
                const size_t eq = old_line.find('=');
                std::string_view rhs = std::string_view(old_line).substr(eq + 1u);
                const size_t comment_pos = vh0340_find_inline_comment(rhs);
                std::string comment_tail;
                if (comment_pos != std::string_view::npos)
                    comment_tail = std::string(rhs.substr(comment_pos));
                size_t lead_ws = 0u;
                while (lead_ws < rhs.size() && (rhs[lead_ws] == ' ' || rhs[lead_ws] == '\t'))
                    ++lead_ws;
                std::string rebuilt = old_line.substr(0u, eq + 1u);
                if (lead_ws > 0u)
                    rebuilt.append(rhs.substr(0u, lead_ws));
                rebuilt.append(val_sv);
                rebuilt.append(comment_tail);
                entry.lines[found_line] = std::move(rebuilt);
            } else if (target_sec_l.empty()) {
                entry.lines.insert(entry.lines.begin() + static_cast<ptrdiff_t>(section_insert_at),
                                   target_key_raw + "=" + std::string(val_sv));
            } else if (section_header_line != std::string::npos) {
                entry.lines.insert(entry.lines.begin() + static_cast<ptrdiff_t>(section_insert_at),
                                   target_key_raw + "=" + std::string(val_sv));
            } else {
                if (!entry.lines.empty() && !entry.lines.back().empty())
                    entry.lines.emplace_back();
                entry.lines.push_back("[" + target_sec_raw + "]");
                entry.lines.push_back(target_key_raw + "=" + std::string(val_sv));
            }
        }

        const std::string serialized = vh0340_serialize_ini_lines(entry.lines);
        if (!vh0340_atomic_write_file(path, serialized))
            return FALSE;

        vh0340_parse_ini_lines(entry);
        entry.existed = true;
        entry.content_hash = vh0340_fnv1a(serialized);
        WIN32_FILE_ATTRIBUTE_DATA attr{};
        if (GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &attr)) {
            entry.last_write_time = attr.ftLastWriteTime;
            entry.last_file_size = (static_cast<uint64_t>(attr.nFileSizeHigh) << 32u) | attr.nFileSizeLow;
        } else {
            entry.last_file_size = serialized.size();
        }
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

int vh0340_config_version_path(const std::filesystem::path& path) noexcept
{
    try {
        auto& st = vh0340_state();
        std::scoped_lock lock(st.config_mu);
        IniCacheEntry& entry = vh0340_refresh_ini_locked(st, path);
        return entry.version;
    } catch (...) {
        return 0;
    }
}

void vh0340_write_mod_log_file(const std::filesystem::path& path, const std::string& line,
                               uint64_t dropped) noexcept
{
    try {
        std::string payload;
        if (dropped > 0u) {
            char note[128]{};
            std::snprintf(note, sizeof(note), "[ViceHook] %llu log line(s) dropped\r\n",
                          static_cast<unsigned long long>(dropped));
            payload += note;
        }
        payload += line;

        WIN32_FILE_ATTRIBUTE_DATA attr{};
        if (GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &attr) &&
            (attr.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0u) {
            const uint64_t cur_size = (static_cast<uint64_t>(attr.nFileSizeHigh) << 32u) | attr.nFileSizeLow;
            if (cur_size >= kVh0340ModLogRotateBytes || cur_size + payload.size() > kVh0340ModLogRotateBytes) {
                std::filesystem::path old_path = path;
                old_path.replace_extension(L".old.log");
                (void)MoveFileExW(path.c_str(), old_path.c_str(), MOVEFILE_REPLACE_EXISTING);
            }
        }

        const HANDLE h = CreateFileW(path.c_str(), FILE_APPEND_DATA,
                                     FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                     nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        if (h == INVALID_HANDLE_VALUE)
            return;
        DWORD written = 0u;
        (void)WriteFile(h, payload.data(), static_cast<DWORD>(payload.size()), &written, nullptr);
        CloseHandle(h);
    } catch (...) {
    }
}

void vh0340_mod_log_worker_main() noexcept
{
    auto& st = vh0340_state();
    for (;;) {
        ModLogEntry entry{};
        uint64_t dropped = 0u;
        {
            std::unique_lock lock(st.log_mu);
            st.log_cv.wait(lock, [&] {
                return st.log_thread_stop || !st.log_queue.empty();
            });
            if (st.log_thread_stop && st.log_queue.empty())
                return;
            entry = std::move(st.log_queue.front());
            st.log_queue.pop_front();
            const std::wstring key = vh0340_wide_lower(entry.path.wstring());
            auto it = st.log_dropped.find(key);
            if (it != st.log_dropped.end()) {
                dropped = it->second;
                it->second = 0u;
            }
        }
        vh0340_write_mod_log_file(entry.path, entry.line, dropped);
    }
}

BOOL vh0340_enqueue_mod_log(const std::filesystem::path& path, const char* utf8) noexcept
{
    if (!utf8)
        return FALSE;
    const size_t len = strnlen_s(utf8, kVh0340MaxModLogLineBytes + 1u);
    if (len > kVh0340MaxModLogLineBytes)
        return FALSE;
    try {
        std::string_view body(utf8, len);
        while (!body.empty() && (body.back() == '\n' || body.back() == '\r'))
            body.remove_suffix(1u);
        SYSTEMTIME lt{};
        GetLocalTime(&lt);
        char stamp[32]{};
        std::snprintf(stamp, sizeof(stamp), "[%04u-%02u-%02u %02u:%02u:%02u] ",
                      static_cast<unsigned>(lt.wYear), static_cast<unsigned>(lt.wMonth),
                      static_cast<unsigned>(lt.wDay), static_cast<unsigned>(lt.wHour),
                      static_cast<unsigned>(lt.wMinute), static_cast<unsigned>(lt.wSecond));
        std::string formatted;
        formatted.reserve(32u + body.size() + 2u);
        formatted.append(stamp);
        formatted.append(body);
        formatted.append("\r\n");

        auto& st = vh0340_state();
        {
            std::scoped_lock lock(st.log_mu);
            if (!st.log_thread.joinable()) {
                st.log_thread_stop = false;
                st.log_thread = std::thread(&vh0340_mod_log_worker_main);
            }
            if (st.log_queue.size() >= kVh0340MaxModLogQueue) {
                ++st.log_dropped[vh0340_wide_lower(path.wstring())];
                return FALSE;
            }
            st.log_queue.push_back(ModLogEntry{path, std::move(formatted)});
        }
        st.log_cv.notify_one();
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

void vh0340_stop_log_worker() noexcept
{
    auto& st = vh0340_state();
    std::thread worker;
    {
        std::scoped_lock lock(st.log_mu);
        st.log_thread_stop = true;
        worker = std::move(st.log_thread);
    }
    st.log_cv.notify_all();
    if (worker.joinable() && worker.get_id() != std::this_thread::get_id())
        worker.join();
    std::scoped_lock lock(st.log_mu);
    st.log_dropped.clear();
    st.log_thread_stop = false;
}

// ---- Group 5: Mod Isolation (set-aside / held) helpers ---------------------

std::string vh0340_norm_mod_id(std::string_view id)
{
    std::string out = vh0340_ascii_lower(vh0340_trim(id));
    for (char& c : out) {
        if (c == '/')
            c = '\\';
    }
    return out;
}

void vh0340_ensure_setaside_loaded_locked(Vh0340State& st)
{
    const std::filesystem::path dir = vh0340_self_dir();
    if (st.setaside_loaded && st.setaside_loaded_dir == dir)
        return;
    st.setaside_loaded = true;
    st.setaside_loaded_dir = dir;
    st.setaside_entries.clear();
    if (dir.empty())
        return;
    const std::filesystem::path file = dir / L"ViceHook-setaside.txt";
    std::string raw;
    FILETIME mt{};
    uint64_t sz = 0u;
    bool existed = false;
    if (!vh0340_read_whole_file(file, raw, mt, sz, existed) || !existed)
        return;
    std::vector<std::string> lines;
    vh0340_split_lines(raw, lines);
    for (const std::string& line : lines) {
        const std::string_view sv = vh0340_trim(line);
        if (sv.empty() || sv.front() == '#' || sv.front() == ';')
            continue;
        size_t sep = sv.find('\t');
        if (sep == std::string_view::npos)
            sep = sv.find('|');
        const std::string id = vh0340_norm_mod_id(sep == std::string_view::npos ? sv : sv.substr(0u, sep));
        if (id.empty())
            continue;
        const std::string reason =
            (sep == std::string_view::npos)
                ? std::string("set aside after a fault in an earlier run")
                : std::string(vh0340_trim(sv.substr(sep + 1u)));
        st.setaside_entries[id] = reason.empty() ? "set aside after a fault in an earlier run" : reason;
    }
}

bool vh0340_save_setaside_locked(const Vh0340State& st) noexcept
{
    const std::filesystem::path dir = st.setaside_loaded_dir.empty() ? vh0340_self_dir() : st.setaside_loaded_dir;
    if (dir.empty())
        return false;
    const std::filesystem::path file = dir / L"ViceHook-setaside.txt";
    try {
        if (st.setaside_entries.empty()) {
            std::error_code ec;
            if (std::filesystem::exists(file, ec)) {
                if (!std::filesystem::remove(file, ec) || ec)
                    return false;
            }
            return true;
        }
        std::string data;
        for (const auto& [id, reason] : st.setaside_entries) {
            data += id;
            data += '\t';
            data += reason;
            data += "\r\n";
        }
        return vh0340_atomic_write_file(file, data);
    } catch (...) {
        return false;
    }
}

// ---- Group 5: Saves Backup / Restore helpers -------------------------------

std::wstring vh0340_get_env_wide(const wchar_t* name)
{
    const DWORD needed = GetEnvironmentVariableW(name, nullptr, 0u);
    if (needed == 0u || needed > 32768u)
        return {};
    std::wstring out(static_cast<size_t>(needed), L'\0');
    const DWORD got = GetEnvironmentVariableW(name, out.data(), needed);
    if (got == 0u || got >= needed)
        return {};
    out.resize(got);
    return out;
}

std::filesystem::path vh0340_saves_backup_root()
{
    const std::wstring local = vh0340_get_env_wide(L"LOCALAPPDATA");
    if (!local.empty())
        return std::filesystem::path(local) / L"VISE" / L"saves-backups";
    const std::filesystem::path self = vh0340_self_dir();
    if (!self.empty())
        return self / L"saves-backups";
    return {};
}

std::filesystem::path vh0340_resolve_saves_folder()
{
    std::error_code ec;
    const std::wstring env_override = vh0340_get_env_wide(L"VISE_SAVES_DIR");
    if (!env_override.empty()) {
        const std::filesystem::path p(env_override);
        if (std::filesystem::is_directory(p, ec) && !ec)
            return p;
        return {};
    }

    const std::filesystem::path self = vh0340_self_dir();
    if (!self.empty()) {
        const auto ini = self / L"ViceHook.ini";
        wchar_t buf[MAX_PATH * 2]{};
        const DWORD len = GetPrivateProfileStringW(L"saves", L"folder", L"", buf,
                                                   static_cast<DWORD>(std::size(buf)), ini.c_str());
        if (len > 0u) {
            const std::filesystem::path p(buf, buf + len);
            if (std::filesystem::is_directory(p, ec) && !ec)
                return p;
        }
    }

    const std::wstring local = vh0340_get_env_wide(L"LOCALAPPDATA");
    if (!local.empty()) {
        const std::filesystem::path p = std::filesystem::path(local) / L"VISE" / L"saves";
        if (std::filesystem::is_directory(p, ec) && !ec)
            return p;
    }

    return {};
}

int64_t vh0340_now_unix_seconds() noexcept
{
    return static_cast<int64_t>(std::chrono::duration_cast<std::chrono::seconds>(
                                    std::chrono::system_clock::now().time_since_epoch())
                                    .count());
}

int64_t vh0340_filetime_to_unix_seconds(const FILETIME& ft) noexcept
{
    const uint64_t ticks = (static_cast<uint64_t>(ft.dwHighDateTime) << 32u) | ft.dwLowDateTime;
    constexpr uint64_t kEpochOffset = 116444736000000000ull;
    if (ticks < kEpochOffset)
        return 0;
    return static_cast<int64_t>((ticks - kEpochOffset) / 10000000ull);
}

int64_t vh0340_newest_save_mtime_unix(const std::filesystem::path& saves_dir) noexcept
{
    int64_t newest = 0;
    try {
        std::error_code ec;
        for (const auto& entry : std::filesystem::directory_iterator(saves_dir, ec)) {
            if (ec)
                break;
            if (!entry.is_regular_file(ec) || ec)
                continue;
            WIN32_FILE_ATTRIBUTE_DATA attr{};
            if (GetFileAttributesExW(entry.path().c_str(), GetFileExInfoStandard, &attr)) {
                const int64_t t = vh0340_filetime_to_unix_seconds(attr.ftLastWriteTime);
                if (t > newest)
                    newest = t;
            }
        }
    } catch (...) {
    }
    return newest;
}

struct SavesQueueRecord {
    bool present = false;
    bool valid = false;
    std::string id;
    int64_t queued_epoch = 0;
    bool confirmed = false;
};

SavesQueueRecord vh0340_read_saves_queue(const std::filesystem::path& backup_root) noexcept
{
    SavesQueueRecord rec{};
    if (backup_root.empty())
        return rec;
    const auto qfile = backup_root / L"restore-queue.txt";
    std::string raw;
    FILETIME mt{};
    uint64_t sz = 0u;
    bool existed = false;
    if (!vh0340_read_whole_file(qfile, raw, mt, sz, existed) || !existed)
        return rec;
    rec.present = true;
    std::vector<std::string> lines;
    vh0340_split_lines(raw, lines);
    for (const std::string& line : lines) {
        const size_t eq = line.find('=');
        if (eq == std::string::npos)
            continue;
        const std::string k = vh0340_ascii_lower(vh0340_trim(std::string_view(line).substr(0u, eq)));
        const std::string_view v = vh0340_trim(std::string_view(line).substr(eq + 1u));
        if (k == "id") {
            rec.id = std::string(v);
        } else if (k == "queued_epoch") {
            int64_t parsed = 0;
            const auto r = std::from_chars(v.data(), v.data() + v.size(), parsed);
            if (r.ec == std::errc{} && r.ptr == v.data() + v.size())
                rec.queued_epoch = parsed;
        } else if (k == "confirmed") {
            rec.confirmed = (v == "1" || v == "true");
        }
    }
    rec.valid = !rec.id.empty();
    return rec;
}

std::string vh0340_json_escape(std::string_view s)
{
    std::string out;
    out.reserve(s.size() + 8u);
    for (unsigned char c : s) {
        switch (c) {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\b': out += "\\b"; break;
        case '\f': out += "\\f"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (c < 0x20u) {
                char buf[8]{};
                std::snprintf(buf, sizeof(buf), "\\u%04x", static_cast<unsigned>(c));
                out += buf;
            } else {
                out.push_back(static_cast<char>(c));
            }
            break;
        }
    }
    return out;
}

bool vh0340_valid_backup_id(std::string_view id) noexcept
{
    if (id.empty() || id.size() > 64u)
        return false;
    if (id == "." || id == ".." || id.find("..") != std::string_view::npos)
        return false;
    for (unsigned char c : id) {
        if (c == '/' || c == '\\' || c == ':' || c < 0x20u || c == 0x7Fu)
            return false;
    }
    return true;
}

void vh0340_set_saves_status(std::string status) noexcept
{
    try {
        auto& st = vh0340_state();
        std::scoped_lock lock(st.saves_mu);
        st.saves_last_status = std::move(status);
    } catch (...) {
    }
}

void vh0340_join_saves_worker() noexcept
{
    std::thread worker;
    {
        auto& st = vh0340_state();
        std::scoped_lock lock(st.saves_mu);
        worker = std::move(st.saves_worker);
    }
    if (worker.joinable() && worker.get_id() != std::this_thread::get_id())
        worker.join();
}

// ---- Lifecycle wiring (feature / tick / cleanup / shutdown) ----------------

int vh0340_feature(const char* name) noexcept
{
    if (!name || name[0] == '\0')
        return -2;
    if (!std::strcmp(name, "captureScreen") || !std::strcmp(name, "captureScreenState")) {
        const auto svc = get_services();
        const bool has_provider =
            svc.size >= offsetof(vise_vh_compat_services_v1, capture_frame) + sizeof(svc.capture_frame) &&
            svc.capture_frame != nullptr;
#ifdef VISE_VH_PENGVIN
        return has_provider ? 1 : 0;
#else
        if (has_provider || is_live_game_session() || vh0340_find_capture_window() != nullptr)
            return 1;
        return 0;
#endif
    }
#ifdef VISE_VH_PENGVIN
    if (!std::strcmp(name, "holdGamePad"))
        return 0;
#endif
    if (!std::strcmp(name, "getTextHeight") ||
        !std::strcmp(name, "keyIsDown") ||
        !std::strcmp(name, "holdGamePad") ||
        !std::strcmp(name, "gameState") ||
        !std::strcmp(name, "configGetInt") ||
        !std::strcmp(name, "configGetFloat") ||
        !std::strcmp(name, "configGetBool") ||
        !std::strcmp(name, "configGetString") ||
        !std::strcmp(name, "configSet") ||
        !std::strcmp(name, "configVersion") ||
        !std::strcmp(name, "modLog") ||
        !std::strcmp(name, "configGetStringIn") ||
        !std::strcmp(name, "configSetIn") ||
        !std::strcmp(name, "configVersionIn") ||
        !std::strcmp(name, "modLogIn") ||
        !std::strcmp(name, "phoneAppBadge") ||
        !std::strcmp(name, "getModAside") ||
        !std::strcmp(name, "turnPluginOn") ||
        !std::strcmp(name, "pauseSavesRefused") ||
        !std::strcmp(name, "savesState") ||
        !std::strcmp(name, "savesInfo") ||
        !std::strcmp(name, "savesList") ||
        !std::strcmp(name, "savesBackup") ||
        !std::strcmp(name, "savesRestore") ||
        !std::strcmp(name, "savesCancel")) {
        return 1;
    }
    if (!std::strcmp(name, "holdPauseSave"))
        return game_host() != nullptr ? 1 : 0;
    if (!std::strcmp(name, "worldToScreen"))
        return nativeExists(vise::natives::GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD) ? 1 : 0;
    if (!std::strcmp(name, "worldGetNear")) {
        return (nativeExists(vise::core::pool_snapshot_hash) &&
                nativeExists(vise::core::pool_snapshot_at_hash) &&
                nativeExists(vise::natives::ENTITY::GET_ENTITY_COORDS))
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "raycast")) {
        return (nativeExists(vise::natives::SHAPETEST::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE) &&
                nativeExists(vise::natives::SHAPETEST::GET_SHAPE_TEST_RESULT))
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pedBonesSet"))
        return anim_pose_api() != nullptr ? 1 : 0;
    return -2;
}

void vh0340_tick(double dt_seconds) noexcept
{
    // 1. Refresh gameState snapshot once per frame if watching.
    {
        bool watch = false;
        {
            auto& st = vh0340_state();
            std::scoped_lock lock(st.state_mu);
            watch = st.state_watching;
        }
        if (watch) {
            uint32_t bits = 0u;
            uint32_t known = 0u;
            vh0340_sample_game_state_on_script(bits, known);
        }
    }

    // 3. Step pause-save hold budget (only counts down while scripts tick).
    {
        auto& st = vh0340_state();
        std::string banner_text;
        bool draw_banner = false;
        bool hold_active = false;
        double remaining_ms = 0.0;
        {
            std::scoped_lock lock(st.pause_save_mu);
            const double step_ms = std::isfinite(dt_seconds) && dt_seconds > 0.0
                                       ? std::min(dt_seconds * 1000.0, 100.0)
                                       : 16.0;
            if (st.pause_save_remaining_ms > 0.0) {
                st.pause_save_remaining_ms = std::max(0.0, st.pause_save_remaining_ms - step_ms);
                if (st.pause_save_remaining_ms <= 0.0) {
                    st.pause_save_owner = nullptr;
                    st.pause_save_banner_until_ms = 0u;
                    st.pause_save_last_held_bits = 0u;
                } else {
                    hold_active = true;
                    remaining_ms = st.pause_save_remaining_ms;
                }
            }
            const uint64_t now_ms = GetTickCount64();
            if (st.pause_save_banner_until_ms != 0u && now_ms < st.pause_save_banner_until_ms &&
                !st.pause_save_why.empty()) {
                draw_banner = true;
                banner_text = st.pause_save_why;
            } else if (st.pause_save_banner_until_ms != 0u && now_ms >= st.pause_save_banner_until_ms) {
                st.pause_save_banner_until_ms = 0u;
            }
        }
        if (hold_active) {
            const auto svc = get_services();
            if (svc.hold_saves) {
                const uint32_t held_bits = svc.hold_saves(
                    svc.ctx, static_cast<uint32_t>(std::ceil(remaining_ms)));
                if (held_bits != UINT32_MAX) {
                    std::scoped_lock lock(st.pause_save_mu);
                    const uint32_t newly_blocked = held_bits & ~st.pause_save_last_held_bits;
                    st.pause_save_last_held_bits = held_bits;
                    if (newly_blocked != 0u) {
                        st.pause_saves_refused.fetch_add(1, std::memory_order_acq_rel);
                        st.pause_save_banner_until_ms = GetTickCount64() + 8000u;
                        banner_text = st.pause_save_why;
                        draw_banner = !banner_text.empty();
                    }
                }
            }
        }
        if (draw_banner) {
            runtime().overlay.add_text(banner_text, 0.02f, 0.93f, 0.020f, 0xFFE0B0FFu, 0);
        }
    }
}

void vh0340_cleanup(HMODULE owner) noexcept
{
    auto& st = vh0340_state();
    // Clean pad holds owned by unloading module.
    {
        std::scoped_lock lock(st.pad_mu);
        if (owner == nullptr) {
            st.active_pad_holds.clear();
            st.current_pad_holds.clear();
            st.logged_start_strip = false;
        } else {
            std::erase_if(st.active_pad_holds, [owner](const PadHoldEntry& e) { return e.module == owner; });
            std::erase_if(st.current_pad_holds, [owner](const PadHoldEntry& e) { return e.module == owner; });
        }
    }
    const bool nav_active = (runtime().input_block_flags.load(std::memory_order_acquire) & VH_BLOCK_PAD_NAV) != 0u;
    vh0340_sync_pad_suppress_mask(nav_active);

    // Clear pause-save hold owned by unloading module.
    {
        std::scoped_lock lock(st.pause_save_mu);
        if (owner == nullptr || st.pause_save_owner == owner) {
            st.pause_save_remaining_ms = 0.0;
            st.pause_save_why.clear();
            st.pause_save_owner = nullptr;
            st.pause_save_banner_until_ms = 0u;
            st.pause_save_last_held_bits = 0u;
        }
        if (owner == nullptr)
            st.pause_saves_refused.store(0, std::memory_order_release);
    }

    if (owner == nullptr) {
        {
            std::scoped_lock lock(st.state_mu);
            st.state_watching = false;
            st.cached_state_bits = 0u;
            st.cached_state_known = 0u;
            st.cached_state_ms = 0u;
        }
        {
            std::scoped_lock lock(st.config_mu);
            st.ini_cache.clear();
        }
        {
            std::scoped_lock lock(st.aside_mu);
            st.setaside_loaded = false;
            st.setaside_loaded_dir.clear();
            st.setaside_entries.clear();
            st.held_entries.clear();
        }
        vh0340_set_saves_status({});
    }
}

void vh0340_shutdown() noexcept
{
    vh0340_stop_capture_worker();
    vh0340_stop_log_worker();
    vh0340_join_saves_worker();
    vh0340_cleanup(nullptr);
}

} // namespace

// ---- 1. Screenshot Capture (0.21.0, GitHub Issue #507) ---------------------

VH_API int captureScreen(const char* utf8Path, BOOL overlay)
{
    if (!utf8Path || utf8Path[0] == '\0') {
        log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: empty path");
        return 0;
    }
    const std::string_view sv(utf8Path);
    if (vh0340_has_control_chars(sv) || !vh0340_is_valid_utf8(sv)) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: invalid UTF-8 path");
        return 0;
    }
    if (!vh0340_ends_with_ci(sv, ".png")) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: path must end in .png");
        return 0;
    }

    std::filesystem::path resolved;
    try {
        std::wstring wide;
        if (!vh0340_utf8_to_wide(sv, wide)) {
            log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: invalid path encoding");
            return 0;
        }
        std::filesystem::path raw(wide);
        if (raw.filename().wstring().size() <= 4u) {
            log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: filename missing before .png");
            return 0;
        }
        if (raw.is_relative()) {
            const std::filesystem::path base = vh0340_self_dir();
            if (base.empty()) {
                log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: ViceHook folder unknown");
                return 0;
            }
            resolved = base / raw;
        } else {
            resolved = std::move(raw);
        }
        const std::filesystem::path parent = resolved.parent_path();
        std::error_code ec;
        if (parent.empty() || !std::filesystem::is_directory(parent, ec) || ec) {
            log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: parent directory does not exist");
            return 0;
        }
    } catch (...) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: path resolution failed");
        return 0;
    }

    const auto svc = get_services();
    const bool has_provider =
        svc.size >= offsetof(vise_vh_compat_services_v1, capture_frame) + sizeof(svc.capture_frame) &&
        svc.capture_frame != nullptr;
    if (!has_provider && vh0340_find_capture_window() == nullptr) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: no capture source or game window available");
        return 0;
    }

    auto& st = vh0340_state();
    std::scoped_lock lock(st.capture_mu);
    const uint64_t now_ms = GetTickCount64();
    vh0340_expire_captures_locked(st, now_ms);

    size_t pending = 0u;
    for (const auto& job : st.capture_jobs) {
        if (job.state == 0)
            ++pending;
    }
    if (pending >= kVh0340MaxCapturePending) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] captureScreen refused: 8 requests already waiting");
        return 0;
    }

    try {
        while (st.capture_jobs.size() >= kVh0340MaxCaptureHistory) {
            if (st.capture_jobs.front().state == 0)
                break;
            st.capture_jobs.pop_front();
        }
        if (st.next_capture_id == INT_MAX)
            st.next_capture_id = 1;
        const int id = st.next_capture_id++;
        CaptureJob job{};
        job.id = id;
        job.target_path = std::move(resolved);
        job.overlay = (overlay != FALSE);
        job.created_ms = now_ms;
        job.state = 0;
        job.dispatched = false;
        st.capture_jobs.push_back(std::move(job));
        return id;
    } catch (...) {
        return 0;
    }
}

VH_API int captureScreenState(int id)
{
    if (id <= 0)
        return -1;
    auto& st = vh0340_state();
    std::scoped_lock lock(st.capture_mu);
    const uint64_t now_ms = GetTickCount64();
    for (auto& job : st.capture_jobs) {
        if (job.id == id) {
            if (job.state == 0 && now_ms >= job.created_ms &&
                (now_ms - job.created_ms) >= kVh0340CaptureTimeoutMs) {
                job.state = -1;
            }
            return job.state;
        }
    }
    return -1;
}

// ---- 2. Text Height, Live Key State & Gamepad Holds (0.31.0 - 0.32.0) ------

VH_API float getTextHeight(const char* utf8, float size, int font)
{
    if (!utf8 || utf8[0] == '\0' || !std::isfinite(size) || size <= 0.0f || size > 1.0e6f)
        return 0.0f;

    auto& rt = runtime();
    float vw = rt.viewport_w.load(std::memory_order_acquire);
    float vh = rt.viewport_h.load(std::memory_order_acquire);
    if ((vw < 1.0f || vh < 1.0f) && is_live_game_session()) {
        if (query_live_window_client_size(vw, vh)) {
            rt.viewport_w.store(vw, std::memory_order_release);
            rt.viewport_h.store(vh, std::memory_order_release);
        }
    }
    if (vw < 1.0f || vh < 1.0f)
        return 0.0f;
    return vise::compat::ViceHookRaster::measure_text_height(utf8, size, vw, vh, font);
}

VH_API BOOL keyIsDown(int vk)
{
    if (vk < 1 || vk > 254)
        return FALSE;

    auto& rt = runtime();
    HMODULE caller = nullptr;
    {
        std::scoped_lock lock(rt.mutex);
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
        caller = current_script_module(rt, _ReturnAddress());
#else
        caller = current_script_module(rt, nullptr);
#endif
    }
    if (caller && input_owner_blocks_module(caller))
        return FALSE;

    const uint64_t last_tick = rt.last_tick_ms.load(std::memory_order_acquire);
    const uint64_t now_ms = GetTickCount64();
    rt.last_key_query_ms.store(now_ms, std::memory_order_release);
    if (last_tick == 0u || now_ms < last_tick || (now_ms - last_tick) >= 500u)
        return FALSE;

    const bool is_pad_vk = (vk >= VK_GAMEPAD_A && vk <= VK_GAMEPAD_RIGHT_THUMBSTICK_LEFT);
    if (is_pad_vk) {
        if (!rt.in_view_snapshot.load(std::memory_order_acquire))
            return FALSE;
    } else {
        if (!rt.fg_in_front.load(std::memory_order_acquire))
            return FALSE;
    }
    return rt.live_key_snapshot[static_cast<size_t>(vk)].load(std::memory_order_acquire) ? TRUE : FALSE;
}

VH_API BOOL holdGamePad(HMODULE module, const char* owner, uint32_t mask)
{
#ifdef VISE_VH_PENGVIN
    (void)module;
    (void)owner;
    (void)mask;
    return FALSE;
#else
    if ((mask & ~kVh0340KnownPadMask) != 0u)
        return FALSE;

    if ((mask & kVh0340PadStartBit) != 0u) {
        bool log_now = false;
        {
            auto& st = vh0340_state();
            std::scoped_lock lock(st.pad_mu);
            if (!st.logged_start_strip) {
                st.logged_start_strip = true;
                log_now = true;
            }
        }
        if (log_now)
            log_to_host(VISE_LOG_INFO, "[ViceHook] holdGamePad: START bit ignored so pause menu stays reachable");
        mask &= ~kVh0340PadStartBit;
    }

    if (mask == 0u)
        return FALSE;

    HMODULE resolved_mod = module;
    if (!resolved_mod) {
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
        resolved_mod = module_from_address(_ReturnAddress());
#endif
    }

    try {
        std::string owner_name;
        if (owner && owner[0] != '\0') {
            owner_name = owner;
        } else {
            char buf[256]{};
            format_module_basename(resolved_mod, buf, static_cast<int>(sizeof(buf)));
            owner_name = buf;
        }

        auto& st = vh0340_state();
        {
            std::scoped_lock lock(st.pad_mu);
            bool updated = false;
            for (auto& e : st.current_pad_holds) {
                if (e.module == resolved_mod && e.owner == owner_name) {
                    e.mask |= mask;
                    updated = true;
                    break;
                }
            }
            if (!updated && st.current_pad_holds.size() < 128u) {
                st.current_pad_holds.push_back(PadHoldEntry{resolved_mod, std::move(owner_name), mask});
            }
        }
        const bool nav_active =
            (runtime().input_block_flags.load(std::memory_order_acquire) & VH_BLOCK_PAD_NAV) != 0u;
        vh0340_sync_pad_suppress_mask(nav_active);
        return TRUE;
    } catch (...) {
        return FALSE;
    }
#endif
}

// ---- 3. World, Raycast, Batch Bones & Game State (0.32.0) ------------------

VH_API BOOL worldToScreen(const Vector3* at, float* x, float* y)
{
    if (x) *x = -1.0f;
    if (y) *y = -1.0f;
    if (!at || !finite_vec3(*at) || !script_context())
        return FALSE;
    if (!nativeExists(vise::natives::GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD))
        return FALSE;

    alignas(8) uint64_t sx_cell = 0u;
    alignas(8) uint64_t sy_cell = 0u;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD,
                         {pack_vec3_xy(*at), pack_vec3_z(*at),
                          reinterpret_cast<uint64_t>(&sx_cell),
                          reinterpret_cast<uint64_t>(&sy_cell)},
                         call) ||
        call.return_count == 0u || call.returns[0] == 0u) {
        return FALSE;
    }

    const float sx = bits_to_f32(static_cast<uint32_t>(sx_cell & 0xFFFFFFFFu));
    const float sy = bits_to_f32(static_cast<uint32_t>(sy_cell & 0xFFFFFFFFu));
    if (!std::isfinite(sx) || !std::isfinite(sy) ||
        sx < 0.0f || sx > 1.0f || sy < 0.0f || sy > 1.0f) {
        return FALSE;
    }
    if (x) *x = sx;
    if (y) *y = sy;
    return TRUE;
}

VH_API int worldGetNear(int kind, const Vector3* pos, float radius, Entity* out, int cap)
{
    if (!script_context() || kind < VH_WORLD_PEDS || kind > VH_WORLD_OBJECTS ||
        !pos || !finite_vec3(*pos) || !std::isfinite(radius) || radius < 0.0f ||
        cap < 0 || (cap > 0 && !out)) {
        return -1;
    }
    if (!nativeExists(vise::core::pool_snapshot_hash) ||
        !nativeExists(vise::core::pool_snapshot_at_hash) ||
        !nativeExists(vise::natives::ENTITY::GET_ENTITY_COORDS)) {
        return -1;
    }

    const int total = worldGetAll(kind, nullptr, 0);
    if (total <= 0)
        return total;

    try {
        std::vector<Entity> all(static_cast<size_t>(total));
        const int fetched = worldGetAll(kind, all.data(), total);
        if (fetched < 0)
            return -1;
        const size_t count = std::min<size_t>(static_cast<size_t>(fetched), all.size());
        const double max_r2 = static_cast<double>(radius) * static_cast<double>(radius);

        std::vector<std::pair<double, Entity>> hits;
        hits.reserve(std::min<size_t>(count, 256u));

        for (size_t i = 0u; i < count; ++i) {
            const Entity e = all[i];
            if (!e.valid())
                continue;
            vise_native_ctx_v1 c{};
            if (!invoke_game_ctx(vise::natives::ENTITY::GET_ENTITY_COORDS, {e.a, e.b, 0ull}, c) ||
                c.return_count < 2u) {
                continue;
            }
            const Vector3 ep = unpack_vec3(c.returns[0], c.returns[1]);
            if (!finite_vec3(ep))
                continue;
            const double dx = static_cast<double>(ep.x) - static_cast<double>(pos->x);
            const double dy = static_cast<double>(ep.y) - static_cast<double>(pos->y);
            const double dz = static_cast<double>(ep.z) - static_cast<double>(pos->z);
            const double d2 = dx * dx + dy * dy + dz * dz;
            if (d2 <= max_r2)
                hits.emplace_back(d2, e);
        }

        std::stable_sort(hits.begin(), hits.end(), [](const auto& a, const auto& b) {
            return a.first < b.first;
        });

        const int match_count = static_cast<int>(hits.size());
        const int copy_n = std::min(match_count, cap);
        for (int i = 0; i < copy_n; ++i)
            out[i] = hits[static_cast<size_t>(i)].second;
        return match_count;
    } catch (...) {
        return -1;
    }
}

VH_API int raycast(const Vector3* from, const Vector3* to, int flags, Entity ignore, int options, VhRayHit* hit)
{
    if (hit)
        *hit = VhRayHit{};
    if (!from || !to || !finite_vec3(*from) || !finite_vec3(*to)) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] raycast failed: null or non-finite endpoint");
        return -1;
    }
    if (!script_context()) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] raycast failed: called off script thread");
        return -1;
    }
    if (!nativeExists(vise::natives::SHAPETEST::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE) ||
        !nativeExists(vise::natives::SHAPETEST::GET_SHAPE_TEST_RESULT)) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] raycast failed: shapetest natives unavailable");
        return -1;
    }

    vise_native_ctx_v1 probe{};
    if (!invoke_game_ctx(vise::natives::SHAPETEST::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
                         {pack_vec3_xy(*from), pack_vec3_z(*from),
                          pack_vec3_xy(*to), pack_vec3_z(*to),
                          static_cast<uint64_t>(static_cast<uint32_t>(flags)),
                          ignore.a, ignore.b,
                          static_cast<uint64_t>(static_cast<uint32_t>(options))},
                         probe) ||
        probe.return_count == 0u) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] raycast failed: LOS probe invocation failed");
        return -1;
    }
    const int32_t shape = static_cast<int32_t>(probe.returns[0]);
    if (shape == 0) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] raycast failed: game returned shape handle 0");
        return -1;
    }

    alignas(8) uint64_t did_hit_cell = 0u;
    alignas(16) Vector3 hit_pos{};
    alignas(16) Vector3 hit_normal{};
    alignas(16) Entity hit_entity{};

    vise_native_ctx_v1 result{};
    if (!invoke_game_ctx(vise::natives::SHAPETEST::GET_SHAPE_TEST_RESULT,
                         {static_cast<uint64_t>(static_cast<uint32_t>(shape)),
                          reinterpret_cast<uint64_t>(&did_hit_cell),
                          reinterpret_cast<uint64_t>(&hit_pos),
                          reinterpret_cast<uint64_t>(&hit_normal),
                          reinterpret_cast<uint64_t>(&hit_entity),
                          0ull},
                         result) ||
        result.return_count == 0u) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] raycast failed: GET_SHAPE_TEST_RESULT invocation failed");
        return -1;
    }

    const uint32_t status = static_cast<uint32_t>(result.returns[0]);
    if (status != 2u) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] raycast failed: shape test result not ready");
        return -1;
    }

    if ((did_hit_cell & 0xFFFFFFFFu) == 0u)
        return 0;

    if (hit) {
        hit->pos = hit_pos;
        hit->pos._w = 0.0f;
        hit->normal = hit_normal;
        hit->normal._w = 0.0f;
        hit->entity = hit_entity;
    }
    return 1;
}

VH_API int pedBonesSet(Ped ped, VhBonePose* bones, int n, int stride)
{
    if (!script_context())
        return -1;
    const auto* pose = anim_pose_api();
    if (!pose)
        return -1;
    if (!ped.valid() || !bones || n <= 0 || n > 1024 ||
        stride < static_cast<int>(sizeof(VhBonePose))) {
        return 0;
    }

    constexpr int kAllowedFlags = VH_BONE_ROTATION | VH_BONE_TRANSFORM | VH_BONE_CLEAR;
    const HMODULE owner = caller_owner(_ReturnAddress());

    struct PlannedBone {
        VhBonePose* entry = nullptr;
        bool valid = false;
        bool is_clear = false;
        bool clear_rot = false;
        bool clear_xform = false;
        bool set_rot = false;
        bool set_xform = false;
        int tag = 0;
        uint32_t bone_index = 0u;
        float qx = 0.0f, qy = 0.0f, qz = 0.0f, qw = 1.0f;
        float tx = 0.0f, ty = 0.0f, tz = 0.0f;
        float sx = 1.0f, sy = 1.0f, sz = 1.0f;
    };

    try {
        std::vector<PlannedBone> plan(static_cast<size_t>(n));
        auto* raw_bytes = reinterpret_cast<uint8_t*>(bones);

        // Phase 1: validate every entry before modifying any bone.
        for (int i = 0; i < n; ++i) {
            auto* entry = reinterpret_cast<VhBonePose*>(
                raw_bytes + static_cast<size_t>(i) * static_cast<size_t>(stride));
            entry->result = 0;
            auto& p = plan[static_cast<size_t>(i)];
            p.entry = entry;
            p.tag = entry->tag;

            const int flags = entry->flags;
            if (p.tag < 0 || flags == 0 || (flags & ~kAllowedFlags) != 0)
                continue;

            if ((flags & VH_BONE_CLEAR) != 0) {
                p.is_clear = true;
                const int sub = flags & (VH_BONE_ROTATION | VH_BONE_TRANSFORM);
                p.clear_rot = (sub == 0) || ((sub & VH_BONE_ROTATION) != 0);
                p.clear_xform = (sub == 0) || ((sub & VH_BONE_TRANSFORM) != 0);
                p.valid = true;
                continue;
            }

            if ((flags & VH_BONE_ROTATION) != 0) {
                if (!std::isfinite(entry->rot[0]) || !std::isfinite(entry->rot[1]) ||
                    !std::isfinite(entry->rot[2])) {
                    continue;
                }
                euler_xyz_deg_to_quat(entry->rot[0], entry->rot[1], entry->rot[2],
                                      p.qx, p.qy, p.qz, p.qw);
                p.set_rot = true;
            }
            if ((flags & VH_BONE_TRANSFORM) != 0) {
                if (!std::isfinite(entry->pos[0]) || !std::isfinite(entry->pos[1]) ||
                    !std::isfinite(entry->pos[2]) || !std::isfinite(entry->scale[0]) ||
                    !std::isfinite(entry->scale[1]) || !std::isfinite(entry->scale[2]) ||
                    std::fabs(entry->pos[0]) > 1.0f || std::fabs(entry->pos[1]) > 1.0f ||
                    std::fabs(entry->pos[2]) > 1.0f || entry->scale[0] < 0.1f ||
                    entry->scale[0] > 4.0f || entry->scale[1] < 0.1f || entry->scale[1] > 4.0f ||
                    entry->scale[2] < 0.1f || entry->scale[2] > 4.0f) {
                    continue;
                }
                p.tx = entry->pos[0];
                p.ty = entry->pos[1];
                p.tz = entry->pos[2];
                p.sx = entry->scale[0];
                p.sy = entry->scale[1];
                p.sz = entry->scale[2];
                p.set_xform = true;
            }

            vise_native_ctx_v1 idx_call{};
            if (!invoke_game_ctx(vise::natives::PED::GET_PED_BONE_INDEX,
                                 {ped.a, ped.b, static_cast<uint32_t>(p.tag)}, idx_call) ||
                idx_call.return_count == 0u) {
                continue;
            }
            const int32_t bone_idx = static_cast<int32_t>(idx_call.returns[0]);
            if (bone_idx < 0)
                continue;
            p.bone_index = static_cast<uint32_t>(bone_idx);
            p.valid = true;
        }

        // Phase 2: apply validated changes atomically to bone_overrides & pose API.
        bool any_cleared = false;
        int done = 0;
        std::vector<BoneOverrideRec> to_apply;
        std::vector<BoneOverrideRec> ped_remaining;

        {
            auto& st = ext020_state();
            std::scoped_lock lock(st.mutex);
            // Room freed by clears in this batch is available starting from the next call.
            size_t slot_budget_used = st.bone_overrides.size();

            for (auto& p : plan) {
                if (!p.valid)
                    continue;
                if (p.is_clear) {
                    for (auto it = st.bone_overrides.begin(); it != st.bone_overrides.end();) {
                        if (it->ped_a == ped.a && it->ped_b == ped.b && it->bone_tag == p.tag) {
                            if (p.clear_rot && it->has_rotation) {
                                it->has_rotation = false;
                                it->qx = it->qy = it->qz = 0.0f;
                                it->qw = 1.0f;
                                it->rot_owner = nullptr;
                                any_cleared = true;
                            }
                            if (p.clear_xform && it->has_transform) {
                                it->has_transform = false;
                                it->tx = it->ty = it->tz = 0.0f;
                                it->sx = it->sy = it->sz = 1.0f;
                                it->xform_owner = nullptr;
                                any_cleared = true;
                            }
                            if (!it->has_rotation && !it->has_transform) {
                                it = st.bone_overrides.erase(it);
                                continue;
                            }
                        }
                        ++it;
                    }
                    p.entry->result = 1;
                    ++done;
                    continue;
                }

                auto existing = std::ranges::find_if(st.bone_overrides, [&](const BoneOverrideRec& e) {
                    return e.ped_a == ped.a && e.ped_b == ped.b && e.bone_tag == p.tag;
                });
                BoneOverrideRec* rec = nullptr;
                if (existing != st.bone_overrides.end()) {
                    rec = &(*existing);
                } else {
                    if (slot_budget_used >= kMaxBoneOverrides)
                        continue;
                    ++slot_budget_used;
                    BoneOverrideRec created{};
                    created.ped_a = ped.a;
                    created.ped_b = ped.b;
                    created.bone_tag = p.tag;
                    st.bone_overrides.push_back(created);
                    rec = &st.bone_overrides.back();
                }

                rec->bone_index = p.bone_index;
                if (p.set_rot) {
                    rec->has_rotation = true;
                    rec->qx = p.qx;
                    rec->qy = p.qy;
                    rec->qz = p.qz;
                    rec->qw = p.qw;
                    rec->rot_owner = owner;
                }
                if (p.set_xform) {
                    rec->has_transform = true;
                    rec->tx = p.tx;
                    rec->ty = p.ty;
                    rec->tz = p.tz;
                    rec->sx = p.sx;
                    rec->sy = p.sy;
                    rec->sz = p.sz;
                    rec->xform_owner = owner;
                }
                to_apply.push_back(*rec);
                p.entry->result = 1;
                ++done;
            }

            if (any_cleared) {
                for (const auto& e : st.bone_overrides) {
                    if (e.ped_a == ped.a && e.ped_b == ped.b)
                        ped_remaining.push_back(e);
                }
            }
        }

        if (any_cleared) {
            clear_bone_ped(*pose, ped.a, ped.b);
            for (const auto& rec : ped_remaining)
                (void)apply_bone_record(*pose, rec);
        } else {
            for (const auto& rec : to_apply)
                (void)apply_bone_record(*pose, rec);
        }
        return done;
    } catch (...) {
        return 0;
    }
}

VH_API uint32_t gameState(uint32_t* known)
{
    auto& st = vh0340_state();
    {
        std::scoped_lock lock(st.state_mu);
        st.state_watching = true;
    }

    uint32_t bits = 0u;
    uint32_t out_known = VH_STATE_MENU | VH_STATE_NOT_READY;

    if (script_context() && game_host() != nullptr) {
        vh0340_sample_game_state_on_script(bits, out_known);
    } else {
        {
            std::scoped_lock lock(st.state_mu);
            bits = st.cached_state_bits;
            out_known = st.cached_state_known | VH_STATE_MENU | VH_STATE_NOT_READY;
        }
        bits &= ~VH_STATE_MENU;
        if (inputOwnerTop(nullptr, 0) > 0)
            bits |= VH_STATE_MENU;

        vise_gameui_api_v1 api{};
        if (ui_api(api) && api.available &&
            (VH_UI_HAS(api, phone_screen_state) || VH_UI_HAS(api, phone_is_open))) {
            out_known |= VH_STATE_PHONE;
            if (phoneScreenOpen() != FALSE)
                bits |= VH_STATE_PHONE;
            else
                bits &= ~VH_STATE_PHONE;
        }
    }

    const uint64_t last_tick = runtime().last_tick_ms.load(std::memory_order_acquire);
    const uint64_t now_ms = GetTickCount64();
    if (last_tick == 0u) {
        bits |= VH_STATE_NOT_READY;
        out_known |= VH_STATE_NOT_READY;
    } else if (now_ms >= last_tick && (now_ms - last_tick) >= 250u) {
        bits |= VH_STATE_PAUSED | VH_STATE_NOT_READY;
        out_known |= VH_STATE_PAUSED | VH_STATE_NOT_READY;
        out_known &= ~(VH_STATE_MAP | VH_STATE_PAUSE_MENU);
        bits &= ~(VH_STATE_MAP | VH_STATE_PAUSE_MENU);
    } else {
        bits &= ~VH_STATE_NOT_READY;
    }

    if (known)
        *known = out_known;
    return bits;
}

// ---- 4. Plugin Config & Rolling Log (0.32.0) -------------------------------

VH_API int configGetString(const char* section, const char* key, const char* def, char* out, int cap)
{
    std::filesystem::path ini_path;
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
    const void* ret_addr = _ReturnAddress();
#else
    const void* ret_addr = nullptr;
#endif
    if (!vh0340_resolve_caller_file(ret_addr, L".ini", ini_path)) {
        if (!def) {
            copy_utf8({}, out, cap);
            return -1;
        }
        return copy_utf8(def, out, cap);
    }
    return vh0340_config_get_string_path(ini_path, section, key, def, out, cap);
}

VH_API int configGetInt(const char* section, const char* key, int def)
{
    std::filesystem::path ini_path;
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
    const void* ret_addr = _ReturnAddress();
#else
    const void* ret_addr = nullptr;
#endif
    if (!vh0340_resolve_caller_file(ret_addr, L".ini", ini_path))
        return def;
    char buf[128]{};
    const int n = vh0340_config_get_string_path(ini_path, section, key, nullptr, buf, static_cast<int>(sizeof(buf)));
    if (n <= 0 || n >= static_cast<int>(sizeof(buf)))
        return def;
    const std::string_view sv = vh0340_trim(std::string_view(buf, static_cast<size_t>(n)));
    if (sv.empty())
        return def;
    std::string tmp(sv);
    char* end = nullptr;
    errno = 0;
    const long long parsed = std::strtoll(tmp.c_str(), &end, 0);
    if (errno != 0 || end != tmp.c_str() + tmp.size() ||
        parsed < static_cast<long long>(INT_MIN) || parsed > static_cast<long long>(INT_MAX)) {
        return def;
    }
    return static_cast<int>(parsed);
}

VH_API float configGetFloat(const char* section, const char* key, float def)
{
    std::filesystem::path ini_path;
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
    const void* ret_addr = _ReturnAddress();
#else
    const void* ret_addr = nullptr;
#endif
    if (!vh0340_resolve_caller_file(ret_addr, L".ini", ini_path))
        return def;
    char buf[128]{};
    const int n = vh0340_config_get_string_path(ini_path, section, key, nullptr, buf, static_cast<int>(sizeof(buf)));
    if (n <= 0 || n >= static_cast<int>(sizeof(buf)))
        return def;
    const std::string_view sv = vh0340_trim(std::string_view(buf, static_cast<size_t>(n)));
    if (sv.empty())
        return def;
    double parsed = 0.0;
    const auto res = std::from_chars(sv.data(), sv.data() + sv.size(), parsed);
    if (res.ec != std::errc{} || res.ptr != sv.data() + sv.size() || !std::isfinite(parsed))
        return def;
    const float f = static_cast<float>(parsed);
    return std::isfinite(f) ? f : def;
}

VH_API BOOL configGetBool(const char* section, const char* key, BOOL def)
{
    std::filesystem::path ini_path;
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
    const void* ret_addr = _ReturnAddress();
#else
    const void* ret_addr = nullptr;
#endif
    if (!vh0340_resolve_caller_file(ret_addr, L".ini", ini_path))
        return def;
    char buf[64]{};
    const int n = vh0340_config_get_string_path(ini_path, section, key, nullptr, buf, static_cast<int>(sizeof(buf)));
    if (n <= 0 || n >= static_cast<int>(sizeof(buf)))
        return def;
    const std::string low = vh0340_ascii_lower(vh0340_trim(std::string_view(buf, static_cast<size_t>(n))));
    if (low == "1" || low == "true" || low == "on")
        return TRUE;
    if (low == "0" || low == "false" || low == "off")
        return FALSE;
    return def;
}

VH_API BOOL configSet(const char* section, const char* key, const char* value)
{
    std::filesystem::path ini_path;
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
    const void* ret_addr = _ReturnAddress();
#else
    const void* ret_addr = nullptr;
#endif
    if (!vh0340_resolve_caller_file(ret_addr, L".ini", ini_path))
        return FALSE;
    return vh0340_config_set_path(ini_path, section, key, value);
}

VH_API int configVersion(void)
{
    std::filesystem::path ini_path;
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
    const void* ret_addr = _ReturnAddress();
#else
    const void* ret_addr = nullptr;
#endif
    if (!vh0340_resolve_caller_file(ret_addr, L".ini", ini_path))
        return 0;
    return vh0340_config_version_path(ini_path);
}

VH_API BOOL modLog(const char* utf8)
{
    std::filesystem::path log_path;
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(VISE_VH_PENGVIN)
    const void* ret_addr = _ReturnAddress();
#else
    const void* ret_addr = nullptr;
#endif
    if (!vh0340_resolve_caller_file(ret_addr, L".log", log_path))
        return FALSE;
    return vh0340_enqueue_mod_log(log_path, utf8);
}

VH_API int configGetStringIn(const char* iniPath, const char* section, const char* key,
                             const char* def, char* out, int cap)
{
    std::filesystem::path path;
    if (!vh0340_validate_explicit_path(iniPath, ".ini", path)) {
        if (!def) {
            copy_utf8({}, out, cap);
            return -1;
        }
        return copy_utf8(def, out, cap);
    }
    return vh0340_config_get_string_path(path, section, key, def, out, cap);
}

VH_API BOOL configSetIn(const char* iniPath, const char* section, const char* key, const char* value)
{
    std::filesystem::path path;
    if (!vh0340_validate_explicit_path(iniPath, ".ini", path))
        return FALSE;
    return vh0340_config_set_path(path, section, key, value);
}

VH_API int configVersionIn(const char* iniPath)
{
    std::filesystem::path path;
    if (!vh0340_validate_explicit_path(iniPath, ".ini", path))
        return 0;
    return vh0340_config_version_path(path);
}

VH_API BOOL modLogIn(const char* logPath, const char* utf8)
{
    std::filesystem::path path;
    if (!vh0340_validate_explicit_path(logPath, ".log", path))
        return FALSE;
    return vh0340_enqueue_mod_log(path, utf8);
}

// ---- 5. Phone Badge, Mod Isolation, Pause Saves & Save Backups -------------

VH_API BOOL phoneAppBadge(uint32_t id, BOOL on)
{
    if (id == 0u)
        return FALSE;

    auto& rt = runtime();
    vise_vh_compat_services_v1 services{};
    uint32_t vise_id = 0u;
    bool found = false;
    {
        std::scoped_lock lock(rt.mutex);
        services = rt.services;
        for (auto& app : rt.phone_apps) {
            if (app.vh_id == id) {
                app.badge = (on != FALSE);
                app.badge_dirty = true;
                vise_id = app.vise_id;
                found = true;
                break;
            }
        }
    }
    if (!found)
        return FALSE;

    if (vise_id != 0u && script_context()) {
        vise_gameui_api_v1 api{};
        if (fetch_gameui_api(services, api) && VH_UI_HAS(api, phone_app_dot)) {
            if (api.phone_app_dot(api.ctx, vise_id, on != FALSE ? 1 : 0) == VISE_OK) {
                std::scoped_lock lock(rt.mutex);
                for (auto& app : rt.phone_apps) {
                    if (app.vh_id == id) {
                        app.badge_dirty = false;
                        break;
                    }
                }
            }
        }
    }
    return TRUE;
}

VH_API int getModAside(const char* id, char* why, int cap)
{
    copy_utf8({}, why, cap);
    if (!id || id[0] == '\0')
        return 0;

    try {
        const std::string key = vh0340_norm_mod_id(id);
        if (key.empty())
            return 0;

        {
            auto& st = vh0340_state();
            std::scoped_lock lock(st.aside_mu);
            vh0340_ensure_setaside_loaded_locked(st);
            if (const auto it = st.setaside_entries.find(key); it != st.setaside_entries.end()) {
                copy_utf8(it->second, why, cap);
                return 1;
            }
            if (const auto it = st.held_entries.find(key); it != st.held_entries.end()) {
                copy_utf8(it->second, why, cap);
                return 2;
            }
        }

        // Also reflect plugins recorded with VH_PLUGIN_SET_ASIDE / VH_PLUGIN_HELD.
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        for (const auto& plugin : rt.plugins) {
            if (vh0340_norm_mod_id(plugin.first) != key)
                continue;
            if (plugin.second == VH_PLUGIN_SET_ASIDE) {
                copy_utf8("set aside after a fault in an earlier run", why, cap);
                return 1;
            }
            if (plugin.second == VH_PLUGIN_HELD) {
                copy_utf8("held out for this start only (safe mode or culprit search)", why, cap);
                return 2;
            }
        }
        return 0;
    } catch (...) {
        return 0;
    }
}

VH_API int turnPluginOn(const char* file)
{
    if (!file || file[0] == '\0')
        return 0;
    try {
        const std::string key = vh0340_norm_mod_id(file);
        if (key.empty())
            return 0;

        bool was_in_file = false;
        bool persisted = true;
        {
            auto& st = vh0340_state();
            std::scoped_lock lock(st.aside_mu);
            vh0340_ensure_setaside_loaded_locked(st);
            const auto it = st.setaside_entries.find(key);
            if (it != st.setaside_entries.end()) {
                st.setaside_entries.erase(it);
                was_in_file = true;
                persisted = vh0340_save_setaside_locked(st);
            }
        }

        bool was_in_plugins = false;
        {
            auto& rt = runtime();
            std::scoped_lock lock(rt.mutex);
            for (auto& plugin : rt.plugins) {
                if (vh0340_norm_mod_id(plugin.first) == key && plugin.second == VH_PLUGIN_SET_ASIDE) {
                    plugin.second = 0u;
                    was_in_plugins = true;
                }
            }
        }

        if (!was_in_file && !was_in_plugins)
            return 0;
        return persisted ? 1 : 2;
    } catch (...) {
        return 0;
    }
}

VH_API BOOL holdPauseSave(DWORD ms, const char* why)
{
    if (!script_context() || game_host() == nullptr)
        return FALSE;

    auto& st = vh0340_state();
    if (ms == 0u) {
        std::scoped_lock lock(st.pause_save_mu);
        st.pause_save_remaining_ms = 0.0;
        st.pause_save_why.clear();
        st.pause_save_owner = nullptr;
        st.pause_save_banner_until_ms = 0u;
        st.pause_save_last_held_bits = 0u;
        return TRUE;
    }

    char reason_buf[192]{};
    if (why && why[0] != '\0')
        copy_utf8(why, reason_buf, static_cast<int>(sizeof(reason_buf)));
    else
        copy_utf8("Saving from the pause menu is held by a mod", reason_buf, static_cast<int>(sizeof(reason_buf)));

    const HMODULE owner = caller_owner(_ReturnAddress());
    {
        std::scoped_lock lock(st.pause_save_mu);
        st.pause_save_remaining_ms = static_cast<double>(ms);
        st.pause_save_why = reason_buf;
        st.pause_save_owner = owner;
    }

    const auto svc = get_services();
    if (svc.hold_saves) {
        const uint32_t held_bits = svc.hold_saves(svc.ctx, ms);
        if (held_bits != UINT32_MAX) {
            std::scoped_lock lock(st.pause_save_mu);
            const uint32_t newly_blocked = held_bits & ~st.pause_save_last_held_bits;
            st.pause_save_last_held_bits = held_bits;
            if (newly_blocked != 0u) {
                st.pause_saves_refused.fetch_add(1, std::memory_order_acq_rel);
                st.pause_save_banner_until_ms = GetTickCount64() + 8000u;
            }
        }
    }
    return TRUE;
}

VH_API int pauseSavesRefused(void)
{
    return vh0340_state().pause_saves_refused.load(std::memory_order_acquire);
}

VH_API int savesState(void)
{
    auto& st = vh0340_state();
    if (st.saves_busy.load(std::memory_order_acquire))
        return VH_SAVES_BUSY;

    const std::filesystem::path saves_dir = vh0340_resolve_saves_folder();
    if (saves_dir.empty())
        return VH_SAVES_OFF;

    const std::filesystem::path backup_root = vh0340_saves_backup_root();
    if (backup_root.empty())
        return VH_SAVES_IDLE;

    std::error_code ec;
    if (std::filesystem::exists(backup_root / L"restore-finishing.txt", ec) && !ec)
        return VH_SAVES_FINISHING;

    const SavesQueueRecord q = vh0340_read_saves_queue(backup_root);
    if (!q.present)
        return VH_SAVES_IDLE;
    if (!q.valid)
        return VH_SAVES_PENDING;
    if (!q.confirmed && q.queued_epoch > 0) {
        const int64_t now_sec = vh0340_now_unix_seconds();
        const int64_t newest_save = vh0340_newest_save_mtime_unix(saves_dir);
        if (now_sec < q.queued_epoch - 60 ||
            (newest_save > 0 && newest_save > q.queued_epoch + 86400)) {
            return VH_SAVES_ASKING;
        }
    }
    return VH_SAVES_PENDING;
}

VH_API int savesInfo(char* out, int cap)
{
    try {
        const std::filesystem::path saves_dir = vh0340_resolve_saves_folder();
        const std::filesystem::path backup_root = vh0340_saves_backup_root();
        const SavesQueueRecord q = vh0340_read_saves_queue(backup_root);

        std::string last_status;
        {
            auto& st = vh0340_state();
            std::scoped_lock lock(st.saves_mu);
            last_status = st.saves_last_status;
        }

        std::string line1 = saves_dir.empty() ? std::string{} : vh0340_wide_to_utf8(saves_dir.wstring());
        std::string line2 = (q.present && q.valid) ? q.id : std::string{};
        std::string combined = line1 + "\n" + line2 + "\n" + last_status;
        return copy_utf8(combined, out, cap);
    } catch (...) {
        return copy_utf8("\n\n", out, cap);
    }
}

VH_API int savesList(char* out, int cap)
{
    try {
        const std::filesystem::path backup_root = vh0340_saves_backup_root();
        std::error_code ec;
        if (backup_root.empty() || !std::filesystem::is_directory(backup_root, ec) || ec)
            return copy_utf8({}, out, cap);

        struct BackupLine {
            std::string sort_key;
            std::string json;
        };
        std::vector<BackupLine> items;

        for (const auto& entry : std::filesystem::directory_iterator(backup_root, ec)) {
            if (ec)
                break;
            if (!entry.is_directory(ec) || ec)
                continue;
            const std::string id = vh0340_wide_to_utf8(entry.path().filename().wstring());
            if (!vh0340_valid_backup_id(id))
                continue;

            const auto meta_path = entry.path() / L"meta.json";
            std::string raw_meta;
            FILETIME mt{};
            uint64_t sz = 0u;
            bool existed = false;
            if (vh0340_read_whole_file(meta_path, raw_meta, mt, sz, existed) && existed && !raw_meta.empty()) {
                // Normalize single-line JSONL object.
                std::string compact;
                compact.reserve(raw_meta.size());
                for (char c : raw_meta) {
                    if (c != '\r' && c != '\n')
                        compact.push_back(c);
                }
                if (!compact.empty()) {
                    items.push_back(BackupLine{id, std::move(compact)});
                    continue;
                }
            }

            // Synthesize metadata if meta.json was absent.
            uint64_t total_bytes = 0u;
            std::vector<std::string> names;
            const auto files_dir = entry.path() / L"files";
            if (std::filesystem::is_directory(files_dir, ec) && !ec) {
                for (const auto& f : std::filesystem::directory_iterator(files_dir, ec)) {
                    if (ec)
                        break;
                    if (!f.is_regular_file(ec) || ec)
                        continue;
                    names.push_back(vh0340_wide_to_utf8(f.path().filename().wstring()));
                    total_bytes += f.file_size(ec);
                }
            }
            std::sort(names.begin(), names.end());
            std::string json = "{\"id\":\"" + vh0340_json_escape(id) +
                               "\",\"before\":false,\"time\":\"" + vh0340_json_escape(id.substr(0u, 15u)) +
                               "\",\"runner\":\"VISE\",\"bytes\":" + std::to_string(total_bytes) +
                               ",\"saves\":[";
            for (size_t i = 0u; i < names.size(); ++i) {
                if (i > 0u)
                    json += ',';
                json += '"' + vh0340_json_escape(names[i]) + '"';
            }
            json += "]}";
            items.push_back(BackupLine{id, std::move(json)});
        }

        // Newest first.
        std::sort(items.begin(), items.end(), [](const BackupLine& a, const BackupLine& b) {
            return a.sort_key > b.sort_key;
        });

        std::string result;
        for (size_t i = 0u; i < items.size(); ++i) {
            if (i > 0u)
                result += '\n';
            result += items[i].json;
        }
        return copy_utf8(result, out, cap);
    } catch (...) {
        return copy_utf8({}, out, cap);
    }
}

VH_API int savesBackup(void)
{
    const std::filesystem::path saves_dir = vh0340_resolve_saves_folder();
    if (saves_dir.empty()) {
        vh0340_set_saves_status("save folder is not known");
        return 0;
    }
    const std::filesystem::path backup_root = vh0340_saves_backup_root();
    if (backup_root.empty()) {
        vh0340_set_saves_status("backup folder is not available");
        return 0;
    }
    std::error_code ec;
    if (std::filesystem::exists(backup_root / L"restore-finishing.txt", ec) && !ec) {
        vh0340_set_saves_status("restore is finishing");
        return 0;
    }

    auto& st = vh0340_state();
    bool expected = false;
    if (!st.saves_busy.compare_exchange_strong(expected, true, std::memory_order_acq_rel)) {
        vh0340_set_saves_status("saves worker is busy");
        return 0;
    }

    vh0340_join_saves_worker();
    try {
        std::scoped_lock lock(st.saves_mu);
        st.saves_worker = std::thread([saves_dir, backup_root]() noexcept {
            auto& s = vh0340_state();
            try {
                std::error_code inner_ec;
                std::filesystem::create_directories(backup_root, inner_ec);
                if (inner_ec) {
                    vh0340_set_saves_status("could not create backup directory");
                    s.saves_busy.store(false, std::memory_order_release);
                    return;
                }

                SYSTEMTIME lt{};
                GetLocalTime(&lt);
                char stamp[32]{};
                std::snprintf(stamp, sizeof(stamp), "%04u%02u%02u-%02u%02u%02u",
                              static_cast<unsigned>(lt.wYear), static_cast<unsigned>(lt.wMonth),
                              static_cast<unsigned>(lt.wDay), static_cast<unsigned>(lt.wHour),
                              static_cast<unsigned>(lt.wMinute), static_cast<unsigned>(lt.wSecond));
                const std::string time_str(stamp);
                std::string id = time_str;
                std::filesystem::path dest = backup_root / std::filesystem::path(id);
                for (int suffix = 1; std::filesystem::exists(dest, inner_ec) && suffix < 1000; ++suffix) {
                    char suf[16]{};
                    std::snprintf(suf, sizeof(suf), "-%03d", suffix);
                    id = time_str + suf;
                    dest = backup_root / std::filesystem::path(id);
                }

                const std::filesystem::path files_dir = dest / L"files";
                std::filesystem::create_directories(files_dir, inner_ec);
                if (inner_ec) {
                    vh0340_set_saves_status("could not create backup files directory");
                    s.saves_busy.store(false, std::memory_order_release);
                    return;
                }

                uint64_t total_bytes = 0u;
                std::vector<std::string> names;
                for (const auto& entry : std::filesystem::directory_iterator(saves_dir, inner_ec)) {
                    if (inner_ec)
                        break;
                    if (!entry.is_regular_file(inner_ec) || inner_ec)
                        continue;
                    const auto fname = entry.path().filename();
                    std::filesystem::copy_file(entry.path(), files_dir / fname,
                                               std::filesystem::copy_options::overwrite_existing, inner_ec);
                    if (inner_ec) {
                        vh0340_set_saves_status("failed copying save file");
                        s.saves_busy.store(false, std::memory_order_release);
                        return;
                    }
                    names.push_back(vh0340_wide_to_utf8(fname.wstring()));
                    total_bytes += entry.file_size(inner_ec);
                }
                std::sort(names.begin(), names.end());

                std::string runner = "VISE";
                {
                    auto& rt = runtime();
                    std::scoped_lock rlock(rt.mutex);
                    if (!rt.layer.empty())
                        runner = rt.layer;
                }

                std::string meta = "{\"id\":\"" + vh0340_json_escape(id) +
                                   "\",\"before\":false,\"time\":\"" + vh0340_json_escape(time_str) +
                                   "\",\"runner\":\"" + vh0340_json_escape(runner) +
                                   "\",\"bytes\":" + std::to_string(total_bytes) + ",\"saves\":[";
                for (size_t i = 0u; i < names.size(); ++i) {
                    if (i > 0u)
                        meta += ',';
                    meta += '"' + vh0340_json_escape(names[i]) + '"';
                }
                meta += "]}";
                if (!vh0340_atomic_write_file(dest / L"meta.json", meta)) {
                    vh0340_set_saves_status("failed writing backup metadata");
                } else {
                    vh0340_set_saves_status("backed up " + std::to_string(names.size()) + " file(s) to " + id);
                }
            } catch (...) {
                vh0340_set_saves_status("backup failed");
            }
            s.saves_busy.store(false, std::memory_order_release);
        });
        return 1;
    } catch (...) {
        st.saves_busy.store(false, std::memory_order_release);
        vh0340_set_saves_status("could not start backup worker");
        return 0;
    }
}

VH_API int savesRestore(const char* id)
{
    if (!id || !vh0340_valid_backup_id(id)) {
        vh0340_set_saves_status("invalid backup id");
        return 0;
    }
    const std::filesystem::path saves_dir = vh0340_resolve_saves_folder();
    if (saves_dir.empty()) {
        vh0340_set_saves_status("save folder is not known");
        return 0;
    }
    const std::filesystem::path backup_root = vh0340_saves_backup_root();
    if (backup_root.empty()) {
        vh0340_set_saves_status("backup folder is not available");
        return 0;
    }
    std::error_code ec;
    if (std::filesystem::exists(backup_root / L"restore-finishing.txt", ec) && !ec) {
        vh0340_set_saves_status("restore is already finishing");
        return 0;
    }

    const std::string target_id(id);
    std::wstring wide_id;
    if (!vh0340_utf8_to_wide(target_id, wide_id)) {
        vh0340_set_saves_status("invalid backup id");
        return 0;
    }
    const std::filesystem::path backup_dir = backup_root / wide_id;
    if (!std::filesystem::is_directory(backup_dir / L"files", ec) || ec) {
        vh0340_set_saves_status("backup not found: " + target_id);
        return 0;
    }

    auto& st = vh0340_state();
    bool expected = false;
    if (!st.saves_busy.compare_exchange_strong(expected, true, std::memory_order_acq_rel)) {
        vh0340_set_saves_status("saves worker is busy");
        return 0;
    }

    vh0340_join_saves_worker();
    try {
        std::scoped_lock lock(st.saves_mu);
        st.saves_worker = std::thread([backup_root, target_id]() noexcept {
            auto& s = vh0340_state();
            try {
                const SavesQueueRecord prev = vh0340_read_saves_queue(backup_root);
                const bool confirm = prev.present && prev.valid && prev.id == target_id;
                const std::string content =
                    "id=" + target_id + "\r\n" +
                    "queued_epoch=" + std::to_string(vh0340_now_unix_seconds()) + "\r\n" +
                    "confirmed=" + (confirm ? "1" : "0") + "\r\n";
                if (!vh0340_atomic_write_file(backup_root / L"restore-queue.txt", content)) {
                    vh0340_set_saves_status("could not write restore queue");
                } else {
                    vh0340_set_saves_status("queued restore " + target_id + " for next start");
                }
            } catch (...) {
                vh0340_set_saves_status("restore queue failed");
            }
            s.saves_busy.store(false, std::memory_order_release);
        });
        return 1;
    } catch (...) {
        st.saves_busy.store(false, std::memory_order_release);
        vh0340_set_saves_status("could not start restore worker");
        return 0;
    }
}

VH_API int savesCancel(void)
{
    const std::filesystem::path saves_dir = vh0340_resolve_saves_folder();
    if (saves_dir.empty()) {
        vh0340_set_saves_status("save folder is not known");
        return 0;
    }
    const std::filesystem::path backup_root = vh0340_saves_backup_root();
    if (backup_root.empty()) {
        vh0340_set_saves_status("backup folder is not available");
        return 0;
    }
    std::error_code ec;
    if (std::filesystem::exists(backup_root / L"restore-finishing.txt", ec) && !ec) {
        vh0340_set_saves_status("too late to cancel finishing restore");
        return 0;
    }
    const auto qfile = backup_root / L"restore-queue.txt";
    if (!std::filesystem::exists(qfile, ec) || ec) {
        vh0340_set_saves_status("no restore queued");
        return 0;
    }

    auto& st = vh0340_state();
    bool expected = false;
    if (!st.saves_busy.compare_exchange_strong(expected, true, std::memory_order_acq_rel)) {
        vh0340_set_saves_status("saves worker is busy");
        return 0;
    }

    vh0340_join_saves_worker();
    try {
        std::scoped_lock lock(st.saves_mu);
        st.saves_worker = std::thread([qfile]() noexcept {
            auto& s = vh0340_state();
            try {
                std::error_code del_ec;
                std::filesystem::remove(qfile, del_ec);
                if (del_ec)
                    vh0340_set_saves_status("could not cancel queued restore");
                else
                    vh0340_set_saves_status("cancelled queued restore");
            } catch (...) {
                vh0340_set_saves_status("could not cancel queued restore");
            }
            s.saves_busy.store(false, std::memory_order_release);
        });
        return 1;
    } catch (...) {
        st.saves_busy.store(false, std::memory_order_release);
        vh0340_set_saves_status("could not start cancel worker");
        return 0;
    }
}
