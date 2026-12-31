#include <vise/bink_skip.hpp>

#include <algorithm>
#include <array>
#include <chrono>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <mutex>
#include <shared_mutex>
#include <thread>
#include <unordered_map>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::core {
namespace {

constexpr size_t kMaxFrameSets = 3u;
constexpr size_t kMaxPlaneBytes = 64u * 1024u * 1024u;
constexpr uintptr_t kMinValidPtr = 0x10000u;

std::string_view trim_ascii(std::string_view s) noexcept
{
    while (!s.empty() && std::isspace(static_cast<unsigned char>(s.front())) != 0)
        s.remove_prefix(1u);
    while (!s.empty() && std::isspace(static_cast<unsigned char>(s.back())) != 0)
        s.remove_suffix(1u);
    return s;
}

bool ascii_iequals(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (size_t i = 0; i < a.size(); ++i) {
        if (std::tolower(static_cast<unsigned char>(a[i])) !=
            std::tolower(static_cast<unsigned char>(b[i]))) {
            return false;
        }
    }
    return true;
}

std::atomic<bool> g_world_entered{false};

} // namespace

bool BinkSkipPolicy::should_skip(BinkMovieSummary info, bool world_entered) noexcept
{
    if (info.frames == 0u || info.looping)
        return false;
    if (world_entered || intro_seen_.load(std::memory_order_acquire))
        return false;
    if (info.width == kBinkIntroWidth && info.height == kBinkIntroHeight &&
        info.frames == kBinkIntroFrames) {
        intro_seen_.store(true, std::memory_order_release);
    }
    return true;
}

bool extract_bink_plane_fills(const BinkMovieHeader* movie, const uint8_t* frame_buffers,
                              std::vector<BinkPlaneFill>& out) noexcept
{
    out.clear();
    if (!movie || !frame_buffers)
        return false;

    const uint32_t mw = movie->width;
    const uint32_t mh = movie->height;
    if (mw == 0u || mh == 0u || mw > 8192u || mh > 4320u)
        return false;

    BinkFrameBuffersHeader hdr{};
    std::memcpy(&hdr, frame_buffers, sizeof(hdr));
    if (hdr.total_frames <= 0 || static_cast<size_t>(hdr.total_frames) > kMaxFrameSets)
        return false;

    if (hdr.ya_buffer_width < mw || hdr.ya_buffer_width > mw + 256u ||
        hdr.ya_buffer_height < mh || hdr.ya_buffer_height > mh + 256u) {
        return false;
    }

    const uint32_t min_cw = std::max<uint32_t>(mw / 2u, 1u);
    const uint32_t min_ch = std::max<uint32_t>(mh / 2u, 1u);
    if (hdr.crcb_buffer_width < min_cw || hdr.crcb_buffer_width > hdr.ya_buffer_width ||
        hdr.crcb_buffer_height < min_ch || hdr.crcb_buffer_height > hdr.ya_buffer_height) {
        return false;
    }

    const uint8_t* const sets_base = frame_buffers + sizeof(BinkFrameBuffersHeader);
    try {
        for (size_t idx = 0; idx < static_cast<size_t>(hdr.total_frames); ++idx) {
            BinkFramePlaneSet set{};
            std::memcpy(&set, sets_base + idx * sizeof(BinkFramePlaneSet), sizeof(set));

            struct PlaneSpec {
                BinkPlane plane;
                uint32_t min_w;
                uint32_t h;
                uint8_t fill_byte;
            };
            const std::array<PlaneSpec, 3> specs = {{
                {set.y_plane, hdr.ya_buffer_width, hdr.ya_buffer_height, kBinkBroadcastBlackY},
                {set.cr_plane, hdr.crcb_buffer_width, hdr.crcb_buffer_height, kBinkBroadcastBlackChroma},
                {set.cb_plane, hdr.crcb_buffer_width, hdr.crcb_buffer_height, kBinkBroadcastBlackChroma},
            }};

            for (const auto& s : specs) {
                if (s.plane.allocate == 0u || s.plane.buffer == nullptr)
                    continue;
                const auto ptr = reinterpret_cast<uintptr_t>(s.plane.buffer);
                if (ptr < kMinValidPtr) {
                    out.clear();
                    return false;
                }
                const uint64_t max_pitch = static_cast<uint64_t>(s.min_w) * 4u;
                if (s.plane.buffer_pitch < s.min_w ||
                    static_cast<uint64_t>(s.plane.buffer_pitch) > max_pitch) {
                    out.clear();
                    return false;
                }
                const uint64_t len =
                    static_cast<uint64_t>(s.plane.buffer_pitch) * static_cast<uint64_t>(s.h);
                if (len == 0u || len > kMaxPlaneBytes) {
                    out.clear();
                    return false;
                }
                out.push_back(BinkPlaneFill{ptr, static_cast<size_t>(len), s.fill_byte});
            }
        }
    } catch (...) {
        out.clear();
        return false;
    }

    return !out.empty();
}

