mod common;

use std::time::{Duration, Instant};

use backdesk::session::{start, stop};
use backdesk::sway::{Sway, WaitEvent, wait_for};
use common::TestDir;

#[tokio::test(flavor = "multi_thread")]
async fn launch_then_state_lists_window() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let sway = Sway::connect(&info).await.unwrap();
    let waiter = tokio::spawn({
        let info = info.clone();
        async move { wait_for(&info, WaitEvent::WindowNew, Some("foot"), Duration::from_secs(5)).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    sway.launch("foot", Some("3")).await.unwrap();
    let w = waiter.await.unwrap().unwrap().expect("foot window");
    let state = sway.state().await.unwrap();
    let found = state.windows.iter().find(|x| x.id == w.id).unwrap();
    assert_eq!(found.workspace, "3");
    assert_eq!(state.size, (800, 600));
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn close_removes_window() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let sway = Sway::connect(&info).await.unwrap();
    let waiter = tokio::spawn({
        let info = info.clone();
        async move { wait_for(&info, WaitEvent::WindowNew, Some("foot"), Duration::from_secs(5)).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    sway.launch("foot", None).await.unwrap();
    let id = waiter.await.unwrap().unwrap().expect("foot window").id;
    let closer = tokio::spawn({
        let info = info.clone();
        async move { wait_for(&info, WaitEvent::WindowClose, Some("foot"), Duration::from_secs(5)).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    sway.close(id).await.unwrap();
    assert_eq!(closer.await.unwrap().unwrap().map(|w| w.id), Some(id));
    assert!(sway.state().await.unwrap().windows.iter().all(|x| x.id != id));
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_command_errors() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let sway = Sway::connect(&info).await.unwrap();
    let err = sway.command("nonsense").await.unwrap_err().to_string();
    assert!(err.to_lowercase().contains("unknown"), "{err}");
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_for_times_out() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let t0 = Instant::now();
    let r = wait_for(&info, WaitEvent::WindowNew, None, Duration::from_millis(300))
        .await
        .unwrap();
    assert!(r.is_none());
    assert!(t0.elapsed() < Duration::from_secs(2));
    stop().await.unwrap();
}
