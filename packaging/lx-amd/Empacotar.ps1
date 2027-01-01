# SPDX-License-Identifier: GPL-3.0-or-later
param(
    [Parameter(Mandatory)][string]$Launcher,
    [Parameter(Mandatory)][string]$Runtime,
    [Parameter(Mandatory)][string]$LXMenu,
    [Parameter(Mandatory)][string]$Vise,
    [Parameter(Mandatory)][string]$Output,
    [string]$NgxRuntime,
    [string]$DxrIntelRuntime,
    [Parameter(Mandatory)][string]$DxrRuntime
)
$ErrorActionPreference = 'Stop'
$source = Split-Path (Split-Path $PSScriptRoot)
$version = (Get-Content -LiteralPath (Join-Path $source 'packaging/lx-amd-version.txt') -Raw).Trim()
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Versão do LX AMD inválida.' }
$compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (!(Test-Path -LiteralPath $compiler)) { throw 'O compilador do .NET Framework 4.x é necessário.' }
$outputPath = [IO.Path]::GetFullPath($Output)
$outputDir = Split-Path $outputPath
New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
$work = Join-Path $outputDir ('.empacotar-' + [guid]::NewGuid().ToString('N'))
$payload = Join-Path $work 'runtime'
New-Item -ItemType Directory -Path (Join-Path $payload 'deps') -Force | Out-Null
$env:TEMP = $work
$env:TMP = $work

$files = @('SDL3.dll','msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll',
    'LICENSE.txt','CREDITS.txt','KEYBINDS.txt')
foreach ($file in $files) {
    Copy-Item -LiteralPath (Join-Path $Runtime $file) -Destination $payload
}
foreach ($component in @('fsr4','mesa-inst','rr','xefg','xess')) {
    Copy-Item -LiteralPath (Join-Path $Runtime ('deps/' + $component)) -Destination (Join-Path $payload 'deps') -Recurse
}
if ($DxrIntelRuntime) {
    $xefg = Join-Path $payload 'deps/xefg'
    Copy-Item -LiteralPath (Join-Path $DxrIntelRuntime 'libxell.dll') -Destination $xefg
    Copy-Item -LiteralPath (Join-Path $DxrIntelRuntime 'LICENSE.txt') -Destination (Join-Path $xefg 'Intel-XeSS-DX12-LICENSE.txt')
}
if ($NgxRuntime) {
    $ngx = Join-Path $payload 'deps/lx-ngx'
    [void][IO.Directory]::CreateDirectory($ngx)
    foreach ($file in @('lx-ngx.dll', 'nvngx_dlss.dll', 'nvngx_dlssd.dll', 'NVIDIA-DLSS-LICENSE.txt')) {
        Copy-Item -LiteralPath (Join-Path $NgxRuntime $file) -Destination $ngx
    }
    if (Test-Path -LiteralPath (Join-Path $NgxRuntime 'NVIDIA-STREAMLINE-LICENSE.txt') -PathType Leaf) {
        foreach ($file in @('sl.interposer.dll', 'sl.common.dll', 'sl.dlss.dll', 'sl.dlss_g.dll', 'sl.reflex.dll',
            'sl.pcl.dll', 'nvngx_dlssg.dll', 'NVIDIA-STREAMLINE-LICENSE.txt', 'NVIDIA-STREAMLINE-THIRD-PARTY.md')) {
            Copy-Item -LiteralPath (Join-Path $NgxRuntime $file) -Destination $ngx
        }
    }
}
$stock = Join-Path $Runtime 'built-in'
$bundled = Join-Path $payload 'built-in'
$bundledMods = Join-Path $bundled 'mods'
New-Item -ItemType Directory -Path $bundledMods -Force | Out-Null
Get-ChildItem -LiteralPath $stock -Force |
    Where-Object Name -NE 'mods' |
    Copy-Item -Destination $bundled -Recurse
$removed = @('cheat-menu','lobo-claus','radio-volume','lx-menu')
Get-ChildItem -LiteralPath (Join-Path $stock 'mods') -Directory |
    Where-Object Name -NotIn $removed |
    Copy-Item -Destination $bundledMods -Recurse
