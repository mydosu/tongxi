//! HUD 独立悬浮窗：置顶无边框紧凑窗口、几何记忆 (`hud-window.json`)、显示器越界校验、
//! 开关时隐藏/唤回主窗口并广播 `hud:active`，以及快捷对话/切换会话/返回主窗口视图。

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use gpui_kit::{
    component::input::{InputEvent, Textarea, TextareaState},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::json;
use tongxi_core::core::Core;

use crate::chat;
use crate::data::{self, Attachment};
use crate::gpui_shell::GpuiShell;
use crate::md;
use crate::snapshot;
use crate::team;
use crate::thumb;
use crate::transport::invoke;
use crate::types::ConversationDetail;
use crate::ui::{self, icon, LINE, SANS};
use crate::Hub;

pub const HUD_STATE_FILE: &str = "hud-window.json";
pub const HUD_WIDTH: f64 = 620.0;
pub const HUD_HEIGHT: f64 = 320.0;
pub const HUD_MIN_WIDTH: f64 = 380.0;
pub const HUD_MIN_HEIGHT: f64 = 160.0;
pub const HUD_BOTTOM_MARGIN: f64 = 72.0;
pub const HUD_MIN_VISIBLE_OVERLAP: i32 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HudBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

pub fn hud_bounds_path(data_dir: &Path) -> PathBuf {
    data_dir.join(HUD_STATE_FILE)
}

/// 读记忆坐标；文件缺失或损坏一律返回 `None`（不报错、不阻断开窗）。
pub fn read_hud_bounds(data_dir: &Path) -> Option<HudBounds> {
    let text = std::fs::read_to_string(hud_bounds_path(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_hud_bounds(data_dir: &Path, bounds: &HudBounds) {
    if let Some(parent) = hud_bounds_path(data_dir).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(bounds) {
        let _ = std::fs::write(hud_bounds_path(data_dir), text);
    }
}

/// 记忆坐标至少要和某块显示器在横纵方向各重叠 40px，否则视为越界。
pub fn hud_bounds_on_monitors(bounds: &HudBounds, monitors: &[MonitorRect]) -> bool {
    let (x, y) = (bounds.x, bounds.y);
    let (w, h) = (bounds.width as i32, bounds.height as i32);
    if w <= 0 || h <= 0 {
        return false;
    }
    monitors.iter().any(|monitor| {
        let (mx, my) = (monitor.x, monitor.y);
        let (mw, mh) = (monitor.width as i32, monitor.height as i32);
        x < mx + mw - HUD_MIN_VISIBLE_OVERLAP
            && x + w > mx + HUD_MIN_VISIBLE_OVERLAP
            && y < my + mh - HUD_MIN_VISIBLE_OVERLAP
            && y + h > my + HUD_MIN_VISIBLE_OVERLAP
    })
}

/// 默认位置：鼠标所在显示器（回退主屏）下方居中，留 72px 底边距。
pub fn default_hud_bounds(monitors: &[MonitorRect], cursor: Option<(i32, i32)>) -> HudBounds {
    let monitor = cursor
        .and_then(|(px, py)| {
            monitors.iter().find(|m| {
                px >= m.x
                    && px < m.x + m.width as i32
                    && py >= m.y
                    && py < m.y + m.height as i32
            })
        })
        .or_else(|| monitors.first());

    let Some(monitor) = monitor else {
        return HudBounds {
            x: 0,
            y: 0,
            width: HUD_WIDTH as u32,
            height: HUD_HEIGHT as u32,
        };
    };
    let scale = if monitor.scale > 0.0 { monitor.scale } else { 1.0 };
    let width = ((HUD_WIDTH * scale).round() as u32).min(monitor.width);
    let height = ((HUD_HEIGHT * scale).round() as u32).min(monitor.height);
    HudBounds {
        x: monitor.x + (monitor.width as i32 - width as i32) / 2,
        y: monitor.y + monitor.height as i32 - height as i32 - (HUD_BOTTOM_MARGIN * scale).round() as i32,
        width,
        height,
    }
}

pub fn resolve_hud_bounds(
    data_dir: &Path,
    monitors: &[MonitorRect],
    cursor: Option<(i32, i32)>,
) -> HudBounds {
    match read_hud_bounds(data_dir) {
        Some(saved) if hud_bounds_on_monitors(&saved, monitors) => {
            let scale = monitor_scale_for(&saved, monitors);
            let min_w = (HUD_MIN_WIDTH * scale).round() as u32;
            let min_h = (HUD_MIN_HEIGHT * scale).round() as u32;
            HudBounds {
                x: saved.x,
                y: saved.y,
                width: saved.width.max(min_w),
                height: saved.height.max(min_h),
            }
        }
        _ => default_hud_bounds(monitors, cursor),
    }
}

fn monitor_scale_for(bounds: &HudBounds, monitors: &[MonitorRect]) -> f64 {
    let cx = bounds.x + (bounds.width as i32) / 2;
    let cy = bounds.y + (bounds.height as i32) / 2;
    monitors
        .iter()
        .find(|m| {
            cx >= m.x && cx < m.x + m.width as i32 && cy >= m.y && cy < m.y + m.height as i32
        })
        .or_else(|| monitors.first())
        .map(|m| if m.scale > 0.0 { m.scale } else { 1.0 })
        .unwrap_or(1.0)
}

#[cfg(windows)]
fn query_monitors_and_cursor() -> (Vec<MonitorRect>, Option<(i32, i32)>) {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, MONITORINFOF_PRIMARY};

    #[derive(Default)]
    struct Collect {
        primary: Option<MonitorRect>,
        others: Vec<MonitorRect>,
    }

    unsafe extern "system" fn enum_proc(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let collect = &mut *(lparam as *mut Collect);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let scale = if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0
                && dpi_x > 0
            {
                dpi_x as f64 / 96.0
            } else {
                1.0
            };
            let rc = info.rcMonitor;
            let rect = MonitorRect {
                x: rc.left,
                y: rc.top,
                width: (rc.right - rc.left).max(0) as u32,
                height: (rc.bottom - rc.top).max(0) as u32,
                scale,
            };
            if (info.dwFlags & MONITORINFOF_PRIMARY) != 0 {
                collect.primary = Some(rect);
            } else {
                collect.others.push(rect);
            }
        }
        1
    }

    let mut collect = Collect::default();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_proc),
            &mut collect as *mut Collect as LPARAM,
        );
    }
    let mut monitors = Vec::new();
    if let Some(p) = collect.primary {
        monitors.push(p);
    }
    monitors.extend(collect.others);

    let mut pt = POINT { x: 0, y: 0 };
    let cursor = if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some((pt.x, pt.y))
    } else {
        None
    };
    (monitors, cursor)
}

#[cfg(not(windows))]
fn query_monitors_and_cursor() -> (Vec<MonitorRect>, Option<(i32, i32)>) {
    (
        vec![MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale: 1.0,
        }],
        None,
    )
}

#[cfg(windows)]
fn read_window_rect(hwnd: isize) -> Option<HudBounds> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindow};
    if hwnd == 0 {
        return None;
    }
    unsafe {
        let hwnd = hwnd as *mut _;
        if IsWindow(hwnd) == 0 {
            return None;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return None;
        }
        Some(HudBounds {
            x: rect.left,
            y: rect.top,
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        })
    }
}

