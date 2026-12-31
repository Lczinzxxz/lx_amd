# SPDX-License-Identifier: GPL-3.0-or-later
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$MotorRoot,
    [Parameter(Mandatory)][string]$Jogo,
    [Parameter(Mandatory)][string]$Saves,
    [Parameter(Mandatory)][string]$Cache,
    [Parameter(Mandatory)][ValidatePattern('^(1002|10de):[0-9a-f]{4}$')][string]$Pci,
    [ValidateSet('series-s','series-x')][string]$Console = 'series-s',
    [ValidateSet('auto','dlss','fsr','off')][string]$Upscaler = 'auto',
    [ValidateSet('auto','native','ultra quality','quality','balanced','performance','ultra performance')][string]$Qualidade = 'auto',
    [switch]$Vsync,
    [switch]$TelaCheia,
    [switch]$GerarQuadros,
    [switch]$Menu,
    [switch]$Preparar
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
# The launcher can inherit a module path for a different PowerShell version.
$env:PSModulePath = "$(Join-Path $PSHOME 'Modules');$env:PSModulePath"
Import-Module -Name (Join-Path $PSHOME 'Modules/Microsoft.PowerShell.Utility/Microsoft.PowerShell.Utility.psd1')

$version = '2.0.3.50'
$base = Join-Path ([IO.Path]::GetFullPath($MotorRoot)) 'versoes'
$versionRoot = Join-Path $base $version
$launcher = Join-Path $versionRoot 'launcher'
$dxr = Join-Path $versionRoot 'motores/dxr'
$hasEngine = (Test-Path -LiteralPath (Join-Path $launcher 'Runtime.ps1') -PathType Leaf) -and
    (Test-Path -LiteralPath (Join-Path $dxr 'verificacao.json') -PathType Leaf)
if (!$hasEngine) {
    if (Test-Path -LiteralPath $versionRoot) {
        throw 'A pasta desta versao do LX DXR esta incompleta. Confira os arquivos do motor.'
    }
    $null = New-Item -ItemType Directory -Path $base -Force
    $stage = Join-Path $base ('baixando-' + [guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $stage
    try {
        $archive = Join-Path $stage 'lx_amd-atualizacao.zip'
        $url = "https://github.com/Lczinzxxz/lx_amd/releases/download/$version/lx_amd-atualizacao.zip"
        [Console]::Error.WriteLine("Baixando o LX DXR $version (212 MiB).")
        if ($PSVersionTable.PSEdition -eq 'Desktop') {
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        }
        Invoke-WebRequest -Uri $url -UseBasicParsing -OutFile $archive -TimeoutSec 300
        if ((Get-Item -LiteralPath $archive).Length -ne 221909035 -or
            (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne '484DCD00D71C7BA21E0B9564FE1D27478BEC914EA28A7949A46E0F818E5A03A2') {
            throw 'O pacote do LX DXR falhou na verificacao de integridade.'
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $payload = Join-Path $stage 'motor'
        [IO.Compression.ZipFile]::ExtractToDirectory($archive, $payload)
        [IO.Directory]::Move($payload, $versionRoot)
    } finally {
        if ([IO.Path]::GetDirectoryName($stage) -eq $base -and
            [IO.Path]::GetFileName($stage) -match '^baixando-[0-9a-f]{32}$') {
            Remove-Item -LiteralPath $stage -Recurse -Force
        }
    }
}

. (Join-Path $launcher 'Runtime.ps1')
. (Join-Path $launcher 'NativeDxR.ps1')

$vendor, $device = $Pci.Split(':')
$controllers = @(Get-CimInstance -ClassName Win32_VideoController -OperationTimeoutSec 5 |
    Where-Object PNPDeviceID -Like "PCI\VEN_${vendor}&DEV_${device}&*")
$graphics = Get-LxGraphicsAdapters -Controllers $controllers | Select-Object -First 1
if (!(Test-LxDxrAdapter $graphics)) {
    throw 'O DirectX 12 do LX nao reconheceu a placa selecionada.'
}

$script:LxSettings = Join-Path $script:LxLocal 'perfil-amd.json'
$profile = Read-LxSettings
$profile.GamePath = $Jogo
$profile.ConsolePreset = $Console
$profile.VSync = [bool]$Vsync
$profile.FrameGen = [bool]$GerarQuadros
$profile.StoryMenu = [bool]$Menu -and !$Preparar
$profile.LoadMods = $false
$profile.WindowMode = if ($TelaCheia) { 'borderless' } else { 'windowed' }
$profile.Upscaler = $Upscaler
$profile.UpscalerMode = if ($Upscaler -eq 'auto') { 'auto' } else { $Qualidade }
if ($Upscaler -eq 'dlss' -and $graphics.Vendor -eq 'NVIDIA' -and !$Preparar) {
    try {
        Install-LxNvidiaRuntime $script:LxLocal
    } catch {
        [Console]::Error.WriteLine("DLSS indisponivel nesta partida. Usando FSR. $($_.Exception.Message)")
        $profile.Upscaler = 'fsr'
    }
}

$cacheBase = $Cache
if ($profile.CacheDir -and [IO.Path]::IsPathRooted($profile.CacheDir)) {
    $legacy = if ($graphics.Vendor -eq 'NVIDIA') { 'cache-nvidia-dxr' } else { 'cache-amd-dxr' }
    if (Test-Path -LiteralPath (Join-Path $profile.CacheDir $legacy) -PathType Container) {
        $cacheBase = $profile.CacheDir
    }
}
$plan = New-LxDxrLaunch -Settings $profile -Graphics $graphics -Motor $dxr -DataPath $script:LxLocal -CacheBase $cacheBase -Warm:$Preparar
$plan.Profile.LARP_DATA_DIR = $Saves
$null = New-Item -ItemType Directory -Path $plan.Profile.LARP_CACHE_DIR -Force
if ($Preparar) {
    $catalog = Join-Path $plan.Profile.LARP_CACHE_DIR 'pipelines/created-pipelines.bin'
    if (!(Test-Path -LiteralPath $catalog -PathType Leaf) -or (Get-Item -LiteralPath $catalog).Length -eq 0) {
        throw 'Jogue no DirectX 12 uma vez para registrar os pipelines. Depois use Preparar shaders.'
    }
} else {
    # New-LxDxrLaunch quotes this one argument for Start-Process. Rust passes it individually.
    $plan.Arguments[1] = (Get-LxTitle $Jogo).Exe
}
ConvertTo-Json -InputObject $plan -Depth 5 -Compress
