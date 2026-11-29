//! A virtual pointer for the hidden desktop.
//!
//! The headless session has no input devices, so its seat has no pointer and apps
//! never receive mouse events from Sway's own `seat cursor` commands. The pointer
//! agent (`backdesk pointer-agent`, started inside the session) creates one
//! wlr-virtual-pointer device and keeps it for the session's lifetime — a device
//! created per click would race with apps binding their wl_pointer. Other processes
//! drive it through a line protocol on `<session_dir>/pointer.sock`:
//!
//! ```text
//! move X Y            absolute, screen pixels
//! button CODE 1|0     linux input code (BTN_LEFT=272), pressed/released
//! scroll AXIS STEPS   AXIS 0=vertical 1=horizontal, STEPS signed notches
//! ```
//! Each command is answered with `ok` or `err <message>`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, bail};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use crate::session::SessionInfo;

pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// One wheel notch in wl_pointer axis units.
const NOTCH: f64 = 15.0;

pub fn socket_path(session_dir: &Path) -> PathBuf {
    session_dir.join("pointer.sock")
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
impl Dispatch<ZwlrVirtualPointerV1, ()> for State {
    fn event(_: &mut Self, _: &ZwlrVirtualPointerV1, _: <ZwlrVirtualPointerV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

struct Agent {
    queue: EventQueue<State>,
    ptr: ZwlrVirtualPointerV1,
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
        queue.roundtrip(&mut State)?;
        Ok(Agent { queue, ptr, size, t0: Instant::now() })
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

/// Sends commands to the session's pointer agent, failing on the first error.
pub async fn send(info: &SessionInfo, cmds: &[String]) -> anyhow::Result<()> {
    let sock = socket_path(&crate::session::session_dir());
    let _ = info; // the agent belongs to the session described by `info`
    let stream = tokio::net::UnixStream::connect(&sock)
        .await
        .with_context(|| format!("pointer agent not reachable at {}", sock.display()))?;
    let (r, mut w) = stream.into_split();
    let mut lines = tokio::io::BufReader::new(r).lines();
    for c in cmds {
        w.write_all(format!("{c}\n").as_bytes()).await?;
        match lines.next_line().await? {
            Some(l) if l == "ok" => {}
            Some(l) => bail!("pointer agent: {}", l.trim_start_matches("err ")),
            None => bail!("pointer agent closed the connection"),
        }
    }
    Ok(())
}
