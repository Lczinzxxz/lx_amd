param(
    [switch]$SemFrameGen,
    [switch]$Preparar,
    [switch]$Repreparar,
    [switch]$TrajetoAutomatico,
    [switch]$MemoriaDireta,
    [switch]$DividirMemoria,
    [switch]$JanelasMenores,
    [switch]$TexturasEmNiveis,
    [switch]$EnvioAntecipado,
    [switch]$ApresentacaoSemEspera,
    [switch]$BlocosTextura32,
    [switch]$CopiasOrdenadasGpu,
    [switch]$FrameGenParalelo,
    [switch]$CacheLeituraTexturas,
    [switch]$CacheEstadoGpu,
    [switch]$AgruparHashesGpu,
    [switch]$LiberarBuffersOciosos,
    [switch]$BuffersDiretos,
    [switch]$AgruparAtualizacoesBuffers,
    [switch]$PoolSnapshots,
    [switch]$FilaTexturas,
    [switch]$AgruparFilaTexturas,
    [switch]$ApresentacaoAdiantada,
    [switch]$OrcamentoAdaptativo,
    [ValidateRange(50,97)][int]$PercentualVramTexturas = 92,
    [switch]$PressaoRam,
    [switch]$LimpezaSincrona,
    [switch]$MultiplicacaoConservadora,
    [switch]$DescritoresCompactos,
    [switch]$CacheTexturasRecentes,
    [switch]$MotorQualidade,
    [switch]$MotorControlesPc,
    [switch]$MotorTecladoVeiculos,
    [switch]$MotorFluidez,
    [switch]$MotorHud,
    [ValidateSet('Inicio','Fila','Buffers','Darner','Nextena')][string]$RevisaoHud,
    [switch]$PriorizarPipelinesConhecidos,
    [switch]$SemTetoNativo,
    [ValidateRange(0,50)][int]$TempoTexturasPorQuadroMs = 0,
    [string]$IconesNativos,
    [switch]$IconesAutomaticos,
    [switch]$CompilarAreasNovas,
    [switch]$AguardarTexturaValida,
    [switch]$RelerMipmapsParciais,
    [switch]$MouseImediato,
    [ValidateRange(0,2)][int]$QuadrosFila = 2,
    [switch]$MotorEstabilidade,
    [switch]$MotorDescritores,
    [switch]$CacheLigacoesGpu,
    [switch]$CacheEnderecosTexturas,
    [switch]$LiberarJanelasEmEmergencia,
    [switch]$UnirAtualizacoesBuffers,
    [switch]$LiberarBlocosForaDoBloqueio,
    [switch]$AguardarEnvioTexturas,
    [switch]$PrioridadeNormal,
    [switch]$IndiretosCompactos,
    [switch]$DimensionarUploads,
    [ValidateRange(0,1)][double]$NitidezFsr,
    [switch]$DiagnosticoGpu,
    [switch]$Controles,
    [switch]$RotaCompleta,
    [switch]$RotaCarro,
    [switch]$RotaInterativa,
    [switch]$TecladoPc,
    [switch]$GiroCamera,
    [string]$EntradaGravada,
    [switch]$Check,
    [ValidateSet('Balanced','Performance','Clarity')][string]$Preset = 'Balanced',
    [ValidateRange(1536,4096)][int]$TexturasMiB = 2800,
    [ValidateRange(128,1024)][int]$ListasOciosas = 1024,
    [ValidateRange(0,2048)][int]$JanelasReutilizaveisMiB = 256,
    [ValidateRange(2,600)][int]$JanelasGpuOciosasSegundos = 600,
    [ValidateSet(16,32,64)][int]$BlocosEnvioMiB = 64,
    [ValidateSet(1024,2048)][int]$TamanhoTexturas = 1024,
    [ValidateRange(45,600)][int]$AmostraSegundos = 320,
    [ValidateRange(1,5000)][int]$LimiteShaders = 320,
    [ValidateRange(1,6)][int]$Compiladores = 3,
    [switch]$PlanoPreparo,
    [hashtable]$MenuSettings,
    [string]$LogDir
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/Runtime.ps1"

if ($PlanoPreparo -and (!$Preparar -or !$MenuSettings)) { throw 'O plano de preparo exige um perfil do menu.' }
if ($Repreparar -and !$Preparar) { throw 'Use Repreparar junto com Preparar.' }
if ($FilaTexturas -and !$PoolSnapshots) { throw 'Use FilaTexturas junto com PoolSnapshots.' }
if ($ApresentacaoAdiantada -and (!$PoolSnapshots -or $SemFrameGen -or $Preparar)) {
    throw 'A apresentação adiantada exige PoolSnapshots e geração de quadros.'
}
if (($EnvioAntecipado -or $FrameGenParalelo -or $PoolSnapshots -or $TecladoPc) -and !$Controles) {
    throw 'A opção de laboratório usa o motor AMD com controles nativos.'
}

if (!$Check -and (Get-Process -Name $script:LxProcessNames -ErrorAction SilentlyContinue)) {
    throw 'Já existe uma instância do jogo aberta.'
}
if ($RotaInterativa -and (!$ApresentacaoAdiantada -or $Preparar -or $RotaCarro -or $RotaCompleta -or $TrajetoAutomatico -or $MenuSettings)) {
    throw 'Use RotaInterativa com apresentação adiantada e sem outro roteiro.'
}
if ($EntradaGravada -and !$RotaInterativa) {
    throw 'A entrada gravada usa o teste de rota interativa.'
}
if ($TecladoPc -and ($RotaCarro -or $RotaCompleta -or $TrajetoAutomatico)) {
    throw 'A rota gravada usa os controles com os quais foi registrada.'
}
if ($EntradaGravada) {
    $gravacao = Get-Item -LiteralPath $EntradaGravada
    $perfilGravacao = Join-Path $gravacao.DirectoryName 'perfil.json'
    $gravadaComTecladoPc = $false
    if (Test-Path -LiteralPath $perfilGravacao -PathType Leaf) {
        $perfilValores = Get-Content -LiteralPath $perfilGravacao -Raw | ConvertFrom-Json -AsHashtable
        $gravadaComTecladoPc = $perfilValores.JAXE_KBM_PC -eq '1'
    }
    if ([bool]$TecladoPc -ne $gravadaComTecladoPc) {
        throw 'Use o mesmo mapa de teclas da gravação.'
    }
}
if ($GiroCamera -and (!$RotaInterativa -or $EntradaGravada)) {
    throw 'O giro de câmera usa a rota interativa com a partida na varanda.'
}
if ($CacheTexturasRecentes -and !$PoolSnapshots) {
    throw 'A build de texturas recentes usa o reaproveitamento de buffers.'
}
if (($PrioridadeNormal -or $IndiretosCompactos) -and !$MotorEstabilidade) {
    throw 'Esses ajustes usam o motor de estabilidade.'
}
$testarBlocosEnvio = $PSBoundParameters.ContainsKey('BlocosEnvioMiB')
$motorExperimental = $MotorDescritores -or $CacheLigacoesGpu -or $CacheEnderecosTexturas -or
    $LiberarJanelasEmEmergencia -or $AguardarEnvioTexturas -or $testarBlocosEnvio
if ($motorExperimental -and ($MotorEstabilidade -or $DimensionarUploads)) {
    throw 'Selecione apenas um motor experimental.'
}
if ($MotorEstabilidade -or $DimensionarUploads -or $motorExperimental) {
    $MotorQualidade = $true
}
if ($MotorQualidade -and !$Controles) {
    throw 'O motor de qualidade usa os controles nativos.'
}
if ($MotorControlesPc -and (!$MotorQualidade -or $script:LxPortable)) {
    throw 'Use MotorControlesPc com MotorQualidade na instalação local.'
}
if (($MotorTecladoVeiculos -or $MotorFluidez) -and (
    !$MotorQualidade -or $script:LxPortable -or $MotorControlesPc -or $MotorEstabilidade -or
    $DimensionarUploads -or $motorExperimental -or ($MotorTecladoVeiculos -and $MotorFluidez)
)) {
    throw 'Selecione um único motor de laboratório com MotorQualidade na instalação local.'
}
if ($MotorHud -and (
    !$MotorQualidade -or $script:LxPortable -or $MotorControlesPc -or $MotorTecladoVeiculos -or
    $MotorFluidez -or $MotorEstabilidade -or $DimensionarUploads -or $motorExperimental
)) {
    throw 'Selecione o motor HUD com MotorQualidade na instalação local.'
}
if ($IconesAutomaticos -and (!$MotorHud -or !$IconesNativos)) {
    throw 'Use IconesAutomaticos com MotorHud e com a biblioteca dos três dispositivos.'
}
if ($RevisaoHud -and !$IconesAutomaticos) {
    throw 'A revisão de laboratório do HUD exige a opção IconesAutomaticos.'
}
$compararMipmaps = $PSBoundParameters.ContainsKey('RelerMipmapsParciais')
if (($CompilarAreasNovas -or $AguardarTexturaValida -or $compararMipmaps -or $MouseImediato) -and !$MotorFluidez) {
    throw 'Os ajustes de compilação, textura e mouse usam o MotorFluidez.'
}
$compararUniao = $PSBoundParameters.ContainsKey('UnirAtualizacoesBuffers')
if ($compararUniao -and !$LiberarJanelasEmEmergencia) {
    throw 'Use UnirAtualizacoesBuffers com LiberarJanelasEmEmergencia nesta build de teste.'
}
$compararLiberacao = $PSBoundParameters.ContainsKey('LiberarBlocosForaDoBloqueio')
if ($compararLiberacao -and !$MotorHud -and !$MotorFluidez -and (!$LiberarJanelasEmEmergencia -or $compararUniao)) {
    throw 'Use LiberarBlocosForaDoBloqueio com MotorFluidez ou LiberarJanelasEmEmergencia em uma rodada própria.'
}
$ajustarNitidez = $PSBoundParameters.ContainsKey('NitidezFsr')
if ($ajustarNitidez -and (!$MotorQualidade -or ![double]::IsFinite($NitidezFsr))) {
    throw 'Use NitidezFsr com MotorQualidade e um valor de 0 a 1.'
}

$motorName = if ($script:LxPortable) { 'amd-qualidade' }
elseif ($RevisaoHud) { 'amd-avisos-' + $RevisaoHud.ToLowerInvariant() }
elseif ($MotorHud -and $IconesAutomaticos) { 'amd-avisos-automaticos' }
elseif ($MotorHud -and $IconesNativos) { 'amd-hud-nativo' }
elseif ($MotorHud) { 'amd-hud-controles' }
elseif ($MotorFluidez -and $compararMipmaps) { 'amd-streaming-texturas' }
elseif ($MotorFluidez -and $compararLiberacao) { 'amd-memoria-darner' }
elseif ($DimensionarUploads) { 'amd-uploads' }
elseif ($compararLiberacao) { 'amd-liberacao-blocos' }
elseif ($compararUniao) { 'amd-atualizacoes-unidas' }
elseif ($LiberarJanelasEmEmergencia) { 'amd-reuso-seguro' }
elseif ($CacheEnderecosTexturas) { 'amd-enderecos-texturas' }
elseif ($testarBlocosEnvio) { 'amd-blocos-envio' }
elseif ($AguardarEnvioTexturas) { 'amd-texturas-prontas' }
elseif ($CacheLigacoesGpu) { 'amd-ligacoes' }
elseif ($MotorDescritores) { 'amd-descritores' }
elseif ($MotorEstabilidade) { 'amd-estabilidade' }
elseif ($MotorTecladoVeiculos) { 'amd-teclado-veiculos' }
elseif ($MotorFluidez) { 'amd-fluidez-laboratorio' }
elseif ($MotorControlesPc) { 'amd-teclado-pc' }
elseif ($MotorQualidade) { 'amd-qualidade' }
elseif ($CacheTexturasRecentes) { 'amd-texturas-recentes' }
elseif ($RotaInterativa) { 'amd-teste-rota' }
elseif ($ApresentacaoAdiantada) { 'amd-apresentacao' }
elseif ($PoolSnapshots) { 'amd-pool-snapshots' }
elseif ($FrameGenParalelo) { 'amd-fsr-paralelo' }
elseif ($EnvioAntecipado) { 'amd-enviotexturas' }
elseif ($Controles) { 'amd-controles' }
else { 'amd' }
$motor = Join-Path $script:LxMotors $motorName
$manifest = Get-Content -LiteralPath (Join-Path $motor 'verificacao.json') -Raw | ConvertFrom-Json -AsHashtable
$binaryName = if ($Controles) { 'lx_amd.exe' } else { 'lx_amd_jaxe.exe' }
$binary = Join-Path $motor $binaryName
$ffx = Join-Path $motor 'FidelityFX'
foreach ($key in $binaryName,'D3D12/D3D12Core.dll','dxil.dll','FidelityFX/amd_fidelityfx_loader_dx12.dll','FidelityFX/amd_fidelityfx_upscaler_dx12.dll','FidelityFX/amd_fidelityfx_framegeneration_dx12.dll') {
    $file = Join-Path $motor $key
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $manifest[$key]) {
        throw "A integridade do arquivo $key falhou."
    }
}
if ($Check) {
    & $binary --version
    if ($LASTEXITCODE) { throw "Falha na build AMD $LASTEXITCODE." }
    return
}

