#pragma once

#include "vfs_index.hpp"
#include <vise/game_call.hpp>
#include <algorithm>
#include <cstdint>
#include <string>

namespace vise_vfs {

// Keep these calls paired, as in core/src/game_ui.cpp archive_*_thunk and
// NativeProbe1021::read. An ordinary Open returns a cursor, not a bulk handle.
// Never try the offset-based API with that handle, even after a short read.
inline bool read_open_file(FiDeviceObject* dev, const char* name, std::size_t limit,
                           std::string& out, const char*& failure) {
    using Handle = std::int64_t;
    using Open = Handle (VISE_GAME_CALL *)(FiDeviceObject*, const char*, bool);
    using Size = std::int32_t (VISE_GAME_CALL *)(FiDeviceObject*, Handle);
    using Read = std::int32_t (VISE_GAME_CALL *)(FiDeviceObject*, Handle, void*, std::int32_t);
    using Close = std::int32_t (VISE_GAME_CALL *)(FiDeviceObject*, Handle);

    out.clear();
    failure = "device unavailable";
    if (!dev || !dev->vtable || !name || !*name) return false;

    const auto open = reinterpret_cast<Open>(dev->vtable[fi_slot::kOpen]);
    const auto size = reinterpret_cast<Size>(dev->vtable[fi_slot::kSize]);
    const auto read = reinterpret_cast<Read>(dev->vtable[fi_slot::kReadSequential]);
    const auto close = reinterpret_cast<Close>(dev->vtable[fi_slot::kClose]);
    failure = "required callback missing";
    if (!open || !size || !read || !close) return false;

    failure = "open failed";
    const Handle handle = open(dev, name, true);
    if (handle < 0) return false;
    struct File {
        FiDeviceObject* device;
        Close fn;
        Handle id;
        bool finish() noexcept {
            if (id < 0) return true;
            const auto h = id;
            id = -1; // Never retry a close that threw.
            try {
                (void)fn(device, h);
                return true;
            } catch (...) {
                return false;
            }
        }
        ~File() noexcept { (void)finish(); }
    } file{dev, close, handle};

    // XML is bounded well below 2 GiB. Never guess a length on error.
    failure = "size unavailable or out of range";
    const auto length = size(dev, handle);
    if (length <= 0 || static_cast<std::size_t>(length) > limit) return false;
    std::string bytes(static_cast<std::size_t>(length), char{});
    for (std::int32_t offset = 0; offset < length;) {
        const auto want = (std::min)(length - offset, 1 << 20);
        failure = "read failed";
        const auto got = read(dev, handle, bytes.data() + offset, want);
        if (got < 0) return false;
        if (got == 0 || got > want) {
            failure = got == 0 ? "premature EOF" : "invalid read count";
            return false;
        }
        offset += got;
    }
    failure = "close threw";
    if (!file.finish()) return false;
    out.swap(bytes);
    failure = nullptr;
    return true;
}

} // namespace vise_vfs
