# Hrafn: arquitetura

Dec 16, 2026 · @Caio Gonçalves Vieira

## Resumo

O Hrafn é um **terminal workspace**: um multiplexador de terminais para várias máquinas, no estilo do tmux, com um app de desktop nativo como único cliente com interface. Cada máquina roda um daemon, o `hrafnd`, que mantém os terminais vivos. O daemon da sua máquina também guarda as sessões, então uma mesma aba pode juntar painéis locais e remotos.

O cliente com interface é o GUI em GPUI (não há TUI, decisão 10 do plano). Também falam o protocolo a CLI (comandos não interativos e um `attach` simples que só repassa bytes, para depuração), os scripts Lua e um cliente de teste sem interface, que valida o daemon sem o GUI. Eles só falam com o daemon local, e todos usam o mesmo protocolo. As decisões vêm do [Plano do terminal](plano-hrafn.md). Onde uma decisão ainda está em aberto, a seção diz qual caminho este documento assumiu.

## Princípios e glossário

Sete regras guiam as escolhas abaixo. Quando uma proposta nova quebrar uma delas, ela precisa de um motivo escrito.

- **Estado tem um dono.** Sessões, layout e terminais pertencem a um daemon. Clientes guardam só o que é de visualização: foco, rolagem, seleção e tema.
- **O protocolo só cresce.** Campos novos são opcionais e nada muda de sentido. A versão vai no `hello`, e o schema sai dos tipos em Rust.
- **Bytes, não células.** O daemon manda os bytes crus do PTY, e cada cliente emula. Ao anexar, vem um snapshot e depois o fluxo. Assim dá para trocar o emulador sem mexer no protocolo.
- **Operações com versão.** Toda mudança de layout leva a versão que o cliente viu. Se outra mudança chegou antes, o daemon recusa e devolve o estado atual.
- **Eventos numerados.** Ao reconectar, o cliente pede "desde N". Se perdeu demais, recebe um snapshot.
- **Falhar isolado.** Um script Lua com erro não derruba o app, e um cliente lento não trava o daemon.
- **Núcleo sem IA.** Agentes são programas comuns. O status deles chega só por OSC 7501 e vem desligado.

**Glossário**

| Termo | O que é |
| --- | --- |
| Máquina | Um computador com o `hrafnd` rodando. É alcançado por SSH, pelo nome que você usa no ssh. |
| Terminal | Um PTY com um processo dentro, mais a grade emulada. Vive no runtime de uma máquina. |
| Holder | Processo separado que segura os PTYs, para o daemon poder reiniciar sem matar shells. |
| Painel | Um retângulo do layout que mostra um terminal. Aponta para máquina e terminal. |
| Aba | Um conjunto de painéis divididos (splits). |
| Grupo | Uma pasta de abas na lateral. |
| Sessão | O nível mais alto: abas e grupos de um contexto, como um projeto. |
| Cliente | Quem fala o protocolo: GUI, CLI, cliente de teste ou script Lua. |
| Snapshot | A tela atual do terminal mais o histórico recente, mandados ao anexar. |
| Crédito | Quantos bytes o cliente aceita receber antes de pedir mais. |

## Visão geral: camadas e processos

O Hrafn tem quatro camadas. Cada uma tem um trabalho só, e nenhuma repete o trabalho da outra. Esta divisão é a decisão 4 do plano, ainda esperando sua confirmação.

*Diagram: Cada máquina roda o hrafnd e o holder. Só a sua máquina guarda sessões e abre clientes.*

- **Runtime (toda máquina):** abre e fecha terminais, lê os PTYs, mantém a grade headless para gerar snapshots. Não sabe nada de layout.
- **Sessões (só no daemon da sua máquina):** guarda sessões, grupos, abas e painéis. Cada painel aponta para `maquina/terminal`, então pode ser local ou remoto.
- **`hrafn-client` (crate comum):** espelho do modelo, emulador, comandos, atalhos e Lua. Usado pelo GUI, pela CLI e pelo cliente de teste.
- **GUI:** só desenha o que o `hrafn-client` entrega. A CLI e o cliente de teste não emulam nem desenham.