$settings = if ($MenuSettings) { $MenuSettings } else { New-LxSettings }
if (!$MenuSettings) {
    $settings.Preset = $Preset
    if ($PSBoundParameters.ContainsKey('TexturasMiB')) { $settings.Textures = $TexturasMiB }
}
$title = Get-LxTitle $settings.GamePath
$tableKey = 'JAXE_BCPACK_TABLES'
if ($script:LxPortable) {
    $tablePath = Join-Path $script:LxLocal 'bcpack-tables.bin'
    if (!(Test-Path -LiteralPath $tablePath -PathType Leaf)) {
        throw 'Coloque bcpack-tables.bin na pasta dados. Consulte LEIA-ME.md.'
    }
    if ((Get-FileHash -LiteralPath $tablePath -Algorithm SHA256).Hash -ne '1F1D4760419202BB5672F0C428CE51E456B5D08FBAEC8F371D043FD94E01C36B') {
        throw 'O arquivo bcpack-tables.bin difere da tabela esperada. Consulte LEIA-ME.md.'
    }
}
$scale = switch ($settings.Preset) {
    'Performance' { '0.58' }
    'Clarity' { '0.75' }
    default { '0.67' }
}
$runType = if ($Preparar) { 'AMD-Shaders' } elseif ($MemoriaDireta) { 'AMD-FG3-MemoriaDireta' } elseif ($SemFrameGen) { 'AMD-Nativo' } else { 'AMD-FG3-Serial' }
if ($settings.Preset -ne 'Balanced') { $runType += "-$($settings.Preset)" }
if ($DividirMemoria) { $runType += '-Secoes64MiB' }
if ($JanelasMenores) { $runType += '-Janelas512KiB' }
if ($TexturasEmNiveis) { $runType += '-TexturasEmNiveis' }
if ($EnvioAntecipado) { $runType += '-EnvioAntecipado' }
if ($ApresentacaoSemEspera) { $runType += '-VSyncDesligado' }
if ($BlocosTextura32) { $runType += '-BlocosTextura32MiB' }
if ($MotorHud) { $runType += '-Hud' }
if ($RevisaoHud) { $runType += "-$RevisaoHud" }
if ($TempoTexturasPorQuadroMs) { $runType += "-Texturas${TempoTexturasPorQuadroMs}ms" }
if ($CopiasOrdenadasGpu) { $runType += '-CopiasOrdenadasGpu' }
if ($FrameGenParalelo) { $runType += '-FrameGenParalelo' }
if ($CacheLeituraTexturas) { $runType += '-CacheLeituraTexturas' }
if ($CacheEstadoGpu) { $runType += '-CacheEstadoGpu' }
if ($AgruparHashesGpu) { $runType += '-AgruparHashesGpu' }
if ($LiberarBuffersOciosos) { $runType += '-LiberarBuffersOciosos' }
if ($BuffersDiretos) { $runType += '-BuffersDiretos' }
if ($PoolSnapshots) { $runType += '-PoolSnapshots' }
if ($FilaTexturas) { $runType += '-FilaTexturas' }
if ($ApresentacaoAdiantada) { $runType += '-ApresentacaoAdiantada' }
if ($OrcamentoAdaptativo) { $runType += "-OrcamentoAdaptativo$PercentualVramTexturas" }
if ($DescritoresCompactos) { $runType += '-DescritoresCompactos' }
if ($CacheTexturasRecentes) { $runType += '-CacheTexturasRecentes' }
if ($MotorQualidade) {
    # Deixe espaço no caminho para os arquivos de partida e de diagnóstico.
    # As opções completas vão no perfil.json da rodada.
    $buildLabel = switch ($motorName) {
        'amd-uploads' { 'Uploads' }
        'amd-reuso-seguro' { 'ReusoProtegido' }
        'amd-liberacao-blocos' { if ($LiberarBlocosForaDoBloqueio) { 'LiberacaoBlocos' } else { 'LiberacaoControle' } }
        'amd-atualizacoes-unidas' { if ($UnirAtualizacoesBuffers) { 'AtualizacoesUnidas' } else { 'AtualizacoesControle' } }
        'amd-teclado-pc' { 'TecladoPc' }
        'amd-teclado-veiculos' { 'TecladoVeiculos' }
        'amd-fluidez-laboratorio' { 'Fluidez' }
        'amd-memoria-darner' { if ($LiberarBlocosForaDoBloqueio) { 'DarnerMemoria' } else { 'DarnerControle' } }
        'amd-streaming-texturas' { if ($RelerMipmapsParciais) { 'MipmapsParciais' } else { 'MipmapsControle' } }
        'amd-enderecos-texturas' { 'EnderecosTexturas' }
        'amd-blocos-envio' { "Envio${BlocosEnvioMiB}MiB" }
        'amd-texturas-prontas' { 'TexturasProntas' }
        'amd-ligacoes' { 'Ligacoes' }
        'amd-descritores' { 'Descritores' }
        'amd-estabilidade' { 'Estabilidade' }
        default { 'Qualidade' }
    }
    $runType = "AMD-$buildLabel-$($settings.Preset)"
    if ($ajustarNitidez) {
        $runType += '-RCAS' + $NitidezFsr.ToString('0.###',[Globalization.CultureInfo]::InvariantCulture)
    }
}
if ($DiagnosticoGpu) { $runType += '-DiagnosticoGpu' }
if ($RotaCarro) { $runType += '-RotaCarro' }
if ($RotaInterativa) { $runType += '-RotaInterativa' }
if ($TecladoPc) { $runType += '-TecladoPc' }
if ($CompilarAreasNovas) { $runType += '-Shaders' }
if ($AguardarTexturaValida) { $runType += '-Mips' }
if ($MouseImediato) { $runType += '-Mouse' }
if ($PSBoundParameters.ContainsKey('QuadrosFila')) { $runType += "-Fila$QuadrosFila" }
if ($GiroCamera) { $runType += '-GiroCamera' }
if ($PressaoRam) { $runType += '-PressaoRam' }
if ($LimpezaSincrona) { $runType += '-LimpezaSincrona' }
if ($MultiplicacaoConservadora) { $runType += '-MultiplicacaoConservadora' }
if ($PrioridadeNormal) { $runType += '-PrioridadeNormal' }
if ($IndiretosCompactos) { $runType += '-IndiretosCompactos' }
if ($ListasOciosas -ne 1024) { $runType += "-Listas$ListasOciosas" }
if ($JanelasReutilizaveisMiB -ne 256) { $runType += "-Reuso$JanelasReutilizaveisMiB" }
if ($JanelasGpuOciosasSegundos -ne 600) { $runType += "-JanelasGpu$JanelasGpuOciosasSegundos" }
if ($AgruparFilaTexturas) { $runType += '-LotesTexturas' }
if (!$MenuSettings -and $PSBoundParameters.ContainsKey('TexturasMiB')) { $runType += "-Texturas${TexturasMiB}MiB" }
if ($TamanhoTexturas -ne 1024) { $runType += "-Mip$TamanhoTexturas" }
if ($Controles) { $runType += '-Controles' }
$out = if ($MenuSettings) { $LogDir } else { Join-Path $script:LxLocal ('testes/{0}-{1}' -f (Get-Date -Format 'yyyyMMdd-HHmmssfff'),$runType) }
$save = if ($MenuSettings -or $Preparar) { Join-Path $script:LxLocal 'partida-amd' } else { Join-Path $out 'save' }
$cache = Join-Path $script:LxLocal $(if ($MotorHud) { 'cache-amd-hud' } else { 'cache-amd' })
$memory = Join-Path $script:LxLocal 'memoria-amd'
$pipelines = Join-Path $cache 'pipelines'
$null = New-Item -ItemType Directory -Path $out,$memory,$pipelines -Force
if (!$Preparar) {
    if ($script:LxPortable) { $null = New-Item -ItemType Directory -Path $save -Force }
    else { Initialize-LxSave $save (Join-Path $script:LxFallback 'Jogo-Belobug-PosPrologo') }
}

