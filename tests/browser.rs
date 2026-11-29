mod common;

use std::time::Duration;

use backdesk::desktop::{BrowserKind, Desktop, Then};
use backdesk::session::session_dir;
use common::TestDir;

#[test]
fn default_browser_is_brave() {
    assert_eq!(BrowserKind::default(), BrowserKind::Brave);
}

#[tokio::test(flavor = "multi_thread")]
async fn brave_opens_with_throwaway_profile() {
    let t = TestDir::new();
    let page = t.path().join("page.html");
    std::fs::write(&page, "<title>bd-brave-test</title><h1>hello</h1>").unwrap();
    let d = Desktop::new("test").await.unwrap();
    let r = d
        .browser(&format!("file://{}", page.display()), BrowserKind::Brave, Then::None)
        .await
        .unwrap();
    assert!(r.message.contains("window id"), "{}", r.message);

    let state = d.desktop_state().await.unwrap();
    let w = state
        .windows
        .iter()
        .find(|w| w.app_id.as_deref().is_some_and(|a| a.to_lowercase().contains("brave")))
        .expect("a brave window");

    // Its profile lives in the session dir, never in the user's Brave profile.
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", w.pid.unwrap())).unwrap();
    let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
    let profiles = session_dir().join("profiles");
    assert!(cmdline.contains(&format!("--user-data-dir={}", profiles.display())), "{cmdline}");
    assert!(!cmdline.contains(".config/BraveSoftware"), "{cmdline}");

    // The page itself loads (title shows up in the window title).
    let titled = common::wait_until(Duration::from_secs(10), || {
        let rt = tokio::runtime::Handle::current();
        tokio::task::block_in_place(|| rt.block_on(d.desktop_state()))
            .map(|s| s.windows.iter().any(|w| w.title.as_deref().is_some_and(|t| t.contains("bd-brave-test"))))
            .unwrap_or(false)
    });
    assert!(titled);
    d.shutdown().await.unwrap();
}

