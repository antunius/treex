use crate::agent::{Agent, Reason};
use crate::app::{App, MenuItem, Mode, Row, item_top, menu_items, menu_rows, reason_label, waited};
use crate::tmux::Kind;
use crate::tr;
use crate::util::{truncate, truncate_middle, wrap};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph};

// Only ANSI colors and modifiers, so the terminal's own theme (light or dark) sets the contrast.
const ACCENT: Style = Style::new().fg(Color::Cyan);
const DANGER: Style = Style::new().fg(Color::Red);
const DIM: Style = Style::new().add_modifier(Modifier::DIM);
const SELECTED: Style = Style::new().add_modifier(Modifier::REVERSED);

const MAX_MSG_LINES: usize = 6;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let width = area.width as usize;
    let bottom = bottom_lines(app, width);
    let msg = message_lines(app, width);
    let [header, list, msg_area, bottom_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(msg.len() as u16),
        Constraint::Length(bottom.height()),
    ])
    .areas(area);

    draw_header(f, app, header);
    draw_list(f, app, list);
    f.render_widget(Paragraph::new(msg), msg_area);
    bottom.render(f, bottom_area);

    app.menu_area = None;
    match app.mode.clone() {
        Mode::Menu { wt, sel } => draw_menu(f, app, &wt, sel),
        Mode::Help => draw_help(f, app.cfg.jump_key()),
        _ => {}
    }
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let total = app.total();
    let count = if app.filter.is_empty() { format!("  {total} wt") } else { format!("  {}/{total} wt", app.rows.len()) };
    let waiting = app.count_agents(Agent::is_waiting);
    let turn = if waiting > 0 { format!("  ◆ {waiting}") } else { String::new() };
    let room = (area.width as usize).saturating_sub(1 + count.chars().count() + turn.chars().count());
    f.render_widget(
        Line::from(vec![
            Span::styled(format!(" {}", truncate(&app.repo_name, room)), ACCENT.bold()),
            Span::styled(count, DIM),
            Span::styled(turn, Style::new().fg(Color::Yellow).bold()),
        ]),
        area,
    );
}

/// Glyph, style and label of an agent state. Each state has its own shape, so color is never
/// the only cue.
fn agent_look(agent: Agent) -> (&'static str, Style, String) {
    match agent {
        Agent::NotStarted => ("○", DIM, String::new()),
        Agent::Open => ("●", Style::new().fg(Color::Green), tr!("open")),
        Agent::Working => ("◐", Style::new().fg(Color::Green), tr!("working")),
        // Finished can wait; the others block the agent, so they weigh more.
        Agent::Waiting(Reason::Done) => ("◆", Style::new().fg(Color::Yellow), reason_label(agent)),
        Agent::Waiting(_) => ("◆", Style::new().fg(Color::Yellow).bold(), reason_label(agent)),
        Agent::Exited => ("×", DIM, tr!("exited")),
    }
}

fn name_width(is_shown: bool, width: usize) -> usize {
    // selection bar + glyph + space, plus " ◀" for the worktree in the slot
    width.saturating_sub(if is_shown { 5 } else { 3 })
}

