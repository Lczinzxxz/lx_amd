#pragma once
#include "preview_cache.hpp"
#include <d3d11.h>
#include <wrl/client.h>
#include <imgui.h>

namespace vise_menu::art {
// Only one picture is submitted per frame. Keep the last GPU view alive
// through ImGui::Render, and drop it together with its D3D11 device.
class PreviewD3D11 {
    PreviewCache cache_;
    Microsoft::WRL::ComPtr<ID3D11ShaderResourceView> view_;
    std::uint64_t shown_ = 0;
public:
    void reset() { view_.Reset(); shown_ = 0; }
    bool draw(ID3D11Device* device, ImDrawList* dl, Picture p, float x, float y, float w, float h) {
        if (!device || !dl || !p.key) return false;
        if (!view_ || shown_ != p.key) {
            const auto frame = cache_.get(p);
            if (!frame) return false;
            D3D11_TEXTURE2D_DESC desc{};
            desc.Width = Frame::width;
            desc.Height = Frame::height;
            desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
            desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
            desc.Usage = D3D11_USAGE_IMMUTABLE;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            D3D11_SUBRESOURCE_DATA data{};
            data.pSysMem = frame->rgba.data();
            data.SysMemPitch = Frame::width * 4;
            Microsoft::WRL::ComPtr<ID3D11Texture2D> texture;
            Microsoft::WRL::ComPtr<ID3D11ShaderResourceView> next;
            if (FAILED(device->CreateTexture2D(&desc, &data, &texture)) ||
                FAILED(device->CreateShaderResourceView(texture.Get(), nullptr, &next))) return false;
            view_ = std::move(next);
            shown_ = p.key;
        }
        dl->AddImage(reinterpret_cast<ImTextureID>(view_.Get()), ImVec2(x,y), ImVec2(x+w,y+h));
        return true;
    }
};
} // namespace vise_menu::art
