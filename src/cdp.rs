//! Chrome DevTools Protocol (CDP) client over localhost HTTP + WebSocket (RFC 6455).
//! Zero extra crate dependencies: talks directly to Chromium/Brave's local debugging port.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::sway::Rect;

/// File inside the session directory recording the active browser's CDP port.
pub fn port_file(session_dir: &Path) -> PathBuf {
    session_dir.join("cdp_port")
}

pub fn save_port(session_dir: &Path, port: u16) -> anyhow::Result<()> {
    std::fs::write(port_file(session_dir), port.to_string()).context("writing cdp_port")
}

pub fn load_port(session_dir: &Path) -> anyhow::Result<u16> {
    let raw = std::fs::read_to_string(port_file(session_dir))
        .context("no CDP browser port recorded — open a Chromium/Brave browser with the browser tool first")?;
    raw.trim().parse::<u16>().context("invalid cdp_port")
}

/// Reserve a free ephemeral TCP port on 127.0.0.1 for Chromium's remote debugging server.
pub fn pick_free_port() -> anyhow::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").context("binding ephemeral CDP port")?;
    Ok(listener.local_addr()?.port())
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Target {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub url: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    pub ws_url: Option<String>,
}

/// Lists debuggable targets from `http://127.0.0.1:<port>/json/list`.
pub async fn list_targets(port: u16) -> anyhow::Result<Vec<Target>> {
    let body = http_get_local(port, "/json/list").await?;
    serde_json::from_str(&body).context("parsing CDP /json/list")
}

/// Finds the first matching `"page"` target (or the first `"page"` target if `url_match` is None).
pub async fn find_page_target(port: u16, url_match: Option<&str>) -> anyhow::Result<Target> {
    let targets = list_targets(port).await?;
    let pages: Vec<Target> = targets
        .into_iter()
        .filter(|t| t.kind == "page" && t.ws_url.is_some())
        .collect();
    if pages.is_empty() {
        bail!("no debuggable browser pages found on 127.0.0.1:{port}");
    }
    if let Some(needle) = url_match {
        let low = needle.to_lowercase();
        if let Some(t) = pages
            .iter()
            .find(|t| t.url.to_lowercase().contains(&low) || t.title.to_lowercase().contains(&low))
        {
            return Ok(t.clone());
        }
        bail!("no open browser page matching {needle:?}");
    }
    Ok(pages.into_iter().next().unwrap())
}