fn row_lines(row: &Row, shown: Option<&(std::path::PathBuf, Kind)>, selected: bool, with_note: bool, width: usize) -> Vec<Line<'static>> {
    let is_shown = shown.is_some_and(|(p, _)| p == &row.wt.path);
    let (glyph, style, label) = agent_look(row.claude);
    let mut name_style = if is_shown { ACCENT.bold() } else { Style::new() };
    if selected {
        name_style = name_style.patch(SELECTED).bold();
    }
    let line1 = Line::from(vec![
        Span::styled(format!("{glyph} "), style),
        Span::styled(truncate_middle(&row.wt.name(), name_width(is_shown, width)), name_style),
        Span::styled(if is_shown { " ◀" } else { "" }, ACCENT),
    ]);

    // Second line: only what is out of the ordinary. A clean, idle worktree stays quiet.
    let mut parts: Vec<Span> = Vec::new();
    if row.wt.prunable {
        parts.push(Span::styled(tr!("folder missing"), DANGER));
    } else if row.claude == Agent::Exited && selected {
        parts.push(Span::styled(tr!("exited · R restarts"), DIM));
    } else if !label.is_empty() {
        let time = if row.claude.is_waiting() { waited(row.since) } else { String::new() };
        parts.push(Span::styled(if time.is_empty() { label } else { format!("{label} · {time}") }, style));
    }
    if let Some(s) = &row.status {
        let mut git: Vec<Span> = Vec::new();
        if s.changed > 0 {
            git.push(Span::styled(format!("{}M", s.changed), Style::new().fg(Color::Yellow)));
        }
        if s.ahead > 0 {
            git.push(Span::styled(format!("↑{}", s.ahead), Style::new().fg(Color::Magenta)));
        }
        if s.behind > 0 {
            git.push(Span::styled(format!("↓{}", s.behind), Style::new().fg(Color::Magenta)));
        }
        parts.extend(git);
    }
    if row.wt.branch.is_none() {
        parts.push(Span::styled(tr!("no branch"), DIM));
    } else if row.wt.is_main && !matches!(row.wt.name().as_str(), "main" | "master") {
        parts.push(Span::styled(tr!("primary"), DIM));
    }
    if row.shell {
        parts.push(Span::styled("$", DIM));
    }
    if parts.is_empty() && selected {
        parts.push(Span::styled(tr!("enter starts claude"), DIM));
    }
    let mut line2 = vec![Span::raw("  ")];
    for (i, p) in parts.into_iter().enumerate() {
        if i > 0 {
            line2.push(Span::raw(" "));
        }
        line2.push(p);
    }
    let mut lines = vec![line1, Line::from(line2)];
    if let Some(note) = note(row).filter(|_| with_note) {
        // selection bar + indent
        lines.push(Line::styled(format!("  {}", truncate(&note, width.saturating_sub(3))), DIM));
    }
    lines
}

/// What a waiting claude said (quoted) or wants to do.
fn note(row: &Row) -> Option<String> {
    match row.claude {
        Agent::Waiting(Reason::Permission) if !row.note.is_empty() => Some(row.note.clone()),
        Agent::Waiting(_) if !row.note.is_empty() => Some(format!("“{}”", row.note)),
        _ => None,
    }
}

fn draw_list(f: &mut Frame, app: &mut App, area: Rect) {
    app.list_area = area;
    let width = area.width as usize;
    let selected = app.list.selected();
    let new_style = Style::new().fg(Color::Green);
    let new_item = ListItem::new(Line::from(vec![
        Span::styled(tr!("+ new worktree"), if selected == Some(0) { new_style.patch(SELECTED).bold() } else { new_style }),
        Span::styled("  n", DIM),
    ]));
    // Notes are the first thing to go when the list doesn't fit; the selected row keeps its own.
    let notes = if app.cfg.show_last_text { app.rows.iter().filter(|r| note(r).is_some()).count() } else { 0 };
    let roomy = 1 + app.rows.len() * 2 + notes <= area.height as usize;
    let mut items = vec![new_item];
    for (i, r) in app.rows.iter().enumerate() {
        let is_selected = selected == Some(i + 1);
        let with_note = app.cfg.show_last_text && (roomy || is_selected);
        items.push(ListItem::new(row_lines(r, app.shown.as_ref(), is_selected, with_note, width)));
    }
    app.heights = items.iter().map(|i| i.height() as u16).collect();
    f.render_stateful_widget(List::new(items).highlight_symbol("▌"), area, &mut app.list);
    if app.rows.is_empty() && !app.filter.is_empty() && area.height > 2 {
        let lines: Vec<Line> = wrap(&tr!("no worktree matches"), width.saturating_sub(1))
            .into_iter()
            .map(|l| Line::styled(format!(" {l}"), DIM))
            .collect();
        f.render_widget(Paragraph::new(lines), Rect { y: area.y + 2, height: area.height - 2, ..area });
    }
}

