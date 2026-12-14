//! Tauri 桌面壳实现：窗口、HUD、托盘唤起、快捷键查询与直接退出。

use tongxi_core::core::Core;
use tongxi_core::events::EventBus;
use tongxi_core::shell::Shell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::Manager;

const HUD_STATE_FILE: &str = "hud-window.json";
const HUD_WIDTH: f64 = 620.0;
const HUD_HEIGHT: f64 = 320.0;
/// HUD 最小宽高：与建窗时的 `min_inner_size` 一致（也是 Hermes 的 HUD_MIN_WIDTH/HEIGHT）。
const HUD_MIN_WIDTH: f64 = 380.0;
const HUD_MIN_HEIGHT: f64 = 160.0;
const HUD_BOTTOM_MARGIN: f64 = 72.0;

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct HudBounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// 主窗口最后一次没最小化时的位置、尺寸、是否最大化，收进托盘销毁后重建时照原样摆回去。
type MainBounds = (tauri::PhysicalPosition<i32>, tauri::PhysicalSize<u32>, bool);
static MAIN_BOUNDS: Mutex<Option<MainBounds>> = Mutex::new(None);

/// HUD 的全局快捷键：Ctrl+Shift+H（与 Hermes 的 HUD 快捷键一致）。
pub(crate) fn hud_shortcut() -> tauri_plugin_global_shortcut::Shortcut {
    tauri_plugin_global_shortcut::Shortcut::new(
        Some(
            tauri_plugin_global_shortcut::Modifiers::CONTROL
                | tauri_plugin_global_shortcut::Modifiers::SHIFT,
        ),
        tauri_plugin_global_shortcut::Code::KeyH,
    )
}

pub struct TauriShell {
    app: tauri::AppHandle,
    events: Arc<EventBus>,
    directory: PathBuf,
}

impl TauriShell {
    pub fn new(app: tauri::AppHandle, events: Arc<EventBus>, directory: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            app,
            events,
            directory,
        })
    }
}

impl Shell for TauriShell {
    /// 直接退出 Tauri 事件循环，绝不经由 `request_quit()`，免得自更新等路径卡住或双层等待。
    fn exit(&self, code: i32) {
        self.app.exit(code);
    }

    fn hud_shortcut_registered(&self) -> bool {
        use tauri_plugin_global_shortcut::GlobalShortcutExt;
        self.app.global_shortcut().is_registered(hud_shortcut())
    }