Runtime e sessões rodam no mesmo processo, o `hrafnd`. Numa máquina onde você nunca abre um cliente, a parte de sessões fica parada. O `hrafn-holder` é um processo à parte, para que o `hrafnd` possa reiniciar sem matar os shells.

## Crates e dependências

Um workspace Cargo com quatro binários e quatro bibliotecas. A regra é que o GPUI só aparece em `hrafn-gui`, e o Zig só entra pelo `hrafn-emu`.

*Diagram: Grafo de crates. Binários hrafn e hrafn-gui dependem de hrafn-client, que depende de hrafn-lua, hrafn-proto e hrafn-emu. O binário hrafnd depende de hrafn-proto e hrafn-emu e inicia o hrafn-holder. (Grafo de dependências do workspace. O GUI e a CLI nunca dependem do daemon, só do protocolo.)*

| Crate | Tipo | Dependências externas principais |
| --- | --- | --- |
| `hrafn` | binário | clap; modo raw do terminal para o `attach` (biblioteca a definir na Fase 1) |
| `hrafn-gui` | binário | gpui |
| `hrafnd` | binário | tokio |
| `hrafn-holder` | binário e biblioteca | portable-pty |
| `hrafn-client` | biblioteca | tokio |
| `hrafn-lua` | biblioteca | mlua |
| `hrafn-proto` | biblioteca | serde, schemars |
| `hrafn-emu` | biblioteca | `ghostty-vt` (ligação vendorizada, adaptada do herdr; compila o libghostty-vt com Zig 0.16) |

O `hrafn-emu` esconde o emulador atrás de uma trait com três funções: receber bytes, mudar de tamanho e ler a grade. Se o `ghostty-vt` parar de ser mantido, só essa crate muda, e a alternativa é o `alacritty_terminal`. O `hrafnd` usa a parte de biblioteca do `hrafn-holder` para falar com o processo holder, e é ele que inicia o holder quando não acha um rodando.

## Modelo de dados

O modelo tem duas metades com donos diferentes. O runtime de cada máquina é dono dos terminais. O daemon de sessões da sua máquina é dono do layout. Um painel liga as duas metades guardando `maquina` e `terminal`.

**No runtime (toda máquina)**

- `Terminal { id, rotulo, cmd, cwd, env, tamanho, estado, saida_seq }`. O `estado` é rodando, terminou (com código de saída) ou perdido.
- O holder guarda o PTY e o último 1 MB de saída de cada terminal, como no herdr-core.
- A grade headless fica no runtime, para gerar o snapshot ao anexar.

**No daemon de sessões (sua máquina)**

- `Sessao { id, rotulo, grupos, abas, versao }`
- `Grupo { id, rotulo, abas }`, uma pasta de abas na lateral.
- `Aba { id, rotulo, raiz: No }`
- `No = Split { direcao, proporcoes, filhos } | Painel { id, maquina, terminal }`

**Regras do modelo**

- IDs são estáveis e nunca reaproveitados. Rótulos são opcionais e únicos dentro do pai, para a CLI aceitar `trabalho/api/logs` no lugar de um ID.
- Cada sessão tem um número de `versao`. Toda operação de layout manda a versão que o cliente viu, e o daemon recusa se ela ficou velha.
- A árvore é tipada no daemon, e não um documento opaco como no herdr. Isso deixa a CLI e o Lua mexerem no layout sem conhecer o formato do GUI.
- Fechar um painel não mata o terminal por padrão. Um terminal sem painel continua no runtime e aparece em `hrafn ls`.

**No cliente (só visualização)**

Foco, rolagem, seleção, tema, tamanho da fonte e se a lateral está aberta. Nada disso vai para o daemon. Se dois clientes precisarem ver a mesma coisa, ela sobe para o daemon.

## Protocolo

Um protocolo só serve para tudo: cliente com daemon local, CLI com daemon, e daemon com daemon de outra máquina. Ele mora na crate `hrafn-proto`, e o schema JSON é gerado dos tipos em Rust.