/// The current message, or the full name of the selected worktree when the list cuts it.
fn message_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    if let Some((m, is_err)) = &app.message {
        let style = Style::new().fg(if *is_err { Color::Red } else { Color::Green });
        let mut lines = wrap(m, width);
        if lines.len() > MAX_MSG_LINES {
            lines.truncate(MAX_MSG_LINES);
            let last = &mut lines[MAX_MSG_LINES - 1];
            *last = format!("{}…", last.chars().take(width.saturating_sub(1)).collect::<String>());
        }
        return lines.into_iter().map(|l| Line::styled(l, style)).collect();
    }
    if !matches!(app.mode, Mode::Normal | Mode::Filter) {
        return Vec::new();
    }
    let Some(row) = app.selected() else { return Vec::new() };
    let is_shown = app.shown.as_ref().is_some_and(|(p, _)| p == &row.wt.path);
    let name = row.wt.name();
    if name.chars().count() <= name_width(is_shown, width) {
        return Vec::new();
    }
    wrap(&name, width).into_iter().map(|l| Line::styled(l, DIM)).collect()
}

/// Footer content; prompts get a titled rule above them.
struct Bottom {
    title: Option<(String, Style)>,
    lines: Vec<Line<'static>>,
}

impl Bottom {
    fn height(&self) -> u16 {
        self.lines.len() as u16 + self.title.is_some() as u16
    }

    fn render(self, f: &mut Frame, area: Rect) {
        let mut p = Paragraph::new(self.lines);
        if let Some((title, style)) = self.title {
            let mut block = Block::new().borders(Borders::TOP).border_style(style);
            if !title.is_empty() {
                block = block.title(Span::styled(format!(" {title} "), style.bold()));
            }
            p = p.block(block);
        }
        f.render_widget(p, area);
    }
}

fn bottom_lines(app: &App, width: usize) -> Bottom {
    match &app.mode {
        Mode::Normal | Mode::Menu { .. } | Mode::Help => Bottom { title: None, lines: key_hints() },
        Mode::Filter => input(tr!("filter"), None, &app.filter, tr!("enter keeps · esc clears"), width),
        Mode::NewBranch(text) => input(tr!("new worktree: branch"), None, text, tr!("enter next · esc cancels"), width),
        Mode::NewBase { branch, input: text } => {
            input(tr!("base branch"), Some(branch), text, tr!("enter creates · esc cancels"), width)
        }
        Mode::ConfirmDelete { wt, risks, force } => {
            let hint = if *force { tr!("D deletes anyway · esc cancels") } else { tr!("y deletes · esc cancels") };
            confirm(tr!("delete {}?", wt.name()), risks, hint, width)
        }
        Mode::ConfirmBranch(b) => {
            confirm(tr!("delete branch {} too?", b), &[], tr!("y deletes · D forces · esc keeps"), width)
        }
        Mode::ConfirmQuitAll => {
            let n = app.count_agents(|a| !matches!(a, Agent::NotStarted | Agent::Exited));
            let risks = if n > 0 { vec![tr!("claudes that will be closed: {}", n)] } else { Vec::new() };
            confirm(tr!("quit everything?"), &risks, tr!("y quits · esc cancels"), width)
        }
    }
}

fn key_hints() -> Vec<Line<'static>> {
    // (key, label) pairs per line; labels are translated.
    let line = |pairs: &[(&'static str, String)]| {
        let mut spans = Vec::new();
        for (i, (key, label)) in pairs.iter().enumerate() {
            spans.push(Span::styled(*key, ACCENT.bold()));
            let sep = if i + 1 < pairs.len() { "  " } else { "" };
            spans.push(Span::styled(format!(" {label}{sep}"), DIM));
        }
        Line::from(spans)
    };
    vec![
        line(&[("enter", "claude".into()), ("m", tr!("menu")), ("n", tr!("new"))]),
        line(&[("t", tr!("shell")), ("/", tr!("filter")), ("?", tr!("help"))]),
        line(&[("q", tr!("detach")), ("Q", tr!("quit all"))]),
    ]
}