#[cfg(windows)]
fn apply_window_pos(hwnd: isize, x: i32, y: i32, width: i32, height: i32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsWindow, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE,
    };
    if hwnd == 0 {
        return;
    }
    unsafe {
        let hwnd = hwnd as *mut _;
        if IsWindow(hwnd) != 0 {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width.max(1),
                height.max(1),
                SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(windows)]
fn apply_skip_taskbar(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, IsWindow, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_APPWINDOW,
        WS_EX_TOOLWINDOW,
    };
    if hwnd == 0 {
        return;
    }
    unsafe {
        let hwnd = hwnd as *mut _;
        if IsWindow(hwnd) == 0 {
            return;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (ex | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize);
        if next != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

#[cfg(not(windows))]
fn apply_skip_taskbar(_hwnd: isize) {}

fn current_cursor_pos() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut pt) } != 0 {
            return Some((pt.x, pt.y));
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeDir {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

/// 八向缩放边界计算：保持对边固定，并限制不小于最小逻辑宽高（`380×160 * scale`）（G-010）。
pub fn compute_resize_bounds(
    start: HudBounds,
    dir: ResizeDir,
    dx_px: i32,
    dy_px: i32,
    scale: f64,
) -> HudBounds {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let min_w = (HUD_MIN_WIDTH * scale).round() as i32;
    let min_h = (HUD_MIN_HEIGHT * scale).round() as i32;
    let start_w = start.width as i32;
    let start_h = start.height as i32;

    let (x, width) = match dir {
        ResizeDir::W | ResizeDir::NW | ResizeDir::SW => {
            let right = start.x + start_w;
            let new_w = (start_w - dx_px).max(min_w);
            (right - new_w, new_w as u32)
        }
        ResizeDir::E | ResizeDir::NE | ResizeDir::SE => {
            let new_w = (start_w + dx_px).max(min_w);
            (start.x, new_w as u32)
        }
        ResizeDir::N | ResizeDir::S => (start.x, start.width),
    };

    let (y, height) = match dir {
        ResizeDir::N | ResizeDir::NE | ResizeDir::NW => {
            let bottom = start.y + start_h;
            let new_h = (start_h - dy_px).max(min_h);
            (bottom - new_h, new_h as u32)
        }
        ResizeDir::S | ResizeDir::SE | ResizeDir::SW => {
            let new_h = (start_h + dy_px).max(min_h);
            (start.y, new_h as u32)
        }
        ResizeDir::E | ResizeDir::W => (start.y, start.height),
    };

    HudBounds { x, y, width, height }
}

// ---------------- 运行时控制 ----------------

enum HudCommand {
    SetEnabled(bool, std::sync::mpsc::SyncSender<Result<bool, String>>),
    SetBounds(f64, f64, f64, f64, std::sync::mpsc::SyncSender<Result<bool, String>>),
}

struct HudRuntime {
    core: Arc<Core>,
    shell: Arc<GpuiShell>,
    hub: WeakEntity<Hub>,
    data_dir: PathBuf,
    hud_window: Option<AnyWindowHandle>,
    hud_hwnd: isize,
    remembered: Arc<Mutex<Option<HudBounds>>>,
}

#[derive(Clone)]
struct HudGlobal {
    runtime: Rc<RefCell<HudRuntime>>,
}

impl Global for HudGlobal {}

/// 在 GPUI 主线程安装 HUD 管理器并注册 `GpuiShell::set_hud_hooks`。
pub fn install(
    core: Arc<Core>,
    shell: Arc<GpuiShell>,
    hub: WeakEntity<Hub>,
    cx: &mut App,
) {
    let data_dir = core.directory.clone();
    let runtime = Rc::new(RefCell::new(HudRuntime {
        core: Arc::clone(&core),
        shell: Arc::clone(&shell),
        hub,
        data_dir,
        hud_window: None,
        hud_hwnd: 0,
        remembered: Arc::new(Mutex::new(None)),
    }));
    cx.set_global(HudGlobal {
        runtime: Rc::clone(&runtime),
    });

    let (tx, mut rx) = futures::channel::mpsc::unbounded::<HudCommand>();
    let main_thread = std::thread::current().id();
    let loop_runtime = Rc::clone(&runtime);
    cx.spawn(async move |cx| {
        while let Some(cmd) = rx.next().await {
            match cmd {
                HudCommand::SetEnabled(enabled, reply) => {
                    let res = if enabled {
                        let task = cx.update(|cx| open_hud(&loop_runtime, cx));
                        match task {
                            Ok(Some(task)) => match task.await {
                                Ok(_) => Ok(true),
                                Err(err) => Err(err),
                            },
                            Ok(None) => Ok(true),
                            Err(err) => Err(err),
                        }
                    } else {
                        cx.update(|cx| close_hud(&loop_runtime, cx))
                    };
                    let _ = reply.send(res);
                }
                HudCommand::SetBounds(x, y, w, h, reply) => {
                    let res = cx.update(|cx| set_hud_bounds_on_app(&loop_runtime, x, y, w, h, cx));
                    let _ = reply.send(res);
                }
            }
        }
    })
    .detach();

    let tx_enabled = tx.clone();
    let tx_bounds = tx;
    shell.set_hud_hooks(
        move |enabled| {
            let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
            tx_enabled
                .unbounded_send(HudCommand::SetEnabled(enabled, reply_tx))
                .map_err(|_| "HUD 事件循环已关闭".to_string())?;
            if std::thread::current().id() == main_thread {
                // 避免在主线程同步等待自己造成自锁：UI 侧优先直接调 hud::toggle_hud / close_and_focus_main。
                return Ok(enabled);
            }
            reply_rx
                .recv_timeout(Duration::from_secs(3))
                .map_err(|_| "等待 HUD 窗口响应超时".to_string())?
        },
        move |x, y, width, height| {
            let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
            tx_bounds
                .unbounded_send(HudCommand::SetBounds(x, y, width, height, reply_tx))
                .map_err(|_| "HUD 事件循环已关闭".to_string())?;
            if std::thread::current().id() == main_thread {
                return Ok(true);
            }
            reply_rx
                .recv_timeout(Duration::from_secs(3))
                .map_err(|_| "等待 HUD 窗口调整超时".to_string())?
        },
    );
}

pub fn is_hud_open(cx: &App) -> bool {
    let Some(global) = cx.try_global::<HudGlobal>() else {
        return false;
    };
    let rt = global.runtime.borrow();
    rt.hud_window
        .is_some_and(|handle| cx.windows().iter().any(|w| *w == handle))
}

pub fn toggle_hud(core: &Arc<Core>, _shell: &Arc<GpuiShell>, cx: &mut App) {
    let next = !is_hud_open(cx);
    if let Some(global) = cx.try_global::<HudGlobal>().cloned() {
        let _ = set_hud_enabled_on_app(&global.runtime, next, cx);
    } else {
        let _ = core.events.emit("hud:active", &false);
    }
}

pub fn close_and_focus_main(_core: &Arc<Core>, shell: &Arc<GpuiShell>, cx: &mut App) {
    if let Some(global) = cx.try_global::<HudGlobal>().cloned() {
        let _ = set_hud_enabled_on_app(&global.runtime, false, cx);
    } else {
        shell.focus_main_window();
    }
}

pub fn set_hud_enabled(enabled: bool, cx: &mut App) -> Result<bool, String> {
    let Some(global) = cx.try_global::<HudGlobal>().cloned() else {
        return Err("HUD 控制器尚未初始化".into());
    };
    set_hud_enabled_on_app(&global.runtime, enabled, cx)
}

fn set_hud_enabled_on_app(
    runtime: &Rc<RefCell<HudRuntime>>,
    enabled: bool,
    cx: &mut App,
) -> Result<bool, String> {
    if enabled {
        if let Some(task) = open_hud(runtime, cx)? {
            task.detach();
        }
        Ok(true)
    } else {
        close_hud(runtime, cx)
    }
}

fn open_hud(
    runtime: &Rc<RefCell<HudRuntime>>,
    cx: &mut App,
) -> Result<Option<Task<Result<(), String>>>, String> {
    if let Some(existing) = runtime.borrow().hud_window {
        if existing
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            return Ok(None);
        }
        runtime.borrow_mut().hud_window = None;
        runtime.borrow_mut().hud_hwnd = 0;
    }

    let (data_dir, hub, shell, core, remembered) = {
        let rt = runtime.borrow();
        (
            rt.data_dir.clone(),
            rt.hub.clone(),
            Arc::clone(&rt.shell),
            Arc::clone(&rt.core),
            Arc::clone(&rt.remembered),
        )
    };

    let (monitors, cursor) = query_monitors_and_cursor();
    let bounds = resolve_hud_bounds(&data_dir, &monitors, cursor);
    *remembered.lock().unwrap_or_else(|e| e.into_inner()) = Some(bounds);

    let scale = monitor_scale_for(&bounds, &monitors);
    let display_id = pick_gpui_display(&bounds, scale, cx);
    let logical_bounds = Bounds {
        origin: point(
            px((bounds.x as f64 / scale) as f32),
            px((bounds.y as f64 / scale) as f32),
        ),
        size: size(
            px((bounds.width as f64 / scale).max(HUD_MIN_WIDTH) as f32),
            px((bounds.height as f64 / scale).max(HUD_MIN_HEIGHT) as f32),
        ),
    };

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(logical_bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("同席 HUD".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        display_id,
        window_background: WindowBackgroundAppearance::Transparent,
        window_min_size: Some(size(px(HUD_MIN_WIDTH as f32), px(HUD_MIN_HEIGHT as f32))),
        ..Default::default()
    };

    let runtime_for_win = Rc::clone(runtime);
    let shell_for_close = Arc::clone(&shell);
    let shell_for_open = Arc::clone(&shell);
    let core_for_open = Arc::clone(&core);
    let data_dir_for_view = data_dir.clone();
    let remembered_for_view = Arc::clone(&remembered);

    let open_task = gpui_kit::open_window(options, cx, move |window, cx| {
        let hwnd = crate::extract_win32_hwnd(window);
        #[cfg(windows)]
        {
            apply_window_pos(
                hwnd,
                bounds.x,
                bounds.y,
                bounds.width as i32,
                bounds.height as i32,
            );
            apply_skip_taskbar(hwnd);
        }
        {
            let mut rt = runtime_for_win.borrow_mut();
            rt.hud_window = Some(window.window_handle());
            rt.hud_hwnd = hwnd;
        }
        let rt_close = Rc::clone(&runtime_for_win);
        window.on_window_should_close(cx, move |_, _| {
            if shell_for_close.is_exiting() {
                true
            } else {
                let (core, shell) = {
                    let mut rt = rt_close.borrow_mut();
                    rt.hud_hwnd = 0;
                    rt.hud_window = None;
                    (Arc::clone(&rt.core), Arc::clone(&rt.shell))
                };
                shell.focus_main_window();
                core.events.emit("hud:active", &false);
                true
            }
        });
        shell_for_open.hide_main_window();
        core_for_open.events.emit("hud:active", &true);
        cx.new(|cx| HudView::new(hub, data_dir_for_view, remembered_for_view, hwnd, window, cx))
    });

    let rt_after = Rc::clone(runtime);
    let wrapped = cx.spawn(async move |_| match open_task.await {
        Ok((handle, _)) => {
            rt_after.borrow_mut().hud_window = Some(handle);
            Ok(())
        }
        Err(_) => Err("无法创建 HUD 窗口".to_string()),
    });
    Ok(Some(wrapped))
}

fn close_hud(runtime: &Rc<RefCell<HudRuntime>>, cx: &mut App) -> Result<bool, String> {
    let (handle, core, shell) = {
        let mut rt = runtime.borrow_mut();
        rt.hud_hwnd = 0;
        (rt.hud_window.take(), Arc::clone(&rt.core), Arc::clone(&rt.shell))
    };
    let had_window = handle.is_some();
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| {
            window.remove_window();
        });
    }
    if had_window {
        shell.focus_main_window();
        core.events.emit("hud:active", &false);
    }
    Ok(false)
}

fn set_hud_bounds_on_app(
    runtime: &Rc<RefCell<HudRuntime>>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    cx: &mut App,
) -> Result<bool, String> {
    let (handle, hwnd, data_dir, remembered) = {
        let rt = runtime.borrow();
        (
            rt.hud_window,
            rt.hud_hwnd,
            rt.data_dir.clone(),
            Arc::clone(&rt.remembered),
        )
    };
    let Some(handle) = handle else {
        return Ok(false);
    };
    let width = width.max(HUD_MIN_WIDTH);
    let height = height.max(HUD_MIN_HEIGHT);
    let mut updated_physical = None;
    let res = handle.update(cx, |_, window, _| {
        let scale = window.scale_factor() as f64;
        let px_x = (x * scale).round() as i32;
        let px_y = (y * scale).round() as i32;
        let px_w = (width * scale).round() as u32;
        let px_h = (height * scale).round() as u32;
        window.resize(size(px(width as f32), px(height as f32)));
        #[cfg(windows)]
        apply_window_pos(hwnd, px_x, px_y, px_w as i32, px_h as i32);
        updated_physical = Some(HudBounds {
            x: px_x,
            y: px_y,
            width: px_w,
            height: px_h,
        });
    });
    if res.is_err() {
        return Ok(false);
    }
    if let Some(b) = updated_physical {
        *remembered.lock().unwrap_or_else(|e| e.into_inner()) = Some(b);
        write_hud_bounds(&data_dir, &b);
    }
    Ok(true)
}

fn pick_gpui_display(bounds: &HudBounds, scale: f64, cx: &App) -> Option<DisplayId> {
    let center_lx = (bounds.x as f64 + bounds.width as f64 / 2.0) / scale;
    let center_ly = (bounds.y as f64 + bounds.height as f64 / 2.0) / scale;
    let displays = cx.displays();
    displays
        .iter()
        .find(|d| {
            let b = d.bounds();
            let left = f32::from(b.origin.x) as f64;
            let top = f32::from(b.origin.y) as f64;
            let right = left + f32::from(b.size.width) as f64;
            let bottom = top + f32::from(b.size.height) as f64;
            center_lx >= left && center_lx < right && center_ly >= top && center_ly < bottom
        })
        .map(|d| d.id())
        .or_else(|| cx.primary_display().map(|d| d.id()))
}

// ---------------- HUD 视图 ----------------

struct HudRichMessage {
    own: bool,
    body: String,
    thought: String,
    tool_count: usize,
    last_tool: Option<String>,
    attachments: Vec<Attachment>,
}

struct HudModelContext {
    conv_id: String,
    agent_id: String,
    agent_name: String,
    current_model: Option<String>,
    current_effort: Option<String>,
    default_model: Option<String>,
    models: Vec<crate::types::ModelOption>,
}

struct ResizeDragState {
    dir: ResizeDir,
    start_cursor: (i32, i32),
    start_bounds: HudBounds,
    scale: f64,
}

struct BarDragState {
    start_cursor: (i32, i32),
    start_bounds: HudBounds,
}

const EFFORT_LABELS: [(&str, &str); 9] = [
    ("none", "关闭思考"),
    ("off", "关闭思考"),
    ("minimal", "最少"),
    ("low", "低"),
    ("medium", "中"),
    ("high", "高"),
    ("xhigh", "很高"),
    ("max", "最大"),
    ("ultra", "Ultra"),
];

pub struct HudView {
    hub: WeakEntity<Hub>,
    data_dir: PathBuf,
    remembered: Arc<Mutex<Option<HudBounds>>>,
    hwnd: isize,
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
    switcher_open: bool,
    model_open: bool,
    focused: bool,
    expanded_thoughts: HashSet<usize>,
    last_conv_key: String,
    last_msg_count: usize,
    resize_drag: Option<ResizeDragState>,
    bar_drag: Option<BarDragState>,
    _subscriptions: Vec<Subscription>,
}

impl HudView {
    fn new(
        hub: WeakEntity<Hub>,
        data_dir: PathBuf,
        remembered: Arc<Mutex<Option<HudBounds>>>,
        hwnd: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入消息，Enter 发送…")
                .submit_on_enter(true)
        });

        let mut subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => {
                    let mods = window.modifiers();
                    if !mods.control && !mods.alt && !mods.platform && !mods.function {
                        this.submit(window, cx);
                    }
                }
                InputEvent::Focus => {
                    this.focused = true;
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.focused = false;
                    cx.notify();
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.observe_window_bounds(window, |this, window, _| {
                this.persist_bounds(window);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.focused = window.is_window_active();
                if !this.focused {
                    this.resize_drag = None;
                    this.bar_drag = None;
                }
                cx.notify();
            }),
        ];

        if let Some(hub_entity) = hub.upgrade() {
            subscriptions.push(cx.observe(&hub_entity, |_, _, cx| cx.notify()));
        }

        Self {
            hub,
            data_dir,
            remembered,
            hwnd,
            input,
            scroll: ScrollHandle::new(),
            switcher_open: false,
            model_open: false,
            focused: true,
            expanded_thoughts: HashSet::new(),
            last_conv_key: String::new(),
            last_msg_count: 0,
            resize_drag: None,
            bar_drag: None,
            _subscriptions: subscriptions,
        }
    }

    fn current_bounds(&self, window: &Window) -> HudBounds {
        #[cfg(windows)]
        if let Some(b) = read_window_rect(self.hwnd) {
            return b;
        }
        let b = window.bounds();
        let s = window.scale_factor();
        HudBounds {
            x: (f32::from(b.origin.x) * s).round() as i32,
            y: (f32::from(b.origin.y) * s).round() as i32,
            width: (f32::from(b.size.width) * s).round().max(1.0) as u32,
            height: (f32::from(b.size.height) * s).round().max(1.0) as u32,
        }
    }

    fn persist_bounds(&self, window: &Window) {
        let next = self.current_bounds(window);
        let mut guard = self.remembered.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref() == Some(&next) {
            return;
        }
        *guard = Some(next);
        write_hud_bounds(&self.data_dir, &next);
    }

    fn begin_resize(&mut self, dir: ResizeDir, window: &Window) {
        let Some(start_cursor) = current_cursor_pos() else {
            return;
        };
        let start_bounds = self.current_bounds(window);
        self.bar_drag = None;
        self.resize_drag = Some(ResizeDragState {
            dir,
            start_cursor,
            start_bounds,
            scale: window.scale_factor() as f64,
        });
    }

    fn begin_bar_drag(&mut self, window: &Window) {
        if self.resize_drag.is_some() {
            return;
        }
        let Some(start_cursor) = current_cursor_pos() else {
            return;
        };
        self.bar_drag = Some(BarDragState {
            start_cursor,
            start_bounds: self.current_bounds(window),
        });
    }

    fn handle_mouse_move(&mut self, _window: &Window, cx: &mut Context<Self>) {
        if let Some(drag) = &self.resize_drag {
            if let Some((cx_pos, cy_pos)) = current_cursor_pos() {
                let next = compute_resize_bounds(
                    drag.start_bounds,
                    drag.dir,
                    cx_pos - drag.start_cursor.0,
                    cy_pos - drag.start_cursor.1,
                    drag.scale,
                );
                #[cfg(windows)]
                apply_window_pos(
                    self.hwnd,
                    next.x,
                    next.y,
                    next.width as i32,
                    next.height as i32,
                );
                *self.remembered.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
                self.scroll.scroll_to_bottom();
                cx.notify();
            }
            return;
        }
        if let Some(drag) = &self.bar_drag {
            if let Some((cx_pos, cy_pos)) = current_cursor_pos() {
                let nx = drag.start_bounds.x + (cx_pos - drag.start_cursor.0);
                let ny = drag.start_bounds.y + (cy_pos - drag.start_cursor.1);
                let next = HudBounds {
                    x: nx,
                    y: ny,
                    width: drag.start_bounds.width,
                    height: drag.start_bounds.height,
                };
                #[cfg(windows)]
                apply_window_pos(
                    self.hwnd,
                    next.x,
                    next.y,
                    next.width as i32,
                    next.height as i32,
                );
                *self.remembered.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
            }
        }
    }

    fn end_window_drag(&mut self, window: &Window) {
        if self.resize_drag.take().is_some() || self.bar_drag.take().is_some() {
            let bounds = self.current_bounds(window);
            *self.remembered.lock().unwrap_or_else(|e| e.into_inner()) = Some(bounds);
            write_hud_bounds(&self.data_dir, &bounds);
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let Some(hub) = self.hub.upgrade() else {
            return;
        };
        let result = hub.update(cx, |hub, cx| hub.send_from_hud(text, cx));
        match result {
            Ok(()) => {
                self.input.update(cx, |s, cx| s.set_value("", window, cx));
                self.scroll.scroll_to_bottom();
            }
            Err(err) => {
                let _ = hub.update(cx, |hub, cx| hub.toast(err, true, cx));
            }
        }
    }

    fn apply_session_settings(
        &mut self,
        conv_id: String,
        agent_id: String,
        model: Option<String>,
        effort: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(hub) = self.hub.upgrade() else {
            return;
        };
        self.model_open = false;
        cx.notify();
        let task = invoke::<ConversationDetail>(
            cx,
            "set_session_settings",
            json!({
                "id": conv_id,
                "agentId": agent_id,
                "model": model,
                "reasoningEffort": effort,
            }),
        );
        cx.spawn(async move |_, cx| match task.await {
            Ok(updated) => {
                let _ = hub.update(cx, |hub, cx| {
                    if hub
                        .detail
                        .as_ref()
                        .is_some_and(|d| d.conversation.id == updated.conversation.id)
                    {
                        hub.detail = Some(updated);
                    }
                    hub.toast("会话设置已保存", false, cx);
                    cx.notify();
                });
            }
            Err(err) => {
                let _ = hub.update(cx, |hub, cx| hub.toast(err, true, cx));
            }
        })
        .detach();
    }
}

