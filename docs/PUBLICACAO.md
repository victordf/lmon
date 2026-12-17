# Publicação do `lmon` (Linux e Windows)

Este documento é o passo a passo para publicar uma versão do `lmon`: o que configurar uma única vez,
o que fazer a cada versão e como os usuários instalam. Toda a compilação acontece no
**GitHub Actions**; na máquina do mantenedor só se cria a tag.

> Para *usar* o programa, veja o [README](../README.md). Para a arquitetura, o
> [DESENVOLVIMENTO.md](DESENVOLVIMENTO.md).

---

## Sumário

1. [Visão geral](#1-visão-geral)
2. [Pré-requisitos (uma vez)](#2-pré-requisitos-uma-vez)
3. [Configuração inicial do dist (uma vez)](#3-configuração-inicial-do-dist-uma-vez)
4. [Publicar uma versão](#4-publicar-uma-versão)
5. [Como o usuário instala](#5-como-o-usuário-instala)
6. [Erros comuns](#6-erros-comuns)
7. [Próximos passos opcionais](#7-próximos-passos-opcionais)

---

## 1. Visão geral

A publicação usa o [**dist**](https://github.com/axodotdev/cargo-dist) (antigo *cargo-dist*), a
ferramenta padrão do ecossistema Rust para isso. Ele gera o workflow de release e os scripts
de instalação; o projeto só guarda a configuração (`dist-workspace.toml`).

```
 git push --tags (v0.2.0)
        │
        ▼
 GitHub Actions ── release.yml (gerado pelo dist)
        │   plan   → confere a versão e decide o que compilar
        │   build  → um runner por alvo
        │             ├─ ubuntu (x86_64)       → lmon-x86_64-unknown-linux-musl.tar.xz
        │             ├─ ubuntu-24.04-arm      → lmon-aarch64-unknown-linux-musl.tar.xz
        │             └─ windows (x86_64)      → lmon-x86_64-pc-windows-msvc.zip
        │   host   → gera instaladores e checksums
        │   publish/announce → cria o GitHub Release com tudo anexado
        ▼
 github.com/victordf/lmon/releases/tag/v0.2.0
        ├─ binários (.tar.xz / .zip) + .sha256 de cada um
        ├─ lmon-installer.sh     (Linux: curl | sh)
        └─ lmon-installer.ps1    (Windows: irm | iex)
```

Além do release, o **CI** (`.github/workflows/ci.yml`, escrito à mão) roda `fmt`, `clippy` e os
testes em Linux e Windows a cada push na `main` e em cada PR.

| Arquivo | O que é | Quem edita |
|---|---|---|
| `dist-workspace.toml` | configuração do dist: alvos, instaladores, pasta de instalação | à mão |
| `.github/workflows/release.yml` | pipeline de release | gerado pelo `dist generate`, **com um ajuste manual** no job `host` ([seção 3](#ajuste-manual-no-releaseyml)) |
| `.github/workflows/ci.yml` | testes em Linux e Windows | à mão |
| `Cargo.toml` | `version` define o número da versão; metadados (licença, repositório) | à mão |

**Por que estes alvos:**
- **Linux `musl`**: o binário sai estático (não depende da glibc do sistema), então o mesmo arquivo
  roda em Ubuntu, Debian, Alpine, Fedora, WSL etc. O `lmon` não tem dependências em C, então o
  musl compila sem ajustes.
- **Linux ARM64**: servidores ARM (Graviton, Raspberry Pi 64 bits). Compilado em runner ARM nativo.
- **Windows `msvc`**: compilado nativamente no runner Windows; não precisa do `cross`/mingw do
  build local (`scripts/build-windows.sh` continua existindo para testes locais).

---

## 2. Pré-requisitos (uma vez)

1. **Repositório público.** Os instaladores baixam de `releases/latest/download/...`, que só é
   acessível sem login em repositório público. O runner `ubuntu-24.04-arm` também é gratuito só
   em repositórios públicos. *Se o repositório precisar ser privado*: remova o alvo ARM ou troque o
   runner (veja [Erros comuns](#6-erros-comuns)); os instaladores não funcionarão para terceiros.
2. **Licença.** O projeto usa MIT (`LICENSE` + `license = "MIT"` no `Cargo.toml`). Sem licença, o
   código publicado não pode ser reutilizado legalmente.
3. **Permissão de escrita do Actions.** Em *Settings → Actions → General → Workflow permissions*,
   deixe **Read and write permissions**. O `release.yml` já declara `contents: write`, mas algumas
   organizações bloqueiam isso por padrão.
4. **dist instalado na máquina do mantenedor** (só para gerar/atualizar o workflow e testar
   localmente; o CI instala o dist sozinho):

   ```bash
   curl --proto '=https' --tlsv1.2 -LsSf https://github.com/axodotdev/cargo-dist/releases/latest/download/cargo-dist-installer.sh | sh
   dist --version
   ```

   Alternativa, compilando: `cargo install cargo-dist --locked`.

---

## 3. Configuração inicial do dist (uma vez)

O `dist-workspace.toml` já está no repositório:

```toml
[workspace]
members = ["cargo:."]

[dist]
cargo-dist-version = "0.34.0"
ci = "github"
installers = ["shell", "powershell"]
targets = ["aarch64-unknown-linux-musl", "x86_64-unknown-linux-musl", "x86_64-pc-windows-msvc"]
install-path = ["$XDG_BIN_HOME/", "$XDG_DATA_HOME/../bin", "~/.local/bin"]
install-updater = false
pr-run-mode = "plan"
allow-dirty = ["ci"]

[dist.github-custom-runners]
aarch64-unknown-linux-musl = "ubuntu-24.04-arm"
```

| Campo | Significado |
|---|---|
| `cargo-dist-version` | versão do dist que o CI vai usar. Deve ser a mesma instalada localmente |
| `ci = "github"` | gera o workflow para GitHub Actions |
| `installers` | `shell` gera `lmon-installer.sh`; `powershell` gera `lmon-installer.ps1` |
| `targets` | os três alvos compilados |
| `install-path` | onde os instaladores colocam o binário: `$XDG_BIN_HOME` se existir, senão `~/.local/bin`. No Windows vira `%USERPROFILE%\.local\bin`, que o instalador adiciona ao PATH do usuário. Assim não depende do Rust (`~/.cargo/bin`) |
| `install-updater = false` | não instala o `lmon-update`; para atualizar, roda-se o instalador de novo |
| `pr-run-mode = "plan"` | em PRs, só confere o plano, sem compilar os binários |
| `allow-dirty = ["ci"]` | o `release.yml` tem um ajuste manual (abaixo); o dist não o regenera nem acusa diferença |
| `github-custom-runners` | runner ARM nativo para o alvo aarch64 |

O `dist init` também acrescenta ao `Cargo.toml` o perfil usado nos binários do release:

```toml
[profile.dist]
inherits = "release"
lto = true          # o dist sugere "thin"; usamos o mesmo LTO completo do release
```

O workflow gerado instala o `musl-tools` em cada runner Linux antes de compilar; não é preciso
configurar nada para o musl.

Passos, com o dist instalado:

```bash
cd laravel_monitor

# 1. Ajusta o toml para a versão instalada e gera o release.yml.
#    `dist init` é interativo: confirme as opções acima (ele mantém o que já está no toml).
dist init

# 2. Confere o plano: devem aparecer os 3 alvos e os 2 instaladores.
dist plan

# 3. (Opcional) compila localmente o alvo Linux, com instalador, para conferir o pacote.
#    (precisa de `rustup target add x86_64-unknown-linux-musl`)
dist build --artifacts=all --target x86_64-unknown-linux-musl
ls target/distrib/

# 4. Confere que o release.yml bate com o toml (o CI do dist faz essa mesma checagem).
#    Com allow-dirty = ["ci"] (ajuste manual abaixo), essa checagem ignora o release.yml.
dist generate --check

# 5. Versiona a configuração.
git add dist-workspace.toml .github/workflows/release.yml Cargo.toml LICENSE
git commit -m "ci: publicação com dist"
git push
```

**Testar o instalador antes de publicar.** O `lmon-installer.sh` aceita a variável
`LMON_INSTALLER_GITHUB_BASE_URL`, que troca `https://github.com` por outro servidor. Dá para
servir o `target/distrib` num container limpo e instalar de lá:

```bash
S=$(mktemp -d) && mkdir -p $S/victordf/lmon/releases/download
cp -r target/distrib $S/victordf/lmon/releases/download/v0.1.0     # use a versão do Cargo.toml
docker run --rm -v $S:/srv:ro alpine sh -c '
  apk add -q busybox-extras && busybox-extras httpd -p 8000 -h /srv &&
  LMON_INSTALLER_GITHUB_BASE_URL=http://127.0.0.1:8000 \
    sh /srv/victordf/lmon/releases/download/v0.1.0/lmon-installer.sh &&
  ~/.local/bin/lmon --version'
```

### Ajuste manual no `release.yml`

O workflow gerado pelo dist 0.34 usa `upload-artifact@v7` + `download-artifact@v8`. No job `host`,
ele envia o `dist-manifest.json` como artefato e, logo em seguida, baixa todos os `artifacts-*` de
novo, incluindo esse que acabou de enviar. Essa combinação tem um bug conhecido: o artefato aparece
na listagem, mas o download falha com **"Unable to download artifact(s): No artifacts found for
ID"** ([actions/upload-artifact#835](https://github.com/actions/upload-artifact/issues/835),
[actions/download-artifact#505](https://github.com/actions/download-artifact/issues/505)). Na
v0.1.0 falhou duas vezes seguidas, inclusive no re-run.

O ajuste troca o passo "Download GitHub Artifacts" por "Collect GitHub Artifacts", que copia os
arquivos que o passo "Fetch artifacts" já tinha baixado (`target/distrib/`) e o
`dist-manifest.json` local para `artifacts/`. O resultado é o mesmo conjunto de arquivos, sem
nova chamada à API de artefatos:

```yaml
      - name: "Collect GitHub Artifacts"
        run: |
          mkdir -p artifacts
          find target/distrib -maxdepth 1 -type f -exec cp {} artifacts/ \;
          cp dist-manifest.json artifacts/
          ls -la artifacts
```

Por causa dele, o `dist-workspace.toml` tem `allow-dirty = ["ci"]`, e o `dist generate` deixa o
`release.yml` como está. **Para regenerar o workflow** (mudança no toml ou dist novo):

1. comente `allow-dirty = ["ci"]`;
2. rode `dist generate` (o `release.yml` volta ao original do dist);
3. reaplique o passo acima no job `host`, se o bug ainda existir na versão nova (veja as issues);
4. descomente `allow-dirty` e commite os dois arquivos.

---

## 4. Publicar uma versão

O número da versão vem do `version` do `Cargo.toml`, e a tag precisa ser **igual**, com `v` na
frente. Use [versionamento semântico](https://semver.org/lang/pt-BR/): `0.1.1` para correções,
`0.2.0` para funcionalidades novas.

```bash
# 1. CI verde na main (aba Actions → CI).

# 2. Atualize a versão no Cargo.toml (ex.: 0.1.0 → 0.2.0) e o Cargo.lock.
cargo build

# 3. Commit da versão.
git commit -am "release: v0.2.0"

# 4. Tag e push (o push da tag dispara o release).
git tag v0.2.0
git push origin main
git push origin v0.2.0
```

5. Acompanhe em **Actions → Release**. Leva alguns minutos; o build ARM e o do Windows são os mais
   lentos.
6. Confira o release em `https://github.com/victordf/lmon/releases`: devem estar os três pacotes, os
   `.sha256`, os dois instaladores e as instruções de instalação que o dist escreve no corpo.
7. Opcional: edite o texto do release para incluir as novidades. O dist usa a seção da versão no
   `CHANGELOG.md`, se o arquivo existir.

Para testar o pipeline sem publicar uma versão "de verdade", use uma pré-versão:
`version = "0.2.0-rc.1"` e tag `v0.2.0-rc.1`. O dist marca o release como *pre-release*, e o
`releases/latest` dos instaladores continua apontando para a última versão estável.

---

## 5. Como o usuário instala

### Linux (e WSL)

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/victordf/lmon/releases/latest/download/lmon-installer.sh | sh
```

Instala em `~/.local/bin/lmon`. Se a pasta não estiver no PATH, o instalador cria
`~/.config/lmon/env.sh` (e `env.fish`) e acrescenta `. "$HOME/.config/lmon/env.sh"` ao
`~/.profile` e aos rc do shell; vale a partir do próximo terminal (ou rode `source ~/.config/lmon/env.sh`).
Para instalar sem mexer nesses arquivos: `LMON_NO_MODIFY_PATH=1`.

### Windows (PowerShell)

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/victordf/lmon/releases/latest/download/lmon-installer.ps1 | iex"
```

Instala em `%USERPROFILE%\.local\bin\lmon.exe` e adiciona a pasta ao PATH do usuário (sem admin).
Abra um terminal novo depois.

### Download manual

Na página de [Releases](https://github.com/victordf/lmon/releases), baixe o pacote da sua
plataforma e confira o checksum:

```bash
sha256sum -c lmon-x86_64-unknown-linux-musl.tar.xz.sha256
tar -xf lmon-x86_64-unknown-linux-musl.tar.xz
```

```powershell
(Get-FileHash lmon-x86_64-pc-windows-msvc.zip -Algorithm SHA256).Hash   # compare com o .sha256
Expand-Archive lmon-x86_64-pc-windows-msvc.zip
```

Uma versão específica: troque `latest/download` por `download/v0.2.0` na URL do instalador.

### Atualizar e desinstalar

- **Atualizar**: rode o mesmo comando de instalação; ele substitui o binário.
- **Desinstalar no Linux**: `rm ~/.local/bin/lmon`, e remova a linha `. "$HOME/.config/lmon/env.sh"`
  do `~/.profile` (e do `~/.bashrc`/`~/.zshrc`, se estiver lá). A pasta `~/.config/lmon` guarda o
  `env.sh` do instalador e a escolha de container da tela de Jobs (`projects.json`); pode ser apagada.
- **Desinstalar no Windows**: `Remove-Item $env:USERPROFILE\.local\bin\lmon.exe`, retire a pasta
  do PATH do usuário (*Configurações → Sistema → Sobre → Configurações avançadas → Variáveis de
  ambiente*) e, se quiser, apague `%APPDATA%\lmon`.

---

## 6. Erros comuns

| Sintoma | Causa | Solução |
|---|---|---|
| Release falha na etapa *plan* dizendo que a versão não bate | tag `v0.2.0` com `version = "0.1.0"` no `Cargo.toml` | apague a tag (`git push --delete origin v0.2.0; git tag -d v0.2.0`), corrija a versão, crie de novo |
| *plan* diz que o `release.yml` está desatualizado | `allow-dirty` foi removido do toml | recoloque `allow-dirty = ["ci"]` ou regenere ([seção 3](#ajuste-manual-no-releaseyml)) |
| "No artifacts found for ID" no job `host` | bug do `upload-artifact@v7` + `download-artifact@v8` | o ajuste manual já evita; se o workflow foi regenerado, reaplique-o |
| Job ARM fica em "Waiting for a runner" | repositório privado (o `ubuntu-24.04-arm` grátis é só para públicos) | torne o repositório público, ou remova `aarch64-unknown-linux-musl` dos `targets` |
| Release apagado, mas a tag ficou | a tag ainda existe no GitHub | apague a tag remota e local antes de publicar de novo |
| `curl ... | sh` responde 404 | repositório privado ou ainda sem nenhum release estável | publique uma versão sem sufixo `-rc` / torne o repositório público |
| Windows mostra "O Windows protegeu o computador" (SmartScreen) ou o antivírus reclama | o `.exe` não é assinado | "Mais informações → Executar assim mesmo". Para resolver de vez, veja assinatura abaixo |
| `lmon: command not found` logo após instalar no Linux | o PATH só muda no próximo terminal | abra um terminal novo ou `source ~/.config/lmon/env.sh` |
| CI falha só no Windows | teste dependente de Unix | proteja o teste com `#[cfg(unix)]` (como `jobs/exec.rs`) ou ajuste o código |

---

## 7. Próximos passos opcionais

Canais extras, em ordem de esforço. Nenhum está configurado ainda.

| Canal | Como fica para o usuário | O que exige |
|---|---|---|
| **crates.io** | `cargo install lmon` | conta no crates.io, token como secret `CARGO_REGISTRY_TOKEN`, `cargo publish` (o nome `lmon` estava livre em dez/2026). Uma vez publicado, também funciona `cargo binstall lmon`, que baixa os binários do GitHub Release |
| **Scoop** (Windows) | `scoop bucket add lmon https://github.com/victordf/scoop-lmon` + `scoop install lmon` | um repositório `scoop-lmon` com o manifesto JSON; o release pode atualizá-lo com um job extra |
| **winget** (Windows) | `winget install victordf.lmon` | a 1ª versão é um PR manual no [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) (pode ser criado com o [Komac](https://github.com/russellbanks/Komac)). As seguintes saem pelo Actions com Komac/winget-releaser e um token **clássico** (`public_repo`) |
| **.deb** (Debian/Ubuntu) | `sudo apt install ./lmon_0.2.0_amd64.deb` | [`cargo-deb`](https://github.com/kornelski/cargo-deb) em um job extra anexando o `.deb` ao release. `apt install lmon` direto exige manter um repositório APT |
| **Homebrew** (Linux/macOS) | `brew install victordf/tap/lmon` | o dist já sabe gerar: `installers` + `"homebrew"`, um repositório `homebrew-tap` e um token |
| **Assinatura no Windows** | sem aviso do SmartScreen | certificado de code signing (pago) ou Azure Trusted Signing; o dist tem suporte via `ssldotcom-windows-sign` |
