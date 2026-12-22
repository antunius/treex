```
               __
              / _)   treex
     _.----._/ /     short arms, parallel worktrees.
    /         /      let the AI do the heavy lifting.
 __/ (  | (  |
/__.-'|_|--|_|
```

# treex

> **Short arms, parallel worktrees.** Let AI agents do the heavy lifting inside tmux.

🇺🇸 [Read in English](README.md)

O T-Rex tem braço curto e não consegue digitar muito, então põe vários agentes para trabalhar por ele. O nome junta **tree** (git worktrees) com **x** (execução em paralelo, com o tmux multiplexando).

O `treex` mostra as worktrees do repositório numa lista à esquerda e um terminal de verdade à direita. Cada worktree tem o seu próprio `claude`, e todos continuam rodando em segundo plano enquanto você alterna entre eles.

```
┌ worktrees ─────────────┬ feat-x · claude ──────────────────────────────┐
│ repo  3 wt             │                                               │
│ + nova worktree        │   claude rodando em ../repo-wt/feat-x         │
│   n · enter            │                                               │
│ ● main                 │                                               │
│   clean main           │                                               │
│▌● feat-x ◀             │                                               │
│   3M ↑2 $              │                                               │
│ ○ fix-bug              │                                               │
│   clean                │                                               │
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

### Na lista (esquerda)

No topo da lista fica o item **`+ nova worktree`**: Enter ou clique nele cria uma worktree nova. Digite o nome da branch e depois escolha a base na lista de branches locais e remotas (`main` vem primeiro). Use ↑/↓ e Enter ou clique; digitar filtra a lista, e também dá para usar uma tag ou commit.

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
- `●` / `○`: claude rodando / parado.
- `◀`: worktree que está no painel direito.
- `3M`: arquivos modificados.
- `↑2 ↓1`: commits à frente / atrás do upstream.
- `$`: a worktree tem um shell aberto.

## Config — `~/.config/treex/config.toml`

```toml
lang = "en"              # en | pt-BR
ide = "intellij"         # intellij | vscode | cursor | "zed {path}"
claude_cmd = "claude"    # ex.: "claude --continue"
worktrees_dir = ""       # vazio = <pai-do-repo>/<repo>-wt/<branch>
copy_files = [".env"]    # copiados do repo principal para cada nova worktree
sidebar_width = 30
```

### Idioma

A interface vem em inglês por padrão. Para usar em português:

- coloque `lang = "pt-BR"` na config, ou
- rode com `TREEX_LANG=pt-BR treex`. A variável de ambiente tem prioridade sobre a config.

A barra de status do tmux pega o idioma quando a sessão é criada.

## Como funciona

- **Servidor tmux próprio:** o `treex` usa um socket só dele (`tmux -L treex`), então não interfere no seu tmux. Cada repositório tem uma sessão `treex-<repo>`.
- **Painéis por worktree:** cada worktree tem panes `claude` e `shell`, que ficam em janelas escondidas. Ao selecionar uma worktree, o pane dela é trocado de lugar (`swap-pane`) com o que está no painel direito. Nenhum processo é reiniciado, só muda de lugar.
- **Rótulos nos panes:** cada pane é marcado com as opções `@treex_kind`, `@treex_path` e `@treex_wt`. Por isso a TUI redescobre o estado ao ser reaberta.
- **Quando o claude encerra:** o pane fica com um shell no diretório da worktree. Rode `claude` de novo ali.

Para debug, `tmux -L treex attach` acessa a sessão diretamente. As variáveis de ambiente `TREEX_SOCKET` e `TREEX_CONFIG` permitem isolar testes.

## Desenvolvimento

```sh
cargo test     # unit + integração (git em repositório temporário e tmux num socket isolado)
cargo clippy --all-targets -- -D warnings
```

As traduções ficam em `src/i18n.rs`. O texto em inglês é a chave, e um teste falha se algum `tr!("…")` não tiver a versão pt-BR.

## Licença

[MIT](LICENSE)
