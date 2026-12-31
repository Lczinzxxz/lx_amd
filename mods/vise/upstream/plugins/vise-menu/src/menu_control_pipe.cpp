#include "menu_control_pipe.hpp"
#include "menu_i18n.hpp"
#include "menu_ui.hpp"
#include "plugin_menu_registry.hpp"
#include "trainer.hpp"

#include <algorithm>
#include <array>
#include <cstring>
#include <unordered_map>
#include <unordered_set>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#endif

namespace vise_menu {

namespace {

[[nodiscard]] const char* row_kind_token(RowKind kind) noexcept {
    switch (kind) {
        case RowKind::Action:        return "action";
        case RowKind::Submenu:       return "submenu";
        case RowKind::Toggle:        return "toggle";
        case RowKind::IntSlider:     return "int_slider";
        case RowKind::FloatSlider:   return "float_slider";
        case RowKind::Choice:        return "choice";
        case RowKind::SectionHeader: return "section_header";
        case RowKind::SearchTrigger: return "search_trigger";
        case RowKind::TextInput:     return "text_input";
        default:                     return "unknown";
    }
}

[[nodiscard]] bool has_submenu_bind_target(const MenuRow& row) noexcept {
    return row.kind == RowKind::Submenu &&
           !row.bind_target_row_id.empty() &&
           is_valid_row_id(row.bind_target_row_id);
}

[[nodiscard]] bool is_row_bindable(const MenuRow& row, bool page_bindable) noexcept {
    return page_bindable && (is_row_kind_bindable(row.kind) || has_submenu_bind_target(row));
}

[[nodiscard]] ControlPipeRowEntry make_row_entry(
    const MenuRow& row,
    std::string_view page_id,
    bool page_bindable,
    const std::unordered_map<std::string, std::string>& bind_map) {
    ControlPipeRowEntry entry{};
    entry.id = row.id;
    entry.page = std::string(page_id);
    entry.label = row.label;
    entry.kind = row_kind_token(row.kind);
    entry.bindable = is_row_bindable(row, page_bindable);

    switch (row.kind) {
        case RowKind::Toggle:
            entry.bool_value = row.bool_val;
            break;
        case RowKind::IntSlider:
            entry.int_value = row.int_val;
            entry.int_min = row.int_min;
            entry.int_max = row.int_max;
            break;
        case RowKind::FloatSlider:
            entry.float_value = row.float_val;
            entry.float_min = row.float_min;
            entry.float_max = row.float_max;
            break;
        case RowKind::Choice:
            entry.choice_index = row.choice_index;
            if (row.choice_index >= 0 &&
                static_cast<std::size_t>(row.choice_index) < row.choices.size()) {
                entry.choice_label = row.choices[static_cast<std::size_t>(row.choice_index)];
            }
            break;
        case RowKind::Submenu:
            entry.target_menu = row.target_menu;
            break;
        case RowKind::Action:
        case RowKind::SectionHeader:
        case RowKind::SearchTrigger:
        case RowKind::TextInput:
        default:
            break;
    }

    if (const auto it = bind_map.find(row.id); it != bind_map.end()) {
        entry.hotkey = it->second;
    } else if (has_submenu_bind_target(row)) {
        if (const auto it2 = bind_map.find(row.bind_target_row_id); it2 != bind_map.end()) {
            entry.hotkey = it2->second;
        }
    }
    return entry;
}

[[nodiscard]] std::unordered_map<std::string, std::string> build_bind_hotkey_map(
    const RowKeyBindingSet& binds) {
    std::unordered_map<std::string, std::string> map;
    map.reserve(binds.items.size());
    for (const auto& b : binds.items) {
        map.emplace(b.row_id, format_key_chord(b.chord));
    }
    return map;
}

[[nodiscard]] std::string format_invoke_ok(std::string_view row_id, const RowRunOutcome& out) {
    std::string json = "{\"ok\":true,\"cmd\":\"invoke\",\"row_id\":";
    control_pipe_detail::append_json_string(json, row_id);
    json += ",\"kind\":";
    control_pipe_detail::append_json_string(json, row_kind_token(out.kind));
    json += ",\"label\":";
    control_pipe_detail::append_json_string(json, out.label);
    if (out.kind == RowKind::Toggle) {
        json += ",\"value\":";
        json += out.toggle_state ? "true" : "false";
    }
    if (!out.choice_label.empty()) {
        json += ",\"choice_label\":";
        control_pipe_detail::append_json_string(json, out.choice_label);
    }
    json.push_back('}');
    return json;
}

[[nodiscard]] std::string format_toggle_row_ok(std::string_view row_id,
                                               const RowRunOutcome& out,
                                               bool changed) {
    std::string json = "{\"ok\":true,\"cmd\":\"toggle\",\"row_id\":";
    control_pipe_detail::append_json_string(json, row_id);
    json += ",\"label\":";
    control_pipe_detail::append_json_string(json, out.label);
    json += ",\"value\":";
    json += out.toggle_state ? "true" : "false";
    json += ",\"changed\":";
    json += changed ? "true" : "false";
    json.push_back('}');
    return json;
}

[[nodiscard]] std::string format_toggle_menu_ok(bool menu_open, bool changed) {
    std::string json = "{\"ok\":true,\"cmd\":\"toggle\",\"menu_open\":";
    json += menu_open ? "true" : "false";
    json += ",\"changed\":";
    json += changed ? "true" : "false";
    json.push_back('}');
    return json;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)

constexpr DWORD kPipeRejectRemoteClients = 0x00000008u;
constexpr DWORD kSddlRevision1 = 1u;

struct ScopedWinHandle {
    HANDLE h = nullptr;
    ~ScopedWinHandle() noexcept {
        if (h != nullptr && h != INVALID_HANDLE_VALUE) {
            ::CloseHandle(h);
        }
    }
};

struct ScopedLibrary {
    HMODULE mod = nullptr;
    ~ScopedLibrary() noexcept {
        if (mod != nullptr) {
            ::FreeLibrary(mod);
        }
    }
};

struct ScopedLocalAlloc {
    HLOCAL ptr = nullptr;
    ~ScopedLocalAlloc() noexcept {
        if (ptr != nullptr) {
            ::LocalFree(ptr);
        }
    }
};

[[nodiscard]] std::string wide_to_utf8(std::wstring_view ws) {
    if (ws.empty()) {
        return {};
    }
    const int needed = ::WideCharToMultiByte(
        CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), nullptr, 0, nullptr, nullptr);
    if (needed <= 0) {
        return {};
    }
    std::string out(static_cast<std::size_t>(needed), '\0');
    const int written = ::WideCharToMultiByte(
        CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), out.data(), needed, nullptr, nullptr);
    if (written <= 0) {
        return {};
    }
    out.resize(static_cast<std::size_t>(written));
    return out;
}

