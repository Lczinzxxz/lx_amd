# Como atualizar o lx_amd portátil

## Pelo menu

1. Abra o lx_amd e clique em **Verificar atualizações** com o jogo fechado.
2. Aguarde a confirmação de instalação.
3. Feche e abra o portátil novamente. O menu mostra a versão em uso abaixo do nome.

Ao abrir, o aplicativo também consulta o canal assinado em segundo plano, respeitando um intervalo de duas horas entre consultas. Cada atualização é conferida pela assinatura do manifesto e pelo SHA-256 do pacote.

## Prévia 2 ou Prévia 3

Abra a versão que você já usa. A consulta automática baixa a nova versão quando estiver disponível. Para iniciar a verificação na hora, execute no PowerShell da pasta do EXE.

```powershell
.\lx_amd-portavel-publico.exe --atualizar
```

Quando a instalação terminar, abra o mesmo EXE de novo. O menu da Prévia 4 inclui o botão de atualização.

## Download direto e primeira instalação

1. Abra a lista de **Releases** e baixe **lx_amd-portavel-publico.exe** em **Assets** da prévia desejada. [Lançamentos do lx_amd](https://github.com/lxferramentas/lx_amd/releases).
2. Se já usa o portátil, feche o jogo e o menu. Substitua o EXE na mesma pasta e preserve o diretório **lx_amd-portavel-publico** ao lado dele. Lá ficam os perfis, os saves e o cache.
3. Em uma instalação nova, abra o EXE e selecione a sua pasta do jogo. [Guia de instalação](README.md#instalação-no-pc).

Se estava com a atualização pausada e quer usar a versão que veio no EXE novo, execute o comando abaixo e abra o aplicativo novamente.

```powershell
.\lx_amd-portavel-publico.exe --usar-esta-versao
```

## Voltar uma versão

Com o jogo fechado, execute .\lx_amd-portavel-publico.exe --voltar pelo PowerShell. A atualização automática fica pausada. O botão **Verificar atualizações** ou a opção --atualizar volta a consultar o canal.

[Branch de laboratório](https://github.com/lxferramentas/lx_amd/tree/laboratorio-hud).