**Transporte**

- Local: Unix socket em `$XDG_RUNTIME_DIR/hrafn/hrafnd.sock` no Linux e macOS (sem essa variável, `$TMPDIR/hrafn-<uid>`; ver `protocolo-v0.md`), named pipe no Windows.
- `hrafn connect` liga stdin e stdout ao socket local. Para alcançar outra máquina, o `hrafnd` local roda `ssh outra-maquina hrafn connect` e fala o protocolo pelo stdio desse processo.
- Remoto: só SSH, como no Rex. O `ssh` usa suas chaves, o `~/.ssh/config` e o ssh-agent, e quem entra é decidido pelo login SSH. Entre redes diferentes, como casa e trabalho, as máquinas ficam no seu Tailscale e o SSH passa por ele. O Hrafn não tem código de Tailscale.

**Duas camadas no mesmo fluxo**

1. **Controle:** JSON-RPC 2.0 com mensagens delimitadas por tamanho. Serve para pedidos, respostas e eventos.
2. **Dados:** depois do `hello`, quadros binários `canal (u32) | tipo (u8) | tamanho (u32) | corpo`. Cada terminal anexado ganha um canal, e os bytes do PTY passam por ele sem virar JSON.

**Conversa inicial**

O cliente manda `hello { versao_proto, nome_cliente, recursos }`. O daemon responde com a versão que vai usar, o ID da máquina e os recursos aceitos. Recurso desconhecido é ignorado, o que deixa versões diferentes conversarem.

**Métodos da v0**

| Grupo | Métodos |
| --- | --- |
| Terminais | `terminal.run`, `terminal.ls`, `terminal.kill`, `terminal.resize`, `terminal.send`, `terminal.read` |
| Anexar | `terminal.attach { desde }` (devolve os bytes depois de `desde`, ou um snapshot, e o canal), `terminal.detach`; o crédito é o quadro `CREDIT`, não um método |
| Layout | `sessao.ls`, `sessao.criar`, `aba.criar`, `painel.dividir`, `painel.fechar`, `painel.mover`, todos com `versao` |
| Eventos | `eventos.assinar { desde }` e os eventos `layout.mudou`, `terminal.saiu`, `terminal.titulo`, `terminal.cwd`, `agente.status`, `pane.attention` e `pane.attention_cleared` |
| Atenção (Fase 2) | `pane.attention.limpar { painel }` (o cliente chama quando o painel recebe foco) e os eventos `pane.attention` (o estado mudou, com título e texto da notificação quando houver) e `pane.attention_cleared`. Opcionais e compatíveis, entregues pela assinatura numerada |
| Máquinas | `maquina.ls`, `maquina.adicionar`, `maquina.remover` e o evento `maquina.estado` (conectada, reconectando, fora), na Fase 5 |

**Controle de fluxo**

O cliente dá créditos em bytes para cada canal. O daemon para de mandar quando os créditos acabam. Se um cliente fica muito atrás, o daemon descarta o que estava na fila e manda um snapshot novo. Assim um cliente lento nunca segura o PTY nem os outros clientes.

**Versões e compatibilidade**

Campos novos são opcionais. Nada é removido nem muda de sentido. Quando algo precisar quebrar, sobe `versao_proto`, e o daemon fala as duas versões por um tempo. Os nomes dos métodos aqui são uma proposta para a v0 e devem ser fixados na especificação do protocolo, antes da Fase 1.

## Fluxos principais

Os dois diagramas mostram os caminhos que mais importam: abrir um painel e digitar, e atualizar o daemon sem perder nada. Os outros fluxos vêm em texto logo depois.

### Abrir um painel e digitar

*Diagram: Abrir um painel local e digitar. Com um painel remoto, o caminho é o mesmo, com o iroh entre as sessões e o runtime.*

