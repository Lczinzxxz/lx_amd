#version 460
layout(push_constant) uniform Push { float z; float step; };
void main() {
    // One triangle over the whole picture for each instance, each a little farther or nearer.
    gl_Position = vec4(vec2(gl_VertexIndex & 1, gl_VertexIndex >> 1) * 4.0 - 1.0, z + step * float(gl_InstanceIndex), 1.0);
}
