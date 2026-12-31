#pragma once

// Whether files below a folder may have changed, so that nobody has to look at each of them several times a second.
// VISE looks up every module that a script requires on every poll of the scripts folder: 4 to 10 ms on the game's
// thread, four times a second, with many mods.

#include <filesystem>
#include <memory>

namespace vise::port {

class TreeWatch {
public:
    // After a change the callers look for this long: they want a file to be the same twice and older than two seconds.
    static constexpr double settle_seconds = 3.0;
    // They also look every so often without one: Windows does not tell of changes behind a link.
    static constexpr double backstop_seconds = 10.0;
    static constexpr double backstop_look_seconds = 0.6;

    TreeWatch();
    ~TreeWatch();
    TreeWatch(TreeWatch&&) noexcept;
    TreeWatch& operator=(TreeWatch&&) noexcept;

    // Whether to look now; `seconds` since the last call. Always, when the folder cannot be watched. Files in the
    // folder's own `.data` (what scripts save) do not count.
    bool due(const std::filesystem::path& folder, double seconds);

private:
    struct State;
    std::unique_ptr<State> state_;
};

} // namespace vise::port
