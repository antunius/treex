use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::agent::Agent;
use crate::tr;

pub const SOCKET: &str = "treex";
pub const TMUX_CONF_TEMPLATE: &str = include_str!("../assets/tmux.conf");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Tui,
    Claude,
    Shell,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Tui => "tui",
            Kind::Claude => "claude",
            Kind::Shell => "shell",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "tui" => Some(Kind::Tui),
            "claude" => Some(Kind::Claude),
            "shell" => Some(Kind::Shell),
            _ => None,
        }
    }
    pub fn other(self) -> Kind {
        match self {
            Kind::Shell => Kind::Claude,
            _ => Kind::Shell,
        }
    }
}

const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "tcsh"];

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub id: String,
    pub window: String,
    pub kind: Option<Kind>,
    pub wt_path: Option<PathBuf>,
    pub wt_name: String,
    pub state: String,
    /// Foreground process of the pane.
    pub command: String,
    /// When the state began (unix seconds) and what claude said or asked.
    pub since: u64,
    pub note: String,
    /// Focused pane of its window.
    pub active: bool,
}

impl Pane {
    pub fn agent(&self) -> Agent {
        match Agent::parse(&self.state) {
            // The user may have started claude again by hand in the leftover shell.
            Agent::Exited if !SHELLS.contains(&self.command.trim_start_matches('-')) => Agent::Open,
            a => a,
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.kind == Some(Kind::Claude) && self.agent().is_waiting()
    }
}

const PANE_FMT: &str = "#{pane_id}\t#{window_id}\t#{@treex_kind}\t#{@treex_path}\t#{@treex_wt}\t#{@treex_state}\t#{pane_current_command}\t#{@treex_since}\t#{pane_active}\t#{@treex_note}";

pub fn parse_panes(text: &str) -> Vec<Pane> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let mut it = l.split('\t');
            let id = it.next().unwrap_or("").to_string();
            let window = it.next().unwrap_or("").to_string();
            let kind = it.next().and_then(Kind::parse);
            let wt_path = it.next().filter(|s| !s.is_empty()).map(PathBuf::from);
            let wt_name = it.next().unwrap_or("").to_string();
            let state = it.next().unwrap_or("").to_string();
            let command = it.next().unwrap_or("").to_string();
            let since = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let active = it.next() == Some("1");
            let note = it.next().unwrap_or("").to_string();
            Pane { id, window, kind, wt_path, wt_name, state, command, since, active, note }
        })
        .collect()
}

/// tmux session name for a repo: `treex-<repo>` (tmux disallows `.` and `:`).
pub fn session_name(repo_root: &Path) -> String {
    let repo = repo_root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".into());
    format!("treex-{}", crate::util::sanitize(&repo))
}

pub fn installed() -> bool {
    Command::new("tmux").arg("-V").output().map(|o| o.status.success()).unwrap_or(false)
}

/// Thin wrapper over the tmux CLI, always on a dedicated socket.
#[derive(Debug, Clone)]
pub struct Tmux {
    pub socket: String,
}

impl Default for Tmux {
    /// Socket `treex`, or `$TREEX_SOCKET` when set.
    fn default() -> Self {
        Self { socket: std::env::var("TREEX_SOCKET").unwrap_or_else(|_| SOCKET.into()) }
    }
}

impl Tmux {
    pub fn new(socket: impl Into<String>) -> Self {
        Self { socket: socket.into() }
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new("tmux");
        c.arg("-L").arg(&self.socket);
        c
    }

