//! The input agent: a virtual pointer and keyboard for the hidden desktop.
//!
//! The headless session has no input devices, so its seat has no pointer and apps
//! never receive mouse events from Sway's own `seat cursor` commands. The agent
//! (`backdesk input-agent`, started inside the session) creates one
//! wlr-virtual-pointer and one virtual keyboard and keeps them for the session's
//! lifetime — devices created per action would race with apps binding them.
//! Typing uploads one keymap covering the whole text before the first key (see
//! keys.rs). Other processes drive it through a line protocol on
//! `<session_dir>/input.sock`:
//!
//! ```text
//! move X Y            absolute, screen pixels
//! button CODE 1|0     linux input code (BTN_LEFT=272), pressed/released
//! scroll AXIS STEPS   AXIS 0=vertical 1=horizontal, STEPS signed notches
//! type BASE64         type the UTF-8 text literally
//! key MODS KEYSYM     tap KEYSYM with modifier mask MODS held
//! ```
//! Each command is answered with `ok` or `err <message>`.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsFd;
use std::time::Duration;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, bail};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use crate::session::SessionInfo;

pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// One wheel notch in wl_pointer axis units.
const NOTCH: f64 = 15.0;

/// VoidSymbol: a key that types nothing.
const DUMMY: u32 = 0x00ff_ffff;
/// Pause after a keymap change so apps apply it before the first key arrives.
const KEYMAP_SETTLE: Duration = Duration::from_millis(60);

