#version 460
layout(push_constant) uniform Push { vec4 a[16]; uint own; };
layout(location = 0) out vec4 v0;
layout(constant_id = 0) const float SHIFT = 0.0;
void main() {
    // A triangle of a few pixels.
    vec2 at = vec2(gl_VertexIndex & 1, gl_VertexIndex >> 1) * 0.03 + vec2(float(own & 31) / 16.0 - 1.0, SHIFT);
    v0 = a[own & 15];
    gl_Position = vec4(at, 0.5, 1.0);
}
