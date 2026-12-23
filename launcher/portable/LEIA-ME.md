# lx_amd portátil

Use Windows 10 ou 11 de 64 bits, PowerShell 7.4 ou superior, processador com AVX2 e GPU AMD com DirectX 12, Shader Model 6.6 e mesh shaders. Separe uma pasta gravável para o lx_amd. [Instalação do PowerShell](https://learn.microsoft.com/powershell/scripting/install/installing-powershell-on-windows).

1. Abra `lx_amd-portavel-publico.exe`. Ele cria `lx_amd-portavel-publico` ao lado do EXE.
2. Copie `bcpack-tables.bin` para `lx_amd-portavel-publico/dados/`, com esse mesmo nome. [Baixar a tabela na fonte original](https://raw.githubusercontent.com/eikkapine/jaxe/3592b6a07c2c2a13ec714b74f5cf76fb851e1174/crates/jaxe-formats/src/bcpack-tables.bin).
3. Use **Procurar** e selecione a pasta da sua instalação compatível que contém `game_scarlett_master.exe`. Clique em **Salvar** e em **Jogar**.

O SHA-256 esperado de `bcpack-tables.bin` é `1F1D4760419202BB5672F0C428CE51E456B5D08FBAEC8F371D043FD94E01C36B`. O motor verifica a tabela antes de iniciar.

## Controles

Use WASD para andar e dirigir, Shift para correr e F para entrar ou sair do veículo. Espaço pula a pé e aciona o freio de mão ao dirigir. E interage a pé e buzina no carro. Clique na janela para controlar a câmera pelo mouse. F2 alterna a captura do mouse e Esc abre a pausa.

Conecte o DualSense por USB ou Bluetooth. A interface do jogo indica A para X e B para círculo.

## Transferir uma partida

Com o jogo fechado, copie o conteúdo da pasta `partida-amd` da instalação de origem para `lx_amd-portavel-publico/dados/partida-amd/`. Mantenha `7952987A/saves/` e as subpastas que já estão dentro dela. Guarde uma cópia da partida de destino se ela já tiver progresso.

## Atualizações

Abra o EXE principal para que ele procure atualizações em segundo plano. Uma versão assinada e verificada fica disponível na próxima abertura. O perfil, a partida e os shaders continuam na pasta `dados`, compartilhada entre as versões.

Quem usa a primeira prévia pode abrir o novo EXE na mesma pasta para reutilizar seus dados. Para trocar de versão manualmente, execute um dos comandos abaixo no PowerShell aberto na pasta do EXE.

```powershell
.\lx_amd-portavel-publico.exe --voltar
.\lx_amd-portavel-publico.exe --atualizar
```

O primeiro seleciona a versão anterior e pausa a atualização automática. O segundo consulta o canal de novo. O código correspondente e as licenças acompanham o pacote. [Lançamentos do lx_amd](https://github.com/lxferramentas/lx_amd/releases).
