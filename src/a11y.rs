//! Native Linux desktop element trees via AT-SPI2 (Accessibility Service).
//!
//! Queries the hidden desktop's isolated D-Bus accessibility bus so agents can
//! inspect native GTK, Qt, and Electron windows (button labels, roles, states,
//! and exact screen pixel coordinates) without relying only on screenshots.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::env::{SessionEnv, build_child_env};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A11yRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A11yElement {
    pub app: String,
    pub name: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
    pub rect: A11yRect,
    pub center: [i32; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A11yTree {
    pub apps: Vec<String>,
    pub count: usize,
    pub elements: Vec<A11yElement>,
}

#[derive(Debug, Clone, Default)]
pub struct A11yQuery {
    pub app: Option<String>,
    pub role: Option<String>,
    pub search: Option<String>,
    pub limit: usize,
}

const PY_INSPECTOR: &str = r#"
import json, os, sys
try:
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
except Exception as e:
    print(json.dumps({"error": f"AT-SPI Python bindings unavailable (install python3-gi gir1.2-atspi-2.0): {e}"}))
    sys.exit(2)

app_filter = (os.environ.get('BACKDESK_A11Y_APP') or '').strip().lower()
role_filter = (os.environ.get('BACKDESK_A11Y_ROLE') or '').strip().lower()
search_filter = (os.environ.get('BACKDESK_A11Y_SEARCH') or '').strip().lower()
limit = int(os.environ.get('BACKDESK_A11Y_LIMIT') or '200')

INTERESTING = {
    'push button', 'toggle button', 'radio button', 'check box', 'menu item',
    'check menu item', 'radio menu item', 'text', 'entry', 'password text',
    'combo box', 'page tab', 'link', 'list item', 'tree item', 'slider',
    'spin button', 'heading', 'label', 'icon', 'document web', 'table cell'
}

desktop = Atspi.get_desktop(0)
apps = []
elements = []

def walk(node, app_name, depth=0):
    if depth > 14 or len(elements) >= limit or node is None:
        return
    try:
        role = (node.get_role_name() or '').lower()
        name = (node.get_name() or '').strip()
    except Exception:
        return

    try:
        st_set = node.get_state_set()
        states = []
        for s_name, s_enum in [
            ('focused', Atspi.StateType.FOCUSED),
            ('selected', Atspi.StateType.SELECTED),
            ('checked', Atspi.StateType.CHECKED),
            ('enabled', Atspi.StateType.ENABLED),
            ('editable', Atspi.StateType.EDITABLE),
            ('showing', Atspi.StateType.SHOWING),
        ]:
            if st_set.contains(s_enum):
                states.append(s_name)
    except Exception:
        states = []

    if ('showing' in states or not states) and (role in INTERESTING or name):
        try:
            comp = node.get_component_iface()
            ext = comp.get_extents(Atspi.CoordType.SCREEN) if comp else None
        except Exception:
            ext = None
        if ext and ext.width > 0 and ext.height > 0:
            ok_role = (not role_filter) or (role_filter in role)
            ok_search = (not search_filter) or (search_filter in name.lower()) or (search_filter in role)
            if ok_role and ok_search and (name or role in ('text', 'entry', 'password text', 'slider', 'spin button')):
                elements.append({
                    'app': app_name,
                    'name': name[:160],
                    'role': role,
                    'states': [s for s in states if s != 'showing'],
                    'rect': {'x': int(ext.x), 'y': int(ext.y), 'w': int(ext.width), 'h': int(ext.height)},
                    'center': [int(ext.x + ext.width // 2), int(ext.y + ext.height // 2)],
                })
                if len(elements) >= limit:
                    return

    try:
        n = min(node.get_child_count(), 120)
    except Exception:
        n = 0
    for i in range(n):
        if len(elements) >= limit:
            break
        try:
            walk(node.get_child_at_index(i), app_name, depth + 1)
        except Exception:
            pass

count = desktop.get_child_count() if desktop else 0
for i in range(count):
    app = desktop.get_child_at_index(i)
    if app is None:
        continue
    app_name = (app.get_name() or '').strip()
    if app_name:
        apps.append(app_name)
    if app_filter and app_filter not in app_name.lower():
        continue
    walk(app, app_name, 0)

print(json.dumps({'apps': apps, 'count': len(elements), 'elements': elements}))
"#;

pub async fn inspect(session_env: &SessionEnv, query: &A11yQuery) -> anyhow::Result<A11yTree> {
    let parent: HashMap<String, String> = std::env::vars().collect();
    let mut child_env = build_child_env(&parent, session_env);
    let limit = if query.limit == 0 { 200 } else { query.limit.min(500) };
    child_env.insert("BACKDESK_A11Y_LIMIT".into(), limit.to_string());
    if let Some(a) = &query.app {
        child_env.insert("BACKDESK_A11Y_APP".into(), a.clone());
    }
    if let Some(r) = &query.role {
        child_env.insert("BACKDESK_A11Y_ROLE".into(), r.clone());
    }
    if let Some(s) = &query.search {
        child_env.insert("BACKDESK_A11Y_SEARCH".into(), s.clone());
    }

    let mut cmd = Command::new("python3");
    cmd.arg("-c").arg(PY_INSPECTOR).env_clear().envs(&child_env);

    let out = tokio::time::timeout(Duration::from_secs(8), cmd.output())
        .await
        .context("AT-SPI inspection timed out")?
        .context("failed to spawn python3 for AT-SPI inspection")?;

    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&stdout)
            && let Some(msg) = v.get("error").and_then(|e| e.as_str())
        {
            bail!("{msg}");
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("AT-SPI inspection failed: {}", stderr.trim());
    }

    serde_json::from_str(&stdout).context("failed to parse AT-SPI JSON output")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_tree() {
        let raw = r#"{"apps":["foot"],"count":1,"elements":[{"app":"foot","name":"OK","role":"push button","states":["enabled"],"rect":{"x":10,"y":20,"w":80,"h":30},"center":[50,35]}]}"#;
        let tree: A11yTree = serde_json::from_str(raw).unwrap();
        assert_eq!(tree.count, 1);
        assert_eq!(tree.elements[0].center, [50, 35]);
    }
}
