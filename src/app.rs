use crate::config::Config;
use crate::tr;
use crate::git::{self, Status, Worktree};
use crate::launch;
use crate::agent::{self, Agent, Reason};
use crate::tmux::Kind;
use crate::util::{elapsed, truncate_middle};
use crate::workspace::Workspace;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::widgets::ListState;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const SHOW_DEBOUNCE: Duration = Duration::from_millis(150);
const REFRESH_EVERY: Duration = Duration::from_secs(3);
/// Agent states change faster than git status and are cheap to read.
const AGENTS_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct Row {
    pub wt: Worktree,
    pub status: Option<Status>,
    pub claude: Agent,
    /// When `claude` got into this state (unix seconds, 0 = unknown).
    pub since: u64,
    /// What claude last said or asked.
    pub note: String,
    pub shell: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Claude,
    Shell,
    Ide,
    Pull,
    Fetch,
    RestartClaude,
    CopyPath,
    Finder,
    Delete,
}

impl MenuItem {
    pub fn key(self) -> char {
        match self {
            MenuItem::Claude => 'c',
            MenuItem::Shell => 's',
            MenuItem::Ide => 'o',
            MenuItem::Pull => 'p',
            MenuItem::Fetch => 'f',
            MenuItem::RestartClaude => 'R',
            MenuItem::CopyPath => 'y',
            MenuItem::Finder => 'F',
            MenuItem::Delete => 'd',
        }
    }
    pub fn label(self) -> String {
        match self {
            MenuItem::Claude => tr!("Enter claude"),
            MenuItem::Shell => tr!("Open shell"),
            MenuItem::Ide => tr!("Open in IDE"),
            MenuItem::Pull => tr!("Pull (origin)"),
            MenuItem::Fetch => tr!("Fetch"),
            MenuItem::RestartClaude => tr!("Restart claude"),
            MenuItem::CopyPath => tr!("Copy path"),
            MenuItem::Finder => tr!("Open in Finder"),
            MenuItem::Delete => tr!("Delete worktree"),
        }
    }
}

/// Actions offered for a worktree.
pub fn menu_items(wt: &Worktree) -> Vec<MenuItem> {
    use MenuItem::*;
    if wt.prunable {
        return vec![Delete];
    }
    let mut v = vec![Claude, Shell, Ide, Pull, Fetch, CopyPath, Finder, RestartClaude];
    if !wt.is_main {
        v.push(Delete);
    }
    v
}

/// Menu lines for `wt` in at most `height` rows: `None` is a separator between groups
/// (navigate, sync, path, destructive). Separators go first when space is short, then
/// the list scrolls to keep `sel` visible.
pub fn menu_rows(wt: &Worktree, sel: usize, height: usize) -> Vec<Option<MenuItem>> {
    use MenuItem::*;
    let items = menu_items(wt);
    let mut rows = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 && matches!(item, Pull | CopyPath | RestartClaude) {
            rows.push(None);
        }
        rows.push(Some(*item));
    }
    if rows.len() <= height {
        return rows;
    }
    let start = (sel + 1).saturating_sub(height);
    items.into_iter().skip(start).take(height).map(Some).collect()
}

/// First line of item `index` inside the list area, when the list is scrolled by `offset`.
pub fn item_top(index: usize, offset: usize, heights: &[u16]) -> u16 {
    heights.iter().take(index).skip(offset).sum()
}

/// List index under screen row `y`, or None outside `area` or past the last item.
pub fn row_at(y: u16, area: Rect, offset: usize, heights: &[u16]) -> Option<usize> {
    if y < area.y || y >= area.y + area.height {
        return None;
    }
    let mut line = y - area.y;
    for (i, h) in heights.iter().enumerate().skip(offset) {
        if line < *h {
            return Some(i);
        }
        line -= h;
    }
    None
}

/// Why an agent waits, in a few words.
pub fn reason_label(agent: Agent) -> String {
    match agent {
        Agent::Waiting(Reason::Permission) => tr!("needs permission"),
        Agent::Waiting(Reason::Question) => tr!("asks you"),
        Agent::Waiting(Reason::Failed) => tr!("hit an error"),
        Agent::Waiting(Reason::Done) => tr!("finished"),
        _ => String::new(),
    }
}