[[nodiscard]] bool is_valid_local_pipe_path(std::wstring_view name) noexcept {
    constexpr std::wstring_view kPrefix = L"\\\\.\\pipe\\";
    if (name.size() <= kPrefix.size() || name.size() > 240u) {
        return false;
    }
    if (name.substr(0u, kPrefix.size()) != kPrefix) {
        return false;
    }
    const std::wstring_view tail = name.substr(kPrefix.size());
    for (wchar_t c : tail) {
        if (c == L'\\' || c == L'/' || c < 0x20 || c == 0x7F) {
            return false;
        }
    }
    return true;
}

// Cancels an in-flight overlapped operation and waits for completion so the
// kernel never writes into a destroyed stack OVERLAPPED structure.
void cancel_and_drain_overlapped(HANDLE pipe, OVERLAPPED& ov) noexcept {
    if (pipe == nullptr || pipe == INVALID_HANDLE_VALUE) {
        return;
    }
    (void)::CancelIoEx(pipe, &ov);
    DWORD ignored = 0u;
    (void)::GetOverlappedResult(pipe, &ov, &ignored, TRUE);
}

#endif // _WIN32

} // namespace

std::string execute_control_pipe_request(const ControlPipeRequest& req,
                                         MenuUi& ui,
                                         Trainer& trainer,
                                         const HudState& hud,
                                         bool pipe_enabled,
                                         std::string_view pipe_name) {
    switch (req.cmd) {
        case ControlPipeCmd::Ping:
            return format_control_pipe_ping();

        case ControlPipeCmd::ListBinds:
            return format_control_pipe_list_binds(trainer.row_key_bindings());

        case ControlPipeCmd::Status: {
            const RowKeyBindingSet binds = trainer.row_key_bindings();
            ControlPipeStatusSnapshot st{};
            st.pipe_name = std::string(pipe_name);
            st.pipe_enabled = pipe_enabled;
            st.menu_open = ui.is_open();
            st.current_page = ui.current_menu_id();
            st.natives_ready = hud.natives_ready && hud.script_tick_status == ScriptTickStatus::Live;
            st.binds_enabled = binds.enabled;
            st.bind_count = binds.items.size();
            if (auto god = ui.find_row_by_id("self/god_mode"); god && god->kind == RowKind::Toggle) {
                st.god_mode = god->bool_val;
            }
            if (auto nw = ui.find_row_by_id("wanted/never_wanted"); nw && nw->kind == RowKind::Toggle) {
                st.never_wanted = nw->bool_val;
            }
            st.wanted_level = hud.wanted_level;
            st.in_vehicle = hud.in_vehicle;
            st.noclip = hud.noclip_active;
            st.freecam = hud.freecam_active;

            if (!req.row_id.empty()) {
                bool page_bindable = true;
                std::optional<MenuRow> row = ui.find_row_by_id(req.row_id, &page_bindable);
                if (!row) {
                    return format_control_pipe_error("not_found", "status", req.row_id);
                }
                const auto bind_map = build_bind_hotkey_map(binds);
                ControlPipeRowEntry entry = make_row_entry(
                    *row, row_id_page(req.row_id), page_bindable, bind_map);
                if (entry.id != req.row_id) {
                    if (entry.hotkey.empty()) {
                        if (const auto it = bind_map.find(req.row_id); it != bind_map.end()) {
                            entry.hotkey = it->second;
                        }
                    }
                    entry.id = req.row_id;
                }
                st.queried_row = std::move(entry);
            }
            return format_control_pipe_status(st);
        }

        case ControlPipeCmd::ListRows: {
            const RowKeyBindingSet binds = trainer.row_key_bindings();
            const auto bind_map = build_bind_hotkey_map(binds);

            std::vector<std::string> pages_to_scan;
            std::unordered_set<std::string> seen;
            auto push_page = [&](std::string pid) {
                if (!pid.empty() && seen.insert(pid).second) {
                    pages_to_scan.push_back(std::move(pid));
                }
            };

            const bool single_page_mode = !req.page.empty() && req.page != "all";
            if (single_page_mode) {
                if (req.page.size() > 4u && req.page.rfind("ext_", 0u) == 0u &&
                    !trainer.extension_registry().find_submenu(req.page.substr(4u)).has_value()) {
                    return format_control_pipe_error("page_not_found", "list_rows");
                }
                push_page(req.page);
            } else {
                static constexpr std::array<const char*, 13> kCorePages = {
                    "main", "self", "wanted", "vehicle", "weapon",
                    "teleport", "camera", "world", "misc",
                    "luau_scripts", "extensions", "settings", "settings_key_bindings",
                };
                for (const char* pid : kCorePages) {
                    push_page(pid);
                }
                const auto ext_subs = trainer.extension_registry().snapshot_submenus();
                for (const auto& sub : ext_subs) {
                    push_page("ext_" + sub.page_id);
                }
            }

            std::vector<ControlPipeRowEntry> collected;
            collected.reserve(std::min<std::size_t>(req.limit, 128u));
            std::size_t total_matching = 0u;
            bool truncated = false;
            constexpr std::size_t kMaxWalkPages = 400u;

            // Single-pass scan: each page snapshot is built at most once even when page == "all".
            for (std::size_t idx = 0u; idx < pages_to_scan.size(); ++idx) {
                const std::string pid = pages_to_scan[idx];
                std::optional<MenuPage> pg = ui.build_page_snapshot(pid);
                if (!pg) {
                    if (single_page_mode) {
                        return format_control_pipe_error("page_not_found", "list_rows");
                    }
                    continue;
                }
                for (const auto& r : pg->rows) {
                    if (req.page == "all" && r.kind == RowKind::Submenu &&
                        !r.target_menu.empty() && pages_to_scan.size() < kMaxWalkPages) {
                        push_page(r.target_menu);
                    }
                    if (r.kind == RowKind::SectionHeader || r.id.empty()) {
                        continue;
                    }
                    const bool row_bindable = is_row_bindable(r, pg->bindable);
                    if (req.bindable_only && !row_bindable) {
                        continue;
                    }
                    if (total_matching >= req.offset && collected.size() < req.limit) {
                        collected.push_back(make_row_entry(r, pid, pg->bindable, bind_map));
                    } else if (total_matching >= req.offset + req.limit) {
                        truncated = true;
                    }
                    ++total_matching;
                }
            }
            return format_control_pipe_list_rows(collected, pages_to_scan, total_matching, req.offset, truncated);
        }

        case ControlPipeCmd::Invoke: {
            if (ui.is_key_capture_active()) {
                return format_control_pipe_error("busy_key_capture", "invoke", req.row_id);
            }
            const RowRunOutcome out = ui.run_row_by_id(req.row_id);
            switch (out.status) {
                case RowRunOutcome::Status::Ran:
                    if (out.kind == RowKind::Toggle) {
                        ui.push_toast(tr(out.label) + ": " + tr(out.toggle_state ? "ON" : "OFF"));
                    } else if (!out.choice_label.empty()) {
                        ui.push_toast(tr(out.label) + ": " + tr(out.choice_label));
                    } else if (!out.label.empty()) {
                        ui.push_toast(tr(out.label));
                    }
                    return format_invoke_ok(req.row_id, out);
                case RowRunOutcome::Status::NotFound:
                    return format_control_pipe_error("not_found", "invoke", req.row_id);
                case RowRunOutcome::Status::NotBindable:
                    return format_control_pipe_error("not_bindable", "invoke", req.row_id);
                case RowRunOutcome::Status::NoBuilder:
                default:
                    return format_control_pipe_error("unavailable", "invoke", req.row_id);
            }
        }

        case ControlPipeCmd::Toggle: {
            if (ui.is_key_capture_active()) {
                return format_control_pipe_error("busy_key_capture", "toggle", req.row_id);
            }
            if (req.row_id.empty()) {
                const bool prev_open = ui.is_open();
                const bool next_open = req.value.has_value() ? *req.value : !prev_open;
                if (next_open != prev_open) {
                    ui.set_open(next_open);
                }
                return format_toggle_menu_ok(ui.is_open(), ui.is_open() != prev_open);
            }
            bool changed = false;
            const RowRunOutcome out = ui.set_toggle_row_by_id(req.row_id, req.value, &changed);
            switch (out.status) {
                case RowRunOutcome::Status::Ran:
                    if (changed && !out.label.empty()) {
                        ui.push_toast(tr(out.label) + ": " + tr(out.toggle_state ? "ON" : "OFF"));
                    }
                    return format_toggle_row_ok(req.row_id, out, changed);
                case RowRunOutcome::Status::NotFound:
                    return format_control_pipe_error("not_found", "toggle", req.row_id);
                case RowRunOutcome::Status::NotBindable:
                    return format_control_pipe_error(
                        out.kind == RowKind::Toggle ? "not_bindable" : "not_a_toggle",
                        "toggle",
                        req.row_id);
                case RowRunOutcome::Status::NoBuilder:
                default:
                    return format_control_pipe_error("unavailable", "toggle", req.row_id);
            }
        }

        case ControlPipeCmd::None:
        default:
            return format_control_pipe_error("unknown_command");
    }
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)

