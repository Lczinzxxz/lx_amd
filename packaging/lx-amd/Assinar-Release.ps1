# SPDX-License-Identifier: GPL-3.0-or-later
param(
    [Parameter(Mandatory)][string]$Pacote,
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$ChaveProtegida,
    [Parameter(Mandatory)][string]$Notas
)
$ErrorActionPreference = 'Stop'
if ($Tag -notmatch '^(\d+\.\d+\.\d+)-wing\.[1-9]\d*$') { throw 'Tag Wing do LX AMD inválida.' }
$version = $Matches[1]
$asset = Get-Item -LiteralPath $Pacote
if ($asset.Name -ne "LX-AMD-$version-Wing-Setup.exe" -or $asset.Length -gt 1GB) {
    throw 'O instalador deve corresponder à tag do LX AMD.'
}
$protected = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $ChaveProtegida).ProviderPath)
$private = [Security.Cryptography.ProtectedData]::Unprotect($protected, $null, 'CurrentUser')
$key = [Security.Cryptography.RSA]::Create()
try {
    $used = 0
    $key.ImportPkcs8PrivateKey($private, [ref]$used)
    $publicKey = Join-Path (Split-Path (Split-Path $PSScriptRoot)) 'crates/pengvin-update/lx-public-key.der'
    if ([Convert]::ToHexString($key.ExportRSAPublicKey()) -ne [Convert]::ToHexString([IO.File]::ReadAllBytes($publicKey))) {
        throw 'A chave de assinatura difere da chave incluída no launcher.'
    }
    $hash = (Get-FileHash -LiteralPath $asset.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $manifest = @('lx-amd-wing-update 1',$Tag,$asset.Name,[string]$asset.Length,$hash,'') -join [char]10
    $signed = $key.SignData([Text.Encoding]::UTF8.GetBytes($manifest), [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    if (!$key.VerifyData([Text.Encoding]::UTF8.GetBytes($manifest),$signed,[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.RSASignaturePadding]::Pkcs1)) {
        throw 'A assinatura do instalador não foi confirmada.'
    }
    $record = [ordered]@{size=$asset.Length; sha256=$hash; signature=[Convert]::ToHexString($signed).ToLowerInvariant()} | ConvertTo-Json -Compress
    $notesPath = (Resolve-Path -LiteralPath $Notas).ProviderPath
    $text = [IO.File]::ReadAllText($notesPath)
    $text = [regex]::Replace($text,'(?s)\s*<!-- lx-amd-wing-update-v1.*?-->\s*$', '')
    [IO.File]::WriteAllText($notesPath, (@($text.TrimEnd(),'','<!-- lx-amd-wing-update-v1',$record,'-->','') -join [char]10))
    [pscustomobject]@{Tag=$Tag; Arquivo=$asset.Name;SHA256=$hash;Tamanho=$asset.Length}
} finally {
    [Array]::Clear($private, 0, $private.Length)
    $key.Dispose()
}
