# Glossario

Rascunho baseado em praticas atuais e na stack do usuario (TypeScript, NestJS, Angular, PostgreSQL). A coluna "Voce ja conhece" parte dessa stack; ajuste o que estiver errado ou ja dominado de outra forma. Equivalentes em Rust sao os do projeto Hrafn.

## Estrutura e modulos

| Voce ja conhece | Rust | Outras plataformas |
| --- | --- | --- |
| package.json / workspace npm | Cargo.toml / Cargo workspace | go.mod (Go), pyproject.toml (Python) |
| pacote npm | crate | modulo Go, wheel Python |
| npmjs.com | crates.io | PyPI, pkg.go.dev |
| package-lock.json | Cargo.lock | go.sum, poetry.lock |
| modulo NestJS | mod (modulo) dentro de um crate | package (Go) |
| index.ts (reexporta a API publica) | lib.rs e `pub use` | __init__.py, package-info |
| export / sem export | pub / privado por padrao | inicial maiuscula exporta, minuscula nao (Go) |
| interface TypeScript | trait | interface (Go), protocol (Swift) |
| classe com implements | impl Trait for Tipo | struct com metodos (Go) |
| generics `<T extends X>` | generics com trait bound `<T: X>` | templates e concepts (C++) |
| injecao de dependencia (NestJS providers) | passar dependencia por parametro ou `Arc<dyn Trait>` | Wire, fx (Go) |
| dependency-cruiser / madge | cargo-deny, cargo-modules; ciclo entre crates o Cargo ja recusa | import-linter (Python) |

## Tipos e erros

| Voce ja conhece | Rust | Outras plataformas |
| --- | --- | --- |
| tipo uniao `A \| B` | enum com dados | sealed class (Kotlin), sum type (Haskell) |
| `T \| undefined` / `T \| null` | Option<T> | Maybe (Haskell), ponteiro nil (Go) |
| try/catch e throw | Result<T, E> e operador `?` | Either, erro como valor (Go) |
| any / unknown | evitar; dyn Any e raro | interface{} / any (Go) |
| readonly / const | imutavel por padrao; `mut` para mutar | val (Kotlin), const (Go) |
| garbage collector | ownership, borrow e lifetimes | GC (Go), ARC (Swift) |
| referencia compartilhada | `&T` (emprestimo) e `Arc<T>` (contagem atomica) | shared_ptr (C++) |

## Concorrencia e I/O

| Voce ja conhece | Rust | Outras plataformas |
| --- | --- | --- |
| Promise / async await | Future / async await (precisa de runtime, como tokio) | goroutine e canal (Go), coroutine (Kotlin) |
| event loop do Node | runtime tokio | asyncio (Python), scheduler do runtime (Go) |
| Worker thread | std::thread | goroutine (Go, mais leve) |
| EventEmitter / RxJS Subject | canal (mpsc, broadcast) | channel (Go) |
| Observable | Stream | Flow (Kotlin) |
| Express / NestJS HTTP | axum, actix-web | Gin (Go) |
| socket Unix / named pipe | tokio::net::UnixListener; named pipe no Windows | igual no SO |
| backpressure | controle de fluxo por creditos (usado no protocolo do Hrafn) | window size (TCP, HTTP/2) |

## Terminal (dominio do Hrafn)

| Termo | O que e | Equivalente conhecido |
| --- | --- | --- |
| PTY | par de dispositivos que simula um terminal para um processo | pseudo-terminal; ConPTY no Windows |
| emulador de terminal | interpreta sequencias de escape e mantem a grade de celulas | parser mais estado, como um DOM do terminal |
| daemon | processo em segundo plano que sobrevive aos clientes | servico systemd, servidor NestJS sem frontend |
| multiplexador | varias sessoes e paineis em um so terminal | tmux, screen, Zellij |
| JSON-RPC | chamadas remotas com JSON | REST sem verbos HTTP; gRPC (binario) |
| snapshot | estado completo em um instante | dump de banco, estado inicial de um store NgRx |

## Banco e dados

| Voce ja conhece | Rust | Outras plataformas |
| --- | --- | --- |
| migracao (TypeORM, Prisma) | sqlx migrate, diesel migration | goose (Go), Alembic |
| ORM | sqlx (SQL checado em compilacao), diesel, sea-orm | SQLAlchemy |
| serializacao JSON (class-transformer) | serde | encoding/json (Go) |
| row-level security (PostgreSQL) | igual, e no banco | SQL Server RLS, Oracle VPD |

## Qualidade, build e entrega

| Voce ja conhece | Rust | Outras plataformas |
| --- | --- | --- |
| ESLint | clippy | golangci-lint |
| Prettier | rustfmt | gofmt, black |
| Jest / Vitest | cargo test (unitario no mesmo arquivo, integracao em tests/) | pytest, go test |
| tsc / typecheck | cargo check | mypy |
| npm audit | cargo audit, cargo-deny | govulncheck (Go), pip-audit |
| GitHub Actions artifact | igual; binario do `cargo build --release` | build artifact (GitLab, Jenkins) |
| semver e tag vX.Y.Z | igual; versao em Cargo.toml | igual |
| Conventional Commits | igual | igual |
| monorepo com workspaces | Cargo workspace | go.work (Go), Bazel, Nx |

## Padroes de projeto e arquitetura

| Termo | Significado curto | Onde voce ja viu |
| --- | --- | --- |
| API vs implementacao | contrato publico separado do codigo que o cumpre | interface e provider no NestJS |
| dependencia ciclica | A depende de B e B de A | import circular em TypeScript |
| feature flag | liga e desliga funcionalidade sem novo deploy | modulo opcional por cliente no clinic-core |
| ADR | registro curto de uma decisao de arquitetura | docs/alteracoes e arquitetura-hrafn.md |
| trait object (`dyn Trait`) | despacho dinamico, como chamar via interface | injecao de interface no NestJS |
| tracer bullet | fatia fina de ponta a ponta para validar o caminho | primeiro fluxo completo antes de detalhar |
