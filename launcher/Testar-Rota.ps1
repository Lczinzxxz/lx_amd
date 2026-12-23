param(
    [ValidateSet('Reference','Balanced','Performance','Clarity')][string]$Preset = 'Balanced',
    [switch]$StagingReserve,
    [switch]$CompactIndirect,
    [switch]$TightTexturePool,
    [switch]$Capture,
    [switch]$Estavel,
    [ValidateRange(2,100)][int]$Steps = 42,
    [ValidateRange(0,180)][int]$WarmSeconds = 45
)

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/Runtime.ps1"
Assert-LxRuntime -Laboratorio:(!$Estavel)
if (Get-Process -Name $script:LxProcessNames -ErrorAction SilentlyContinue) {
    throw 'Feche a instância do jogo antes de iniciar outra rota.'
}

$reference = Join-Path $script:LxFallback 'Arvores-RotaVistasPrivadas-20261128-133207'
$stepsToReplay = @(Import-Csv -LiteralPath (Join-Path $reference 'comandos.csv') | Select-Object -First $Steps)
$sourceHz = [long](Get-Content -LiteralPath (Join-Path $reference 'frequencia-qpc.txt') -Raw)
$frequency = [Diagnostics.Stopwatch]::Frequency
$engine = if ($Estavel) { 'Belobug' } else { 'Laboratorio' }
$run = Join-Path $script:LxLocal ('testes/{0}-{1}-{2}' -f (Get-Date -Format 'yyyyMMdd-HHmmssfff'),$engine,$Preset)
$save = Join-Path $run 'save'
Initialize-LxSave $save (Join-Path $script:LxFallback 'Jogo-Belobug-PosPrologo')

$settings = New-LxSettings
$settings.Preset = $Preset
$settings.Panel = $false
$settings.StagingReserve = $StagingReserve.IsPresent
$settings.CompactIndirect = $CompactIndirect.IsPresent
$settings.TightTexturePool = $TightTexturePool.IsPresent
$launch = New-LxLaunch $settings $save -Laboratorio:(!$Estavel)
$entrada = Join-Path $run 'entrada.txt'
$frames = Join-Path $run 'quadros.csv'
$launch.Profile.VICTORY_BENCHMARK_KEYS = $entrada
$launch.Profile.VICTORY_BENCHMARK_FRAMES = $frames
$launch.Profile.VICTORY_LOG += ',victory_hle::modules::gameinput=info,victory_gpu::descriptor::host=info'
if ($Capture) {
    $launch.Profile.VICTORY_CAPTURE = $run
    $launch.Profile.VICTORY_BENCHMARK_CAPTURE_EVERY = '480'
}
[IO.File]::WriteAllText((Join-Path $run 'perfil.json'), ($settings | ConvertTo-Json))
$moves = [Collections.Generic.List[object]]::new()

function Wait-LxTitle([string]$Pattern, [int]$Seconds) {
    $deadline = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        $game.Refresh()
        if ($game.HasExited) { throw "O lx_amd encerrou com código $($game.ExitCode)." }
        if ($game.MainWindowTitle -match $Pattern) { return }
        Start-Sleep -Milliseconds 400
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "A tela esperada não apareceu em $Seconds segundos."
}

function Send-LxInput($Move, [string]$Segment) {
    $game.Refresh()
    if ($game.HasExited) { throw "O lx_amd encerrou com código $($game.ExitCode)." }
    $slot = [pscustomobject]@{
        Step = [int]$Move.sequencia
        Segment = $Segment
        Qpc = [Diagnostics.Stopwatch]::GetTimestamp()
        Milliseconds = [int]$Move.duracao_ms
        Input = $Move.tecla
        WorkingSetMiB = [math]::Round($game.WorkingSet64 / 1MB)
        PrivateMiB = [math]::Round($game.PrivateMemorySize64 / 1MB)
    }
    [IO.File]::WriteAllText($entrada, ('{0} {1} {2}' -f $slot.Step,$slot.Milliseconds,$slot.Input), [Text.Encoding]::ASCII)
    $moves.Add($slot)
}

function Measure-LxFrames($Ticks, $Samples, [string]$Segment) {
    $selected = @($Samples | Where-Object Segment -eq $Segment)
    if ($selected.Count -eq 0) { return }
    $first = $selected[0].Qpc
    $lastMove = $selected[-1]
    $last = $lastMove.Qpc + ($lastMove.Milliseconds * $frequency / 1000)
    $times = @($Ticks | Where-Object { $_ -ge $first -and $_ -le $last })
    if ($times.Count -lt 2) { return }
    $deltas = @(for ($i = 1; $i -lt $times.Count; $i++) {
        ($times[$i] - $times[$i - 1]) * 1000.0 / $frequency
    })
    $sorted = @($deltas | Sort-Object)
    [pscustomobject]@{
        Segment = $Segment
        Seconds = [math]::Round(($times[-1] - $times[0]) / $frequency, 2)
        RealFps = [math]::Round(($times.Count - 1) * $frequency / ($times[-1] - $times[0]), 2)
        P95Ms = [math]::Round($sorted[[math]::Ceiling(0.95 * $sorted.Count) - 1], 2)
        PeakWorkingSetMiB = ($selected | Measure-Object WorkingSetMiB -Maximum).Maximum
        PeakPrivateMiB = ($selected | Measure-Object PrivateMiB -Maximum).Maximum
    }
}

Write-Host "Rota $Preset em $run"
$game = Start-LxRuntime $launch $run
try {
    Wait-LxTitle '\b11 draws/frame\b' 65
    Send-LxInput $stepsToReplay[0] 'Entrada'
    Wait-LxTitle '\b[1-9]\d{3,} draws/frame\b' 210
    Write-Host "Cenário carregado. $($game.MainWindowTitle)"
    Start-Sleep -Seconds $WarmSeconds
    for ($i = 1; $i -lt $stepsToReplay.Count; $i++) {
        $move = $stepsToReplay[$i]
        $id = [int]$move.sequencia
        $segment = if ($id -ge 31) { 'Carro' } elseif ($id -ge 26) { 'Acesso' } else { 'APe' }
        Send-LxInput $move $segment
        $gap = if ($i + 1 -lt $stepsToReplay.Count) {
            1000 * ([long]$stepsToReplay[$i + 1].inicio_qpc - [long]$move.inicio_qpc) / $sourceHz
        } else { 3000 }
        $wait = [math]::Max([int]$move.duracao_ms + 220, [math]::Min(8500, $gap))
        Start-Sleep -Milliseconds ([int]$wait)
    }
    $game.Refresh()
    if ($game.HasExited) { throw "O lx_amd encerrou com código $($game.ExitCode)." }
} finally {
    $moves | Export-Csv -LiteralPath (Join-Path $run 'comandos.csv') -NoTypeInformation
    $game.Refresh()
    if (!$game.HasExited) {
        [void]$game.CloseMainWindow()
        if (!$game.WaitForExit(12000)) {
            Stop-Process -InputObject $game
            [void]$game.WaitForExit(5000)
        }
    }
    if (Test-Path -LiteralPath $frames -PathType Leaf) {
        $ticks = @(Get-Content -LiteralPath $frames | ForEach-Object { if ($_ -match '^\d+,(\d+)$') { [long]$Matches[1] } })
        $metrics = @(Measure-LxFrames $ticks $moves 'APe'; Measure-LxFrames $ticks $moves 'Carro')
        [IO.File]::WriteAllText((Join-Path $run 'resultados.json'), (ConvertTo-Json -InputObject $metrics))
        $metrics | Format-Table
    }
}
