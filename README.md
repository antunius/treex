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
┌ worktrees ───────────────────┬ feat-x · claude ────────────────────────┐
│ repo  3 wt  ◆ 1              │                                         │
│ + new worktree  n            │   claude running in ../repo-wt/feat-x   │
│ ◆ main                       │                                         │
│   finished · 2min 1M         │                                         │
│▌◐ feat-x ◀                   │                                         │
│   working 3M ↑2 $            │                                         │
│ ○ fix-bug                    │                                         │
│                              │                                         │
│enter claude  m menu  n new   │                                         │
└──────────────────────────────┴─────────────────────────────────────────┘
 🦖 treex                   feat-x · claude  ·  C-q list · C-t claude⇄shell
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

The **`+ new worktree`** item sits at the top of the list. Press Enter on it or click it to create a worktree: you type the branch name, then the base, which defaults to `main`.

**Enter** goes straight to the worktree's claude, starting it if needed. With the mouse, the first click selects and the second one enters. Moving through the list never starts a claude: the right pane only follows worktrees that already have one.

Press **`m`** (or right-click) to open the **action menu**:

| key | action |
|---|---|
| `c` | enter claude |
| `s` | open the shell |
| `o` | open in the IDE (default: IntelliJ) |
| `p` | pull (`--ff-only`, from the upstream or `origin <branch>`), runs in the background |
| `f` | fetch from origin, also in the background |
| `y` | copy the worktree path |
| `F` | open in Finder |
| `R` | restart claude from scratch; the shell is left alone |
| `d` | delete the worktree (not offered for the main one); lists what would be lost first |

Inside the menu, use ↑/↓ and Enter, press the item's letter, or click. Esc or a click outside closes it. The menu letters also work straight from the list.

Other keys in the list:

| key | action |
|---|---|
| `↑/↓` `j/k`, mouse wheel | select; the right pane follows if that worktree is already open |
| `Enter` | enter claude |
| `m` `Space`, right click | action menu |
| `.` | jump to the claude waiting the longest |
| `/` | filter by name (Enter keeps the filter, Esc clears it) |
| `?` | keys and legend |
| `Tab` `→` | jump into the last used terminal, claude or shell |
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
| `Ctrl-]` | jump to the claude waiting the longest; repeat for the next one |

When a claude you are not looking at starts waiting, the terminal bell rings once and the status bar names it. Rows never change order.

The mouse works too: clicking a side moves the focus there.

List legend:
- `◆` your turn: claude needs permission, asks you something, hit an error or finished, with how long ago and a line of what it said or wants to run. The header counts these.
- `◐` working.
- `●` open: just started, interrupted, or a custom `claude_cmd`.
- `×` exited / `○` not started.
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
show_last_text = true    # the line of what claude said or asked; false hides it
bell = true              # ring when a claude starts waiting
jump_key = "C-]"         # tmux key name, e.g. "M-n"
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
- **Agent state:** when `claude_cmd` runs `claude` directly, `treex` adds `--settings` with hooks that call `treex --hook`, which writes the state to options of that tmux pane (`@treex_state`, `@treex_since`, `@treex_note`). Nothing leaves tmux or is saved to disk. Your own hooks still run. Other commands, or a `claude_cmd` that already has `--settings`, are left untouched and show as open.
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
