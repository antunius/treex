//! What each claude is doing, as reported by its own hooks.
//!
//! `treex --hook` runs inside claude's pane on every hook event, reads the event from stdin and
//! stores the result in options of that tmux pane. The TUI reads them back with `list-panes`.

use crate::tmux::Tmux;
use serde_json::Value;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const STATE_OPT: &str = "@treex_state";
pub const SINCE_OPT: &str = "@treex_since";
pub const NOTE_OPT: &str = "@treex_note";

/// Longest note kept in the pane; the list shows one line of it.
const NOTE_MAX: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// Blocked on a permission prompt.
    Permission,
    /// Blocked on a question to the user.
    Question,
    /// The turn ended on an API error.
    Failed,
    /// Finished its turn.
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Agent {
    /// No claude pane yet.
    NotStarted,
    /// Alive with nothing to report: just opened, interrupted, or a custom `claude_cmd`.
    Open,
    Working,
    /// Needs the user.
    Waiting(Reason),
    Exited,
}

impl Agent {
    pub fn parse(state: &str) -> Agent {
        match state {
            "working" => Agent::Working,
            "permission" => Agent::Waiting(Reason::Permission),
            "question" => Agent::Waiting(Reason::Question),
            "failed" => Agent::Waiting(Reason::Failed),
            "done" => Agent::Waiting(Reason::Done),
            "exited" => Agent::Exited,
            _ => Agent::Open,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Agent::NotStarted | Agent::Open => "",
            Agent::Working => "working",
            Agent::Waiting(Reason::Permission) => "permission",
            Agent::Waiting(Reason::Question) => "question",
            Agent::Waiting(Reason::Failed) => "failed",
            Agent::Waiting(Reason::Done) => "done",
            Agent::Exited => "exited",
        }
    }

    pub fn is_waiting(self) -> bool {
        matches!(self, Agent::Waiting(_))
    }

    /// A claude process is there and would be lost if its pane were killed.
    pub fn is_alive(self) -> bool {
        !matches!(self, Agent::NotStarted | Agent::Exited)
    }
}

/// New state and note for a hook event; None when the event says nothing new.
fn on_event(ev: &Value) -> Option<(Agent, String)> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let waiting = |r: Reason, note: String| Some((Agent::Waiting(r), one_line(&note)));
    let tool = ev["tool_name"].as_str().unwrap_or("");
    match ev["hook_event_name"].as_str()? {
        // Compaction restarts the session in the middle of a turn.
        "SessionStart" if ev["source"] == "compact" => None,
        "SessionStart" | "Interrupt" => Some((Agent::Open, String::new())),
        "PreToolUse" | "PermissionRequest" if tool == "AskUserQuestion" => {
            waiting(Reason::Question, text(&ev["tool_input"]["questions"][0]["question"]))
        }
        "PermissionRequest" => {
            let input = &ev["tool_input"];
            let detail = ["command", "file_path", "url", "description"].iter().find_map(|k| input[*k].as_str());
            waiting(Reason::Permission, detail.map_or(tool.to_string(), |d| format!("{tool}: {d}")))
        }
        // Prompts that don't raise PermissionRequest. Other notifications aren't about waiting.
        "Notification" => match ev["notification_type"].as_str()? {
            "permission_prompt" => waiting(Reason::Permission, String::new()),
            "elicitation_dialog" | "elicitation_url_dialog" => waiting(Reason::Question, text(&ev["message"])),
            _ => None,
        },
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => Some((Agent::Working, String::new())),
        "Stop" => waiting(Reason::Done, text(&ev["last_assistant_message"])),
        "StopFailure" => waiting(Reason::Failed, text(&ev["last_assistant_message"])),
        _ => None,
    }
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

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Entry point of `treex --hook`. Never fails loudly: a broken hook must not disturb claude.
pub fn run_hook(input: &str) {
    let Ok(ev) = serde_json::from_str::<Value>(input) else { return };
    let Some((agent, note)) = on_event(&ev) else { return };
    // $TMUX is `<socket path>,<pid>,<session>`: the server this pane lives in.
    let (Ok(tmux), Ok(pane)) = (std::env::var("TMUX"), std::env::var("TMUX_PANE")) else { return };
    let socket = tmux.split(',').next().and_then(|p| Path::new(p).file_name()).map(|s| s.to_string_lossy().to_string());
    if let Some(socket) = socket {
        record(&Tmux::new(socket), &pane, agent, &note);
    }
}

