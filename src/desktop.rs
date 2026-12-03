//! The Desktop facade: what the MCP server and the CLI verbs call. It finds or
//! starts the session, enforces read-only mode and the clipboard switch, records
//! every action in the journal, and can append the effect (`then`).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use crate::capture::{self, Shot};
use crate::cdp;
use crate::input::{self, Button};
use crate::journal::Journal;
pub use crate::session::profile_root;
use crate::session::{self, SessionInfo};
use crate::sway::{self, DesktopState, Rect, Sway, WaitEvent, Window};

#[derive(Debug)]
pub enum DesktopError {
    Refused(String),
    Halted,
}

impl std::fmt::Display for DesktopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DesktopError::Refused(why) => write!(f, "refused: {why}"),
            DesktopError::Halted => write!(
                f,
                "the hidden desktop was stopped by user (emergency stop) — ask the user to run `backdesk start`"
            ),
        }
    }
}

impl std::error::Error for DesktopError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Then {
    #[default]
    None,
    Desktop,
    Screenshot,
    SettleScreenshot,
    Diff,
}

/// A single step inside a macro sequence.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MacroStep {
    Move { x: i32, y: i32 },
    Click {
        x: Option<i32>,
        y: Option<i32>,
        button: Option<Button>,
        double: Option<bool>,
    },
    Scroll {
        dy: i32,
        dx: Option<i32>,
        x: Option<i32>,
        y: Option<i32>,
    },
    Type { text: String },
    Key { combo: String },
    Secret { name: String },
    Sleep { ms: u64 },
    WaitSettle {
        quiet_ms: Option<u64>,
        timeout_secs: Option<u64>,
    },
    WaitFor {
        event: WaitEvent,
        #[serde(rename = "match")]
        matching: Option<String>,
        timeout_secs: Option<u64>,
    },
}

/// Early-stop conditions evaluated after input steps in a macro.
#[derive(Debug, Clone, Copy, serde::Deserialize, schemars::JsonSchema)]
pub struct MacroStop {
    /// Stop early if a new window (e.g. dialog/popup) opens. Default true.
    #[serde(default = "default_true")]
    pub on_new_window: bool,
    /// Stop early if the focused window changes. Default false.
    #[serde(default)]
    pub on_window_change: bool,
    /// Stop early if a click/key produces no visual change. Default false.
    #[serde(default)]
    pub on_no_change: bool,
}

fn default_true() -> bool {
    true
}

impl Default for MacroStop {
    fn default() -> Self {
        Self { on_new_window: true, on_window_change: false, on_no_change: false }
    }
}

