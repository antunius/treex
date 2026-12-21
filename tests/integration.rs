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

        ws.show(&wt_a, "main", Kind::Claude).unwrap();
        let s = ws.slot().unwrap().unwrap();
        assert_eq!(s.wt_path.as_deref(), Some(wt_a.as_path()));
        assert_eq!(s.kind, Some(Kind::Claude));
        let a_claude = s.id.clone();

        ws.show(&wt_b, "b", Kind::Claude).unwrap();
        let s = ws.slot().unwrap().unwrap();
        assert_eq!(s.wt_path.as_deref(), Some(wt_b.as_path()));
        // A's pane still alive, just not in the slot
        assert_eq!(ws.find_pane(&wt_a, Kind::Claude).unwrap().unwrap().id, a_claude);

        // toggle -> shell of b, toggle again -> claude of b
        ws.toggle_shell().unwrap();
        assert_eq!(ws.slot().unwrap().unwrap().kind, Some(Kind::Shell));
        ws.toggle_shell().unwrap();
        assert_eq!(ws.slot().unwrap().unwrap().kind, Some(Kind::Claude));

        // showing an already-running pane reuses it
        ws.show(&wt_a, "main", Kind::Claude).unwrap();
        assert_eq!(ws.slot().unwrap().unwrap().id, a_claude);

        // sidebar width enforced
        let w = t.run(&["display-message", "-p", "-t", &tui, "#{pane_width}"]).unwrap();
        assert_eq!(w, "30");

        // rebuild from any pane (what C-t does)
        let ws2 = Workspace::from_pane(t.clone(), &a_claude, 30, "sleep 600".into()).unwrap();
        assert_eq!(ws2.tui_pane, tui);

        ws.kill_worktree(&wt_b).unwrap();
        assert!(ws.find_pane(&wt_b, Kind::Claude).unwrap().is_none());
        assert!(ws.find_pane(&wt_b, Kind::Shell).unwrap().is_none());
        assert!(ws.find_pane(&wt_a, Kind::Claude).unwrap().is_some());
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
    assert_eq!(err, "git worktree add: invalid reference: main");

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
        ws.show(&repo, "main", Kind::Claude).unwrap();
        let id = ws.slot().unwrap().unwrap().id;
        let pid = |id: &str| t.run(&["display-message", "-p", "-t", id, "#{pane_pid}"]).unwrap();
        let pid_before = pid(&id);
        let id2 = ws.restart(&repo, "main", Kind::Claude).unwrap();
        assert_eq!(id2, id);
        assert_ne!(pid(&id), pid_before);
        // still tagged and still in the slot
        let s = ws.slot().unwrap().unwrap();
        assert_eq!((s.id, s.kind), (id, Some(Kind::Claude)));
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
        let id = ws.ensure_pane(&repo, "main", Kind::Claude).unwrap();
        assert_eq!(ws.find_pane(&repo, Kind::Claude).unwrap().unwrap().state, None);

        // what `treex --hook waiting` runs inside the pane, through $TMUX's socket path
        let sock = t.run(&["display-message", "-p", "#{socket_path}"]).unwrap();
        let exe = env!("CARGO_BIN_EXE_treex");
        let tmux_env = format!("{sock},1,0");
        let ok = Command::new(exe)
            .args(["--hook", "waiting"])
            .env("TMUX", &tmux_env)
            .env("TMUX_PANE", &id)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let p = ws.find_pane(&repo, Kind::Claude).unwrap().unwrap();
        assert_eq!(p.state, Some(treex::hooks::ClaudeState::Waiting));
        assert!(p.state_at.unwrap() > 1_600_000_000);

        // unknown state or no pane: silently ignored
        assert!(Command::new(exe).args(["--hook", "bogus"]).env("TMUX_PANE", &id).stdin(std::process::Stdio::null()).status().unwrap().success());
        assert!(Command::new(exe).args(["--hook", "done"]).env_remove("TMUX_PANE").stdin(std::process::Stdio::null()).status().unwrap().success());

        // restarting clears the old state
        ws.restart(&repo, "main", Kind::Claude).unwrap();
        assert_eq!(ws.find_pane(&repo, Kind::Claude).unwrap().unwrap().state, None);
    });
    let _ = t.run(&["kill-server"]);
    result.unwrap();
}
