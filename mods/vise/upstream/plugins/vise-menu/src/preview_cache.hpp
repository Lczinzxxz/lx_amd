#pragma once
#include "preview.hpp"
#include <atomic>
#include <condition_variable>
#include <list>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

namespace vise_menu::art {
// One producer (overlay), one consumer. Rapid scrolling replaces pending work.
// Renderers only upload an exact hit for the selected row.
struct Frame {
    static constexpr int width = 512, height = 256;
    Picture source;
    std::vector<std::uint32_t> rgba;
};
class PreviewCache {
public:
    PreviewCache() = default;
    PreviewCache(const PreviewCache&) = delete;
    PreviewCache& operator=(const PreviewCache&) = delete;
    ~PreviewCache();
    std::shared_ptr<const Frame> get(Picture request);
private:
    void run();
    std::mutex mutex_;
    std::condition_variable wake_;
    std::list<std::shared_ptr<const Frame>> entries_;
    Picture pending_{};
    bool stopping_ = false;
    bool unavailable_ = false;
    std::thread worker_;
};
} // namespace vise_menu::art
