use std::path::{Path, PathBuf};
use std::process::Command;
use treex::config::Config;
use treex::git;
use treex::tmux::{Kind, Tmux};
use treex::workspace::Workspace;

fn sh(dir: &Path, cmd: &str) {
    let ok = Command::new("sh").arg("-c").arg(cmd).current_dir(dir).status().unwrap().success();
    assert!(ok, "failed: {cmd}");
}

/// Temp dir containing `repo/` with one commit. Returns (tempdir guard, canonical repo path).
fn temp_repo() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    sh(&repo, "git init -q -b main && git config user.email t@t && git config user.name t \
               && echo hi > a.txt && echo SECRET=1 > .env && git add a.txt && git commit -qm init");
    let repo = repo.canonicalize().unwrap();
    (tmp, repo)
}

#[test]
fn worktree_lifecycle() {
    let (_tmp, repo) = temp_repo();
    assert_eq!(git::repo_root(&repo).unwrap(), repo);

    let cfg = Config::default();
    let dir = cfg.worktree_path(&repo, "feat/x");
    assert_eq!(dir, repo.parent().unwrap().join("repo-wt").join("feat-x"));

    git::add_worktree(&repo, &dir, "feat/x", "main").unwrap();
    let copied = git::copy_files(&repo, &dir, &cfg.copy_files).unwrap();
    assert_eq!(copied, vec![".env".to_string()]);

    // repo_root from inside the new worktree points back to the main one
    assert_eq!(git::repo_root(&dir).unwrap(), repo);

    let list = git::list_worktrees(&repo).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].branch.as_deref(), Some("feat/x"));
    assert!(!list[1].is_main);

    // .env is untracked in the new worktree -> dirty
    assert_eq!(git::status(&list[1].path).unwrap().changed, 1);
    assert!(git::remove_worktree(&repo, &list[1].path, false).is_err());
    git::remove_worktree(&repo, &list[1].path, true).unwrap();
    git::delete_branch(&repo, "feat/x", false).unwrap();
    assert_eq!(git::list_worktrees(&repo).unwrap().len(), 1);
    assert!(!git::branch_exists(&repo, "feat/x"));
}

#[test]
fn default_base_is_main_even_on_other_branch() {
    let (_tmp, repo) = temp_repo();
    sh(&repo, "git checkout -q -b dev");
    assert_eq!(git::default_branch(&repo), "main");
    // no main: falls back to master, then to the current branch
    sh(&repo, "git branch -m main master");
    assert_eq!(git::default_branch(&repo), "master");
    sh(&repo, "git branch -m master trunk");
    assert_eq!(git::default_branch(&repo), "dev");
}

#[test]
fn base_branches_lists_default_then_local_then_remote() {
    let (tmp, repo) = temp_repo();
    sh(&repo, "git branch feat/a");
    sh(tmp.path(), "git clone -q repo clone");
    let clone = tmp.path().join("clone");
    sh(&clone, "git branch dev");
    assert_eq!(git::base_branches(&clone, "main"), ["main", "dev", "origin/feat/a", "origin/main"]);

    // a new branch from a remote base only tracks its own counterpart
    let (x, a) = (tmp.path().join("x"), tmp.path().join("a"));
    git::add_worktree(&clone, &x, "x", "origin/main").unwrap();
    assert!(!git::has_upstream(&x));
    git::add_worktree(&clone, &a, "feat/a", "origin/feat/a").unwrap();
    assert!(git::has_upstream(&a));
}

#[test]
fn existing_branch_is_checked_out_not_created() {
    let (_tmp, repo) = temp_repo();
    sh(&repo, "git branch old");
    let dir = repo.parent().unwrap().join("old-wt");
    git::add_worktree(&repo, &dir, "old", "main").unwrap();
    assert_eq!(git::list_worktrees(&repo).unwrap()[1].branch.as_deref(), Some("old"));
}

