# lx_amd · HUD e estabilidade

Revisão de código em teste. O patch inclui as correções do motor acumuladas desde a base `93507f4` do portátil e corresponde à revisão local `c74cf24`.

- HUD alterna entre ações a pé e no carro e mostra a tecla de PC junto ao botão PlayStation. F4 mostra ou oculta o quadro de controles.
- O limite opcional de preparação de texturas é compartilhado entre os passes de um quadro. Os passes de textura que precisam terminar antes do desenho mantêm o orçamento próprio.
- O diagnóstico de GPU registra separadamente esperas por pipelines e por residência de recursos no Direct3D 12.
- O tradutor trata uma operação adicional de comparação para sombras. A mudança de versão do tradutor exige preparar o cache da compilação.
- O motor atende o fechamento da janela pelo mesmo caminho usado para suspender o jogo e gravar os pipelines.

## Aplicar ao código-fonte

Extraia o `codigo-fonte-motor.zip` da prévia 1. No diretório que contém o `Cargo.toml` do motor, verifique o patch antes de aplicar. [Base da prévia 1](https://github.com/lxferramentas/lx_amd/releases/tag/v0.1.0-preview.1).

```powershell
git apply --check C:\caminho\lx_amd-motor-laboratorio.patch
git apply C:\caminho\lx_amd-motor-laboratorio.patch
```

O patch é distribuído sob GPL-3.0-or-later. A geometria dos quatro botões PlayStation vem do conjunto original do Mandy. [Código dos ícones](https://github.com/ProjectLeonida/mandy/blob/371d8556f93c83775eb1dc627af4539e9dbec27b/tools/ps_prompt_glyphs.py).
