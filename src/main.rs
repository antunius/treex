use anyhow::{Context, Result, bail};
use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use treex::app::App;
use treex::config::{Config, config_path};
use treex::tmux::{self, Kind, Tmux};
use treex::util::shell_quote;
use treex::workspace::Workspace;
use treex::i18n::{self, Lang};
use treex::{git, hooks, tr, trf, ui};

const BANNER: &str = r#"
               __
              / _)   treex
     _.----._/ /     short arms, parallel worktrees.
    /         /      let the AI do the heavy lifting.
 __/ (  | (  |
/__.-'|_|--|_|
"#;

/// Git worktree manager: list on the left, a real terminal (claude/shell) on the right.
#[derive(Parser)]
#[command(name = "treex", version, about, before_help = BANNER)]
struct Cli {
    /// Repository (default: current directory)
    #[arg(long)]
    repo: Option<PathBuf>,
    /// Choose the interface language (English / Português) again
    #[arg(long)]
    setup: bool,
    /// (internal) runs the TUI inside the tmux pane
    #[arg(long, hide = true)]
    inner: bool,
    /// (internal) toggles claude/shell in the slot, used by C-t
    #[arg(long, hide = true)]
    toggle_shell: bool,
    #[arg(long, hide = true)]
    pane: Option<String>,
    /// (internal) called by the claude hooks: records the state on the pane
    #[arg(long, hide = true)]
    hook: Option<String>,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("treex: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    if let Some(state) = &cli.hook {
        hooks::run_hook(state);
        return Ok(());
    }
    // First run (or --setup): pick the language before anything is shown.
    if cli.setup || (!cli.inner && !cli.toggle_shell && !config_path().exists()) {
        let lang = ask_language();
        Config::save_language(lang)?;
        if cli.setup {
            i18n::set(lang);
            println!("{}", trf!("saved in {}", "salvo em {}", config_path().display()));
            return Ok(());
        }
    }
    let cfg = Config::load()?;
    i18n::set(cfg.language);
    if !tmux::installed() {
        bail!(tr!("treex needs tmux. Install it with: brew install tmux", "o treex precisa do tmux. Instale com: brew install tmux"));
    }

    if cli.toggle_shell {
        let pane = cli
            .pane
            .or_else(|| std::env::var("TMUX_PANE").ok())
            .context(tr!("missing --pane", "sem --pane"))?;
        let ws = Workspace::from_pane(Tmux::default(), &pane, cfg.sidebar_width, claude_command(&cfg))?;
        return ws.toggle_shell();
    }

    let start = match cli.repo {
        Some(p) => p,
        None => std::env::current_dir()?,
    };
    let root = git::repo_root(&start)?;

    if cli.inner {
        run_tui(cfg, root)
    } else {
        bootstrap(&root)
    }
}

/// Ask for the interface language on the terminal. English when there is no terminal
/// or the answer isn't 2.
fn ask_language() -> Lang {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return Lang::En;
    }
    println!("{BANNER}");
    print!("Language / Idioma\n  1) English\n  2) Português\n[1]: ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    match answer.trim().to_lowercase().as_str() {
        "2" | "pt" | "pt-br" | "português" | "portugues" => Lang::Pt,
        _ => Lang::En,
    }
}

/// Write the tmux config with the absolute path of this binary baked in.
fn write_tmux_conf(exe: &Path) -> Result<PathBuf> {
    let dir = config_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("tmux.conf");
    let hints = tr!("Tab enters  ·  C-q list", "Tab entra  ·  C-q lista");
    let text = tmux::TMUX_CONF_TEMPLATE
        .replace("{TREEX}", &shell_quote(&exe.to_string_lossy()))
        .replace("{HINTS}", hints);
    std::fs::write(&path, text)?;
    Ok(path)
}

/// Claude command with the state hooks (writes the hooks settings file).
fn claude_command(cfg: &Config) -> String {
    let settings = if cfg.claude_hooks {
        std::env::current_exe().ok().and_then(|exe| hooks::write_settings(&exe).ok())
    } else {
        None
    };
    hooks::claude_command(cfg, settings.as_deref())
}

/// Create (or reattach to) the repo's tmux session and attach the terminal to it.
fn bootstrap(root: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    let conf = write_tmux_conf(&exe)?;
    let t = Tmux::default();
    let session = tmux::session_name(root);
    let inner_cmd = format!(
        "{} --inner --repo {}",
        shell_quote(&exe.to_string_lossy()),
        shell_quote(&root.to_string_lossy())
    );
    let root_s = root.to_string_lossy().to_string();

    // Server already running: reload config so changes/new binary path apply.
    let _ = t.source_file(&conf);

    if t.has_session(&session) {
        let tui = t
            .list_panes(&session)?
            .into_iter()
            .find(|p| p.kind == Some(Kind::Tui));
        match tui {
            Some(p) => {
                let _ = t.run(&["select-window", "-t", &p.id]);
                let _ = t.select_pane(&p.id);
            }
            // TUI pane died (crash?) but claudes are alive: start a new TUI window.
            None => {
                t.run(&["new-window", "-t", &format!("={session}:"), "-c", &root_s, &inner_cmd])?;
            }
        }
    }

    let conf_s = conf.to_string_lossy().to_string();
    let err = t
        .command()
        .args(["-f", &conf_s, "new-session", "-A", "-s", &session, "-c", &root_s, &inner_cmd])
        .env_remove("TMUX")
        .exec();
    Err(err).context(tr!("failed to start tmux", "falha ao iniciar o tmux"))
}

fn run_tui(cfg: Config, root: PathBuf) -> Result<()> {
    let tui_pane = std::env::var("TMUX_PANE")
        .context(tr!("--inner must run inside tmux; run just `treex`", "--inner precisa rodar dentro do tmux; rode só `treex`"))?;
    let t = Tmux::default();
    let session = t.session_of(&tui_pane)?;
    t.set_pane_option(&tui_pane, "@treex_kind", Kind::Tui.as_str())?;
    let _ = t.run(&["rename-window", "-t", &tui_pane, "treex"]);

    let ws = Workspace {
        tmux: t,
        session,
        tui_pane,
        sidebar_width: cfg.sidebar_width,
        claude_cmd: claude_command(&cfg),
    };
    let mut app = App::new(cfg, root, ws);

    let mut terminal = ratatui::init();
    crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
    let res = (|| -> Result<()> {
        while !app.quit {
            terminal.draw(|f| ui::draw(f, &mut app))?;
            if event::poll(Duration::from_millis(100))? {
                match event::read()? {
                    Event::Key(k) if k.kind == KeyEventKind::Press => app.on_key(k),
                    Event::Mouse(m) => app.on_mouse(m),
                    _ => {}
                }
            }
            app.tick();
        }
        Ok(())
    })();
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
    ratatui::restore();
    res
}
