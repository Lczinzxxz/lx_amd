// A ray as a query may be given it. One whose origin or direction is no number, infinite or past 1e10, or
// whose direction goes nowhere, divides by zero or by infinity at every box and can send a card through a whole
// structure: it becomes one of no length, which meets nothing. (The translator's own queries are not traced
// for such a ray: `crates/larp-shader/src/emit/rayquery.rs`.) A t min below +0 (a negative or -0 one, read from
// the title's records in several programs) is undefined for a query: it becomes +0. A ray whose t min is past its
// t max, or either no number, meets nothing either, and becomes one of no length too.
#ifndef RAY_SAFE_HLSLI
#define RAY_SAFE_HLSLI
RayDesc ray_safe(RayDesc ray)
{
    const bool there = all(abs(ray.Origin) < 1e10f) && !any(isnan(ray.Origin));
    const bool goes = all(abs(ray.Direction) < 1e10f) && !any(isnan(ray.Direction)) && any(abs(ray.Direction) > 1e-20f);
    if (!(ray.TMin > 0.0f) && !isnan(ray.TMin))
    {
        ray.TMin = 0.0f;
    }
    const bool spans = ray.TMin <= ray.TMax;
    if (!(there && goes && spans))
    {
        ray.Origin = float3(0.0f, 0.0f, 0.0f);
        ray.TMin = 0.0f;
        ray.Direction = float3(0.0f, 0.0f, 1.0f);
        ray.TMax = 0.0f;
    }
    return ray;
}
#endif
