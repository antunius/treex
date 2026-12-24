use crate::app::{Agent, App, Entry, MenuItem, Mode, Row, base_options, item_top, menu_items, menu_rows};
use crate::hooks::{ClaudeState, now_secs};
use crate::mascot::{self, Pose};
use crate::tmux::Kind;
use crate::tr;
use crate::util::{ago, truncate, truncate_middle, wrap};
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
    let bottom = bottom_lines(app, width, area.height);
    let msg = message_lines(app, width);
    // the first thing to go on a short screen
    let details_h = if matches!(app.mode, Mode::Normal) && app.selected().is_some() && area.height >= 18 { 3 } else { 0 };
    let [header, list, details, msg_area, bottom_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(details_h),
        Constraint::Length(msg.len() as u16),
        Constraint::Length(bottom.height()),
    ])
    .areas(area);

    draw_header(f, app, header);
    draw_list(f, app, list);
    if details_h > 0 {
        draw_details(f, app, details);
    }
    f.render_widget(Paragraph::new(msg), msg_area);
    bottom.render(f, bottom_area);

    app.menu_area = None;
    match app.mode.clone() {
        Mode::Menu { wt, agent, has_agent, sel } => draw_menu(f, app, &wt, agent, has_agent, sel),
        Mode::Help => draw_help(f, app.cfg.jump_key()),
        Mode::NewBase { input, branches, sel, .. } => {
            let (offset, visible) = base_window(base_options(&branches, &input).len(), sel, area.height);
            // + 1: the title rule
            let y = bottom_area.y + 1 + BASE_OPTIONS_LINE as u16;
            app.base_area = Rect { y, height: visible as u16, ..bottom_area };
            app.base_offset = offset;
        }
        _ => {}
    }
}

/// Repo name, worktree count, and how many agents are waiting (`1!`), done but unseen
/// (`1●`) and working (`1⠹`).
fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let agents = || app.rows.iter().flat_map(|r| r.agents.iter().map(move |a| (r, a)));
    let count = |f: fn(ClaudeState) -> bool| agents().filter(|(_, a)| a.live_state().is_some_and(f)).count();
    let (waiting, working) = (count(ClaudeState::blocked), count(|s| s == ClaudeState::Working));
    let unseen = agents().filter(|(r, a)| app.unseen(&r.wt.path, a)).count();
    let total = app.rows.len();
    let count_wt = if app.filter.is_empty() { format!("  {total} wt") } else { format!("  {}/{total} wt", app.matches()) };
    // room for every counter: "  9/9 wt" + " 9!" + " 9●" + " 9⠹"
    let room = (area.width as usize).saturating_sub(10 + count_wt.chars().count());
    let mut head = vec![
        Span::styled(format!(" {}", truncate(&app.repo_name, room)), ACCENT.bold()),
        Span::styled(count_wt, DIM),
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
    FRAMES[(now_ms() / 100) as usize % FRAMES.len()]
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Whether worktree rows get the mascot instead of the one-column icon.
fn with_mascot(app: &App, width: usize) -> bool {
    app.cfg.mascot && width >= mascot::MIN_LIST_WIDTH
}

/// Columns before a worktree's name: the mascot, or the icon.
fn gutter(app: &App, width: usize) -> usize {
    if with_mascot(app, width) { mascot::WIDTH } else { 2 }
}

/// Icon for an agent (None = no agent running).
fn state_icon(agent: Option<&Agent>, unseen: bool) -> Span<'static> {
    let Some(a) = agent.filter(|a| a.running) else {
        return Span::styled("○ ", DIM);
    };
    match a.state {
        Some(ClaudeState::Working) => Span::styled(format!("{} ", spinner()), Style::new().fg(Color::Yellow)),
        Some(s) if s.blocked() => Span::styled("! ", Style::new().fg(Color::Red).bold()),
        Some(ClaudeState::Done) if unseen => Span::styled("● ", Style::new().fg(Color::Green).bold()),
        Some(ClaudeState::Done) | Some(ClaudeState::Idle) => Span::styled("● ", Style::new().fg(Color::Green).dim()),
        Some(_) => Span::styled("○ ", DIM),
        // claude started without the hooks (older pane): running, state unknown
        None => Span::styled("● ", Style::new().fg(Color::Blue).dim()),
    }
}

