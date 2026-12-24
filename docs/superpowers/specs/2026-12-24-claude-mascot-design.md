# Animated Claude mascot per worktree

**Why:** see at a glance which Claude needs you, without entering each one.

**Approaches considered**
- Small mascot on every worktree row (picked): all states visible at once; costs 5 columns of the name.
- One large mascot at the bottom: more detail, but only covers the selected worktree and takes list space.

**Design**
- Working: runs, Claude orange. Blocked: jumps, red, blinking `?` (question) or `!` (permission, error).
- Done, not seen: stands, green, `●`. Done and seen, or idle: asleep, dim, slow `z`.
- Running without hooks: stands, dim blue. No claude or exited: `○`.
- State comes from the existing Claude Code hooks (`src/hooks.rs`), not from reading the screen.
- Red, not the yellow first proposed, because the rest of the list already uses red for "needs you".
- No "running"/"idle" labels: the line under the list already spells out the selected one.
- `mascot = false`, or a list under 26 columns, falls back to the one-column icons. Agent rows keep them.

**Non-goals:** notifications, sounds, a large mascot.
