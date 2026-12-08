<h1 align="center">LX AMD e LX NVIDIA</h1>
<p align="center">Launcher portátil para Windows x64<br>AMD Radeon · NVIDIA GeForce RTX em modo experimental</p>
<p align="center">
  <a href="https://github.com/lxferramentas/lx_amd/releases"><strong>Baixar o LX AMD</strong></a>
  · <a href="https://youtu.be/aZm6Bp1PY_k">Ver tutorial de instalação</a>
  · <a href="https://discord.gg/4tRxubzWq">Entrar no Discord</a>
</p>

O LX é um launcher portátil para Windows x64. Ele seleciona o motor de compatibilidade para AMD Radeon ou NVIDIA GeForce e organiza configurações, partidas, cache e logs. Você indica os arquivos de uma instalação compatível que já possui.

## Instalação no PC

1. Abra **Assets** na página da versão e baixe `lx_amd-portavel-publico.exe`. Os ZIPs de código-fonte servem para consulta e compilação. [Versões do LX](https://github.com/lxferramentas/lx_amd/releases).
2. Abra o EXE em uma pasta gravável, por exemplo `D:\Jogos\LX\`. O launcher cria `lx_amd-portavel-publico` ao lado do EXE.
3. Use **Importar BCPack** para selecionar `bcpack-tables.bin` se o launcher solicitar a tabela. [Arquivo de referência](https://git.gtahub.st/github/eikkapine--victory-amd/raw/commit/3592b6a07c2c2a13ec714b74f5cf76fb851e1174/crates/jaxe-formats/src/bcpack-tables.bin).
4. Use **Procurar** para selecionar a pasta que contém `game_scarlett_master.exe`. Escolha a GPU em **Placa de vídeo** se o PC tiver mais de uma. Salve o perfil e clique em **Jogar**.

## Compatibilidade

| Item | Requisito ou estado |
| --- | --- |
| Windows | Windows 10 ou 11 de 64 bits e PowerShell 7.4 ou superior. |
| Processador | x64 com AVX2. |
| GPU | DirectX 12, Shader Model 6.6 e mesh shaders. |
| LX AMD | Radeon RX 6000 ou posterior. Há testes de jogo na RX 7600. A estabilidade nas outras placas varia com modelo, driver e preset. |
| LX NVIDIA | Modo experimental para GeForce RTX. A validação do pacote e dos perfis foi concluída. Consulte as notas da versão para o estado do teste em RTX. |

[Instalação oficial do PowerShell](https://learn.microsoft.com/powershell/scripting/install/installing-powershell-on-windows).

## Configurações de jogo

- **Series S** é o ponto de partida para GPUs de 8 GB. **Series X** costuma exigir mais VRAM. Use o mesmo preset e a mesma resolução para comparar duas versões.
- **Geração de quadros** pode ser desativada no perfil. O painel F3 distingue FPS nativo de quadros gerados. **Limitar a 30 FPS nativos** é uma opção separada.
- **Jogar** carrega pipelines sob demanda e reaproveita o cache compatível. **Preparar shaders** aquece parte do catálogo. **Preparar catálogo completo** trabalha na lista inteira.
- A primeira visita a uma área ou uma troca de motor, driver ou shaders pode exigir novos pipelines. Preserve a pasta de dados para reaproveitar o cache compatível.

## Atualização, cache e partidas

Feche o jogo e o launcher. Para instalar a versão numerada, substitua apenas `lx_amd-portavel-publico.exe` na mesma pasta e abra de novo. Preserve `lx_amd-portavel-publico\dados`, onde ficam perfis, partidas e caches. A tela inicial mostra a versão ativa. Baixe o EXE da edição oficial 0.1.0.22 uma vez para ativar a nova interface. Depois, use **Verificar atualizações**. [Guia de atualização e retorno](COMO-ATUALIZAR.md).

## Diagnóstico

Abra **Logs** no launcher. Ao relatar um crash, tela preta ou compilação demorada, informe a versão do LX, o modelo da GPU, o driver, a RAM, a VRAM, o preset, a resolução e o estado da geração de quadros. Anexe `erros.log`, `jogo.log` e `dxr-perfil.json`, se gerado. Oculte nomes e caminhos pessoais antes de compartilhar.

### Conferir a tabela BCPack

O local esperado é `lx_amd-portavel-publico\dados\bcpack-tables.bin`. O SHA-256 da tabela referenciada acima é `1F1D4760419202BB5672F0C428CE51E456B5D08FBAEC8F371D043FD94E01C36B`.

```powershell
Get-FileHash -LiteralPath ".\lx_amd-portavel-publico\dados\bcpack-tables.bin" -Algorithm SHA256
```

O código-fonte correspondente e as licenças acompanham cada release.
