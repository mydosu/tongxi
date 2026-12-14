//! 网页存在 localStorage 里的那些偏好（hub.theme、hub.selected、hub.project-module.<群> …），键名照抄 TS。
//! 新桌面版没有 WebView，存成 %LOCALAPPDATA%\tongxi-gpui\local-storage.json；tools/copy_db.py 会把 WebView 里现有的 hub.theme 迁过来。

use std::{collections::BTreeMap, path::PathBuf};

fn file() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into())).join("tongxi-gpui").join("local-storage.json")
}

pub fn get(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(file()).ok()?;
    let map: BTreeMap<String, String> = serde_json::from_str(&text).ok()?;
    map.get(key).cloned()
}

/// 只是偏好，存不下也照常用（和 TS 里 try { localStorage.setItem } catch {} 一样）。
pub fn set(key: &str, value: &str) {
    let path = file();
    let mut map: BTreeMap<String, String> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    map.insert(key.to_string(), value.to_string());
    if let Some(dir) = path.parent() { let _ = std::fs::create_dir_all(dir); }
    if let Ok(text) = serde_json::to_string_pretty(&map) { let _ = std::fs::write(path, text); }
}
