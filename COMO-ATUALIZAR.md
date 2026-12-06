# Como atualizar o LX portátil

Confira as notas do lançamento. Elas indicam se a versão usa o **canal assinado** do launcher ou a **instalação manual pela página do GitHub**. O mesmo `lx_amd-portavel-publico.exe` oferece os perfis Radeon e GeForce. [Versões do LX](https://github.com/lxferramentas/lx_amd/releases).

## Instalar uma prévia manual

1. Feche o jogo e o launcher.
2. Em **Assets**, baixe `lx_amd-portavel-publico.exe`. Os ZIPs de código-fonte servem para consulta e compilação.
3. Substitua o EXE antigo na mesma pasta. Os perfis, as partidas e os caches ficam em `lx_amd-portavel-publico\dados`.
4. Reabra o EXE e confira a versão mostrada no launcher. Confirme a GPU e o preset Series S ou X antes de jogar.

Para uma primeira instalação, veja a seleção da pasta do jogo e a importação da tabela BCPack. [Instalação no PC](README.md#instalação-no-pc).

## Atualizar pelo canal assinado

Feche o jogo, abra o EXE e clique em **Verificar atualizações**. Após a instalação, feche o menu e reabra o mesmo EXE. O launcher consulta o canal assinado em segundo plano e também aceita este comando no PowerShell, na pasta do EXE.

```powershell
.\lx_amd-portavel-publico.exe --atualizar
```

## Reaproveitar o cache

**Jogar** usa os pipelines compatíveis que já estão no disco. Para aquecer o cache manualmente, use **Preparar shaders**. **Preparar catálogo completo** leva mais tempo. Um novo driver, outro motor ou uma área ainda inédita pode exigir alguns pipelines a mais.

## Voltar a uma versão instalada

Feche o jogo e, na pasta do EXE, execute o comando abaixo. Depois reabra o portátil. Esse modo pausa a atualização automática. Para voltar a consultar o canal assinado, use `--atualizar`.

```powershell
.\lx_amd-portavel-publico.exe --voltar
```

Se o menu informar que não há versão anterior instalada, baixe o EXE daquela prévia nos Assets e use o procedimento manual. [Arquivos por versão](https://github.com/lxferramentas/lx_amd/releases).

## Registrar um erro

Abra **Logs**. Inclua a versão do LX, GPU e driver, preset, resolução e se o FG estava ligado ao reproduzir o erro. [Diagnóstico](README.md#diagnóstico).
