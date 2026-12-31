#include "tree_watch.hpp"

#include <algorithm>
#include <cstddef>
#include <string_view>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::port {

struct TreeWatch::State {
    double settle = settle_seconds;
    double backstop = backstop_seconds;
    double retry = 0.0;
    std::filesystem::path watched;

#ifdef _WIN32
    HANDLE folder = INVALID_HANDLE_VALUE;
    HANDLE event = nullptr;
    OVERLAPPED request{};
    bool asked = false;
    alignas(DWORD) unsigned char buffer[64u * 1024u]{};

    ~State() { close(); }

    void close() noexcept
    {
        if (asked) {
            // Windows writes into `buffer` until the request has ended.
            DWORD bytes = 0;
            ::CancelIoEx(folder, &request);
            ::GetOverlappedResult(folder, &request, &bytes, TRUE);
            asked = false;
        }
        if (folder != INVALID_HANDLE_VALUE)
            ::CloseHandle(folder);
        folder = INVALID_HANDLE_VALUE;
        if (event != nullptr)
            ::CloseHandle(event);
        event = nullptr;
    }

    bool ask() noexcept
    {
        ::ResetEvent(event);
        request = {};
        request.hEvent = event;
        asked = ::ReadDirectoryChangesW(folder, buffer, sizeof(buffer), TRUE,
                                        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME |
                                            FILE_NOTIFY_CHANGE_ATTRIBUTES | FILE_NOTIFY_CHANGE_SIZE |
                                            FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_CREATION,
                                        nullptr, &request, nullptr) != FALSE;
        return asked;
    }

    bool open(const std::filesystem::path& path) noexcept
    {
        close();
        // A folder that is itself a link is not watched: its files are elsewhere.
        const DWORD kind = ::GetFileAttributesW(path.c_str());
        if (kind == INVALID_FILE_ATTRIBUTES || (kind & FILE_ATTRIBUTE_DIRECTORY) == 0u ||
            (kind & FILE_ATTRIBUTE_REPARSE_POINT) != 0u)
            return false;
        folder = ::CreateFileW(path.c_str(), FILE_LIST_DIRECTORY,
                               FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                               FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, nullptr);
        if (folder == INVALID_HANDLE_VALUE)
            return false;
        event = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (event != nullptr && ask())
            return true;
        close();
        return false;
    }

    bool open_now() const noexcept { return asked; }

    // Whether what Windows wrote into `buffer` names a file outside `.data`.
    bool names_a_file(std::size_t bytes) const noexcept
    {
        std::size_t at = 0u;
        for (;;) {
            constexpr std::size_t head = offsetof(FILE_NOTIFY_INFORMATION, FileName);
            if (at + head > bytes)
                return true;
            const auto* one = reinterpret_cast<const FILE_NOTIFY_INFORMATION*>(buffer + at);
            if (one->FileNameLength > bytes - at - head)
                return true;
            const std::wstring_view name(one->FileName, one->FileNameLength / sizeof(wchar_t));
            if (name.substr(0u, name.find(L'\\')) != L".data")
                return true;
            if (one->NextEntryOffset == 0u)
                return false;
            at += one->NextEntryOffset;
        }
    }

    bool changed() noexcept
    {
        bool result = false;
        // What came in while the last answer was read is there at once.
        for (int i = 0; i < 8; ++i) {
            DWORD bytes = 0;
            if (!::GetOverlappedResult(folder, &request, &bytes, FALSE)) {
                const DWORD error = ::GetLastError();
                if (error == ERROR_IO_INCOMPLETE)
                    return result;
                asked = false;
                if (error != ERROR_NOTIFY_ENUM_DIR || !ask())
                    close();
                return true;
            }
            asked = false;
            // No bytes: more changes than fit.
            result = result || bytes == 0u || names_a_file(bytes);
            if (!ask()) {
                close();
                return true;
            }
        }
        return result;
    }
#else
    bool open(const std::filesystem::path&) noexcept { return false; }
    bool open_now() const noexcept { return false; }
    bool changed() noexcept { return true; }
#endif
};

TreeWatch::TreeWatch() : state_(std::make_unique<State>()) {}
TreeWatch::~TreeWatch() = default;
TreeWatch::TreeWatch(TreeWatch&&) noexcept = default;
TreeWatch& TreeWatch::operator=(TreeWatch&&) noexcept = default;

bool TreeWatch::due(const std::filesystem::path& folder, double seconds)
{
    State& s = *state_;
    // A long frame is still one look of the callers.
    seconds = seconds > 0.0 ? std::min(seconds, 0.25) : 0.0;
    if (!s.open_now() || s.watched != folder) {
        s.settle = settle_seconds;
        s.retry -= seconds;
        if (s.retry <= 0.0 || s.watched != folder) {
            s.watched = folder;
            s.retry = 2.0;
            s.open(folder);
        }
        return true;
    }
    if (s.changed())
        s.settle = settle_seconds;
    if (s.settle > 0.0) {
        s.settle -= seconds;
        s.backstop = backstop_seconds;
        return true;
    }
    s.backstop -= seconds;
    if (s.backstop <= 0.0)
        s.settle = backstop_look_seconds;
    return false;
}

} // namespace vise::port
