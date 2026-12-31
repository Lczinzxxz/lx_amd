#include "save_blob_platform.hpp"

#include "pengvin_host.hpp"

#include <vise/save_blob.hpp>

#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <map>
#include <optional>
#include <string>
#include <vector>

namespace vise::core {

namespace {

constexpr char story_prefix[] = "SARC";
// The title's own story blob: upstream's data_blob.
constexpr char data_blob[] = "Save Game Data";

SaveBlobLog g_log = nullptr;
std::atomic<bool> g_installed{false};
std::atomic<std::uint64_t> g_story_writes{0};
std::atomic<std::uint64_t> g_watch{0};
// Set by on_write when the title's story update writes data_blob; on_write_done, on the same
// thread, counts it if the submit went ahead (upstream's wrote_story_data).
thread_local bool t_wrote_story_data = false;

void logf(bool warn, const char* format, ...)
{
    if (!g_log)
        return;
    char line[256];
    va_list args;
    va_start(args, format);
    std::vsnprintf(line, sizeof(line), format, args);
    va_end(args);
    g_log(warn, line);
}

bool is_story(const std::string& name)
{
    return name.rfind(story_prefix, 0) == 0;
}

std::string text(pengvin_utf8_t s)
{
    return s.data && s.len ? std::string(reinterpret_cast<const char*>(s.data), s.len) : std::string{};
}

pengvin_utf8_t utf8(const std::string& s)
{
    return {reinterpret_cast<const std::uint8_t*>(s.data()), s.size()};
}

// GetTickCount64's clock, for save_blob_state::loaded.
std::uint64_t now_ms()
{
    return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                          std::chrono::steady_clock::now().time_since_epoch())
                                          .count());
}

// One blob as upstream's read_one reads it: absent only when the save has none, failed when the
// read fails or the blob is larger than a script's payload can be.
SaveBlobLateRead read_one(std::int64_t length, const std::vector<std::uint8_t>& buffer,
                          const std::string& blob, const std::string& from, std::string& data)
{
    if (length == PENGVIN_SAVE_ABSENT)
        return SaveBlobLateRead::absent;
    if (length < 0 || static_cast<std::uint64_t>(length) > save_blob_max_bytes) {
        logf(true, "save blob: %s not read from %s (%lld), kept as it is", blob.c_str(), from.c_str(),
             static_cast<long long>(length));
        return SaveBlobLateRead::failed;
    }
    data.assign(reinterpret_cast<const char*>(buffer.data()), static_cast<std::size_t>(length));
    return SaveBlobLateRead::found;
}

bool title_touches(const pengvin_save_blobs_t* blobs, const char* name)
{
    return blobs->title_touches && blobs->title_touches(blobs->ctx, utf8(name));
}

// Upstream's on_story_read, after a story read that asked for data_blob (reads_data): the blob
// of every name asked for, from the save the title just read. A name whose read failed is left
// out, so its blob in the save is neither written nor deleted.
void on_read(std::uintptr_t, pengvin_utf8_t container, const pengvin_save_blobs_t* blobs) noexcept
{
    bool read_started = false;
    try {
        const std::string name = text(container);
        if (!blobs || !blobs->read || !is_story(name) || !title_touches(blobs, data_blob))
            return;
        save_blob_state::read_begins();
        read_started = true;
        save_blob_state::SaveBlobRead read;
        std::size_t found = 0u;
        const auto wanted = save_blob_state::names();
        if (!wanted.empty()) {
            std::vector<std::uint8_t> buffer(save_blob_max_bytes);
            for (const auto& [blob, known] : wanted) {
                (void)known;
                const std::int64_t length =
                    blobs->read(blobs->ctx, utf8(blob), buffer.data(), buffer.size());
                std::string data;
                switch (read_one(length, buffer, blob, name, data)) {
                case SaveBlobLateRead::absent:
                    read.emplace(blob, std::nullopt);
                    break;
                case SaveBlobLateRead::found:
                    read.emplace(blob, std::move(data));
                    ++found;
                    break;
                case SaveBlobLateRead::failed:
                    break;
                }
            }
        }
        const bool fresh = save_blob_state::loaded(name, read, now_ms());
        read_started = false;
        logf(false, "save blob: %s read by the title: %zu of ours, %s", name.c_str(), found,
             fresh ? "new generation" : "same load");
    } catch (...) {
        if (read_started)
            save_blob_state::read_aborted();
    }
}