LocalPipeSecurityDescriptor::~LocalPipeSecurityDescriptor() noexcept {
    reset();
}

LocalPipeSecurityDescriptor::LocalPipeSecurityDescriptor(LocalPipeSecurityDescriptor&& other) noexcept
    : sd(other.sd) {
    other.sd = nullptr;
}

LocalPipeSecurityDescriptor& LocalPipeSecurityDescriptor::operator=(
    LocalPipeSecurityDescriptor&& other) noexcept {
    if (this != &other) {
        reset();
        sd = other.sd;
        other.sd = nullptr;
    }
    return *this;
}

void LocalPipeSecurityDescriptor::reset() noexcept {
    if (sd != nullptr) {
        ::LocalFree(sd);
        sd = nullptr;
    }
}

bool build_local_user_pipe_sd(LocalPipeSecurityDescriptor& out,
                              std::string* out_error,
                              bool simulate_advapi_failure) noexcept {
    out.reset();
    auto fail = [&](const char* msg) noexcept -> bool {
        out.reset();
        if (out_error != nullptr) {
            try {
                *out_error = msg;
            } catch (...) {
            }
        }
        return false;
    };

    if (simulate_advapi_failure) {
        return fail("advapi32 unavailable (simulated)");
    }

    // Resolve ADVAPI32 security calls dynamically so vise-menu.asi keeps zero
    // static advapi32.dll imports, and fail closed if any lookup/call fails.
    ScopedLibrary advapi{::LoadLibraryW(L"advapi32.dll")};
    if (advapi.mod == nullptr) {
        return fail("failed to load advapi32.dll");
    }

    using OpenProcessTokenFn = BOOL(WINAPI*)(HANDLE, DWORD, PHANDLE);
    using GetTokenInformationFn = BOOL(WINAPI*)(HANDLE, TOKEN_INFORMATION_CLASS, LPVOID, DWORD, PDWORD);
    using ConvertSidToStringSidWFn = BOOL(WINAPI*)(PSID, LPWSTR*);
    using ConvertStringSdToSdWFn = BOOL(WINAPI*)(LPCWSTR, DWORD, PSECURITY_DESCRIPTOR*, PULONG);

    const auto pOpenProcessToken = reinterpret_cast<OpenProcessTokenFn>(
        ::GetProcAddress(advapi.mod, "OpenProcessToken"));
    const auto pGetTokenInformation = reinterpret_cast<GetTokenInformationFn>(
        ::GetProcAddress(advapi.mod, "GetTokenInformation"));
    const auto pConvertSidToStringSidW = reinterpret_cast<ConvertSidToStringSidWFn>(
        ::GetProcAddress(advapi.mod, "ConvertSidToStringSidW"));
    const auto pConvertStringSdToSdW = reinterpret_cast<ConvertStringSdToSdWFn>(
        ::GetProcAddress(advapi.mod, "ConvertStringSecurityDescriptorToSecurityDescriptorW"));

    if (!pOpenProcessToken || !pGetTokenInformation ||
        !pConvertSidToStringSidW || !pConvertStringSdToSdW) {
        return fail("missing advapi32 security exports");
    }

    ScopedWinHandle token{};
    if (!pOpenProcessToken(::GetCurrentProcess(), TOKEN_QUERY, &token.h) || token.h == nullptr) {
        return fail("OpenProcessToken failed");
    }

    DWORD needed = 0u;
    (void)pGetTokenInformation(token.h, TokenUser, nullptr, 0u, &needed);
    if (needed == 0u || needed > 65536u) {
        return fail("GetTokenInformation size query failed");
    }

    try {
        std::vector<std::uint8_t> buf(needed, 0u);
        if (!pGetTokenInformation(token.h, TokenUser, buf.data(), needed, &needed)) {
            return fail("GetTokenInformation failed");
        }
        const auto* user = reinterpret_cast<const TOKEN_USER*>(buf.data());
        if (user == nullptr || user->User.Sid == nullptr) {
            return fail("empty TokenUser SID");
        }

        LPWSTR raw_sid = nullptr;
        if (!pConvertSidToStringSidW(user->User.Sid, &raw_sid) || raw_sid == nullptr) {
            return fail("ConvertSidToStringSidW failed");
        }
        ScopedLocalAlloc sid_guard{raw_sid};

        // Protected DACL granting Generic All ONLY to the current local user SID.
        std::wstring sddl = L"D:P(A;;GA;;;";
        sddl += raw_sid;
        sddl += L")";

        PSECURITY_DESCRIPTOR sd = nullptr;
        if (!pConvertStringSdToSdW(sddl.c_str(), kSddlRevision1, &sd, nullptr) || sd == nullptr) {
            return fail("ConvertStringSecurityDescriptorToSecurityDescriptorW failed");
        }
        out.sd = sd;
        return true;
    } catch (...) {
        return fail("out of memory building pipe DACL");
    }
}

