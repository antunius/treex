use crate::config::Config;
use crate::tr;
use crate::git::{self, Status, Worktree};
use crate::hooks::{ClaudeState, now_secs};
use crate::launch;
use crate::tmux::{Kind, MAIN_AGENT};
use crate::util::truncate_middle;
use crate::workspace::Workspace;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::widgets::ListState;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const SHOW_DEBOUNCE: Duration = Duration::from_millis(150);
/// Worktree list + panes, agent states included (cheap: two commands).
const REFRESH_EVERY: Duration = Duration::from_secs(1);
/// git status of every worktree, in a background thread.
const STATUS_EVERY: Duration = Duration::from_secs(3);

/// One claude agent of a worktree.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub kind: Kind,
    /// Name the user gave it, empty when none.
    pub name: String,
    pub running: bool,
    /// Terminal title claude set (its current task), may be empty.
    pub title: String,
    /// State reported by the claude hooks, and when it changed (unix secs).
    pub state: Option<ClaudeState>,
    pub state_at: Option<u64>,
    /// What claude last said or asked.
    pub note: String,
    /// tmux pane id.
    pub pane: String,
}

impl Agent {
    /// The user's name for it, else `claude 2`.
    pub fn label(&self) -> String {
        if self.name.is_empty() { self.kind.label() } else { self.name.clone() }
    }

    /// The hook state, unless claude is no longer running.
    pub fn live_state(&self) -> Option<ClaudeState> {
        if self.running { self.state } else { None }
    }
}

/// How much an agent's state needs the user: higher first.
fn urgency(s: Option<ClaudeState>) -> u8 {
    match s {
        Some(s) if s.blocked() => 4,
        Some(ClaudeState::Working) => 3,
        Some(ClaudeState::Done) => 2,
        Some(ClaudeState::Idle) => 1,
        _ => 0,
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub wt: Worktree,
    pub status: Option<Status>,
    /// Claude agents, by number.
    pub agents: Vec<Agent>,
    pub shell: bool,
}

impl Row {
    pub fn claude_running(&self) -> bool {
        self.agents.iter().any(|a| a.running)
    }

    /// The agent whose state the worktree row shows: the one that most needs the user.
    pub fn lead_agent(&self) -> Option<&Agent> {
        self.agents.iter().filter(|a| a.running).max_by_key(|a| urgency(a.live_state()))
    }
}

/// An item of the list on the left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    New,
    /// Worktree `rows[i]`.
    Wt(usize),
    /// Agent `kind` of worktree `rows[i]`, listed under it when it runs more than one.
    Agent(usize, Kind),
}

/// The list items for the `rows` whose name contains `filter`: "+ new", then each worktree
/// followed by its agents when it has two or more.
pub fn entries(rows: &[Row], filter: &str) -> Vec<Entry> {
    let filter = filter.to_lowercase();
    let mut v = vec![Entry::New];
    for (i, r) in rows.iter().enumerate() {
        if !r.wt.name().to_lowercase().contains(&filter) {
            continue;
        }
        v.push(Entry::Wt(i));
        if r.agents.len() > 1 {
            v.extend(r.agents.iter().map(|a| Entry::Agent(i, a.kind)));
        }
    }
    v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Claude,
    Shell,
    NewAgent,
    RenameAgent,
    CloseAgent,
    Ide,
    Pull,
    Fetch,
    RestartClaude,
    CopyPath,
    FileManager,
    Delete,
}

impl MenuItem {
    pub fn key(self) -> char {
        match self {
            MenuItem::Claude => 'c',
            MenuItem::Shell => 's',
            MenuItem::NewAgent => 'a',
            MenuItem::RenameAgent => 'e',
            MenuItem::CloseAgent => 'x',
            MenuItem::Ide => 'o',
            MenuItem::Pull => 'p',
            MenuItem::Fetch => 'f',
            MenuItem::RestartClaude => 'R',
            MenuItem::CopyPath => 'y',
            MenuItem::FileManager => 'F',
            MenuItem::Delete => 'd',
        }
    }
    /// `agent` is the name of the agent the claude items act on.
    pub fn label(self, agent: &str) -> String {
        match self {
            MenuItem::Claude => tr!("Enter {}", agent),
            MenuItem::Shell => tr!("Open shell"),
            MenuItem::NewAgent => tr!("New agent (in parallel)"),
            MenuItem::RenameAgent => tr!("Rename {}", agent),
            MenuItem::CloseAgent => tr!("Close {}", agent),
            MenuItem::Ide => tr!("Open in IDE"),
            MenuItem::Pull => tr!("Pull (origin)"),
            MenuItem::Fetch => tr!("Fetch"),
            MenuItem::RestartClaude => tr!("Restart {}", agent),
            MenuItem::CopyPath => tr!("Copy path"),
            MenuItem::FileManager => tr!("Open in file manager"),
            MenuItem::Delete => tr!("Delete worktree"),
        }
    }
}

