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
    /// Blocked on a permission prompt.
    Waiting,
    /// Blocked on a question to the user.
    Asking,
    /// The turn ended on an API error.
    Failed,
    /// Finished answering: the user's turn.
    Done,
    /// The claude process ended (the pane fell back to a shell).
    Exited,
}

impl ClaudeState {
    pub const ALL: [ClaudeState; 7] = [
        ClaudeState::Idle,
        ClaudeState::Working,
        ClaudeState::Waiting,
        ClaudeState::Asking,
        ClaudeState::Failed,
        ClaudeState::Done,
        ClaudeState::Exited,
    ];

    /// Stuck until the user does something.
    pub fn blocked(self) -> bool {
        matches!(self, ClaudeState::Waiting | ClaudeState::Asking | ClaudeState::Failed)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ClaudeState::Idle => "idle",
            ClaudeState::Working => "working",
            ClaudeState::Waiting => "waiting",
            ClaudeState::Asking => "asking",
            ClaudeState::Failed => "failed",
            ClaudeState::Done => "done",
            ClaudeState::Exited => "exited",
        }
    }

    pub fn parse(s: &str) -> Option<ClaudeState> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The state in a few words.
    pub fn describe(self) -> String {
        match self {
            ClaudeState::Idle => tr!("open, no task"),
            ClaudeState::Working => tr!("working"),
            ClaudeState::Waiting => tr!("needs permission"),
            ClaudeState::Asking => tr!("asks you"),
            ClaudeState::Failed => tr!("hit an error"),
            ClaudeState::Done => tr!("finished"),
            ClaudeState::Exited => tr!("exited"),
        }
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The settings JSON passed to `claude --settings`. `interrupt`: this claude knows the
/// Interrupt hook (older versions warn about unknown events).
pub fn settings_json(exe: &Path, interrupt: bool) -> String {
    let exe = shell_quote(&exe.to_string_lossy());
    let hook = |state: ClaudeState| {
        serde_json::json!({ "type": "command", "command": format!("{exe} --hook {}", state.as_str()), "timeout": 5 })
    };
    let entry = |state: ClaudeState| serde_json::json!([{ "hooks": [hook(state)] }]);
    let mut v = serde_json::json!({
        "hooks": {
            "SessionStart": entry(ClaudeState::Idle),
            "UserPromptSubmit": entry(ClaudeState::Working),
            "PostToolUse": [{ "matcher": "*", "hooks": [hook(ClaudeState::Working)] }],
            "PreToolUse": [{ "matcher": "AskUserQuestion", "hooks": [hook(ClaudeState::Asking)] }],
            // Immediate; the notification only comes after seconds without typing, but also
            // covers prompts that don't raise PermissionRequest.
            "PermissionRequest": entry(ClaudeState::Waiting),
            "Notification": [{ "matcher": "permission_prompt|elicitation_dialog|elicitation_url_dialog", "hooks": [hook(ClaudeState::Waiting)] }],
            "Stop": entry(ClaudeState::Done),
            "StopFailure": entry(ClaudeState::Failed),
            "SessionEnd": entry(ClaudeState::Exited),
        }
    });
    if interrupt {
        // back to the prompt, with the user already there
        v["hooks"]["Interrupt"] = entry(ClaudeState::Idle);
    }
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Where `claude-hooks.json` lives: next to config.toml.
pub fn settings_path() -> PathBuf {
    crate::config::config_path().with_file_name("claude-hooks.json")
}

/// Write `claude-hooks.json` and return its path.
pub fn write_settings(exe: &Path, claude_cmd: &str) -> Result<PathBuf> {
    let path = settings_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, settings_json(exe, knows_interrupt(claude_cmd)))?;
    Ok(path)
}

/// Ask the claude in `claude_cmd` for its version. False when it isn't plainly claude.
fn knows_interrupt(claude_cmd: &str) -> bool {
    let prog = claude_cmd.split_whitespace().next().unwrap_or("");
    if prog.rsplit('/').next() != Some("claude") {
        return false;
    }
    let out = std::process::Command::new(prog).arg("--version").stdin(std::process::Stdio::null()).output();
    out.is_ok_and(|o| supports_interrupt(&String::from_utf8_lossy(&o.stdout)))
}

/// `claude --version` output -> 2.1.335 or later.
fn supports_interrupt(version: &str) -> bool {
    let number = version.split_whitespace().next().unwrap_or("");
    let nums: Vec<u32> = number.split('.').map_while(|n| n.parse().ok()).collect();
    nums.as_slice() >= [2, 1, 335].as_slice()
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

/// Longest note kept on the pane; the list shows one line of it.
const NOTE_MAX: usize = 200;

/// Adjust the hook's `state` with the event claude sent on stdin, and extract what it said or
/// asked. None: the event changes nothing.
fn refine(state: ClaudeState, input: &str) -> Option<(ClaudeState, String)> {
    let ev: serde_json::Value = serde_json::from_str(input).unwrap_or_default();
    let text = |v: &serde_json::Value| one_line(v.as_str().unwrap_or(""));
    let tool = ev["tool_name"].as_str().unwrap_or("");
    let args = &ev["tool_input"];
    Some(match state {
        // Compaction restarts the session in the middle of a turn.
        ClaudeState::Idle if ev["source"] == "compact" => return None,
        ClaudeState::Asking | ClaudeState::Waiting if tool == "AskUserQuestion" => {
            (ClaudeState::Asking, text(&args["questions"][0]["question"]))
        }
        ClaudeState::Waiting if ev["notification_type"].as_str().is_some_and(|t| t.starts_with("elicitation")) => {
            (ClaudeState::Asking, text(&ev["message"]))
        }
        ClaudeState::Waiting if !tool.is_empty() => {
            let detail = ["command", "file_path", "url", "description"].iter().find_map(|k| args[*k].as_str());
            (state, detail.map_or(tool.to_string(), |d| one_line(&format!("{tool}: {d}"))))
        }
        ClaudeState::Done | ClaudeState::Failed => (state, text(&ev["last_assistant_message"])),
        _ => (state, String::new()),
    })
}

/// First line of prose (a heading only if there is nothing else), without markdown marks,
/// control characters or tabs.
fn one_line(s: &str) -> String {
    let clean = |l: &str| {
        let l: String =
            l.chars().filter(|c| !matches!(c, '*' | '`')).map(|c| if c.is_control() { ' ' } else { c }).collect();
        l.trim_start_matches(['#', '>', '-', ' ']).split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let has_text = |l: &&str| l.chars().any(char::is_alphanumeric);
    let line = s
        .lines()
        .filter(has_text)
        .find(|l| !l.trim_start().starts_with('#'))
        .or_else(|| s.lines().find(has_text));
    clean(line.unwrap_or("")).chars().take(NOTE_MAX).collect()
}

/// Record `state` on `pane`. A state that just goes on keeps its time and note, so the list
/// shows how long it has lasted.
pub fn record(t: &Tmux, pane: &str, state: ClaudeState, note: &str) -> Result<()> {
    let current = t.run(&["show-options", "-pqv", "-t", pane, "@treex_state"]).unwrap_or_default();
    let current = ClaudeState::parse(&current);
    let goes_on = match state {
        ClaudeState::Working => current == Some(state),
        // the late notification of a prompt that is already known
        ClaudeState::Waiting => note.is_empty() && current.is_some_and(ClaudeState::blocked),
        _ => false,
    };
    if goes_on {
        return Ok(());
    }
    // tmux takes a trailing `;` in an argument as a command separator
    t.set_pane_option(pane, "@treex_note", note.trim_end_matches(';'))?;
    t.set_pane_option(pane, "@treex_state_at", &now_secs().to_string())?;
    t.set_pane_option(pane, "@treex_state", state.as_str())
}

/// Tmux of the server this process runs inside (`$TMUX` = "socket,pid,session").
fn tmux_from_env() -> Tmux {
    match std::env::var("TMUX").ok().and_then(|v| v.split(',').next().map(str::to_string)) {
        Some(sock) if !sock.is_empty() => Tmux::with_socket_path(sock),
        _ => Tmux::default(),
    }
}

/// Entry point of `treex --hook <state>`, with the event JSON in `input`. Never fails and prints nothing, so it can't
/// disturb claude.
pub fn run_hook(state: &str, input: &str) {
    let (Some(state), Ok(pane)) = (ClaudeState::parse(state), std::env::var("TMUX_PANE")) else { return };
    let Some((state, note)) = refine(state, input) else { return };
    let _ = record(&tmux_from_env(), &pane, state, &note);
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
        let text = settings_json(Path::new("/opt/my bin/treex"), true);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        for ev in ["SessionStart", "UserPromptSubmit", "PostToolUse", "Notification", "PermissionRequest", "Stop", "StopFailure", "Interrupt", "SessionEnd"] {
            assert!(v["hooks"][ev].is_array(), "falta {ev}");
        }
        assert_eq!(
            v["hooks"]["Stop"][0]["hooks"][0]["command"],
            "'/opt/my bin/treex' --hook done"
        );
    }

    #[test]
    fn events_refine_state_and_note() {
        let on = |s: ClaudeState, v: serde_json::Value| refine(s, &v.to_string());
        use serde_json::json;
        assert_eq!(
            on(ClaudeState::Waiting, json!({"tool_name": "Bash", "tool_input": {"command": "rm -rf x", "description": "Remove x"}})),
            Some((ClaudeState::Waiting, "Bash: rm -rf x".into()))
        );
        assert_eq!(
            on(ClaudeState::Waiting, json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": "Which?"}]}})),
            Some((ClaudeState::Asking, "Which?".into()))
        );
        assert_eq!(
            on(ClaudeState::Done, json!({"last_assistant_message": "\n## Summary\nAll tests pass"})),
            Some((ClaudeState::Done, "All tests pass".into()))
        );
        assert_eq!(on(ClaudeState::Idle, json!({"source": "compact"})), None);
        // no event at all: the state from the command line stands
        assert_eq!(refine(ClaudeState::Waiting, ""), Some((ClaudeState::Waiting, String::new())));
    }

    #[test]
    fn notes_are_one_clean_line() {
        assert_eq!(one_line("---\n\n- **Fixed** `a.rs`\tnow\nrest"), "Fixed a.rs now");
        assert_eq!(one_line("a\u{1b}[31mb"), "a [31mb");
        assert_eq!(one_line("## Only a title"), "Only a title");
        assert_eq!(one_line(""), "");
    }

    #[test]
    fn interrupt_needs_a_recent_claude() {
        assert!(supports_interrupt("2.1.335 (Claude Code)") && supports_interrupt("3.0.0"));
        assert!(!supports_interrupt("2.1.334 (Claude Code)") && !supports_interrupt(""));
        assert!(!settings_json(Path::new("/x"), false).contains("Interrupt"));
        assert!(!knows_interrupt("codex --version"));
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
