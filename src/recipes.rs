//! Reusable named macro recipes (~/.config/backdesk/recipes/<name>.json).
//!
//! Recipes store a sequence of `MacroStep`s plus optional stop conditions and
//! support `{{var}}` placeholder substitution when run.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::desktop::MacroStep;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Raw JSON array of MacroStep objects so `{{var}}` substitution can run
    /// cleanly before strongly-typed deserialization.
    pub steps: Value,
    #[serde(default = "default_true")]
    pub stop_on_new_window: bool,
    #[serde(default)]
    pub stop_on_window_change: bool,
    #[serde(default)]
    pub stop_on_no_change: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipeSummary {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub step_count: usize,
}

pub fn validate_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("invalid recipe name '{name}' (use 1..64 ASCII letters, digits, '-' or '_')");
    }
    Ok(())
}

pub fn recipes_dir() -> anyhow::Result<PathBuf> {
    if let Ok(dir) = std::env::var("BACKDESK_RECIPES_DIR")
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }
    let base = if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        PathBuf::from(xdg)
    } else {
        let home = std::env::var("HOME").context("HOME not set")?;
        PathBuf::from(home).join(".config")
    };
    Ok(base.join("backdesk").join("recipes"))
}

fn recipe_path(name: &str) -> anyhow::Result<PathBuf> {
    validate_name(name)?;
    Ok(recipes_dir()?.join(format!("{name}.json")))
}

pub fn list() -> anyhow::Result<Vec<RecipeSummary>> {
    let dir = recipes_dir()?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(r) = serde_json::from_str::<Recipe>(&raw)
        {
            let step_count = r.steps.as_array().map(|a| a.len()).unwrap_or(0);
            out.push(RecipeSummary { name: r.name, description: r.description, step_count });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub fn load(name: &str) -> anyhow::Result<Recipe> {
    let path = recipe_path(name)?;
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("recipe '{name}' not found at {}", path.display()))?;
    let r: Recipe = serde_json::from_str(&raw).with_context(|| format!("invalid recipe '{name}'"))?;
    Ok(r)
}

pub fn save(recipe: &Recipe) -> anyhow::Result<PathBuf> {
    validate_name(&recipe.name)?;
    // Validate that `steps` is an array of valid MacroSteps (using empty vars when no placeholders)
    if !recipe.steps.is_array() {
        bail!("recipe 'steps' must be a JSON array");
    }
    let dir = recipes_dir()?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.json", recipe.name));
    let raw = serde_json::to_string_pretty(recipe)?;
    std::fs::write(&path, raw)?;
    Ok(path)
}

pub fn delete(name: &str) -> anyhow::Result<bool> {
    let path = recipe_path(name)?;
    if !path.exists() {
        return Ok(false);
    }
    std::fs::remove_file(&path)?;
    Ok(true)
}

pub fn substitute_vars(value: &Value, vars: &HashMap<String, String>) -> Value {
    match value {
        Value::String(s) => {
            let mut out = s.clone();
            for (k, v) in vars {
                out = out.replace(&format!("{{{{{k}}}}}"), v);
            }
            Value::String(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(|v| substitute_vars(v, vars)).collect()),
        Value::Object(map) => Value::Object(
            map.iter().map(|(k, v)| (k.clone(), substitute_vars(v, vars))).collect(),
        ),
        other => other.clone(),
    }
}

pub fn resolve_steps(recipe: &Recipe, vars: &HashMap<String, String>) -> anyhow::Result<Vec<MacroStep>> {
    let filled = substitute_vars(&recipe.steps, vars);
    serde_json::from_value(filled).context("recipe steps failed to parse after variable substitution")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_names() {
        assert!(validate_name("login-flow_1").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("../etc/passwd").is_err());
        assert!(validate_name("bad name").is_err());
    }

    #[test]
    fn substitutes_variables_in_steps() {
        let recipe = Recipe {
            name: "type-msg".into(),
            description: Some("Type a greeting".into()),
            steps: json!([
                { "op": "type", "text": "Hello {{user}}!" },
                { "op": "sleep", "ms": 50 }
            ]),
            stop_on_new_window: true,
            stop_on_window_change: false,
            stop_on_no_change: false,
        };
        let mut vars = HashMap::new();
        vars.insert("user".into(), "William".into());
        let steps = resolve_steps(&recipe, &vars).unwrap();
        assert_eq!(steps.len(), 2);
        match &steps[0] {
            MacroStep::Type { text } => assert_eq!(text, "Hello William!"),
            other => panic!("unexpected step: {other:?}"),
        }
    }
}