fn input(title: String, context: Option<&str>, text: &str, hint: String, width: usize) -> Bottom {
    let style = Style::new().fg(Color::Yellow);
    // leading space and cursor
    let room = width.saturating_sub(2);
    let shown: String = text.chars().skip(text.chars().count().saturating_sub(room)).collect();
    let mut lines = Vec::new();
    if let Some(c) = context {
        lines.push(Line::styled(format!(" {}", truncate_middle(c, width.saturating_sub(1))), DIM));
    }
    lines.push(Line::from(vec![Span::raw(format!(" {shown}")), Span::styled("█", style)]));
    lines.extend(wrap(&hint, width.saturating_sub(1)).into_iter().map(|l| Line::styled(format!(" {l}"), DIM)));
    Bottom { title: Some((title, style)), lines }
}

fn confirm(question: String, risks: &[String], hint: String, width: usize) -> Bottom {
    let mut lines: Vec<Line> = wrap(&question, width).into_iter().map(|l| Line::styled(l, DANGER.bold())).collect();
    for risk in risks {
        for (i, l) in wrap(risk, width.saturating_sub(2)).into_iter().enumerate() {
            lines.push(Line::raw(format!("{} {l}", if i == 0 { "•" } else { " " })));
        }
    }
    lines.extend(wrap(&hint, width).into_iter().map(|l| Line::styled(l, DIM)));
    Bottom { title: Some((String::new(), DANGER)), lines }
}

/// Action menu for `wt`, anchored below the selected row (or above when it doesn't fit).
fn draw_menu(f: &mut Frame, app: &mut App, wt: &crate::git::Worktree, sel: usize) {
    let screen = f.area();
    let items = menu_items(wt);
    let rows = menu_rows(wt, sel, screen.height.saturating_sub(2) as usize);
    let h = rows.len() as u16 + 2;
    let index = app.list.selected().unwrap_or(0);
    let row_top = app.list_area.y + item_top(index, app.list.offset(), &app.heights);
    let below = row_top + app.heights.get(index).copied().unwrap_or(1);
    let y = if below + h <= screen.bottom() {
        below
    } else if row_top >= screen.y + h {
        row_top - h
    } else {
        screen.bottom().saturating_sub(h).max(screen.y)
    };
    // The list may take the whole window when nothing is on the right.
    let area = Rect::new(screen.x, y, screen.width.min(40), h.min(screen.height));

    let inner = area.width.saturating_sub(2) as usize;
    let lines: Vec<Line> = rows
        .iter()
        .map(|row| {
            let Some(item) = row else { return Line::styled("─".repeat(inner), DIM) };
            let selected = items.get(sel) == Some(item);
            let mut label = if *item == MenuItem::Delete { DANGER } else { Style::new() };
            if selected {
                label = label.patch(SELECTED).bold();
            }
            Line::from(vec![
                Span::styled(if selected { "▌" } else { " " }, ACCENT),
                Span::styled(format!("{}  ", item.key()), ACCENT.bold()),
                Span::styled(item.label(), label),
            ])
        })
        .collect();
    let block = Block::bordered()
        .border_style(ACCENT)
        .title(Span::styled(
            format!(" {} ", truncate_middle(&wt.name(), inner.saturating_sub(2))),
            Style::new().bold(),
        ))
        .title_bottom(Span::styled(" ↑↓ enter · esc ", DIM));
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines).block(block), area);
    app.menu_area = Some(area);
    app.menu_rows = rows;
}