fn collect_rich_view_data(
    hub: &Hub,
    fallback: &HudSnapshot,
) -> (String, Vec<HudRichMessage>, Option<HudModelContext>) {
    if let Some(room) = &hub.room {
        let key = format!("room:{}", room.chat);
        let msgs = room
            .entries
            .iter()
            .map(|e| {
                let busy = data::entry_busy(&e.status);
                let clean = chat::strip_question_blocks(&e.body, busy);
                HudRichMessage {
                    own: !e.agent && e.author == "user",
                    body: if clean.is_empty() && busy {
                        "正在等待原生输出…".into()
                    } else {
                        clean
                    },
                    thought: e.thought.clone(),
                    tool_count: e.tools.len(),
                    last_tool: e.tools.last().map(|t| t.title.clone()),
                    attachments: e.attachments.clone(),
                }
            })
            .collect();
        let model_ctx = hub.detail.as_ref().map(|d| {
            let sess = d.sessions.iter().find(|s| s.agent_id == room.agent);
            let rt = hub.runtimes.get(snapshot::base_agent(&room.agent));
            HudModelContext {
                conv_id: room.chat.clone(),
                agent_id: room.agent.clone(),
                agent_name: hub.member_name(&room.agent),
                current_model: sess.and_then(|s| s.model.clone()),
                current_effort: sess.and_then(|s| s.reasoning_effort.clone()),
                default_model: rt.and_then(|r| r.default_model.clone()),
                models: rt.map(|r| r.models.clone()).unwrap_or_default(),
            }
        });
        return (key, msgs, model_ctx);
    }

    if let (Some(detail), Some(team)) = (&hub.detail, &hub.team) {
        let key = format!("team:{}", detail.conversation.id);
        let msgs = team
            .items
            .iter()
            .map(|item| match item {
                team::Item::Relay { relay, .. } => {
                    let text = match relay {
                        team::Relay::Handoff { to, text } => {
                            format!("**{} → {to}**\n\n{text}", hub.leader)
                        }
                        team::Relay::Return { who, task, state, .. } => {
                            format!("**{who}** 任务 {task} · {state}")
                        }
                        team::Relay::Note { text } => text.clone(),
                    };
                    HudRichMessage {
                        own: false,
                        body: text,
                        thought: String::new(),
                        tool_count: 0,
                        last_tool: None,
                        attachments: Vec::new(),
                    }
                }
                team::Item::Message {
                    own,
                    body,
                    attachments,
                    ..
                } => HudRichMessage {
                    own: *own,
                    body: chat::strip_question_blocks(body, false),
                    thought: String::new(),
                    tool_count: 0,
                    last_tool: None,
                    attachments: attachments.clone(),
                },
            })
            .collect();
        let brain = detail
            .project_agent_chats
            .iter()
            .find(|c| c.agent_id.ends_with("-brain"));
        let model_ctx = brain.map(|b| {
            let sess = detail.sessions.iter().find(|s| s.agent_id == b.agent_id);
            let rt = hub.runtimes.get(snapshot::base_agent(&b.agent_id));
            HudModelContext {
                conv_id: b.conversation_id.clone(),
                agent_id: b.agent_id.clone(),
                agent_name: hub.member_name(&b.agent_id),
                current_model: sess.and_then(|s| s.model.clone()),
                current_effort: sess.and_then(|s| s.reasoning_effort.clone()),
                default_model: rt.and_then(|r| r.default_model.clone()),
                models: rt.map(|r| r.models.clone()).unwrap_or_default(),
            }
        });
        return (key, msgs, model_ctx);
    }

    if let (Some(detail), Some(chat)) = (&hub.detail, &hub.chat) {
        let key = format!("chat:{}", chat.conversation);
        let msgs = chat
            .entries
            .iter()
            .map(|e| {
                let busy = data::entry_busy(&e.status);
                let clean = chat::strip_question_blocks(&e.body, busy);
                HudRichMessage {
                    own: !e.agent && e.author == "user",
                    body: if clean.is_empty() && busy {
                        "正在等待回复…".into()
                    } else {
                        clean
                    },
                    thought: e.thought.clone(),
                    tool_count: e.tools.len(),
                    last_tool: e.tools.last().map(|t| t.title.clone()),
                    attachments: e.attachments.clone(),
                }
            })
            .collect();
        let first_agent = detail.conversation.members.first().cloned().unwrap_or_default();
        let model_ctx = (!first_agent.is_empty()).then(|| {
            let sess = detail.sessions.iter().find(|s| s.agent_id == first_agent);
            let rt = hub.runtimes.get(snapshot::base_agent(&first_agent));
            HudModelContext {
                conv_id: chat.conversation.clone(),
                agent_id: first_agent.clone(),
                agent_name: hub.member_name(&first_agent),
                current_model: sess.and_then(|s| s.model.clone()),
                current_effort: sess.and_then(|s| s.reasoning_effort.clone()),
                default_model: rt.and_then(|r| r.default_model.clone()),
                models: rt.map(|r| r.models.clone()).unwrap_or_default(),
            }
        });
        return (key, msgs, model_ctx);
    }

    let msgs = fallback
        .messages
        .iter()
        .map(|m| HudRichMessage {
            own: m.own,
            body: m.text.clone(),
            thought: String::new(),
            tool_count: 0,
            last_tool: None,
            attachments: Vec::new(),
        })
        .collect();
    (String::new(), msgs, None)
}

