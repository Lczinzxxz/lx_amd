# Como atualizar o lx_amd portátil

## Quem já usa a Prévia 2 ou uma versão mais recente

1. Feche o jogo e o menu do lx_amd.
2. Abra `lx_amd-portavel-publico.exe` com internet. O atualizador consulta o canal assinado em segundo plano se já passaram duas horas da última consulta.
3. Depois que o download terminar, feche e abra o portátil novamente. A nova versão é selecionada na abertura do menu.

Para buscar uma atualização na hora, feche o jogo, abra o PowerShell na pasta do EXE e rode o comando abaixo. Aguarde a mensagem e abra o portátil para usar a versão instalada.

```powershell
.\lx_amd-portavel-publico.exe --atualizar
```

## Primeira instalação ou troca da Prévia 1

1. Abra a página de lançamentos e baixe `lx_amd-portavel-publico.exe` nos arquivos da última prévia publicada. [Lançamentos do lx_amd](https://github.com/lxferramentas/lx_amd/releases/latest).
2. Se já usa o portátil, feche o jogo e salve o novo EXE na pasta em que fica o anterior. Mantenha a pasta `lx_amd-portavel-publico` com suas configurações e partidas.
3. Execute o EXE. Em uma instalação nova, selecione sua pasta de jogo e siga os requisitos do guia de instalação. [Guia de instalação](README.md#instalação-no-pc).

## Voltar uma versão

Feche o jogo. No PowerShell da pasta do EXE, rode `.\lx_amd-portavel-publico.exe --voltar` e abra o portátil novamente. Isso pausa a atualização automática. Use `--atualizar` quando quiser voltar a consultar o canal.

O código em teste fica na branch de laboratório. Cada atualização baixada pelo portátil aparece em **Releases** e no canal assinado. [Branch de laboratório](https://github.com/lxferramentas/lx_amd/tree/laboratorio-hud).
