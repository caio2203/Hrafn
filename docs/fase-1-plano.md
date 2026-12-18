# Plano da Fase 1: daemon local, protocolo e anexar pela linha de comando

**Estado em 18/12/2026:** PRs 0 a 9 concluídos e mesclados; o critério de pronto foi demonstrado pelo client agent sobre o artefato do CI do commit `b555e53` (12 casos PASSOU, 0 FALHOU, incluindo `vi`, `htop` e `kill -9` do daemon). O PR 10 (Windows no CI, opção (a) da decisão 5) entrou pela metade: `hrafn-proto` e `hrafn-holder` compilam e testam no Windows; `hrafn-emu` não compila lá por causa do STL do MSVC contra o Zig 0.16 (ver `GOAL.md`). O texto abaixo é o plano original e não foi reescrito.

Dec 17, 2026. Só documento: nenhum código da Fase 1 foi escrito. Referência somente leitura: `herdr-core` no commit `0a7e36a` (Apache 2.0). Todos os caminhos `arquivo:linha` abaixo são relativos a `crates/herdr-core/src/` desse repositório, e os 74 números de linha citados foram conferidos um a um contra o código em 17/12.

## 1. O que a Fase 1 entrega

Segundo `plano-hrafn.md` e `GOAL.md` (RF2), já com a decisão de 17/12 de não ter cliente TUI:

- Holder separado, com os PTYs e uma cauda de 1 MiB de saída por terminal.
- Daemon local (`hrafnd`) com protocolo JSON-RPC por socket Unix e canais binários com créditos.
- Eventos numerados.
- CLI não interativa (`run`, `ls`, `send`, `read`, `connect`) e um `attach` simples que só repassa bytes.
- Cliente de teste do protocolo, sem interface, que valida o daemon sem o GUI.
- Pronto quando: abrir `htop` ou `vim` numa sessão do daemon via `hrafn attach`, desanexar, reanexar e ver a tela repintada pelo snapshot, sem lixo; reiniciar o daemon não mata o shell; os testes do cliente de teste passam em `cargo test`.

Fora da Fase 1: layout, sessões, abas e splits (Fase 2), estado de atenção e `wait --attention` (Fase 2), GUI (Fase 3), Lua (Fase 4), outras máquinas (Fase 5).

## 2. Estado atual do código

- Pronto e na `main`: `hrafn-emu` (trait `Emulador` com 3 funções e `GhosttyEmu`), `hrafn-holder` (biblioteca `Pty` sobre `portable-pty`, com um `main.rs` vazio), binário `fase0`, `ghostty-vt` vendorizado, testes profundos (golden, fuzz, estresse) e client agent.
- Esqueletos de uma linha: `hrafn-proto`, `hrafn-client`, `hrafn` e `hrafnd`. Não existe protocolo, socket, daemon, attach nem cliente de teste.
- Regras de dependência (`arquitetura.toml`): `hrafnd` depende de `hrafn-proto`, `hrafn-emu` e `hrafn-holder`; `hrafn-holder` não depende de nenhuma crate interna; `hrafn` e `hrafn-gui` dependem só de `hrafn-client`; `hrafn-client` depende de `hrafn-lua`, `hrafn-proto` e `hrafn-emu`.

## 3. O que reaproveitar do herdr-core

Cada linha diz: peça, arquivo no herdr-core, onde cai no Hrafn, o que adaptar e o acoplamento. Todo arquivo copiado leva cabeçalho de origem Apache 2.0 e entrada no `NOTICE` (RNF5), e o que for alterado fica descrito no cabeçalho.