/// Time since `since`, empty when unknown.
pub fn waited(since: u64) -> String {
    if since == 0 { String::new() } else { elapsed(agent::now().saturating_sub(since)) }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    Menu { wt: Worktree, sel: usize },
    NewBranch(String),
    NewBase { branch: String, input: String },
    /// `risks`: what goes away with the worktree. `force`: it has uncommitted changes.
    ConfirmDelete { wt: Worktree, risks: Vec<String>, force: bool },
    ConfirmBranch(String),
    ConfirmQuitAll,
    /// Typing into `App::filter`.
    Filter,
    Help,
}

/// (label for the message, result) of a background git job.
type JobResult = (String, Result<String, String>);

pub struct App {
    pub cfg: Config,
    pub root: PathBuf,
    pub repo_name: String,
    pub ws: Workspace,
    /// Worktrees matching `filter`.
    pub rows: Vec<Row>,
    all_rows: Vec<Row>,
    pub filter: String,
    /// Index 0 is the "+ new worktree" item; worktree i is at index i + 1.
    pub list: ListState,
    pub mode: Mode,
    pub message: Option<(String, bool)>,
    /// What the right-hand slot currently shows.
    pub shown: Option<(PathBuf, Kind)>,
    /// Filled in by ui::draw, used for mouse hit-testing.
    pub list_area: Rect,
    /// Height of each list item, "+ new" included; filled in by ui::draw.
    pub heights: Vec<u16>,
    pub menu_area: Option<Rect>,
    pub menu_rows: Vec<Option<MenuItem>>,
    last_kind: HashMap<PathBuf, Kind>,
    pending_show: Option<Instant>,
    last_refresh: Instant,
    last_agents: Instant,
    window_width: Option<u16>,
    /// Alert currently in the tmux status bar.
    alert: String,
    /// A claude started waiting: the main loop rings the bell and clears this.
    pub ring: bool,
    jobs_tx: Sender<JobResult>,
    jobs_rx: Receiver<JobResult>,
    pub quit: bool,
}

impl App {
    pub fn new(cfg: Config, root: PathBuf, ws: Workspace) -> Self {
        let repo_name = root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let (jobs_tx, jobs_rx) = channel();
        let mut app = Self {
            cfg,
            root,
            repo_name,
            ws,
            rows: Vec::new(),
            all_rows: Vec::new(),
            filter: String::new(),
            list: ListState::default(),
            mode: Mode::Normal,
            message: None,
            shown: None,
            list_area: Rect::default(),
            heights: Vec::new(),
            menu_area: None,
            menu_rows: Vec::new(),
            last_kind: HashMap::new(),
            pending_show: None,
            last_refresh: Instant::now(),
            last_agents: Instant::now(),
            window_width: None,
            alert: String::new(),
            ring: false,
            jobs_tx,
            jobs_rx,
            quit: false,
        };
        app.window_width = app.ws.window_width();
        app.refresh();
        app.ring = false; // whoever was already waiting is not news
        // Reattaching: select whatever is already in the slot. Fresh start: select main.
        let idx = app
            .shown
            .as_ref()
            .and_then(|(p, _)| app.rows.iter().position(|r| &r.wt.path == p))
            .unwrap_or(0);
        app.list.select(Some(if app.rows.is_empty() { 0 } else { idx + 1 }));
        if app.shown.is_none() && !app.rows.is_empty() {
            app.pending_show = Some(Instant::now() - SHOW_DEBOUNCE);
        }
        app
    }

    fn sel_index(&self) -> usize {
        self.list.selected().unwrap_or(0)
    }

    /// True when the "+ new worktree" item is selected.
    pub fn on_new_item(&self) -> bool {
        self.sel_index() == 0
    }

