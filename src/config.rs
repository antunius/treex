use anyhow::{Context, Result};
use crate::i18n::Lang;
use serde::Deserialize;
use std::path::{Path, PathBuf};

const DEFAULT_CONFIG_EN: &str = r#"# treex config
# Interface language: en | pt
language = "en"

# IDE opened by the `o` key: intellij | vscode | cursor | custom command with {path}
ide = "intellij"

# Command run in each worktree's "claude" pane
claude_cmd = "claude"

# Hooks in claude (via --settings) so the list shows whether it is working,
# waiting for you or done. Your ~/.claude is left untouched.
claude_hooks = true

# Where new worktrees are created. Empty = <repo-parent>/<repo>-wt/<branch>
worktrees_dir = ""

# Files copied from the main repo into each new worktree (when they exist)
copy_files = [".env"]

# Width (columns) of the worktree list on the left
sidebar_width = 30
"#;

const DEFAULT_CONFIG_PT: &str = r#"# treex config
# Idioma da interface: en | pt
language = "pt"

# IDE usada pela tecla `o`: intellij | vscode | cursor | comando custom com {path}
ide = "intellij"

# Comando rodado no pane "claude" de cada worktree
claude_cmd = "claude"

# Hooks no claude (via --settings) para mostrar na lista se ele está trabalhando,
# esperando você ou terminou. Não altera o seu ~/.claude.
claude_hooks = true

# Onde criar novas worktrees. Vazio = <pai-do-repo>/<repo>-wt/<branch>
worktrees_dir = ""

# Arquivos copiados do repo principal para cada nova worktree (se existirem)
copy_files = [".env"]

# Largura (colunas) da lista de worktrees à esquerda
sidebar_width = 30
"#;

/// The config file written on first run, commented in `lang`.
pub fn default_config(lang: Lang) -> &'static str {
    match lang {
        Lang::En => DEFAULT_CONFIG_EN,
        Lang::Pt => DEFAULT_CONFIG_PT,
    }
}

/// `text` with its `language = ...` line set to `lang` (added at the top if missing).
pub fn with_language(text: &str, lang: Lang) -> String {
    let line = format!("language = \"{}\"", lang.code());
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            if !found && l.trim_start().starts_with("language") && l.contains('=') {
                found = true;
                line.clone()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        out.insert(0, line);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub language: Lang,
    pub ide: String,
    pub claude_cmd: String,
    pub claude_hooks: bool,
    pub worktrees_dir: String,
    pub copy_files: Vec<String>,
    pub sidebar_width: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: Lang::En,
            ide: "intellij".into(),
            claude_cmd: "claude".into(),
            claude_hooks: true,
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
        toml::from_str(text).context(crate::tr!("invalid config.toml", "config.toml inválido"))
    }

    /// Load `~/.config/treex/config.toml`, writing the default file on first run.
    /// `$TREEX_CONFIG` overrides the path.
    pub fn load() -> Result<Self> {
        let path = config_path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&path, default_config(Lang::En))?;
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| crate::trf!("reading {}", "lendo {}", path.display()))?;
        Self::parse(&text)
    }

    /// Store `lang` in config.toml: a new file commented in that language, or the
    /// `language` line of the existing one (the rest is kept).
    pub fn save_language(lang: Lang) -> Result<()> {
        let path = config_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => with_language(&t, lang),
            Err(_) => default_config(lang).to_string(),
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, text)?;
        Ok(())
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
    fn default_files_match_default_struct() {
        assert_eq!(Config::parse(default_config(Lang::En)).unwrap(), Config::default());
        let pt = Config::parse(default_config(Lang::Pt)).unwrap();
        assert_eq!(pt, Config { language: Lang::Pt, ..Config::default() });
    }

    #[test]
    fn rewrites_language_line() {
        let pt = with_language(default_config(Lang::En), Lang::Pt);
        assert_eq!(Config::parse(&pt).unwrap().language, Lang::Pt);
        assert_eq!(pt.matches("language =").count(), 1);
        let added = with_language("ide = \"vscode\"\n", Lang::Pt);
        assert_eq!(added, "language = \"pt\"\nide = \"vscode\"\n");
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
