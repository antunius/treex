use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::tr;

#[derive(Debug, Clone, PartialEq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: String,
    /// Short branch name (`feat-x`), None when detached.
    pub branch: Option<String>,
    pub is_main: bool,
    pub prunable: bool,
    pub locked: bool,
}

impl Worktree {
    /// Display name: branch, or the directory name when detached.
    pub fn name(&self) -> String {
        match &self.branch {
            Some(b) => b.clone(),
            None => self
                .path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "?".into()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub changed: usize,
    /// Against the upstream.
    pub ahead: u32,
    pub behind: u32,
    /// Ref the branch is compared to (the base it was created from), if any.
    pub base: Option<String>,
    pub base_ahead: u32,
    pub base_behind: u32,
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        // Never hang waiting for credentials (pull/fetch run without a terminal).
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .with_context(|| tr!("failed to run git"))?;
    if !out.status.success() {
        // Only git's own message (without the long paths of the command line).
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr
            .lines()
            .map(|l| l.trim().trim_start_matches("fatal: ").trim_start_matches("error: "))
            .filter(|l| !l.is_empty() && !l.starts_with("hint:"))
            .collect::<Vec<_>>()
            .join(" ");
        bail!("git {}: {}", args.iter().take(2).copied().collect::<Vec<_>>().join(" "), msg);
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Parse `git worktree list --porcelain`.
pub fn parse_worktree_list(text: &str) -> Vec<Worktree> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut path = None;
        let mut head = String::new();
        let mut branch = None;
        let mut prunable = false;
        let mut bare = false;
        let mut locked = false;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(p));
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                head = h.to_string();
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            } else if line.starts_with("prunable") {
                prunable = true;
            } else if line == "locked" || line.starts_with("locked ") {
                locked = true;
            } else if line == "bare" {
                bare = true;
            }
        }
        if let (Some(path), false) = (path, bare) {
            let is_main = out.is_empty();
            out.push(Worktree { path, head, branch, is_main, prunable, locked });
        }
    }
    out
}

/// Parse `git status --porcelain=2 --branch`.
pub fn parse_status(text: &str) -> Status {
    let mut s = Status::default();
    for line in text.lines() {
        if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    s.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    s.behind = n.parse().unwrap_or(0);
                }
            }
        } else if !line.starts_with('#') && !line.is_empty() {
            s.changed += 1;
        }
    }
    s
}

/// Parse `git rev-list --left-right --count A...B` -> (left, right).
pub fn parse_left_right(text: &str) -> Option<(u32, u32)> {
    let mut it = text.split_whitespace().map(|n| n.parse::<u32>());
    match (it.next(), it.next()) {
        (Some(Ok(l)), Some(Ok(r))) => Some((l, r)),
        _ => None,
    }
}

/// Main worktree root for any path inside a repo (or inside one of its worktrees).
pub fn repo_root(path: &Path) -> Result<PathBuf> {
    git(path, &["rev-parse", "--git-dir"])
        .with_context(|| tr!("{} is not a git repository", path.display()))?;
    let list = list_worktrees(path)?;
    list.into_iter()
        .next()
        .map(|w| w.path)
        .with_context(|| tr!("no worktree found"))
}

pub fn list_worktrees(root: &Path) -> Result<Vec<Worktree>> {
    Ok(parse_worktree_list(&git(root, &["worktree", "list", "--porcelain"])?))
}

pub fn status(path: &Path) -> Result<Status> {
    Ok(parse_status(&git(path, &["status", "--porcelain=2", "--branch"])?))
}

/// Status plus the counts against the base of the worktree's branch.
pub fn full_status(root: &Path, wt: &Worktree) -> Result<Status> {
    let mut s = status(&wt.path)?;
    if let (Some(branch), false) = (&wt.branch, wt.is_main) {
        let base = base_of(root, branch);
        if &base != branch {
            if let Ok((ahead, behind)) = base_counts(&wt.path, &base) {
                s.base_ahead = ahead;
                s.base_behind = behind;
                s.base = Some(base);
            }
        }
    }
    Ok(s)
}

/// Remember the base a branch was created from (`branch.<b>.treexBase`).
pub fn set_base(root: &Path, branch: &str, base: &str) -> Result<()> {
    git(root, &["config", &format!("branch.{branch}.treexBase"), base])?;
    Ok(())
}

/// Base recorded at creation, else the default branch.
pub fn base_of(root: &Path, branch: &str) -> String {
    match git(root, &["config", "--get", &format!("branch.{branch}.treexBase")]) {
        Ok(b) if !b.trim().is_empty() => b.trim().to_string(),
        _ => default_branch(root),
    }
}

