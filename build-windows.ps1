<#
.SYNOPSIS
    Builds WingVIn for Windows x86-64.
.DESCRIPTION
    Needs Rust (the version in rust-toolchain.toml, target x86_64-pc-windows-msvc), Visual Studio's C++ build tools
    with the Windows SDK, clang-cl and glslang. The program is target\x86_64-pc-windows-msvc\release\pengvin.exe;
    a release carries it as WingVIn.exe. patches\windows has the graphics driver.
.PARAMETER Native
    For this PC's processor alone, instead of any with AVX2.
#>
param([switch]$Native)
$ErrorActionPreference = "Stop"
$env:RUSTFLAGS = if ($Native) { "-C target-cpu=native" } else { "-C target-cpu=x86-64-v3" }
$env:CC_x86_64_pc_windows_msvc = "clang-cl"
$env:CXX_x86_64_pc_windows_msvc = "clang-cl"
& cargo build --release --target x86_64-pc-windows-msvc -p pengvin
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
foreach ($mod in "cheat-menu", "villain-wear", "wasted-extender", "radio-volume", "spotify-radio", "lobo-claus") {
    & cargo build --release --target x86_64-pc-windows-msvc -p $mod
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
Write-Host "Built target\x86_64-pc-windows-msvc\release\pengvin.exe"
