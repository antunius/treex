use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::hooks::ClaudeState;
use crate::tr;

pub const SOCKET: &str = "treex";
pub const TMUX_CONF_TEMPLATE: &str = include_str!("../assets/tmux.conf");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Tui,
    /// A claude agent. A worktree can run several in parallel, numbered from 1.
    Claude(u32),
    Shell,
}

/// The agent every worktree gets by default.
pub const MAIN_AGENT: Kind = Kind::Claude(1);

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Tui => "tui",
            Kind::Claude(_) => "claude",
            Kind::Shell => "shell",
        }
    }
    /// `kind` is the `@treex_kind` tag, `agent` the `@treex_agent` one (empty = agent 1).
    pub fn parse(kind: &str, agent: &str) -> Option<Kind> {
        match kind {
            "tui" => Some(Kind::Tui),
            "claude" => Some(Kind::Claude(agent.trim().parse().ok().filter(|n| *n >= 1).unwrap_or(1))),
            "shell" => Some(Kind::Shell),
            _ => None,
        }
    }
    /// What the UI calls it: `claude`, `claude 2`, `shell`.
    pub fn label(self) -> String {
        match self {
            Kind::Claude(n) if n > 1 => format!("claude {n}"),
            k => k.as_str().to_string(),
        }
    }
    pub fn agent(self) -> Option<u32> {
        match self {
            Kind::Claude(n) => Some(n),
            _ => None,
        }
    }
    pub fn other(self) -> Kind {
        match self {
            Kind::Shell => MAIN_AGENT,
            _ => Kind::Shell,
        }
    }
}

/// Shells a claude pane falls back to once claude exits (`sh` is left out: it can be a wrapper).
const SHELLS: &[&str] = &["zsh", "bash", "fish", "tcsh", "csh", "ksh", "dash", "ash", "nu", "elvish", "xonsh"];

fn is_shell(cmd: &str) -> bool {
    let name = cmd.trim().trim_start_matches('-');
    let name = name.rsplit('/').next().unwrap_or(name);
    SHELLS.contains(&name)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub id: String,
    pub window: String,
    pub kind: Option<Kind>,
    pub wt_path: Option<PathBuf>,
    pub wt_name: String,
    /// `@treex_exited`: set by the claude wrapper when claude quits.
    pub exited: bool,
    /// Foreground program of the pane (`pane_current_command`).
    pub command: String,
    /// Terminal title the program set (claude puts its current task there); empty when
    /// it is only the default (the host name).
    pub title: String,
    /// Reported by the claude hooks (see `hooks`), and when it changed (unix secs).
    pub state: Option<ClaudeState>,
    pub state_at: Option<u64>,
    /// What claude last said or asked, one line.
    pub note: String,
    /// `@treex_name`: name the user gave the agent, empty when none.
    pub name: String,
}

impl Pane {
    /// What the UI calls it: the user's name for it, else `claude 2`.
    pub fn label(&self) -> String {
        match self.kind {
            Some(k) if self.name.is_empty() => k.label(),
            _ => self.name.clone(),
        }
    }

    /// For a claude pane: claude is still up, or the user started something again in the
    /// shell it fell back to.
    pub fn running(&self) -> bool {
        !self.exited || !is_shell(&self.command)
    }
}

const PANE_FMT: &str = "#{pane_id}\t#{window_id}\t#{@treex_kind}\t#{@treex_path}\t#{@treex_wt}\t#{@treex_agent}\t#{@treex_exited}\t#{@treex_state}\t#{@treex_state_at}\t#{pane_current_command}\t#{host}\t#{@treex_note}\t#{@treex_name}\t#{pane_title}";

pub fn parse_panes(text: &str) -> Vec<Pane> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            // the title is last and may itself hold tabs
            let mut it = l.splitn(14, '\t');
            let mut next = || it.next().unwrap_or("");
            let id = next().to_string();
            let window = next().to_string();
            let kind_tag = next();
            let wt_path = Some(next()).filter(|s| !s.is_empty()).map(PathBuf::from);
            let wt_name = next().to_string();
            let kind = Kind::parse(kind_tag, next());
            let exited = !next().is_empty();
            let state = ClaudeState::parse(next());
            let state_at = next().parse().ok();
            let command = next().to_string();
            let host = next().to_string();
            let note = next().to_string();
            let name = next().to_string();
            let title = next().trim().to_string();
            let short = host.split('.').next().unwrap_or("");
            let title = if title == host || title == short { String::new() } else { title };
            Pane { id, window, kind, wt_path, wt_name, exited, command, title, state, state_at, note, name }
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
    /// Socket name (`tmux -L`).
    pub socket: String,
    /// Full socket path (`tmux -S`), takes precedence over `socket`.
    pub socket_path: Option<String>,
}

