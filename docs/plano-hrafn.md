# Plano: Hrafn

Dec 16, 2026 · baseado no código do herdr-app (commit 3b155aa) e do herdr-core (commit 74d904e), e na documentação do Rex

## Resumo

O Hrafn é um **terminal workspace**: um multiplexador de terminais para várias máquinas. Ele junta as funcionalidades do Rex com a aparência do app do herdr. Funciona no estilo do tmux: cada máquina roda um daemon que guarda os terminais, e uma mesma sessão mistura painéis da sua máquina e de outras. São dois apps no mesmo protocolo: `hrafn`, leve e sem GPU, com os daemons e a CLI (comandos não interativos e um attach simples para depuração), e `hrafn-gui`, o app de desktop nativo com abas verticais e grupos na lateral esquerda. A UI padrão do GUI e as automações são feitas em Lua, então dá para modificar tudo.

A emulação vem da libghostty-vt, o núcleo do Ghostty, pela crate `ghostty-vt`, e o PTY vem do `portable-pty`, do wezterm. O GUI usa GPUI, a mesma base do herdr-app. O status de agentes vira um extra opcional, desligado por padrão. São sete fases, cada uma termina com algo que roda; as cinco primeiras ficam só na sua máquina, e a Fase 5 leva o Hrafn a outras máquinas por SSH, como no Rex.

## Arquitetura

Três peças conversando por um protocolo:

- **Daemon:** um por máquina. Dono dos PTYs e do modelo de sessões, espaços, abas, grupos e splits. Guarda uma cópia headless de cada tela com `ghostty-vt` para repintar quando um cliente anexa. Cada terminal do `ghostty-vt` só pode ser usado por uma thread, então cada um vive na sua. Um processo separado só segura os PTYs (como o holder do herdr-core), então os shells sobrevivem a uma reinicialização ou atualização do daemon.
- **Protocolo:** JSON-RPC por Unix socket (named pipe no Windows), com canais binários para os bytes de cada terminal e controle de fluxo por créditos. Um comando `<nome> connect` leva o mesmo protocolo por stdio, então `ssh servidor <nome> connect` é como o daemon local alcança outras máquinas. Uma queda do SSH só pausa os painéis daquela máquina até reconectar.
- **Cliente GUI:** app separado, `<nome>-gui`, em GPUI + `ghostty-vt`. É nativo: desenha a própria interface e, desde 17/12, é o único cliente com interface (decisão 10). Lateral esquerda com abas verticais e grupos, splits e paleta de comandos, com as células desenhadas como texto nativo. Fica num binário à parte para o GPUI não pesar nos servidores.
- **CLI e cliente de teste (sem interface):** a CLI do binário `<nome>` tem só comandos não interativos (`ls`, `send`, `read`, `wait` etc.) e um `<nome> attach` simples, que só repassa bytes para depuração: terminal local em modo raw, entrada para o canal do terminal, canal para a saída, SIGWINCH vira mensagem de resize, tecla de detach e snapshot ao anexar. Não emula nem desenha. Um cliente de teste do protocolo, sem interface, valida o daemon sem o GUI. Não há cliente TUI (decisão 10).
- **Extensões em Lua (mlua):** o Lua faz tudo o que um cliente faz, como no Rex: desenha a UI, roda comandos, abre e divide painéis pelos IDs, digita, lê a tela e reage a eventos. Roda no código comum aos clientes, então o GUI e `<nome> run script.lua` (sem janela) usam os mesmos scripts. A lateral, as abas, os cabeçalhos de painel e a lista de agentes são extensões padrão que você copia e muda. Recarga ao vivo; um arquivo quebrado mantém a última versão boa. O Lua nunca entra no fluxo de bytes do terminal, só em eventos.
- **Status de agentes (opcional):** só por OSC 7501 vindo do próprio programa, repassado pelo daemon como evento. Nada de ler a tela.

**Por que GPUI no GUI:** lateral, grupos de abas, menus, paleta e configurações são UI de aplicativo, e o GPUI (do Zed) já traz layout, texto, foco e animações para isso. É a mesma base do herdr-app, então dá para ver como eles resolveram cada parte. O custo é que o GPUI ainda não tem versão 1.0 e o herdr-app carrega vários patches nele.