| Peça | Origem (herdr-core) | Destino no Hrafn | Adaptar | Acoplamento |
| --- | --- | --- | --- | --- |
| Holder: dono dos PTYs, cauda de 1 MiB por terminal, thread de entrada própria | `holder.rs` (532 linhas): `TAIL_BYTES`:17, `Term`:21, `Core`:41, `State`:58, `Holder`:70, `run`:83 | `hrafn-holder` (vira binário e biblioteca) | Trocar o `platform::Pty` deles pelo `Pty` que já existe no `hrafn-holder` (`portable-pty`). Decidir se o holder reinicia o daemon sozinho como o deles (ver decisão 6) | Nenhum de rede, layout ou sistema |
| Fila de saída com marcas d'água | `holder/output.rs` (531): `HIGH`/`LOW`:8-10 (64 e 32 KiB), `Lane`:42, `Phase`:50, `OutputQueue`:100, `push_response`:149 | `hrafn-holder` | Quase direto. É controle de fluxo em bytes por conexão, não crédito por canal | Nenhum |
| Protocolo daemon e holder: `[kind u8][terminal u32][len u32][payload]` | `holder_proto.rs` (161): `Hello`:35, `Spawn`:43, `Welcome`:78, `frame`:128, `read`:142; tipos 1 a 9 e 101 a 108 | `hrafn-holder` (como `hrafn-holder` não depende de nada interno e o `hrafnd` depende dele, o contrato mora aí) | Direto. Versão checada em `Hello` e `Welcome` | Nenhum |
| Quadros do protocolo cliente e daemon: `[canal u32][tipo u8][len u32][corpo]`, créditos | `wire.rs` (539): `encode`:35, `read_frame`:54, `Heard`:68, `Conn`:120, `Stream`:163, `Outbox`:178, `credit`:311; `WINDOW` 256 KiB:28, `MAX_PENDING` 4 MiB:30, `MAX_CONTROL` 64 MiB:32 | `hrafn-proto` (formato e constantes), com a E/S assíncrona em `hrafnd` e `hrafn-client` | O formato é idêntico ao da arquitetura (`canal u32 | tipo u8 | tamanho u32 | corpo`). Manter `DATA`, `CREDIT`, `CLOSE` e `RESIZE`. Não trazer `FOCUS`, `FACTS`, `SIZE_CONTROL` nem `AUTOMATIC_INPUT` (modelo de líder e observador do herdr) sem decidir (decisão 3). Remover `Conn::for_network`:139 e o campo `relayed`:170-171 | Rede, indireto. Usa `tokio` direto: ver decisão 4 |
| Envelopes JSON-RPC 2.0 e erros | `rpc.rs` (203): `RpcError`:7, `parse_params`:73, `response`:78, `openrpc`:93 | `hrafn-proto` | O documento OpenRPC gerado é opcional; o plano usa `schemars` para o schema | Nenhum |
| Eventos numerados | `events.rs` (336): `Events`:17 (`seq`), `Filter`:23, `Sink`:94, `Sub`:107, `snapshot`:128, `PLAIN_QUEUE`:14 (1024) | `hrafnd` | Tirar `here_only` e os espelhos de outras máquinas (`st.mirrors`:123), que são da rede. Quem fica para trás recebe `missed` mais um snapshot novo, e não o histórico desde N | `Filter::here_only` e `mirrors` são rede |
| Anexar com snapshot | `viewers.rs` (643): `AttachRequest`:88, `attach`:100, `output`:190, `recovery_paints`:609, `first_paint`:621, `paint_state`:632 | `hrafnd` (a lógica) e `ghostty-vt` (o `paint`, ver seção 4) | A primeira pintura é um fluxo de bytes (reset, histórico, tela, modos e cursor) gerado da tela headless do daemon. Isso cabe na regra "bytes, não células". Simplificar o modelo de líder, observador e controle de tamanho | Nenhum de rede. `win32_input` é modo do programa, não de plataforma |
| `attach` da CLI | `attach.rs` (450): `find_detach`:33, `take_replies`:112, `run`:167, `read_frame`:341; `RESET`:24 | `hrafn` (CLI) | Ver seção 5: o deles faz mais do que repassar bytes | Nenhum de rede |
| Servidor: lock por sessão, socket local, heartbeat | `server.rs` (805): `serve`:59, `Identity`:151, `heartbeat`:428, `Inflight`:566 | `hrafnd` | Remover `network_hello`:283 e tudo de `crate::remote` e `crate::network` | Rede |
| Ligação do daemon com o holder, reinício e adoção | `runtime.rs` (652): `Core`:25, `Link`:125, `start`:227; `runtime/holders.rs` (529): `start_holder`:11, `read_holder`:343, `relink`:408, `holder_frames`:453, `spawn_result`:490 | `hrafnd` | É o núcleo de "reiniciar o daemon não mata o shell". Tirar os campos `network` (`runtime.rs`:27) e `peers: ... remote::Peer` (`runtime.rs`:100) | Rede (campos) |
| Registro de terminais (IDs `t7`, rótulos, ciclo de vida) | `terminals.rs` (611): `Terminal`:14, `address`:178, `Registry`:215, `NewTerminal`:231 | `hrafnd` na Fase 1; vira o modelo tipado de `hrafn-proto` na Fase 2 | Estado puro, sem E/S, fácil de testar | Nenhum |
| Caminhos (socket do daemon e do holder, estado) e escrita atômica | `paths.rs` (153): `Paths`:9, `from_env`:25, `write_atomic`:76 | `hrafn-proto` (módulo pequeno, para o `hrafn-client` e o `hrafnd` usarem o mesmo) | O `hrafn-holder` não depende de `hrafn-proto`, então recebe o caminho do seu socket por argumento. A arquitetura fixa `$XDG_RUNTIME_DIR/hrafn/hrafnd.sock` no Linux e no macOS, mas o macOS normalmente não define essa variável: definir o diretório alternativo (por exemplo, `$TMPDIR` do usuário) antes do PR 1 | Nenhum |
| Plataforma Unix: PTY, grupos de processo, limite de descritores, spawn destacado | `platform/unix.rs` (1043): `holder_endpoints`:71, `endpoints`:128, `raise_nofile_limit`:245, `spawn_detached`:298 | `hrafn-holder` e `hrafnd` | Só as partes que o `portable-pty` não cobre (`spawn_detached`, limite de descritores). Blocos `cfg(target_os)` para macOS e Linux | macOS e Linux |
| CLI | `cli.rs` (930): `Cli`:33, `Cmd`:42, `main`:177, `follow_events`:733, `connect`:772, `pump`:861 | `hrafn` | Só como referência da forma dos comandos; tem comandos de rede e de painel que não entram | Rede e painéis |

