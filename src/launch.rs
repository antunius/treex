use crate::{tr, trf};
use anyhow::{Context, Result};
use std::path::Path;
use std::process::{Command, Stdio};

/// Program + args that open `path` in the configured IDE.
pub fn ide_command(ide: &str, path: &Path) -> (String, Vec<String>) {
    let p = path.to_string_lossy().to_string();
    match ide.trim() {
        "intellij" | "idea" => (
            "open".into(),
            vec!["-na".into(), "IntelliJ IDEA.app".into(), "--args".into(), p],
        ),
        "vscode" | "code" => ("code".into(), vec![p]),
        "cursor" => ("cursor".into(), vec![p]),
        custom => {
            let quoted = crate::util::shell_quote(&p);
            let cmd = if custom.contains("{path}") {
                custom.replace("{path}", &quoted)
            } else {
                format!("{custom} {quoted}")
            };
            ("sh".into(), vec!["-c".into(), cmd])
        }
    }
}

pub fn open_ide(ide: &str, path: &Path) -> Result<()> {
    let (prog, args) = ide_command(ide, path);
    Command::new(&prog)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| trf!("couldn't open the IDE ({prog})", "não consegui abrir a IDE ({prog})"))?;
    Ok(())
}

pub fn copy_to_clipboard(text: &str) -> Result<()> {
    use std::io::Write;
    let mut child = Command::new("pbcopy")
        .stdin(Stdio::piped())
        .spawn()
        .context(tr!("pbcopy not available", "pbcopy não disponível"))?;
    child.stdin.take().context("no stdin")?.write_all(text.as_bytes())?;
    child.wait()?;
    Ok(())
}

pub fn open_finder(path: &Path) -> Result<()> {
    Command::new("open")
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context(tr!("couldn't open Finder", "não consegui abrir o Finder"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_ides() {
        let p = Path::new("/a/b");
        assert_eq!(
            ide_command("intellij", p),
            ("open".into(), vec!["-na".into(), "IntelliJ IDEA.app".into(), "--args".into(), "/a/b".into()])
        );
        assert_eq!(ide_command("vscode", p), ("code".into(), vec!["/a/b".into()]));
        assert_eq!(ide_command("cursor", p), ("cursor".into(), vec!["/a/b".into()]));
    }

    #[test]
    fn custom_ide_with_placeholder() {
        let (prog, args) = ide_command("zed {path}", Path::new("/a b"));
        assert_eq!(prog, "sh");
        assert_eq!(args, vec!["-c".to_string(), "zed '/a b'".to_string()]);
        let (_, args) = ide_command("subl", Path::new("/x"));
        assert_eq!(args[1], "subl /x");
    }
}