**Por que `ghostty-vt`:** decidido em 16/12. O Ghostty é o seu terminal do dia a dia, então o comportamento fica igual ao que você já conhece, e a libghostty-vt é a emulação mais testada que existe (é a mesma que o herdr-app usa). A crate `ghostty-vt` dá uma API segura em Rust, sem FFI escrito à mão, e liga o release oficial vt-1.0.1. O custo: no Linux o build pede o Zig 0.17 no PATH e rede no primeiro build (há biblioteca pronta só para macOS e Windows GNU). O emulador fica atrás de uma trait (receber bytes, redimensionar, ler a grade), então dá para trocar sem mexer no protocolo, que carrega bytes e não células.

## O que aprendemos com o herdr-app

Li o código do herdr-app e do herdr-core, sem rodar nada. Caminhos relativos a cada repositório.

- **GUI em GPUI, emulação na libghostty-vt:** o app usa a crate `gpui-pre` com patches próprios (`vendor/PATCHES.md`) e alimenta a libghostty-vt com os bytes crus do core (`src/vt.rs`, `src/terminal.rs`). O Zig só entra por causa da libghostty-vt (`crates/ghostty-sys/build.rs`).
- **O core é runtime, não multiplexador:** o herdr-core não desenha nada e não entende layout. O app guarda espaços, abas e splits num documento JSON opaco dentro do core, com versão para evitar conflito entre clientes (`src/hc.rs`, `src/layout_sync.rs`). No seu projeto o daemon é o multiplexador, então esse modelo fica tipado no daemon.
- **Holder separado:** um processo só segura os PTYs e o último 1 MB de saída de cada terminal, e sobrevive a crash ou atualização do core (herdr-core, `crates/herdr-core/src/holder.rs`).
- **Protocolo:** JSON-RPC em linhas; depois do `hello`, quadros binários com canal, tipo e tamanho, e créditos de fluxo. `hc connect` leva tudo por stdio, então funciona por SSH (`src/hc.rs` no app; `schema/README.md` no core). O schema é gerado dos tipos em Rust e a API só cresce.
- **Status só por OSC 7501:** sem ler a tela e sem lista de agentes conhecidos (herdr-core, `crates/herdr-core/src/status.rs`). A divisão por Claude Code, Codex etc. que você gostou é só um ícone por processo em primeiro plano (`defaults/programs.json`, `src/programs.rs`) e não depende de IA.
- **Tudo é mod:** mods em JavaScript (QuickJS) descrevem elementos do GPUI. A lateral, as abas, os cabeçalhos de painel e a paleta são mods padrão em `defaults/mods/`, com o runtime em `crates/herdr-shell`. A recarga ao vivo espera uns 200 ms e um arquivo quebrado mantém a versão anterior (`crates/herdr-shell/src/watch.rs`). No seu projeto isso vira Lua.
- **Atalhos e comandos:** `defaults/keys.json` tem seções `global`, `terminal`, `layout:<nome>` e `mod:<nome>`, e uma única lista de comandos serve atalhos, mods, menus e a linha de comando.
- **Config explicada para agentes:** `defaults/AGENTS.md` descreve cada arquivo da config, para um agente fazer mudanças por você.
- **O TUI do herdr é outro projeto:** o herdr 1 (ratatui) tem servidor próprio e não é cliente do herdr-core. Foi o exemplo de como um TUI vira um segundo produto, com recursos e atalhos próprios; o Hrafn não terá TUI (decisão 10).

## O conceito: funcionalidades do Rex, aparência do herdr

A ideia de partida é juntar o que o Rex faz com o visual do app do herdr, com a organização de agentes como extra. Comparado com a página "What is Rex" da documentação do Rex, o plano já cobre:

- **Servidor por máquina:** o Rex guarda tela e histórico mesmo sem cliente conectado; aqui é o daemon com holder e tela headless.
- **Vários clientes:** o Rex tem Mac, iOS, Windows e CLI; aqui são o GUI e a CLI no mesmo protocolo, mais um cliente de teste sem interface.
- **Conexão:** o Rex usa socket, SSH ou Tailscale; aqui são socket, `<nome> connect` por SSH, e o Tailscale entre redes diferentes, como no Rex.
- **Sessão, janela e bloco:** viram sessão, aba e painel.
- **Status de programas:** o OSC 7501, opcional.
- **API do servidor:** o JSON-RPC do protocolo.

O que o Rex acrescenta ao plano:

1. **IDs fixos e rótulos** em sessão, aba e painel, para scripts, CLI e agentes saberem onde agir. Entra no `<nome>-proto` (Fase 2).
2. **Restaurar depois de reiniciar a máquina,** com regras de retomada por programa (o Claude Code volta de onde parou). O holder cobre só a reinicialização do daemon. Entra na Fase 6, com as regras em Lua.
3. **Lua como cliente completo** (decidido em 16/12).
4. **CLI que lê a tela e digita nos painéis,** mais uma skill para agentes. É a base da organização de agentes, que continua extra e desligada por padrão.

**Customização no nível do herdr-app:** a interface inteira vem de arquivos (layouts, atalhos, temas, ícones por programa e mods), e a UI padrão usa as mesmas peças que você usa. As diferenças são Lua em vez de JavaScript e o mesmo Lua também automatizar. Os mods do herdr descrevem elementos do GPUI quase direto; aqui uma extensão devolve uma árvore de elementos que o Rust converte: um conjunto de elementos (caixa, texto, ícone, lista, botão, animação, imagem) que o GUI desenha. Assim uma atualização do GPUI não quebra extensões. Do herdr vêm também o `AGENTS.md` na pasta de config, os arquivos de tipos reescritos a cada início e um comando `<nome> check <mod>`.

## Protótipo das telas

O [protótipo das telas](prototipo-janela-principal.dc.html) mostra o GUI clicável em cinco telas: janela principal, paleta de comandos, personalização, reconexão e TUI (a tela do TUI ficou obsoleta em 17/12, ver decisão 10). Ele é o guia visual das Fases 2 e 3; detalhes finos se ajustam durante o desenvolvimento.

Decisões de interface que saíram dele:

- **Lateral de abas:** grupos por programa (Shell, Claude Code, Codex) ou por máquina, alternados por um ícone ao lado do nome da sessão.
- **Máquina padrão por sessão:** cada sessão tem uma máquina padrão; o menu de sessão lista as sessões por máquina e tem “Nova sessão em” para cada máquina conectada.
- **Criar abas:** botão + em cada grupo; a aba nova abre na máquina padrão da sessão.
- **Fechar abas:** X ao passar o mouse ou Ctrl+a x; pede confirmação quando há programa rodando.
- **Lateral compacta (Ctrl+a b):** só ícones, no estilo do Zen. Cada sessão ganha sigla e cor própria, a aba atual leva uma barra na cor da sessão e o rodapé tem nova aba e troca de sessão.
- **Lateral normal:** sigla da sessão sem cor.
- **Temas:** Corvo (escuro, padrão), Geada (escuro e frio) e Papel (claro); barra de rolagem nas cores do tema.

## Fases

### Fase 0: emulador e PTY fora de qualquer janela

- **Objetivo:** instalar o Zig 0.17, compilar a crate `ghostty-vt` no Fedora e usá-la com o `portable-pty` num programa seu.
- **Onde olhar:** a documentação das crates `ghostty-vt` e `portable-pty`, e o `src/vt.rs` do herdr-app como exemplo de um app real alimentando a libghostty-vt com os bytes do PTY.
- **O que construir:** um binário pequeno no seu repositório que abre um shell com `portable-pty`, passa a saída pelo `ghostty-vt` e imprime a grade como texto. Defina já a trait do emulador (receber bytes, redimensionar, ler a grade) e faça o `ghostty-vt` implementá-la. É o miolo do daemon.
- **Pronto quando:** o binário mostra o prompt do shell lido da grade, e `cargo build` funciona do zero no Fedora.

### Fase 1: daemon local, protocolo e anexar pela linha de comando

- **Objetivo:** shells que sobrevivem quando você fecha o cliente.
- **Crates novas:** `<nome>-proto` (mensagens, quadros, eventos), `<nome>-daemon` e `<nome>-cli`.
- **No daemon:** holder separado com os PTYs, cópia headless da tela com `ghostty-vt` (uma thread por terminal) e últimos bytes de cada terminal para a primeira pintura. JSON-RPC com canais binários e créditos. Eventos numerados (criado, terminou, título, diretório, processo em primeiro plano).
- **Na CLI:** `<nome> run`, `<nome> ls`, `<nome> attach` (um terminal só, sem layout; só repassa bytes, para depuração), `<nome> send` (digita num terminal), `<nome> read` (lê a tela) e `<nome> connect` por stdio.
- **Cliente de teste do protocolo (sem interface):** conecta ao daemon, abre um terminal, manda bytes, confere a saída, desanexa e reanexa. Ele substitui o TUI como forma de validar o daemon sem o GUI e roda em `cargo test`.
- **Regra do protocolo:** bytes, não células. O daemon manda bytes crus do PTY e um snapshot ao anexar; cada cliente emula com `ghostty-vt`. Nenhuma mensagem carrega layout em células, grade renderizada ou estado de tela por cliente.
- **Pronto quando:** você abre `htop` ou `vim` numa sessão do daemon via `<nome> attach`, desanexa, reanexa e vê a tela repintada pelo snapshot, sem lixo; reiniciar o daemon não mata o shell; e os testes do cliente de teste passam em `cargo test`.