- O layout muda primeiro, nas sessões, e só depois o cliente anexa. Assim todos os clientes veem o painel novo ao mesmo tempo, pelo evento `layout.mudou`.
- Os bytes nunca viram JSON nem células no caminho. Daemon e cliente rodam cada um o seu `ghostty-vt`: o do daemon serve para gerar snapshots, o do cliente serve para desenhar.
- O cliente junta os quadros que chegam e desenha no ritmo da tela, não a cada byte.

### Atualizar o daemon e reconectar

*Diagram: Atualizar o hrafnd. A mesma reconexão vale quando a rede cai.*

- Os shells nunca percebem a atualização, porque os PTYs ficam no holder.
- O mesmo caminho de reconexão serve quando o SSH com outra máquina cai, como mostra o trecho "Reconexão desde N": `hello`, depois "desde N", e um snapshot se N ficou velho.

### Painel de outra máquina

O cliente não muda nada. Quando o painel aponta para `servidor/terminal-3`, o `hrafnd` local repassa `terminal.run`, `terminal.attach` e os quadros ao `hrafnd` do servidor, pelo stdio de um `ssh servidor hrafn connect`. Se o SSH cai, o painel mostra "reconectando", e o terminal continua rodando no servidor.

### Reconexão desde N

Uma queda do SSH, como trocar de Wi-Fi para 4G, suspender o notebook ou a rede cair, não perde nada. Isso vale igual com o SSH passando pelo Tailscale. O IP da tailnet não muda, então uma troca rápida de rede costuma nem derrubar o SSH; mas suspender o notebook, uma queda longa, o timeout do SSH ou reiniciar o Tailscale derrubam, e aí a reconexão entra do mesmo jeito. É requisito da Fase 5, e o plano de testes cobre.

*Diagram: reconexão desde N · SSH cai e volta*

- **N:** a posição na saída do terminal remoto (`saida_seq`), contada em bytes. O `hrafnd` local guarda o último N que recebeu de cada terminal.
- **Durante a queda:** o terminal continua no runtime remoto, e o holder de lá guarda o último 1 MB. O painel mostra "reconectando" com a última tela.
- **Tentativas:** o `hrafnd` local tenta de novo sozinho, com espera crescente até um teto, e avisa os clientes pelo evento `maquina.estado`.
- **Na volta:** pede `terminal.attach { desde: N }`. Se os bytes depois de N ainda estão no buffer, vêm só eles; se não, vem um snapshot.
- **O cliente não reconecta:** o socket local não caiu. Só os painéis daquela máquina param e voltam.
- **Teclas durante a queda (proposta):** são descartadas, e o painel avisa, para nenhum comando rodar fora de hora.

### Outros fluxos curtos

- **Fechar a janela:** o cliente sai e nada muda no daemon. Reabrir mostra tudo como estava.
- **Dois clientes ao mesmo tempo:** os dois recebem os mesmos eventos e os mesmos bytes. Se os dois mexem no layout juntos, um recebe recusa por versão e tenta de novo com o estado novo.
- **CLI:** `hrafn send trabalho/api "make test"` vira um `terminal.send`, e `hrafn read trabalho/api` devolve o texto da grade headless do daemon.
- **Terminal termina:** o runtime emite `terminal.saiu` com o código de saída. O painel continua mostrando a última tela até você fechar.
- **Atenção:** a thread de cada terminal detecta no fluxo do PTY o bell (BEL), o OSC 9, o OSC 777 e o fim do processo, e o daemon guarda por painel o estado: nenhum, atividade, bell pendente, notificação pendente (com título e texto) ou processo encerrado (com o código de saída). Cada mudança vira `pane.attention`. O estado sobrevive a desanexar e reanexar, então um cliente que conecta depois vê o painel marcado. O cliente limpa com `pane.attention.limpar` ao dar foco, e o daemon emite `pane.attention_cleared`. O daemon não decide se mostra nada: título, texto, som e notificação do sistema são preferência do cliente. O OSC 7501 (status de agente, opcional e desligado por padrão) entra pelo mesmo evento, pelo ponto de extensão preparado na Fase 2. A CLI tem `hrafn wait --attention <painel>`, que bloqueia até o painel pedir atenção ou o processo terminar e sai com um código que diz qual foi.