    pub fn selected(&self) -> Option<&Row> {
        self.sel_index().checked_sub(1).and_then(|i| self.rows.get(i))
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), false));
    }

    fn error(&mut self, msg: impl std::fmt::Display) {
        self.message = Some((msg.to_string(), true));
    }

    /// Every worktree, ignoring the filter.
    pub fn total(&self) -> usize {
        self.all_rows.len()
    }

    /// How many claudes match `f`, ignoring the filter.
    pub fn count_agents(&self, f: impl Fn(Agent) -> bool) -> usize {
        self.all_rows.iter().filter(|r| f(r.claude)).count()
    }

    pub fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        let wts = match git::list_worktrees(&self.root) {
            Ok(w) => w,
            Err(e) => return self.error(e),
        };
        // Keep the known agent states, so refresh_agents() can tell who just started waiting.
        let known: HashMap<PathBuf, Agent> =
            self.all_rows.iter().map(|r| (r.wt.path.clone(), r.claude)).collect();
        self.all_rows = wts
            .into_iter()
            .map(|wt| Row {
                status: if wt.prunable { None } else { git::status(&wt.path).ok() },
                claude: known.get(&wt.path).copied().unwrap_or(Agent::NotStarted),
                since: 0,
                note: String::new(),
                shell: false,
                wt,
            })
            .collect();
        self.refresh_agents();
    }

    /// Re-read what tmux knows: agent states, open shells and the slot.
    fn refresh_agents(&mut self) {
        self.last_agents = Instant::now();
        let panes = self.ws.panes().unwrap_or_default();
        let find = |p: &PathBuf, k: Kind| {
            panes.iter().find(|x| x.kind == Some(k) && x.wt_path.as_ref() == Some(p))
        };
        let tui_window = panes.iter().find(|p| p.id == self.ws.tui_pane).map(|p| p.window.clone());
        let mut waiting: Vec<(u64, String, Agent)> = Vec::new();
        for r in &mut self.all_rows {
            let was_waiting = r.claude.is_waiting();
            let pane = find(&r.wt.path, Kind::Claude);
            (r.claude, r.since, r.note) =
                pane.map_or((Agent::NotStarted, 0, String::new()), |p| (p.agent(), p.since, p.note.clone()));
            // Looking right at it: nothing to announce.
            let watched = pane.is_some_and(|p| p.active && Some(&p.window) == tui_window.as_ref());
            if r.claude.is_waiting() && !watched {
                waiting.push((r.since, r.wt.name(), r.claude));
                self.ring |= !was_waiting;
            }
            r.shell = find(&r.wt.path, Kind::Shell).is_some();
        }
        self.set_alert(waiting);
        let shown_before = self.shown.take();
        self.shown = self
            .ws
            .slot()
            .ok()
            .flatten()
            .and_then(|s| Some((s.wt_path?, s.kind?)));
        if let Some((p, k)) = &self.shown {
            self.last_kind.insert(p.clone(), *k);
        }
        self.apply_filter();
        // The jump key swaps the slot from outside: bring the selection along.
        if let (true, Some((p, _))) = (shown_before.is_some(), self.shown.clone()) {
            if shown_before.is_some_and(|(b, _)| b != p) {
                self.select_path(&p);
            }
        }
    }

    /// Announce in the status bar who has waited the longest, visible from any pane.
    fn set_alert(&mut self, mut waiting: Vec<(u64, String, Agent)>) {
        waiting.sort();
        let alert = waiting.first().map_or(String::new(), |(_, name, agent)| {
            let more = if waiting.len() > 1 { format!(" +{}", waiting.len() - 1) } else { String::new() };
            let name = truncate_middle(name, 18);
            let key = tr!("{} goes", self.cfg.jump_key());
            // tmux expands `#` in the status bar
            format!("◆ {name} {}{more} · {key}", reason_label(*agent)).replace('#', "##")
        });
        if alert != self.alert && self.ws.tmux.set_session_option(&self.ws.session, "@treex_alert", &alert).is_ok() {
            self.alert = alert;
        }
    }

    /// Jump to the claude waiting the longest.
    fn jump(&mut self) {
        match self.ws.jump_next() {
            Ok(true) => self.refresh_agents(),
            Ok(false) => self.info(tr!("no other claude is waiting")),
            Err(e) => self.error(e),
        }
    }

    /// Rebuild `rows` from the filter, keeping the same worktree selected when it is still there.
    fn apply_filter(&mut self) {
        let selected = self.selected().map(|r| r.wt.path.clone());
        let needle = self.filter.to_lowercase();
        self.rows = self
            .all_rows
            .iter()
            .filter(|r| r.wt.name().to_lowercase().contains(&needle))
            .cloned()
            .collect();
        let Some(path) = selected else {
            return self.list.select(Some(self.sel_index().min(self.rows.len())));
        };
        match self.rows.iter().position(|r| r.wt.path == path) {
            Some(i) => self.list.select(Some(i + 1)),
            None => self.list.select(Some(self.sel_index().min(self.rows.len()))),
        }
    }

    fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.apply_filter();
        // Land on a match, not on "+ new worktree".
        if self.on_new_item() && !self.filter.is_empty() && !self.rows.is_empty() {
            self.list.select(Some(1));
        }
        self.pending_show = Some(Instant::now());
    }

    /// tmux scales both panes when the terminal is resized: restore the list's width.
    /// Dragging the border keeps the window width, so that is left alone.
    pub fn on_resize(&mut self) {
        let width = self.ws.window_width();
        if width != self.window_width {
            self.window_width = width;
            self.ws.fit_sidebar();
        }
    }

    /// Called every loop iteration.
    pub fn tick(&mut self) {
        while let Ok((label, res)) = self.jobs_rx.try_recv() {
            match res {
                Ok(out) => self.info(format!("{label}: {out}")),
                Err(e) => self.error(format!("{label}: {e}")),
            }
            self.refresh();
        }
        if let Some(t) = self.pending_show {
            if t.elapsed() >= SHOW_DEBOUNCE {
                self.pending_show = None;
                self.browse();
            }
        }
        if self.last_refresh.elapsed() >= REFRESH_EVERY {
            self.refresh();
        } else if self.last_agents.elapsed() >= AGENTS_EVERY {
            self.refresh_agents();
        }
    }

    /// Show the selected worktree if it already has a pane. Moving through the list never
    /// starts a claude; that takes an explicit action.
    fn browse(&mut self) {
        let Some(row) = self.selected() else { return };
        let has = |k: Kind| match k {
            Kind::Claude => row.claude != Agent::NotStarted,
            _ => row.shell,
        };
        let last = self.last_kind.get(&row.wt.path).copied().unwrap_or(Kind::Claude);
        if let Some(kind) = [last, last.other()].into_iter().find(|k| has(*k)) {
            self.show_selected(Some(kind));
        }
    }

    /// Put the selected worktree in the slot (kind None = last used, default claude).
    fn show_selected(&mut self, kind: Option<Kind>) -> bool {
        let Some(row) = self.selected().cloned() else { return false };
        // C-t toggles outside the TUI: remember what the slot shows before swapping it out.
        if let Ok(Some(s)) = self.ws.slot() {
            if let (Some(p), Some(k)) = (s.wt_path, s.kind) {
                self.last_kind.insert(p, k);
            }
        }
        if row.wt.prunable {
            self.error(tr!("prunable worktree: the folder no longer exists (d to remove)"));
            return false;
        }
        let kind = kind
            .or_else(|| self.last_kind.get(&row.wt.path).copied())
            .unwrap_or(Kind::Claude);
        match self.ws.show(&row.wt.path, &row.wt.name(), kind) {
            Ok(()) => {
                self.last_kind.insert(row.wt.path.clone(), kind);
                self.shown = Some((row.wt.path.clone(), kind));
                self.refresh_agents();
                true
            }
            Err(e) => {
                self.error(e);
                false
            }
        }
    }

    fn enter(&mut self, kind: Option<Kind>) {
        self.pending_show = None;
        if self.show_selected(kind) {
            if let Err(e) = self.ws.focus_slot() {
                self.error(e);
            }
        }
    }

    fn select_index(&mut self, i: usize) {
        let i = i.min(self.rows.len());
        if i != self.sel_index() {
            self.list.select(Some(i));
            // the "+" item has nothing to show: keep the slot as is
            self.pending_show = if i == 0 { None } else { Some(Instant::now()) };
        }
    }

    fn move_by(&mut self, delta: isize) {
        let next = (self.sel_index() as isize + delta).clamp(0, self.rows.len() as isize);
        self.select_index(next as usize);
    }

    fn select_path(&mut self, path: &Path) {
        if let Some(i) = self.rows.iter().position(|r| r.wt.path == path) {
            self.list.select(Some(i + 1));
        }
    }

    fn start_new(&mut self) {
        if !git::has_commits(&self.root) {
            return self.error(tr!(
                "this repository has no commits yet. Make the first commit before creating worktrees."
            ));
        }
        self.mode = Mode::NewBranch(String::new());
    }

    fn open_menu(&mut self) {
        if let Some(r) = self.selected().cloned() {
            self.mode = Mode::Menu { wt: r.wt, sel: 0 };
        }
    }

    /// Enter / click on the already selected list item: go to its claude, starting it if needed.
    fn activate(&mut self) {
        if self.on_new_item() {
            self.start_new();
        } else {
            self.enter(Some(Kind::Claude));
        }
    }

    /// Check what would be lost and ask, or refuse when git would.
    fn ask_delete(&mut self, wt: Worktree) -> Mode {
        // Decide on fresh data: the lock or the files may have changed since the last refresh.
        self.refresh();
        let wt = self.all_rows.iter().find(|r| r.wt.path == wt.path).map_or(wt, |r| r.wt.clone());
        if wt.is_main {
            self.error(tr!("the main worktree can't be deleted"));
            return Mode::Normal;
        }
        if wt.locked {
            self.error(tr!("{} is locked. Run `git worktree unlock` first", wt.name()));
            return Mode::Normal;
        }
        let agent = self.all_rows.iter().find(|r| r.wt.path == wt.path).map(|r| r.claude);
        let mut risks = Vec::new();
        match agent {
            Some(Agent::Working) => risks.push(tr!("claude is working and will be stopped")),
            Some(Agent::Open | Agent::Waiting(_)) => risks.push(tr!("its claude session will be closed")),
            _ => {}
        }
        let changed = if wt.prunable { 0 } else { git::status(&wt.path).map_or(0, |s| s.changed) };
        if changed > 0 {
            risks.push(tr!("uncommitted files lost: {}", changed));
        }
        if wt.branch.is_none() && !wt.prunable {
            let n = git::orphan_commits(&wt.path);
            if n > 0 {
                risks.push(tr!("commits on no branch, lost: {}", n));
            }
        }
        Mode::ConfirmDelete { wt, risks, force: changed > 0 }
    }

    fn spawn_job(&mut self, label: String, job: impl FnOnce() -> anyhow::Result<String> + Send + 'static) {
        self.info(format!("{label}…"));
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let res = job().map_err(|e| e.to_string());
            let _ = tx.send((label, res));
        });
    }

    /// Run a menu action on `wt`. Returns the next mode.
    fn run_item(&mut self, item: MenuItem, wt: Worktree) -> Mode {
        self.select_path(&wt.path);
        let name = wt.name();
        match item {
            MenuItem::Claude => self.enter(Some(Kind::Claude)),
            MenuItem::Shell => self.enter(Some(Kind::Shell)),
            MenuItem::Ide => match launch::open_ide(&self.cfg.ide, &wt.path) {
                Ok(()) => self.info(tr!("opening {} in the IDE…", name)),
                Err(e) => self.error(e),
            },
            MenuItem::Pull => {
                let (path, branch) = (wt.path.clone(), wt.branch.clone());
                self.spawn_job(format!("pull {name}"), move || git::pull(&path, branch.as_deref()));
            }
            MenuItem::Fetch => {
                let path = wt.path.clone();
                self.spawn_job(format!("fetch {name}"), move || git::fetch(&path));
            }
            MenuItem::RestartClaude => match self.ws.restart(&wt.path, &name, Kind::Claude) {
                Ok(_) => {
                    self.enter(Some(Kind::Claude));
                    self.info(tr!("claude restarted in {}", name));
                }
                Err(e) => self.error(e),
            },
            MenuItem::CopyPath => match launch::copy_to_clipboard(&wt.path.to_string_lossy()) {
                Ok(()) => self.info(tr!("path copied")),
                Err(e) => self.error(e),
            },
            MenuItem::Finder => {
                if let Err(e) = launch::open_finder(&wt.path) {
                    self.error(e);
                }
            }
            MenuItem::Delete => return self.ask_delete(wt),
        }
        Mode::Normal
    }

    pub fn on_mouse(&mut self, ev: MouseEvent) {
        match (&self.mode, ev.kind) {
            (Mode::Menu { wt, .. }, MouseEventKind::Down(MouseButton::Left)) => {
                let wt = wt.clone();
                let hit = self.menu_area.and_then(|a| {
                    let inside = ev.column >= a.x && ev.column < a.x + a.width && ev.row > a.y && ev.row < a.y + a.height - 1;
                    inside.then(|| (ev.row - a.y - 1) as usize)
                });
                self.mode = match hit.map(|i| self.menu_rows.get(i).copied().flatten()) {
                    Some(Some(item)) => self.run_item(item, wt),
                    // a separator: keep the menu open
                    Some(None) => return,
                    None => Mode::Normal,
                };
            }
            (Mode::Help, MouseEventKind::Down(_)) => self.mode = Mode::Normal,
            (Mode::Normal | Mode::Filter, MouseEventKind::Down(b @ (MouseButton::Left | MouseButton::Right))) => {
                if let Some(i) = row_at(ev.row, self.list_area, self.list.offset(), &self.heights) {
                    if i <= self.rows.len() {
                        self.message = None;
                        self.mode = Mode::Normal;
                        let changed = i != self.sel_index();
                        self.list.select(Some(i));
                        if b == MouseButton::Right {
                            self.open_menu();
                        } else if changed && i > 0 {
                            // first click looks, second one enters
                            self.pending_show = None;
                            self.browse();
                        } else {
                            self.activate();
                        }
                    }
                }
            }
            (Mode::Normal, MouseEventKind::ScrollDown) => self.move_by(1),
            (Mode::Normal, MouseEventKind::ScrollUp) => self.move_by(-1),
            _ => {}
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.mode = Mode::ConfirmQuitAll;
            return;
        }
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        self.mode = match mode {
            Mode::Normal => {
                self.on_normal_key(key);
                return;
            }
            Mode::Menu { wt, sel } => {
                let items = menu_items(&wt);
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Left | KeyCode::Char('h') => Mode::Normal,
                    KeyCode::Down | KeyCode::Char('j') => Mode::Menu { sel: (sel + 1) % items.len(), wt },
                    KeyCode::Up | KeyCode::Char('k') => {
                        Mode::Menu { sel: (sel + items.len() - 1) % items.len(), wt }
                    }
                    KeyCode::Enter => self.run_item(items[sel.min(items.len() - 1)], wt),
                    KeyCode::Char(c) => match items.iter().find(|i| i.key() == c) {
                        Some(&item) => self.run_item(item, wt),
                        None => Mode::Menu { wt, sel },
                    },
                    _ => Mode::Menu { wt, sel },
                }
            }
            Mode::NewBranch(mut input) => match key.code {
                KeyCode::Esc => Mode::Normal,
                KeyCode::Enter => {
                    let b = input.trim().to_string();
                    if !git::valid_branch_name(&self.root, &b) {
                        self.error(tr!("invalid branch name: '{}'", b));
                        Mode::NewBranch(input)
                    } else {
                        let base = git::default_branch(&self.root);
                        Mode::NewBase { branch: b, input: base }
                    }
                }
                KeyCode::Backspace => {
                    input.pop();
                    Mode::NewBranch(input)
                }
                KeyCode::Char(c) => {
                    input.push(c);
                    Mode::NewBranch(input)
                }
                _ => Mode::NewBranch(input),
            },
            Mode::NewBase { branch, mut input } => match key.code {
                KeyCode::Esc => Mode::Normal,
                KeyCode::Enter => {
                    self.create(&branch, input.trim());
                    Mode::Normal
                }
                KeyCode::Backspace => {
                    input.pop();
                    Mode::NewBase { branch, input }
                }
                KeyCode::Char(c) => {
                    input.push(c);
                    Mode::NewBase { branch, input }
                }
                _ => Mode::NewBase { branch, input },
            },
            Mode::ConfirmDelete { wt, risks, force } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('s') if !force => self.delete(&wt, false),
                KeyCode::Char('D') if force => self.delete(&wt, true),
                c if cancels(c) => Mode::Normal,
                _ => Mode::ConfirmDelete { wt, risks, force },
            },
            Mode::Filter => match key.code {
                KeyCode::Esc => {
                    self.set_filter(String::new());
                    Mode::Normal
                }
                KeyCode::Enter => Mode::Normal,
                KeyCode::Down => {
                    self.move_by(1);
                    Mode::Filter
                }
                KeyCode::Up => {
                    self.move_by(-1);
                    Mode::Filter
                }
                KeyCode::Backspace => {
                    let mut f = self.filter.clone();
                    f.pop();
                    self.set_filter(f);
                    Mode::Filter
                }
                KeyCode::Char(c) => {
                    self.set_filter(format!("{}{c}", self.filter));
                    Mode::Filter
                }
                _ => Mode::Filter,
            },
            Mode::Help => Mode::Normal,
            Mode::ConfirmBranch(branch) => match key.code {
                KeyCode::Char('y') | KeyCode::Char('s') | KeyCode::Char('D') => {
                    let force = key.code == KeyCode::Char('D');
                    match git::delete_branch(&self.root, &branch, force) {
                        Ok(()) => self.info(tr!("branch {} deleted", branch)),
                        Err(_) if !force => {
                            self.error(tr!("{} is not merged. D forces", branch));
                            return self.mode = Mode::ConfirmBranch(branch);
                        }
                        Err(e) => self.error(e),
                    }
                    Mode::Normal
                }
                c if cancels(c) => Mode::Normal,
                _ => Mode::ConfirmBranch(branch),
            },
            Mode::ConfirmQuitAll => match key.code {
                KeyCode::Char('y') | KeyCode::Char('s') => {
                    let _ = self.ws.tmux.kill_session(&self.ws.session);
                    self.quit = true;
                    Mode::Normal
                }
                c if cancels(c) => Mode::Normal,
                _ => Mode::ConfirmQuitAll,
            },
        };
    }

    fn on_normal_key(&mut self, key: KeyEvent) {
        self.message = None;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Home | KeyCode::Char('g') => self.select_index(0),
            KeyCode::End | KeyCode::Char('G') => self.select_index(self.rows.len()),
            KeyCode::Enter => self.activate(),
            KeyCode::Char('m') | KeyCode::Char(' ') => self.open_menu(),
            KeyCode::Char('/') => self.mode = Mode::Filter,
            KeyCode::Char('.') => self.jump(),
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Esc if !self.filter.is_empty() => self.set_filter(String::new()),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') if self.on_new_item() => self.start_new(),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.enter(None),
            KeyCode::Char('t') => {
                let path = self.selected().map(|r| r.wt.path.clone());
                let kind = match (&self.shown, path) {
                    (Some((p, k)), Some(sel)) if *p == sel => k.other(),
                    _ => Kind::Shell,
                };
                self.enter(Some(kind));
            }
            KeyCode::Char('c') => self.enter(Some(Kind::Claude)),
            KeyCode::Char('n') => self.start_new(),
            KeyCode::Char('q') => {
                if let Err(e) = self.ws.tmux.detach_session(&self.ws.session) {
                    self.error(e);
                }
            }
            KeyCode::Char('Q') => self.mode = Mode::ConfirmQuitAll,
            KeyCode::Char('r') => {
                self.refresh();
                self.info(tr!("refreshed"));
            }
            // The menu's letter shortcuts also work straight from the list.
            KeyCode::Char(c) => {
                if let Some(wt) = self.selected().map(|r| r.wt.clone()) {
                    if let Some(&item) = menu_items(&wt).iter().find(|i| i.key() == c) {
                        self.mode = self.run_item(item, wt);
                    }
                }
            }
            _ => {}
        }
    }

    fn create(&mut self, branch: &str, base: &str) {
        let dir = self.cfg.worktree_path(&self.root, branch);
        if dir.exists() {
            return self.error(tr!("already exists: {}", dir.display()));
        }
        let base = if base.is_empty() { "HEAD" } else { base };
        if let Err(e) = git::add_worktree(&self.root, &dir, branch, base) {
            return self.error(e);
        }
        let copied = git::copy_files(&self.root, &dir, &self.cfg.copy_files).unwrap_or_default();
        self.filter.clear();
        self.refresh();
        // git may report the canonical path; match on that.
        let canon = dir.canonicalize().unwrap_or(dir.clone());
        self.select_path(&canon);
        self.select_path(&dir);
        self.enter(Some(Kind::Claude));
        let extra = if copied.is_empty() { String::new() } else { format!(" (+{})", copied.join(", ")) };
        self.info(tr!("created {}{}", branch, extra));
    }

    fn delete(&mut self, wt: &Worktree, force: bool) -> Mode {
        // git first: if it refuses, the agent keeps running.
        let res = if wt.prunable {
            git::remove_worktree(&self.root, &wt.path, true).or_else(|_| {
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&self.root)
                    .args(["worktree", "prune"])
                    .status()
                    .map(|_| ())
                    .map_err(Into::into)
            })
        } else {
            git::remove_worktree(&self.root, &wt.path, force)
        };
        if res.is_ok() {
            let _ = self.ws.kill_worktree(&wt.path);
        }
        self.refresh();
        if self.shown.is_none() && !self.on_new_item() {
            self.pending_show = Some(Instant::now());
        }
        match res {
            Err(e) => {
                self.error(e);
                Mode::Normal
            }
            Ok(()) => {
                self.info(tr!("{} removed", wt.name()));
                match &wt.branch {
                    Some(b) => Mode::ConfirmBranch(b.clone()),
                    None => Mode::Normal,
                }
            }
        }
    }
}

