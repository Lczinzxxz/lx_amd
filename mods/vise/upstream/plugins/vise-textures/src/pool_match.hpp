#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace vise_textures {

inline wchar_t ascii_lower_w(wchar_t c) noexcept {
    if (c >= L'A' && c <= L'Z') {
        return static_cast<wchar_t>(c - L'A' + L'a');
    }
    return c;
}

inline bool is_sep_w(wchar_t c) noexcept {
    return c == L'\\' || c == L'/';
}

// Case-insensitive check for a "\pack\" path segment (also accepts forward slashes).
inline bool contains_pack_segment(std::wstring_view path) noexcept {
    constexpr std::wstring_view kPack = L"pack";
    std::size_t i = 0;
    while (i < path.size()) {
        while (i < path.size() && is_sep_w(path[i])) {
            ++i;
        }
        const std::size_t start = i;
        while (i < path.size() && !is_sep_w(path[i])) {
            ++i;
        }
        // Must have both a leading and trailing separator to be an interior "\pack\" segment.
        if (start > 0 && i < path.size() && (i - start) == kPack.size()) {
            bool match = true;
            for (std::size_t k = 0; k < kPack.size(); ++k) {
                if (ascii_lower_w(path[start + k]) != kPack[k]) {
                    match = false;
                    break;
                }
            }
            if (match) {
                return true;
            }
        }
    }
    return false;
}

// `path` without "\.\" steps, which a runner may leave in the paths it opens.
inline std::wstring without_dot_segments(std::wstring path) {
    for (std::size_t at = 0; at + 2 < path.size();) {
        if (is_sep_w(path[at]) && path[at + 1] == L'.' && is_sep_w(path[at + 2])) {
            path.erase(at, 2);
        } else {
            ++at;
        }
    }
    return path;
}

// Case-insensitive suffix match for a pool's relative ASCII path with a directory boundary
// before it and case-insensitive "\pack\" filtering so pack and non-pack pools never alias.
inline bool path_matches_pool(std::wstring_view normalized_path, std::string_view plan_rel, bool in_pack) noexcept {
    if (plan_rel.empty() || normalized_path.size() <= plan_rel.size()) {
        return false;
    }
    const std::size_t prefix_len = normalized_path.size() - plan_rel.size();
    if (!is_sep_w(normalized_path[prefix_len - 1])) {
        return false;
    }
    for (std::size_t i = 0; i < plan_rel.size(); ++i) {
        const wchar_t a = ascii_lower_w(normalized_path[prefix_len + i]);
        wchar_t b = static_cast<wchar_t>(static_cast<unsigned char>(plan_rel[i]));
        if (b == L'/') {
            b = L'\\';
        }
        b = ascii_lower_w(b);
        if (a != b && !(is_sep_w(a) && is_sep_w(b))) {
            return false;
        }
    }
    if (!in_pack && contains_pack_segment(normalized_path)) {
        return false;
    }
    return true;
}

// Tracks all DirectStorage IDStorageFile* objects opened for a single texture pool,
// along with an independent chunk-table swap flag per handle. This prevents a second
// OpenFile call on the same .ttpf from overwriting the first handle (which previously
// caused reads on the first handle to miss ds_enqueue and fail with source range past EOF)
// and guarantees reopened handles also get their chunk tables swapped.
class PoolHandleTable {
public:
    static constexpr std::size_t kCapacity = 8;

    struct Binding {
        std::atomic<const void*> file_object{nullptr};
        std::atomic<bool> swapped{false};
    };

    // Records `file_object` if not already present. Returns its slot index, or kCapacity if full.
    std::size_t bind(const void* file_object) noexcept {
        if (file_object == nullptr) {
            return kCapacity;
        }
        const std::size_t current = count_.load(std::memory_order_acquire);
        for (std::size_t i = 0; i < current && i < kCapacity; ++i) {
            if (entries_[i].file_object.load(std::memory_order_acquire) == file_object) {
                return i;
            }
        }
        std::lock_guard<std::mutex> lock(write_mx_);
        const std::size_t locked_count = count_.load(std::memory_order_relaxed);
        for (std::size_t i = 0; i < locked_count && i < kCapacity; ++i) {
            if (entries_[i].file_object.load(std::memory_order_relaxed) == file_object) {
                return i;
            }
        }
        if (locked_count >= kCapacity) {
            return kCapacity;
        }
        entries_[locked_count].swapped.store(false, std::memory_order_relaxed);
        entries_[locked_count].file_object.store(file_object, std::memory_order_release);
        count_.store(locked_count + 1u, std::memory_order_release);
        return locked_count;
    }