#[derive(Debug)]
pub struct ActResult {
    pub message: String,
    pub state: Option<DesktopState>,
    pub shot: Option<Shot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BrowserKind {
    #[default]
    Brave,
    Firefox,
    Chromium,
}

pub struct Desktop {
    readonly: bool,
    clipboard: bool,
    /// BACKDESK_JOURNAL_SCREEN: record whether each pointer/keyboard action changed the screen.
    journal_screen: bool,
    owner: String,
    size: (u32, u32),
    owns: AtomicBool,
    journal: Journal,
    /// Set when the current halt came from this Desktop's own stop(); only then may
    /// its start() lift it. The user's emergency stop is theirs to lift.
    self_halted: AtomicBool,
    /// Set when this Desktop replaced a crashed session; reported once.
    notice: Mutex<Option<String>>,
}

fn flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

/// How long after an action to look for its effect on screen (journal "changed"),
/// and how often to look.
const SCREEN_CHANGE_WAIT: Duration = Duration::from_millis(1500);
const SCREEN_CHANGE_POLL: Duration = Duration::from_millis(150);

/// How long a newly opened browser needs before it accepts input.
const BROWSER_SETTLE: Duration = Duration::from_millis(1500);

pub fn default_size() -> (u32, u32) {
    std::env::var("BACKDESK_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1536, 960))
}

/// Quotes a string for `sh -c` (Sway's exec runs through the shell).
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

impl Desktop {
    /// `owner` identifies this process (e.g. "mcp:1234"); a session it starts is
    /// stopped again by [`Desktop::shutdown`].
    pub async fn new(owner: &str) -> anyhow::Result<Desktop> {
        let dir = session::session_dir();
        std::fs::create_dir_all(&dir)?;
        Ok(Desktop {
            readonly: flag("BACKDESK_READONLY"),
            journal_screen: flag("BACKDESK_JOURNAL_SCREEN"),
            clipboard: flag("BACKDESK_CLIPBOARD"),
            owner: owner.to_string(),
            size: default_size(),
            owns: AtomicBool::new(false),
            journal: Journal::open(&dir),
            notice: Mutex::new(None),
            self_halted: AtomicBool::new(false),
        })
    }

    /// A one-time message for the caller (e.g. the desktop was restarted).
    pub fn take_notice(&self) -> Option<String> {
        self.notice.lock().unwrap().take()
    }

    pub fn readonly(&self) -> bool {
        self.readonly
    }

    pub fn journal_path(&self) -> PathBuf {
        self.journal.path().to_path_buf()
    }

    /// The live session; starts one unless the user's emergency stop is in force.
    pub async fn session(&self) -> anyhow::Result<SessionInfo> {
        let had_record = session::has_record();
        if let Some(info) = session::attach().await? {
            return Ok(info);
        }
        if session::halted() {
            return Err(DesktopError::Halted.into());
        }
        let info = session::start(self.size, &self.owner).await?;
        if had_record {
            *self.notice.lock().unwrap() = Some(
                "note: the hidden desktop had stopped unexpectedly and was restarted empty; \
                 apps that were open are gone"
                    .into(),
            );
        }
        if info.started_by == self.owner {
            self.owns.store(true, Ordering::SeqCst);
        }
        Ok(info)
    }

    async fn sway(&self) -> anyhow::Result<(SessionInfo, Sway)> {
        let info = self.session().await?;
        let sway = Sway::connect(&info).await?;
        Ok((info, sway))
    }

    fn ensure_writable(&self) -> anyhow::Result<()> {
        if self.readonly {
            return Err(DesktopError::Refused("read-only mode (BACKDESK_READONLY)".into()).into());
        }
        Ok(())
    }

    /// Runs an action: read-only gate, journal, then the requested follow-up.
    async fn act<F>(&self, tool: &str, args: Value, then: Then, f: F) -> anyhow::Result<ActResult>
    where
        F: AsyncFnOnce() -> anyhow::Result<String>,
    {
        self.ensure_writable()?;
        let watch = self.journal_screen && matches!(tool, "pointer" | "keyboard");
        let before = if watch { self.small_capture().await } else { None };
        let before_diff = if then == Then::Diff {
            self.screenshot(None, None, None).await.ok()
        } else {
            None
        };
        let res = f().await;
        let mut extra = serde_json::Map::new();
        if let Some(before) = before {
            // Watch for the action's effect for up to SCREEN_CHANGE_WAIT: slow
            // navigations and dialogs take longer than one fixed look.
            let deadline = std::time::Instant::now() + SCREEN_CHANGE_WAIT;
            let mut changed = None;
            loop {
                tokio::time::sleep(SCREEN_CHANGE_POLL).await;
                if let Some(after) = self.small_capture().await {
                    changed = Some(before != after);
                    if before != after {
                        break;
                    }
                }
                if std::time::Instant::now() >= deadline {
                    break;
                }
            }
            if let Some(c) = changed {
                extra.insert("changed".into(), json!(c));
            }
        }
        self.journal.record_with(tool, &args, &res.as_ref().map(String::clone).map_err(|e| format!("{e:#}")), extra);
        let message = res?;
        self.follow_up_with_before(ActResult { message, state: None, shot: None }, then, before_diff).await
    }

    /// A quarter-scale capture for change detection (None if capturing fails).
    async fn small_capture(&self) -> Option<Vec<u8>> {
        self.screenshot(None, None, Some(0.25)).await.ok().map(|s| s.png)
    }

    /// Appends what `then` asks for to an action's result.
    async fn follow_up(&self, out: ActResult, then: Then) -> anyhow::Result<ActResult> {
        self.follow_up_with_before(out, then, None).await
    }

    async fn follow_up_with_before(
        &self,
        mut out: ActResult,
        then: Then,
        before_diff: Option<Shot>,
    ) -> anyhow::Result<ActResult> {
        match then {
            Then::None => {}
            Then::Desktop => out.state = Some(self.desktop_state().await?),
            Then::Screenshot => {
                // Give the app a moment to redraw before capturing.
                tokio::time::sleep(Duration::from_millis(150)).await;
                out.shot = Some(self.screenshot(None, None, None).await?);
            }
            Then::SettleScreenshot => {
                let info = self.session().await?;
                let r = capture::wait_settle(
                    &info,
                    None,
                    None,
                    Duration::from_millis(300),
                    Duration::from_secs(3),
                )
                .await?;
                out.message = format!(
                    "{} (settled={} elapsed={}ms frames={} changed={})",
                    out.message, r.settled, r.elapsed_ms, r.frames, r.changed
                );
                out.shot = Some(r.shot);
            }
            Then::Diff => {
                let info = self.session().await?;
                let r = capture::wait_settle(
                    &info,
                    None,
                    None,
                    Duration::from_millis(250),
                    Duration::from_millis(1500),
                )
                .await?;
                if let Some(before) = before_diff {
                    let diff = capture::diff_crop(&before, &r.shot, 16)?;
                    if let Some(crop) = diff.shot {
                        out.message = format!(
                            "{} (changed {}px; cropped {}x{} at ({}, {}))",
                            out.message, diff.changed_pixels, crop.width, crop.height, crop.origin.0, crop.origin.1
                        );
                        out.shot = Some(crop);
                    } else {
                        out.message = format!("{} (no visual change)", out.message);
                    }
                } else {
                    out.shot = Some(r.shot);
                }
            }
        }
        Ok(out)
    }

    // ---- observe ----

    pub async fn desktop_state(&self) -> anyhow::Result<DesktopState> {
        let (_, sway) = self.sway().await?;
        sway.state().await
    }

    pub async fn screenshot(
        &self,
        window_id: Option<i64>,
        region: Option<Rect>,
        scale: Option<f64>,
    ) -> anyhow::Result<Shot> {
        let (info, sway) = self.sway().await?;
        let region = match window_id {
            Some(id) => {
                let state = sway.state().await?;
                let w = state
                    .windows
                    .iter()
                    .find(|w| w.id == id)
                    .ok_or_else(|| anyhow::anyhow!("no window with id {id}"))?;
                if w.workspace != state.focused_workspace {
                    anyhow::bail!(
                        "window {id} is on workspace {}, which is not visible (workspace {} is); \
                         focus it first with the window tool",
                        w.workspace,
                        state.focused_workspace
                    );
                }
                Some(w.rect)
            }
            None => region,
        };
        capture::screenshot(&info, region, scale).await
    }

    pub async fn zoom(&self, x: i32, y: i32, size: (u32, u32)) -> anyhow::Result<Shot> {
        let info = self.session().await?;
        capture::zoom(&info, x, y, size).await
    }

    pub async fn wait_for(
        &self,
        ev: WaitEvent,
        matching: Option<&str>,
        timeout: Duration,
    ) -> anyhow::Result<Option<Window>> {
        let info = self.session().await?;
        sway::wait_for(&info, ev, matching, timeout).await
    }

    pub async fn wait_settle(
        &self,
        region: Option<Rect>,
        scale: Option<f64>,
        quiet: Duration,
        timeout: Duration,
    ) -> anyhow::Result<capture::SettleResult> {
        let info = self.session().await?;
        capture::wait_settle(&info, region, scale, quiet, timeout).await
    }

    // ---- observe/act: browser page via CDP ----

    fn cdp_port(&self) -> anyhow::Result<u16> {
        cdp::load_port(&session::session_dir())
    }

    async fn focused_browser_rect(&self) -> Option<Rect> {
        let state = self.desktop_state().await.ok()?;
        state
            .windows
            .iter()
            .find(|w| w.focused)
            .or_else(|| state.windows.first())
            .map(|w| w.rect)
    }

    pub async fn page_elements(
        &self,
        url_match: Option<&str>,
        max_elements: usize,
    ) -> anyhow::Result<Value> {
        let port = self.cdp_port()?;
        let rect = self.focused_browser_rect().await;
        cdp::read_elements(port, url_match, rect, max_elements).await
    }

    pub async fn page_text(
        &self,
        url_match: Option<&str>,
        max_chars: usize,
    ) -> anyhow::Result<Value> {
        let port = self.cdp_port()?;
        cdp::read_text(port, url_match, max_chars).await
    }

    pub async fn page_html(
        &self,
        url_match: Option<&str>,
        selector: Option<&str>,
        max_chars: usize,
    ) -> anyhow::Result<Value> {
        let port = self.cdp_port()?;
        cdp::read_html(port, url_match, selector, max_chars).await
    }

    pub async fn page_console(&self, url_match: Option<&str>) -> anyhow::Result<Value> {
        let port = self.cdp_port()?;
        cdp::read_console(port, url_match).await
    }

    pub async fn page_eval(
        &self,
        expression: &str,
        url_match: Option<&str>,
    ) -> anyhow::Result<Value> {
        self.ensure_writable()?;
        let port = self.cdp_port()?;
        let res = cdp::eval_js(port, url_match, expression).await;
        self.journal.record(
            "page",
            &json!({"action": "eval", "expression": expression, "url_match": url_match}),
            &res.as_ref().map(|v| v.to_string()).map_err(|e| format!("{e:#}")),
        );
        res
    }

    // ---- act: macro with stop conditions ----

    pub async fn run_macro(
        &self,
        steps: Vec<MacroStep>,
        stop: MacroStop,
        then: Then,
    ) -> anyhow::Result<ActResult> {
        self.ensure_writable()?;
        if steps.is_empty() {
            anyhow::bail!("macro has no steps");
        }
        let info = self.session().await?;
        let before_diff = if then == Then::Diff {
            capture::screenshot(&info, None, None).await.ok()
        } else {
            None
        };
        let initial_state = self.desktop_state().await?;
        let mut known_ids: std::collections::HashSet<i64> =
            initial_state.windows.iter().map(|w| w.id).collect();
        let initial_focused = initial_state.windows.iter().find(|w| w.focused).map(|w| w.id);

        let mut completed: Vec<String> = Vec::new();
        let mut stopped_reason: Option<String> = None;

        for (idx, step) in steps.iter().enumerate() {
            let is_input = matches!(
                step,
                MacroStep::Click { .. }
                    | MacroStep::Type { .. }
                    | MacroStep::Key { .. }
                    | MacroStep::Secret { .. }
                    | MacroStep::Scroll { .. }
            );
            let step_before = if stop.on_no_change && is_input {
                self.small_capture().await
            } else {
                None
            };

            let desc = match step {
                MacroStep::Move { x, y } => {
                    input::pointer_move(&info, *x, *y).await?;
                    format!("move({x},{y})")
                }
                MacroStep::Click { x, y, button, double } => {
                    let at = x.zip(*y);
                    let btn = button.unwrap_or(Button::Left);
                    input::click(&info, at, btn, double.unwrap_or(false)).await?;
                    format!("click({at:?})")
                }
                MacroStep::Scroll { dy, dx, x, y } => {
                    input::scroll(&info, *dy, dx.unwrap_or(0), x.zip(*y)).await?;
                    format!("scroll(dy={dy})")
                }
                MacroStep::Type { text } => {
                    input::type_text(&info, text).await?;
                    format!("type({} chars)", text.chars().count())
                }
                MacroStep::Key { combo } => {
                    input::key(&info, combo).await?;
                    format!("key({combo})")
                }
                MacroStep::Secret { name } => {
                    let val = crate::secrets::read(name)?;
                    input::type_text(&info, &val).await?;
                    format!("secret({name})")
                }
                MacroStep::Sleep { ms } => {
                    tokio::time::sleep(Duration::from_millis((*ms).min(15_000))).await;
                    format!("sleep({ms}ms)")
                }
                MacroStep::WaitSettle { quiet_ms, timeout_secs } => {
                    let q = Duration::from_millis(quiet_ms.unwrap_or(300).clamp(50, 10_000));
                    let t = Duration::from_secs(timeout_secs.unwrap_or(5).clamp(1, 30));
                    let r = capture::wait_settle(&info, None, None, q, t).await?;
                    format!("wait_settle(settled={},{}ms)", r.settled, r.elapsed_ms)
                }
                MacroStep::WaitFor { event, matching, timeout_secs } => {
                    let t = Duration::from_secs(timeout_secs.unwrap_or(5).clamp(1, 30));
                    let w = sway::wait_for(&info, *event, matching.as_deref(), t).await?;
                    if w.is_none() {
                        completed.push(format!("#{idx}: wait_for timed out"));
                        stopped_reason = Some(format!("step #{idx} wait_for timed out"));
                        break;
                    }
                    format!("wait_for({event:?})")
                }
            };
            completed.push(format!("#{idx}: {desc}"));

            if is_input {
                tokio::time::sleep(Duration::from_millis(80)).await;
                if (stop.on_new_window || stop.on_window_change)
                    && let Ok(st) = self.desktop_state().await
                {
                    if stop.on_new_window {
                        if let Some(new_w) = st.windows.iter().find(|w| !known_ids.contains(&w.id)) {
                            stopped_reason = Some(format!(
                                "stopped after step #{idx}: new window appeared (id={} app_id={:?} title={:?})",
                                new_w.id, new_w.app_id, new_w.title
                            ));
                            break;
                        }
                        known_ids = st.windows.iter().map(|w| w.id).collect();
                    }
                    if stop.on_window_change {
                        let cur_focused = st.windows.iter().find(|w| w.focused).map(|w| w.id);
                        if cur_focused != initial_focused {
                            stopped_reason = Some(format!(
                                "stopped after step #{idx}: focused window changed ({initial_focused:?} -> {cur_focused:?})"
                            ));
                            break;
                        }
                    }
                }
                if let Some(before) = step_before {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    if let Some(after) = self.small_capture().await
                        && before == after
                    {
                        stopped_reason = Some(format!(
                            "stopped after step #{idx}: no visual change on screen"
                        ));
                        break;
                    }
                }
            }
        }

        let summary = match &stopped_reason {
            Some(why) => format!(
                "macro ran {}/{} steps ({why}): {}",
                completed.len(),
                steps.len(),
                completed.join(", ")
            ),
            None => format!(
                "macro completed {}/{} steps: {}",
                completed.len(),
                steps.len(),
                completed.join(", ")
            ),
        };
        self.journal.record(
            "run_macro",
            &json!({"steps": steps.len(), "completed": completed.len(), "stopped": stopped_reason}),
            &Ok(summary.clone()),
        );
        self.follow_up_with_before(
            ActResult { message: summary, state: None, shot: None },
            then,
            before_diff,
        )
        .await
    }

    // ---- act: pointer ----

    pub async fn pointer_move(&self, x: i32, y: i32, then: Then) -> anyhow::Result<ActResult> {
        self.act("pointer", json!({"action": "move", "x": x, "y": y}), then, async || {
            let info = self.session().await?;
            input::pointer_move(&info, x, y).await?;
            Ok(format!("pointer at ({x}, {y})"))
        })
        .await
    }

    pub async fn click(
        &self,
        at: Option<(i32, i32)>,
        button: Button,
        double: bool,
        then: Then,
    ) -> anyhow::Result<ActResult> {
        let args = json!({"action": if double {"double_click"} else {"click"}, "at": at, "button": format!("{button:?}")});
        self.act("pointer", args, then, async || {
            let info = self.session().await?;
            input::click(&info, at, button, double).await?;
            Ok(match at {
                Some((x, y)) => format!("clicked {button:?} at ({x}, {y})"),
                None => format!("clicked {button:?}"),
            })
        })
        .await
    }

    pub async fn drag(
        &self,
        from: (i32, i32),
        to: (i32, i32),
        button: Button,
        then: Then,
    ) -> anyhow::Result<ActResult> {
        self.act("pointer", json!({"action": "drag", "from": from, "to": to}), then, async || {
            let info = self.session().await?;
            input::drag(&info, from, to, button).await?;
            Ok(format!("dragged from {from:?} to {to:?}"))
        })
        .await
    }

    pub async fn scroll(
        &self,
        dy: i32,
        dx: i32,
        at: Option<(i32, i32)>,
        then: Then,
    ) -> anyhow::Result<ActResult> {
        self.act("pointer", json!({"action": "scroll", "dy": dy, "dx": dx, "at": at}), then, async || {
            let info = self.session().await?;
            input::scroll(&info, dy, dx, at).await?;
            Ok(format!("scrolled dy={dy} dx={dx}"))
        })
        .await
    }

    // ---- act: keyboard ----

    pub async fn type_text(&self, text: &str, then: Then) -> anyhow::Result<ActResult> {
        self.act("keyboard", json!({"text": text}), then, async || {
            let info = self.session().await?;
            input::type_text(&info, text).await?;
            Ok(format!("typed {} characters", text.chars().count()))
        })
        .await
    }

    /// Types a secret by name (see secrets.rs); only the name is ever recorded.
    pub async fn type_secret(&self, name: &str, then: Then) -> anyhow::Result<ActResult> {
        self.act("keyboard", json!({"secret": name}), then, async || {
            let value = crate::secrets::read(name)?;
            let info = self.session().await?;
            input::type_text(&info, &value).await?;
            Ok(format!("typed secret {name}"))
        })
        .await
    }

    pub async fn key(&self, combo: &str, then: Then) -> anyhow::Result<ActResult> {
        self.act("keyboard", json!({"key": combo}), then, async || {
            let info = self.session().await?;
            input::key(&info, combo).await?;
            Ok(format!("pressed {combo}"))
        })
        .await
    }

    // ---- act: apps and windows ----

    /// Runs a shell command in the hidden desktop and waits up to `wait` for its
    /// first window.
    pub async fn launch(
        &self,
        command: &str,
        workspace: Option<&str>,
        wait: Duration,
        then: Then,
    ) -> anyhow::Result<ActResult> {
        let args = json!({"command": command, "workspace": workspace});
        self.act("launch", args, then, async || {
            let (info, sway) = self.sway().await?;
            let events = sway::subscribe(&info).await?;
            sway.launch(command, workspace).await?;
            if wait.is_zero() {
                return Ok(format!("launched {command}"));
            }
            Ok(match events.wait(WaitEvent::WindowNew, None, wait).await? {
                Some(w) => format!(
                    "launched {command}; window id {} app_id {:?} title {:?} on workspace {}",
                    w.id, w.app_id, w.title, w.workspace
                ),
                None => format!("launched {command}; no window appeared within {}s", wait.as_secs()),
            })
        })
        .await
    }

    /// Opens `url` in a browser with a fresh throwaway profile, so it can't attach
    /// to a browser the user already has open.
    pub async fn browser(&self, url: &str, kind: BrowserKind, then: Then) -> anyhow::Result<ActResult> {
        self.ensure_writable()?;
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        let profile = profile_root().join(format!("{n}"));
        std::fs::create_dir_all(&profile)?;
        let p = sh_quote(&profile.to_string_lossy());
        let u = sh_quote(url);
        // BACKDESK_BROWSER_UA: a custom user agent for Chromium-based browsers (the
        // benchmark tags its requests with it).
        let ua = std::env::var("BACKDESK_BROWSER_UA").ok().filter(|v| !v.is_empty());
        let mut cdp_port: Option<u16> = None;
        let cmd = match kind {
            BrowserKind::Firefox => {
                let bin = find_browser(&["firefox", "firefox-esr"]).ok_or_else(|| {
                    anyhow::anyhow!("Firefox is not installed (sudo apt install firefox), or use kind=chromium")
                })?;
                format!("{} --new-instance --no-remote --profile {p} {u}", sh_quote(&bin))
            }
            BrowserKind::Brave => {
                let bin = find_browser(&["brave-browser", "brave"]).ok_or_else(|| {
                    anyhow::anyhow!("Brave is not installed (see brave.com/linux), or use kind=firefox|chromium")
                })?;
                let port = cdp::pick_free_port()?;
                cdp_port = Some(port);
                chromium_family(&bin, &p, &u, ua.as_deref(), Some(port))
            }
            BrowserKind::Chromium => {
                let bin = find_browser(&["chromium", "chromium-browser", "google-chrome"])
                    .or_else(playwright_chromium)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "no Chromium found (install chromium, or run `npx playwright install chromium`)"
                        )
                    })?;
                let port = cdp::pick_free_port()?;
                cdp_port = Some(port);
                chromium_family(&bin, &p, &u, ua.as_deref(), Some(port))
            }
        };
        let r = self.launch(&cmd, None, Duration::from_secs(15), Then::None).await?;
        if let Some(port) = cdp_port {
            let _ = cdp::save_port(&session::session_dir(), port);
        }
        // A just-opened browser ignores input for a moment even after its page has
        // loaded; give it that moment so the caller's first click/keys aren't lost.
        tokio::time::sleep(BROWSER_SETTLE).await;
        self.follow_up(r, then).await
    }

    /// focus | move (needs `ws`) | close | fullscreen | toggle_floating
    pub async fn window(&self, action: &str, id: i64, ws: Option<&str>, then: Then) -> anyhow::Result<ActResult> {
        self.act("window", json!({"action": action, "id": id, "workspace": ws}), then, async || {
            let (_, sway) = self.sway().await?;
            match action {
                "focus" => sway.focus(id).await?,
                "move" => {
                    let ws = ws.ok_or_else(|| anyhow::anyhow!("move needs a workspace"))?;
                    sway.move_to_workspace(id, ws).await?
                }
                "close" => sway.close(id).await?,
                "fullscreen" => sway.fullscreen(id).await?,
                "toggle_floating" => sway.toggle_floating(id).await?,
                other => anyhow::bail!("unknown window action {other:?}"),
            }
            Ok(format!("{action} window {id}"))
        })
        .await
    }

    // ---- clipboard ----

    fn ensure_clipboard(&self) -> anyhow::Result<()> {
        if !self.clipboard {
            return Err(DesktopError::Refused("clipboard is off (set BACKDESK_CLIPBOARD=1)".into()).into());
        }
        Ok(())
    }

    pub async fn clipboard_read(&self) -> anyhow::Result<String> {
        self.ensure_clipboard()?;
        let info = self.session().await?;
        input::clipboard_read(&info).await
    }

    pub async fn clipboard_write(&self, text: &str) -> anyhow::Result<ActResult> {
        self.ensure_clipboard()?;
        self.act("clipboard", json!({"action": "write", "text": text}), Then::None, async || {
            let info = self.session().await?;
            input::clipboard_write(&info, text).await?;
            Ok("clipboard set".into())
        })
        .await
    }

    // ---- native desktop element tree (AT-SPI2) ----

    pub async fn a11y_tree(&self, query: &crate::a11y::A11yQuery) -> anyhow::Result<crate::a11y::A11yTree> {
        let info = self.session().await?;
        crate::a11y::inspect(&info.env, query).await
    }

    // ---- reusable recipes ----

    pub async fn run_recipe(
        &self,
        name: &str,
        vars: &std::collections::HashMap<String, String>,
        then: Then,
    ) -> anyhow::Result<ActResult> {
        self.ensure_writable()?;
        let recipe = crate::recipes::load(name)?;
        let steps = crate::recipes::resolve_steps(&recipe, vars)?;
        let stop = MacroStop {
            on_new_window: recipe.stop_on_new_window,
            on_window_change: recipe.stop_on_window_change,
            on_no_change: recipe.stop_on_no_change,
        };
        self.run_macro(steps, stop, then).await
    }

    // ---- lifecycle ----

    /// Explicit start: clears an emergency stop.
    pub async fn start(&self) -> anyhow::Result<SessionInfo> {
        self.ensure_writable()?;
        if session::halted() && !self.self_halted.load(Ordering::SeqCst) {
            return Err(DesktopError::Halted.into());
        }
        self.self_halted.store(false, Ordering::SeqCst);
        let info = session::start(self.size, &self.owner).await?;
        if info.started_by == self.owner {
            self.owns.store(true, Ordering::SeqCst);
        }
        self.journal.record("desktop_control", &json!({"action": "start"}), &Ok(info.unit.clone()));
        Ok(info)
    }

    /// Stops the desktop like the user's emergency stop (stays stopped until start).
    pub async fn stop(&self) -> anyhow::Result<bool> {
        self.ensure_writable()?;
        self.owns.store(false, Ordering::SeqCst);
        let was = session::stop().await?;
        self.self_halted.store(true, Ordering::SeqCst);
        self.journal.record("desktop_control", &json!({"action": "stop"}), &Ok(String::new()));
        Ok(was)
    }

    /// Fresh desktop: stop without the emergency-stop marker, then start.
    pub async fn reset(&self) -> anyhow::Result<SessionInfo> {
        self.ensure_writable()?;
        session::shutdown().await?;
        self.start().await
    }

    /// Called when this process exits: stops the session only if we started it.
    pub async fn shutdown(&self) -> anyhow::Result<()> {
        if self.owns.swap(false, Ordering::SeqCst)
            && let Some(info) = session::attach().await?
            && info.started_by == self.owner
        {
            session::shutdown().await?;
        }
        Ok(())
    }
}

