//! Opening things outside the terminal: IDE, file manager and clipboard. Each platform has a
//! list of commands to try, in order; the first one that is installed wins.

use crate::tmux::Tmux;
use crate::tr;
use anyhow::{Context, Result, bail};
use std::io::{ErrorKind, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    /// Linux, and any other unix with the freedesktop tools.
    Linux,
    /// Linux inside Windows, where Windows programs can be started too.
    Wsl,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "macos") {
            return Platform::MacOs;
        }
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        Self::from_kernel(&kernel)
    }

    /// WSL kernels are named like `5.15.153.1-microsoft-standard-WSL2`.
    fn from_kernel(release: &str) -> Platform {
        if release.to_ascii_lowercase().contains("microsoft") { Platform::Wsl } else { Platform::Linux }
    }

    /// What to tell a user who has no tmux.
    pub fn tmux_hint(self) -> String {
        match self {
            Platform::MacOs => tr!("treex needs tmux. Install it with: brew install tmux"),
            _ => tr!("treex needs tmux 3.2+. Install it with your package manager, e.g.: sudo apt install tmux"),
        }
    }
}

type Cmd = (String, Vec<String>);

fn cmd(prog: &str, args: &[&str]) -> Cmd {
    (prog.into(), args.iter().map(|a| a.to_string()).collect())
}

/// Commands that open `path` in the configured IDE.
pub fn ide_commands(platform: Platform, ide: &str, path: &Path) -> Vec<Cmd> {
    let p = path.to_string_lossy().to_string();
    match ide.trim() {
        "intellij" | "idea" => match platform {
            Platform::MacOs => vec![cmd("open", &["-na", "IntelliJ IDEA.app", "--args", &p])],
            // JetBrains Toolbox script, snaps, tarball
            _ => ["idea", "intellij-idea-ultimate", "intellij-idea-community", "idea.sh"]
                .iter()
                .map(|prog| cmd(prog, &[&p]))
                .collect(),
        },
        "vscode" | "code" => vec![cmd("code", &[&p])],
        "cursor" => vec![cmd("cursor", &[&p])],
        custom => {
            let quoted = crate::util::shell_quote(&p);
            let line = if custom.contains("{path}") {
                custom.replace("{path}", &quoted)
            } else {
                format!("{custom} {quoted}")
            };
            vec![cmd("sh", &["-c", &line])]
        }
    }
}

/// Commands that open `path` in the file manager. They run with `path` as current directory.
fn file_manager_commands(platform: Platform, path: &Path) -> Vec<Cmd> {
    let p = path.to_string_lossy();
    match platform {
        Platform::MacOs => vec![cmd("open", &[&p])],
        Platform::Linux => vec![cmd("xdg-open", &[&p])],
        // explorer.exe doesn't understand Linux paths, but `.` is translated for it
        Platform::Wsl => vec![cmd("explorer.exe", &["."]), cmd("xdg-open", &[&p])],
    }
}

/// Commands that copy their stdin to the system clipboard.
fn clipboard_commands(platform: Platform, wayland: bool, x11: bool) -> Vec<Cmd> {
    let mut v = Vec::new();
    match platform {
        Platform::MacOs => return vec![cmd("pbcopy", &[])],
        Platform::Wsl => v.push(cmd("clip.exe", &[])),
        Platform::Linux => {}
    }
    if wayland {
        v.push(cmd("wl-copy", &[]));
    }
    if x11 {
        v.push(cmd("xclip", &["-selection", "clipboard"]));
        v.push(cmd("xsel", &["--clipboard", "--input"]));
    }
    v
}