/// Actions offered for a worktree. `has_agent`: the agent the menu targets exists.
pub fn menu_items(wt: &Worktree, has_agent: bool) -> Vec<MenuItem> {
    use MenuItem::*;
    if wt.prunable {
        return vec![Delete];
    }
    let mut v = vec![Claude, Shell, Ide, NewAgent, RestartClaude];
    if has_agent {
        v.extend([RenameAgent, CloseAgent]);
    }
    v.extend([Pull, Fetch, CopyPath, FileManager]);
    if !wt.is_main {
        v.push(Delete);
    }
    v
}

/// Menu lines in at most `height` rows: `None` is a separator between groups (open, agents,
/// worktree, delete). Separators go first when space is short, then the list scrolls to keep
/// `sel` visible.
pub fn menu_rows(items: &[MenuItem], sel: usize, height: usize) -> Vec<Option<MenuItem>> {
    use MenuItem::*;
    let mut rows = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 && matches!(item, NewAgent | Pull | Delete) {
            rows.push(None);
        }
        rows.push(Some(*item));
    }
    if rows.len() <= height {
        return rows;
    }
    let start = (sel + 1).saturating_sub(height);
    items.iter().skip(start).take(height).copied().map(Some).collect()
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

/// Bases offered while `input` is typed: the branches containing it (ignoring case), then the
/// text itself, so a tag or commit can still be used.
pub fn base_options(branches: &[String], input: &str) -> Vec<String> {
    let typed = input.trim();
    let needle = typed.to_lowercase();
    let mut v: Vec<String> = branches.iter().filter(|b| b.to_lowercase().contains(&needle)).cloned().collect();
    if !typed.is_empty() && !v.iter().any(|b| b == typed) {
        v.push(typed.to_string());
    }
    v
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    /// `agent`: the agent its claude items act on; `has_agent`: that agent exists.
    Menu { wt: Worktree, agent: Kind, has_agent: bool, sel: usize },
    NewBranch(String),
    /// Pick the base for `branch`: `input` filters `branches`, `sel` indexes `base_options`.
    NewBase { branch: String, input: String, branches: Vec<String>, sel: usize },
    /// `risks`: what goes away with the worktree. `force`: it has uncommitted changes.
    ConfirmDelete { wt: Worktree, risks: Vec<String>, force: bool },
    ConfirmBranch(String),
    ConfirmClose(Worktree, Kind),
    /// Typing the new name of an agent.
    Rename { wt: Worktree, agent: Kind, input: String },
    ConfirmQuitAll,
    /// Typing into `App::filter`.
    Filter,
    Help,
}

/// (label for the message, result) of a background git job.
type JobResult = (String, Result<String, String>);
type StatusResult = Vec<(PathBuf, Option<Status>)>;

pub struct App {
    pub cfg: Config,
    pub root: PathBuf,
    pub repo_name: String,
    pub ws: Workspace,
    pub rows: Vec<Row>,
    /// What the list shows, built from `rows`; `list` selects into it.
    pub entries: Vec<Entry>,
    pub filter: String,
    pub list: ListState,
    pub mode: Mode,
    pub message: Option<(String, bool)>,
    /// What the right-hand slot currently shows.
    pub shown: Option<(PathBuf, Kind)>,
    /// Filled in by ui::draw, used for mouse hit-testing.
    pub list_area: Rect,
    /// Height of each list item; filled in by ui::draw.
    pub heights: Vec<u16>,
    pub menu_area: Option<Rect>,
    /// Base branch picker: where its options were drawn, and the first one visible.
    pub base_area: Rect,
    pub base_offset: usize,
    pub menu_rows: Vec<Option<MenuItem>>,
    last_kind: HashMap<PathBuf, Kind>,
    pending_show: Option<Instant>,
    last_refresh: Instant,
    jobs_tx: Sender<JobResult>,
    jobs_rx: Receiver<JobResult>,
    status_tx: Sender<StatusResult>,
    status_rx: Receiver<StatusResult>,
    status_busy: bool,
    last_status: Instant,
    /// When each agent was last in the slot (unix secs): a `Done` after that is unseen.
    last_seen: HashMap<(PathBuf, Kind), u64>,
    window_width: Option<u16>,
    /// Queue and alert last published to tmux.
    published: (Vec<String>, String),
    /// An agent out of sight started to need the user: the main loop rings and clears this.
    pub ring: bool,
    pub quit: bool,
}

