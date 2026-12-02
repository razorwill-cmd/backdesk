//! `backdesk watch`: a VNC server inside the hidden desktop (127.0.0.1 only) and a viewer on your own screen, view
//! only unless --control; the server stops when the viewer closes. The viewer here is a stand-in script: it records
//! how it was started and where it would show, and reads the server's greeting. Needs wayvnc; port 5999.

mod common;

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use common::{TestDir, bin, wait_until};

const PORT: &str = "5999";

fn has(program: &str) -> bool {
    Command::new("sh").args(["-c", &format!("command -v {program}")]).output().map(|o| o.status.success()).unwrap_or(false)
}

/// A directory holding a stand-in `vncviewer`, to put first on PATH.
fn fake_viewer(dir: &Path) -> PathBuf {
    let bin_dir = dir.join("fakebin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("vncviewer");
    std::fs::write(
        &script,
        format!(
            "#!/bin/bash\nprintf '%s\\n' \"$@\" > '{out}/args'\nprintf '%s' \"$WAYLAND_DISPLAY\" > '{out}/wayland'\n\
             exec 3<>/dev/tcp/127.0.0.1/{PORT} && head -c 12 <&3 > '{out}/banner'\n",
            out = dir.display()
        ),
    )
    .unwrap();
    Command::new("chmod").arg("+x").arg(&script).status().unwrap();
    bin_dir
}

fn watch(dir: &Path, args: &[&str], wayland: Option<&str>) -> std::process::Output {
    let path = format!("{}:{}", fake_viewer(dir).display(), std::env::var("PATH").unwrap());
    let mut cmd = Command::new(bin());
    cmd.arg("watch").args(["--port", PORT]).args(args).env("BACKDESK_RUNTIME_DIR", dir).env("BACKDESK_SIZE", "800x600").env("PATH", path);
    if let Some(w) = wayland {
        cmd.env("WAYLAND_DISPLAY", w);
    }
    cmd.output().unwrap()
}

fn hidden_display(dir: &Path) -> String {
    let s: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("session.json")).unwrap()).unwrap();
    s["env"]["wayland_display"].as_str().unwrap().to_string()
}

fn listening() -> bool {
    TcpStream::connect_timeout(&format!("127.0.0.1:{PORT}").parse().unwrap(), Duration::from_millis(300)).is_ok()
}

#[test]
fn watch_opens_a_view_only_viewer_and_stops_the_server_after() {
    if !has("wayvnc") {
        eprintln!("skipped: wayvnc is not installed");
        return;
    }
    let t = TestDir::new();
    let out = watch(t.path(), &[], None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let args = std::fs::read_to_string(t.path().join("args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args.contains(&"-ViewOnly"), "{args:?}");
    assert!(args.contains(&"-RemoteResize=0"), "{args:?}");
    assert_eq!(args.last(), Some(&"127.0.0.1:5999"), "{args:?}");
    let banner = std::fs::read_to_string(t.path().join("banner")).unwrap_or_default();
    assert!(banner.starts_with("RFB "), "the viewer got no VNC greeting: {banner:?}");
    // The viewer opens on your screen, not inside the hidden desktop.
    let shown = std::fs::read_to_string(t.path().join("wayland")).unwrap();
    assert_ne!(shown, hidden_display(t.path()));
    assert!(wait_until(Duration::from_secs(3), || !listening()), "the VNC server still runs after the viewer closed");
    // Nothing was open, so the view is black: it says so.
    assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing is open"), "{}", String::from_utf8_lossy(&out.stderr));
    Command::new(bin()).arg("stop").env("BACKDESK_RUNTIME_DIR", t.path()).output().unwrap();
}

#[test]
fn watch_with_control_lets_input_through() {
    if !has("wayvnc") {
        eprintln!("skipped: wayvnc is not installed");
        return;
    }
    let t = TestDir::new();
    let opened = Command::new(bin()).args(["launch", "--wait", "5", "foot"]).env("BACKDESK_RUNTIME_DIR", t.path()).env("BACKDESK_SIZE", "800x600").output().unwrap();
    assert!(opened.status.success(), "{}", String::from_utf8_lossy(&opened.stderr));
    let out = watch(t.path(), &["--control"], None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let args = std::fs::read_to_string(t.path().join("args")).unwrap();
    assert!(!args.lines().any(|a| a == "-ViewOnly"), "{args}");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("Nothing is open"), "a window is open, yet it says nothing is");
    Command::new(bin()).arg("stop").env("BACKDESK_RUNTIME_DIR", t.path()).output().unwrap();
}

#[test]
fn watch_refuses_from_a_shell_pointed_at_the_hidden_desktop() {
    if !has("wayvnc") {
        eprintln!("skipped: wayvnc is not installed");
        return;
    }
    let t = TestDir::new();
    let started = Command::new(bin()).arg("start").env("BACKDESK_RUNTIME_DIR", t.path()).env("BACKDESK_SIZE", "800x600").output().unwrap();
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
    // After `eval "$(backdesk env)"` the viewer would open inside the hidden desktop, where nobody sees it.
    let hidden = hidden_display(t.path());
    let out = watch(t.path(), &[], Some(&hidden));
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("ordinary terminal"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!t.path().join("args").exists(), "a viewer was started");
    assert!(!listening());
    Command::new(bin()).arg("stop").env("BACKDESK_RUNTIME_DIR", t.path()).output().unwrap();
}
