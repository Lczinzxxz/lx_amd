# Runtime paths and launch configuration shared by the menu and local benchmarks.
$script:LxRoot = Split-Path -Parent $PSScriptRoot
$script:LxPortable = Test-Path -LiteralPath (Join-Path $script:LxRoot 'LEIA-ME.md') -PathType Leaf
$versionParent = Split-Path -Parent $script:LxRoot
$versionedPortable = $script:LxPortable -and (Split-Path -Leaf $versionParent) -eq 'versoes' -and
    (Test-Path -LiteralPath (Join-Path $script:LxRoot 'versao-portavel.txt') -PathType Leaf)
$script:LxLocal = if ($versionedPortable) { Join-Path (Split-Path -Parent $versionParent) 'dados' }
elseif ($script:LxPortable) { Join-Path $script:LxRoot 'dados' }
else { Join-Path (Split-Path -Parent $script:LxRoot) 'lx_amd-dados' }
$script:LxMotors = if ($versionedPortable) { Join-Path $script:LxRoot 'motores' } else { Join-Path $script:LxLocal 'motores' }
$script:LxBin = Join-Path $script:LxRoot 'bin'
$script:LxFallback = Join-Path (Split-Path -Parent $script:LxRoot) 'belobug-upload-ahead-20261128/Dados'
$script:LxCache = Join-Path $script:LxFallback 'Cache-Belobug'
$script:LxReferenceExe = Join-Path (Split-Path -Parent $script:LxFallback) 'Profundidade-LotesHeaps/victory-belobug-sync.exe'
$script:LxReferenceHash = 'A06407760F63833C5E4BBCE536C3F366B5CED1A1074BE9B85AF0B273A5387DF4'
$script:LxSave = Join-Path $script:LxLocal 'partida'
$script:LxSettings = Join-Path $script:LxLocal 'perfil-estavel.json'
$script:LxProcessNames = 'lx_amd','lx_amd_lowend','lx_amd_jaxe','lx_amd_nvidia','jaxe','victory*','game_scarlett_master','xcl','XSEmu','XSEmuRunner','XSEmuRuntime'

function New-LxSettings {
    @{
        GamePath = if ($script:LxPortable) { '' } else { 'C:\Jogos\Grand Theft Auto VI' }
        Preset = if ($script:LxPortable) { 'ClarityFsr' } else { 'Balanced' }
        Textures = 2800
        Panel = $true
        StagingReserve = $false
        CompactIndirect = $false
        TightTexturePool = $false
        FrameGen = $true
    }
}

function Read-LxSettings {
    $settings = New-LxSettings
    if (!(Test-Path -LiteralPath $script:LxSettings -PathType Leaf)) {
        return $settings
    }

    $stored = Get-Content -LiteralPath $script:LxSettings -Raw | ConvertFrom-Json
    if ($stored.PSObject.Properties['GamePath'] -and $stored.GamePath -is [string]) {
        $settings.GamePath = $stored.GamePath
    }
    if ($stored.PSObject.Properties['Preset'] -and $stored.Preset -in 'Reference','Balanced','Performance','Clarity','ClarityFsr') {
        $settings.Preset = $stored.Preset
    }
    if ($stored.PSObject.Properties['Textures'] -and [string]$stored.Textures -match '^\d{4}$' -and $stored.Textures -ge 1536 -and $stored.Textures -le 4096) {
        $settings.Textures = [int]$stored.Textures
    }
    foreach ($option in 'Panel','StagingReserve','CompactIndirect','TightTexturePool','FrameGen') {
        $entry = $stored.PSObject.Properties[$option]
        if ($entry -and $entry.Value -is [bool]) {
            $settings[$option] = $entry.Value
        }
    }
    $settings
}

