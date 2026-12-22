//! Self-update: when treex opens, look for a newer GitHub release and install it over the
//! running binary with the bundled `install.sh` (checksum verified, atomic replace).

use crate::tr;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const INSTALL_SH: &str = include_str!("../install.sh");
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Where the releases live. `$TREEX_RELEASES_URL` overrides it, like in install.sh.
pub fn releases_url() -> String {
    std::env::var("TREEX_RELEASES_URL")
        .unwrap_or_else(|_| concat!(env!("CARGO_PKG_REPOSITORY"), "/releases").into())
}

/// `v1.2.3` or `1.2.3`. Anything else (pre-releases included) is None: never installed.
fn parse_version(s: &str) -> Option<[u64; 3]> {
    let mut parts = s.strip_prefix('v').unwrap_or(s).split('.');
    let mut next = || {
        let p = parts.next()?;
        p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?
    };
    let v = [next()?, next()?, next()?];
    parts.next().is_none().then_some(v)
}

/// The tag in the URL `/releases/latest` redirects to, when it is newer than `current`.
fn newer_tag(redirect: &str, current: &str) -> Option<String> {
    let (_, tag) = redirect.trim().rsplit_once("/tag/")?;
    (parse_version(tag)? > parse_version(current)?).then(|| tag.to_string())
}

/// Tag of the latest release if it is newer than this binary. None when up to date, offline
/// or slow to answer: opening treex must not depend on the network.
pub fn check(releases: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-sI", "--max-time", "2", "-o", "/dev/null", "-w", "%{redirect_url}"])
        .arg(format!("{releases}/latest"))
        .stderr(Stdio::null())
        .output()
        .ok()?;
    newer_tag(&String::from_utf8_lossy(&out.stdout), CURRENT)
}

/// The installed binary to replace, symlinks resolved. None for development builds
/// (debug, or anything under `target/`) and for binaries renamed by the user.
pub fn installed_binary() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        return None;
    }
    replaceable(std::env::current_exe().ok()?.canonicalize().ok()?)
}

fn replaceable(exe: PathBuf) -> Option<PathBuf> {
    let dev = exe.components().any(|c| c.as_os_str() == "target");
    (!dev && exe.file_name()? == "treex").then_some(exe)
}

/// Install release `tag` over `exe`.
pub fn install(releases: &str, tag: &str, exe: &Path) -> Result<()> {
    let dir = exe.parent().with_context(|| tr!("no permission to write in {}", exe.display()))?;
    // Checked before downloading, e.g. for a treex installed by root.
    let probe = dir.join(format!(".treex.probe-{}", std::process::id()));
    std::fs::write(&probe, "").with_context(|| tr!("no permission to write in {}", dir.display()))?;
    let _ = std::fs::remove_file(&probe);

    let out = Command::new("sh")
        .args(["-c", INSTALL_SH])
        .env("TREEX_RELEASES_URL", releases)
        .env("TREEX_VERSION", tag)
        .env("TREEX_INSTALL_DIR", dir)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{}", err.trim().lines().last().unwrap_or("install.sh").trim_start_matches("treex: "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_stable_releases_count() {
        let url = |t: &str| format!("https://github.com/antunius/treex/releases/tag/{t}");
        assert_eq!(newer_tag(&url("v0.2.0"), "0.1.0").as_deref(), Some("v0.2.0"));
        assert_eq!(newer_tag(&url("v0.10.0"), "0.9.9").as_deref(), Some("v0.10.0"));
        assert_eq!(newer_tag(&url("v0.1.0"), "0.1.0"), None);
        assert_eq!(newer_tag(&url("v0.1.0"), "0.2.0"), None);
        assert_eq!(newer_tag(&url("v0.2.0-rc1"), "0.1.0"), None);
        assert_eq!(newer_tag(&url("v1.2"), "0.1.0"), None);
        // no release yet: GitHub redirects to the list. Offline: nothing at all.
        assert_eq!(newer_tag("https://github.com/antunius/treex/releases", "0.1.0"), None);
        assert_eq!(newer_tag("", "0.1.0"), None);
    }

    #[test]
    fn development_builds_are_left_alone() {
        assert!(replaceable("/home/u/.local/bin/treex".into()).is_some());
        assert!(replaceable("/src/treex/target/release/treex".into()).is_none());
        assert!(replaceable("/home/u/bin/tx".into()).is_none());
    }
}
