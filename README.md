```
               __
              / _)   treex
     _.----._/ /     short arms, parallel worktrees.
    /         /      let the AI do the heavy lifting.
 __/ (  | (  |
/__.-'|_|--|_|
```

# treex

**English** · [Português](README.pt-BR.md)

> **Short arms, parallel worktrees.** Let AI agents do the heavy lifting inside tmux.

A T-Rex has short arms and can't type much, so it puts several agents to work for it. The name joins **tree** (git worktrees) and **x** (parallel execution, with tmux doing the multiplexing).

`treex` shows the repository's worktrees in a list on the left and a real terminal on the right. Each worktree has its own `claude`, and they all keep running in the background while you switch between them.

```
┌ worktrees ─────────────┬ feat-x · claude ──────────────────────────────┐
│ repo  3 wt 1! 1⠹       │                                               │
│ + new worktree         │   claude running in ../repo-wt/feat-x         │
│   n · enter            │                                               │
│ ● main                 │                                               │
│   clean main           │                                               │
│▌⠹ feat-x ◀          1m │                                               │
│   3M main↑2↓1 ⇡2 $     │                                               │
│ ! fix-bug           2m │                                               │
│   clean main↓4         │                                               │
│ ────────────────────── │                                               │
│ 2 ahead of main        │                                               │
│ claude: working for 1m │                                               │
│ enter menu  tab enter  │                                               │
└────────────────────────┴───────────────────────────────────────────────┘
 🦖 treex treex-repo     feat-x · claude · Tab enters · C-q list · C-t claude⇄shell
```

## Install

Requires macOS or Linux, [tmux](https://github.com/tmux/tmux) 3.2+, Rust 1.85+ and [Claude Code](https://claude.com/claude-code) (`claude`) on the PATH.

```sh
brew install tmux
cargo install --git https://github.com/antunius/treex
# or, from a clone:
cargo install --path .
```

For an even shorter command, add an alias: `alias tx=treex`.

## Usage

Inside any git repository, run `treex` (or `treex --repo <path>`).

On the first run `treex` asks for the interface language (English or Português). To change it later, run `treex --setup` or edit `language` in the config.

### In the list (left)

At the top of the list is the **`+ new worktree`** item: Enter or a click on it creates a new worktree (branch name, then the base, which defaults to `main`).

**Enter or a click** on a worktree opens the **action menu**:

| key | action |
|---|---|
| `c` | go to claude |
| `s` | open the shell |
| `o` | open in the IDE (default: IntelliJ) |
| `p` | pull (`--ff-only`; uses the upstream or `origin <branch>`), runs in the background |
| `f` | fetch from origin, also in the background |
| `R` | restart claude from scratch, leaving the shell alone |
| `y` | copy the worktree's path |
| `F` | open in Finder |
| `d` | delete the worktree (not shown for the main one) |

In the menu: ↑/↓ and Enter, the item's letter, or a click. Esc or a click outside closes it. The menu letters also work straight from the list.

Other list keys:

| key | action |
|---|---|
| `↑/↓` `j/k`, mouse wheel | select; the right pane switches to that worktree |
| `Tab` `→` | go straight into the worktree's terminal |
| `t` | toggle claude ⇄ shell in the right pane |
| `w` | jump to the next worktree that needs you (waiting first, then done and not yet seen) |
| `n` | new worktree |
| `r` | refresh the git status |
| `q` | quit (detach); everything keeps running, and `treex` comes back to the same spot |
| `Q` | end the whole session, killing every claude |

### In the terminal (right)

| key | action |
|---|---|
| `Ctrl-q` | back to the list |
| `Ctrl-t` | toggle between claude and shell |

The mouse works: clicking a side moves the focus there.

List legend:
- `⠹` (spinning, yellow): claude is working.
- `!` (red): claude is waiting for you (a tool approval or a question).
- `●` bright green: done and you haven't seen it yet; dim green: done/idle, already seen.
- `●` dim blue: claude running without status (started before the hooks; `R` restarts it with them).
- `○`: no claude, or claude has exited.
- `1m`, `23s`: how long claude has been in its current state.
- `◀`: the worktree shown in the right pane.
- `3M`: modified files.
- `main↑2↓1`: commits ahead / behind the base the worktree came from (the base chosen at creation; otherwise the default branch).
- `⇡2 ⇣1`: commits ahead / behind the upstream.
- `$`: the worktree has a shell open.

The header counts how many are waiting (`1!`), done but unseen (`1●`) and working (`1⠹`). Below the list, the selected worktree is spelled out.

## Config: `~/.config/treex/config.toml`

```toml
language = "en"          # en | pt (interface language)
ide = "intellij"         # intellij | vscode | cursor | "zed {path}"
claude_cmd = "claude"    # e.g. "claude --continue"
claude_hooks = true      # status hooks in claude (via --settings)
worktrees_dir = ""       # empty = <repo-parent>/<repo>-wt/<branch>
copy_files = [".env"]    # copied from the main repo into each new worktree
sidebar_width = 30
```

## How it works

- **Its own tmux server:** `treex` uses a socket of its own (`tmux -L treex`), so it doesn't touch your tmux. Each repository gets a `treex-<repo>` session.
- **Panes per worktree:** each worktree has `claude` and `shell` panes that live in hidden windows. Selecting a worktree swaps its pane (`swap-pane`) with the one in the right pane. No process is restarted; it only moves.
- **Labels on the panes:** each pane is tagged with the `@treex_kind`, `@treex_path` and `@treex_wt` options. That's how the TUI rediscovers its state when reopened.
- **Claude status:** `treex` starts claude with `--settings ~/.config/treex/claude-hooks.json`, which adds hooks (`UserPromptSubmit`, `Notification`, `Stop`…) running `treex --hook <state>`. The hook writes `@treex_state` on its own pane and the list reads it from there. Your hooks in `~/.claude` still apply.
- **Each worktree's base:** when a new branch is created, its base is stored in `git config branch.<branch>.treexBase` and used for `↑↓`.
- **When claude exits:** the pane keeps a shell in the worktree's directory. Run `claude` there again.

For debugging, `tmux -L treex attach` opens the session directly. The `TREEX_SOCKET` and `TREEX_CONFIG` environment variables let you isolate tests.

## Development

```sh
cargo test     # unit + integration (git in a temporary repo and tmux on an isolated socket)
cargo clippy --all-targets -- -D warnings
```