/// Seconds since the agent's state last changed, for the states where it matters.
fn state_age(agent: &Agent) -> Option<u64> {
    match agent.live_state()? {
        ClaudeState::Idle | ClaudeState::Exited => None,
        _ => agent.state_at.map(|t| now_secs().saturating_sub(t)),
    }
}

fn age_style(agent: &Agent) -> Style {
    match agent.live_state() {
        Some(s) if s.blocked() => Style::new().fg(Color::Red),
        Some(ClaudeState::Working) => Style::new().fg(Color::Yellow).dim(),
        _ => DIM,
    }
}

/// `text` padded so that `age` lands at the right edge of `room` columns.
fn with_age(text: String, room: usize, age: &str) -> (String, String) {
    if age.is_empty() {
        return (truncate_middle(&text, room), String::new());
    }
    let room = room.saturating_sub(age.chars().count() + 1);
    let text = truncate_middle(&text, room);
    let pad = room.saturating_sub(text.chars().count()) + 1;
    (text, " ".repeat(pad))
}

/// Why the agent needs the user, in a few words. None when it doesn't, or was already seen.
fn reason(agent: &Agent, unseen: bool) -> Option<String> {
    agent.live_state().filter(|s| s.blocked() || unseen).map(ClaudeState::describe)
}

/// What an agent that needs the user said (quoted) or wants to run.
fn note_line(agent: &Agent, unseen: bool, indent: &str, width: usize) -> Option<Line<'static>> {
    reason(agent, unseen).filter(|_| !agent.note.is_empty())?;
    let note = if agent.live_state() == Some(ClaudeState::Waiting) { agent.note.clone() } else { format!("“{}”", agent.note) };
    // 1 col for the selection bar
    let room = width.saturating_sub(1 + indent.chars().count());
    Some(Line::styled(format!("{indent}{}", truncate(&note, room)), DIM))
}

/// Columns for a worktree's name: selection bar, gutter, " ◀" and the age take the rest.
fn name_room(gutter: usize, is_shown: bool, age: &str, width: usize) -> usize {
    let age = if age.is_empty() { 0 } else { age.chars().count() + 1 };
    width.saturating_sub(1 + gutter + if is_shown { 2 } else { 0 } + age)
}

fn is_shown(app: &App, row: &Row) -> bool {
    app.shown.as_ref().is_some_and(|(p, _)| p == &row.wt.path)
}

