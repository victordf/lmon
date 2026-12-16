<p align="center">
  <img src="assets/img/logo.png" alt="lmon — Laravel Monitor" width="240">
</p>

<h1 align="center">lmon</h1>

<p align="center">
  Monitor de logs e filas do Laravel no terminal.
</p>

<p align="center">
  <a href="https://github.com/victordf/lmon/actions/workflows/ci.yml"><img src="https://github.com/victordf/lmon/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/victordf/lmon/releases/latest"><img src="https://img.shields.io/github/v/release/victordf/lmon" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licen%C3%A7a-MIT-blue" alt="Licença MIT"></a>
</p>

<p align="center">
  <a href="#instalação">Instalação</a> ·
  <a href="#uso">Uso</a> ·
  <a href="#tela-de-logs">Logs</a> ·
  <a href="#tela-de-jobs">Jobs</a> ·
  <a href="#windows">Windows</a> ·
  <a href="#desenvolvimento">Desenvolvimento</a>
</p>

---

## Sumário

- [Sobre](#sobre)
- [Instalação](#instalação)
  - [Linux / WSL](#linux--wsl)
  - [Windows](#windows)
  - [Compilando do código-fonte](#compilando-do-código-fonte)
- [Uso](#uso)
  - [Tela de Logs](#tela-de-logs)
  - [Tela de Jobs](#tela-de-jobs)
  - [Modo simples (`--plain`)](#modo-simples---plain)
  - [Opções](#opções)
- [Desenvolvimento](#desenvolvimento)
- [Licença](#licença)

## Sobre

Interface de terminal para acompanhar os logs de um projeto Laravel.

- **Sidebar** com os arquivos de `storage/logs`, todos monitorados ao mesmo tempo; o
  visualizador mostra o arquivo selecionado.
- **Cores por nível**, contexto JSON legível e stack traces agrupados (frames de `app/` em
  destaque, `vendor/` esmaecidos).
- **Filtros** por nível e por regex.
- Linhas em outros formatos recebem destaque genérico pela palavra-chave do nível.
- **Menu superior** que alterna entre as telas **Logs** e **Jobs** (monitor das filas). Os logs
  continuam sendo monitorados enquanto a tela de Jobs está aberta.

```
 lmon   1 Logs   2 Jobs            ~/projetos/loja/storage/logs · 3 arquivo(s)
┌ Arquivos ──────────────┐┌ laravel.log ──────────────────────────────────────────────┐
│▶ laravel.log       1.6K││ 08:01:12  ERROR    [production]  Undefined variable $total │
│  worker.log      [2 ⚠1]││     ↳ ErrorException(code: 0): ... OrderController.php:58  │
│  laravel-2026-…    39B ││ 08:04:00  INFO     [production]  Fila processada           │
└────────────────────────┘└───────────────────────────────────────────────────────────┘
 laravel.log · nível ≥ ERROR · /pedido/ · trace: completo      ‖ PAUSADO ▼ 3 novas (End)
```

## Instalação

Binários prontos para Linux (x86_64 e ARM64) e Windows (x86_64) em cada
[release](https://github.com/victordf/lmon/releases).

### Linux / WSL

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/victordf/lmon/releases/latest/download/lmon-installer.sh | sh
```

Instala em `~/.local/bin/lmon`. O binário é estático (musl) e roda em qualquer distribuição.

### Windows

No PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/victordf/lmon/releases/latest/download/lmon-installer.ps1 | iex"
```

Instala em `%USERPROFILE%\.local\bin` e adiciona a pasta ao PATH do usuário (sem admin). Depois,
abra um terminal novo e rode `lmon` na raiz do projeto Laravel.

> [!NOTE]
> - **Use o Windows Terminal.** O console antigo (conhost), com fontes raster, pode mostrar `?`
>   no lugar de `▶ ⚠ ● ▼`.
> - **Pipe no PowerShell 5.1:** para encadear a saída (`lmon --plain … | Select-String …`), rode
>   antes `[Console]::OutputEncoding = [Text.Encoding]::UTF8`. Sem isso, os acentos chegam quebrados.
> - **O `lmon` não segura os arquivos abertos**, então o Laravel pode rotacionar e apagar os logs
>   diários normalmente.

Para atualizar, rode o comando de instalação de novo. Download manual, checksums e desinstalação:
[docs/PUBLICACAO.md](docs/PUBLICACAO.md#5-como-o-usuário-instala).

### Compilando do código-fonte

```bash
cargo install --path .          # instala em ~/.cargo/bin/lmon (já no PATH com rustup)
```

Alternativa, para todos os usuários:

```bash
cargo build --release
sudo cp target/release/lmon /usr/local/bin/
```

O `lmon.exe` também pode ser gerado a partir do WSL/Linux com [cross](https://github.com/cross-rs/cross),
que compila dentro de um container Docker com o mingw-w64:

```bash
# uma vez
cargo install cross
rustup target add x86_64-pc-windows-gnu

# a cada versão
./scripts/build-windows.sh        # gera dist/lmon.exe
```

O [Cross.toml](Cross.toml) aponta para a imagem `main` do cross. A imagem da versão 0.2.5 traz
um mingw antigo, sem a `libsynchronization` que o Rust atual exige. O `.exe` resultante depende
só de DLLs do sistema e não precisa de nenhuma instalação extra.

Instalação manual desse `.exe` no PATH do usuário (PowerShell, sem admin; ajuste o caminho do WSL):

```powershell
New-Item -ItemType Directory -Force "$env:USERPROFILE\bin" | Out-Null
Copy-Item "\\wsl.localhost\Ubuntu\<caminho-do-projeto>\dist\lmon.exe" "$env:USERPROFILE\bin\"
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
[Environment]::SetEnvironmentVariable("Path", "$userPath;$env:USERPROFILE\bin", "User")
```

## Uso

```bash
cd ~/projetos/loja && lmon          # raiz do Laravel: abre storage/logs
lmon ~/projetos/loja                # o mesmo, de qualquer lugar
lmon storage/logs/worker.log        # abre a interface já com esse arquivo selecionado
lmon -l error -g 'pedido|order'     # filtros iniciais (dá para mudar dentro da interface)
```

### Tela de Logs

O que a sidebar mostra:

- os `*.log` da pasta, com o `laravel.log` primeiro e os logs diários do mais novo para o mais antigo;
- arquivos criados ou removidos entram e saem da lista sozinhos;
- `[3 ⚠1]` indica 3 entradas novas não lidas, sendo 1 delas ERROR ou mais grave.

O visualizador segue o fim do arquivo. Ao rolar para cima, ele **pausa** e mostra quantas
entradas chegaram (`▼ N novas`). `End` (ou descer até o fim) volta a seguir.

| Tecla | Ação |
|---|---|
| `1` `2` / `F1` `F2` | troca de tela: Logs / Jobs (ou clique no menu) |
| `Tab` / `←` `→` | alterna o foco entre arquivos e visualizador |
| `↑↓` / `j k` | troca de arquivo / move a seleção de entrada |
| `PgUp PgDn`, `Home g`, `End G` | paginação; `End` volta a seguir o fim |
| `Enter` | detalhes da entrada: JSON e stack trace completos, com rolagem |
| `/` | filtro por regex (só minúsculas = ignora caixa; vazio limpa; `Ctrl+U` apaga) |
| `l` / `L` | sobe / desce o nível mínimo |
| `t` | stack trace: completo → resumido (5 linhas) → oculto |
| `?` | ajuda |
| `q` / `Ctrl+C` | sair |
| mouse | roda rola, clique seleciona tela, arquivo ou entrada |

> [!TIP]
> Com a captura de mouse ativa, selecione texto com **Shift + arrastar** (Windows Terminal e a
> maioria dos terminais).

### Tela de Jobs

Lista os jobs **em execução**, **pendentes** (e atrasados) e as **falhas** da fila do projeto,
e as **execuções** vistas com os logs de cada uma. Suporta os drivers `database` e `redis`;
nos outros (`sync`, `sqs`...) só as falhas aparecem.

```
 lmon   1 Logs   2 Jobs                          ~/projetos/loja/storage/logs · 3 arquivo(s)
┌ Filas ─────────────┐┌ Execuções ─────────────────────────────────────────────────────┐
│  Em execução      1││▌13:22:51  FAIL      Cobrar  0.56ms  2 log(s)  worker do lmon     │
│  Pendentes        3││ 13:22:49  DONE      EnviarEmail  2.00s  2 log(s)  worker do lmon │
│  Falhas           1││                                                                │
│▶ Execuções        2││                                                                │
└────────────────────┘└────────────────────────────────────────────────────────────────┘
 docker: loja-app · Laravel 13.46.0 · database · atualizado há 1s    ● worker lmon  ? ajuda
```

#### Onde o PHP roda

A tela inicializa o Laravel do projeto para consultar a fila. Ordem:

1. `php` do host, se o projeto tiver `vendor/` instalado;
2. um container Docker que monta a pasta do projeto (detectado pelo `docker inspect`;
   containers sem `php`, como o nginx, são ignorados). Com mais de um candidato, a tela
   pergunta qual usar e guarda a escolha em `~/.config/lmon/projects.json`
   (`%APPDATA%\lmon` no Windows); `c` troca;
3. nenhum dos dois: a tela explica que depende do PHP e mostra o que foi verificado.

Nada é copiado para o projeto: o lmon envia um script PHP pelo stdin do `php`.

#### Execuções e logs

O Laravel não guarda histórico de jobs concluídos, então as execuções vêm de duas fontes:

- **workers do projeto em Docker**: containers que rodam `queue:work` são lidos com
  `docker logs -f` automaticamente. Os logs de cada execução vêm do `laravel.log`, pelo
  horário: com vários workers em paralelo, ou dois jobs no mesmo segundo, um log pode cair
  no job vizinho (a tela avisa). Com `LOG_CHANNEL=stderr` no container do worker, os logs
  vêm pelo próprio `docker logs` e a associação fica exata;
- **worker do lmon** (`w`): o lmon inicia `php artisan queue:work` com os logs no stderr
  (`LOG_CHANNEL=stderr`) e associa cada log à execução exata. `w` de novo, ou sair do lmon,
  para o worker com SIGTERM (ele termina o job atual).

> [!WARNING]
> Se o projeto usa `config:cache`, o `LOG_CHANNEL` do ambiente é ignorado e os logs do worker
> do lmon voltam a ser associados pelo horário.

#### Teclas

| Tecla (Jobs) | Ação |
|---|---|
| `Tab` / `←` `→` | foco entre as categorias e a lista |
| `↑↓` `PgUp PgDn` `Home End` | navega |
| `Enter` | detalhes: payload, exceção com stack trace, logs da execução |
| `/` | filtra por classe do job (regex) |
| `F5` | atualiza agora (sozinho a cada 3 s com a tela aberta) |
| `w` | liga / desliga o worker do lmon |
| `r` / `x` | em Falhas: reenfileira (`queue:retry`) / apaga (`queue:forget`), com confirmação |
| `c` | escolhe o container de novo |

### Modo simples (`--plain`)

Com `--plain` ou `--no-follow`, ou quando a saída vai para um pipe, o `lmon` imprime as linhas
formatadas como um `tail -f`:

```bash
lmon --plain storage/logs/laravel.log -n 100
lmon laravel.log --no-follow --level error | less -R
```

Opções desse modo: `-n, --lines <N>` (entradas iniciais, padrão 20), `--no-follow` e `--no-color`
(também via `NO_COLOR`). Sem um arquivo, usa o `laravel.log` ou o único `.log` da pasta.

O monitor percebe truncamento (`: > laravel.log`), rotação e remoção/recriação de arquivos.
Ele usa inotify e, em paralelo, verifica os arquivos a cada 250 ms, o que é necessário em
`/mnt/c` no WSL.

### Opções

| Opção | Descrição |
|---|---|
| `-l, --level <NÍVEL>` | nível mínimo inicial: debug, info, notice, warning, error, critical, alert, emergency |
| `-g, --grep <REGEX>` | filtro inicial por regex (mensagem, contexto e trace); o trecho fica realçado |
| `--no-trace` / `--trace-lines <N>` | oculta ou limita o stack trace |
| `--max-entries <N>` | entradas mantidas em memória por arquivo (padrão 5000) |
| `--plain` | saída simples, sem interface (ver [Modo simples](#modo-simples---plain)) |
| `--php <CAMINHO>` | [jobs] PHP do host a usar (padrão: o `php` do PATH) |
| `--container <NOME>` / `--workdir <DIR>` | [jobs] container Docker do projeto e a pasta dele lá dentro |
| `--queue <FILAS>` | [jobs] filas do worker do lmon e filas extras a listar (`a,b`) |

## Desenvolvimento

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

Testes no Windows (via Wine, no container): `cross test --target x86_64-pc-windows-gnu`. O CI
(GitHub Actions) roda os três comandos acima em Linux e Windows a cada push na `main`.

- Como o projeto foi construído, arquivo por arquivo: [docs/DESENVOLVIMENTO.md](docs/DESENVOLVIMENTO.md).
- Como publicar uma versão (tag → GitHub Actions → release): [docs/PUBLICACAO.md](docs/PUBLICACAO.md).

## Licença

[MIT](LICENSE).
