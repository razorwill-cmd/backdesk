use std::process::ExitCode;

use anyhow::Context;
use clap::{Parser, Subcommand};

use backdesk::session;

/// backdesk: a hidden desktop for Claude. With no arguments, runs the MCP server.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the hidden desktop (or show the running one).
    Start {
        #[arg(long, default_value = "1536x960", value_parser = parse_size)]
        size: (u32, u32),
    },
    /// Emergency stop: stop the hidden desktop and keep it stopped until `start`.
    Stop,
    /// Exit 0 if the hidden desktop is running, 4 if not.
    Status,
    /// Print the hidden desktop's environment as shell `export` lines.
    Env,
    /// Run a command inside the hidden desktop.
    Run {
        #[arg(trailing_var_arg = true, required = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
}

pub fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WxH, e.g. 1536x960")?;
    let w = w.parse().map_err(|_| "bad width")?;
    let h = h.parse().map_err(|_| "bad height")?;
    Ok((w, h))
}

fn default_size() -> (u32, u32) {
    std::env::var("BACKDESK_SIZE")
        .ok()
        .and_then(|s| parse_size(&s).ok())
        .unwrap_or((1536, 960))
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("backdesk: {e:#}");
            ExitCode::from(1)
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    match cli.cmd {
        None => {
            serve().await?;
        }
        Some(Cmd::Start { size }) => {
            let info = session::start(size, "cli").await?;
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        Some(Cmd::Stop) => {
            let was = session::stop().await?;
            println!("{}", if was { "stopped" } else { "not running (halted)" });
        }
        Some(Cmd::Status) => match session::attach().await? {
            Some(info) => println!("{}", serde_json::to_string_pretty(&info)?),
            None => {
                println!("{}", if session::halted() { "stopped by user" } else { "not running" });
                return Ok(ExitCode::from(4));
            }
        },
        Some(Cmd::Env) => {
            let info = attach_or_start().await?;
            let parent = std::env::vars().collect();
            let mut env: Vec<_> = backdesk::env::build_child_env(&parent, &info.env).into_iter().collect();
            env.sort();
            for (k, v) in env {
                println!("export {k}='{}'", v.replace('\'', r"'\''"));
            }
        }
        Some(Cmd::Run { command }) => {
            let info = attach_or_start().await?;
            let status = session::child_command(&info, &command[0], &command[1..])
                .status()
                .await
                .with_context(|| format!("running {}", command[0]))?;
            return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Runs the MCP server on stdio until the client disconnects or we're signalled,
/// then stops the desktop if this server started it.
async fn serve() -> anyhow::Result<()> {
    use rmcp::ServiceExt;
    use std::sync::Arc;
    use tokio::signal::unix::{SignalKind, signal};

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("BACKDESK_LOG"))
        .init();
    let desktop = Arc::new(backdesk::desktop::Desktop::new(&format!("mcp:{}", std::process::id())).await?);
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

async fn attach_or_start() -> anyhow::Result<session::SessionInfo> {
    if let Some(info) = session::attach().await? {
        return Ok(info);
    }
    if session::halted() {
        anyhow::bail!("the hidden desktop was stopped by the user; run `backdesk start` first");
    }
    session::start(default_size(), "cli").await
}
