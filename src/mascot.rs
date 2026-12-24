//! The Claude mascot in the worktree list: two lines tall, animated by state.
//!
//! Frames are picked from the wall clock, so nothing has to be kept between draws.

use crate::hooks::ClaudeState;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

/// Columns the mascot takes, the gap before the name included.
pub const WIDTH: usize = 7;
/// Narrower lists keep the one-column icons, to leave room for the names.
pub const MIN_LIST_WIDTH: usize = 26;

/// Claude's orange, from the 256-color palette (ANSI has none).
const ORANGE: Color = Color::Indexed(173);

const BODY: &str = "▐▛█▜▌";
const BODY_RIGHT: &str = "▐█▜▜▌";
const BODY_ASLEEP: &str = "▐███▌";
const LEGS: &str = " ▘ ▝ ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    /// Working.
    Running,
    /// Blocked until the user acts; the mark says on what.
    Calling(char),
    /// Finished, and the user hasn't looked yet.
    Finished,
    /// Nothing to do.
    Asleep,
    /// Running without hooks: state unknown.
    Standing,
}

impl Pose {
    /// Pose of a running claude; None when it exited.
    pub fn of(state: Option<ClaudeState>, unseen: bool) -> Option<Pose> {
        Some(match state {
            None => Pose::Standing,
            Some(ClaudeState::Working) => Pose::Running,
            Some(ClaudeState::Asking) => Pose::Calling('?'),
            Some(ClaudeState::Waiting | ClaudeState::Failed) => Pose::Calling('!'),
            Some(ClaudeState::Done) if unseen => Pose::Finished,
            Some(ClaudeState::Done | ClaudeState::Idle) => Pose::Asleep,
            Some(ClaudeState::Exited) => return None,
        })
    }

    fn style(self) -> Style {
        match self {
            Pose::Running => Style::new().fg(ORANGE),
            Pose::Calling(_) => Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            Pose::Finished => Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            Pose::Asleep => Style::new().fg(ORANGE).add_modifier(Modifier::DIM),
            Pose::Standing => Style::new().fg(Color::Blue).add_modifier(Modifier::DIM),
        }
    }

    /// The two lines at `ms`, each WIDTH columns wide.
    fn frame(self, ms: u128) -> [String; 2] {
        // which of `n` steps of `step` ms we are in
        let at = |step: u128, n: u128| (ms / step % n) as usize;
        let (body, legs) = match self {
            Pose::Running => {
                // stride, pass, gather, pass; the body sways a column forward and back
                let (lean, legs) = [("", "▗▘ ▝▖"), ("", " ▌ ▘ "), (" ", "  ▝▌▘"), (" ", "  ▘ ▌")][at(120, 4)];
                (format!("{lean}{BODY_RIGHT}"), legs.to_string())
            }
            Pose::Calling(mark) => {
                let mark = if at(500, 3) < 2 { mark } else { ' ' };
                // crouches (body on the lower line), then jumps back up
                if at(250, 4) == 0 {
                    (format!("     {mark}"), BODY.to_string())
                } else {
                    (format!("{BODY}{mark}"), LEGS.to_string())
                }
            }
            Pose::Finished => (format!("{BODY}●"), LEGS.to_string()),
            Pose::Asleep => (format!("{BODY_ASLEEP}{}", [' ', 'z', 'Z'][at(1000, 3)]), LEGS.to_string()),
            Pose::Standing => (BODY.to_string(), LEGS.to_string()),
        };
        [format!("{body:<WIDTH$}"), format!("{legs:<WIDTH$}")]
    }
}

/// The two lines to put before a worktree's own (None = no claude running).
pub fn spans(pose: Option<Pose>, ms: u128) -> [Span<'static>; 2] {
    match pose {
        Some(p) => p.frame(ms).map(|line| Span::styled(line, p.style())),
        None => ["  ○", ""].map(|s| Span::styled(format!("{s:<WIDTH$}"), Style::new().add_modifier(Modifier::DIM))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSES: [Pose; 6] =
        [Pose::Running, Pose::Calling('?'), Pose::Calling('!'), Pose::Finished, Pose::Asleep, Pose::Standing];

    fn frames(p: Pose) -> Vec<[String; 2]> {
        let mut v: Vec<_> = (0..6000).step_by(10).map(|ms| p.frame(ms)).collect();
        v.sort();
        v.dedup();
        v
    }

    #[test]
    fn every_frame_keeps_the_names_aligned() {
        for p in POSES.map(Some).into_iter().chain([None]) {
            for ms in (0..6000).step_by(10) {
                for s in spans(p, ms) {
                    assert_eq!(s.width(), WIDTH, "{p:?} at {ms}ms: {:?}", s.content);
                    assert!(s.content.ends_with(' '), "{p:?} touches the name");
                }
            }
        }
    }

    #[test]
    fn only_active_poses_move() {
        assert_eq!(frames(Pose::Running).len(), 4);
        assert!(frames(Pose::Calling('?')).len() > 2);
        assert_eq!(frames(Pose::Asleep).len(), 3);
        assert_eq!(frames(Pose::Finished).len(), 1);
        assert_eq!(frames(Pose::Standing).len(), 1);
    }

    #[test]
    fn states_map_to_poses() {
        let pose = |s, unseen| Pose::of(Some(s), unseen);
        assert_eq!(pose(ClaudeState::Working, false), Some(Pose::Running));
        assert_eq!(pose(ClaudeState::Asking, false), Some(Pose::Calling('?')));
        assert_eq!(pose(ClaudeState::Waiting, false), Some(Pose::Calling('!')));
        assert_eq!(pose(ClaudeState::Failed, false), Some(Pose::Calling('!')));
        assert_eq!(pose(ClaudeState::Done, true), Some(Pose::Finished));
        assert_eq!(pose(ClaudeState::Done, false), Some(Pose::Asleep));
        assert_eq!(pose(ClaudeState::Idle, false), Some(Pose::Asleep));
        assert_eq!(pose(ClaudeState::Exited, false), None);
        assert_eq!(Pose::of(None, false), Some(Pose::Standing));
    }
}
