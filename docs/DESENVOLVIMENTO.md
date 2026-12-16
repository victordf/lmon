# Como o `lmon` foi desenvolvido

Este documento explica a arquitetura do `lmon`: o que cada arquivo faz, como as peças se encaixam e o que cada função faz (e como). Ele não descreve o código linha a linha, só a responsabilidade de cada parte e a ideia por trás dela.

> Para *usar* o programa, veja o [README](../README.md).

---

## Sumário

1. [Visão geral](#1-visão-geral)
2. [Histórico do desenvolvimento](#2-histórico-do-desenvolvimento)
3. [Fluxo de dados](#3-fluxo-de-dados)
4. [Estrutura de arquivos](#4-estrutura-de-arquivos)
5. [Módulos de base (parsing e leitura)](#5-módulos-de-base-parsing-e-leitura)
   - [parser.rs](#parserrs)
   - [grouper.rs](#grouperrs)
   - [filter.rs](#filterrs)
   - [tail.rs](#tailrs)
   - [follower.rs](#followerrs)
   - [formatter.rs](#formatterrs)
6. [Entrada do programa e modo plain](#6-entrada-do-programa-e-modo-plain)
   - [main.rs](#mainrs)
   - [cli.rs](#clirs)
   - [workspace.rs](#workspacers)
   - [plain.rs](#plainrs)
7. [A interface de terminal (TUI)](#7-a-interface-de-terminal-tui)
   - [source.rs](#sourcers)
   - [tui/mod.rs](#tuimodrs)
   - [tui/app.rs](#tuiapprs)
   - [tui/viewer.rs](#tuiviewerrs)
   - [tui/ui.rs](#tuiuirs)
   - [tui/screens/logs.rs](#tuiscreenslogsrs)
   - [tui/screens/jobs.rs](#tuiscreensjobsrs)
   - [tui/wrap.rs](#tuiwraprs)
8. [Monitor de jobs](#8-monitor-de-jobs)
   - [jobs/exec.rs](#jobsexecrs)
   - [jobs/runtime.rs](#jobsruntimers)
   - [jobs/config.rs](#jobsconfigrs)
   - [jobs/bridge.php e jobs/bridge.rs](#jobsbridgephp-e-jobsbridgers)
   - [jobs/workerlog.rs](#jobsworkerlogrs)
   - [jobs/worker.rs](#jobsworkerrs)
   - [jobs/mod.rs](#jobsmodrs)
9. [Testes](#9-testes)
10. [Build, Windows e publicação](#10-build-windows-e-publicação)
11. [Decisões e armadilhas](#11-decisões-e-armadilhas)

---

## 1. Visão geral

O `lmon` é um monitor de logs para o terminal, pensado para projetos Laravel. Ele funciona em dois modos:

| Modo | Quando é usado | O que faz |
|---|---|---|
| **TUI** (padrão) | `lmon` ou `lmon arquivo.log` em um terminal interativo | Tela cheia com uma barra lateral (os `.log` da pasta) e um visualizador. Segue o fim do arquivo, pausa quando você rola a tela, e tem filtros interativos e um popup de detalhes. |
| **Plain** | `--plain`, `--no-follow` ou saída redirecionada (pipe ou arquivo) | Imprime as entradas formatadas com cores ANSI e acompanha o arquivo como um `tail -f`. |

Os dois modos usam o mesmo núcleo:

- **ler** o arquivo, do fim para trás no início e de forma incremental depois;
- **agrupar** as linhas em entradas (uma entrada do Laravel pode ter dezenas de linhas de stack trace);
- **interpretar** cada entrada (data, ambiente, nível, mensagem, contexto JSON, exceção e trace);
- **filtrar** por nível e por regex;
- **formatar** cada entrada como linhas coloridas.

### Tecnologias

| Crate | Para quê |
|---|---|
| `clap` (derive) | Argumentos da linha de comando |
| `regex` | Reconhecer o cabeçalho das linhas do Laravel e o filtro `--grep` / `/` |
| `serde_json` (`preserve_order`) | Ler e reformatar o contexto JSON mantendo a ordem das chaves |
| `serde` (derive) | Ler as respostas do bridge PHP e do `docker inspect`, e a config de projetos |
| `notify` | Saber na hora que um arquivo da pasta mudou (inotify / ReadDirectoryChangesW) |
| `ratatui` (+ `crossterm`) | Desenhar a TUI e ler teclado e mouse |
| `unicode-width` | Calcular a largura real dos caracteres (acentos, `⚠`, etc.) ao quebrar linhas |
| `ctrlc` | Encerrar o modo plain de forma limpa |
| `anyhow` | Erros com contexto (`"não foi possível abrir X"`) |
| `windows-sys` (só no Windows) | Obter o índice NTFS do arquivo para detectar rotação |
| `tempfile` (testes) | Pastas e arquivos temporários |

---

## 2. Histórico do desenvolvimento

O projeto cresceu em cinco etapas:

1. **v1: `tail -f` formatado.** Um binário que recebia um `.log`, mostrava as últimas N entradas e acompanhava o arquivo. Foi aqui que nasceram `parser`, `grouper`, `filter`, `tail`, `follower` e o formatador, que na época escrevia direto em ANSI. Também vieram as opções `--level`, `--grep`, `-n`, `--no-trace` e `--trace-lines`.
2. **v2: TUI.** O problema do scroll do terminal, que não acompanhava o fim do arquivo, levou a uma interface de tela cheia na qual o próprio `lmon` controla a rolagem. Rodando na raiz do Laravel, ele lista `storage/logs/*.log` na barra lateral. O formatador passou a gerar `ratatui::text::Line` e o modo plain passou a converter essas linhas para ANSI (`to_ansi`), para os dois modos compartilharem a mesma formatação. Entraram `workspace`, `source`, `plain` e o diretório `tui/`.
3. **v3: Windows.** O `.exe` é gerado com `cross` (Docker). O código ganhou a identidade de arquivo via índice NTFS, a ativação de ANSI no console e a limpeza de caminhos `\\?\`. O `follower` passou a nunca manter arquivos abertos (detalhes na [seção 11](#11-decisões-e-armadilhas)).
4. **v4: menu de telas.** A TUI ganhou um menu superior com as telas **Logs** (tudo o que existia até então) e **Jobs** (por enquanto só um aviso "em breve"). O desenho de cada tela foi para `tui/screens/`, e o `ui.rs` ficou com o que é comum: menu, barra de status e popups.
5. **v5: monitor de jobs.** A tela Jobs passou a listar os jobs em execução, pendentes e com falha, e as execuções com os logs de cada uma. Para isso o `lmon` precisa rodar PHP dentro do projeto: no host ou em um container Docker, detectado pelos mounts. Ele envia um script PHP próprio pelo stdin, que inicializa o Laravel e responde em JSON. Entrou o módulo `jobs/` (seção 8).
6. **v6: publicação.** O `lmon` passou a ser publicado pelo GitHub Actions: um push de tag `vX.Y.Z` gera, com o [dist](https://github.com/axodotdev/cargo-dist), os binários de Linux (x86_64 e ARM64, musl) e Windows (x86_64) e os instaladores `curl | sh` e `irm | iex`. Um workflow de CI roda fmt, clippy e testes em Linux e Windows. Passo a passo em [PUBLICACAO.md](PUBLICACAO.md).

---

## 3. Fluxo de dados

```
                    ┌──────────────┐
   arquivo .log ──▶ │  tail.rs     │  carga inicial: lê do fim para trás
                    │  read_initial│  até achar as últimas N entradas
                    └──────┬───────┘
                           │ (offset do fim)
                    ┌──────▼───────┐
   arquivo cresce ─▶│ follower.rs  │  a cada 250 ms (ou evento do notify):
                    │ poll()       │  lê só os bytes novos → linhas completas
                    └──────┬───────┘  + avisos (truncado/rotacionado/...)
                           │ linhas
                    ┌──────▼───────┐
                    │ grouper.rs   │  junta linhas de continuação (stack trace)
                    │ push/flush   │  à entrada anterior
                    └──────┬───────┘
                           │ Vec<String> de uma entrada
                    ┌──────▼───────┐
                    │ parser.rs    │  → LogEntry { timestamp, env, level,
                    │ parse_entry  │     message, context, exception, trace }
                    └──────┬───────┘
                           │
                    ┌──────▼───────┐
                    │ filter.rs    │  nível mínimo + regex
                    └──────┬───────┘
                           │
                    ┌──────▼───────┐
                    │ formatter.rs │  → Vec<Line> estilizadas
                    └───┬──────┬───┘
                        │      │
              to_ansi() │      │ Paragraph (ratatui)
                 ┌──────▼─┐  ┌─▼──────────┐
                 │plain.rs│  │ tui/ui.rs  │
                 │ stdout │  │ tela cheia │
                 └────────┘  └────────────┘
```

Na TUI existe uma camada a mais: cada arquivo vira um `LogSource` (dono do seu `Follower` e `Grouper`, que guarda as entradas em memória), e cada `LogSource` tem um `ViewState` (quais entradas passam no filtro, qual está selecionada, se a visão está seguindo ou pausada).

---

## 4. Estrutura de arquivos

```
laravel_monitor/
├── Cargo.toml              dependências, metadados, perfil de release (LTO, strip)
├── Cross.toml              imagem Docker usada pelo cross para o Windows
├── dist-workspace.toml     configuração do dist (alvos e instaladores do release)
├── LICENSE                 licença MIT
├── .github/workflows/
│   ├── ci.yml              fmt, clippy e testes em Linux e Windows
│   └── release.yml         release a cada tag vX.Y.Z (gerado pelo dist)
├── docs/                   este documento e o PUBLICACAO.md
├── scripts/
│   └── build-windows.sh    gera dist/lmon.exe
├── src/
│   ├── main.rs             ponto de entrada: escolhe TUI ou plain
│   ├── cli.rs              definição dos argumentos (clap)
│   ├── parser.rs           Level, LogEntry e o parsing de uma entrada
│   ├── grouper.rs          agrupa linhas físicas em entradas
│   ├── filter.rs           filtro por nível e regex
│   ├── tail.rs             leitura das últimas N entradas
│   ├── follower.rs         acompanhamento incremental do arquivo
│   ├── formatter.rs        LogEntry → linhas estilizadas (+ conversão ANSI)
│   ├── workspace.rs        resolve a pasta/arquivo, lista os .log, watcher
│   ├── plain.rs            modo tail -f clássico
│   ├── source.rs           um arquivo monitorado pela TUI
│   ├── jobs/
│   │   ├── mod.rs          estado da tela de Jobs + thread de serviço
│   │   ├── exec.rs         execução de comandos com timeout (trait Exec)
│   │   ├── runtime.rs      onde o PHP roda: host, Docker ou indisponível
│   │   ├── config.rs       container escolhido por projeto (projects.json)
│   │   ├── bridge.php      script que inicializa o Laravel e responde JSON
│   │   ├── bridge.rs       chama o bridge.php e lê a resposta
│   │   ├── workerlog.rs    saída do queue:work → execuções com logs
│   │   └── worker.rs       worker do lmon e docker logs dos workers
│   └── tui/
│       ├── mod.rs          laço principal da TUI (eventos, polling, desenho)
│       ├── app.rs          estado global e tratamento de teclado e mouse
│       ├── viewer.rs       estado de rolagem e seleção do visualizador
│       ├── ui.rs           menu superior, barra de status, popups e helpers
│       ├── screens/
│       │   ├── mod.rs      uma tela por módulo
│       │   ├── logs.rs     tela de Logs: sidebar + visualizador
│       │   └── jobs.rs     tela de Jobs: categorias, lista, detalhes
│       ├── wrap.rs         quebra de linha com indentação
│       └── tests.rs        testes da TUI com TestBackend
└── tests/
    ├── integration.rs      testes do binário (modo plain)
    └── fixtures/laravel.log
```

---

## 5. Módulos de base (parsing e leitura)

### `parser.rs`

Define os tipos centrais e transforma as linhas de uma entrada em uma estrutura.

Uma entrada típica do Laravel (Monolog) tem esta forma:

```
[2026-12-11 10:00:00] local.ERROR: Mensagem {"userId":7,"exception":"[object] (ErrorException(code: 0): ... at /app/x.php:15)
[stacktrace]
#0 /var/www/vendor/...: foo()
#1 {main}
"}
```

**Tipos**

- **`enum Level`**: `Unknown < Debug < Info < Notice < Warning < Error < Critical < Alert < Emergency`. Deriva `PartialOrd`/`Ord`, então "nível mínimo" é uma simples comparação `>=`. Deriva `ValueEnum` para o `clap` aceitar `--level error`. `Unknown` fica fora da CLI (`#[value(skip)]`).
- **`struct LogEntry`**: `timestamp`, `env`, `level`, `message`, `context` (JSON), `exception` (resumo da exceção), `trace` (linhas do stack trace) e `raw` (o texto original, usado pelo filtro regex).

**Funções**

| Função | O que faz e como |
|---|---|
| `Level::from_name(name)` | Converte um nome (`"error"`, `"warn"`, `"crit"`, `"fatal"`...) em `Level`, sem diferenciar maiúsculas. Aceita apelidos comuns de outros formatos de log. |
| `Level::label()` | Texto exibido (`"ERROR"`, `"INFO"`...). `Unknown` vira `""`. |
| `Level::detect(line)` | Usada para linhas que não são do Laravel: procura a primeira palavra-chave de nível (`error`, `warn`, `info`...) com uma regex de palavra inteira e a converte com `from_name`. |
| `is_entry_start(line)` | Diz se a linha começa uma nova entrada: regex `^\[YYYY-MM-DD[ T]`. É o critério do `grouper` e do `tail`. |
| `parse_entry(lines)` | Junta as linhas em `raw` e aplica a regex do cabeçalho (`[data] env.NIVEL: corpo`). Se não casar, cai no `parse_generic`. Se o corpo contém o marcador `"exception":"[object] `, usa `split_exception`, senão `split_context`. As linhas seguintes viram `trace`, descartando `[stacktrace]`, linhas vazias e o fechamento `"}`, e passando por `unescape`. |
| `parse_generic(line)` | Entrada mínima para logs de outro formato: a linha inteira é a mensagem e o nível vem de `Level::detect`. |
| `split_context(body)` | Separa a mensagem do contexto JSON no fim (`mensagem {"a":1} []`). Percorre cada `{` ou `[` precedido de espaço e tenta ler, com o `Deserializer` de streaming do `serde_json`, o resto da linha como uma sequência de objetos JSON. Se tudo for JSON válido, o que vem antes é a mensagem e o primeiro objeto não vazio é o contexto. Assim, `"lista [1, 2] {x}"` continua sendo só mensagem. |
| `split_exception(body, pos)` | Caso com exceção: o JSON está "quebrado" (continua nas linhas do trace). A função pega o trecho de contexto antes de `"exception"`, fecha a chave para conseguir parsear e extrai o resumo depois de `[object] (`. |
| `is_monolog_bag(v)` / `is_empty_json(v)` | Auxiliares: o Monolog sempre escreve objetos (ou `[]` vazio), e `{}`/`[]` vazios são descartados. |
| `unescape(s)` | Desfaz os escapes do JSON do Monolog: `\\` → `\`, `\"` → `"`, `\/` → `/`. |

### `grouper.rs`

Transforma um fluxo de **linhas físicas** em **entradas lógicas**.

- **`struct Grouper { pending }`**: guarda as linhas da entrada que ainda está aberta.

| Função | O que faz e como |
|---|---|
| `push(line)` | Remove o `\r` (CRLF). Se a linha começa uma entrada (`is_entry_start`), fecha a pendente (`flush`) e abre outra. Se não, e houver uma pendente, a linha é anexada a ela (stack trace). Sem pendente, cada linha não vazia vira sua própria entrada genérica. Devolve as entradas que ficaram completas. |
| `flush()` | Fecha a entrada pendente e a parseia com `parse_entry`. |
| `has_pending()` | Diz se há uma entrada aberta. Quem segue o arquivo usa isso para emitir a última entrada depois de um tempo sem linhas novas (`FLUSH_AFTER`), já que sem a próxima entrada não há como saber se o trace acabou. |
| `group_all(text)` | Atalho para textos completos: aplica `push` em todas as linhas e um `flush` no fim. |

### `filter.rs`

- **`struct Filter { min_level, grep }`**

| Função | O que faz e como |
|---|---|
| `matches(entry)` | Com nível mínimo definido, rejeita entradas abaixo dele e também as `Unknown` (sem nível, não há como saber se passariam). Com regex, testa contra `entry.raw`, então casa com qualquer parte: mensagem, contexto e trace. |

### `tail.rs`

Lê as **últimas N entradas** sem carregar o arquivo inteiro, o que importa porque `laravel.log` pode ter centenas de MB.

| Função | O que faz e como |
|---|---|
| `read_initial(file, n, filter)` | Usa `find_start` para achar o byte onde começam as últimas `n` entradas, lê do ponto até o fim, agrupa (`group_all`) e filtra. Se depois do filtro sobrarem menos de `n` (ex.: `--level error` em um log cheio de INFO), multiplica a janela por 4 e repete, até ter `n` ou chegar ao início do arquivo. Devolve as entradas e o offset do fim, de onde o `Follower` continua. |
| `find_start(file, len, entries)` | Lê o arquivo **de trás para frente** em blocos de 8 KB, montando as linhas pelo `\n` e carregando o pedaço incompleto (`carry`) para o bloco anterior. Conta cabeçalhos (`is_entry_start`) até achar o N-ésimo. Se o arquivo não tiver nenhum cabeçalho do Laravel em 5000 linhas, considera o log genérico e usa a N-ésima linha não vazia. |
| `read_range(file, start, end)` | Lê um intervalo de bytes e converte para texto com `from_utf8_lossy`, assim bytes inválidos não derrubam o programa. |

### `follower.rs`

Acompanha um arquivo de forma incremental, como o `tail -F` (com F maiúsculo: sobrevive à rotação).

- **`enum Notice`**: `Truncated`, `Rotated`, `Missing`, `Created`. Cada variante tem uma mensagem amigável (`message()`).
- **`struct Follower { path, exists, id, offset, partial }`**: **não guarda o arquivo aberto**. Guarda só o caminho, a identidade do arquivo, até onde já leu e os bytes de uma linha ainda incompleta.

| Função | O que faz e como |
|---|---|
| `new(path, file, offset)` | Cria o follower a partir de onde a carga inicial parou. O `File` recebido serve só para obter a identidade (`id_of_file`) e é fechado logo depois. |
| `offset()` | Bytes já lidos. A TUI usa para mostrar o tamanho na barra lateral. |
| `poll()` | Uma verificação: faz `metadata` do caminho.<br>• Não existe: devolve `Missing` (só uma vez).<br>• Voltou a existir: `Created`, lendo do zero.<br>• A identidade mudou: `Rotated` (o arquivo foi substituído por outro com o mesmo nome).<br>• Ficou menor que o offset: `Truncated`.<br>Se cresceu, abre, faz `seek` até o offset, lê o que é novo e fecha. Os bytes vão para `partial`, só as linhas terminadas em `\n` são devolvidas e o resto espera o próximo poll. |
| `reset()` | Volta o offset para 0 e descarta a linha parcial. |
| `id_of_file` / `id_of_path` | Identidade do arquivo, por plataforma:<br>• **Unix**: número do inode.<br>• **Windows**: `GetFileInformationByHandle` → índice NTFS (`nFileIndexHigh/Low`) combinado com o número de série do volume.<br>• Outras plataformas: `None` (sem detecção de rotação, mas truncamento e remoção continuam funcionando). |

### `formatter.rs`

Transforma uma `LogEntry` em `Vec<ratatui::text::Line>`, ou seja, linhas formadas por trechos (`Span`) com estilo. A TUI desenha essas linhas direto e o modo plain as converte para ANSI.

- **`enum TraceMode`**: `All`, `Hide` ou `Limit(n)`.
  - `next()` faz o ciclo da tecla `t`: completo → 5 linhas → oculto.
  - `label()` gera o texto mostrado na barra de status.
- **`struct Formatter { grep, trace }`**: guarda a regex (para realçar o que casou) e o modo do trace.

| Função | O que faz e como |
|---|---|
| `Formatter::format(e)` | Visão compacta: `HH:MM:SS  NIVEL  [env]  mensagem`.<br>• Contexto JSON de até 80 caracteres fica na mesma linha (esmaecido). Maior que isso, vai em JSON indentado nas linhas de baixo.<br>• A exceção aparece em vermelho com `↳`.<br>• As linhas do trace respeitam o `TraceMode`, e as ocultas viram `… +N linhas de stack trace`. |
| `Formatter::format_detail(e)` | Visão completa do popup: cabeçalho com data e ambiente, mensagem em negrito, seções "Contexto" (JSON pretty), "Exceção" e "Stack trace (N linhas)" inteiro. |
| `indented(indent, text, style)` | Monta uma linha com indentação fixa e o texto realçado. |
| `highlight(text, base)` | Quebra o texto em trechos. O que casa com a regex do filtro ganha `REVERSED + BOLD`, o resto fica com o estilo base. Casamentos vazios são ignorados. |
| `date_of(e)` | `YYYY-MM-DD` do timestamp, usado para inserir separadores de dia. |
| `date_header(date)` | Linha `── 2026-12-11 ────` em cinza. |
| `notice(msg)` | Linha amarela `── arquivo truncado ──` para os avisos do follower. |
| `level_style(level)` | Cor de cada nível: DEBUG cinza, INFO azul claro, NOTICE ciano, WARNING amarelo, ERROR vermelho, CRITICAL ou mais grave com fundo vermelho. |
| `message_style` / `frame_style` | A mensagem fica em negrito para erros. No trace, frames de `app/` ficam em amarelo (seu código), os de `vendor/` e `{main}` esmaecidos, e `[previous exception]` em vermelho. |
| `to_ansi(line, color)` | Converte uma `Line` em `String` com sequências SGR (`\x1b[1;31m...\x1b[0m`). Com `color = false`, devolve o texto puro. |
| `sgr_codes` / `color_code` | Traduzem modificadores (negrito=1, dim=2, itálico=3, sublinhado=4, invertido=7) e cores (básicas 30–37/90–97, indexadas `38;5;N`, RGB `38;2;R;G;B`; +10 para fundo). |

---

## 6. Entrada do programa e modo plain

### `main.rs`

| Função | O que faz e como |
|---|---|
| `main()` | Chama `run()` e converte o resultado em código de saída. Um erro `BrokenPipe` (ex.: `lmon x.log --no-follow \| head`) é tratado como sucesso silencioso. Outros erros são impressos como `lmon: <erro com contexto>`. |
| `run()` | Lê os argumentos, compila a regex de `--grep`, monta o `Filter`, o `TraceMode` e o `Formatter`, e resolve a pasta ou o arquivo com `workspace::resolve`. Se for `--plain`, `--no-follow` ou a saída não for um terminal, roda o modo plain. Senão, abre a TUI. As cores do modo plain só são ligadas quando a saída é um TTY, sem `--no-color`, sem `NO_COLOR` e com ANSI disponível. |
| `ansi_enabled()` | No Windows, chama `crossterm::ansi_support::supports_ansi()`, que ativa o processamento de sequências VT no console (necessário no PowerShell/conhost). Nas outras plataformas devolve `true`. |
| `is_broken_pipe(e)` | Percorre a cadeia de erros do `anyhow` procurando um `io::Error` do tipo `BrokenPipe`. |

### `cli.rs`

Só a struct `Args`, com `#[derive(Parser)]`. Cada campo é uma opção:

- `path`: arquivo ou pasta;
- `--level` e `--grep`;
- `--no-trace`, que conflita com `--trace-lines`;
- `--max-entries`: limite de memória por arquivo na TUI;
- `--plain`, `-n/--lines`, `--no-follow` e `--no-color`;
- para a tela de Jobs: `--php`, `--container` (com `--workdir`) e `--queue`.

O `clap` gera o `--help` e o `--version` a partir dos doc-comments.

### `workspace.rs`

Descobre **o que** monitorar.

- **`struct Target { dir, file }`**: a pasta mostrada na barra lateral e, opcionalmente, o arquivo que deve abrir selecionado.

| Função | O que faz e como |
|---|---|
| `resolve(path)` | Sem argumento, usa `.`.<br>• Pasta com `storage/logs`, como a raiz do Laravel: usa `storage/logs`.<br>• Qualquer outra pasta: usa a própria pasta.<br>• Arquivo (ou um `.log` que ainda não existe): usa a pasta-pai com aquele arquivo pré-selecionado.<br>• Qualquer outra coisa: erro. |
| `Target::plain_file()` | O modo plain acompanha um único arquivo: o informado, o único `.log` da pasta ou o `laravel.log` se existir. Senão, falha listando os arquivos disponíveis. |
| `scan(dir)` | Lista os `.log` da pasta, ordenando `laravel.log` primeiro e os outros por nome decrescente, de modo que os diários mais novos (`laravel-2026-12-12.log`) ficam no topo. |
| `file_name(path)` | Nome do arquivo como `String`. |
| `parent_dir(path)` | Pasta-pai, ou `.` quando o caminho não tem pai (`lmon app.log`). |
| `watch_dir(dir, tx)` | Cria um watcher do `notify` na pasta que, a cada evento, só envia `()` pelo canal para "acordar" o laço principal. Se o watcher falhar (ex.: `/mnt/c` no WSL não gera eventos), devolve `None` e o polling periódico cobre a falta. |

### `plain.rs`

O modo `tail -f` clássico.

- `POLL_INTERVAL = 250ms`: intervalo máximo entre verificações. Também é usado pela TUI.
- `FLUSH_AFTER = 300ms`: tempo sem linhas novas depois do qual a entrada pendente é emitida.
- **`struct Options { lines, follow, color }`**
- **`struct Printer`**: guarda o `Formatter`, se usa cor e a última data impressa.

| Função | O que faz e como |
|---|---|
| `Printer::print(out, e)` | Se a data mudou desde a última entrada, imprime o separador de dia. Depois imprime as linhas formatadas, convertidas com `to_ansi`. |
| `Printer::notice(out, msg)` | Imprime um aviso amarelo. |
| `run(path, filter, fmt, opts, out)` | Abre o arquivo e imprime as últimas `-n` entradas (`tail::read_initial`). Se o arquivo não existe e há follow, avisa e espera. Em seguida chama `follow`. Recebe `out: impl Write` para os testes poderem capturar a saída. |
| `follow(...)` | Laço até o Ctrl+C:<br>1. espera um evento do `notify` ou o timeout de 250 ms;<br>2. `follower.poll()`;<br>3. em caso de aviso, emite a entrada pendente e imprime o aviso;<br>4. passa cada linha pelo `Grouper` e imprime as entradas completas que passam no filtro;<br>5. se há entrada pendente há mais de 300 ms, emite;<br>6. `flush` da saída.<br>O handler do `ctrlc` apenas troca um `AtomicBool`, então o laço termina normalmente e emite o que estiver pendente. |

---

## 7. A interface de terminal (TUI)

A TUI segue o modelo comum do `ratatui`: **estado** (`App`) + **função de desenho pura** (`ui::draw`) + **laço de eventos** (`tui::run`). A cada iteração, o laço processa entradas do teclado e do mouse e lê os arquivos. Se algo mudou, redesenha a tela inteira (o `ratatui` só envia ao terminal as células que mudaram).

### `source.rs`

Um arquivo monitorado pela TUI. A ideia principal é a **carga preguiçosa**: arquivos que você nunca abriu só *contam* as entradas novas (para o badge `[3 ⚠1]`) e não guardam nada na memória.

- **`struct LogSource`**:
  - `path` e `name`;
  - `follower` e `grouper`;
  - `entries` (`VecDeque`) e `dropped`: quantas entradas já saíram pelo início por causa do limite. O **número de sequência** de `entries[i]` é `dropped + i` e nunca muda, então a visão pode referenciar entradas mesmo com o descarte;
  - flags `loaded`, `active` e `missing`;
  - contadores `unseen` e `unseen_errors`;
  - o `view: ViewState`.
- **`struct PollOutcome { changed, notice }`**

| Função | O que faz e como |
|---|---|
| `new(path, max_entries)` | Abre na posição do fim (`open_at_end`), sem ler nada: só registra o que surgir daqui para frente. |
| `size()` | Tamanho conhecido do arquivo (offset do follower). |
| `load()` | Na primeira vez que o arquivo é selecionado, lê as últimas `max_entries` entradas do disco (`tail::read_initial`, sem filtro, porque o filtro da TUI é aplicado depois e pode mudar) e recria o follower a partir daí. Nas vezes seguintes, não faz nada. |
| `mark_seen()` | Zera os contadores de não lidos. |
| `poll()` | Mesmo processo do modo plain (follower → grouper → flush por tempo), mas as entradas vão para `add`. Atualiza `missing` conforme os avisos. Devolve se algo mudou, para a TUI saber se precisa redesenhar. |
| `add(e)` | Se o arquivo não está aberto no visualizador, incrementa `unseen` (e `unseen_errors` para ERROR ou mais grave). Se já foi carregado, guarda a entrada, descartando a mais antiga quando passa do limite (`dropped += 1`). |
| `entry(seq)` | Converte um número de sequência em uma entrada (`seq - dropped`). Devolve `None` se ela já foi descartada. |
| `sync_view(filter, gen)` | Repassa para `ViewState::sync`. |
| `open_at_end(path)` | Abre e devolve o tamanho atual, ou `None` se o arquivo ainda não existe. |

### `tui/mod.rs`

| Item | O que faz e como |
|---|---|
| `TerminalGuard` | Um tipo cujo `Drop` desliga a captura do mouse e chama `ratatui::restore()` (sai do buffer alternativo e do raw mode). Como é um `Drop`, o terminal volta ao normal mesmo se o programa sair com erro ou com `?`. |
| `run(app)` | Inicializa o terminal (`ratatui::try_init`), liga o mouse e cria o watcher da pasta. Em cada iteração do laço:<br>1. desenha, se `dirty`;<br>2. espera até 100 ms por uma entrada e processa **todos** os eventos já acumulados antes de redesenhar (girar a roda do mouse gera dezenas de eventos), ignorando o simples movimento do mouse;<br>3. se o `notify` acordou ou já se passaram 250 ms, chama `app.poll_sources()`;<br>4. a cada 2 s, `app.rescan()` para achar arquivos novos ou removidos;<br>5. `app.tick()` para expirar a mensagem de status e `app.poll_jobs()` para os eventos da tela de Jobs.<br>Ao sair, se o worker do `lmon` estiver ligado, mostra "parando o worker…" e chama `jobs.shutdown()` com a tela ainda visível.<br>Assim, a tela só é redesenhada quando algo muda. |

### `tui/app.rs`

O estado global e todo o tratamento de entrada.

- **`enum Screen`**: `Logs` ou `Jobs`, a tela ativa do menu.
  - `ALL` define a ordem do menu: uma tela nova só precisa entrar ali;
  - `title()` dá o nome exibido e `number()` a posição (1, 2...), que é ao mesmo tempo o rótulo e a tecla;
  - `for_key(code)` converte `1`–`9` ou `F1`–`F9` na tela correspondente, se existir.
- **`enum Focus`**: `Sidebar` ou `Viewer` (dentro da tela de Logs).
- **`enum Mode`**: `Normal`, `Search { text, error }`, `Detail { scroll }`, `Help` ou `Confirm { action, prompt }` (pergunta "s/n" antes de reenfileirar ou apagar uma falha). Define como as teclas são interpretadas e quais popups são desenhados. A busca e os detalhes servem às duas telas: o conteúdo depende de `screen`.
- **`struct App`**:
  - `dir` e `sources`;
  - `selected`, `screen`, `focus` e `mode`;
  - `filter` e `filter_gen`: um contador que muda a cada alteração de filtro, para as visões saberem que precisam recalcular;
  - `fmt`;
  - `status`: mensagem com horário, expira em 5 s;
  - `quit`;
  - as áreas desenhadas por último (`menu_areas`, `sidebar_area`, `viewer_area`, `sidebar_offset`), para converter cliques do mouse em abas e itens.

| Função | O que faz e como |
|---|---|
| `new(target, filter, fmt, max)` | Monta o estado. Se um arquivo foi pedido e ainda não existe, ele entra na lista mesmo assim (aparece como "ausente" e começa a ser seguido quando surgir). Depois faz o `rescan` e seleciona o arquivo pedido ou o primeiro. |
| `position_of(name)` / `current()` / `view()` | Localizam o arquivo por nome, o arquivo atual e o `ViewState` atual. |
| `select(i)` | Troca de arquivo: o anterior deixa de ser `active`, o novo é marcado como visto e carregado (`load`). Erros de leitura viram mensagem de status. |
| `rescan()` | Relê a pasta com `workspace::scan`. Remove os arquivos que sumiram (menos o aberto), adiciona os novos, reordena e mantém a seleção no mesmo arquivo pelo nome. Devolve se a lista mudou. |
| `poll_sources()` | Chama `poll()` de todos os arquivos. Avisos do arquivo aberto e erros viram mensagem de status. As entradas novas também vão para `jobs.log_entries`, que as associa às execuções de jobs pelo horário. |
| `sync_current()` | Aplica o filtro e as entradas novas ao `ViewState` do arquivo aberto. |
| `set_status` / `status` / `tick` | Mensagem temporária na barra inferior. `tick` a remove depois de 5 s e pede redesenho. |
| `filter_changed()` | Incrementa `filter_gen` e copia a regex para o `Formatter` (para realçar os trechos encontrados). |
| `on_key(key)` | Ignora eventos que não são `Press` (no Windows chegam Press e Release). Ctrl+C sempre sai. Depois despacha pelo `mode`:<br>• **Help**: qualquer tecla fecha.<br>• **Detail**: setas, PgUp/PgDn e Home/End rolam; Esc, Enter ou `q` fecham.<br>• **Search**: edita o texto; Enter aplica, Esc cancela, Ctrl+U limpa.<br>• **Normal**: só aceita teclas **sem** Ctrl/Alt, para Ctrl+L não ser lido como `l`. |
| `on_normal_key(code)` | Teclas globais, que valem em qualquer tela: `1`/`2` e `F1`/`F2` trocam de tela (via `Screen::for_key`), `q` sai e `?` abre a ajuda. O resto vai para a tela ativa: `on_logs_key` ou `on_jobs_key`. |
| `set_screen(s)` | Troca a tela ativa. Os arquivos continuam sendo lidos em segundo plano, então ao voltar para Logs tudo está atualizado. Ao abrir Jobs, chama `jobs.open()`, que na primeira vez inicia a thread de serviço. |
| `configure_jobs(opts)` | Habilita a tela de Jobs com as opções da CLI. Sem isso (nos testes) a tela nunca executa PHP nem Docker. |
| `poll_jobs()` | Chamada a cada volta do laço: repassa para `JobsState::poll` e mostra na barra de status as mensagens das ações e do worker. |
| `on_jobs_key(code)` | Teclas da tela de Jobs, conforme a fase:<br>• **escolha de container**: ↑↓ e Enter;<br>• **indisponível**: `c` tenta de novo;<br>• **pronta**: Tab/←→ trocam o foco entre categorias e lista, ↑↓/PgUp/PgDn/Home/End navegam, Enter abre os detalhes, `/` filtra por classe, F5 atualiza, `w` liga/desliga o worker, `c` escolhe outro container, e em Falhas `r`/`x` abrem a confirmação. |
| `on_jobs_mouse(m, pos)` | Na tela de Jobs: a roda move a seleção (ou rola o popup) e o clique escolhe a categoria ou o item, pelas áreas guardadas no último desenho. |
| `on_logs_key(code)` | Atalhos da tela de Logs:<br>• `/` abre a busca já preenchida com a regex atual;<br>• Tab, ← e → trocam o foco;<br>• `l`/`L` mudam o nível mínimo, `t` muda o modo do trace;<br>• ↑/↓ trocam de arquivo ou de entrada, conforme o foco;<br>• PgUp/PgDn, Home e End rolam a visão;<br>• Enter abre o popup de detalhes. |
| `with_view(f)` | Sincroniza a visão antes de aplicar um movimento, para que ele aja sobre o estado atualizado. |
| `cycle_level(up)` | Percorre `LEVELS`: todos → DEBUG → … → EMERGENCY → todos (ou ao contrário). |
| `apply_search(text)` | Texto vazio limpa o filtro. Senão compila a regex. Se for inválida, continua no modo de busca e mostra a última linha do erro do `regex` (`✗ ...`). |
| `on_mouse(m)` | O clique esquerdo em uma aba de `menu_areas` troca de tela. O resto só vale na tela de Logs: a roda rola a visão (ou o popup) em 3 entradas. O clique esquerdo na barra lateral seleciona o arquivo daquela linha (somando o offset da rolagem da lista). No visualizador, consulta `row_map` para saber qual entrada está naquela linha da tela. |
| `build_search_regex(text)` | Busca com "smart case": sem letras maiúsculas, ignora a caixa; com alguma maiúscula, diferencia. |

### `tui/viewer.rs`

O estado de rolagem de um arquivo, separado do desenho e por isso fácil de testar.

- **`struct ViewState`**:
  - `visible`: números de sequência das entradas que passam no filtro;
  - `selected`: índice em `visible`;
  - `anchor_top`: primeira entrada desenhada quando a visão está pausada;
  - `following`;
  - `new_while_paused`;
  - `page_entries`: tamanho do PgUp/PgDn, medido no último desenho;
  - `row_map`: linha da tela → entrada, usado pelo mouse;
  - controle interno: `synced_upto` e `filter_gen`.

| Função | O que faz e como |
|---|---|
| `sync(entries, dropped, filter, gen)` | Se o filtro mudou (`gen` diferente), recalcula `visible` do zero e, se a visão estava pausada, tenta manter selecionada a mesma entrada (`partition_point` pelo número de sequência). Se o filtro não mudou, faz o trabalho **incremental**: remove do início as entradas descartadas pelo limite de memória e acrescenta só as novas desde `synced_upto`, contando-as em `new_while_paused` quando a visão está pausada. |
| `clamp()` | Com a visão seguindo, a seleção é sempre a última entrada. Garante que os índices fiquem dentro dos limites. |
| `selected_seq()` | Número de sequência da entrada selecionada. |
| `up(n)` | Move a seleção para cima e **pausa** a visão. |
| `down(n)` | Move para baixo. Ao chegar na última entrada, volta a seguir automaticamente (`end`). |
| `home()` | Vai para a primeira entrada e pausa. |
| `end()` | Volta a seguir o fim e zera o contador de novas. |
| `select(pos)` | Seleciona uma entrada (clique). Clicar na última equivale a `end`. |

### `tui/ui.rs`

O que é comum a todas as telas: o layout geral, o menu superior, a barra de status, os popups e os helpers usados pelas telas (`pub(super)`). As funções de desenho recebem `&mut App` só para gravar o que o mouse precisa saber (áreas, `row_map`) e o tamanho da página.

```
 lmon   1 Logs   2 Jobs           ~/projeto/storage/logs · 3 arquivo(s)     menu
┌ Arquivos ──────┐┌ laravel.log ─────────────────────────────────────┐
│▶ laravel.log 2M││── 2026-12-11 ──────────                          │
│  worker.l [3 ⚠1]││ 10:00:00  INFO     [local]  Usuário logado       │
│                ││▌10:00:01  ERROR    [local]  Falhou               │  sidebar + viewer
│                ││▌    ↳ ErrorException ...                         │
└────────────────┘└──────────────────────────────────────────────────┘
 laravel.log · todos os níveis · trace: completo   ● SEGUINDO  ? ajuda    status
```

| Função | O que faz e como |
|---|---|
| `draw(f, app)` | Sincroniza a visão atual e divide a tela em menu (1 linha), corpo e status (1 linha). O corpo é desenhado pela tela ativa (`screens::logs::draw` ou `screens::jobs::draw`). Por cima, o popup do modo atual. |
| `draw_header` | O menu: ` lmon ` e uma aba ` N Título ` para cada `Screen::ALL`, com a ativa destacada (fundo ciano). A posição de cada aba é calculada pela largura acumulada dos trechos e guardada em `app.menu_areas` para o clique; por isso não é usado o widget `Tabs` do ratatui, que não expõe essas posições. À direita ficam o caminho da pasta e o número de arquivos. |
| `draw_status` | À direita: o estado da tela (`screens::logs::status_right` na de Logs) + `? ajuda`. À esquerda: o campo de busca (no modo Search), a mensagem de status ou o resumo da tela ativa (`filters_line` ou `jobs::status_left`). |
| `draw_detail` | Popup centralizado (90%×85%) com `format_detail` quebrado na largura. Limita o `scroll` ao máximo real, porque `End` pede `usize::MAX`. Usa o widget `Clear` para apagar o que está por baixo. |
| `HELP` / `draw_help` | Tabela de atalhos e o popup que a mostra. |
| `centered` / `centered_fixed` | Calculam um retângulo centralizado (em porcentagem ou em tamanho fixo). |
| `truncate(s, max)` | Corta por **largura de exibição** (não por bytes) e adiciona `…`. |
| `truncate_left(s, max)` | O mesmo, mas mantém o **fim** do texto (`…/storage/logs`). Usada no caminho do menu, para o número de arquivos não sumir em terminais estreitos. |
| `human_size(bytes)` | `2048` → `2.0K`, etc. |
| `display_path(dir)` | Caminho absoluto (`canonicalize`) para o header, com `HOME`, ou `USERPROFILE` no Windows, trocado por `~`. |
| `shorten_path(path, home)` | A parte pura (testável) da anterior: remove o prefixo `\\?\` do Windows e aplica o `~`. |

### `tui/screens/logs.rs`

A tela de Logs. As funções vieram do `ui.rs` sem mudança de comportamento.

| Função | O que faz e como |
|---|---|
| `draw(f, area, app)` | Divide o corpo em barra lateral (¼ da largura, entre 24 e 40 colunas) e visualizador. |
| `draw_sidebar` | Um `List` com estado (`ListState`) para destacar o selecionado com `▶` e rolar a lista. Guarda a área interna e o offset para o mouse. |
| `sidebar_line(s, width)` | Monta `nome ... badge`: `ausente`, `[N ⚠M]` (não lidos / erros) ou o tamanho do arquivo. O nome é truncado com `…` para caber. |
| `draw_viewer` | Mostra uma mensagem quando não há arquivo, quando o arquivo está vazio ou quando o filtro esconde tudo. Senão, chama `layout_entries`, monta as linhas e o `row_map` e, se a visão está seguindo, corta o excesso do **topo** para a última entrada ficar colada no fim. Guarda `anchor_top`, `row_map` e `page_entries`. |
| `layout_entries(...)` | Decide quais entradas cabem na tela.<br>• **Seguindo:** anda do fim para trás até encher a altura.<br>• **Pausada:** parte de `anchor_top`. Se a seleção ficou abaixo da tela, avança o topo. Depois completa para baixo até encher. É isso que faz a tela "ficar parada" enquanto chegam linhas novas. |
| `entry_rows(...)` | Linhas de uma entrada: separador de data (quando muda em relação à entrada anterior) + `fmt.format` + quebra com `wrap_line` + coluna de marcação. |
| `with_gutter(line, marked)` | Prefixa cada linha com `▌` (entrada selecionada, com fundo cinza) ou um espaço. |
| `filters_line(app)` | Lado esquerdo da barra de status: `arquivo · nível ≥ ERROR · /regex/ · trace: completo`. |
| `status_right(app)` | Lado direito da barra de status: `● SEGUINDO` ou `‖ PAUSADO ▼ N novas (End)`. |

### `tui/screens/jobs.rs`

O desenho da tela de Jobs. Antes de a tela ficar pronta, cada fase da detecção tem a sua mensagem.

| Função | O que faz e como |
|---|---|
| `draw(f, area, app)` | Zera as áreas da tela de Logs (para cliques não caírem nelas) e desenha conforme `jobs.phase`:<br>• **Ready**: `draw_ready`;<br>• **Choose**: a lista de containers (com `▶`, workdir, marca de worker);<br>• **Unavailable**: "A tela de Jobs depende do PHP", as opções e o que foi verificado;<br>• **Detecting**, **NoProject** e **Off**: uma mensagem curta. |
| `message_box` / `notes_lines` | Bloco com borda e texto centralizado na vertical; as notas da detecção viram a lista "Verificado:". |
| `draw_ready(...)` | Barra lateral com as 4 categorias e seus contadores (falhas em vermelho, em execução em amarelo) e a lista da categoria. A lista rola o mínimo para manter a seleção visível e grava `list_area`, `list_offset` e `page` para o mouse e o PgUp/PgDn. |
| `empty_message(jobs)` | O texto quando a lista está vazia, que explica o motivo: filtro, carregando, driver sem listagem (`sync`), erro ao ler as falhas, ou como as execuções aparecem. |
| `row` / `queued_row` / `exec_row` | Uma linha por item. **Fila**: "há 3m"/"em 10m", estado (RUNNING, NA FILA, ATRASADO), classe, fila e tentativas. **Falha**: `failed_at`, classe, fila e a 1ª linha da exceção. **Execução**: horário, status colorido, classe, duração, número de logs e origem. `row` corta tudo na largura da lista. |
| `status_style(s)` | Cor do status: RUNNING amarelo, DONE verde, FAIL vermelho, RETRY magenta. |
| `short_class` / `human_secs` | `App\Jobs\X` → `X`; segundos → `45s`, `3m`, `2h`, `1d`. |
| `detail_lines(jobs, fmt)` | Conteúdo do popup de detalhes do item selecionado: `queued_detail` (campos + payload em JSON), `failed_detail` (exceção em vermelho e cada linha do trace com o `frame_style` do formatter) ou `exec_detail` (campos, erro e os logs formatados pelo mesmo `Formatter::format` da tela de Logs, com aviso quando foram associados pelo horário). |
| `status_left(jobs)` / `status_right(jobs)` | Barra de status: onde o PHP roda, versão do Laravel, driver e "atualizado há Ns" (ou o erro da última atualização); à direita, `⟳` durante uma atualização, os workers observados (`◉`) e o estado do worker do `lmon`. |

### `tui/wrap.rs`

| Função | O que faz e como |
|---|---|
| `wrap_line(line, width)` | Quebra uma `Line` estilizada em várias linhas de no máximo `width` colunas, **mantendo os estilos** de cada trecho. Mede cada caractere com `unicode-width`, porque `⚠` e caracteres asiáticos ocupam larguras diferentes, e troca tabs por espaços. As linhas de continuação recebem um recuo igual ao recuo original + 2, limitado à metade da largura. Assim, um frame longo do stack trace continua alinhado em vez de voltar para a coluna 0. O `Paragraph` do ratatui também quebra linhas, mas não faz esse recuo, e o `lmon` precisa saber quantas linhas cada entrada ocupa para calcular o layout. |

---

## 8. Monitor de jobs

A tela de Jobs precisa de informações que só o Laravel tem (a fila, as falhas), então o `lmon` executa PHP **dentro do projeto**. O módulo `src/jobs/` cuida disso em camadas:

```
 TUI (app.rs, screens/jobs.rs)
      │  JobsCmd (Detect, Refresh, Action, ToggleWorker…)      ▲ JobsEvent (Detected, Snapshot, Line…)
      ▼                                                        │
 thread de serviço (jobs/mod.rs) ──────────────────────────────┘
      │ runtime::detect      bridge::snapshot/retry/forget      worker::ManagedWorker / Observer
      ▼
 exec.rs  →  php …  ou  docker exec -i -w <workdir> <container> php …   (bridge.php pelo stdin)
```

Ideias principais:
- **Nunca bloquear a TUI.** Inicializar o Laravel leva centenas de milissegundos (mais com `docker exec`). Tudo que executa processos roda em uma thread de serviço, que conversa com a TUI por canais.
- **Não instalar nada no projeto.** O `bridge.php` vai embutido no binário (`include_str!`) e é enviado pelo stdin do `php`. Ele responde uma única linha `__LMON__{json}`, então avisos do PHP ou do Xdebug no meio da saída não atrapalham.
- **Histórico de execuções.** O Laravel não guarda jobs concluídos. As execuções vêm da saída do `queue:work`: a de workers que já rodam em containers (`docker logs -f`) e a do worker que o próprio `lmon` pode iniciar.

### `jobs/exec.rs`

| Item | O que faz e como |
|---|---|
| `Cmd` | Programa, argumentos, pasta e variáveis de ambiente de um comando. `to_command()` monta o `std::process::Command`. |
| `trait Exec` | `run(cmd, stdin, timeout)`, `which(programa)` e `file_exists(path)`. A detecção e o bridge só falam com esse trait, então os testes usam um `Exec` falso que simula "sem PHP", "dois containers" etc. |
| `SystemExec::run` | Executa de verdade: escreve o stdin, lê stdout e stderr em threads separadas (um pipe cheio não trava o outro), espera com `try_wait` e mata o processo se passar do timeout (`ErrorKind::TimedOut`). |
| `which(program)` | Busca simples no `PATH`; no Windows também tenta as extensões do `PATHEXT` (`php.exe`). |

### `jobs/runtime.rs`

Responde "onde o PHP deste projeto roda?".

- **`enum Runtime`**: `Host { php, root }` ou `Docker { container, workdir }`. `php_cmd(args, env)` monta `php …` (na raiz do projeto, com o env) ou `docker exec -i -e K=V -w <workdir> <container> php …`. `label()`/`short_label()` são os textos da barra de status.
- **`Candidate`**: um container que pode rodar o projeto, com nome, workdir, se monta o projeto (`matched`) e se roda um worker (`worker`).
- **`enum Detection`**: `Ready { runtime, probe, workers, notes }`, `Choose { candidates, notes }` ou `Unavailable { notes }`. As `notes` registram o que foi verificado, para a tela explicar.

| Função | O que faz e como |
|---|---|
| `detect(exec, root, overrides, config)` | A ordem pedida:<br>1. `--container` força o Docker;<br>2. `php` do host (ou `--php`), se existir `vendor/autoload.php`, validado com o `probe` do bridge;<br>3. Docker: usa o container salvo na config se estiver rodando; senão os containers que montam o projeto **e têm php**. Com um, usa direto; com vários, `Choose`; sem nenhum que monte o projeto, `Choose` com todos os containers;<br>4. sem nada disso, `Unavailable`. |
| `choose(exec, candidate, workers)` | Valida a escolha feita na TUI rodando o `probe`. |
| `docker_containers(...)` | `docker ps` + `docker inspect` de todos, ordenados: os que montam o projeto primeiro e, entre eles, os que não são workers (o container `app` é o melhor para rodar comandos). |
| `candidates_from_inspect(json, root)` | Lê o JSON do `docker inspect`. Um mount cujo `Source` é a raiz do projeto (ou uma pasta acima dela) define o workdir: `Destination` + o resto do caminho. Detecta workers pelo comando (`queue:work`, `horizon`). |
| `normalize(path)` | Deixa caminhos do host e do Docker comparáveis: `/` como separador, sem barra final; no Windows, `C:\x` e `/run/desktop/mnt/host/c/x` viram `c:/x`. |
| `has_php(exec, container)` | `docker exec <c> sh -c 'command -v php'`: descarta containers como nginx e redis. |
| `saved(runtime)` | O que vai para a config quando o runtime é Docker. |

### `jobs/config.rs`

| Item | O que faz e como |
|---|---|
| `Config::load_default()` / `load(path)` | Lê `projects.json` de `$XDG_CONFIG_HOME/lmon`, `~/.config/lmon` ou `%APPDATA%\lmon`. Arquivo ausente ou inválido vira configuração vazia. |
| `container_for(root)` / `set_container(root, saved)` | Lê e grava o container escolhido por projeto (chave: a raiz do projeto). Guarda o **nome** do container, não o ID, porque o ID muda quando o container é recriado. |

### `jobs/bridge.php` e `jobs/bridge.rs`

O `bridge.php` roda com a pasta atual na raiz do projeto: faz `require vendor/autoload.php` e `bootstrap/app.php`, inicializa o Console Kernel e executa um comando:

| Função PHP | O que faz |
|---|---|
| `lmon_probe()` | Versão do Laravel e do PHP, conexão/driver/fila padrão, se o `queue:work` aceita `--json` e se o Horizon está instalado. |
| `lmon_snapshot(limite, filas)` | **database**: lê a tabela de jobs (`reserved_at` preenchido = em execução, `available_at` no futuro = atrasado) e as contagens por fila. **redis**: para cada fila (a padrão + `--queue` + as descobertas com `KEYS queues:*`), `LRANGE` da lista e `ZRANGEBYSCORE` de `:reserved` e `:delayed`. **Outros drivers**: só o tamanho. **Falhas**: `app('queue.failer')->all()`, que funciona com qualquer driver. |
| `lmon_job(payload, extra)` | Extrai do payload JSON o nome (`displayName`), uuid, tentativas, `maxTries` e timeout. |
| `lmon_artisan(comando, params)` | `queue:retry` e `queue:forget` via `Artisan::call`, transformando código ≠ 0 em erro. |
| `lmon_out(data)` | Descarta qualquer saída acumulada (`ob_start`) e imprime a linha `__LMON__{json}`. Exceções viram `{"ok":false,"error":…}`. |

Do lado Rust:

| Item | O que faz e como |
|---|---|
| `Probe`, `Snapshot`, `QueuedJob`, `FailedJob`, `JobState` | Os tipos da resposta, com `serde::Deserialize` e `#[serde(default)]` (campos ausentes não quebram). |
| `probe` / `snapshot` / `retry` / `forget` | Montam os argumentos e chamam `call`. |
| `call(exec, rt, args)` | Executa `php -- <args>` com o script no stdin, `XDEBUG_MODE=off` (o Xdebug dos containers de desenvolvimento atrasa e escreve avisos) e timeout de 20 s, e converte a resposta no tipo pedido. |
| `parse_response(output)` | Procura a linha `__LMON__` de trás para frente. Sem ela, devolve como erro a última linha não vazia do stderr/stdout (ex.: "PHP Fatal error…"). |

### `jobs/workerlog.rs`

Transforma a saída do `queue:work` em execuções.

- **`Execution`**: job, uuid, fila, origem, início, fim, duração, status (`Running`, `Done`, `Failed`, `Released`), erro, logs, `logs_by_time` (algum log veio pelo horário) e `streamed` (recebeu logs pelo próprio stream).
- **`WorkerLine`**: `Start`, `Finish`, `Ignore` (STOPPED, PAUSED) ou `Other` (qualquer outra linha, como os logs do Monolog).

| Função | O que faz e como |
|---|---|
| `parse_line(line)` | Reconhece três formatos: o texto atual (`  data Classe ..... 15ms DONE`, incluindo o modo verbose e sem pontos), o texto antigo (`[data][id] Processing: Classe`) e o `--json` do Laravel 13 (`status` starting/success/failed/released_after_exception, com uuid, exceção e duração). |
| `strip_ansi` / `normalize_time` / `seconds_after` | Tiram as cores do `docker logs`; deixam os horários no formato `YYYY-MM-DD HH:MM:SS`; calculam a diferença em segundos no mesmo dia. |
| `Tracker::line(origin, line)` | `Start` abre uma execução. `Finish` fecha a execução em andamento daquela origem (pelo uuid, se houver, ou pela classe), ou cria uma, se o início foi antes de o `lmon` começar a ler. `Other` passa por um `Grouper` por origem (o mesmo dos logs) e vira `LogEntry`. |
| `Tracker::attach` | Põe os logs na execução em andamento da origem. Se não há nenhuma, na última que terminou há até 2 s: o Laravel reporta a exceção de um job (log ERROR com o trace) **depois** de escrever o FAIL. O resto (boot do worker) é descartado. |
| `Tracker::attach_by_time(entry)` | Para logs do `laravel.log`: associa à execução mais recente cuja janela [início, fim] contém o horário da entrada, pulando as que já recebem logs pelo stream. É aproximado: com vários workers, ou dois jobs no mesmo segundo, o log pode cair no vizinho. |
| `Tracker::tick()` | Emite as entradas pendentes há mais de `FLUSH_AFTER`, como nos outros lugares que usam o `Grouper`. |

### `jobs/worker.rs`

| Item | O que faz e como |
|---|---|
| `ManagedWorker::start(rt, filas, json, tx)` | Inicia `php artisan queue:work --sleep=1 [--queue=…] [--json]` com `LOG_CHANNEL=stderr`, `LOG_LEVEL=debug` e `XDEBUG_MODE=off`. Assim os logs dos jobs saem no stderr do próprio worker e caem na execução exata. No Docker, o comando é `sh -c 'echo __LMON_PID__$$; exec php …'`: o PID impresso permite parar o php dentro do container. Duas threads repassam stdout e stderr como `JobsEvent::Line`. |
| `ManagedWorker::stop()` / `signal(pid, sig)` | SIGTERM (o `queue:work` termina o job atual e sai), espera até 15 s e, se preciso, SIGKILL. No Docker usa o `kill` embutido do `sh`, porque imagens como `php:*-cli` não têm o binário `kill`, e matar só o `docker exec` deixaria o php órfão no container. Também roda no `Drop`. |
| `Observer::start(container, tx)` | `docker logs -f --since 10m <container>` de um worker que já existe no projeto. O processo é morto no `Drop`. |
| `forward(pipe, origem, tx, pid)` | Lê linha a linha (bytes → UTF-8 com perdas), captura a linha do PID e envia o resto como `JobsEvent::Line`. |

### `jobs/mod.rs`

- **`JobsCmd`** (TUI → serviço): `Detect { ignore_saved }`, `Choose(candidato)`, `Refresh`, `Action(Retry|Forget)`, `ToggleWorker`, `Shutdown`.
- **`JobsEvent`** (serviço → TUI): `Detected`, `Snapshot`, `Action`, `Worker`, `WorkerExited`, `Line { origin, line }`.
- **`Phase`**: `Off`, `NoProject`, `Detecting`, `Choose`, `Unavailable`, `Ready`.
- **`Category`** (`Running`, `Pending`, `Failed`, `Executions`) e **`Item`** (referência a um job da fila, uma falha ou uma execução).

| Função | O que faz e como |
|---|---|
| `JobsState::new(root)` / `configure(opts)` | Estado inicial (`Off`); só com `configure` o serviço pode ser iniciado. |
| `open()` | Ao abrir a tela: sem raiz do projeto, `NoProject`; na primeira vez, cria a thread de serviço e pede `Detect`; nas seguintes, atualiza. |
| `poll(on_screen)` | Lê os eventos com `try_iter` (sem bloquear), emite logs pendentes e, com a tela aberta, pede um `Refresh` a cada 3 s, só se não houver um em andamento (`busy`). |
| `handle_event(ev)` | Aplica um evento: muda a fase, guarda o snapshot ou o erro, registra mensagens, atualiza o estado do worker ou passa a linha para o `Tracker`. É `pub` para os testes injetarem eventos sem thread. |
| `log_entries(entries)` / `attach_pending_logs()` | Entradas novas do `laravel.log` esperam 1 s antes de `attach_by_time`, porque a linha RUNNING do `docker logs` pode chegar depois do log do próprio job. |
| `choose`, `pick_again`, `toggle_worker`, `act`, `refresh`, `send` | Traduzem ações da tela em `JobsCmd`. `send` devolve se havia serviço, e `busy` só liga quando o comando foi enviado. |
| `count`, `items`, `selected`, `selected_item`, `select`, `move_by`, `set_category`, `move_category` | A lista: contagem por categoria, itens filtrados pela regex (execuções das mais novas para as mais antigas) e a seleção, guardada por categoria. |
| `shutdown()` | Manda `Shutdown` e espera (até 20 s) a thread parar o worker e os observadores. Também roda no `Drop`. |
| `spawn_service(...)` / `ServiceLoop::handle` | A thread de serviço: executa a detecção (salvando o container escolhido e iniciando um `Observer` para cada worker do projeto), os snapshots, as ações (seguidas de um snapshot) e o liga/desliga do worker. |

---

## 9. Testes

São 70 testes ao todo, rodados com `cargo test`.

- **Unitários, dentro de cada módulo** (`#[cfg(test)] mod tests`):
  - `parser`: cabeçalho simples e ISO, contexto, colchetes na mensagem, exceção com trace, fallback genérico.
  - `grouper`: agrupamento do stack trace, CRLF, entrada pendente.
  - `filter`: nível e regex, entradas `Unknown`.
  - `tail`: últimas N com traces de 50 linhas, janela ampliada com filtro, arquivos pequenos e vazios.
  - `follower`: append, linha parcial, truncamento, remoção, recriação, rotação, e a identidade que muda quando o arquivo é recriado.
  - `formatter`: layout, limite e ocultação do trace, cores ANSI, realce do grep, ciclo do `TraceMode`.
  - `source`: contagem de não lidos sem carregar o arquivo, limite de entradas em memória, arquivo ausente que aparece depois.
  - `viewer`: seguir e pausar com contagem de novas, troca de filtro mantendo a seleção, posições ajustadas quando entradas são descartadas.
  - `workspace`: resolução da raiz do Laravel, ordem do `scan`, escolha do arquivo no modo plain.
  - `wrap` e `ui`: quebra com recuo, `shorten_path`, `truncate_left`.
  - `jobs::exec`: stdin, stdout/stderr e timeout de um processo real; busca no PATH.
  - `jobs::runtime`: candidatos a partir de um `docker inspect` de exemplo (mount exato e de pasta acima) e a detecção com um `Exec` falso: PHP do host, PHP sem `vendor` (cai no Docker e pede escolha; container sem php é descartado), container salvo, nada disponível e `--container`.
  - `jobs::bridge`: linha `__LMON__` no meio de ruído, erros do PHP e o parse de um snapshot.
  - `jobs::config`: gravação e leitura por projeto, arquivo inválido.
  - `jobs::workerlog`: formatos texto, antigo e JSON; execuções com logs, report tardio da exceção e associação pelo horário.
- **`src/tui/tests.rs`** (testes de ponta a ponta da TUI): criam uma pasta temporária com logs, montam o `App`, simulam teclas e mouse e desenham em um `TestBackend` (um terminal em memória), conferindo o texto da tela. Cobrem:
  - seguir e pausar, e o contador de entradas novas;
  - badges e troca de arquivo;
  - filtros interativos (regex inválida, smart case), ciclo de nível e o toggle do trace;
  - popups de detalhes e de ajuda;
  - Ctrl+L, Ctrl+U e Ctrl+C;
  - rescan (arquivos adicionados e removidos) e pasta vazia;
  - clique e roda do mouse;
  - menu de telas: troca por `1`/`2`, `F1`/`F2` e clique; teclas da tela de Logs ignoradas em Jobs; dígitos digitados na busca continuam sendo texto; arquivos atualizados em segundo plano enquanto Jobs está aberta;
  - tela de Jobs com um snapshot injetado: categorias, contadores, tempos relativos, filtro por classe, popup de uma falha com o trace, confirmação de `x`/`r` (n cancela, s confirma), execuções com logs, e as fases "depende do PHP" e escolha de container.
- **`tests/integration.rs`**: rodam o binário compilado (`env!("CARGO_BIN_EXE_lmon")`) no modo plain com `tests/fixtures/laravel.log`, cobrindo `--no-follow`, `--level`, `--no-trace`, `--grep`, argumentos inválidos e o follow de verdade (inicia o processo, adiciona linhas ao arquivo e lê a saída).

Para validar o código do Windows, `cross test --target x86_64-pc-windows-gnu` roda a mesma suíte dentro do Wine.

---

## 10. Build, Windows e publicação

- **`Cargo.toml`**: o perfil `release` usa `lto = true`, `codegen-units = 1` e `strip = true`, o que gera um binário menor e mais rápido. A dependência `windows-sys` só entra no build do Windows (`[target."cfg(windows)".dependencies]`).
- **`scripts/build-windows.sh`**: confere se o `cross` e o Docker estão disponíveis, roda `cross build --release --target x86_64-pc-windows-gnu` e copia o resultado para `dist/lmon.exe`. O target `windows-gnu` linka o runtime do mingw estaticamente, então o `.exe` só depende de DLLs do próprio Windows.
- **`Cross.toml`**: aponta para a imagem `:main` do cross. A imagem da versão publicada (0.2.5) traz um mingw antigo, sem a `libsynchronization` que o Rust atual exige.

Adaptações no código para o Windows:

| Onde | Problema | Solução |
|---|---|---|
| `follower.rs` | Sem inode no Windows, não havia como detectar rotação | Índice NTFS do arquivo via `GetFileInformationByHandle` |
| `follower.rs` | Arquivo aberto no Windows impede apagar de verdade ("delete pending") | O follower abre, lê e fecha a cada poll |
| `main.rs` | O console antigo não interpreta ANSI por padrão | `supports_ansi()` ativa o modo VT. Se falhar, as cores são desligadas |
| `ui.rs` | `canonicalize()` devolve `\\?\C:\...` | `shorten_path` remove o prefixo e usa `USERPROFILE` para o `~` |
| `app.rs` | O Windows envia Press **e** Release de cada tecla | Só eventos `KeyEventKind::Press` são tratados |
| `grouper.rs` / `follower.rs` | Linhas CRLF | `trim_end_matches('\r')` |

Publicação (detalhes em [PUBLICACAO.md](PUBLICACAO.md)):

- **`.github/workflows/ci.yml`**: em cada push na `main` e em PRs, roda `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test` em `ubuntu-latest` e `windows-latest`. Substitui, no dia a dia, o teste via Wine.
- **`dist-workspace.toml`**: configuração do dist. Define os alvos (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` em runner ARM nativo e `x86_64-pc-windows-msvc`), os instaladores (`shell` e `powershell`) e a pasta de instalação (`~/.local/bin`, independente do Rust).
- **`.github/workflows/release.yml`**: gerado pelo `dist generate` a partir do toml; não se edita à mão. Num push de tag `vX.Y.Z` (igual ao `version` do `Cargo.toml`), compila cada alvo, gera checksums e instaladores e cria o GitHub Release.
- **Por que musl no Linux**: o binário sai estático, sem depender da versão da glibc da distribuição; como o `lmon` não tem dependências em C, o alvo compila sem ajustes. No Windows o release usa `msvc`, compilado nativamente no runner, em vez do `windows-gnu` do `cross` local.

---

## 11. Decisões e armadilhas

- **Por que uma TUI em vez de "forçar o scroll"?** O terminal é dono da própria rolagem: um programa que só escreve no stdout não tem como saber se o usuário rolou para cima. Em tela cheia (buffer alternativo), o `lmon` controla a rolagem e consegue implementar "seguir / pausar / ▼ N novas".
- **Polling + notify.** O `notify` dá resposta imediata, mas não recebe eventos em `/mnt/c` no WSL nem em alguns sistemas de arquivos de rede. Por isso o canal do watcher só "acorda" o laço, e o polling a cada 250 ms garante o funcionamento sem ele.
- **Flush por tempo.** Uma entrada do Laravel só termina quando a próxima começa. Sem o `FLUSH_AFTER`, o último erro do log ficaria invisível até chegar outra linha.
- **Leitura de trás para frente.** Abrir um `laravel.log` de 500 MB lendo só os últimos blocos é instantâneo. Ler o arquivo inteiro não seria.
- **Números de sequência estáveis.** O limite `--max-entries` descarta entradas antigas. Referenciar entradas por `dropped + i`, em vez de por índice, mantém a seleção e o filtro corretos enquanto o buffer anda.
- **`filter_gen`.** Em vez de comparar filtros (uma `Regex` não implementa `PartialEq`), um contador indica que o filtro mudou e que as visões precisam ser recalculadas.
- **Teclas com Ctrl/Alt.** Sem filtrar os modificadores, Ctrl+L chegava como `l` e mudava o nível. O modo normal só aceita teclas simples.
- **Data de criação não serve como identidade no Windows.** O NTFS faz *file tunneling*: um arquivo recriado com o mesmo nome logo depois de um rename herda a data de criação do antigo, que é exatamente o que acontece na rotação de log. Por isso a identidade usa o índice do arquivo.
- **Não manter arquivos abertos.** No Windows, apagar um arquivo que outro processo mantém aberto o deixa em "delete pending": ele continua listado e não pode ser recriado. Por isso o follower abre o arquivo só durante a leitura, e o `lmon` não atrapalha a rotação dos logs diários do Laravel.
- **Bridge próprio em vez de comandos artisan.** A saída do `queue:failed` é uma tabela para humanos e só alguns pacotes oferecem `--json`. Um script que inicializa o Laravel e responde JSON funciona igual em qualquer versão e em qualquer driver.
- **Logs por execução.** O Laravel não liga um log ao job que o gerou. O worker do `lmon` resolve isso mandando os logs para o stderr do próprio worker (`LOG_CHANNEL=stderr`): como o worker processa um job por vez, tudo que chega entre RUNNING e DONE é daquele job. Para workers que o `lmon` só observa, a associação usa o horário do `laravel.log` e é aproximada.
- **PID dentro do container.** Matar o `docker exec` não mata o processo lá dentro. Por isso o worker imprime o próprio PID antes de virar `php` (`exec`), e o `lmon` manda o sinal com `docker exec … sh -c 'kill -TERM <pid>'`.
