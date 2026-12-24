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
│ repo  3 wt 1! 1⠹             │                                         │
│ + new worktree  n            │   claude running in ../repo-wt/feat-x   │
│ ! main                    2m │                                         │
│   needs permission 1M        │                                         │
│   Bash: npm run migrate      │                                         │
│▌⠹ feat-x ◀               40s │                                         │
│   3M main↑2 $                │                                         │
│ ○ fix-bug                    │                                         │
│                              │                                         │
│enter claude  m menu  n new   │                                         │
└──────────────────────────────┴─────────────────────────────────────────┘
 🦖 treex  main needs permission · C-] goes                     C-q list
```

## Install

Requirements: [tmux](https://github.com/tmux/tmux) 3.2+, git, and [Claude Code](https://claude.com/claude-code) (`claude`) on your PATH.

| platform | binary | tmux |
|---|---|---|
| macOS (Apple Silicon and Intel) | yes | `brew install tmux` |
| Linux (x86_64 and arm64, any distro) | yes, static | `sudo apt install tmux`, or your distro's package manager |
| Windows 10/11 | through [WSL](https://learn.microsoft.com/windows/wsl/install), using the Linux binary | inside WSL: `sudo apt install tmux` |

There is no native Windows version, because tmux doesn't run there. In WSL, install git and `claude` inside it too.

Install the latest [release](https://github.com/antunius/treex/releases) into `~/.local/bin`:

```sh
curl -fsSL https://raw.githubusercontent.com/antunius/treex/main/install.sh | sh
```

Or build it with Rust 1.85+:

```sh
cargo install --git https://github.com/antunius/treex
# or, from a clone:
cargo install --path .
```

For an even shorter command, add an alias: `alias tx=treex`.

### Updates

Every time it opens, `treex` looks for a newer [release](https://github.com/antunius/treex/releases). If there is one, it downloads it, verifies the checksum, replaces its own binary and opens in the new version. Running claudes and shells are not touched; only the list restarts. Offline, or if GitHub takes more than 2 seconds to answer, it just opens.

To skip it once, run `treex --no-update`. To turn it off, set `auto_update = false` in the [config](#config-configtreexconfigtoml). Builds inside `target/` never update themselves.

## Usage

Run `treex` inside any git repository (or `treex --repo <path>`).

On the first run, `treex` asks which language you want (English or Português). Run `treex --setup` to choose again.

### In the list (left)

The **`+ new worktree`** item sits at the top of the list. Press Enter on it or click it to create a worktree: you type the branch name, then pick the base from the list of local and remote branches (`main` comes first). Use ↑/↓ and Enter or click; typing filters the list, and a tag or commit works too.

**Enter** goes straight to the worktree's claude, starting it if needed. With the mouse, the first click selects and the second one enters. Moving through the list never starts a claude: the right pane only follows worktrees that already have one open.

Press **`m`** (or right-click) to open the **action menu**:

| key | action |
|---|---|
| `c` | enter claude (on an agent row: that agent) |
| `s` | open the shell |
| `a` | start another claude agent in this worktree, running in parallel |
| `e` | rename the agent; an empty name brings the default back |
| `x` | close the agent (asks first while it is still running) |
| `o` | open in the IDE (default: IntelliJ) |
| `p` | pull (`--ff-only`, from the upstream or `origin <branch>`), runs in the background |
| `f` | fetch from origin, also in the background |
| `R` | restart the agent from scratch; the shell and the other agents are left alone |
| `y` | copy the worktree path (see [Platform notes](#platform-notes)) |
| `F` | open in the file manager (Finder, Explorer in WSL, or `xdg-open`) |
| `d` | delete the worktree (not offered for the main one); lists what would be lost first |

Inside the menu, use ↑/↓ and Enter, press the item's letter, or click. Esc or a click outside closes it. The menu letters also work straight from the list.

Other keys in the list:

| key | action |
|---|---|
| `↑/↓` `j/k`, mouse wheel | select; the right pane follows if that worktree is already open |
| `Enter` | enter claude |
| `m` `Space`, right click | action menu |
| `Tab` `→` | jump into the last used terminal, claude or shell |
| `t` | toggle claude ⇄ shell in the right pane |
| `w` | jump to the next agent that needs you (blocked first, then done and not yet seen; longest wait first) |
| `/` | filter by name (Enter keeps the filter, Esc clears it) |
| `?` | keys and legend |
| `n` | new worktree |
| `r` | refresh git status |
| `q` | detach: everything keeps running, and `treex` brings you back to the same spot |
| `Q` | end the whole session, killing every claude |

### In the terminal (right)

| key | action |
|---|---|
| `Ctrl-q` | back to the list |
| `Ctrl-t` | toggle between claude and shell |
| `Ctrl-]` | go to the next agent that needs you, same order as `w`; repeat to visit them all |

When an agent out of sight starts to need you, the terminal bell rings once and the status bar names it. Rows never change order.

The mouse works too: clicking a side moves the focus there.

Each worktree has a small Claude that acts out its state:
- running (orange): working.
- jumping (red), with `?`: asks you something; with `!`: needs permission or hit an error.
- standing (green), with `●`: done and you haven't looked yet.
- asleep (dim), with a `z`: done or idle, already seen.
- standing (dim blue): running without status (started before the hooks).
- `○`: no claude, or claude stopped.

With `mascot = false`, or a list narrower than 26 columns, worktrees show the small icons below instead. Agent rows always use them.

List legend:
- `⠹` (spinning, yellow): claude is working.
- `!` (red): claude is blocked: it needs permission, asks you something or hit an error.
- Under an agent that needs you: a line of what it said or wants to run.
- `●` bright green: done and you haven't looked yet; dim green: done or idle, already seen.
- `●` dim blue: claude running without status (started before the hooks; `R` restarts it with them).
- `○`: no claude, or claude stopped.
- `1m`, `23s`: how long claude has been in its current state.
- A worktree row shows its agent that most needs you; each agent row shows its own state.
- `2/3 agents`: the worktree runs several agents, 2 of them still running.
- `◀`: the worktree currently in the right pane.
- `3M`: modified files.
- `main↑2↓1`: commits ahead of / behind the base the worktree was created from (the default branch when none was recorded).
- `⇡2 ⇣1`: commits ahead of / behind the upstream.
- `$`: the worktree has a shell open.

The header counts the agents waiting (`1!`), done but unseen (`1●`) and working (`1⠹`). Below the list, the selected worktree's status is spelled out.

### Parallel agents

A worktree can run more than one `claude` at a time. Press `a` on it, or pick **New agent** in its menu, and treex starts another agent in the same folder and shows it on the right. Agents are numbered: the first one is `claude`, the next ones `claude 2`, `claude 3`, and so on. Numbers are not reused while a higher one is alive.

Once a worktree has two or more agents, each one gets a row of its own under the worktree:

```
● main ◀
  3/3 agents
  ├ ● 1 ✳ Refactor login
  ├ ● 2 ✳ Write the tests
  └ ○ 3 exited ◀