bool has_runner_bink_skip_env(EnvLookupFn lookup, void* user, std::string* matched_var)
{
    if (!lookup)
        return false;
    std::string val;

    for (const char* name : {"LARP_SKIP_BINK", "VICTORY_SKIP_BINK", "KELVAROQ_SKIP_BINK"}) {
        val.clear();
        if (lookup(user, name, val)) {
            const std::string_view v = trim_ascii(val);
            if (!v.empty() && v != "0" && !ascii_iequals(v, "off") && !ascii_iequals(v, "false")) {
                if (matched_var)
                    *matched_var = std::string(name) + "=" + std::string(v);
                return true;
            }
        }
    }

    for (const char* name : {"LARP_SKIP_INTRO", "KELVAROQ_SKIP_INTRO"}) {
        val.clear();
        if (lookup(user, name, val)) {
            const std::string_view v = trim_ascii(val);
            if (v == "1" || ascii_iequals(v, "on") || ascii_iequals(v, "true")) {
                if (matched_var)
                    *matched_var = std::string(name) + "=" + std::string(v);
                return true;
            }
        }
    }

    return false;
}

bool is_hooked_prologue(const uint8_t* code, size_t len) noexcept
{
    if (!code || len < 2u)
        return false;
    // JMP rel32 (E9) or short JMP rel8 (EB)
    if (code[0] == 0xE9u || code[0] == 0xEBu)
        return true;
    // JMP [RIP+disp32] (FF 25)
    if (len >= 6u && code[0] == 0xFFu && code[1] == 0x25u)
        return true;
    // MOV RAX, imm64; JMP RAX (48 B8 <8> FF E0)
    if (len >= 12u && code[0] == 0x48u && code[1] == 0xB8u &&
        code[10] == 0xFFu && code[11] == 0xE0u) {
        return true;
    }
    // MOV R10, imm64; JMP R10 (49 BA <8> 41 FF E2)
    if (len >= 13u && code[0] == 0x49u && code[1] == 0xBAu &&
        code[10] == 0x41u && code[11] == 0xFFu && code[12] == 0xE2u) {
        return true;
    }
    // PUSH imm32; RET (68 <4> C3)
    if (len >= 6u && code[0] == 0x68u && code[5] == 0xC3u)
        return true;
    return false;
}

void bink_skip_notify_world_entered() noexcept
{
    g_world_entered.store(true, std::memory_order_release);
}

bool bink_skip_world_entered() noexcept
{
    return g_world_entered.load(std::memory_order_acquire);
}

#ifdef _WIN32

