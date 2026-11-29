mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use backdesk::desktop::{Desktop, Then};
use backdesk::secrets;
use common::{TestDir, wait_until};

fn secrets_dir(t: &TestDir) -> std::path::PathBuf {
    let d = t.path().join("secrets");
    std::fs::create_dir_all(&d).unwrap();
    // SAFETY: tests run single-threaded (--test-threads=1).
    unsafe { std::env::set_var("BACKDESK_SECRETS_DIR", &d) };
    d
}

fn put(dir: &Path, name: &str, value: &str, mode: u32) {
    let p = dir.join(name);
    std::fs::write(&p, value).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn reads_secret_without_trailing_newline() {
    let t = TestDir::new();
    let d = secrets_dir(&t);
    put(&d, "a", "pw\n", 0o600);
    assert_eq!(secrets::read("a").unwrap(), "pw");
}

#[test]
fn secret_refused_when_world_readable() {
    let t = TestDir::new();
    let d = secrets_dir(&t);
    put(&d, "a", "pw", 0o644);
    let e = secrets::read("a").unwrap_err().to_string();
    assert!(e.contains("chmod 600"), "{e}");
}

#[test]
fn missing_secret_names_file() {
    let t = TestDir::new();
    let d = secrets_dir(&t);
    let e = secrets::read("nope").unwrap_err().to_string();
    assert!(e.contains(&d.join("nope").display().to_string()), "{e}");
}

#[test]
fn bad_name_refused() {
    let t = TestDir::new();
    secrets_dir(&t);
    assert!(secrets::read("../x").is_err());
    assert!(secrets::read("").is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn secret_not_in_journal() {
    let t = TestDir::new();
    let d = secrets_dir(&t);
    put(&d, "s", "hunter2-ü", 0o600);
    let out = t.path().join("out.txt");
    let desk = Desktop::new("test").await.unwrap();
    desk.launch(&format!("foot -a sec sh -c 'cat > {}'", out.display()), None, Duration::from_secs(5), Then::None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = desk.type_secret("s", Then::None).await.unwrap();
    assert!(!r.message.contains("hunter2"), "{}", r.message);
    desk.key("Return", Then::None).await.unwrap();
    desk.key("ctrl+d", Then::None).await.unwrap();
    assert!(wait_until(Duration::from_secs(3), || std::fs::read_to_string(&out).unwrap_or_default() == "hunter2-ü\n"));
    let journal = std::fs::read_to_string(t.path().join("journal.jsonl")).unwrap();
    assert!(journal.contains("\"secret\":\"s\""), "{journal}");
    assert!(!journal.contains("hunter2"), "{journal}");
    desk.shutdown().await.unwrap();
}