```

The row shows whether the agent is running and the title claude gave its terminal, which is usually what it is working on. Press `e` to give an agent a name of your own, shown instead of that title and in the menu, prompts, alerts and status bar. The name survives detaching and restarting the agent, and goes away when you close it. Select a row to put that agent on the right. `c`, `R`, `e` and `x` act on the selected agent, or, from the worktree row, on the agent you last looked at. Agents all share the worktree's files, so give them tasks that don't edit the same code.

## Config: `~/.config/treex/config.toml`

```toml
lang = "en"              # en | pt-BR
ide = "intellij"         # intellij | vscode | cursor | "zed {path}"
claude_cmd = "claude"    # e.g. "claude --continue"
claude_hooks = true      # status hooks in claude (via --settings)
worktrees_dir = ""       # empty = <repo-parent>/<repo>-wt/<branch>
copy_files = [".env"]    # copied from the main repo into each new worktree
sidebar_width = 30
mascot = true            # animated Claude on each worktree; false = small icons
show_last_text = true    # the line of what claude said or asked; false hides it
bell = true              # ring when an agent starts to need you
jump_key = "C-]"         # tmux key name, e.g. "M-n"
auto_update = true       # install new releases when treex opens
```

### Language

The UI is in English by default. To switch it to Brazilian Portuguese, either:

- run `treex --setup` and pick Português,
- set `lang = "pt-BR"` in the config, or
- run it with `TREEX_LANG=pt-BR treex`. The env var wins over the config.

The tmux status bar picks the language up when the session starts.

### Platform notes

- **Clipboard:** `y` uses `pbcopy` on macOS, `clip.exe` in WSL, and `wl-copy`, `xclip` or `xsel` on Linux. Without any of them, for example over SSH, tmux asks your terminal to copy (OSC 52), which the terminal has to support.
- **IntelliJ on Linux and WSL:** `treex` looks for `idea` (the JetBrains Toolbox script), the snap commands and `idea.sh` on your PATH. For anything else, set `ide` to your own command.

## How it works

- **Its own tmux server:** `treex` uses a dedicated socket (`tmux -L treex`), so it never touches your own tmux. Each repository gets a `treex-<repo>` session.
- **Panes per worktree:** each worktree has `claude` panes (one per agent) and a `shell` pane, all living in hidden windows. Selecting a worktree swaps its pane into the right slot (`swap-pane`). No process restarts; it only moves.
- **Pane tags:** every pane is tagged with the `@treex_kind`, `@treex_path` and `@treex_wt` options, plus `@treex_agent` for agents 2 and up and `@treex_name` for renamed ones, which is how the TUI rediscovers its state when reopened.
- **Claude status:** `treex` starts claude with `--settings ~/.config/treex/claude-hooks.json`. That file adds hooks (`UserPromptSubmit`, `PermissionRequest`, `Stop`…) that run `treex --hook <state>`, which tags the claude's own pane with `@treex_state`, `@treex_state_at` and `@treex_note`. Nothing leaves tmux or is saved to disk. Your hooks in `~/.claude` keep working.
- **Each worktree's base:** when a worktree creates its branch, the base is stored in `git config branch.<branch>.treexBase` and used for `↑↓`.
- **When claude exits:** the pane marks itself with `@treex_exited` and drops to a shell in the worktree directory. Run `claude` there again (it shows as running again), or press `R`.

For debugging, `tmux -L treex attach` opens the session directly. The `TREEX_SOCKET` and `TREEX_CONFIG` env vars let tests run in isolation.

## Development

```sh
cargo test     # unit + integration (git in a temp repo, tmux on an isolated socket)
cargo clippy --all-targets -- -D warnings
scripts/dist.sh   # on a Mac: release archives of every platform, in dist/ (needs cargo-about)
```

To release, set the version in `Cargo.toml` and push a matching tag (`v0.2.0`). GitHub Actions runs the tests on macOS and Linux, builds the binaries and publishes them.

Translations live in `src/i18n.rs`. The English text is the key, and a test fails if any `tr!("…")` string is missing its pt-BR entry.

## License

[MIT](LICENSE). The release archives include the licenses of the dependencies in `THIRD-PARTY-LICENSES`.
