//! `app_settings.json` handling.
//!
//! The raw JSON map is preserved, known defaults are filled in, and only the
//! value that changed is written back - unknown keys survive a round-trip.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};

use super::paths::Paths;

pub mod keys {
    pub const CLOSE_TO_TRAY: &str = "close_to_tray";
    pub const START_WITH_WINDOWS: &str = "start_with_windows";
    pub const NOTIFY_PROBLEMS: &str = "notify_problems";
    pub const NOTIFY_HOPS: &str = "notify_hops";
    pub const NOTIFY_UPDATES: &str = "notify_updates";
    pub const DESKTOP_BRAND: &str = "desktop_brand";
    pub const OPENCODE_EXTRAS: &str = "opencode_extras";
    pub const HIDE_LIMIT_BANNER: &str = "hide_limit_banner";
    pub const AUTO_UPDATE: &str = "auto_update";
    pub const AUTO_TOR: &str = "auto_tor";
    pub const NEW_CHAT_ON_LIMIT: &str = "new_chat_on_limit";
    pub const LANGUAGE: &str = "language";
    /// Optional `provider/model` to continue a stuck chat on once when no
    /// fresh WARP address can be found. Empty means off.
    pub const FALLBACK_MODEL: &str = "fallback_model";
}

pub fn defaults() -> BTreeMap<&'static str, Value> {
    let mut map = BTreeMap::new();
    map.insert(keys::CLOSE_TO_TRAY, Value::Bool(true));
    map.insert(keys::START_WITH_WINDOWS, Value::Bool(true));
    map.insert(keys::NOTIFY_PROBLEMS, Value::Bool(true));
    map.insert(keys::NOTIFY_HOPS, Value::Bool(true));
    map.insert(keys::NOTIFY_UPDATES, Value::Bool(true));
    map.insert(keys::DESKTOP_BRAND, Value::Bool(true));
    map.insert(keys::OPENCODE_EXTRAS, Value::Bool(true));
    map.insert(keys::HIDE_LIMIT_BANNER, Value::Bool(true));
    map.insert(keys::AUTO_UPDATE, Value::Bool(true));
    map.insert(keys::AUTO_TOR, Value::Bool(true));
    map.insert(keys::NEW_CHAT_ON_LIMIT, Value::Bool(true));
    map.insert(keys::LANGUAGE, Value::String("auto".into()));
    map.insert(keys::FALLBACK_MODEL, Value::String(String::new()));
    map
}

#[derive(Clone, Debug)]
pub struct Settings {
    map: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            map: defaults()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = Self::default();
        if let Ok(text) = std::fs::read_to_string(Paths::settings())
            && let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(strip_bom(&text))
        {
            for (key, value) in raw {
                settings.map.insert(key, value);
            }
        }
        settings
    }

    pub fn boolean(&self, key: &str) -> bool {
        self.map
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                defaults()
                    .get(key)
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
    }

    #[allow(dead_code)] // used by the language switch later
    pub fn text(&self, key: &str) -> String {
        self.map
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }

    #[allow(dead_code)]
    pub fn raw(&self) -> &Map<String, Value> {
        &self.map
    }
}

/// Persist one setting, preserving every key we do not know about.
pub fn save(key: &str, value: Value) -> std::io::Result<()> {
    let path = Paths::settings();
    let mut map = read_map(&path).unwrap_or_default();
    map.insert(key.to_string(), value);
    write_map(&path, &map)
}

fn read_map(path: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Value>(strip_bom(&text)).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Windows editors and PowerShell can leave a UTF-8 BOM, which JSON parsers reject.
fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn write_map(path: &Path, map: &Map<String, Value>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(map.clone()))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text.as_bytes())?;
    // On Windows rename fails if the destination exists, so replace it first.
    let _ = std::fs::remove_file(path);
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_include_expected_keys() {
        let settings = Settings::default();
        assert!(settings.boolean(keys::CLOSE_TO_TRAY));
        assert!(settings.boolean(keys::AUTO_TOR));
        assert_eq!(settings.text(keys::LANGUAGE), "auto");
    }

    #[test]
    fn reads_utf8_bom() {
        let text = "\u{feff}{\"desktop_brand\":false}";
        let value: Value = serde_json::from_str(strip_bom(text)).unwrap();
        assert_eq!(value["desktop_brand"], Value::Bool(false));
    }
}
