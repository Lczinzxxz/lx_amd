# lx_amd

Launcher portátil para AMD Radeon e NVIDIA GeForce no Windows x64. A opção GeForce é experimental.

## Requisitos

- Windows 10 ou 11 de 64 bits, processador com AVX2 e GPU com DirectX 12, Shader Model 6.6 e mesh shaders. O motor Radeon parte da série RX 6000.
- PowerShell 7.4 ou superior. [Instalação oficial da Microsoft](https://learn.microsoft.com/powershell/scripting/install/installing-powershell-on-windows).
- Uma instalação compatível do jogo e uma pasta gravável para o lx_amd.

## Instalação no PC

1. Baixe `lx_amd-portavel-publico.exe` e salve-o em uma pasta sua, como `D:\Jogos\lx_amd\`. [Lançamentos do lx_amd](https://github.com/lxferramentas/lx_amd/releases).
2. Abra o EXE uma vez. Ele cria a pasta `lx_amd-portavel-publico` ao lado do arquivo e abre o menu.
3. Baixe `bcpack-tables.bin` e clique em **Importar BCPack**. Você também pode copiar o arquivo para `lx_amd-portavel-publico\dados\`. [Baixar bcpack-tables.bin](https://git.gtahub.st/github/eikkapine--victory-amd/raw/commit/3592b6a07c2c2a13ec714b74f5cf76fb851e1174/crates/jaxe-formats/src/bcpack-tables.bin).
4. No menu do lx_amd, clique em **Procurar** e selecione a pasta da sua instalação que contém `game_scarlett_master.exe`. Salve as configurações para guardar o caminho e clique em **Jogar**.

Confirme a estrutura da pasta de dados.

```text
lx_amd-portavel-publico/
└── dados/
    └── bcpack-tables.bin
```

O SHA-256 esperado da tabela é `1F1D4760419202BB5672F0C428CE51E456B5D08FBAEC8F371D043FD94E01C36B`. Para conferir, abra o PowerShell na pasta do EXE e execute o comando abaixo.

```powershell
Get-FileHash -LiteralPath ".\lx_amd-portavel-publico\dados\bcpack-tables.bin" -Algorithm SHA256
```

## Primeira escolha da placa de vídeo

Selecione a placa em **Placa de vídeo**. Se o PC tiver Radeon e GeForce, escolha qual delas usar. A RX 7600 foi detectada e validada neste PC. O motor NVIDIA compilou e passou nos testes do pacote e da seleção de placa, com teste de jogo em GeForce ainda pendente.

## Perfil inicial

O perfil inicial gera imagem em 1080p com Nitidez FSR e Frame Generation. **Preparar shaders** reaproveita os pipelines registrados em partidas anteriores. Consulte os logs pelo menu se a inicialização falhar. A estabilidade em movimento, o consumo de memória e as texturas ainda estão em teste.

O código correspondente e as licenças dos componentes acompanham cada lançamento.

## Como atualizar

Veja a instalação em outro PC, a atualização pela internet e a opção de voltar à versão anterior. [Passo a passo para atualizar o portátil](COMO-ATUALIZAR.md).
