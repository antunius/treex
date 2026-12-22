# Product

<!-- impeccable:product-schema 1 -->

## Platform

terminal

(A TUI inside tmux on macOS, Linux and Windows (through WSL). None of the standard values web, ios, android or adaptive applies.)

## Users
Developers who already use Claude Code. They know `claude`, but may not know git worktrees or tmux well. They typically keep 2 to 4 agents open at once in a repository.

## Product Purpose
treex runs one or more claude agents per git worktree and lets the user move between them. The list of worktrees is on the left and a real terminal is on the right. Every agent keeps running in the background.

## Positioning
Real, persistent claude terminals, one or more per worktree. Switching only moves a pane; no process restarts, and detaching keeps everything alive.

## Operating Context
- Runs on its own tmux server (`tmux -L treex`), one session per repository.
- Used alongside an IDE, which it can open per worktree.

## Capabilities and Constraints
- Creates, opens, pulls, fetches and deletes worktrees; toggles claude and shell; starts, restarts and closes agents.
- Shows who waits for the user, why (permission, question, error, finished), since when and a line of claude's text. A bell and the status bar announce it; `Ctrl-]` jumps there. List order never changes.
- Agent state comes from Claude Code hooks passed with `--settings`. The hooks can be turned off with `claude_hooks = false`.
- The list is 30 columns wide by default (`sidebar_width`).
- UI in English (default) and Brazilian Portuguese; every string needs both.
- Browsing the list never starts an agent.

## Brand Commitments
- Name: treex (tree + x). Tagline: "Short arms, parallel worktrees." T-Rex mascot, in the ASCII banner and the 🦖 in the status bar.

## Evidence on Hand
- README.md and README.pt-BR.md. No testimonials, usage numbers or screenshots exist; do not invent them.

## Product Principles
- The agent that needs the user matters more than git details.
- Don't assume tmux or worktree knowledge: say what a key does where it is used.
- Nothing starts, stops or gets deleted without an explicit action.

## Accessibility & Inclusion
- State is never shown by color alone. Colors follow the terminal's theme.