## Threads e concorrência

A regra que manda aqui vem do `ghostty-vt`: os handles dele são `!Send`, então cada emulador vive a vida inteira numa thread só. O resto do desenho segue disso.

**No daemon**

- **Laço principal (tokio):** aceita conexões, lê JSON-RPC, aplica operações de layout e publica eventos. O estado das sessões tem um único dono, uma tarefa que recebe comandos por canal (`mpsc`). Ninguém mais escreve nele, então não há `Mutex` no modelo.
- **Uma thread por terminal:** recebe os bytes do PTY pelo holder, alimenta a grade headless do `ghostty-vt` e repassa os bytes para os canais dos clientes anexados. Também gera o snapshot quando alguém anexa.
- **Conexões:** cada cliente ganha uma tarefa que escreve na socket, respeitando os créditos daquele cliente.
- **Rede:** uma tarefa por máquina remota, no mesmo runtime tokio. Ela sobe o processo `ssh`, lê e escreve no stdio dele e, quando ele cai, reconecta sozinha com espera crescente entre as tentativas.

**No holder**

Um processo pequeno, sem tokio, que só segura os descritores dos PTYs e o último 1 MB de cada um. Ele fala com o daemon por uma socket própria. Por ser pequeno, quase nunca precisa ser atualizado.

**No cliente (`hrafn-client`)**

- Uma tarefa lê a conexão e separa controle de dados.
- Uma thread por terminal visível roda o `ghostty-vt` local, pelo mesmo motivo do daemon.
- A thread de desenho (GPUI no GUI) só lê a grade já pronta e desenha no ritmo da tela, nunca a cada byte.
- O Lua roda numa thread só, recebendo eventos por fila. Ele nunca fica no caminho dos bytes.

**Conceitos de Rust que aparecem aqui:** `Send` e `!Send`, canais (`std::sync::mpsc` e `tokio::sync::mpsc`), `async` com tokio e o padrão de "ator", em que um dono único recebe mensagens em vez de dividir estado com trava.

## Clientes: hrafn-client, GUI e CLI

Tudo o que é comum aos clientes fica na crate `hrafn-client`. O GUI só desenha. Isso evita escrever a mesma lógica duas vezes, que era a redundância que você queria evitar.

**O que o `hrafn-client` faz**

- Conecta ao daemon local, faz o `hello` e reconecta sozinho com "desde N".
- Mantém um espelho do modelo (sessões, grupos, abas, painéis) atualizado pelos eventos.
- Roda um `ghostty-vt` por terminal visível e entrega a grade pronta para desenhar.
- Tem a **lista única de comandos**. Atalhos, menus, paleta, CLI e Lua chamam os mesmos comandos, como `painel.dividir` ou `aba.proxima`.
- Lê o keymap e traduz teclas em comandos.
- Hospeda o Lua e a árvore de elementos que os scripts montam.

**O que cada app faz**

|  | `hrafn` (CLI) | `hrafn-gui` (GPUI) |
| --- | --- | --- |
| Desenho | Nenhum: só texto no terminal de quem chama | Janela nativa, células desenhadas pelo GPUI |
| Teclas | Nenhuma; o `attach` só repassa as teclas ao terminal e usa uma tecla de detach | Atalhos diretos |
| Lateral | Não há | Abas verticais e grupos, no estilo do app do herdr |
| Elementos Lua | Não há UI | Todos os elementos |
| Outros papéis | Sobe o daemon; comandos não interativos (`run`, `ls`, `send`, `read`, `wait`, `connect`) e `attach` simples | Notificações e preferências de atenção |

**O `attach` da CLI** só repassa bytes: terminal local em modo raw, entrada para o canal do terminal, canal para a saída, SIGWINCH vira `terminal.resize`, tecla de detach e snapshot ao anexar. Sem emulação no cliente e sem desenhar interface. Se precisar de mais que isso, o primeiro passo é ampliar este `attach`, não criar um TUI.