/// (ahead, behind) of HEAD relative to `base`.
pub fn base_counts(path: &Path, base: &str) -> Result<(u32, u32)> {
    let out = git(path, &["rev-list", "--left-right", "--count", &format!("{base}...HEAD")])?;
    let (behind, ahead) = parse_left_right(&out).with_context(|| tr!("unexpected rev-list output"))?;
    Ok((ahead, behind))
}

pub fn current_branch(root: &Path) -> Result<String> {
    Ok(git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string())
}

/// Default base for new worktrees: `main`, else `master`, else origin's HEAD branch,
/// else the current branch.
pub fn default_branch(root: &Path) -> String {
    for b in ["main", "master"] {
        if branch_exists(root, b) {
            return b.to_string();
        }
    }
    if let Ok(r) = git(root, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        let r = r.trim();
        if !r.is_empty() {
            return r.to_string();
        }
    }
    current_branch(root).unwrap_or_else(|_| "HEAD".into())
}

pub fn has_upstream(path: &Path) -> bool {
    git(path, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_ok()
}

/// Last non-empty line of a git command's output, as a one-line summary.
fn summary(out: &str) -> String {
    out.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("ok").to_string()
}

/// Commits reachable only from this worktree's HEAD. Removing a detached worktree loses them;
/// with a branch checked out it is always 0, since the branch keeps them.
pub fn orphan_commits(path: &Path) -> usize {
    git(path, &["rev-list", "--count", "HEAD", "--not", "--branches", "--tags", "--remotes"])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Turn the common remote failures into a cause plus a next step; others pass through.
fn explain_remote(e: anyhow::Error) -> anyhow::Error {
    let msg = e.to_string();
    let has = |s: &str| msg.contains(s);
    let friendly = if has("does not appear to be a git repository") {
        tr!("this repository has no 'origin' remote")
    } else if has("couldn't find remote ref") {
        tr!("branch not on origin yet: push it first")
    } else if has("Not possible to fast-forward") || has("Diverging branches") {
        tr!("diverged from the remote: merge or rebase in the shell (s)")
    } else if has("would be overwritten") {
        tr!("local changes would be overwritten: commit them first")
    } else if has("Could not read from remote") || has("Could not resolve host") || has("could not read Username") {
        tr!("couldn't reach origin: check your network and credentials")
    } else {
        return e;
    };
    anyhow::anyhow!(friendly)
}

/// Fast-forward pull. Uses the upstream if set, otherwise `origin <branch>`.
pub fn pull(path: &Path, branch: Option<&str>) -> Result<String> {
    let out = if has_upstream(path) {
        git(path, &["pull", "--ff-only"]).map_err(explain_remote)?
    } else {
        let Some(b) = branch else { bail!("{}", tr!("detached HEAD worktree: no branch to pull")) };
        git(path, &["pull", "--ff-only", "origin", b]).map_err(explain_remote)?
    };
    Ok(summary(&out))
}

pub fn fetch(path: &Path) -> Result<String> {
    git(path, &["fetch", "origin"]).map_err(explain_remote)?;
    Ok("fetch ok".into())
}

/// False for a freshly `git init`-ed repo (unborn HEAD): worktrees need a commit.
pub fn has_commits(root: &Path) -> bool {
    git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok()
}

pub fn branch_exists(root: &Path, branch: &str) -> bool {
    git(root, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
}

pub fn valid_branch_name(root: &Path, branch: &str) -> bool {
    !branch.trim().is_empty() && git(root, &["check-ref-format", "--branch", branch]).is_ok()
}

/// Branches offered as a base: `default` first, then local ones, then remote ones,
/// each group by most recent commit.
pub fn base_branches(root: &Path, default: &str) -> Vec<String> {
    let args = ["for-each-ref", "--sort=-committerdate", "--format=%(refname)%09%(symref)", "refs/heads", "refs/remotes"];
    let (local, remote) = parse_branches(&git(root, &args).unwrap_or_default());
    let rest = local.into_iter().chain(remote).filter(|b| b != default);
    std::iter::once(default.to_string()).chain(rest).collect()
}

/// Split `refname<TAB>symref` lines into (local, remote) short names, skipping
/// symbolic refs such as `origin/HEAD`.
fn parse_branches(out: &str) -> (Vec<String>, Vec<String>) {
    let (mut local, mut remote) = (Vec::new(), Vec::new());
    for line in out.lines() {
        let (name, symref) = line.split_once('\t').unwrap_or((line, ""));
        if !symref.is_empty() {
            continue;
        }
        if let Some(b) = name.strip_prefix("refs/heads/") {
            local.push(b.to_string());
        } else if let Some(b) = name.strip_prefix("refs/remotes/") {
            remote.push(b.to_string());
        }
    }
    (local, remote)
}

/// Create a worktree at `dir`. Checks out `branch` if it exists, otherwise creates it from `base`.
pub fn add_worktree(root: &Path, dir: &Path, branch: &str, base: &str) -> Result<()> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let dir_s = dir.to_string_lossy();
    if branch_exists(root, branch) {
        git(root, &["worktree", "add", &dir_s, branch])?;
    } else {
        let mut args = vec!["worktree", "add"];
        // Starting `feat` from `origin/main` must not make it track (and pull from) origin/main;
        // `feat` from `origin/feat` should track it.
        if base.split_once('/').is_none_or(|(_, b)| b != branch) {
            args.push("--no-track");
        }
        args.extend(["-b", branch, &dir_s, base]);
        git(root, &args)?;
        // remembered for the ahead/behind counts against the base
        if base != "HEAD" {
            let _ = set_base(root, branch, base);
        }
    }
    Ok(())
}

pub fn remove_worktree(root: &Path, dir: &Path, force: bool) -> Result<()> {
    let dir_s = dir.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&dir_s);
    git(root, &args)?;
    Ok(())
}

pub fn delete_branch(root: &Path, branch: &str, force: bool) -> Result<()> {
    git(root, &["branch", if force { "-D" } else { "-d" }, branch])?;
    Ok(())
}

/// Copy files listed in config from the main repo into a new worktree (skips missing ones).
pub fn copy_files(root: &Path, dest: &Path, files: &[String]) -> Result<Vec<String>> {
    let mut copied = Vec::new();
    for f in files {
        let src = root.join(f);
        let dst = dest.join(f);
        if src.is_file() && !dst.exists() {
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::copy(&src, &dst)?;
            copied.push(f.clone());
        }
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "worktree /r/main\nHEAD aaa\nbranch refs/heads/main\n\n\
worktree /r-wt/feat\nHEAD bbb\nbranch refs/heads/feat/x\n\n\
worktree /r-wt/det\nHEAD ccc\ndetached\n\n\
worktree /gone\nHEAD ddd\nbranch refs/heads/old\nprunable gitdir file points to non-existent location\n\n\
worktree /lk\nHEAD eee\nbranch refs/heads/lk\nlocked on usb disk\n";

    #[test]
    fn parses_worktree_list() {
        let w = parse_worktree_list(LIST);
        assert_eq!(w.len(), 5);
        assert!(w[0].is_main);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert_eq!(w[1].name(), "feat/x");
        assert!(!w[1].is_main);
        assert_eq!(w[2].branch, None);
        assert_eq!(w[2].name(), "det");
        assert!(w[3].prunable && !w[3].locked);
        assert!(w[4].locked);
    }

    #[test]
    fn skips_bare_main() {
        let w = parse_worktree_list("worktree /r.git\nbare\n\nworktree /r/a\nHEAD a\nbranch refs/heads/a\n");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].name(), "a");
    }

    #[test]
    fn parses_left_right() {
        assert_eq!(parse_left_right("5\t2\n"), Some((5, 2)));
        assert_eq!(parse_left_right("0 0"), Some((0, 0)));
        assert_eq!(parse_left_right(""), None);
        assert_eq!(parse_left_right("x 1"), None);
    }

    #[test]
    fn parses_status() {
        let s = parse_status(
            "# branch.oid abc\n# branch.head feat\n# branch.upstream origin/feat\n# branch.ab +2 -1\n\
1 .M N... 100644 100644 100644 a b src/x.rs\n? new.txt\n",
        );
        assert_eq!(s, Status { changed: 2, ahead: 2, behind: 1, ..Status::default() });
        assert_eq!(parse_status("# branch.head main\n"), Status::default());
    }

    #[test]
    fn parses_branches_and_skips_symbolic_refs() {
        let (local, remote) = parse_branches(
            "refs/remotes/origin/HEAD\trefs/remotes/origin/main\nrefs/remotes/origin/main\t\nrefs/heads/feat/x\t\n",
        );
        assert_eq!(local, ["feat/x"]);
        assert_eq!(remote, ["origin/main"]);
    }
}
