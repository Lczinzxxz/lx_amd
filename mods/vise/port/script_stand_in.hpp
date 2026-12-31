// Which of the title's scripts VISE's work runs in. The loader elects one that runs steadily, but not whether the title
// finds it: with one it does not find, natives that ask for the current script (BLIP_ADD_FOR_COORDS) read through null,
// for as long as the election stands. Another script that is found then stands in for it.
#pragma once
#include <algorithm>
#include <cstdint>
#include <vector>

namespace vise::port {
class ScriptStandIn {
public:
    static constexpr uint32_t kLookFrames = 30u; // counted before one is chosen
    static constexpr uint32_t kLostFrames = 90u; // not seen for this long: it ended

    enum class Turn { run, wait, elsewhere };

    /// The elected script's turn. `wait`: nothing stands in yet; `elsewhere`: the work is done in the stand-in.
    Turn elected(uint32_t frame, bool found)
    {
        if (chosen_ != 0u) {
            if (frame - last_seen_ < kLostFrames)
                return Turn::elsewhere;
            chosen_ = 0u;
            looking_ = false;
        }
        if (found) {
            looking_ = false;
            return Turn::run;
        }
        if (!looking_)
            look_from(frame);
        return Turn::wait;
    }

    /// Any script's turn, by its number, the elected one's too. True: do the work of this frame here. `found` is asked only when needed.
    template <typename Found>
    bool any(uint32_t frame, uintptr_t script, Found&& found)
    {
        if (chosen_ != 0u) {
            // One that the title does not find any more counts as ended.
            if (script != chosen_ || ran_ == frame || !found())
                return false;
            last_seen_ = ran_ = frame;
            return true;
        }
        if (!looking_ || script == 0u || !found())
            return false;
        const auto it = std::find_if(seen_.begin(), seen_.end(), [=](const Seen& s) { return s.script == script; });
        if (it == seen_.end()) {
            seen_.push_back({script, 1u, frame});
        } else if (it->frame != frame) {
            ++it->frames;
            it->frame = frame;
        }
        if (frame - since_ < kLookFrames)
            return false;
        // The steadiest, and of equal ones the first seen. It starts with its next turn.
        const auto best = std::max_element(seen_.begin(), seen_.end(),
                                           [](const Seen& a, const Seen& b) { return a.frames < b.frames; });
        chosen_ = best->script;
        last_seen_ = frame;
        ran_ = frame;
        looking_ = false;
        return false;
    }

    /// While true, the loader must go on calling for each script of the frame.
    bool active() const noexcept { return looking_ || chosen_ != 0u; }
    uintptr_t chosen() const noexcept { return chosen_; }

private:
    struct Seen {
        uintptr_t script;
        uint32_t frames;
        uint32_t frame;
    };

    void look_from(uint32_t frame)
    {
        looking_ = true;
        since_ = frame;
        seen_.clear();
    }

    std::vector<Seen> seen_;
    uintptr_t chosen_ = 0u;
    uint32_t since_ = 0u;
    uint32_t last_seen_ = 0u;
    uint32_t ran_ = 0u;
    bool looking_ = false;
};
}