pub fn socket_path(session_dir: &Path) -> PathBuf {
    session_dir.join("input.sock")
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for State {
    fn event(_: &mut Self, _: &ZwlrVirtualPointerManagerV1, _: <ZwlrVirtualPointerManagerV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ZwpVirtualKeyboardManagerV1, ()> for State {
    fn event(_: &mut Self, _: &ZwpVirtualKeyboardManagerV1, _: <ZwpVirtualKeyboardManagerV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ZwpVirtualKeyboardV1, ()> for State {
    fn event(_: &mut Self, _: &ZwpVirtualKeyboardV1, _: <ZwpVirtualKeyboardV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ZwlrVirtualPointerV1, ()> for State {
    fn event(_: &mut Self, _: &ZwlrVirtualPointerV1, _: <ZwlrVirtualPointerV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

struct Agent {
    queue: EventQueue<State>,
    ptr: ZwlrVirtualPointerV1,
    kbd: ZwpVirtualKeyboardV1,
    /// The loaded keymap as (keysym, evdev code); slot 0 is always DUMMY.
    keymap: Vec<(u32, u32)>,
    size: (u32, u32),
    t0: Instant,
}

impl Agent {
    fn connect(size: (u32, u32)) -> anyhow::Result<Agent> {
        let conn = Connection::connect_to_env().context("connecting to the hidden desktop's Wayland display")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=7, ()).context("no wl_seat")?;
        let mgr: ZwlrVirtualPointerManagerV1 =
            globals.bind(&qh, 1..=2, ()).context("compositor lacks wlr-virtual-pointer")?;
        let ptr = mgr.create_virtual_pointer(Some(&seat), &qh, ());
        let kmgr: ZwpVirtualKeyboardManagerV1 =
            globals.bind(&qh, 1..=1, ()).context("compositor lacks virtual-keyboard")?;
        let kbd = kmgr.create_virtual_keyboard(&seat, &qh, ());
        queue.roundtrip(&mut State)?;
        let mut agent = Agent { queue, ptr, kbd, keymap: Vec::new(), size, t0: Instant::now() };
        agent.load_keymap(&[0x20])?; // a keyboard needs a keymap before any key
        Ok(agent)
    }

    /// Uploads a keymap with exactly `syms` (plus the dummy key) unless it is
    /// already loaded. Errors if they don't fit in one keymap.
    fn load_keymap(&mut self, syms: &[u32]) -> anyhow::Result<()> {
        if self.keymap.get(1..).map(|k| k.iter().map(|(s, _)| *s).eq(syms.iter().copied())) == Some(true) {
            return Ok(());
        }
        // Slot 0 is a dummy key (VoidSymbol): Chromium-based apps drop the first key
        // event after a keymap change, so we feed them this one to drop.
        let mut all = vec![DUMMY];
        all.extend_from_slice(syms);
        let codes = crate::keys::assign_codes(&all).context("too many different keys for one keymap")?;
        let keys: Vec<(u32, u32)> = all.into_iter().zip(codes).collect();
        let mut text = crate::keys::keymap(&keys).into_bytes();
        text.push(0);
        let mut f = tempfile::tempfile()?;
        f.write_all(&text)?;
        f.flush()?;
        self.kbd.keymap(1 /* XKB_V1 */, f.as_fd(), text.len() as u32);
        self.queue.roundtrip(&mut State)?;
        std::thread::sleep(KEYMAP_SETTLE);
        self.keymap = keys;
        self.tap(DUMMY)?;
        Ok(())
    }

    /// Taps the key for `sym` (which must be in the loaded keymap).
    fn tap(&mut self, sym: u32) -> anyhow::Result<()> {
        let code = self.keymap.iter().find(|(s, _)| *s == sym).context("keysym not in keymap")?.1;
        let t = self.now();
        self.kbd.key(t, code, 1);
        self.kbd.key(t, code, 0);
        self.queue.roundtrip(&mut State)?;
        Ok(())
    }

    fn loaded(&self, sym: u32) -> bool {
        self.keymap.iter().skip(1).any(|(s, _)| *s == sym)
    }

    fn type_text(&mut self, text: &str) -> anyhow::Result<()> {
        let syms: Vec<u32> = text.chars().map(crate::keys::char_keysym).collect();
        let mut i = 0;
        while i < syms.len() {
            // The longest run from i whose distinct keys fit in one keymap.
            let mut set: Vec<u32> = Vec::new();
            let mut j = i;
            while j < syms.len() {
                if !set.contains(&syms[j]) {
                    let mut probe = vec![DUMMY];
                    probe.extend(&set);
                    probe.push(syms[j]);
                    if crate::keys::assign_codes(&probe).is_none() {
                        break;
                    }
                    set.push(syms[j]);
                }
                j += 1;
            }
            // Reuse the loaded keymap when it already covers the run.
            if !set.iter().all(|s| self.loaded(*s)) {
                self.load_keymap(&set)?;
            }
            self.kbd.modifiers(0, 0, 0, 0);
            for &s in &syms[i..j] {
                self.tap(s)?;
            }
            i = j;
        }
        Ok(())
    }

    fn key(&mut self, mods: u32, sym: u32) -> anyhow::Result<()> {
        if !self.loaded(sym) {
            self.load_keymap(&[sym])?;
        }
        self.kbd.modifiers(mods, 0, 0, 0);
        self.tap(sym)?;
        self.kbd.modifiers(0, 0, 0, 0);
        self.queue.roundtrip(&mut State)?;
        Ok(())
    }

    fn now(&self) -> u32 {
        self.t0.elapsed().as_millis() as u32
    }

    fn exec(&mut self, line: &str) -> anyhow::Result<()> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let t = self.now();
        match parts.as_slice() {
            ["move", x, y] => {
                let x: i64 = x.parse()?;
                let y: i64 = y.parse()?;
                let (w, h) = self.size;
                let x = x.clamp(0, w as i64 - 1) as u32;
                let y = y.clamp(0, h as i64 - 1) as u32;
                self.ptr.motion_absolute(t, x, y, w, h);
                self.ptr.frame();
            }
            ["button", code, state] => {
                let state = match *state {
                    "1" => wl_pointer::ButtonState::Pressed,
                    "0" => wl_pointer::ButtonState::Released,
                    s => bail!("bad button state {s:?}"),
                };
                self.ptr.button(t, code.parse()?, state);
                self.ptr.frame();
            }
            ["scroll", axis, steps] => {
                let axis = match *axis {
                    "0" => wl_pointer::Axis::VerticalScroll,
                    "1" => wl_pointer::Axis::HorizontalScroll,
                    a => bail!("bad axis {a:?}"),
                };
                let steps: i32 = steps.parse()?;
                for _ in 0..steps.unsigned_abs() {
                    let dir = steps.signum();
                    self.ptr.axis_source(wl_pointer::AxisSource::Wheel);
                    self.ptr.axis_discrete(self.now(), axis, NOTCH * dir as f64, dir);
                    self.ptr.frame();
                    self.queue.roundtrip(&mut State)?;
                }
            }
            ["type", b64] => {
                use base64::Engine;
                let bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
                self.type_text(std::str::from_utf8(&bytes)?)?;
            }
            ["type"] => {} // empty text
            ["key", mods, sym] => self.key(mods.parse()?, sym.parse()?)?,
            _ => bail!("unknown command {line:?}"),
        }
        self.queue.roundtrip(&mut State)?;
        Ok(())
    }
}

/// Runs the agent until the session ends (its Wayland connection or socket dies).
pub fn run_agent(sock: &Path, size: (u32, u32)) -> anyhow::Result<()> {
    let mut agent = Agent::connect(size)?;
    let _ = std::fs::remove_file(sock);
    let tmp = sock.with_extension("sock.tmp");
    let _ = std::fs::remove_file(&tmp);
    let listener = UnixListener::bind(&tmp)?;
    std::fs::rename(&tmp, sock)?; // appears only once it's ready
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let mut out = conn.try_clone()?;
        for line in BufReader::new(conn).lines() {
            let Ok(line) = line else { break };
            let reply = match agent.exec(&line) {
                Ok(()) => "ok".to_string(),
                Err(e) => format!("err {e:#}"),
            };
            if writeln!(out, "{reply}").is_err() {
                break;
            }
        }
    }
    Ok(())
}

/// Sends commands to the session's input agent, failing on the first error.
pub async fn send(info: &SessionInfo, cmds: &[String]) -> anyhow::Result<()> {
    let sock = socket_path(&crate::session::session_dir());
    let _ = info; // the agent belongs to the session described by `info`
    let stream = tokio::net::UnixStream::connect(&sock)
        .await
        .with_context(|| format!("input agent not reachable at {}", sock.display()))?;
    let (r, mut w) = stream.into_split();
    let mut lines = tokio::io::BufReader::new(r).lines();
    for c in cmds {
        w.write_all(format!("{c}\n").as_bytes()).await?;
        match lines.next_line().await? {
            Some(l) if l == "ok" => {}
            Some(l) => bail!("input agent: {}", l.trim_start_matches("err ")),
            None => bail!("input agent closed the connection"),
        }
    }
    Ok(())
}
