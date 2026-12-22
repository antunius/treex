use anyhow::{Context, Result, bail};
use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use treex::app::App;
use treex::config::{Config, config_path};
use treex::launch::Platform;
use treex::tmux::{self, Kind, Tmux};
use treex::util::shell_quote;
use treex::workspace::Workspace;
use treex::i18n::Lang;
use treex::{git, hooks, i18n, tr, ui, update};

const BANNER: &str = r#"
               __
              / _)   treex
     _.----._/ /     short arms, parallel worktrees.
    /         /      let the AI do the heavy lifting.
 __/ (  | (  |
/__.-'|_|--|_|
"#;

/// Git worktree manager: worktree list on the left, a real terminal (claude/shell) on the right.
#[derive(Parser)]
#[command(name = "treex", version, about, before_help = BANNER)]
struct Cli {
    /// Repository (default: current directory)
    #[arg(long)]
    repo: Option<PathBuf>,
    /// (internal) run the TUI inside the tmux pane
    #[arg(long, hide = true)]
    inner: bool,
    /// (internal) toggle claude/shell in the slot, used by the C-t binding
    #[arg(long, hide = true)]
    toggle_shell: bool,
    /// (internal) go to the next agent that needs the user, used by the jump key
    #[arg(long, hide = true)]
    next: bool,
    #[arg(long, hide = true)]
    pane: Option<String>,
    /// Choose the interface language (English / Português) again
    #[arg(long)]
    setup: bool,
    /// Don't look for a new version this time
    // Also passed by the previous version when it reopens after updating: keep it.
    #[arg(long)]
    no_update: bool,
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
        use std::io::IsTerminal;
        let stdin = std::io::stdin();
        let input = if stdin.is_terminal() { String::new() } else { std::io::read_to_string(stdin).unwrap_or_default() };
        hooks::run_hook(state, &input);
        return Ok(());
    }
    // First run (or --setup): pick the language before anything is shown.
    if cli.setup || (!cli.inner && !cli.toggle_shell && !cli.next && !config_path().exists()) {
        let lang = ask_language();
        Config::save_lang(lang.code())?;
        if cli.setup {
            i18n::set(lang);
            println!("{}", tr!("saved in {}", config_path().display()));
            return Ok(());
        }
    }
    // Pick the language before surfacing config errors, so those are translated too.
    let cfg = Config::load();
    i18n::set(i18n::resolve(cfg.as_ref().map(|c| c.lang.as_str()).unwrap_or("")));
    let cfg = cfg?;
    if !tmux::installed() {
        bail!("{}", Platform::current().tmux_hint());
    }

    if cli.toggle_shell || cli.next {
        let pane = cli
            .pane
            .or_else(|| std::env::var("TMUX_PANE").ok())
            .with_context(|| tr!("missing --pane"))?;
        let ws = Workspace::from_pane(Tmux::default(), &pane, cfg.sidebar_width, claude_command(&cfg, false))?;
        if cli.toggle_shell {
            return ws.toggle_shell();
        }
        if ws.jump_next()? {
            return ws.focus_slot();
        }
        let _ = ws.tmux.run(&["display-message", "-d", "1500", "-t", &pane, &format!(" {}", tr!("no agent is waiting for you"))]);
        return Ok(());
    }

    let start = match cli.repo {
        Some(p) => p,
        None => std::env::current_dir()?,
    };
    let root = git::repo_root(&start)?;

    if cli.inner {
        run_tui(cfg, root)
    } else {
        if cfg.auto_update && !cli.no_update {
            self_update();
        }
        bootstrap(&cfg, &root)
    }
}

/// Install a newer release, if there is one, and reopen in it. Any failure is reported and
/// treex opens in the current version.
fn self_update() {
    let Some(exe) = update::installed_binary() else { return };
    let releases = update::releases_url();
    let Some(tag) = update::check(&releases) else { return };
    println!("{}", tr!("updating treex {} → {}…", update::CURRENT, tag.trim_start_matches('v')));
    let err = match update::install(&releases, &tag, &exe) {
        // only returns if it fails
        Ok(()) => Command::new(&exe).args(std::env::args_os().skip(1)).arg("--no-update").exec().into(),
        Err(e) => e,
    };
    eprintln!("treex: {}", tr!("couldn't update ({}). Opening {}; auto_update = false in config.toml turns this off", format!("{err:#}"), update::CURRENT));
    // tmux is about to take over the screen
    std::thread::sleep(Duration::from_secs(3));
}

/// Claude command with the state hooks. The settings file is written once per TUI (`write`),
/// since that asks claude for its version; the global keys reuse it.
fn claude_command(cfg: &Config, write: bool) -> String {
    let existing = Some(hooks::settings_path()).filter(|p| !write && p.exists());
    let settings = if cfg.claude_hooks {
        existing.or_else(|| {
            std::env::current_exe().ok().and_then(|exe| hooks::write_settings(&exe, &cfg.claude_cmd).ok())
        })
    } else {
        None
    };
    hooks::claude_command(cfg, settings.as_deref())
}

/// Ask for the UI language on the terminal. English when there is no terminal or the
/// answer isn't 2.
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
    match answer.trim() {
        "2" => Lang::PtBr,
        a => Lang::parse(a).unwrap_or(Lang::En),
    }
}

/// Write the tmux config with the absolute path of this binary baked in.
fn write_tmux_conf(cfg: &Config, exe: &Path) -> Result<PathBuf> {
    let dir = config_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("tmux.conf");
    let text = tmux::TMUX_CONF_TEMPLATE
        .replace("{TREEX}", &shell_quote(&exe.to_string_lossy()))
        .replace("{JUMP_KEY}", cfg.jump_key())
        .replace("{HINT_LIST}", &tr!("C-q list"))
        .replace("{HINTS}", &tr!("C-q list · C-t claude⇄shell"));
    std::fs::write(&path, text)?;
    Ok(path)
}

/// Create (or reattach to) the repo's tmux session and attach the terminal to it.
fn bootstrap(cfg: &Config, root: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    let conf = write_tmux_conf(cfg, &exe)?;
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
                // The list still runs the version from before an update: restart it alone.
                // It finds the other panes again by their tags.
                let running = t.run(&["show-options", "-pqv", "-t", &p.id, "@treex_version"]);
                if running.is_ok_and(|v| v != update::CURRENT) {
                    t.respawn_pane(&p.id, root, Some(&inner_cmd))?;
                }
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
    Err(err).with_context(|| tr!("failed to start tmux"))
}

fn run_tui(cfg: Config, root: PathBuf) -> Result<()> {
    let tui_pane = std::env::var("TMUX_PANE").with_context(|| tr!("--inner must run inside tmux; just run `treex`"))?;
    let t = Tmux::default();
    let session = t.session_of(&tui_pane)?;
    t.set_pane_option(&tui_pane, "@treex_kind", Kind::Tui.as_str())?;
    t.set_pane_option(&tui_pane, "@treex_version", update::CURRENT)?;
    let _ = t.run(&["rename-window", "-t", &tui_pane, "treex"]);

    let ws = Workspace {
        tmux: t,
        session,
        tui_pane,
        sidebar_width: cfg.sidebar_width,
        claude_cmd: claude_command(&cfg, true),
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
                    Event::Resize(..) => app.on_resize(),
                    _ => {}
                }
            }
            app.tick();
            if std::mem::take(&mut app.ring) && app.cfg.bell {
                use std::io::Write;
                let mut out = std::io::stdout();
                let _ = out.write_all(b"\x07").and_then(|_| out.flush());
            }
        }
        Ok(())
    })();
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
    ratatui::restore();
    res
}
