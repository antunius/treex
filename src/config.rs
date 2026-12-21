use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG: &str = r#"# treex config
# IDE usada pela tecla `o`: intellij | vscode | cursor | comando custom com {path}
ide = "intellij"

# Comando rodado no pane "claude" de cada worktree
claude_cmd = "claude"

# Onde criar novas worktrees. Vazio = <pai-do-repo>/<repo>-wt/<branch>
worktrees_dir = ""

# Arquivos copiados do repo principal para cada nova worktree (se existirem)
copy_files = [".env"]

# Largura (colunas) da lista de worktrees à esquerda
sidebar_width = 30
"#;

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub ide: String,
    pub claude_cmd: String,
    pub worktrees_dir: String,
    pub copy_files: Vec<String>,
    pub sidebar_width: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ide: "intellij".into(),
            claude_cmd: "claude".into(),
            worktrees_dir: String::new(),
            copy_files: vec![".env".into()],
            sidebar_width: 30,
        }
    }
}

/// `~/.config/treex` (also on macOS, where dirs::config_dir would be Application Support).
pub fn config_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("treex")
}

/// Path of config.toml: `$TREEX_CONFIG` or `~/.config/treex/config.toml`.
pub fn config_path() -> PathBuf {
    match std::env::var_os("TREEX_CONFIG") {
        Some(p) => PathBuf::from(p),
        None => config_dir().join("config.toml"),
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).context("config.toml inválido")
    }

    /// Load `~/.config/treex/config.toml`, writing the default file on first run.
    /// `$TREEX_CONFIG` overrides the path.
    pub fn load() -> Result<Self> {
        let path = config_path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&path, DEFAULT_CONFIG)?;
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("lendo {}", path.display()))?;
        Self::parse(&text)
    }

    /// Directory for a new worktree of `branch` in repo `root`.
    pub fn worktree_path(&self, root: &Path, branch: &str) -> PathBuf {
        let name = crate::util::sanitize(branch);
        if !self.worktrees_dir.trim().is_empty() {
            let base = expand_tilde(self.worktrees_dir.trim());
            let repo = root.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            return base.join(repo).join(name);
        }
        let repo = root.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let parent = root.parent().unwrap_or(root);
        parent.join(format!("{repo}-wt")).join(name)
    }
}

fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_matches_default_struct() {
        assert_eq!(Config::parse(DEFAULT_CONFIG).unwrap(), Config::default());
    }

    #[test]
    fn partial_config_uses_defaults() {
        let c = Config::parse("ide = \"cursor\"").unwrap();
        assert_eq!(c.ide, "cursor");
        assert_eq!(c.claude_cmd, "claude");
        assert_eq!(c.sidebar_width, 30);
    }

    #[test]
    fn worktree_path_default_is_sibling_dir() {
        let c = Config::default();
        let p = c.worktree_path(Path::new("/x/ml-learning"), "feat/a");
        assert_eq!(p, PathBuf::from("/x/ml-learning-wt/feat-a"));
    }

    #[test]
    fn worktree_path_custom_dir() {
        let c = Config { worktrees_dir: "/wts".into(), ..Config::default() };
        let p = c.worktree_path(Path::new("/x/repo"), "b");
        assert_eq!(p, PathBuf::from("/wts/repo/b"));
    }
}