Não entra na Fase 1: `network/`, `relay.rs`, `remote.rs`, `stitch.rs` e `machines.rs` (Fase 5), `platform/windows.rs` e `platform/systemd.rs` e `macos_launchd.rs` (ver decisão 5), `notes.rs`, `picker.rs`, `resume.rs` e `keys.rs`.

## 4. O snapshot: dependência que o plano não previa

O `viewers.rs` gera a primeira pintura a partir de `screen.paint_with_reflow(...)` e `screen.continuation()` (`viewers.rs`:621-630). Esses métodos, e o `snapshot()` binário, estão no binding `ghostty-vt` do herdr-core (`crates/ghostty-vt/src/lib.rs`: `continuation`:441, `paint`:737, `paint_with_reflow`:742, `snapshot`:854), e **não** no binding que vendorizamos do repositório herdr. A biblioteca em Zig que vendorizamos já traz os cabeçalhos `formatter.h` e `snapshot.h`, mas ainda não conferi se o `paint` usa opções que a nossa versão do libghostty-vt não tem.

Consequências para a Fase 1:

1. Um PR próprio porta `paint`, `paint_with_reflow` e `continuation` (e o `snapshot` binário, se for usado) para `crates/ghostty-vt`, com NOTICE.
2. A trait `Emulador` tem hoje 3 funções (receber bytes, redimensionar, ler grade). Gerar o repaint é uma quarta capacidade, o que contraria a arquitetura (decisão 1).
3. O teste que prova que isso funciona é uma propriedade: para qualquer entrada, `repintar(emulador A)` alimentado num emulador B novo produz a mesma grade e o mesmo cursor que A. Dá para rodar com o gerador de entrada aleatória e as fixtures que já existem em `hrafn-emu`, e com gravações de `htop` e `vim` (o critério de pronto).
4. Um snapshot binário não deve ser guardado em disco entre versões do libghostty-vt: o próprio comentário do herdr-core avisa que ele pode não decodificar em outra versão do Ghostty (`restore`, `lib.rs`:857-858).

