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

🇧🇷 [Leia em português](README.pt-BR.md)

A T-Rex's arms are too short to type much, so it puts several agents to work instead. The name comes from **tree** (git worktrees) plus **x** (parallel execution, with tmux multiplexing it all).

`treex` lists the worktrees of a repository on the left and shows a real terminal on the right. Every worktree gets its own `claude`, and all of them keep running in the background while you switch between them.

```
┌ worktrees ─────────────┬ feat-x · claude ──────────────────────────────┐
│ repo  3 wt             │                                               │
│ + new worktree         │   claude running in ../repo-wt/feat-x         │
│   n · enter            │                                               │
│ ● main                 │                                               │
│   clean main           │                                               │
│▌● feat-x ◀             │                                               │
│   3M ↑2 $              │                                               │
│ ○ fix-bug              │                                               │
│   clean                │                                               │
│ enter menu  tab focus  │                                               │
└────────────────────────┴───────────────────────────────────────────────┘
 🦖 treex treex-repo     feat-x · claude · Tab focus · C-q list · C-t claude⇄shell
```

## Install

Requirements: macOS or Linux, [tmux](https://github.com/tmux/tmux) 3.2+, Rust 1.85+, and [Claude Code](https://claude.com/claude-code) (`claude`) on your PATH.

```sh
brew install tmux
cargo install --git https://github.com/antunius/treex
# or, from a clone:
cargo install --path .
```

For an even shorter command, add an alias: `alias tx=treex`.

## Usage

Run `treex` inside any git repository (or `treex --repo <path>`).

### In the list (left)

The **`+ new worktree`** item sits at the top of the list. Press Enter on it or click it to create a worktree: you type the branch name, then pick the base from the list of local and remote branches (`main` comes first). Use ↑/↓ and Enter or click; typing filters the list, and a tag or commit works too.

Press **Enter or click** a worktree to open its **action menu**:

| key | action |
|---|---|
| `c` | enter claude |
| `s` | open the shell |
| `o` | open in the IDE (default: IntelliJ) |
| `p` | pull (`--ff-only`, from the upstream or `origin <branch>`), runs in the background |
| `f` | fetch from origin, also in the background |
| `R` | restart claude from scratch; the shell is left alone |
| `y` | copy the worktree path |
| `F` | open in Finder |
| `d` | delete the worktree (not offered for the main one) |

Inside the menu, use ↑/↓ and Enter, press the item's letter, or click. Esc or a click outside closes it. The menu letters also work straight from the list.

Other keys in the list:

| key | action |
|---|---|
| `↑/↓` `j/k`, mouse wheel | select; the right pane switches to that worktree |
| `Tab` `→` | jump straight into the worktree's terminal |
| `t` | toggle claude ⇄ shell in the right pane |
| `n` | new worktree |
| `r` | refresh git status |
| `q` | detach: everything keeps running, and `treex` brings you back to the same spot |
| `Q` | end the whole session, killing every claude |

### In the terminal (right)

| key | action |
|---|---|
| `Ctrl-q` | back to the list |
| `Ctrl-t` | toggle between claude and shell |

The mouse works too: clicking a side moves the focus there.

List legend:
- `●` / `○`: claude running / stopped.
- `◀`: the worktree currently in the right pane.
- `3M`: modified files.
- `↑2 ↓1`: commits ahead of / behind the upstream.
- `$`: the worktree has a shell open.

## Config: `~/.config/treex/config.toml`

```toml
lang = "en"              # en | pt-BR
ide = "intellij"         # intellij | vscode | cursor | "zed {path}"
claude_cmd = "claude"    # e.g. "claude --continue"
worktrees_dir = ""       # empty = <repo-parent>/<repo>-wt/<branch>
copy_files = [".env"]    # copied from the main repo into each new worktree
sidebar_width = 30
```

### Language

The UI is in English by default. To switch it to Brazilian Portuguese, either:

- set `lang = "pt-BR"` in the config, or
- run it with `TREEX_LANG=pt-BR treex`. The env var wins over the config.

The tmux status bar picks the language up when the session starts.

## How it works

- **Its own tmux server:** `treex` uses a dedicated socket (`tmux -L treex`), so it never touches your own tmux. Each repository gets a `treex-<repo>` session.
- **Panes per worktree:** each worktree has `claude` and `shell` panes that live in hidden windows. Selecting a worktree swaps its pane into the right slot (`swap-pane`). No process restarts; it only moves.
- **Pane tags:** every pane is tagged with the `@treex_kind`, `@treex_path` and `@treex_wt` options, which is how the TUI rediscovers its state when reopened.
- **When claude exits:** the pane drops to a shell in the worktree directory. Run `claude` there again.

For debugging, `tmux -L treex attach` opens the session directly. The `TREEX_SOCKET` and `TREEX_CONFIG` env vars let tests run in isolation.

## Development

```sh
cargo test     # unit + integration (git in a temp repo, tmux on an isolated socket)
cargo clippy --all-targets -- -D warnings
```

Translations live in `src/i18n.rs`. The English text is the key, and a test fails if any `tr!("…")` string is missing its pt-BR entry.

## License

[MIT](LICENSE)
