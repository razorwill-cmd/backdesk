mod common;

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use common::{TestDir, bin, wait_until};

fn bd(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(bin())
        .args(args)
        .env("BACKDESK_RUNTIME_DIR", dir)
        .env("BACKDESK_SIZE", "800x600")
        .output()
        .unwrap()
}

fn desktop_json(dir: &Path) -> Value {
    let out = bd(dir, &["desktop", "--json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn session(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("session.json")).unwrap()).unwrap()
}

fn environ(pid: i64) -> Vec<(String, String)> {
    std::fs::read(format!("/proc/{pid}/environ"))
        .unwrap()
        .split(|b| *b == 0)
        .filter_map(|kv| String::from_utf8_lossy(kv).split_once('=').map(|(k, v)| (k.into(), v.into())))
        .collect()
}

fn assert_isolated(pid: i64, s: &Value) {
    let env = environ(pid);
    let get = |k: &str| env.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    assert_eq!(get("WAYLAND_DISPLAY").as_deref(), s["env"]["wayland_display"].as_str());
    assert_eq!(get("DBUS_SESSION_BUS_ADDRESS").as_deref(), s["env"]["dbus_address"].as_str());
    // Only the hidden session's own Xwayland, never the user's X display.
    assert_eq!(get("DISPLAY").as_deref(), s["env"]["x_display"].as_str());
    if let Ok(user) = std::env::var("DISPLAY") {
        assert_ne!(get("DISPLAY"), Some(user));
    }
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    assert!(cgroup.contains(s["unit"].as_str().unwrap()), "pid {pid} not in scope: {cgroup}");
}

#[test]
fn nothing_reaches_real_display() {
    let t = TestDir::new();
    // Via launch (Sway exec).
    let out = bd(t.path(), &["launch", "--wait", "5", "foot", "-a", "launched"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // Via run (a command started from the caller's shell).
    let mut run = Command::new(bin())
        .args(["run", "--", "foot", "-a", "viarun"])
        .env("BACKDESK_RUNTIME_DIR", t.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    assert!(wait_until(Duration::from_secs(5), || desktop_json(t.path())["windows"]
        .as_array()
        .unwrap()
        .len()
        == 2));
    let s = session(t.path());
    for w in desktop_json(t.path())["windows"].as_array().unwrap() {
        assert_isolated(w["pid"].as_i64().unwrap(), &s);
    }
    bd(t.path(), &["stop"]);
    let _ = run.wait();
}

#[test]
fn cli_screenshot_writes_png() {
    let t = TestDir::new();
    let png = t.path().join("shot.png");
    let out = bd(t.path(), &["screenshot", "--out", png.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let img = image::open(&png).unwrap();
    assert_eq!((img.width(), img.height()), (800, 600));
    bd(t.path(), &["stop"]);
}

#[test]
fn cli_launch_then_desktop_lists_it() {
    let t = TestDir::new();
    let out = bd(t.path(), &["launch", "--wait", "5", "foot"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // A second, separate process sees the same desktop.
    let d = desktop_json(t.path());
    assert!(d["windows"].as_array().unwrap().iter().any(|w| w["app_id"] == "foot"), "{d}");
    bd(t.path(), &["stop"]);
}

#[test]
fn cli_refused_and_no_result_exit_codes() {
    let t = TestDir::new();
    let out = Command::new(bin())
        .args(["keyboard", "key", "a"])
        .env("BACKDESK_RUNTIME_DIR", t.path())
        .env("BACKDESK_READONLY", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let out = bd(t.path(), &["wait-for", "window_new", "--timeout", "1"]);
    assert_eq!(out.status.code(), Some(4));
    bd(t.path(), &["stop"]);
}