### Fase 2: multiplexação no daemon e estado de atenção

- **Objetivo:** sessões, espaços, abas, grupos e splits como no tmux, guardados pelo daemon, mais avisar quando um painel precisa do usuário ou terminou uma tarefa, sem ler a tela e sem IA no núcleo.
- **Modelo:** em `<nome>-proto`, uma árvore tipada (sessão, espaço, aba, árvore de splits com proporções e IDs de terminal). Cada sessão, aba e painel tem um ID que nunca muda e um rótulo opcional, como no Rex, para scripts, CLI e agentes saberem onde agir. Operações como dividir, fechar, mover e redimensionar levam uma versão, para dois clientes não se atropelarem. O daemon salva o layout e os diretórios em disco.
- **Sem cliente com interface nesta fase:** o daemon é validado pelo cliente de teste e pela CLI (`ls`, `split`, `attach`, `wait`). O GUI só chega na Fase 3.
- **Estado de atenção:**
  - Sinais genéricos, sempre ligados no daemon e detectados no fluxo do PTY: bell (BEL), OSC 9 e OSC 777 (notificação com título e texto) e fim do processo com o código de saída.
  - O daemon guarda por painel o estado: nenhum, atividade, bell pendente, notificação pendente (com título e texto) ou processo encerrado (com o código de saída). O estado sobrevive a desanexar e reanexar: um cliente que conecta depois vê o painel marcado.
  - Eventos novos no protocolo, opcionais e compatíveis, entregues pela assinatura numerada: `pane.attention` (o estado mudou) e `pane.attention_cleared` (o usuário viu). O evento leva o título e o texto, para o cliente poder mostrar a prévia; o daemon não decide se mostra, isso é preferência do cliente.
  - Comando para limpar a atenção de um painel, que o cliente chama quando o painel recebe foco.
  - CLI: `<nome> wait --attention <painel>` bloqueia até o painel pedir atenção ou o processo terminar, e sai com um código que diz qual foi.
  - Ponto de extensão para o OSC 7501 (status de agente: trabalhando, precisa de você, terminou): ele vira o mesmo tipo de evento `pane.attention`. O OSC 7501 em si continua opcional, desligado por padrão e fica na fase de extras.
- **Pronto quando:** dois clientes de teste anexados à mesma sessão veem o mesmo layout e um split feito num aparece no outro; `printf '\a'`, `printf '\e]9;teste\a'` e `printf '\e]777;notify;titulo;texto\a'` num painel geram o evento certo com o conteúdo certo; `<nome> wait --attention <painel>` retorna quando um desses sinais chega ou o processo termina; e o estado continua depois de desanexar e reanexar, e o comando de limpar zera o estado.

### Fase 3: cliente GUI em GPUI

- **Objetivo:** o app de janela com abas verticais e grupos na lateral esquerda. É o único cliente com interface.
- **Onde mexer:** crate `<nome>-gui`. Cada painel desenha a grade do `ghostty-vt` como texto nativo (o herdr-app faz isso em `src/terminal.rs`). A lateral agrupa abas por espaço ou por programa, com uma tabela de ícones por processo como o `programs.json` do herdr. Paleta de comandos.
- **Notificações e sinais de atenção (só se registra aqui; a exibição se implementa nesta fase):**
  - Exibição: marca na aba da lateral, notificação do sistema (D-Bus no Linux, Notification Center no macOS, toast no Windows) e contador no ícone do app. "Terminou" e "precisa de você" usam ícones e texto diferentes, não só cor.
  - Por padrão, só notifica se o painel não estiver em foco, e limpa a marca quando o usuário abre o painel.
  - Comando "ir para o próximo painel que precisa de atenção", com atalho e na paleta.
  - Preferências, cada uma ligável e desligável: **notificações** (liga ou desliga as do sistema; desligado, a marca na lateral continua), **som** (liga ou desliga; som próprio configurável) e **prévia** (liga ou desliga o título e o texto dentro da notificação; desligada, mostra só "Painel X precisa de atenção", para não expor saída do terminal na tela bloqueada ou numa apresentação).
  - As três valem em dois níveis, global e por aba ou painel (por exemplo, silenciar só uma aba barulhenta), e a do painel vence a global.
  - As preferências ficam no cliente GUI, na config, porque são de visualização e não estado de sessão. Cada uma também vira comando na lista única (paleta, atalho e Lua), por exemplo `notifications.toggle`, `notifications.sound.toggle`, `notifications.preview.toggle` e as versões por painel.
