//! Pointer and keyboard (through the input agent) and clipboard (wl-clipboard) for
//! the hidden desktop.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use tokio::io::AsyncWriteExt;

use crate::agent;
use crate::session::{SessionInfo, child_command};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    Left,
    Middle,
    Right,
}

impl Button {
    fn code(self) -> u32 {
        match self {
            Button::Left => agent::BTN_LEFT,
            Button::Middle => agent::BTN_MIDDLE,
            Button::Right => agent::BTN_RIGHT,
        }
    }
}

fn mv(x: i32, y: i32) -> String {
    format!("move {x} {y}")
}

fn btn(b: Button, pressed: bool) -> String {
    format!("button {} {}", b.code(), if pressed { 1 } else { 0 })
}

pub async fn pointer_move(info: &SessionInfo, x: i32, y: i32) -> anyhow::Result<()> {
    agent::send(info, &[mv(x, y)]).await
}

pub async fn click(
    info: &SessionInfo,
    at: Option<(i32, i32)>,
    b: Button,
    double: bool,
) -> anyhow::Result<()> {
    let mut cmds = Vec::new();
    if let Some((x, y)) = at {
        cmds.push(mv(x, y));
    }
    cmds.extend([btn(b, true), btn(b, false)]);
    agent::send(info, &cmds).await?;
    if double {
        tokio::time::sleep(Duration::from_millis(50)).await;
        agent::send(info, &[btn(b, true), btn(b, false)]).await?;
    }
    Ok(())
}

pub async fn drag(info: &SessionInfo, from: (i32, i32), to: (i32, i32), b: Button) -> anyhow::Result<()> {
    agent::send(info, &[mv(from.0, from.1), btn(b, true)]).await?;
    const STEPS: i32 = 10;
    for i in 1..=STEPS {
        let x = from.0 + (to.0 - from.0) * i / STEPS;
        let y = from.1 + (to.1 - from.1) * i / STEPS;
        tokio::time::sleep(Duration::from_millis(15)).await;
        agent::send(info, &[mv(x, y)]).await?;
    }
    agent::send(info, &[btn(b, false)]).await
}

/// Scrolls in notches: positive dy scrolls down, positive dx scrolls right.
pub async fn scroll(info: &SessionInfo, dy: i32, dx: i32, at: Option<(i32, i32)>) -> anyhow::Result<()> {
    let mut cmds = Vec::new();
    if let Some((x, y)) = at {
        cmds.push(mv(x, y));
    }
    if dy != 0 {
        cmds.push(format!("scroll 0 {dy}"));
    }
    if dx != 0 {
        cmds.push(format!("scroll 1 {dx}"));
    }
    agent::send(info, &cmds).await
}

/// Types `text` literally.
pub async fn type_text(info: &SessionInfo, text: &str) -> anyhow::Result<()> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    agent::send(info, &[format!("type {b64}")]).await
}

/// Presses a key or combo such as "Return" or "ctrl+shift+t".
pub async fn key(info: &SessionInfo, combo: &str) -> anyhow::Result<()> {
    let c = crate::keys::parse_combo(combo)?;
    agent::send(info, &[format!("key {} {}", c.mods, c.keysym)]).await
}

async fn run_checked(mut cmd: tokio::process::Command, what: &str, stdin: Option<&str>) -> anyhow::Result<Vec<u8>> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().with_context(|| format!("running {what}"))?;
    if let Some(text) = stdin {
        let mut si = child.stdin.take().unwrap();
        si.write_all(text.as_bytes()).await?;
        drop(si);
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!("{what} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

pub async fn clipboard_read(info: &SessionInfo) -> anyhow::Result<String> {
    let out = run_checked(
        child_command(info, "wl-paste", &["--no-newline".into()]),
        "wl-paste",
        None,
    )
    .await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub async fn clipboard_write(info: &SessionInfo, text: &str) -> anyhow::Result<()> {
    // wl-copy forks a server that keeps serving the selection; don't wait on its pipes.
    let mut cmd = child_command(info, "wl-copy", &[]);
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd.spawn().context("running wl-copy")?;
    let mut si = child.stdin.take().unwrap();
    si.write_all(text.as_bytes()).await?;
    drop(si);
    let st = child.wait().await?;
    if !st.success() {
        bail!("wl-copy failed");
    }
    Ok(())
}