void MenuControlPipeServer::set_error(std::string err) {
    std::lock_guard<std::mutex> lk(error_mutex_);
    last_error_ = std::move(err);
}

bool MenuControlPipeServer::start(std::wstring pipe_name) {
    std::lock_guard<std::mutex> life_lk(lifecycle_mutex_);
    if (running_.load(std::memory_order_acquire)) {
        return true;
    }
    if (!is_valid_local_pipe_path(pipe_name)) {
        set_error("invalid local pipe name");
        return false;
    }

    LocalPipeSecurityDescriptor sd{};
    std::string sd_err;
    if (!build_local_user_pipe_sd(sd, &sd_err)) {
        set_error(sd_err.empty() ? "failed to build local user DACL" : std::move(sd_err));
        return false;
    }

    HANDLE stop_ev = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (stop_ev == nullptr) {
        set_error("CreateEventW(stop) failed");
        return false;
    }
    HANDLE io_ev = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (io_ev == nullptr) {
        ::CloseHandle(stop_ev);
        set_error("CreateEventW(io) failed");
        return false;
    }

    SECURITY_ATTRIBUTES sa{};
    sa.nLength = sizeof(sa);
    sa.lpSecurityDescriptor = sd.sd;
    sa.bInheritHandle = FALSE;

    // Single instance + FILE_FLAG_FIRST_PIPE_INSTANCE blocks local pipe squatting,
    // and PIPE_REJECT_REMOTE_CLIENTS blocks all non-local SMB clients in kernel.
    HANDLE pipe = ::CreateNamedPipeW(
        pipe_name.c_str(),
        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | kPipeRejectRemoteClients,
        1u,
        static_cast<DWORD>(kMaxPipeRequestBytes),
        static_cast<DWORD>(kMaxPipeRequestBytes),
        1000u,
        &sa);
    if (pipe == INVALID_HANDLE_VALUE) {
        const DWORD err = ::GetLastError();
        ::CloseHandle(io_ev);
        ::CloseHandle(stop_ev);
        set_error("CreateNamedPipeW failed (err=" + std::to_string(err) + ")");
        return false;
    }

    pipe_name_w_ = std::move(pipe_name);
    {
        std::lock_guard<std::mutex> lk(error_mutex_);
        pipe_name_utf8_ = wide_to_utf8(pipe_name_w_);
        last_error_.clear();
    }
    sd_ = std::move(sd);
    pipe_handle_ = pipe;
    stop_event_ = stop_ev;
    io_event_ = io_ev;
    stop_requested_.store(false, std::memory_order_release);
    dispatcher_.reset();

    try {
        running_.store(true, std::memory_order_release);
        worker_ = std::thread(&MenuControlPipeServer::worker_main, this);
    } catch (...) {
        running_.store(false, std::memory_order_release);
        ::CloseHandle(pipe);
        ::CloseHandle(io_ev);
        ::CloseHandle(stop_ev);
        pipe_handle_ = nullptr;
        io_event_ = nullptr;
        stop_event_ = nullptr;
        sd_.reset();
        set_error("failed to start control pipe worker thread");
        return false;
    }
    return true;
}

