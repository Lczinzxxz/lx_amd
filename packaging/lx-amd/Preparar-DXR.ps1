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
$deviceId = [Convert]::ToInt32($device, 16)
$vendorName = if ($vendor -eq '10de') { 'NVIDIA' } else { 'AMD' }
$controllers = @()
try {
    $controllers = @(Get-CimInstance -ClassName Win32_VideoController -OperationTimeoutSec 5 |
        Where-Object PNPDeviceID -Like "PCI\VEN_${vendor}&DEV_${device}&*")
} catch {
    [Console]::Error.WriteLine("Metadados de vídeo indisponíveis no WMI. Usando a GPU PCI $Pci pelo DirectX.")
}
$graphics = Get-LxGraphicsAdapters -Controllers $controllers | Select-Object -First 1
if (!$graphics) {
    $graphics = [pscustomobject]@{ Vendor = $vendorName; Name = ''; Driver = ''; DisplayResolution = '' }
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
$profile.UpscalerMode = if ($Upscaler -eq 'auto' -and $Qualidade -eq 'auto') { 'quality' } else { $Qualidade }
$components = Join-Path (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent) 'deps'

# Use the same signed SDK files already shipped for the launcher. DXR needs
# them together, whereas the Vulkan components keep SR and FG separately.
if (!$Preparar -and ($Upscaler -eq 'xess' -or ($GerarQuadros -and $shared.generator -eq 'xess'))) {
    $intel = Get-LxIntelRuntimePath $script:LxLocal
    $sources = @{
        'libxess.dll' = 'xess/libxess.dll'
        'libxess_fg.dll' = 'xefg/libxess_fg.dll'
        'libxell.dll' = 'xefg/libxell.dll'
    }
    $wantedIntel = @()
    if ($Upscaler -eq 'xess') { $wantedIntel += 'libxess.dll' }
    if ($GerarQuadros -and $shared.generator -eq 'xess') { $wantedIntel += 'libxess_fg.dll', 'libxell.dll' }
    foreach ($name in $wantedIntel) {
        $source = Join-Path $components $sources[$name]
        $target = Join-Path $intel $name
        if ((Test-Path -LiteralPath $target) -or !(Test-Path -LiteralPath $source -PathType Leaf)) { continue }
        $stage = Join-Path $intel ('.sdk-' + [guid]::NewGuid().ToString('N'))
        try {
            $null = New-Item -ItemType Directory -Path $intel -Force
            try {
                $null = New-Item -ItemType HardLink -Path $stage -Target $source -ErrorAction Stop
            } catch {
                if (Test-Path -LiteralPath $stage -PathType Leaf) { [IO.File]::Delete($stage) }
                Copy-Item -LiteralPath $source -Destination $stage
            }
            if ((Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -eq $script:LxIntelXeSSDlls[$name]) {
                [IO.File]::Move($stage, $target)
            }
        } catch {
            [Console]::Error.WriteLine("XeSS: não foi possível preparar $name para o DirectX 12.")
        } finally {
            if (Test-Path -LiteralPath $stage -PathType Leaf) { [IO.File]::Delete($stage) }
        }
    }
}

if ($Upscaler -eq 'xess' -and !$Preparar -and
    !(Test-LxIntelRuntime (Get-LxIntelRuntimePath $script:LxLocal) -Component SuperResolution)) {
    [Console]::Error.WriteLine('XeSS indisponivel nesta partida. Usando FSR.')
    $profile.Upscaler = 'fsr'
}
if ($Upscaler -eq 'dlss' -and $graphics.Vendor -ne 'NVIDIA') { $profile.Upscaler = 'fsr' }
$nvidiaModels = $null
$streamline = $null
$wantsDlssFrames = $GerarQuadros -and $shared.generator -eq 'dlss' -and $profile.Upscaler -ne 'off'
if ($vendor -eq '10de' -and !$Preparar -and ($profile.Upscaler -in 'auto','dlss' -or $wantsDlssFrames)) {
    $candidates = @((Join-Path $components 'lx-ngx'), (Get-LxNvidiaRuntimePath $script:LxLocal))
    foreach ($candidate in $candidates) {
        $model = Join-Path $candidate 'nvngx_dlss.dll'
        if ((Test-Path -LiteralPath $model -PathType Leaf) -and
            (Get-FileHash -LiteralPath $model -Algorithm SHA256 -ErrorAction SilentlyContinue).Hash -eq $script:LxNvidiaDlls['nvngx_dlss.dll']) {
            $nvidiaModels = $candidate
            break
        }
    }
    if ($wantsDlssFrames) {
        $scheduling = Get-ItemPropertyValue -LiteralPath 'HKLM:/SYSTEM/CurrentControlSet/Control/GraphicsDrivers' `
            -Name 'HwSchMode' -ErrorAction SilentlyContinue
        # GPU family comes from the same PCI selection as the launcher.
        # Keep PCI-based detection when called directly without a launch plan.
        $dlssFrameLimit = if ($shared.dlss_frames -in 0,2,4) { [int]$shared.dlss_frames }
            elseif ($deviceId -ge 0x2b80 -and $deviceId -le 0x2fff) { 4 }
            elseif ($deviceId -ge 0x2680 -and $deviceId -le 0x28ff) { 2 }
            else { 0 }
        if ($dlssFrameLimit -ge 2 -and $scheduling -ne 1) {
            $streamline = $candidates | Where-Object { Test-LxNvidiaRuntime $_ } | Select-Object -First 1
            if ($streamline) { $nvidiaModels = $streamline }
        }
        if (!$streamline) {
            $reason = if ($dlssFrameLimit -lt 2) { 'a GPU não oferece DLSS Frame Generation' }
                elseif ($scheduling -eq 1) { 'o agendamento de GPU está desligado no Windows' }
                else { 'o runtime Streamline não passou na verificação' }
            [Console]::Error.WriteLine("Geração DLSS indisponível porque $reason. Usando FSR 2× nesta sessão.")
        }
    }
    if (!$nvidiaModels -and $profile.Upscaler -eq 'dlss') {
        [Console]::Error.WriteLine('Modelo DLSS indisponível. Usando FSR nesta sessão.')
        $profile.Upscaler = 'fsr'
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
            $profile.NvidiaFrameGen = if ($streamline) { 'Auto' } else { 'Fsr3' }
            $profile.RadeonFrameGen = 'Fsr'
        }
        'xess' {
            if (Test-LxIntelRuntime (Get-LxIntelRuntimePath $script:LxLocal)) {
                $profile.NvidiaFrameGen = 'XeSS2'
                $profile.RadeonFrameGen = 'XeSS2'
            } else {
                $profile.NvidiaFrameGen = 'Fsr3'
                $profile.RadeonFrameGen = 'Fsr'
                [Console]::Error.WriteLine('Geração XeSS indisponível. Usando a opção FSR nesta sessão.')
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
$plan = & {
    # The pinned runtime's name filter predates PCI selection. Limit the
    # override to this plan. The new engine validates the actual DXGI adapter.
    function Test-LxDxrAdapter([object]$Graphics) { $Graphics.Vendor -eq $vendorName }
    if ($nvidiaModels) {
        # The legacy plan requires the entire FG SDK even for super resolution.
        # Only the selected, verified SR folder is needed here.
        function Get-LxNvidiaRuntimePath([string]$DataPath) { $nvidiaModels }
        function Test-LxNvidiaRuntime([string]$Path) { $Path -eq $nvidiaModels }
    }
    New-LxDxrLaunch -Settings $profile -Graphics $graphics -Motor $dxr -DataPath $script:LxLocal -CacheBase $cacheBase -Warm:$Preparar
}
$plan.Profile.LX_DXR_PCI = $Pci
if (!$Preparar -and $shared.skip_start -is [bool] -and $shared.skip_start) {
    $plan.Profile.LARP_SKIP_START = '1'
}
if ($nvidiaModels) {
    $plan.Profile.LARP_DLSS_PRESET = if ($shared.dlss_preset -in 'E','F','J','K','L','M') { $shared.dlss_preset } else { 'auto' }
}
if ($streamline) {
    $frames = if ($shared.fg_frames -in 2,3,4,5,6) { [Math]::Min($dlssFrameLimit, [int]$shared.fg_frames) } else { 2 }
    $plan.Profile.LARP_FRAME_GENERATOR = 'dlss'
    $plan.Profile.LARP_FRAME_GENERATION = "${frames}x"
    $plan.Profile.LARP_FG_BACKEND = 'streamline'
    $plan.Profile.LARP_STREAMLINE_DIR = $streamline
    $plan.Profile.LARP_REFLEX = 'on'
    $plan.Profile.Remove('LARP_FG_PACE_MADE')
}
if (!$Preparar) {
    $plan.Profile.LX_DXR_STARTUP_COMPUTE_PREFETCH = '1'
    if ($graphics.Vendor -eq 'NVIDIA') {
        # A required dispatch still waits for its pipeline. Start assembling it
        # at bind time, and let idle workers prepare measured entry dependencies.
        $plan.Profile.LARP_PIPELINE_ASK_AHEAD = '1'
        $plan.Profile.LX_DXR_ENTRY_COMPUTE_HELPER = '1'
        $plan.Profile.LX_DXR_ENTRY_COMPUTE_FLEX = '1'
    }
}
# Limit decoded texture data without changing the separate pipeline cache.
$plan.Profile.LARP_DSTORAGE_CACHE_GB = '12'
# The motor bounds decompression by CPU size and available RAM.
$plan.Profile.LARP_DSTORAGE_SMALL_CPU = '1'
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
if ($shared.perf -in '0','1','off','mini','fps','frame','full','ultra') { $plan.Profile.LARP_PERF_OVERLAY = $shared.perf }
if ($shared.perf_corner -in 'top_left','top_middle','top_right','bottom_left','bottom_middle','bottom_right') {
    $plan.Profile.LARP_PANEL_CORNER = $shared.perf_corner.Replace('_', '-')
}
foreach ($look in @(
    @{ Key = 'perf_scale'; Name = 'LARP_PANEL_SCALE'; Min = 0.5; Max = 2.0 },
    @{ Key = 'perf_alpha'; Name = 'LARP_PANEL_ALPHA'; Min = 0.0; Max = 1.0 },
    @{ Key = 'perf_background'; Name = 'LARP_PANEL_BACKGROUND'; Min = 0.0; Max = 1.0 }
)) {
    $value = $shared.($look.Key)
    if ($null -ne $value -and $value -ge $look.Min -and $value -le $look.Max) {
        $plan.Profile[$look.Name] = ([double]$value).ToString([Globalization.CultureInfo]::InvariantCulture)
    }
}
if ($shared.texture_drop -in 0,1,2) {
    $plan.Profile.LARP_TEXTURE_DETAIL = @('full','1 level down','2 levels down')[[int]$shared.texture_drop]
}
if ($shared.fsr3 -eq $true) {
    $plan.Profile.LARP_FSR_VERSION = '3.1'
} elseif ($vendor -eq '1002' -and $profile.Upscaler -eq 'auto') {
    # Match the launcher's RDNA 2 PCI ranges. On the other Radeon cards,
    # let FidelityFX select a version that the adapter and driver offer.
    $rdna2 = ($deviceId -ge 0x73a0 -and $deviceId -le 0x743f) -or ($deviceId -in 0x1681, 0x164e)
    if ($rdna2) { $plan.Profile.LARP_FSR_VERSION = '3.1' }
    else { $plan.Profile.Remove('LARP_FSR_VERSION') }
}
if ($shared.fsr4_lite -eq $true -and $graphics.Vendor -eq 'AMD' -and $plan.Profile.LARP_FSR_VERSION -ne '3.1') {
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
if ($profile.StoryMenu -and $checksums.PSObject.Properties['menu-historia/plugins/lx_menu.asi']) {
    $menuDirectory = Join-Path $PSScriptRoot 'menu-historia'
    foreach ($name in 'shvi_core.dll','plugins/lx_menu.asi','natives/1794606036.json','trainer_models.txt') {
        $expected = $checksums.("menu-historia/$name")
        $path = Join-Path $menuDirectory $name
        if ($expected -notmatch '^[a-f0-9]{64}$' -or !(Test-Path -LiteralPath $path -PathType Leaf) -or
            (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $expected) {
            throw "O LX Menu de história falhou na verificação de $name."
        }
    }
    $plan.Profile.LX_MENU_DIR = $menuDirectory
}
$null = New-Item -ItemType Directory -Path $plan.Profile.LARP_CACHE_DIR -Force
if ($Preparar) {
    $catalog = Join-Path $plan.Profile.LARP_CACHE_DIR 'pipelines/created-pipelines.bin'
    if (!(Test-Path -LiteralPath $catalog -PathType Leaf) -or (Get-Item -LiteralPath $catalog).Length -eq 0) {
        throw 'Jogue no DirectX 12 uma vez para registrar os pipelines. Depois use Preparar shaders.'
    }
} else {
    # New-LxDxrLaunch quotes this one argument for Start-Process. Rust passes it individually.
    $plan.Arguments[1] = (Get-LxTitle $Jogo).Exe
    $graphicsPreset = Join-Path $PSScriptRoot 'Graficos-DXR.ini'
    $settingsFile = Join-Path $Saves '7952987A/settings.ini'
    if ($Console -eq 'series-s' -and (Test-Path -LiteralPath $graphicsPreset -PathType Leaf) -and
        !(Test-Path -LiteralPath $settingsFile)) {
        $dir = Split-Path -Parent $settingsFile
        $stage = Join-Path $dir ('.graficos-lx-' + [guid]::NewGuid().ToString('N'))
        try {
            $null = [IO.Directory]::CreateDirectory($dir)
            [IO.File]::Copy($graphicsPreset, $stage)
            [IO.File]::Move($stage, $settingsFile)
        } catch {
            if (!(Test-Path -LiteralPath $settingsFile -PathType Leaf)) {
                [Console]::Error.WriteLine('Configuração de imagem do LX DXR indisponível. Usando os padrões do motor.')
            }
        } finally {
            if (Test-Path -LiteralPath $stage -PathType Leaf) { [IO.File]::Delete($stage) }
        }
    }
}
ConvertTo-Json -InputObject $plan -Depth 5 -Compress
