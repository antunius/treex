use crate::app::{Agent, App, Entry, Mode, Row, menu_items};
use crate::hooks::{ClaudeState, now_secs};
use crate::tr;
use crate::util::{ago, truncate};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap};

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let bottom_h = match app.mode {
        Mode::Normal | Mode::Menu { .. } => 4,
        _ => 5,
    };
    // Enough wrapped lines for the whole message (the sidebar is narrow), capped.
    let msg_h = app.message.as_ref().map_or(0, |(m, _)| {
        let w = area.width.max(1) as usize;
        (m.chars().count().div_ceil(w) as u16 + 1).clamp(2, 6)
    });
    let details_h = if matches!(app.mode, Mode::Normal) && app.selected().is_some() { 3 } else { 0 };
    let [header, list, details, msg, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(details_h),
        Constraint::Length(msg_h),
        Constraint::Length(bottom_h),
    ])
    .areas(area);

    draw_header(f, app, header);
    draw_list(f, app, list);
    if details_h > 0 {
        draw_details(f, app, details);
    }

    if let Some((m, is_err)) = &app.message {
        let style = if *is_err { Style::new().fg(Color::Red) } else { Style::new().fg(Color::Green) };
        f.render_widget(Paragraph::new(m.as_str()).style(style).wrap(Wrap { trim: true }), msg);
    }

    app.menu_area = None;
    match &app.mode {
        Mode::Normal => draw_help(f, bottom),
        Mode::Menu { wt, agent, has_agent, sel } => {
            let (wt, agent, has_agent, sel) = (wt.clone(), *agent, *has_agent, *sel);
            draw_help(f, bottom);
            draw_menu(f, app, &wt, agent, has_agent, sel);
        }
        Mode::NewBranch(input) => draw_input(f, bottom, &tr!("new worktree: branch"), input, &tr!("enter ok · esc cancels")),
        Mode::NewBase { branch, input } => {
            draw_input(f, bottom, &tr!("{} from", branch), input, &tr!("enter creates · esc cancels"))
        }
        Mode::ConfirmDelete(wt) => draw_confirm(f, bottom, &tr!("delete {}?", wt.name()), &tr!("y yes · any other key no")),
        Mode::ConfirmForce(wt) => draw_confirm(
            f,
            bottom,
            &tr!("{} has uncommitted changes!", wt.name()),
            &tr!("D forces · any other key cancels"),
        ),
        Mode::ConfirmBranch(b) => draw_confirm(f, bottom, &tr!("delete branch {} too?", b), &tr!("y yes · D forces · other no")),
        Mode::ConfirmClose(wt, agent) => draw_confirm(
            f,
            bottom,
            &tr!("close {} in {}? it is still running", agent.label(), wt.name()),
            &tr!("y yes · any other key no"),
        ),
        Mode::ConfirmQuitAll => draw_confirm(f, bottom, &tr!("quit ALL sessions (claudes)?"), &tr!("y yes · any other key no")),
    }
}

/// Repo name, worktree count, and how many agents are waiting (`1!`), done but unseen
/// (`1●`) and working (`1⠹`).
fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let agents = || app.rows.iter().flat_map(|r| r.agents.iter().map(move |a| (r, a)));
    let count = |s: ClaudeState| agents().filter(|(_, a)| a.live_state() == Some(s)).count();
    let (waiting, working) = (count(ClaudeState::Waiting), count(ClaudeState::Working));
    let unseen = agents().filter(|(r, a)| app.unseen(&r.wt.path, a)).count();
    let mut head = vec![
        Span::styled(format!(" {}", app.repo_name), Style::new().bold().fg(Color::Cyan)),
        Span::styled(format!("  {} wt", app.rows.len()), Style::new().dim()),
    ];
    if waiting > 0 {
        head.push(Span::styled(format!(" {waiting}!"), Style::new().fg(Color::Red).bold()));
    }
    if unseen > 0 {
        head.push(Span::styled(format!(" {unseen}●"), Style::new().fg(Color::Green).bold()));
    }
    if working > 0 {
        head.push(Span::styled(format!(" {working}{}", spinner()), Style::new().fg(Color::Yellow)));
    }
    f.render_widget(Paragraph::new(Line::from(head)), area);
}

/// Braille spinner frame, advancing every 100ms.
fn spinner() -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    FRAMES[(ms / 100) as usize % FRAMES.len()]
}

