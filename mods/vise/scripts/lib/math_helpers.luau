-- VISE Shared Math Helper Module (`scripts/lib/math_helpers.luau`)
-- Pure-Luau math and 3D vector utilities loadable via `local Math = require("math_helpers")`.
-- Safe to require during script init, tick handlers, or UI callbacks (zero native calls).

local MathHelpers = {}

-- Clamps `v` into the inclusive range [lo, hi].
function MathHelpers.clamp(v: number, lo: number, hi: number): number
    if v < lo then
        return lo
    end
    if v > hi then
        return hi
    end
    return v
end

-- Linearly interpolates between `a` and `b` by factor `t`.
function MathHelpers.lerp(a: number, b: number, t: number): number
    return a + (b - a) * t
end

-- Computes normalized interpolation factor for `v` between `a` and `b` (0 when a == b).
function MathHelpers.inv_lerp(a: number, b: number, v: number): number
    local span = b - a
    if span == 0 then
        return 0
    end
    return (v - a) / span
end

-- Remaps `v` from [in_lo, in_hi] to [out_lo, out_hi] (optionally clamped).
function MathHelpers.remap(
    v: number,
    in_lo: number,
    in_hi: number,
    out_lo: number,
    out_hi: number,
    clamp_output: boolean?
): number
    local t = MathHelpers.inv_lerp(in_lo, in_hi, v)
    if clamp_output == true then
        t = MathHelpers.clamp(t, 0, 1)
    end
    return MathHelpers.lerp(out_lo, out_hi, t)
end

-- Hermite smoothstep interpolation across [edge0, edge1].
function MathHelpers.smoothstep(edge0: number, edge1: number, x: number): number
    local t = MathHelpers.clamp(MathHelpers.inv_lerp(edge0, edge1, x), 0, 1)
    return t * t * (3 - 2 * t)
end

-- Converts degrees to radians.
function MathHelpers.deg_to_rad(deg: number): number
    return deg * (math.pi / 180)
end

-- Converts radians to degrees.
function MathHelpers.rad_to_deg(rad: number): number
    return rad * (180 / math.pi)
end

-- Rounds `v` to the nearest integer (half away from zero).
function MathHelpers.round(v: number): number
    -- Compare the fraction instead of adding 0.5: v + 0.5 can itself round (0.49999999999999994
    -- becomes 1.0, and past 2^52 odd integers move to the next even one).
    if v >= 0 then
        local whole = math.floor(v)
        return if v - whole >= 0.5 then whole + 1 else whole
    end
    local whole = math.ceil(v)
    return if whole - v >= 0.5 then whole - 1 else whole
end

-- Squared Euclidean distance between two 3D points.
function MathHelpers.vec3_dist_sq(
    ax: number,
    ay: number,
    az: number,
    bx: number,
    by: number,
    bz: number
): number
    local dx = bx - ax
    local dy = by - ay
    local dz = bz - az
    return dx * dx + dy * dy + dz * dz
end

-- Euclidean distance between two 3D points.
function MathHelpers.vec3_dist(
    ax: number,
    ay: number,
    az: number,
    bx: number,
    by: number,
    bz: number
): number
    return math.sqrt(MathHelpers.vec3_dist_sq(ax, ay, az, bx, by, bz))
end

-- Linearly interpolates between two 3D vectors.
function MathHelpers.vec3_lerp(
    ax: number,
    ay: number,
    az: number,
    bx: number,
    by: number,
    bz: number,
    t: number
): (number, number, number)
    return MathHelpers.lerp(ax, bx, t), MathHelpers.lerp(ay, by, t), MathHelpers.lerp(az, bz, t)
end

-- Dot product of two 3D vectors.
function MathHelpers.vec3_dot(
    ax: number,
    ay: number,
    az: number,
    bx: number,
    by: number,
    bz: number
): number
    return ax * bx + ay * by + az * bz
end

-- Length of a 3D vector.
function MathHelpers.vec3_len(x: number, y: number, z: number): number
    return math.sqrt(x * x + y * y + z * z)
end

-- Normalizes a 3D vector; returns (0, 0, 0) for zero-length inputs.
function MathHelpers.vec3_normalize(x: number, y: number, z: number): (number, number, number)
    local len = MathHelpers.vec3_len(x, y, z)
    if len <= 1e-12 then
        return 0, 0, 0
    end
    return x / len, y / len, z / len
end

return MathHelpers
