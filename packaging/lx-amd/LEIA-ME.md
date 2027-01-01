# LX AMD 2.1

Abra o instalador para preparar o launcher e selecionar a sua instalação do jogo. O pacote inclui o launcher, o motor Vulkan e os componentes gráficos. A instalação do jogo é fornecida pelo jogador.

## Jogar e atualizar

- O LX Menu vem desativado. Ative-o em **Mods** para abrir com **F5** no modo história. O menu funciona com o VISE desligado.
- **Alt+Enter** alterna entre janela e tela cheia. O **F3** usa o painel do LX AMD nos dois motores. Dentro do DirectX 12, o **F9** abre os detalhes do motor.
- **Jogar** usa o perfil selecionado. **Preparar shaders** trabalha com o cache do motor selecionado, com andamento e cancelamento. Jogue uma vez no DirectX 12 para registrar os pipelines antes de prepará-los.
- **Mods → Explorar** busca e instala pacotes do catálogo PengVIn com distribuição para Windows. Esses mods usam a interface do Vulkan. O F5 abre o LX Menu com a mesma interface nos dois motores.
- **Configurações → Importar e exportar** contém a importação de saves e os botões para abrir os dados e o cache. Leve a pasta do LX AMD quando mover o portátil. Se o jogo estiver em outro caminho no novo PC, selecione a pasta dele.
- **Configurações → Atualizações → Baixar atualização** abre os lançamentos do LX AMD. Execute o EXE da versão nova com o jogo e o launcher fechados.
- Os dados do LX DXR 2.0.3 continuam no local do portátil antigo. Importe os saves compatíveis com a opção do launcher ao mudar de motor.
- O portátil começa no perfil **Padrão**. Os ajustes de resolução, FSR, geração de quadros e Ray Regeneration ficam em **Gráficos**.
- Em **Motores do jogo**, o modo **Automático** escolhe Vulkan na Radeon e LX DXR (DirectX 12) na GeForce RTX. Também é possível selecionar o motor manualmente. Na primeira abertura do LX DXR, o launcher baixa e verifica o pacote oficial do LX. Os motores usam a mesma pasta do jogo e os salvamentos do perfil. Cada motor guarda seu próprio cache.
- Os dois motores seguem as preferências de abertura e idioma do launcher. Resolução, modo de janela, HDR, texturas, upscaler e geração de quadros são aplicados conforme a compatibilidade do motor e da placa.
- Em **Motores do jogo → Adicionar launcher**, cadastre outro launcher já instalado.

O portátil guarda `config.toml`, `gui.json`, `saves`, `state`, `mods` e `logs` ao lado do launcher. A pasta de cache pode ficar em outro disco pelo ajuste `paths.cache`. O instalador atualiza o launcher, os componentes gráficos distribuídos e a documentação. Componentes substituídos ficam em `retorno`.

## Código e comunidade

- [Código-fonte e versões do LX AMD](https://github.com/Lczinzxxz/lx_amd/releases)
- [Base WingVIn 0.1.22](https://git.gtahub.st/wingvindev/WingVIn/releases/tag/0.1.22)
- [Discord do LX AMD](https://discord.gg/dTzaHW4kFp)

O código do launcher é GPL-3.0-or-later. Os créditos e os avisos dos componentes acompanham o portátil.