/// Icon for an agent (None = no agent running).
fn state_icon(agent: Option<&Agent>, unseen: bool) -> Span<'static> {
    let Some(a) = agent.filter(|a| a.running) else {
        return Span::styled("○ ", Style::new().fg(Color::DarkGray));
    };
    match a.state {
        Some(ClaudeState::Working) => Span::styled(format!("{} ", spinner()), Style::new().fg(Color::Yellow)),
        Some(ClaudeState::Waiting) => Span::styled("! ", Style::new().fg(Color::Red).bold()),
        Some(ClaudeState::Done) if unseen => Span::styled("● ", Style::new().fg(Color::Green).bold()),
        Some(ClaudeState::Done) | Some(ClaudeState::Idle) => Span::styled("● ", Style::new().fg(Color::Green).dim()),
        Some(ClaudeState::Exited) => Span::styled("○ ", Style::new().fg(Color::DarkGray)),
        // claude started without the hooks (older pane): running, state unknown
        None => Span::styled("● ", Style::new().fg(Color::Blue).dim()),
    }
}

/// Seconds since the agent's state last changed, for the states where it matters.
fn state_age(agent: &Agent) -> Option<u64> {
    match agent.live_state()? {
        ClaudeState::Working | ClaudeState::Waiting | ClaudeState::Done => {
            agent.state_at.map(|t| now_secs().saturating_sub(t))
        }
        _ => None,
    }
}

fn age_style(agent: &Agent) -> Style {
    match agent.live_state() {
        Some(ClaudeState::Waiting) => Style::new().fg(Color::Red),
        Some(ClaudeState::Working) => Style::new().fg(Color::Yellow).dim(),
        _ => Style::new().dim(),
    }
}

/// `text` padded so that `age` lands at the right edge of `room` columns.
fn with_age(text: String, room: usize, age: &str) -> (String, String) {
    if age.is_empty() {
        return (truncate(&text, room), String::new());
    }
    let room = room.saturating_sub(age.chars().count() + 1);
    let text = truncate(&text, room);
    let pad = room.saturating_sub(text.chars().count()) + 1;
    (text, " ".repeat(pad))
}

fn row_lines(app: &App, row: &Row, width: usize) -> Vec<Line<'static>> {
    let is_shown = app.shown.as_ref().is_some_and(|(p, _)| p == &row.wt.path);
    let lead = row.lead_agent();
    let unseen = app.row_unseen(row);
    let mut name_style = Style::new();
    if is_shown {
        name_style = name_style.fg(Color::Cyan).add_modifier(Modifier::BOLD);
    } else if unseen || lead.is_some_and(|a| a.live_state() == Some(ClaudeState::Waiting)) {
        name_style = name_style.add_modifier(Modifier::BOLD);
    }
    let suffix = if is_shown { " ◀" } else { "" };
    let age = lead.and_then(state_age).map(ago).unwrap_or_default();
    // 1 col for the highlight symbol, 2 for the icon
    let room = width.saturating_sub(3 + suffix.chars().count());
    let (name, pad) = with_age(row.wt.name(), room, &age);
    let line1 = Line::from(vec![
        state_icon(lead, unseen),
        Span::styled(name, name_style),
        Span::styled(suffix, Style::new().fg(Color::Cyan)),
        Span::raw(pad),
        Span::styled(age, lead.map(age_style).unwrap_or_default()),
    ]);

    let mut parts: Vec<Span> = vec![Span::raw("  ")];
    if row.wt.prunable {
        parts.push(Span::styled("prunable", Style::new().fg(Color::Red)));
    } else if let Some(s) = &row.status {
        if s.changed == 0 {
            parts.push(Span::styled("clean", Style::new().fg(Color::DarkGray)));
        } else {
            parts.push(Span::styled(format!("{}M", s.changed), Style::new().fg(Color::Yellow)));
        }
        if let Some(base) = &s.base {
            if s.base_ahead > 0 || s.base_behind > 0 {
                parts.push(Span::styled(format!(" {}", truncate(base, 10)), Style::new().dim()));
            }
            if s.base_ahead > 0 {
                parts.push(Span::styled(format!("↑{}", s.base_ahead), Style::new().fg(Color::Green)));
            }
            if s.base_behind > 0 {
                parts.push(Span::styled(format!("↓{}", s.base_behind), Style::new().fg(Color::Yellow)));
            }
        }
        if s.ahead > 0 {
            parts.push(Span::styled(format!(" ⇡{}", s.ahead), Style::new().fg(Color::Magenta)));
        }
        if s.behind > 0 {
            parts.push(Span::styled(format!(" ⇣{}", s.behind), Style::new().fg(Color::Magenta)));
        }
    } else {
        parts.push(Span::styled("…", Style::new().fg(Color::DarkGray)));
    }
    if row.wt.is_main {
        parts.push(Span::styled(" main", Style::new().fg(Color::Blue)));
    }
    if row.wt.branch.is_none() {
        parts.push(Span::styled(" detached", Style::new().fg(Color::DarkGray)));
    }
    if row.shell {
        parts.push(Span::styled(" $", Style::new().fg(Color::DarkGray)));
    }
    if row.agents.len() > 1 {
        let running = row.agents.iter().filter(|a| a.running).count();
        parts.push(Span::styled(format!(" {}", tr!("{}/{} agents", running, row.agents.len())), Style::new().fg(Color::Green)));
    }
    vec![line1, Line::from(parts)]
}

