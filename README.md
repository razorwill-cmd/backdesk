# backdesk

A private, invisible desktop for Claude. backdesk runs a headless
[Sway](https://swaywm.org) session in the background and gives Claude (over
[MCP](https://modelcontextprotocol.io)) or you (over the command line) a way to
see it and drive it: screenshots, mouse, keyboard, launching apps, managing
windows, and waiting for windows to appear. You keep working on your real desktop; nothing
Claude does shows up there.

Inspired by [hypruse](https://github.com/IlyasKhallouki/hypruse) by Ilyas
Khallouki (MIT), which does this for Hyprland.

## Install

```sh
sudo apt install sway grim wl-clipboard foot   # runtime dependencies
cargo install --path .
backdesk doctor                                        # checks everything, incl. a test desktop
claude mcp add -s user backdesk -- ~/.cargo/bin/backdesk
```

For the `browser` tool: Brave (the default; see [brave.com/linux](https://brave.com/linux)),
or `kind: firefox` / `kind: chromium` (Chromium, Google Chrome, or Playwright's
`npx playwright install chromium`).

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
- **Shared:** your home folder and files, so Claude works on your real code.
- **Not available inside:** the password keyring / secret service (saved logins).
- Browsers opened with the `browser` tool always get a fresh throwaway profile
  (in `~/.cache/backdesk/profiles`, deleted when the desktop stops).
- Mouse and keyboard input come from a virtual pointer and keyboard owned by a small helper
  (`backdesk input-agent`) that runs inside the hidden desktop. Text is typed with
  one keyboard layout covering the whole text, so browsers never drop characters.

## Using it

Claude uses the MCP tools: `desktop`, `screenshot`, `zoom`, `wait_for`, `pointer`,
`keyboard`, `launch`, `browser`, `window`, `clipboard`, `desktop_control`. Action
tools take `then: "screenshot"` to return the result in the same call.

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
backdesk stop                        # emergency stop
```

GUI programs started from an ordinary shell would open on **your** screen. Always
go through `launch`, `browser` or `backdesk run`.

## Secrets

Claude can type a password without ever seeing it. Put it in
`~/.config/backdesk/secrets/<name>` (one line, `chmod 600`) and Claude types it with
`keyboard {secret: "<name>"}` (CLI: `backdesk keyboard secret <name>`). Only the name
appears in tool results and the journal.

## Safety

- `backdesk stop` is the emergency stop. It stops the hidden desktop, and it stays
  stopped (tools refuse with "stopped by user") until **you** run `backdesk start`;
  Claude's `desktop_control start` can't lift it. A crash, by contrast, is restarted
  on the next call, and Claude is told the desktop came back empty.
- `BACKDESK_READONLY=1`: only `desktop`, `screenshot`, `zoom` and `wait_for` exist.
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
| `BACKDESK_LOG` | – | Log filter for the MCP server (stderr), e.g. `debug` |

## Development

```sh
cargo test -- --test-threads=1    # integration tests start real headless Sway sessions
cargo clippy --all-targets -- -D warnings
```

## License

MIT
