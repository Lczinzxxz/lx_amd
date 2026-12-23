param(
    [Parameter(Mandatory)][string]$BaseDistribuivel,
    [Parameter(Mandatory)][string]$ChavePublica,
    [Parameter(Mandatory)][version]$Versao,
    [Parameter(Mandatory)][string]$Saida,
    [string]$Icone = (Join-Path $PSScriptRoot 'lx_amd.ico')
)

$ErrorActionPreference = 'Stop'
if ($Versao.ToString() -notmatch '^\d{1,4}(\.\d{1,4}){3}$') { throw 'Informe os quatro números da versão.' }
$base = (Resolve-Path -LiteralPath $BaseDistribuivel).Path
$key = (Resolve-Path -LiteralPath $ChavePublica).Path
if ([IO.File]::ReadAllText($key) -notmatch '^<RSAKeyValue><Modulus>[A-Za-z0-9+/=]+</Modulus><Exponent>[A-Za-z0-9+/=]+</Exponent></RSAKeyValue>$') {
    throw 'O recurso de assinatura precisa conter somente a chave pública RSA.'
}
$dest = [IO.Path]::GetFullPath($Saida)
$null = New-Item -ItemType Directory -Path $dest -Force
$package = Join-Path $dest 'lx_amd-atualizacao.zip'
$executable = Join-Path $dest 'lx_amd-portavel-publico.exe'
if ([IO.File]::Exists($package) -or [IO.File]::Exists($executable)) { throw 'Use uma pasta de saída sem artefatos desta versão.' }

$stage = Join-Path $dest ('.empacotando-' + [guid]::NewGuid().ToString('N'))
$payload = Join-Path $stage 'conteudo'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$sourceMotor = Join-Path $base 'dados/motores/amd-qualidade'
$files = @('lx_amd.exe','dxil.dll','D3D12/D3D12Core.dll','FidelityFX/amd_fidelityfx_loader_dx12.dll',
    'FidelityFX/amd_fidelityfx_upscaler_dx12.dll','FidelityFX/amd_fidelityfx_framegeneration_dx12.dll')
$manifestPath = Join-Path $sourceMotor 'verificacao.json'
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json -AsHashtable
try {
    $launcher = Join-Path $payload 'launcher'
    $motor = Join-Path $payload 'motores/amd-qualidade'
    $source = Join-Path $stage 'fontes'
    $null = New-Item -ItemType Directory -Path $launcher,$motor,$source
    foreach ($file in $files) {
        $original = Join-Path $sourceMotor $file
        if (!(Test-Path -LiteralPath $original -PathType Leaf) -or
            (Get-FileHash -LiteralPath $original -Algorithm SHA256).Hash -ne $manifest[$file]) {
            throw "Falha de integridade em $file."
        }
        $target = Join-Path $motor $file
        $null = New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force
        Copy-Item -LiteralPath $original -Destination $target
    }
    Copy-Item -LiteralPath $manifestPath -Destination $motor
    foreach ($file in 'Menu.xaml','lx_amd.ps1','Runtime.ps1','Testar-AMD.ps1') {
        Copy-Item -LiteralPath (Join-Path $repo "launcher/$file") -Destination $launcher
    }
    Copy-Item -LiteralPath (Join-Path $repo 'Abrir-lx_amd.cmd') -Destination $payload
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'LEIA-ME.md') -Destination $payload
    Copy-Item -LiteralPath (Join-Path $base 'codigo-fonte-motor.zip') -Destination $payload
    Copy-Item -LiteralPath (Join-Path $base 'licencas') -Destination $payload -Recurse
    Set-Content -LiteralPath (Join-Path $payload 'versao-portavel.txt') -Value $Versao.ToString() -Encoding utf8NoBOM

    $sourceLauncher = Join-Path $source 'launcher'
    $sourcePortable = Join-Path $sourceLauncher 'portable'
    $null = New-Item -ItemType Directory -Path $sourceLauncher,$sourcePortable
    Copy-Item -Path (Join-Path $launcher '*') -Destination $sourceLauncher
    Copy-Item -LiteralPath (Join-Path $repo 'Abrir-lx_amd.cmd') -Destination $source
    Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination $source
    foreach ($file in 'AbrirPortavel.cs','AtualizacaoPortavel.cs','Assinar-Atualizacao.ps1','Compilar-Portavel.ps1','LEIA-ME.md') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination $sourcePortable
    }
    $iconFlag = @()
    if (Test-Path -LiteralPath $Icone -PathType Leaf) {
        $iconPath = (Resolve-Path -LiteralPath $Icone).Path
        Copy-Item -LiteralPath $iconPath -Destination (Join-Path $sourcePortable 'lx_amd.ico')
        $iconFlag += "/win32icon:$iconPath"
    } elseif ($PSBoundParameters.ContainsKey('Icone')) {
        throw 'O ícone informado para o portátil não foi encontrado.'
    }
    Copy-Item -LiteralPath $key -Destination (Join-Path $sourcePortable 'chave-publica.xml')
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($source, (Join-Path $payload 'codigo-fonte-launcher.zip'))

    $payloadZip = Join-Path $stage 'lx_amd-atualizacao.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($payload, $payloadZip)
    $versionFile = Join-Path $stage 'Versao.cs'
    @"
[assembly: System.Reflection.AssemblyTitle("lx_amd portátil")]
[assembly: System.Reflection.AssemblyProduct("lx_amd")]
[assembly: System.Reflection.AssemblyVersion("$Versao")]
"@ | Set-Content -LiteralPath $versionFile -Encoding utf8NoBOM

    $csc = Join-Path $env:WINDIR 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
    $stageExe = Join-Path $stage 'lx_amd-portavel-publico.exe'
    & $csc /nologo /codepage:65001 /optimize+ /target:winexe /platform:x64 "/out:$stageExe" `
        '/reference:System.Windows.Forms.dll' '/reference:System.IO.Compression.dll' '/reference:System.IO.Compression.FileSystem.dll' `
        "/resource:$payloadZip,lx_amd.zip" "/resource:$key,lx_amd.public-key.xml" `
        @iconFlag $versionFile (Join-Path $PSScriptRoot 'AbrirPortavel.cs') (Join-Path $PSScriptRoot 'AtualizacaoPortavel.cs')
    if ($LASTEXITCODE) { throw 'A compilação do portátil falhou.' }
    Move-Item -LiteralPath $stageExe -Destination $executable
    Move-Item -LiteralPath $payloadZip -Destination $package
    Get-FileHash -LiteralPath $executable,$package -Algorithm SHA256
} finally {
    if (Test-Path -LiteralPath $stage -PathType Container) {
        $resolved = (Resolve-Path -LiteralPath $stage).Path
        $prefix = $dest.TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar + '.empacotando-'
        if ($resolved.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            Remove-Item -LiteralPath $resolved -Recurse -Force
        }
    }
}
