use crate::app::{Agent, App, Entry, Mode, Row, menu_items};
use crate::tmux::Kind;
use crate::tr;
use crate::util::truncate;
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
    let [header, list, msg, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(msg_h),
        Constraint::Length(bottom_h),
    ])
    .areas(area);

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {}", app.repo_name), Style::new().bold().fg(Color::Cyan)),
            Span::styled(format!("  {} wt", app.rows.len()), Style::new().dim()),
        ])),
        header,
    );

    draw_list(f, app, list);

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

fn row_lines(row: &Row, shown: Option<&(std::path::PathBuf, Kind)>, width: usize) -> Vec<Line<'static>> {
    let is_shown = shown.map(|(p, _)| p == &row.wt.path).unwrap_or(false);
    let dot = if row.claude_running() {
        Span::styled("● ", Style::new().fg(Color::Green))
    } else {
        Span::styled("○ ", Style::new().fg(Color::DarkGray))
    };
    let mut name_style = Style::new();
    if is_shown {
        name_style = name_style.fg(Color::Cyan).add_modifier(Modifier::BOLD);
    }
    let suffix = if is_shown { " ◀" } else { "" };
    let name = truncate(&row.wt.name(), width.saturating_sub(4 + suffix.chars().count()));
    let line1 = Line::from(vec![dot, Span::styled(name, name_style), Span::styled(suffix, Style::new().fg(Color::Cyan))]);

    let mut parts: Vec<Span> = vec![Span::raw("  ")];
    if row.wt.prunable {
        parts.push(Span::styled("prunable", Style::new().fg(Color::Red)));
    } else if let Some(s) = &row.status {
        if s.changed == 0 {
            parts.push(Span::styled("clean", Style::new().fg(Color::DarkGray)));
        } else {
            parts.push(Span::styled(format!("{}M", s.changed), Style::new().fg(Color::Yellow)));
        }
        if s.ahead > 0 {
            parts.push(Span::styled(format!(" ↑{}", s.ahead), Style::new().fg(Color::Magenta)));
        }
        if s.behind > 0 {
            parts.push(Span::styled(format!(" ↓{}", s.behind), Style::new().fg(Color::Magenta)));
        }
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

/// One line under a worktree for each of its agents: `├ ● 2 ✳ task title ◀`.
fn agent_line(agent: &Agent, last: bool, is_shown: bool, width: usize) -> Line<'static> {
    let branch = if last { "  └ " } else { "  ├ " };
    let dot = if agent.running {
        Span::styled("● ", Style::new().fg(Color::Green))
    } else {
        Span::styled("○ ", Style::new().fg(Color::DarkGray))
    };
    let n = agent.kind.agent().unwrap_or(1).to_string();
    let mut num_style = Style::new().fg(Color::Cyan);
    if is_shown {
        num_style = num_style.add_modifier(Modifier::BOLD);
    }
    let suffix = if is_shown { " ◀" } else { "" };
    let used = 4 + 2 + n.chars().count() + 1 + suffix.chars().count();
    let what = if agent.running {
        agent.title.clone()
    } else {
        tr!("exited")
    };
    let what = truncate(&what, width.saturating_sub(used));
    Line::from(vec![
        Span::styled(branch, Style::new().fg(Color::DarkGray)),
        dot,
        Span::styled(n, num_style),
        Span::raw(" "),
        Span::styled(what, Style::new().dim()),
        Span::styled(suffix, Style::new().fg(Color::Cyan)),
    ])
}

fn draw_list(f: &mut Frame, app: &mut App, area: Rect) {
    app.list_area = area;
    let width = area.width as usize;
    let new_item = ListItem::new(vec![
        Line::from(Span::styled(tr!("+ new worktree"), Style::new().fg(Color::Green).bold())),
        Line::from(Span::styled("  n · enter", Style::new().dim())),
    ]);
    let shown = app.shown.as_ref();
    let items: Vec<ListItem> = app
        .entries
        .iter()
        .map(|e| match *e {
            Entry::New => new_item.clone(),
            Entry::Wt(i) => ListItem::new(row_lines(&app.rows[i], shown, width)),
            Entry::Agent(i, kind) => {
                let row = &app.rows[i];
                let pos = row.agents.iter().position(|a| a.kind == kind).unwrap_or(0);
                let is_shown = shown.is_some_and(|(p, k)| *p == row.wt.path && *k == kind);
                ListItem::new(agent_line(&row.agents[pos], pos + 1 == row.agents.len(), is_shown, width))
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
        line(&[("q", tr!("detach")), ("Q", tr!("quit all"))]),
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