    fn main_window_hwnd(&self) -> isize {
        #[cfg(windows)]
        {
            self.app
                .get_webview_window("main")
                .and_then(|window| window.hwnd().ok())
                .map(|hwnd| hwnd.0 as isize)
                .unwrap_or(0)
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    fn set_hud_enabled(&self, enabled: bool) -> Result<bool, String> {
        if enabled {
            open_hud(&self.app, &self.events, &self.directory)
        } else {
            close_hud(&self.app, &self.events)
        }
    }

    fn set_hud_bounds(&self, x: f64, y: f64, width: f64, height: f64) -> Result<bool, String> {
        set_hud_bounds(&self.app, x, y, width, height)
    }
}

fn hud_bounds_path(data: &Path) -> PathBuf {
    data.join(HUD_STATE_FILE)
}

/// 读记忆坐标；文件缺失或损坏一律当作没有（不报错、不阻断开窗）。
fn read_hud_bounds(data: &Path) -> Option<HudBounds> {
    serde_json::from_str(&std::fs::read_to_string(hud_bounds_path(data)).ok()?).ok()
}

/// 记忆坐标至少要和某块显示器重叠 40px，否则视为「停在看不见的地方」。
fn hud_bounds_on_screen(app: &tauri::AppHandle, bounds: &HudBounds) -> bool {
    let (x, y) = (bounds.x, bounds.y);
    let (w, h) = (bounds.width as i32, bounds.height as i32);
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .any(|monitor| {
            let origin = monitor.position();
            let size = monitor.size();
            let (mx, my) = (origin.x, origin.y);
            let (mw, mh) = (size.width as i32, size.height as i32);
            x < mx + mw - 40 && x + w > mx + 40 && y < my + mh - 40 && y + h > my + 40
        })
}

/// 默认位置：鼠标所在显示器的下方居中，留 72px 底边距（Hermes 同款）。
fn default_hud_bounds(app: &tauri::AppHandle) -> HudBounds {
    let cursor = app.cursor_position().ok();
    let monitor = cursor
        .and_then(|point| {
            app.available_monitors().ok()?.into_iter().find(|monitor| {
                let origin = monitor.position();
                let size = monitor.size();
                let (px, py) = (point.x as i32, point.y as i32);
                px >= origin.x
                    && px < origin.x + size.width as i32
                    && py >= origin.y
                    && py < origin.y + size.height as i32
            })
        })
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return HudBounds {
            x: 0,
            y: 0,
            width: HUD_WIDTH as u32,
            height: HUD_HEIGHT as u32,
        };
    };
    let scale = monitor.scale_factor();
    let origin = monitor.position();
    let size = monitor.size();
    let width = ((HUD_WIDTH * scale) as u32).min(size.width);
    let height = ((HUD_HEIGHT * scale) as u32).min(size.height);
    HudBounds {
        x: origin.x + (size.width as i32 - width as i32) / 2,
        y: origin.y + size.height as i32 - height as i32 - (HUD_BOTTOM_MARGIN * scale) as i32,
        width,
        height,
    }
}

/// 开 HUD：已存在就前置；否则按记忆/默认坐标开，并收起主窗口。
/// 注意：调用方不能站在主线程事件循环里，否则 `build()` 会自锁。
fn open_hud(app: &tauri::AppHandle, events: &EventBus, directory: &Path) -> Result<bool, String> {
    if let Some(hud) = app.get_webview_window("hud") {
        let _ = hud.set_focus();
        return Ok(true);
    }
    let bounds = match read_hud_bounds(directory) {
        Some(saved) if hud_bounds_on_screen(app, &saved) => saved,
        _ => default_hud_bounds(app),
    };
    let hud =
        tauri::WebviewWindowBuilder::new(app, "hud", tauri::WebviewUrl::App("index.html".into()))
            .title("同席 HUD")
            // 交给网页处理文件拖放（输入框接收资源管理器拖入的文件）。
            .disable_drag_drop_handler()
            .inner_size(HUD_WIDTH, HUD_HEIGHT)
            .min_inner_size(380.0, 160.0)
            .decorations(false)
            .transparent(true)
            .resizable(false)
            .minimizable(false)
            .maximizable(false)
            .skip_taskbar(true)
            .shadow(false)
            .always_on_top(true)
            .visible(false)
            // 与主窗口同一个 WebView2 环境（同一数据目录）：共用 localStorage，调试端口也能看到它。
            .data_directory(directory.join("webview"))
            .build()
            .map_err(|_| "无法创建 HUD 窗口".to_string())?;
    let _ = hud.set_size(tauri::PhysicalSize::new(bounds.width, bounds.height));
    let _ = hud.set_position(tauri::PhysicalPosition::new(bounds.x, bounds.y));

    // 位置/尺寸变化就记下来（同一像素重复事件直接跳过）。事件里只用 payload，
    // 不再回调窗口方法 —— 那是在主线程事件循环里再往主线程派发，会自锁。
    let remembered = Arc::new(Mutex::new(bounds));
    let path = hud_bounds_path(directory);
    let state = remembered.clone();
    hud.on_window_event(move |event| {
        let mut next = *state.lock().unwrap_or_else(|error| error.into_inner());
        match event {
            tauri::WindowEvent::Moved(position) => {
                next.x = position.x;
                next.y = position.y;
            }
            tauri::WindowEvent::Resized(size) => {
                next.width = size.width;
                next.height = size.height;
            }
            _ => return,
        }
        let mut guard = state.lock().unwrap_or_else(|error| error.into_inner());
        if *guard == next {
            return;
        }
        *guard = next;
        if let Ok(text) = serde_json::to_string(&next) {
            let _ = std::fs::write(&path, text);
        }
    });

    if let Some(main) = app.get_webview_window("main") {
        let _ = main.hide();
    }
    events.emit("hud:active", &true);
    Ok(true)
}

/// 关 HUD：唯一的收尾路径（托盘、快捷键、HUD 自己的退出按钮都走这里）。
fn close_hud(app: &tauri::AppHandle, events: &EventBus) -> Result<bool, String> {
    if let Some(hud) = app.get_webview_window("hud") {
        hud.destroy().map_err(|_| "无法关闭 HUD 窗口".to_string())?;
    }
    focus_main_window(app);
    events.emit("hud:active", &false);
    Ok(false)
}

/// 按逻辑像素设置 HUD 窗口的位置与尺寸（前端算好绝对 bounds 交过来）。
///
/// 尺寸确实变了才临时打开 `resizable`：透明无边框窗口不能长期留着系统边缘热区，
/// 所以设完立刻关回去（Hermes 的 `hermes:hud:set-bounds` 同款做法）；尺寸没变就只挪位置。
fn set_hud_bounds(
    app: &tauri::AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<bool, String> {
    let Some(hud) = app.get_webview_window("hud") else {
        return Ok(false);
    };
    let width = width.max(HUD_MIN_WIDTH);
    let height = height.max(HUD_MIN_HEIGHT);
    // 当前尺寸是物理像素：把目标逻辑尺寸换算成物理再比，别拿逻辑和物理直接比。
    let scale = hud
        .scale_factor()
        .map_err(|_| "无法读取 HUD 缩放比例".to_string())?;
    let resizing = match hud.inner_size() {
        Ok(current) => {
            current.width != (width * scale).round() as u32
                || current.height != (height * scale).round() as u32
        }
        Err(_) => true,
    };
    if resizing {
        hud.set_resizable(true)
            .map_err(|_| "无法切换 HUD 缩放状态".to_string())?;
    }
    let applied = hud
        .set_position(tauri::LogicalPosition::new(x, y))
        .and_then(|()| {
            if resizing {
                hud.set_size(tauri::LogicalSize::new(width, height))
            } else {
                Ok(())
            }
        });
    if resizing {
        // 收尾必须关回去：失败也要关，别把热区留给用户。
        let _ = hud.set_resizable(false);
    }
    applied.map_err(|_| "无法设置 HUD 窗口位置与尺寸".to_string())?;
    Ok(true)
}

/// 建主窗口并挂事件：启动时建一次；收进托盘时整个销毁（WebView2 渲染进程长开会越涨越大，
/// 销毁才真正还内存），从托盘唤回再重建。草稿、选中的会话都在 localStorage 里，重建后照常恢复。
pub(crate) fn build_main_window(app: &tauri::AppHandle, directory: &Path) -> tauri::Result<()> {
    let window = tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
        .data_directory(directory.join("webview"))
        .build()?;
    if let Some((position, size, maximized)) = *MAIN_BOUNDS.lock().unwrap_or_else(|error| error.into_inner()) {
        let _ = window.set_size(size);
        let _ = window.set_position(position);
        if maximized {
            let _ = window.maximize();
        }
    }
    // 是否已最小化要问窗口本身；事件回调跑在主线程事件循环里，直接查询会自锁，挪到后台线程去问。
    let minimized = window.clone();
    let handle = app.clone();
    window.on_window_event(move |event| match event {
        tauri::WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Some(core) = handle.try_state::<Arc<Core>>() {
                core.request_quit();
            }
        }
        tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_) => {
            let window = minimized.clone();
            std::thread::spawn(move || {
                if window.is_minimized().unwrap_or(false) {
                    let _ = window.destroy();
                } else if let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) {
                    let maximized = window.is_maximized().unwrap_or(false);
                    let mut bounds = MAIN_BOUNDS.lock().unwrap_or_else(|error| error.into_inner());
                    match bounds.as_mut() {
                        // 最大化时只记下这一点，还原尺寸沿用最大化前那份。
                        Some(saved) if maximized => saved.2 = true,
                        _ => *bounds = Some((position, size, maximized)),
                    }
                }
            });
        }
        _ => {}
    });
    Ok(())
}

