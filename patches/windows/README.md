# The graphics driver of the Windows build

`mesa.patch` goes on Mesa 26.3.3 (tag `mesa-26.3.3`). It holds PengVIn's own Mesa changes (`../mesa.patch`) and the
memory and submission layer (winsys) that runs RADV on AMD's Windows kernel driver: Mesa merge request 47299,
carried on and tuned here. Mesa and these changes are under the MIT licence.

Build with clang-cl and lld-link (Meson, Ninja, flex, bison, Python with Mako, PyYAML and packaging):

```sh
meson setup build -Dradv-build-id=<40 hex digits of your own> --buildtype release -Db_ndebug=true \
  -Dvulkan-drivers=amd -Dgallium-drivers= -Dplatforms=windows -Dllvm=disabled -Dgles1=disabled -Dgles2=disabled \
  -Dopengl=false -Degl=disabled -Dvideo-codecs= -Dvulkan-layers= -Dtools= -Dspirv-tools=disabled \
  -Dc_args=-march=x86-64-v3 -Dcpp_args=-march=x86-64-v3 -Db_vscrt=md
ninja -C build
```

Give every change of the driver a build id of its own: two drivers with one id share stored shaders, and that can
stop the card. The result, `vulkan_radeon.dll`, goes to `deps/mesa-inst` beside `WingVIn.exe` as the release has it.
Without it the program uses the driver AMD's own package installed.
