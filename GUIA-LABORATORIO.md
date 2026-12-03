# lx_amd · Avisos nativos e texturas

O patch aplica a revisão `cde82d3` à base `93507f4` do motor da prévia 1. Esta versão de laboratório conserva o mesmo tradutor e usa as preparações de pipelines do perfil compatível.

- Os avisos do jogo podem acompanhar o último dispositivo usado. O conjunto de teclado e mouse utiliza a arte original do Mandy com os rótulos do perfil lx_amd. A biblioteca também inclui os ícones PlayStation e Xbox.
- O executável do Windows inclui o ícone do lx_amd em nove tamanhos. O ícone também é usado na janela do jogo.
- A revisão de texturas limita a criação antecipada de heaps quando a VRAM já está sob pressão. Slots passam a aproveitar apenas substitutos de formato, dimensão e componentes compatíveis. A limpeza evita esperar por uma textura ocupada segurando o registro global.
- O tempo de preparação opcional de texturas pode ser compartilhado entre os passes de um quadro. O motor registra as esperas por pipelines e por residência de recursos e grava as descobertas do cache no encerramento normal.

## Aplicar e compilar

Extraia `codigo-fonte-motor.zip` da prévia 1. Abra o diretório que contém `Cargo.toml` e valide o patch antes de aplicar. [Prévia 1](https://github.com/lxferramentas/lx_amd/releases/tag/v0.1.0-preview.1).

```powershell
git apply --check C:\caminho\lx_amd-motor-laboratorio.patch
git apply C:\caminho\lx_amd-motor-laboratorio.patch
cargo build --locked --release -p jaxe --no-default-features
```

Para compilar com Direct3D 12 Agility, mantenha o Agility SDK no diretório de compilação do motor, conforme as instruções do código-fonte. Use a pasta do seu perfil existente para preparar os pipelines que já foram observados. Com o jogo encerrado, execute `lx_amd.exe warm --used --jobs 4 --limit 5000` com o mesmo perfil de renderização e diretório de cache usados para iniciar o jogo.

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