/// One line under a worktree for each of its agents: `├ ⠹ 2 ✳ task title ◀ 1m`.
fn agent_line(agent: &Agent, last: bool, is_shown: bool, unseen: bool, width: usize) -> Line<'static> {
    let branch = if last { "  └ " } else { "  ├ " };
    let n = agent.kind.agent().unwrap_or(1).to_string();
    let mut num_style = Style::new().fg(Color::Cyan);
    if is_shown || unseen {
        num_style = num_style.add_modifier(Modifier::BOLD);
    }
    let suffix = if is_shown { " ◀" } else { "" };
    let used = 1 + 4 + 2 + n.chars().count() + 1 + suffix.chars().count();
    let what = if agent.running {
        agent.title.clone()
    } else {
        tr!("exited")
    };
    let age = state_age(agent).map(ago).unwrap_or_default();
    let (what, pad) = with_age(what, width.saturating_sub(used), &age);
    Line::from(vec![
        Span::styled(branch, Style::new().fg(Color::DarkGray)),
        state_icon(Some(agent), unseen),
        Span::styled(n, num_style),
        Span::raw(" "),
        Span::styled(what, Style::new().dim()),
        Span::styled(suffix, Style::new().fg(Color::Cyan)),
        Span::raw(pad),
        Span::styled(age, age_style(agent)),
    ])
}

