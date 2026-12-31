#pragma once

#include <cstdint>
#include <mutex>

namespace vise::scarlett {

struct Image {
    uintptr_t base = 0;
    uint64_t size = 0;

    constexpr bool contains(uintptr_t rva, uint64_t bytes = 1u) const noexcept {
        return rva < size && bytes <= size - rva;
    }
};

// Both plugins use fixed 1.0.2.1 RVAs. Allow patched section layouts as long
// as the image still covers the vehicle pool pointer, the highest required RVA.
constexpr Image checked_image(uint64_t base, uint64_t size, uint32_t timestamp) noexcept {
    constexpr uint64_t end = 0x00007FFFFFFF0000ull;
    if (timestamp != 0x6AF783D4u || base < 0x10000u || base >= end ||
        size < 0x0ABBE8C8u + 8u || size > UINT32_MAX || size > end - base) {
        return {};
    }
    return {static_cast<uintptr_t>(base), size};
}

// One fallback search per plugin session, including when it finds nothing.
// Core can supersede an earlier miss. Never second-guess its match with a walk.
class ImageCache {
public:
    void set_host(uint64_t base, uint64_t size, uint32_t timestamp) noexcept {
        std::lock_guard lock(mutex_);
        image_ = checked_image(base, size, timestamp);
        from_host_ = base != 0u;
        searched_ = false;
    }

    template<class Search, class Verify>
    Image resolve(uint64_t now_ms, Search search, Verify verify) noexcept {
        std::lock_guard lock(mutex_);
        if (from_host_) {
            return image_;
        }
        if (!searched_) {
            image_ = search();
            searched_ = true;
            verified_ms_ = now_ms;
        } else if (image_.base && now_ms - verified_ms_ >= 5000u) {
            // Recheck only the cached mapping. An unload is also a cached miss.
            if (!verify(image_)) {
                image_ = {};
            }
            verified_ms_ = now_ms;
        }
        return image_;
    }

private:
    std::mutex mutex_;
    Image image_{};
    bool from_host_ = false;
    bool searched_ = false;
    uint64_t verified_ms_ = 0;
};

Image resolve_image(ImageCache& cache) noexcept;
bool executable_code_at(uintptr_t address) noexcept;

} // namespace vise::scarlett
