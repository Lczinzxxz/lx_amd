# DirectX 12 do LX AMD

Os patches partem dos arquivos de código-fonte DXR que acompanham o LX 2.1.4. Cada patch corresponde à mesma placa do arquivo de base. O script de empacotamento recebe os dois executáveis e o manifesto de hashes pelo parâmetro `-DxrRuntime`.

| Patch | Alteração |
| --- | --- |
| `radeon.patch` | Encerra a preparação offline diante de recusas repetidas do driver com RAM disponível. Grava o histórico de esperas durante a partida e prioriza as computações medidas nas aberturas seguintes. |
| `geforce.patch` | Inclui as mesmas correções e o suporte a `LARP_PIPELINE_ASK_AHEAD=1`. O vínculo do PSO pode antecipar o trabalho na fila, e essa opção preserva a identidade do manifesto. |

O limite de espera de um quadro para pipelines gráficos continua separado das esperas obrigatórias de compute e culling. A detecção no preparo offline exige 128 recusas `E_OUTOFMEMORY`, zero PSOs novos e pelo menos 4 GiB de folga em cada medição de memória. Uma tentativa bem-sucedida usando os bytes do cache vale como reutilização. A proteção continua restrita ao comando de preparo.

As esperas completadas acionam a manutenção do cache em intervalos de pelo menos 20 s. O escritor grava e mescla os tempos num arquivo de histórico por placa e driver. As próximas sessões usam esses tempos para antecipar as computações que atrasaram a entrada na campanha, mesmo quando a sessão anterior terminou durante a carga.

Para reconstruir uma variante, extraia o arquivo de código-fonte correspondente da 2.1.4. Nesse diretório, aplique o patch com `git apply --ignore-space-change <patch>` e compile com `cargo build --offline --locked --release -p larp` usando o SDK MSVC, o DXC e `LARP_BUILD=2.0.3.50`. Preserve os runtimes Agility e FSR, o compilador DXIL e as substituições de shader do pacote DXR. O patch mantém o formato dos blobs e os espaços de cache por placa.

A política de recusa segue a correção de Kole em Ememas07/tequila#81. A antecipação por vínculo vem do código GPL do ramo Radeon do LX 2.1.4, que registra a integração de Clancy 2.0 `b21b2c88`. A correção de streaming do Tequila Native usa heaps e filas próprios daquele motor. [Tequila 1.1.0](https://github.com/recompdev/tequila/releases/tag/v1.1.0) · [Limite de recusas](https://github.com/recompdev/tequila/commit/f7b9ea7597f9f2f8e42f6c82fe979e56e7123f9e) · [Antecipação no Tequila](https://github.com/recompdev/tequila/commit/dd6a1e17673bcd0182aae5efdb2411732cfb714d) · [Streaming no Tequila](https://github.com/recompdev/tequila/commit/b00bc90b7cf8d0c14bba62c620427abe45eac35c)
