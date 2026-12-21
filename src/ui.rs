use crate::app::{App, ITEM_HEIGHT, Mode, Row, menu_items};
use crate::hooks::{ClaudeState, now_secs};
use crate::util::{ago, truncate};
use crate::{tr, trf};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap};

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let bottom_h = match app.mode {
        Mode::Normal | Mode::Menu { .. } => 3,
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

    let count = |s: ClaudeState| app.rows.iter().filter(|r| r.state == Some(s)).count();
    let (waiting, working) = (count(ClaudeState::Waiting), count(ClaudeState::Working));
    let unseen = app.rows.iter().filter(|r| app.unseen(r)).count();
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
    f.render_widget(Paragraph::new(Line::from(head)), header);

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
        Mode::Menu { wt, sel } => {
            let (wt, sel) = (wt.clone(), *sel);
            draw_help(f, bottom);
            draw_menu(f, app, &wt, sel);
        }
        Mode::NewBranch(input) => draw_input(
            f,
            bottom,
            tr!("new worktree: branch", "nova worktree: branch"),
            input,
            tr!("enter ok · esc cancels", "enter ok · esc cancela"),
        ),
        Mode::NewBase { branch, input } => {
            draw_input(
            f,
            bottom,
            &trf!("{branch} from", "{branch} a partir de"),
            input,
            tr!("enter creates · esc cancels", "enter cria · esc cancela"),
        )
        }
        Mode::ConfirmDelete(wt) => draw_confirm(
            f,
            bottom,
            &trf!("delete {}?", "deletar {}?", wt.name()),
            tr!("y yes · any other key no", "y sim · qualquer tecla não"),
        ),
        Mode::ConfirmForce(wt) => draw_confirm(
            f,
            bottom,
            &trf!("{} has uncommitted changes!", "{} tem mudanças não commitadas!", wt.name()),
            tr!("D forces · any other key cancels", "D força · qualquer tecla cancela"),
        ),
        Mode::ConfirmBranch(b) => draw_confirm(
            f,
            bottom,
            &trf!("delete branch {b} too?", "apagar branch {b} também?"),
            tr!("y yes · D forces · other no", "y sim · D força · outra não"),
        ),
        Mode::ConfirmQuitAll => draw_confirm(
            f,
            bottom,
            tr!("end ALL sessions (claudes)?", "encerrar TODAS as sessões (claudes)?"),
            tr!("y yes · any other key no", "y sim · qualquer tecla não"),
        ),
    }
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

/// Icon for the claude of a row.
fn state_icon(app: &App, row: &Row) -> Span<'static> {
    if !row.claude {
        return Span::styled("○ ", Style::new().fg(Color::DarkGray));
    }
    match row.state {
        Some(ClaudeState::Working) => Span::styled(format!("{} ", spinner()), Style::new().fg(Color::Yellow)),
        Some(ClaudeState::Waiting) => Span::styled("! ", Style::new().fg(Color::Red).bold()),
        Some(ClaudeState::Done) if app.unseen(row) => Span::styled("● ", Style::new().fg(Color::Green).bold()),
        Some(ClaudeState::Done) | Some(ClaudeState::Idle) => Span::styled("● ", Style::new().fg(Color::Green).dim()),
        Some(ClaudeState::Exited) => Span::styled("○ ", Style::new().fg(Color::DarkGray)),
        // claude started without the hooks (older pane): running, state unknown
        None => Span::styled("● ", Style::new().fg(Color::Blue).dim()),
    }
}

/// Seconds since the claude state last changed, for the states where it matters.
fn state_age(row: &Row) -> Option<u64> {
    match row.state? {
        ClaudeState::Working | ClaudeState::Waiting | ClaudeState::Done => {
            row.state_at.map(|t| now_secs().saturating_sub(t))
        }
        _ => None,
    }
}

