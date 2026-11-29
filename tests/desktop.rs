mod common;

use backdesk::desktop::{Desktop, DesktopError, Then};
use backdesk::session::{self, attach, halted, start, stop};
use common::TestDir;

fn is(err: &anyhow::Error, want: fn(&DesktopError) -> bool) -> bool {
    err.downcast_ref::<DesktopError>().is_some_and(want)
}

fn set(k: &str, v: Option<&str>) {
    // SAFETY: tests run single-threaded (--test-threads=1).
    unsafe {
        match v {
            Some(v) => std::env::set_var(k, v),
            None => std::env::remove_var(k),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn readonly_refuses_actions() {
    let _t = TestDir::new();
    set("BACKDESK_READONLY", Some("1"));
    let d = Desktop::new("test").await.unwrap();
    set("BACKDESK_READONLY", None);
    let err = d.type_text("hi", Then::None).await.unwrap_err();
    assert!(is(&err, |e| matches!(e, DesktopError::Refused(_))), "{err}");
    assert!(d.desktop_state().await.is_ok());
    d.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn clipboard_off_by_default() {
    let _t = TestDir::new();
    let d = Desktop::new("test").await.unwrap();
    let err = d.clipboard_write("x").await.unwrap_err();
    assert!(is(&err, |e| matches!(e, DesktopError::Refused(_))), "{err}");
    d.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn journal_records_each_action() {
    let t = TestDir::new();
    let d = Desktop::new("test").await.unwrap();
    d.pointer_move(10, 10, Then::None).await.unwrap();
    d.pointer_move(20, 20, Then::None).await.unwrap();
    let j = std::fs::read_to_string(t.path().join("journal.jsonl")).unwrap();
    let lines: Vec<serde_json::Value> =
        j.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|l| l["tool"] == "pointer" && l["ok"] == true));
    d.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_only_stops_own_session() {
    let _t = TestDir::new();
    // Started by someone else: survives our shutdown.
    let theirs = start((800, 600), "cli").await.unwrap();
    let d = Desktop::new("mcp:1").await.unwrap();
    d.desktop_state().await.unwrap();
    d.shutdown().await.unwrap();
    assert_eq!(attach().await.unwrap().map(|i| i.unit), Some(theirs.unit));
    stop().await.unwrap();
    // Started by us: stopped by our shutdown, without the emergency-stop marker.
    start((800, 600), "cli").await.unwrap(); // clears the marker
    session::shutdown().await.unwrap();
    let d = Desktop::new("mcp:2").await.unwrap();
    d.desktop_state().await.unwrap();
    d.shutdown().await.unwrap();
    assert!(attach().await.unwrap().is_none());
    assert!(!halted());
}

#[tokio::test(flavor = "multi_thread")]
async fn halted_refuses_auto_start() {
    let _t = TestDir::new();
    start((800, 600), "cli").await.unwrap();
    stop().await.unwrap();
    let d = Desktop::new("mcp:1").await.unwrap();
    let err = d.desktop_state().await.unwrap_err();
    assert!(is(&err, |e| matches!(e, DesktopError::Halted)), "{err}");
    assert!(err.to_string().contains("stopped by user"));
    assert!(attach().await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn then_screenshot_returns_shot() {
    let _t = TestDir::new();
    let d = Desktop::new("test").await.unwrap();
    let r = d.pointer_move(5, 5, Then::Screenshot).await.unwrap();
    assert!(r.shot.is_some());
    let r = d.pointer_move(6, 6, Then::Desktop).await.unwrap();
    assert!(r.state.is_some() && r.shot.is_none());
    d.shutdown().await.unwrap();
}

fn last_journal_line(dir: &std::path::Path) -> serde_json::Value {
    let j = std::fs::read_to_string(dir.join("journal.jsonl")).unwrap();
    serde_json::from_str(j.lines().last().unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn journal_marks_unchanged_click() {
    let t = TestDir::new();
    set("BACKDESK_JOURNAL_SCREEN", Some("1"));
    let d = Desktop::new("test").await.unwrap();
    set("BACKDESK_JOURNAL_SCREEN", None);
    d.click(Some((5, 5)), backdesk::input::Button::Left, false, Then::None).await.unwrap();
    assert_eq!(last_journal_line(t.path())["changed"], false);
    d.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn journal_marks_changed_typing() {
    let t = TestDir::new();
    set("BACKDESK_JOURNAL_SCREEN", Some("1"));
    let d = Desktop::new("test").await.unwrap();
    set("BACKDESK_JOURNAL_SCREEN", None);
    d.launch("foot -a typing", None, std::time::Duration::from_secs(5), Then::None).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    d.type_text("x", Then::None).await.unwrap();
    assert_eq!(last_journal_line(t.path())["changed"], true);
    d.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_change_field_by_default() {
    let t = TestDir::new();
    let d = Desktop::new("test").await.unwrap();
    d.pointer_move(5, 5, Then::None).await.unwrap();
    assert!(last_journal_line(t.path()).get("changed").is_none());
    d.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn journal_detects_change_that_arrives_late() {
    // The screen changes ~1 s after the click: a fixed 300 ms look would miss it.
    let t = TestDir::new();
    set("BACKDESK_JOURNAL_SCREEN", Some("1"));
    let d = Desktop::new("test").await.unwrap();
    set("BACKDESK_JOURNAL_SCREEN", None);
    d.launch("foot -a late sh -c 'sleep 2.0; seq 1 40; sleep 30'", None, std::time::Duration::from_secs(5), Then::None)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    d.click(Some((400, 300)), backdesk::input::Button::Left, false, Then::None).await.unwrap();
    assert_eq!(last_journal_line(t.path())["changed"], true);
    d.shutdown().await.unwrap();
}
