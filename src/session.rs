//! The hidden desktop's lifecycle: one shared session per session dir.
//!
//! A session is a `systemd-run --user --scope` unit running
//! `dbus-run-session -- sway` headless. `session.json` in the session dir describes
//! it, and any backdesk process can attach to it.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

use crate::env::{SessionEnv, build_child_env};
use crate::ipc::{GET_VERSION, Ipc, RUN_COMMAND};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub unit: String,
    pub env: SessionEnv,
    pub pid: u32,
    pub size: (u32, u32),
    pub started_by: String,
    /// The scope's cgroup path under /sys/fs/cgroup.
    pub cgroup: String,
}

const START_TIMEOUT: Duration = Duration::from_secs(10);

pub fn session_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("BACKDESK_RUNTIME_DIR") {
        return PathBuf::from(d);
    }
    runtime_dir().join("backdesk")
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", current_uid())))
}

fn current_uid() -> u32 {
    // /proc/self is owned by our uid; avoids a libc dependency.
    use std::os::unix::fs::MetadataExt;
    fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0)
}

fn info_path() -> PathBuf {
    session_dir().join("session.json")
}

fn halt_path() -> PathBuf {
    session_dir().join("halted")
}

/// True after the user's emergency stop, until an explicit start.
pub fn halted() -> bool {
    halt_path().exists()
}

fn read_info() -> Option<SessionInfo> {
    let s = fs::read_to_string(info_path()).ok()?;
    serde_json::from_str(&s).ok()
}