impl Default for Tmux {
    /// Socket `treex`, or `$TREEX_SOCKET` when set.
    fn default() -> Self {
        Self::new(std::env::var("TREEX_SOCKET").unwrap_or_else(|_| SOCKET.into()))
    }
}

impl Tmux {
    pub fn new(socket: impl Into<String>) -> Self {
        Self { socket: socket.into(), socket_path: None }
    }

    pub fn with_socket_path(path: impl Into<String>) -> Self {
        Self { socket: String::new(), socket_path: Some(path.into()) }
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new("tmux");
        // Without a UTF-8 locale (LANG=C on servers), tmux would replace the tabs we parse by `_`.
        c.arg("-u");
        match &self.socket_path {
            Some(p) => c.arg("-S").arg(p),
            None => c.arg("-L").arg(&self.socket),
        };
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

    pub fn unset_pane_option(&self, pane: &str, key: &str) -> Result<()> {
        self.run(&["set-option", "-p", "-u", "-t", pane, key]).map(|_| ())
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
        let p = parse_panes(concat!(
            "%1\t@1\ttui\t\t\t\t\t\t\tzsh\tmac.local\t\t\tmac.local\n",
            "%5\t@3\tclaude\t/r-wt/a\tfeat-a\t\t\twaiting\t1700000000\tclaude\tmac.local\tBash: ls\tapi\t✳ Fix\tlogin\n",
            "%6\t@5\tclaude\t/r-wt/a\tfeat-a\t3\t1\t\t\tzsh\tmac.local\t\t\tmac\n",
            "%7\t@4\t\t\t\n",
        ));
        assert_eq!(p.len(), 4);
        assert_eq!(p[0].kind, Some(Kind::Tui));
        assert_eq!(p[0].wt_path, None);
        assert_eq!(p[0].title, "");
        assert_eq!(p[1].kind, Some(Kind::Claude(1)));
        assert_eq!(p[1].wt_path.as_deref(), Some(Path::new("/r-wt/a")));
        assert_eq!(p[1].wt_name, "feat-a");
        assert_eq!(p[1].title, "✳ Fix\tlogin");
        assert_eq!(p[1].note, "Bash: ls");
        assert_eq!(p[1].label(), "api");
        assert_eq!(p[2].label(), "claude 3");
        assert_eq!(p[1].state, Some(ClaudeState::Waiting));
        assert_eq!(p[1].state_at, Some(1_700_000_000));
        assert_eq!((p[0].state, p[2].state), (None, None));
        assert!(p[1].running());
        assert_eq!(p[2].kind, Some(Kind::Claude(3)));
        assert_eq!(p[2].title, "");
        assert!(!p[2].running());
        assert_eq!(p[3].kind, None);
    }

    #[test]
    fn exited_agent_counts_as_running_again_when_relaunched() {
        let mut p = parse_panes("%6\t@5\tclaude\t/a\ta\t2\t1\t\t\t-zsh\th\t\t\th\n").remove(0);
        assert!(!p.running());
        p.command = "claude".into();
        assert!(p.running());
    }

    #[test]
    fn session_names_are_tmux_safe() {
        assert_eq!(session_name(Path::new("/x/my.repo")), "treex-my-repo");
    }

    #[test]
    fn kind_toggle() {
        assert_eq!(Kind::Claude(2).other(), Kind::Shell);
        assert_eq!(Kind::Shell.other(), MAIN_AGENT);
        assert_eq!(Kind::Claude(2).label(), "claude 2");
        assert_eq!(MAIN_AGENT.label(), "claude");
        assert_eq!(Kind::parse("claude", "x"), Some(MAIN_AGENT));
    }
}
