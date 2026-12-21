//! The two-pane layout: TUI on the left, a "slot" on the right that shows one
//! worktree pane at a time. Worktree panes live in hidden background windows and
//! are swapped into the slot, so their processes keep running while not shown.

use crate::agent::{self, STATE_OPT};
use crate::tmux::{Kind, Pane, Tmux};
use crate::tr;
use crate::util::{shell_quote, truncate_middle};
use anyhow::{Context, Result};
use std::path::Path;
use std::sync::OnceLock;

/// Add the state hooks when `cmd` runs claude directly. Any other command is left as is.
fn with_hooks(cmd: &str, hooks: impl FnOnce(&str) -> String) -> String {
    let cmd = cmd.trim();
    let (prog, rest) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
    if prog.rsplit('/').next() != Some("claude") || rest.contains("--settings") {
        return cmd.to_string();
    }
    format!("{prog} --settings {} {rest}", shell_quote(&hooks(prog))).trim_end().to_string()
}

/// Hooks calling this very binary, tuned to the version of the `claude` in `prog`.
fn claude_hooks(prog: &str) -> String {
    let exe = std::env::current_exe().map_or("treex".into(), |p| p.to_string_lossy().to_string());
    // Asked once per run: it costs a process start.
    static INTERRUPT: OnceLock<bool> = OnceLock::new();
    let interrupt = *INTERRUPT.get_or_init(|| {
        let out = std::process::Command::new(prog).arg("--version").output();
        out.is_ok_and(|o| agent::supports_interrupt(&String::from_utf8_lossy(&o.stdout)))
    });
    // `|| true`: if the binary moves, claude must not report hook errors.
    let command = format!("{} --hook 2>/dev/null || true", shell_quote(&exe));
    agent::hooks_json(&command, interrupt)
}

#[derive(Debug, Clone)]
pub struct Workspace {
    pub tmux: Tmux,
    pub session: String,
    pub tui_pane: String,
    pub sidebar_width: u16,
    pub claude_cmd: String,
}

impl Workspace {
    /// Rebuild a Workspace from any pane of a treex session (used by `--toggle-shell`).
    pub fn from_pane(tmux: Tmux, pane: &str, sidebar_width: u16, claude_cmd: String) -> Result<Self> {
        let session = tmux.session_of(pane)?;
        let tui_pane = tmux
            .list_panes(&session)?
            .into_iter()
            .find(|p| p.kind == Some(Kind::Tui))
            .map(|p| p.id)
            .with_context(|| tr!("list (tui) pane not found in the session"))?;
        Ok(Self { tmux, session, tui_pane, sidebar_width, claude_cmd })
    }

    /// The pane currently in the right-hand slot, if any.
    pub fn slot(&self) -> Result<Option<Pane>> {
        Ok(self
            .tmux
            .window_panes(&self.tui_pane)?
            .into_iter()
            .find(|p| p.id != self.tui_pane))
    }

    pub fn panes(&self) -> Result<Vec<Pane>> {
        self.tmux.list_panes(&self.session)
    }

    pub fn find_pane(&self, path: &Path, kind: Kind) -> Result<Option<Pane>> {
        Ok(self
            .panes()?
            .into_iter()
            .find(|p| p.kind == Some(kind) && p.wt_path.as_deref() == Some(path)))
    }

    fn command_for(&self, kind: Kind) -> Option<String> {
        match kind {
            // When claude exits, keep a login shell in the pane instead of closing it.
            Kind::Claude => Some(format!(
                "{}; {}; exec \"${{SHELL:-/bin/zsh}}\" -l",
                with_hooks(&self.claude_cmd, claude_hooks),
                format_args!("tmux set-option -p -t \"$TMUX_PANE\" {STATE_OPT} exited")
            )),
            _ => None,
        }
    }

    /// Return the pane for (worktree, kind), starting it in the background if needed.
    pub fn ensure_pane(&self, path: &Path, name: &str, kind: Kind) -> Result<String> {
        if let Some(p) = self.find_pane(path, kind)? {
            return Ok(p.id);
        }
        let cmd = self.command_for(kind);
        let id = self.tmux.new_background_pane(&self.session, path, cmd.as_deref())?;
        self.tmux.set_pane_option(&id, "@treex_kind", kind.as_str())?;
        self.tmux.set_pane_option(&id, "@treex_path", &path.to_string_lossy())?;
        self.tmux.set_pane_option(&id, "@treex_wt", name)?;
        Ok(id)
    }

