# LX AMD com WingVIn 0.1.22

O LX AMD mantém o launcher GPL do WingVIn, com identidade própria, preparação manual de shaders, perfis Radeon e um instalador Windows em um arquivo. O código do WingVIn e os créditos de PengVIn seguem com a distribuição.

## Compilar para Windows

No ambiente MSVC com Windows SDK e as ferramentas da seção Windows de `docs/WINGVIN.md`, execute `cargo build --locked --release --target x86_64-pc-windows-msvc -p pengvin`. Use o executável `target/x86_64-pc-windows-msvc/release/pengvin.exe` ao montar a edição do LX.

Execute `packaging/lx-amd/Empacotar.ps1 -Launcher <pengvin.exe> -Runtime <pasta WingVIn 0.1.22> -Output <LX-AMD-Setup.exe>` com os componentes licenciados indicados no distribuível. O script usa o compilador do .NET Framework 4.x. O arquivo `packaging/lx-amd-version.txt` informa a versão do launcher e do instalador. Para remontar as artes da abertura, abra os arquivos Slint de `branding/src/lx` com o Slint Viewer 1.19.1.

## Revisão das outras bases

| Base revisada em 31/12/2026 | Recurso correspondente no LX |
| --- | --- |
| [WingVIn 0.1.22](https://git.gtahub.st/wingvindev/WingVIn/releases/tag/0.1.22) e [radar do PortWatch 6](https://portwatch-6.com/active-builds/) | Vulkan, FSR, XeFG, componentes separados, cache da GPU, HUD, conquistas e benchmark. |
| [Suspect 3.2.2](https://github.com/DKSus17/Suspect/releases/tag/v3.2.2) | O hotfix Radeon pertence ao motor Native de Suspect. O LX mantém o caminho Vulkan do Wing para Radeon, com RADV e detecção de dispositivo. |
| [Tequila 1.0.0](https://github.com/recompdev/Tequila/releases/tag/v1.0.0) | Wing já limita a admissão de workers pesados e usa pontos de retomada por RAM. Os ajustes do Tequila de WDDM, HDR, heap e barreiras exigem a integração do motor DirectX. |
| [Vodka Continued 1.1.5 e Darner](https://portwatch-6.com/active-builds/) | O caminho de memória e geração de quadros desta edição usa o controle de VRAM do Wing e os componentes XeFG e FSR licenciados. |
| Rodada local do Claude 2.0.3.51 | O preparo na interface usa o compilador Vulkan existente e o mesmo cache do jogo. O reaproveitamento de blobs DXIL, a retenção de mips DXR e a detecção DXGI continuam na base DirectX. |

Um teste de FPS comparativo exige o mesmo trecho, as mesmas configurações e caches com aquecimento equivalente.