void MenuControlPipeServer::stop() noexcept {
    std::lock_guard<std::mutex> life_lk(lifecycle_mutex_);
    stop_requested_.store(true, std::memory_order_release);
    if (stop_event_ != nullptr) {
        ::SetEvent(static_cast<HANDLE>(stop_event_));
    }
    dispatcher_.cancel_all();

    if (worker_.joinable()) {
        try {
            worker_.join();
        } catch (...) {
        }
    }

    if (pipe_handle_ != nullptr && pipe_handle_ != INVALID_HANDLE_VALUE) {
        ::CloseHandle(static_cast<HANDLE>(pipe_handle_));
    }
    pipe_handle_ = nullptr;
    if (io_event_ != nullptr) {
        ::CloseHandle(static_cast<HANDLE>(io_event_));
    }
    io_event_ = nullptr;
    if (stop_event_ != nullptr) {
        ::CloseHandle(static_cast<HANDLE>(stop_event_));
    }
    stop_event_ = nullptr;
    sd_.reset();
    running_.store(false, std::memory_order_release);
}

bool MenuControlPipeServer::write_all_overlapped(const char* data,
                                                 std::size_t len,
                                                 unsigned long timeout_ms) {
    HANDLE pipe = static_cast<HANDLE>(pipe_handle_);
    HANDLE stop_ev = static_cast<HANDLE>(stop_event_);
    HANDLE io_ev = static_cast<HANDLE>(io_event_);
    if (pipe == nullptr || pipe == INVALID_HANDLE_VALUE) {
        return false;
    }

    std::size_t written_total = 0u;
    while (written_total < len) {
        if (stop_requested_.load(std::memory_order_acquire)) {
            return false;
        }
        ::ResetEvent(io_ev);
        OVERLAPPED ov{};
        ov.hEvent = io_ev;
        const std::size_t remaining = len - written_total;
        const DWORD chunk = static_cast<DWORD>(std::min<std::size_t>(remaining, 65536u));
        DWORD written = 0u;
        const BOOL ok = ::WriteFile(pipe, data + written_total, chunk, &written, &ov);
        if (!ok) {
            const DWORD err = ::GetLastError();
            if (err != ERROR_IO_PENDING) {
                return false;
            }
            HANDLE waits[2] = {stop_ev, io_ev};
            const DWORD w = ::WaitForMultipleObjects(2u, waits, FALSE, timeout_ms);
            if (w != WAIT_OBJECT_0 + 1u) {
                cancel_and_drain_overlapped(pipe, ov);
                return false;
            }
            if (!::GetOverlappedResult(pipe, &ov, &written, FALSE)) {
                return false;
            }
        }
        if (written == 0u) {
            return false;
        }
        written_total += static_cast<std::size_t>(written);
    }
    return true;
}