## 5. O `attach` da CLI: o do herdr faz mais do que queremos

O `attach.rs` do herdr-core não é só repasse de bytes. Além de modo raw e da tecla de desanexar, ele pergunta ao terminal externo as cores e o tamanho da célula (`ASK_DISPLAY`:17), extrai as respostas da entrada (`take_replies`:112) e, ao sair, manda uma longa sequência de reset (`RESET`:24) para desfazer o que o programa tenha mudado no terminal de fora.

Para o Hrafn, a especificação é a mais simples: terminal local em modo raw, entrada para o canal do terminal, canal para a saída, SIGWINCH vira mensagem de resize, tecla de detach e snapshot ao anexar. Do arquivo do herdr aproveitar:

- `find_detach`:33, que reconhece a tecla de desanexar como byte de controle, em sequência Kitty (`CSI code;M u`) e em modifyOtherKeys. Em terminais modernos só o byte de controle não basta.
- O `RESET`:24, ou uma versão menor, ao sair: sem ele, depois de desanexar de um `vim` o terminal de fora fica em modo estranho (rato, colar entre aspas, tela alternativa).
- `incomplete_tail`:59, para não cortar uma sequência de escape no meio.

Não trazer: `ASK_DISPLAY` e `take_replies`. No Hrafn quem emula é o cliente, e a CLI não emula. As consultas do programa (cores, tamanho) devem chegar ao terminal de fora e a resposta voltar pelo mesmo canal, sem ninguém interceptar.

## 6. Ordem de PRs

PRs pequenos, cada um com CI verde (Qualidade, Arquitetura, Artefato Linux) e o macOS acompanhado. O cliente de teste nasce no PR 4 e cresce em cada PR seguinte. Cada PR que copia código do herdr-core leva o cabeçalho de origem e a entrada no `NOTICE`, e a revisão confere isso (hoje não há checagem automática).