    pub fn run(&self, args: &[&str]) -> Result<String> {
        let out = self
            .command()
            .args(args)
            .output()
            .with_context(|| tr!("failed to run tmux"))?;
        if !out.status.success() {
            bail!(
                "tmux {}: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    }

    pub fn has_session(&self, session: &str) -> bool {
        self.run(&["has-session", "-t", &format!("={session}")]).is_ok()
    }

    /// All panes of a session, with their treex tags.
    pub fn list_panes(&self, session: &str) -> Result<Vec<Pane>> {
        Ok(parse_panes(&self.run(&["list-panes", "-s", "-t", &format!("={session}"), "-F", PANE_FMT])?))
    }

    /// Panes in the same window as `pane`.
    pub fn window_panes(&self, pane: &str) -> Result<Vec<Pane>> {
        Ok(parse_panes(&self.run(&["list-panes", "-t", pane, "-F", PANE_FMT])?))
    }

    pub fn pane_info(&self, pane: &str) -> Result<Pane> {
        parse_panes(&self.run(&["display-message", "-p", "-t", pane, PANE_FMT])?)
            .into_iter()
            .next()
            .with_context(|| tr!("pane not found"))
    }

    pub fn session_of(&self, pane: &str) -> Result<String> {
        self.run(&["display-message", "-p", "-t", pane, "#{session_name}"])
    }

    pub fn set_pane_option(&self, pane: &str, key: &str, value: &str) -> Result<()> {
        self.run(&["set-option", "-p", "-t", pane, key, value]).map(|_| ())
    }

    pub fn set_session_option(&self, session: &str, key: &str, value: &str) -> Result<()> {
        self.run(&["set-option", "-t", session, key, value]).map(|_| ())
    }

    /// Start a background window in `session` running `cmd` (None = default shell) in `cwd`.
    /// Returns the new pane id.
    pub fn new_background_pane(&self, session: &str, cwd: &Path, cmd: Option<&str>) -> Result<String> {
        let cwd_s = cwd.to_string_lossy();
        let target = format!("={session}:");
        let mut args = vec!["new-window", "-d", "-t", &target, "-c", &cwd_s, "-P", "-F", "#{pane_id}"];
        if let Some(c) = cmd {
            args.push(c);
        }
        self.run(&args)
    }

    /// Kill the process in `pane` and start `cmd` (None = default shell) in it, keeping the pane.
    pub fn respawn_pane(&self, pane: &str, cwd: &Path, cmd: Option<&str>) -> Result<()> {
        let cwd_s = cwd.to_string_lossy();
        let mut args = vec!["respawn-pane", "-k", "-t", pane, "-c", &cwd_s];
        if let Some(c) = cmd {
            args.push(c);
        }
        self.run(&args).map(|_| ())
    }

    pub fn swap_panes(&self, src: &str, dst: &str) -> Result<()> {
        self.run(&["swap-pane", "-d", "-s", src, "-t", dst]).map(|_| ())
    }

    /// Move `src` to the right of `target` (horizontal split).
    pub fn join_right(&self, src: &str, target: &str) -> Result<()> {
        self.run(&["join-pane", "-h", "-d", "-s", src, "-t", target]).map(|_| ())
    }

    pub fn resize_width(&self, pane: &str, width: u16) -> Result<()> {
        self.run(&["resize-pane", "-t", pane, "-x", &width.to_string()]).map(|_| ())
    }

    /// Width of the window that contains `pane`.
    pub fn window_width(&self, pane: &str) -> Result<u16> {
        Ok(self.run(&["display-message", "-p", "-t", pane, "#{window_width}"])?.parse()?)
    }

    pub fn select_pane(&self, pane: &str) -> Result<()> {
        self.run(&["select-pane", "-t", pane]).map(|_| ())
    }

    pub fn kill_pane(&self, pane: &str) -> Result<()> {
        self.run(&["kill-pane", "-t", pane]).map(|_| ())
    }

    pub fn kill_session(&self, session: &str) -> Result<()> {
        self.run(&["kill-session", "-t", &format!("={session}")]).map(|_| ())
    }

    pub fn detach_session(&self, session: &str) -> Result<()> {
        self.run(&["detach-client", "-s", &format!("={session}")]).map(|_| ())
    }

    pub fn source_file(&self, path: &Path) -> Result<()> {
        self.run(&["source-file", &path.to_string_lossy()]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_panes() {
        let p = parse_panes("%1\t@1\ttui\t\t\n%5\t@3\tclaude\t/r-wt/a\tfeat-a\n%7\t@4\t\t\t\n");
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].kind, Some(Kind::Tui));
        assert_eq!(p[0].wt_path, None);
        assert_eq!(p[1].kind, Some(Kind::Claude));
        assert_eq!(p[1].wt_path.as_deref(), Some(Path::new("/r-wt/a")));
        assert_eq!(p[1].wt_name, "feat-a");
        assert_eq!(p[2].kind, None);
    }

    #[test]
    fn agent_state_from_pane() {
        let agent = |state: &str, cmd: &str| {
            parse_panes(&format!("%1\t@1\tclaude\t/a\ta\t{state}\t{cmd}"))[0].agent()
        };
        assert_eq!(agent("", "claude"), Agent::Open);
        assert_eq!(agent("working", "claude"), Agent::Working);
        assert_eq!(agent("done", "claude"), Agent::Waiting(crate::agent::Reason::Done));
        assert_eq!(agent("exited", "zsh"), Agent::Exited);
        assert_eq!(agent("exited", "claude"), Agent::Open);
    }

    #[test]
    fn session_names_are_tmux_safe() {
        assert_eq!(session_name(Path::new("/x/my.repo")), "treex-my-repo");
    }

    #[test]
    fn kind_toggle() {
        assert_eq!(Kind::Claude.other(), Kind::Shell);
        assert_eq!(Kind::Shell.other(), Kind::Claude);
    }
}
