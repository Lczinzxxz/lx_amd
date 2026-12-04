# lx_amd · Avisos nativos e texturas

O patch aplica a revisão `76a3fac` à base `93507f4` do motor da prévia 1. A revisão mantém o tradutor de `cde82d3` e reaproveita o cache desse perfil.

- Os avisos do jogo podem acompanhar o último dispositivo usado. O conjunto de teclado e mouse utiliza a arte original do Mandy com os rótulos do perfil lx_amd. A biblioteca também inclui os ícones PlayStation e Xbox.
- O executável do Windows inclui o ícone do lx_amd em nove tamanhos. O ícone também é usado na janela do jogo.
- A revisão de texturas limita a criação antecipada de heaps quando a VRAM já está sob pressão. Slots passam a aproveitar apenas substitutos de formato, dimensão e componentes compatíveis. A limpeza evita esperar por uma textura ocupada segurando o registro global.
- O tempo de preparação opcional de texturas pode ser compartilhado entre os passes de um quadro. O motor registra as esperas por pipelines e por residência de recursos e grava as descobertas do cache no encerramento normal.

## Texturas na RX 7600

O perfil usa as dimensões originais das texturas, com margem de 90% do orçamento de VRAM informado pelo driver. A revisão compacta as texturas 2D de até 128 × 128 elegíveis para alinhamento de 4 KiB em blocos próprios. As demais mantêm o alinhamento normal. A fila de texturas preserva a ordem ao selecionar os próximos envios e espaça as novas tentativas quando a VRAM está sob pressão. O preparo de shaders prioriza os pipelines mais lentos que sessões anteriores usaram. [Critérios do fork RX 580](https://github.com/bymsec/victory-rx580/commit/831fbada51bac6311a8fe7abbb85badbb56e61b6) · [Compactação no Darner](https://github.com/tyr0nsur/Darner/commit/5fcd4e6d89490356375287baa27508485a956652).

Na comparação no posto e na loja da RX 7600, a build compacta exibiu as bombas e detalhes da fachada, além do piso, balcão, iluminação e produtos na loja. No primeiro registro de mundo carregado, o processo ocupou 7,5 GiB de RAM, ante 11,1 GiB no perfil integral anterior. Perto da fachada, as leituras instantâneas de VRAM dedicada foram de aproximadamente 5,6 GB e 6,6 GB, respectivamente. O consumo variou depois da entrada. O contador chegou a 60 FPS apresentados com Frame Generation em uma cena interna. Ainda foram observados materiais ausentes e engasgos.

A comparação usou saída de 1080p, escala interna de 0,58 e Frame Generation 2×. Aplique estas variáveis sobre o perfil AMD de que já dispõe.

```powershell
$env:JAXE_TEXTURE_BUDGET_MB = 'auto'
$env:JAXE_TEXTURE_ROOM_PERCENT = '90'
$env:JAXE_TEXTURE_MAX = '0'
$env:JAXE_POOL_SMALL = '1'
$env:JAXE_AMBIENT = 'fill:0.30'
$env:JAXE_AMBIENT_REFLECT = '0.85'
$env:JAXE_REFLECT_SCREEN_ONLY = '1'
```

O teste também habilitou `JAXE_PRESSURE_ARRAYS=1`. Esse modo experimental permite admitir conjuntos pequenos de texturas de terreno já mapeados quando há folga de VRAM. O log dessa rodada não confirmou admissões por esse caminho. O modo experimental fica desligado por padrão. [Correção de referência no Nextena](https://github.com/xSavunBeyHD/Nextena/commit/d8b89224addf2b7a524b0ca80706e6663517388d).

Para voltar ao comportamento anterior de alocação, defina `JAXE_POOL_SMALL=0` e reinicie o motor.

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