fn row_lines(app: &App, row: &Row, width: usize) -> Vec<Line<'static>> {
    let is_shown = app.shown.as_ref().map(|(p, _)| p == &row.wt.path).unwrap_or(false);
    let unseen = app.unseen(row);
    let mut name_style = Style::new();
    if is_shown {
        name_style = name_style.fg(Color::Cyan).add_modifier(Modifier::BOLD);
    } else if unseen || row.state == Some(ClaudeState::Waiting) {
        name_style = name_style.add_modifier(Modifier::BOLD);
    }
    let suffix = if is_shown { " ◀" } else { "" };
    let age = state_age(row).map(ago).unwrap_or_default();
    let age_style = match row.state {
        Some(ClaudeState::Waiting) => Style::new().fg(Color::Red),
        Some(ClaudeState::Working) => Style::new().fg(Color::Yellow).dim(),
        _ => Style::new().dim(),
    };
    // 1 col for the highlight symbol, 2 for the icon
    let room = width.saturating_sub(3 + suffix.chars().count() + if age.is_empty() { 0 } else { age.len() + 1 });
    let name = truncate(&row.wt.name(), room);
    let pad = room.saturating_sub(name.chars().count()) + usize::from(!age.is_empty());
    let line1 = Line::from(vec![
        state_icon(app, row),
        Span::styled(name, name_style),
        Span::styled(suffix, Style::new().fg(Color::Cyan)),
        Span::raw(" ".repeat(if age.is_empty() { 0 } else { pad })),
        Span::styled(age, age_style),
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
    vec![line1, Line::from(parts)]
}

/// Spelled-out status of the selected worktree, above the help.
fn draw_details(f: &mut Frame, app: &App, area: Rect) {
    let Some(row) = app.selected() else { return };
    let w = area.width as usize;
    let dim = Style::new().dim();
    let git_line = match &row.status {
        _ if row.wt.prunable => tr!("folder no longer exists", "pasta não existe mais").to_string(),
        None => tr!("git status…", "status git…").to_string(),
        Some(s) => {
            let mut v = Vec::new();
            if let Some(b) = &s.base {
                v.push(match (s.base_ahead, s.base_behind) {
                    (0, 0) => trf!("up to date with {b}", "em dia com {b}"),
                    (a, 0) => trf!("{a} ahead of {b}", "{a} à frente de {b}"),
                    (0, b2) => trf!("{b2} behind {b}", "{b2} atrás de {b}"),
                    (a, b2) => format!("{b}: +{a} −{b2}"),
                });
            }
            if s.ahead > 0 || s.behind > 0 {
                v.push(format!("origin ⇡{} ⇣{}", s.ahead, s.behind));
            }
            if v.is_empty() {
                v.push(if s.changed == 0 {
                    tr!("clean", "limpa").into()
                } else {
                    trf!("{} changed files", "{} arquivos alterados", s.changed)
                });
            }
            v.join(" · ")
        }
    };
    let claude_line = match (row.claude, row.state) {
        (false, _) => tr!("claude: not started", "claude: não iniciado").to_string(),
        (true, None) => tr!("claude: no status yet", "claude: sem status ainda").to_string(),
        (true, Some(st)) => match state_age(row) {
            Some(a) => trf!("claude: {} for {}", "claude: {} há {}", st.describe(), ago(a)),
            None => format!("claude: {}", st.describe()),
        },
    };
    let claude_style = match row.state {
        Some(ClaudeState::Waiting) if row.claude => Style::new().fg(Color::Red),
        Some(ClaudeState::Working) if row.claude => Style::new().fg(Color::Yellow),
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
        Line::from(Span::styled(tr!("+ new worktree", "+ nova worktree"), Style::new().fg(Color::Green).bold())),
        Line::from(Span::styled("  n · enter", Style::new().dim())),
    ]);
    let items: Vec<ListItem> = std::iter::once(new_item)
        .chain(app.rows.iter().map(|r| ListItem::new(row_lines(app, r, width))))
        .collect();
    let list = List::new(items)
        .highlight_style(Style::new().bg(Color::Rgb(45, 50, 65)))
        .highlight_symbol("▌");
    f.render_stateful_widget(list, area, &mut app.list);
}

fn draw_help(f: &mut Frame, area: Rect) {
    let k = |s: &'static str| Span::styled(s, Style::new().fg(Color::Cyan).bold());
    let d = |s: &'static str| Span::styled(s, Style::new().dim());
    let lines = vec![
        Line::from(vec![k("enter"), d(" menu  "), k("tab"), d(tr!(" enter  ", " entra  ")), k("n"), d(tr!(" new", " nova"))]),
        Line::from(vec![k("t"), d(" shell  "), k("o"), d(" IDE  "), k("d"), d(tr!(" delete", " deleta"))]),
        Line::from(vec![k("w"), d(tr!(" next  ", " próxima  ")), k("q"), d(tr!(" quit  ", " sai  ")), k("Q"), d(tr!(" end", " fim"))]),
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
fn draw_menu(f: &mut Frame, app: &mut App, wt: &crate::git::Worktree, sel: usize) {
    let items = menu_items(wt);
    let screen = f.area();
    let h = (items.len() as u16 + 2).min(screen.height);
    let row = app.list.selected().unwrap_or(0).saturating_sub(app.list.offset()) as u16;
    let row_top = app.list_area.y + row * ITEM_HEIGHT;
    let below = row_top + ITEM_HEIGHT;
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
            let danger = matches!(item, crate::app::MenuItem::Delete);
            Line::from(vec![
                Span::styled(if selected { "▶ " } else { "  " }, base.fg(Color::Cyan)),
                Span::styled(format!("{}  ", item.key()), base.fg(Color::Cyan).bold()),
                Span::styled(
                    item.label(),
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
