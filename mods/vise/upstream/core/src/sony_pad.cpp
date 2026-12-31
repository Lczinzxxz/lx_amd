#include <vise/sony_pad.hpp>

#include <array>
#include <atomic>
#include <mutex>
#include <type_traits>
#include <utility>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <setupapi.h>

#include <hidsdi.h>

#include <algorithm>
#include <cwchar>
#include <string>
#include <vector>
#endif

namespace vise::core {
namespace {

constexpr std::uint16_t vendor_sony = 0x054Cu;

// Where a report has its controls. The triggers are apart from the sticks in
// some layouts, and the three button bytes always stand together.
struct ReportLayout {
    std::uint8_t id;
    std::size_t sticks;   // left x, left y, right x, right y
    std::size_t triggers; // left, right
    std::size_t buttons;  // three bytes
    std::size_t length;   // bytes needed
};

constexpr ReportLayout dualsense_usb{0x01u, 1u, 5u, 8u, 11u};
constexpr ReportLayout dualsense_bluetooth{0x31u, 2u, 6u, 9u, 12u};
constexpr ReportLayout dualshock4_usb{0x01u, 1u, 8u, 5u, 10u};
constexpr ReportLayout dualshock4_bluetooth{0x11u, 3u, 10u, 7u, 12u};
// Both models over Bluetooth, until somebody asks the controller for more.
constexpr ReportLayout bluetooth_simple{0x01u, 1u, 8u, 5u, 10u};

const ReportLayout* layout_of(const SonyPadDevice& device, std::uint8_t id) noexcept
{
    const bool sense = device.model == SonyPadModel::dualsense;
    if (device.usb) {
        const auto& usb = sense ? dualsense_usb : dualshock4_usb;
        return id == usb.id ? &usb : nullptr;
    }
    const auto& full = sense ? dualsense_bluetooth : dualshock4_bluetooth;
    if (id == full.id)
        return &full;
    return id == bluetooth_simple.id ? &bluetooth_simple : nullptr;
}

// 0 to 255, right or down growing, to XInput's range.
std::int16_t stick_right(std::uint8_t value) noexcept
{
    return static_cast<std::int16_t>(static_cast<int>(value) * 257 - 32768);
}

std::int16_t stick_up(std::uint8_t value) noexcept
{
    return static_cast<std::int16_t>(32767 - static_cast<int>(value) * 257);
}

std::uint32_t xinput_buttons(std::uint8_t first, std::uint8_t second, std::uint8_t third) noexcept
{
    constexpr std::uint32_t up = 0x1u, down = 0x2u, left = 0x4u, right = 0x8u;
    // The D-pad is a direction, clockwise from up; 8 and above is none.
    constexpr std::array<std::uint32_t, 8> hat = {
        up, up | right, right, down | right, down, down | left, left, up | left};
    std::uint32_t buttons = (first & 0x0Fu) < hat.size() ? hat[first & 0x0Fu] : 0u;

    struct Bit {
        std::uint8_t sony;
        std::uint32_t xinput;
    };
    constexpr std::array<Bit, 4> face = {{
        {0x10u, 0x4000u}, // square, X
        {0x20u, 0x1000u}, // cross, A
        {0x40u, 0x2000u}, // circle, B
        {0x80u, 0x8000u}, // triangle, Y
    }};
    // (0x04 and 0x08 are L2 and R2, which XInput has as triggers only.)
    constexpr std::array<Bit, 6> rest = {{
        {0x01u, 0x0100u}, // L1
        {0x02u, 0x0200u}, // R1
        {0x10u, 0x0020u}, // create or share, back
        {0x20u, 0x0010u}, // options, start
        {0x40u, 0x0040u}, // L3
        {0x80u, 0x0080u}, // R3
    }};
    for (const Bit bit : face)
        buttons |= (first & bit.sony) != 0u ? bit.xinput : 0u;
    for (const Bit bit : rest)
        buttons |= (second & bit.sony) != 0u ? bit.xinput : 0u;
    buttons |= (third & 0x01u) != 0u ? sony_pad_guide : 0u;
    buttons |= (third & 0x02u) != 0u ? sony_pad_touchpad : 0u;
    return buttons;
}

std::atomic<bool> g_test_pad_on{false};
std::mutex g_test_pad_mutex;
SonyPadState g_test_pad{};

bool read_test_pad(SonyPadState& out) noexcept
{
    const std::lock_guard lock(g_test_pad_mutex);
    out = g_test_pad;
    return out.connected;
}

} // namespace

bool sony_pad_device(std::uint16_t vendor, std::uint16_t product, SonyPadDevice& out) noexcept
{
    if (vendor != vendor_sony)
        return false;
    switch (product) {
    case 0x0CE6u: // DualSense
    case 0x0DF2u: // DualSense Edge
        out.model = SonyPadModel::dualsense;
        out.dongle = false;
        return true;
    case 0x05C4u: // DualShock 4
    case 0x09CCu: // DualShock 4, second version
    case 0x0BA0u: // the USB adaptor for it
        out.model = SonyPadModel::dualshock4;
        out.dongle = product == 0x0BA0u;
        return true;
    default:
        return false;
    }
}

bool sony_adaptor_is_empty(std::span<const std::uint8_t> report) noexcept
{
    return report.size() > 31u && report[0] == dualshock4_usb.id && (report[31] & 0x04u) != 0u;
}

bool parse_sony_report(const SonyPadDevice& device, std::span<const std::uint8_t> report,
                       SonyPadState& out) noexcept
{
    if (report.empty())
        return false;
    const ReportLayout* const layout = layout_of(device, report[0]);
    if (layout == nullptr || report.size() < layout->length)
        return false;
    if (device.dongle && sony_adaptor_is_empty(report)) {
        out = SonyPadState{};
        return true;
    }

    SonyPadState state{};
    state.connected = true;
    state.model = device.model;
    state.buttons = xinput_buttons(report[layout->buttons], report[layout->buttons + 1u],
                                   report[layout->buttons + 2u]);
    state.left_trigger = report[layout->triggers];
    state.right_trigger = report[layout->triggers + 1u];
    state.left_x = stick_right(report[layout->sticks]);
    state.left_y = stick_up(report[layout->sticks + 1u]);
    state.right_x = stick_right(report[layout->sticks + 2u]);
    state.right_y = stick_up(report[layout->sticks + 3u]);
    out = state;
    return true;
}

void set_sony_pad_for_tests(const SonyPadState* state) noexcept
{
    release_sony_pad();
    const std::lock_guard lock(g_test_pad_mutex);
    g_test_pad = state != nullptr ? *state : SonyPadState{};
    g_test_pad_on.store(state != nullptr, std::memory_order_release);
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)

namespace {

constexpr ULONGLONG idle_ms = 5000u;
constexpr ULONGLONG rescan_ms = 2000u;
constexpr DWORD wait_ms = 100u;

// Loaded only once a pad is asked for, so no module gets them as imports.
struct HidApi {
    decltype(&HidD_GetHidGuid) get_guid = nullptr;
    decltype(&HidD_GetAttributes) get_attributes = nullptr;
    decltype(&HidD_GetPreparsedData) get_preparsed = nullptr;
    decltype(&HidD_FreePreparsedData) free_preparsed = nullptr;
    decltype(&HidP_GetCaps) get_caps = nullptr;
    decltype(&SetupDiGetClassDevsW) get_devices = nullptr;
    decltype(&SetupDiEnumDeviceInterfaces) enum_interfaces = nullptr;
    decltype(&SetupDiGetDeviceInterfaceDetailW) get_detail = nullptr;
    decltype(&SetupDiDestroyDeviceInfoList) destroy_devices = nullptr;

