# Protocolo v0

Dec 17, 2026. Especificação do PR 0 da Fase 1 (`docs/fase-1-plano.md`). A v0 está implementada pelos PRs 1 a 8 da Fase 1: `hrafn-proto` (quadros e JSON-RPC), `hrafnd` (daemon), `hrafn-client` (cliente) e `hrafn` (CLI). Decisões adotadas em 17/12: `hrafn-proto` síncrono e sem `tokio` (4), nomes desta página (7), eventos "desde N" respondidos com snapshot e `desde` reservado (8), diretório do socket com alternativa fora do `$XDG_RUNTIME_DIR` (9), repaint gerado no daemon e só o cliente responde consultas do terminal (1 e 2), líder controla o tamanho (3).

Escopo da v0: o que a Fase 1 precisa (terminais, anexar, eventos). Layout, atenção e máquinas ficam reservados para as Fases 2 e 5 e não estão aqui. Regra do protocolo: **bytes, não células**.

## 1. Transporte e caminhos

- Socket Unix de fluxo (`SOCK_STREAM`). Windows (named pipe) fica fora da Fase 1.
- Diretório de execução, nesta ordem: `$XDG_RUNTIME_DIR/hrafn`; senão `$TMPDIR/hrafn-<uid>`; senão `/tmp/hrafn-<uid>`. O macOS normalmente cai no segundo caso.
- Arquivos no diretório: `hrafnd.sock` (clientes), `holder.sock` (daemon e holder, ver `holder_proto` no PR 3) e `hrafnd.lock` (um daemon por diretório).
- O diretório é criado com permissão 0700. Ao abrir, daemon e cliente conferem que o dono é o usuário atual e que a permissão não dá acesso a outros; se não, recusam. É a única autenticação da v0.
- Atenção ao tamanho do caminho do socket (cerca de 104 bytes no macOS e 108 no Linux). Se o caminho passar disso, o daemon falha ao subir com mensagem clara.
- `hrafn connect` liga stdin e stdout ao socket sem reinterpretar nada, e por isso o formato de quadros abaixo vale também por stdio.

## 2. Quadros

Todo o tráfego é uma sequência de quadros, inteiros em little-endian:

```
canal u32 | tipo u8 | tamanho u32 | corpo (tamanho bytes)
```

Cabeçalho de 9 bytes. `tamanho` máximo: 16 MiB (`MAX_PAYLOAD`). Um `tamanho` maior fecha a conexão sem ler o corpo e sem alocar.

| Tipo | Nome | Sentido | Corpo |
| --- | --- | --- | --- |
| 0 | `DATA` | ambos | Canal 0: uma mensagem JSON-RPC em UTF-8. Canal de terminal: bytes crus (entrada do cliente para o PTY, saída do PTY para o cliente) |
| 1 | `CREDIT` | ambos | `u32`: bytes consumidos, o remetente do `DATA` pode mandar mais |
| 2 | `CLOSE` | ambos | Vazio, ou JSON `{ "motivo": "..." }` vindo do daemon. Encerra o canal |
| 3 | `RESIZE` | cliente para daemon | `u16 colunas, u16 linhas`. Só vale do líder do canal |
| 4 | `TAMANHO` | daemon para cliente | `u16 colunas, u16 linhas, u8 flags` (bit 0: você é o líder). Enviado ao anexar e quando o tamanho ou a liderança mudam |
| 5 | `SNAPSHOT` | daemon para cliente | `u64 saida_seq` + bytes de repintura. Reinicia o emulador do cliente (ver seção 5) |

Regras:

- Canal 0 só usa `DATA`. Outro tipo no canal 0 é ignorado.
- Tipo desconhecido, ou quadro em canal que não existe (acontece em corridas logo depois de um `CLOSE`), é ignorado depois de consumir o corpo. É o que mantém versões novas e antigas conversando.
- Uma mensagem JSON-RPC cabe em um quadro; não há fragmentação.
- Cada conexão tem uma fila de respostas pendentes limitada a 64 MiB (`MAX_CONTROL`); passou disso, o daemon derruba a conexão.
- Os `u16` de tamanho são limitados a 1..=1000 colunas e 1..=1000 linhas; fora disso, o quadro é ignorado.

## 3. JSON-RPC 2.0 no canal 0

Pedido, resposta e notificação seguem o JSON-RPC 2.0 sem extensões. Lotes (`[...]`) não são aceitos na v0. Campos desconhecidos em `params` são ignorados; campos obrigatórios ausentes dão `-32602`.

Códigos de erro:

| Código | Nome | Quando |
| --- | --- | --- |
| -32700 | parse | JSON inválido |
| -32600 | requisição inválida | Não é um objeto JSON-RPC válido |
| -32601 | método inexistente | |
| -32602 | parâmetros inválidos | |
| -32603 | erro interno | |
| -32001 | `versao_nao_suportada` | `hello` com versão que o daemon não fala. `data: { "suportadas": [0] }` |
| -32002 | `hello_necessario` | Qualquer método antes do `hello` |
| -32003 | `terminal_inexistente` | |
| -32004 | `terminal_encerrado` | O processo já saiu e o método exige que esteja vivo |
| -32005 | `canal_inexistente` | |
| -32006 | `sem_recurso` | O sistema recusou criar o PTY (por exemplo `openpty`) ou o limite de terminais foi atingido |
| -32007 | `nao_e_lider` | `terminal.resize` de quem não é o líder do terminal anexado |

## 4. Métodos

IDs de terminal são strings opacas (`"t7"`), únicas por daemon enquanto ele roda e preservadas ao reiniciar o daemon (o holder guarda). Dimensões são `colunas` e `linhas`. Tudo que está marcado `?` é opcional.

### `hello`

Primeira mensagem de toda conexão.

```json
{"jsonrpc":"2.0","id":1,"method":"hello","params":{"versao_proto":0,"nome_cliente":"hrafn-cli","recursos":[]}}
{"jsonrpc":"2.0","id":1,"result":{"versao_proto":0,"maquina_id":"m-3f9a","versao_daemon":"0.0.0","recursos":[]}}
```

`versao_proto` é a versão que o cliente quer falar. Se o daemon não a fala, responde `-32001` com a lista das suportadas e mantém a conexão aberta para nova tentativa. `recursos` desconhecidos são ignorados e a resposta devolve só os aceitos. Na v0 não há recursos.

### `terminal.run`

```json
{"method":"terminal.run","params":{"comando":["htop"],"cwd":"/home/caio","env":{"TERM":"xterm-256color"},"colunas":120,"linhas":30,"rotulo":"monitor"}}
{"result":{"terminal":"t7","pid":4242}}
```

`comando` ausente abre o shell do usuário. `env` acrescenta ou substitui variáveis. `colunas` e `linhas` padrão 80 e 24. Erro `-32006` se o PTY não puder ser criado.

### `terminal.ls`

Sem parâmetros. Devolve `{ "terminais": [ { "id", "rotulo"?, "titulo"?, "cwd"?, "pid", "vivo", "codigo_saida"?, "colunas", "linhas", "processo"? } ] }`. `processo` é o nome do processo em primeiro plano.

### `terminal.kill`

`{ "terminal": "t7", "sinal"?: "TERM" | "KILL" }`, padrão `TERM`. Resultado `{}`. O terminal continua listado, com `vivo: false`, até o daemon ser reiniciado ou o terminal ser removido (a remoção explícita fica para a Fase 2).

### `terminal.resize`

`{ "terminal", "colunas", "linhas" }`. Vale se o terminal não tem ninguém anexado ou se quem chama é o líder; senão `-32007`. Quem está anexado normalmente usa o quadro `RESIZE`.

### `terminal.send`

`{ "terminal", "texto"?: string, "bytes"?: base64 }`, exatamente um dos dois. Escreve no PTY. Resultado `{}`. `-32004` se o processo já saiu.

### `terminal.read`

`{ "terminal", "historico"?: bool }`. Devolve `{ "texto": string, "colunas", "linhas", "cursor": { "coluna", "linha" }, "saida_seq": u64 }` com o texto da grade headless do daemon (com o histórico se `historico`). É texto simples, sem estilo.

### `terminal.attach`

```json
{"method":"terminal.attach","params":{"terminal":"t7","colunas":120,"linhas":30}}
{"result":{"canal":3,"lider":true,"colunas":120,"linhas":30,"modo":"snapshot"}}
```

`desde`: `u64` opcional, reservado. Na Fase 1 o daemon aceita e ignora o campo e responde sempre `"modo": "snapshot"`; a Fase 5 usará `desde` para devolver só os bytes depois dele (`"modo": "continuacao"`). Depois da resposta o daemon manda, no `canal` novo, um quadro `TAMANHO` e um quadro `SNAPSHOT`, e em seguida `DATA`. O cliente começa com a janela de crédito padrão (seção 5). Canais são `u32` a partir de 1, únicos por conexão. O primeiro a anexar a um terminal é o líder (decisão 3): o tamanho dele vale para o PTY. Os seguintes são observadores e recebem `TAMANHO` com o tamanho do líder; o `colunas` e `linhas` deles é ignorado. Quando o líder sai, o anexo mais antigo vira líder e o PTY passa a ter o tamanho dele.

### `terminal.detach`

`{ "canal": 3 }`, resultado `{}`. É equivalente a mandar `CLOSE` no canal. Fechar a conexão desanexa tudo.

### `eventos.assinar`

```json
{"method":"eventos.assinar","params":{"desde":null}}
{"result":{"epoca":"e-91b2","seq":57,"terminais":[ ... mesmo formato de terminal.ls ... ]}}
```