impl App {
    pub fn new(cfg: Config, root: PathBuf, ws: Workspace) -> Self {
        let repo_name = root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let (jobs_tx, jobs_rx) = channel();
        let (status_tx, status_rx) = channel();
        let mut app = Self {
            cfg,
            root,
            repo_name,
            ws,
            rows: Vec::new(),
            entries: vec![Entry::New],
            filter: String::new(),
            list: ListState::default(),
            mode: Mode::Normal,
            message: None,
            shown: None,
            list_area: Rect::default(),
            heights: Vec::new(),
            menu_area: None,
            base_area: Rect::default(),
            base_offset: 0,
            menu_rows: Vec::new(),
            last_kind: HashMap::new(),
            pending_show: None,
            last_refresh: Instant::now(),
            jobs_tx,
            jobs_rx,
            status_tx,
            status_rx,
            status_busy: false,
            last_status: Instant::now(),
            last_seen: HashMap::new(),
            window_width: None,
            published: (Vec::new(), String::new()),
            ring: false,
            quit: false,
        };
        app.window_width = app.ws.window_width();
        app.refresh();
        app.ring = false; // whoever was already waiting is not news
        app.refresh_status();
        // Reattaching: select whatever is already in the slot. Fresh start: select main.
        app.list.select(Some(if app.rows.is_empty() { 0 } else { 1 }));
        if let Some((p, k)) = app.shown.clone() {
            app.select_target(&p, Some(k));
        }
        if app.shown.is_none() && !app.rows.is_empty() {
            app.pending_show = Some(Instant::now() - SHOW_DEBOUNCE);
        }
        app
    }

    fn sel_index(&self) -> usize {
        self.list.selected().unwrap_or(0)
    }

    pub fn selected_entry(&self) -> Entry {
        self.entries.get(self.sel_index()).copied().unwrap_or(Entry::New)
    }

    /// True when the "+ new worktree" item is selected.
    pub fn on_new_item(&self) -> bool {
        self.selected_entry() == Entry::New
    }

    fn selected_row_index(&self) -> Option<usize> {
        match self.selected_entry() {
            Entry::New => None,
            Entry::Wt(i) | Entry::Agent(i, _) => Some(i),
        }
    }

    pub fn selected(&self) -> Option<&Row> {
        self.selected_row_index().and_then(|i| self.rows.get(i))
    }

    /// The agent the claude actions act on for the selected item: the agent row itself,
    /// else the agent last shown for that worktree, else agent 1.
    fn target_agent(&self) -> Kind {
        if let Entry::Agent(_, k) = self.selected_entry() {
            return k;
        }
        self.selected()
            .and_then(|r| self.last_kind.get(&r.wt.path))
            .copied()
            .filter(|k| k.agent().is_some())
            // agent 1 may have been closed while others live on
            .or_else(|| self.selected()?.agents.first().map(|a| a.kind))
            .unwrap_or(MAIN_AGENT)
    }

    /// True when `x` and `e` have an agent to act on.
    pub fn has_target_agent(&self) -> bool {
        let k = self.target_agent();
        self.selected().is_some_and(|r| !r.wt.prunable && r.agents.iter().any(|a| a.kind == k))
    }

    fn agent(&self, path: &Path, kind: Kind) -> Option<&Agent> {
        self.rows.iter().find(|r| r.wt.path == path)?.agents.iter().find(|a| a.kind == kind)
    }

    /// What to call agent `kind` of worktree `path`.
    pub fn agent_label(&self, path: &Path, kind: Kind) -> String {
        self.agent(path, kind).map_or_else(|| kind.label(), Agent::label)
    }

    /// (worktree path, agent) of the selected item, to find it again after the list changes.
    fn selection_key(&self) -> Option<(PathBuf, Option<Kind>)> {
        let agent = match self.selected_entry() {
            Entry::Agent(_, k) => Some(k),
            _ => None,
        };
        Some((self.selected()?.wt.path.clone(), agent))
    }