**Cliente de teste do protocolo (sem interface):** vive nos testes do daemon (ou em `hrafn-proto`). Conecta ao daemon, abre um terminal, manda bytes, confere a saída, desanexa e reanexa. É como o daemon se valida sem o GUI, e roda em `cargo test`.

**Árvore de elementos**

A interface é descrita como uma árvore declarativa: lateral, cabeçalho da aba, painéis, barra de status, paleta. A UI padrão é montada com essa árvore por scripts Lua que vêm junto. Todos os elementos (texto, lista, ícone, barra, imagens, animações) são desenhados pelo GUI.

Como essa UI padrão aparece na tela está no [protótipo das telas](prototipo-janela-principal.dc.html): lateral normal e compacta, grupos por programa ou por máquina, paleta, personalização e reconexão (a tela do TUI do protótipo ficou obsoleta em 17/12). As decisões de interface tiradas dele estão na seção “Protótipo das telas” do [Plano](plano-hrafn.md).

**Desenho das células no GUI**

O terminal em si é desenhado em Rust, não em Lua, porque é o caminho quente. O `src/terminal.rs` do herdr-app é a referência para desenhar células no GPUI: cache de glifos, só linhas sujas e desenho no ritmo da tela.

## Lua

O Lua faz tudo o que um cliente faz, como no Rex. Ele roda dentro do `hrafn-client` com `mlua`, então o mesmo script funciona no GUI e em `hrafn run script.lua`.

**O que um script pode fazer**

- Chamar qualquer comando da lista única: abrir terminal, dividir painel, mandar texto, ler a tela.
- Ouvir eventos: terminal saiu, título mudou, layout mudou, atenção (bell, notificação), status de agente (se ligado).
- Montar a interface com a árvore de elementos. A lateral, as abas e a paleta padrão são scripts que vêm junto, e o usuário pode copiar e mudar.
- Definir atalhos e regras de retomada por programa (o que reabrir depois de um reboot).

**Onde ficam os arquivos**

`~/.config/hrafn/` com `init.lua`, `keys.lua`, `themes/` e `mods/`. A UI padrão fica embutida no binário e pode ser copiada para `mods/` com um comando, para servir de ponto de partida.

**Recarga ao vivo**

O cliente observa a pasta com um atraso de uns 200 ms, como o `watch.rs` do herdr-app. Ao salvar, recarrega. Se o script novo tiver erro, o cliente mostra o erro onde você vê e continua com a última versão que funcionava.

**Limites**

- O Lua nunca recebe o fluxo de bytes de um terminal. Ele reage a eventos, para não pesar no caminho da digitação.
- Scripts só são carregados da pasta de config. Nada de baixar código pela rede.
- Cada chamada tem limite de tempo e de memória. Um script travado é parado e o erro aparece.

**Ferramentas que vêm junto**

Arquivos de tipos do Lua (para o editor completar), um `AGENTS.md` explicando a API para quem pedir mudanças a um agente, e o comando `hrafn check`, que valida a config sem abrir o app. As três ideias vêm do herdr-app.

## Rede e segurança

O Hrafn não tem servidor central nem rede própria. Para chegar a outra máquina ele usa o seu SSH, como o Rex. Isso foi decidido em 16/12, no lugar do iroh e do pareamento por código.

**Como uma máquina entra**

Não há pareamento. Uma máquina entra quando você consegue fazer SSH nela e o `hrafn` está instalado lá:

1. Você confere que `ssh trabalho` funciona, de preferência só com chave.
2. `hrafn maquina adicionar trabalho` guarda o nome e o destino SSH em `~/.local/share/hrafn/maquinas.toml`. O destino pode ser um `Host` do seu `~/.ssh/config` ou `usuario@maquina`.
3. Ao abrir um painel em `trabalho/...`, o `hrafnd` local roda `ssh trabalho hrafn connect`.
4. Do outro lado, `hrafn connect` sobe o `hrafnd` de lá, se ele não estiver rodando.

`hrafn maquina remover <nome>` só tira a máquina da lista. Para cortar o acesso, tire a sua chave do `authorized_keys` da outra máquina, como em qualquer SSH.