/// Start the first installed command, detached from the terminal. None: none is installed.
fn spawn_first(cmds: &[Cmd], cwd: &Path) -> std::io::Result<Option<()>> {
    for (prog, args) in cmds {
        let child = Command::new(prog)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Its own group, so closing the tmux session doesn't take the program down.
            .process_group(0)
            .spawn();
        match child {
            Ok(_) => return Ok(Some(())),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

pub fn open_ide(ide: &str, path: &Path) -> Result<()> {
    let cmds = ide_commands(Platform::current(), ide, path);
    let failed = || tr!("couldn't open the IDE ({})", cmds[0].0);
    // A missing folder also gives NotFound; don't blame the IDE for it.
    std::fs::metadata(path).with_context(failed)?;
    spawn_first(&cmds, path).with_context(failed)?.with_context(failed)
}

pub fn open_file_manager(path: &Path) -> Result<()> {
    let cmds = file_manager_commands(Platform::current(), path);
    let failed = || tr!("couldn't open the file manager ({})", cmds[0].0);
    std::fs::metadata(path).with_context(failed)?;
    spawn_first(&cmds, path).with_context(failed)?.with_context(failed)
}

/// Feed `input` to a command; an error when it isn't installed or fails.
fn pipe_to(mut command: Command, input: &[u8]) -> Result<()> {
    let mut child =
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let written = child.stdin.take().context("no stdin")?.write_all(input);
    let status = child.wait()?;
    written?;
    if !status.success() {
        bail!("{status}");
    }
    Ok(())
}

/// clip.exe reads non-ASCII text correctly only as UTF-16.
fn clipboard_bytes(prog: &str, text: &str) -> Vec<u8> {
    if prog == "clip.exe" && !text.is_ascii() {
        return text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    }
    text.as_bytes().to_vec()
}

/// Copy with the system's clipboard tool. Without one (a server over SSH, say), tmux asks the
/// terminal to do it (OSC 52).
pub fn copy_to_clipboard(text: &str, tmux: &Tmux) -> Result<()> {
    let has = |var: &str| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    for (prog, args) in clipboard_commands(Platform::current(), has("WAYLAND_DISPLAY"), has("DISPLAY")) {
        let mut c = Command::new(&prog);
        c.args(&args);
        if pipe_to(c, &clipboard_bytes(&prog, text)).is_ok() {
            return Ok(());
        }
    }
    let mut c = tmux.command();
    c.args(["load-buffer", "-w", "-"]);
    pipe_to(c, text.as_bytes()).with_context(|| tr!("couldn't copy to the clipboard"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progs(cmds: Vec<Cmd>) -> Vec<String> {
        cmds.into_iter().map(|c| c.0).collect()
    }

    #[test]
    fn detects_wsl_by_kernel() {
        assert_eq!(Platform::from_kernel("5.15.153.1-microsoft-standard-WSL2\n"), Platform::Wsl);
        assert_eq!(Platform::from_kernel("4.4.0-19041-Microsoft"), Platform::Wsl);
        assert_eq!(Platform::from_kernel("6.8.0-45-generic"), Platform::Linux);
        assert_eq!(Platform::from_kernel(""), Platform::Linux);
    }

    #[test]
    fn builtin_ides() {
        let p = Path::new("/a/b");
        assert_eq!(
            ide_commands(Platform::MacOs, "intellij", p),
            vec![cmd("open", &["-na", "IntelliJ IDEA.app", "--args", "/a/b"])]
        );
        assert_eq!(ide_commands(Platform::Linux, "intellij", p)[0], cmd("idea", &["/a/b"]));
        for platform in [Platform::MacOs, Platform::Linux, Platform::Wsl] {
            assert_eq!(ide_commands(platform, "vscode", p), vec![cmd("code", &["/a/b"])]);
            assert_eq!(ide_commands(platform, "cursor", p), vec![cmd("cursor", &["/a/b"])]);
        }
    }

    #[test]
    fn custom_ide_with_placeholder() {
        let ide = |ide: &str, p: &str| ide_commands(Platform::Linux, ide, Path::new(p));
        assert_eq!(ide("zed {path}", "/a b"), vec![cmd("sh", &["-c", "zed '/a b'"])]);
        assert_eq!(ide("subl", "/x"), vec![cmd("sh", &["-c", "subl /x"])]);
    }

    #[test]
    fn clipboard_tool_follows_the_display() {
        assert_eq!(progs(clipboard_commands(Platform::MacOs, false, true)), ["pbcopy"]);
        assert_eq!(progs(clipboard_commands(Platform::Linux, true, true)), ["wl-copy", "xclip", "xsel"]);
        assert_eq!(progs(clipboard_commands(Platform::Linux, false, true)), ["xclip", "xsel"]);
        assert!(clipboard_commands(Platform::Linux, false, false).is_empty());
        assert_eq!(progs(clipboard_commands(Platform::Wsl, false, false)), ["clip.exe"]);
    }

    #[test]
    fn clip_exe_gets_utf16_only_when_needed() {
        assert_eq!(clipboard_bytes("clip.exe", "/a"), b"/a");
        assert_eq!(clipboard_bytes("clip.exe", "é"), [0xe9, 0x00]);
        assert_eq!(clipboard_bytes("xclip", "é"), "é".as_bytes());
    }

    #[test]
    fn missing_programs_are_skipped() {
        let missing = cmd("treex-no-such-program", &[]);
        let dir = std::env::temp_dir();
        assert_eq!(spawn_first(std::slice::from_ref(&missing), &dir).unwrap(), None);
        assert_eq!(spawn_first(&[missing, cmd("true", &[])], &dir).unwrap(), Some(()));
    }

    #[test]
    fn pipe_reports_failure() {
        assert!(pipe_to(Command::new("cat"), b"x").is_ok());
        assert!(pipe_to(Command::new("false"), b"").is_err());
        assert!(pipe_to(Command::new("treex-no-such-program"), b"x").is_err());
    }
}
