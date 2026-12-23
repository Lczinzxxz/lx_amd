// AMD FidelityFX Robust Contrast Adaptive Sharpening (RCAS), the sharpening
// pass of FSR 1, written out from GPUOpen-Effects/FidelityFX-FSR ffx_fsr1.h
// (FsrRcasF, with its noise removal, FSR_RCAS_DENOISE). RCAS takes the cross
// of the four neighbours and sharpens each channel by the most the
// neighbourhood allows without a value going out of [0, 1]: no ringing and
// no halo, and a lone bright or dark pixel (noise) is sharpened half as much.
// Changed: the colour is clamped at the edges of the picture, and the
// sharpness is the lobe's share as a strength from 0 to 1 (FSR's stops of
// 0 at 1) rather than a power of two. With RCAS_HDR 1 the input is linear
// scene-referred colour (the upscaler's HDR output): it is taken into
// [0, 1) by c / (1 + max(c)) for the filter and back after it, as CAS's is.
//
// Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

cbuffer cb : register(b0) {
    float strength; // the share of RCAS's most, 0 to 1
    uint2 size;     // the region sharpened
};
Texture2D in_texture : register(t0);
RWTexture2D<float4> out_texture : register(u0);

#ifndef RCAS_HDR
#define RCAS_HDR 0
#endif

// The most negative lobe, as FSR's FSR_RCAS_LIMIT: 1/4 less 1/16, so the
// filter never divides by nearly nothing.
#define RCAS_LIMIT (0.25 - (1.0 / 16.0))

#if RCAS_HDR
// Linear HDR colour into [0, 1) and back: c / (1 + max(c)), t / (1 - max(t)).
float3 load(int2 at) {
    float3 c = max(in_texture.Load(int3(clamp(at, int2(0, 0), int2(size) - 1), 0)).rgb, 0.0);
    return c / (1.0 + max(max(c.r, c.g), c.b));
}
float3 store(float3 t) {
    t = min(t, 0.999);
    return t / (1.0 - max(max(t.r, t.g), t.b));
}
#else
float3 load(int2 at) {
    return saturate(in_texture.Load(int3(clamp(at, int2(0, 0), int2(size) - 1), 0)).rgb);
}
float3 store(float3 c) {
    return c;
}
#endif

// FSR's luma times two: 0.5 red, 1 green, 0.5 blue.
float luma2(float3 c) {
    return c.b * 0.5 + (c.r * 0.5 + c.g);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    int2 at = int2(id.xy);
    //   b
    // d e f
    //   h
    float3 b = load(at + int2(0, -1));
    float3 d = load(at + int2(-1, 0));
    float3 e = load(at);
    float3 f = load(at + int2(1, 0));
    float3 h = load(at + int2(0, 1));
    // Noise: how far the middle stands off its cross against the cross's range.
    float bL = luma2(b), dL = luma2(d), eL = luma2(e), fL = luma2(f), hL = luma2(h);
    float nz = 0.25 * (bL + dL + fL + hL) - eL;
    float range = max(max(max(bL, dL), max(eL, fL)), hL) - min(min(min(bL, dL), min(eL, fL)), hL);
    nz = saturate(abs(nz) / max(range, 1e-6));
    nz = -0.5 * nz + 1.0;
    // The lobe each channel takes before it leaves [0, 1].
    float3 mn4 = min(min(b, d), min(f, h));
    float3 mx4 = max(max(b, d), max(f, h));
    float3 hit_min = min(mn4, e) / max(4.0 * mx4, 1e-6);
    float3 hit_max = (1.0 - max(mx4, e)) / min(4.0 * mn4 - 4.0, -1e-6);
    float3 lobe3 = max(-hit_min, hit_max);
    float lobe = max(-RCAS_LIMIT, min(max(max(lobe3.r, lobe3.g), lobe3.b), 0.0)) * saturate(strength) * nz;
    float3 c = saturate((lobe * (b + d + f + h) + e) / (4.0 * lobe + 1.0));
    out_texture[id.xy] = float4(store(c), in_texture.Load(int3(at, 0)).a);
}
