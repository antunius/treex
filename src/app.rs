use crate::config::Config;
use crate::tr;
use crate::git::{self, Status, Worktree};
use crate::launch;
use crate::tmux::Kind;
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
/// Every list item (the "+ new" one included) is two lines tall.
pub const ITEM_HEIGHT: u16 = 2;

#[derive(Debug, Clone)]
pub struct Row {
    pub wt: Worktree,
    pub status: Option<Status>,
    pub claude: bool,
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
    let mut v = vec![Claude, Shell, Ide, Pull, Fetch, RestartClaude, CopyPath, Finder];
    if !wt.is_main {
        v.push(Delete);
    }
    v
}

/// List index under screen row `y` (each item is ITEM_HEIGHT lines), or None outside `area`.
pub fn row_at(y: u16, area: Rect, offset: usize) -> Option<usize> {
    if y < area.y || y >= area.y + area.height {
        return None;
    }
    Some(offset + ((y - area.y) / ITEM_HEIGHT) as usize)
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
    Menu { wt: Worktree, sel: usize },
    NewBranch(String),
    /// Pick the base for `branch`: `input` filters `branches`, `sel` indexes `base_options`.
    NewBase { branch: String, input: String, branches: Vec<String>, sel: usize },
    ConfirmDelete(Worktree),
    ConfirmForce(Worktree),
    ConfirmBranch(String),
    ConfirmQuitAll,
}

/// (label for the message, result) of a background git job.
type JobResult = (String, Result<String, String>);

pub struct App {
    pub cfg: Config,
    pub root: PathBuf,
    pub repo_name: String,
    pub ws: Workspace,
    pub rows: Vec<Row>,
    /// Index 0 is the "+ new worktree" item; worktree i is at index i + 1.
    pub list: ListState,
    pub mode: Mode,
    pub message: Option<(String, bool)>,
    /// What the right-hand slot currently shows.
    pub shown: Option<(PathBuf, Kind)>,
    /// Filled in by ui::draw, used for mouse hit-testing.
    pub list_area: Rect,
    pub menu_area: Option<Rect>,
    /// Base branch picker: scroll state and where it was drawn.
    pub base_list: ListState,
    pub base_area: Rect,
    last_kind: HashMap<PathBuf, Kind>,
    pending_show: Option<Instant>,
    last_refresh: Instant,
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
            list: ListState::default(),
            mode: Mode::Normal,
            message: None,
            shown: None,
            list_area: Rect::default(),
            menu_area: None,
            base_list: ListState::default(),
            base_area: Rect::default(),
            last_kind: HashMap::new(),
            pending_show: None,
            last_refresh: Instant::now(),
            jobs_tx,
            jobs_rx,
            quit: false,
        };
        app.refresh();
        // Reattaching: select whatever is already in the slot. Fresh start: show main.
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

    fn selected_mut(&mut self) -> Option<&mut Row> {
        let i = self.sel_index().checked_sub(1)?;
        self.rows.get_mut(i)
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), false));
    }

    fn error(&mut self, msg: impl std::fmt::Display) {
        self.message = Some((msg.to_string(), true));
    }

    pub fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        let wts = match git::list_worktrees(&self.root) {
            Ok(w) => w,
            Err(e) => return self.error(e),
        };
        let panes = self.ws.panes().unwrap_or_default();
        let has = |p: &PathBuf, k: Kind| {
            panes.iter().any(|x| x.kind == Some(k) && x.wt_path.as_ref() == Some(p))
        };
        self.rows = wts
            .into_iter()
            .map(|wt| Row {
                status: if wt.prunable { None } else { git::status(&wt.path).ok() },
                claude: has(&wt.path, Kind::Claude),
                shell: has(&wt.path, Kind::Shell),
                wt,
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
        }
        let total = self.rows.len() + 1;
        if self.sel_index() >= total {
            self.list.select(Some(total - 1));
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
                self.show_selected(None);
            }
        }
        if self.last_refresh.elapsed() >= REFRESH_EVERY {
            self.refresh();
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
                if let Some(r) = self.selected_mut() {
                    match kind {
                        Kind::Claude => r.claude = true,
                        Kind::Shell => r.shell = true,
                        Kind::Tui => {}
                    }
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
            MenuItem::Delete if wt.is_main => self.error(tr!("the main worktree can't be deleted")),
            MenuItem::Delete => return Mode::ConfirmDelete(wt),
        }
        Mode::Normal
    }

    pub fn on_mouse(&mut self, ev: MouseEvent) {
        match (&self.mode, ev.kind) {
            (Mode::Menu { wt, .. }, MouseEventKind::Down(MouseButton::Left)) => {
                let wt = wt.clone();
                let items = menu_items(&wt);
                let hit = self.menu_area.and_then(|a| {
                    let inside = ev.column >= a.x && ev.column < a.x + a.width && ev.row > a.y && ev.row < a.y + a.height - 1;
                    inside.then(|| (ev.row - a.y - 1) as usize)
                });
                self.mode = match hit.and_then(|i| items.get(i).copied()) {
                    Some(item) => self.run_item(item, wt),
                    None => Mode::Normal,
                };
            }
            (Mode::Normal, MouseEventKind::Down(MouseButton::Left)) => {
                if let Some(i) = row_at(ev.row, self.list_area, self.list.offset()) {
                    if i <= self.rows.len() {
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
            }
            (Mode::NewBase { branch, input, branches, .. }, MouseEventKind::Down(MouseButton::Left)) => {
                let a = self.base_area;
                if ev.row >= a.y && ev.row < a.y + a.height {
                    let i = self.base_list.offset() + (ev.row - a.y) as usize;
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
            KeyCode::End | KeyCode::Char('G') => self.select_index(self.rows.len()),
            KeyCode::Enter | KeyCode::Char(' ') => self.activate(),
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
        if let Err(e) = git::add_worktree(&self.root, &dir, branch, base) {
            return self.error(e);
        }
        let copied = git::copy_files(&self.root, &dir, &self.cfg.copy_files).unwrap_or_default();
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
        for k in ['j', 'k', 'g', 'G', 'l', 't', 'n', 'q', 'Q', 'r', 'h'] {
            assert!(!keys.contains(&k), "key {k} clashes");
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
    fn row_at_maps_two_line_items() {
        let area = Rect::new(0, 1, 30, 10);
        assert_eq!(row_at(0, area, 0), None); // header line above the list
        assert_eq!(row_at(1, area, 0), Some(0));
        assert_eq!(row_at(2, area, 0), Some(0));
        assert_eq!(row_at(3, area, 0), Some(1));
        assert_eq!(row_at(5, area, 2), Some(4));
        assert_eq!(row_at(11, area, 0), None);
    }
}