/// Store the state on the pane. A repeated state keeps its original time and note.
pub fn record(tmux: &Tmux, pane: &str, agent: Agent, note: &str) {
    let current = tmux.run(&["show-options", "-pqv", "-t", pane, STATE_OPT]).unwrap_or_default();
    if current == agent.as_str() && (agent != Agent::Waiting(Reason::Done) || note.is_empty()) {
        return;
    }
    let since = now().to_string();
    let mut args = Vec::new();
    for (key, value) in [(NOTE_OPT, note), (SINCE_OPT, &since), (STATE_OPT, agent.as_str())] {
        if !args.is_empty() {
            args.push(";");
        }
        // tmux takes a trailing `;` in an argument as a command separator
        args.extend(["set-option", "-p", "-t", pane, key, value.trim_end_matches(';')]);
    }
    let _ = tmux.run(&args);
}

/// `--settings` JSON that makes claude call `command` on the events above.
pub fn hooks_json(command: &str, interrupt: bool) -> String {
    let mut events = vec![
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PermissionRequest",
        "PostToolUse",
        "Notification",
        "Stop",
        "StopFailure",
    ];
    if interrupt {
        events.push("Interrupt");
    }
    let hooks: serde_json::Map<String, Value> = events
        .into_iter()
        .map(|e| (e.to_string(), serde_json::json!([{ "hooks": [{ "type": "command", "command": command }] }])))
        .collect();
    serde_json::json!({ "hooks": hooks }).to_string()
}

/// `claude --version` output -> does it know the Interrupt hook? Older versions warn about it.
pub fn supports_interrupt(version: &str) -> bool {
    let nums: Vec<u32> = version
        .split_whitespace()
        .next()
        .unwrap_or("")
        .split('.')
        .map_while(|n| n.parse().ok())
        .collect();
    nums.as_slice() >= [2, 1, 335].as_slice()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_map_to_states() {
        let on = |v: Value| on_event(&v);
        let permission = on(json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "tool_input": {"command": "rm -rf x", "description": "Remove x"}}));
        assert_eq!(permission, Some((Agent::Waiting(Reason::Permission), "Bash: rm -rf x".into())));
        let done = on(json!({"hook_event_name": "Stop", "last_assistant_message": "\n## Summary\nAll tests pass"}));
        assert_eq!(done, Some((Agent::Waiting(Reason::Done), "All tests pass".into())));
        let ask = on(json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": "Which?"}]}}));
        assert_eq!(ask, Some((Agent::Waiting(Reason::Question), "Which?".into())));
        assert_eq!(on(json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"})).unwrap().0, Agent::Working);
        assert_eq!(on(json!({"hook_event_name": "Interrupt"})).unwrap().0, Agent::Open);
        assert_eq!(on(json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"})), None);
        assert_eq!(on(json!({"hook_event_name": "SessionStart", "source": "compact"})), None);
    }

    #[test]
    fn states_round_trip() {
        for r in [Reason::Permission, Reason::Question, Reason::Failed, Reason::Done] {
            assert_eq!(Agent::parse(Agent::Waiting(r).as_str()), Agent::Waiting(r));
        }
        assert_eq!(Agent::parse(""), Agent::Open);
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
        assert!(supports_interrupt("2.1.335 (Claude Code)"));
        assert!(supports_interrupt("3.0.0"));
        assert!(!supports_interrupt("2.1.334 (Claude Code)"));
        assert!(!supports_interrupt(""));
        assert!(!hooks_json("x", false).contains("Interrupt"));
    }
}
