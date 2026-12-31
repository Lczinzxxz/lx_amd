#pragma once
#include "phase2_probe.hpp"
#include <optional>

namespace vise_vfs {
// Only for a native relative device already published and retained by its
// owner. Dispatch and detach must both occur inside that ownership interval.
class NativeProbe1021 {
    using Handle = std::uint64_t;
    std::uintptr_t image_;
    void* device_;
public:
    NativeProbe1021(std::uintptr_t image, void* retained) noexcept
        : image_(image), device_(retained) {}
    void* provider() const noexcept { return device_; }
    void* select(const char*) const noexcept;
    // Only while holding the native mount lock on a verified 1.0.2.1 title.
    // The result expires on unlock. Never use as an unlocked reservation.
    const char* publish_control(bool shared) noexcept;
    bool slot_available_locked(bool shared) const noexcept;
    bool resource_matches(const char* path, const char* header, std::uint64_t size) const noexcept;
    bool settings_resource(const char* header, std::uint64_t size) const noexcept;
    bool regular(void*, const char*) const noexcept;
    std::optional<Handle> open(void*, const char*) const noexcept;
    std::int64_t read(void*, Handle, char*, std::size_t) const noexcept;
    bool close(void*, Handle) const noexcept;
};
extern template struct Phase2Probe<NativeProbe1021>;
}