    // Lock-free lookup on the DirectStorage enqueue hot path.
    Binding* find(const void* file_object) noexcept {
        if (file_object == nullptr) {
            return nullptr;
        }
        const std::size_t n = count_.load(std::memory_order_acquire);
        for (std::size_t i = 0; i < n && i < kCapacity; ++i) {
            if (entries_[i].file_object.load(std::memory_order_acquire) == file_object) {
                return &entries_[i];
            }
        }
        return nullptr;
    }

    std::size_t size() const noexcept { return count_.load(std::memory_order_acquire); }

    Binding& at(std::size_t index) noexcept { return entries_[index]; }
    const Binding& at(std::size_t index) const noexcept { return entries_[index]; }

    bool any_swapped() const noexcept {
        const std::size_t n = count_.load(std::memory_order_acquire);
        for (std::size_t i = 0; i < n && i < kCapacity; ++i) {
            if (entries_[i].swapped.load(std::memory_order_acquire)) {
                return true;
            }
        }
        return false;
    }

    bool any_unswapped() const noexcept {
        const std::size_t n = count_.load(std::memory_order_acquire);
        for (std::size_t i = 0; i < n && i < kCapacity; ++i) {
            if (entries_[i].file_object.load(std::memory_order_acquire) != nullptr &&
                !entries_[i].swapped.load(std::memory_order_acquire)) {
                return true;
            }
        }
        return false;
    }

private:
    std::array<Binding, kCapacity> entries_{};
    std::atomic<std::size_t> count_{0};
    std::mutex write_mx_;
};

// Buffers .ttpf opens observed before staging finishes (including if a gate wait times out)
// so they can be replayed against finalized PoolPlans right before opening the gate.
struct EarlyPoolOpen {
    std::wstring path;
    const void* file_object = nullptr;
};

class EarlyOpenQueue {
public:
    static constexpr std::size_t kMaxEntries = 256;

    void record(std::wstring path, const void* file_object) {
        if (file_object == nullptr || path.empty()) {
            return;
        }
        std::lock_guard<std::mutex> lock(mx_);
        for (const EarlyPoolOpen& existing : items_) {
            if (existing.file_object == file_object) {
                return;
            }
        }
        if (items_.size() < kMaxEntries) {
            items_.push_back(EarlyPoolOpen{std::move(path), file_object});
        }
    }

    std::vector<EarlyPoolOpen> drain() {
        std::lock_guard<std::mutex> lock(mx_);
        std::vector<EarlyPoolOpen> out;
        out.swap(items_);
        return out;
    }

    void clear() {
        std::lock_guard<std::mutex> lock(mx_);
        items_.clear();
    }

private:
    std::mutex mx_;
    std::vector<EarlyPoolOpen> items_;
};

// Half-open range overlap test [a_begin, a_begin + a_len) vs [b_begin, b_begin + b_len).
inline bool ranges_overlap(std::uintptr_t a_begin, std::size_t a_len,
                           std::uintptr_t b_begin, std::size_t b_len) noexcept {
    if (a_len == 0 || b_len == 0) {
        return false;
    }
    const std::uintptr_t a_end = a_begin + a_len;
    const std::uintptr_t b_end = b_begin + b_len;
    return a_begin < b_end && b_begin < a_end;
}

// Visits [base, end) in chunks of at most `window_size` bytes with `(record_size - align)`
// overlap between consecutive windows so an `align`-aligned `record_size`-byte record
// straddling a chunk boundary is never missed. `fn(chunk_addr, chunk_len)` returns true
// to continue or false to stop early.
template <typename Fn>
inline void for_each_scan_window(std::uintptr_t base, std::uintptr_t end,
                                 std::size_t window_size, std::size_t record_size,
                                 std::size_t align, Fn&& fn) {
    if (end <= base || window_size == 0 || record_size == 0 || align == 0 ||
        window_size < record_size || (record_size % align) != 0) {
        return;
    }
    const std::size_t overlap = record_size > align ? (record_size - align) : 0u;
    const std::size_t step = window_size > overlap ? (window_size - overlap) : window_size;
    std::uintptr_t at = base;
    while (at < end) {
        const std::size_t remaining = static_cast<std::size_t>(end - at);
        const std::size_t n = remaining < window_size ? remaining : window_size;
        if (!fn(at, n)) {
            return;
        }
        if (n == remaining) {
            return;
        }
        at += step;
    }
}

}  // namespace vise_textures