    /// Restart the process of (worktree, kind) from scratch. Keeps the pane (and its
    /// place: slot or background) when it exists, otherwise starts a new one.
    pub fn restart(&self, path: &Path, name: &str, kind: Kind) -> Result<String> {
        match self.find_pane(path, kind)? {
            Some(p) => {
                self.tmux.set_pane_option(&p.id, STATE_OPT, "")?;
                self.tmux.respawn_pane(&p.id, path, self.command_for(kind).as_deref())?;
                Ok(p.id)
            }
            None => self.ensure_pane(path, name, kind),
        }
    }

    /// Put the (worktree, kind) pane in the slot.
    pub fn show(&self, path: &Path, name: &str, kind: Kind) -> Result<()> {
        let id = self.ensure_pane(path, name, kind)?;
        match self.slot()? {
            Some(s) if s.id == id => {}
            Some(s) => self.tmux.swap_panes(&id, &s.id)?,
            None => self.tmux.join_right(&id, &self.tui_pane)?,
        }
        self.fit_sidebar();
        let _ = self
            .tmux
            .set_session_option(&self.session, "@treex_current", &format!("{} · {}", truncate_middle(name, 26), kind.as_str()));
        Ok(())
    }

    /// Give the list its configured width (never more than half the window), when split.
    pub fn fit_sidebar(&self) {
        if !matches!(self.slot(), Ok(Some(_))) {
            return;
        }
        let half = self.window_width().map_or(u16::MAX, |w| w / 2);
        let _ = self.tmux.resize_width(&self.tui_pane, self.sidebar_width.min(half).max(1));
    }

    pub fn window_width(&self) -> Option<u16> {
        self.tmux.window_width(&self.tui_pane).ok()
    }

    /// Go to the claude that has waited the longest. From one that is waiting, go to the next,
    /// so repeating the key visits them all. False when nobody else waits.
    pub fn jump_next(&self) -> Result<bool> {
        let mut waiting: Vec<Pane> =
            self.panes()?.into_iter().filter(|p| p.is_waiting() && p.wt_path.is_some()).collect();
        waiting.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
        let here = self.slot()?.filter(|s| s.active).and_then(|s| waiting.iter().position(|p| p.id == s.id));
        if here.is_some() && waiting.len() == 1 {
            return Ok(false);
        }
        let next = here.map_or(0, |i| (i + 1) % waiting.len());
        let Some(Pane { wt_path: Some(path), wt_name, .. }) = waiting.get(next) else { return Ok(false) };
        self.show(path, wt_name, Kind::Claude)?;
        self.focus_slot()?;
        Ok(true)
    }

    pub fn focus_slot(&self) -> Result<()> {
        if let Some(s) = self.slot()? {
            self.tmux.select_pane(&s.id)?;
        }
        Ok(())
    }

    /// Swap the slot between claude and shell of the worktree it shows.
    pub fn toggle_shell(&self) -> Result<()> {
        let Some(slot) = self.slot()? else { return Ok(()) };
        let (Some(kind), Some(path)) = (slot.kind, slot.wt_path.clone()) else { return Ok(()) };
        self.show(&path, &slot.wt_name, kind.other())?;
        self.focus_slot()
    }

    /// Kill every pane belonging to a worktree.
    pub fn kill_worktree(&self, path: &Path) -> Result<()> {
        for p in self.panes()? {
            if p.wt_path.as_deref() == Some(path) {
                let _ = self.tmux.kill_pane(&p.id);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_only_wrap_plain_claude() {
        let wrap = |cmd: &str| with_hooks(cmd, |_| "{\"hooks\":{}}".into());
        assert_eq!(wrap("claude --continue"), "claude --settings '{\"hooks\":{}}' --continue");
        assert_eq!(wrap("/opt/bin/claude"), "/opt/bin/claude --settings '{\"hooks\":{}}'");
        for cmd in ["codex", "claude --settings x.json", "FOO=1 claude"] {
            assert_eq!(wrap(cmd), cmd);
        }
    }
}