- **Nesta fase** a UI é escrita direto em Rust; na Fase 4 ela migra para Lua.
- **Pronto quando:** o GUI anexado a uma sessão mostra o layout do daemon, fechar o GUI não mata nada, e uma notificação de um painel fora de foco aparece na lateral e no sistema, respeitando as três preferências.

### Fase 4: extensões em Lua, com a UI padrão feita nelas

- **Objetivo:** poder modificar tudo.
- **Runtime:** `mlua` no código comum aos clientes, usado pelo GUI e por `<nome> run script.lua`. A API faz tudo o que um cliente faz: cria elementos, lê o modelo de sessões, assina eventos, roda comandos, abre e divide painéis, digita, lê a tela e usa temporizadores. Arquivos de tipos reescritos a cada início para o editor completar a API, e `<nome> check <mod>` para testar um mod.
- **UI padrão:** lateral, abas, cabeçalhos de painel e paleta reescritos como extensões padrão, só leitura; para mudar, você copia para a sua config.
- **Atalhos e comandos:** arquivo de atalhos com seções (global, terminal, por layout, por extensão) e uma única lista de comandos para atalhos, extensões, menus e CLI. Um `AGENTS.md` na config explica cada arquivo.
- **Pronto quando:** você muda a ordem ou a cor da lateral num arquivo Lua e vê na hora, e um erro de sintaxe não derruba o app.

### Fase 5: outras máquinas por SSH, com reconexão desde N

- **Objetivo:** anexar a terminais de outras máquinas e misturar painéis delas com os da sua na mesma aba, sem servidor central.
- **Transporte:** só SSH, como no Rex. O daemon local roda `ssh maquina hrafn connect` e fala o protocolo da Fase 1 pelo stdio desse processo, sem mudar nada no protocolo. Valem as suas chaves, o seu `~/.ssh/config` e o ssh-agent, e quem entra por SSH tem acesso. Não há iroh, pareamento nem chave própria por máquina.
- **Redes diferentes:** com as máquinas em redes diferentes, como casa e trabalho, elas entram no seu Tailscale e o SSH passa por ele. O Hrafn não tem código de Tailscale.
- **Máquinas:** `hrafn maquina adicionar <nome>` guarda o nome e o destino SSH (um Host do `~/.ssh/config` ou `usuario@maquina`) em `maquinas.toml`. Para tirar o acesso, você remove a chave do `authorized_keys` do outro lado.
- **Reconexão desde N (requisito):** uma queda do SSH, como trocar de Wi-Fi para 4G, suspender o notebook ou a rede cair, não perde nada. O daemon remoto segura os PTYs; o local tenta de novo sozinho, com espera crescente, e pede a saída desde o último byte N que recebeu, ou um snapshot se N já saiu do buffer de 1 MB. O painel mostra "reconectando", e os clientes locais não caem. Vale igual com o SSH passando pelo Tailscale: o IP da tailnet não muda, então uma troca rápida de rede costuma nem derrubar o SSH, mas suspender o notebook, uma queda longa, o timeout do SSH ou reiniciar o Tailscale derrubam, e aí a reconexão entra.
- **Painéis de várias máquinas:** cada painel ganha o campo `host`, com endereço no formato máquina/terminal, e o daemon local conecta em cada máquina de que precisa. PowerShell do Windows e bash do Linux ficam lado a lado na mesma aba.
- **Windows como destino:** o Windows 10 e 11 trazem o cliente OpenSSH, mas o servidor é um recurso opcional que vem desligado. Para o Windows ser destino, é preciso ligar o servidor OpenSSH nele.
- **Teste:** dois daemons na mesma máquina, com um comando no lugar do ssh. O teste mata o transporte no meio de um `cat` longo e confere que a saída chega inteira, sem buraco nem repetição. Um teste manual faz o mesmo com o SSH pelo Tailscale: suspender o notebook por alguns minutos e reiniciar o Tailscale no meio da saída.
- **Pronto quando:** do Fedora você divide uma aba e abre um painel no seu Windows, troca do Wi-Fi para o 4G, e o painel volta sozinho sem perder saída; o layout misto volta igual depois de reabrir.