/// Launch command for Chromium-based browsers (Brave, Chromium, Chrome): a private
/// profile dir, native Wayland, and no first-run/default-browser prompts.
/// `--password-store=basic`: the hidden session's private D-Bus has no keyring, and
/// without this flag every http(s) page load stalls waiting for one.
/// `profile` and `url` are already shell-quoted.
fn chromium_family(
    bin: &str,
    profile: &str,
    url: &str,
    user_agent: Option<&str>,
    cdp_port: Option<u16>,
) -> String {
    let ua = user_agent.map(|u| format!(" --user-agent={}", sh_quote(u))).unwrap_or_default();
    let cdp = cdp_port
        .map(|p| format!(" --remote-debugging-port={p} --remote-debugging-address=127.0.0.1"))
        .unwrap_or_default();
    format!(
        "{} --user-data-dir={profile} --ozone-platform=wayland --no-first-run --no-default-browser-check --password-store=basic{cdp}{ua} {url}",
        sh_quote(bin)
    )
}

fn find_browser(names: &[&str]) -> Option<String> {
    let path = std::env::var("PATH").unwrap_or_default();
    names.iter().find_map(|n| {
        std::env::split_paths(&path)
            .map(|d| d.join(n))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    })
}

fn playwright_chromium() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let base = PathBuf::from(home).join(".cache/ms-playwright");
    let mut dirs: Vec<_> = std::fs::read_dir(base)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("chromium-")))
        .collect();
    dirs.sort();
    dirs.iter().rev().find_map(|d| {
        ["chrome-linux/chrome", "chrome-linux64/chrome"]
            .iter()
            .map(|s| d.join(s))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_family_sets_user_agent_when_given() {
        let c = chromium_family("/usr/bin/brave", "'/p'", "'http://x'", Some("Mozilla/5.0 bench/abc"), Some(9222));
        assert!(c.contains("--user-agent='Mozilla/5.0 bench/abc'"), "{c}");
        assert!(c.contains("--remote-debugging-port=9222"), "{c}");
        let c = chromium_family("/usr/bin/brave", "'/p'", "'http://x'", None, None);
        assert!(!c.contains("--user-agent"), "{c}");
        assert!(!c.contains("--remote-debugging-port"), "{c}");
    }
}
