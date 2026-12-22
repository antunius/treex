use crate::app::{App, ITEM_HEIGHT, Mode, Row, base_options, menu_items};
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
    let bottom_h = match &app.mode {
        Mode::Normal | Mode::Menu { .. } => 3,
        // title + input + hint around the branches, leaving part of the worktree list visible
        Mode::NewBase { branches, input, .. } => {
            let n = base_options(branches, input).len().min(area.height as usize) as u16;
            (n + 3).min((area.height * 2 / 3).max(5))
        }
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
        Mode::Menu { wt, sel } => {
            let (wt, sel) = (wt.clone(), *sel);
            draw_help(f, bottom);
            draw_menu(f, app, &wt, sel);
        }
        Mode::NewBranch(input) => draw_input(f, bottom, &tr!("new worktree: branch"), input, &tr!("enter ok · esc cancels")),
        Mode::NewBase { branch, input, branches, sel } => {
            let title = tr!("{} from", branch);
            let (input, options, sel) = (input.clone(), base_options(branches, input), *sel);
            draw_base_picker(f, app, bottom, &title, &input, &options, sel);
        }
        Mode::ConfirmDelete(wt) => draw_confirm(f, bottom, &tr!("delete {}?", wt.name()), &tr!("y yes · any other key no")),
        Mode::ConfirmForce(wt) => draw_confirm(
            f,
            bottom,
            &tr!("{} has uncommitted changes!", wt.name()),
            &tr!("D forces · any other key cancels"),
        ),
        Mode::ConfirmBranch(b) => draw_confirm(f, bottom, &tr!("delete branch {} too?", b), &tr!("y yes · D forces · other no")),
        Mode::ConfirmQuitAll => draw_confirm(f, bottom, &tr!("quit ALL sessions (claudes)?"), &tr!("y yes · any other key no")),
    }
}

fn row_lines(row: &Row, shown: Option<&(std::path::PathBuf, Kind)>, width: usize) -> Vec<Line<'static>> {
    let is_shown = shown.map(|(p, _)| p == &row.wt.path).unwrap_or(false);
    let dot = if row.claude {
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
    vec![line1, Line::from(parts)]
}

fn draw_list(f: &mut Frame, app: &mut App, area: Rect) {
    app.list_area = area;
    let width = area.width as usize;
    let new_item = ListItem::new(vec![
        Line::from(Span::styled(tr!("+ new worktree"), Style::new().fg(Color::Green).bold())),
        Line::from(Span::styled("  n · enter", Style::new().dim())),
    ]);
    let items: Vec<ListItem> = std::iter::once(new_item)
        .chain(app.rows.iter().map(|r| ListItem::new(row_lines(r, app.shown.as_ref(), width))))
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
    ];
    f.render_widget(Paragraph::new(lines), area);
}

fn input_block(title: &str) -> Block<'static> {
    Block::new()
        .borders(Borders::TOP)
        .title(Span::styled(format!(" {title} "), Style::new().fg(Color::Yellow).bold()))
}

/// The typed text (its tail, when too long) with a cursor.
fn input_line(input: &str, width: u16) -> Line<'static> {
    let n = input.chars().count();
    let shown: String = input.chars().skip(n.saturating_sub(width.saturating_sub(3) as usize)).collect();
    Line::from(vec![Span::raw(" "), Span::raw(shown), Span::styled("█", Style::new().fg(Color::Yellow))])
}

/// Filter input with the matching base branches below it.
fn draw_base_picker(f: &mut Frame, app: &mut App, area: Rect, title: &str, input: &str, options: &[String], sel: usize) {
    let block = input_block(title);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [top, list, hint] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)]).areas(inner);
    f.render_widget(Paragraph::new(input_line(input, area.width)), top);

    let width = list.width.saturating_sub(2) as usize;
    let items = options.iter().map(|b| ListItem::new(truncate(b, width)));
    let widget = List::new(items)
        .highlight_style(Style::new().bg(Color::Rgb(45, 50, 65)))
        .highlight_symbol("▶ ");
    app.base_area = list;
    app.base_list.select(Some(sel));
    f.render_stateful_widget(widget, list, &mut app.base_list);

    f.render_widget(Paragraph::new(format!(" {}", tr!("↑↓ enter · type filters · esc"))).dim(), hint);
}

fn draw_input(f: &mut Frame, area: Rect, title: &str, input: &str, hint: &str) {
    let block = input_block(title);
    let lines = vec![
        input_line(input, area.width),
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