/// Spelled-out status of the selected worktree (and agent), above the help.
fn draw_details(f: &mut Frame, app: &App, area: Rect) {
    let Some(row) = app.selected() else { return };
    let w = area.width as usize;
    let dim = Style::new().dim();
    let git_line = match &row.status {
        _ if row.wt.prunable => tr!("folder no longer exists"),
        None => tr!("git status…"),
        Some(s) => {
            let mut v = Vec::new();
            if let Some(b) = &s.base {
                v.push(match (s.base_ahead, s.base_behind) {
                    (0, 0) => tr!("up to date with {}", b),
                    (a, 0) => tr!("{} ahead of {}", a, b),
                    (0, n) => tr!("{} behind {}", n, b),
                    (a, n) => format!("{b}: +{a} −{n}"),
                });
            }
            if s.ahead > 0 || s.behind > 0 {
                v.push(format!("origin ⇡{} ⇣{}", s.ahead, s.behind));
            }
            if v.is_empty() {
                v.push(if s.changed == 0 { tr!("clean") } else { tr!("{} changed files", s.changed) });
            }
            v.join(" · ")
        }
    };
    // the selected agent row, else the agent that most needs the user
    let agent = match app.selected_entry() {
        Entry::Agent(_, k) => row.agents.iter().find(|a| a.kind == k),
        _ => row.lead_agent(),
    };
    let name = agent.map(|a| a.kind.label()).unwrap_or_else(|| "claude".into());
    let claude_line = match agent {
        None if row.agents.is_empty() => tr!("{}: not started", name),
        None => tr!("{}: exited", name),
        Some(a) if !a.running => tr!("{}: exited", name),
        Some(a) => match (a.state, state_age(a)) {
            (None, _) => tr!("{}: no status yet", name),
            (Some(st), Some(age)) => tr!("{}: {} for {}", name, st.describe(), ago(age)),
            (Some(st), None) => format!("{name}: {}", st.describe()),
        },
    };
    let claude_style = match agent.and_then(Agent::live_state) {
        Some(ClaudeState::Waiting) => Style::new().fg(Color::Red),
        Some(ClaudeState::Working) => Style::new().fg(Color::Yellow),
        _ => dim,
    };
    let lines = vec![
        Line::from(Span::styled("─".repeat(w), Style::new().fg(Color::DarkGray))),
        Line::from(Span::styled(truncate(&git_line, w), dim)),
        Line::from(Span::styled(truncate(&claude_line, w), claude_style)),
    ];
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_list(f: &mut Frame, app: &mut App, area: Rect) {
    app.list_area = area;
    let width = area.width as usize;
    let new_item = ListItem::new(vec![
        Line::from(Span::styled(tr!("+ new worktree"), Style::new().fg(Color::Green).bold())),
        Line::from(Span::styled("  n · enter", Style::new().dim())),
    ]);
    let shown = app.shown.as_ref();
    let app_ref: &App = app;
    let items: Vec<ListItem> = app
        .entries
        .iter()
        .map(|e| match *e {
            Entry::New => new_item.clone(),
            Entry::Wt(i) => ListItem::new(row_lines(app_ref, &app.rows[i], width)),
            Entry::Agent(i, kind) => {
                let row = &app.rows[i];
                let pos = row.agents.iter().position(|a| a.kind == kind).unwrap_or(0);
                let is_shown = shown.is_some_and(|(p, k)| *p == row.wt.path && *k == kind);
                let unseen = app_ref.unseen(&row.wt.path, &row.agents[pos]);
                ListItem::new(agent_line(&row.agents[pos], pos + 1 == row.agents.len(), is_shown, unseen, width))
            }
        })
        .collect();
    let list = List::new(items)
        .highlight_style(Style::new().bg(Color::Rgb(45, 50, 65)))
        .highlight_symbol("▌");
    f.render_stateful_widget(list, area, &mut app.list);
}

fn draw_help(f: &mut Frame, area: Rect) {
    // (key, label) pairs per line; labels are translated.
    let line = |pairs: &[(&'static str, String)]| {
        let mut spans = Vec::new();
        for (i, (key, label)) in pairs.iter().enumerate() {
            spans.push(Span::styled(*key, Style::new().fg(Color::Cyan).bold()));
            let sep = if i + 1 < pairs.len() { "  " } else { "" };
            spans.push(Span::styled(format!(" {label}{sep}"), Style::new().dim()));
        }
        Line::from(spans)
    };
    let lines = vec![
        line(&[("enter", tr!("menu")), ("tab", tr!("focus")), ("n", tr!("new"))]),
        line(&[("t", tr!("shell")), ("o", "IDE".into()), ("d", tr!("delete"))]),
        line(&[("w", tr!("next")), ("q", tr!("detach")), ("Q", tr!("quit all"))]),
        line(&[("a", tr!("new agent")), ("x", tr!("close agent"))]),
    ];
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_input(f: &mut Frame, area: Rect, title: &str, input: &str, hint: &str) {
    let block = Block::new()
        .borders(Borders::TOP)
        .title(Span::styled(format!(" {title} "), Style::new().fg(Color::Yellow).bold()));
    let inner_w = area.width.saturating_sub(2) as usize;
    let shown: String = {
        let n = input.chars().count();
        input.chars().skip(n.saturating_sub(inner_w.saturating_sub(1))).collect()
    };
    let lines = vec![
        Line::from(vec![Span::raw(" "), Span::raw(shown), Span::styled("█", Style::new().fg(Color::Yellow))]),
        Line::raw(""),
        Line::from(Span::styled(format!(" {hint}"), Style::new().dim())),
    ];
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_confirm(f: &mut Frame, area: Rect, question: &str, hint: &str) {
    let block = Block::new().borders(Borders::TOP).border_style(Style::new().fg(Color::Red));
    let lines = vec![
        Line::from(Span::styled(question.to_string(), Style::new().fg(Color::Red).bold())),
        Line::from(Span::styled(hint.to_string(), Style::new().dim())),
    ];
    f.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: true }), area);
}

/// Action menu for `wt`, anchored below the selected row (or above when it doesn't fit).
fn draw_menu(f: &mut Frame, app: &mut App, wt: &crate::git::Worktree, agent: crate::tmux::Kind, has_agent: bool, sel: usize) {
    let items = menu_items(wt, has_agent);
    let screen = f.area();
    let h = (items.len() as u16 + 2).min(screen.height);
    let selected = app.list.selected().unwrap_or(0);
    let above: u16 = app.entries.iter().take(selected).skip(app.list.offset()).map(|e| e.height()).sum();
    let row_top = app.list_area.y + above;
    let below = row_top + app.entries.get(selected).map_or(2, |e| e.height());
    let y = if below + h <= screen.y + screen.height {
        below
    } else {
        row_top.saturating_sub(h).max(screen.y)
    };
    let area = Rect::new(screen.x, y, screen.width, h);
    app.menu_area = Some(area);

    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let selected = i == sel;
            let base = if selected { Style::new().bg(Color::Rgb(45, 50, 65)) } else { Style::new() };
            let danger = matches!(item, crate::app::MenuItem::Delete | crate::app::MenuItem::CloseAgent);
            Line::from(vec![
                Span::styled(if selected { "▶ " } else { "  " }, base.fg(Color::Cyan)),
                Span::styled(format!("{}  ", item.key()), base.fg(Color::Cyan).bold()),
                Span::styled(
                    item.label(agent),
                    if danger { base.fg(Color::Red) } else { base },
                ),
            ])
            .style(base)
        })
        .collect();
    let block = Block::bordered()
        .border_style(Style::new().fg(Color::Cyan))
        .title(Span::styled(
            format!(" {} ", truncate(&wt.name(), screen.width.saturating_sub(4) as usize)),
            Style::new().bold(),
        ))
        .title_bottom(Span::styled(" ↑↓ enter · esc ", Style::new().dim()));
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines).block(block), area);
}
