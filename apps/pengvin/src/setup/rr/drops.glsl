// Drops on glass. Each faces its own way, so its ray can end in the bright sky where those of the glass around it do not.
// The title blends such a ray with its neighbours. As it is, it is a white spot, another one in every frame.
#include "direction.glsl"
layout(binding = 12) uniform utexture2D surfaces;

// By how much a drop is turned away from the glass around it, from none of its own ray left out to all.
const vec2 TURNED = vec2(0.03, 0.10);
const int BESIDE = 2;

vec3 facingOf(uint surface) { return direction(vec2(surface & 4095u, surface >> 12 & 4095u) / 4095.0); }

// Glass that is flat or evenly bent faces the way the glass around it does on average, and stays the mirror it is.
vec3 calmed(ivec2 p, vec3 own, float scale) {
    ivec2 size = textureSize(rays, 0);
    uvec2 surface = texelFetch(surfaces, p, 0).xy;
    vec3 facing = facingOf(surface.x);
    float near = uintBitsToFloat(surface.y);
    // Most glass has no drop: its nearest pixels tell.
    uvec2 beside[4];
    [[unroll]] for (int i = 0; i < 4; ++i) beside[i] = texelFetch(surfaces, clamp(p + ivec2(i & 1, i >> 1) * 2 - 1, ivec2(0), size - 1), 0).xy;
    float apart = 0.0;
    [[unroll]] for (int i = 0; i < 4; ++i) apart = max(apart, distance(facingOf(beside[i].x), facing));
    if (apart < TURNED.x * 0.5) return own;
    vec3 around = vec3(0.0);
    vec4 sum = vec4(0.0);
    for (int y = -BESIDE; y <= BESIDE; ++y)
        for (int x = -BESIDE; x <= BESIDE; ++x) {
            ivec2 q = p + ivec2(x, y);
            if (!inside(q, size)) continue;
            uvec2 there = texelFetch(surfaces, q, 0).xy;
            uint ray = texelFetch(rays, q, 0).x;
            // Another pane, or none.
            if ((there.x & 0xffffffu) == 0u || abs(uintBitsToFloat(there.y) - near) > 0.02 * near) continue;
            around += facingOf(there.x);
            if (ray == NONE || (ray & UNTRACED) != 0u) continue;
            vec3 color = texelFetch(light, q, 0).rgb;
            if (any(isnan(color)) || any(isinf(color))) continue;
            color = max(color, vec3(0.0));
            sum += vec4(color, 1.0) / (1.0 + scale * dot(color, LUMA));
        }
    if (sum.a <= 0.0) return own;
    float turned = distance(normalize(around), facing);
    return mix(own, sum.rgb / sum.a, smoothstep(TURNED.x, TURNED.y, turned));
}