fn write_info(info: &SessionInfo) -> anyhow::Result<()> {
    let tmp = session_dir().join("session.json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(info)?)?;
    fs::rename(&tmp, info_path())?;
    Ok(())
}

async fn systemctl(args: &[&str]) -> anyhow::Result<std::process::Output> {
    Ok(tokio::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .await?)
}

async fn unit_active(unit: &str) -> bool {
    systemctl(&["is-active", "--quiet", unit])
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

async fn ipc_alive(sock: &Path) -> bool {
    let fut = async {
        let mut ipc = Ipc::connect(sock).await?;
        ipc.request::<serde_json::Value>(GET_VERSION, "").await
    };
    matches!(tokio::time::timeout(Duration::from_secs(2), fut).await, Ok(Ok(_)))
}

/// Whether a session record exists (live or dead).
pub fn has_record() -> bool {
    info_path().exists()
}

/// The live session, if any. A dead one (its unit no longer active) is cleaned up
/// and yields None. A session whose unit is active but whose Sway doesn't answer is
/// an error, not "dead": it may just be slow, and stopping it would kill the
/// user's running apps.
pub async fn attach() -> anyhow::Result<Option<SessionInfo>> {
    let Some(info) = read_info() else {
        return Ok(None);
    };
    if check(&info).await? {
        return Ok(Some(info));
    }
    // Dead: clean up under the lock, and only if the record still names this unit.
    let _lock = lock().await?;
    if read_info().is_some_and(|cur| cur.unit == info.unit) && !unit_active(&info.unit).await {
        cleanup_dead(&info).await;
    }
    Ok(None)
}

/// attach() for callers already holding the lock.
async fn attach_locked() -> anyhow::Result<Option<SessionInfo>> {
    let Some(info) = read_info() else {
        return Ok(None);
    };
    if check(&info).await? {
        return Ok(Some(info));
    }
    cleanup_dead(&info).await;
    Ok(None)
}

/// Ok(true) live, Ok(false) dead, Err if running but unresponsive.
async fn check(info: &SessionInfo) -> anyhow::Result<bool> {
    if !unit_active(&info.unit).await {
        return Ok(false);
    }
    if ipc_alive(&info.env.swaysock).await {
        return Ok(true);
    }
    // Unit active: give a busy Sway a second chance before giving up.
    tokio::time::sleep(Duration::from_millis(500)).await;
    if ipc_alive(&info.env.swaysock).await {
        return Ok(true);
    }
    if !unit_active(&info.unit).await {
        return Ok(false);
    }
    bail!("the hidden desktop is running but not responding; try again in a moment (or `backdesk stop`)")
}

async fn cleanup_dead(info: &SessionInfo) {
    let _ = systemctl(&["stop", &info.unit]).await;
    let _ = fs::remove_file(info_path());
    clear_profiles();
}

/// Where throwaway browser profiles go: on disk, not in the XDG_RUNTIME_DIR tmpfs
/// (browser caches would fill it and break the user's real session).
pub fn profile_root() -> PathBuf {
    if let Some(p) = std::env::var_os("BACKDESK_PROFILE_DIR") {
        return PathBuf::from(p);
    }
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    cache.join("backdesk").join("profiles")
}

/// Removes all browser profiles (they belong to the session that is ending).
fn clear_profiles() {
    let _ = fs::remove_dir_all(profile_root());
}

/// Exclusive lock on the session dir, held while starting or stopping.
async fn lock() -> anyhow::Result<File> {
    fs::create_dir_all(session_dir())?;
    let f = File::create(session_dir().join("lock"))?;
    tokio::task::spawn_blocking(move || {
        f.lock()?;
        Ok::<_, std::io::Error>(f)
    })
    .await?
    .context("locking session dir")
}

/// Attach to the live session, or start one. Clears the emergency-stop marker.
pub async fn start(size: (u32, u32), started_by: &str) -> anyhow::Result<SessionInfo> {
    let _lock = lock().await?;
    let _ = fs::remove_file(halt_path());
    if let Some(info) = attach_locked().await? {
        return Ok(info);
    }
    launch(size, started_by).await
}

async fn launch(size: (u32, u32), started_by: &str) -> anyhow::Result<SessionInfo> {
    let dir = session_dir();
    let conf = dir.join("sway.conf");
    let sock = dir.join("sway.sock");
    let log = dir.join("sway.log");
    let bus = dir.join("bus");
    let _ = fs::remove_file(&sock);
    let _ = fs::remove_file(&bus);
    clear_profiles(); // stale ones from a session that died
    fs::write(&conf, sway_config(size))?;

    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.subsec_nanos();
    let unit = format!("backdesk-{:08x}.scope", nanos ^ std::process::id().rotate_left(16));

    let parent: HashMap<String, String> = std::env::vars().collect();
    let base = crate::env::allowlisted(&parent);
    let mut cmd = std::process::Command::new("systemd-run");
    cmd.args(["--user", "--scope", "--quiet", "--collect"])
        .arg(format!("--unit={unit}"))
        .arg("--")
        .arg("env")
        .arg("-i");
    for (k, v) in &base {
        cmd.arg(format!("{k}={v}"));
    }
    cmd.arg("WLR_BACKENDS=headless")
        .arg("WLR_LIBINPUT_NO_DEVICES=1")
        .arg(format!("SWAYSOCK={}", sock.display()))
        .args(["dbus-run-session", "--", "sway", "-c"])
        .arg(&conf)
        .stdin(Stdio::null())
        .stdout(File::create(&log)?)
        .stderr(File::create(&log)?.try_clone()?)
        // Own process group: a Ctrl-C in the caller's terminal must not reach it.
        .process_group(0);
    let mut child = cmd.spawn().context("running systemd-run")?;
    // Reap it whenever it exits so it never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    let fail = |why: &str| {
        let tail: String = fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .rev()
            .take(20)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        anyhow::anyhow!("hidden desktop failed to start ({why}). sway.log:\n{tail}")
    };

    let deadline = Instant::now() + START_TIMEOUT;
    while !ipc_alive(&sock).await {
        if Instant::now() > deadline {
            let _ = systemctl(&["stop", &unit]).await;
            return Err(fail("sway IPC never came up"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Sway hands its children WAYLAND_DISPLAY, the private bus address and (if it
    // runs Xwayland) its own DISPLAY. printf always writes three lines.
    let tmp = dir.join("bus.tmp");
    let probe = format!(
        "exec printf '%s\\n' \"$WAYLAND_DISPLAY\" \"$DBUS_SESSION_BUS_ADDRESS\" \"$DISPLAY\" > '{}' && mv '{}' '{}'",
        tmp.display(),
        tmp.display(),
        bus.display()
    );
    let mut ipc = Ipc::connect(&sock).await?;
    ipc.request::<serde_json::Value>(RUN_COMMAND, &probe).await?;
    let lines = loop {
        if let Ok(s) = fs::read_to_string(&bus) {
            let l: Vec<String> = s.lines().map(str::to_string).collect();
            if l.len() >= 3 {
                break l;
            }
        }
        if Instant::now() > deadline {
            let _ = systemctl(&["stop", &unit]).await;
            return Err(fail("could not read the session's display and bus"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    let cgroup = String::from_utf8(systemctl(&["show", "-p", "ControlGroup", "--value", &unit]).await?.stdout)?
        .trim()
        .to_string();
    let pid = find_sway_pid(&cgroup).context("finding sway's pid")?;

    let info = SessionInfo {
        unit,
        env: SessionEnv {
            wayland_display: lines[0].clone(),
            swaysock: sock,
            dbus_address: lines[1].clone(),
            x_display: Some(lines[2].clone()).filter(|d| !d.is_empty()),
        },
        pid,
        size,
        started_by: started_by.to_string(),
        cgroup,
    };
    if let Err(e) = start_pointer_agent(&info).await {
        let _ = systemctl(&["stop", &info.unit]).await;
        return Err(e.context("starting the pointer agent"));
    }
    write_info(&info)?;
    Ok(info)
}

/// The backdesk binary, for helpers started inside the session. Tests (whose
/// executable isn't backdesk) set BACKDESK_BIN.
fn backdesk_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("BACKDESK_BIN") {
        return PathBuf::from(p);
    }
    match std::env::current_exe() {
        Ok(p) if p.file_name().is_some_and(|n| n == "backdesk") => p,
        _ => PathBuf::from("backdesk"),
    }
}

/// Starts `backdesk pointer-agent` inside the session and waits for its socket.
async fn start_pointer_agent(info: &SessionInfo) -> anyhow::Result<()> {
    let dir = session_dir();
    let sock = crate::pointer::socket_path(&dir);
    let _ = fs::remove_file(&sock);
    let args = vec![
        "pointer-agent".to_string(),
        "--size".to_string(),
        format!("{}x{}", info.size.0, info.size.1),
        "--socket".to_string(),
        sock.to_string_lossy().into_owned(),
    ];
    let bin = backdesk_bin();
    let mut child = child_command(info, &bin.to_string_lossy(), &args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(dir.join("pointer.log"))?)
        .process_group(0)
        .spawn()
        .with_context(|| format!("running {}", bin.display()))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        if let Ok(Some(st)) = child.try_wait() {
            let log = fs::read_to_string(dir.join("pointer.log")).unwrap_or_default();
            bail!("pointer agent exited ({st}): {}", log.trim());
        }
        if Instant::now() > deadline {
            bail!("pointer agent did not start");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // It lives in the session's scope and dies with it; reap it in the background.
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

fn find_sway_pid(cgroup: &str) -> anyhow::Result<u32> {
    let procs = fs::read_to_string(format!("/sys/fs/cgroup{cgroup}/cgroup.procs"))?;
    for pid in procs.lines() {
        if fs::read_to_string(format!("/proc/{pid}/comm")).map(|c| c.trim() == "sway").unwrap_or(false) {
            return Ok(pid.parse()?);
        }
    }
    bail!("no sway process in {cgroup}")
}

fn sway_config(size: (u32, u32)) -> String {
    format!(
        "# Generated by backdesk. Hidden headless desktop.\n\
         output HEADLESS-1 mode {}x{} position 0 0\n\
         default_border normal\n\
         focus_follows_mouse no\n\
         seat * hide_cursor 0\n",
        size.0, size.1
    )
}

/// Stops the session (if any) and sets the emergency-stop marker.
/// Returns whether a session was running.
pub async fn stop() -> anyhow::Result<bool> {
    let _lock = lock().await?;
    let mut f = File::create(halt_path())?;
    f.write_all(b"stopped by user\n")?;
    stop_unlocked().await
}

/// Stops the session without setting the emergency-stop marker.
pub async fn shutdown() -> anyhow::Result<bool> {
    let _lock = lock().await?;
    stop_unlocked().await
}

async fn stop_unlocked() -> anyhow::Result<bool> {
    let Some(info) = read_info() else {
        return Ok(false);
    };
    let was_running = unit_active(&info.unit).await;
    let _ = systemctl(&["stop", &info.unit]).await;
    let _ = fs::remove_file(info_path());
    clear_profiles();
    Ok(was_running)
}

/// A command that runs inside the hidden session: its environment only, and placed
/// in the session's cgroup so stopping the session stops it too.
pub fn child_command(info: &SessionInfo, program: &str, args: &[String]) -> tokio::process::Command {
    let parent: HashMap<String, String> = std::env::vars().collect();
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).env_clear().envs(build_child_env(&parent, &info.env));
    if let Ok(procs) = fs::OpenOptions::new()
        .write(true)
        .open(format!("/sys/fs/cgroup{}/cgroup.procs", info.cgroup))
    {
        // SAFETY: only a write(2) of a static buffer to an already-open fd runs
        // between fork and exec; no allocation.
        unsafe {
            cmd.pre_exec(move || {
                let _ = (&procs).write_all(b"0");
                Ok(())
            });
        }
    }
    cmd
}