/// 把主窗口从托盘/最小化状态唤回前台（收进托盘时已销毁就重建）；托盘左键、托盘菜单与单实例重复启动共用这一条路径。
pub(crate) fn focus_main_window(app: &tauri::AppHandle) {
    if app.get_webview_window("main").is_none() {
        let Some(core) = app.try_state::<Arc<Core>>() else {
            return;
        };
        if let Err(error) = build_main_window(app, &core.directory) {
            eprintln!("重建主窗口失败：{error}");
            return;
        }
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Tauri 过渡期静态资源提供器：委托给 `AppHandle::asset_resolver()`，保持原 MIME 与路径语义不变。
pub struct TauriAssets(tauri::AppHandle);

impl TauriAssets {
    pub fn new(app: tauri::AppHandle) -> Arc<Self> {
        Arc::new(Self(app))
    }
}

impl tongxi_core::web_assets::AssetProvider for TauriAssets {
    fn get(&self, path: &str) -> Option<tongxi_core::web_assets::Asset> {
        let asset = self.0.asset_resolver().get(path.to_owned())?;
        Some(tongxi_core::web_assets::Asset {
            mime_type: static_mime(&asset.mime_type, path),
            bytes: std::borrow::Cow::Owned(asset.bytes),
        })
    }
}

fn static_mime(mime: &str, path: &str) -> &'static str {
    let base = mime.split(';').next().unwrap_or(mime).trim();
    match base {
        "text/html" => "text/html",
        "text/javascript" => "text/javascript",
        "application/javascript" => "application/javascript",
        "text/css" => "text/css",
        "application/json" => "application/json",
        "image/svg+xml" => "image/svg+xml",
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        "image/webp" => "image/webp",
        "image/gif" => "image/gif",
        "image/x-icon" => "image/x-icon",
        "image/vnd.microsoft.icon" => "image/vnd.microsoft.icon",
        "font/woff2" => "font/woff2",
        "font/woff" => "font/woff",
        "font/ttf" => "font/ttf",
        "application/font-woff" => "application/font-woff",
        "application/font-woff2" => "application/font-woff2",
        "application/wasm" => "application/wasm",
        "text/plain" => "text/plain",
        "text/xml" => "text/xml",
        "application/xml" => "application/xml",
        _ => match path.rsplit('.').next() {
            Some("html") => "text/html",
            Some("js" | "mjs") => "text/javascript",
            Some("css") => "text/css",
            Some("json") => "application/json",
            Some("svg") => "image/svg+xml",
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("webp") => "image/webp",
            Some("ico") => "image/x-icon",
            Some("woff2") => "font/woff2",
            Some("woff") => "font/woff",
            Some("ttf") => "font/ttf",
            Some("wasm") => "application/wasm",
            _ => "application/octet-stream",
        },
    }
}
