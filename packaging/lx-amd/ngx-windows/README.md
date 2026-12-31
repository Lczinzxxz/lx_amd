# NVIDIA NGX no Windows

O LX AMD carrega o adaptador separado em `deps/lx-ngx/lx-ngx.dll`. Ele usa a API C pública do SDK da NVIDIA. O renderizador Vulkan fornece as imagens de cor, profundidade e movimento pela integração NGX do PengVIn.

Compile `bridge.cpp` e `bridge.def` no Windows x64 com o SDK DLSS `v310.9.16` e os headers Vulkan. Use CMake com `-DNVIDIA_DLSS_SDK=<pasta do SDK>`. Passe ao empacotador uma pasta com `lx-ngx.dll`, `nvngx_dlss.dll`, `nvngx_dlssd.dll` e a licença original do SDK como `NVIDIA-DLSS-LICENSE.txt`.

O launcher confere a versão da interface do adaptador e o SHA-256 das bibliotecas de Super Resolução e Ray Reconstruction. O driver NVIDIA precisa oferecer os recursos na GeForce selecionada. [NVIDIA DLSS SDK](https://github.com/NVIDIA/DLSS/tree/v310.9.16)
