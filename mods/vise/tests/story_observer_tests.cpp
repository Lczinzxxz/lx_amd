#include "story_observer.hpp"

#include <cstring>

namespace {

const char* check_dedups_rejected_non_story_within_frame() noexcept
{
    vise::port::StoryObserverFilter f{};
    if (f.is_non_story(0x1000u, 10u))
        return "unseen thread marked non-story";
    f.note_non_story(0x1000u, 10u);
    if (!f.is_non_story(0x1000u, 10u))
        return "confirmed non-story thread not skipped on repeat visit";
    if (f.is_non_story(0x2000u, 10u))
        return "distinct thread wrongly skipped";
    f.note_non_story(0x2000u, 10u);
    if (!f.is_non_story(0x2000u, 10u))
        return "second confirmed non-story thread not skipped";
    if (!f.is_non_story(0u, 10u))
        return "null thread not rejected";
    return nullptr;
}

const char* check_story_thread_never_throttled() noexcept
{
    vise::port::StoryObserverFilter f{};
    constexpr uintptr_t kStoryThread = 0x5000u;
    constexpr uintptr_t kOtherThread = 0x1000u;

    // Non-story thread gets rejected and cached; story thread returns false from tick_probe()
    // and is never passed to note_non_story(), so every same-frame visit is still probed
    // (required for Op::jump busy-pulse polling even when frame does not advance).
    f.note_non_story(kOtherThread, 10u);
    for (int i = 0; i < 8; ++i) {
        if (f.is_non_story(kStoryThread, 10u))
            return "story thread was throttled within the same frame";
    }
    if (!f.is_non_story(kOtherThread, 10u))
        return "non-story thread was evicted while polling story thread";
    return nullptr;
}

const char* check_early_return_reprobed_same_frame() noexcept
{
    vise::port::StoryObserverFilter f{};
    // First visit returns early (e.g. vm_state != 1) without calling note_non_story().
    if (f.is_non_story(0x3000u, 20u))
        return "initial visit skipped";
    // Second visit in the same frame must still be probed.
    if (f.is_non_story(0x3000u, 20u))
        return "non-rejected thread skipped on second visit in same frame";
    return nullptr;
}

const char* check_resets_on_new_frame() noexcept
{
    vise::port::StoryObserverFilter f{};
    f.note_non_story(0x1000u, 10u);
    if (!f.is_non_story(0x1000u, 10u))
        return "repeat in same frame not skipped";
    if (f.is_non_story(0x1000u, 11u))
        return "visit in next frame was skipped";
    f.note_non_story(0x1000u, 11u);
    if (!f.is_non_story(0x1000u, 11u))
        return "repeat in next frame not skipped";
    return nullptr;
}

const char* check_reset_clears_same_frame() noexcept
{
    vise::port::StoryObserverFilter f{};
    f.note_non_story(0x1000u, 42u);
    if (!f.is_non_story(0x1000u, 42u))
        return "recorded thread not skipped before reset";
    f.reset();
    if (f.is_non_story(0x1000u, 42u))
        return "visit after explicit reset in same frame was skipped";
    return nullptr;
}

const char* check_overflow_still_probes() noexcept
{
    vise::port::StoryObserverFilter f{};
    for (std::size_t i = 1u; i <= vise::port::StoryObserverFilter::kCapacity; ++i) {
        const uintptr_t t = i * 0x100u;
        if (f.is_non_story(t, 7u))
            return "unique thread within capacity was skipped";
        f.note_non_story(t, 7u);
    }
    if (!f.is_non_story(0x100u, 7u))
        return "recorded thread after capacity fill was not skipped";
    // Threads beyond kCapacity are uncached and continue to be probed safely.
    f.note_non_story(0x99900u, 7u);
    if (f.is_non_story(0x99900u, 7u))
        return "overflow thread was skipped instead of probed";
    return nullptr;
}

} // namespace

extern "C" const char* vise_story_observer_test(const char* name) noexcept
{
    if (!name)
        return "null test name";
    if (std::strcmp(name, "dedups_rejected_non_story_within_frame") == 0)
        return check_dedups_rejected_non_story_within_frame();
    if (std::strcmp(name, "story_thread_never_throttled") == 0)
        return check_story_thread_never_throttled();
    if (std::strcmp(name, "early_return_reprobed_same_frame") == 0)
        return check_early_return_reprobed_same_frame();
    if (std::strcmp(name, "resets_on_new_frame") == 0)
        return check_resets_on_new_frame();
    if (std::strcmp(name, "reset_clears_same_frame") == 0)
        return check_reset_clears_same_frame();
    if (std::strcmp(name, "overflow_still_probes") == 0)
        return check_overflow_still_probes();
    return "unknown test name";
}
