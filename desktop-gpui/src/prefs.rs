//! 网页存在 localStorage 里的那些偏好（hub.theme、hub.selected、hub.project-module.<群> …），键名照抄 TS。
//! 进程内模式按 `data_dir/local-storage.json` 隔离存放（避免测试副本串读正式版偏好）；
//! 未调用 `init()`（如网关/只读模式）时回退 `%LOCALAPPDATA%\tongxi-gpui\local-storage.json`。

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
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
    let path = data_dir.join("local-storage.json");
    let mut st = store().lock().unwrap_or_else(|e| e.into_inner());
    st.path = Some(path.clone());
    st.cache = None;
    // 从 Tauri 版（≤3.9.15）升上来的第一次启动：主题还在 WebView2 的 localStorage 里，搬过来；偏好文件已存在就不碰。
    if !path.exists() {
        if let Some(theme) = legacy_webview_theme(&data_dir) {
            ensure_loaded(&mut st).insert(crate::theme_picker::THEME_PREF_KEY.into(), theme);
            flush(&st);
        }
    }
}

/// 在 Tauri 版 WebView2 的 leveldb 原始字节里找最后一条 `{"id":"…","veil":N}`（和 tools/copy_db.py 同一办法）。
/// shortcut: 不解 snappy、不按序号比新旧，值被压碎或留有旧值时可能拿不到或拿到旧的；有人反馈主题丢了再换真正的 leveldb 读取。
fn legacy_webview_theme(data_dir: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Theme {
        id: String,
        veil: f64,
    }
    let dir = ["webview", "EBWebView", "Default", "Local Storage", "leveldb"]
        .iter()
        .fold(data_dir.to_path_buf(), |p, part| p.join(part));
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| matches!(p.extension().and_then(|x| x.to_str()), Some("ldb" | "log")))
        .collect();
    // .ldb 按文件号排，.log（最近的写入）放最后。
    files.sort_by_key(|p| (p.extension().is_some_and(|x| x == "log"), p.clone()));
    let needle = br#"{"id":""#;
    let mut last = None;
    for bytes in files.iter().filter_map(|p| std::fs::read(p).ok()) {
        for start in (0..bytes.len()).filter(|&i| bytes[i..].starts_with(needle)) {
            let tail = &bytes[start..bytes.len().min(start + 200)];
            let Some(end) = tail.iter().position(|&b| b == b'}') else { continue };
            if serde_json::from_slice::<Theme>(&tail[..=end]).is_ok() {
                last = std::str::from_utf8(&tail[..=end]).ok().map(String::from);
            }
        }
    }
    last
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

/// 测试专用隔离：偏好是进程级单例，谁先 `init()` 谁定路径。
/// 碰偏好的测试必须拿这把锁，并各自指向一次性临时目录；否则会读写真实用户目录
/// （`%LOCALAPPDATA%\tongxi-gpui\local-storage.json`）里的键，跨测试、跨运行互相污染。
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// 串行化碰偏好的测试（守卫持有到测试结束）。
    pub(crate) fn lock() -> MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tongxi-gpui-prefs-test-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// 把偏好指向一次性临时目录，Drop 时恢复原路径并删掉目录。
    pub(crate) struct IsolatedPrefs {
        _guard: MutexGuard<'static, ()>,
        previous: Option<PathBuf>,
        dir: PathBuf,
    }

    impl IsolatedPrefs {
        pub(crate) fn new(tag: &str) -> Self {
            let guard = lock();
            let dir = temp_dir(tag);
            let previous = {
                let mut st = store().lock().unwrap_or_else(|e| e.into_inner());
                let previous = st.path.clone();
                st.path = Some(dir.join("local-storage.json"));
                st.cache = None;
                previous
            };
            Self { _guard: guard, previous, dir }
        }

        pub(crate) fn dir(&self) -> &std::path::Path {
            &self.dir
        }
    }

    impl Drop for IsolatedPrefs {
        fn drop(&mut self) {
            let mut st = store().lock().unwrap_or_else(|e| e.into_inner());
            st.path = self.previous.take();
            st.cache = None;
            drop(st);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_isolated_by_data_dir_and_remove_deletes_key() {
        // 偏好是进程级单例：整段测试独占，两个 data_dir 都落在一次性临时目录里。
        let isolated = testing::IsolatedPrefs::new("switch");
        let dir_a = isolated.dir().join("a");
        let dir_b = isolated.dir().join("b");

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

        // 临时目录与路径由 IsolatedPrefs 的 Drop 恢复/清理。
    }

    #[test]
    fn first_init_takes_theme_from_tauri_webview_storage_once() {
        let isolated = testing::IsolatedPrefs::new("webview");
        let data = isolated.dir().join("data");
        let leveldb = data.join("webview").join("EBWebView").join("Default").join("Local Storage").join("leveldb");
        std::fs::create_dir_all(&leveldb).unwrap();
        std::fs::write(leveldb.join("000005.ldb"), b"\x01\r?theme\x01{\"id\":\"old\",\"veil\":30}\x00").unwrap();
        std::fs::write(leveldb.join("000009.log"), b"x{\"id\":\"n/a\"}\x01{\"id\":\"custom:ab\",\"veil\":93}{\"id\":").unwrap();

        init(data.clone());
        assert_eq!(get("hub.theme").as_deref(), Some(r#"{"id":"custom:ab","veil":93}"#));

        // 偏好文件已经有了，就不再从 WebView2 搬（用户在新版里改过的主题不被冲掉）。
        set("hub.theme", r#"{"id":"plain","veil":50}"#);
        init(data);
        assert_eq!(get("hub.theme").as_deref(), Some(r#"{"id":"plain","veil":50}"#));
    }
}
