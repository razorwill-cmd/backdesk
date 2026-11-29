//! A JSON-lines record of every action taken on the hidden desktop.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

pub struct Journal {
    paths: Vec<PathBuf>,
}

impl Journal {
    /// Writes to `<session_dir>/journal.jsonl`, plus `BACKDESK_JOURNAL` if set.
    pub fn open(session_dir: &std::path::Path) -> Journal {
        let mut paths = vec![session_dir.join("journal.jsonl")];
        if let Some(p) = std::env::var_os("BACKDESK_JOURNAL") {
            paths.push(PathBuf::from(p));
        }
        Journal { paths }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.paths[0]
    }

    /// Appends one line. Journal write failures never fail the action itself.
    pub fn record(&self, tool: &str, args: &serde_json::Value, outcome: &Result<String, String>) {
        self.record_with(tool, args, outcome, serde_json::Map::new());
    }

    /// Like [`Journal::record`], with extra top-level fields (e.g. "changed").
    pub fn record_with(
        &self,
        tool: &str,
        args: &serde_json::Value,
        outcome: &Result<String, String>,
        extra: serde_json::Map<String, serde_json::Value>,
    ) {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let (ok, detail) = match outcome {
            Ok(m) => (true, m.as_str()),
            Err(e) => (false, e.as_str()),
        };
        let mut line = json!({"ts": ts, "tool": tool, "args": args, "ok": ok, "detail": detail});
        if let Some(obj) = line.as_object_mut() {
            obj.extend(extra);
        }
        for p in &self.paths {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}
