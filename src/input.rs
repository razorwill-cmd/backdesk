//! Pointer (Sway seat commands), keyboard (wtype) and clipboard (wl-clipboard) for
//! the hidden desktop.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use tokio::io::AsyncWriteExt;

use crate::session::{SessionInfo, child_command};
use crate::sway::Sway;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    Left,
    Middle,
    Right,
}

/// Pause wtype makes before its first key: without it the compositor sometimes drops
/// that key (measured: ~25% of invocations).
const WTYPE_SETTLE_MS: &str = "60";

impl Button {
    fn sway_name(self) -> &'static str {
        match self {
            Button::Left => "button1",
            Button::Middle => "button2",
            Button::Right => "button3",
        }
    }
}

pub async fn pointer_move(sway: &Sway, x: i32, y: i32) -> anyhow::Result<()> {
    sway.command(&format!("seat - cursor set {x} {y}")).await
}

async fn press_release(sway: &Sway, button: &str) -> anyhow::Result<()> {
    sway.command(&format!("seat - cursor press {button}; seat - cursor release {button}"))
        .await
}

pub async fn click(
    sway: &Sway,
    at: Option<(i32, i32)>,
    b: Button,
    double: bool,
) -> anyhow::Result<()> {
    if let Some((x, y)) = at {
        pointer_move(sway, x, y).await?;
    }
    press_release(sway, b.sway_name()).await?;
    if double {
        tokio::time::sleep(Duration::from_millis(50)).await;
        press_release(sway, b.sway_name()).await?;
    }
    Ok(())
}

pub async fn drag(sway: &Sway, from: (i32, i32), to: (i32, i32), b: Button) -> anyhow::Result<()> {
    pointer_move(sway, from.0, from.1).await?;
    sway.command(&format!("seat - cursor press {}", b.sway_name())).await?;
    const STEPS: i32 = 10;
    for i in 1..=STEPS {
        let x = from.0 + (to.0 - from.0) * i / STEPS;
        let y = from.1 + (to.1 - from.1) * i / STEPS;
        tokio::time::sleep(Duration::from_millis(15)).await;
        pointer_move(sway, x, y).await?;
    }
    sway.command(&format!("seat - cursor release {}", b.sway_name())).await
}

/// Scrolls in notches: positive dy scrolls down, positive dx scrolls right.
pub async fn scroll(sway: &Sway, dy: i32, dx: i32, at: Option<(i32, i32)>) -> anyhow::Result<()> {
    if let Some((x, y)) = at {
        pointer_move(sway, x, y).await?;
    }
    let vertical = if dy < 0 { "button4" } else { "button5" };
    let horizontal = if dx < 0 { "button6" } else { "button7" };
    for _ in 0..dy.unsigned_abs() {
        press_release(sway, vertical).await?;
    }
    for _ in 0..dx.unsigned_abs() {
        press_release(sway, horizontal).await?;
    }
    Ok(())
}

fn modifier(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some("ctrl"),
        "shift" => Some("shift"),
        "alt" => Some("alt"),
        "super" | "logo" | "win" | "meta" => Some("logo"),
        _ => None,
    }
}

fn key_name(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => "Return".into(),
        "esc" | "escape" => "Escape".into(),
        "tab" => "Tab".into(),
        "space" => "space".into(),
        "backspace" => "BackSpace".into(),
        "delete" | "del" => "Delete".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "Page_Up".into(),
        "pagedown" => "Page_Down".into(),
        _ if name.chars().count() == 1 => name.to_lowercase(),
        _ => name.to_string(), // an XKB keysym name such as F5
    }
}

/// "ctrl+shift+t" → wtype arguments pressing the modifiers, tapping the key, and
/// releasing the modifiers in reverse order.
pub fn combo_to_wtype_args(combo: &str) -> anyhow::Result<Vec<String>> {
    let parts: Vec<&str> = combo.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let Some((last, mods)) = parts.split_last() else {
        bail!("empty key combo");
    };
    if modifier(last).is_some() {
        bail!("key combo {combo:?} has no key besides modifiers");
    }
    let mods: Vec<&str> = mods
        .iter()
        .map(|m| modifier(m).ok_or_else(|| anyhow!("unknown modifier {m:?} in {combo:?}")))
        .collect::<Result<_, _>>()?;
    let mut args = Vec::new();
    for m in &mods {
        args.extend(["-M".to_string(), m.to_string()]);
    }
    args.extend(["-k".to_string(), key_name(last)]);
    for m in mods.iter().rev() {
        args.extend(["-m".to_string(), m.to_string()]);
    }
    Ok(args)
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

/// Types `text` literally (passed on stdin, so nothing is parsed as an option).
pub async fn type_text(info: &SessionInfo, text: &str) -> anyhow::Result<()> {
    let args = vec!["-s".into(), WTYPE_SETTLE_MS.into(), "-".into()];
    run_checked(child_command(info, "wtype", &args), "wtype", Some(text)).await?;
    Ok(())
}

pub async fn key(info: &SessionInfo, combo: &str) -> anyhow::Result<()> {
    let mut args = vec!["-s".to_string(), WTYPE_SETTLE_MS.to_string()];
    args.extend(combo_to_wtype_args(combo)?);
    run_checked(child_command(info, "wtype", &args), "wtype", None).await?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn combo_with_modifiers() {
        assert_eq!(
            combo_to_wtype_args("ctrl+shift+t").unwrap(),
            v(&["-M", "ctrl", "-M", "shift", "-k", "t", "-m", "shift", "-m", "ctrl"])
        );
    }

    #[test]
    fn combo_aliases() {
        assert_eq!(combo_to_wtype_args("enter").unwrap(), v(&["-k", "Return"]));
        assert_eq!(
            combo_to_wtype_args("super+Return").unwrap(),
            v(&["-M", "logo", "-k", "Return", "-m", "logo"])
        );
    }

    #[test]
    fn combo_rejects_empty_and_modifier_only() {
        assert!(combo_to_wtype_args("").is_err());
        assert!(combo_to_wtype_args("ctrl").is_err());
    }
}
