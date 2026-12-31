// The title draws hair as dots that change every frame, for the upscaler to blend. FSR 4 leaves them in hair that moves,
// so each is first blended with those along its strand. Takes `colour`, `surface` and `motion` from the shader around it.
const uint HAIR = 6u;
// How much of a pixel is blended in hair that stands still, which the upscaler mostly settles itself, and in hair that moves.
const float STILL = 0.5;
const float MOVING = 0.85;
const float FAST = 1.5;
// How fast the weights fall over the distance squared: across a strand, along it, and where there is no clear direction.
const float ACROSS = 0.8;
const float ALONG = 0.4;
const float AROUND = 0.7;

bool hair_near(ivec2 p, ivec2 last) {
    // Every texel is read: stopping at the first one found takes the card longer.
    bool near = false;
    for (int i = 0; i < 9; ++i) {
        ivec2 q = clamp(p + ivec2(i % 3, i / 3) - 1, ivec2(0), last);
        near = (uint(round(255.0 * texelFetch(surface, q, 0).w)) & 31u) == HAIR || near;
    }
    return near;
}

// The square root keeps one bright dot from outweighing the strand.
vec3 rooted(ivec2 p, ivec2 last) {
    vec3 c = texelFetch(colour, clamp(p, ivec2(0), last), 0).rgb;
    return all(finite(c)) ? sqrt(max(c, vec3(0.0))) : vec3(0.0);
}

vec3 strands(ivec2 p, ivec2 last, vec3 c) {
    float shade[49];
    for (int i = 0; i < 49; ++i) shade[i] = dot(rooted(p + ivec2(i % 7, i / 7) - 3, last), LUMA);
    // The way the light changes most is across the strands. The dots mostly cancel out in sums of six.
    vec3 slopes = vec3(0.0);
    for (int y = 2; y <= 4; ++y) {
        for (int x = 2; x <= 4; ++x) {
            vec2 slope = vec2(0.0);
            for (int k = -1; k <= 1; ++k) {
                for (int far = 1; far <= 2; ++far) {
                    slope.x += shade[(y + k) * 7 + x + far] - shade[(y + k) * 7 + x - far];
                    slope.y += shade[(y + far) * 7 + x + k] - shade[(y - far) * 7 + x + k];
                }
            }
            slopes += vec3(slope * slope, slope.x * slope.y);
        }
    }
    vec2 twice = vec2(slopes.x - slopes.y, 2.0 * slopes.z);
    float clear = length(twice) / max(slopes.x + slopes.y, 1e-6);
    float angle = clear > 0.0 ? 0.5 * atan(twice.y, twice.x) : 0.0;
    vec2 across = vec2(cos(angle), sin(angle)), fall = mix(vec2(AROUND), vec2(ACROSS, ALONG), clear);
    vec3 sum = vec3(0.0);
    float total = 0.0;
    for (int y = -2; y <= 2; ++y) {
        for (int x = -2; x <= 2; ++x) {
            vec2 at = vec2(dot(vec2(x, y), across), dot(vec2(x, y), vec2(-across.y, across.x)));
            float weight = exp(-dot(fall, at * at));
            sum += weight * rooted(p + ivec2(x, y), last);
            total += weight;
        }
    }
    sum /= total;
    vec2 moved = texelFetch(motion, p, 0).xy;
    // What is no number would go on into the colour, which nothing repairs after this.
    float speed = all(finite(vec3(moved, 0.0))) ? length(moved) : 0.0;
    return mix(c, sum * sum, mix(STILL, MOVING, min(speed / FAST, 1.0)));
}