    /// Rebuild `entries` from `rows`, keeping the selection on the same item.
    fn rebuild_entries(&mut self) {
        let key = self.selection_key();
        let was_new = self.on_new_item();
        self.entries = entries(&self.rows, &self.filter);
        match key {
            Some((p, k)) if !was_new => self.select_target(&p, k),
            _ => {}
        }
        if self.sel_index() >= self.entries.len() {
            self.list.select(Some(self.entries.len() - 1));
        }
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), false));
    }

    fn error(&mut self, msg: impl std::fmt::Display) {
        self.message = Some((msg.to_string(), true));
    }

    /// Reload the worktree list and the panes (agents, their hook states, shells). Git
    /// status is kept from the last background run; see `refresh_status`.
    pub fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        let wts = match git::list_worktrees(&self.root) {
            Ok(w) => w,
            Err(e) => return self.error(e),
        };
        let panes = self.ws.panes().unwrap_or_default();
        let states: HashMap<(PathBuf, Kind), Option<ClaudeState>> = self
            .rows
            .iter()
            .flat_map(|r| r.agents.iter().map(|a| ((r.wt.path.clone(), a.kind), a.live_state())))
            .collect();
        let mut old: HashMap<PathBuf, Option<Status>> =
            self.rows.drain(..).map(|r| (r.wt.path, r.status)).collect();
        fn mine<'a>(panes: &'a [crate::tmux::Pane], p: &'a PathBuf) -> impl Iterator<Item = &'a crate::tmux::Pane> {
            panes.iter().filter(move |x| x.wt_path.as_ref() == Some(p))
        }
        self.rows = wts
            .into_iter()
            .map(|wt| {
                let mut agents: Vec<Agent> = mine(&panes, &wt.path)
                    .filter(|x| matches!(x.kind, Some(Kind::Claude(_))))
                    .map(|x| Agent {
                        kind: x.kind.unwrap_or(MAIN_AGENT),
                        name: x.name.clone(),
                        running: x.running(),
                        title: x.title.clone(),
                        state: x.state,
                        state_at: x.state_at,
                        note: x.note.clone(),
                        pane: x.id.clone(),
                    })
                    .collect();
                agents.sort_by_key(|a| a.kind.agent());
                let shell = mine(&panes, &wt.path).any(|x| x.kind == Some(Kind::Shell));
                Row {
                    status: old.remove(&wt.path).flatten(),
                    shell,
                    agents,
                    wt,
                }
            })
            .collect();
        let shown_before = self.shown.take();
        self.shown = self
            .ws
            .slot()
            .ok()
            .flatten()
            .and_then(|s| Some((s.wt_path?, s.kind?)));
        if let Some((p, k)) = &self.shown {
            self.last_kind.insert(p.clone(), *k);
            // what is in the slot counts as seen
            self.last_seen.insert((p.clone(), *k), now_secs());
        }
        self.rebuild_entries();
        // The jump key swaps the slot from outside: bring the selection along.
        if let (Some((old, _)), Some((new, k))) = (shown_before.clone(), self.shown.clone()) {
            if shown_before != self.shown && (old != new || k.agent().is_some()) {
                self.select_target(&new, Some(k));
            }
        }
        self.announce(&states);
    }

    /// Agents that need the user, in the order to visit them: blocked first, then finished and
    /// unseen; the longest wait first in each group.
    fn attention(&self) -> Vec<(&Row, &Agent)> {
        let mut v: Vec<(&Row, &Agent)> = self
            .rows
            .iter()
            .flat_map(|r| r.agents.iter().map(move |a| (r, a)))
            .filter(|(r, a)| a.live_state().is_some_and(ClaudeState::blocked) || self.unseen(&r.wt.path, a))
            .collect();
        v.sort_by_key(|(_, a)| (a.live_state() == Some(ClaudeState::Done), a.state_at));
        v
    }

    /// Tell the user, wherever they are, who needs them: the status bar names the first one,
    /// the jump key gets the queue, and a newcomer rings the bell. `before`: previous states.
    fn announce(&mut self, before: &HashMap<(PathBuf, Kind), Option<ClaudeState>>) {
        let queue = self.attention();
        let ids: Vec<String> = queue.iter().map(|(_, a)| a.pane.clone()).collect();
        // whatever is in the slot is already in view
        let away: Vec<&(&Row, &Agent)> = queue
            .iter()
            .filter(|(r, a)| self.shown.as_ref().is_none_or(|(p, k)| (p, *k) != (&r.wt.path, a.kind)))
            .collect();
        let ring = away.iter().any(|(r, a)| {
            before.get(&(r.wt.path.clone(), a.kind)).copied().flatten() != a.live_state()
        });
        let alert = away.first().map_or(String::new(), |(r, a)| {
            let more = if away.len() > 1 { format!(" +{}", away.len() - 1) } else { String::new() };
            let agent = match a.kind.agent() {
                _ if !a.name.is_empty() => format!(" · {}", truncate_middle(&a.name, 18)),
                Some(n) if n > 1 => format!(" {n}"),
                _ => String::new(),
            };
            let name = truncate_middle(&r.wt.name(), 18);
            let why = a.live_state().map(ClaudeState::describe).unwrap_or_default();
            let key = tr!("{} goes", self.cfg.jump_key());
            // tmux expands `#` in the status bar
            format!("{name}{agent} {why}{more} · {key}").replace('#', "##")
        });
        self.ring |= ring;
        if self.published != (ids.clone(), alert.clone()) {
            let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            let _ = self.ws.set_queue(&refs);
            let _ = self.ws.tmux.set_session_option(&self.ws.session, "@treex_alert", &alert);
            self.published = (ids, alert);
        }
    }

    /// How many worktrees the filter lets through.
    pub fn matches(&self) -> usize {
        self.entries.iter().filter(|e| matches!(e, Entry::Wt(_))).count()
    }

    fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.rebuild_entries();
        // Land on a match, not on "+ new worktree".
        if self.on_new_item() && !self.filter.is_empty() && self.entries.len() > 1 {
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

    /// Recompute git status of every worktree in a background thread (one run at a time).
    pub fn refresh_status(&mut self) {
        self.last_status = Instant::now();
        if self.status_busy {
            return;
        }
        self.status_busy = true;
        let root = self.root.clone();
        let wts: Vec<Worktree> = self.rows.iter().map(|r| r.wt.clone()).collect();
        let tx = self.status_tx.clone();
        std::thread::spawn(move || {
            let res = wts
                .into_iter()
                .map(|wt| {
                    let s = if wt.prunable { None } else { git::full_status(&root, &wt).ok() };
                    (wt.path, s)
                })
                .collect();
            let _ = tx.send(res);
        });
    }

    /// Agent `a` of worktree `path` finished and wasn't looked at since (nor is on screen).
    pub fn unseen(&self, path: &Path, a: &Agent) -> bool {
        let key = (path.to_path_buf(), a.kind);
        let shown = self.shown.as_ref().is_some_and(|(p, k)| p == path && *k == a.kind);
        a.live_state() == Some(ClaudeState::Done)
            && !shown
            && a.state_at.unwrap_or(0) > self.last_seen.get(&key).copied().unwrap_or(0)
    }

    pub fn row_unseen(&self, row: &Row) -> bool {
        row.agents.iter().any(|a| self.unseen(&row.wt.path, a))
    }

    /// Show the next agent that needs the user.
    fn next_attention(&mut self) {
        self.pending_show = None;
        self.refresh();
        match self.ws.jump_next() {
            Ok(true) => self.refresh(),
            Ok(false) => self.info(tr!("no agent is waiting for you")),
            Err(e) => self.error(e),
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
            self.refresh_status();
        }
        while let Ok(res) = self.status_rx.try_recv() {
            self.status_busy = false;
            for (path, s) in res {
                if let Some(r) = self.rows.iter_mut().find(|r| r.wt.path == path) {
                    r.status = s;
                }
            }
        }
        if let Some(t) = self.pending_show {
            if t.elapsed() >= SHOW_DEBOUNCE {
                self.pending_show = None;
                self.browse();
            }
        }
        if self.last_refresh.elapsed() >= REFRESH_EVERY {
            self.refresh();
        }
        if self.last_status.elapsed() >= STATUS_EVERY {
            self.refresh_status();
        }
    }

    /// Show the selected item if it already has a pane. Moving through the list never starts a
    /// claude; that takes an explicit action.
    fn browse(&mut self) {
        let Some(row) = self.selected() else { return };
        let exists = |k: &Kind| match k {
            Kind::Shell => row.shell,
            k => row.agents.iter().any(|a| a.kind == *k),
        };
        let own = match self.selected_entry() {
            Entry::Agent(_, k) => Some(k),
            _ => self.last_kind.get(&row.wt.path).copied(),
        };
        let kind = [own, row.agents.first().map(|a| a.kind), Some(Kind::Shell)].into_iter().flatten().find(exists);
        if let Some(kind) = kind {
            self.show_selected(Some(kind));
        }
    }

    /// Put the selected item in the slot (kind None = the selected agent, else the last
    /// thing shown for that worktree, default agent 1).
    fn show_selected(&mut self, kind: Option<Kind>) -> bool {
        let Some(row) = self.selected().cloned() else { return false };
        // C-t toggles outside the TUI: remember what the slot shows before swapping it out.
        if let Ok(Some(s)) = self.ws.slot() {
            if let (Some(p), Some(k)) = (s.wt_path, s.kind) {
                self.last_seen.insert((p.clone(), k), now_secs());
                self.last_kind.insert(p, k);
            }
        }
        if row.wt.prunable {
            self.error(tr!("prunable worktree: the folder no longer exists (d to remove)"));
            return false;
        }
        let agent_row = match self.selected_entry() {
            Entry::Agent(_, k) => Some(k),
            _ => None,
        };
        let kind = kind
            .or(agent_row)
            .or_else(|| self.last_kind.get(&row.wt.path).copied())
            .unwrap_or(MAIN_AGENT);
        match self.ws.show(&row.wt.path, &row.wt.name(), kind) {
            Ok(()) => {
                self.last_kind.insert(row.wt.path.clone(), kind);
                self.shown = Some((row.wt.path.clone(), kind));
                // picks up the pane just started, if any
                self.refresh();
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
        let i = i.min(self.entries.len() - 1);
        if i != self.sel_index() {
            self.list.select(Some(i));
            // the "+" item has nothing to show: keep the slot as is
            self.pending_show = if i == 0 { None } else { Some(Instant::now()) };
        }
    }

    fn move_by(&mut self, delta: isize) {
        let next = (self.sel_index() as isize + delta).clamp(0, self.entries.len() as isize - 1);
        self.select_index(next as usize);
    }

    fn select_path(&mut self, path: &Path) {
        self.select_target(path, None);
    }

    /// Select the row of `kind` (an agent) in worktree `path`, or the worktree itself
    /// when that agent has no row of its own.
    fn select_target(&mut self, path: &Path, kind: Option<Kind>) {
        let Some(row) = self.rows.iter().position(|r| r.wt.path == path) else { return };
        let found = self
            .entries
            .iter()
            .position(|e| matches!((e, kind), (Entry::Agent(i, k), Some(want)) if *i == row && *k == want))
            .or_else(|| self.entries.iter().position(|e| *e == Entry::Wt(row)));
        if let Some(i) = found {
            self.list.select(Some(i));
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

    /// The menu for the selected item.
    fn menu_mode(&self) -> Option<Mode> {
        let r = self.selected()?;
        let agent = self.target_agent();
        let has_agent = r.agents.iter().any(|a| a.kind == agent);
        Some(Mode::Menu { wt: r.wt.clone(), agent, has_agent, sel: 0 })
    }

    fn open_menu(&mut self) {
        if let Some(m) = self.menu_mode() {
            self.mode = m;
        }
    }

    /// Enter / click on the already selected item: go to its claude, starting it if needed.
    fn activate(&mut self) {
        if self.on_new_item() {
            self.start_new();
        } else {
            self.enter(Some(self.target_agent()));
        }
    }

    /// Check what would be lost and ask, or refuse when git would.
    fn ask_delete(&mut self, wt: Worktree) -> Mode {
        // Decide on fresh data: the lock or the agents may have changed since the last refresh.
        self.refresh();
        let row = self.rows.iter().find(|r| r.wt.path == wt.path);
        let running = |s: Option<ClaudeState>, want: bool| {
            let agents = row.map_or(&[][..], |r| r.agents.as_slice()).iter();
            agents.filter(|a| a.running && (a.state == s) == want).count()
        };
        let working = running(Some(ClaudeState::Working), true);
        let others = running(Some(ClaudeState::Working), false);
        let wt = row.map_or(wt, |r| r.wt.clone());
        if wt.is_main {
            self.error(tr!("the main worktree can't be deleted"));
            return Mode::Normal;
        }
        if wt.locked {
            self.error(tr!("{} is locked. Run `git worktree unlock` first", wt.name()));
            return Mode::Normal;
        }
        let mut risks = Vec::new();
        if working > 0 {
            risks.push(tr!("claudes working, will be stopped: {}", working));
        }
        if others > 0 {
            risks.push(tr!("claude sessions that will be closed: {}", others));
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

    /// Run a menu action on `wt`; the claude ones act on `agent`. Returns the next mode.
    fn run_item(&mut self, item: MenuItem, wt: Worktree, agent: Kind) -> Mode {
        match item {
            MenuItem::Claude | MenuItem::RestartClaude | MenuItem::RenameAgent | MenuItem::CloseAgent => {
                self.select_target(&wt.path, Some(agent))
            }
            _ => self.select_path(&wt.path),
        }
        let name = wt.name();
        match item {
            MenuItem::Claude => self.enter(Some(agent)),
            MenuItem::Shell => self.enter(Some(Kind::Shell)),
            MenuItem::NewAgent => match self.ws.new_agent(&wt.path, &name) {
                Ok(kind) => {
                    self.refresh();
                    self.select_target(&wt.path, Some(kind));
                    self.enter(Some(kind));
                    self.info(tr!("{} started in {}", kind.label(), name));
                }
                Err(e) => self.error(e),
            },
            MenuItem::RenameAgent => {
                let input = self.agent(&wt.path, agent).map(|a| a.name.clone()).unwrap_or_default();
                return Mode::Rename { wt, agent, input };
            }
            MenuItem::CloseAgent => {
                if self.agent(&wt.path, agent).is_some_and(|a| a.running) {
                    return Mode::ConfirmClose(wt, agent);
                }
                self.close_agent(&wt, agent);
            }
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
            MenuItem::RestartClaude => match self.ws.restart(&wt.path, &name, agent) {
                Ok(_) => {
                    self.refresh();
                    self.select_target(&wt.path, Some(agent));
                    self.enter(Some(agent));
                    self.info(tr!("{} restarted in {}", self.agent_label(&wt.path, agent), name));
                }
                Err(e) => self.error(e),
            },
            MenuItem::CopyPath => match launch::copy_to_clipboard(&wt.path.to_string_lossy(), &self.ws.tmux) {
                Ok(()) => self.info(tr!("path copied")),
                Err(e) => self.error(e),
            },
            MenuItem::FileManager => {
                if let Err(e) = launch::open_file_manager(&wt.path) {
                    self.error(e);
                }
            }
            MenuItem::Delete => return self.ask_delete(wt),
        }
        Mode::Normal
    }

    fn rename_agent(&mut self, wt: &Worktree, agent: Kind, name: &str) {
        match self.ws.rename(&wt.path, agent, name) {
            Ok(()) => {
                self.refresh();
                match self.agent(&wt.path, agent).map(|a| a.name.clone()).filter(|n| !n.is_empty()) {
                    Some(n) => self.info(tr!("{} is now {}", agent.label(), n)),
                    None => self.info(tr!("{} has its default name", agent.label())),
                }
            }
            Err(e) => self.error(e),
        }
    }

    fn close_agent(&mut self, wt: &Worktree, agent: Kind) {
        let label = self.agent_label(&wt.path, agent);
        match self.ws.close(&wt.path, agent) {
            Ok(()) => {
                // don't bring the agent back the next time this worktree is shown
                if self.last_kind.get(&wt.path) == Some(&agent) {
                    self.last_kind.remove(&wt.path);
                }
                self.refresh();
                self.select_path(&wt.path);
                if self.shown.is_none() {
                    self.pending_show = Some(Instant::now() - SHOW_DEBOUNCE);
                }
                self.info(tr!("{} closed in {}", label, wt.name()));
            }
            Err(e) => self.error(e),
        }
    }

    pub fn on_mouse(&mut self, ev: MouseEvent) {
        match (&self.mode, ev.kind) {
            (Mode::Menu { wt, agent, .. }, MouseEventKind::Down(MouseButton::Left)) => {
                let (wt, agent) = (wt.clone(), *agent);
                let hit = self.menu_area.and_then(|a| {
                    let inside = ev.column >= a.x && ev.column < a.x + a.width && ev.row > a.y && ev.row < a.y + a.height - 1;
                    inside.then(|| (ev.row - a.y - 1) as usize)
                });
                self.mode = match hit.map(|i| self.menu_rows.get(i).copied().flatten()) {
                    // a separator: keep the menu open
                    Some(None) => return,
                    Some(Some(item)) => self.run_item(item, wt, agent),
                    None => Mode::Normal,
                };
            }
            (Mode::Help, MouseEventKind::Down(_)) => self.mode = Mode::Normal,
            (Mode::Normal | Mode::Filter, MouseEventKind::Down(b @ (MouseButton::Left | MouseButton::Right))) => {
                if let Some(i) = row_at(ev.row, self.list_area, self.list.offset(), &self.heights) {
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
            (Mode::NewBase { branch, input, branches, .. }, MouseEventKind::Down(MouseButton::Left)) => {
                let a = self.base_area;
                if ev.row >= a.y && ev.row < a.y + a.height {
                    let i = self.base_offset + (ev.row - a.y) as usize;
                    if let Some(base) = base_options(branches, input).get(i) {
                        let branch = branch.clone();
                        self.mode = Mode::Normal;
                        self.create(&branch, base);
                    }
                }
            }
            (Mode::NewBase { .. }, MouseEventKind::ScrollDown) => self.on_key(KeyCode::Down.into()),
            (Mode::NewBase { .. }, MouseEventKind::ScrollUp) => self.on_key(KeyCode::Up.into()),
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
            Mode::Menu { wt, agent, has_agent, sel } => {
                let items = menu_items(&wt, has_agent);
                let stay = |sel| Mode::Menu { wt: wt.clone(), agent, has_agent, sel };
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Left | KeyCode::Char('h') => Mode::Normal,
                    KeyCode::Down | KeyCode::Char('j') => stay((sel + 1) % items.len()),
                    KeyCode::Up | KeyCode::Char('k') => stay((sel + items.len() - 1) % items.len()),
                    KeyCode::Enter => self.run_item(items[sel.min(items.len() - 1)], wt, agent),
                    KeyCode::Char(c) => match items.iter().find(|i| i.key() == c) {
                        Some(&item) => self.run_item(item, wt, agent),
                        None => stay(sel),
                    },
                    _ => stay(sel),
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
                        let branches = git::base_branches(&self.root, &base);
                        Mode::NewBase { branch: b, input: String::new(), branches, sel: 0 }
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
            Mode::NewBase { branch, mut input, branches, sel } => {
                // never empty: no match still offers the typed text
                let options = base_options(&branches, &input);
                let n = options.len();
                match key.code {
                    KeyCode::Esc => Mode::Normal,
                    KeyCode::Enter => {
                        self.create(&branch, &options[sel.min(n - 1)]);
                        Mode::Normal
                    }
                    KeyCode::Down => Mode::NewBase { branch, input, branches, sel: (sel + 1) % n },
                    KeyCode::Up => Mode::NewBase { branch, input, branches, sel: (sel + n - 1) % n },
                    KeyCode::Backspace => {
                        input.pop();
                        Mode::NewBase { branch, input, branches, sel: 0 }
                    }
                    KeyCode::Char(c) => {
                        input.push(c);
                        Mode::NewBase { branch, input, branches, sel: 0 }
                    }
                    _ => Mode::NewBase { branch, input, branches, sel },
                }
            }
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
            Mode::ConfirmClose(wt, agent) => match key.code {
                KeyCode::Char('y') | KeyCode::Char('s') => {
                    self.close_agent(&wt, agent);
                    Mode::Normal
                }
                c if cancels(c) => Mode::Normal,
                _ => Mode::ConfirmClose(wt, agent),
            },
            Mode::Rename { wt, agent, mut input } => match key.code {
                KeyCode::Esc => Mode::Normal,
                KeyCode::Enter => {
                    self.rename_agent(&wt, agent, &input);
                    Mode::Normal
                }
                KeyCode::Backspace => {
                    input.pop();
                    Mode::Rename { wt, agent, input }
                }
                KeyCode::Char(c) => {
                    input.push(c);
                    Mode::Rename { wt, agent, input }
                }
                _ => Mode::Rename { wt, agent, input },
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
            KeyCode::End | KeyCode::Char('G') => self.select_index(self.entries.len() - 1),
            KeyCode::Enter => self.activate(),
            KeyCode::Char('m') | KeyCode::Char(' ') => self.open_menu(),
            KeyCode::Char('/') => self.mode = Mode::Filter,
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Esc if !self.filter.is_empty() => self.set_filter(String::new()),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') if self.on_new_item() => self.start_new(),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.enter(None),
            KeyCode::Char('t') => {
                let path = self.selected().map(|r| r.wt.path.clone());
                let kind = match (&self.shown, path) {
                    (Some((p, Kind::Shell)), Some(sel)) if *p == sel => self.target_agent(),
                    _ => Kind::Shell,
                };
                self.enter(Some(kind));
            }
            KeyCode::Char('n') => self.start_new(),
            KeyCode::Char('q') => {
                if let Err(e) = self.ws.tmux.detach_session(&self.ws.session) {
                    self.error(e);
                }
            }
            KeyCode::Char('Q') => self.mode = Mode::ConfirmQuitAll,
            KeyCode::Char('w') => self.next_attention(),
            KeyCode::Char('r') => {
                self.refresh();
                self.refresh_status();
                self.info(tr!("refreshed"));
            }
            // The menu's letter shortcuts also work straight from the list.
            KeyCode::Char(c) => {
                if let Some(Mode::Menu { wt, agent, has_agent, .. }) = self.menu_mode() {
                    if let Some(&item) = menu_items(&wt, has_agent).iter().find(|i| i.key() == c) {
                        self.mode = self.run_item(item, wt, agent);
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
        if let Err(e) = git::add_worktree(&self.root, &dir, branch, base) {
            return self.error(e);
        }
        let copied = git::copy_files(&self.root, &dir, &self.cfg.copy_files).unwrap_or_default();
        self.filter.clear();
        self.refresh();
        self.refresh_status();
        // git may report the canonical path; match on that.
        let canon = dir.canonicalize().unwrap_or(dir.clone());
        self.select_path(&canon);
        self.select_path(&dir);
        self.enter(Some(MAIN_AGENT));
        let extra = if copied.is_empty() { String::new() } else { format!(" (+{})", copied.join(", ")) };
        self.info(tr!("created {}{}", branch, extra));
    }

    fn delete(&mut self, wt: &Worktree, force: bool) -> Mode {
        // git first: if it refuses, the agents keep running.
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
        assert!(!menu_items(&wt(true, false), true).contains(&MenuItem::Delete));
        assert_eq!(menu_items(&wt(false, false), true).last(), Some(&MenuItem::Delete));
        assert_eq!(menu_items(&wt(false, true), true), vec![MenuItem::Delete]);
    }

    #[test]
    fn close_agent_only_offered_when_it_exists() {
        assert!(menu_items(&wt(false, false), true).contains(&MenuItem::CloseAgent));
        assert!(!menu_items(&wt(false, false), false).contains(&MenuItem::CloseAgent));
        assert!(menu_items(&wt(false, false), true).contains(&MenuItem::RenameAgent));
        assert!(!menu_items(&wt(false, false), false).contains(&MenuItem::RenameAgent));
        assert!(menu_items(&wt(false, false), false).contains(&MenuItem::NewAgent));
    }

    #[test]
    fn menu_keys_are_unique() {
        let items = menu_items(&wt(false, false), true);
        let mut keys: Vec<char> = items.iter().map(|i| i.key()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), items.len());
        // and none clash with list-only keys
        for k in ['j', 'k', 'g', 'G', 'l', 't', 'n', 'q', 'Q', 'r', 'h', 'w', 'm', '/', '?'] {
            assert!(!keys.contains(&k), "key {k} clashes");
        }
    }

    fn row(agents: &[u32]) -> Row {
        Row {
            wt: wt(false, false),
            status: None,
            agents: agents.iter().map(|n| Agent { kind: Kind::Claude(*n), name: String::new(), running: true, title: String::new(), state: None, state_at: None, note: String::new(), pane: String::new() }).collect(),
            shell: false,
        }
    }

    #[test]
    fn base_options_filter_and_keep_typed_text() {
        let b: Vec<String> = ["main", "feat/Login", "origin/main"].map(String::from).to_vec();
        assert_eq!(base_options(&b, ""), b);
        assert_eq!(base_options(&b, "login"), ["feat/Login", "login"]);
        assert_eq!(base_options(&b, "main"), ["main", "origin/main"]);
        assert_eq!(base_options(&b, " v1.0 "), ["v1.0"]);
    }

    #[test]
    fn agents_get_rows_only_when_there_are_several() {
        let e = entries(&[row(&[1]), row(&[1, 3]), row(&[])], "");
        assert_eq!(entries(&[row(&[1])], "zzz"), vec![Entry::New]);
        assert_eq!(entries(&[row(&[1])], "B").len(), 2);
        assert_eq!(
            e,
            vec![
                Entry::New,
                Entry::Wt(0),
                Entry::Wt(1),
                Entry::Agent(1, Kind::Claude(1)),
                Entry::Agent(1, Kind::Claude(3)),
                Entry::Wt(2),
            ]
        );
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
        let items = menu_items(&wt(false, false), true);
        assert_eq!(menu_rows(&items, 0, 20).iter().filter(|r| r.is_none()).count(), 3);
        let tight = menu_rows(&items, 0, items.len());
        assert!(tight.len() == items.len() && tight.iter().all(Option::is_some));
        assert_eq!(menu_rows(&items, items.len() - 1, 4).last(), Some(&Some(MenuItem::Delete)));
    }
}
