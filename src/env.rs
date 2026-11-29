//! The environment every process inside the hidden desktop gets.
//!
//! Built from scratch: an allow-list of harmless variables from the parent plus the
//! hidden session's own display, IPC socket and D-Bus address. Nothing else from the
//! user's real (COSMIC) session leaks through.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Where the hidden session's display, Sway IPC and D-Bus live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionEnv {
    pub wayland_display: String,
    pub swaysock: PathBuf,
    pub dbus_address: String,
    /// Sway's own Xwayland display, if it has one. Never the user's.
    #[serde(default)]
    pub x_display: Option<String>,
}

/// Variables copied from the parent when present.
const ALLOW: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "LANG",
    "LC_ALL",
    "SHELL",
    "TERM",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
];

/// Just the allow-listed variables from `parent`.
pub fn allowlisted(parent: &HashMap<String, String>) -> HashMap<String, String> {
    ALLOW
        .iter()
        .filter_map(|k| parent.get(*k).map(|v| (k.to_string(), v.clone())))
        .collect()
}

pub fn build_child_env(
    parent: &HashMap<String, String>,
    s: &SessionEnv,
) -> HashMap<String, String> {
    let mut env = allowlisted(parent);
    env.insert("WAYLAND_DISPLAY".into(), s.wayland_display.clone());
    env.insert("SWAYSOCK".into(), s.swaysock.to_string_lossy().into_owned());
    env.insert("DBUS_SESSION_BUS_ADDRESS".into(), s.dbus_address.clone());
    env.insert("XDG_SESSION_TYPE".into(), "wayland".into());
    env.insert("XDG_CURRENT_DESKTOP".into(), "sway".into());
    if let Some(x) = &s.x_display {
        env.insert("DISPLAY".into(), x.clone());
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> SessionEnv {
        SessionEnv {
            wayland_display: "wayland-7".into(),
            swaysock: PathBuf::from("/run/user/1000/backdesk/sway.sock"),
            dbus_address: "unix:path=/tmp/dbus-hidden".into(),
            x_display: None,
        }
    }

    fn parent(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn keeps_allowlisted_vars() {
        let p = parent(&[("HOME", "/home/u"), ("PATH", "/usr/bin"), ("LANG", "en_US.UTF-8")]);
        let e = build_child_env(&p, &session());
        assert_eq!(e["HOME"], "/home/u");
        assert_eq!(e["PATH"], "/usr/bin");
        assert_eq!(e["LANG"], "en_US.UTF-8");
    }

    #[test]
    fn drops_display_and_cosmic() {
        let p = parent(&[
            ("DISPLAY", ":1"),
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("XDG_CURRENT_DESKTOP", "COSMIC"),
            ("COSMIC_FOO", "1"),
        ]);
        let e = build_child_env(&p, &session());
        assert!(!e.contains_key("DISPLAY"));
        assert!(!e.contains_key("COSMIC_FOO"));
        assert_eq!(e["WAYLAND_DISPLAY"], "wayland-7");
        assert_eq!(e["DBUS_SESSION_BUS_ADDRESS"], "unix:path=/tmp/dbus-hidden");
        assert_eq!(e["XDG_CURRENT_DESKTOP"], "sway");
    }

    #[test]
    fn uses_sessions_own_x_display() {
        let p = parent(&[("DISPLAY", ":1")]);
        let s = SessionEnv { x_display: Some(":2".into()), ..session() };
        assert_eq!(build_child_env(&p, &s)["DISPLAY"], ":2");
    }

    #[test]
    fn sets_session_vars() {
        let e = build_child_env(&HashMap::new(), &session());
        assert_eq!(e["SWAYSOCK"], "/run/user/1000/backdesk/sway.sock");
        assert_eq!(e["XDG_SESSION_TYPE"], "wayland");
    }
}
