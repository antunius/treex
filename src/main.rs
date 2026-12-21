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
use treex::{git, ui};

const BANNER: &str = r#"
               __
              / _)   treex
     _.----._/ /     short arms, parallel worktrees.
    /         /      let the AI do the heavy lifting.
 __/ (  | (  |
/__.-'|_|--|_|
"#;

/// Gerenciador de git worktrees: lista à esquerda, terminal (claude/shell) à direita.
#[derive(Parser)]
#[command(name = "treex", version, about, before_help = BANNER)]
struct Cli {
    /// Repositório (padrão: diretório atual)
    #[arg(long)]
    repo: Option<PathBuf>,
    /// (interno) roda a TUI dentro do pane do tmux
    #[arg(long, hide = true)]
    inner: bool,
    /// (interno) alterna claude/shell no slot — usado pelo atalho C-t
    #[arg(long, hide = true)]
    toggle_shell: bool,
    #[arg(long, hide = true)]
    pane: Option<String>,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("treex: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    if !tmux::installed() {
        bail!("o treex precisa do tmux. Instale com: brew install tmux");
    }
    let cfg = Config::load()?;

    if cli.toggle_shell {
        let pane = cli
            .pane
            .or_else(|| std::env::var("TMUX_PANE").ok())
            .context("sem --pane")?;
        let ws = Workspace::from_pane(Tmux::default(), &pane, cfg.sidebar_width, cfg.claude_cmd.clone())?;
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

/// Write the tmux config with the absolute path of this binary baked in.
fn write_tmux_conf(exe: &Path) -> Result<PathBuf> {
    let dir = config_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("tmux.conf");
    let text = tmux::TMUX_CONF_TEMPLATE.replace("{TREEX}", &shell_quote(&exe.to_string_lossy()));
    std::fs::write(&path, text)?;
    Ok(path)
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
    Err(err).context("falha ao iniciar o tmux")
}

fn run_tui(cfg: Config, root: PathBuf) -> Result<()> {
    let tui_pane = std::env::var("TMUX_PANE").context("--inner precisa rodar dentro do tmux; rode só `treex`")?;
    let t = Tmux::default();
    let session = t.session_of(&tui_pane)?;
    t.set_pane_option(&tui_pane, "@treex_kind", Kind::Tui.as_str())?;
    let _ = t.run(&["rename-window", "-t", &tui_pane, "treex"]);

    let ws = Workspace {
        tmux: t,
        session,
        tui_pane,
        sidebar_width: cfg.sidebar_width,
        claude_cmd: cfg.claude_cmd.clone(),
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
