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

    /// The value written to `lang` in config.toml.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::PtBr => "pt-BR",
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
    // claude status (hooks) + details panel
    ("no agent is waiting for you", "nenhum agente esperando você"),
    ("folder no longer exists", "a pasta não existe mais"),
    ("git status…", "status git…"),
    ("up to date with {}", "em dia com {}"),
    ("{} ahead of {}", "{} à frente de {}"),
    ("{} behind {}", "{} atrás de {}"),
    ("clean", "limpa"),
    ("{} changed files", "{} arquivos alterados"),
    ("{}: not started", "{}: não iniciado"),
    ("{}: exited", "{}: encerrado"),
    ("{}: no status yet", "{}: sem status ainda"),
    ("{}: {} for {}", "{}: {} há {}"),
    ("next", "próxima"),
    ("saved in {}", "salvo em {}"),
    ("unexpected rev-list output", "saída inesperada do rev-list"),
    ("open, no task", "aberto, sem tarefa"),
    ("working", "trabalhando"),
    // list + help
    ("+ new worktree", "+ nova worktree"),
    ("menu", "menu"),
    ("new", "nova"),
    ("shell", "shell"),
    ("detach", "sai"),
    ("quit all", "encerra tudo"),
    ("new agent", "novo agente"),
    ("close", "fecha"),
    ("rename agent", "renomeia agente"),
    ("exited", "encerrado"),
    ("{}/{} agents", "{}/{} agentes"),
    // menu
    ("Enter {}", "Entrar no {}"),
    ("New agent (in parallel)", "Novo agente (em paralelo)"),
    ("Close {}", "Fechar {}"),
    ("Rename {}", "Renomear {}"),
    ("Open shell", "Abrir shell"),
    ("Open in IDE", "Abrir na IDE"),
    ("Pull (origin)", "Pull (origin)"),
    ("Fetch", "Fetch"),
    ("Restart {}", "Reiniciar {}"),
    ("Copy path", "Copiar caminho"),
    ("Open in file manager", "Abrir no gerenciador de arquivos"),
    ("Delete worktree", "Deletar worktree"),
    // prompts
    ("new worktree: branch", "nova worktree: branch"),
    ("↑↓ enter · type to filter · esc cancels", "↑↓ enter · digite para filtrar · esc cancela"),
    ("rename {}", "renomear {}"),
    ("enter saves · empty resets · esc cancels", "enter salva · vazio volta ao padrão · esc cancela"),
    ("delete {}?", "deletar {}?"),
    ("delete branch {} too?", "apagar branch {} também?"),
    ("close {} in {}? it is still running", "fechar {} em {}? ainda está rodando"),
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
    ("{} restarted in {}", "{} reiniciado em {}"),
    ("{} started in {}", "{} iniciado em {}"),
    ("{} closed in {}", "{} fechado em {}"),
    ("{} is now {}", "{} agora é {}"),
    ("{} has its default name", "{} está com o nome padrão"),
    ("path copied", "caminho copiado"),
    ("the main worktree can't be deleted", "a worktree principal não pode ser deletada"),
    ("invalid branch name: '{}'", "nome de branch inválido: '{}'"),
    ("branch {} deleted", "branch {} apagada"),
    ("{} is not merged. D forces", "{} não está mergeada. D força"),
    ("refreshed", "atualizado"),
    ("already exists: {}", "já existe: {}"),
    ("created {}{}", "criada {}{}"),
    ("{} removed", "{} removida"),
    // errors
    ("failed to run git", "falha ao executar git"),
    ("failed to run tmux", "falha ao executar tmux"),
    ("{} is not a git repository", "{} não é um repositório git"),
    ("no worktree found", "nenhuma worktree encontrada"),
    ("detached HEAD worktree: no branch to pull", "worktree em detached HEAD: sem branch para dar pull"),
    ("pane not found", "pane não encontrado"),
    ("list (tui) pane not found in the session", "pane da lista (tui) não encontrado na sessão"),
    ("couldn't open the IDE ({})", "não consegui abrir a IDE ({})"),
    ("couldn't copy to the clipboard", "não consegui copiar para a área de transferência"),
    ("couldn't open the file manager ({})", "não consegui abrir o gerenciador de arquivos ({})"),
    ("invalid config.toml", "config.toml inválido"),
    ("reading {}", "lendo {}"),
    ("treex needs tmux. Install it with: brew install tmux", "o treex precisa do tmux. Instale com: brew install tmux"),
    (
        "treex needs tmux 3.2+. Install it with your package manager, e.g.: sudo apt install tmux",
        "o treex precisa do tmux 3.2+. Instale com o gerenciador de pacotes, por exemplo: sudo apt install tmux",
    ),
    ("missing --pane", "sem --pane"),
    ("failed to start tmux", "falha ao iniciar o tmux"),
    ("--inner must run inside tmux; just run `treex`", "--inner precisa rodar dentro do tmux; rode só `treex`"),
    // self-update
    ("updating treex {} → {}…", "atualizando o treex {} → {}…"),
    (
        "couldn't update ({}). Opening {}; auto_update = false in config.toml turns this off",
        "não consegui atualizar ({}). Abrindo a {}; auto_update = false no config.toml desliga isso",
    ),
    ("no permission to write in {}", "sem permissão para escrever em {}"),
    // tmux status bar
    // filter, help, waiting agents, confirmations
    ("C-q list", "C-q lista"),
    ("C-q list · C-t claude⇄shell", "C-q lista · C-t claude⇄shell"),
    ("D deletes anyway · esc cancels", "D deleta mesmo assim · esc cancela"),
    ("actions menu", "menu de ações"),
    ("ahead / behind base", "à frente / atrás da base"),
    ("ahead / behind origin", "à frente / atrás do origin"),
    ("any key closes", "qualquer tecla fecha"),
    ("asks you", "faz uma pergunta"),
    ("base branch", "branch de origem"),
    ("blocked, needs you", "parado, precisa de você"),
    (
        "branch not on origin yet: push it first",
        "a branch ainda não está no origin: faça push antes",
    ),
    ("changed files", "arquivos alterados"),
    ("claude / shell", "claude / shell"),
    ("claude sessions that will be closed: {}", "sessões do claude que serão fechadas: {}"),
    ("claudes that will be closed: {}", "claudes que serão fechados: {}"),
    ("claudes working, will be stopped: {}", "claudes trabalhando, serão interrompidos: {}"),
    ("commits on no branch, lost: {}", "commits sem branch, perdidos: {}"),
    (
        "couldn't reach origin: check your network and credentials",
        "não consegui acessar o origin: confira a rede e as credenciais",
    ),
    ("detach, keep running", "sai, tudo continua"),
    (
        "diverged from the remote: merge or rebase in the shell (s)",
        "divergiu do remoto: faça merge ou rebase no shell (s)",
    ),
    ("enter claude", "entra no claude"),
    ("enter keeps · esc clears", "enter mantém · esc limpa"),
    ("enter next · esc cancels", "enter avança · esc cancela"),
    ("enter starts claude", "enter inicia o claude"),
    ("exited · R restarts", "encerrado · R reinicia"),
    ("filter", "filtra"),
    ("filter list", "filtra a lista"),
    ("finished", "terminou"),
    ("finished, not seen", "terminou, não visto"),
    ("folder missing", "pasta sumiu"),
    ("help", "ajuda"),
    ("hit an error", "deu erro"),
    ("keys", "teclas"),
    ("last used pane", "último painel usado"),
    (
        "local changes would be overwritten: commit them first",
        "mudanças locais seriam sobrescritas: faça commit antes",
    ),
    ("needs permission", "pede permissão"),
    ("new / close agent", "novo / fecha agente"),
    ("next waiting", "próximo que espera"),
    ("no branch", "sem branch"),
    ("no claude running", "sem claude rodando"),
    ("no worktree matches", "nenhuma worktree encontrada com esse filtro"),
    ("on the right", "no painel direito"),
    ("primary", "principal"),
    ("quit everything?", "encerrar tudo?"),
    ("refresh", "atualiza"),
    ("same, anywhere", "idem, de qualquer lugar"),
    ("shell open", "shell aberto"),
    ("states", "estados"),
    ("this repository has no 'origin' remote", "este repositório não tem o remote 'origin'"),
    ("uncommitted files lost: {}", "arquivos não commitados perdidos: {}"),
    ("y closes · esc cancels", "y fecha · esc cancela"),
    ("y deletes · D forces · esc keeps", "y apaga · D força · esc mantém"),
    ("y deletes · esc cancels", "y deleta · esc cancela"),
    ("y quits · esc cancels", "y encerra · esc cancela"),
    ("{} goes", "{} vai"),
    (
        "{} is locked. Run `git worktree unlock` first",
        "{} está travada. Rode `git worktree unlock` antes",
    ),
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
            include_str!("app.rs"),
            include_str!("ui.rs"),
            include_str!("main.rs"),
            include_str!("git.rs"),
            include_str!("tmux.rs"),
            include_str!("launch.rs"),
            include_str!("config.rs"),
            include_str!("workspace.rs"),
            include_str!("hooks.rs"),
            include_str!("update.rs"),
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
