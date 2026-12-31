#pragma once

// PengVIn port: gradient rectangles on a host whose overlay has no rect_gradient (pengvin_overlay_t is
// size-gated; rect_gradient came later). The gradient is drawn as solid bands whose inner edges sit on
// whole pixels, so neighbouring bands share an edge exactly: no overlap (which would double-blend a
// translucent colour) and no gap.

#include <algorithm>
#include <cmath>

namespace vise::port {

struct GradientBand {
    float start = 0.0f; // along the gradient axis
    float end = 0.0f;
    float t = 0.0f;     // 0 at the first colour, 1 at the second, for the band's middle
};

// Fills `out` (capacity `max_bands`, at least 2) and returns the band count. Outer edges are `start` and
// `start + extent` exactly; inner edges are rounded to whole pixels; empty bands are dropped.
inline int gradient_bands(float start, float extent, GradientBand* out, int max_bands) noexcept
{
    if (!out || max_bands < 2 || !(extent > 0.0f))
        return 0;
    const int steps = std::clamp(static_cast<int>(std::ceil(extent / 4.0f)), 2, std::min(32, max_bands));
    const float end = start + extent;
    int n = 0;
    float prev = start;
    for (int i = 1; i <= steps; ++i) {
        float edge = (i == steps) ? end
                                  : std::round(start + extent * static_cast<float>(i) / static_cast<float>(steps));
        edge = std::clamp(edge, prev, end);
        if (edge > prev) {
            out[n].start = prev;
            out[n].end = edge;
            out[n].t = std::clamp(((prev + edge) * 0.5f - start) / extent, 0.0f, 1.0f);
            ++n;
        }
        prev = edge;
    }
    return n;
}

} // namespace vise::port
