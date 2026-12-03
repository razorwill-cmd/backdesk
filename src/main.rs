use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand, ValueEnum};

use backdesk::desktop::{ActResult, BrowserKind, Desktop, DesktopError, MacroStep, MacroStop, Then, sh_quote};
use backdesk::input::Button;
use backdesk::session;
use backdesk::sway::{Rect, WaitEvent};

/// backdesk: a hidden desktop for Claude. With no arguments, runs the MCP server.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Print raw JSON results.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the hidden desktop (or show the running one). Clears an emergency stop.
    Start {
        #[arg(long, value_parser = parse_size)]
        size: Option<(u32, u32)>,
    },
    /// Emergency stop: stop the hidden desktop and keep it stopped until `start`.
    Stop,
    /// Exit 0 if the hidden desktop is running, 4 if not.
    Status,
    /// Print the hidden desktop's environment as shell `export` lines.
    Env,
    /// Run a command inside the hidden desktop (e.g. a dev server's browser tests).
    Run {
        #[arg(trailing_var_arg = true, required = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Screen size, workspaces and windows.
    Desktop,
    /// Save a screenshot as PNG.
    Screenshot {
        #[arg(long)]
        window: Option<i64>,
        /// x,y,WxH
        #[arg(long, value_parser = parse_region)]
        region: Option<Rect>,
        #[arg(long)]
        scale: Option<f64>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Save a full-resolution crop around a point.
    Zoom {
        x: i32,
        y: i32,
        #[arg(long, value_parser = parse_size, default_value = "400x300")]
        size: (u32, u32),
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Mouse actions, in screen pixels.
    Pointer {
        #[command(subcommand)]
        action: PointerCmd,
    },
    /// Keyboard actions.
    Keyboard {
        #[command(subcommand)]
        action: KeyboardCmd,
    },
    /// Run a shell command in the hidden desktop and wait for its window.
    Launch {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long, default_value_t = 5)]
        wait: u64,
        #[arg(trailing_var_arg = true, required = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Open a URL in a browser with a fresh profile.
    Browser {
        url: String,
        #[arg(long, value_enum, default_value = "brave")]
        kind: Kind,
    },
    /// Window control by id.
    Window {
        #[command(subcommand)]
        action: WindowCmd,
    },
    /// Wait for a window event: window_new | window_close | window_title | window_focus.
    WaitFor {
        event: String,
        #[arg(long = "match")]
        matching: Option<String>,
        #[arg(long, default_value_t = 10)]
        timeout: u64,
    },
    /// Wait until the screen stops changing (settle detection), optionally saving the final PNG.
    WaitSettle {
        #[arg(long, default_value_t = 350)]
        quiet_ms: u64,
        #[arg(long, default_value_t = 5)]
        timeout: u64,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Read the active Chromium/Brave browser page over CDP (elements, text, html, console, eval).
    Page {
        #[command(subcommand)]
        action: PageCmd,
        #[arg(long)]
        url_match: Option<String>,
    },
    /// Run a JSON array of macro steps with optional early-stop conditions.
    Macro {
        /// JSON array of steps, e.g. '[{"op":"click","x":100,"y":200},{"op":"type","text":"hi"}]'
        steps_json: String,
        #[arg(long, default_value_t = true)]
        stop_on_new_window: bool,
        #[arg(long)]
        stop_on_window_change: bool,
        #[arg(long)]
        stop_on_no_change: bool,
    },
    /// Inspect native desktop windows via AT-SPI2 accessibility tree.
    A11y {
        #[arg(long)]
        app: Option<String>,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        search: Option<String>,
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Manage and run reusable named macro recipes (~/.config/backdesk/recipes).
    Recipe {
        #[command(subcommand)]
        action: RecipeCmd,
    },
    /// Clipboard (needs BACKDESK_CLIPBOARD=1).
    Clipboard {
        #[command(subcommand)]
        action: ClipCmd,
    },
    /// Watch the hidden desktop live in a viewer on your own screen (wayvnc + TigerVNC); close it to stop.
    Watch {
        /// Let your mouse and keyboard reach the hidden desktop too (it is view only otherwise).
        #[arg(long)]
        control: bool,
        /// Local port for the VNC server (it listens on 127.0.0.1 only).
        #[arg(long, default_value_t = 5901)]
        port: u16,
    },
    /// Show what was done on the hidden desktop.
    Journal {
        #[arg(short, default_value_t = 20)]
        n: usize,
    },
    /// Check dependencies and that a hidden desktop can start.
    Doctor,
    /// (internal) Owns the hidden desktop's virtual pointer and keyboard; started by the session.
    #[command(hide = true)]
    InputAgent {
        #[arg(long, value_parser = parse_size)]
        size: (u32, u32),
        #[arg(long)]
        socket: PathBuf,
    },
}

#[derive(Subcommand)]
enum PointerCmd {
    Move { x: i32, y: i32 },
    Click {
        x: Option<i32>,
        y: Option<i32>,
        #[arg(long, value_enum, default_value = "left")]
        button: Btn,
        #[arg(long)]
        double: bool,
    },
    Drag { x: i32, y: i32, to_x: i32, to_y: i32 },
    Scroll {
        #[arg(allow_hyphen_values = true)]
        dy: i32,
        #[arg(allow_hyphen_values = true)]
        dx: Option<i32>,
        #[arg(long, num_args = 2, value_names = ["X", "Y"])]
        at: Option<Vec<i32>>,
    },
}

#[derive(Subcommand)]
enum KeyboardCmd {
    Type { text: String },
    Key { combo: String },
    /// Type a stored secret by name (~/.config/backdesk/secrets/NAME).
    Secret { name: String },
}

#[derive(Subcommand)]
enum WindowCmd {
    Focus { id: i64 },
    Close { id: i64 },
    Fullscreen { id: i64 },
    ToggleFloating { id: i64 },
    Move { id: i64, workspace: String },
}

#[derive(Subcommand)]
enum ClipCmd {
    Read,
    Write { text: String },
}

#[derive(Subcommand)]
enum PageCmd {
    Elements {
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    Text {
        #[arg(long, default_value_t = 16000)]
        limit: usize,
    },
    Html {
        #[arg(long)]
        selector: Option<String>,
        #[arg(long, default_value_t = 16000)]
        limit: usize,
    },
    Console,
    Eval {
        expression: String,
    },
}

#[derive(Subcommand)]
enum RecipeCmd {
    List,
    Show { name: String },
    Save {
        name: String,
        /// JSON array of macro steps (may include `{{var}}` placeholders).
        steps_json: String,
        #[arg(long)]
        description: Option<String>,
    },
    Run {
        name: String,
        /// Variable substitutions as KEY=VALUE (repeatable).
        #[arg(long = "var", value_name = "KEY=VALUE")]
        vars: Vec<String>,
    },
    Delete { name: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum Btn {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Brave,
    Firefox,
    Chromium,
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WxH, e.g. 1536x960")?;
    Ok((w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?))
}

fn parse_region(s: &str) -> Result<Rect, String> {
    let (xy, wh) = s.split_once(',').and_then(|(x, rest)| rest.split_once(',').map(|(y, wh)| ((x, y), wh))).ok_or("expected x,y,WxH")?;
    let (w, h) = parse_size(wh)?;
    Ok(Rect {
        x: xy.0.parse().map_err(|_| "bad x")?,
        y: xy.1.parse().map_err(|_| "bad y")?,
        width: w as i32,
        height: h as i32,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("backdesk: {e:#}");
            match e.downcast_ref::<DesktopError>() {
                Some(DesktopError::Refused(_)) => ExitCode::from(3),
                _ => ExitCode::from(1),
            }
        }
    }
}

fn print_act(r: &ActResult, json: bool) {
    if json {
        println!("{}", serde_json::json!({"message": r.message, "state": r.state}));
    } else {
        println!("{}", r.message);
        if let Some(s) = &r.state {
            println!("{}", serde_json::to_string_pretty(s).unwrap_or_default());
        }
    }
}

fn save_png(png: &[u8], out: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    let path = out.unwrap_or_else(|| {
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        PathBuf::from(format!("backdesk-{ts}.png"))
    });
    std::fs::write(&path, png).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// The live view: a VNC server (wayvnc) inside the hidden desktop, on 127.0.0.1 only, and TigerVNC's viewer on your
/// own screen. A server already answering on the port (started by hand) is used and left running; one started here
/// stops when the viewer closes (or on Ctrl+C).
async fn watch(d: &Desktop, control: bool, port: u16) -> anyhow::Result<ExitCode> {
    for (program, package) in [("wayvnc", "wayvnc"), ("vncviewer", "tigervnc-viewer")] {
        anyhow::ensure!(on_path(program), "{program} is not installed (sudo apt install {package})");
    }
    let info = d.session().await?;
    // After `eval "$(backdesk env)"` the viewer would open inside the hidden desktop, where nobody sees it.
    anyhow::ensure!(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref() != Some(info.env.wayland_display.as_str()),
        "this shell points at the hidden desktop (backdesk env): run `backdesk watch` from an ordinary terminal"
    );
    let addr: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
    let answering = || std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok();
    let mut server = None;
    if !answering() {
        let log = tempfile::NamedTempFile::new()?;
        // Its own control socket, in this session's folder: wayvnc's default one is shared with any other wayvnc.
        let control_socket = session::session_dir().join(format!("wayvnc-{port}.sock"));
        let wayvnc_args = ["-S".to_string(), control_socket.display().to_string(), "127.0.0.1".to_string(), port.to_string()];
        let mut s = session::child_command(&info, "wayvnc", &wayvnc_args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(log.reopen()?)
            .kill_on_drop(true)
            .spawn()
            .context("starting wayvnc")?;
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while !answering() {
            if let Some(status) = s.try_wait()? {
                let said = std::fs::read_to_string(log.path()).unwrap_or_default();
                anyhow::bail!("wayvnc stopped ({status}): {}", said.trim());
            }
            anyhow::ensure!(std::time::Instant::now() < end, "wayvnc did not answer on {addr}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        server = Some(s);
    }
    let mut args = vec!["-RemoteResize=0".to_string(), addr.to_string()];
    if !control {
        args.insert(0, "-ViewOnly".to_string());
    }
    eprintln!(
        "watching the hidden desktop on {addr}{}; close the viewer to stop",
        if control { " (your mouse and keyboard reach it)" } else { " (view only)" }
    );
    // An empty hidden desktop has no wallpaper: the view is plain black, which looks broken unless it is said.
    if d.desktop_state().await.is_ok_and(|s| s.windows.is_empty()) {
        eprintln!("Nothing is open on the hidden desktop yet, so the view stays black until something opens there (Claude, or `backdesk launch`).");
    }
    let mut viewer = tokio::process::Command::new("vncviewer").args(&args).kill_on_drop(true).spawn().context("starting vncviewer")?;
    let status = tokio::select! {
        s = viewer.wait() => s?,
        _ = tokio::signal::ctrl_c() => { let _ = viewer.start_kill(); viewer.wait().await? }
    };
    if let Some(mut s) = server {
        let _ = s.start_kill();
        let _ = s.wait().await;
    }
    Ok(ExitCode::from(status.code().unwrap_or(0) as u8))
}

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let json = cli.json;
    let Some(cmd) = cli.cmd else {
        serve().await?;
        return Ok(ExitCode::SUCCESS);
    };
    if let Cmd::InputAgent { size, socket } = cmd {
        tokio::task::spawn_blocking(move || backdesk::agent::run_agent(&socket, size)).await??;
        return Ok(ExitCode::SUCCESS);
    }
    let d = Desktop::new("cli").await?;
    match cmd {
        Cmd::Start { size } => {
            let info = session::start(size.unwrap_or_else(backdesk::desktop::default_size), "cli").await?;
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        Cmd::Stop => {
            let was = session::stop().await?;
            println!("{}", if was { "stopped" } else { "not running (stays stopped until `backdesk start`)" });
        }
        Cmd::Status => match session::attach().await? {
            Some(info) => println!("{}", serde_json::to_string_pretty(&info)?),
            None => {
                println!("{}", if session::halted() { "stopped by user" } else { "not running" });
                return Ok(ExitCode::from(4));
            }
        },
        Cmd::Env => {
            let info = d.session().await?;
            let parent = std::env::vars().collect();
            let mut env: Vec<_> = backdesk::env::build_child_env(&parent, &info.env).into_iter().collect();
            env.sort();
            for (k, v) in env {
                println!("export {k}={}", sh_quote(&v));
            }
        }
        Cmd::Watch { control, port } => return watch(&d, control, port).await,
        Cmd::Run { command } => {
            let info = d.session().await?;
            let status = session::child_command(&info, &command[0], &command[1..])
                .status()
                .await
                .with_context(|| format!("running {}", command[0]))?;
            return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
        }
        Cmd::Desktop => {
            let s = d.desktop_state().await?;
            if json {
                println!("{}", serde_json::to_string(&s)?);
            } else {
                println!("screen {}x{}, workspace {} focused", s.size.0, s.size.1, s.focused_workspace);
                for w in &s.windows {
                    println!(
                        "{:>5}  ws {:<3} {}{} {:?} {:?} at {},{} {}x{}",
                        w.id,
                        w.workspace,
                        if w.focused { "*" } else { " " },
                        if w.floating { "f" } else { " " },
                        w.app_id.as_deref().unwrap_or("-"),
                        w.title.as_deref().unwrap_or("-"),
                        w.rect.x,
                        w.rect.y,
                        w.rect.width,
                        w.rect.height
                    );
                }
            }
        }
        Cmd::Screenshot { window, region, scale, out } => {
            let s = d.screenshot(window, region, scale).await?;
            let p = save_png(&s.png, out)?;
            println!("{} ({}x{}, scale {}, origin {},{})", p.display(), s.width, s.height, s.scale, s.origin.0, s.origin.1);
        }
        Cmd::Zoom { x, y, size, out } => {
            let s = d.zoom(x, y, size).await?;
            let p = save_png(&s.png, out)?;
            println!("{} ({}x{}, origin {},{})", p.display(), s.width, s.height, s.origin.0, s.origin.1);
        }
        Cmd::Pointer { action } => {
            let r = match action {
                PointerCmd::Move { x, y } => d.pointer_move(x, y, Then::None).await?,
                PointerCmd::Click { x, y, button, double } => {
                    let b = match button {
                        Btn::Left => Button::Left,
                        Btn::Middle => Button::Middle,
                        Btn::Right => Button::Right,
                    };
                    d.click(x.zip(y), b, double, Then::None).await?
                }
                PointerCmd::Drag { x, y, to_x, to_y } => d.drag((x, y), (to_x, to_y), Button::Left, Then::None).await?,
                PointerCmd::Scroll { dy, dx, at } => {
                    let at = at.map(|v| (v[0], v[1]));
                    d.scroll(dy, dx.unwrap_or(0), at, Then::None).await?
                }
            };
            print_act(&r, json);
        }
        Cmd::Keyboard { action } => {
            let r = match action {
                KeyboardCmd::Type { text } => d.type_text(&text, Then::None).await?,
                KeyboardCmd::Key { combo } => d.key(&combo, Then::None).await?,
                KeyboardCmd::Secret { name } => d.type_secret(&name, Then::None).await?,
            };
            print_act(&r, json);
        }
        Cmd::Launch { workspace, wait, command } => {
            let cmd = command.iter().map(|a| sh_quote(a)).collect::<Vec<_>>().join(" ");
            let r = d.launch(&cmd, workspace.as_deref(), Duration::from_secs(wait), Then::None).await?;
            print_act(&r, json);
        }
        Cmd::Browser { url, kind } => {
            let k = match kind {
                Kind::Brave => BrowserKind::Brave,
                Kind::Firefox => BrowserKind::Firefox,
                Kind::Chromium => BrowserKind::Chromium,
            };
            print_act(&d.browser(&url, k, Then::None).await?, json);
        }
        Cmd::Window { action } => {
            let r = match action {
                WindowCmd::Focus { id } => d.window("focus", id, None, Then::None).await?,
                WindowCmd::Close { id } => d.window("close", id, None, Then::None).await?,
                WindowCmd::Fullscreen { id } => d.window("fullscreen", id, None, Then::None).await?,
                WindowCmd::ToggleFloating { id } => d.window("toggle_floating", id, None, Then::None).await?,
                WindowCmd::Move { id, workspace } => d.window("move", id, Some(&workspace), Then::None).await?,
            };
            print_act(&r, json);
        }
        Cmd::WaitFor { event, matching, timeout } => {
            let ev: WaitEvent = serde_json::from_value(serde_json::Value::String(event.replace('-', "_")))
                .context("event must be window_new, window_close, window_title or window_focus")?;
            match d.wait_for(ev, matching.as_deref(), Duration::from_secs(timeout)).await? {
                Some(w) => println!("{}", serde_json::to_string(&w)?),
                None => {
                    eprintln!("timed out");
                    return Ok(ExitCode::from(4));
                }
            }
        }
        Cmd::WaitSettle { quiet_ms, timeout, out } => {
            let r = d
                .wait_settle(None, None, Duration::from_millis(quiet_ms), Duration::from_secs(timeout))
                .await?;
            if let Some(path) = &out {
                std::fs::write(path, &r.shot.png)?;
            }
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "settled": r.settled,
                        "elapsed_ms": r.elapsed_ms,
                        "frames": r.frames,
                        "changed": r.changed,
                        "out": out,
                    })
                );
            } else {
                println!(
                    "settled={} elapsed={}ms frames={} changed={}",
                    r.settled, r.elapsed_ms, r.frames, r.changed
                );
            }
            if !r.settled {
                return Ok(ExitCode::from(4));
            }
        }
        Cmd::Page { action, url_match } => {
            let um = url_match.as_deref();
            let v = match action {
                PageCmd::Elements { limit } => d.page_elements(um, limit).await?,
                PageCmd::Text { limit } => d.page_text(um, limit).await?,
                PageCmd::Html { selector, limit } => d.page_html(um, selector.as_deref(), limit).await?,
                PageCmd::Console => d.page_console(um).await?,
                PageCmd::Eval { expression } => d.page_eval(&expression, um).await?,
            };
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
        Cmd::Macro { steps_json, stop_on_new_window, stop_on_window_change, stop_on_no_change } => {
            let steps: Vec<MacroStep> = serde_json::from_str(&steps_json).context("parsing macro steps JSON")?;
            let stop = MacroStop {
                on_new_window: stop_on_new_window,
                on_window_change: stop_on_window_change,
                on_no_change: stop_on_no_change,
            };
            let r = d.run_macro(steps, stop, Then::None).await?;
            print_act(&r, json);
        }
        Cmd::A11y { app, role, search, limit } => {
            let q = backdesk::a11y::A11yQuery { app, role, search, limit };
            let tree = d.a11y_tree(&q).await?;
            println!("{}", serde_json::to_string_pretty(&tree)?);
        }
        Cmd::Recipe { action } => match action {
            RecipeCmd::List => {
                let items = backdesk::recipes::list()?;
                println!("{}", serde_json::to_string_pretty(&items)?);
            }
            RecipeCmd::Show { name } => {
                let r = backdesk::recipes::load(&name)?;
                println!("{}", serde_json::to_string_pretty(&r)?);
            }
            RecipeCmd::Save { name, steps_json, description } => {
                let steps: serde_json::Value = serde_json::from_str(&steps_json).context("parsing recipe steps JSON")?;
                let r = backdesk::recipes::Recipe {
                    name: name.clone(),
                    description,
                    steps,
                    stop_on_new_window: true,
                    stop_on_window_change: false,
                    stop_on_no_change: false,
                };
                let p = backdesk::recipes::save(&r)?;
                println!("saved recipe '{name}' to {}", p.display());
            }
            RecipeCmd::Run { name, vars } => {
                let mut map = std::collections::HashMap::new();
                for kv in vars {
                    let (k, v) = kv.split_once('=').ok_or_else(|| anyhow::anyhow!("expected KEY=VALUE, got {kv:?}"))?;
                    map.insert(k.to_string(), v.to_string());
                }
                let r = d.run_recipe(&name, &map, Then::None).await?;
                print_act(&r, json);
            }
            RecipeCmd::Delete { name } => {
                let removed = backdesk::recipes::delete(&name)?;
                println!("{}", if removed { format!("deleted recipe '{name}'") } else { format!("recipe '{name}' not found") });
            }
        },
        Cmd::Clipboard { action } => match action {
            ClipCmd::Read => print!("{}", d.clipboard_read().await?),
            ClipCmd::Write { text } => print_act(&d.clipboard_write(&text).await?, json),
        },
        Cmd::Journal { n } => {
            let text = std::fs::read_to_string(d.journal_path()).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            for l in &lines[lines.len().saturating_sub(n)..] {
                if json {
                    println!("{l}");
                    continue;
                }
                let v: serde_json::Value = serde_json::from_str(l).unwrap_or_default();
                let age = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0)
                    - v["ts"].as_f64().unwrap_or(0.0);
                println!(
                    "{:>7.0}s ago  {} {:<9} {}  {}",
                    age,
                    if v["ok"] == true { "ok " } else { "ERR" },
                    v["tool"].as_str().unwrap_or("?"),
                    v["args"],
                    v["detail"].as_str().unwrap_or("")
                );
            }
        }
        Cmd::Doctor => return doctor().await,
        Cmd::InputAgent { .. } => unreachable!("handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

fn on_path(bin: &str) -> bool {
    std::env::split_paths(&std::env::var("PATH").unwrap_or_default()).any(|d| d.join(bin).is_file())
}

async fn doctor() -> anyhow::Result<ExitCode> {
    let mut ok = true;
    let required = [
        ("sway", "sway"),
        ("grim", "grim"),
        ("dbus-run-session", "dbus"),
        ("systemd-run", "systemd"),
        ("wl-copy", "wl-clipboard"),
        ("foot", "foot"),
    ];
    for (bin, pkg) in required {
        if on_path(bin) {
            println!("✓ {bin}");
        } else {
            ok = false;
            println!("✗ {bin} missing — sudo apt install {pkg}");
        }
    }
    for (bin, note) in [
        ("brave-browser", "browser tool, default"),
        ("firefox", "browser tool, kind=firefox"),
        ("chromium", "browser tool, kind=chromium"),
    ] {
        println!("{} {bin} (optional: {note})", if on_path(bin) { "✓" } else { "·" });
    }
    let sysd = tokio::process::Command::new("systemctl").args(["--user", "is-system-running"]).output().await;
    match sysd {
        Ok(o) if !o.stdout.is_empty() => println!("✓ systemd user manager ({})", String::from_utf8_lossy(&o.stdout).trim()),
        _ => {
            ok = false;
            println!("✗ systemd user manager not reachable");
        }
    }
    if ok {
        // Throwaway session in a temp dir, so a real session is never touched.
        let dir = std::env::temp_dir().join(format!("backdesk-doctor-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let out = tokio::process::Command::new(std::env::current_exe()?)
            .args(["screenshot", "--out"])
            .arg(dir.join("shot.png"))
            .env("BACKDESK_RUNTIME_DIR", &dir)
            .env("BACKDESK_SIZE", "640x480")
            .output()
            .await?;
        let _ = tokio::process::Command::new(std::env::current_exe()?)
            .arg("stop")
            .env("BACKDESK_RUNTIME_DIR", &dir)
            .output()
            .await;
        if out.status.success() {
            println!("✓ hidden desktop starts, screenshots work, and stops");
        } else {
            ok = false;
            println!("✗ test desktop failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(if ok { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// Runs the MCP server on stdio until the client disconnects or we're signalled,
/// then stops the desktop if this server started it.
async fn serve() -> anyhow::Result<()> {
    use rmcp::ServiceExt;
    use tokio::signal::unix::{SignalKind, signal};

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("BACKDESK_LOG"))
        .init();
    let desktop = Arc::new(Desktop::new(&format!("mcp:{}", std::process::id())).await?);
    let server = backdesk::mcp::BackdeskServer::new(desktop.clone());
    let running = server.serve(rmcp::transport::stdio()).await?;
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = running.waiting() => {}
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    desktop.shutdown().await
}
