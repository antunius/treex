//! Tiny gettext-style i18n: the English text is the key, `PT_BR` maps it to Brazilian
//! Portuguese. Use `tr!("text with {}", arg)`; `{}` placeholders are filled in order.

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    PtBr,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Lang> {
        match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "en" | "en-us" | "en-gb" | "english" => Some(Lang::En),
            "pt" | "pt-br" | "portuguese" | "português" => Some(Lang::PtBr),
            _ => None,
        }
    }
}

static LANG: OnceLock<Lang> = OnceLock::new();

/// Set the UI language once at startup.
pub fn set(lang: Lang) {
    let _ = LANG.set(lang);
}

pub fn lang() -> Lang {
    *LANG.get().unwrap_or(&Lang::En)
}

/// `$TREEX_LANG` wins over the config value; unknown values fall back to English.
pub fn resolve(config_lang: &str) -> Lang {
    std::env::var("TREEX_LANG")
        .ok()
        .and_then(|v| Lang::parse(&v))
        .or_else(|| Lang::parse(config_lang))
        .unwrap_or(Lang::En)
}

pub fn t_in(lang: Lang, en: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::PtBr => PT_BR.iter().find(|(k, _)| *k == en).map(|(_, v)| *v).unwrap_or(en),
    }
}

pub fn t(en: &'static str) -> &'static str {
    t_in(lang(), en)
}

/// Replace each `{}` in `template` with the next argument.
pub fn fill(template: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut args = args.iter();
    let mut rest = template;
    while let Some(i) = rest.find("{}") {
        out.push_str(&rest[..i]);
        out.push_str(args.next().map(String::as_str).unwrap_or("{}"));
        rest = &rest[i + 2..];
    }
    out.push_str(rest);
    out
}

#[macro_export]
macro_rules! tr {
    ($s:literal) => {
        $crate::i18n::t($s).to_string()
    };
    ($s:literal, $($a:expr),+ $(,)?) => {
        $crate::i18n::fill($crate::i18n::t($s), &[$(::std::string::ToString::to_string(&$a)),+])
    };
}

pub const PT_BR: &[(&str, &str)] = &[
    // list + footer
    ("+ new worktree", "+ nova worktree"),
    ("menu", "menu"),
    ("new", "nova"),
    ("shell", "shell"),
    ("filter", "filtra"),
    ("help", "ajuda"),
    ("detach", "sai"),
    ("quit all", "encerra tudo"),
    ("no worktree matches", "nenhuma worktree encontrada com esse filtro"),
    // agent states and row tags
    ("working", "trabalhando"),
    ("your turn", "sua vez"),
    ("needs permission", "pede permissão"),
    ("asks you", "faz uma pergunta"),
    ("hit an error", "deu erro"),
    ("finished", "terminou"),
    ("open", "aberto"),
    ("exited", "encerrado"),
    ("exited · R restarts", "encerrado · R reinicia"),
    ("enter starts claude", "enter inicia o claude"),
    ("folder missing", "pasta sumiu"),
    ("no branch", "sem branch"),
    ("primary", "principal"),
    // help screen
    ("states", "estados"),
    ("claude not started", "claude não iniciado"),
    ("on the right", "no painel direito"),
    ("changed files", "arquivos alterados"),
    ("ahead / behind", "à frente / atrás"),
    ("shell open", "shell aberto"),
    ("keys", "teclas"),
    ("enter claude", "entra no claude"),
    ("last used pane", "último painel usado"),
    ("actions menu", "menu de ações"),
    ("claude / shell", "claude / shell"),
    ("next waiting", "próximo que espera"),
    ("same, anywhere", "idem, de qualquer lugar"),
    ("filter list", "filtra a lista"),
    ("refresh", "atualiza"),
    ("detach, keep running", "sai, tudo continua"),
    ("any key closes", "qualquer tecla fecha"),
    // menu
    ("Enter claude", "Entrar no claude"),
    ("Open shell", "Abrir shell"),
    ("Open in IDE", "Abrir na IDE"),
    ("Pull (origin)", "Pull (origin)"),
    ("Fetch", "Fetch"),
    ("Restart claude", "Reiniciar claude"),
    ("Copy path", "Copiar caminho"),
    ("Open in Finder", "Abrir no Finder"),
    ("Delete worktree", "Deletar worktree"),
    // prompts
    ("new worktree: branch", "nova worktree: branch"),
    ("enter next · esc cancels", "enter avança · esc cancela"),
    ("base branch", "branch de origem"),
    ("enter creates · esc cancels", "enter cria · esc cancela"),
    ("enter keeps · esc clears", "enter mantém · esc limpa"),
    ("delete {}?", "deletar {}?"),
    ("claude is working and will be stopped", "o claude está trabalhando e será interrompido"),
    ("its claude session will be closed", "a sessão do claude será fechada"),
    ("uncommitted files lost: {}", "arquivos não commitados perdidos: {}"),
    ("commits on no branch, lost: {}", "commits sem branch, perdidos: {}"),
    ("y deletes · esc cancels", "y deleta · esc cancela"),
    ("D deletes anyway · esc cancels", "D deleta mesmo assim · esc cancela"),
    ("delete branch {} too?", "apagar branch {} também?"),
    ("y deletes · D forces · esc keeps", "y apaga · D força · esc mantém"),
    ("quit everything?", "encerrar tudo?"),
    ("claudes that will be closed: {}", "claudes que serão fechados: {}"),
    ("y quits · esc cancels", "y encerra · esc cancela"),
    // messages
    (
        "prunable worktree: the folder no longer exists (d to remove)",
        "worktree prunable: a pasta não existe mais (d para remover)",
    ),
    (
        "this repository has no commits yet. Make the first commit before creating worktrees.",
        "o repositório ainda não tem commits. Faça o primeiro commit antes de criar worktrees.",
    ),
    ("opening {} in the IDE…", "abrindo {} na IDE…"),
    ("claude restarted in {}", "claude reiniciado em {}"),
    ("path copied", "caminho copiado"),
    ("the main worktree can't be deleted", "a worktree principal não pode ser deletada"),
    ("invalid branch name: '{}'", "nome de branch inválido: '{}'"),
    ("branch {} deleted", "branch {} apagada"),
    ("{} is not merged. D forces", "{} não está mergeada. D força"),
    ("{} is locked. Run `git worktree unlock` first", "{} está travada. Rode `git worktree unlock` antes"),
    ("refreshed", "atualizado"),
    ("no other claude is waiting", "nenhum outro claude esperando"),
    ("already exists: {}", "já existe: {}"),
    ("created {}{}", "criada {}{}"),
    ("{} removed", "{} removida"),
    // errors
    ("failed to run git", "falha ao executar git"),
    ("failed to run tmux", "falha ao executar tmux"),
    ("{} is not a git repository", "{} não é um repositório git"),
    ("no worktree found", "nenhuma worktree encontrada"),
    ("detached HEAD worktree: no branch to pull", "worktree em detached HEAD: sem branch para dar pull"),
    ("this repository has no 'origin' remote", "este repositório não tem o remote 'origin'"),
    ("branch not on origin yet: push it first", "a branch ainda não está no origin: faça push antes"),
    (
        "diverged from the remote: merge or rebase in the shell (s)",
        "divergiu do remoto: faça merge ou rebase no shell (s)",
    ),
    (
        "local changes would be overwritten: commit them first",
        "mudanças locais seriam sobrescritas: faça commit antes",
    ),
    (
        "couldn't reach origin: check your network and credentials",
        "não consegui acessar o origin: confira a rede e as credenciais",
    ),
    ("pane not found", "pane não encontrado"),
    ("list (tui) pane not found in the session", "pane da lista (tui) não encontrado na sessão"),
    ("couldn't open the IDE ({})", "não consegui abrir a IDE ({})"),
    ("pbcopy not available", "pbcopy não disponível"),
    ("couldn't open Finder", "não consegui abrir o Finder"),
    ("invalid config.toml", "config.toml inválido"),
    ("reading {}", "lendo {}"),
    ("treex needs tmux. Install it with: brew install tmux", "o treex precisa do tmux. Instale com: brew install tmux"),
    ("missing --pane", "sem --pane"),
    ("failed to start tmux", "falha ao iniciar o tmux"),
    ("--inner must run inside tmux; just run `treex`", "--inner precisa rodar dentro do tmux; rode só `treex`"),
    // tmux status bar
    ("{} goes", "{} vai"),
    ("C-q list", "C-q lista"),
    ("C-q list · C-t claude⇄shell", "C-q lista · C-t claude⇄shell"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lang() {
        assert_eq!(Lang::parse("pt-BR"), Some(Lang::PtBr));
        assert_eq!(Lang::parse("pt_br"), Some(Lang::PtBr));
        assert_eq!(Lang::parse(" EN "), Some(Lang::En));
        assert_eq!(Lang::parse("klingon"), None);
    }

    #[test]
    fn translates_and_falls_back() {
        assert_eq!(t_in(Lang::En, "path copied"), "path copied");
        assert_eq!(t_in(Lang::PtBr, "path copied"), "caminho copiado");
        assert_eq!(t_in(Lang::PtBr, "not in the table"), "not in the table");
    }

    #[test]
    fn fills_placeholders_in_order() {
        assert_eq!(fill("created {}{}", &["a".into(), " (+.env)".into()]), "created a (+.env)");
        assert_eq!(fill("no args", &[]), "no args");
        assert_eq!(fill("{} and {}", &["x".into()]), "x and {}");
    }

    #[test]
    fn translations_keep_placeholders_and_keys_are_unique() {
        let mut keys = std::collections::HashSet::new();
        for (en, pt) in PT_BR {
            assert!(keys.insert(*en), "duplicate key: {en}");
            assert_eq!(en.matches("{}").count(), pt.matches("{}").count(), "placeholders: {en}");
        }
    }

    /// Every `tr!("...")` literal in the sources must have a pt-BR entry.
    #[test]
    fn every_tr_literal_is_translated() {
        let sources = [
            include_str!("agent.rs"),
            include_str!("app.rs"),
            include_str!("ui.rs"),
            include_str!("main.rs"),
            include_str!("git.rs"),
            include_str!("tmux.rs"),
            include_str!("launch.rs"),
            include_str!("config.rs"),
            include_str!("workspace.rs"),
        ];
        let mut missing = Vec::new();
        let mut found = 0;
        let pat = "tr!(\"";
        for src in sources {
            for (i, _) in src.match_indices(pat) {
                // skip things like include_str!(" — `tr!` must not be part of a longer name
                let prev = src[..i].chars().last().unwrap_or(' ');
                if prev.is_alphanumeric() || prev == '_' {
                    continue;
                }
                let rest = &src[i + pat.len()..];
                let lit = &rest[..rest.find('"').unwrap()];
                found += 1;
                if !PT_BR.iter().any(|(k, _)| *k == lit) {
                    missing.push(lit.to_string());
                }
            }
        }
        assert!(found > 30, "tr! parser broken? only {found} literals");
        assert!(missing.is_empty(), "missing pt-BR translation: {missing:?}");
    }
}
