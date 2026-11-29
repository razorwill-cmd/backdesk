//! Regression tests for the final review's findings.
mod common;

use std::time::Duration;

use backdesk::desktop::{BrowserKind, Desktop, DesktopError, Then};
use backdesk::session::{self, attach, start, stop};
use backdesk::sway::{Sway, WaitEvent};
use common::{TestDir, unit_active};

fn kill(sig: &str, pid: u32) {
    std::process::Command::new("kill").args([sig, &pid.to_string()]).status().unwrap();
}

/// Finding 1: Sway split launch commands at `,` and `;`.
#[tokio::test(flavor = "multi_thread")]
async fn launch_passes_commas_and_semicolons_to_the_shell() {
    let t = TestDir::new();
    let d = Desktop::new("test").await.unwrap();
    let f = t.path().join("f");
    let cmd = format!("touch '{0}/a,b'; echo one > '{0}/f'; echo two >> '{0}/f'", t.path().display());
    d.launch(&cmd, Some("work space"), Duration::ZERO, Then::None).await.unwrap();
    assert!(common::wait_until(Duration::from_secs(3), || {
        std::fs::read_to_string(&f).unwrap_or_default() == "one\ntwo\n"
    }));
    assert!(t.path().join("a,b").exists());
    d.shutdown().await.unwrap();
}

/// Finding 2: a window on a hidden workspace was captured as whatever is visible there.
#[tokio::test(flavor = "multi_thread")]
async fn screenshot_of_window_on_hidden_workspace_fails() {
    let _t = TestDir::new();
    let d = Desktop::new("test").await.unwrap();
    d.launch("foot -a hidden", Some("2"), Duration::from_secs(5), Then::None).await.unwrap();
    d.launch("foot -a shown", Some("1"), Duration::from_secs(5), Then::None).await.unwrap();
    let state = d.desktop_state().await.unwrap();
    let hidden = state.windows.iter().find(|w| w.app_id.as_deref() == Some("hidden")).unwrap();
    let err = d.screenshot(Some(hidden.id), None, None).await.unwrap_err().to_string();
    assert!(err.contains("not visible"), "{err}");
    d.shutdown().await.unwrap();
}

/// Finding 3: browser profiles piled up in the XDG_RUNTIME_DIR tmpfs forever.
#[tokio::test(flavor = "multi_thread")]
async fn browser_profiles_live_on_disk_and_are_removed_on_stop() {
    let t = TestDir::new();
    let d = Desktop::new("test").await.unwrap();
    let page = t.path().join("p.html");
    std::fs::write(&page, "<title>x</title>").unwrap();
    d.browser(&format!("file://{}", page.display()), BrowserKind::Brave, Then::None).await.unwrap();
    let root = backdesk::desktop::profile_root();
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap();
    assert!(!root.starts_with(&runtime), "profiles in tmpfs: {}", root.display());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    stop().await.unwrap();
    assert_eq!(std::fs::read_dir(&root).map(|r| r.count()).unwrap_or(0), 0);
}

/// Finding 4: a slow (here: frozen) Sway got the whole desktop stopped.
#[tokio::test(flavor = "multi_thread")]
async fn slow_sway_is_not_killed() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    kill("-STOP", info.pid);
    let r = attach().await;
    kill("-CONT", info.pid);
    assert!(r.is_err(), "a live but unresponsive desktop must be an error, not None");
    assert!(unit_active(&info.unit), "desktop was stopped");
    assert_eq!(attach().await.unwrap().map(|i| i.unit), Some(info.unit));
    stop().await.unwrap();
}

/// Review recommendation: Claude must not be able to undo the user's emergency stop.
#[tokio::test(flavor = "multi_thread")]
async fn agent_cannot_override_user_stop() {
    let _t = TestDir::new();
    start((800, 600), "cli").await.unwrap();
    stop().await.unwrap(); // the user's emergency stop
    let d = Desktop::new("mcp:1").await.unwrap();
    let err = d.start().await.unwrap_err();
    assert!(err.downcast_ref::<DesktopError>().is_some_and(|e| matches!(e, DesktopError::Halted)));
    assert!(err.to_string().contains("ask the user"), "{err}");
    assert!(attach().await.unwrap().is_none());
    // Its own stop, though, it may undo.
    session::start((800, 600), "cli").await.unwrap();
    d.stop().await.unwrap();
    d.start().await.unwrap();
    d.shutdown().await.unwrap();
    let _ = stop().await;
}

#[allow(dead_code)]
async fn _unused(info: &session::SessionInfo) {
    let _ = Sway::connect(info).await;
    let _ = WaitEvent::WindowNew;
}
