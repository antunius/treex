//! Claude Code hooks that report each claude's state to its tmux pane.
//!
//! treex starts claude with `--settings <claude-hooks.json>`; the hooks run
//! `treex --hook <state>`, which writes `@treex_state` / `@treex_state_at` on the
//! pane the claude runs in. The TUI reads them back with `list-panes`.

use crate::config::Config;
use crate::tr;
use crate::tmux::Tmux;
use crate::util::shell_quote;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeState {
    /// Session started, nothing asked yet.
    Idle,
    /// Processing a prompt.
    Working,
    /// Waiting for the user: a permission prompt or a question.
    Waiting,
    /// Finished answering: the user's turn.
    Done,
    /// The claude process ended (the pane fell back to a shell).
    Exited,
}

impl ClaudeState {
    pub const ALL: [ClaudeState; 5] =
        [ClaudeState::Idle, ClaudeState::Working, ClaudeState::Waiting, ClaudeState::Done, ClaudeState::Exited];

    pub fn as_str(self) -> &'static str {
        match self {
            ClaudeState::Idle => "idle",
            ClaudeState::Working => "working",
            ClaudeState::Waiting => "waiting",
            ClaudeState::Done => "done",
            ClaudeState::Exited => "exited",
        }
    }

    pub fn parse(s: &str) -> Option<ClaudeState> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Text for the details panel.
    pub fn describe(self) -> &'static str {
        match self {
            ClaudeState::Idle => tr!("open, no task", "aberto, sem tarefa"),
            ClaudeState::Working => tr!("working", "trabalhando"),
            ClaudeState::Waiting => tr!("waiting for you", "esperando você"),
            ClaudeState::Done => tr!("done, your turn", "terminou, sua vez"),
            ClaudeState::Exited => tr!("exited", "encerrado"),
        }
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The settings JSON passed to `claude --settings`.
pub fn settings_json(exe: &Path) -> String {
    let exe = shell_quote(&exe.to_string_lossy());
    let hook = |state: ClaudeState| {
        serde_json::json!({ "type": "command", "command": format!("{exe} --hook {}", state.as_str()), "timeout": 5 })
    };
    let entry = |state: ClaudeState| serde_json::json!([{ "hooks": [hook(state)] }]);
    let v = serde_json::json!({
        "hooks": {
            "SessionStart": entry(ClaudeState::Idle),
            "UserPromptSubmit": entry(ClaudeState::Working),
            "PostToolUse": [{ "matcher": "*", "hooks": [hook(ClaudeState::Working)] }],
            "Notification": [{ "matcher": "permission_prompt|elicitation_dialog", "hooks": [hook(ClaudeState::Waiting)] }],
            "Stop": entry(ClaudeState::Done),
            "SessionEnd": entry(ClaudeState::Exited),
        }
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Write `claude-hooks.json` next to config.toml and return its path.
pub fn write_settings(exe: &Path) -> Result<PathBuf> {
    let dir = crate::config::config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("claude-hooks.json");
    std::fs::write(&path, settings_json(exe))?;
    Ok(path)
}

/// The command run in each claude pane.
pub fn claude_command(cfg: &Config, settings: Option<&Path>) -> String {
    match settings {
        Some(p) if cfg.claude_hooks => {
            format!("{} --settings {}", cfg.claude_cmd, shell_quote(&p.to_string_lossy()))
        }
        _ => cfg.claude_cmd.clone(),
    }
}

/// Record `state` on `pane`.
pub fn record(t: &Tmux, pane: &str, state: ClaudeState) -> Result<()> {
    t.set_pane_option(pane, "@treex_state", state.as_str())?;
    t.set_pane_option(pane, "@treex_state_at", &now_secs().to_string())
}

/// Tmux of the server this process runs inside (`$TMUX` = "socket,pid,session").
fn tmux_from_env() -> Tmux {
    match std::env::var("TMUX").ok().and_then(|v| v.split(',').next().map(str::to_string)) {
        Some(sock) if !sock.is_empty() => Tmux::with_socket_path(sock),
        _ => Tmux::default(),
    }
}

/// Entry point of `treex --hook <state>`. Never fails and prints nothing, so it can't
/// disturb claude.
pub fn run_hook(state: &str) {
    let (Some(state), Ok(pane)) = (ClaudeState::parse(state), std::env::var("TMUX_PANE")) else { return };
    let _ = record(&tmux_from_env(), &pane, state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_round_trip() {
        for s in ClaudeState::ALL {
            assert_eq!(ClaudeState::parse(s.as_str()), Some(s));
        }
        assert_eq!(ClaudeState::parse(""), None);
    }

    #[test]
    fn settings_has_all_events() {
        let text = settings_json(Path::new("/opt/my bin/treex"));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        for ev in ["SessionStart", "UserPromptSubmit", "PostToolUse", "Notification", "Stop", "SessionEnd"] {
            assert!(v["hooks"][ev].is_array(), "falta {ev}");
        }
        assert_eq!(
            v["hooks"]["Stop"][0]["hooks"][0]["command"],
            "'/opt/my bin/treex' --hook done"
        );
    }

    #[test]
    fn claude_command_adds_settings_only_when_enabled() {
        let mut cfg = Config::default();
        let p = Path::new("/c/claude-hooks.json");
        assert_eq!(claude_command(&cfg, Some(p)), "claude --settings /c/claude-hooks.json");
        cfg.claude_hooks = false;
        assert_eq!(claude_command(&cfg, Some(p)), "claude");
        assert_eq!(claude_command(&Config::default(), None), "claude");
    }
}