namespace {

bool ascii_istarts_with(std::string_view s, std::string_view prefix) noexcept
{
    if (s.size() < prefix.size())
        return false;
    return ascii_iequals(s.substr(0u, prefix.size()), prefix);
}

enum ExportIndex : size_t {
    kClose = 0,
    kWait,
    kShouldSkip,
    kDoFrame,
    kDoFrameAsync,
    kDoFrameAsyncMulti,
    kDoFrameAsyncWait,
    kNextFrame,
    kGoto,
    kRegisterFrameBuffers,
    kExportCount,
};

constexpr std::array<const char*, kExportCount> kExportNames = {{
    "BinkClose",
    "BinkWait",
    "BinkShouldSkip",
    "BinkDoFrame",
    "BinkDoFrameAsync",
    "BinkDoFrameAsyncMulti",
    "BinkDoFrameAsyncWait",
    "BinkNextFrame",
    "BinkGoto",
    "BinkRegisterFrameBuffers",
}};

using BinkFn = uintptr_t(__stdcall*)(BinkMovieHeader*, uintptr_t, uintptr_t, uintptr_t);

struct MovieEntry {
    int8_t skipped = -1; // -1 undecided, 0 pass-through, 1 skipped
    bool filled = false;
    std::vector<BinkPlaneFill> planes;
};

struct InstalledSlot {
    void** iat_slot = nullptr;
    void* original = nullptr;
    void* wrapper = nullptr;
};

struct RuntimeState {
    std::atomic<bool> active{false};
    std::atomic<bool> capturing_buffers{false};
    std::array<std::atomic<uintptr_t>, kExportCount> originals{};
    BinkSkipPolicy policy{};
    std::shared_mutex movies_mu;
    std::unordered_map<uintptr_t, MovieEntry> movies;
    std::mutex install_mu;
    std::vector<InstalledSlot> installed_slots;
    BinkSkipGuard::LogFn log_fn = nullptr;
    void* log_user = nullptr;
};

RuntimeState& runtime() noexcept
{
    static RuntimeState s;
    return s;
}

void emit_log(const char* msg) noexcept
{
    auto& r = runtime();
    if (r.log_fn && msg)
        r.log_fn(r.log_user, msg);
}

uintptr_t call_original(ExportIndex idx, BinkMovieHeader* movie,
                        uintptr_t a, uintptr_t b, uintptr_t c) noexcept
{
    const uintptr_t addr = runtime().originals[idx].load(std::memory_order_acquire);
    if (addr == 0u)
        return 0u;
    auto fn = reinterpret_cast<BinkFn>(addr);
    return fn(movie, a, b, c);
}

bool memset_seh(void* dst, int value, size_t len) noexcept
{
    __try {
        std::memset(dst, value, len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool read_movie_summary_seh(const BinkMovieHeader* movie, BinkMovieSummary& out) noexcept
{
    __try {
        out.width = movie->width;
        out.height = movie->height;
        out.frames = movie->frames;
        out.looping = (movie->open_flags & kBinkOpenFlagWillLoop) != 0u;
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

void pin_movie_to_last_frame_seh(BinkMovieHeader* movie) noexcept
{
    __try {
        const uint32_t frames = movie->frames;
        movie->frame_num = frames;
        movie->last_frame_num = frames;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
}

bool copy_frame_buffers_header_seh(const uint8_t* ptr, BinkFrameBuffersHeader& out) noexcept
{
    __try {
        std::memcpy(&out, ptr, sizeof(out));
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool copy_plane_sets_seh(const uint8_t* sets_base, size_t count, BinkFramePlaneSet* dst) noexcept
{
    __try {
        std::memcpy(dst, sets_base, count * sizeof(BinkFramePlaneSet));
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool extract_bink_plane_fills_safe(const BinkMovieHeader* movie, const uint8_t* frame_buffers,
                                   std::vector<BinkPlaneFill>& out) noexcept
{
    out.clear();
    if (!movie || !frame_buffers)
        return false;
    BinkMovieSummary summary{};
    if (!read_movie_summary_seh(movie, summary))
        return false;
    BinkFrameBuffersHeader hdr{};
    if (!copy_frame_buffers_header_seh(frame_buffers, hdr))
        return false;
    if (hdr.total_frames <= 0 || static_cast<size_t>(hdr.total_frames) > kMaxFrameSets)
        return false;

    struct SafeCopy {
        BinkFrameBuffersHeader hdr;
        BinkFramePlaneSet sets[kMaxFrameSets];
    } copy{};
    copy.hdr = hdr;
    if (!copy_plane_sets_seh(frame_buffers + sizeof(BinkFrameBuffersHeader),
                             static_cast<size_t>(hdr.total_frames), copy.sets)) {
        return false;
    }
    BinkMovieHeader safe_movie{};
    safe_movie.width = summary.width;
    safe_movie.height = summary.height;
    safe_movie.frames = summary.frames;
    return extract_bink_plane_fills(&safe_movie, reinterpret_cast<const uint8_t*>(&copy), out);
}

void write_black_planes(const std::vector<BinkPlaneFill>& planes) noexcept
{
    for (const auto& p : planes) {
        if (p.ptr >= kMinValidPtr && p.len > 0u) {
            (void)memset_seh(reinterpret_cast<void*>(p.ptr), p.value, p.len);
        }
    }
}

bool classify_and_apply(BinkMovieHeader* movie) noexcept
{
    if (!movie)
        return false;
    auto& r = runtime();
    if (!r.active.load(std::memory_order_acquire))
        return false;

    const auto key = reinterpret_cast<uintptr_t>(movie);
    {
        std::shared_lock lk(r.movies_mu);
        const auto it = r.movies.find(key);
        if (it != r.movies.end() && it->second.skipped >= 0) {
            const bool skip = it->second.skipped == 1;
            if (skip)
                pin_movie_to_last_frame_seh(movie);
            return skip;
        }
    }

    bool skip = false;
    bool log_first = false;
    BinkMovieSummary summary{};
    {
        std::unique_lock lk(r.movies_mu);
        auto& entry = r.movies[key];
        if (entry.skipped >= 0) {
            skip = entry.skipped == 1;
        } else {
            if (!read_movie_summary_seh(movie, summary)) {
                entry.skipped = 0;
                return false;
            }
            skip = r.policy.should_skip(summary, bink_skip_world_entered());
            entry.skipped = skip ? 1 : 0;
            log_first = true;
            if (skip) {
                pin_movie_to_last_frame_seh(movie);
                if (!entry.filled && !entry.planes.empty()) {
                    write_black_planes(entry.planes);
                    entry.filled = true;
                }
            }
        }
    }

    if (log_first) {
        char buf[192]{};
        std::snprintf(buf, sizeof(buf),
                      "bink skip: movie %ux%u frames=%u looping=%s -> %s",
                      summary.width, summary.height, summary.frames,
                      summary.looping ? "true" : "false",
                      skip ? "skip" : "play");
        emit_log(buf);
    }

    if (skip)
        pin_movie_to_last_frame_seh(movie);
    return skip;
}

uintptr_t __stdcall hook_close(BinkMovieHeader* movie, uintptr_t a, uintptr_t b, uintptr_t c)
{
    if (movie) {
        std::unique_lock lk(runtime().movies_mu);
        runtime().movies.erase(reinterpret_cast<uintptr_t>(movie));
    }
    return call_original(kClose, movie, a, b, c);
}

uintptr_t __stdcall hook_register_frame_buffers(BinkMovieHeader* movie, uintptr_t set_ptr,
                                                uintptr_t b, uintptr_t c)
{
    const uintptr_t res = call_original(kRegisterFrameBuffers, movie, set_ptr, b, c);
    auto& r = runtime();
    if ((!r.active.load(std::memory_order_acquire) &&
         !r.capturing_buffers.load(std::memory_order_acquire)) ||
        !movie || set_ptr == 0u) {
        return res;
    }

    std::vector<BinkPlaneFill> fills;
    if (extract_bink_plane_fills_safe(movie, reinterpret_cast<const uint8_t*>(set_ptr), fills)) {
        std::unique_lock lk(r.movies_mu);
        auto& entry = r.movies[reinterpret_cast<uintptr_t>(movie)];
        entry.planes = std::move(fills);
        if (entry.skipped == 1 && r.active.load(std::memory_order_acquire)) {
            write_black_planes(entry.planes);
            entry.filled = true;
        }
    }
    return res;
}

template <ExportIndex Idx, uintptr_t SkippedReturn>
uintptr_t __stdcall hook_playback(BinkMovieHeader* movie, uintptr_t a, uintptr_t b, uintptr_t c)
{
    if (classify_and_apply(movie))
        return SkippedReturn;
    return call_original(Idx, movie, a, b, c);
}

constexpr std::array<BinkFn, kExportCount> kWrappers = {{
    &hook_close,
    &hook_playback<kWait, 0u>,
    &hook_playback<kShouldSkip, 0u>,
    &hook_playback<kDoFrame, 0u>,
    &hook_playback<kDoFrameAsync, 1u>,
    &hook_playback<kDoFrameAsyncMulti, 1u>,
    &hook_playback<kDoFrameAsyncWait, 1u>,
    &hook_playback<kNextFrame, 0u>,
    &hook_playback<kGoto, 0u>,
    &hook_register_frame_buffers,
}};

bool is_executable_protect(DWORD protect) noexcept
{
    const DWORD base = protect & 0xFFu;
    return base == PAGE_EXECUTE || base == PAGE_EXECUTE_READ ||
           base == PAGE_EXECUTE_READWRITE || base == PAGE_EXECUTE_WRITECOPY;
}

bool win32_env_lookup(void*, const char* name, std::string& out)
{
    char buf[256]{};
    const DWORD n = GetEnvironmentVariableA(name, buf, static_cast<DWORD>(sizeof(buf)));
    if (n == 0u || n >= sizeof(buf))
        return false;
    out.assign(buf, n);
    return true;
}

struct DiscoveredImport {
    ExportIndex idx = kClose;
    void** iat_slot = nullptr;
    uintptr_t bound_addr = 0u;
};

bool looks_like_dll_name(const char* s, size_t max_len) noexcept
{
    if (!s || max_len < 5u)
        return false;
    size_t n = 0u;
    while (n < max_len && s[n] != '\0') {
        const unsigned char c = static_cast<unsigned char>(s[n]);
        if (c < 0x20u || c > 0x7Eu)
            return false;
        ++n;
    }
    if (n < 5u || n >= max_len)
        return false;
    return ascii_iequals(std::string_view(s + n - 4u, 4u), ".dll");
}

bool module_export_is_bink_seh(HMODULE mod) noexcept
{
    if (!mod)
        return false;
    __try {
        const auto base = reinterpret_cast<uintptr_t>(mod);
        const auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
        if (dos->e_magic != IMAGE_DOS_SIGNATURE || dos->e_lfanew < 0)
            return false;
        const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS64*>(base + dos->e_lfanew);
        if (nt->Signature != IMAGE_NT_SIGNATURE ||
            nt->OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC) {
            return false;
        }
        const uint32_t img_sz = nt->OptionalHeader.SizeOfImage;
        const auto& exp_dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_EXPORT];
        if (exp_dir.VirtualAddress == 0u || exp_dir.Size < sizeof(IMAGE_EXPORT_DIRECTORY) ||
            static_cast<uint64_t>(exp_dir.VirtualAddress) + sizeof(IMAGE_EXPORT_DIRECTORY) > img_sz) {
            return false;
        }
        const auto* exp = reinterpret_cast<const IMAGE_EXPORT_DIRECTORY*>(base + exp_dir.VirtualAddress);
        if (exp->Name == 0u || exp->Name >= img_sz)
            return false;
        const char* dll_name = reinterpret_cast<const char*>(base + exp->Name);
        return ascii_istarts_with(dll_name, "bink");
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool module_export_matches_bink_fn_seh(const void* image_base, const char* expected_name,
                                       uintptr_t bound_addr) noexcept
{
    if (!image_base || !expected_name)
        return false;
    __try {
        const auto base = reinterpret_cast<uintptr_t>(image_base);
        const auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
        if (dos->e_magic != IMAGE_DOS_SIGNATURE || dos->e_lfanew < 0)
            return false;
        const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS64*>(base + dos->e_lfanew);
        if (nt->Signature != IMAGE_NT_SIGNATURE ||
            nt->OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC) {
            return false;
        }
        const uint32_t img_sz = nt->OptionalHeader.SizeOfImage;
        if (bound_addr < base || bound_addr >= base + img_sz)
            return false;
        const auto& exp_dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_EXPORT];
        if (exp_dir.VirtualAddress == 0u || exp_dir.Size < sizeof(IMAGE_EXPORT_DIRECTORY) ||
            static_cast<uint64_t>(exp_dir.VirtualAddress) + sizeof(IMAGE_EXPORT_DIRECTORY) > img_sz) {
            return false;
        }
        const auto* exp =
            reinterpret_cast<const IMAGE_EXPORT_DIRECTORY*>(base + exp_dir.VirtualAddress);
        if (exp->Name == 0u || exp->Name >= img_sz)
            return false;
        const char* dll_name = reinterpret_cast<const char*>(base + exp->Name);
        if (!ascii_istarts_with(dll_name, "bink"))
            return false;
        if (exp->NumberOfNames == 0u || exp->NumberOfFunctions == 0u ||
            exp->AddressOfFunctions == 0u || exp->AddressOfNames == 0u ||
            exp->AddressOfNameOrdinals == 0u) {
            return false;
        }
        if (static_cast<uint64_t>(exp->AddressOfFunctions) +
                    static_cast<uint64_t>(exp->NumberOfFunctions) * sizeof(uint32_t) >
                img_sz ||
            static_cast<uint64_t>(exp->AddressOfNames) +
                    static_cast<uint64_t>(exp->NumberOfNames) * sizeof(uint32_t) >
                img_sz ||
            static_cast<uint64_t>(exp->AddressOfNameOrdinals) +
                    static_cast<uint64_t>(exp->NumberOfNames) * sizeof(uint16_t) >
                img_sz) {
            return false;
        }
        const auto* funcs = reinterpret_cast<const uint32_t*>(base + exp->AddressOfFunctions);
        const auto* names = reinterpret_cast<const uint32_t*>(base + exp->AddressOfNames);
        const auto* ordinals =
            reinterpret_cast<const uint16_t*>(base + exp->AddressOfNameOrdinals);
        for (uint32_t i = 0u; i < exp->NumberOfNames; ++i) {
            const uint32_t name_rva = names[i];
            if (name_rva == 0u || name_rva >= img_sz)
                continue;
            const char* fn_name = reinterpret_cast<const char*>(base + name_rva);
            if (std::strcmp(fn_name, expected_name) != 0)
                continue;
            const uint16_t ord = ordinals[i];
            if (ord >= exp->NumberOfFunctions)
                return false;
            const uint32_t fn_rva = funcs[ord];
            if (fn_rva == 0u || fn_rva >= img_sz)
                return false;
            if (fn_rva >= exp_dir.VirtualAddress &&
                fn_rva < exp_dir.VirtualAddress + exp_dir.Size) {
                return false;
            }
            return base + fn_rva == bound_addr;
        }
        return false;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

void scan_descriptor_for_bink(uintptr_t base, uint32_t image_size,
                              const IMAGE_IMPORT_DESCRIPTOR* desc,
                              DiscoveredImport* out_buf, size_t out_cap,
                              size_t& out_count, bool& any_unbound_out) noexcept
{
    if (!desc || desc->Name == 0u || desc->Name >= image_size)
        return;
    const char* dll_name = reinterpret_cast<const char*>(base + desc->Name);
    if (!ascii_istarts_with(dll_name, "bink"))
        return;
    const uint32_t ilt_rva = desc->OriginalFirstThunk != 0u ? desc->OriginalFirstThunk : desc->FirstThunk;
    const uint32_t iat_rva = desc->FirstThunk;
    if (ilt_rva == 0u || iat_rva == 0u || ilt_rva >= image_size || iat_rva >= image_size)
        return;

    const auto* ilt = reinterpret_cast<const IMAGE_THUNK_DATA64*>(base + ilt_rva);
    auto* iat = reinterpret_cast<void**>(base + iat_rva);
    for (size_t i = 0; ilt[i].u1.AddressOfData != 0u; ++i) {
        if (IMAGE_SNAP_BY_ORDINAL64(ilt[i].u1.Ordinal))
            continue;
        const uint64_t ibn_rva = ilt[i].u1.AddressOfData;
        if (ibn_rva + 4u >= image_size)
            continue;
        const auto* ibn = reinterpret_cast<const IMAGE_IMPORT_BY_NAME*>(base + ibn_rva);
        const char* fn_name = reinterpret_cast<const char*>(ibn->Name);
        for (size_t k = 0; k < kExportCount; ++k) {
            if (std::strcmp(fn_name, kExportNames[k]) == 0) {
                const auto bound = reinterpret_cast<uintptr_t>(iat[i]);
                if (bound < kMinValidPtr ||
                    (bound >= base && bound < base + image_size)) {
                    any_unbound_out = true;
                }
                if (out_count < out_cap) {
                    out_buf[out_count++] = DiscoveredImport{
                        static_cast<ExportIndex>(k),
                        &iat[i],
                        bound,
                    };
                }
                break;
            }
        }
    }
}

bool discover_bink_imports_seh(uintptr_t base, uint32_t image_size,
                               DiscoveredImport* out_buf, size_t out_cap,
                               size_t& out_count, bool& any_unbound_out) noexcept
{
    out_count = 0u;
    any_unbound_out = false;
    if (base == 0u || image_size < sizeof(IMAGE_DOS_HEADER) || !out_buf || out_cap == 0u)
        return false;

    __try {
        const auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
        if (dos->e_magic != IMAGE_DOS_SIGNATURE || dos->e_lfanew < 0 ||
            static_cast<uint64_t>(dos->e_lfanew) + sizeof(IMAGE_NT_HEADERS64) > image_size) {
            return false;
        }
        const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS64*>(base + dos->e_lfanew);
        if (nt->Signature != IMAGE_NT_SIGNATURE ||
            nt->OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC) {
            return false;
        }
        const auto& imp_dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
        if (imp_dir.VirtualAddress == 0u || imp_dir.Size < sizeof(IMAGE_IMPORT_DESCRIPTOR) ||
            static_cast<uint64_t>(imp_dir.VirtualAddress) + sizeof(IMAGE_IMPORT_DESCRIPTOR) > image_size) {
            return false;
        }

        const auto* first = reinterpret_cast<const IMAGE_IMPORT_DESCRIPTOR*>(base + imp_dir.VirtualAddress);
        if (first->Name != 0u) {
            // Standard PE: walk import descriptors forward from DataDirectory[IMPORT].
            for (const auto* desc = first; desc->Name != 0u; ++desc) {
                if (desc->Name >= image_size)
                    break;
                scan_descriptor_for_bink(base, image_size, desc, out_buf, out_cap,
                                         out_count, any_unbound_out);
            }
        } else {
            // Prepared image (e.g. larp-loader): DataDirectory[IMPORT] was shifted
            // forward to the 20-byte null terminator so LoadLibraryExW skips OS
            // auto-binding while keeping static TLS. The original descriptor array
            // remains intact immediately preceding the terminator.
            constexpr size_t kMaxBackDescriptors = 256u;
            uint32_t cursor_rva = imp_dir.VirtualAddress;
            for (size_t step = 0u;
                 step < kMaxBackDescriptors && cursor_rva >= sizeof(IMAGE_IMPORT_DESCRIPTOR);
                 ++step) {
                cursor_rva -= static_cast<uint32_t>(sizeof(IMAGE_IMPORT_DESCRIPTOR));
                const auto* desc = reinterpret_cast<const IMAGE_IMPORT_DESCRIPTOR*>(base + cursor_rva);
                if (desc->Name == 0u || desc->Name >= image_size ||
                    desc->FirstThunk == 0u || desc->FirstThunk >= image_size ||
                    desc->OriginalFirstThunk >= image_size) {
                    break;
                }
                const char* dll_name = reinterpret_cast<const char*>(base + desc->Name);
                const size_t avail = std::min<size_t>(image_size - desc->Name, 128u);
                if (!looks_like_dll_name(dll_name, avail))
                    break;
                scan_descriptor_for_bink(base, image_size, desc, out_buf, out_cap,
                                         out_count, any_unbound_out);
            }
        }
        return out_count > 0u;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        out_count = 0u;
        return false;
    }
}

bool read_code_bytes_seh(uintptr_t addr, uint8_t* dst, size_t len) noexcept
{
    __try {
        std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool atomic_patch_slot(void** slot, void* expected, void* replacement) noexcept
{
    DWORD old_prot = 0;
    if (!VirtualProtect(slot, sizeof(void*), PAGE_READWRITE, &old_prot))
        return false;
    void* prev = InterlockedCompareExchangePointer(slot, replacement, expected);
    DWORD ignored = 0;
    VirtualProtect(slot, sizeof(void*), old_prot, &ignored);
    return prev == expected;
}

} // namespace

BinkSkipInstallReport BinkSkipGuard::install(uint64_t image_base, uint32_t image_size,
                                             LogFn log_fn, void* log_user)
{
    BinkSkipInstallReport report{};
    auto& r = runtime();
    std::lock_guard install_lk(r.install_mu);

    r.log_fn = log_fn;
    r.log_user = log_user;

    // Layer 1: Yield if a runner environment variable already skips Bink movies.
    std::string matched_env;
    if (has_runner_bink_skip_env(&win32_env_lookup, nullptr, &matched_env)) {
        report.status = BinkSkipInstallStatus::yielded_runner_env;
        report.detail = "runner already handles Bink skip via " + matched_env;
        return report;
    }

    if (active_ || r.active.load(std::memory_order_acquire)) {
        report.status = BinkSkipInstallStatus::installed;
        report.hooked_exports = r.installed_slots.size();
        report.detail = "already installed";
        return report;
    }

    // Discover Bink2 IAT slots on the target image, retrying briefly while the
    // runner finishes mapping/binding imports (typically <15 ms after image match).
    std::vector<DiscoveredImport> imports;
    bool any_unbound = false;
    constexpr int kMaxBindPolls = 80; // up to ~2 seconds
    for (int attempt = 0; attempt < kMaxBindPolls; ++attempt) {
        DiscoveredImport raw_buf[kExportCount]{};
        size_t raw_count = 0u;
        const bool found = discover_bink_imports_seh(static_cast<uintptr_t>(image_base), image_size,
                                                     raw_buf, kExportCount, raw_count, any_unbound);
        if (!found) {
            if (attempt + 1 == kMaxBindPolls) {
                report.status = BinkSkipInstallStatus::unavailable;
                report.detail = "no Bink2 imports found in target image";
                return report;
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(25));
            continue;
        }
        imports.assign(raw_buf, raw_buf + raw_count);
        bool all_exec = !any_unbound;
        if (all_exec) {
            for (const auto& imp : imports) {
                MEMORY_BASIC_INFORMATION mbi{};
                if (VirtualQuery(reinterpret_cast<const void*>(imp.bound_addr), &mbi, sizeof(mbi)) == 0u ||
                    mbi.State != MEM_COMMIT || !is_executable_protect(mbi.Protect)) {
                    all_exec = false;
                    break;
                }
            }
        }
        if (all_exec)
            break;
        if (attempt + 1 == kMaxBindPolls) {
            report.status = BinkSkipInstallStatus::unavailable;
            report.detail = "Bink2 IAT slots were not bound to executable code in time";
            return report;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(25));
    }

    // Layer 2: IAT provenance check.
    // Every Bink IAT entry must point into the same manually-mapped Bink DLL
    // allocation — NOT inside the host runner EXE (e.g. LMB SkipMovies) and NOT
    // inside another loaded Windows DLL/ASI plugin.
    const HMODULE host_exe = GetModuleHandleW(nullptr);
    void* common_alloc_base = nullptr;
    for (const auto& imp : imports) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<const void*>(imp.bound_addr), &mbi, sizeof(mbi)) == 0u ||
            mbi.AllocationBase == nullptr) {
            report.status = BinkSkipInstallStatus::unavailable;
            report.detail = std::string("VirtualQuery failed for ") + kExportNames[imp.idx];
            return report;
        }
        HMODULE owner_mod = nullptr;
        if (GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                   GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                               reinterpret_cast<LPCWSTR>(imp.bound_addr), &owner_mod) &&
            owner_mod != nullptr) {
            if (owner_mod == host_exe) {
                report.status = BinkSkipInstallStatus::yielded_iat_redirected;
                report.detail = std::string("runner already wraps ") + kExportNames[imp.idx];
                return report;
            }
            wchar_t mod_path[MAX_PATH]{};
            const DWORD path_len = GetModuleFileNameW(owner_mod, mod_path, MAX_PATH);
            std::string mod_name = "another module";
            if (path_len > 0u && path_len < MAX_PATH) {
                const wchar_t* leaf = wcsrchr(mod_path, L'\\');
                const wchar_t* name_w = leaf ? leaf + 1 : mod_path;
                mod_name.clear();
                for (const wchar_t* p = name_w; *p != L'\0'; ++p)
                    mod_name.push_back(*p < 128 ? static_cast<char>(*p) : '?');
            }
            if (!ascii_istarts_with(mod_name, "bink") && !module_export_is_bink_seh(owner_mod)) {
                report.status = BinkSkipInstallStatus::yielded_iat_redirected;
                report.detail = std::string(kExportNames[imp.idx]) + " already wrapped by " + mod_name;
                return report;
            }
        } else if (!module_export_matches_bink_fn_seh(mbi.AllocationBase, kExportNames[imp.idx],
                                                      imp.bound_addr)) {
            report.status = BinkSkipInstallStatus::yielded_iat_redirected;
            report.detail =
                std::string(kExportNames[imp.idx]) + " does not resolve to a verified Bink export";
            return report;
        }
        if (common_alloc_base == nullptr) {
            common_alloc_base = mbi.AllocationBase;
        } else if (mbi.AllocationBase != common_alloc_base) {
            report.status = BinkSkipInstallStatus::yielded_iat_redirected;
            report.detail = std::string("mixed IAT provenance detected at ") + kExportNames[imp.idx];
            return report;
        }
    }

    // Layer 3: Inline detour check on each target Bink export prologue.
    for (const auto& imp : imports) {
        uint8_t prologue[16]{};
        if (!read_code_bytes_seh(imp.bound_addr, prologue, sizeof(prologue))) {
            report.status = BinkSkipInstallStatus::unavailable;
            report.detail = std::string("could not read prologue of ") + kExportNames[imp.idx];
            return report;
        }
        if (is_hooked_prologue(prologue, sizeof(prologue))) {
            report.status = BinkSkipInstallStatus::yielded_inline_hooked;
            report.detail = std::string(kExportNames[imp.idx]) + " already has an inline hook";
            return report;
        }
    }

    // Publish original pointers before swapping any IAT slot.
    r.policy.reset();
    {
        std::unique_lock lk(r.movies_mu);
        r.movies.clear();
    }
    for (auto& orig : r.originals)
        orig.store(0u, std::memory_order_relaxed);
    for (const auto& imp : imports)
        r.originals[imp.idx].store(imp.bound_addr, std::memory_order_release);

    // Keep playback pass-through while swapping IAT slots so a rolled-back install
    // can never mutate movie state; capture frame-buffer registrations in the meantime
    // so successful activation can still fill them.
    r.active.store(false, std::memory_order_release);
    r.capturing_buffers.store(true, std::memory_order_release);

    // Layer 4: Atomic IAT swap with full rollback on any concurrent modification.
    std::vector<InstalledSlot> swapped;
    swapped.reserve(imports.size());
    for (const auto& imp : imports) {
        void* const expected = reinterpret_cast<void*>(imp.bound_addr);
        void* const wrapper = reinterpret_cast<void*>(kWrappers[imp.idx]);
        if (!atomic_patch_slot(imp.iat_slot, expected, wrapper)) {
            for (auto it = swapped.rbegin(); it != swapped.rend(); ++it)
                (void)atomic_patch_slot(it->iat_slot, it->wrapper, it->original);
            r.capturing_buffers.store(false, std::memory_order_release);
            {
                std::unique_lock lk(r.movies_mu);
                r.movies.clear();
            }
            report.status = BinkSkipInstallStatus::yielded_iat_redirected;
            report.detail = std::string("IAT slot changed concurrently at ") + kExportNames[imp.idx];
            return report;
        }
        swapped.push_back(InstalledSlot{imp.iat_slot, expected, wrapper});
    }

    r.installed_slots = std::move(swapped);
    active_ = true;
    r.active.store(true, std::memory_order_release);
    report.status = BinkSkipInstallStatus::installed;
    report.hooked_exports = r.installed_slots.size();
    report.detail = "installed on " + std::to_string(report.hooked_exports) + " Bink2 imports";
    return report;
}

void BinkSkipGuard::uninstall() noexcept
{
    if (!active_)
        return;
    auto& r = runtime();
    std::lock_guard install_lk(r.install_mu);
    r.active.store(false, std::memory_order_release);
    r.capturing_buffers.store(false, std::memory_order_release);
    for (auto it = r.installed_slots.rbegin(); it != r.installed_slots.rend(); ++it) {
        // Restore only if the slot still points to our wrapper (never clobber a later hook).
        (void)atomic_patch_slot(it->iat_slot, it->wrapper, it->original);
    }
    r.installed_slots.clear();
    {
        std::unique_lock lk(r.movies_mu);
        r.movies.clear();
    }
    active_ = false;
}

#else

BinkSkipInstallReport BinkSkipGuard::install(uint64_t, uint32_t, LogFn, void*)
{
    return BinkSkipInstallReport{BinkSkipInstallStatus::unavailable, 0u, "Windows only"};
}

void BinkSkipGuard::uninstall() noexcept
{
    active_ = false;
}

#endif

} // namespace vise::core