void MenuControlPipeServer::drain_before_disconnect() noexcept {
    HANDLE pipe = static_cast<HANDLE>(pipe_handle_);
    HANDLE stop_ev = static_cast<HANDLE>(stop_event_);
    HANDLE io_ev = static_cast<HANDLE>(io_event_);
    if (pipe == nullptr || pipe == INVALID_HANDLE_VALUE || stop_ev == nullptr || io_ev == nullptr) {
        return;
    }
    // Give the client a brief bounded window to finish its write and read our
    // error response before DisconnectNamedPipe flushes the pipe buffer.
    // Bounded by both byte cap (kMaxPipeRequestBytes) and 250ms total deadline.
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(250);
    std::size_t discarded = 0u;
    char drain_buf[256]{};
    while (discarded < kMaxPipeRequestBytes && !stop_requested_.load(std::memory_order_acquire)) {
        const auto now = std::chrono::steady_clock::now();
        if (now >= deadline) {
            break;
        }
        const auto rem_ms = std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now).count();
        const DWORD wait_ms = rem_ms > 0 ? static_cast<DWORD>(rem_ms) : 1u;

        ::ResetEvent(io_ev);
        OVERLAPPED drain_ov{};
        drain_ov.hEvent = io_ev;
        DWORD drain_got = 0u;
        const BOOL ok = ::ReadFile(pipe, drain_buf, sizeof(drain_buf), &drain_got, &drain_ov);
        if (!ok) {
            const DWORD err = ::GetLastError();
            if (err != ERROR_IO_PENDING) {
                break; // Client closed (ERROR_BROKEN_PIPE) or error.
            }
            HANDLE waits[2] = {stop_ev, io_ev};
            const DWORD w = ::WaitForMultipleObjects(2u, waits, FALSE, wait_ms);
            if (w != WAIT_OBJECT_0 + 1u) {
                cancel_and_drain_overlapped(pipe, drain_ov);
                break;
            }
            if (!::GetOverlappedResult(pipe, &drain_ov, &drain_got, FALSE) || drain_got == 0u) {
                break;
            }
        } else if (drain_got == 0u) {
            break;
        }
        discarded += static_cast<std::size_t>(drain_got);
    }
}