/// Evaluates a JavaScript expression in the page and returns its JSON value.
pub async fn eval_js(port: u16, url_match: Option<&str>, expression: &str) -> anyhow::Result<Value> {
    let target = find_page_target(port, url_match).await?;
    let ws_url = target.ws_url.as_deref().context("target has no webSocketDebuggerUrl")?;
    let mut ws = CdpSocket::connect(ws_url).await?;
    let resp = ws
        .call(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )
        .await?;
    if let Some(exc) = resp.get("exceptionDetails") {
        let msg = exc
            .pointer("/exception/description")
            .or_else(|| exc.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("JavaScript exception");
        bail!("JS error: {msg}");
    }
    Ok(resp.pointer("/result/value").cloned().unwrap_or(Value::Null))
}

/// Reads visible interactive elements with screen coordinates.
pub async fn read_elements(
    port: u16,
    url_match: Option<&str>,
    window_rect: Option<Rect>,
    max_elements: usize,
) -> anyhow::Result<Value> {
    let (wx, wy, ww, wh) = window_rect
        .map(|r| (r.x, r.y, r.width, r.height))
        .unwrap_or((0, 0, 0, 0));
    let js = format!(
        r#"(() => {{
  const winX = {wx};
  const winY = {wy};
  const winW = {ww};
  const winH = {wh};
  const topChrome = Math.max(0, (winH > 0 ? winH : window.outerHeight) - window.innerHeight);
  const leftChrome = Math.max(0, (winW > 0 ? winW : window.outerWidth) - window.innerWidth) / 2;
  const originX = (winW > 0 ? winX : window.screenX) + leftChrome;
  const originY = (winH > 0 ? winY : window.screenY) + topChrome;
  const sel = 'a[href],button,input,select,textarea,[role="button"],[role="link"],[role="tab"],[role="menuitem"],[role="checkbox"],[role="switch"],summary,[tabindex]:not([tabindex="-1"])';
  const nodes = Array.from(document.querySelectorAll(sel));
  const items = [];
  for (const el of nodes) {{
    if (items.length >= {max_elements}) break;
    const style = window.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity) === 0) continue;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) continue;
    if (r.bottom < 0 || r.right < 0 || r.top > window.innerHeight || r.left > window.innerWidth) continue;
    const text = (el.innerText || el.value || '').replace(/\s+/g, ' ').trim().slice(0, 120);
    const aria = (el.getAttribute('aria-label') || el.getAttribute('title') || '').trim().slice(0, 120);
    const placeholder = (el.getAttribute('placeholder') || '').trim().slice(0, 80);
    const href = el.tagName === 'A' ? (el.getAttribute('href') || '').slice(0, 160) : '';
    items.push({{
      tag: el.tagName.toLowerCase(),
      type: el.getAttribute('type') || undefined,
      role: el.getAttribute('role') || undefined,
      text: text || undefined,
      aria_label: aria || undefined,
      placeholder: placeholder || undefined,
      href: href || undefined,
      disabled: Boolean(el.disabled) || el.getAttribute('aria-disabled') === 'true' || undefined,
      x: Math.round(originX + r.left + r.width / 2),
      y: Math.round(originY + r.top + r.height / 2),
      rect: {{
        x: Math.round(originX + r.left),
        y: Math.round(originY + r.top),
        width: Math.round(r.width),
        height: Math.round(r.height)
      }}
    }});
  }}
  return {{
    url: location.href,
    title: document.title,
    viewport: {{ width: window.innerWidth, height: window.innerHeight }},
    origin: {{ x: Math.round(originX), y: Math.round(originY) }},
    count: items.length,
    elements: items
  }};
}})()"#
    );
    eval_js(port, url_match, &js).await
}

/// Reads visible page text (`document.body.innerText`).
pub async fn read_text(port: u16, url_match: Option<&str>, max_chars: usize) -> anyhow::Result<Value> {
    let js = format!(
        r#"(() => {{
  const raw = (document.body && document.body.innerText) ? document.body.innerText : '';
  const truncated = raw.length > {max_chars};
  return {{
    url: location.href,
    title: document.title,
    truncated,
    total_chars: raw.length,
    text: raw.slice(0, {max_chars})
  }};
}})()"#
    );
    eval_js(port, url_match, &js).await
}

/// Reads outerHTML of a CSS selector (or `document.documentElement`).
pub async fn read_html(
    port: u16,
    url_match: Option<&str>,
    selector: Option<&str>,
    max_chars: usize,
) -> anyhow::Result<Value> {
    let sel_json = serde_json::to_string(&selector.unwrap_or(""))?;
    let js = format!(
        r#"(() => {{
  const sel = {sel_json};
  const el = sel ? document.querySelector(sel) : document.documentElement;
  if (!el) return {{ url: location.href, title: document.title, error: 'selector not found: ' + sel }};
  const raw = el.outerHTML || '';
  return {{
    url: location.href,
    title: document.title,
    selector: sel || 'html',
    truncated: raw.length > {max_chars},
    total_chars: raw.length,
    html: raw.slice(0, {max_chars})
  }};
}})()"#
    );
    eval_js(port, url_match, &js).await
}

/// Collects buffered console errors/warnings and log entries via `Runtime.enable` + `Log.enable`.
pub async fn read_console(port: u16, url_match: Option<&str>) -> anyhow::Result<Value> {
    let target = find_page_target(port, url_match).await?;
    let ws_url = target.ws_url.as_deref().context("target has no webSocketDebuggerUrl")?;
    let mut ws = CdpSocket::connect(ws_url).await?;
    let _ = ws.call("Runtime.enable", json!({})).await;
    let _ = ws.call("Log.enable", json!({})).await;

    let mut entries: Vec<Value> = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(180);
    while Instant::now() < deadline {
        let remain = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remain, ws.read_json()).await {
            Ok(Ok(msg)) => {
                if let Some(entry) = extract_console_event(&msg) {
                    entries.push(entry);
                }
            }
            _ => break,
        }
    }
    Ok(json!({
        "url": target.url,
        "title": target.title,
        "count": entries.len(),
        "entries": entries,
    }))
}