// Upstream's submit_async: each name's payload into the story save's update, or its blob deleted.
// A failed write or delete leaves that save's blob as it was; the title's own save goes on.
void on_write(std::uintptr_t, pengvin_utf8_t container, const pengvin_save_blobs_t* blobs) noexcept
{
    try {
        const std::string name = text(container);
        t_wrote_story_data = false;
        if (!blobs || !is_story(name))
            return;
        t_wrote_story_data = title_touches(blobs, data_blob);
        std::map<std::string, std::string> write;
        std::vector<std::string> erase;
        save_blob_state::to_write(write, erase);
        for (const auto& [blob, data] : write) {
            const bool ok = blobs->write &&
                            blobs->write(blobs->ctx, utf8(blob),
                                         reinterpret_cast<const std::uint8_t*>(data.data()), data.size());
            logf(!ok, "save blob: %s into %s, %zu bytes (%s)", blob.c_str(), name.c_str(), data.size(),
                 ok ? "ok" : "failed");
        }
        for (const auto& blob : erase) {
            const bool ok = blobs->erase && blobs->erase(blobs->ctx, utf8(blob));
            logf(!ok, "save blob: %s removed from %s (%s)", blob.c_str(), name.c_str(), ok ? "ok" : "failed");
        }
    } catch (...) {
    }
}

// Upstream's submit_async tail: a story write counts once the title's submit went ahead.
void on_write_done(std::uintptr_t, pengvin_utf8_t, bool accepted) noexcept
{
    if (accepted && t_wrote_story_data)
        g_story_writes.fetch_add(1, std::memory_order_relaxed);
    t_wrote_story_data = false;
}

// Upstream's late_read: a name first asked for after a load, read from that load's container.
SaveBlobLateRead late_read(const std::string& container, const std::string& blob, std::string& data)
{
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(saves);
    if (!host || !host->saves.read_now) {
        logf(true, "save blob: %s not read from %s (no host)", blob.c_str(), container.c_str());
        return SaveBlobLateRead::failed;
    }
    std::vector<std::uint8_t> buffer(save_blob_max_bytes);
    const std::int64_t length =
        host->saves.read_now(host->saves.ctx, utf8(container), utf8(blob), buffer.data(), buffer.size());
    const SaveBlobLateRead result = read_one(length, buffer, blob, container, data);
    if (result != SaveBlobLateRead::failed)
        logf(false, "save blob: %s read late from %s: %s", blob.c_str(), container.c_str(),
             result == SaveBlobLateRead::found ? "found" : "none");
    return result;
}

} // namespace

const char* install_save_blob(std::uint64_t, SaveBlobLog log, std::uint32_t) noexcept
{
    if (g_installed.load())
        return "already installed";
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(saves);
    if (!host || !host->saves.watch)
        return "this PengVIn has no saves API for mods (mod ABI 1.6)";
    g_log = log;
    pengvin_save_watcher_t watcher{};
    watcher.size = sizeof(watcher);
    watcher.on_read = &on_read;
    watcher.on_write = &on_write;
    watcher.on_write_done = &on_write_done;
    const std::uint64_t handle = host->saves.watch(host->saves.ctx, &watcher, 0u);
    if (handle == 0u)
        return "PengVIn did not take the save watcher";
    g_watch.store(handle, std::memory_order_release);
    try {
        save_blob_state::set_late_reader(&late_read);
        save_blob_state::set_log(log);
    } catch (...) {
    }
    g_installed.store(true);
    return nullptr;
}

bool save_blob_installed() noexcept
{
    return g_installed.load();
}

std::uint64_t save_blob_story_write_count() noexcept
{
    return g_story_writes.load(std::memory_order_relaxed);
}

void save_blob_platform_shutdown() noexcept
{
    const std::uint64_t handle = g_watch.exchange(0u, std::memory_order_acq_rel);
    const pengvin_host_api_t* host = pengvin_vise_host();
    if (handle != 0u && host && host->saves.unwatch && PENGVIN_VISE_HOST_WITH(saves))
        (void)host->saves.unwatch(host->saves.ctx, handle);
    g_installed.store(false);
}

} // namespace vise::core
