//! 网页存在 localStorage 里的那些偏好（hub.theme、hub.selected、hub.project-module.<群> …），键名照抄 TS。
//! 进程内模式按 `data_dir/local-storage.json` 隔离存放（避免测试副本串读正式版偏好）；
//! 未调用 `init()`（如网关/只读模式）时回退 `%LOCALAPPDATA%\tongxi-gpui\local-storage.json`。

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

#[derive(Default)]
struct PrefsStore {
    path: Option<PathBuf>,
    cache: Option<BTreeMap<String, String>>,
}

static STORE: OnceLock<Mutex<PrefsStore>> = OnceLock::new();

fn store() -> &'static Mutex<PrefsStore> {
    STORE.get_or_init(|| Mutex::new(PrefsStore::default()))
}

fn default_file() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()))
        .join("tongxi-gpui")
        .join("local-storage.json")
}

fn resolve_path(st: &PrefsStore) -> PathBuf {
    st.path.clone().unwrap_or_else(default_file)
}

fn ensure_loaded(st: &mut PrefsStore) -> &mut BTreeMap<String, String> {
    if st.cache.is_none() {
        let path = resolve_path(st);
        let map = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<BTreeMap<String, String>>(&t).ok())
            .unwrap_or_default();
        st.cache = Some(map);
    }
    st.cache.as_mut().expect("prefs cache initialized")
}

fn flush(st: &PrefsStore) {
    let Some(map) = st.cache.as_ref() else {
        return;
    };
    let path = resolve_path(st);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(map) {
        let _ = std::fs::write(path, text);
    }
}

/// 绑定数据目录，把偏好文件隔离存到 `data_dir/local-storage.json`（G-006）。
pub fn init(data_dir: PathBuf) {
    let mut st = store().lock().unwrap_or_else(|e| e.into_inner());
    st.path = Some(data_dir.join("local-storage.json"));
    st.cache = None;
}

/// 返回当前生效的偏好文件路径。
#[allow(dead_code)]
pub fn current_path() -> PathBuf {
    let st = store().lock().unwrap_or_else(|e| e.into_inner());
    resolve_path(&st)
}

pub fn get(key: &str) -> Option<String> {
    let mut st = store().lock().unwrap_or_else(|e| e.into_inner());
    ensure_loaded(&mut st).get(key).cloned()
}

/// 只是偏好，存不下也照常用（和 TS 里 try { localStorage.setItem } catch {} 一样）。
pub fn set(key: &str, value: &str) {
    let mut st = store().lock().unwrap_or_else(|e| e.into_inner());
    let map = ensure_loaded(&mut st);
    if map.get(key).map(String::as_str) == Some(value) {
        return;
    }
    map.insert(key.to_string(), value.to_string());
    flush(&st);
}

/// 删除偏好键（对应 `localStorage.removeItem`，避免残留空字符串键，G-006）。
pub fn remove(key: &str) {
    let mut st = store().lock().unwrap_or_else(|e| e.into_inner());
    let removed = ensure_loaded(&mut st).remove(key).is_some();
    if removed {
        flush(&st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tongxi-gpui-prefs-test-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn prefs_isolated_by_data_dir_and_remove_deletes_key() {
        let dir_a = temp_dir("a");
        let dir_b = temp_dir("b");

        init(dir_a.clone());
        assert_eq!(current_path(), dir_a.join("local-storage.json"));
        set("hub.selected", "conv-a");
        set("hub.draft.1", "hello");
        assert_eq!(get("hub.selected").as_deref(), Some("conv-a"));

        // 切到另一个 data_dir 不应读到 dir_a 的值，也不会污染 dir_a。
        init(dir_b.clone());
        assert_eq!(current_path(), dir_b.join("local-storage.json"));
        assert_eq!(get("hub.selected"), None);
        set("hub.selected", "conv-b");
        assert_eq!(get("hub.selected").as_deref(), Some("conv-b"));

        // 切回 dir_a：数据完好；remove 后内存与磁盘均彻底移除键。
        init(dir_a.clone());
        assert_eq!(get("hub.selected").as_deref(), Some("conv-a"));
        remove("hub.selected");
        assert_eq!(get("hub.selected"), None);
        let raw = std::fs::read_to_string(dir_a.join("local-storage.json")).unwrap();
        assert!(!raw.contains("hub.selected"));
        assert!(raw.contains("hub.draft.1"));

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}