fn extract_console_event(msg: &Value) -> Option<Value> {
    let method = msg.get("method")?.as_str()?;
    let params = msg.get("params")?;
    match method {
        "Log.entryAdded" => {
            let e = params.get("entry")?;
            Some(json!({
                "source": "log",
                "level": e.get("level").and_then(Value::as_str).unwrap_or("info"),
                "text": e.get("text").and_then(Value::as_str).unwrap_or(""),
                "url": e.get("url").and_then(Value::as_str),
            }))
        }
        "Runtime.exceptionThrown" => {
            let d = params.get("exceptionDetails")?;
            let text = d
                .pointer("/exception/description")
                .or_else(|| d.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("exception");
            Some(json!({
                "source": "exception",
                "level": "error",
                "text": text,
                "url": d.get("url").and_then(Value::as_str),
                "line": d.get("lineNumber").and_then(Value::as_i64),
            }))
        }
        "Runtime.consoleAPICalled" => {
            let kind = params.get("type").and_then(Value::as_str).unwrap_or("log");
            let args: Vec<String> = params
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|a| {
                            a.get("value")
                                .map(|v| match v {
                                    Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                })
                                .or_else(|| a.get("description").and_then(Value::as_str).map(String::from))
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(json!({
                "source": "console",
                "level": kind,
                "text": args.join(" "),
            }))
        }
        _ => None,
    }
}

// ---- Minimal localhost HTTP/1.1 GET ----

async fn http_get_local(port: u16, path: &str) -> anyhow::Result<String> {
    let mut stream = tokio::time::timeout(
        Duration::from_secs(3),
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    .context("connecting to CDP port timed out")?
    .with_context(|| format!("connecting to CDP on 127.0.0.1:{port}"))?;

    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;

    // Read HTTP headers up to \r\n\r\n, then read Content-Length bytes (Chromium CDP
    // keeps the connection open even with Connection: close).
    let mut header = Vec::new();
    let mut b = [0u8; 1];
    let header_read = async {
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut b).await?;
            header.push(b[0]);
            if header.len() > 16384 {
                bail!("CDP HTTP response header too large");
            }
        }
        Ok::<(), anyhow::Error>(())
    };
    tokio::time::timeout(Duration::from_secs(5), header_read)
        .await
        .context("reading CDP HTTP headers timed out")??;

    let head = String::from_utf8(header).context("non-UTF-8 CDP HTTP header")?;
    let status_line = head.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") {
        bail!("CDP HTTP {path} failed: {status_line}");
    }
    let content_len = head.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.eq_ignore_ascii_case("content-length") {
            v.trim().parse::<usize>().ok()
        } else {
            None
        }
    });

    let body = if let Some(len) = content_len {
        let mut buf = vec![0u8; len];
        tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut buf))
            .await
            .context("reading CDP HTTP body timed out")??;
        buf
    } else {
        let mut buf = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut buf))
            .await
            .context("reading CDP HTTP response timed out")??;
        buf
    };
    String::from_utf8(body).context("non-UTF-8 CDP HTTP body")
}

// ---- Minimal RFC 6455 WebSocket client for localhost CDP ----

struct CdpSocket {
    stream: TcpStream,
    next_id: u64,
    pending_events: Vec<Value>,
}

