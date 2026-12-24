//! The two-pane layout: TUI on the left, a "slot" on the right that shows one
//! worktree pane at a time. Worktree panes live in hidden background windows and
//! are swapped into the slot, so their processes keep running while not shown.

use crate::tmux::{Kind, Pane, Tmux};
use crate::tr;
use crate::util::{clean_name, truncate_middle};
use anyhow::{Context, Result};
use std::path::Path;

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
            // When claude exits, mark the pane (so the list can tell it stopped) and keep a
            // login shell in it instead of closing it.
            Kind::Claude(_) => Some(format!(
                "{}; tmux set-option -p -t \"$TMUX_PANE\" @treex_exited 1 2>/dev/null; exec \"${{SHELL:-/bin/sh}}\" -l",
                self.claude_cmd
            )),
            _ => None,
        }
    }

    /// The claude agents of a worktree, by number.
    pub fn agents(&self, path: &Path) -> Result<Vec<Pane>> {
        let mut v: Vec<Pane> = self
            .panes()?
            .into_iter()
            .filter(|p| p.wt_path.as_deref() == Some(path) && matches!(p.kind, Some(Kind::Claude(_))))
            .collect();
        v.sort_by_key(|p| p.kind.and_then(Kind::agent));
        Ok(v)
    }

    /// The number a new agent in `path` would get: one past the highest in use.
    pub fn next_agent(&self, path: &Path) -> Result<Kind> {
        let max = self.agents(path)?.iter().filter_map(|p| p.kind?.agent()).max().unwrap_or(0);
        Ok(Kind::Claude(max + 1))
    }

    /// Start one more claude agent in `path`, in the background. Returns its kind.
    pub fn new_agent(&self, path: &Path, name: &str) -> Result<Kind> {
        let kind = self.next_agent(path)?;
        self.ensure_pane(path, name, kind)?;
        Ok(kind)
    }

    /// Name an agent; an empty `label` brings the default one back. The name lives on the
    /// pane, so it survives a restart of claude and goes away with the agent.
    pub fn rename(&self, path: &Path, kind: Kind, label: &str) -> Result<()> {
        let pane = self.find_pane(path, kind)?.with_context(|| tr!("pane not found"))?;
        let label = clean_name(label);
        if label.is_empty() {
            self.tmux.unset_pane_option(&pane.id, "@treex_name")?;
        } else {
            self.tmux.set_pane_option(&pane.id, "@treex_name", &label)?;
        }
        if self.slot()?.is_some_and(|s| s.id == pane.id) {
            self.publish_current(&pane.id);
        }
        Ok(())
    }

    /// Tell the status bar what the slot shows.
    fn publish_current(&self, pane: &str) {
        if let Ok(p) = self.tmux.pane_info(pane) {
            // tmux expands `#` in the status bar
            let text = format!("{} · {}", truncate_middle(&p.wt_name, 24), truncate_middle(&p.label(), 24)).replace('#', "##");
            let _ = self.tmux.set_session_option(&self.session, "@treex_current", &text);
        }
    }

    /// Kill one pane of a worktree (e.g. an agent).
    pub fn close(&self, path: &Path, kind: Kind) -> Result<()> {
        if let Some(p) = self.find_pane(path, kind)? {
            self.tmux.kill_pane(&p.id)?;
        }
        Ok(())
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
        // agent 1 carries no tag, so sessions from before agents existed keep working
        if let Some(n) = kind.agent().filter(|n| *n > 1) {
            self.tmux.set_pane_option(&id, "@treex_agent", &n.to_string())?;
        }
        Ok(id)
    }

    /// Restart the process of (worktree, kind) from scratch. Keeps the pane (and its
    /// place: slot or background) when it exists, otherwise starts a new one.
    pub fn restart(&self, path: &Path, name: &str, kind: Kind) -> Result<String> {
        match self.find_pane(path, kind)? {
            Some(p) => {
                self.tmux.respawn_pane(&p.id, path, self.command_for(kind).as_deref())?;
                let _ = self.tmux.unset_pane_option(&p.id, "@treex_exited");
                // the old hook state belongs to the process that was killed
                let _ = self.tmux.unset_pane_option(&p.id, "@treex_state");
                let _ = self.tmux.unset_pane_option(&p.id, "@treex_state_at");
                let _ = self.tmux.unset_pane_option(&p.id, "@treex_note");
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
        self.publish_current(&id);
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

    /// Publish the agents that need the user, in the order to visit them. Only the TUI knows
    /// which finished ones were already seen; the global jump key runs in another process.
    pub fn set_queue(&self, pane_ids: &[&str]) -> Result<()> {
        self.tmux.set_session_option(&self.session, "@treex_queue", &pane_ids.join(" "))
    }

    /// Show the next agent of the queue: the first one, or the one after the agent in the slot,
    /// so repeating the key visits them all. False when nobody else needs the user.
    pub fn jump_next(&self) -> Result<bool> {
        let queue = self.tmux.run(&["show-options", "-qv", "-t", &self.session, "@treex_queue"])?;
        let panes = self.panes()?;
        let queue: Vec<&Pane> =
            queue.split_whitespace().filter_map(|id| panes.iter().find(|p| p.id == id)).collect();
        let slot = self.slot()?.map(|s| s.id);
        let here = queue.iter().position(|p| Some(&p.id) == slot.as_ref());
        if queue.is_empty() || (here.is_some() && queue.len() == 1) {
            return Ok(false);
        }
        let next = queue[here.map_or(0, |i| (i + 1) % queue.len())];
        let (Some(path), Some(kind)) = (&next.wt_path, next.kind) else { return Ok(false) };
        self.show(path, &next.wt_name, kind)?;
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
