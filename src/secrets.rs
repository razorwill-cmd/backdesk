//! Secrets typed without exposing them: one value per file in a private directory
//! (`~/.config/backdesk/secrets/<name>`, mode 0600). Claude refers to a secret by
//! name; the value never reaches a prompt, a tool result or the journal.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use anyhow::{Context, bail};

pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("BACKDESK_SECRETS_DIR") {
        return PathBuf::from(d);
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    config.join("backdesk").join("secrets")
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// The secret's value, without one trailing newline.
pub fn read(name: &str) -> anyhow::Result<String> {
    if !valid_name(name) {
        bail!("bad secret name {name:?} (letters, digits, '_', '.', '-')");
    }
    let path = dir().join(name);
    let meta = std::fs::metadata(&path)
        .with_context(|| format!("no secret {name:?}: create {} (one line, chmod 600)", path.display()))?;
    if meta.permissions().mode() & 0o077 != 0 {
        bail!("secret file {} is readable by others; run: chmod 600 {}", path.display(), path.display());
    }
    let mut v = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    if v.ends_with('\n') {
        v.pop();
        if v.ends_with('\r') {
            v.pop();
        }
    }
    Ok(v)
}