$menuPackage = Join-Path $bundledMods 'lx-menu'
New-Item -ItemType Directory -Path $menuPackage | Out-Null
Copy-Item -LiteralPath $LXMenu -Destination (Join-Path $menuPackage 'lx_menu.dll')
$menuSource = Join-Path $source 'mods/lx-menu'
Copy-Item -LiteralPath (Join-Path $menuSource 'icon.png') -Destination $menuPackage
Copy-Item -LiteralPath (Join-Path $menuSource 'windows.toml') -Destination (Join-Path $menuPackage 'mod.toml')
foreach ($license in @('LICENSE-LIF', 'LICENSE-KEROSENE.txt')) {
    Copy-Item -LiteralPath (Join-Path $menuSource "classic/lif/$license") -Destination $menuPackage
}
Copy-Item -LiteralPath $Vise -Destination (Join-Path $bundledMods 'vise/vise.dll') -Force
$dxrTools = Join-Path $bundled 'lx-dxr'
New-Item -ItemType Directory -Path $dxrTools -Force | Out-Null
foreach ($file in 'Preparar-DXR.ps1', 'Graficos-DXR.ini') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $dxrTools -Force
}
$dxrChecksums = Join-Path $DxrRuntime 'verificacao-lx.json'
$checksums = ConvertFrom-Json -InputObject (Get-Content -LiteralPath $dxrChecksums -Raw)
$dxrFiles = @('lx_dxr-lx.exe','lx_dxr_nvidia-lx.exe',
    'menu-historia/shvi_core.dll','menu-historia/plugins/lx_menu.asi',
    'menu-historia/natives/1794606036.json','menu-historia/trainer_models.txt')
foreach ($binary in $dxrFiles) {
    $engine = Join-Path $DxrRuntime $binary
    if ((Get-FileHash -LiteralPath $engine -Algorithm SHA256).Hash -ne $checksums.$binary) {
        throw "O executavel $binary nao confere com a compilacao."
    }
    $target = Join-Path $dxrTools $binary
    $null = New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force
    Copy-Item -LiteralPath $engine -Destination $target -Force
}
Copy-Item -LiteralPath $dxrChecksums -Destination $dxrTools -Force
Copy-Item -LiteralPath $Launcher -Destination (Join-Path $payload 'LX AMD.exe')
foreach ($file in @('LEIA-ME.md', 'gui.json', 'config.toml')) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $payload
}
$blocked = Get-ChildItem -LiteralPath $payload -File -Recurse |
    Where-Object Extension -Match '^\.(xvc|rpf|mp3|ogg|wav|flac|opus|m4a|mp4|key|pem)$'
if ($blocked) { throw 'O instalador deve conter apenas os componentes do launcher.' }

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = Join-Path $work 'lx-amd.zip'
[IO.Compression.ZipFile]::CreateFromDirectory($payload, $zip, [IO.Compression.CompressionLevel]::Optimal, $false)
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
$metadata = Join-Path $work 'Package.cs'
@"
using System.Reflection;
[assembly: AssemblyTitle("LX AMD - Instalador")]
[assembly: AssemblyProduct("LX AMD")]
[assembly: AssemblyVersion("$version.0")]
[assembly: AssemblyFileVersion("$version.0")]
internal static class Package {
    internal const string Version = "$version";
    internal const string PayloadSha256 = "$hash";
}
"@ | Set-Content -LiteralPath $metadata -Encoding utf8
$icon = Join-Path $source 'apps/pengvin/build/lx-amd.ico'
& $compiler /nologo /target:winexe /platform:x64 /optimize+ /codepage:65001 "/win32icon:$icon" `
    /reference:System.Drawing.dll /reference:System.Windows.Forms.dll /reference:System.IO.Compression.dll `
    "/resource:$zip,lx_amd.zip" "/out:$outputPath" $metadata (Join-Path $PSScriptRoot 'Instalador.cs')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Get-FileHash -LiteralPath $outputPath -Algorithm SHA256
# This directory is created in the output folder above, for this build only.
if ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($work)) -eq $outputDir -and
    [IO.Path]::GetFileName($work) -match '^\.empacotar-[0-9a-f]{32}$') {
    Remove-Item -LiteralPath $work -Recurse -Force
}
