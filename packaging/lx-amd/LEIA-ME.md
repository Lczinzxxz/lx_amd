# LX AMD 2.1

Abra o instalador para preparar o launcher e selecionar a sua instalação do jogo. O pacote inclui o launcher, o motor Vulkan e os componentes gráficos. A instalação do jogo é fornecida pelo jogador.

## Jogar e atualizar

- O LX Menu vem desativado. Ative-o em **Mods** para usar o **F5** no modo história. O launcher também ativa o VISE, que carrega o menu. O Villain Wear usa **F7**.
- **Alt+Enter** alterna entre janela e tela cheia no motor Vulkan.
- **Jogar** usa o perfil selecionado. **Preparar shaders** prepara o cache Vulkan do mesmo perfil, com andamento e cancelamento.
- **Configurações → Importar e exportar** contém a importação de saves e os botões para abrir os dados e o cache. Leve a pasta do LX AMD quando mover o portátil. Se o jogo estiver em outro caminho no novo PC, selecione a pasta dele.
- **Configurações → Atualizações → Baixar atualização** abre os lançamentos do LX AMD. Execute o EXE da versão nova com o jogo e o launcher fechados.
- Os dados do LX DXR 2.0.3 continuam no local do portátil antigo. Importe os saves compatíveis com a opção do launcher ao mudar de motor.
- O portátil começa no perfil **Padrão**. Os ajustes de resolução, FSR, geração de quadros e Ray Regeneration ficam em **Gráficos**.
- Em uma Radeon compatível, use o LX AMD Vulkan normalmente. Em uma GeForce RTX, **Configurações → Sistema → Hardware → Vulkan NVIDIA (experimental)** habilita a prévia com DLSS Super Resolution e Ray Reconstruction, conforme a capacidade detectada no driver. Em um PC com duas GPUs, escolha uma delas em **Hardware** para substituir a seleção automática.
- Em **Motores do jogo → Adicionar launcher**, cadastre outro launcher já instalado.

O portátil guarda `config.toml`, `gui.json`, `saves`, `state`, `mods` e `logs` ao lado do launcher. A pasta de cache pode ficar em outro disco pelo ajuste `paths.cache`. O instalador atualiza o launcher, os componentes gráficos distribuídos e a documentação. Componentes substituídos ficam em `retorno`.

## Código e comunidade

- [Código-fonte e versões do LX AMD](https://github.com/Lczinzxxz/lx_amd/releases)
- [Base WingVIn 0.1.22](https://git.gtahub.st/wingvindev/WingVIn/releases/tag/0.1.22)
- [Discord do LX AMD](https://discord.gg/dTzaHW4kFp)

O código do launcher é GPL-3.0-or-later. Os créditos e os avisos dos componentes acompanham o portátil.
