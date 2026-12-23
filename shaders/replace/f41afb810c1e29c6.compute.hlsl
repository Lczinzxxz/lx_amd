// SPDX-License-Identifier: GPL-3.0-or-later
// Water material bins adapted from Leila v2.2.0, water-direct.hlsl.
// LX uses table-relative descriptor slots and raw counter UAVs.
#include "view_heap_layout.hlsli"

cbuffer Arguments : register(b0) {
    uint4 args[3];
};

ByteAddressBuffer tableSlots : register(t252, space1);
ByteAddressBuffer rawShifts : register(t253, space1);

uint tableWord(uint entry) {
    return tableSlots.Load(((args[1].y + entry * 32u) >> 5) * 4u);
}

bool missingSlot(uint slot) { return slot == TITLE_LIMIT || slot >= NULL_SLOT; }

[numthreads(8, 4, 1)]
void main(uint3 group : SV_GroupID, uint3 lane : SV_GroupThreadID) {
    uint dimensions = tableWord(8u);
    bool inHeap = (dimensions & 0x80000000u) != 0u;
    uint dimensionsSlot = inHeap ? HEAP_VIEW_SLOT : dimensions;
    if (missingSlot(dimensionsSlot)) return;

    ByteAddressBuffer dimensionsView = ResourceDescriptorHeap[dimensionsSlot];
    uint dimensionsOffset = inHeap ? (dimensions & 0x0fffffffu) << 4 : 0u;
    uint2 size = uint2(asfloat(dimensionsView.Load2(min(dimensionsOffset, 0x7fffffc0u))));
    float referenceWidth = asfloat(dimensionsView.Load(min(dimensionsOffset + 16u, 0x7fffffc0u)));
    uint scale = float(size.x) < referenceWidth ? 1u : 2u;
    uint dispatchIndex = group.x + args[2].z;
    uint groupsPerTile = 2u * scale * scale;
    uint part = dispatchIndex % groupsPerTile;

    uint tilesSlot = tableWord(1u);
    uint materialsSlot = tableWord(3u);
    if (missingSlot(tilesSlot) || missingSlot(materialsSlot)) return;
    Buffer<uint> tiles = ResourceDescriptorHeap[tilesSlot];
    Texture2D<uint> materials = ResourceDescriptorHeap[materialsSlot];
    uint tile = tiles[min(dispatchIndex / groupsPerTile, 0x07ffffffu)];
    uint2 pixel = uint2(tile & 0xffffu, tile >> 16) +
        uint2((part % scale) * 8u, (part / scale) * 4u) + lane.xy;
    if (any(pixel >= size)) return;

    uint material = materials.Load(int3(pixel, 0));
    if (material == 0xffffu) return;
    bool second = (material & 0x8000u) != 0u;
    uint bin = second ? material & 0x3fffu : material;
    if (bin >= 8194u) return;

    uint countsSlot = tableWord(second ? 4u : 6u);
    uint startsSlot = tableWord(second ? 0u : 2u);
    uint positionsSlot = tableWord(second ? 7u : 5u);
    if (missingSlot(countsSlot) || missingSlot(startsSlot) || missingSlot(positionsSlot)) return;

    // Different materials in one wave can select different heaps.
    RWByteAddressBuffer counts = ResourceDescriptorHeap[NonUniformResourceIndex(countsSlot)];
    Buffer<uint> starts = ResourceDescriptorHeap[NonUniformResourceIndex(startsSlot)];
    RWBuffer<uint> positions = ResourceDescriptorHeap[NonUniformResourceIndex(positionsSlot)];
    uint shift = rawShifts.Load(countsSlot * 4u);
    uint previous;
    counts.InterlockedAdd(bin * 4u + shift, 1u, previous);
    positions[min(starts[bin] + previous, 0x07ffffffu)] = (pixel.y << 16) | pixel.x;
}