Cada conexão assina no máximo uma vez. `desde`: `u64` opcional, reservado, ignorado na Fase 1 (decisão 8). A resposta traz o estado atual (`terminais`) e o `seq` do último evento incluído nele; os eventos seguintes chegam como notificações:

```json
{"jsonrpc":"2.0","method":"evento","params":{"seq":58,"tipo":"terminal.titulo","dados":{"terminal":"t7","titulo":"vim"}}}
```

`seq` é `u64`, começa em 1 a cada `epoca` e cresce de um em um, sem buracos, para cada assinante. A `epoca` muda quando o daemon reinicia; se o cliente reconectar e a `epoca` mudou, o `seq` antigo não vale e ele usa o estado devolvido. Quem fica para trás (fila de 1024 eventos) recebe o evento `perdidos` com um estado novo e continua dali.

Eventos da v0:

| `tipo` | `dados` |
| --- | --- |
| `terminal.criado` | o objeto de terminal do `terminal.ls` |
| `terminal.saiu` | `{ "terminal", "codigo"?, "sinal"? }` |
| `terminal.titulo` | `{ "terminal", "titulo" }` |
| `terminal.cwd` | `{ "terminal", "cwd" }` |
| `terminal.processo` | `{ "terminal", "processo" }`, processo em primeiro plano |
| `perdidos` | `{ "terminais": [...] }`, o estado novo no lugar dos eventos descartados |

Reservados e fora da v0 (Fases 2 e 5): `layout.mudou`, `pane.attention`, `pane.attention_cleared`, `agente.status`, `maquina.estado` e os métodos de layout e de máquinas da arquitetura.

## 5. Canais de terminal, créditos e snapshot

- **Créditos.** Cada canal começa com uma janela de 256 KiB (`WINDOW`) para o que o daemon manda. Os bytes dos corpos de `DATA` e `SNAPSHOT` gastam a janela. O cliente repõe com `CREDIT` conforme consome. Sem crédito, o daemon guarda a saída na fila daquele cliente e o PTY não é afetado.
- **Cliente que não lê.** A fila por canal vai até 4 MiB (`MAX_PENDING`). Passou disso, o daemon descarta a fila, manda um novo `SNAPSHOT` e continua dali. Nenhum cliente lento segura o PTY nem outros clientes.
- **Entrada.** `DATA` do cliente em um canal de terminal vai ao PTY, de líder e de observadores. Não há créditos nesse sentido na Fase 1; vale a contrapressão do próprio socket.
- **`SNAPSHOT`.** O corpo é `saida_seq` (`u64`, a posição na saída do terminal, contada em bytes, onde a repintura termina) seguido de bytes que, alimentados em um emulador novo, o levam ao mesmo estado de tela, cursor e modos do emulador do daemon. O cliente deve reiniciar o emulador antes de aplicá-lo. Os `DATA` seguintes continuam em `saida_seq` mais o tamanho de cada corpo, o que permite testar que nada foi perdido ou repetido depois do snapshot.
- **Consultas do terminal** (cores, posição do cursor, DA1): o emulador do daemon descarta as respostas; só o cliente responde, escrevendo-as de volta como `DATA` de entrada (decisão 2).
- **Fim.** `CLOSE` encerra o canal em qualquer sentido. Quando o processo do terminal sai, o daemon manda `CLOSE` com `{ "motivo": "saiu" }` nos canais anexados, depois do último `DATA`.

## 6. Compatibilidade

- A v0 só cresce: campos novos são opcionais e nada muda de sentido. Quando algo precisar quebrar, sobe `versao_proto`.
- O schema JSON dos métodos sai dos tipos em Rust de `hrafn-proto` (`schemars`) e vira artefato de build; esta página é a descrição para humanos.
- Os testes do `hrafn-proto` (PR 1) devem cobrir: ida e volta de cada tipo, truncamento em cada byte, entrada aleatória e hostil sem pânico nem alocação acima de 16 MiB, e `hello` com versão desconhecida recusado.

## 7. Diferenças em relação a `arquitetura-hrafn.md`

Esta especificação ajusta dois pontos da arquitetura, que devem ser lidos como alterados:

- `canal.credito` deixa de ser método JSON-RPC: o crédito é o quadro `CREDIT` (tipo 1), que não precisa passar pelo canal 0.
- O caminho do socket ganha o recuo para `$TMPDIR/hrafn-<uid>` quando não há `$XDG_RUNTIME_DIR` (seção 1).

## 8. Segurança

- Quem abre o socket tem tudo: criar, ler e escrever em qualquer terminal. A defesa é o diretório 0700 e a conferência de dono (seção 1).
- `terminal.read`, `terminal.send` e o fluxo de `attach` carregam bytes arbitrários do PTY, incluindo sequências de escape (título, área de transferência, OSC). O protocolo e a CLI não filtram; quem exibe esses bytes em outro terminal assume o risco, e a documentação da CLI deve avisar.
