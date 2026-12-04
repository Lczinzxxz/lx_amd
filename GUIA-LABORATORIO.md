# lx_amd · Avisos nativos e texturas

O patch aplica a revisão `dc121f7` à base `93507f4` do motor da prévia 1. A revisão mantém o tradutor de `cde82d3` e reaproveita o cache desse perfil.

- Os avisos do jogo podem acompanhar o último dispositivo usado. O conjunto de teclado e mouse utiliza a arte original do Mandy com os rótulos do perfil lx_amd. A biblioteca também inclui os ícones PlayStation e Xbox.
- O executável do Windows inclui o ícone do lx_amd em nove tamanhos. O ícone também é usado na janela do jogo.
- A revisão de texturas limita a criação antecipada de heaps quando a VRAM já está sob pressão. Slots passam a aproveitar apenas substitutos de formato, dimensão e componentes compatíveis. A limpeza evita esperar por uma textura ocupada segurando o registro global.
- O tempo de preparação opcional de texturas pode ser compartilhado entre os passes de um quadro. O motor registra as esperas por pipelines e por residência de recursos e grava as descobertas do cache no encerramento normal.

## Texturas na RX 7600

Com o orçamento de texturas em 90%, as bombas do posto recuperaram a pintura, os painéis e as mangueiras em duas entradas. Em 92%, também apareceram a pintura dos postes e parte do acabamento da fachada. Ainda há manchas no piso e partes pretas em objetos da rua.

Os recortes curtos de picape com 92% registraram 37 a 40 FPS com Frame Generation e três quadros acima de 100 ms por recorte. A VRAM dedicada ficou em até 6.723 MiB para um orçamento de 6.951 MiB. O teste teve manobras e trânsito.

O motor preserva uma atualização de textura quando termina um envio anterior e informa erros de leitura do registro de pipelines ao preparar shaders. [Envio de texturas](https://github.com/tyr0nsur/Darner/commit/cc3a00d) · [Registro de pipelines](https://github.com/tyr0nsur/Darner/commit/009888c).

Use as variáveis abaixo sobre o perfil AMD existente. A comparação usou saída de 1080p, escala interna de 0,58 e Frame Generation 2×, com ray tracing desligado.

```powershell
$env:JAXE_TEXTURE_BUDGET_MB = 'auto'
$env:JAXE_TEXTURE_ROOM_PERCENT = '90'
$env:JAXE_TEXTURE_MAX = '2048'
$env:JAXE_AMBIENT = 'fill:0.30'
$env:JAXE_AMBIENT_REFLECT = '0.85'
$env:JAXE_REFLECT_SCREEN_ONLY = '1'
```

## Aplicar e compilar

Extraia `codigo-fonte-motor.zip` da prévia 1 em uma pasta de trabalho. Se já aplicou a revisão `cde82d3`, use uma extração limpa para receber o patch completo. Abra a pasta que contém `Cargo.toml`. [Prévia 1](https://github.com/lxferramentas/lx_amd/releases/tag/v0.1.0-preview.1).

```powershell
$patch = 'C:\caminho\lx_amd-motor-laboratorio.patch'
git apply --check $patch
if ($LASTEXITCODE -ne 0) { throw 'O patch requer uma cópia limpa da base 93507f4.' }
git apply $patch
if ($LASTEXITCODE -ne 0) { throw 'Falha ao aplicar o patch.' }
cargo build --locked --release -p jaxe --no-default-features
```

Para compilar com Direct3D 12 Agility, mantenha o Agility SDK no diretório de compilação do motor, conforme as instruções do código-fonte. Use a pasta do seu perfil existente para preparar os pipelines que já foram observados. Com o jogo encerrado, execute `.\target\release\jaxe.exe warm --used --jobs 4 --limit 5000` com o mesmo perfil de renderização e diretório de cache usados para iniciar o jogo.

## Gerar os avisos de controle

O gerador usa `abc_file.py`, `live_prompt_glyphs.py`, `pc_prompt_glyphs.py` e `ps_prompt_glyphs.py` do diretório `tools` da revisão `0f0f268de9c0f56f8b8f5064fa2a33d4d7b9e54c` do Mandy/Leonida. A geração pode rodar sem os arquivos do jogo. [Código de referência](https://git.nite07.com/nite/leonida/src/commit/0f0f268de9c0f56f8b8f5064fa2a33d4d7b9e54c/tools).

```powershell
python -B -I .\tools\lx_control_glyphs.py --reference C:\caminho\leonida\tools --out lx-automatico-estilo-mandy.gfx
$env:JAXE_CONTROL_GLYPHS_FILE = (Resolve-Path .\lx-automatico-estilo-mandy.gfx).Path
$env:JAXE_CONTROL_GLYPHS_AUTO = '1'
$env:JAXE_KBM_PC = '1'
```

Use o mesmo perfil de lançamento empregado na compilação. Os avisos recebem a família em uso na tela inicial e a atualização ao trocar de dispositivo. Para os controles anunciados, vale o mapeamento padrão de teclado e mouse do lx_amd.

O código do patch é GPL-3.0-or-later. Para acompanhar o canal de versões assinadas, siga o [guia do portátil](https://github.com/lxferramentas/lx_amd/blob/main/COMO-ATUALIZAR.md).
