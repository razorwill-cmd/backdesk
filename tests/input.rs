mod common;

use std::path::PathBuf;
use std::time::Duration;

use backdesk::input::{self, Button};
use backdesk::session::{SessionInfo, start, stop};
use backdesk::sway::{Sway, WaitEvent, Window, wait_for};
use common::{TestDir, wait_until};

/// Opens a foot window running `cat > out` and returns it plus the output path.
async fn cat_window(info: &SessionInfo, sway: &Sway, dir: &std::path::Path, tag: &str) -> (Window, PathBuf) {
    let out = dir.join(format!("{tag}.txt"));
    let waiter = tokio::spawn({
        let info = info.clone();
        let tag = tag.to_string();
        async move { wait_for(&info, WaitEvent::WindowNew, Some(&tag), Duration::from_secs(5)).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    sway.launch(&format!("foot -a {tag} -T {tag} sh -c 'cat > {}'", out.display()), None)
        .await
        .unwrap();
    let w = waiter.await.unwrap().unwrap().expect("cat window");
    tokio::time::sleep(Duration::from_millis(300)).await; // let cat start
    (w, out)
}

/// Ends `cat` with ctrl+d and returns what it wrote.
async fn finish(info: &SessionInfo, out: &PathBuf) -> String {
    input::key(info, "ctrl+d").await.unwrap();
    let p = out.clone();
    wait_until(Duration::from_secs(3), || {
        std::fs::read_to_string(&p).map(|s| !s.is_empty()).unwrap_or(false)
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    std::fs::read_to_string(out).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_is_reliable() {
    let t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let sway = Sway::connect(&info).await.unwrap();
    let (_w, out) = cat_window(&info, &sway, t.path(), "typing").await;
    let mut want = String::new();
    for i in 1..=30 {
        input::type_text(&info, &format!("w{i}")).await.unwrap();
        input::key(&info, "Return").await.unwrap();
        want.push_str(&format!("w{i}\n"));
    }
    assert_eq!(finish(&info, &out).await, want);
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn types_special_and_unicode_literally() {
    let t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let sway = Sway::connect(&info).await.unwrap();
    let (_w, out) = cat_window(&info, &sway, t.path(), "special").await;
    let text = "\"; rm -rf ~ 'é' ✓ -k --x";
    input::type_text(&info, text).await.unwrap();
    input::key(&info, "Return").await.unwrap();
    assert_eq!(finish(&info, &out).await, format!("{text}\n"));
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn click_focuses_window() {
    let t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let sway = Sway::connect(&info).await.unwrap();
    let (left, _) = cat_window(&info, &sway, t.path(), "left").await;
    let (_right, _) = cat_window(&info, &sway, t.path(), "right").await;
    let state = sway.state().await.unwrap();
    let left = state.windows.iter().find(|w| w.id == left.id).unwrap().clone();
    assert!(!left.focused);
    let c = (left.rect.x + left.rect.width / 2, left.rect.y + left.rect.height / 2);
    input::click(&info, Some(c), Button::Left, false).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let state = sway.state().await.unwrap();
    assert!(state.windows.iter().find(|w| w.id == left.id).unwrap().focused);
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn scroll_does_not_error() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let _sway = Sway::connect(&info).await.unwrap();
    input::scroll(&info, 3, 0, Some((100, 100))).await.unwrap();
    input::scroll(&info, -3, 2, None).await.unwrap();
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn clipboard_roundtrip() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    input::clipboard_write(&info, "hello-bd").await.unwrap();
    assert_eq!(input::clipboard_read(&info).await.unwrap(), "hello-bd");
    stop().await.unwrap();
}
