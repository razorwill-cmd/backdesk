//! The MCP surface: tool definitions mapped onto [`Desktop`].

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use rmcp::handler::server::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::capture::Shot;
use crate::desktop::{ActResult, BrowserKind, Desktop, MacroStep, MacroStop, Then};
use crate::input::Button;
use crate::sway::{Rect, WaitEvent};

pub const INSTRUCTIONS: &str = "backdesk is your private, invisible desktop (headless Sway). It is isolated from the user's screen. Start GUI programs only with the launch or browser tools, or from the shell with `backdesk run -- <cmd>`; never start GUI programs directly from the shell — they would open on the user's real screen. Coordinates are screen pixels of the hidden desktop.";

/// Tools that only observe (or self-gate write sub-actions); offered in read-only mode.
pub const OBSERVE_TOOLS: [&str; 7] = ["desktop", "screenshot", "zoom", "wait_for", "wait_settle", "page", "a11y"];

type ToolResult = Result<CallToolResult, ErrorData>;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct Empty {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RegionArg {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScreenshotArgs {
    /// Capture just this window (id from the desktop tool).
    pub window_id: Option<i64>,
    /// Capture just this region, in screen pixels.
    pub region: Option<RegionArg>,
    /// Downscale factor (0-1). Larger screens are downscaled automatically.
    pub scale: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ZoomArgs {
    pub x: i32,
    pub y: i32,
    /// Default 400.
    pub width: Option<u32>,
    /// Default 300.
    pub height: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitArgs {
    pub event: WaitEvent,
    /// Only windows whose app_id or title contains this (case-insensitive).
    #[serde(rename = "match")]
    pub matching: Option<String>,
    /// Default 10.
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitSettleArgs {
    /// How long the screen must stay unchanged (ms). Default 350.
    pub quiet_ms: Option<u64>,
    /// Maximum seconds to wait. Default 5.
    pub timeout_secs: Option<u64>,
    /// Optional region to watch, in screen pixels.
    pub region: Option<RegionArg>,
    /// Optional downscale factor (0-1).
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PointerAction {
    Move,
    Click,
    DoubleClick,
    Drag,
    Scroll,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PointerArgs {
    pub action: PointerAction,
    /// Target (move, click, drag start, scroll position).
    pub x: Option<i32>,
    pub y: Option<i32>,
    /// Drag end.
    pub to_x: Option<i32>,
    pub to_y: Option<i32>,
    /// left (default) | middle | right
    pub button: Option<Button>,
    /// Scroll notches: positive = down.
    pub dy: Option<i32>,
    /// Scroll notches: positive = right.
    pub dx: Option<i32>,
    /// What to return after acting: none (default) | desktop | screenshot | settle_screenshot | diff.
    pub then: Option<Then>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageAction {
    Elements,
    Text,
    Html,
    Console,
    Eval,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PageArgs {
    /// elements | text | html | console | eval (eval is off in read-only mode).
    pub action: PageAction,
    /// Optional substring matching the target tab's URL or title.
    pub url_match: Option<String>,
    /// CSS selector for html action (defaults to documentElement).
    pub selector: Option<String>,
    /// JavaScript expression for eval action.
    pub expression: Option<String>,
    /// Max characters for text/html (default 16000) or max elements for elements (default 200).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MacroArgs {
    /// Ordered sequence of actions to execute in one call.
    pub steps: Vec<MacroStep>,
    /// Stop early if a new window/dialog appears (default true).
    pub stop_on_new_window: Option<bool>,
    /// Stop early if focused window changes (default false).
    pub stop_on_window_change: Option<bool>,
    /// Stop early if a click/key produces no visual change (default false).
    pub stop_on_no_change: Option<bool>,
    /// What to return after the macro: none (default) | desktop | screenshot | settle_screenshot | diff.
    pub then: Option<Then>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct KeyboardArgs {
    /// Text to type literally.
    pub text: Option<String>,
    /// A key or combo, e.g. "Return", "ctrl+l", "super+shift+q".
    pub key: Option<String>,
    /// Name of a stored secret (e.g. a password) to type without seeing it.
    /// Give exactly one of text, key or secret.
    pub secret: Option<String>,
    pub then: Option<Then>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LaunchArgs {
    /// Shell command, run inside the hidden desktop.
    pub command: String,
    pub workspace: Option<String>,
    /// Seconds to wait for its first window (default 5; 0 = don't wait).
    pub wait_secs: Option<u64>,
    pub then: Option<Then>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BrowserArgs {
    pub url: String,
    /// brave (default) | firefox | chromium. Always a fresh throwaway profile.
    pub kind: Option<BrowserKind>,
    pub then: Option<Then>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WindowAction {
    Focus,
    Move,
    Close,
    Fullscreen,
    ToggleFloating,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WindowArgs {
    pub action: WindowAction,
    pub id: i64,
    /// Target workspace for move.
    pub workspace: Option<String>,
    pub then: Option<Then>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardAction {
    Read,
    Write,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ClipboardArgs {
    pub action: ClipboardAction,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    Start,
    Stop,
    Reset,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ControlArgs {
    pub action: ControlAction,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct A11yArgs {
    /// Optional case-insensitive substring filter on application name.
    pub app: Option<String>,
    /// Optional case-insensitive substring filter on accessibility role (e.g. "button", "text", "menu item").
    pub role: Option<String>,
    /// Optional case-insensitive substring filter on element name or role.
    pub search: Option<String>,
    /// Max elements to return (default 200, max 500).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecipeAction {
    List,
    Show,
    Save,
    Run,
    Delete,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RecipeArgs {
    pub action: RecipeAction,
    /// Recipe name (1..64 ASCII letters, digits, '-' or '_'). Required for show, save, run, delete.
    pub name: Option<String>,
    /// Optional human-readable description (for save).
    pub description: Option<String>,
    /// JSON array of MacroStep objects, optionally containing `{{var}}` placeholders (for save).
    pub steps: Option<serde_json::Value>,
    /// Key-value map of `{{var}}` substitutions (for run).
    pub vars: Option<std::collections::HashMap<String, String>>,
    /// Stop early if a new window appears (for save; default true).
    pub stop_on_new_window: Option<bool>,
    /// Stop early if focused window changes (for save; default false).
    pub stop_on_window_change: Option<bool>,
    /// Stop early if a step causes no visual change (for save; default false).
    pub stop_on_no_change: Option<bool>,
    /// Follow-up after running a recipe.
    pub then: Option<Then>,
}

fn err(e: anyhow::Error) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))])
}

pub fn shot_content(s: &Shot) -> Vec<ContentBlock> {
    vec![
        ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(&s.png), "image/png"),
        ContentBlock::text(format!(
            "{}x{} image, scale {}, origin ({}, {}); screen = origin + image/scale",
            s.width, s.height, s.scale, s.origin.0, s.origin.1
        )),
    ]
}

fn act_content(r: ActResult) -> CallToolResult {
    let mut c = vec![ContentBlock::text(r.message)];
    if let Some(state) = r.state {
        c.push(ContentBlock::text(serde_json::to_string_pretty(&state).unwrap_or_default()));
    }
    if let Some(shot) = r.shot {
        c.extend(shot_content(&shot));
    }
    CallToolResult::success(c)
}

fn done(r: anyhow::Result<ActResult>) -> CallToolResult {
    r.map(act_content).unwrap_or_else(err)
}

fn need(v: Option<i32>, what: &str) -> anyhow::Result<i32> {
    v.ok_or_else(|| anyhow::anyhow!("missing {what}"))
}

#[derive(Clone)]
pub struct BackdeskServer {
    desktop: Arc<Desktop>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl BackdeskServer {
    pub fn new(desktop: Arc<Desktop>) -> BackdeskServer {
        let mut tool_router = Self::tool_router();
        if desktop.readonly() {
            let all: Vec<String> = tool_router.list_all().into_iter().map(|t| t.name.to_string()).collect();
            for name in all.iter().filter(|n| !OBSERVE_TOOLS.contains(&n.as_str())) {
                tool_router.remove_route(name);
            }
        }
        BackdeskServer { desktop, tool_router }
    }

    /// Puts any one-time notice (e.g. "desktop was restarted") first in the result.
    fn note(&self, mut r: CallToolResult) -> ToolResult {
        if let Some(n) = self.desktop.take_notice() {
            r.content.insert(0, ContentBlock::text(n));
        }
        Ok(r)
    }

    fn done(&self, r: anyhow::Result<ActResult>) -> ToolResult {
        self.note(done(r))
    }

    #[tool(description = "The hidden desktop's state: screen size, workspaces, windows (id, app_id, title, pid, workspace, rect, focused, floating).")]
    async fn desktop(&self, Parameters(_): Parameters<Empty>) -> ToolResult {
        self.note(match self.desktop.desktop_state().await {
            Ok(s) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&s).unwrap_or_default(),
            )]),
            Err(e) => err(e),
        })
    }

    #[tool(description = "Screenshot of the hidden desktop (whole screen, one window, or a region). Returns a PNG and its scale/origin.")]
    async fn screenshot(&self, Parameters(a): Parameters<ScreenshotArgs>) -> ToolResult {
        let region = a.region.map(|r| Rect { x: r.x, y: r.y, width: r.width, height: r.height });
        self.note(match self.desktop.screenshot(a.window_id, region, a.scale).await {
            Ok(s) => CallToolResult::success(shot_content(&s)),
            Err(e) => err(e),
        })
    }

    #[tool(description = "Full-resolution crop around a point, for reading small text.")]
    async fn zoom(&self, Parameters(a): Parameters<ZoomArgs>) -> ToolResult {
        let size = (a.width.unwrap_or(400), a.height.unwrap_or(300));
        self.note(match self.desktop.zoom(a.x, a.y, size).await {
            Ok(s) => CallToolResult::success(shot_content(&s)),
            Err(e) => err(e),
        })
    }

    #[tool(description = "Wait for a window event (window_new, window_close, window_title, window_focus), optionally matching app_id/title.")]
    async fn wait_for(&self, Parameters(a): Parameters<WaitArgs>) -> ToolResult {
        let timeout = Duration::from_secs(a.timeout_secs.unwrap_or(10));
        self.note(match self.desktop.wait_for(a.event, a.matching.as_deref(), timeout).await {
            Ok(Some(w)) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&w).unwrap_or_default(),
            )]),
            Ok(None) => CallToolResult::success(vec![ContentBlock::text("timed out; no matching event")]),
            Err(e) => err(e),
        })
    }

    #[tool(description = "Wait until the screen stops changing (settle detection), then return the settled screenshot and timing stats.")]
    async fn wait_settle(&self, Parameters(a): Parameters<WaitSettleArgs>) -> ToolResult {
        let quiet = Duration::from_millis(a.quiet_ms.unwrap_or(350).clamp(50, 10_000));
        let timeout = Duration::from_secs(a.timeout_secs.unwrap_or(5).clamp(1, 60));
        let region = a.region.map(|r| Rect { x: r.x, y: r.y, width: r.width, height: r.height });
        self.note(match self.desktop.wait_settle(region, a.scale, quiet, timeout).await {
            Ok(r) => {
                let mut c = vec![ContentBlock::text(format!(
                    "settled={} elapsed={}ms frames={} changed={}",
                    r.settled, r.elapsed_ms, r.frames, r.changed
                ))];
                c.extend(shot_content(&r.shot));
                CallToolResult::success(c)
            }
            Err(e) => err(e),
        })
    }

    #[tool(description = "Mouse: move, click, double_click, drag (x,y → to_x,to_y) or scroll (dy/dx notches) in screen pixels.")]
    async fn pointer(&self, Parameters(a): Parameters<PointerArgs>) -> ToolResult {
        let then = a.then.unwrap_or_default();
        let button = a.button.unwrap_or_default();
        let at = a.x.zip(a.y);
        let d = &self.desktop;
        self.done(match a.action {
            PointerAction::Move => match at {
                Some((x, y)) => d.pointer_move(x, y, then).await,
                None => Err(anyhow::anyhow!("move needs x and y")),
            },
            PointerAction::Click => d.click(at, button, false, then).await,
            PointerAction::DoubleClick => d.click(at, button, true, then).await,
            PointerAction::Drag => match (need(a.x, "x"), need(a.y, "y"), need(a.to_x, "to_x"), need(a.to_y, "to_y")) {
                (Ok(x), Ok(y), Ok(tx), Ok(ty)) => d.drag((x, y), (tx, ty), button, then).await,
                _ => Err(anyhow::anyhow!("drag needs x, y, to_x and to_y")),
            },
            PointerAction::Scroll => d.scroll(a.dy.unwrap_or(0), a.dx.unwrap_or(0), at, then).await,
        })
    }

    #[tool(description = "Keyboard: type `text` literally, press `key` (e.g. Return, ctrl+l, super+shift+q), or type a stored `secret` by name (e.g. a password) without seeing it.")]
    async fn keyboard(&self, Parameters(a): Parameters<KeyboardArgs>) -> ToolResult {
        let then = a.then.unwrap_or_default();
        self.done(match (a.text, a.key, a.secret) {
            (Some(t), None, None) => self.desktop.type_text(&t, then).await,
            (None, Some(k), None) => self.desktop.key(&k, then).await,
            (None, None, Some(s)) => self.desktop.type_secret(&s, then).await,
            _ => Err(anyhow::anyhow!("give exactly one of text, key or secret")),
        })
    }

    #[tool(description = "Run a shell command inside the hidden desktop and wait for its first window.")]
    async fn launch(&self, Parameters(a): Parameters<LaunchArgs>) -> ToolResult {
        let wait = Duration::from_secs(a.wait_secs.unwrap_or(5));
        self.done(self.desktop.launch(&a.command, a.workspace.as_deref(), wait, a.then.unwrap_or_default()).await)
    }

    #[tool(description = "Open a URL in a browser on the hidden desktop, with a fresh throwaway profile.")]
    async fn browser(&self, Parameters(a): Parameters<BrowserArgs>) -> ToolResult {
        self.done(self.desktop.browser(&a.url, a.kind.unwrap_or_default(), a.then.unwrap_or_default()).await)
    }

    #[tool(description = "Window control by id: focus, move (to workspace), close, fullscreen, toggle_floating.")]
    async fn window(&self, Parameters(a): Parameters<WindowArgs>) -> ToolResult {
        let action = match a.action {
            WindowAction::Focus => "focus",
            WindowAction::Move => "move",
            WindowAction::Close => "close",
            WindowAction::Fullscreen => "fullscreen",
            WindowAction::ToggleFloating => "toggle_floating",
        };
        self.done(self.desktop.window(action, a.id, a.workspace.as_deref(), a.then.unwrap_or_default()).await)
    }

    #[tool(description = "Read or write the hidden desktop's clipboard (needs BACKDESK_CLIPBOARD=1).")]
    async fn clipboard(&self, Parameters(a): Parameters<ClipboardArgs>) -> ToolResult {
        self.note(match a.action {
            ClipboardAction::Read => match self.desktop.clipboard_read().await {
                Ok(t) => CallToolResult::success(vec![ContentBlock::text(t)]),
                Err(e) => err(e),
            },
            ClipboardAction::Write => match a.text {
                Some(t) => self.desktop.clipboard_write(&t).await.map(act_content).unwrap_or_else(err),
                None => err(anyhow::anyhow!("write needs text")),
            },
        })
    }

    #[tool(description = "Read the active Chromium/Brave browser page over CDP: clickable elements with exact screen coordinates, page text, HTML, console errors, or run JavaScript (eval is logged and disabled in read-only mode).")]
    async fn page(&self, Parameters(a): Parameters<PageArgs>) -> ToolResult {
        let um = a.url_match.as_deref();
        let res = match a.action {
            PageAction::Elements => self.desktop.page_elements(um, a.limit.unwrap_or(200).clamp(1, 500)).await,
            PageAction::Text => self.desktop.page_text(um, a.limit.unwrap_or(16_000).clamp(100, 100_000)).await,
            PageAction::Html => {
                self.desktop
                    .page_html(um, a.selector.as_deref(), a.limit.unwrap_or(16_000).clamp(100, 100_000))
                    .await
            }
            PageAction::Console => self.desktop.page_console(um).await,
            PageAction::Eval => match a.expression.as_deref() {
                Some(expr) => self.desktop.page_eval(expr, um).await,
                None => Err(anyhow::anyhow!("eval requires expression")),
            },
        };
        self.note(match res {
            Ok(v) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&v).unwrap_or_default(),
            )]),
            Err(e) => err(e),
        })
    }

    #[tool(description = "Run a sequence of actions (click, move, scroll, type, key, secret, sleep, wait_settle, wait_for) in one call, stopping early on a new window/dialog or other stop conditions.")]
    async fn run_macro(&self, Parameters(a): Parameters<MacroArgs>) -> ToolResult {
        let stop = MacroStop {
            on_new_window: a.stop_on_new_window.unwrap_or(true),
            on_window_change: a.stop_on_window_change.unwrap_or(false),
            on_no_change: a.stop_on_no_change.unwrap_or(false),
        };
        self.done(self.desktop.run_macro(a.steps, stop, a.then.unwrap_or_default()).await)
    }

    #[tool(description = "Inspect native Linux desktop windows via AT-SPI2 accessibility tree: returns visible widgets (buttons, inputs, tabs, menu items) with roles, states, and exact screen pixel coordinates.")]
    async fn a11y(&self, Parameters(a): Parameters<A11yArgs>) -> ToolResult {
        let q = crate::a11y::A11yQuery {
            app: a.app,
            role: a.role,
            search: a.search,
            limit: a.limit.unwrap_or(200).clamp(1, 500),
        };
        self.note(match self.desktop.a11y_tree(&q).await {
            Ok(tree) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&tree).unwrap_or_default(),
            )]),
            Err(e) => err(e),
        })
    }

    #[tool(description = "Manage and run reusable named macro recipes (~/.config/backdesk/recipes/<name>.json) with optional {{var}} substitution: list, show, save, run, or delete.")]
    async fn recipe(&self, Parameters(a): Parameters<RecipeArgs>) -> ToolResult {
        match a.action {
            RecipeAction::List => self.note(match crate::recipes::list() {
                Ok(items) => CallToolResult::success(vec![ContentBlock::text(
                    serde_json::to_string_pretty(&items).unwrap_or_default(),
                )]),
                Err(e) => err(e),
            }),
            RecipeAction::Show => self.note(match a.name.as_deref() {
                Some(name) => match crate::recipes::load(name) {
                    Ok(r) => CallToolResult::success(vec![ContentBlock::text(
                        serde_json::to_string_pretty(&r).unwrap_or_default(),
                    )]),
                    Err(e) => err(e),
                },
                None => err(anyhow::anyhow!("show requires name")),
            }),
            RecipeAction::Save => self.note(match (a.name, a.steps) {
                (Some(name), Some(steps)) => {
                    let r = crate::recipes::Recipe {
                        name: name.clone(),
                        description: a.description,
                        steps,
                        stop_on_new_window: a.stop_on_new_window.unwrap_or(true),
                        stop_on_window_change: a.stop_on_window_change.unwrap_or(false),
                        stop_on_no_change: a.stop_on_no_change.unwrap_or(false),
                    };
                    match crate::recipes::save(&r) {
                        Ok(p) => CallToolResult::success(vec![ContentBlock::text(format!(
                            "saved recipe '{name}' to {}",
                            p.display()
                        ))]),
                        Err(e) => err(e),
                    }
                }
                _ => err(anyhow::anyhow!("save requires name and steps")),
            }),
            RecipeAction::Delete => self.note(match a.name.as_deref() {
                Some(name) => match crate::recipes::delete(name) {
                    Ok(true) => CallToolResult::success(vec![ContentBlock::text(format!("deleted recipe '{name}'"))]),
                    Ok(false) => CallToolResult::success(vec![ContentBlock::text(format!("recipe '{name}' did not exist"))]),
                    Err(e) => err(e),
                },
                None => err(anyhow::anyhow!("delete requires name")),
            }),
            RecipeAction::Run => match a.name.as_deref() {
                Some(name) => {
                    let vars = a.vars.unwrap_or_default();
                    self.done(self.desktop.run_recipe(name, &vars, a.then.unwrap_or_default()).await)
                }
                None => self.note(err(anyhow::anyhow!("run requires name"))),
            },
        }
    }

    #[tool(description = "Start, stop (stays stopped until start), or reset (fresh empty desktop) the hidden desktop. If the user stopped it, only the user can start it again.")]
    async fn desktop_control(&self, Parameters(a): Parameters<ControlArgs>) -> ToolResult {
        let r = match a.action {
            ControlAction::Start => self.desktop.start().await.map(|i| format!("running ({})", i.unit)),
            ControlAction::Stop => self.desktop.stop().await.map(|_| "stopped".to_string()),
            ControlAction::Reset => self.desktop.reset().await.map(|i| format!("reset ({})", i.unit)),
        };
        self.note(match r {
            Ok(m) => CallToolResult::success(vec![ContentBlock::text(m)]),
            Err(e) => err(e),
        })
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for BackdeskServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("backdesk", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}