    bool load() noexcept
    {
        const HMODULE hid = LoadLibraryExW(L"hid.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        const HMODULE setup = LoadLibraryExW(L"setupapi.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (hid == nullptr || setup == nullptr)
            return false;
        const auto get = [](HMODULE module, const char* name, auto& function) noexcept {
            function = reinterpret_cast<std::remove_reference_t<decltype(function)>>(
                reinterpret_cast<void*>(GetProcAddress(module, name)));
            return function != nullptr;
        };
        return get(hid, "HidD_GetHidGuid", get_guid) &&
               get(hid, "HidD_GetAttributes", get_attributes) &&
               get(hid, "HidD_GetPreparsedData", get_preparsed) &&
               get(hid, "HidD_FreePreparsedData", free_preparsed) &&
               get(hid, "HidP_GetCaps", get_caps) &&
               get(setup, "SetupDiGetClassDevsW", get_devices) &&
               get(setup, "SetupDiEnumDeviceInterfaces", enum_interfaces) &&
               get(setup, "SetupDiGetDeviceInterfaceDetailW", get_detail) &&
               get(setup, "SetupDiDestroyDeviceInfoList", destroy_devices);
    }
};

struct Runtime {
    SRWLOCK lock = SRWLOCK_INIT;
    HANDLE thread = nullptr;
    bool running = false;
    SonyPadState state{};
    std::atomic<ULONGLONG> asked{0u};
    std::atomic<bool> stop{false};
};

// Never destroyed: the thread may still run while the process ends.
Runtime& runtime() noexcept
{
    static Runtime* const made = new Runtime();
    return *made;
}

void publish(const SonyPadState& state) noexcept
{
    auto& rt = runtime();
    AcquireSRWLockExclusive(&rt.lock);
    rt.state = state;
    ReleaseSRWLockExclusive(&rt.lock);
}

bool unwanted() noexcept
{
    const auto& rt = runtime();
    return rt.stop.load(std::memory_order_acquire) ||
           GetTickCount64() - rt.asked.load(std::memory_order_acquire) > idle_ms;
}

// USB has 054c in the device's path as vid_054c, Bluetooth as vid&0002054c. Only
// such devices are opened at all.
bool path_is_sony(const wchar_t* path) noexcept
{
    for (; *path != L'\0'; ++path) {
        if (_wcsnicmp(path, L"054c", 4u) == 0)
            return true;
    }
    return false;
}

struct OpenPad {
    HANDLE file = INVALID_HANDLE_VALUE;
    SonyPadDevice device{};
    DWORD report_bytes = 0u;
    std::wstring path;
};

bool describe(const HidApi& api, HANDLE file, OpenPad& out) noexcept
{
    HIDD_ATTRIBUTES attributes{};
    attributes.Size = sizeof(attributes);
    if (!api.get_attributes(file, &attributes) ||
        !sony_pad_device(attributes.VendorID, attributes.ProductID, out.device))
        return false;
    PHIDP_PREPARSED_DATA preparsed = nullptr;
    if (!api.get_preparsed(file, &preparsed))
        return false;
    HIDP_CAPS caps{};
    const bool known = api.get_caps(preparsed, &caps) == HIDP_STATUS_SUCCESS;
    api.free_preparsed(preparsed);
    // Generic desktop, game pad: the controller's own collection.
    if (!known || caps.UsagePage != 0x01u || caps.Usage != 0x05u || caps.InputReportByteLength == 0u)
        return false;
    out.report_bytes = caps.InputReportByteLength;
    out.device.usb = caps.InputReportByteLength <= 64u;
    return true;
}

// The first controller that is not at one of the `skipped` paths.
bool open_pad(const HidApi& api, const std::vector<std::wstring>& skipped, OpenPad& out)
{
    GUID hid{};
    api.get_guid(&hid);
    const HDEVINFO devices =
        api.get_devices(&hid, nullptr, nullptr, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
    if (devices == INVALID_HANDLE_VALUE)
        return false;
    SP_DEVICE_INTERFACE_DATA one{};
    one.cbSize = sizeof(one);
    bool found = false;
    for (DWORD i = 0u; !found && api.enum_interfaces(devices, nullptr, &hid, i, &one); ++i) {
        DWORD bytes = 0u;
        (void)api.get_detail(devices, &one, nullptr, 0u, &bytes, nullptr);
        if (bytes < sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_W))
            continue;
        std::vector<std::max_align_t> room(bytes / sizeof(std::max_align_t) + 1u);
        auto* const detail = reinterpret_cast<SP_DEVICE_INTERFACE_DETAIL_DATA_W*>(room.data());
        detail->cbSize = sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_W);
        if (!api.get_detail(devices, &one, detail, bytes, nullptr, nullptr) ||
            !path_is_sony(detail->DevicePath) ||
            std::ranges::find(skipped, detail->DevicePath) != skipped.end())
            continue;
        out.path = detail->DevicePath; // before the file is open: this can throw
        const HANDLE file = CreateFileW(detail->DevicePath, GENERIC_READ,
                                        FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_EXISTING,
                                        FILE_FLAG_OVERLAPPED, nullptr);
        if (file == INVALID_HANDLE_VALUE)
            continue;
        found = describe(api, file, out);
        if (found)
            out.file = file;
        else
            CloseHandle(file);
    }
    api.destroy_devices(devices);
    return found;
}

// Until the controller goes or nobody asks any more. True if it is an adaptor that
// says it has no controller.
bool read_pad(const OpenPad& pad, HANDLE event)
{
    std::vector<std::uint8_t> report(pad.report_bytes);
    SonyPadState state{};
    for (;;) {
        OVERLAPPED io{};
        io.hEvent = event;
        ResetEvent(event);
        if (!ReadFile(pad.file, report.data(), pad.report_bytes, nullptr, &io) &&
            GetLastError() != ERROR_IO_PENDING)
            return false;
        while (WaitForSingleObject(event, wait_ms) == WAIT_TIMEOUT) {
            if (unwanted()) {
                CancelIoEx(pad.file, &io);
                break;
            }
        }
        // Waits for a cancelled read too: until then `io` and `report` are in use.
        DWORD got = 0u;
        if (!GetOverlappedResult(pad.file, &io, &got, TRUE) || unwanted())
            return false;
        const SonyPadState before = state;
        if (parse_sony_report(pad.device, std::span(report).first(got), state) && state != before)
            publish(state);
        if (pad.device.dongle && got != 0u && sony_adaptor_is_empty(std::span(report).first(got)))
            return true;
    }
}

void find_and_read()
{
    HidApi api{};
    if (!api.load())
        return;
    const HANDLE event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (event == nullptr)
        return;
    // Adaptors without a controller, in this look at the devices: another controller
    // can stand behind them. The next look asks them again.
    std::vector<std::wstring> empty;
    while (!unwanted()) {
        OpenPad pad{};
        if (open_pad(api, empty, pad)) {
            bool no_controller = false;
            try {
                no_controller = read_pad(pad, event);
            } catch (...) {
                // Out of memory: as if the controller had gone.
            }
            CloseHandle(pad.file);
            publish(SonyPadState{});
            if (no_controller) {
                empty.push_back(std::move(pad.path));
                continue;
            }
        }
        empty.clear();
        const ULONGLONG since = GetTickCount64();
        while (!unwanted() && GetTickCount64() - since < rescan_ms)
            Sleep(wait_ms);
    }
    CloseHandle(event);
}

DWORD WINAPI pad_thread(void* module)
{
    auto& rt = runtime();
    for (bool again = true; again;) {
        try {
            find_and_read();
        } catch (...) {
            // Out of memory: as if there were no controller.
        }
        // Without HID, or after an exception, wait like the others for a rescan.
        while (!unwanted())
            Sleep(wait_ms);
        AcquireSRWLockExclusive(&rt.lock);
        rt.state = SonyPadState{};
        again = !unwanted(); // somebody asked just now
        rt.running = again;
        ReleaseSRWLockExclusive(&rt.lock);
    }
    FreeLibraryAndExitThread(static_cast<HMODULE>(module), 0u);
}

// VISE_HID_PAD=0 leaves the devices alone. Tests use it on a PC with a controller.
bool switched_off() noexcept
{
    wchar_t value[2]{};
    return GetEnvironmentVariableW(L"VISE_HID_PAD", value, 2u) == 1u && value[0] == L'0';
}

void start_thread(Runtime& rt) noexcept
{
    AcquireSRWLockExclusive(&rt.lock);
    if (!rt.running && !rt.stop.load(std::memory_order_acquire)) {
        if (rt.thread != nullptr) {
            CloseHandle(rt.thread);
            rt.thread = nullptr;
        }
        // The thread's own reference to its code, which it gives back as it ends.
        HMODULE module = nullptr;
        if (GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                               reinterpret_cast<LPCWSTR>(&pad_thread), &module)) {
            rt.thread = CreateThread(nullptr, 0u, &pad_thread, module, 0u, nullptr);
            rt.running = rt.thread != nullptr;
            if (!rt.running)
                FreeLibrary(module);
        }
    }
    ReleaseSRWLockExclusive(&rt.lock);
}

} // namespace