### Fase 6: extras

- **Status e organização de agentes, opcional e desligado por padrão:** o daemon repassa OSC 7501 como evento, uma extensão em Lua mostra a lista de agentes, e hooks do Claude Code chamam `<nome> status working`. O OSC 7501 vira o mesmo evento de atenção (`pane.attention`) das Fases 2 e 3, sem lógica nova de exibição. Uma skill ensina agentes a usar `<nome> send` e `<nome> read` para abrir abas, rodar comandos e ler resultados. Como é só uma extensão, dá para ligar a qualquer momento depois da Fase 4.
- **Retomada depois de reiniciar a máquina:** o daemon restaura sessões, abas e painéis, e regras em Lua dizem quais programas voltar a rodar (como o Claude Code, que retoma de onde parou). Ideia vinda do Rex.
- **Distribuição:** RPM ou COPR no Fedora, dmg no macOS, instalador no Windows, CI nos três sistemas.
- **Rede com iroh, só se fizer falta:** se um dia o SSH com Tailscale não bastar, o iroh entra como outro transporte por baixo do mesmo protocolo. Saiu do plano principal em 16/12.

## Riscos

- **GPUI sem versão 1.0:** a API muda, e o herdr-app mantém patches próprios. Fixe a versão e deixe todo o código de GPUI dentro de `<nome>-gui`.
- **Mais peças para quem está aprendendo Rust:** daemon, protocolo, GUI e CLI são mais código que um fork. Compensa porque cada peça é pequena e testável sozinha, e a Fase 0 ensina o núcleo antes.
- **`ghostty-vt` de terceiros e Zig no build:** a crate não é do Ghostty, e o Zig precisa estar instalado no Linux e no CI (no Windows, só a versão GNU tem biblioteca pronta). Fixe a versão da crate e mantenha a trait do emulador; se a crate parar, dá para trocar por outro emulador em Rust, como o `alacritty_terminal`, mexendo num arquivo só.
- **Windows:** ConPTY e named pipes têm comportamentos próprios. Teste no Windows a partir da Fase 1, não só no fim.
- **macOS:** testar exige um Mac, e distribuir fora da App Store sem aviso de segurança exige conta de desenvolvedor da Apple, que é paga.
- **Latência pela rede:** quando o Tailscale não acha caminho direto entre as máquinas, o tráfego passa por um relay dele e digitar fica mais lento. Medir na Fase 5 antes de decidir se vale eco local.
- **SSH cai ao trocar de rede:** Wi-Fi para 4G, suspender o notebook ou a rede cair derrubam a conexão. A reconexão desde N da Fase 5 cobre isso, e o teste dela mata o transporte no meio de um `cat` longo.
- **Memória da tela headless:** guardar o estado de cada painel no daemon custa memória. Um limite de histórico por painel resolve.
- **Extensões rodam com o poder do app:** carregar Lua só da pasta de config do usuário.

## Decisões em aberto (suas)

