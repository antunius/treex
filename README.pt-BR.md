```
               __
              / _)   treex
     _.----._/ /     short arms, parallel worktrees.
    /         /      let the AI do the heavy lifting.
 __/ (  | (  |
/__.-'|_|--|_|
```

# treex

[English](README.md) · **Português**

> **Short arms, parallel worktrees.** Let AI agents do the heavy lifting inside tmux.

O T-Rex tem braço curto e não consegue digitar muito, então põe vários agentes para trabalhar por ele. O nome junta **tree** (git worktrees) com **x** (execução em paralelo, com o tmux multiplexando).

O `treex` mostra as worktrees do repositório numa lista à esquerda e um terminal de verdade à direita. Cada worktree tem o seu próprio `claude`, e todos continuam rodando em segundo plano enquanto você alterna entre eles.

```
┌ worktrees ─────────────┬ feat-x · claude ──────────────────────────────┐
│ repo  3 wt 1! 1⠹       │                                               │
│ + nova worktree        │   claude rodando em ../repo-wt/feat-x         │
│   n · enter            │                                               │
│ ● main                 │                                               │
│   clean main           │                                               │
│▌⠹ feat-x ◀          1m │                                               │
│   3M main↑2↓1 ⇡2 $     │                                               │
│ ! fix-bug           2m │                                               │
│   clean main↓4         │                                               │
│ ────────────────────── │                                               │
│ 2 à frente de main     │                                               │
│ claude: trabalhando há │                                               │
│ enter menu  tab entra  │                                               │
└────────────────────────┴───────────────────────────────────────────────┘
 🦖 treex treex-repo     feat-x · claude · Tab entra · C-q lista · C-t claude⇄shell
```

## Instalação

Requer macOS ou Linux, [tmux](https://github.com/tmux/tmux) 3.2+, Rust 1.85+ e o [Claude Code](https://claude.com/claude-code) (`claude`) no PATH.

```sh
brew install tmux
cargo install --git https://github.com/antunius/treex
# ou, a partir de um clone:
cargo install --path .
```

Se quiser um comando ainda mais curto, crie um alias: `alias tx=treex`.

## Uso

Dentro de qualquer repositório git, rode `treex` (ou `treex --repo <path>`).

Na primeira execução o `treex` pergunta o idioma da interface (English ou Português). Para trocar depois, rode `treex --setup` ou mude `language` no config.

### Na lista (esquerda)

No topo da lista fica o item **`+ nova worktree`**: Enter ou clique nele cria uma worktree nova (nome da branch e depois a base, que vem com `main`).

**Enter ou clique** numa worktree abre o **menu de ações**:

| tecla | ação |
|---|---|
| `c` | entrar no claude |
| `s` | abrir o shell |
| `o` | abrir na IDE (padrão: IntelliJ) |
| `p` | pull (`--ff-only`; usa o upstream ou `origin <branch>`), roda em background |
| `f` | fetch do origin, também em background |
| `R` | reiniciar o claude do zero, sem mexer no shell |
| `y` | copiar o caminho da worktree |
| `F` | abrir no Finder |
| `d` | deletar a worktree (não aparece na principal) |

No menu: ↑/↓ e Enter, a letra do item, ou clique. Esc ou clique fora fecha. As letras do menu também funcionam direto da lista.

Outras teclas da lista:

| tecla | ação |
|---|---|
| `↑/↓` `j/k`, roda do mouse | seleciona; o painel da direita troca para a worktree |
| `Tab` `→` | entra direto no terminal da worktree |
| `t` | alterna claude ⇄ shell no painel direito |
| `w` | pula para a próxima worktree que precisa de você (esperando, depois terminada e não vista) |
| `n` | nova worktree |
| `r` | atualiza o status git |
| `q` | sai (detach); tudo continua rodando, e `treex` volta ao mesmo ponto |
| `Q` | encerra a sessão inteira, matando todos os claudes |

### No terminal (direita)

| tecla | ação |
|---|---|
| `Ctrl-q` | volta para a lista |
| `Ctrl-t` | alterna entre claude e shell |

O mouse funciona: clicar num lado muda o foco.

Legenda da lista:
- `⠹` (girando, amarelo): o claude está trabalhando.
- `!` (vermelho): o claude está esperando você (aprovação de ferramenta ou pergunta).
- `●` verde forte: terminou e você ainda não viu; verde fraco: terminou/ocioso, já visto.
- `●` azul fraco: claude rodando sem status (aberto antes dos hooks; `R` reinicia com eles).
- `○`: sem claude, ou o claude foi encerrado.
- `1m`, `23s`: há quanto tempo o claude está no estado atual.
- `◀`: worktree que está no painel direito.
- `3M`: arquivos modificados.
- `main↑2↓1`: commits à frente / atrás da base de onde a worktree saiu (a base escolhida ao criar; se não houver, a branch padrão).
- `⇡2 ⇣1`: commits à frente / atrás do upstream.
- `$`: a worktree tem um shell aberto.

O cabeçalho conta quantas estão esperando (`1!`), terminadas sem ver (`1●`) e trabalhando (`1⠹`). Abaixo da lista, a worktree selecionada aparece por extenso.

## Config — `~/.config/treex/config.toml`

```toml
language = "pt"          # en | pt (idioma da interface)
ide = "intellij"         # intellij | vscode | cursor | "zed {path}"
claude_cmd = "claude"    # ex.: "claude --continue"
claude_hooks = true      # hooks de status no claude (via --settings)
worktrees_dir = ""       # vazio = <pai-do-repo>/<repo>-wt/<branch>
copy_files = [".env"]    # copiados do repo principal para cada nova worktree
sidebar_width = 30
```

## Como funciona

- **Servidor tmux próprio:** o `treex` usa um socket só dele (`tmux -L treex`), então não interfere no seu tmux. Cada repositório tem uma sessão `treex-<repo>`.
- **Painéis por worktree:** cada worktree tem panes `claude` e `shell`, que ficam em janelas escondidas. Ao selecionar uma worktree, o pane dela é trocado de lugar (`swap-pane`) com o que está no painel direito. Nenhum processo é reiniciado, só muda de lugar.
- **Rótulos nos panes:** cada pane é marcado com as opções `@treex_kind`, `@treex_path` e `@treex_wt`. Por isso a TUI redescobre o estado ao ser reaberta.
- **Status do claude:** o `treex` inicia o claude com `--settings ~/.config/treex/claude-hooks.json`, que adiciona hooks (`UserPromptSubmit`, `Notification`, `Stop`…) rodando `treex --hook <estado>`. O hook grava `@treex_state` no próprio pane e a lista lê de lá. Seus hooks em `~/.claude` continuam valendo.
- **Base de cada worktree:** ao criar uma branch nova, a base fica em `git config branch.<branch>.treexBase` e é usada para o `↑↓`.
- **Quando o claude encerra:** o pane fica com um shell no diretório da worktree. Rode `claude` de novo ali.

Para debug, `tmux -L treex attach` acessa a sessão diretamente. As variáveis de ambiente `TREEX_SOCKET` e `TREEX_CONFIG` permitem isolar testes.

## Desenvolvimento

```sh
cargo test     # unit + integração (git em repositório temporário e tmux num socket isolado)
cargo clippy --all-targets -- -D warnings
```