function Save-LxSettings([hashtable]$Settings) {
    $null = New-Item -ItemType Directory -Path $script:LxLocal -Force
    $next = Join-Path $script:LxLocal ('perfil-' + [guid]::NewGuid().ToString('N') + '.tmp')
    try {
        [IO.File]::WriteAllText($next, ($Settings | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
        [IO.File]::Move($next, $script:LxSettings, $true)
    } finally {
        if ([IO.File]::Exists($next)) { [IO.File]::Delete($next) }
    }
}

function Assert-LxRuntime([switch]$Laboratorio) {
    $manifestPath = Join-Path $script:LxBin 'verificacao.json'
    if (!(Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
        throw 'A compilação local do lx_amd ainda não está pronta.'
    }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    $files = @('D3D12/D3D12Core.dll','dxil.dll')
    if ($Laboratorio) { $files += 'lx_amd.exe' }
    elseif (!(Test-Path -LiteralPath $script:LxReferenceExe -PathType Leaf) -or
        (Get-FileHash -LiteralPath $script:LxReferenceExe -Algorithm SHA256).Hash -ne $script:LxReferenceHash) {
        throw 'O motor de retorno está ausente ou sua integridade falhou.'
    } else {
        $sdk = Join-Path (Split-Path -Parent $script:LxReferenceExe) 'D3D12/D3D12Core.dll'
        if (!(Test-Path -LiteralPath $sdk -PathType Leaf) -or
            (Get-FileHash -LiteralPath $sdk -Algorithm SHA256).Hash -ne $manifest.PSObject.Properties['D3D12/D3D12Core.dll'].Value) {
            throw 'A integridade do Agility SDK da build de referência falhou.'
        }
    }
    foreach ($name in $files) {
        $record = $manifest.PSObject.Properties[$name]
        if (!$record) { throw "Falta a verificação local de $name." }
        $path = Join-Path $script:LxBin $name
        if (!(Test-Path -LiteralPath $path -PathType Leaf) -or
            (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $record.Value) {
            throw "A integridade de $name falhou."
        }
    }
    $amd = Join-Path $script:LxBin 'FidelityFX'
    foreach ($name in 'amd_fidelityfx_loader_dx12.dll','amd_fidelityfx_upscaler_dx12.dll') {
        $path = Join-Path $amd $name
        $record = $manifest.PSObject.Properties["FidelityFX/$name"]
        if (!$record -or !(Test-Path -LiteralPath $path -PathType Leaf) -or
            (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $record.Value) {
            throw "A integridade de $name falhou."
        }
    }
}

function Get-LxTitle([string]$GamePath) {
    if ([string]::IsNullOrWhiteSpace($GamePath)) { throw 'Selecione a pasta do jogo.' }
    $game = (Get-Item -LiteralPath $GamePath -ErrorAction Stop).FullName
    $exe = Join-Path $game 'game_scarlett_master.exe'
    $shaders = Join-Path $game 'shaders.rpf'
    foreach ($file in $exe,$shaders) {
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) {
            throw "Arquivo ausente em $game. Confira a pasta do jogo."
        }
    }
    @{ Directory = $game; Exe = $exe }
}

function New-LxLaunch([hashtable]$Settings, [string]$SaveDir = $script:LxSave, [switch]$Laboratorio) {
    $title = Get-LxTitle $Settings.GamePath
    $scale = switch ($Settings.Preset) {
        'Reference' { '0.58' }
        'Balanced' { '0.58' }
        'Performance' { '0.50' }
        'Clarity' { '0.67' }
        default { throw 'Perfil gráfico inválido.' }
    }
    $cache = if ($Laboratorio) { Join-Path $script:LxLocal 'cache-laboratorio' } else { $script:LxCache }
    if (!$Laboratorio -and !(Test-Path -LiteralPath $cache -PathType Container)) {
        throw 'O cache da build de referência não foi encontrado.'
    }
    $launch = @{
        Exe = $title.Exe
        Binary = if ($Laboratorio) { Join-Path $script:LxBin 'lx_amd.exe' } else { $script:LxReferenceExe }
        Profile = @{
            VICTORY_GAME_DIR = $title.Directory
            VICTORY_DATA_DIR = $SaveDir
            VICTORY_CACHE_DIR = $cache
            VICTORY_DXIL = Join-Path $script:LxBin 'dxil.dll'
            VICTORY_FIDELITYFX_DIR = Join-Path $script:LxBin 'FidelityFX'
            VICTORY_D3D12_ADAPTER = 'AMD Radeon RX 7600'
            VICTORY_FSR_SERIES_S = '1'
            VICTORY_FFX_SCALE = $scale
            VICTORY_PANEL = if ($Settings.Panel) { '1' } else { '0' }
            VICTORY_SHOW_AFTER = '1'
            VICTORY_AMBIENT = '0.8'
            VICTORY_RELAY = '2'
            VICTORY_WIDE_BACK = '1'
            VICTORY_JOIN_COPIES = '1'
            VICTORY_RELAY_COPY = '1'
            VICTORY_INDIRECT_WINDOW = '1'
            VICTORY_INDIRECT_BATCH = '2'
            VICTORY_CARD_STEPS = '2'
            VICTORY_CARD_BUFFERS_MIN_MB = '1'
            VICTORY_CARD_BUFFERS_MB = '1024'
            VICTORY_WINDOW_BUDGET_MB = '1024'
            VICTORY_TEXTURE_ROOM_PERCENT = '80'
            VICTORY_PORT_CONSTANTS = '1'
            VICTORY_SEND_SPARE_MB = '256'
            VICTORY_POOL_BLOCK_MB = '32'
            VICTORY_RESIDENCY = '1'
            VICTORY_PIPELINE_WORKERS = '4'
            VICTORY_TEXTURE_BUDGET_MB = [string]$Settings.Textures
            VICTORY_TEXTURE_MAX = '1024'
            VICTORY_UPLOAD_AHEAD = '1'
            VICTORY_LEVELS_ON_DEMAND = '0'
            VICTORY_CARD_REHASH_RUNS = '1'
            VICTORY_PORT_DESCRIPTORS = '1'
            VICTORY_PORT_CBV = '1'
            VICTORY_PORT_GUARD = '1'
            VICTORY_PORT_JOURNAL = '1'
            VICTORY_STAGE_LIST_TWINS = '0'
            VICTORY_STALE_TEXTURES = if ($Settings.Preset -eq 'Reference') { 'start_wide' } else { 'start' }
            VICTORY_STAGING_RAM_RESERVE_MB = if ($Settings.StagingReserve) { '768' } else { '0' }
            VICTORY_COMPACT_INDIRECT = if ($Settings.CompactIndirect) { '1' } else { '0' }
            VICTORY_POOL_TIGHT = if ($Settings.TightTexturePool) { '1' } else { '0' }
            VICTORY_LOG = 'warn,victory_gpu::host=info,victory_hle::modules::fidelityfx=info'
        }
    }
    if (!$Laboratorio) {
        foreach ($flag in 'VICTORY_PIPELINE_WORKERS','VICTORY_STALE_TEXTURES','VICTORY_STAGING_RAM_RESERVE_MB','VICTORY_COMPACT_INDIRECT','VICTORY_POOL_TIGHT') {
            $launch.Profile.Remove($flag)
        }
    }
    $launch
}

function Initialize-LxSave([string]$Destination, [string]$Source) {
    if (Test-Path -LiteralPath $Destination -PathType Container) { return }
    $parent = Split-Path -Parent $Destination
    $null = New-Item -ItemType Directory -Path $parent -Force
    if (!(Test-Path -LiteralPath $Source -PathType Container)) {
        $null = New-Item -ItemType Directory -Path $Destination
        return
    }
    $stage = Join-Path $parent ('partida-' + [guid]::NewGuid().ToString('N'))
    $sourceRoot = (Get-Item -LiteralPath $Source).FullName
    $null = New-Item -ItemType Directory -Path $stage
    foreach ($entry in Get-ChildItem -LiteralPath $sourceRoot -Force -Recurse) {
        $target = Join-Path $stage ([IO.Path]::GetRelativePath($sourceRoot, $entry.FullName))
        if ($entry.PSIsContainer) {
            $null = New-Item -ItemType Directory -Path $target -Force
        } elseif ($entry.Extension -ne '.dmp') {
            $null = New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force
            Copy-Item -LiteralPath $entry.FullName -Destination $target
        }
    }
    [IO.Directory]::Move($stage, $Destination)
}

function Start-LxTool([hashtable]$Profile, [string]$LogDir, [string[]]$ToolArgs, [string]$Binary = (Join-Path $script:LxBin 'lx_amd.exe')) {
    $null = New-Item -ItemType Directory -Path $LogDir -Force
    # Only the child inherits the selected options, even when a terminal
    # has experimental VICTORY variables from an earlier renderer run.
    $childEnv = @{}
    Get-ChildItem Env: | Where-Object Key -Match '^(VICTORY|JAXE)_' | ForEach-Object { $childEnv[$_.Key] = $null }
    foreach ($key in $Profile.Keys) { $childEnv[$key] = $Profile[$key] }
    Start-Process -FilePath $Binary -ArgumentList $ToolArgs -WorkingDirectory (Split-Path -Parent $Binary) `
        -WindowStyle Hidden -RedirectStandardOutput (Join-Path $LogDir 'jogo.log') `
        -RedirectStandardError (Join-Path $LogDir 'erros.log') -Environment $childEnv -PassThru
}

function Start-LxRuntime([hashtable]$Launch, [string]$LogDir) {
    Start-LxTool $Launch.Profile $LogDir @('run',('"' + $Launch.Exe + '"'),'--execute','--console','series-s') $Launch.Binary
}

function New-LxShaderPreparation([hashtable]$Launch, [string]$LogDir, [switch]$CatalogoCompleto) {
    $profile = $Launch.Profile
    $gameDirectory = if ($profile.JAXE_GAME_DIR) { $profile.JAXE_GAME_DIR } else { $profile.VICTORY_GAME_DIR }
    $cache = if ($profile.JAXE_CACHE_DIR) { $profile.JAXE_CACHE_DIR } else { $profile.VICTORY_CACHE_DIR }
    $archive = Get-Item -LiteralPath (Join-Path $gameDirectory 'shaders.rpf') -ErrorAction Stop
    $pipelines = Join-Path $cache 'pipelines'
    $shaderCache = Join-Path $cache 'shaders'
    $null = New-Item -ItemType Directory -Path $pipelines,$shaderCache -Force
    $stamp = Join-Path $shaderCache 'lx-preparo.json'
    $identity = '{0}/{1}/{2}' -f $archive.Length,$archive.LastWriteTimeUtc.Ticks,(Get-FileHash -LiteralPath $Launch.Binary -Algorithm SHA256).Hash
    $previous = if (Test-Path -LiteralPath $stamp -PathType Leaf) {
        try { Get-Content -LiteralPath $stamp -Raw | ConvertFrom-Json -ErrorAction Stop }
        catch { $null }
    }
    $cacheFile = Get-ChildItem -LiteralPath $shaderCache -File -Recurse |
        Where-Object {
            $key = if ($_.Name.Length -eq 62) { $_.Directory.Name + $_.Name } else { $_.Name }
            $key -match '^[0-9a-f]{64}$' -and $_.Length -gt 64
        } | Select-Object -First 1
    $finished = $previous -and !$previous.Pending -and $previous.Identity -eq $identity -and $previous.Count -gt 0 -and $cacheFile
    $catalog = Get-Item -LiteralPath (Join-Path $pipelines 'known-pipelines.bin') -ErrorAction SilentlyContinue
    $used = Get-Item -LiteralPath (Join-Path $pipelines 'early-pipelines.txt') -ErrorAction SilentlyContinue
    @{
        Binary = $Launch.Binary
        Profile = $profile
        Archive = $archive.FullName
        ShaderCache = $shaderCache
        LogDir = $LogDir
        Stamp = $stamp
        Identity = $identity
        HasCatalog = $catalog -and !$catalog.PSIsContainer -and $catalog.Length -gt 0
        HasUsedPipelines = $used -and !$used.PSIsContainer -and $used.Length -gt 0
        Translated = if ($finished) { [int]$previous.Count } else { 0 }
        Unsupported = if ($finished) { [int]$previous.Unsupported } else { 0 }
        CatalogoCompleto = [bool]$CatalogoCompleto
        Stage = if ($finished) { 'Pipelines' } else { 'Shaders' }
    }
}

function Set-LxShaderRecord([hashtable]$Preparation, [hashtable]$Record) {
    $temporary = $Preparation.Stamp + '.' + [guid]::NewGuid().ToString('N') + '.tmp'
    try {
        [IO.File]::WriteAllText($temporary, ($Record | ConvertTo-Json -Compress), [Text.UTF8Encoding]::new($false))
        [IO.File]::Move($temporary, $Preparation.Stamp, $true)
    } finally { [IO.File]::Delete($temporary) }
}

function Start-LxShaderPhase([hashtable]$Preparation) {
    $logDir = Join-Path $Preparation.LogDir $Preparation.Stage
    if ($Preparation.Stage -eq 'Shaders') {
        Set-LxShaderRecord $Preparation @{Identity=$Preparation.Identity; Pending=$true}
        $command = @('shaders','--jobs','2',('"' + $Preparation.Archive + '"'))
    } else {
        $command = @('warm','--jobs','2')
        if (!$Preparation.CatalogoCompleto) {
            if ($Preparation.HasUsedPipelines) { $command += '--used' }
            else { $command += @('--limit','5000') }
        }
    }
    Start-LxTool $Preparation.Profile $logDir $command $Preparation.Binary
}

function Get-LxShaderPhaseOutput([hashtable]$Preparation, [switch]$IncludeStart) {
    $log = Join-Path $Preparation.LogDir ($Preparation.Stage + '/jogo.log')
    if (Test-Path -LiteralPath $log -PathType Leaf) {
        if ($IncludeStart) { Get-Content -LiteralPath $log -TotalCount 16 -ErrorAction SilentlyContinue }
        Get-Content -LiteralPath $log -Tail 24 -ErrorAction SilentlyContinue
    }
}

function Complete-LxShaderTranslation([hashtable]$Preparation) {
    $output = Get-LxShaderPhaseOutput $Preparation
    $result = $output | Select-String -Pattern '^(\d+) shaders in the cache, (\d+) do not translate' | Select-Object -Last 1
    if (!$result -or [int]$result.Matches[0].Groups[1].Value -eq 0) {
        throw 'O motor não registrou shaders preparados. Consulte os Logs.'
    }
    $cacheFile = Get-ChildItem -LiteralPath $Preparation.ShaderCache -File -Recurse |
        Where-Object { $_.Name -ne 'lx-preparo.json' -and $_.Length -gt 0 } | Select-Object -First 1
    if (!$cacheFile) { throw 'O motor terminou sem gravar o cache de shaders. Consulte os Logs.' }
    $Preparation.Translated = [int]$result.Matches[0].Groups[1].Value
    $Preparation.Unsupported = [int]$result.Matches[0].Groups[2].Value
    $record = @{Identity=$Preparation.Identity; Count=$Preparation.Translated; Unsupported=$Preparation.Unsupported}
    Set-LxShaderRecord $Preparation $record
}

function Get-LxShaderResult([hashtable]$Preparation) {
    $base = if ($Preparation.Translated -gt 0) {
        "$($Preparation.Translated) shaders no cache."
    } else { 'Cache de shaders existente reaproveitado.' }
    if ($Preparation.Unsupported) {
        $base += " $($Preparation.Unsupported) sem tradução. Veja os Logs."
    }
    if (!$Preparation.HasCatalog) {
        return "$base Os pipelines serão registrados na primeira partida."
    }
    $output = Get-LxShaderPhaseOutput $Preparation -IncludeStart
    $counts = $output | Select-String -Pattern '^\d+ pipelines known,.*?(\d+) made before\b.*?, (\d+) bad; (\d+) to make' | Select-Object -Last 1
    $result = $output | Select-String -Pattern '^(\d+) made in .*?\((\d+) have no host pipeline, (\d+) ended their process\)' | Select-Object -Last 1
    if (!$counts) { return "$base Consulte o resultado dos pipelines em Logs." }
    $previous = [int]$counts.Matches[0].Groups[1].Value
    $failed = [int]$counts.Matches[0].Groups[2].Value
    $scheduled = [int]$counts.Matches[0].Groups[3].Value
    if (!$result -and $scheduled) { return "$base Consulte o resultado dos pipelines em Logs." }
    $processed = 0
    if ($result) {
        $refused = [int]$result.Matches[0].Groups[2].Value
        $processed = [Math]::Max(0, [int]$result.Matches[0].Groups[1].Value - $refused)
        $failed += $refused + [int]$result.Matches[0].Groups[3].Value
    }
    if (!$previous -and !$processed -and !$failed) {
        return "$base Aguardando o registro de pipelines em jogo."
    }
    $message = "$base $processed pipelines preparados agora, $previous já registrados."
    if ($failed) { $message += " $failed falhas de pipeline. Veja os Logs." }
    $message
}