void MenuControlPipeServer::serve_client() {
    HANDLE pipe = static_cast<HANDLE>(pipe_handle_);
    HANDLE stop_ev = static_cast<HANDLE>(stop_event_);
    HANDLE io_ev = static_cast<HANDLE>(io_event_);

    std::string rx_buf;
    rx_buf.reserve(kMaxPipeRequestBytes + 256u);
    char chunk[1024]{};

    while (!stop_requested_.load(std::memory_order_acquire)) {
        ::ResetEvent(io_ev);
        OVERLAPPED ov{};
        ov.hEvent = io_ev;
        DWORD got = 0u;
        const BOOL ok = ::ReadFile(pipe, chunk, static_cast<DWORD>(sizeof(chunk)), &got, &ov);
        if (!ok) {
            const DWORD err = ::GetLastError();
            if (err == ERROR_IO_PENDING) {
                // Infinite wait between complete requests keeps persistent Stream Deck
                // sessions alive while waking immediately on stop_event_; bounded wait
                // mid-line prevents a partial-line client from stalling the pipe.
                const DWORD wait_ms = rx_buf.empty() ? INFINITE : 2000u;
                HANDLE waits[2] = {stop_ev, io_ev};
                const DWORD w = ::WaitForMultipleObjects(2u, waits, FALSE, wait_ms);
                if (w != WAIT_OBJECT_0 + 1u) {
                    cancel_and_drain_overlapped(pipe, ov);
                    return;
                }
                if (!::GetOverlappedResult(pipe, &ov, &got, FALSE)) {
                    return;
                }
            } else {
                return;
            }
        }
        if (got == 0u) {
            return;
        }

        rx_buf.append(chunk, static_cast<std::size_t>(got));

        // Process all complete newline-delimited requests in rx_buf.
        for (;;) {
            const std::size_t nl = rx_buf.find('\n');
            if (nl == std::string::npos) {
                if (rx_buf.size() > kMaxPipeRequestBytes) {
                    const std::string reply = format_control_pipe_error("request_too_large") + "\n";
                    (void)write_all_overlapped(reply.data(), reply.size(), 2000u);
                    drain_before_disconnect();
                    return;
                }
                break;
            }

            std::string line = rx_buf.substr(0u, nl);
            rx_buf.erase(0u, nl + 1u);
            if (!line.empty() && line.back() == '\r') {
                line.pop_back();
            }

            std::string reply;
            bool disconnect_client = false;
            if (line.size() > kMaxPipeRequestBytes) {
                reply = format_control_pipe_error("request_too_large");
                disconnect_client = true;
            } else {
                ControlPipeRequest req{};
                std::string parse_err;
                if (!parse_control_pipe_request(line, req, parse_err)) {
                    reply = format_control_pipe_error(parse_err);
                } else if (req.cmd == ControlPipeCmd::Ping) {
                    reply = format_control_pipe_ping();
                } else {
                    const auto wait_timeout = control_pipe_dispatch_timeout(req);
                    reply = dispatcher_.submit_and_wait(std::move(req), wait_timeout);
                }
            }

            reply.push_back('\n');
            if (!write_all_overlapped(reply.data(), reply.size(), 2000u)) {
                return;
            }
            if (disconnect_client) {
                drain_before_disconnect();
                return;
            }
        }
    }
}

