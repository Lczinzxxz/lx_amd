[CmdletBinding(DefaultParameterSetName = 'Assinar')]
param(
    [Parameter(Mandatory)][string]$ChaveProtegida,
    [Parameter(Mandatory)][string]$ChavePublica,
    [Parameter(Mandatory, ParameterSetName = 'Gerar')][switch]$GerarChave,
    [Parameter(Mandatory, ParameterSetName = 'Assinar')][string]$Pacote,
    [Parameter(Mandatory, ParameterSetName = 'Assinar')][version]$Versao,
    [Parameter(Mandatory, ParameterSetName = 'Assinar')][string]$Manifesto
)

$ErrorActionPreference = 'Stop'
$encoding = [Text.UTF8Encoding]::new($false)
$scope = [Security.Cryptography.DataProtectionScope]::CurrentUser
$privatePath = [IO.Path]::GetFullPath($ChaveProtegida)
$publicPath = [IO.Path]::GetFullPath($ChavePublica)

if ($GerarChave) {
    if ([IO.File]::Exists($privatePath) -or [IO.File]::Exists($publicPath)) {
        throw 'Já existe material de assinatura nesse caminho. Use a chave atual.'
    }
    $key = [Security.Cryptography.RSA]::Create(3072)
    try {
        $rawKey = $key.ExportPkcs8PrivateKey()
        try {
            $protectedKey = [Security.Cryptography.ProtectedData]::Protect($rawKey, $null, $scope)
            $file = [IO.File]::Open($privatePath, [IO.FileMode]::CreateNew)
            try { $file.Write($protectedKey, 0, $protectedKey.Length) } finally { $file.Dispose() }
        } finally { [Array]::Clear($rawKey, 0, $rawKey.Length) }
        $publicFile = [IO.File]::Open($publicPath, [IO.FileMode]::CreateNew)
        try {
            $publicBytes = $encoding.GetBytes($key.ToXmlString($false))
            $publicFile.Write($publicBytes, 0, $publicBytes.Length)
        } finally { $publicFile.Dispose() }
    } finally { $key.Dispose() }
    return
}

if ($Versao.ToString() -notmatch '^\d{1,4}(\.\d{1,4}){3}$') { throw 'Informe os quatro números da versão.' }
$item = Get-Item -LiteralPath $Pacote
if ($item.PSIsContainer -or $item.Length -lt 1 -or $item.Length -gt 256MB) { throw 'Tamanho inválido do pacote.' }
$payload = "lx_amd/release/1`n$Versao`n$($item.Length.ToString([Globalization.CultureInfo]::InvariantCulture))`n$((Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash)`n"
$key = [Security.Cryptography.RSA]::Create()
try {
    $rawKey = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($privatePath), $null, $scope)
    try {
        $used = 0
        $key.ImportPkcs8PrivateKey($rawKey, [ref]$used)
    } finally { [Array]::Clear($rawKey, 0, $rawKey.Length) }
    if ($key.ToXmlString($false) -ne [IO.File]::ReadAllText($publicPath)) {
        throw 'A chave de assinatura e a chave pública do portátil são diferentes.'
    }
    $signature = $key.SignData($encoding.GetBytes($payload), [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    [IO.File]::WriteAllText([IO.Path]::GetFullPath($Manifesto), $payload + [Convert]::ToBase64String($signature) + "`n", $encoding)
} finally { $key.Dispose() }