0. **Especificação do protocolo v0 (só documento).** Cada método, evento e quadro com exemplos, a negociação `hello { versao_proto, ... }` com recusa de versão desconhecida, o campo `desde` reservado como opcional em `terminal.attach` e `eventos.assinar` (a Fase 1 responde sempre com snapshot, mas o protocolo já o aceita para a Fase 5), os nomes dos métodos (decisão 7) e a lista de eventos do plano (`terminal.criado`, `saiu`, `titulo`, `cwd` e processo em primeiro plano). Pré-requisito do PR 1.
1. **`hrafn-proto`: quadros, `hello` e JSON-RPC.** Formato `canal | tipo | tamanho | corpo`, constantes, limites, `hello` e versão, envelopes de erro, módulo de caminhos. Sem `tokio`. Testes: ida e volta, truncamento em cada byte, fuzz de entrada aleatória e hostil (nunca entra em pânico, nunca aloca além do limite de 16 MiB), versão desconhecida recusada.
2. **`ghostty-vt` e `hrafn-emu`: repintar a tela.** Só começa depois da decisão 1 (ela decide como o repaint entra na trait). Portar `paint`, `paint_with_reflow` e `continuation`; teste de propriedade A para B e fixtures de `htop` e `vim`. Antes, um spike curto para confirmar que o libghostty-vt vendorizado suporta as opções do `paint`.
3. **`hrafn-holder`: processo holder.** Binário e biblioteca, socket local (o caminho chega por argumento, porque o holder não depende de `hrafn-proto`), protocolo `holder_proto`, cauda de 1 MiB, fila de saída com marcas d'água, thread de entrada, `spawn_detached` e `raise_nofile_limit`. Testes: mais de 1 MiB de saída com a cauda conferida, fuzz do `holder_proto`, daemon que desconecta e reconecta com os shells vivos, cliente lento que não bloqueia os outros. Antes de portar, conferir que o `portable-pty` cobre o que o holder do herdr usa do sistema (processo em primeiro plano e entrega de `SIGHUP`).
4. **`hrafnd`: núcleo e cliente de teste.** Lock e socket por sessão (pasta com permissão 0700), ligação com o holder (acha o executável ao lado do `hrafnd` ou por `HRAFN_HOLDER`; sobe se faltar; adota após reinício), registro de terminais, `terminal.run`, `ls`, `kill`, `resize`, `send` e `read` (o `read` devolve o texto da grade headless do `hrafn-emu`). O cliente de teste mora em `crates/hrafnd/tests/` e fala o protocolo pelo `hrafn-proto`, sem depender de `hrafn-client` (a regra de `arquitetura.toml` proíbe `hrafnd` de depender dele): conecta, faz `hello`, abre um terminal, manda bytes e confere a saída. Testes: dois `hrafnd` ao mesmo tempo (o segundo recusa pelo lock), versão do holder diferente.
5. **`hrafnd`: eventos numerados.** `eventos.assinar` com `seq`, `terminal.criado`, `saiu`, `titulo`, `cwd` e processo em primeiro plano, e `missed` mais snapshot para quem atrasa. Testes: ordem e ausência de buraco, assinante lento.
6. **`hrafnd` e `hrafn-proto`: canais binários, créditos e `terminal.attach` com snapshot.** O snapshot vem do PR 2. Regra de tamanho do PTY conforme a decisão 3, com teste do segundo `attach`. Testes: desanexar e reanexar 1000 vezes com saída contínua e numerada (nada perdido ou duplicado depois do snapshot), cliente que não lê (descarte e novo snapshot após `MAX_PENDING`), vários terminais ao mesmo tempo.
7. **`hrafn-client`: base mínima.** Hoje é esqueleto, e a CLI só pode depender dele. Conecta ao socket, faz o `hello`, expõe as chamadas do protocolo e o canal de attach, e sobe o `hrafnd` quando não o encontra (decisão 6). Sem emulador e sem Lua nesta fase.
8. **`hrafn`: CLI.** `run`, `ls`, `send`, `read`, `connect` (stdio) e o `attach` simples da seção 5. Testes de ponta a ponta com a CLI contra o daemon real.
9. **Reinício do daemon e critério de pronto.** Matar o `hrafnd` com `kill -9` no meio da saída, subir de novo, conferir que o shell continua, que a cauda está inteira e que a tela foi refeita direito (aqui `continuation` é exercitada). Casos reais no client agent: os 3 casos da Fase 1 hoje PENDENTES passam a rodar sobre o artefato do CI, incluindo `htop` e `vim`. Se o `kill -9` for instável no runner de macOS, marcar o teste como ignorado só lá, com a justificativa no código.
10. **Windows no CI** (se a decisão 5 mandar fazer na Fase 1). `hrafn-proto`, `hrafn-emu` e `hrafn-holder` compilando e testando no runner Windows; named pipes e ConPTY só depois.

## 7. Testes profundos exigidos

Além dos testes por PR acima, a Fase 1 só termina com:

- **Fuzz de framing:** entrada aleatória e hostil no decodificador do `hrafn-proto` e do `holder_proto` (quadro com tamanho gigante, cabeçalho truncado, tipo desconhecido); nunca pânico, nunca alocação sem limite.
- **Estresse de reconexão:** anexar e desanexar centenas de vezes durante saída contínua numerada; depois do snapshot não pode haver buraco nem repetição.
- **Reinício do daemon sem matar o shell:** `kill -9` do `hrafnd` e do cliente no meio de saída grande, com os shells e a cauda conferidos depois.
- **Repaint como propriedade:** `repintar(A)` aplicado em B dá a mesma grade, sobre entrada aleatória e sobre gravações de programas reais.
- **Isolamento:** um cliente lento ou parado não bloqueia o daemon nem os outros clientes; muitos terminais concorrentes sem mistura de saída (como o teste de 30 PTYs da Fase 0).
- **Testes dos testes:** quebrar o código de propósito (mutação) e confirmar que o teste falha, como foi feito na Fase 0 e no `hrafn-0001`.
- **macOS:** os testes de muitos PTYs já falharam no runner com `openpty` recusado (erro -6); os testes novos devem tolerar recusa por falta de recurso ou limitar a concorrência.

Onde cada um entra: fuzz do `hrafn-proto` e `hello` com versão desconhecida no PR 1; propriedade do repaint no PR 2; fuzz do `holder_proto`, cauda e cliente lento no PR 3; dois daemons, lock e versão do holder no PR 4; ordem dos eventos no PR 5; estresse de reconexão, cliente que não lê e segundo `attach` no PR 6; `kill -9` e critério de pronto no PR 9. A mutação (quebrar o código e ver o teste falhar) se repete em cada PR, e o resultado vai na descrição dele.

## 8. Riscos

- **Quem responde as consultas do terminal (cores, posição do cursor, DA1).** O emulador do daemon é headless e o cliente também emula. Se os dois responderem, o programa recebe a resposta duas vezes. O `hrafn-emu` já tem `respostas_pendentes`; o daemon deve descartá-las e só o cliente responder (decisão 2).
- **Tamanho do PTY com vários clientes.** O herdr tem um modelo de líder e observador (`wire.rs`:24-25, `viewers.rs`:596). Sem regra, o `resize` de um cliente desmonta a tela do outro (decisão 3).
- **Cauda de 1 MiB cortada no meio de uma sequência de escape.** Ao reconstruir a tela do daemon depois de um reinício, o início da cauda pode estar no meio de um escape; por isso o herdr tem `continuation`. Entra nos testes do PR 8.
- **Threads.** Cada `Terminal` do ghostty-vt só pode ser usado por uma thread por vez (a ligação vendorizada marca `Send`, e não `Sync`). Uma thread por terminal, como no plano.
- **Windows.** Named pipes e ConPTY têm comportamento próprio, e o `platform/windows.rs` do herdr-core tem 1016 linhas. O RNF4 manda testar desde a Fase 1; a decisão 5 define o tamanho disso.
- **Código copiado.** Cada arquivo traz cabeçalho de origem e entrada no `NOTICE`, e as alterações ficam descritas. Esquecer isso viola o RNF5.
- **Zig 0.16 no CI** em todos os jobs, inclusive macOS, que agora compila o libghostty-vt pelo fonte.
- **Dois daemons ao mesmo tempo.** Um `hrafnd` novo pode subir enquanto o antigo ainda está morrendo, e os dois tentariam adotar o mesmo holder (PTYs com dois donos). O lock por sessão (`server.rs`:59) precisa cobrir esse caso; testado no PR 4.
- **Versão do holder diferente da do daemon.** O `Hello` falha se as versões não batem. O caso de uso do holder é justamente atualizar o daemon sem matar os shells, então o daemon novo precisa de uma política (o herdr tem o tipo `DRAIN`, `holder_proto.rs`:23, para um holder antigo parar de aceitar terminais novos). Definir no PR 3.
- **Segurança do socket.** A arquitetura já fixa permissão 0700 na pasta (`arquitetura-hrafn.md`, seção de rede). O herdr tem uma `Identity` no servidor (`server.rs`:151) que precisa ser entendida antes de ser trazida; não trazer sem saber o que ela protege.
- **Escapes arbitrários.** `read` e `attach` repassam bytes do PTY ao terminal de quem chama (título, área de transferência, OSC). A CLI não filtra, de propósito; o risco está descrito na seção de segurança da arquitetura e a CLI deve avisar na documentação.
- **Limite de descritores no macOS.** Muitos PTYs mais sockets de clientes podem estourar o limite; `raise_nofile_limit` (`platform/unix.rs`:245) entra no PR 3.
- **`portable-pty` contra o `Pty` do herdr.** Ainda não conferi se o `portable-pty` dá o processo em primeiro plano (tipo `FOREGROUND`, `holder_proto.rs`:21) e a entrega de `SIGHUP` que o holder do herdr usa. Se não der, o `hrafn-holder` precisa de código de plataforma próprio. Conferir no início do PR 3.
- **Nomes antigos.** O `plano-hrafn.md` chama as crates de `<nome>-daemon` e `<nome>-cli`; os nomes reais são `hrafnd` e `hrafn`.

