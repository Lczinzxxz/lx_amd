# Como atualizar o lx_amd portátil

## Atualizar pelo menu

1. Feche o jogo e abra `lx_amd-portavel-publico.exe` com internet.
2. No menu da Prévia 4 ou posterior, clique em **Verificar atualizações**. Aguarde a mensagem de instalação.
3. Feche o menu e abra o mesmo EXE de novo. Confira a versão abaixo de **lx_amd**.
4. Em **Placa de vídeo**, escolha a Radeon ou GeForce que você quer usar se o PC tiver placas de ambos os fabricantes. O modo GeForce está em prévia experimental.

O EXE também consulta o canal assinado em segundo plano, com intervalo de duas horas entre consultas. Nas prévias 2 e 3, use o comando abaixo no PowerShell aberto na pasta do EXE para verificar na hora. A instalação segue a mesma regra de reabertura.

```powershell
.\lx_amd-portavel-publico.exe --atualizar
```

## Primeira instalação ou troca da Prévia 1

1. Abra a página de lançamentos e baixe `lx_amd-portavel-publico.exe` nos arquivos da última prévia publicada. [Lançamentos do lx_amd](https://github.com/lxferramentas/lx_amd/releases/latest).
2. Se já usa o portátil, feche o jogo e salve o novo EXE na pasta em que fica o anterior. A pasta `lx_amd-portavel-publico\dados` guarda suas configurações, partidas e o cache de shaders.
3. Abra o EXE. Em uma instalação nova, selecione sua pasta de jogo e siga os requisitos do guia de instalação. [Guia de instalação](https://github.com/lxferramentas/lx_amd#instalação-no-pc).

## Voltar uma versão

Feche o jogo. No PowerShell da pasta do EXE, rode `.\lx_amd-portavel-publico.exe --voltar` e abra o portátil novamente. Isso pausa a atualização automática. Use `--atualizar` quando quiser voltar a consultar o canal.

As versões do canal assinado ficam na página de lançamentos. [Lançamentos do lx_amd](https://github.com/lxferramentas/lx_amd/releases).
