# SPDX-License-Identifier: GPL-3.0-or-later
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$MotorRoot,
    [Parameter(Mandatory)][string]$Jogo,
    [Parameter(Mandatory)][string]$Saves,
    [Parameter(Mandatory)][string]$Cache,
    [Parameter(Mandatory)][ValidatePattern('^(1002|10de):[0-9a-f]{4}$')][string]$Pci,
    [ValidateSet('series-s','series-x')][string]$Console = 'series-s',
    [ValidateSet('auto','dlss','fsr','xess','off')][string]$Upscaler = 'auto',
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

$shared = if ($env:LX_DXR_LAUNCH_OPTIONS) {
    ConvertFrom-Json -InputObject $env:LX_DXR_LAUNCH_OPTIONS
} else { [pscustomobject]@{} }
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
if ($Upscaler -eq 'xess' -and !$Preparar -and
    !(Test-LxIntelRuntime (Get-LxIntelRuntimePath $script:LxLocal) -Component SuperResolution)) {
    [Console]::Error.WriteLine('XeSS indisponivel nesta partida. Usando FSR.')
    $profile.Upscaler = 'fsr'
}
if ($Upscaler -eq 'dlss' -and $graphics.Vendor -ne 'NVIDIA') { $profile.Upscaler = 'fsr' }
if (($profile.Upscaler -eq 'dlss' -or ($GerarQuadros -and $shared.generator -eq 'dlss')) -and
    $graphics.Vendor -eq 'NVIDIA' -and !$Preparar) {
    try {
        Install-LxNvidiaRuntime $script:LxLocal
    } catch {
        [Console]::Error.WriteLine("DLSS indisponivel nesta partida. Usando FSR. $($_.Exception.Message)")
        if ($profile.Upscaler -eq 'dlss') { $profile.Upscaler = 'fsr' }
    }
}
if ($shared.language -in 'pt-BR','en','es','fr','de','it','pl','ru','tr','zh-CN','zh-TW') {
    $profile.MenuLanguage = $shared.language
}
if ($GerarQuadros -and !$Preparar) {
    switch ($shared.generator) {
        'fsr' {
            $profile.NvidiaFrameGen = 'Fsr3'
            $profile.RadeonFrameGen = 'Fsr'
        }
        'dlss' {
            $profile.NvidiaFrameGen = 'Auto'
            $profile.RadeonFrameGen = 'Fsr'
        }
        'xess' {
            if (Test-LxIntelRuntime (Get-LxIntelRuntimePath $script:LxLocal)) {
                $profile.NvidiaFrameGen = 'XeSS2'
                $profile.RadeonFrameGen = 'XeSS2'
            } else {
                $profile.FrameGen = $false
                [Console]::Error.WriteLine('A geracao XeSS requer o runtime da Intel no DirectX 12.')
            }
        }
        'apex' {
            $profile.FrameGen = $false
            [Console]::Error.WriteLine('Apex NR indisponivel no DirectX 12.')
        }
    }
}
if ($shared.skip_intro -is [bool]) { $profile.SkipIntro = $shared.skip_intro }

# Keep the selected drive and discover the old cache on that drive when
# the configured cache does not have a catalogue for this engine yet.
$cacheBase = [IO.Path]::GetFullPath($Cache)
$namespace = if ($graphics.Vendor -eq 'NVIDIA') { 'cache-nvidia-dxr' } else { 'cache-amd-dxr' }
if (!(Test-Path -LiteralPath (Join-Path $cacheBase "$namespace/pipelines/created-pipelines.bin") -PathType Leaf)) {
    $parent = Split-Path -Parent $cacheBase
    $previousData = if ($parent) { Join-Path $parent 'dados' }
    foreach ($candidate in @($profile.CacheDir, $previousData)) {
        if ($candidate -and [IO.Path]::IsPathRooted($candidate) -and
            [IO.Path]::GetPathRoot($candidate) -eq [IO.Path]::GetPathRoot($cacheBase) -and
            (Test-Path -LiteralPath (Join-Path $candidate "$namespace/pipelines/created-pipelines.bin") -PathType Leaf)) {
            $cacheBase = $candidate
            break
        }
    }
}
$plan = New-LxDxrLaunch -Settings $profile -Graphics $graphics -Motor $dxr -DataPath $script:LxLocal -CacheBase $cacheBase -Warm:$Preparar
$plan.Profile.LARP_DATA_DIR = $Saves
if ($shared.version -match '^\d+\.\d+\.\d+$') { $plan.Profile.LX_VERSION = $shared.version }
if ($shared.splash -in 'normal','christmas' -and !$Preparar) { $plan.Profile.LX_DXR_SPLASH = $shared.splash }
if ($shared.output -in '1280x720','1664x936','1920x1080','2560x1080','2560x1440','3440x1440','3840x2160','5120x1440') {
    $plan.Profile.LARP_RESOLUTION = $shared.output
}
if (!$Preparar -and $shared.monitor -and (Test-LxOutputMonitorName $shared.monitor)) {
    $plan.Profile.LARP_MONITOR = $shared.monitor
}
if ($shared.fps -in 30,40,60,120,144,240) { $plan.Profile.LARP_FRAME_RATE = [string]$shared.fps }
if ($shared.hdr -is [bool]) { $plan.Profile.LARP_HDR = if ($shared.hdr) { '1' } else { '0' } }
if ($shared.perf -in '0','1','full') { $plan.Profile.LARP_PERF_OVERLAY = $shared.perf }
if ($shared.texture_drop -in 0,1,2) {
    $plan.Profile.LARP_TEXTURE_DETAIL = @('full','1 level down','2 levels down')[[int]$shared.texture_drop]
}
if ($shared.fsr3 -eq $true) { $plan.Profile.LARP_FSR_VERSION = '3.1' }
if ($shared.fsr4_lite -eq $true -and $graphics.Vendor -eq 'AMD' -and !$shared.fsr3) {
    $plan.Profile.LARP_FSR4_MODEL = 'lite'
}

# Keep the pinned legacy payload intact. Put the new executable beside
# its Agility runtime, shader replacements and menu.
$file = if ($graphics.Vendor -eq 'NVIDIA') { 'lx_dxr_nvidia-lx.exe' } else { 'lx_dxr-lx.exe' }
$native = Join-Path $PSScriptRoot $file
$checksums = ConvertFrom-Json -InputObject (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'verificacao-lx.json') -Raw)
$checksum = $checksums.$file
if ($checksum -notmatch '^[0-9a-f]{64}$') { throw 'A verificacao do executavel do LX DXR esta ausente.' }
$engineName = [IO.Path]::GetFileNameWithoutExtension($file) + '-' + $checksum.Substring(0, 12) + '.exe'
$engine = Join-Path $dxr $engineName
if (!(Test-Path -LiteralPath $engine -PathType Leaf)) {
    $partial = Join-Path $dxr ("$engineName." + [guid]::NewGuid().ToString('N') + '.part')
    try {
        Copy-Item -LiteralPath $native -Destination $partial
        if ((Get-FileHash -LiteralPath $partial -Algorithm SHA256).Hash -ne $checksum) {
            throw 'O executavel do LX DXR falhou na verificacao de integridade.'
        }
        [IO.File]::Move($partial, $engine)
    } finally {
        if (Test-Path -LiteralPath $partial -PathType Leaf) { Remove-Item -LiteralPath $partial -Force }
    }
}
if ((Get-FileHash -LiteralPath $engine -Algorithm SHA256).Hash -ne $checksum) {
    throw 'O executavel instalado do LX DXR esta corrompido.'
}
$plan.Binary = $engine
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