impl CdpSocket {
    async fn connect(ws_url: &str) -> anyhow::Result<Self> {
        let rest = ws_url
            .strip_prefix("ws://")
            .ok_or_else(|| anyhow::anyhow!("unsupported CDP ws url: {ws_url}"))?;
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let mut stream = tokio::time::timeout(
            Duration::from_secs(3),
            TcpStream::connect(host_port),
        )
        .await
        .context("CDP websocket connect timed out")??;

        let key = base64::engine::general_purpose::STANDARD.encode(b"backdesk-cdp-key");
        let req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host_port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await?;

        // Read HTTP response headers byte-by-byte up to \r\n\r\n so we don't consume WS frames.
        let mut header = Vec::new();
        let mut b = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut b).await.context("reading WS handshake")?;
            header.push(b[0]);
            if header.len() > 16384 {
                bail!("CDP WS handshake header too large");
            }
        }
        let head = String::from_utf8_lossy(&header);
        if !head.starts_with("HTTP/1.1 101") {
            bail!("CDP WS upgrade failed: {}", head.lines().next().unwrap_or(""));
        }

        Ok(CdpSocket {
            stream,
            next_id: 1,
            pending_events: Vec::new(),
        })
    }

    async fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = serde_json::to_string(&json!({ "id": id, "method": method, "params": params }))?;
        self.write_text_frame(payload.as_bytes()).await?;

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remain = deadline.saturating_duration_since(Instant::now());
            if remain.is_zero() {
                bail!("CDP call {method} timed out");
            }
            let msg = tokio::time::timeout(remain, self.read_frame_json())
                .await
                .with_context(|| format!("CDP call {method} timed out"))??;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = msg.get("error") {
                    bail!("CDP {method} error: {err}");
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            self.pending_events.push(msg);
        }
    }

    async fn read_json(&mut self) -> anyhow::Result<Value> {
        if !self.pending_events.is_empty() {
            return Ok(self.pending_events.remove(0));
        }
        self.read_frame_json().await
    }

    async fn write_text_frame(&mut self, payload: &[u8]) -> anyhow::Result<()> {
        let mask = [0x37u8, 0xfa, 0x21, 0x3d];
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x81); // FIN | text
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= 65535 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &byte) in payload.iter().enumerate() {
            frame.push(byte ^ mask[i & 3]);
        }
        self.stream.write_all(&frame).await?;
        Ok(())
    }

    async fn read_frame_json(&mut self) -> anyhow::Result<Value> {
        let mut message = Vec::new();
        loop {
            let mut hdr = [0u8; 2];
            self.stream.read_exact(&mut hdr).await.context("reading WS frame header")?;
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = (hdr[1] & 0x7f) as u64;
            if len == 126 {
                let mut ext = [0u8; 2];
                self.stream.read_exact(&mut ext).await?;
                len = u16::from_be_bytes(ext) as u64;
            } else if len == 127 {
                let mut ext = [0u8; 8];
                self.stream.read_exact(&mut ext).await?;
                len = u64::from_be_bytes(ext);
            }
            let mask_key = if masked {
                let mut k = [0u8; 4];
                self.stream.read_exact(&mut k).await?;
                Some(k)
            } else {
                None
            };
            let mut data = vec![0u8; len as usize];
            self.stream.read_exact(&mut data).await?;
            if let Some(k) = mask_key {
                for (i, b) in data.iter_mut().enumerate() {
                    *b ^= k[i & 3];
                }
            }
            match opcode {
                0x8 => bail!("CDP websocket closed"),
                0x9 => {
                    // Ping -> send Pong (masked, empty or same payload)
                    let mut pong = vec![0x8A, 0x80, 0, 0, 0, 0];
                    if data.len() < 126 {
                        pong[1] = 0x80 | (data.len() as u8);
                        pong.extend_from_slice(&data);
                    }
                    let _ = self.stream.write_all(&pong).await;
                    continue;
                }
                0xA => continue, // Pong
                0x1 | 0x0 => {
                    message.extend_from_slice(&data);
                    if fin {
                        let v: Value = serde_json::from_slice(&message).context("parsing CDP JSON")?;
                        return Ok(v);
                    }
                }
                _ => continue,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        save_port(dir.path(), 42424).unwrap();
        assert_eq!(load_port(dir.path()).unwrap(), 42424);
    }

    #[test]
    fn extract_console_parses_events() {
        let msg = json!({
            "method": "Runtime.consoleAPICalled",
            "params": {
                "type": "error",
                "args": [{"value": "boom"}, {"value": 42}]
            }
        });
        let e = extract_console_event(&msg).unwrap();
        assert_eq!(e["level"], "error");
        assert_eq!(e["text"], "boom 42");
    }
}