bool read_sony_pad(SonyPadState& out) noexcept
{
    if (g_test_pad_on.load(std::memory_order_acquire))
        return read_test_pad(out);
    auto& rt = runtime();
    rt.asked.store(GetTickCount64(), std::memory_order_release);
    AcquireSRWLockShared(&rt.lock);
    const bool running = rt.running;
    out = rt.state;
    ReleaseSRWLockShared(&rt.lock);
    if (!running && !switched_off())
        start_thread(rt);
    return out.connected;
}

void release_sony_pad() noexcept
{
    auto& rt = runtime();
    rt.stop.store(true, std::memory_order_release);
    AcquireSRWLockExclusive(&rt.lock);
    const HANDLE thread = rt.thread;
    rt.thread = nullptr;
    ReleaseSRWLockExclusive(&rt.lock);
    if (thread != nullptr) {
        // It looks up at least every 100 ms. Should it not, it keeps the module loaded.
        (void)WaitForSingleObject(thread, 2000u);
        CloseHandle(thread);
    }
    rt.stop.store(false, std::memory_order_release);
}

#else

bool read_sony_pad(SonyPadState& out) noexcept
{
    if (g_test_pad_on.load(std::memory_order_acquire))
        return read_test_pad(out);
    out = SonyPadState{};
    return false;
}

void release_sony_pad() noexcept {}

#endif

} // namespace vise::core