$previousBook = if ($MotorHud) { Join-Path $script:LxLocal 'cache-amd/pipelines' }
else { Join-Path $title.Directory 'cache/pipelines' }
foreach ($entry in 'known-pipelines.bin','known-shaders.bin','early-pipelines.txt') {
    $old = Join-Path $previousBook $entry
    $new = Join-Path $pipelines $entry
    if ((Test-Path -LiteralPath $old -PathType Leaf) -and !(Test-Path -LiteralPath $new -PathType Leaf)) {
        Copy-Item -LiteralPath $old -Destination $new
    }
}

$envForAmd = @{
    JAXE_GAME_DIR = $title.Directory
    JAXE_DATA_DIR = $save
    JAXE_CACHE_DIR = $cache
    JAXE_FIDELITYFX_DIR = $ffx
    JAXE_DXIL = Join-Path $motor 'dxil.dll'
    JAXE_FILE_PHYSICAL_DIR = $memory
    JAXE_D3D12_ADAPTER = 'AMD Radeon RX 7600'
    JAXE_DISPLAY_MODE = '1920x1080'
    JAXE_WINDOW_MODE = 'borderless'
    JAXE_FSR_PC = '1'
    JAXE_FFX_SCALE = $scale
    JAXE_FIDELITYFX_FRAMEGEN = if ($SemFrameGen -or $Preparar -or !$settings.FrameGen) { '0' } else { '1' }
    JAXE_FRAMEGEN_AHEAD = '0'
    JAXE_FRAMEGEN_HUDLESS = '1'
    JAXE_FRAME_INTERVAL_MS = if ($SemTetoNativo) { '0' } else { '33.333' }
    JAXE_TEXTURE_MAX = [string]$TamanhoTexturas
    JAXE_TEXTURE_BUDGET_MB = [string]$settings.Textures
    JAXE_SHOW_AFTER = '1'
    JAXE_KEEP_SHOWN = '2'
    JAXE_TEXTURE_STAGE_MS = '8'
    JAXE_TEXTURE_CATCHUP = '0'
    JAXE_PLACED_RECLAIM = '1'
    JAXE_FILE_PHYSICAL = if ($MemoriaDireta) { '0' } else { '1' }
    JAXE_RESIDENCY = '1'
    JAXE_ALLOCATOR_CAP_MB = '512'
    JAXE_LIST_IDLE_MOST = [string]$ListasOciosas
    JAXE_LIST_IDLE_TRIM_S = '60'
    JAXE_STAGING_MAX_MB = '96'
    JAXE_SEND_SPARE_MB = '256'
    JAXE_CARD_BUFFERS_MB = '768'
    JAXE_CARD_WINDOWS_MB = '768'
    JAXE_CARD_ROOM_FOR_TARGETS_MB = '2560'
    JAXE_PORT_CONSTANTS = '1'
    JAXE_PORT_CBV = '1'
    JAXE_PORT_GUARD = '1'
    JAXE_PORT_DESCRIPTORS = '1'
    JAXE_PORT_JOURNAL = '1'
    JAXE_WC_NO_BACK = '1'
    JAXE_WC_KEEP_STORES = '1'
    JAXE_BURY_LAG = '4'
    JAXE_PIPELINE_WORKERS = '4'
    JAXE_THIN = '1'
    JAXE_THIN_THREADS = '8'
    JAXE_LAND_THREADS = '4'
    JAXE_SUBMIT_FRAMES = [string]$QuadrosFila
    JAXE_RELAY = '2'
    JAXE_RELAY_COPY = '1'
    JAXE_JOIN_COPIES = '1'
    JAXE_PANEL = if ($settings.Panel) { '1' } else { '0' }
    JAXE_SKIP_INTRO = '1'
    JAXE_LOG = 'warn,jaxe_gpu::host=info,jaxe_gpu::framegen=info,jaxe_hle::modules::fidelityfx=info'
    JAXE_FRAME_TIMES_FILE = Join-Path $out 'quadros.csv'
}
if ($script:LxPortable) {
    $envForAmd.Remove('JAXE_D3D12_ADAPTER')
    $envForAmd[$tableKey] = $tablePath
}
if ($DividirMemoria) {
    $envForAmd.JAXE_SECTION_MB = '64'
    $envForAmd.JAXE_LOG += ',jaxe_hle::modules::xmem=info'
}
if ($JanelasMenores) { $envForAmd.JAXE_WINDOW_KB = '512' }
if ($JanelasReutilizaveisMiB -ne 256) { $envForAmd.JAXE_WINDOW_SPARE_MB = [string]$JanelasReutilizaveisMiB }
if ($JanelasGpuOciosasSegundos -ne 600) { $envForAmd.JAXE_CARD_WINDOW_IDLE_MS = [string]($JanelasGpuOciosasSegundos * 1000) }
if ($UnirAtualizacoesBuffers) { $envForAmd.JAXE_JOIN_REFRESHES = '1' }
if ($LiberarBlocosForaDoBloqueio) { $envForAmd.JAXE_POOL_DROP_UNLOCKED = '1' }
if ($TexturasEmNiveis) {
    $envForAmd.JAXE_LEVELS_ON_DEMAND = '1'
    $envForAmd.JAXE_LOG += ',jaxe_gpu::tiles=info'
}
if ($EnvioAntecipado) {
    $envForAmd.JAXE_UPLOAD_AHEAD = '1'
    $envForAmd.JAXE_LOG += ',jaxe_gpu::texture::ahead=info'
}
if ($ApresentacaoSemEspera) { $envForAmd.JAXE_VSYNC = '0' }
if ($BlocosTextura32) { $envForAmd.JAXE_TEXTURE_BLOCK_MB = '32' }
if ($MotorHud -and !$Preparar) { $envForAmd.JAXE_CONTROL_HINTS = if ($IconesAutomaticos) { '0' } else { '1' } }
if ($MotorHud) {
    $envForAmd.JAXE_LOG += ',lx_amd::control_hud=info,jaxe_hle::modules::dstorage::control_glyphs=info,jaxe_gpu::resource=info'
}
if ($MotorHud -and $IconesNativos -and !$Preparar) {
    if (!(Test-Path -LiteralPath $IconesNativos -PathType Leaf)) { throw 'Arquivo dos ícones nativos indisponível.' }
    $envForAmd.JAXE_CONTROL_GLYPHS_FILE = (Get-Item -LiteralPath $IconesNativos).FullName
    if ($IconesAutomaticos) { $envForAmd.JAXE_CONTROL_GLYPHS_AUTO = '1' }
}
if ($TempoTexturasPorQuadroMs) { $envForAmd.JAXE_TEXTURE_FRAME_BUDGET_MS = [string]$TempoTexturasPorQuadroMs }
if ($RevisaoHud -eq 'Buffers') { $envForAmd.JAXE_INDIRECT_BUDGET_HEAPS = '1' }
if ($RevisaoHud -in 'Darner','Nextena') {
    $envForAmd.JAXE_SCREEN_EARLY = if ($PriorizarPipelinesConhecidos) { '1' } else { '0' }
    $envForAmd.JAXE_PIPELINE_WAIT_LOG = '1'
    $envForAmd.JAXE_LOG += ',phase2_prof=info,jaxe_gpu::pipeline::make=info'
}
if ($RevisaoHud -eq 'Nextena') { $envForAmd.JAXE_TEXTURE_PRESCAN_US = '2000' }
if ($CopiasOrdenadasGpu) {
    $envForAmd.JAXE_CARD_STEPS = '2'
    $envForAmd.JAXE_PLACED_ORDER = '1'
}
if ($FrameGenParalelo) { $envForAmd.JAXE_FRAMEGEN_ASYNC_COMPUTE = '1' }
if ($CacheLeituraTexturas) { $envForAmd.JAXE_RO_TEX_FAST = '1' }
if ($CacheEstadoGpu) { $envForAmd.JAXE_THIN_STATE_CACHE = '1' }
if ($AgruparHashesGpu) { $envForAmd.JAXE_CARD_REHASH_RUNS = '1' }
if ($LiberarBuffersOciosos) { $envForAmd.JAXE_SWEEP_WEAK = '1' }
if ($BuffersDiretos) { $envForAmd.JAXE_PORT_ALL = '1' }
if ($AgruparAtualizacoesBuffers) { $envForAmd.JAXE_CLOSED_PLAN = '1' }
if ($FilaTexturas) { $envForAmd.JAXE_BOUNDED_TEXTURE_ORDER = '1' }
if ($AgruparFilaTexturas) { $envForAmd.JAXE_TEX_BATCH = '1' }
if ($CacheLigacoesGpu) { $envForAmd.JAXE_CACHE_LIST_BINDINGS = '1' }
if ($CacheEnderecosTexturas) { $envForAmd.JAXE_PLACED_RECENT_LARGE = '1' }
if ($AguardarEnvioTexturas) { $envForAmd.JAXE_WAIT_FIRST_TEXTURE_UPLOAD = '1' }
if ($testarBlocosEnvio) { $envForAmd.JAXE_STAGING_BLOCK_MB = [string]$BlocosEnvioMiB }
if ($ApresentacaoAdiantada) { $envForAmd.JAXE_FRAMEGEN_AHEAD = '1' }
if ($OrcamentoAdaptativo) {
    $envForAmd.JAXE_TEXTURE_BUDGET_MB = 'auto'
    $envForAmd.JAXE_TEXTURE_ROOM_PERCENT = [string]$PercentualVramTexturas
}
if ($PressaoRam) {
    $envForAmd.JAXE_PRESSURE_PHYSICAL = '1'
    $envForAmd.JAXE_LOG += ',jaxe_gpu::residency=info'
}
if ($LimpezaSincrona) { $envForAmd.JAXE_SWEEP_ASYNC = '0' }
if ($MultiplicacaoConservadora) {
    # Preserve the other RDNA paths and compare the legacy multiply with full zero guards.
    $envForAmd.JAXE_RDNA_FLOAT = '13'
}
if ($PrioridadeNormal) {
    $envForAmd.JAXE_TITLE_PRIORITY_MAX = '0'
    $envForAmd.JAXE_LOG += ',jaxe_hle::modules::kernel=info'
}
if ($IndiretosCompactos) { $envForAmd.JAXE_COMPACT_INDIRECT = '1' }
if ($DimensionarUploads) {
    $envForAmd.JAXE_SEND_SIZED = '1'
    $envForAmd.JAXE_LOG += ',jaxe_gpu::host::send=info'
}
if ($DescritoresCompactos) { $envForAmd.JAXE_THIN_FLAT_VIEWS = '1' }
if ($MotorFluidez) {
    $envForAmd.JAXE_PIPELINE_PREFETCH_NEW = if ($CompilarAreasNovas) { '1' } else { '0' }
    $envForAmd.JAXE_TEXTURE_UPLOAD_READY = if ($AguardarTexturaValida) { '1' } else { '0' }
    $envForAmd.JAXE_TEXTURE_REFRESH_MAPPED = if ($RelerMipmapsParciais) { '1' } else { '0' }
    $envForAmd.JAXE_MOUSE_DIRECT = if ($MouseImediato) { '1' } else { '0' }
}
if ($CompilarAreasNovas) { $envForAmd.JAXE_LOG += ',jaxe_gpu::pipeline::make=debug' }
if ($MotorFluidez -and $compararLiberacao) { $envForAmd.JAXE_LOG += ',jaxe_gpu::pool=debug' }
if ($PSBoundParameters.ContainsKey('QuadrosFila')) {
    $envForAmd.JAXE_SUBMIT_TRACE = '1'
    $envForAmd.JAXE_LOG += ',jaxe_gpu::queue::behind=info'
}
if ($ajustarNitidez) {
    $envForAmd.JAXE_FSR_PC_SHARPNESS = $NitidezFsr.ToString([Globalization.CultureInfo]::InvariantCulture)
}
if ($DiagnosticoGpu) {
    $envForAmd.JAXE_DROP_LOG = '1'
    $envForAmd.JAXE_PHASE2_PROFILE = '1'
    $envForAmd.JAXE_LOG += ',phase2_prof=info'
}
if ($Controles) {
    $usarTecladoPc = $TecladoPc -or !($RotaCompleta -or $RotaCarro -or $TrajetoAutomatico -or $RotaInterativa)
    if ($usarTecladoPc) {
        $envForAmd.JAXE_KBM_PC = '1'
        if (!$Preparar) { $envForAmd.JAXE_ONE_PAD = '1' }
    }
    $envForAmd.JAXE_LIBRARY = '1'
    $envForAmd.JAXE_LIBRARY_STORE_LATER = '1'
    $envForAmd.JAXE_LIBRARY_SAVE_S = '60'
    $envForAmd.JAXE_PIPELINE_BOOK = '1'
    $envForAmd.JAXE_LOG += ',jaxe_hle::modules::gameinput=info,jaxe_gpu::pipeline::library=info'
}
if ($MotorTecladoVeiculos -or $MotorFluidez -or $MotorHud) { $envForAmd.JAXE_LOG += ',jaxe::run::vehicle_input=info' }
if ($TrajetoAutomatico -and !$Preparar) {
    $envForAmd.JAXE_KEYS = '6-7:Enter,14-15:Enter,22-24:Enter,100-102:d,104-107:w,108-110:l,112-114:w,116-118:a,120-124:w,127-129:d,132-135:w,138-140:y,142-149:c'
}
if ($RotaInterativa) {
    $envForAmd.JAXE_KEYS = '6-7:Enter,14-15:Enter,22-24:Enter'
    $envForAmd.JAXE_TEST_KEYS_FILE = Join-Path $out 'comando.txt'
}
if ($GiroCamera) {
    $envForAmd.JAXE_LOOK_RIGHT = '95:0.55'
}
if ($EntradaGravada) {
    $entries = @(Import-Csv -LiteralPath $EntradaGravada)
    if (!$entries.Count) { throw 'A entrada gravada está vazia.' }
    $culture = [Globalization.CultureInfo]::InvariantCulture
    $schedule = [Collections.Generic.List[string]]::new()
    $schedule.Add($envForAmd.JAXE_KEYS)
    $start = if ($TecladoPc) { [double]::Parse($entries[0].FrameTimeSec,$culture) } else { 92.0 }
    if (![double]::IsFinite($start) -or $start -lt 0) { throw 'O início da entrada gravada é inválido.' }
    for ($i = 0; $i -lt $entries.Count; $i++) {
        $entry = $entries[$i]
        $hold = [int]$entry.HoldMs
        $keys = ([string]$entry.Keys) -split ','
        $invalidKeys = @($keys -notmatch '^(?:[a-zA-Z0-9]|Enter|Esc|Tab|Back|Up|Down|Left|Right|Space|Shift)$')
        if ($hold -lt 100 -or $hold -gt 4000 -or $invalidKeys.Count) {
            throw "Comando gravado inválido na linha $($i + 2)."
        }
        $end = $start + $hold / 1000.0
        $from = $start.ToString('F3',$culture)
        $to = $end.ToString('F3',$culture)
        foreach ($key in $keys) { $schedule.Add("${from}-${to}:${key}") }
        if ($i + 1 -lt $entries.Count) {
            $pause = [double]::Parse($entries[$i + 1].FrameTimeSec,$culture) - [double]::Parse($entry.FrameTimeSec,$culture)
            if (![double]::IsFinite($pause)) { throw "Tempo inválido na linha $($i + 3)." }
            $step = if ($TecladoPc) { $pause } else { [math]::Min(6.0,$pause) }
            $start += [math]::Max($end - $start + 1.50, $step)
        }
    }
    $envForAmd.JAXE_KEYS = $schedule -join ','
}
if (($RotaCompleta -or $RotaCarro) -and !$Preparar) {
    $routeName = if ($RotaCarro) { 'RotaRX580-ClocksContinuos-20261128-220755' }
    else { 'Arvores-RotaVistasPrivadas-20261128-133207' }
    $route = Join-Path $script:LxFallback $routeName
    $moves = @(Import-Csv -LiteralPath (Join-Path $route 'comandos.csv') | Select-Object -Skip 1)
    $hz = [long](Get-Content -LiteralPath (Join-Path $route 'frequencia-qpc.txt') -Raw)
    $schedule = [Collections.Generic.List[string]]::new()
    $schedule.Add('6-7:Enter,14-15:Enter,22-24:Enter')
    $culture = [Globalization.CultureInfo]::InvariantCulture
    $position = 76.0
    for ($i = 0; $i -lt $moves.Count; $i++) {
        $move = $moves[$i]
        $finish = $position + [int]$move.duracao_ms / 1000.0
        $firstSecond = $position.ToString('F3',$culture)
        $lastSecond = $finish.ToString('F3',$culture)
        foreach ($key in ($move.tecla -split '\+')) {
            $schedule.Add("${firstSecond}-${lastSecond}:${key}")
        }
        if ($i + 1 -lt $moves.Count) {
            $gap = ([long]$moves[$i + 1].inicio_qpc - [long]$move.inicio_qpc) / $hz
            $position += [math]::Max($finish - $position + 0.22, [math]::Min(8.5,$gap))
        }
    }
    $envForAmd.JAXE_KEYS = $schedule -join ','
    if ($moves.Count -and !$PSBoundParameters.ContainsKey('AmostraSegundos')) {
        $AmostraSegundos = [Math]::Max($AmostraSegundos, [int][Math]::Ceiling($finish + 10.0))
    }
}
$envForAmd | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $out 'perfil.json')