fn row_lines(app: &App, row: &Row, selected: bool, width: usize) -> Vec<Line<'static>> {
    let is_shown = is_shown(app, row);
    let lead = row.lead_agent();
    let unseen = app.row_unseen(row);
    let blocked = lead.and_then(Agent::live_state).is_some_and(ClaudeState::blocked);
    let mut name_style = Style::new();
    if is_shown {
        name_style = ACCENT.bold();
    } else if unseen || blocked {
        name_style = name_style.bold();
    }
    if selected {
        name_style = name_style.patch(SELECTED).bold();
    }
    let age = lead.and_then(state_age).map(ago).unwrap_or_default();
    let (name, pad) = with_age(row.wt.name(), name_room(gutter(app, width), is_shown, "", width), &age);
    let [icon1, icon2] = if with_mascot(app, width) {
        mascot::spans(lead.and_then(|a| Pose::of(a.state, unseen)), now_ms())
    } else {
        [state_icon(lead, unseen), Span::raw("  ")]
    };
    let line1 = Line::from(vec![
        icon1,
        Span::styled(name, name_style),
        Span::styled(if is_shown { " ◀" } else { "" }, ACCENT),
        Span::raw(pad),
        Span::styled(age, lead.map(age_style).unwrap_or_default()),
    ]);

    // Second line: only what is out of the ordinary. A clean, idle worktree stays quiet.
    let mut parts: Vec<Span> = Vec::new();
    // with several agents, each reason is on the agent's own row
    let several = row.agents.len() > 1;
    if let Some((a, why)) = lead.filter(|_| !several).and_then(|a| Some((a, reason(a, unseen)?))) {
        let style = if a.live_state() == Some(ClaudeState::Done) { Style::new().fg(Color::Green) } else { DANGER };
        parts.push(Span::styled(why, style));
    }
    if row.wt.prunable {
        parts.push(Span::styled(tr!("folder missing"), DANGER));
    } else if row.agents.first().is_some_and(|a| !a.running) && !several {
        parts.push(Span::styled(if selected { tr!("exited · R restarts") } else { tr!("exited") }, DIM));
    }
    if several {
        let running = row.agents.iter().filter(|a| a.running).count();
        parts.push(Span::styled(tr!("{}/{} agents", running, row.agents.len()), Style::new().fg(Color::Green)));
    }
    if let Some(s) = &row.status {
        if s.changed > 0 {
            parts.push(Span::styled(format!("{}M", s.changed), Style::new().fg(Color::Yellow)));
        }
        if let Some(base) = s.base.as_ref().filter(|_| s.base_ahead > 0 || s.base_behind > 0) {
            parts.push(Span::styled(
                format!("{}{}", truncate(base, 10), counts("↑", s.base_ahead, "↓", s.base_behind)),
                Style::new().fg(Color::Blue),
            ));
        }
        if s.ahead > 0 || s.behind > 0 {
            parts.push(Span::styled(counts("⇡", s.ahead, "⇣", s.behind), Style::new().fg(Color::Magenta)));
        }
    }
    if row.wt.branch.is_none() {
        parts.push(Span::styled(tr!("no branch"), DIM));
    } else if row.wt.is_main && !matches!(row.wt.name().as_str(), "main" | "master") {
        parts.push(Span::styled(tr!("primary"), DIM));
    }
    if row.shell {
        parts.push(Span::styled("$", DIM));
    }
    if parts.is_empty() && selected && row.agents.is_empty() {
        parts.push(Span::styled(tr!("enter starts claude"), DIM));
    }
    let mut line2 = vec![icon2];
    for (i, p) in parts.into_iter().enumerate() {
        if i > 0 {
            line2.push(Span::raw(" "));
        }
        line2.push(p);
    }
    vec![line1, Line::from(line2)]
}

/// `↑2↓1`, leaving out zeros.
fn counts(up: &str, a: u32, down: &str, b: u32) -> String {
    let one = |sign: &str, n: u32| if n > 0 { format!("{sign}{n}") } else { String::new() };
    one(up, a) + &one(down, b)
}

/// One line under a worktree for each of its agents: `├ ⠹ 2 ✳ task title ◀ 1m`.
fn agent_line(agent: &Agent, last: bool, is_shown: bool, unseen: bool, selected: bool, width: usize) -> Line<'static> {
    let branch = if last { "  └ " } else { "  ├ " };
    let n = agent.kind.agent().unwrap_or(1).to_string();
    let mut num_style = ACCENT;
    if is_shown || unseen {
        num_style = num_style.bold();
    }
    if selected {
        num_style = num_style.patch(SELECTED).bold();
    }
    let suffix = if is_shown { " ◀" } else { "" };
    let used = 1 + 4 + 2 + n.chars().count() + 1 + suffix.chars().count();
    let why = reason(agent, unseen);
    let what_style = if why.is_some() {
        age_style(agent).not_dim()
    } else if agent.name.is_empty() {
        DIM
    } else {
        Style::new()
    };
    let why = why.or_else(|| (!agent.running).then(|| tr!("exited")));
    let what = match (agent.name.as_str(), why) {
        ("", why) => why.unwrap_or_else(|| agent.title.clone()),
        (name, Some(why)) => format!("{} · {why}", truncate_middle(name, 12)),
        (name, None) => name.to_string(),
    };
    let age = state_age(agent).map(ago).unwrap_or_default();
    let room = width.saturating_sub(used);
    // `name · reason` reads better cut at the end than in the middle
    let what = if agent.name.is_empty() { what } else { truncate(&what, room.saturating_sub(age.chars().count() + 1)) };
    let (what, pad) = with_age(what, room, &age);
    Line::from(vec![
        Span::styled(branch, DIM),
        state_icon(Some(agent), unseen),
        Span::styled(n, num_style),
        Span::raw(" "),
        Span::styled(what, what_style),
        Span::styled(suffix, ACCENT),
        Span::raw(pad),
        Span::styled(age, age_style(agent)),
    ])
}