/// Serves one tiny page over HTTP on a free localhost port; returns its URL.
fn serve_page(title: &'static str) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = conn.read(&mut buf);
            let body = format!("<title>{title}</title><h1>hi</h1>");
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn brave_loads_http_pages() {
    // Regression: on the private session bus Chromium-based browsers stalled every
    // http(s) load looking for a password keyring that doesn't exist there.
    let _t = TestDir::new();
    let url = serve_page("bd-http-test");
    let d = Desktop::new("test").await.unwrap();
    d.browser(&url, BrowserKind::Brave, Then::None).await.unwrap();
    let titled = common::wait_until(Duration::from_secs(8), || {
        let rt = tokio::runtime::Handle::current();
        tokio::task::block_in_place(|| rt.block_on(d.desktop_state()))
            .map(|s| s.windows.iter().any(|w| w.title.as_deref().is_some_and(|t| t.contains("bd-http-test"))))
            .unwrap_or(false)
    });
    assert!(titled, "page never loaded");
    d.shutdown().await.unwrap();
}

async fn wait_title(d: &Desktop, want: &str, secs: u64) -> bool {
    let want = want.to_string();
    common::wait_until(Duration::from_secs(secs), || {
        let rt = tokio::runtime::Handle::current();
        tokio::task::block_in_place(|| rt.block_on(d.desktop_state()))
            .map(|s| s.windows.iter().any(|w| w.title.as_deref().is_some_and(|t| t.starts_with(want.as_str()))))
            .unwrap_or(false)
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn apps_receive_pointer_events() {
    // Regression: Sway's `seat - cursor` commands move only Sway's own cursor; with no
    // input devices the seat has no pointer, so apps never saw clicks.
    let t = TestDir::new();
    let page = t.path().join("p.html");
    std::fs::write(
        &page,
        "<html style='height:100%'><title>ready</title>\
         <body style='height:3000px;margin:0' \
         onmousemove=\"if(document.title=='ready')document.title='moved'\" \
         onclick=\"document.title='clicked'\" \
         onscroll=\"document.title='scrolled'\"></body></html>",
    )
    .unwrap();
    // onscroll on body doesn't fire for document scroll; listen on window too.
    let html = std::fs::read_to_string(&page).unwrap().replace(
        "</body>",
        "<script>window.addEventListener('scroll',()=>document.title='scrolled')</script></body>",
    );
    std::fs::write(&page, html).unwrap();

    let d = Desktop::new("test").await.unwrap();
    d.browser(&format!("file://{}", page.display()), BrowserKind::Brave, Then::None)
        .await
        .unwrap();
    assert!(wait_title(&d, "ready", 10).await, "page did not load");
    let (w, h) = d.desktop_state().await.unwrap().size;
    let (cx, cy) = (w as i32 / 2, h as i32 / 2);

    d.pointer_move(cx - 50, cy - 50, Then::None).await.unwrap();
    d.pointer_move(cx, cy, Then::None).await.unwrap();
    assert!(wait_title(&d, "moved", 3).await, "app saw no pointer motion");

    d.click(Some((cx, cy)), backdesk::input::Button::Left, false, Then::None).await.unwrap();
    assert!(wait_title(&d, "clicked", 3).await, "app saw no click");

    d.scroll(5, 0, Some((cx, cy)), Then::None).await.unwrap();
    assert!(wait_title(&d, "scrolled", 3).await, "app saw no scroll");
    d.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn brave_receives_typed_text_exactly() {
    // Regression: wtype re-uploads its keymap mid-string whenever a new character
    // appears; Chromium drops keys around each change ("@example.com" -> "example.com",
    // "claude-test@example.com" -> "claude-test@examplcom").
    let t = TestDir::new();
    let page = t.path().join("type.html");
    std::fs::write(
        &page,
        "<html><title>ready</title><body style='margin:0'>\
         <input id=i autofocus style='width:100%;height:95vh;font-size:40px' \
         oninput=\"document.title='v:'+this.value\"></body></html>",
    )
    .unwrap();
    let d = Desktop::new("test").await.unwrap();
    d.browser(&format!("file://{}", page.display()), BrowserKind::Brave, Then::None).await.unwrap();
    assert!(wait_title(&d, "ready", 10).await);
    let (w, h) = d.desktop_state().await.unwrap().size;
    d.click(Some((w as i32 / 2, h as i32 / 2)), backdesk::input::Button::Left, false, Then::None).await.unwrap();
    for text in [
        "@example.com",
        "claude-test@example.com",
        "The quick brown fox jumps over the lazy dog 0123456789 !#$%&()*+,-./:;<=>?[]^_{|}~",
        "café ✓ ünïcödé",
    ] {
        d.key("ctrl+a", Then::None).await.unwrap();
        d.key("BackSpace", Then::None).await.unwrap();
        d.type_text(text, Then::None).await.unwrap();
        let want = format!("v:{text}");
        let ok = common::wait_until(Duration::from_secs(3), || {
            let rt = tokio::runtime::Handle::current();
            tokio::task::block_in_place(|| rt.block_on(d.desktop_state()))
                .map(|s| s.windows.iter().any(|w| w.title.as_deref().map(|t| t.trim_end_matches(" - Brave")) == Some(want.as_str())))
                .unwrap_or(false)
        });
        let got: Vec<_> = d.desktop_state().await.unwrap().windows.into_iter().map(|w| w.title).collect();
        if !ok {
            let shot = d.screenshot(None, None, Some(0.5)).await.unwrap();
            std::fs::write("/tmp/claude-1000/bd-typing-fail.png", &shot.png).unwrap();
            d.shutdown().await.unwrap();
        }
        assert!(ok, "typed {text:?}, page shows {got:?}");
    }
    d.shutdown().await.unwrap();
}
