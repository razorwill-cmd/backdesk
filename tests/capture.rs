mod common;

use backdesk::capture::{screenshot, zoom};
use backdesk::session::{start, stop};
use common::TestDir;

fn png_size(png: &[u8]) -> (u32, u32) {
    let img = image::load_from_memory(png).unwrap();
    (img.width(), img.height())
}

#[tokio::test(flavor = "multi_thread")]
async fn full_screenshot_is_output_size() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let s = screenshot(&info, None, None).await.unwrap();
    assert_eq!((s.width, s.height), (800, 600));
    assert_eq!(png_size(&s.png), (800, 600));
    assert_eq!(s.scale, 1.0);
    assert_eq!(s.origin, (0, 0));
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn scaled_screenshot_reports_scale() {
    let _t = TestDir::new();
    let info = start((2000, 1000), "test").await.unwrap();
    let s = screenshot(&info, None, None).await.unwrap();
    assert_eq!(s.width, 1568);
    assert_eq!(png_size(&s.png).0, 1568);
    assert!((s.scale - 0.784).abs() < 1e-3, "{}", s.scale);
    stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn zoom_clamps_at_edge() {
    let _t = TestDir::new();
    let info = start((800, 600), "test").await.unwrap();
    let s = zoom(&info, 5, 5, (200, 100)).await.unwrap();
    assert_eq!(s.origin, (0, 0));
    assert_eq!((s.width, s.height), (200, 100));
    assert_eq!(png_size(&s.png), (200, 100));
    stop().await.unwrap();
}