**O que o acesso dá**

Quem tem login SSH numa máquina tem acesso total aos terminais do Hrafn nela: abrir, digitar e ler a tela. É o mesmo nível do próprio SSH, então o Hrafn não cria permissão nova. Permissões mais finas, como "só ler", ficam para depois e entram no modelo de ameaças.

**Conexão**

Na mesma rede, o SSH vai direto. Em redes diferentes, as duas máquinas entram no seu Tailscale (grátis para uso pessoal), que cuida de NAT e criptografia, e o SSH usa o nome da máquina no Tailscale. Uma máquina Windows como destino precisa do servidor OpenSSH ligado, um recurso opcional que vem desligado. Sem Tailscale, trocar de Wi-Fi para 4G derruba o SSH. Com ele, a troca rápida costuma passar, mas suspensão, queda longa, timeout do SSH ou reinício do Tailscale ainda derrubam. A reconexão "desde N" cobre os dois casos. Se um dia fizer falta, o iroh pode voltar como extra opcional, porque o protocolo não depende do transporte.

**Superfícies de ataque a cobrir no modelo de ameaças**

- O socket local: só o seu usuário pode abrir (permissão 0700 na pasta).
- SSH: o Hrafn herda a segurança do seu SSH e nunca guarda senha nem chave. Login só por chave e o SSH aberto só no Tailscale fecham a maior parte do risco.
- Sequências de escape maliciosas dentro do terminal (título, área de transferência, OSC). O emulador e o cliente decidem o que aceitar.
- Scripts Lua: só da pasta de config, com limite de tempo.
- Status de agente: só OSC 7501, desligado por padrão, nunca lendo a tela.

## Persistência e recuperação

Cada falha tem um nível de recuperação diferente. A tabela diz o que sobrevive a cada uma.

| O que caiu | Shells e programas | Layout | Tela e histórico |
| --- | --- | --- | --- |
| Cliente (fechou a janela) | Continuam | Continua | Volta com o snapshot ao reabrir |
| Daemon (crash ou atualização) | Continuam no holder | Recarregado do disco | Último 1 MB de cada terminal, vindo do holder |
| Holder | Morrem | Recarregado do disco | Perdidos, só o que estava salvo |
| Reboot da máquina | Morrem | Recarregado do disco | Perdidos |
| Conexão com máquina remota | Continuam lá | Painel mostra "reconectando" | Volta com os bytes desde N, ou com snapshot |

**O que vai para o disco**

- `~/.local/share/hrafn/sessoes.json`: o layout de todas as sessões, gravado a cada mudança com escrita atômica (arquivo temporário e renomear).
- Para cada terminal: comando, diretório e rótulo, para poder reabrir.
- `maquinas.toml`: o nome de cada máquina e o destino SSH dela. Nenhuma chave: as chaves ficam com o SSH.

**Retomada depois de reboot**

Como no Rex, cada programa tem uma regra de retomada: reabrir o shell no mesmo diretório, rodar o comando de novo, ou só deixar o painel vazio com um aviso. As regras padrão vêm num arquivo como o `programs.json` do herdr-app, e o Lua pode mudar.

**Atualizar sem perder nada**

O holder é o que torna isso possível. Para atualizar o daemon, o novo processo se conecta ao holder, pega os PTYs e o histórico, e os clientes reconectam pedindo "desde N". Se o número N ficou velho, recebem um snapshot.

## Desempenho, limites e testes

Nenhum número aqui foi medido ainda. As metas abaixo são o que medir, e os valores entram quando houver medição.

**O que medir**

- **Latência de digitação:** da tecla ao caractere na tela, com daemon local e com daemon remoto. Comparar com o Ghostty na mesma máquina.
- **Vazão:** `cat` de um arquivo grande não pode travar a interface. Medir com o vtebench.
- **Memória:** por terminal, com o histórico padrão e com 50 abas abertas.
- **Início:** tempo até o primeiro prompt e tempo para anexar uma sessão grande. Medir com o hyperfine.
- **Ociosidade:** sem saída, nenhum desenho e nenhum timer acordando a CPU.

