//! Sway state and control for the hidden desktop: windows, workspaces, commands,
//! events.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::bail;
use schemars::JsonSchema;
use serde::Serialize;
use swayipc_types::{CommandOutcome, Node, NodeType, Output, WindowChange, WindowEvent, Workspace};

use crate::ipc::{GET_OUTPUTS, GET_TREE, GET_WORKSPACES, Ipc, RUN_COMMAND, SUBSCRIBE};
use crate::session::SessionInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Window {
    pub id: i64,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub pid: Option<i32>,
    pub workspace: String,
    pub rect: Rect,
    pub focused: bool,
    pub floating: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct DesktopState {
    pub size: (u32, u32),
    pub workspaces: Vec<String>,
    pub focused_workspace: String,
    pub windows: Vec<Window>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WaitEvent {
    WindowNew,
    WindowClose,
    WindowTitle,
    WindowFocus,
}

fn to_window(n: &Node, workspace: &str) -> Window {
    Window {
        id: n.id,
        app_id: n.app_id.clone(),
        title: n.name.clone(),
        pid: n.pid,
        workspace: workspace.to_string(),
        rect: Rect { x: n.rect.x, y: n.rect.y, width: n.rect.width, height: n.rect.height },
        focused: n.focused,
        floating: n.node_type == NodeType::FloatingCon,
    }
}

/// Every application window in the tree, in tree order (tiled before floating).
pub fn windows_from_tree(tree: &Node) -> Vec<Window> {
    fn walk(n: &Node, ws: &str, out: &mut Vec<Window>) {
        let ws = if n.node_type == NodeType::Workspace {
            n.name.as_deref().unwrap_or("")
        } else {
            ws
        };
        if n.pid.is_some() && matches!(n.node_type, NodeType::Con | NodeType::FloatingCon) {
            out.push(to_window(n, ws));
        }
        for c in n.nodes.iter().chain(n.floating_nodes.iter()) {
            walk(c, ws, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, "", &mut out);
    out
}

/// Sway criteria matching one container by id.
fn con(id: i64) -> String {
    format!("[con_id={id}]")
}

/// A workspace name as a quoted Sway argument.
fn ws_arg(ws: &str) -> String {
    format!("\"{}\"", ws.replace('\\', "\\\\").replace('"', "\\\""))
}

pub struct Sway {
    sock: PathBuf,
    info: SessionInfo,
}

impl Sway {
    pub async fn connect(info: &SessionInfo) -> anyhow::Result<Sway> {
        let sock = info.env.swaysock.clone();
        Ipc::connect(&sock).await?; // fail early if the session is gone
        Ok(Sway { sock, info: info.clone() })
    }

    async fn ipc(&self) -> anyhow::Result<Ipc> {
        Ipc::connect(&self.sock).await
    }

    pub async fn state(&self) -> anyhow::Result<DesktopState> {
        let mut ipc = self.ipc().await?;
        let tree: Node = ipc.request(GET_TREE, "").await?;
        let workspaces: Vec<Workspace> = ipc.request(GET_WORKSPACES, "").await?;
        let outputs: Vec<Output> = ipc.request(GET_OUTPUTS, "").await?;
        let size = outputs
            .iter()
            .find(|o| o.active)
            .map(|o| (o.rect.width as u32, o.rect.height as u32))
            .unwrap_or((0, 0));
        Ok(DesktopState {
            size,
            focused_workspace: workspaces
                .iter()
                .find(|w| w.focused)
                .map(|w| w.name.clone())
                .unwrap_or_default(),
            workspaces: workspaces.into_iter().map(|w| w.name).collect(),
            windows: windows_from_tree(&tree),
        })
    }

    /// Runs Sway commands; any failed outcome is an error carrying Sway's message.
    pub async fn command(&self, cmd: &str) -> anyhow::Result<()> {
        let mut ipc = self.ipc().await?;
        let outcomes: Vec<CommandOutcome> = ipc.request(RUN_COMMAND, cmd).await?;
        let errors: Vec<String> = outcomes
            .into_iter()
            .filter(|o| !o.success)
            .map(|o| o.error.map(|e| e.message).unwrap_or_else(|| "command failed".into()))
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            bail!("sway: {}", errors.join("; "))
        }
    }

    /// Runs `cmd` with `sh -c` inside the session (its env and cgroup), after
    /// switching to `workspace`. Not via Sway's `exec`: Sway would split the command
    /// at `,` and `;` before the shell ever saw it.
    pub async fn launch(&self, cmd: &str, workspace: Option<&str>) -> anyhow::Result<()> {
        if let Some(ws) = workspace {
            self.workspace(ws).await?;
        }
        let mut child = crate::session::child_command(&self.info, "sh", &["-c".into(), cmd.into()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()?;
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(())
    }
    pub async fn focus(&self, id: i64) -> anyhow::Result<()> {
        self.command(&format!("{} focus", con(id))).await
    }
    pub async fn move_to_workspace(&self, id: i64, ws: &str) -> anyhow::Result<()> {
        self.command(&format!("{} move container to workspace {}", con(id), ws_arg(ws))).await
    }
    pub async fn close(&self, id: i64) -> anyhow::Result<()> {
        self.command(&format!("{} kill", con(id))).await
    }
    pub async fn fullscreen(&self, id: i64) -> anyhow::Result<()> {
        self.command(&format!("{} fullscreen toggle", con(id))).await
    }
    pub async fn toggle_floating(&self, id: i64) -> anyhow::Result<()> {
        self.command(&format!("{} floating toggle", con(id))).await
    }
    pub async fn workspace(&self, ws: &str) -> anyhow::Result<()> {
        self.command(&format!("workspace {}", ws_arg(ws))).await
    }
}

/// A live subscription to window events. Subscribe before causing the event (e.g.
/// before launching an app) so it can't be missed.
pub struct WindowEvents {
    ipc: Ipc,
    info: SessionInfo,
}

pub async fn subscribe(info: &SessionInfo) -> anyhow::Result<WindowEvents> {
    let mut ipc = Ipc::connect(&info.env.swaysock).await?;
    let ok: serde_json::Value = ipc.request(SUBSCRIBE, r#"["window"]"#).await?;
    if ok["success"] != true {
        bail!("sway refused the event subscription");
    }
    Ok(WindowEvents { ipc, info: info.clone() })
}

impl WindowEvents {
    /// The next matching event's window, or Ok(None) on timeout. `matching` is a
    /// case-insensitive substring of the app_id or title.
    pub async fn wait(
        mut self,
        ev: WaitEvent,
        matching: Option<&str>,
        timeout: Duration,
    ) -> anyhow::Result<Option<Window>> {
        let want = match ev {
            WaitEvent::WindowNew => WindowChange::New,
            WaitEvent::WindowClose => WindowChange::Close,
            WaitEvent::WindowTitle => WindowChange::Title,
            WaitEvent::WindowFocus => WindowChange::Focus,
        };
        let needle = matching.map(str::to_lowercase);
        let ipc = &mut self.ipc;
        let fut = async {
            loop {
                let (kind, body) = ipc.recv().await?;
                if kind & 0x8000_0000 == 0 {
                    continue;
                }
                let Ok(e) = serde_json::from_slice::<WindowEvent>(&body) else {
                    continue;
                };
                if e.change != want {
                    continue;
                }
                let w = to_window(&e.container, "");
                let hit = needle.as_deref().is_none_or(|n| {
                    [&w.app_id, &w.title]
                        .iter()
                        .any(|f| f.as_deref().is_some_and(|s| s.to_lowercase().contains(n)))
                });
                if hit {
                    return anyhow::Ok(w);
                }
            }
        };
        let Ok(found) = tokio::time::timeout(timeout, fut).await else {
            return Ok(None);
        };
        let mut w = found?;
        // Fill in the workspace when the window still exists.
        if let Ok(sway) = Sway::connect(&self.info).await
            && let Ok(state) = sway.state().await
            && let Some(cur) = state.windows.into_iter().find(|x| x.id == w.id)
        {
            w = cur;
        }
        Ok(Some(w))
    }
}

/// Subscribes and waits for one window event (see [`WindowEvents::wait`]).
pub async fn wait_for(
    info: &SessionInfo,
    ev: WaitEvent,
    matching: Option<&str>,
    timeout: Duration,
) -> anyhow::Result<Option<Window>> {
    subscribe(info).await?.wait(ev, matching, timeout).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tree_fixture() {
        let tree: Node =
            serde_json::from_str(include_str!("../tests/fixtures/tree.json")).unwrap();
        let w = windows_from_tree(&tree);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].id, w[0].workspace.as_str(), w[0].floating), (5, "1", false));
        assert_eq!((w[1].id, w[1].workspace.as_str(), w[1].floating), (7, "2", true));
        assert_eq!(w[0].app_id.as_deref(), Some("foot"));
        assert_eq!(w[1].title.as_deref(), Some("floater"));
        assert_eq!(w.iter().filter(|w| w.focused).count(), 1);
        assert!(w[1].focused);
    }
}
