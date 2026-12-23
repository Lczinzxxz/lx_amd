param(
    [switch]$Check, [string]$PreviewPath, [switch]$Laboratorio, [switch]$Amd,
    [switch]$Belobug, [switch]$AmdAnterior, [switch]$AmdTeste, [switch]$AmdHud,
    [ValidateRange(0,50)][int]$TempoTexturasPorQuadroMs = 0
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/Runtime.ps1"
if ((($Amd -or $AmdAnterior) -and ($Laboratorio -or $Belobug)) -or ($Belobug -and $Laboratorio)) {
    throw 'Escolha um motor por vez.'
}
if ($AmdTeste -and ($Laboratorio -or $Belobug -or $AmdAnterior)) {
    throw 'Escolha um motor por vez.'
}
if ($AmdHud -and ($Laboratorio -or $Belobug -or $AmdAnterior -or $AmdTeste -or $script:LxPortable)) {
    throw 'Escolha apenas o motor HUD na instalação local.'
}
$iconesAutomaticos = Join-Path $script:LxLocal 'icones/lx-automatico-estilo-mandy.gfx'
$motorAutomatico = Join-Path $script:LxMotors 'amd-avisos-automaticos/lx_amd.exe'
$avisosAutomaticos = $AmdHud -and (Test-Path -LiteralPath $iconesAutomaticos -PathType Leaf) -and
    (Test-Path -LiteralPath $motorAutomatico -PathType Leaf)
$Amd = !$Belobug -and !$Laboratorio
$nativeControls = $Amd -and !$AmdAnterior
$controlesQualidade = $nativeControls -and !$script:LxPortable -and !$AmdTeste -and
    (Test-Path -LiteralPath (Join-Path $script:LxMotors 'amd-teclado-pc/verificacao.json') -PathType Leaf)
$nitidezAmd = 0.35
$texturasNitidez = 2048
if ($Amd) { $script:LxSettings = Join-Path $script:LxLocal 'perfil-amd.json' }
if ($Laboratorio) {
    $script:LxSettings = Join-Path $script:LxLocal 'perfil-laboratorio.json'
    $script:LxSave = Join-Path $script:LxLocal 'partida-laboratorio'
}

if ($Check) {
    if ($AmdHud) {
        $icones = Join-Path $script:LxLocal 'icones/mandy-playstation.gfx'
        $opcoes = if (Test-Path -LiteralPath $icones -PathType Leaf) { @{IconesNativos=$icones} } else { @{} }
        if ($avisosAutomaticos) { $opcoes = @{IconesNativos=$iconesAutomaticos; IconesAutomaticos=$true} }
        & "$PSScriptRoot/Testar-AMD.ps1" -Check -Controles -MotorQualidade -MotorHud -NitidezFsr $nitidezAmd -TamanhoTexturas $texturasNitidez @opcoes
        return
    }
    if ($Amd) {
        if ($script:LxPortable) {
            & "$PSScriptRoot/Testar-AMD.ps1" -Check -Controles -MotorQualidade -NitidezFsr $nitidezAmd -TamanhoTexturas $texturasNitidez
            return
        }
        & "$PSScriptRoot/Testar-AMD.ps1" -Check -Controles:$nativeControls -PoolSnapshots:$AmdTeste -ApresentacaoAdiantada:$AmdTeste
        if ($AmdTeste) {
            & "$PSScriptRoot/Testar-AMD.ps1" -Check -Controles -PoolSnapshots -ApresentacaoAdiantada -CacheTexturasRecentes
        }
        if ($nativeControls) {
            & "$PSScriptRoot/Testar-AMD.ps1" -Check -Controles -MotorQualidade -MotorControlesPc:$controlesQualidade -NitidezFsr $nitidezAmd -TamanhoTexturas $texturasNitidez
        }
        return
    }
    Assert-LxRuntime -Laboratorio:$Laboratorio
    $expected = @{Reference='0.58'; Balanced='0.58'; Performance='0.50'; Clarity='0.67'}
    foreach ($preset in $expected.Keys) {
        $settings = New-LxSettings
        $settings.Preset = $preset
        $plan = New-LxLaunch $settings -Laboratorio:$Laboratorio
        $options = $plan.Profile
        if ($options.VICTORY_FFX_SCALE -ne $expected[$preset] -or $options.VICTORY_TEXTURE_BUDGET_MB -ne '2800') {
            throw "Parâmetros do perfil $preset incorretos."
        }
        if (!$Laboratorio -and ($plan.Binary -ne $script:LxReferenceExe -or $options.ContainsKey('VICTORY_POOL_TIGHT'))) {
            throw 'O modo de retorno precisa usar o perfil de referência.'
        }
    }
    & $plan.Binary --version
    if ($LASTEXITCODE) { throw "Falha no executável $LASTEXITCODE." }
    Write-Output 'Perfis e integridade verificados.'
    return
}

Add-Type -AssemblyName PresentationFramework
Add-Type -AssemblyName System.Windows.Forms
$xaml = [xml][IO.File]::ReadAllText((Join-Path $PSScriptRoot 'Menu.xaml'))
$reader = [Xml.XmlNodeReader]::new($xaml)
try { $menu = [Windows.Markup.XamlReader]::Load($reader) } finally { $reader.Close() }
$controls = @{}
foreach ($name in 'EngineInfo','PreviousTextureRule','FeatureStatus','GamePath','Preset','TextureBudget','PanelEnabled','FrameGen','RamReserve','CompactBuffers','TightTextures','RunStatus','Browse','Logs','Save','Play','Warm','WarmFull','InputHelp') {
    $controls[$name] = $menu.FindName($name)
}
if ($Amd) {
    $controls.EngineInfo.Text = if ($script:LxPortable) { 'AMD · Windows x64 · prévia portátil' }
    elseif ($AmdAnterior) { 'RX 7600 · motor AMD anterior' }
    elseif ($avisosAutomaticos) { 'RX 7600 · avisos de controle automáticos' }
    elseif ($AmdHud) { 'RX 7600 · HUD de controles · F4 no jogo' }
    elseif ($AmdTeste) { 'RX 7600 · AMD em teste' }
    else { 'RX 7600 · motor AMD' }
    $controls.FrameGen.Visibility = [Windows.Visibility]::Visible
    $controls.FeatureStatus.Text = '1080p · texturas até 1024 · ray tracing desligado'
    $controls.Preset.Items[0].Content = 'Equilíbrio · 67%'
    $controls.Preset.Items[1].Content = 'Desempenho · 58%'
    if ($nativeControls) {
        $controls.Preset.Items[2].Tag = 'ClarityFsr'
        $controls.Preset.Items[2].Content = 'Nitidez FSR · 58%'
        $controls.Preset.Items[2].ToolTip = 'Saída em 1080p com nitidez FSR de 35%.'
        $controls.Preset.Add_SelectionChanged({
            $limiteTexturas = if ($controls.Preset.SelectedItem.Tag -eq 'ClarityFsr') { $texturasNitidez } else { 1024 }
            $controls.FeatureStatus.Text = "1080p · texturas até $limiteTexturas · ray tracing desligado"
        })
    } else {
        $controls.Preset.Items[2].Content = 'Nitidez · 75%'
    }
}
if ($nativeControls) { $controls.InputHelp.Visibility = [Windows.Visibility]::Visible }
if ($Laboratorio) { $controls.EngineInfo.Text = 'RX 7600 · Laboratório' }
else {
    foreach ($name in 'PreviousTextureRule') {
        $controls[$name].Visibility = [Windows.Visibility]::Collapsed
    }
}

try { $settings = Read-LxSettings } catch {
    $settings = New-LxSettings
    $controls.RunStatus.Text = 'Usei o perfil padrão. Salve para substituir a configuração inválida.'
}
$controls.GamePath.Text = $settings.GamePath
$controls.TextureBudget.Text = [string]$settings.Textures
$controls.PanelEnabled.IsChecked = $settings.Panel
$controls.FrameGen.IsChecked = $settings.FrameGen
$controls.RamReserve.IsChecked = $settings.StagingReserve
$controls.CompactBuffers.IsChecked = $settings.CompactIndirect
$controls.TightTextures.IsChecked = $settings.TightTexturePool
if (!$Laboratorio -and $settings.Preset -eq 'Reference') { $settings.Preset = 'Balanced' }
if ($nativeControls -and $settings.Preset -eq 'Clarity') { $settings.Preset = 'ClarityFsr' }
if (!$nativeControls -and $settings.Preset -eq 'ClarityFsr') { $settings.Preset = 'Balanced' }
$controls.Preset.SelectedItem = @($controls.Preset.Items | Where-Object Tag -eq $settings.Preset)[0]
$script:ActiveRun = $null
$script:Warming = $false
$script:LastLog = $null

function Get-MenuSettings {
    [int]$budget = 0
    if (![int]::TryParse($controls.TextureBudget.Text, [ref]$budget) -or $budget -lt 1536 -or $budget -gt 4096) {
        $null = $controls.TextureBudget.Focus()
        throw 'Informe um orçamento de texturas entre 1536 e 4096 MiB.'
    }
    @{
        GamePath = $controls.GamePath.Text.Trim()
        Preset = [string]$controls.Preset.SelectedItem.Tag
        Textures = $budget
        Panel = [bool]$controls.PanelEnabled.IsChecked
        FrameGen = [bool]$controls.FrameGen.IsChecked
        StagingReserve = [bool]$controls.RamReserve.IsChecked
        CompactIndirect = [bool]$controls.CompactBuffers.IsChecked
        TightTexturePool = [bool]$controls.TightTextures.IsChecked
    }
}

function Set-MenuStatus([string]$Message, [bool]$Failed = $false) {
    $controls.RunStatus.Text = $Message
    $controls.RunStatus.Foreground = if ($Failed) { [Windows.Media.Brushes]::LightPink } else { $menu.FindResource('Muted') }
}

$controls.Browse.Add_Click({
    $picker = [Windows.Forms.FolderBrowserDialog]::new()
    try {
        $picker.Description = 'Selecione a pasta que contém o executável do jogo.'
        $folder = ([string]$controls.GamePath.Text).Trim()
        if ($folder -and (Test-Path -LiteralPath $folder -PathType Container -ErrorAction SilentlyContinue)) {
            $picker.SelectedPath = $folder
        }
        if ($picker.ShowDialog() -eq [Windows.Forms.DialogResult]::OK) { $controls.GamePath.Text = $picker.SelectedPath }
    } finally { $picker.Dispose() }
})

$controls.Save.Add_Click({
    try {
        $value = Get-MenuSettings
        $null = Get-LxTitle $value.GamePath
        Save-LxSettings $value
        Set-MenuStatus 'Perfil salvo.'
    } catch { Set-MenuStatus $_.Exception.Message $true }
})

$controls.Logs.Add_Click({
    $folder = if ($script:LastLog) { $script:LastLog } else { Join-Path $script:LxLocal 'logs' }
    $null = New-Item -ItemType Directory -Path $folder -Force
    Start-Process -FilePath (Join-Path $env:SystemRoot 'explorer.exe') -ArgumentList ('"' + $folder + '"')
})

$controls.InputHelp.Add_Click({
    $freioBuzina = if ($script:LxPortable -or ($controlesQualidade -and $controls.Preset.SelectedItem.Tag -eq 'ClarityFsr')) {
        ' Espaço aciona o freio de mão e E buzina.'
    } else { ' Q aciona o freio de mão e Ctrl buzina.' }
    $layout = @"
WASD para andar ou dirigir. Shift corre, Espaço pula e F entra ou sai do veículo.
No carro, W acelera, S freia e A/D viram.$freioBuzina
F2 alterna o controle da câmera pelo mouse. Botão direito mira, esquerdo atira e Esc pausa.

Conecte o DualSense por USB ou Bluetooth. Nos comandos exibidos pelo jogo, X do DualSense corresponde a A e círculo corresponde a B.
"@
    $null = [Windows.MessageBox]::Show($menu, $layout, 'Controles do lx_amd', [Windows.MessageBoxButton]::OK, [Windows.MessageBoxImage]::Information)
})

$timer = [Windows.Threading.DispatcherTimer]::new()
$timer.Interval = [TimeSpan]::FromMilliseconds(600)
$timer.Add_Tick({
    if (!$script:ActiveRun) { return }
    if (!$script:ActiveRun.HasExited) {
        if ($script:ShaderPreparation) {
            $phase = $script:ShaderPreparation.Stage
            $output = Get-LxShaderPhaseOutput $script:ShaderPreparation
            if ($phase -eq 'Shaders') {
                $found = $output | Select-String -Pattern '^(\d+) shaders in the cache' | Select-Object -Last 1
                if ($found) { Set-MenuStatus "Traduzindo shaders do jogo. $($found.Matches[0].Groups[1].Value) no cache." }
            } else {
                $count = $output | Select-String -Pattern '^(\d+) of (\d+),' | Select-Object -Last 1
                if ($count) {
                    $made = [int]$count.Matches[0].Groups[1].Value
                    $total = [int]$count.Matches[0].Groups[2].Value
                    Set-MenuStatus "Preparando pipelines. $made de $total."
                }
            }
        }
        return
    }
    $code = $script:ActiveRun.ExitCode
    $script:ActiveRun.Dispose()
    $script:ActiveRun = $null
    if ($script:ShaderPreparation) {
        try {
            $preparation = $script:ShaderPreparation
            if ($code -ne 0) { throw "O preparo em $($preparation.Stage) encerrou com código $code. Veja os Logs." }
            if ($preparation.Stage -eq 'Shaders') {
                Complete-LxShaderTranslation $preparation
                if ($preparation.HasCatalog) {
                    $preparation.Stage = 'Pipelines'
                    $script:ActiveRun = Start-LxShaderPhase $preparation
                    Set-MenuStatus 'Compilando pipelines registrados nesta placa de vídeo…'
                    return
                }
            }
            Set-MenuStatus (Get-LxShaderResult $preparation)
        } catch { Set-MenuStatus $_.Exception.Message $true }
        $script:ShaderPreparation = $null
    } elseif ($code -eq 0) {
        if ($script:Warming) { Set-MenuStatus 'Consulte o resultado da preparação em Logs.' }
        else { Set-MenuStatus 'Jogo encerrado.' }
    } else { Set-MenuStatus "O processo encerrou com código $code. Veja os Logs." $true }
    $timer.Stop()
    $controls.Play.IsEnabled = $true
    $controls.Warm.IsEnabled = $true

    $controls.WarmFull.IsEnabled = $true
})

function Start-MenuTask([bool]$Warm, [bool]$CatalogoCompleto = $false) {
    try {
        if (Get-Process -Name $script:LxProcessNames -ErrorAction SilentlyContinue) {
            throw 'Já existe uma instância do jogo aberta.'
        }
        $value = Get-MenuSettings
        $null = Get-LxTitle $value.GamePath
        Save-LxSettings $value
        $script:LastLog = Join-Path $script:LxLocal ('logs/' + (Get-Date -Format 'yyyyMMdd-HHmmssfff'))
        if ($Amd) {
            $perfilAmd = $value
            $argumentosImagem = @{}
            $perfilNitidez = $nativeControls -and $value.Preset -eq 'ClarityFsr'
            if ($perfilNitidez) {
                $perfilAmd = $value.Clone()
                $perfilAmd.Preset = 'Performance'
                $argumentosImagem = @{
                    MotorQualidade = $true
                    MotorControlesPc = $controlesQualidade
                    NitidezFsr = $nitidezAmd
                    TamanhoTexturas = $texturasNitidez
                }
            }
            if ($AmdHud) {
                $argumentosImagem.MotorQualidade = $true
                $argumentosImagem.MotorControlesPc = $false
                $argumentosImagem.MotorHud = $true
                $argumentosImagem.LiberarBlocosForaDoBloqueio = $true
                $icones = Join-Path $script:LxLocal 'icones/mandy-playstation.gfx'
                if (Test-Path -LiteralPath $icones -PathType Leaf) { $argumentosImagem.IconesNativos = $icones }
                if ($avisosAutomaticos) {
                    $argumentosImagem.IconesNativos = $iconesAutomaticos
                    $argumentosImagem.IconesAutomaticos = $true
                }
            }
            $nitidezAtiva = $perfilNitidez -and !$Warm
            $otimizar = $AmdTeste -or $nitidezAtiva
            $testarApresentacao = $otimizar -and !$Warm -and $value.FrameGen
            $testarMemoria = $nitidezAtiva -or ($testarApresentacao -and $value.Preset -eq 'Performance')
            $task = & "$PSScriptRoot/Testar-AMD.ps1" -MenuSettings $perfilAmd -LogDir $script:LastLog `
                -MemoriaDireta -Preparar:$Warm -Controles:$nativeControls -DividirMemoria:$nativeControls `
                -EnvioAntecipado:$otimizar -CopiasOrdenadasGpu:$otimizar -PoolSnapshots:$otimizar `
                -ApresentacaoAdiantada:$testarApresentacao -FrameGenParalelo:$testarApresentacao `
                -CacheTexturasRecentes:$testarMemoria -DescritoresCompactos:$testarMemoria `
                -LimiteShaders 5000 -Compiladores $(if ($Warm -or $AmdHud) { 2 } else { 5 }) `
                -TempoTexturasPorQuadroMs $TempoTexturasPorQuadroMs -PlanoPreparo:$Warm @argumentosImagem
            if ($Warm) { $launch = $task }
            else { $script:ActiveRun = $task }
        } else {
            Assert-LxRuntime -Laboratorio:$Laboratorio
            $launch = New-LxLaunch $value -Laboratorio:$Laboratorio
            if (!$Warm) {
                Initialize-LxSave $script:LxSave (Join-Path $script:LxFallback 'Jogo-Belobug-PosPrologo')
                $script:ActiveRun = Start-LxRuntime $launch $script:LastLog
            }
        }
        if ($Warm) {
            $script:ShaderPreparation = New-LxShaderPreparation $launch $script:LastLog -CatalogoCompleto:$CatalogoCompleto
            if ($script:ShaderPreparation.Stage -eq 'Pipelines' -and !$script:ShaderPreparation.HasCatalog) {
                Set-MenuStatus (Get-LxShaderResult $script:ShaderPreparation)
                $script:ShaderPreparation = $null
                return
            }
            $script:ActiveRun = Start-LxShaderPhase $script:ShaderPreparation
            if ($script:ShaderPreparation.Stage -eq 'Shaders') { Set-MenuStatus 'Traduzindo shaders do jogo…' }
            else { Set-MenuStatus 'Compilando pipelines registrados nesta placa de vídeo…' }
        } else { Set-MenuStatus 'Jogo em execução.' }
        $script:Warming = $Warm
        $controls.Play.IsEnabled = $false
        $controls.Warm.IsEnabled = $false

        $controls.WarmFull.IsEnabled = $false
        $timer.Start()
    } catch {
        $script:ShaderPreparation = $null
        Set-MenuStatus $_.Exception.Message $true
    }
}

$controls.Play.Add_Click({ Start-MenuTask $false })
$controls.Warm.Add_Click({ Start-MenuTask $true })
$controls.WarmFull.Add_Click({ Start-MenuTask $true $true })

if ($PreviewPath) {
    $surface = $menu.Content
    $surface.Measure([Windows.Size]::new(544, [double]::PositiveInfinity))
    $height = [int][math]::Ceiling($surface.DesiredSize.Height)
    $surface.Arrange([Windows.Rect]::new(0,0,544,$height))
    $surface.UpdateLayout()
    $image = [Windows.Media.Imaging.RenderTargetBitmap]::new(544,$height,96,96,[Windows.Media.PixelFormats]::Pbgra32)
    $image.Render($surface)
    $png = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $png.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($image))
    $stream = [IO.File]::Create($PreviewPath)
    try { $png.Save($stream) } finally { $stream.Dispose() }
    return
}

$null = $menu.ShowDialog()
$timer.Stop()
