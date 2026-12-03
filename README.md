# backdesk

A private, invisible desktop for AI agents — works with **any [MCP](https://modelcontextprotocol.io)-compatible client** (Claude Code, Antigravity, Cursor, Codex, Gemini CLI, and more) as well as directly from the command line.

backdesk runs a headless [Sway](https://swaywm.org) session in the background and gives your agent (over MCP) or you (over the CLI) a way to see it and drive it: screenshots, mouse, keyboard, launching apps, managing windows, and waiting for windows to appear. You keep working on your real desktop; nothing the agent does shows up there.

The goal is a better way for AI agents to operate a desktop: **faster and with fewer
mistakes** than the usual screenshot-click-screenshot loop. Every change is measured
with the [benchmark](bench/README.md) against a recorded
[baseline](bench/BASELINE.md). See the [roadmap](#roadmap).

Inspired by [hypruse](https://github.com/IlyasKhallouki/hypruse) by Ilyas
Khallouki (MIT), which does this for Hyprland.

## Install

**Option 1 — Pre-built Linux binary (no Rust required):**
Download the latest `backdesk-v*-linux-x86_64.tar.gz` from [GitHub Releases](https://github.com/razorwill-cmd/backdesk/releases), extract `backdesk` onto your `PATH` (e.g. `~/.local/bin/`), and install the runtime dependencies:

```sh
sudo apt install sway grim wl-clipboard foot python3-gi gir1.2-atspi-2.0
backdesk doctor
```

**Option 2 — Build from source:**
```sh
sudo apt install sway grim wl-clipboard foot python3-gi gir1.2-atspi-2.0
cargo install --path .
backdesk doctor                                 # checks everything, incl. a test desktop
```

### Connect to your AI agent (MCP)

Running `backdesk` with no arguments starts its stdio MCP server, so it works with any MCP client:

**Claude Code:**
```sh
claude mcp add -s user backdesk -- ~/.cargo/bin/backdesk
```

**Antigravity (`~/.gemini/config/mcp_config.json`), Cursor, or other JSON MCP clients:**
```json
{
  "mcpServers": {
    "backdesk": {
      "command": "/home/<you>/.cargo/bin/backdesk",
      "args": []
    }
  }
}
```

For the `browser` tool: Brave (the default; see [brave.com/linux](https://brave.com/linux)),
or `kind: firefox` / `kind: chromium` (Chromium, Google Chrome, or Playwright's
`npx playwright install chromium`).

For `backdesk watch`, the live view of the hidden desktop: `sudo apt install wayvnc
tigervnc-viewer` (see [Watching it live](#watching-it-live)).

## How isolation works

- The desktop is one `systemd-run --user --scope` unit running
  `dbus-run-session -- sway` with the headless backend. Stopping it stops every
  process started in it.
- Apps in it get an environment built from scratch: an allow-list of harmless
  variables plus the hidden desktop's own Wayland display, Sway socket, D-Bus bus
  and (if Sway runs Xwayland) its own X display. Your session's `DISPLAY`,
  `WAYLAND_DISPLAY`, D-Bus and desktop variables never leak in.
- Because it has its own D-Bus bus, single-instance apps can't hand off to copies on
  your screen, and notifications and portal dialogs don't reach your desktop.
- **Shared:** your home folder and files, so the agent works on your real code.
- **Not available inside:** the password keyring / secret service (saved logins).
- Browsers opened with the `browser` tool always get a fresh throwaway profile
  (in `~/.cache/backdesk/profiles`, deleted when the desktop stops).
- Mouse and keyboard input come from a virtual pointer and keyboard owned by a small helper
  (`backdesk input-agent`) that runs inside the hidden desktop. Text is typed with
  one keyboard layout covering the whole text, so browsers never drop characters.

## Using it

MCP agents use the tools: `desktop`, `screenshot`, `zoom`, `wait_for`, `wait_settle`, `page`,
`a11y`, `run_macro`, `recipe`, `pointer`, `keyboard`, `launch`, `browser`, `window`, `clipboard`, `desktop_control`.
Action tools take `then: "screenshot" | "settle_screenshot" | "diff" | "desktop"` to return
the result (or just the changed-region crop) in the same call.

The same things from a shell:

```sh
backdesk start                       # or let the first tool call start it
backdesk launch --wait 5 foot
backdesk desktop                     # windows, ids, geometry
backdesk screenshot --out shot.png
backdesk pointer click 400 300
backdesk keyboard type 'hello'
backdesk keyboard key ctrl+l
backdesk run -- npx playwright test --headed   # any command, inside the hidden desktop
eval "$(backdesk env)"               # or point your shell at it
backdesk journal                     # what was done
backdesk watch                       # watch it live, in a viewer on your screen
backdesk stop                        # emergency stop
```

GUI programs started from an ordinary shell would open on **your** screen. Always
go through `launch`, `browser` or `backdesk run`.

### Watching it live

You can view the hidden desktop at any time: what the agent does shows up as it happens.

```sh
sudo apt install wayvnc tigervnc-viewer   # once
backdesk watch                            # close the viewer (or Ctrl+C) to stop
```

`backdesk watch` starts a VNC server (wayvnc) inside the hidden desktop and opens
TigerVNC's viewer on your own screen. When the viewer closes, the server stops. With
nothing open, the hidden desktop is plain black (it has no wallpaper), and `backdesk watch`
says so.

- It is view only. `backdesk watch --control` lets your mouse and keyboard reach the
  hidden desktop too, which can get in the agent's way.
- The server listens on `127.0.0.1` only, with no password, so any program you run on
  this computer could connect while it runs. `--port` picks another port (default 5901).
  A VNC server already running on that port is used as it is, and left running.
- Run it from an ordinary terminal. From a shell pointed at the hidden desktop
  (`backdesk env`), the viewer would open inside it where nobody sees it, so it refuses.

## Secrets

An agent can type a password it is never told. Put it in
`~/.config/backdesk/secrets/<name>` (one line, `chmod 600`; backdesk refuses files
others can read) and the agent types it with `keyboard {secret: "<name>"}`
(CLI: `backdesk keyboard secret <name>`). The value never appears in prompts, tool
text or the journal — only the name does.

Limits: if a secret is typed into a field that shows its text (not a password field),
a later screenshot shows it; and an agent could still read the file through `launch` or
a shell. Treat it as keeping passwords out of transcripts, not as a vault.

## Safety

- `backdesk stop` is the emergency stop. It stops the hidden desktop, and it stays
  stopped (tools refuse with "stopped by user") until **you** run `backdesk start`;
  the agent's `desktop_control start` can't lift it. A crash, by contrast, is restarted
  on the next call, and the agent is told the desktop came back empty.
- `BACKDESK_READONLY=1`: only `desktop`, `screenshot`, `zoom`, `wait_for`, `wait_settle`, and `page` (without `eval`) exist.
- Every action is logged to `$XDG_RUNTIME_DIR/backdesk/journal.jsonl`
  (and to `BACKDESK_JOURNAL` if set). `backdesk journal` shows it.
- The clipboard tool is off unless `BACKDESK_CLIPBOARD=1`.

## Settings

| Variable | Default | Meaning |
|---|---|---|
| `BACKDESK_SIZE` | `1536x960` | Screen size of a newly started desktop |
| `BACKDESK_MAX_EDGE` | `1568` | Screenshots larger than this are scaled down (scale is reported) |
| `BACKDESK_READONLY` | off | Observe-only mode |
| `BACKDESK_CLIPBOARD` | off | Enable the clipboard tool |
| `BACKDESK_JOURNAL` | – | Extra persistent journal file |
| `BACKDESK_RUNTIME_DIR` | `$XDG_RUNTIME_DIR/backdesk` | Session directory |
| `BACKDESK_PROFILE_DIR` | `~/.cache/backdesk/profiles` | Throwaway browser profiles |
| `BACKDESK_SECRETS_DIR` | `~/.config/backdesk/secrets` | Where named secrets live |
| `BACKDESK_JOURNAL_SCREEN` | off | Journal records whether each pointer/keyboard action changed the screen (used by the benchmark) |
| `BACKDESK_BROWSER_UA` | – | Custom user agent for Chromium-based browsers (the benchmark tags its requests) |
| `BACKDESK_LOG` | – | Log filter for the MCP server (stderr), e.g. `debug` |

## Benchmark

`bench/` runs fresh Claude agents on everyday tasks in a real web app through
backdesk and scores time, tool calls, mistakes and success. See
[bench/README.md](bench/README.md); the current numbers are in
[bench/BASELINE.md](bench/BASELINE.md).

## Roadmap

Ordered by expected gain, each measured against the baseline:

1. ~~**Browser page reading**~~ *(shipped: `page` MCP tool / `backdesk page` over CDP)* — clickable elements with exact screen positions,
   page text/HTML, console errors, and running JavaScript (logged; off in read-only).
2. ~~**Settle detection**~~ *(shipped: `wait_settle` MCP tool / `backdesk wait-settle` / `then: "settle_screenshot"`)* — report when the screen stops changing
   instead of fixed waits.
3. ~~**Macros with stop conditions**~~ *(shipped: `run_macro` MCP tool / `backdesk macro`)* — several actions in one call, stopping early on a
   dialog, focus change, or no-op.
4. ~~**Changed-region crops**~~ *(shipped: `then: "diff"`)* — smaller cropped images of just what changed after each action.
5. **Recipes** — reuse action sequences that worked.
6. **Desktop-app element trees** through the accessibility service.

## Development

```sh
cargo test -- --test-threads=1    # integration tests start real headless Sway sessions
cargo clippy --all-targets -- -D warnings
python3 -m unittest bench.test_checks bench.test_metrics bench.test_tasks
```

## License

MIT
