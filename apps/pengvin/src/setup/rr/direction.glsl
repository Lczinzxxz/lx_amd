vec3 direction(vec2 octahedral) {
    vec2 xy = octahedral * 2.0 - 1.0;
    vec3 n = vec3(xy, 1.0 - abs(xy.x) - abs(xy.y));
    n.xy += mix(vec2(1.0), vec2(-1.0), greaterThanEqual(xy, vec2(0.0))) * max(-n.z, 0.0);
    return normalize(n);
}
