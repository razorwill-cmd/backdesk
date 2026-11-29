# backdesk — design

Date: 2026-11-29
Status: awaiting approval

## Intent

Give Claude its own private desktop that runs invisibly in the background, so it can
debug software the way a human tester would: launch an app, look at the screen, click,
type, scroll, read what happened, and repeat. The user keeps working on their real
COSMIC desktop the whole time, undisturbed.

It is a Rust rewrite of the ideas in [hypruse](https://github.com/IlyasKhallouki/hypruse)
(MIT), which does this for Hyprland. Hyprland cannot run here (it refuses to nest
under COSMIC, Weston, Sway or cage), so backdesk drives a headless Sway instead.

Machine: Pop!_OS 26.04 (Debian/Ubuntu family), COSMIC desktop, Rust 1.100.

## Goals

- An MCP server (stdio) that Claude Code launches, written in Rust, single binary.
- It owns a hidden desktop: a headless Sway session it can start, stop and reset.
- Tools for seeing (screenshot, zoom, window list) and acting (pointer, keyboard,
  launch apps, window management, wait for events), close to hypruse's tool set.
- Strict isolation: nothing it does reaches the user's real desktop.
- Usable for debugging GUI apps and web apps (e.g. `~/learning-with-ai-src`).

## Non-goals (for now)

- Controlling the user's real COSMIC desktop.
- A live video view for the user. They can ask Claude for a screenshot; a VNC
  viewer (wayvnc) can be added later.
- Accessibility-tree tools (hypruse's `ui`, `marks`, `click_ui`). Planned as phase 2
  via the `atspi` crate; v1 is screenshot + coordinates.
- Supporting desktops other than this machine's setup.

## Anti-goals (failure even if it "works")

- Any keystroke, click, focus change or window appearing on the user's COSMIC screen.
- An app launched in the hidden desktop attaching to an app the user already has open
  (e.g. Firefox reusing the user's running instance and profile).
- Leftover processes or sockets after the server exits.

## Constraints

- Sway 1.11, grim 1.4, wtype 0.4, wlrctl 0.2.2, foot, from apt (installed).
- Verified on this machine: headless Sway starts (`WLR_BACKENDS=headless`,
  `WLR_LIBINPUT_NO_DEVICES=1`, `WAYLAND_DISPLAY` unset); `swaymsg exec foot` opens a
  window in it; `grim` captures it (1600x1000 PNG); `wtype` types into it;
  `swaymsg -t get_tree` lists windows with geometry.
- Known bug found in the probe: wtype sometimes drops the first key of an invocation
  (~25% of invocations in a 30-run test). Measured during planning: `wtype -s 30` or
  more (sleep before typing) gave 30/30 clean; backdesk uses `-s 60`.
- Verified during planning: `systemd-run --user --scope` + `dbus-run-session -- sway`
  runs bus and Sway in one unit; `systemctl --user stop <unit>` removes everything
  including the Wayland socket. `swaymsg 'seat - cursor set X Y'` and
  `cursor press/release button1..7` work headless (button4/5 = scroll).
- Claude Code runs inside COSMIC with `WAYLAND_DISPLAY=wayland-1`. Every child process
  backdesk spawns must get the hidden desktop's `WAYLAND_DISPLAY` and `SWAYSOCK`
  explicitly, and must never inherit the real ones.

## Approaches considered

1. **Rust MCP server driving headless Sway** — chosen by the user. Sway's IPC is a
   complete control interface (the hyprctl equivalent); grim/wtype work against it;
   closest to hypruse's design. Cost: depends on apt packages.
2. Rust MCP server with its own compositor built on Smithay. Self-contained, total
   control, but several times the work and window management to write ourselves.
3. Xvfb (invisible X11 screen) + xdotool. Simplest and most mature, but X11-only;
   COSMIC's own apps are Wayland-only.

## Design

### Session lifecycle

- *(builder's call)* The hidden desktop is shared, not tied to one process. Whoever
  starts it (the MCP server on first use, or `backdesk start` from the CLI) writes a
  session record (`session.json`: Wayland socket, SWAYSOCK, pid, owner) in its runtime
  dir. Every other process — CLI verbs, a second MCP server — attaches to the live
  session it finds there instead of starting its own. A lock file prevents two from
  starting at once.
- The MCP server stops the desktop on exit only if it started it. A desktop started by
  `backdesk start` lives until `backdesk stop` / `desktop_stop`. Read-only mode
  therefore makes sense: it observes a desktop someone else is driving.
- The session lives in `$XDG_RUNTIME_DIR/backdesk/` holding
  the generated Sway config, the IPC socket (`SWAYSOCK` set explicitly), and logs.
- The Wayland socket Sway picks (`wayland-N`) is discovered by diffing the runtime dir
  before/after launch, as in the probe.
- Generated Sway config: one output `HEADLESS-1` at a configurable size (default
  1536x960, so screenshots are under the 1568 px edge and never scaled: screenshot
  pixels = click coordinates; corrected during planning from 1600x1000), title bars
  on, no bar, no idle/lock, 10 workspaces.
- On shutdown: `swaymsg exit`, then kill the process group if it lingers, then remove
  the runtime dir. Stale dirs from crashed runs are cleaned on startup.

### Isolation (user decision: separate bus)

The hidden desktop is its own session as far as apps can tell, except for files:

- **Own D-Bus session bus**, started per desktop (`dbus-daemon --session` with its
  address in `session.json`). Every process in the hidden desktop gets that
  `DBUS_SESSION_BUS_ADDRESS`, so single-instance apps can't hand off to copies on the
  user's screen, and notifications/portals never reach COSMIC's daemons.
- **Own X11**: `DISPLAY` is never inherited; only Sway's own Xwayland (if any) is used.
- **Environment built from scratch** for children: an allow-list (HOME, USER, PATH,
  LANG, XDG_RUNTIME_DIR, …) plus the hidden session's WAYLAND_DISPLAY, SWAYSOCK,
  DBUS_SESSION_BUS_ADDRESS, XDG_SESSION_TYPE=wayland, XDG_CURRENT_DESKTOP=sway. No other
  inherited variables (in particular not COSMIC's).
- **Shared**: the home folder and project files, so Claude debugs the real code.
- **Accepted breakage** (user agreed): the password keyring / secret service isn't
  reachable from inside, so saved logins don't work there. Notifications are dropped
  and file pickers use the app's built-in dialog unless a portal is added later.
- **Cleanup**: Sway, the bus and everything launched run in one
  `systemd-run --user --scope` unit per desktop, so stopping the desktop stops every
  process in it, including ones that forked away.
- Phase 2 (accessibility) will need an AT-SPI bus inside this private session.

### Tools (MCP)

Observe (allowed in read-only mode):
- `desktop` — output size, workspaces, windows (id, app_id, title, pid, rect,
  focused, floating), cursor position.
- `screenshot` — whole screen, one window (by id), or a region; optional scale; returns
  an MCP image (PNG). Scaled so the long edge is <= 1568 px.
- `zoom` — crop around a point at full resolution, for reading small text.
- `wait_for` — block until a Sway event matches (window opened/closed/title changed,
  focus changed) or a timeout.

Act:
- `pointer` — move to absolute X Y, click (button, double), drag, scroll. Done with
  Sway's own `seat - cursor set/press/release` commands (absolute coordinates, no
  extra tool); wlrctl only for scroll if Sway can't.
- `keyboard` — type text, press key combos (e.g. `ctrl+l`). Via wtype with the
  first-character workaround.
- `launch` — run a command on a given workspace, optionally wait for its window.
- `window` — focus, move to workspace, close, fullscreen, toggle floating.
- `clipboard` — read/write via wl-clipboard against the hidden display (off unless
  enabled).
- `desktop_start` / `desktop_stop` / `desktop_reset`.

Running commands Claude starts from its shell *(builder's call)*: Claude's Bash tool
inherits the real COSMIC display, so `npm run dev` + a headed browser, or
`npx playwright test --headed`, would open on the user's screen. backdesk provides
`backdesk run -- <cmd>` (run a command inside the hidden session's environment) and
`backdesk env` (print it, for `eval`). The MCP server's instructions tell Claude to
start any GUI program via `launch` or `backdesk run`, never bare. An integration test
checks a headed Playwright run lands on the hidden desktop.

Any acting tool can optionally return a screenshot of the result (`then: screenshot`),
like hypruse's `--then`, to save round trips.

### Safety

- `BACKDESK_READONLY=1` exposes only observe tools.
- Journal: every action appended as JSON lines to the session dir (and optionally a
  persistent file) so the user can see what Claude did.
- Emergency stop: `backdesk stop` stops the desktop and leaves a "halted" marker; servers refuse to act (and don't auto-restart) until an explicit start. A crash, by contrast, auto-restarts.
- Browser isolation: a `launch` helper for Firefox/Chromium always passes a fresh
  temporary profile and `--new-instance`/`--user-data-dir` so it can't attach to the
  user's browser.

### Shape of the code

- Crate `backdesk`, binary `backdesk`: no args = MCP stdio server; subcommands
  `doctor`, `stop`, and the tools as shell verbs for manual testing.
- Libraries: `rmcp` (official Rust MCP SDK), `tokio`, `swayipc-async`, `image`,
  `serde`/`serde_json`, `clap`, `anyhow`/`thiserror`, `tracing`.
- Modules: `session` (start/stop Sway, env), `sway` (IPC wrapper), `capture` (grim +
  scaling), `input` (pointer/keyboard), `tools` (MCP surface), `journal`, `cli`.
- Registered with Claude Code at user scope:
  `claude mcp add -s user backdesk -- ~/.cargo/bin/backdesk`.

### Testing

- Unit tests for pure parts (tree parsing, scaling maths, key-combo parsing).
- Integration tests that start a real headless Sway, open `foot`, type text and check
  it via screenshot/title — including a test that the first character isn't dropped.
- An isolation test: after a run, nothing new appeared on `wayland-1`.

## Left to the builder

- Exact MCP tool argument names and shapes.
- Whether scrolling goes through Sway or wlrctl.
- How to implement the wtype first-character workaround.
- Which browser to use for web debugging. Firefox isn't installed; Playwright's
  bundled browsers are an option since the web app already uses Playwright.
