mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

use common::{TestDir, bin, unit_active, wait_until};

/// A backdesk MCP server under test, spoken to over stdio.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next_id: u64,
}

impl Server {
    fn spawn(dir: &Path, envs: &[(&str, &str)]) -> Server {
        let mut cmd = Command::new(bin());
        cmd.env("BACKDESK_RUNTIME_DIR", dir)
            .env("BACKDESK_SIZE", "800x600")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut s = Server { child, stdin, lines: rx, next_id: 1 };
        s.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "0"}}),
        );
        s.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        s
    }

    fn send(&mut self, msg: Value) {
        let si = self.stdin.as_mut().unwrap();
        writeln!(si, "{msg}").unwrap();
        si.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let line = self.lines.recv_timeout(Duration::from_secs(30)).expect("server reply");
            let v: Value = serde_json::from_str(&line).expect("stdout must be JSON-RPC only");
            if v["id"] == id {
                assert!(v.get("error").is_none(), "protocol error: {v}");
                return v["result"].clone();
            }
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": args}))
    }

    fn tool_names(&mut self) -> Vec<String> {
        let r = self.request("tools/list", json!({}));
        r["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    }

    fn close(mut self) {
        drop(self.stdin.take());
        let _ = wait_until(Duration::from_secs(5), || self.child.try_wait().unwrap().is_some());
        let _ = self.child.kill();
    }
}

fn text_of(result: &Value) -> String {
    result["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn unit_of(dir: &Path) -> String {
    let s = std::fs::read_to_string(dir.join("session.json")).unwrap();
    serde_json::from_str::<Value>(&s).unwrap()["unit"].as_str().unwrap().to_string()
}

fn cli(dir: &Path, args: &[&str]) {
    let st = Command::new(bin()).args(args).env("BACKDESK_RUNTIME_DIR", dir).stdout(Stdio::null()).status().unwrap();
    assert!(st.success(), "backdesk {args:?} failed");
}

const ALL_TOOLS: [&str; 16] = [
    "desktop", "screenshot", "zoom", "wait_for", "wait_settle", "page", "run_macro", "a11y",
    "recipe", "pointer", "keyboard", "launch", "browser", "window", "clipboard", "desktop_control",
];

#[test]
fn lists_tools() {
    let t = TestDir::new();
    let mut s = Server::spawn(t.path(), &[]);
    let mut names = s.tool_names();
    names.sort();
    let mut want: Vec<String> = ALL_TOOLS.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(names, want);
    s.close();
}

#[test]
fn readonly_lists_observe_tools() {
    let t = TestDir::new();
    let mut s = Server::spawn(t.path(), &[("BACKDESK_READONLY", "1")]);
    let mut names = s.tool_names();
    names.sort();
    assert_eq!(names, vec!["a11y", "desktop", "page", "screenshot", "wait_for", "wait_settle", "zoom"]);
    let r = s.call("page", json!({"action": "eval", "expression": "1+1"}));
    assert_eq!(r["isError"], true, "eval must be refused in readonly mode: {r}");
    s.close();
}

#[test]
fn screenshot_returns_png_image() {
    let t = TestDir::new();
    let mut s = Server::spawn(t.path(), &[]);
    let r = s.call("screenshot", json!({}));
    assert_ne!(r["isError"], true, "{r}");
    let img = r["content"].as_array().unwrap().iter().find(|c| c["type"] == "image").expect("image part");
    assert_eq!(img["mimeType"], "image/png");
    let png = base64::engine::general_purpose::STANDARD.decode(img["data"].as_str().unwrap()).unwrap();
    let decoded = image::load_from_memory(&png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (800, 600));
    assert!(text_of(&r).contains("scale 1"), "{}", text_of(&r));
    s.close();
}

#[test]
fn launch_and_type_roundtrip() {
    let t = TestDir::new();
    let out = t.path().join("out.txt");
    let mut s = Server::spawn(t.path(), &[]);
    let r = s.call("launch", json!({"command": format!("foot sh -c 'cat > {}'", out.display()), "wait_secs": 5}));
    assert!(text_of(&r).contains("window id"), "{}", text_of(&r));
    std::thread::sleep(Duration::from_millis(300));
    s.call("keyboard", json!({"text": "hi"}));
    s.call("keyboard", json!({"key": "Return"}));
    s.call("keyboard", json!({"key": "ctrl+d"}));
    assert!(wait_until(Duration::from_secs(3), || std::fs::read_to_string(&out).unwrap_or_default() == "hi\n"));
    s.close();
}

#[test]
fn tool_error_is_result_not_crash() {
    let t = TestDir::new();
    let mut s = Server::spawn(t.path(), &[]);
    let r = s.call("window", json!({"action": "close", "id": 999999}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(!s.tool_names().is_empty());
    s.close();
}

#[test]
fn tool_call_after_crash_restarts() {
    let t = TestDir::new();
    let mut s = Server::spawn(t.path(), &[]);
    s.call("desktop", json!({}));
    let first = unit_of(t.path());
    Command::new("systemctl").args(["--user", "stop", &first]).status().unwrap();
    let r = s.call("desktop", json!({}));
    assert_ne!(r["isError"], true, "{r}");
    assert_ne!(unit_of(t.path()), first);
    // Claude must be told the desktop was reset (apps it had open are gone).
    assert!(text_of(&r).contains("restarted"), "{}", text_of(&r));
    // ...but only once.
    let r = s.call("desktop", json!({}));
    assert!(!text_of(&r).contains("restarted"), "{}", text_of(&r));
    s.close();
}

#[test]
fn tool_call_after_user_stop_is_refused() {
    let t = TestDir::new();
    let mut s = Server::spawn(t.path(), &[]);
    s.call("desktop", json!({}));
    cli(t.path(), &["stop"]);
    let r = s.call("keyboard", json!({"key": "a"}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(text_of(&r).contains("stopped by user"), "{}", text_of(&r));
    cli(t.path(), &["start", "--size", "800x600"]);
    let r = s.call("keyboard", json!({"key": "a"}));
    assert_ne!(r["isError"], true, "{r}");
    s.close();
    cli(t.path(), &["stop"]);
}

#[test]
fn server_exit_stops_own_session() {
    let t = TestDir::new();
    let mut s = Server::spawn(t.path(), &[]);
    s.call("desktop", json!({}));
    let unit = unit_of(t.path());
    assert!(unit_active(&unit));
    s.close();
    assert!(wait_until(Duration::from_secs(3), || !unit_active(&unit)));
}