fn effort_label(effort: &str) -> &str {
    EFFORT_LABELS
        .iter()
        .find(|(k, _)| *k == effort)
        .map(|(_, v)| *v)
        .unwrap_or(effort)
}

fn hud_icon_button(id: &'static str, label: SharedString, tip: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .text_color(rgb(0x5d6788))
        .cursor_pointer()
        .hover(|d| d.bg(rgb(0xeef0f2)).text_color(rgb(0x2c3036)))
        .tooltip(ui::hover_tip(tip))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label)
}

impl Render for HudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self
            .hub
            .upgrade()
            .map(|h| h.read(cx).hud_snapshot())
            .unwrap_or_default();

        // 若有待发附件未从 prefs 恢复，确保触发水合（G-014）
        if let (Some(room), Some(hub)) = (snapshot.attachment_room.as_ref(), self.hub.upgrade()) {
            let needs_hydrate = !hub.read(cx).pending_attachments.contains_key(room);
            if needs_hydrate {
                let r = room.clone();
                let hub_weak = self.hub.clone();
                cx.defer(move |cx| {
                    if let Some(hub) = hub_weak.upgrade() {
                        let _ = hub.update(cx, |hub, cx| hub.ensure_staged_hydrated(&r, cx));
                    }
                });
            }
        }

        let (conv_key, rich_messages, model_ctx) = self
            .hub
            .upgrade()
            .map(|h| collect_rich_view_data(h.read(cx), &snapshot))
            .unwrap_or_else(|| (String::new(), Vec::new(), None));
        let thumbs_opt = self.hub.upgrade().map(|h| h.read(cx).thumbs.clone());

        if conv_key != self.last_conv_key || rich_messages.len() != self.last_msg_count {
            self.last_conv_key = conv_key;
            self.last_msg_count = rich_messages.len();
            self.scroll.scroll_to_bottom();
        }

        let status_dot = if snapshot.busy {
            rgb(0xb5873a)
        } else if snapshot.connected {
            rgb(0x4a9f7b)
        } else {
            rgb(0xc6c9d8)
        };

        let target_conv = snapshot.attachment_room.clone();
        let hub_for_paste = self.hub.clone();
        let attach_room = target_conv.clone();
        let drop_room = target_conv.clone();
        let remove_room = target_conv.clone();
        let hub_for_attach = self.hub.clone();
        let hub_for_remove = self.hub.clone();
        let hub_for_stop = self.hub.clone();
        let hub_for_switch = self.hub.clone();
        let hub_for_drop = self.hub.clone();
        let hub_for_esc = self.hub.clone();
        let pending_count = snapshot.pending_attachments.len();

        let win_w = f32::from(window.viewport_size().width);
        let input_text = self.input.read(cx).value().to_string();
        let est_w = (win_w - 280.0).max(120.0);
        let input_h = ui::estimate_textarea_height(&input_text, est_w, 22.5, 30.0, 96.0, None);

        let input_area = div()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .h(px(input_h))
                    .when_some(target_conv, |ta, room| {
                        ta.on_paste(move |clipboard, _window, cx| {
                            let Some(hub) = hub_for_paste.upgrade() else {
                                return false;
                            };
                            let mut handled = false;
                            let _ = hub.update(cx, |hub, cx| {
                                handled = hub.paste_clipboard_for_room(room.clone(), clipboard, cx);
                            });
                            handled
                        })
                    }),
            );

        let bar_top_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(4.))
            // 拖动手柄：可按住拖动 HUD 浮窗
            .child(
                div()
                    .id("hud-drag-grip")
                    .w(px(18.))
                    .h(px(26.))
                    .flex_none()
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(rgb(0x8d939c))
                    .cursor_grab()
                    .hover(|d| d.bg(rgb(0xeef0f2)).text_color(rgb(0x4b5059)))
                    .tooltip(ui::hover_tip("按住拖动 HUD"))
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child("⋮⋮"),
            )
            // 当前会话切换胶囊
            .child(
                div()
                    .id("hud-conv-pill")
                    .max_w(px(148.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(10.))
                    .bg(if self.switcher_open {
                        rgba(0xa598d826)
                    } else {
                        rgb(0xf4f5f8)
                    })
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0xe9ebf1)))
                    .tooltip(ui::hover_tip("切换会话"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.switcher_open = !this.switcher_open;
                        if this.switcher_open {
                            this.model_open = false;
                        }
                        cx.notify();
                    }))
                    .child(div().size(px(6.)).flex_none().rounded_full().bg(status_dot))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(0x3f4762))
                            .child(snapshot.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(rgb(0x7f86a3))
                            .child(if self.switcher_open { "▴" } else { "▾" }),
                    ),
            )
            // 自动长高输入框（15px 字号 / 22.5px 行高，30..=96px，G-012 / G-062）
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(15.))
                    .line_height(px(22.5))
                    .text_color(rgb(0x39404f))
                    .child(input_area),
            )
            // 附件按钮（30×30 圆，G-062）
            .when_some(attach_room, |d, room| {
                d.child(
                    hud_icon_button(
                        "hud-attach",
                        if pending_count > 0 {
                            SharedString::from(format!("+{pending_count}"))
                        } else {
                            SharedString::from("＋")
                        },
                        "添加图片或附件",
                    )
                    .when(pending_count > 0, |b| b.text_color(rgb(0x7f74b4)))
                    .on_click(move |_, _, cx| {
                        if let Some(hub) = hub_for_attach.upgrade() {
                            let _ = hub.update(cx, |hub, cx| {
                                hub.pick_attachments_for_room(room.clone(), cx);
                            });
                        }
                    }),
                )
            })
            // 模型与思考强度切换按钮（#hud-model，G-012 / G-062）
            .when(model_ctx.is_some(), |d| {
                d.child(
                    hud_icon_button("hud-model", "⌄".into(), "模型与思考强度")
                        .when(self.model_open, |b| {
                            b.bg(rgba(0xa598d826)).text_color(rgb(0x4b5373))
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model_open = !this.model_open;
                            if this.model_open {
                                this.switcher_open = false;
                            }
                            cx.notify();
                        })),
                )
            })
            // 停止按钮（正在回复时显示）
            .when(snapshot.busy, |d| {
                d.child(
                    div()
                        .id("hud-stop")
                        .h(px(28.))
                        .px(px(9.))
                        .flex_none()
                        .rounded_full()
                        .bg(rgba(0xb4473a1f))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.5))
                        .text_color(rgb(0xb4473a))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgba(0xb4473a33)))
                        .tooltip(ui::hover_tip("停止当前回复（Esc）"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            if let Some(hub) = hub_for_stop.upgrade() {
                                let _ = hub.update(cx, |hub, cx| hub.stop_from_hud(cx));
                            }
                        })
                        .child("■ 停止"),
                )
            })
            // 发送按钮（30×30 圆，G-062）
            .child(
                div()
                    .id("hud-send")
                    .size(px(30.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(0x7f74b4))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x6d61a6)))
                    .tooltip(ui::hover_tip("发送消息（Enter）"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    .child(icon("arrow", 13., white())),
            )
            // 返回主窗口按钮（30×30 圆，G-062）
            .child(
                hud_icon_button("hud-exit", "×".into(), "退出 HUD（回到主窗口）").on_click(
                    |_, _, cx| {
                        let _ = set_hud_enabled(false, cx);
                    },
                ),
            );

        // 待发附件放在输入胶囊内底层（可点击 × 删除，G-012）
        let bar_attachments = (!snapshot.pending_attachments.is_empty()).then(|| {
            let items = snapshot.pending_attachments.clone();
            div()
                .w_full()
                .pt(px(4.))
                .px(px(6.))
                .border_t_1()
                .border_color(rgba(0xe3e5e899))
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(items.into_iter().map(|att| {
                    let is_img = att.mime.starts_with("image/");
                    let kb = (att.bytes as u64 + 1023) / 1024;
                    let thumb_img = is_img
                        .then(|| {
                            thumbs_opt
                                .as_ref()
                                .and_then(|ts| thumb(ts, Path::new(&att.path), cx))
                        })
                        .flatten();
                    let rm_room = remove_room.clone();
                    let rm_id = att.id.clone();
                    let hub_rm = hub_for_remove.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .max_w(px(210.))
                        .pl(px(6.))
                        .pr(px(4.))
                        .py(px(3.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgba(LINE))
                        .bg(rgb(0xf6f6fa))
                        .text_size(px(11.))
                        .text_color(rgb(0x4b5373))
                        .when_some(thumb_img, |d, img_arc| {
                            d.child(
                                img(img_arc)
                                    .size(px(20.))
                                    .rounded(px(4.))
                                    .object_fit(ObjectFit::Contain),
                            )
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(format!("{} · {kb}KB", att.name)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("hud-rm-{}", att.id)))
                                .size(px(16.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.))
                                .text_color(rgb(0x7f86a3))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgba(0xb4473a1f)).text_color(rgb(0xb4473a)))
                                .on_click(move |_, _, cx| {
                                    if let (Some(room), Some(hub)) = (&rm_room, hub_rm.upgrade()) {
                                        let _ = hub.update(cx, |hub, cx| {
                                            hub.remove_staged_attachment(room, &rm_id, cx);
                                        });
                                    }
                                })
                                .child("×"),
                        )
                }))
        });

        let bar = div()
            .id("hud-bar")
            .flex_none()
            .w_full()
            .rounded(px(22.))
            .bg(rgba(0xffffffeb))
            .border_1()
            .border_color(rgba(0xe3e5e8ff))
            .pt(px(6.))
            .pr(px(6.))
            .pb(px(6.))
            .pl(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, _| this.begin_bar_drag(window)),
            )
            .shadow(vec![BoxShadow {
                color: rgba(0x20243a24).into(),
                offset: point(px(0.), px(6.)),
                blur_radius: px(18.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(bar_top_row)
            .when_some(bar_attachments, |d, tray| d.child(tray));

        let switcher = self.switcher_open.then(|| {
            div()
                .id("hud-switcher")
                .flex_none()
                .w_full()
                .max_h(px(120.))
                .overflow_y_scroll()
                .rounded(px(12.))
                .bg(rgba(0x141720eb))
                .border_1()
                .border_color(rgba(0xffffff24))
                .p(px(6.))
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .children(snapshot.switch_targets.iter().enumerate().map(|(ix, target)| {
                    let target_id = target.conversation_id.clone();
                    let target_agent = target.agent_id.clone();
                    let active = target.active;
                    let hub = hub_for_switch.clone();
                    div()
                        .id(SharedString::from(format!("hud-sw-{ix}")))
                        .px(px(9.))
                        .py(px(4.))
                        .rounded(px(7.))
                        .bg(if active {
                            rgba(0x7f74b4cc)
                        } else {
                            rgba(0xffffff1a)
                        })
                        .text_size(px(11.5))
                        .text_color(white())
                        .cursor_pointer()
                        .hover(|d| d.bg(rgba(0x7f74b499)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switcher_open = false;
                            if let Some(hub) = hub.upgrade() {
                                let _ = hub.update(cx, |hub, cx| {
                                    hub.switch_from_hud(
                                        target_id.clone(),
                                        target_agent.clone(),
                                        cx,
                                    );
                                });
                            }
                            cx.notify();
                        }))
                        .child(target.label.clone())
                }))
        });

        let model_pop = self.model_open.then_some(model_ctx).flatten().map(|ctx| {
            let effective_model = ctx
                .current_model
                .as_deref()
                .or(ctx.default_model.as_deref())
                .unwrap_or("");
            let efforts: Vec<String> = ctx
                .models
                .iter()
                .find(|m| m.id == effective_model)
                .map(|m| m.efforts.clone())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| {
                    ["none", "minimal", "low", "medium", "high", "xhigh"]
                        .into_iter()
                        .map(str::to_string)
                        .collect()
                });
            let conv_default = ctx.conv_id.clone();
            let agent_default = ctx.agent_id.clone();
            let cur_eff_default = ctx.current_effort.clone();
            div()
                .id("hud-model-pop")
                .flex_none()
                .w_full()
                .max_h(px(160.))
                .overflow_y_scroll()
                .rounded(px(12.))
                .bg(rgba(0x141720eb))
                .border_1()
                .border_color(rgba(0xffffff24))
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.))
                        .text_color(rgb(0xcfd5e3))
                        .child(format!("{} · 模型与思考强度", ctx.agent_name))
                        .child(
                            div()
                                .id("hud-model-reset")
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(6.))
                                .bg(rgba(0xffffff1a))
                                .text_color(white())
                                .cursor_pointer()
                                .hover(|d| d.bg(rgba(0xffffff33)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_session_settings(
                                        conv_default.clone(),
                                        agent_default.clone(),
                                        None,
                                        None,
                                        cx,
                                    );
                                }))
                                .child("恢复默认"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child({
                            let on = ctx.current_model.is_none();
                            let conv = ctx.conv_id.clone();
                            let agent = ctx.agent_id.clone();
                            let eff = cur_eff_default.clone();
                            let def_label = ctx
                                .default_model
                                .as_deref()
                                .map(|m| format!("默认 · {m}"))
                                .unwrap_or_else(|| "沿用本机默认".into());
                            div()
                                .id("hud-model-inherit")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(7.))
                                .bg(if on {
                                    rgba(0x7f74b4cc)
                                } else {
                                    rgba(0xffffff1a)
                                })
                                .text_size(px(11.))
                                .text_color(white())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_session_settings(
                                        conv.clone(),
                                        agent.clone(),
                                        None,
                                        eff.clone(),
                                        cx,
                                    );
                                }))
                                .child(def_label)
                        })
                        .children(ctx.models.iter().enumerate().map(|(ix, m)| {
                            let on = ctx.current_model.as_deref() == Some(m.id.as_str());
                            let conv = ctx.conv_id.clone();
                            let agent = ctx.agent_id.clone();
                            let mid = m.id.clone();
                            let eff = ctx.current_effort.clone();
                            let label = if m.name.is_empty() {
                                m.id.clone()
                            } else {
                                m.name.clone()
                            };
                            div()
                                .id(SharedString::from(format!("hud-m-{ix}")))
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(7.))
                                .bg(if on {
                                    rgba(0x7f74b4cc)
                                } else {
                                    rgba(0xffffff1a)
                                })
                                .text_size(px(11.))
                                .text_color(white())
                                .cursor_pointer()
                                .hover(|d| d.bg(rgba(0x7f74b499)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_session_settings(
                                        conv.clone(),
                                        agent.clone(),
                                        Some(mid.clone()),
                                        eff.clone(),
                                        cx,
                                    );
                                }))
                                .child(label)
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child({
                            let on = ctx.current_effort.is_none();
                            let conv = ctx.conv_id.clone();
                            let agent = ctx.agent_id.clone();
                            let cur_m = ctx.current_model.clone();
                            div()
                                .id("hud-eff-inherit")
                                .px(px(7.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(if on {
                                    rgba(0xb5873acc)
                                } else {
                                    rgba(0xffffff14)
                                })
                                .text_size(px(10.5))
                                .text_color(white())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_session_settings(
                                        conv.clone(),
                                        agent.clone(),
                                        cur_m.clone(),
                                        None,
                                        cx,
                                    );
                                }))
                                .child("默认强度")
                        })
                        .children(efforts.into_iter().enumerate().map(|(ix, eff)| {
                            let on = ctx.current_effort.as_deref() == Some(eff.as_str());
                            let conv = ctx.conv_id.clone();
                            let agent = ctx.agent_id.clone();
                            let cur_m = ctx.current_model.clone();
                            let eff_val = eff.clone();
                            div()
                                .id(SharedString::from(format!("hud-eff-{ix}")))
                                .px(px(7.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(if on {
                                    rgba(0xb5873acc)
                                } else {
                                    rgba(0xffffff14)
                                })
                                .text_size(px(10.5))
                                .text_color(white())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_session_settings(
                                        conv.clone(),
                                        agent.clone(),
                                        cur_m.clone(),
                                        Some(eff_val.clone()),
                                        cx,
                                    );
                                }))
                                .child(effort_label(&eff).to_string())
                        })),
                )
        });

        // 常态/失焦透明，只有输入聚焦或展开面板时出现半透明底罩（0.62 alpha = 0x9e，G-011）
        let show_scrim = self.focused || self.switcher_open || self.model_open;
        let scrim = if show_scrim {
            rgba(0x0c0e129e)
        } else {
            rgba(0x00000000)
        };
        let body_border = if show_scrim {
            rgba(0xffffff1f)
        } else {
            rgba(0x00000000)
        };
        let show_body_box = show_scrim || !rich_messages.is_empty();

        let body = show_body_box.then(|| {
            div()
                .id("hud-messages")
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .rounded(px(12.))
                .bg(scrim)
                .border_1()
                .border_color(body_border)
                .px(px(12.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(rich_messages.is_empty() && show_scrim, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(white())
                                    .child(snapshot.status_line.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(0xcfd5e3))
                                    .child("Ctrl+Shift+H 随时呼出/收起 HUD · 拖放文件可直接添加到输入框"),
                            ),
                    )
                })
                .children(rich_messages.into_iter().enumerate().map(|(ix, msg)| {
                    let text_color: Hsla = if msg.own {
                        rgb(0xf0c04a).into()
                    } else {
                        white().into()
                    };
                    let thought_open = self.expanded_thoughts.contains(&ix);
                    let blocks = md::parse(&msg.body);
                    div()
                        .when(!show_scrim, |d| {
                            // 失焦透明状态下消息文字加极轻暗影垫底，兼顾透桌与可读性（G-011）
                            d.px(px(8.)).py(px(5.)).rounded(px(8.)).bg(rgba(0x0c0e1278))
                        })
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .when(!msg.thought.is_empty(), |d| {
                            d.child(
                                div()
                                    .id(("hud-thought", ix))
                                    .self_start()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(6.))
                                    .bg(rgba(0xffffff1a))
                                    .text_size(px(11.))
                                    .text_color(rgb(0xc7cee0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.expanded_thoughts.insert(ix) {
                                            this.expanded_thoughts.remove(&ix);
                                        }
                                        cx.notify();
                                    }))
                                    .child(if thought_open {
                                        format!("▾ 思考过程：{}", msg.thought)
                                    } else {
                                        "▸ 查看思考过程".into()
                                    }),
                            )
                        })
                        .when(msg.tool_count > 0, |d| {
                            let label = match &msg.last_tool {
                                Some(last) => format!("工具调用 · {} 项（最近：{last}）", msg.tool_count),
                                None => format!("工具调用 · {} 项", msg.tool_count),
                            };
                            d.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(0x9fb0cc))
                                    .child(label),
                            )
                        })
                        .child(md::render(&blocks, ix as u64 + 1, 14.5, 22.5, text_color))
                        .when(!msg.attachments.is_empty(), |d| {
                            d.child(div().flex().flex_wrap().gap(px(4.)).children(
                                msg.attachments.iter().map(|att| {
                                    div()
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(6.))
                                        .bg(rgba(0xffffff1f))
                                        .text_size(px(11.))
                                        .text_color(rgb(0xdbe0ee))
                                        .child(format!("📎 {} ({}KB)", att.name, att.kb))
                                }),
                            ))
                        })
                }))
        });

        let resize_strip = |id: &'static str, dir: ResizeDir, cx: &mut Context<Self>| {
            let base = div().id(id).absolute().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.begin_resize(dir, window);
                }),
            );
            match dir {
                ResizeDir::N => base.top_0().left(px(8.)).right(px(8.)).h(px(5.)).cursor_ns_resize(),
                ResizeDir::S => base.bottom_0().left(px(8.)).right(px(8.)).h(px(5.)).cursor_ns_resize(),
                ResizeDir::W => base.left_0().top(px(8.)).bottom(px(8.)).w(px(5.)).cursor_ew_resize(),
                ResizeDir::E => base.right_0().top(px(8.)).bottom(px(8.)).w(px(5.)).cursor_ew_resize(),
                ResizeDir::NW => base.top_0().left_0().size(px(9.)).cursor_nwse_resize(),
                ResizeDir::SE => base.bottom_0().right_0().size(px(9.)).cursor_nwse_resize(),
                ResizeDir::NE => base.top_0().right_0().size(px(9.)).cursor_nesw_resize(),
                ResizeDir::SW => base.bottom_0().left_0().size(px(9.)).cursor_nesw_resize(),
            }
        };

        div()
            .id("hud-root")
            .relative()
            .size_full()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .font_family(SANS)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key.as_str().eq_ignore_ascii_case("escape") {
                    if this.switcher_open || this.model_open {
                        this.switcher_open = false;
                        this.model_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    } else if snapshot.busy {
                        if let Some(hub) = hub_for_esc.upgrade() {
                            let _ = hub.update(cx, |hub, cx| hub.stop_from_hud(cx));
                        }
                        cx.stop_propagation();
                    }
                }
            }))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, window, cx| {
                this.handle_mouse_move(window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, _| this.end_window_drag(window)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, _| this.end_window_drag(window)),
            )
            .rounded(px(14.))
            .border_2()
            .border_color(rgba(0x00000000))
            .drag_over::<ExternalPaths>(|style, _, _, _| {
                style.border_color(rgba(0x7f74b4cc))
            })
            .on_drop::<ExternalPaths>(cx.listener(move |_, paths: &ExternalPaths, _, cx| {
                if let (Some(room), Some(hub)) = (&drop_room, hub_for_drop.upgrade()) {
                    let list = paths.paths().to_vec();
                    let room_id = room.clone();
                    let _ = hub.update(cx, |hub, cx| {
                        hub.stage_external_paths_for_room(room_id, list, cx);
                    });
                }
                cx.notify();
            }))
            .child(bar)
            .when_some(switcher, |d, s| d.child(s))
            .when_some(model_pop, |d, p| d.child(p))
            .when_some(body, |d, b| d.child(b))
            .child(resize_strip("hud-resize-n", ResizeDir::N, cx))
            .child(resize_strip("hud-resize-s", ResizeDir::S, cx))
            .child(resize_strip("hud-resize-w", ResizeDir::W, cx))
            .child(resize_strip("hud-resize-e", ResizeDir::E, cx))
            .child(resize_strip("hud-resize-nw", ResizeDir::NW, cx))
            .child(resize_strip("hud-resize-ne", ResizeDir::NE, cx))
            .child(resize_strip("hud-resize-sw", ResizeDir::SW, cx))
            .child(resize_strip("hud-resize-se", ResizeDir::SE, cx))
    }
}