1. **Nome do projeto:** decidido em 16/12, **Hrafn**, "corvo" em nórdico antigo. Os corvos de Odin voam pelo mundo e voltam contando o que viram, como o app trazendo a tela de cada máquina. Onde o plano diz `<nome>`, leia `hrafn`: o binário é `hrafn`, o GUI é `hrafn-gui` e as crates são `hrafn-proto`, `hrafn-daemon` etc. Em 16/12 o nome `hrafn` estava livre no crates.io e aparecia em uns 150 repositórios do GitHub, nenhum conhecido. Argos foi trocado por ser usado demais.
2. **Base do GUI:** decidido em 16/12, GPUI, com GUI nativo num app separado (`<nome>-gui`); desde 17/12 é o único cliente com interface (decisão 10).
3. **Emulação e PTY:** decidido em 16/12, libghostty-vt pela crate `ghostty-vt`, atrás de uma trait, e PTY com `portable-pty`.
4. **Modelo de layout e camadas:** tipado no daemon (minha recomendação) ou um documento opaco que só os clientes entendem, como no herdr. Proposta de 16/12, ainda não confirmada: separar um runtime em toda máquina (PTYs, holder, tela headless, sem layout) de um daemon de sessões local que guarda o layout, com cada painel apontando para máquina e terminal, e um crate comum `<nome>-client` para o GUI, a CLI e o cliente de teste; o GUI fica só com o desenho.
5. **TUI antes do GUI:** superada em 17/12 pela decisão 10 (sem TUI). A Fase 2 é validada pelo cliente de teste e pela CLI, e o GUI vem na Fase 3.
6. **Alcance da API Lua:** decidido em 16/12, tudo o que um cliente faz, como no Rex: UI, automação e eventos.
7. **Repositório público ou privado, e licença:** MIT, ou Apache 2.0 como o herdr.
8. **Mac para testes:** sem um, o macOS fica como suporte de melhor esforço.
9. **Conexão entre máquinas:** decidido em 16/12, como no Rex: só SSH, com as suas chaves e o seu \~/.ssh/config, e o Tailscale quando as máquinas estão em redes diferentes, sem código de integração. Substitui o pareamento por SSH e código decidido antes no mesmo dia, então não há iroh, pareamento nem chave por máquina. Uma máquina Windows como destino precisa do servidor OpenSSH ligado. O iroh fica como extra opcional na Fase 6.
10. **Sem cliente TUI:** decisão de 17/12/2026. O Hrafn não terá cliente TUI; o GPUI é o único cliente com interface. A CLI continua, só com comandos não interativos (`ls`, `send` etc.) e um `attach` simples para depuração, que só repassa bytes. Um cliente de teste do protocolo, sem interface, valida o daemon sem o GUI.
    - **Motivo:** (1) o foco do Hrafn é ser um app de terminal independente, e um TUI roda dentro de outro terminal, então perde a razão de existir; (2) o GUI é programável como um front-end (a interface padrão é uma extensão Lua), e um TUI nunca acompanharia isso e viraria um segundo produto, com recursos e atalhos diferentes, como aconteceu no herdr; (3) manter dois clientes dobraria o trabalho de cada recurso de interface.
    - **Revisitar se:** surgir a necessidade real de acessar sessões de uma máquina sem o GUI do Hrafn. Nesse caso, o primeiro passo é ampliar o `attach` da CLI, não criar um TUI completo. O protocolo só cresce, então isso não exige mudar o daemon.
    - **Notificações e atenção:** entram junto (Fase 2 no daemon e no protocolo, Fase 3 na exibição); ver as Fases 2 e 3.

## Referências que valem olhar

- **[herdr-app](https://github.com/herdrdev/herdr-app):** o GUI em GPUI com mods, layouts e atalhos em arquivos. Comece por `defaults/AGENTS.md` e `src/hc.rs`.
- **[herdr-core](https://github.com/herdrdev/herdr-core):** o daemon sem layout, com holder, protocolo e rede iroh. Comece por `README.md`, `AGENTS.md` e `schema/README.md`.
- **[herdr](https://github.com/herdrdev/herdr):** o TUI antigo em ratatui, com servidor próprio e tecla prefixo estilo tmux. Só referência de leitura: o Hrafn não terá TUI.
- **[Rex](https://www.superlogical.com/rex/docs/what-is-rex):** segundo um artigo de Flavio Copes, é um terminal e multiplexador da Superlogical, de Mitchell Hashimoto, de código fechado, montado sobre a libghostty (MIT). Não dá para clonar; a documentação da API Lua, da CLI e do status de programas serve de modelo para a sua API, inclusive a especificação OSC 7501.

O projeto começa num repositório novo, com `ghostty-vt` e `portable-pty` pelo crates.io com versão fixa. Clonar o herdr-app numa pasta como `~/refs` só ajuda para consultar como eles resolveram algo quando você travar. Os repositórios do herdr são Apache 2.0: código copiado deles leva a licença e o aviso de origem.

## Próximo passo

Responder às decisões 4 e 5. A Fase 0 não depende delas: dá para criar o repositório `hrafn`, instalar o Zig 0.17, compilar o `ghostty-vt` e fazer o binário que lê o prompt do shell da grade.
