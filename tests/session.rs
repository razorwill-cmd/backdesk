mod common;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use backdesk::session::{self, attach, halted, start, stop};
use common::{TestDir, bin, unit_active, wait_until};

fn sway_output_size(swaysock: &Path) -> String {
    let out = std::process::Command::new("swaymsg")
        .args(["-s", swaysock.to_str().unwrap(), "-t", "get_outputs", "-r"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let r = &v[0]["rect"];
    format!("{}x{}", r["width"], r["height"])
}

#[tokio::test(flavor = "multi_thread")]
async fn start_creates_live_session() {
    let _t = TestDir::new();
    let info = start((800, 600), "cli").await.unwrap();
    let again = attach().await.unwrap().expect("session should be live");
    assert_eq!(again.unit, info.unit);
    assert_eq!(sway_output_size(&info.env.swaysock), "800x600");
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn start_is_idempotent() {
    let _t = TestDir::new();
    let a = start((800, 600), "cli").await.unwrap();
    let b = start((800, 600), "cli").await.unwrap();
    assert_eq!(a.unit, b.unit);
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_start_yields_one_session() {
    let _t = TestDir::new();
    let (a, b) = tokio::join!(start((800, 600), "a"), start((800, 600), "b"));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.unit, b.unit);
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn attach_ignores_dead_session() {
    let t = TestDir::new();
    let info = start((800, 600), "cli").await.unwrap();
    std::process::Command::new("systemctl")
        .args(["--user", "stop", &info.unit])
        .status()
        .unwrap();
    assert!(attach().await.unwrap().is_none());
    assert!(!t.path().join("session.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_sets_halt_start_clears_it() {
    let _t = TestDir::new();
    start((800, 600), "cli").await.unwrap();
    assert!(stop().await.unwrap());
    assert!(halted());
    start((800, 600), "cli").await.unwrap();
    assert!(!halted());
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_after_owner_killed_leaves_nothing() {
    let t = TestDir::new();
    // The owner process starts the desktop and goes away without cleaning up.
    let mut owner = std::process::Command::new(bin())
        .args(["start", "--size", "800x600"])
        .env("BACKDESK_RUNTIME_DIR", t.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    assert!(wait_until(Duration::from_secs(10), || t
        .path()
        .join("session.json")
        .exists()));
    let _ = owner.kill(); // SIGKILL if still running
    let _ = owner.wait();
    let info = attach().await.unwrap().expect("desktop outlives its owner");
    let wl = Path::new(&std::env::var("XDG_RUNTIME_DIR").unwrap()).join(&info.env.wayland_display);

    let st = std::process::Command::new(bin())
        .arg("stop")
        .env("BACKDESK_RUNTIME_DIR", t.path())
        .status()
        .unwrap();
    assert!(st.success());
    assert!(!unit_active(&info.unit));
    assert!(wait_until(Duration::from_secs(3), || !Path::new(&format!(
        "/proc/{}",
        info.pid
    ))
    .exists()));
    assert!(wait_until(Duration::from_secs(3), || !wl.exists()));
}

#[tokio::test(flavor = "multi_thread")]
async fn child_env_is_isolated() {
    let _t = TestDir::new();
    let info = start((800, 600), "cli").await.unwrap();
    let out = session::child_command(&info, "printenv", &[])
        .output()
        .await
        .unwrap();
    let env: HashMap<String, String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(env["WAYLAND_DISPLAY"], info.env.wayland_display);
    assert_eq!(env["DBUS_SESSION_BUS_ADDRESS"], info.env.dbus_address);
    assert_eq!(env.get("DISPLAY"), info.env.x_display.as_ref());
    if let Ok(user) = std::env::var("DISPLAY") {
        assert_ne!(env.get("DISPLAY"), Some(&user));
    }
    assert_ne!(
        Some(&env["DBUS_SESSION_BUS_ADDRESS"]),
        std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_ref()
    );
    stop().await.unwrap();
}
