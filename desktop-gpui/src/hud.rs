//! HUD 独立悬浮窗：置顶无边框紧凑窗口、几何记忆 (`hud-window.json`)、显示器越界校验、
//! 开关时隐藏/唤回主窗口并广播 `hud:active`，以及快捷对话/切换会话/返回主窗口视图。

use std::cell::RefCell;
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
use tongxi_core::core::Core;

use crate::gpui_shell::GpuiShell;
use crate::ui::{icon, SANS};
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
        apply_window_pos(
            hwnd,
            bounds.x,
            bounds.y,
            bounds.width as i32,
            bounds.height as i32,
        );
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
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| {
            window.remove_window();
        });
    }
    shell.focus_main_window();
    core.events.emit("hud:active", &false);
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

pub struct HudView {
    hub: WeakEntity<Hub>,
    data_dir: PathBuf,
    remembered: Arc<Mutex<Option<HudBounds>>>,
    hwnd: isize,
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
    switcher_open: bool,
    focused: bool,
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
                InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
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
            focused: true,
            _subscriptions: subscriptions,
        }
    }

    fn persist_bounds(&self, window: &Window) {
        #[cfg(windows)]
        let current = read_window_rect(self.hwnd);
        #[cfg(not(windows))]
        let current = {
            let b = window.bounds();
            let s = window.scale_factor();
            Some(HudBounds {
                x: (f32::from(b.origin.x) * s).round() as i32,
                y: (f32::from(b.origin.y) * s).round() as i32,
                width: (f32::from(b.size.width) * s).round().max(1.0) as u32,
                height: (f32::from(b.size.height) * s).round().max(1.0) as u32,
            })
        };
        let _ = window;
        let Some(next) = current else {
            return;
        };
        let mut guard = self.remembered.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref() == Some(&next) {
            return;
        }
        *guard = Some(next);
        write_hud_bounds(&self.data_dir, &next);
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
}

impl Render for HudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self
            .hub
            .upgrade()
            .map(|h| h.read(cx).hud_snapshot())
            .unwrap_or_default();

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
        let hub_for_attach = self.hub.clone();
        let hub_for_stop = self.hub.clone();
        let hub_for_switch = self.hub.clone();
        let pending_count = snapshot.pending_attachments.len();

        let input_area = Textarea::new(&self.input)
            .appearance(false)
            .h(px(28.))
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
            });

        let bar = div()
            .flex_none()
            .w_full()
            .rounded(px(12.))
            .bg(rgba(0xffffffeb))
            .border_1()
            .border_color(rgba(0xe3e5e8ff))
            .px(px(8.))
            .py(px(5.))
            .flex()
            .items_center()
            .gap(px(6.))
            .shadow(vec![BoxShadow {
                color: rgba(0x20243a24).into(),
                offset: point(px(0.), px(6.)),
                blur_radius: px(18.),
                spread_radius: px(0.),
                inset: false,
            }])
            // 拖动手柄：可按住拖动 HUD 浮窗（独立非按钮区域）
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
                    .window_control_area(WindowControlArea::Drag)
                    .child("⋮⋮"),
            )
            // 当前会话切换胶囊
            .child(
                div()
                    .id("hud-conv-pill")
                    .max_w(px(150.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(8.))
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
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.switcher_open = !this.switcher_open;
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
            // 紧凑输入框
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.5))
                    .text_color(rgb(0x39404f))
                    .child(input_area),
            )
            // 附件按钮
            .when_some(attach_room, |d, room| {
                d.child(
                    div()
                        .id("hud-attach")
                        .size(px(24.))
                        .flex_none()
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(if pending_count > 0 {
                            rgb(0x7f74b4)
                        } else {
                            rgb(0x6b747f)
                        })
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(0xf1f2f4)))
                        .on_click(move |_, _, cx| {
                            if let Some(hub) = hub_for_attach.upgrade() {
                                let _ = hub.update(cx, |hub, cx| {
                                    hub.pick_attachments_for_room(room.clone(), cx);
                                });
                            }
                        })
                        .child(if pending_count > 0 {
                            SharedString::from(format!("+{pending_count}"))
                        } else {
                            SharedString::from("＋")
                        }),
                )
            })
            // 停止按钮（正在回复时显示）
            .when(snapshot.busy, |d| {
                d.child(
                    div()
                        .id("hud-stop")
                        .h(px(24.))
                        .px(px(8.))
                        .flex_none()
                        .rounded(px(6.))
                        .bg(rgba(0xb4473a1f))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .text_color(rgb(0xb4473a))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgba(0xb4473a33)))
                        .on_click(move |_, _, cx| {
                            if let Some(hub) = hub_for_stop.upgrade() {
                                let _ = hub.update(cx, |hub, cx| hub.stop_from_hud(cx));
                            }
                        })
                        .child("■ 停止"),
                )
            })
            // 发送按钮
            .child(
                div()
                    .id("hud-send")
                    .size(px(24.))
                    .flex_none()
                    .rounded(px(12.))
                    .bg(rgb(0x7f74b4))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x6d61a6)))
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    .child(icon("arrow", 12., white())),
            )
            // 返回主窗口按钮
            .child(
                div()
                    .id("hud-exit")
                    .h(px(24.))
                    .px(px(8.))
                    .flex_none()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(0xe3e5e8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(rgb(0x5d6788))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0xf1f2f4)).text_color(rgb(0x2c3036)))
                    .on_click(|_, _, cx| {
                        let _ = set_hud_enabled(false, cx);
                    })
                    .child("主窗"),
            );

        let switcher = self.switcher_open.then(|| {
            div()
                .id("hud-switcher")
                .flex_none()
                .w_full()
                .max_h(px(120.))
                .overflow_y_scroll()
                .rounded(px(10.))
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

        let scrim = if self.focused || self.switcher_open || !snapshot.messages.is_empty() {
            rgba(0x0c0e12b8)
        } else {
            rgba(0x0c0e128c)
        };

        let body = div()
            .id("hud-messages")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .rounded(px(12.))
            .bg(scrim)
            .border_1()
            .border_color(rgba(0xffffff1f))
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!snapshot.pending_attachments.is_empty(), |d| {
                d.child(
                    div().flex().flex_wrap().gap(px(6.)).children(
                        snapshot.pending_attachments.iter().map(|att| {
                            div()
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(7.))
                                .bg(rgba(0xffffff22))
                                .text_size(px(11.))
                                .text_color(rgb(0xe3e7f3))
                                .child(format!("📎 {}", att.name))
                        }),
                    ),
                )
            })
            .when(snapshot.messages.is_empty(), |d| {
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
                                .child("Ctrl+Shift+H 随时呼出/收起 HUD · 点击上方胶囊可切换会话"),
                        ),
                )
            })
            .children(snapshot.messages.iter().map(|msg| {
                let color = if msg.own {
                    rgb(0xf0c04a)
                } else {
                    rgb(0xffffff)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.))
                            .text_color(rgb(0xb4bccb))
                            .child(msg.author.clone())
                            .when(!msg.time.is_empty(), |d| d.child(msg.time.clone())),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .line_height(px(22.))
                            .text_color(color)
                            .child(msg.text.clone()),
                    )
            }));

        let _ = window;
        div()
            .size_full()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .font_family(SANS)
            .child(bar)
            .when_some(switcher, |d, s| d.child(s))
            .child(body)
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
}
