#pragma once
#include <pengvin_mod.h>
#include <imgui.h>
#include <algorithm>
#include <vector>

class OverlayMesh {
public:
    bool draw(const pengvin_overlay_t& surface, const ImDrawData& data)
    {
        if (!data.Valid || !surface.draw_mesh || !surface.push_clip || !surface.pop_clip)
            return false;
        const auto origin = data.DisplayPos;
        const auto scale = data.FramebufferScale;
        for (const auto* list : data.CmdLists) {
            vertices.clear();
            for (const auto& v : list->VtxBuffer) {
                vertices.push_back({
                    (v.pos.x - origin.x) * scale.x, (v.pos.y - origin.y) * scale.y, v.uv.x, v.uv.y,
                    channel(v.col, IM_COL32_R_SHIFT), channel(v.col, IM_COL32_G_SHIFT),
                    channel(v.col, IM_COL32_B_SHIFT), channel(v.col, IM_COL32_A_SHIFT)});
            }
            for (const auto& cmd : list->CmdBuffer) {
                if (cmd.UserCallback) {
                    if (cmd.UserCallback != ImDrawCallback_ResetRenderState)
                        cmd.UserCallback(list, &cmd);
                    continue;
                }
                const float x = std::max(0.f, (cmd.ClipRect.x - origin.x) * scale.x);
                const float y = std::max(0.f, (cmd.ClipRect.y - origin.y) * scale.y);
                const float right = std::min(surface.width, (cmd.ClipRect.z - origin.x) * scale.x);
                const float bottom = std::min(surface.height, (cmd.ClipRect.w - origin.y) * scale.y);
                if (right <= x || bottom <= y || cmd.ElemCount == 0)
                    continue;
                indices.resize(cmd.ElemCount);
                for (unsigned i = 0; i < cmd.ElemCount; ++i)
                    indices[i] = cmd.VtxOffset + list->IdxBuffer[cmd.IdxOffset + i];
                surface.push_clip(surface.ctx, x, y, right - x, bottom - y);
                surface.draw_mesh(surface.ctx, static_cast<uint32_t>(cmd.GetTexID()),
                                  vertices.data(), vertices.size(), indices.data(), indices.size());
                surface.pop_clip(surface.ctx);
            }
        }
        return true;
    }
private:
    static float channel(ImU32 value, int shift) { return ((value >> shift) & 255u) / 255.f; }
    std::vector<pengvin_mesh_vertex_t> vertices;
    std::vector<uint32_t> indices;
};
