#version 460
layout(location = 0) in vec4 v0;
layout(location = 0) out vec4 c0;
layout(location = 1) out vec4 c1;
layout(location = 2) out vec4 c2;
layout(location = 3) out vec4 c3;
layout(constant_id = 0) const float SHIFT = 0.0;
void main() { c0 = v0 + SHIFT; c1 = v0 * SHIFT; c2 = v0; c3 = v0.wzyx; }