#[test]
fn slot_swaps_panes_and_keeps_them_alive() {
    if !treex::tmux::installed() {
        eprintln!("tmux missing, skipping");
        return;
    }
    let (_tmp, repo) = temp_repo();
    let wt_a = repo.clone();
    let wt_b = repo.parent().unwrap().join("b");
    git::add_worktree(&repo, &wt_b, "b", "main").unwrap();
    let wt_b = wt_b.canonicalize().unwrap();

    let t = Tmux::new(format!("treex-test-{}", std::process::id()));
    let session = "treex-test";
    let tui = t
        .run(&["new-session", "-d", "-s", session, "-x", "200", "-y", "50", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    let ws = Workspace {
        tmux: t.clone(),
        session: session.into(),
        tui_pane: tui.clone(),
        sidebar_width: 30,
        claude_cmd: "sleep 600".into(),
    };

    let result = std::panic::catch_unwind(|| {
        assert!(ws.slot().unwrap().is_none());

        ws.show(&wt_a, "main", Kind::Claude(1)).unwrap();
        let s = ws.slot().unwrap().unwrap();
        assert_eq!(s.wt_path.as_deref(), Some(wt_a.as_path()));
        assert_eq!(s.kind, Some(Kind::Claude(1)));
        let a_claude = s.id.clone();

        ws.show(&wt_b, "b", Kind::Claude(1)).unwrap();
        let s = ws.slot().unwrap().unwrap();
        assert_eq!(s.wt_path.as_deref(), Some(wt_b.as_path()));
        // A's pane still alive, just not in the slot
        assert_eq!(ws.find_pane(&wt_a, Kind::Claude(1)).unwrap().unwrap().id, a_claude);

        // toggle -> shell of b, toggle again -> claude of b
        ws.toggle_shell().unwrap();
        assert_eq!(ws.slot().unwrap().unwrap().kind, Some(Kind::Shell));
        ws.toggle_shell().unwrap();
        assert_eq!(ws.slot().unwrap().unwrap().kind, Some(Kind::Claude(1)));

        // showing an already-running pane reuses it
        ws.show(&wt_a, "main", Kind::Claude(1)).unwrap();
        assert_eq!(ws.slot().unwrap().unwrap().id, a_claude);

        // sidebar width enforced
        let w = t.run(&["display-message", "-p", "-t", &tui, "#{pane_width}"]).unwrap();
        assert_eq!(w, "30");

        // rebuild from any pane (what C-t does)
        let ws2 = Workspace::from_pane(t.clone(), &a_claude, 30, "sleep 600".into()).unwrap();
        assert_eq!(ws2.tui_pane, tui);

        ws.kill_worktree(&wt_b).unwrap();
        assert!(ws.find_pane(&wt_b, Kind::Claude(1)).unwrap().is_none());
        assert!(ws.find_pane(&wt_b, Kind::Shell).unwrap().is_none());
        assert!(ws.find_pane(&wt_a, Kind::Claude(1)).unwrap().is_some());
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn repo_without_commits_is_detected_and_error_is_short() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("empty");
    std::fs::create_dir(&repo).unwrap();
    sh(&repo, "git init -q -b main");
    assert!(!git::has_commits(&repo));
    let err = git::add_worktree(&repo, &tmp.path().join("wt"), "teste", "main").unwrap_err().to_string();
    // the wording depends on the git version, but it names the base and never the folders
    assert!(err.starts_with("git worktree add: ") && err.contains("main"), "{err}");
    assert!(!err.contains(&*tmp.path().to_string_lossy()) && err.len() < 100, "{err}");

    let (_tmp2, ok) = temp_repo();
    assert!(git::has_commits(&ok));
}

#[test]
fn pull_fast_forwards_worktree_with_and_without_upstream() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    sh(t, "git init -q --bare -b main origin.git \
           && git clone -q origin.git seed && cd seed && git config user.email t@t && git config user.name t \
           && echo 1 > f && git add f && git commit -qm c1 && git push -q origin main \
           && git checkout -q -b feat && git push -q origin feat \
           && cd .. && git clone -q origin.git clone");
    let clone = t.join("clone").canonicalize().unwrap();
    // worktree with upstream (main) and one without (feat, created from origin/feat with no tracking)
    let wt_feat = t.join("wt-feat");
    sh(&clone, &format!("git worktree add -q --no-track -b feat {} origin/feat", wt_feat.display()));

    sh(&t.join("seed"), "git checkout -q main && echo 2 > f && git commit -qam c2 && git push -q origin main \
                         && git checkout -q feat && echo 3 > g && git add g && git commit -qm c3 && git push -q origin feat");

    let before = |p: &Path| String::from_utf8(Command::new("git").arg("-C").arg(p).args(["rev-parse", "HEAD"]).output().unwrap().stdout).unwrap();
    let main_before = before(&clone);
    let out = git::pull(&clone, Some("main")).unwrap();
    assert_ne!(before(&clone), main_before, "pull did not advance main ({out})");

    assert!(!git::has_upstream(&wt_feat));
    let feat_before = before(&wt_feat);
    git::pull(&wt_feat, Some("feat")).unwrap();
    assert_ne!(before(&wt_feat), feat_before);
    assert!(wt_feat.join("g").exists());

    assert_eq!(git::fetch(&clone).unwrap(), "fetch ok");
    // no origin at all -> clear error, no hang
    let (_tmp2, lonely) = temp_repo();
    assert!(git::pull(&lonely, Some("main")).is_err());
}

#[test]
fn panes_are_found_without_a_utf8_locale() {
    if !treex::tmux::installed() {
        return;
    }
    let name = format!("treex-test-locale-{}", std::process::id());
    let t = Tmux::new(&name);
    let tui = t.run(&["new-session", "-d", "-s", "l", "-P", "-F", "#{pane_id}", "sleep 600"]).unwrap();
    let result = std::panic::catch_unwind(|| {
        t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
        let out = t
            .command()
            .args(["list-panes", "-F", "#{pane_id}\t#{@treex_kind}"])
            .env("LC_ALL", "C")
            .env_remove("TMUX")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), format!("{tui}\ttui"));
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn restart_keeps_pane_id_and_replaces_process() {
    if !treex::tmux::installed() {
        return;
    }
    let (_tmp, repo) = temp_repo();
    let t = Tmux::new(format!("treex-test-restart-{}", std::process::id()));
    let tui = t
        .run(&["new-session", "-d", "-s", "r", "-x", "200", "-y", "50", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    let ws = Workspace { tmux: t.clone(), session: "r".into(), tui_pane: tui, sidebar_width: 30, claude_cmd: "sleep 600".into() };
    let result = std::panic::catch_unwind(|| {
        ws.show(&repo, "main", Kind::Claude(1)).unwrap();
        let id = ws.slot().unwrap().unwrap().id;
        let pid = |id: &str| t.run(&["display-message", "-p", "-t", id, "#{pane_pid}"]).unwrap();
        let pid_before = pid(&id);
        let id2 = ws.restart(&repo, "main", Kind::Claude(1)).unwrap();
        assert_eq!(id2, id);
        assert_ne!(pid(&id), pid_before);
        // still tagged and still in the slot
        let s = ws.slot().unwrap().unwrap();
        assert_eq!((s.id, s.kind), (id, Some(Kind::Claude(1))));
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn parallel_agents_in_one_worktree() {
    if !treex::tmux::installed() {
        return;
    }
    let (_tmp, repo) = temp_repo();
    let t = Tmux::new(format!("treex-test-agents-{}", std::process::id()));
    let tui = t
        .run(&["new-session", "-d", "-s", "a", "-x", "200", "-y", "50", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    let ws = Workspace { tmux: t.clone(), session: "a".into(), tui_pane: tui, sidebar_width: 30, claude_cmd: "sleep 600".into() };
    let result = std::panic::catch_unwind(|| {
        ws.show(&repo, "main", Kind::Claude(1)).unwrap();
        assert_eq!(ws.new_agent(&repo, "main").unwrap(), Kind::Claude(2));
        assert_eq!(ws.new_agent(&repo, "main").unwrap(), Kind::Claude(3));
        let kinds = |ws: &Workspace| ws.agents(&repo).unwrap().iter().map(|p| p.kind.unwrap()).collect::<Vec<_>>();
        assert_eq!(kinds(&ws), vec![Kind::Claude(1), Kind::Claude(2), Kind::Claude(3)]);
        assert!(ws.agents(&repo).unwrap().iter().all(|p| p.running()));

        // new agents start in the background; showing one swaps it in
        assert_eq!(ws.slot().unwrap().unwrap().kind, Some(Kind::Claude(1)));
        ws.show(&repo, "main", Kind::Claude(3)).unwrap();
        assert_eq!(ws.slot().unwrap().unwrap().kind, Some(Kind::Claude(3)));

        // closing one never reuses its number while a higher one lives
        ws.close(&repo, Kind::Claude(2)).unwrap();
        assert_eq!(kinds(&ws), vec![Kind::Claude(1), Kind::Claude(3)]);
        assert_eq!(ws.next_agent(&repo).unwrap(), Kind::Claude(4));
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn agent_is_marked_when_claude_exits_and_unmarked_on_restart() {
    if !treex::tmux::installed() {
        return;
    }
    let (_tmp, repo) = temp_repo();
    let t = Tmux::new(format!("treex-test-exit-{}", std::process::id()));
    let tui = t
        .run(&["new-session", "-d", "-s", "e", "-x", "200", "-y", "50", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    // `true` stands in for a claude that quits right away; the pane falls back to a shell
    let ws = Workspace { tmux: t.clone(), session: "e".into(), tui_pane: tui, sidebar_width: 30, claude_cmd: "true".into() };
    let result = std::panic::catch_unwind(|| {
        ws.show(&repo, "main", Kind::Claude(1)).unwrap();
        let exited = || ws.find_pane(&repo, Kind::Claude(1)).unwrap().unwrap().exited;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !exited() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(exited(), "the wrapper never set @treex_exited");

        let ws = Workspace { claude_cmd: "sleep 600".into(), ..ws.clone() };
        ws.restart(&repo, "main", Kind::Claude(1)).unwrap();
        let p = ws.find_pane(&repo, Kind::Claude(1)).unwrap().unwrap();
        assert!(!p.exited);
        assert!(p.running());
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn counts_commits_against_recorded_base() {
    let (_tmp, repo) = temp_repo();
    sh(&repo, "git branch dev");
    let dir = repo.parent().unwrap().join("wt-feat");
    git::add_worktree(&repo, &dir, "feat", "dev").unwrap();
    assert_eq!(git::base_of(&repo, "feat"), "dev");
    // a branch created elsewhere falls back to the default branch
    sh(&repo, "git branch other");
    assert_eq!(git::base_of(&repo, "other"), "main");

    let wt = || git::list_worktrees(&repo).unwrap().into_iter().find(|w| w.branch.as_deref() == Some("feat")).unwrap();
    let s = git::full_status(&repo, &wt()).unwrap();
    assert_eq!((s.base.as_deref(), s.base_ahead, s.base_behind), (Some("dev"), 0, 0));

    sh(&repo, "git checkout -q dev && echo 2 > b.txt && git add b.txt && git commit -qm d1 && git checkout -q main");
    sh(&dir, "git config user.email t@t && git config user.name t && echo 3 > c.txt && git add c.txt && git commit -qm f1");
    let s = git::full_status(&repo, &wt()).unwrap();
    assert_eq!((s.base_ahead, s.base_behind), (1, 1));

    // the main worktree has no base
    let main = git::list_worktrees(&repo).unwrap().remove(0);
    assert_eq!(git::full_status(&repo, &main).unwrap().base, None);

    // deleting the branch drops the recorded base
    git::remove_worktree(&repo, &dir, true).unwrap();
    git::delete_branch(&repo, "feat", true).unwrap();
    sh(&repo, "git branch feat");
    assert_eq!(git::base_of(&repo, "feat"), "main");
}

#[test]
fn hook_state_is_recorded_on_the_pane() {
    if !treex::tmux::installed() {
        return;
    }
    let (_tmp, repo) = temp_repo();
    let t = Tmux::new(format!("treex-test-hook-{}", std::process::id()));
    let tui = t
        .run(&["new-session", "-d", "-s", "h", "-x", "200", "-y", "50", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    let ws = Workspace { tmux: t.clone(), session: "h".into(), tui_pane: tui, sidebar_width: 30, claude_cmd: "sleep 600".into() };
    let result = std::panic::catch_unwind(|| {
        let agent = treex::tmux::MAIN_AGENT;
        let id = ws.ensure_pane(&repo, "main", agent).unwrap();
        assert_eq!(ws.find_pane(&repo, agent).unwrap().unwrap().state, None);

        // what `treex --hook waiting` does inside the pane, reaching tmux through $TMUX
        let sock = t.run(&["display-message", "-p", "#{socket_path}"]).unwrap();
        let exe = env!("CARGO_BIN_EXE_treex");
        let hook = |state: &str, pane: Option<&str>| {
            let mut c = Command::new(exe);
            c.args(["--hook", state]).env("TMUX", format!("{sock},1,0")).stdin(std::process::Stdio::null());
            match pane {
                Some(p) => c.env("TMUX_PANE", p),
                None => c.env_remove("TMUX_PANE"),
            };
            c.status().unwrap().success()
        };
        assert!(hook("waiting", Some(&id)));
        let p = ws.find_pane(&repo, agent).unwrap().unwrap();
        assert_eq!(p.state, Some(treex::hooks::ClaudeState::Waiting));
        assert!(p.state_at.unwrap() > 1_600_000_000);

        // unknown state or no pane: silently ignored, never an error for claude
        assert!(hook("bogus", Some(&id)));
        assert!(hook("done", None));
        assert_eq!(ws.find_pane(&repo, agent).unwrap().unwrap().state, Some(treex::hooks::ClaudeState::Waiting));

        // restarting clears the old state
        ws.restart(&repo, "main", agent).unwrap();
        assert_eq!(ws.find_pane(&repo, agent).unwrap().unwrap().state, None);
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn browsing_never_starts_claude_and_failed_delete_keeps_it() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use treex::app::{App, Mode};
    if !treex::tmux::installed() {
        return;
    }
    let (_tmp, repo) = temp_repo();
    for b in ["a", "b"] {
        git::add_worktree(&repo, &repo.parent().unwrap().join(b), b, "main").unwrap();
    }
    let wt_a = repo.parent().unwrap().join("a").canonicalize().unwrap();
    let t = Tmux::new(format!("treex-test-app-{}", std::process::id()));
    let tui = t
        .run(&["new-session", "-d", "-s", "a", "-x", "80", "-y", "24", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    let ws = Workspace { tmux: t.clone(), session: "a".into(), tui_pane: tui.clone(), sidebar_width: 30, claude_cmd: "sleep 600".into() };
    let result = std::panic::catch_unwind(|| {
        let mut app = App::new(Config::default(), repo.clone(), ws.clone());
        let press = |app: &mut App, c: KeyCode| app.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        let settle = |app: &mut App| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            app.tick();
        };
        settle(&mut app);
        press(&mut app, KeyCode::Char('j'));
        settle(&mut app);
        assert_eq!(app.selected().unwrap().wt.name(), "a");
        assert_eq!(ws.panes().unwrap().len(), 1, "browsing started something");

        press(&mut app, KeyCode::Enter);
        assert!(ws.find_pane(&wt_a, Kind::Claude(1)).unwrap().is_some());

        // the list keeps its width when the terminal grows
        t.run(&["resize-window", "-t", &tui, "-x", "160"]).unwrap();
        app.on_resize();
        assert_eq!(t.run(&["display-message", "-p", "-t", &tui, "#{pane_width}"]).unwrap(), "30");

        // locked after the confirmation opened: git refuses, the agent survives
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(&app.mode, Mode::ConfirmDelete { risks, force: false, .. } if risks.len() == 1));
        press(&mut app, KeyCode::Char('x')); // stray key: ignored
        assert!(matches!(app.mode, Mode::ConfirmDelete { .. }));
        sh(&repo, "git worktree lock ../a");
        press(&mut app, KeyCode::Char('y'));
        assert!(app.message.as_ref().unwrap().1);
        assert!(ws.find_pane(&wt_a, Kind::Claude(1)).unwrap().is_some());

        sh(&repo, "git worktree unlock ../a");
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('y'));
        assert!(matches!(&app.mode, Mode::ConfirmBranch(b) if b == "a"));
        assert!(ws.find_pane(&wt_a, Kind::Claude(1)).unwrap().is_none());
        press(&mut app, KeyCode::Esc);

        // filter by name, then clear
        for c in ['/', 'b'] {
            press(&mut app, KeyCode::Char(c));
        }
        assert_eq!((app.matches(), app.rows.len()), (1, 2));
        assert_eq!(app.selected().unwrap().wt.name(), "b");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.matches(), 2);
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn jump_visits_agents_in_order_and_bell_rings_once() {
    use treex::app::App;
    use treex::hooks::{ClaudeState, record};
    if !treex::tmux::installed() {
        return;
    }
    let (_tmp, repo) = temp_repo();
    let t = Tmux::new(format!("treex-test-jump-{}", std::process::id()));
    let tui = t
        .run(&["new-session", "-d", "-s", "j", "-x", "120", "-y", "30", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    let ws = Workspace { tmux: t.clone(), session: "j".into(), tui_pane: tui, sidebar_width: 30, claude_cmd: "sleep 600".into() };
    let dir = repo.parent().unwrap().join("a");
    git::add_worktree(&repo, &dir, "a", "main").unwrap();
    let wt_a = dir.canonicalize().unwrap();
    let result = std::panic::catch_unwind(|| {
        // main has one agent, `a` has two
        let main = ws.ensure_pane(&repo, "main", Kind::Claude(1)).unwrap();
        let a1 = ws.ensure_pane(&wt_a, "a", Kind::Claude(1)).unwrap();
        let a2 = ws.ensure_pane(&wt_a, "a", Kind::Claude(2)).unwrap();
        let mut app = App::new(Config::default(), repo.clone(), ws.clone());
        assert!(!ws.jump_next().unwrap(), "nobody waits yet");
        ws.show(&repo, "main", Kind::Claude(1)).unwrap();
        app.refresh();

        // finished earlier, but a blocked agent goes first
        record(&t, &a1, ClaudeState::Done, "ok; done;").unwrap();
        record(&t, &a2, ClaudeState::Waiting, "Bash: ls").unwrap();
        app.refresh();
        assert!(std::mem::take(&mut app.ring));
        let alert = || t.run(&["show-options", "-v", "-t", "j", "@treex_alert"]).unwrap();
        assert!(alert().starts_with("a 2 needs permission +1"), "{}", alert());
        app.refresh();
        assert!(!app.ring, "same wait, no second bell");

        // the late permission notification keeps the clock and the note
        t.set_pane_option(&a2, "@treex_state_at", "100").unwrap();
        record(&t, &a2, ClaudeState::Waiting, "").unwrap();
        let p = ws.find_pane(&wt_a, Kind::Claude(2)).unwrap().unwrap();
        assert_eq!((p.state_at, p.note.as_str()), (Some(100), "Bash: ls"));

        let slot = || ws.slot().unwrap().unwrap().id;
        // three presses faster than the TUI refreshes: both are visited
        for expected in [&a2, &a1, &a2] {
            assert!(ws.jump_next().unwrap());
            assert_eq!(&slot(), expected);
        }
        app.refresh();
        assert_eq!(app.selected_entry(), treex::app::Entry::Agent(1, Kind::Claude(2)), "selection follows");
        assert!(ws.jump_next().unwrap());
        app.refresh(); // a1 is in the slot now: seen
        assert!(ws.jump_next().unwrap());
        app.refresh();
        assert!(!ws.jump_next().unwrap(), "the only one left is already in the slot");
        assert_eq!(alert(), "", "in view: no alert");
        assert_ne!(slot(), main);
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}

#[test]
fn update_replaces_the_binary_only_when_the_checksum_matches() {
    let tmp = tempfile::tempdir().unwrap();
    sh(tmp.path(), r#"
        mkdir -p bin releases/download/v9.9.9 && cd releases/download/v9.9.9
        printf '#!/bin/sh\necho treex 9.9.9\n' > treex && chmod +x treex
        for t in aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl; do
            tar -czf treex-$t.tar.gz treex
            if command -v sha256sum >/dev/null; then sha256sum treex-$t.tar.gz; else shasum -a 256 treex-$t.tar.gz; fi > treex-$t.tar.gz.sha256
        done
        echo old > ../../../bin/treex"#);
    let exe = tmp.path().join("bin/treex");
    let releases = format!("file://{}/releases", tmp.path().display());

    assert!(treex::update::install(&releases, "v9.9.8", &exe).is_err(), "no such release");
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old\n");

    treex::update::install(&releases, "v9.9.9", &exe).unwrap();
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "treex 9.9.9\n");

    std::fs::write(&exe, "old\n").unwrap();
    sh(tmp.path(), "for f in releases/download/v9.9.9/*.tar.gz; do echo x >> $f; done");
    let err = treex::update::install(&releases, "v9.9.9", &exe).unwrap_err();
    assert_eq!(err.to_string(), "checksum mismatch");
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old\n");
    assert_eq!(std::fs::read_dir(tmp.path().join("bin")).unwrap().count(), 1, "leftovers");
}

#[test]
fn agents_can_be_renamed_and_closed_from_the_list() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use treex::app::{App, Entry, Mode};
    if !treex::tmux::installed() {
        return;
    }
    let (_tmp, repo) = temp_repo();
    let t = Tmux::new(format!("treex-test-rename-{}", std::process::id()));
    let tui = t
        .run(&["new-session", "-d", "-s", "r", "-x", "120", "-y", "30", "-P", "-F", "#{pane_id}", "sleep 600"])
        .unwrap();
    t.set_pane_option(&tui, "@treex_kind", "tui").unwrap();
    let ws = Workspace { tmux: t.clone(), session: "r".into(), tui_pane: tui, sidebar_width: 30, claude_cmd: "sleep 600".into() };
    let result = std::panic::catch_unwind(|| {
        ws.show(&repo, "main", Kind::Claude(1)).unwrap();
        ws.new_agent(&repo, "main").unwrap();
        ws.show(&repo, "main", Kind::Claude(2)).unwrap();
        let mut app = App::new(Config::default(), repo.clone(), ws.clone());
        assert_eq!(app.selected_entry(), Entry::Agent(0, Kind::Claude(2)));
        let press = |app: &mut App, c: KeyCode| app.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        let name = || ws.find_pane(&repo, Kind::Claude(2)).unwrap().unwrap().name;
        let current = || t.run(&["show-options", "-v", "-t", "r", "@treex_current"]).unwrap();

        // letters that are shortcuts elsewhere are plain text here
        press(&mut app, KeyCode::Char('e'));
        for c in "fix #1 q;".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(name(), "fix #1 q");
        assert_eq!(current(), "main · fix ##1 q");
        assert_eq!(app.agent_label(&repo, Kind::Claude(2)), "fix #1 q");
        assert_eq!(app.agent_label(&repo, Kind::Claude(1)), "claude");

        // esc keeps the name, and so does a restart
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(&app.mode, Mode::Rename { input, .. } if input == "fix #1 q"));
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Esc);
        ws.restart(&repo, "main", Kind::Claude(2)).unwrap();
        assert_eq!(name(), "fix #1 q");

        // an empty name brings the default back
        press(&mut app, KeyCode::Char('e'));
        for _ in 0..8 {
            press(&mut app, KeyCode::Backspace);
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!((name().as_str(), current().as_str()), ("", "main · claude 2"));

        press(&mut app, KeyCode::Char('x'));
        assert!(matches!(app.mode, Mode::ConfirmClose(_, Kind::Claude(2))));
        press(&mut app, KeyCode::Char('y'));
        assert!(ws.find_pane(&repo, Kind::Claude(2)).unwrap().is_none());
        assert!(ws.find_pane(&repo, Kind::Claude(1)).unwrap().is_some());
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}