if ($Repreparar) {
    $done = Join-Path $pipelines 'warm-done.txt'
    if (Test-Path -LiteralPath $done -PathType Leaf) {
        Copy-Item -LiteralPath $done -Destination (Join-Path $out 'warm-done-anterior.txt')
        Clear-Content -LiteralPath $done
    }
}
if ($PlanoPreparo) { return @{Profile=$envForAmd; Binary=$binary; Exe=$title.Exe} }
$engineArgs = if ($Preparar) { @('warm','--used','--jobs',[string]$Compiladores,'--limit',[string]$LimiteShaders) }
else { @('run',('"' + $title.Exe + '"'),'--execute','--console','series-s') }
$run = Start-LxTool $envForAmd $out $engineArgs $binary
if ($MenuSettings) { return $run }
Write-Host "$runType em $out"
[IO.File]::WriteAllText((Join-Path $out 'pid.txt'), [string]$run.Id)
if (!$Preparar) {
    $until = [DateTime]::UtcNow.AddSeconds($AmostraSegundos)
    try {
        while (!$run.HasExited -and [DateTime]::UtcNow -lt $until) {
            $sample = [pscustomobject]@{
                Time = [DateTimeOffset]::Now
                Window = $run.MainWindowTitle
                WorkingSetMiB = [math]::Round($run.WorkingSet64 / 1MB)
                PrivateMiB = [math]::Round($run.PrivateMemorySize64 / 1MB)
            }
            $sample | Export-Csv -LiteralPath (Join-Path $out 'memoria.csv') -Append -NoTypeInformation
            Start-Sleep -Seconds 3
            $run.Refresh()
        }
        if ($run.HasExited -and $run.ExitCode -ne 0) {
            throw "A sessão AMD encerrou com código $($run.ExitCode)."
        }
    } finally {
        if (!$run.HasExited) {
            [IO.File]::WriteAllText((Join-Path $out 'encerramento.txt'), 'Fim do período de coleta. Encerramento solicitado pelo roteiro.')
            [void]$run.CloseMainWindow()
            if (!$run.WaitForExit(15000)) {
                Stop-Process -InputObject $run
                if (!$run.WaitForExit(15000)) { throw 'A instância de teste segue em encerramento.' }
            }
        }
    }
} else {
    $run.WaitForExit()
    if ($run.ExitCode -ne 0) { throw "A preparação encerrou com código $($run.ExitCode)." }
}
