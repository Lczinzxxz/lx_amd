# LX AMD 2.1

Abra o instalador para preparar o launcher e selecionar a sua instalação do jogo. O pacote inclui o launcher, o motor Vulkan e os componentes gráficos. No primeiro acesso, abra **Componentes Gráficos → Motores do jogo → Instalar todos** para baixar LX DXR e LX Direto. A instalação do jogo é fornecida pelo jogador.

## Jogar e atualizar

- **F5** abre o LX Menu. Se você ativar o Villain Wear, o atalho de roupas fica no **F7**. O instalador preserva um atalho diferente de F5 que você já tenha escolhido.
- **Jogar** usa o perfil selecionado. **Preparar shaders** prepara o cache Vulkan do mesmo perfil, com andamento e cancelamento.
- **Configurações → Importar e exportar** contém a importação de saves e os botões para abrir os dados e o cache. Leve a pasta inteira, incluindo `motores`, quando mover o portátil. O seletor localiza os motores instalados junto do EXE. Se o jogo estiver em outro caminho no novo PC, selecione a pasta dele.
- **Configurações → Atualizações → Baixar atualização** abre os lançamentos do LX AMD. Execute o EXE da versão nova com o jogo e o launcher fechados.
- Os dados do LX DXR 2.0.3 continuam no local do portátil antigo. Importe os saves compatíveis com a opção do launcher ao mudar de motor.
- **LX Nitidez FSR** usa FSR 4 em Quality, Series S e limite de 60 FPS. **LX Fluidez** usa Balanced. **LX Resposta Rápida** ativa Frame Warp e Anti-Lag com teclado e mouse. **LX Ray Regeneration** é opcional e depende da GPU e do driver.

O portátil guarda `config.toml`, `gui.json`, `saves`, `state`, `mods`, `cache` e `logs` ao lado do launcher. O instalador atualiza o launcher, os componentes gráficos distribuídos e a documentação. Componentes substituídos ficam em `retorno`.

## Código e comunidade

- [Código-fonte e versões do LX AMD](https://github.com/Lczinzxxz/lx_amd/releases)
- [Base WingVIn 0.1.22](https://git.gtahub.st/wingvindev/WingVIn/releases/tag/0.1.22)
- [Discord do LX AMD](https://discord.gg/dTzaHW4kFp)

O código do launcher é GPL-3.0-or-later. Os créditos e os avisos dos componentes acompanham o portátil.