fn draw_help(f: &mut Frame, jump_key: &str) {
    let area = f.area();
    let head = |s: String| Line::styled(s, Style::new().bold());
    let entry = |key: &str, style: Style, label: String| {
        Line::from(vec![Span::styled(format!(" {key:<6}"), style), Span::raw(label)])
    };
    let state = |agent: Agent| {
        let (glyph, style, label) = agent_look(agent);
        entry(glyph, style, if agent == Agent::NotStarted { tr!("claude not started") } else { label })
    };
    let key = |k: &str, label: String| entry(k, ACCENT.bold(), label);
    let mut lines = vec![
        head(tr!("keys")),
        key("enter", tr!("enter claude")),
        key("tab", tr!("last used pane")),
        key("m", tr!("actions menu")),
        key("t", tr!("claude / shell")),
        key(".", tr!("next waiting")),
        key(jump_key, tr!("same, anywhere")),
        key("/", tr!("filter list")),
        key("r", tr!("refresh")),
        key("q", tr!("detach, keep running")),
        head(tr!("states")),
        entry("◆", Style::new().fg(Color::Yellow).bold(), tr!("your turn")),
        state(Agent::Working),
        state(Agent::Open),
        state(Agent::Exited),
        state(Agent::NotStarted),
        entry("◀", ACCENT, tr!("on the right")),
        entry("3M", Style::new().fg(Color::Yellow), tr!("changed files")),
        entry("↑2 ↓1", Style::new().fg(Color::Magenta), tr!("ahead / behind")),
        entry("$", DIM, tr!("shell open")),
    ];
    // Keep the way out visible even when the screen cuts the list.
    lines.truncate(area.height.saturating_sub(1) as usize);
    lines.push(Line::styled(tr!("any key closes"), DIM));
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{Status, Worktree};

    fn text(row: &Row, selected: bool) -> Vec<String> {
        row_lines(row, None, selected, true, 30).iter().map(|l| l.to_string().trim_end().to_string()).collect()
    }

    fn row(name: &str, claude: Agent) -> Row {
        Row {
            wt: Worktree {
                path: "/x".into(),
                head: String::new(),
                branch: Some(name.into()),
                is_main: false,
                prunable: false,
                locked: false,
            },
            status: Some(Status::default()),
            claude,
            since: 0,
            note: String::new(),
            shell: false,
        }
    }

    #[test]
    fn quiet_rows_stay_quiet_and_states_are_named() {
        assert_eq!(text(&row("a", Agent::NotStarted), false), ["○ a", ""]);
        assert_eq!(text(&row("a", Agent::NotStarted), true), ["○ a", "  enter starts claude"]);
        let mut r = row("a", Agent::Waiting(Reason::Permission));
        r.note = "Bash: cargo publish --dry-run --verbose".into();
        r.status = Some(Status { changed: 3, ahead: 2, behind: 0 });
        r.shell = true;
        assert_eq!(text(&r, false), ["◆ a", "  needs permission 3M ↑2 $", "  Bash: cargo publish --dry-…"]);
        r.claude = Agent::Waiting(Reason::Done);
        r.note = "All green.".into();
        assert_eq!(text(&r, false)[2], "  “All green.”");
        r.claude = Agent::Working; // an old note says nothing about the present
        assert_eq!(text(&r, false).len(), 2);
    }

    #[test]
    fn rows_and_prompts_fit_the_sidebar() {
        let long = "feat/checkout-payment-retry-backoff-v2-final";
        for shown in [None, Some(("/x".into(), Kind::Claude))] {
            let line = &row_lines(&row(long, Agent::Working), shown.as_ref(), true, true, 30)[0];
            // one column goes to the selection bar
            assert!(line.width() <= 29, "{line}");
        }
        let b = confirm(tr!("delete {}?", long), &[tr!("its claude session will be closed")], tr!("y deletes · esc cancels"), 30);
        assert!(b.lines.iter().all(|l| l.width() <= 30));
    }
}