/// Spelled-out status of the selected worktree (and agent), above the help.
fn draw_details(f: &mut Frame, app: &App, area: Rect) {
    let Some(row) = app.selected() else { return };
    let w = area.width as usize;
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
    let name = agent.map(|a| truncate_middle(&a.label(), 16)).unwrap_or_else(|| "claude".into());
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
        Some(s) if s.blocked() => DANGER,
        Some(ClaudeState::Working) => Style::new().fg(Color::Yellow),
        _ => DIM,
    };
    let lines = vec![
        Line::from(Span::styled("─".repeat(w), DIM)),
        Line::from(Span::styled(truncate(&git_line, w), DIM)),
        Line::from(Span::styled(truncate(&claude_line, w), claude_style)),
    ];
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_list(f: &mut Frame, app: &mut App, area: Rect) {
    app.list_area = area;
    let width = area.width as usize;
    let selected = app.list.selected();
    let app_ref: &App = app;
    // (lines, note) of each entry
    let mut blocks: Vec<(Vec<Line>, Option<Line>)> = Vec::new();
    for (e, entry) in app_ref.entries.iter().enumerate() {
        let is_selected = selected == Some(e);
        blocks.push(match *entry {
            Entry::New => {
                let style = Style::new().fg(Color::Green);
                let style = if is_selected { style.patch(SELECTED).bold() } else { style };
                (vec![Line::from(vec![Span::styled(tr!("+ new worktree"), style), Span::styled("  n", DIM)])], None)
            }
            Entry::Wt(i) => {
                let row = &app_ref.rows[i];
                let note = match row.agents.as_slice() {
                    [a] => note_line(a, app_ref.unseen(&row.wt.path, a), "  ", width),
                    _ => None,
                };
                (row_lines(app_ref, row, is_selected, width), note)
            }
            Entry::Agent(i, kind) => {
                let row = &app_ref.rows[i];
                let pos = row.agents.iter().position(|a| a.kind == kind).unwrap_or(0);
                let agent = &row.agents[pos];
                let last = pos + 1 == row.agents.len();
                let shown = app_ref.shown.as_ref().is_some_and(|(p, k)| *p == row.wt.path && *k == kind);
                let unseen = app_ref.unseen(&row.wt.path, agent);
                let note = note_line(agent, unseen, if last { "      " } else { "  │   " }, width);
                (vec![agent_line(agent, last, shown, unseen, is_selected, width)], note)
            }
        });
    }
    // Notes are the first thing to go when the list doesn't fit; the selected item keeps its own.
    let show = app_ref.cfg.show_last_text;
    let full: usize = blocks.iter().map(|(l, n)| l.len() + n.is_some() as usize).sum();
    let roomy = full <= area.height as usize;
    let items: Vec<ListItem> = blocks
        .into_iter()
        .enumerate()
        .map(|(e, (mut lines, note))| {
            lines.extend(note.filter(|_| show && (roomy || selected == Some(e))));
            ListItem::new(lines)
        })
        .collect();
    let nothing = app_ref.entries.len() == 1 && !app_ref.filter.is_empty();
    app.heights = items.iter().map(|i| i.height() as u16).collect();
    f.render_stateful_widget(List::new(items).highlight_symbol("▌"), area, &mut app.list);
    if nothing && area.height > 2 {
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
    let age = row.lead_agent().and_then(state_age).map(ago).unwrap_or_default();
    let name = row.wt.name();
    if name.chars().count() <= name_room(gutter(app, width), is_shown(app, row), &age, width) {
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

fn bottom_lines(app: &App, width: usize, height: u16) -> Bottom {
    match &app.mode {
        Mode::Normal | Mode::Menu { .. } | Mode::Help => Bottom { title: None, lines: key_hints(app.has_target_agent()) },
        Mode::Filter => input(tr!("filter"), None, &app.filter, tr!("enter keeps · esc clears"), width),
        Mode::NewBranch(text) => input(tr!("new worktree: branch"), None, text, tr!("enter next · esc cancels"), width),
        Mode::NewBase { branch, input: text, branches, sel } => {
            let hint = tr!("↑↓ enter · type to filter · esc cancels");
            let mut bottom = input(tr!("base branch"), Some(branch), text, hint, width);
            let options = base_options(branches, text);
            let rows = options.iter().enumerate().map(|(i, b)| {
                let name = truncate_middle(b, width.saturating_sub(2));
                if i == *sel { Line::styled(format!("▶ {name}"), SELECTED) } else { Line::raw(format!("  {name}")) }
            });
            let (offset, visible) = base_window(options.len(), *sel, height);
            let at = BASE_OPTIONS_LINE;
            bottom.lines.splice(at..at, rows.skip(offset).take(visible));
            bottom
        }
        Mode::ConfirmDelete { wt, risks, force } => {
            let hint = if *force { tr!("D deletes anyway · esc cancels") } else { tr!("y deletes · esc cancels") };
            confirm(tr!("delete {}?", wt.name()), risks, hint, width)
        }
        Mode::ConfirmBranch(b) => {
            confirm(tr!("delete branch {} too?", b), &[], tr!("y deletes · D forces · esc keeps"), width)
        }
        Mode::ConfirmClose(wt, agent) => confirm(
            tr!("close {} in {}? it is still running", app.agent_label(&wt.path, *agent), wt.name()),
            &[],
            tr!("y closes · esc cancels"),
            width,
        ),
        Mode::Rename { agent, input: text, .. } => {
            input(tr!("rename {}", agent.label()), None, text, tr!("enter saves · empty resets · esc cancels"), width)
        }
        Mode::ConfirmQuitAll => {
            let n = app.rows.iter().flat_map(|r| &r.agents).filter(|a| a.running).count();
            let risks = if n > 0 { vec![tr!("claudes that will be closed: {}", n)] } else { Vec::new() };
            confirm(tr!("quit everything?"), &risks, tr!("y quits · esc cancels"), width)
        }
    }
}

/// The base picker's options go below the new branch's name and the typed text.
const BASE_OPTIONS_LINE: usize = 2;

/// (first visible option, how many are visible) in the base picker, which leaves about a third
/// of the screen to the worktree list.
fn base_window(options: usize, sel: usize, height: u16) -> (usize, usize) {
    // title, branch, input and up to two lines of hint
    let visible = options.min((height as usize * 2 / 3).saturating_sub(5).max(1));
    ((sel + 1).saturating_sub(visible), visible)
}

/// `agent`: the selected item has an agent to close or rename.
fn key_hints(agent: bool) -> Vec<Line<'static>> {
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
    let mut lines = vec![
        line(&[("enter", "claude".into()), ("m", tr!("menu")), ("n", tr!("new"))]),
        line(&[("t", tr!("shell")), ("a", tr!("new agent"))]),
        line(&[("w", tr!("next")), ("/", tr!("filter")), ("?", tr!("help"))]),
        line(&[("q", tr!("detach")), ("Q", tr!("quit all"))]),
    ];
    if agent {
        lines.insert(2, line(&[("x", tr!("close")), ("e", tr!("rename agent"))]));
    }
    lines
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
fn draw_menu(f: &mut Frame, app: &mut App, wt: &crate::git::Worktree, agent: Kind, has_agent: bool, sel: usize) {
    let screen = f.area();
    let items = menu_items(wt, has_agent);
    let rows = menu_rows(&items, sel, screen.height.saturating_sub(2) as usize);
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
    let name = truncate_middle(&app.agent_label(&wt.path, agent), 14);
    let lines: Vec<Line> = rows
        .iter()
        .map(|row| {
            let Some(item) = row else { return Line::styled("─".repeat(inner), DIM) };
            let selected = items.get(sel) == Some(item);
            let mut label = if matches!(item, MenuItem::Delete | MenuItem::CloseAgent) { DANGER } else { Style::new() };
            if selected {
                label = label.patch(SELECTED).bold();
            }
            Line::from(vec![
                Span::styled(if selected { "▌" } else { " " }, ACCENT),
                Span::styled(format!("{}  ", item.key()), ACCENT.bold()),
                Span::styled(item.label(&name), label),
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
    let key = |k: &str, label: String| entry(k, ACCENT.bold(), label);
    let mut lines = vec![
        head(tr!("keys")),
        key("enter", tr!("enter claude")),
        key("tab", tr!("last used pane")),
        key("m", tr!("actions menu")),
        key("t", tr!("claude / shell")),
        key("a x", tr!("new / close agent")),
        key("e", tr!("rename agent")),
        key("w", tr!("next waiting")),
        key(jump_key, tr!("same, anywhere")),
        key("/", tr!("filter list")),
        key("r", tr!("refresh")),
        key("q", tr!("detach, keep running")),
        head(tr!("states")),
        entry("!", DANGER.bold(), tr!("blocked, needs you")),
        entry("●", Style::new().fg(Color::Green).bold(), tr!("finished, not seen")),
        entry("⠹", Style::new().fg(Color::Yellow), tr!("working")),
        entry("○", DIM, tr!("no claude running")),
        entry("◀", ACCENT, tr!("on the right")),
        entry("3M", Style::new().fg(Color::Yellow), tr!("changed files")),
        entry("↑2 ↓1", Style::new().fg(Color::Blue), tr!("ahead / behind base")),
        entry("⇡2 ⇣1", Style::new().fg(Color::Magenta), tr!("ahead / behind origin")),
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

    fn agent(state: ClaudeState, note: &str) -> Agent {
        Agent {
            kind: Kind::Claude(1),
            name: String::new(),
            running: true,
            title: "✳ Fix login".into(),
            state: Some(state),
            state_at: Some(now_secs() - 240),
            note: note.into(),
            pane: "%1".into(),
        }
    }

    #[test]
    fn notes_only_for_agents_that_need_the_user() {
        let note = |a: &Agent, unseen| note_line(a, unseen, "  ", 30).map(|l| l.to_string());
        let ask = agent(ClaudeState::Waiting, "Bash: cargo publish --dry-run --verbose");
        assert_eq!(note(&ask, false).unwrap(), "  Bash: cargo publish --dry-…");
        let done = agent(ClaudeState::Done, "All green.");
        assert_eq!(note(&done, true).unwrap(), "  “All green.”");
        assert_eq!(note(&done, false), None);
        assert_eq!(note(&agent(ClaudeState::Working, "old"), false), None);
    }

    #[test]
    fn agent_rows_say_why_and_fit() {
        let line = agent_line(&agent(ClaudeState::Waiting, ""), true, true, false, true, 30);
        assert!(line.to_string().contains("needs per") && line.to_string().ends_with("4m"), "{line}");
        assert!(line.width() <= 29);
        let line = agent_line(&agent(ClaudeState::Working, ""), false, false, false, false, 30);
        assert!(line.to_string().contains("✳ Fix login"), "{line}");
        // a name replaces the title and stays next to the reason
        let named = |state| Agent { name: "api".into(), ..agent(state, "") };
        let line = agent_line(&named(ClaudeState::Working), false, false, false, false, 30);
        assert!(line.to_string().contains("1 api") && !line.to_string().contains("Fix"), "{line}");
        let line = agent_line(&named(ClaudeState::Waiting), false, false, false, false, 30);
        assert!(line.to_string().contains("api · needs") && line.width() <= 29, "{line}");
    }

    #[test]
    fn footer_offers_close_and_rename_only_with_an_agent() {
        let text = |agent| key_hints(agent).iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n");
        assert!(text(true).contains("x close  e rename agent"));
        assert!(!text(false).contains("rename"));
        assert!(key_hints(true).iter().all(|l| l.width() <= 30));
    }

    #[test]
    fn prompts_fit_the_sidebar() {
        let q = tr!("delete {}?", "feat/checkout-payment-retry-backoff-v2-final");
        let b = confirm(q, &[tr!("uncommitted files lost: {}", 3)], tr!("y deletes · esc cancels"), 30);
        assert!(b.lines.iter().all(|l| l.width() <= 30));
    }
}