/// Keys that dismiss a confirmation. Anything else is ignored, so a stray key does nothing.
fn cancels(key: KeyCode) -> bool {
    matches!(key, KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(is_main: bool, prunable: bool) -> Worktree {
        Worktree { path: "/x".into(), head: String::new(), branch: Some("b".into()), is_main, prunable, locked: false }
    }

    #[test]
    fn menu_hides_delete_on_main_and_prunable_only_deletes() {
        assert!(!menu_items(&wt(true, false)).contains(&MenuItem::Delete));
        assert_eq!(menu_items(&wt(false, false)).last(), Some(&MenuItem::Delete));
        assert_eq!(menu_items(&wt(false, true)), vec![MenuItem::Delete]);
    }

    #[test]
    fn menu_keys_are_unique() {
        let items = menu_items(&wt(false, false));
        let mut keys: Vec<char> = items.iter().map(|i| i.key()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), items.len());
        // and none clash with list-only keys
        for k in ['j', 'k', 'g', 'G', 'l', 't', 'n', 'q', 'Q', 'r', 'h', 'm', '/', '?', '.'] {
            assert!(!keys.contains(&k), "key {k} clashes");
        }
    }

    #[test]
    fn row_at_inverts_item_top() {
        let area = Rect::new(0, 1, 30, 10);
        let heights = [1, 2, 3, 2, 2, 3];
        assert_eq!(row_at(0, area, 0, &heights), None); // header line above the list
        assert_eq!(row_at(1, area, 0, &heights), Some(0));
        assert_eq!(row_at(6, area, 0, &heights), Some(2)); // third line of a waiting agent
        assert_eq!(row_at(5, area, 5, &heights), None); // past the last item
        assert_eq!(row_at(11, area, 0, &heights), None);
        for offset in [0, 1, 3] {
            for i in offset..offset + 3 {
                assert_eq!(row_at(area.y + item_top(i, offset, &heights), area, offset, &heights), Some(i));
            }
        }
    }

    #[test]
    fn menu_drops_separators_then_scrolls_when_short() {
        let w = wt(false, false);
        assert_eq!(menu_rows(&w, 0, 20).iter().filter(|r| r.is_none()).count(), 3);
        let tight = menu_rows(&w, 0, 9);
        assert!(tight.len() == 9 && tight.iter().all(Option::is_some));
        assert_eq!(menu_rows(&w, 8, 4).last(), Some(&Some(MenuItem::Delete)));
    }
}