## 9. Decisões que o dono precisa tomar

1. **Snapshot e a trait.** Gerar o repaint no daemon (como o herdr, recomendado) ou reenviar a cauda crua de 1 MiB? O repaint exige acrescentar uma quarta capacidade ao `Emulador` (ou uma trait de extensão), e a arquitetura fixa três funções.
2. **Quem responde as consultas do terminal.** Recomendo só o cliente; o emulador do daemon descarta as respostas.
3. **Tamanho do PTY com vários clientes.** Recomendo copiar a regra do herdr (um líder controla o tamanho, os outros observam), mas só com o que a Fase 1 precisa; ou aceitar um cliente por terminal na Fase 1.
4. **`hrafn-proto` síncrono e sem `tokio`.** O `wire.rs` do herdr usa `tokio` direto, e a arquitetura lista `serde` e `schemars` para o `hrafn-proto` e `tokio` para o `hrafnd` e o `hrafn-client`. Recomendo manter o proto puro (codifica e decodifica bytes) e deixar a E/S assíncrona nos consumidores.
5. **Windows na Fase 1.** O RNF4 diz "Linux e Windows testados desde a Fase 1". Opções: (a) só compilar e testar `hrafn-proto`, `hrafn-emu` e `hrafn-holder` no Windows no CI; (b) fazer named pipes e ConPTY completos (o maior risco do plano); (c) adiar tudo de Windows para a Fase 2 e mudar o RNF4.
6. **Quem sobe quem.** A arquitetura diz que o `hrafnd` inicia o holder. O holder do herdr também reinicia o core sozinho se ele cair. Recomendo não trazer esse supervisor: o cliente sobe o daemon quando não o encontra.
7. **Nomes dos métodos e eventos do protocolo v0** (`terminal.run`, `terminal.attach` e os eventos), propostos na arquitetura. Viram o PR 0 (documento); confirmar antes do PR 1.
8. **Eventos "desde N".** O herdr entrega um snapshot a quem atrasa e, pelo que li, não guarda histórico para reenviar a partir de N (uma busca por `since`, `from_seq` e `replay` no herdr-core não achou nada). Recomendo o mesmo na Fase 1 (snapshot), com o campo `desde` já reservado como opcional no protocolo (PR 0), e deixar o histórico de eventos para a Fase 5, onde a reconexão exige "desde N" para os bytes do terminal.
9. **Onde fica o diretório do socket no macOS**, que normalmente não define `$XDG_RUNTIME_DIR` (a arquitetura o fixa para Linux e macOS). Recomendo cair em um diretório do usuário com permissão 0700.

## 10. O que ainda não verifiquei

- Se o libghostty-vt vendorizado suporta as opções que o `paint` do herdr-core usa (spike no PR 2).
- Se o `events.rs` tem replay a partir de N: li só o início (linhas 1-173) e uma busca por `since`, `from_seq` e `replay` no herdr-core não achou nada. Afirmo apenas o que vi (`seq` e snapshot).
- O comportamento do herdr-core no macOS e no Windows: li só a estrutura dos arquivos de plataforma.