void MenuControlPipeServer::worker_main() {
    HANDLE pipe = static_cast<HANDLE>(pipe_handle_);
    HANDLE stop_ev = static_cast<HANDLE>(stop_event_);
    HANDLE io_ev = static_cast<HANDLE>(io_event_);

    while (!stop_requested_.load(std::memory_order_acquire)) {
        ::ResetEvent(io_ev);
        OVERLAPPED ov{};
        ov.hEvent = io_ev;

        bool connected = false;
        const BOOL ok = ::ConnectNamedPipe(pipe, &ov);
        if (ok) {
            connected = true;
        } else {
            const DWORD err = ::GetLastError();
            if (err == ERROR_PIPE_CONNECTED) {
                connected = true;
            } else if (err == ERROR_IO_PENDING) {
                HANDLE waits[2] = {stop_ev, io_ev};
                const DWORD w = ::WaitForMultipleObjects(2u, waits, FALSE, INFINITE);
                if (w == WAIT_OBJECT_0) {
                    cancel_and_drain_overlapped(pipe, ov);
                    break;
                }
                if (w == WAIT_OBJECT_0 + 1u) {
                    DWORD ignored = 0u;
                    connected = (::GetOverlappedResult(pipe, &ov, &ignored, FALSE) != 0);
                }
            } else {
                if (::WaitForSingleObject(stop_ev, 50u) == WAIT_OBJECT_0) {
                    break;
                }
                continue;
            }
        }

        if (connected && !stop_requested_.load(std::memory_order_acquire)) {
            serve_client();
        }
        (void)::DisconnectNamedPipe(pipe);
    }

    running_.store(false, std::memory_order_release);
}

#else // !_WIN32

bool MenuControlPipeServer::start(std::wstring) {
    std::lock_guard<std::mutex> life_lk(lifecycle_mutex_);
    return false;
}

void MenuControlPipeServer::stop() noexcept {
    std::lock_guard<std::mutex> life_lk(lifecycle_mutex_);
    dispatcher_.cancel_all();
    running_.store(false, std::memory_order_release);
}

#endif // _WIN32

} // namespace vise_menu