#[derive(Clone, Debug, Default)]
pub struct HudMessage {
    pub author: String,
    pub time: String,
    pub text: String,
    pub own: bool,
}

#[derive(Clone, Debug)]
pub struct HudSwitchTarget {
    pub label: String,
    pub conversation_id: String,
    pub agent_id: Option<String>,
    pub active: bool,
}

#[derive(Clone, Debug)]
pub struct HudSnapshot {
    pub title: String,
    pub status_line: String,
    pub connected: bool,
    pub busy: bool,
    pub attachment_room: Option<String>,
    pub pending_attachments: Vec<crate::attachments::StagedAttachment>,
    pub messages: Vec<HudMessage>,
    pub switch_targets: Vec<HudSwitchTarget>,
}

impl Default for HudSnapshot {
    fn default() -> Self {
        Self {
            title: "同席 HUD".into(),
            status_line: "同席 HUD 已就绪".into(),
            connected: false,
            busy: false,
            attachment_room: None,
            pending_attachments: Vec::new(),
            messages: Vec::new(),
            switch_targets: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        hud_bounds_on_monitors, hud_bounds_path, read_hud_bounds, resolve_hud_bounds,
        write_hud_bounds, HudBounds, MonitorRect, HUD_BOTTOM_MARGIN, HUD_HEIGHT, HUD_WIDTH,
    };
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tongxi-hud-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hud_window_json_roundtrip_and_corrupt_fallback() {
        let dir = temp_dir("json");
        assert_eq!(read_hud_bounds(&dir), None);

        let bounds = HudBounds {
            x: 320,
            y: 440,
            width: 640,
            height: 340,
        };
        write_hud_bounds(&dir, &bounds);
        assert_eq!(read_hud_bounds(&dir), Some(bounds));

        std::fs::write(hud_bounds_path(&dir), "{broken json").unwrap();
        assert_eq!(read_hud_bounds(&dir), None);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hud_bounds_monitor_overlap_and_default_fallback() {
        let monitors = vec![
            MonitorRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                scale: 1.0,
            },
            MonitorRect {
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
                scale: 1.25,
            },
        ];

        // 有效重叠（>= 40px）
        assert!(hud_bounds_on_monitors(
            &HudBounds { x: 100, y: 100, width: 620, height: 320 },
            &monitors
        ));
        // 仅重叠 39px：视为越界
        assert!(!hud_bounds_on_monitors(
            &HudBounds { x: -581, y: 100, width: 620, height: 320 },
            &monitors
        ));
        // 完全在显示器外：视为越界
        assert!(!hud_bounds_on_monitors(
            &HudBounds { x: 5000, y: 100, width: 620, height: 320 },
            &monitors
        ));

        // 越界回退：鼠标在副屏 (2200, 500)
        let dir = temp_dir("fallback");
        write_hud_bounds(
            &dir,
            &HudBounds { x: -2000, y: -2000, width: 620, height: 320 },
        );
        let resolved = resolve_hud_bounds(&dir, &monitors, Some((2200, 500)));
        let expected_w = (HUD_WIDTH * 1.25).round() as u32;
        let expected_h = (HUD_HEIGHT * 1.25).round() as u32;
        assert_eq!(resolved.width, expected_w);
        assert_eq!(resolved.height, expected_h);
        assert_eq!(resolved.x, 1920 + (2560 - expected_w as i32) / 2);
        assert_eq!(
            resolved.y,
            1440 - expected_h as i32 - (HUD_BOTTOM_MARGIN * 1.25).round() as i32
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hud_eight_dir_resize_preserves_opposite_edge_and_clamps_minimums() {
        use super::{compute_resize_bounds, ResizeDir};
        let start = HudBounds {
            x: 200,
            y: 300,
            width: 600,
            height: 300,
        };
        // 向东和向南放大：左上不变
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::SE, 40, 50, 1.0),
            HudBounds { x: 200, y: 300, width: 640, height: 350 }
        );
        // 向西和向北缩：右下 (800, 600) 固定，且不低于 380x160
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::NW, 500, 500, 1.0),
            HudBounds { x: 800 - 380, y: 600 - 160, width: 380, height: 160 }
        );
        // NE / SW 组合
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::NE, -30, -20, 1.0),
            HudBounds { x: 200, y: 280, width: 570, height: 320 }
        );
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::SW, 20, -10, 1.0),
            HudBounds { x: 220, y: 300, width: 580, height: 290 }
        );
        // 单向 N/S/E/W
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::N, 99, -25, 1.0),
            HudBounds { x: 200, y: 275, width: 600, height: 325 }
        );
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::S, 99, 25, 1.0),
            HudBounds { x: 200, y: 300, width: 600, height: 325 }
        );
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::W, -25, 99, 1.0),
            HudBounds { x: 175, y: 300, width: 625, height: 300 }
        );
        assert_eq!(
            compute_resize_bounds(start, ResizeDir::E, 25, 99, 1.0),
            HudBounds { x: 200, y: 300, width: 625, height: 300 }
        );
    }
}
