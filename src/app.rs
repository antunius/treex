use crate::config::Config;
use crate::tr;
use crate::git::{self, Status, Worktree};
use crate::hooks::{ClaudeState, now_secs};
use crate::launch;
use crate::tmux::{Kind, MAIN_AGENT};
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
    pub running: bool,
    /// Terminal title claude set (its current task), may be empty.
    pub title: String,
    /// State reported by the claude hooks, and when it changed (unix secs).
    pub state: Option<ClaudeState>,
    pub state_at: Option<u64>,
}

impl Agent {
    /// The hook state, unless claude is no longer running.
    pub fn live_state(&self) -> Option<ClaudeState> {
        if self.running { self.state } else { None }
    }
}

/// How much an agent's state needs the user: higher first.
fn urgency(s: Option<ClaudeState>) -> u8 {
    match s {
        Some(ClaudeState::Waiting) => 4,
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

impl Entry {
    /// Lines the item takes in the list.
    pub fn height(self) -> u16 {
        match self {
            Entry::Agent(..) => 1,
            _ => 2,
        }
    }
}

/// The list items for `rows`: "+ new", then each worktree followed by its agents when
/// it has two or more.
pub fn entries(rows: &[Row]) -> Vec<Entry> {
    let mut v = vec![Entry::New];
    for (i, r) in rows.iter().enumerate() {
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
    CloseAgent,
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
            MenuItem::NewAgent => 'a',
            MenuItem::CloseAgent => 'x',
            MenuItem::Ide => 'o',
            MenuItem::Pull => 'p',
            MenuItem::Fetch => 'f',
            MenuItem::RestartClaude => 'R',
            MenuItem::CopyPath => 'y',
            MenuItem::Finder => 'F',
            MenuItem::Delete => 'd',
        }
    }
    /// `agent` is the agent the claude items act on.
    pub fn label(self, agent: Kind) -> String {
        match self {
            MenuItem::Claude => tr!("Enter {}", agent.label()),
            MenuItem::Shell => tr!("Open shell"),
            MenuItem::NewAgent => tr!("New agent (in parallel)"),
            MenuItem::CloseAgent => tr!("Close {}", agent.label()),
            MenuItem::Ide => tr!("Open in IDE"),
            MenuItem::Pull => tr!("Pull (origin)"),
            MenuItem::Fetch => tr!("Fetch"),
            MenuItem::RestartClaude => tr!("Restart {}", agent.label()),
            MenuItem::CopyPath => tr!("Copy path"),
            MenuItem::Finder => tr!("Open in Finder"),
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
    let mut v = vec![Claude, Shell, NewAgent];
    if has_agent {
        v.push(CloseAgent);
    }
    v.extend([Ide, Pull, Fetch, RestartClaude, CopyPath, Finder]);
    if !wt.is_main {
        v.push(Delete);
    }
    v
}

/// List index under screen row `y`, or None outside `area` or past the last item.
/// `offset` is the first item shown.
pub fn entry_at(y: u16, area: Rect, offset: usize, entries: &[Entry]) -> Option<usize> {
    if y < area.y || y >= area.y + area.height {
        return None;
    }
    let mut top = area.y;
    for (i, e) in entries.iter().enumerate().skip(offset) {
        top += e.height();
        if y < top {
            return Some(i);
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    /// `agent`: the agent its claude items act on; `has_agent`: that agent exists.
    Menu { wt: Worktree, agent: Kind, has_agent: bool, sel: usize },
    NewBranch(String),
    NewBase { branch: String, input: String },
    ConfirmDelete(Worktree),
    ConfirmForce(Worktree),
    ConfirmBranch(String),
    ConfirmClose(Worktree, Kind),
    ConfirmQuitAll,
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
    pub list: ListState,
    pub mode: Mode,
    pub message: Option<(String, bool)>,
    /// What the right-hand slot currently shows.
    pub shown: Option<(PathBuf, Kind)>,
    /// Filled in by ui::draw, used for mouse hit-testing.
    pub list_area: Rect,
    pub menu_area: Option<Rect>,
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
            list: ListState::default(),
            mode: Mode::Normal,
            message: None,
            shown: None,
            list_area: Rect::default(),
            menu_area: None,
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
            quit: false,
        };
        app.refresh();
        app.refresh_status();
        // Reattaching: select whatever is already in the slot. Fresh start: show main.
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

    fn selected_mut(&mut self) -> Option<&mut Row> {
        let i = self.selected_row_index()?;
        self.rows.get_mut(i)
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
            .unwrap_or(MAIN_AGENT)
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
        self.entries = entries(&self.rows);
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
                        running: x.running(),
                        title: x.title.clone(),
                        state: x.state,
                        state_at: x.state_at,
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

    /// Select the next agent that needs the user (waiting first, then done and unseen),
    /// after the selected item, and show it.
    fn next_attention(&mut self) {
        let cur = self.sel_index();
        let n = self.entries.len();
        // (entry index, row, agent) of every agent, in list order starting after `cur`
        let mut cands: Vec<(usize, usize, Kind)> = Vec::new();
        for d in 1..n {
            let e = (cur + d) % n;
            match self.entries[e] {
                Entry::Wt(i) if self.rows[i].agents.len() <= 1 => {
                    cands.extend(self.rows[i].agents.first().map(|a| (e, i, a.kind)));
                }
                Entry::Agent(i, k) => cands.push((e, i, k)),
                _ => {}
            }
        }
        let agent = |&(_, i, k): &(usize, usize, Kind)| self.rows[i].agents.iter().find(|a| a.kind == k);
        let pick = cands
            .iter()
            .find(|c| agent(c).is_some_and(|a| a.live_state() == Some(ClaudeState::Waiting)))
            .or_else(|| cands.iter().find(|c| agent(c).is_some_and(|a| self.unseen(&self.rows[c.1].wt.path, a))))
            .copied();
        match pick {
            Some((e, _, k)) => {
                self.list.select(Some(e));
                self.pending_show = None;
                self.show_selected(Some(k));
            }
            None => self.info(tr!("no agent is waiting for you")),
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
                self.show_selected(None);
            }
        }
        if self.last_refresh.elapsed() >= REFRESH_EVERY {
            self.refresh();
        }
        if self.last_status.elapsed() >= STATUS_EVERY {
            self.refresh_status();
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
                let mut added = false;
                if let Some(r) = self.selected_mut() {
                    match kind {
                        Kind::Claude(_) if !r.agents.iter().any(|a| a.kind == kind) => {
                            r.agents.push(Agent { kind, running: true, title: String::new(), state: None, state_at: None });
                            r.agents.sort_by_key(|a| a.kind.agent());
                            added = true;
                        }
                        Kind::Claude(_) => {}
                        Kind::Shell => r.shell = true,
                        Kind::Tui => {}
                    }
                }
                if added {
                    self.rebuild_entries();
                }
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

    /// Enter / click on the selected list item.
    fn activate(&mut self) {
        if self.on_new_item() {
            self.start_new();
        } else {
            self.open_menu();
        }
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
            MenuItem::Claude | MenuItem::RestartClaude | MenuItem::CloseAgent => {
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
            MenuItem::CloseAgent => {
                let running = self
                    .rows
                    .iter()
                    .find(|r| r.wt.path == wt.path)
                    .and_then(|r| r.agents.iter().find(|a| a.kind == agent))
                    .is_some_and(|a| a.running);
                if running {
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
                    self.info(tr!("{} restarted in {}", agent.label(), name));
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
            MenuItem::Delete if wt.is_main => self.error(tr!("the main worktree can't be deleted")),
            MenuItem::Delete => return Mode::ConfirmDelete(wt),
        }
        Mode::Normal
    }

    fn close_agent(&mut self, wt: &Worktree, agent: Kind) {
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
                self.info(tr!("{} closed in {}", agent.label(), wt.name()));
            }
            Err(e) => self.error(e),
        }
    }

    pub fn on_mouse(&mut self, ev: MouseEvent) {
        match (&self.mode, ev.kind) {
            (Mode::Menu { wt, agent, has_agent, .. }, MouseEventKind::Down(MouseButton::Left)) => {
                let (wt, agent) = (wt.clone(), *agent);
                let items = menu_items(&wt, *has_agent);
                let hit = self.menu_area.and_then(|a| {
                    let inside = ev.column >= a.x && ev.column < a.x + a.width && ev.row > a.y && ev.row < a.y + a.height - 1;
                    inside.then(|| (ev.row - a.y - 1) as usize)
                });
                self.mode = match hit.and_then(|i| items.get(i).copied()) {
                    Some(item) => self.run_item(item, wt, agent),
                    None => Mode::Normal,
                };
            }
            (Mode::Normal, MouseEventKind::Down(MouseButton::Left)) => {
                if let Some(i) = entry_at(ev.row, self.list_area, self.list.offset(), &self.entries) {
                    self.message = None;
                    let changed = i != self.sel_index();
                    self.list.select(Some(i));
                    if changed && i > 0 {
                        self.pending_show = None;
                        self.show_selected(None);
                    }
                    self.activate();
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
            Mode::ConfirmDelete(wt) => match key.code {
                KeyCode::Char('y') | KeyCode::Char('s') => {
                    let dirty = git::status(&wt.path).map(|s| s.changed > 0).unwrap_or(false);
                    if dirty {
                        Mode::ConfirmForce(wt)
                    } else {
                        self.delete(&wt, false)
                    }
                }
                _ => Mode::Normal,
            },
            Mode::ConfirmForce(wt) => match key.code {
                KeyCode::Char('D') => self.delete(&wt, true),
                _ => Mode::Normal,
            },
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
                _ => Mode::Normal,
            },
            Mode::ConfirmClose(wt, agent) => {
                if matches!(key.code, KeyCode::Char('y') | KeyCode::Char('s')) {
                    self.close_agent(&wt, agent);
                }
                Mode::Normal
            }
            Mode::ConfirmQuitAll => match key.code {
                KeyCode::Char('y') | KeyCode::Char('s') => {
                    let _ = self.ws.tmux.kill_session(&self.ws.session);
                    self.quit = true;
                    Mode::Normal
                }
                _ => Mode::Normal,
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
            KeyCode::Enter | KeyCode::Char(' ') => self.activate(),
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
        let base = if base.is_empty() { "HEAD" } else { base };
        if let Err(e) = git::add_worktree(&self.root, &dir, branch, base) {
            return self.error(e);
        }
        let copied = git::copy_files(&self.root, &dir, &self.cfg.copy_files).unwrap_or_default();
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
        let _ = self.ws.kill_worktree(&wt.path);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(is_main: bool, prunable: bool) -> Worktree {
        Worktree { path: "/x".into(), head: String::new(), branch: Some("b".into()), is_main, prunable }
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
        for k in ['j', 'k', 'g', 'G', 'l', 't', 'n', 'q', 'Q', 'r', 'h', 'w'] {
            assert!(!keys.contains(&k), "key {k} clashes");
        }
    }

    fn row(agents: &[u32]) -> Row {
        Row {
            wt: wt(false, false),
            status: None,
            agents: agents.iter().map(|n| Agent { kind: Kind::Claude(*n), running: true, title: String::new(), state: None, state_at: None }).collect(),
            shell: false,
        }
    }

    #[test]
    fn agents_get_rows_only_when_there_are_several() {
        let e = entries(&[row(&[1]), row(&[1, 3]), row(&[])]);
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
    fn entry_at_maps_mixed_heights() {
        // New (2 lines), Wt (2), Agent (1), Agent (1), Wt (2)
        let e = entries(&[row(&[1, 2]), row(&[])]);
        let area = Rect::new(0, 1, 30, 10);
        assert_eq!(entry_at(0, area, 0, &e), None); // header line above the list
        assert_eq!(entry_at(1, area, 0, &e), Some(0));
        assert_eq!(entry_at(2, area, 0, &e), Some(0));
        assert_eq!(entry_at(3, area, 0, &e), Some(1));
        assert_eq!(entry_at(5, area, 0, &e), Some(2));
        assert_eq!(entry_at(6, area, 0, &e), Some(3));
        assert_eq!(entry_at(7, area, 0, &e), Some(4));
        assert_eq!(entry_at(8, area, 0, &e), Some(4));
        assert_eq!(entry_at(9, area, 0, &e), None); // past the last item
        assert_eq!(entry_at(1, area, 2, &e), Some(2)); // scrolled
        assert_eq!(entry_at(11, area, 0, &e), None);
    }
}
