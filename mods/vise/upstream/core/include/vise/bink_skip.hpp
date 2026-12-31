#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

// Public RAD Bink 2 SDK movie handle header prefix (HBINK*).
struct BinkMovieHeader {
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t frames = 0;
    uint32_t frame_num = 0;
    uint32_t last_frame_num = 0;
    uint32_t frame_rate = 0;
    uint32_t frame_rate_div = 0;
    uint32_t read_error = 0;
    uint32_t open_flags = 0;
};
static_assert(offsetof(BinkMovieHeader, open_flags) == 0x20,
              "BinkMovieHeader::open_flags must match Bink 2 HBINK layout");

// Public RAD Bink 2 SDK plane and frame buffer descriptors.
struct BinkPlane {
    uint8_t* buffer = nullptr;
    uint32_t allocate = 0;
    uint32_t buffer_pitch = 0;
};
static_assert(sizeof(BinkPlane) == 16, "BinkPlane must be 16 bytes on x64");
static_assert(offsetof(BinkPlane, allocate) == 8);
static_assert(offsetof(BinkPlane, buffer_pitch) == 12);

struct BinkFramePlaneSet {
    BinkPlane y_plane;
    BinkPlane cr_plane;
    BinkPlane cb_plane;
    BinkPlane a_plane;
    BinkPlane h_plane;
};
static_assert(sizeof(BinkFramePlaneSet) == 80, "BinkFramePlaneSet must be 80 bytes on x64");

struct BinkFrameBuffersHeader {
    int32_t total_frames = 0;
    uint32_t ya_buffer_width = 0;
    uint32_t ya_buffer_height = 0;
    uint32_t crcb_buffer_width = 0;
    uint32_t crcb_buffer_height = 0;
    uint32_t frame_num = 0;
};
static_assert(sizeof(BinkFrameBuffersHeader) == 24, "BinkFrameBuffersHeader must be 24 bytes");
static_assert(offsetof(BinkFrameBuffersHeader, frame_num) == 20);

inline constexpr uint32_t kBinkOpenFlagWillLoop = 0x80u;
inline constexpr uint32_t kBinkIntroWidth = 3840u;
inline constexpr uint32_t kBinkIntroHeight = 2160u;
inline constexpr uint32_t kBinkIntroFrames = 450u;
inline constexpr uint8_t kBinkBroadcastBlackY = 16u;
inline constexpr uint8_t kBinkBroadcastBlackChroma = 128u;

struct BinkMovieSummary {
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t frames = 0;
    bool looping = false;
};

struct BinkPlaneFill {
    uintptr_t ptr = 0;
    size_t len = 0;
    uint8_t value = 0;
};

// Pure decision state machine for skipping pre-world startup Bink videos.
// Skips non-looping startup logos and the 4K intro movie; never skips looping
// movies (menu backgrounds) or any movie opened after the 4K intro or after
// gameplay/world entry (in-world TVs, billboards, cutscenes).
class BinkSkipPolicy {
public:
    bool should_skip(BinkMovieSummary info, bool world_entered) noexcept;
    void reset() noexcept { intro_seen_.store(false, std::memory_order_relaxed); }
    bool intro_seen() const noexcept { return intro_seen_.load(std::memory_order_relaxed); }

private:
    std::atomic<bool> intro_seen_{false};
};

// Validates a BINKFRAMEBUFFERS structure against `movie` and populates `out`
// with safe CPU plane fills (neutral limited-range broadcast black: Y=16,
// Cr=128, Cb=128). Fails closed (returns false and clears `out`) on any
// invalid pointer, dimension, pitch, or buffer size.
bool extract_bink_plane_fills(const BinkMovieHeader* movie, const uint8_t* frame_buffers,
                              std::vector<BinkPlaneFill>& out) noexcept;

// Returns true if any known runner Bink-skip environment variable is active
// (`LARP_SKIP_BINK`, `LARP_SKIP_INTRO`, `VICTORY_SKIP_BINK`).
using EnvLookupFn = bool (*)(void* user, const char* name, std::string& value_out);
bool has_runner_bink_skip_env(EnvLookupFn lookup, void* user, std::string* matched_var = nullptr);

// Returns true if `code` starts with a common x64 inline detour/trampoline
// (relative jump, RIP-relative indirect jump, movabs+jmp, or push+ret).
bool is_hooked_prologue(const uint8_t* code, size_t len) noexcept;

enum class BinkSkipInstallStatus : uint8_t {
    installed,
    yielded_runner_env,
    yielded_iat_redirected,
    yielded_inline_hooked,
    unavailable,
};

struct BinkSkipInstallReport {
    BinkSkipInstallStatus status = BinkSkipInstallStatus::unavailable;
    size_t hooked_exports = 0;
    std::string detail;
};

// RAII controller for VISE's opt-in Bink intro video skipper.
// Inspects the target game image's PE Import Address Table for Bink2 imports,
// yields automatically if a runner or another mod already intercepts Bink,
// and restores its own IAT slots cleanly on teardown.
class BinkSkipGuard {
public:
    using LogFn = void (*)(void* user, const char* msg) noexcept;

    BinkSkipGuard() = default;
    ~BinkSkipGuard() noexcept { uninstall(); }

    BinkSkipGuard(const BinkSkipGuard&) = delete;
    BinkSkipGuard& operator=(const BinkSkipGuard&) = delete;

    BinkSkipInstallReport install(uint64_t image_base, uint32_t image_size,
                                  LogFn log_fn = nullptr, void* log_user = nullptr);
    void uninstall() noexcept;
    bool active() const noexcept { return active_; }

private:
    bool active_ = false;
};

// Latches world/gameplay entry so all subsequent Bink playback (in-world TVs,
// billboards, cutscenes) passes straight through untouched.
void bink_skip_notify_world_entered() noexcept;
bool bink_skip_world_entered() noexcept;

} // namespace vise::core