**Limites configuráveis**

- Histórico por terminal, no cliente e no daemon.
- Tamanho da fila por cliente antes de trocar por snapshot.
- Tempo e memória por chamada Lua.

**Testes**

| Nível | O que cobre | Como |
| --- | --- | --- |
| Unidade | Modelo, operações com versão, quadros do protocolo | `cargo test`, sem PTY nem janela |
| Emulador | A trait de emulador com bytes gravados | Arquivos de entrada e a grade esperada |
| Protocolo | Daemon de verdade com cliente de teste | Sobe o daemon numa pasta temporária e conversa pelo socket |
| Recuperação | Matar o daemon e o cliente no meio | Conferir que os shells continuam e o snapshot volta |
| Cliente de teste (Fase 1) | Cliente do protocolo sem interface, nos testes do daemon | Abrir terminal, mandar bytes, conferir a saída, desanexar e reanexar; `htop` ou `vim` repintados pelo snapshot sem lixo, em `cargo test` |
| Atenção (Fase 2) | `printf '\a'`, `printf '\e]9;teste\a'` e `printf '\e]777;notify;titulo;texto\a'` num painel, e fim de processo | Conferir o evento e o conteúdo, o estado guardado, que ele continua depois de reanexar, que o comando de limpar zera, e que `hrafn wait --attention` retorna |
| Rede | Daemon remoto e reconexão desde N | Dois daemons locais, um comando no lugar do ssh, morto no meio de um cat longo; à mão, SSH pelo Tailscale com o notebook suspenso e o Tailscale reiniciado |
| Desempenho | Parser, grade e desenho | criterion, `perf`, `cargo flamegraph`, `heaptrack` |

O CI roda em Linux, macOS e Windows desde a Fase 1, porque named pipes e ConPTY quebram coisas que o Linux não mostra.

## Decisões em aberto e outros documentos

**O que este documento assumiu**

- **Camadas (decisão 4):** runtime em toda máquina, sessões só no daemon local, `hrafn-client` comum. Se você recusar, o layout volta para cada daemon, um painel não pode juntar máquinas na mesma aba, e as seções de modelo, fluxos e rede mudam.
- **Sem TUI (decisão 10, 17/12):** o GUI é o único cliente com interface. A Fase 2 é validada pelo cliente de teste e pela CLI, e o GUI chega na Fase 3. Substitui a decisão 5 (TUI antes do GUI).
- **Layout tipado no daemon:** recomendado no plano e assumido aqui.
- **Nomes dos métodos do protocolo:** proposta para a v0.
- **Conexão entre máquinas:** decidido em 16/12, só SSH, como no Rex, com Tailscale entre redes diferentes. Substitui o iroh e o pareamento por SSH e código. O iroh fica como extra opcional no fim do plano.

Ainda em aberto, sem efeito na arquitetura: licença (MIT ou Apache 2.0) e um Mac para testes.

**Outros documentos antes de programar**

Poucos e curtos, para não virar trabalho de papel. Cada um entra quando a fase dele chega.

| Documento | Para quê | Quando |
| --- | --- | --- |
| Este documento | Visão de tudo e vocabulário comum | Agora |
| ADRs em `docs/adr/` | Uma página por decisão: o que, por quê, o que foi descartado | Agora, começando pelas decisões já tomadas |
| Especificação do protocolo v0 | Cada método, evento e quadro, com exemplos | Antes da Fase 1 |
| Plano de testes | O que cada fase precisa provar para estar pronta | Antes da Fase 1 |
| Guia de UX (atalhos, lateral, config) | Como o usuário usa no GUI e na CLI | Antes da Fase 2 |
| Modelo de ameaças | Socket, SSH, Lua, escapes | Antes da Fase 4 |
| API Lua | Comandos, eventos e elementos expostos | Antes da Fase 4 |
| CONTRIBUTING | Como compilar (Zig 0.16), estilo, commits | Quando o repositório abrir |
